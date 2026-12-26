//! None of these touches a graphics card.
use super::*;
use std::{
    io::{BufRead, BufReader, Read},
    process::{Child, Stdio},
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    thread,
};

const CHILD: &str = "PSYCHOENGINE_CARD_TURN_CHILD";
#[cfg(target_vendor = "apple")]
const LOSES: &str = "PSYCHOENGINE_CARD_TURN_LOSES";
const WORKER: &str = "PSYCHOENGINE_CARD_TURN_WORKER";

fn turns(most: usize, patience: Duration) -> &'static Turns {
    Box::leak(Box::new(Turns::new(most, patience)))
}
/// A thread's own turn at `turns`, as `take` has it at the real ones.
fn ask(turns: &'static Turns, count: usize) {
    MINE.with(|mine| mine.take(turns, count));
}

#[test]
fn a_few_threads_have_a_turn_and_the_others_wait() {
    let turns = turns(4, Duration::from_secs(60));
    let (now, most, done) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    thread::scope(|scope| {
        for i in 0..32 {
            let (now, most, done) = (&now, &most, &done);
            scope.spawn(move || {
                // Every eighth wants the card for itself.
                let count = if i % 8 == 7 { 4 } else { 1 };
                ask(turns, count);
                ask(turns, 1);
                most.fetch_max(now.fetch_add(count, SeqCst) + count, SeqCst);
                thread::sleep(Duration::from_millis(5));
                now.fetch_sub(count, SeqCst);
                done.fetch_add(1, SeqCst);
            });
        }
    });
    assert_eq!((done.into_inner(), most.into_inner()), (32, 4));
    // The scope waits for the closures and not for what their threads leave behind.
    let begun = Instant::now();
    while turns.lock().0 < 4 && begun.elapsed() < Duration::from_secs(10) {
        thread::yield_now();
    }
    assert_eq!(turns.lock().0, 4);
}
#[test]
fn a_test_that_fails_gives_its_turn_back() {
    let turns = turns(1, Duration::from_secs(60));
    let failed = thread::spawn(|| {
        ask(turns, 1);
        panic!("as a test does that fails");
    });
    assert!(failed.join().is_err());
    thread::spawn(|| ask(turns, 1)).join().unwrap();
}
#[test]
fn a_test_that_waits_for_itself_fails_with_the_reason() {
    let turns = turns(1, Duration::from_millis(50));
    ask(turns, 1);
    let why = thread::spawn(|| ask(turns, 1)).join().unwrap_err();
    assert!(why.downcast_ref::<String>().unwrap().contains("card_turn::lent()"));
}
#[test]
fn a_thread_that_works_for_a_test_asks_for_nothing() {
    let turns = turns(1, Duration::from_millis(50));
    ask(turns, 1);
    thread::spawn(|| {
        lent();
        ask(turns, 1);
    })
    .join()
    .unwrap();
    assert_eq!(turns.lock().0, 0);
}

/// This test program again, with only `the_child` in it.
fn child(path: &Path, mut change: impl FnMut(&mut Command)) -> Child {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["tests::the_child", "--exact", "--nocapture"]).env(CHILD, path).env_remove(PARENT);
    change(&mut command);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap()
}
/// Waits until the child has the lock.
fn until_held(child: &mut Child) {
    let mut lines = BufReader::new(child.stdout.as_mut().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap().contains("the child holds it")));
}
#[test]
fn the_child() {
    let Some(path) = std::env::var_os(CHILD) else { return };
    // Where the parent has the card, the child does not ask for the lock.
    let _held = if std::env::var_os(PARENT).is_some() { None } else { Some(hold(Path::new(&path)).unwrap()) };
    // It reads the same pipe as this process, so it stays when this one is stopped.
    let _worker = std::env::var_os(WORKER).map(|_| {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["tests::the_child", "--exact", "--nocapture"]).env(PARENT, "1").env_remove(WORKER).spawn().unwrap()
    });
    println!("\nthe child holds it");
    // Until the parent closes the pipe or stops this process.
    let _ = io::stdin().read(&mut [0]);
}
#[test]
fn one_process_has_the_card_until_it_ends() {
    let path = std::env::temp_dir().join(format!("psychoengine-card-turn-{}.lock", std::process::id()));
    let mut first = child(&path, |command| _ = command.env(WORKER, "1"));
    until_held(&mut first);
    let mut worker = first.stdin.take().unwrap();
    let file = File::open(&path).unwrap();
    assert!(matches!(file.try_lock(), Err(TryLockError::WouldBlock)));

    // The second waits for the first, also if that is stopped from outside.
    let mut second = child(&path, |_| ());
    let waits = thread::spawn(move || {
        until_held(&mut second);
        (second, Instant::now())
    });
    thread::sleep(Duration::from_millis(300));
    assert!(!waits.is_finished());
    let stopped = Instant::now();
    first.kill().unwrap();
    first.wait().unwrap();
    let (mut second, held) = waits.join().unwrap();
    assert!(held > stopped);
    // The worker that the first left behind still reads, and did not keep the lock.
    worker.write_all(b"x").unwrap();

    // A child that works for a test has no lock to wait for.
    let mut third = child(&path, |command| _ = command.env(PARENT, "1"));
    until_held(&mut third);
    for child in [&mut second, &mut third] {
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
    }
    file.try_lock().unwrap();
    drop(file);
    std::fs::remove_file(path).unwrap();
}

