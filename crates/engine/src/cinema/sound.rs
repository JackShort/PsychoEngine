//! Re-clock sustained sources using exactly the same take clock as the camera.
//! Controls are recorded once per simulation tick. Cuts only select intervals.
//! During a dissolve the dominant listener owns one copy of each sound.
use super::*;

const OUTPUT: f64 = 48000.;
const TICK: f64 = OUTPUT / world::HZ as f64;
// Same leading guard as tests/runtime/cinema-mix.mjs. Align playback-rate automation
// to Web Audio's k-rate control blocks even when the cut is between blocks.
const GUARD: u64 = 432;
const QUANTUM: u64 = 128;

pub(super) fn schedule(
    seq: &Sequence,
    windows: &[(&Shot, u32, u32)],
    input: &[Event],
    output: &mut Vec<Value>,
) -> Result<()> {
    let commands = input
        .iter()
        .filter_map(|e| e.data.get("cursor").map(|c| (e.tick, c.clone())));
    let spans = world::audio::sound_spans(commands).map_err(anyhow::Error::msg)?;
    if spans.is_empty() {
        return Ok(());
    }
    let mut keys_left = 524288usize;
    for &(shot, left, right) in windows {
        if shot.mute_events {
            continue;
        }
        let from = shot.time(seq, f64::from(left));
        let to = shot.time(seq, f64::from(right));
        let frame_step = seq.ticks(1.) * TICK;
        let take = |sample: u64| {
            shot.time(
                seq,
                (sample as f64 / frame_step).clamp(f64::from(left), f64::from(right)),
            )
        };
        let point =
            |tick: f64| -> u64 { (shot.event_time(seq, tick) * TICK + 1e-7).floor() as u64 };
        for span in &spans {
            let row = &span.cursor;
            let at = from.max(f64::from(row.tick));
            if at >= to {
                continue;
            }
            let Some(source) = span.source_at(at) else {
                continue;
            };
            let sample = if at == from {
                seq.sample(left)
            } else {
                point(at)
            };
            let until = if span.until >= to {
                seq.sample(right)
            } else {
                point(span.until)
            };
            if sample >= until {
                continue;
            }
            let mut packet = json!({
                "id":format!("sound-{left}-{}-{}",row.generation,row.revision),
                "cue":row.cue,"sample":sample,"untilSample":until,
                "tick":row.tick,"takeTick":at,"shot":shot.id,"cursor":row.snapshot(),
                "sourceRateFactor":row.rate
            });
            let whole = source.floor();
            let fraction = source - whole;
            let cursor = &mut packet["cursor"];
            cursor["sourceSample"] = json!(whole as u32);
            cursor["sourceFraction"] = json!(fraction);
            cursor["sampleRemainder"] =
                json!((fraction * f64::from(world::audio::FRACTIONS)).floor() as u32);
            if shot.tracks.contains_key("speed") {
                // Derive each block's *average* speed from exact integrated
                // endpoints, avoiding accumulated drift under cubic retimes.
                let mut previous = sample;
                let mut rates = vec![];
                while previous < until {
                    let next = (previous + QUANTUM - (previous + GUARD) % QUANTUM).min(until);
                    let speed = (take(next) - take(previous)) * TICK / (next - previous) as f64;
                    let pitch = (row.rate * speed).max(f64::EPSILON);
                    if previous == sample {
                        cursor["rate"] = json!(pitch)
                    } else {
                        keys_left = keys_left
                            .checked_sub(1)
                            .context("too many sound retime blocks")?;
                        rates.push(pitch);
                    }
                    previous = next;
                }
                packet["rates"] = json!(rates);
            } else {
                cursor["rate"] = json!(row.rate * shot.speed);
            }
            ensure!(output.len() < 16384, "mix exceeds offline voice budget");
            output.push(packet);
        }
    }
    Ok(())
}
