//! RIFF/WAVE decode and PCM16 bake with cue labels and forward sample loops.
use crate::{
    MAX_FRAMES, RATE,
    recipe::Selection,
    sound::{CUES, Clip, LOOPS, Loop, Marker, Marks, scaled},
    warp,
};
use std::collections::BTreeMap;
use world::Result;

fn u16at(b: &[u8], i: usize) -> usize {
    u16::from_le_bytes([b[i], b[i + 1]]) as usize
}

fn u32at(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
}

fn chunks(mut raw: &[u8], mut f: impl FnMut(&[u8], &[u8]) -> Result<()>) -> Result<()> {
    let mut count = 0;
    while !raw.is_empty() {
        count += 1;
        if raw.len() < 8 || count > 4096 {
            return Err("truncated WAV header or too many chunks".into());
        }
        let n = u32at(raw, 4);
        if n > raw.len() - 8 {
            return Err("truncated WAV chunk".into());
        }
        f(&raw[..4], &raw[8..8 + n])?;
        raw = &raw[8 + n..];
        if n % 2 != 0 && !raw.is_empty() {
            raw = &raw[1..];
        }
    }
    Ok(())
}

pub struct Input<'a> {
    pub data: &'a [u8],
    pub channels: usize,
    pub rate: usize,
    pub bits: usize,
    pub float: bool,
    pub total_frames: usize,
    pub native_frames: usize,
    pub frames: usize,
    pub marks: Marks,
}

impl<'a> Input<'a> {
    pub fn read(raw: &'a [u8], range: Option<Selection>) -> Result<Self> {
        Self::read_max(raw, range, MAX_FRAMES, false)
    }

    /// Graphs read longer PCM sources directly. Inspect the native header
    /// without allocating a 48 kHz floating point edit buffer.
    pub fn graph(raw: &'a [u8]) -> Result<Self> {
        Self::read_max(raw, None, 3 * MAX_FRAMES, true)
    }

