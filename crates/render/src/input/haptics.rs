//! The game's rumble requests. They are cues for the present moment only: a
//! replay, a seek, a restore or a late batch must never shake a controller.
use super::pads::LOCAL_SEATS;
use serde_json::{Value, json};
use std::collections::VecDeque;

/// A cue older than this many ticks is dropped.
const LATE_TICKS: f64 = 12.;
/// How many cues are remembered, so a repeated batch plays once.
const SEEN: usize = 256;

/// One accepted request.
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    /// One local seat, or all of them.
    pub seat: Option<usize>,
    pub strong: f64,
    pub weak: f64,
    pub ticks: f64,
    /// The request as the game sent it.
    pub detail: Value,
}
impl Cue {
    fn read(detail: &Value) -> Option<Cue> {
        let detail = match detail {
            Value::String(text) => serde_json::from_str(text).ok()?,
            other => other.clone(),
        };
        let ticks = detail.as_object()?.get("ticks")?.as_f64()?;
        let seat = match detail.get("seat") {
            Some(seat) => Some(seat.as_u64().map(|s| s as usize).filter(|s| *s < LOCAL_SEATS)?),
            None => None,
        };
        if detail.get("hand").is_some_and(|hand| !matches!(hand.as_str(), Some("left" | "right" | "both"))) {
            return None;
        }
        let level = |name: &str| detail[name].as_f64().unwrap_or(0.);
        Some(Cue { seat, strong: level("strong"), weak: level("weak"), ticks, detail })
    }
}

pub struct Haptics {
    pub enabled: bool,
    seen: VecDeque<String>,
    delivered: u32,
    late: u32,
    muted: u32,
    invalid: u32,
    last: Value,
}
impl Default for Haptics {
    fn default() -> Self {
        Self { enabled: true, seen: VecDeque::new(), delivered: 0, late: 0, muted: 0, invalid: 0, last: Value::Null }
    }
}
impl Haptics {
    /// The cues among these events that should play now. `all` marks a batch
    /// that rebuilds the past, and `live` is false when nothing may shake.
    pub fn accept(&mut self, events: &[Value], tick: f64, live: bool, all: bool) -> Vec<Cue> {
        let mut cues = vec![];
        for (i, e) in events.iter().enumerate().filter(|(_, e)| e["kind"] == "haptic") {
            let id = e["id"].as_str().map_or_else(
                || format!("{}/{i}/{}", e["tick"], e["detail"].as_str().map_or_else(|| e["detail"].to_string(), String::from)),
                String::from,
            );
            if self.seen.contains(&id) {
                continue;
            }
            if self.seen.len() >= SEEN {
                self.seen.pop_front();
            }
            self.seen.push_back(id);
            if all || !live || !self.enabled {
                self.muted += 1;
            } else if !e["tick"].as_f64().is_some_and(|at| tick - at <= LATE_TICKS) {
                self.late += 1;
            } else if let Some(cue) = Cue::read(&e["detail"]) {
                self.delivered += 1;
                let mut last = json!({"tick":e["tick"]});
                if let (Some(last), Some(detail)) = (last.as_object_mut(), cue.detail.as_object()) {
                    last.extend(detail.clone());
                }
                self.last = last;
                cues.push(cue);
            } else {
                self.invalid += 1;
            }
        }
        cues
    }
    /// How many devices the last accepted cue reached.
    pub fn reached(&mut self, count: u32) {
        self.last["reached"] = json!(count);
    }
    pub fn inspect(&self) -> Value {
        json!({"enabled":self.enabled,"delivered":self.delivered,"late":self.late,"muted":self.muted,"invalid":self.invalid,"last":self.last})
    }
}
