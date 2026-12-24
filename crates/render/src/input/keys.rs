//! Resolve at press time. Each key or pointer keeps its source until that
//! trigger or one of its required modifiers is released. Never press the
//! unmodified action merely because the player let go of a modifier.
use super::{Binding, Modifiers, PlayerInput};
use world::controls::Chord;

#[derive(Clone, Debug)]
pub(super) struct KeyMap {
    entries: Vec<(usize, Chord)>,
    used: Modifiers,
}
impl KeyMap {
    pub(super) fn new(bindings: &[Binding]) -> Self {
        let mut entries = vec![];
        let mut used = Modifiers::default();
        for (index, binding) in bindings.iter().enumerate() {
            for chord in binding.keys.iter().filter_map(|code| Chord::parse(code).ok()) {
                used = used.union(chord.required);
                entries.push((index, chord));
            }
        }
        Self { entries, used }
    }
    fn matching(&self, held: Modifiers, accepts: impl Fn(&Chord) -> bool) -> Option<(usize, Modifiers)> {
        self.entries
            .iter()
            .filter(|(_, c)| held.contains(c.required) && accepts(c))
            .map(|(index, c)| (*index, c.required))
            .max_by_key(|(_, required)| required.count())
    }
    fn key(&self, code: &str, held: Modifiers) -> Option<(usize, Modifiers)> {
        let modifier = Modifiers::code(code);
        self.matching(held, |c| match (modifier, c.modifier) {
            (Some(actual), Some(expected)) => actual.contains(expected),
            (None, None) => c.mouse.is_none() && c.key == code && held.permits_key(c.required),
            _ => false,
        })
    }
}

impl PlayerInput {
    pub fn clear_queue(&mut self) {
        self.queue.clear();
        self.modifiers = Modifiers::default();
        self.clear_capture();
    }
    pub fn modifiers(&self, flags: Modifiers) -> Modifiers {
        self.modifiers.union(flags)
    }
    pub fn bound(&self, code: &str) -> bool {
        self.bound_with(code, self.modifiers)
    }
    pub fn bound_with(&self, code: &str, held: Modifiers) -> bool {
        let keys = &self.controls.keys;
        keys.key(code, held).is_some() || Modifiers::code(code).is_some_and(|m| keys.used.overlaps(m))
    }
    pub fn key(&mut self, code: &str, down: bool) {
        self.key_with(code, down, self.modifiers);
    }
    pub fn key_with(&mut self, code: &str, down: bool, held: Modifiers) {
        let source = format!("key{code}");
        if !down {
            self.queue.release(&source);
            if let Some(modifier) = Modifiers::code(code) {
                self.modifiers = self.modifiers.without(modifier);
                self.queue.release_modifier(modifier, self.modifiers);
            }
            return;
        }
        self.hub.set_aside();
        if let Some(modifier) = Modifiers::code(code) {
            self.modifiers = self.modifiers.union(modifier);
        }
        if let Some((index, required)) = self.controls.keys.key(code, held) {
            self.queue.set_with(&source, &self.controls.bindings[index], true, required);
        }
    }
    /// A mouse button, or the same button of another pointer named by its id.
    pub fn button(&mut self, button: i64, pointer: Option<&str>, down: bool) {
        self.button_with(button, pointer, down, self.modifiers);
    }
    pub fn button_with(&mut self, button: i64, pointer: Option<&str>, down: bool, held: Modifiers) {
        let Ok(button) = u32::try_from(button) else { return };
        let source = pointer.map_or_else(|| format!("mouse{button}"), |id| format!("point{id}-{button}"));
        if !down {
            self.queue.release(&source);
            return;
        }
        self.hub.set_aside();
        let matching = self.controls.keys.matching(held, |c| c.mouse == Some(button));
        if let Some((index, required)) = matching {
            self.queue.set_with(&source, &self.controls.bindings[index], true, required);
            // A free pointer waits for UI hit testing. Its modifier may
            // already have come up before the unclaimed press arrives.
            if required.lost(held.physical(), self.modifiers) {
                self.queue.release(&source);
            }
        } else if let Some(binding) = self.controls.bindings.iter().find(|b| b.mouse == Some(button)) {
            self.queue.set(&source, binding, true);
        }
    }

