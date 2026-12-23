//! Cloth, hair, ribbons and droplets depend on where they have been, and so do
//! plugins that simulate on the GPU, such as fire and rough seas. A frame needs
//! the ticks before it. This names those ticks from the shot and the frame
//! alone. A frame rendered by itself, after a resume or within the whole film
//! gets the same ones.
use super::*;
use clock::Director;
use timeline::Shot;
use std::collections::HashMap;

/// Ticks from rest before a shot. Measured on a walking, turning and running
/// actor, against a simulation from tick 0: after 180 ticks a cape, a flag in
/// the wind and a 3 m banner differ by 1.5 mm on average, and more ticks do not
/// bring them closer. Hair of 0.6 m is at 5 mm after 180 ticks, 2.3 after 360
/// and 1.3 after 480. A few strands decide late on which side of a shoulder
/// they fall.
const LEAD: u32 = 480;
/// A longer shot starts again from rest, out of sight, after this many ticks.
/// This bounds the work for a single late frame.
const STRETCH: u32 = 1800;

/// The first tick to simulate for `earliest`, in a shot that shows `first` as
/// its earliest tick and a level entered at `entered`.
fn start(first: u32, earliest: u32, entered: u32) -> u32 {
    let stretch = earliest.saturating_sub(first) / STRETCH * STRETCH;
    (first + stretch).saturating_sub(LEAD).max(entered)
}

/// The ticks that a worker has been told about, up to the next one of each run.
#[derive(Default)]
pub(super) struct Told(HashMap<(usize, u32), u32>);

impl Told {
    pub fn clear(&mut self) {
        self.0.clear();
    }
    /// Add to `message`, which draws `frame`, the ticks that lead to it. `shot`
    /// is the one that a message without shot names shows.
    pub fn attach(&mut self, d: &Director, shot: &Shot, frame: u32, message: &mut Value) -> Result<()> {
        let mut ends = Vec::<(&Shot, u32)>::new();
        {
            let samples = message["samples"].as_array().into_iter().flatten();
            let single = ["previous", "sample", "camera"].into_iter().filter_map(|k| message.get(k));
            for row in samples.chain(single) {
                let Some(tick) = row["tick"].as_u64() else { continue };
                let shown = row["shot"].as_str()
                    .and_then(|id| d.seq.shots.iter().find(|s| s.id == id))
                    .unwrap_or(shot);
                match ends.iter_mut().find(|(s, _)| s.id == shown.id) {
                    Some((_, end)) => *end = (*end).max(tick as u32),
                    None => ends.push((shown, tick as u32)),
                }
            }
        }
        let mut leads = vec![];
        for (shot, end) in ends {
            let index = d.seq.shots.iter().position(|s| s.id == shot.id).context("unknown film shot")?;
            let limit = d.take.recording.ticks as f64;
            let tick = |t: f64| t.clamp(0., limit).ceil() as u32;
            let at = |f: f64| tick(shot.time(d.seq, f));
            let first = shot.history_keys().into_iter().map(at).min().unwrap_or(0);
            // From the previous frame, for motion, to the next, for reverse shots.
            let near = f64::from(frame);
            let bounds = shot.range.map(f64::from);
            let earliest = [near - 0.5, near, near + 1., near + 1.5]
                .map(|f| at(f.clamp(bounds[0], bounds[1])))
                .into_iter().min().unwrap_or(0).min(end);
            let entered = d.take.levels.entry(end).map_or(0, |v| v.tick);
            let from = start(first, earliest, entered);
            let next = self.0.entry((index, from)).or_insert(from);
            let rows = (*next..end).map(|t| self::row(d, index, t)).collect::<Result<Vec<_>>>()?;
            leads.push(json!({"shot":shot.id,"run":[index,from],"first":*next,"rows":rows}));
            *next = (*next).max(end);
        }
        message["leads"] = json!(leads);
        Ok(())
    }
}

struct Span {
    shot: usize,
    frames: [f64; 2],
    times: [f64; 2],
}
impl Span {
    fn distance(&self, t: f64) -> f64 {
        let [a, b] = self.times;
        (t - t.clamp(a.min(b), a.max(b))).abs()
    }
    fn frame(&self, seq: &Sequence, t: f64) -> f64 {
        let [a, b] = self.times;
        let [mut lo, mut hi] = self.frames;
        if a == b || (t - a) * (b - a) <= 0. {
            return lo - 0.5;
        }
        if (t - b) * (b - a) >= 0. {
            return hi - 0.5;
        }
        let shot = &seq.shots[self.shot];
        for _ in 0..54 {
            let mid = (lo + hi) * 0.5;
            if (shot.time(seq, mid) < t) == (a < b) {
                lo = mid
            } else {
                hi = mid
            }
        }
        (lo + hi) * 0.5 - 0.5
    }
}

