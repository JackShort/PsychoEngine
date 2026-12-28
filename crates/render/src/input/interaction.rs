//! Input, menu and camera decisions shared by the native and browser shells.
//! Trusted gestures and the resulting platform operations stay with the host.
use serde_json::{Value, json};

/// Commands handed to the UI keep room for the release after a stream of motion.
#[repr(u8)]
pub enum QueueAction {
    Push,
    Ignore,
    DiscardFirst,
    ReplaceLast,
}

pub fn queue_action(length: usize, motion: bool, same_pointer: bool) -> QueueAction {
    if length >= 100 {
        if motion {
            QueueAction::Ignore
        } else {
            QueueAction::DiscardFirst
        }
    } else if motion && same_pointer {
        QueueAction::ReplaceLast
    } else {
        QueueAction::Push
    }
}

#[derive(Default)]
pub struct Presses(Option<(f64, [f64; 2], i64, u8)>);

impl Presses {
    /// A second or third press in place selects the word or line.
    pub fn next(&mut self, time: f64, x: f64, y: f64, button: i64) -> u8 {
        let count = match self.0 {
            Some((last, [px, py], prev, count))
                if time - last < 450. && prev == button && (x - px).hypot(y - py) < 6. =>
            {
                count % 3 + 1
            }
            _ => 1,
        };
        self.0 = Some((time, [x, y], button, count));
        count
    }
}

/// The interface reads Control as "by word", or "whole document" at Home
/// and End. On a Mac Option is the word key and Command selects an edge.
pub fn editor_key(code: &str, ctrl: bool, alt: bool, meta: bool) -> Option<(&str, bool)> {
    let chord = ctrl || meta;
    let movement = matches!(
        code,
        "ArrowLeft"
            | "ArrowRight"
            | "ArrowUp"
            | "ArrowDown"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
            | "Backspace"
            | "Delete"
    );
    if !(movement || (chord && (code == "Enter" || (code == "KeyA" && !alt)))) {
        return None;
    }
    Some(match (meta, code) {
        (true, "ArrowLeft") => ("Home", false),
        (true, "ArrowRight") => ("End", false),
        (true, "ArrowUp") => ("Home", true),
        (true, "ArrowDown") => ("End", true),
        _ => (code, chord || alt),
    })
}

pub fn popup(code: &str, ctrl: bool, alt: bool, meta: bool, editing: bool) -> bool {
    alt && !meta && !ctrl && !editing && matches!(code, "ArrowDown" | "ArrowUp")
}

pub fn transition(
    command: &str,
    phase: &str,
    previous: &str,
    replay_pending: bool,
) -> Option<&'static str> {
    match (command, phase) {
        ("pause", "playing" | "replay") => Some("paused"),
        ("resume", "paused") if previous == "replay" && replay_pending => Some("replay"),
        ("resume", "paused") => Some("playing"),
        _ => None,
    }
}

pub fn speed(rate: f64) -> f64 {
    if rate == 0. || !rate.is_finite() {
        1.
    } else {
        rate.clamp(0.1, 16.)
    }
}

/// Presentation cameras cannot change an authoritative game camera or its
/// recording. Validate the entire lens before replacing a view. Keep the
/// authored values for the UI instead of rounding a second time.
pub fn presentation_lens(source: &Value) -> Option<Value> {
    let mut selected = json!({"focus":0, "roll":0});
    for field in [
        "eye",
        "target",
        "fov",
        "focus",
        "roll",
        "up",
        "probeTarget",
        "grade",
        "optics",
        "nearMeters",
        "farMeters",
        "arm",
        "viewmodelFov",
        "viewmodelNearMeters",
        "viewmodel",
    ] {
        if let Some(value) = source.get(field) {
            if field != "arm" || !(value.is_null() || value == false) {
                selected[field] = value.clone();
            }
        }
    }
    let lens: world::Lens = serde_json::from_value(selected.clone()).ok()?;
    lens.validate().ok()?;
    Some(selected)
}