/// This program again with a test that loses work, and what its second run does then.
#[cfg(target_vendor = "apple")]
#[test]
fn a_test_that_lost_work_runs_again() {
    let run = |how: &str| {
        let mut command = Command::new(std::env::current_exe().unwrap());
        let out = command.args(["tests::the_test_that_loses_work", "--exact", "--test-threads=2"]).env(LOSES, how).env_remove(PARENT).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (code, said) = run("once");
    assert!(code == Some(0) && said.contains("the_test_that_loses_work: the system broke off") && said.contains("ran again and passed"), "{code:?} {said}");
    let (code, said) = run("fails");
    assert!(code == Some(101) && said.contains("ran again and failed") && said.contains("half a picture"), "{code:?} {said}");
    let (code, said) = run("always");
    assert!(code == Some(101) && said.contains("3 more times"), "{code:?} {said}");
    let (code, said) = run("thread");
    assert!(code == Some(101) && said.contains("which is no test"), "{code:?} {said}");
}
#[cfg(target_vendor = "apple")]
#[test]
fn the_test_that_loses_work() {
    let Some(how) = std::env::var_os(LOSES) else { return };
    again::listen();
    let first = std::env::var_os("PSYCHOENGINE_TEST_AGAIN").is_none();
    if first || how == "always" {
        let test = thread::current();
        world::broken_off::tell(if how == "thread" { "worker" } else { test.name().unwrap() });
    }
    assert!(first || how != "fails", "half a picture");
}

/// A test that opens a device without a turn stays unseen until a driver gives up.
#[test]
fn every_file_that_opens_the_card_takes_a_turn() {
    fn walk(folder: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("card-turn/src/tests.rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let mut opens = [".request_adapter(", ".enumerate_adapters(", "fn player_bin("].iter().any(|call| text.contains(call));
                // A test that asks for the installed player means to start it.
                let of_tests = path.components().rev().take(2).any(|part| part.as_os_str().to_string_lossy().contains("test"));
                opens |= of_tests && text.contains("desktop::local(");
                if opens && !text.contains("card_turn::take") {
                    found.push(path.file_name().unwrap().to_string_lossy().into_owned());
                }
                // Only a device from there tells when the system breaks its work off.
                // The one in render.rs is the browser's.
                let known = path.ends_with("render/src/broken_off.rs") || path.ends_with("render/src/broken_off_tests.rs") || text.matches(".request_device(").count() == usize::from(path.ends_with("render/src/render.rs"));
                assert!(known, "{}: open devices with `render::broken_off::request_device(&adapter, ..)`", path.display());
                // The default instance does not read `WGPU_BACKEND`: a run meant
                // for Direct3D 12 took Vulkan and nobody noticed.
                let chosen = !text.contains(".request_adapter(") || !text.contains("::Instance::default()") || !text.contains("card_turn::take");
                assert!(chosen, "{}: open `InstanceDescriptor::new_without_display_handle_from_env()`, so that WGPU_BACKEND counts", path.display());
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = vec![];
    for folder in ["crates", "plugins"] {
        walk(&root.join(folder), &mut found);
    }
    // Only backend.rs calls the first, and simulate.rs the second. Both take the turn.
    assert_eq!(found, ["render.rs", "device.rs"]);
}