    pub fn clear_capture(&mut self) {
        self.capture = Modifiers::default();
    }
    /// A tapped modifier binds that physical side. Wait for the trigger of
    /// a chord so pressing its first modifier does not finish the rebind.
    pub fn capture_key(&mut self, code: &str, down: bool, flags: Modifiers) -> Option<String> {
        if let Some(modifier) = Modifiers::code(code) {
            if down {
                self.capture = self.capture.union(modifier);
                return None;
            }
            if !self.capture.contains(modifier) {
                return None;
            }
            self.capture = self.capture.without(modifier);
            return (self.capture.count() == 0).then(|| modifier.prefix(""));
        }
        if !down {
            return None;
        }
        let modifiers = self.capture.union(flags).families();
        self.clear_capture();
        Some(if matches!(code, "Escape" | "Backspace") { code.to_string() } else { modifiers.prefix(code) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Moment, Order};
    use serde_json::{Value, json};

    fn player(actions: Value, order: Order) -> PlayerInput {
        let mut p = PlayerInput::new(order);
        let src = json!({"actions":actions});
        p.bind(&world::controls::resolve(&src, &Value::Null).unwrap());
        p
    }
    fn tick(p: &mut PlayerInput) -> Value {
        let sample = p.sample(Moment { playing: true, focused: true, ..Moment::default() });
        p.commit();
        Value::Object(sample.values)
    }

    #[test]
    fn either_side_holds_an_action_and_shift_keeps_movement_working() {
        for order in [Order::Index, Order::Arrival] {
            for name in ["Control", "Shift", "Alt", "Meta"] {
                let mut p = player(json!([{"id":"held","key":name}]), order);
                let [left, right] = ["Left", "Right"].map(|s| format!("{name}{s}"));
                assert!(p.bound(&left) && p.bound(&right));
                p.key(&left, true);
                p.key(&right, true);
                assert_eq!(tick(&mut p), json!({"held":1.}));
                p.key(&left, false);
                assert_eq!(tick(&mut p), json!({"held":1.}));
                if name == "Shift" {
                    p.key("KeyW", true);
                    assert_eq!(tick(&mut p), json!({"held":1.,"moveY":1.}));
                    p.key("KeyW", false);
                }
                p.key(&right, false);
                assert_eq!(tick(&mut p), json!({}));
                p.key(&right, true);
                p.reset();
                assert_eq!(tick(&mut p), json!({}));
                assert_eq!(p.modifiers(Modifiers::default()), Modifiers::default());
            }
        }
    }

    #[test]
    fn key_chords_are_specific_and_release_by_original_source() {
        let mut p = player(
            json!([
                {"id":"plain","key":"KeyK"},
                {"id":"copy","key":"Control+KeyK"},
                {"id":"paste","key":"Control+ShiftRight+KeyK"},
                {"id":"toggle","key":"Meta+KeyJ"}
            ]),
            Order::Index,
        );
        assert!(p.bound("ControlRight"));
        p.key("ControlRight", true);
        p.key("ShiftRight", true);
        p.key("KeyK", true);
        assert_eq!(tick(&mut p), json!({"paste":1.}));
        p.key("ShiftRight", false);
        assert_eq!(tick(&mut p), json!({}));
        p.key("KeyK", false);
        p.key("KeyK", true);
        assert_eq!(tick(&mut p), json!({"copy":1.}));
        p.key("KeyK", false);
        p.key("ControlRight", false);
        p.key("MetaLeft", true);
        assert!(!p.bound("KeyK"));
        p.key("KeyJ", true);
        assert_eq!(tick(&mut p), json!({"toggle":1.}));
        // macOS can omit keyup for the letter while Command is held.
        p.key("MetaLeft", false);
        assert_eq!(tick(&mut p), json!({}));
        p.key("KeyK", true);
        p.key("ControlLeft", true);
        p.key("KeyK", false);
        assert_eq!(tick(&mut p), json!({"plain":1.}));
        assert_eq!(tick(&mut p), json!({}));
    }

    #[test]
    fn option_click_respects_sides_multiple_pointers_and_delayed_ui_feedback() {
        let mut p = player(
            json!([
                {"id":"primary","key":null,"mouse":0},
                {"id":"alternate","key":"Option+Mouse0"},
                {"id":"special","key":"Shift+AltRight+Mouse0"},
                {"id":"side","key":"AltLeft+Mouse3"}
            ]),
            Order::Arrival,
        );
        p.button(0, None, true);
        assert_eq!(tick(&mut p), json!({"primary":1.}));
        p.key("AltLeft", true);
        p.key("AltRight", true);
        p.button(0, Some("2"), true);
        p.button(3, None, true);
        assert_eq!(tick(&mut p), json!({"primary":1.,"alternate":1.,"side":1.}));
        p.key("AltLeft", false);
        p.button(0, None, false);
        assert_eq!(tick(&mut p), json!({"alternate":1.}));
        p.key("ShiftLeft", true);
        p.button(0, None, true);
        assert_eq!(tick(&mut p), json!({"special":1.,"alternate":1.}));
        p.key("AltRight", false);
        assert_eq!(tick(&mut p), json!({}));
        p.button(0, None, false);
        p.button(0, Some("2"), false);
        p.key("ShiftLeft", false);
        p.key("AltLeft", true);
        let at_press = p.modifiers(Modifiers::default());
        p.key("AltLeft", false);
        p.button_with(0, None, true, at_press);
        assert_eq!(tick(&mut p), json!({"alternate":1.}));
        assert_eq!(tick(&mut p), json!({}));
        // An event can identify Option even if no physical side is known.
        p.button_with(0, None, true, Modifiers::flags(false, false, true, false));
        assert_eq!(tick(&mut p), json!({"alternate":1.}));
        p.key("AltLeft", false);
        assert_eq!(tick(&mut p), json!({}));
        // Shift was held before focus returned. The observed AltRight
        // press must not cause a synthetic release of that unknown side.
        p.key("AltRight", true);
        let mixed = p.modifiers(Modifiers::flags(true, false, true, false));
        p.button_with(0, None, true, mixed);
        assert_eq!(tick(&mut p), json!({"special":1.}));
        assert_eq!(tick(&mut p), json!({"special":1.}));
        p.key("ShiftRight", false);
        assert_eq!(tick(&mut p), json!({}));
    }

    #[test]
    fn capture_waits_for_a_key_click_or_modifier_release() {
        let mut p = PlayerInput::new(Order::Arrival);
        let none = Modifiers::default();
        assert_eq!(p.capture_key("AltRight", true, none), None);
        assert_eq!(p.capture_key("AltRight", false, none).as_deref(), Some("AltRight"));
        p.capture_key("MetaLeft", true, none);
        p.capture_key("ShiftRight", true, none);
        assert_eq!(p.capture_key("KeyB", true, none).as_deref(), Some("Shift+Meta+KeyB"));
        assert_eq!(p.capture_key("MetaLeft", false, none), None);
        p.capture_key("AltLeft", true, none);
        assert_eq!(p.capture_key("Mouse0", true, none).as_deref(), Some("Alt+Mouse0"));
        p.capture_key("ShiftLeft", true, none);
        assert_eq!(p.capture_key("Escape", true, none).as_deref(), Some("Escape"));
        p.capture_key("ControlLeft", true, none);
        p.reset();
        assert_eq!(p.capture_key("ControlLeft", false, none), None);
        assert_eq!(p.capture_key("KeyI", true, none).as_deref(), Some("KeyI"));
    }
}