fn spans(seq: &Sequence) -> Vec<Span> {
    let mut spans = vec![];
    for (shot, s) in seq.shots.iter().enumerate() {
        for pair in s.history_keys().windows(2) {
            let frames = [pair[0], pair[1]];
            spans.push(Span {
                shot,
                frames,
                times: frames.map(|v| s.time(seq, v)),
            });
        }
    }
    spans
}

/// The frame at which a shot shows the take's time `t`, on its first visit. Its
/// ends hold.
fn visit(seq: &Sequence, shot: usize, t: f64) -> f64 {
    let spans = spans(seq).into_iter().filter(|s| s.shot == shot);
    spans.min_by(|a, b| a.distance(t).total_cmp(&b.distance(t))).map_or(0., |s| s.frame(seq, t))
}

/// One tick with the directed poses, weather and camera that the shot has then.
/// Before and after the shot, its first or last frame holds.
fn row(d: &Director, index: usize, tick: u32) -> Result<Value> {
    let shot = &d.seq.shots[index];
    let frame = visit(d.seq, index, f64::from(tick));
    let mut row = match d.history_camera(shot, frame, tick) {
        Ok(camera) => camera.central(),
        // What the shot follows may not exist yet. Nothing is directed then.
        Err(_) => {
            let mut row = d.camera(shot, f64::from(shot.range[0]))?.central();
            row["tick"] = json!(tick);
            row["camera"]["alpha"] = json!(1.);
            row["camera"]["seconds"] = json!(f64::from(tick) / f64::from(world::HZ));
            row["camera"].as_object_mut().unwrap().remove("filmActors");
            if let Some(entry) = d.take.levels.entry(tick) {
                row["level"] = json!(entry.level);
                row["levelSince"] = json!(entry.tick);
            }
            row
        }
    };
    // Nothing is lit or drawn on the way.
    let camera = row["camera"].as_object_mut().unwrap();
    camera.remove("filmLights");
    camera.remove("filmParams");
    let fields = row.as_object_mut().unwrap();
    fields.remove("reset");
    fields.remove("weight");
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sequence(options: Value) -> Sequence {
        let mut shot = json!({"id":"test","range":[0,6]});
        shot.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        serde_json::from_value(json!({"version":1,"fps":[60,1],"shots":[shot]})).unwrap()
    }
    #[test]
    fn reverse_held_and_ramped_visits() {
        let seq = sequence(json!({"speed":-1,"startTick":6}));
        let list = spans(&seq);
        assert_eq!(list[0].frame(&seq, 6.), -0.5);
        assert!((list[0].frame(&seq, 2.) - 3.5).abs() < 1e-9);
        assert_eq!(list[0].frame(&seq, -1.), 5.5);
        let seq = sequence(json!({"speed":0,"startTick":2}));
        assert_eq!(spans(&seq)[0].frame(&seq, 2.), -0.5);
        let seq = sequence(
            json!({"tracks":{"speed":{"keys":[{"frame":0,"value":1.},{"frame":6,"value":-1.}]}}}),
        );
        let list = spans(&seq);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].distance(1.), 0.);
        assert_eq!(list[1].distance(1.), 0.);
        assert!(list[0].frame(&seq, 1.) < list[1].frame(&seq, 1.));
    }    #[test]
    fn a_run_depends_on_the_shot_and_the_frame_alone() {
        // Every frame of a shot of ordinary length shares one run.
        assert_eq!(start(2000, 2000, 0), 1520);
        assert_eq!(start(2000, 3799, 0), 1520);
        // A long shot starts again, and never needs more than both together.
        assert_eq!(start(2000, 3800, 0), 3320);
        assert!((0..20_000).all(|t| 2000 + t - start(2000, 2000 + t, 0) < LEAD + STRETCH));
        // Neither the recording nor the level goes back further.
        assert_eq!(start(100, 130, 0), 0);
        assert_eq!(start(2000, 2100, 1900), 1900);
        // An exposure opens a little before its shot.
        assert_eq!(start(2000, 1999, 0), 1520);
    }
}
