//! Execute a validated recipe as a small immutable clip graph. Multiple
//! consumers see the same samples. Release a clip after its final active use.
use crate::{
    dsp::{self, Biquad},
    recipe::{Args, Curve, Op, Plan},
    sound::{Clip, Frame, Loop, Marks},
    warp, wav,
};
use std::collections::BTreeMap;
use world::Result;

pub type Bank = BTreeMap<String, Clip>;

fn weights(i: usize, n: usize, curve: Curve) -> (f32, f32) {
    if i == 0 {
        return (1., 0.);
    }
    if i + 1 == n {
        return (0., 1.);
    }
    let t = i as f32 / (n - 1) as f32;
    match curve {
        Curve::Linear => (1. - t, t),
        Curve::Smooth => {
            let k = 0.5 - 0.5 * libm::cosf(std::f32::consts::PI * t);
            (1. - k, k)
        }
        Curve::EqualPower => {
            let (s, c) = libm::sincosf(std::f32::consts::FRAC_PI_2 * t);
            (c, s)
        }
    }
}

fn blend(dst: &mut Vec<Frame>, left: &[Frame], right: &[Frame], curve: Curve) {
    let n = left.len();
    for (i, (a, b)) in left.iter().zip(right).enumerate() {
        let (x, y) = weights(i, n, curve);
        dst.push([a[0] * x + b[0] * y, a[1] * x + b[1] * y]);
    }
}

fn fade(data: &mut [Frame], up: usize, down: usize, curve: Curve) {
    for (i, s) in data.iter_mut().take(up).enumerate() {
        let k = weights(i, up, curve).1;
        s[0] *= k;
        s[1] *= k;
    }
    for (i, s) in data.iter_mut().rev().take(down).enumerate() {
        let k = weights(i, down, curve).1;
        s[0] *= k;
        s[1] *= k;
    }
}

fn splice(src: &Clip, start: usize, end: usize, insert: Option<&Clip>, n: usize) -> Result<Clip> {
    let mut out = Vec::with_capacity(n);
    out.extend_from_slice(&src.data[..start]);
    let mut marks = src.marks.slice(0, start);
    marks.loops.clear();
    if let Some(mid) = insert {
        out.extend_from_slice(&mid.data);
        marks.extend(&mid.marks, start)?;
    }
    let resume = out.len();
    let shift = |v: usize| resume + (v - end);
    let mut tail = src.marks.slice(end, src.len());
    tail.loops.clear();
    marks.extend(&tail, resume)?;
    out.extend_from_slice(&src.data[end..]);
    // A loop that spans the cut remains one loop. An endpoint inside the
    // removed interval moves to the surviving edge on its own side.
    for r in &src.marks.loops {
        let a = if r.start < start {
            r.start
        } else {
            shift(r.start.max(end))
        };
        let b = if r.end > end {
            shift(r.end)
        } else {
            r.end.min(start)
        };
        if b.saturating_sub(a) >= 2 {
            marks.loops.push(Loop { start: a, end: b });
        }
    }
    Ok(Clip::new(out, marks))
}

/// Place the crossfade inside the delivered loop. At wrap, the last and
/// first samples are adjacent samples from the original head. There is no
/// repeated endpoint, fade to silence or scheduler-dependent second voice.
fn repair(src: &Clip, a: usize, b: usize, f: usize, curve: Curve) -> Clip {
    let n = b - a - f;
    let mut data = Vec::with_capacity(n);
    data.extend_from_slice(&src.data[a + f..b - f]);
    blend(&mut data, &src.data[b - f..b], &src.data[a..a + f], curve);
    let mut marks = src.marks.slice(a, b);
    for m in &mut marks.markers {
        m.frame = (m.frame + n - f) % n;
    }
    marks.loops = vec![Loop { start: 0, end: n }];
    Clip::new(data, marks)
}

