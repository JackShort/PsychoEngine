//! The page's face of the input rules, used by `web/input.mjs`. The page has
//! its own instance of the player module, so these calls never wait for the
//! worker that runs the game. Structured values cross as JSON.
use super::{ActionQueue, Binding, Controls, Levels, Modifiers, Moment, Motion, Order, Pad, PlayerInput, Pulse, queue::Change};
use crate::{JsResult, err};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

fn parse(text: &str) -> JsResult<Value> {
    serde_json::from_str(text).map_err(err)
}
/// The compatibility shell has its own legacy defaults. Check and name
/// each key with the very same parser as a new game's binding plan.
#[wasm_bindgen(js_name = bindingCode)]
pub fn binding_code(code: &str) -> Option<String> {
    world::controls::Chord::parse(code).ok().map(|c| c.name())
}
#[wasm_bindgen(js_name = bindingSlots)]
pub fn binding_slots(code: &str) -> Vec<String> {
    world::controls::Chord::parse(code).map(|c| c.slots()).unwrap_or_default()
}
fn read_levels(text: &str) -> JsResult<Levels> {
    let list: serde_json::Map<String, Value> = serde_json::from_str(text).map_err(err)?;
    Ok(list.into_iter().map(|(name, v)| (name, v.as_f64().unwrap_or(0.))).collect())
}

/// The family of a controller by the browser's name for it, and the names of
/// its buttons, as JSON.
#[wasm_bindgen(js_name = buttonNames)]
pub fn button_names(id: &str) -> String {
    super::Family::of(id).describe().to_string()
}
/// A stick or on-screen joystick without its dead zone, as `[x, y]`.
#[wasm_bindgen]
pub fn radial(x: f64, y: f64, deadzone: f64) -> Vec<f64> {
    let (x, y) = super::radial(x, y, deadzone);
    vec![x, y]
}
/// A rumble request as motor levels and milliseconds: `[strong, weak, ms]`.
#[wasm_bindgen(js_name = rumbleEffect)]
pub fn rumble_effect(strong: f64, weak: f64, ticks: f64) -> Vec<f64> {
    let Pulse { strong, weak, ms, .. } = Pulse::new(0, strong, weak, ticks);
    vec![strong, weak, f64::from(ms)]
}

