//! The web adapters supply synchronous key/value IO. A binary sidecar is an
//! optional browser cache. Its absence never prevents a replay from opening.
use crate::{
    progress_book::Progress,
    save_book::{JournalStore, STATE_LIMIT, Saves, valid_slot},
};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[derive(Clone)]
    pub type JournalDisk;
    #[wasm_bindgen(method, js_name = read)]
    fn read_key(this: &JournalDisk, key: &str) -> Option<String>;
    #[wasm_bindgen(method, js_name = write)]
    fn write_key(this: &JournalDisk, key: &str, text: &str) -> bool;
    #[wasm_bindgen(method, js_name = list)]
    fn list_keys(this: &JournalDisk, prefix: &str) -> String;
}

impl JournalStore for JournalDisk {
    const LIMIT: usize = 128 * 1024 * 1024;
    const BROWSER: bool = true;

    fn get(&self, key: &str) -> Option<String> {
        self.read_key(key)
    }
    fn set(&self, key: &str, text: &str) -> std::io::Result<()> {
        if self.write_key(key, text) { Ok(()) } else { Err(std::io::ErrorKind::Other.into()) }
    }
    fn keys(&self, prefix: &str) -> Vec<String> {
        serde_json::from_str(&self.list_keys(prefix)).unwrap_or_default()
    }
}

