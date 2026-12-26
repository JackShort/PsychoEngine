//! Who hears that the system broke off work of the graphics card.
//!
//! The renderer notices it, and tests have to be told. They can't know each
//! other: no game holds the crate that gives tests their turn at the card.
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering::Relaxed},
};

static LISTENS: AtomicBool = AtomicBool::new(false);
static HEARS: Mutex<Option<fn(&str)>> = Mutex::new(None);

/// From now on this program opens its devices so that it notices lost work.
/// A program that keeps what the card draws or counts calls this before it opens
/// one. A game that somebody plays does not.
pub fn listen() {
    LISTENS.store(true, Relaxed);
}
pub fn listens() -> bool {
    LISTENS.load(Relaxed)
}
/// Listen, and hear the name of the thread that opened the device each time it loses work.
pub fn hear(who: fn(&str)) {
    listen();
    *HEARS.lock().unwrap_or_else(|e| e.into_inner()) = Some(who);
}
pub fn tell(thread: &str) {
    let hears = *HEARS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hears) = hears {
        hears(thread);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_listens_only_when_it_asks_to() {
        assert!(!listens());
        listen();
        assert!(listens());
    }
}
