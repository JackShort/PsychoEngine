//! macOS breaks off work that keeps the graphics card from drawing windows. The renderer
//! notices it, but by then a test may have compared half a picture, and passed or failed for
//! nothing. So when the test program ends, such a test runs again in a program of its own.
use super::{PARENT, say};
use std::{
    collections::BTreeSet,
    process::{Command, Output},
    sync::Mutex,
};

/// How often a test runs again at most.
const TRIES: u32 = 3;
/// Tells a program that it is such a second run, which only says whether it lost work too.
const AGAIN: &str = "PSYCHOENGINE_TEST_AGAIN";
/// The exit code for that, which no test runner has.
const LOST: i32 = 86;
const FAILED: i32 = 101;

/// Tests that lost work. The runner names the thread of a test after it.
static TESTS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

unsafe extern "C" {
    fn atexit(end: extern "C" fn()) -> i32;
    fn _exit(code: i32) -> !;
}
/// Hear of losses from now on.
pub(super) fn listen() {
    world::broken_off::hear(lost);
    // SAFETY: `end` neither unwinds nor returns into anything of ours.
    unsafe { atexit(end) };
}
pub(super) fn lost(test: &str) {
    TESTS.lock().unwrap_or_else(|e| e.into_inner()).insert(test.to_owned());
}
extern "C" fn end() {
    let tests = std::mem::take(&mut *TESTS.lock().unwrap_or_else(|e| e.into_inner()));
    if tests.is_empty() {
        return;
    }
    let code = if std::env::var_os(AGAIN).is_some() {
        LOST
    } else {
        let wrong = std::panic::catch_unwind(|| tests.iter().filter(|test| !whole(test, run)).count()).unwrap_or(1);
        // Where all is well now, the runner's own result stays, so a test that failed the
        // first time still fails the program.
        if wrong == 0 { return } else { FAILED }
    };
    // SAFETY: ends the program without running this again.
    unsafe { _exit(code) }
}
fn run(test: &str) -> std::io::Result<Output> {
    // With one thread the runner would not name it.
    Command::new(std::env::current_exe()?).args([test, "--exact", "--include-ignored", "--test-threads=2"]).env(AGAIN, "1").env(PARENT, "1").output()
}
/// Whether the test passes with all of its work done.
fn whole(test: &str, run: impl Fn(&str) -> std::io::Result<Output>) -> bool {
    let lost = "the system broke off its work on the graphics card";
    for _ in 0..TRIES {
        let out = match run(test) {
            Ok(out) => out,
            Err(e) => {
                say(&format!("{test}: {lost}, and it could not run again: {e}"));
                return false;
            }
        };
        if out.status.code() == Some(LOST) {
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        if !text.contains("running 1 test\n") {
            // Tests that run one at a time have no names, nor have threads of a test.
            say(&format!("a test lost work because {lost}. Its thread is called \"{test}\", which is no test. Run them again"));
            return false;
        }
        if out.status.success() {
            say(&format!("{test}: {lost}. It ran again and passed. If it failed before, that was the reason"));
        } else {
            say(&format!("{test}: {lost}. It ran again and failed:\n{text}{}", String::from_utf8_lossy(&out.stderr)));
        }
        return out.status.success();
    }
    say(&format!("{test}: {lost}, {TRIES} more times. Run it again when less runs beside it"));
    false
}
