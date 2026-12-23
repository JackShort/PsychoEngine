//! The player's messages. They go to standard error, which a game started
//! from Explorer or the Dock does not have, so its host can keep them for a
//! crash report as well.
use std::{io::Write, sync::OnceLock};

/// Where a host keeps what it may need to explain a crash.
pub struct Keep {
    /// Each message, in order.
    pub line: fn(&str),
    /// The graphics card, its backend and driver, each time one is chosen.
    pub card: fn(&str),
}
static KEEP: OnceLock<Keep> = OnceLock::new();

/// Hear everything from now on. Only the first caller is heard.
pub fn keep(keep: Keep) {
    let _ = KEEP.set(keep);
}
/// Tell whoever listens. Unlike `eprintln!` this goes on when the reader of
/// standard error has gone.
pub fn say(text: &str) {
    if let Some(keep) = KEEP.get() {
        (keep.line)(text);
    }
    let _ = writeln!(std::io::stderr(), "{text}");
}
pub(crate) fn card(info: &wgpu::AdapterInfo) {
    if let Some(keep) = KEEP.get() {
        let driver = [&info.driver, &info.driver_info].map(|s| s.trim()).into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        (keep.card)(&format!("{}, {:?}, driver {}", info.name.trim(), info.backend, if driver.is_empty() { "unknown" } else { &driver }));
    }
}
