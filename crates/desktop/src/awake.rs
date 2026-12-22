//! Keeps macOS from napping a game someone is waiting on.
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
//! This does nothing on other systems.

/// Whether the work now under way must run at full speed.
pub fn needed(scripted: bool, hidden: bool, phase: &str) -> bool {
    // A script waits on every frame wherever its window is. Loading is worth
    // finishing while the player looks at something else.
    scripted || !hidden || phase == "loading"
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
    fn only_a_settled_hidden_game_may_nap() {
        assert!(needed(false, false, "playing"));
        assert!(needed(false, true, "loading"));
        assert!(!needed(false, true, "paused"));
        assert!(!needed(false, true, "menu"));
        assert!(needed(true, true, "paused"));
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
