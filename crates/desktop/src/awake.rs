//! Keeps the display on for a player who touches no key or mouse, and macOS from napping a game someone is
//! waiting on.
//!
//! Systems turn the display off when no key or mouse was used for a while. They do not count controllers,
//! nor somebody who watches. [`Screen`] says when the game stands in for a key press. Each time only starts
//! the system's own timer again, so there is nothing to give back when the game pauses, hides or fails.
//!
//! App Nap throttles the processor, disk and timers of an app whose window
//! nobody can see, about 30 seconds after launch or later. A napped game
//! takes seconds per frame, loads for minutes and is slow to save and exit.
//! AppKit decides this by its own rules, and no window event reports it.
//!
//! Apple's answer is a process activity held while there is work the user
//! asked for. A game hidden behind other windows is paused, so it gives the
//! activity back and may nap.
//!
//! It takes two options together, which Apple names `UserInteractive`. On
//! macOS 27 `UserInitiated` alone still suppresses the processor and disk,
//! and `LatencyCritical` alone still lowers the priority and slows timers.
//! Either way the game crawls. An idle Mac may still sleep.
//! [`Awake`] does nothing on other systems.
use std::time::{Duration, Instant};

/// How often the timer starts again. The shortest one that Windows offers is a minute.
const AGAIN: Duration = Duration::from_secs(30);
/// Play without any input can be a film. After this long the player has gone away.
const GONE: Duration = Duration::from_secs(30 * 60);

/// Whether somebody looks at the game.
pub struct Screen {
    /// The last key, pointer or controller input.
    used: Instant,
    pad: Option<Instant>,
    touched: Option<Instant>,
    /// How often the game stood in for a key press.
    pub count: u32,
}
impl Screen {
    pub fn new(now: Instant) -> Self {
        Self { used: now, pad: None, touched: None, count: 0 }
    }
    pub fn used(&mut self, now: Instant, pad: bool) {
        self.used = now;
        if pad {
            self.pad = Some(now);
        }
    }
    /// Whether the display should stay on, for a game in the foreground in this `phase`.
    pub fn watched(&self, now: Instant, phase: &str) -> bool {
        let since = |at: Instant| now.saturating_duration_since(at);
        // A replay ends by itself.
        phase == "replay" || phase == "playing" && since(self.used) < GONE || self.pad.is_some_and(|at| since(at) < AGAIN)
    }
    /// Whether a watched game has to stand in for a key press again.
    pub fn due(&mut self, now: Instant) -> bool {
        let due = self.touched.is_none_or(|at| now.saturating_duration_since(at) >= AGAIN);
        if due {
            self.touched = Some(now);
            self.count += 1;
        }
        due
    }
}

/// Start the system's idle timer again, as a key press does. Returns whether the system took it.
#[cfg(windows)]
pub fn touch() -> bool {
    use windows_sys::Win32::System::Power::{ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    // SAFETY: Without ES_CONTINUOUS this changes no state that lasts.
    unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) != 0 }
}
#[cfg(target_os = "macos")]
pub fn touch() -> bool {
    use objc2_foundation::{NSString, ns_string};
    use std::sync::atomic::{AtomicU32, Ordering};
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionDeclareUserActivity(name: *const NSString, kind: u32, id: *mut u32) -> i32;
    }
    // The system wants the number that it gave the last time.
    static ID: AtomicU32 = AtomicU32::new(0);
    let mut id = ID.load(Ordering::SeqCst);
    // SAFETY: A CFString may be passed as an NSString. Kind 0 is a user at this computer.
    let result = unsafe { IOPMAssertionDeclareUserActivity(ns_string!("Playing with a controller"), 0, &mut id) };
    ID.store(id, Ordering::SeqCst);
    result == 0
}
/// Linux desktops have no common call for this.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn touch() -> bool {
    false
}

/// Whether the work now under way must run at full speed.
pub fn needed(scripted: bool, hidden: bool, loading: bool) -> bool {
    // A script waits on every frame wherever its window is. Loading is worth
    // finishing while the player looks at something else.
    scripted || !hidden || loading
}

#[derive(Default)]
pub struct Awake {
    #[cfg(target_os = "macos")]
    activity: Option<objc2::rc::Retained<objc2::runtime::NSObject>>,
}
#[cfg(target_os = "macos")]
impl Awake {
    pub fn set(&mut self, awake: bool) {
        use objc2_foundation::{ns_string, NSActivityOptions, NSProcessInfo};
        if awake == self.activity.is_some() {
            return;
        }
        let process = NSProcessInfo::processInfo();
        if awake {
            let options = NSActivityOptions::NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityOptions::NSActivityLatencyCritical;
            // SAFETY: a documented call with a valid option and reason.
            self.activity = Some(unsafe { process.beginActivityWithOptions_reason(options, ns_string!("Running the game")) });
        } else if let Some(activity) = self.activity.take() {
            // SAFETY: the token came from the call above and is ended once.
            unsafe { process.endActivity(&activity) };
        }
    }
    #[cfg(test)]
    fn held(&self) -> bool {
        self.activity.is_some()
    }
}
#[cfg(not(target_os = "macos"))]
impl Awake {
    pub fn set(&mut self, _: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_display_stays_on_for_a_controller_and_for_a_film() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut screen = Screen::new(start);
        // A menu that nobody touches lets the display go dark, and so does one with a mouse, which the
        // system counts itself.
        assert!(!screen.watched(at(1), "menu"));
        screen.used(at(2), false);
        assert!(!screen.watched(at(2), "menu") && !screen.watched(at(2), "paused"));
        screen.used(at(5), true);
        assert!(screen.watched(at(20), "menu") && !screen.watched(at(40), "menu"));
        // A film of half an hour, and a player who has gone.
        assert!(screen.watched(at(5 + 29 * 60), "playing") && !screen.watched(at(5 + 31 * 60), "playing"));
        assert!(screen.watched(at(5 + 31 * 60), "replay"));
        let touches = (0..=120).filter(|s| screen.due(at(*s))).count();
        assert_eq!((touches, screen.count), (5, 5));
    }
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn the_system_takes_the_touch() {
        assert!(touch() && touch());
    }
    #[test]
    fn only_a_settled_hidden_game_may_nap() {
        assert!(needed(false, false, false));
        assert!(needed(false, true, true));
        assert!(!needed(false, true, false));
        assert!(needed(true, true, false));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn the_activity_begins_and_ends_once() {
        let mut awake = Awake::default();
        for on in [true, true, false, false, true] {
            awake.set(on);
            assert_eq!(awake.held(), on);
        }
    }
}
