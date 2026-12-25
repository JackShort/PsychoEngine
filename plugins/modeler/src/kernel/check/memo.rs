//! Measurements kept between checks. After an edit most parts sit where they
//! did, and what was measured of them still holds. Each result is kept under
//! everything it depends on, so a check gives the same answer with or without.
use std::{
    any::Any,
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Checks after which an unused result is forgotten.
const KEPT: u32 = 6;
type Known = HashMap<[u8; 32], (Arc<dyn Any + Send + Sync>, u32)>;

#[derive(Default)]
pub struct Cache {
    known: Mutex<Known>,
    round: u32,
}
impl Cache {
    /// Start a check, and forget what the last few did not use.
    pub(super) fn turn(&mut self) {
        self.round += 1;
        let round = self.round;
        self.known.get_mut().unwrap_or_else(|e| e.into_inner()).retain(|_, (_, used)| *used + KEPT > round);
    }
    /// The result kept for `parts` of a key, or a new one. `what` names the
    /// measurement and so its type.
    pub(super) fn get<T: Clone + Send + Sync + 'static>(&self, what: &'static str, parts: &[&[u8]], make: impl FnOnce() -> T) -> T {
        let mut h = blake3::Hasher::new_derive_key(what);
        for p in parts {
            h.update(&(p.len() as u64).to_le_bytes());
            h.update(p);
        }
        let key = *h.finalize().as_bytes();
        let lock = || self.known.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((kept, used)) = lock().get_mut(&key)
            && let Some(kept) = kept.downcast_ref::<T>()
        {
            *used = self.round;
            return kept.clone();
        }
        let out = make();
        lock().insert(key, (Arc::new(out.clone()), self.round));
        out
    }
}
