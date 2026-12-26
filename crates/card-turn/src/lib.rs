//! Lets tests use the graphics card a few at a time.
//!
//! The test runner starts a test for each processor thread. As many devices at once are more
//! than a driver has to bear: with 32 of them a PC lost its driver and went down. So a test takes
//! a turn before it opens the first adapter:
//!
//! - One process of the whole computer has the card at a time. It holds a locked file in the
//!   temporary folder until it ends, however it ends.
//! - At most [`MOST`] tests of that process have devices at a time. A turn belongs to the thread
//!   of the test and goes back when that ends, so there is nothing to give back.
//!
//! A test whose work the system broke off runs again when the others are done: see again.rs.
//!
//! Games do not contain this crate.
use std::{
    cell::Cell,
    fs::{File, OpenOptions, TryLockError},
    io::{self, Write},
    path::Path,
    process::Command,
    sync::{Condvar, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

/// Tests of one process that may have devices at the same time.
pub const MOST: usize = 4;
/// How long a test waits while no other gives its turn back. Only a test that waits for itself
/// comes near it, through a thread of its own that asks for a second turn.
const PATIENCE: Duration = Duration::from_secs(900);
/// Tells a child of a test that its parent has the card for it.
const PARENT: &str = "PSYCHOENGINE_TEST_HAS_CARD";

#[cfg(target_vendor = "apple")]
mod again;

static TURNS: Turns = Turns::new(MOST, PATIENCE);
thread_local! {
    static MINE: Turn = const { Turn { of: Cell::new(None), count: Cell::new(0) } };
}

/// Wait for a turn at the card. It lasts until this thread ends. Asking again costs nothing.
pub fn take() {
    computer();
    MINE.with(|mine| mine.take(&TURNS, 1));
}
/// Wait until no other test of this process has the card, and keep them all out. For a test that
/// starts a player, which opens devices of its own. It comes before any other call of the test.
pub fn take_all() {
    computer();
    MINE.with(|mine| mine.take(&TURNS, MOST));
}
/// Say that this thread works for a test that has its turn and waits for it.
pub fn lent() {
    MINE.with(|mine| mine.of.set(mine.of.get().or(Some(&TURNS))));
}
/// Take a turn for a child process that is a test program too. It would wait forever for the card
/// that this process has.
pub fn take_for(child: &mut Command) {
    take();
    child.env(PARENT, "1");
}

/// The thread's part of the turns. `of` is set as soon as it may use the card.
struct Turn {
    of: Cell<Option<&'static Turns>>,
    count: Cell<usize>,
}
impl Turn {
    fn take(&self, turns: &'static Turns, count: usize) {
        if self.of.get().is_none() {
            turns.take(count);
            self.of.set(Some(turns));
            self.count.set(count);
        }
        assert!(count == 1 || self.count.get() == count, "a test asks for the whole card before it opens any device");
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        if let (Some(turns), 1..) = (self.of.get(), self.count.get()) {
            turns.give(self.count.get());
        }
    }
}

struct Turns {
    /// How many are free, and how often some were given back.
    state: Mutex<(usize, u64)>,
    changed: Condvar,
    patience: Duration,
}
impl Turns {
    const fn new(most: usize, patience: Duration) -> Self {
        Self { state: Mutex::new((most, 0)), changed: Condvar::new(), patience }
    }
    /// A test that fails while it holds this leaves nothing half done.
    fn lock(&self) -> MutexGuard<'_, (usize, u64)> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn take(&self, count: usize) {
        let mut state = self.lock();
        let mut seen = (state.1, Instant::now());
        while state.0 < count {
            if state.1 != seen.0 {
                seen = (state.1, Instant::now());
            }
            let Some(left) = self.patience.checked_sub(seen.1.elapsed()).filter(|t| !t.is_zero()) else {
                drop(state);
                panic!(
                    "no test gave the graphics card back for {:?}. A thread that a test started may wait for the turn of the test itself. It should call card_turn::lent().",
                    self.patience
                );
            };
            state = self.changed.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        state.0 -= count;
    }
    fn give(&self, count: usize) {
        let mut state = self.lock();
        state.0 += count;
        state.1 += 1;
        drop(state);
        self.changed.notify_all();
    }
}

/// Wait until no other process tests on this computer's card, and keep it until this one ends.
fn computer() {
    static HELD: OnceLock<Option<File>> = OnceLock::new();
    HELD.get_or_init(|| {
        #[cfg(target_vendor = "apple")]
        again::listen();
        // Elsewhere no work is lost, but what a test runs may ask, and only a program that listens may.
        #[cfg(not(target_vendor = "apple"))]
        world::broken_off::listen();
        if std::env::var_os(PARENT).is_some() {
            return None;
        }
        let path = std::env::temp_dir().join("psychoengine-tests-graphics-card.lock");
        match hold(&path) {
            Ok(file) => Some(file),
            // Some network folders have no locks. Then only the count of this process holds.
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                say(&format!("{} cannot be locked, so other processes may test on the graphics card too", path.display()));
                None
            }
            Err(e) => panic!("the lock for the graphics card, {}: {e}", path.display()),
        }
    });
}
fn hold(path: &Path) -> io::Result<File> {
    // Another user's file may be read only here, which is enough to lock it.
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(path).or_else(|e| File::open(path).map_err(|_| e))?;
    match file.try_lock() {
        Ok(()) => return Ok(file),
        Err(TryLockError::WouldBlock) => say("waiting until another process ends its tests on the graphics card"),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    file.lock()?;
    Ok(file)
}
/// The test runner hides what a passing test prints, so this writes past it.
fn say(text: &str) {
    let _ = io::stderr().write_all(format!("{text}\n").as_bytes());
}

#[cfg(test)]
mod tests;
