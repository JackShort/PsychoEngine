//! What readers of a world worked out from it and leave for the next one.
use super::Physics;
use std::any::Any;
use std::sync::{Arc, Mutex};

type Note = Arc<dyn Any + Send + Sync>;

/// One note of every type. They are no part of the state: no digest, save or comparison has them.
/// A copy of a world takes its notes along, and from there on each has its own. So the versions of a
/// shape in a note always mean what they mean in the world that has it.
#[derive(Default)]
pub(super) struct Notes(Mutex<Vec<Note>>);

impl Clone for Notes {
    fn clone(&self) -> Self {
        Self(Mutex::new(self.0.lock().map(|v| v.clone()).unwrap_or_default()))
    }
}
impl std::fmt::Debug for Notes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Notes")
    }
}

impl Physics {
    /// What a reader left with `leave_note`. Another reader that does the same work can take it from
    /// here, if it finds that it would start from the same.
    pub fn note<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        let notes = self.0.notes.0.lock().ok()?;
        notes.iter().find_map(|n| n.clone().downcast().ok())
    }
    /// Leave a result for other readers of this world, in the place of the last one of its type.
    pub fn leave_note<T: Any + Send + Sync>(&self, note: Arc<T>) {
        if let Ok(mut notes) = self.0.notes.0.lock() {
            notes.retain(|n| !n.is::<T>());
            notes.push(note);
        }
    }
}
