//! Animation events. Named markers fire on the tick whose clock interval
//! contains them, with the exact position inside that tick. Intervals are
//! half open in playback direction, so a marker on a tick boundary or a loop
//! seam fires once. Only the destination state fires, as with plain clips.
use super::*;

pub const MAX_EVENT_CLIPS: usize = 1024;
pub const MAX_CLIP_EVENTS: usize = 512;
/// Events one actor can report in a tick, earliest first.
pub const MAX_FIRED: usize = 512;

/// A marker authored on the graph, added to those imported with the clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipEvent {
    pub name: String,
    /// Seconds from the start of the clip.
    pub time: f32,
}

/// Which children of a blend tree fire their markers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventMode {
    /// The child with the largest share, and the first of equals.
    #[default]
    Dominant,
    /// Every child with a share. Gameplay filters by the reported weight.
    All,
    None,
}
impl EventMode {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::Dominant
    }
}

/// One marker crossing, reported for a single tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fired {
    pub name: String,
    pub state: String,
    pub clip: String,
    /// The marker's time on its clip, in seconds.
    pub time: f32,
    /// Position inside the tick, above 0 and up to 1. The marker passed at
    /// `tick - 1 + at` ticks. A marker met on entering a state reports 1.
    pub at: f32,
    /// The clip's share of the pose at the end of the tick.
    pub weight: f32,
}

pub(super) fn validate(events: &BTreeMap<String, Vec<ClipEvent>>, clips: &[&str]) -> Result<()> {
    if events.len() > MAX_EVENT_CLIPS {
        return Err(format!("expected events on at most {MAX_EVENT_CLIPS} clips"));
    }
    for (clip, list) in events {
        if !clips.contains(&clip.as_str()) {
            return Err(format!("events.{clip}: no state plays this clip"));
        }
        if list.len() > MAX_CLIP_EVENTS
            || list
                .iter()
                .any(|e| !crate::valid_id(&e.name) || !(0.0..=86_400.).contains(&e.time))
        {
            return Err(format!(
                "events.{clip}: expected at most {MAX_CLIP_EVENTS} events with stable names and times in seconds from 0"
            ));
        }
    }
    Ok(())
}

/// Call `hit` with the position inside the tick of every pass over `time`
/// while a clip played from `from` to `to`. A looping interval is unwrapped:
/// `to` exceeds the clip length when the tick crossed the seam.
pub(super) fn crossings(
    time: f64,
    from: f64,
    to: f64,
    period: f64,
    looping: bool,
    entered: bool,
    mut hit: impl FnMut(f32),
) {
    if entered {
        if time == from {
            hit(1.);
        }
        return;
    }
    if to <= from {
        return;
    }
    let at = |instant: f64| ((instant - from) / (to - from)) as f32;
    if !looping || period <= 0. {
        if from < time && time <= to {
            hit(at(time));
        }
        return;
    }
    // The first repeat strictly after the start of the interval.
    let first = (((from - time) / period).floor() + 1.).max(0.);
    for k in 0..MAX_FIRED {
        let instant = time + (first + k as f64) * period;
        if instant > to {
            break;
        }
        hit(at(instant));
    }
}