    fn read_max(
        raw: &'a [u8],
        range: Option<Selection>,
        max: usize,
        graph: bool,
    ) -> Result<Self> {
        if raw.len() < 12
            || &raw[..4] != b"RIFF"
            || &raw[8..12] != b"WAVE"
            || u32at(raw, 4) != raw.len() - 8
        {
            return Err("expected a complete little-endian RIFF/WAVE file".into());
        }
        let mut fmt = None;
        let mut payload = None;
        let mut cue = BTreeMap::new();
        let mut labels = BTreeMap::new();
        let mut loops = vec![];
        let mut at = 12usize;
        chunks(&raw[12..], |id, body| {
            // Save byte ranges in the original packet without retaining a
            // second copy of the file. RIFF pads odd chunks to even offsets.
            match id {
                b"fmt " => {
                    if body.len() < 16 || fmt.replace((at + 8, body.len())).is_some() {
                        return Err("invalid or duplicate WAV format".into());
                    }
                }
                b"data" => {
                    if body.is_empty() || payload.replace((at + 8, body.len())).is_some() {
                        return Err("empty or duplicate WAV data".into());
                    }
                }
                b"cue " => {
                    if body.len() < 4
                        || u32at(body, 0) > CUES
                        || body.len() != 4 + 24 * u32at(body, 0)
                    {
                        return Err("invalid WAV cue table".into());
                    }
                    for c in body[4..].chunks_exact(24) {
                        if &c[8..12] != b"data"
                            || cue.len() >= CUES
                            || cue.insert(u32at(c, 0), u32at(c, 20)).is_some()
                        {
                            return Err("unsupported or duplicate WAV cue point".into());
                        }
                    }
                }
                b"LIST" if body.starts_with(b"adtl") => {
                    chunks(&body[4..], |kind, item| {
                        if kind == b"labl" {
                            if item.len() < 4 || item.len() > 101 || labels.len() >= CUES {
                                return Err("invalid WAV cue label".into());
                            }
                            let text = item[4..].split(|v| *v == 0).next().unwrap_or_default();
                            let name =
                                std::str::from_utf8(text).map_err(|_| "non-UTF-8 WAV cue label")?;
                            if !name.trim().is_empty() {
                                labels.insert(u32at(item, 0), name.to_owned());
                            }
                        }
                        Ok(())
                    })?;
                }
                b"smpl" => {
                    if body.len() < 36
                        || u32at(body, 28) > LOOPS
                        || body.len() < 36 + 24 * u32at(body, 28)
                    {
                        return Err("invalid WAV sample-loop table".into());
                    }
                    for l in body[36..].chunks_exact(24).take(u32at(body, 28)) {
                        if loops.len() >= LOOPS || u32at(l, 4) != 0 || u32at(l, 16) != 0 {
                            return Err("expected integral forward WAV loops".into());
                        }
                        let end = u32at(l, 12).checked_add(1).ok_or("invalid WAV loop end")?;
                        loops.push(Loop {
                            start: u32at(l, 8),
                            end,
                        });
                    }
                }
                _ => {}
            }
            at += 8 + body.len().next_multiple_of(2);
            Ok(())
        })?;
        let (i, len) = fmt.ok_or("missing WAV fmt chunk")?;
        let f = &raw[i..i + len];
        let (i, len) = payload.ok_or("missing WAV data")?;
        let data = &raw[i..i + len];
        let channels = u16at(f, 2);
        let rate = u32at(f, 4);
        let stride = u16at(f, 12);
        let bits = u16at(f, 14);
        let mut format = u16at(f, 0);
        if graph && format != 1 {
            return Err(
                "graph samples require ordinary PCM16 WAV. Convert with edit before arranging"
                    .into(),
            );
        }
        if format == 65534 {
            if f.len() < 40
                || u16at(f, 16) < 22
                || u16at(f, 18) > bits
                || f[26..40] != [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]
            {
                return Err("invalid extensible WAV subformat".into());
            }
            format = u16at(f, 24);
        }
        let float = format == 3;
        if !matches!((format, bits), (1, 8 | 16 | 24 | 32) | (3, 32 | 64))
            || !(1..=2).contains(&channels)
            || !(8000..=192000).contains(&rate)
            || stride != channels * (bits / 8)
            || u32at(f, 8) != rate * stride
            || !data.len().is_multiple_of(stride)
        {
            return Err(
                "expected complete mono or stereo PCM8/16/24/32 or float32/64 WAV at 8–192 kHz"
                    .into(),
            );
        }
        let total_frames = data.len() / stride;
        if graph && total_frames > (3 * (MAX_FRAMES / RATE)).saturating_mul(rate) {
            return Err("sample exceeds 3 hours".into());
        }
        let (start, end) = range.map_or((0, total_frames), |s| (s.start, s.end));
        if start >= end || end > total_frames {
            return Err("invalid native source range".into());
        }
        let data = &data[start * stride..end * stride];
        let native_frames = end - start;
        let frames = scaled(native_frames, rate, RATE);
        if frames == 0 || frames > max || native_frames > max * 2 {
            return Err("source frame budget exceeded or duration below one frame".into());
        }
        let mut marks = Marks {
            markers: cue
                .into_iter()
                .map(|(id, frame)| Marker {
                    frame,
                    name: labels.remove(&id).unwrap_or_else(|| format!("cue-{id}")),
                })
                .collect(),
            loops,
        };
        marks.validate(total_frames)?;
        if native_frames != total_frames {
            marks = marks.slice(start, end);
        }
        if frames != native_frames {
            marks = marks.scale(native_frames, frames);
        }
        Ok(Self {
            data,
            channels,
            rate,
            bits,
            float,
            total_frames,
            native_frames,
            frames,
            marks,
        })
    }

