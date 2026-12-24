//! Closing a game: who is asked, how long that may take, and that saves are written first.
//!
//! The window's close button, Alt+F4 and Command+Q ask the game through `u.game.quit.requested`. Its
//! interface can keep the window with `command("quit",{hold:true})`, to show a question for example. An
//! interface that does not say so in the frame that first shows the request lets the game close. So does a
//! second request. The game's own `command("quit")` and the end of the session are not asked about.
use serde_json::{Value, json};
use std::{
    sync::mpsc::{RecvTimeoutError, sync_channel},
    time::{Duration, Instant},
};

/// How long the interface has to see the request, if no frame can be drawn. A slow frame can take a second.
const ANSWER: Duration = Duration::from_secs(3);
/// How long the last saves may take. A drive that does not answer must not keep the program.
const WRITE: Duration = Duration::from_secs(10);
/// How long the libraries have to end by themselves after that.
const LEAVE: Duration = Duration::from_secs(4);

#[derive(Default)]
pub struct Closing {
    /// When somebody asked to close the game.
    asked: Option<Instant>,
    /// The game shows a question and will answer it.
    held: bool,
    decided: bool,
}
impl Closing {
    /// The player wants to close the window. `can_ask` is false where no interface could answer.
    pub fn request(&mut self, now: Instant, can_ask: bool) {
        if self.asked.is_some() || !can_ask {
            self.decided = true;
        }
        self.asked.get_or_insert(now);
    }
    /// The game's `quit` command.
    pub fn command(&mut self, data: &Value) {
        if self.decided {
            return;
        }
        if data["cancel"] == true {
            (self.asked, self.held) = (None, false);
        } else if data["hold"] == true {
            // The view that shows the question says this again in the frame that answers it.
            self.held = self.asked.is_some();
        } else {
            self.decided = true;
        }
    }
    pub fn requested(&self) -> bool {
        self.asked.is_some()
    }
    /// The interface has run with the request in its model, and its commands were followed.
    pub fn seen(&mut self) {
        self.decided |= self.waiting();
    }
    /// Whether the game still has to say what it wants.
    pub fn waiting(&self) -> bool {
        self.asked.is_some() && !self.held
    }
    /// No interface runs while the window is hidden.
    pub fn hidden(&mut self) {
        self.seen();
    }
    pub fn due(&self, now: Instant) -> bool {
        self.decided || self.waiting() && self.asked.is_some_and(|at| now.duration_since(at) >= ANSWER)
    }
    /// `u.game.quit`.
    pub fn model(&self) -> Value {
        json!({"supported":true,"requested":self.requested()})
    }
}

/// Run the last `work` of the program, and end it if that takes too long.
pub fn write(work: impl FnOnce()) {
    within(WRITE, work, || {
        render::journal::say("The game closed before its last save was written.");
        end(1)
    });
}
/// Everything is written and the window is gone. A graphics driver that still compiles shaders can hold
/// the program for most of a minute, in which a store shows the game as running. It repeats them next time.
pub fn leave() {
    let _ = std::thread::Builder::new().name("leaving".into()).spawn(|| {
        std::thread::sleep(LEAVE);
        end(0)
    });
}
fn within(limit: Duration, work: impl FnOnce(), late: impl FnOnce() + Send + 'static) {
    let (done, wait) = sync_channel::<()>(1);
    // Without this thread the work has all the time it wants.
    let _ = std::thread::Builder::new().name("closing".into()).spawn(move || {
        if wait.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
            late();
        }
    });
    work();
    drop(done);
}
/// Without the libraries' own ends, which can wait for the thread that hangs.
#[cfg(windows)]
fn end(code: u32) {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: A process may always end itself.
    unsafe { TerminateProcess(GetCurrentProcess(), code) };
}
#[cfg(not(windows))]
fn end(code: i32) {
    // SAFETY: A process may always end itself.
    unsafe { libc::_exit(code) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn a_game_that_says_nothing_closes_after_it_saw_the_request() {
        let (mut closing, now) = (Closing::default(), Instant::now());
        assert!(!closing.due(now));
        closing.request(now, true);
        assert!(closing.model()["requested"] == true && !closing.due(now));
        closing.seen();
        assert!(closing.due(now));
        // No frame came at all.
        let mut stuck = Closing::default();
        stuck.request(now, true);
        assert!(!stuck.due(now + ANSWER / 2) && stuck.due(now + ANSWER));
        // Or none can come.
        let mut hidden = Closing::default();
        hidden.request(now, false);
        assert!(hidden.due(now));
    }
    #[test]
    fn a_question_keeps_the_window_until_it_is_answered() {
        let now = Instant::now();
        let asked = || {
            let mut closing = Closing::default();
            closing.request(now, true);
            closing.command(&json!({"hold":true}));
            closing.seen();
            closing.hidden();
            assert!(closing.requested() && !closing.due(now + ANSWER * 100));
            closing
        };
        // The view says `hold` once more in the frame of either answer.
        let mut stays = asked();
        stays.command(&json!({"cancel":true}));
        stays.command(&json!({"hold":true}));
        stays.seen();
        assert!(!stays.requested() && !stays.due(now + ANSWER * 100));
        // And it is asked again the next time.
        stays.request(now, true);
        assert!(stays.waiting() && !stays.due(now));
        let mut leaves = asked();
        leaves.command(&json!({}));
        leaves.command(&json!({"hold":true}));
        assert!(leaves.due(now));
        // A question that nobody can answer does not trap the player.
        let mut twice = asked();
        twice.request(now, true);
        assert!(twice.due(now));
    }
    #[test]
    fn only_a_request_can_be_held() {
        let mut closing = Closing::default();
        closing.command(&json!({"hold":true}));
        closing.seen();
        assert!(!closing.requested() && !closing.due(Instant::now()));
        closing.command(&Value::Null);
        assert!(closing.due(Instant::now()));
    }
    #[test]
    fn work_that_hangs_is_cut_short() {
        let late = Arc::new(AtomicBool::new(false));
        let run = |limit: u64, takes: u64| {
            let flag = late.clone();
            within(Duration::from_millis(limit), || std::thread::sleep(Duration::from_millis(takes)), move || flag.store(true, Ordering::SeqCst));
            late.swap(false, Ordering::SeqCst)
        };
        assert!(run(20, 400));
        assert!(!run(60_000, 1));
    }
}