fn run(op: &Op, bank: &Bank, n: usize) -> Result<(Clip, Option<Clip>)> {
    if let Op::Synth { seed, voices, .. } = op {
        return Ok((crate::synth::render(n, *seed, voices), None));
    }
    let a = &bank[op.inputs()[0]];
    let mut other = None;
    let out = match *op {
        Op::Trim { start, end, .. } => a.slice(start, end),
        Op::Split { at, .. } => {
            other = Some(a.slice(at, a.len()));
            a.slice(0, at)
        }
        Op::Splice {
            start,
            end,
            ref insert,
            ..
        } => splice(a, start, end, insert.as_ref().map(|k| &bank[k]), n)?,
        Op::Concat { ref inputs } => {
            let mut data = Vec::with_capacity(n);
            let mut marks = Marks::default();
            for id in inputs {
                let b = &bank[id];
                marks.extend(&b.marks, data.len())?;
                data.extend_from_slice(&b.data);
            }
            Clip::new(data, marks)
        }
        Op::Crossfade {
            ref right,
            frames,
            curve,
            ..
        } => {
            let b = &bank[right];
            let p = a.len() - frames;
            let mut data = Vec::with_capacity(n);
            data.extend_from_slice(&a.data[..p]);
            blend(&mut data, &a.data[p..], &b.data[..frames], curve);
            data.extend_from_slice(&b.data[frames..]);
            let mut marks = a.marks.clone();
            marks.extend(&b.marks, p)?;
            Clip::new(data, marks)
        }
        Op::Layer { ref layers, .. } => {
            let mut data = vec![[0.; 2]; n];
            let mut marks = Marks::default();
            for layer in layers {
                let b = &bank[&layer.input];
                let k = dsp::gain(layer.gain_db);
                let l = k * (1. - layer.pan).sqrt();
                let r = k * (1. + layer.pan).sqrt();
                for (dst, src) in data[layer.at..].iter_mut().zip(&b.data) {
                    dst[0] += src[0] * l;
                    dst[1] += src[1] * r;
                }
                marks.extend(&b.marks, layer.at)?;
            }
            Clip::new(data, marks)
        }
        Op::Loop {
            start,
            end,
            crossfade,
            curve,
            ..
        } => repair(a, start, end.unwrap_or(a.len()), crossfade, curve),
        Op::Stretch { .. } => Clip::new(warp::stretch(&a.data, n), a.marks.scale(a.len(), n)),
        Op::Pitch { semitones, .. } => Clip::new(warp::pitch(&a.data, semitones), a.marks.clone()),

        _ => {
            let mut data = Vec::with_capacity(n);
            data.extend_from_slice(&a.data);
            data.resize(n, [0.; 2]);
            let mut marks = a.marks.clone();
            match *op {
                Op::Markers {
                    ref markers,
                    ref loops,
                    replace,
                    ..
                } => {
                    if replace {
                        marks = Marks::default();
                    }
                    marks.extend(
                        &Marks {
                            markers: markers.clone(),
                            loops: loops.clone(),
                        },
                        0,
                    )?;
                }
                Op::Fade {
                    fade_in,
                    fade_out,
                    curve,
                    ..
                } => fade(&mut data, fade_in, fade_out, curve),
                Op::Reverse { .. } => {
                    data.reverse();
                    marks.reverse(n);
                }
                Op::RepairClicks { ref regions, .. } => {
                    crate::clicks::repair(&a.data, &mut data, regions)?;
                }
                Op::Gain { db, .. } => dsp::amplify(&mut data, dsp::gain(db)),
                Op::Normalize { target_dbfs, .. } => dsp::normalize(&mut data, target_dbfs),
                Op::Filter { kind, hz, q, .. } => Biquad::filter(kind, hz, q).apply(&mut data),
                Op::Eq {
                    kind, hz, q, db, ..
                } => Biquad::equalizer(kind, hz, q, db).apply(&mut data),
                Op::Compress {
                    threshold_db,
                    ratio,
                    attack_ms,
                    release_ms,
                    knee_db,
                    makeup_db,
                    ..
                } => dsp::compress(
                    &mut data,
                    threshold_db,
                    ratio,
                    attack_ms,
                    release_ms,
                    knee_db,
                    makeup_db,
                ),
                Op::Distort { drive_db, mix, .. } => dsp::distort(&mut data, drive_db, mix),
                Op::Delay {
                    delay_ms,
                    feedback,
                    mix,
                    ping_pong,
                    ..
                } => dsp::delay(&mut data, delay_ms, feedback, mix, ping_pong),
                Op::Reverb {
                    decay_seconds,
                    damping,
                    predelay_ms,
                    mix,
                    ..
                } => dsp::reverb(&mut data, decay_seconds, damping, predelay_ms, mix),
                _ => return Err("operation implementation unavailable".into()),
            }
            Clip::new(data, marks)
        }
    };
    Ok((out, other))
}

impl Plan {
    pub fn render(&self, args: &Args, inputs: &BTreeMap<String, wav::Input<'_>>) -> Result<Bank> {
        let mut bank = Bank::new();
        let mut left = self.uses.clone();
        for (id, source) in inputs {
            if left.contains_key(id) {
                let clip = source.decode().map_err(|e| format!("{id}: {e}"))?;
                bank.insert(id.clone(), clip);
            }
        }
        for i in &self.order {
            let s = &args.steps[*i];
            let (out, other) =
                run(&s.op, &bank, self.frames[&s.id]).map_err(|e| format!("{}: {e}", s.id))?;
            for key in s.op.inputs() {
                let n = left.get_mut(key).ok_or("internal reference count")?;
                *n -= 1;
                if *n == 0 {
                    bank.remove(key);
                }
            }
            let mut stash = |key: &str, mut clip: Clip| -> Result<()> {
                clip.check(self.frames[key])
                    .map_err(|e| format!("{key}: {e}"))?;
                if left.contains_key(key) {
                    bank.insert(key.to_owned(), clip);
                }
                Ok(())
            };
            stash(&s.id, out)?;
            if let Some((key, clip)) = s.op.second().zip(other) {
                stash(key, clip)?;
            }
        }
        Ok(bank)
    }
}