    pub fn decode(&self) -> Result<Clip> {
        let w = self.bits / 8;
        let read = |v: &[u8]| -> f32 {
            match (self.float, self.bits) {
                (false, 8) => (v[0] as f32 - 128.) * (1. / 128.),
                (false, 16) => i16::from_le_bytes([v[0], v[1]]) as f32 * (1. / 32768.),
                (false, 24) => {
                    i32::from_le_bytes([0, v[0], v[1], v[2]]) as f32 * (1. / 2147483648.)
                }
                (false, 32) => {
                    i32::from_le_bytes([v[0], v[1], v[2], v[3]]) as f32 * (1. / 2147483648.)
                }
                (true, 32) => f32::from_le_bytes([v[0], v[1], v[2], v[3]]),
                _ => f64::from_le_bytes([v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]]) as f32,
            }
        };
        let mut data = Vec::with_capacity(self.native_frames);
        for chunk in self.data.chunks_exact(self.channels * w) {
            let left = read(chunk);
            let right = if self.channels == 1 {
                left
            } else {
                read(&chunk[w..])
            };
            if !left.is_finite() || !right.is_finite() || left.abs() > 32. || right.abs() > 32. {
                return Err("invalid or excessive WAV float sample".into());
            }
            data.push([left, right]);
        }
        if self.native_frames != self.frames {
            data = warp::resample(&data, self.frames);
        }
        Ok(Clip::new(data, self.marks.clone()))
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Bake {
    pub peak: f32,
    pub clipped: usize,
}

/// The statistics and images describe the exact delivered samples. Rounding
/// is symmetric with ties away from zero. Values inside the working graph
/// have floating point headroom and are only saturated at this boundary.
pub fn quantize(clip: &mut Clip) -> Bake {
    let mut bake = Bake::default();
    for frame in &mut clip.data {
        for sample in frame {
            bake.peak = bake.peak.max(sample.abs());
            let code = (*sample * 32768.).round();
            if !(-32768.0..=32767.0).contains(&code) {
                bake.clipped += 1;
            }
            *sample = code.clamp(-32768., 32767.) * (1. / 32768.);
        }
    }
    bake
}

fn word(dst: &mut Vec<u8>, value: usize) {
    dst.extend_from_slice(&(value as u32).to_le_bytes());
}

fn chunk(dst: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    dst.extend_from_slice(tag);
    word(dst, payload.len());
    dst.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        dst.push(0);
    }
}

/// Write samples previously rounded by `quantize`. The data chunk is kept
/// first after fmt so readers that stop at PCM can play the result.
pub fn encode(clip: &Clip) -> Vec<u8> {
    let mut extra = vec![];
    if !clip.marks.markers.is_empty() {
        let mut cues = vec![];
        let mut labels = b"adtl".to_vec();
        word(&mut cues, clip.marks.markers.len());
        for (i, m) in clip.marks.markers.iter().enumerate() {
            word(&mut cues, i + 1);
            word(&mut cues, m.frame);
            cues.extend_from_slice(b"data");
            word(&mut cues, 0);
            word(&mut cues, 0);
            word(&mut cues, m.frame);
            let mut label = vec![];
            word(&mut label, i + 1);
            label.extend_from_slice(m.name.as_bytes());
            label.push(0);
            chunk(&mut labels, b"labl", &label);
        }
        chunk(&mut extra, b"cue ", &cues);
        chunk(&mut extra, b"LIST", &labels);
    }
    if !clip.marks.loops.is_empty() {
        let mut smpl = vec![];
        for v in [
            0,
            0,
            1_000_000_000 / RATE,
            60,
            0,
            0,
            0,
            clip.marks.loops.len(),
            0,
        ] {
            word(&mut smpl, v);
        }
        for l in &clip.marks.loops {
            // A zero identifier means there is no associated cue point.
            for v in [0, 0, l.start, l.end - 1, 0, 0] {
                word(&mut smpl, v);
            }
        }
        chunk(&mut extra, b"smpl", &smpl);
    }
    let n = 4 * clip.len();
    let mut out = Vec::with_capacity(44 + n + extra.len());
    out.extend_from_slice(b"RIFF");
    word(&mut out, 36 + n + extra.len());
    out.extend_from_slice(b"WAVEfmt ");
    word(&mut out, 16);
    word(&mut out, 1 + (2 << 16));
    word(&mut out, RATE);
    word(&mut out, RATE * 4);
    word(&mut out, 4 + (16 << 16));
    out.extend_from_slice(b"data");
    word(&mut out, n);
    for f in &clip.data {
        for s in f {
            out.extend_from_slice(&((*s * 32768.) as i16).to_le_bytes());
        }
    }
    out.extend_from_slice(&extra);
    out
}