#[wasm_bindgen]
pub struct InputRules {
    input: PlayerInput,
    surface: super::surface::Surface,
    /// Controllers read for the next poll.
    pads: Vec<Pad>,
}
#[wasm_bindgen]
impl InputRules {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self { input: PlayerInput::new(Order::Arrival), surface: Default::default(), pads: vec![] }
    }
    /// Decide whether to coalesce motion without serializing a DOM event.
    #[wasm_bindgen(js_name = queueAction)]
    pub fn queue_action(&self, length: u32, motion: bool, same_pointer: bool) -> u8 {
        super::interaction::queue_action(length as usize, motion, same_pointer) as u8
    }
    #[wasm_bindgen(js_name = surfaceIntent)]
    pub fn surface_intent(&mut self, payload: &str) -> JsResult<String> {
        Ok(self.surface.request(&mut self.input, &parse(payload)?).to_string())
    }
    /// Take the game's controls, set up its local seats and reset. True means
    /// the seats changed, so running rumble must stop.
    pub fn bind(&mut self, mapping: &str) -> JsResult<bool> {
        self.input.bind(&parse(mapping)?);
        Ok(self.input.hub.take_rumble().stop)
    }
    /// Take the game's controls for one seat, keeping what is held.
    pub fn controls(&mut self, mapping: &str) -> JsResult<()> {
        self.input.controls = Controls::read(&parse(mapping)?);
        Ok(())
    }
    /// Drop device state and one-shot actions, but keep the interface's
    /// queued records. A run boundary calls `clearMenu` first.
    pub fn reset(&mut self) {
        self.input.reset();
    }

    pub fn bound(&self, code: &str) -> bool {
        self.input.bound(code)
    }
    /// Take a snapshot before asynchronous UI routing, including which
    /// side is held when a physical modifier press was seen.
    pub fn modifiers(&self, shift: bool, control: bool, alt: bool, meta: bool) -> u16 {
        self.input.modifiers(Modifiers::flags(shift, control, alt, meta)).bits()
    }
    #[wasm_bindgen(js_name = boundWith)]
    pub fn bound_with(&self, code: &str, modifiers: u16) -> bool {
        self.input.bound_with(code, Modifiers::from_bits(modifiers))
    }
    #[wasm_bindgen(js_name = keyWith)]
    pub fn key_with(&mut self, code: &str, down: bool, modifiers: u16) {
        self.input.key_with(code, down, Modifiers::from_bits(modifiers));
    }
    #[wasm_bindgen(js_name = buttonWith)]
    pub fn button_with(&mut self, button: i32, pointer: Option<String>, down: bool, modifiers: u16) {
        self.input.button_with(i64::from(button), pointer.as_deref(), down, Modifiers::from_bits(modifiers));
    }
    #[wasm_bindgen(js_name = captureKey)]
    pub fn capture_key(&mut self, code: &str, down: bool, modifiers: u16) -> Option<String> {
        self.input.capture_key(code, down, Modifiers::from_bits(modifiers))
    }
    #[wasm_bindgen(js_name = clearCapture)]
    pub fn clear_capture(&mut self) {
        self.input.clear_capture();
    }
    pub fn key(&mut self, code: &str, down: bool) {
        self.input.key(code, down);
    }
    /// A mouse button, or the same button of the pointer with this id.
    pub fn button(&mut self, button: i32, pointer: Option<String>, down: bool) {
        self.input.button(i64::from(button), pointer.as_deref(), down);
    }
    pub fn axis(&mut self, name: &str, level: f64) {
        self.input.axis(name, level);
    }
    pub fn look(&mut self, dx: f64, dy: f64, locked: bool) {
        self.input.look(dx, dy, if locked { Motion::Captured } else { Motion::Pointer }, locked);
    }
    /// A finger landed, on a control of the interface or not.
    pub fn land(&mut self, id: i32, x: f64, y: f64, control: bool) {
        self.input.fingers.land(i64::from(id), [x, y], control);
    }
    pub fn slide(&mut self, id: i32, x: f64, y: f64, playing: bool, locked: bool) {
        self.input.slide(i64::from(id), [x, y], playing, locked);
    }
    pub fn lift(&mut self, id: i32) {
        self.input.fingers.lift(i64::from(id));
    }
    #[wasm_bindgen(js_name = inspectFingers)]
    pub fn inspect_fingers(&self) -> String {
        self.input.fingers.inspect().to_string()
    }

    // The queue on its own, for devices that the page maps itself.
    pub fn set(&mut self, source: &str, id: &str, reference: &str, sign: f64, action: bool, down: bool) {
        let binding = Binding { id: id.into(), reference: reference.into(), sign, action, ..Binding::default() };
        self.input.queue.set(source, &binding, down);
    }
    /// The binding that a source holds, as JSON.
    pub fn source(&self, source: &str) -> Option<String> {
        let b = self.input.queue.source(source)?;
        Some(json!({"id":b.id,"ref":b.reference,"sign":b.sign,"action":b.action}).to_string())
    }
    pub fn sources(&self) -> Vec<String> {
        self.input.queue.sources().map(String::from).collect()
    }
    #[wasm_bindgen(js_name = clearQueue)]
    pub fn clear_queue(&mut self) {
        self.input.clear_queue();
    }
    /// Add these analog levels, as JSON, to what the queue holds.
    #[wasm_bindgen(js_name = sampleQueue)]
    pub fn sample_queue(&mut self, analog: &str) -> JsResult<String> {
        Ok(Value::Object(self.input.queue.sample(read_levels(analog)?, Order::Arrival)).to_string())
    }
    #[wasm_bindgen(getter)]
    pub fn dropped(&self) -> u32 {
        self.input.queue.dropped
    }
    /// Sources pressed or released since the last call, as JSON, or nothing.
    pub fn changes(&mut self) -> Option<String> {
        let list = ActionQueue::take_changes(&mut self.input.queue);
        let row = |c: Change| json!([c.source, c.binding, c.action, c.down, c.value]);
        (!list.is_empty()).then(|| Value::Array(list.into_iter().map(row).collect()).to_string())
    }

    /// Read one controller for the next `poll`.
    pub fn pad(&mut self, index: usize, id: String, buttons: Vec<f64>, x: f64, y: f64, look_x: f64, look_y: f64, rumble: bool) {
        self.pads.push(Pad { index, id, buttons, axes: [x, y, look_x, look_y], rumble, family: None });
    }
    /// Apply the controllers read since the last poll. The rest are gone.
    /// Returns the keys they send to the interface.
    pub fn poll(&mut self, menu: bool) -> Option<Vec<String>> {
        let pads = std::mem::take(&mut self.pads);
        let keys = self.input.poll(&pads, menu);
        (!keys.is_empty()).then(|| keys.into_iter().map(String::from).collect())
    }
    /// The last poll's analog levels as JSON.
    pub fn levels(&mut self) -> String {
        Value::Object(self.input.levels().iter().map(|(n, v)| (n.into(), json!(v))).collect()).to_string()
    }
    /// Raise an analog level for a device that only the page can read.
    pub fn raise(&mut self, name: &str, value: f64) {
        self.input.levels().raise(name, value);
    }
    /// Whether somebody played with the controller that has gone.
    #[wasm_bindgen(js_name = dropPad)]
    pub fn drop_pad(&mut self, index: usize) -> bool {
        self.input.hub.drop_pad(index, &mut self.input.queue)
    }
    #[wasm_bindgen(js_name = resetPads)]
    pub fn reset_pads(&mut self) {
        self.input.hub.reset();
    }
    #[wasm_bindgen(getter)]
    pub fn connected(&self) -> bool {
        self.input.hub.connected()
    }
    /// The controller used last and its button names as JSON, or `null`.
    pub fn controller(&self) -> String {
        self.input.hub.controller().to_string()
    }
    #[wasm_bindgen(js_name = inspectPads)]
    pub fn inspect_pads(&self) -> String {
        self.input.hub.inspect().to_string()
    }

    /// Stamp an intra-tick fraction (`[0.0, 1.0]`) onto the next pressed action, or clear with null/undefined.
    #[wasm_bindgen(js_name = setSubtick)]
    pub fn set_subtick(&mut self, fraction: Option<f64>) {
        self.input.set_subtick(fraction);
    }
    /// Input for the next frame as `{"values", "pulse"}`, or nothing at rest.
    pub fn sample(&mut self, playing: bool, menu: bool, focused: bool, locked: bool, captured: bool) -> Option<String> {
        let sample = self.input.sample(Moment { playing, menu, focused, locked, captured });
        if sample.values.is_empty() && sample.pulse.is_none() {
            return None;
        }
        let mut out = json!({"values":sample.values});
        if let Some(pulse) = sample.pulse {
            out["pulse"] = Value::Object(pulse);
        }
        Some(out.to_string())
    }
    /// Resolved presentation-only look preview config as JSON, or nothing when disabled.
    #[wasm_bindgen(js_name = lookPreviewConfig)]
    pub fn look_preview_config(&self) -> Option<String> {
        let cfg = self.input.controls.look_preview?;
        Some(json!({
            "yawRad": cfg.yaw_rad,
            "pitchRad": cfg.pitch_rad,
            "maxPitchDeg": cfg.max_pitch_deg,
            "viewmodel": cfg.viewmodel,
        }).to_string())
    }
    /// Uncommitted normalized look displacement `[lookDX, lookDY]` for presentation preview.
    #[wasm_bindgen(js_name = lookPreviewDelta)]
    pub fn look_preview_delta(&self, captured: bool) -> Vec<f64> {
        let [dx, dy] = self.input.look_preview_delta(captured);
        vec![dx, dy]
    }
    /// A tick used the last sample.
    pub fn commit(&mut self) {
        self.input.commit();
    }

    #[wasm_bindgen(js_name = menuInput)]
    pub fn menu_input(&mut self, name: &str, value: &str) -> JsResult<()> {
        self.input.menu.input(name, parse(value)?);
        Ok(())
    }
    #[wasm_bindgen(js_name = menuEvent)]
    pub fn menu_event(&mut self, event: &str) -> JsResult<()> {
        self.input.menu.event(parse(event)?);
        Ok(())
    }
    #[wasm_bindgen(js_name = clearMenu)]
    pub fn clear_menu(&mut self) {
        self.input.menu.clear();
    }

    /// The rumble cues, as JSON, among these events that should play now.
    #[wasm_bindgen(js_name = acceptHaptics)]
    pub fn accept_haptics(&mut self, events: &str, tick: f64, live: bool, all: bool) -> JsResult<String> {
        let events: Vec<Value> = serde_json::from_str(events).map_err(err)?;
        let cues = self.input.haptics.accept(&events, tick, live, all);
        Ok(Value::Array(cues.into_iter().map(|cue| cue.detail).collect()).to_string())
    }
    /// How many devices the last accepted cue reached.
    #[wasm_bindgen(js_name = hapticsReached)]
    pub fn haptics_reached(&mut self, count: u32) {
        self.input.haptics.reached(count);
    }
    #[wasm_bindgen(js_name = inspectHaptics)]
    pub fn inspect_haptics(&self) -> String {
        self.input.haptics.inspect().to_string()
    }
    /// Effects to play, as `index, strong, weak, ms` for each controller of
    /// the seat, or of every seat.
    pub fn rumble(&mut self, seat: Option<u32>, strong: f64, weak: f64, ticks: f64) -> Vec<f64> {
        self.input.hub.rumble(seat.map(|s| s as usize), strong, weak, ticks);
        let pulses = self.input.hub.take_rumble().pulses;
        pulses.into_iter().flat_map(|p| [p.index as f64, p.strong, p.weak, f64::from(p.ms)]).collect()
    }
    /// A controller refused an effect that `rumble` returned.
    #[wasm_bindgen(js_name = rumbleRefused)]
    pub fn rumble_refused(&mut self) {
        self.input.hub.refused();
    }
}
