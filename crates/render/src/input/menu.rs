use serde_json::{Map, Value, json};

/// The key that carries the interface's `send` records to a tick.
const RECORDS: &str = "uiEvents";

/// What the game's own interface asked of the next tick: one-shot actions
/// from `emit` and records from `send`. They wait until a tick takes them.
///
/// A run boundary (start, restore, or any phase that is not play) calls
/// `clear`. A device reset (lost focus, a new modal, start or resume) calls
/// `reset`, which drops the actions and keeps the records.
#[derive(Default)]
pub struct MenuQueue {
    pending: Map<String, Value>,
    count: usize,
}
impl MenuQueue {
    pub fn input(&mut self, name: &str, value: Value) {
        self.pending.insert(name.into(), value);
        self.count += 1;
    }
    pub fn event(&mut self, event: Value) {
        if let Some(list) = self.pending.entry(RECORDS).or_insert_with(|| json!([])).as_array_mut() {
            list.push(event);
        }
        self.count += 1;
    }
    pub fn clear(&mut self) {
        self.pending.clear();
        self.count = 0;
    }
    pub fn reset(&mut self) {
        self.pending.retain(|name, _| name == RECORDS);
        self.count = self.pending.get(RECORDS).and_then(Value::as_array).map_or(0, Vec::len);
    }
    /// The one-tick pulse to offer with the next frame of play. It stays
    /// queued until the tick commits, and then the caller clears it.
    pub fn offer(&self) -> Option<&Map<String, Value>> {
        (self.count > 0).then_some(&self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(queue: &MenuQueue) -> Value {
        queue.offer().cloned().map_or(Value::Null, Value::Object)
    }

    #[test]
    fn records_survive_a_device_reset_and_actions_do_not() {
        let mut queue = MenuQueue::default();
        assert_eq!(offered(&queue), Value::Null);
        queue.input("fire", json!(1));
        queue.event(json!({"kind":"apply"}));
        queue.event(json!({"kind":"settings"}));
        assert_eq!(offered(&queue), json!({"fire":1,"uiEvents":[{"kind":"apply"},{"kind":"settings"}]}));
        // Focus loss, a modal and resume can all reset before one tick runs.
        queue.reset();
        queue.reset();
        assert_eq!(offered(&queue), json!({"uiEvents":[{"kind":"apply"},{"kind":"settings"}]}));
        // An offer repeats until its tick commits.
        assert_eq!(offered(&queue), offered(&queue));
        queue.clear();
        assert_eq!(offered(&queue), Value::Null);
    }

    #[test]
    fn a_run_boundary_drops_everything_and_later_records_wait() {
        let mut queue = MenuQueue::default();
        queue.event(json!({"kind":"old"}));
        queue.clear();
        queue.reset();
        queue.event(json!({"kind":"start"}));
        // Entering play resets devices again before the first tick.
        queue.reset();
        assert_eq!(offered(&queue), json!({"uiEvents":[{"kind":"start"}]}));
        queue.input("fire", json!(1));
        queue.input("fire", json!(0));
        queue.clear();
        queue.input("fire", json!(1));
        queue.reset();
        assert_eq!(offered(&queue), Value::Null);
    }
}