fn read(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

fn document(value: Option<Value>) -> String {
    value.unwrap_or(Value::Null).to_string()
}

#[wasm_bindgen]
pub struct SaveBook(Saves<JournalDisk>);

#[wasm_bindgen]
impl SaveBook {
    #[wasm_bindgen(constructor)]
    pub fn new(game: &str, build: &str, simulation: &str, disk: JournalDisk) -> Self {
        Self(Saves::new(game, build, simulation, disk))
    }
    pub fn prefix(&self) -> String {
        self.0.prefix().into()
    }
    pub fn open(&self, slot: &str) -> String {
        document(self.0.open(slot))
    }
    pub fn openable(&self, slot: &str) -> String {
        document(self.0.openable(slot))
    }
    pub fn commit(&mut self, slot: &str, data: &str) -> Result<String, JsError> {
        self.0.commit(slot, &read(data)).map(|v| v.to_string()).map_err(|s| JsError::new(&s))
    }
    pub fn refuse(&mut self, slot: &str, item: &str) {
        self.0.refuse(slot, &read(item));
    }
    pub fn others(&self) -> String {
        json!(self.0.others()).to_string()
    }
    pub fn recording(&self, slot: &str) -> Result<String, JsError> {
        self.0.recording(slot).map_err(|s| JsError::new(&s))
    }
    pub fn import_recording(&self, text: &str) -> Result<String, JsError> {
        self.0.import_recording(text).map(|v| v.to_string()).map_err(|s| JsError::new(&s))
    }
    pub fn state_key(&self, slot: &str, index: f64, other: bool) -> Option<String> {
        (!other && (index == 0.0 || index == 1.0) && valid_slot(slot)).then(|| format!("{}{index}.{slot}", self.0.prefix()))
    }
    pub fn keep_state(&self, bytes: f64) -> bool {
        bytes >= 0.0 && bytes < STATE_LIMIT as f64
    }
    pub fn timeout_ms(&self) -> f64 {
        1000.0
    }
}

/// Report a failed named save as an error without changing the player’s last local save.
#[wasm_bindgen]
pub fn pe_save_status(previous: &str, slot: &str, latest: &str) -> String {
    let status = read(latest);
    let mut out = read(previous);
    crate::save_book::tell_save(&mut out, slot, Ok(&status));
    out.to_string()
}

#[wasm_bindgen]
pub struct ProgressBook(Progress<JournalDisk>);

#[wasm_bindgen]
impl ProgressBook {
    #[wasm_bindgen(constructor)]
    pub fn new(game: &str, build: &str, disk: JournalDisk) -> Self {
        Self(Progress::new(game, build, disk))
    }
    pub fn offer(&mut self, resumed: bool) -> String {
        document(self.0.offer(resumed))
    }
    pub fn begin(&mut self) -> String {
        document(self.0.begin())
    }
    pub fn store(&mut self, text: &str) -> String {
        document(self.0.store(&read(text)))
    }
    pub fn status(&self) -> String {
        self.0.status.to_string()
    }
    pub fn offered(&self) -> f64 {
        self.0.offered() as f64
    }
}

/// Queue at most the most recent document. A foreign replay never receives
/// progress from this player, even when writes from the previous run arrive
/// between starting the replay and the worker acknowledging it.
#[wasm_bindgen]
pub struct WriteSchedule {
    every: f64,
    last: Option<f64>,
    next: bool,
    foreign: bool,
}

#[wasm_bindgen]
impl WriteSchedule {
    #[wasm_bindgen(constructor)]
    pub fn new(every: f64) -> Self {
        Self { every, last: None, next: false, foreign: false }
    }
    pub fn start(&mut self, foreign: bool) -> bool {
        self.next = foreign;
        !foreign
    }
    pub fn begun(&mut self) -> bool {
        self.foreign = self.next;
        !self.foreign
    }
    pub fn failed(&mut self) {
        self.next = self.foreign;
    }
    /// Negative discards, zero flushes now, positive arms a platform timer.
    pub fn wait(&self, now: f64) -> f64 {
        if self.foreign {
            return -1.0;
        }
        self.last.map_or(0.0, |t| (t + self.every - now).max(0.0))
    }
    pub fn flushed(&mut self, now: f64) {
        self.last = Some(now);
    }
}

/// The page retains opaque message payloads. The book chooses which request
/// owns those payloads, dismisses duplicate presses and ignores stale replies.
#[wasm_bindgen]
#[derive(Default)]
pub struct OpeningBook {
    count: u32,
    request: u32,
    mode: String,
    slot: String,
    external: bool,
    model: Option<Value>,
}

#[wasm_bindgen]
impl OpeningBook {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }
    pub fn begin(&mut self, mode: &str, slot: &str, external: bool) -> u32 {
        if self.request != 0 && !external && !self.external && self.mode == mode && self.slot == slot {
            return 0;
        }
        self.count = self.count.wrapping_add(1).max(1);
        self.request = self.count;
        self.mode = mode.into();
        self.slot = slot.into();
        self.external = external;
        self.model = None;
        self.request
    }
    pub fn told(&mut self, request: u32, tick: f64, ticks: f64) -> bool {
        if request == 0 || request != self.request {
            return false;
        }
        self.model = Some(json!({"kind":self.mode,"slot":self.slot,"tick":tick,"ticks":ticks}));
        true
    }
    pub fn end(&mut self, request: u32) -> bool {
        if request == 0 || request != self.request {
            return false;
        }
        self.request = 0;
        self.model = None;
        true
    }
    pub fn model(&self) -> String {
        document(self.model.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_load_messages_and_progress_never_cross_replays() {
        let mut loads = OpeningBook::new();
        let first = loads.begin("load", "home", false);
        assert_eq!(loads.begin("load", "home", false), 0);
        let second = loads.begin("load", "home", true);
        assert_ne!(first, second);
        assert!(!loads.told(first, 24.0, 600.0));
        assert!(!loads.end(first));
        assert!(loads.end(second));
        let mut schedule = WriteSchedule::new(1000.0);
        assert_eq!(schedule.wait(10.0), 0.0);
        schedule.flushed(10.0);
        assert_eq!(schedule.wait(14.0), 996.0);
        assert!(!schedule.start(true));
        assert_eq!(schedule.wait(1012.0), 0.0);
        assert!(!schedule.begun());
        assert!(schedule.wait(2012.0) < 0.0);
        assert!(schedule.start(false));
        schedule.failed();
        assert!(!schedule.begun());
    }
}
