use super::*;
use std::process::Command;

/// Ends as `PE_WORDS_CHILD` says when a test starts this binary as a worker.
#[test]
fn child() {
    match std::env::var("PE_WORDS_CHILD").as_deref() {
        Ok("panic") => {
            eprintln!("Reading {}", std::env::temp_dir().join("scene.bin").display());
            panic!("no such page")
        }
        Ok("code") => std::process::exit(7),
        Ok("wait") => {
            eprintln!("ready");
            thread::sleep(Duration::from_secs(60));
        }
        Ok("close") => {
            eprintln!("a warning");
            LastWords::new(std::env::var_os("PE_WORDS_FILE").unwrap().into()).clear();
        }
        _ => {}
    }
}
/// The command for such a worker, and its words in a folder of their own.
fn worker(how: &str) -> (Command, LastWords) {
    let dir = std::env::temp_dir().join(format!("pe-words-{how}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).unwrap();
    let words = LastWords::new(dir.join(FILE));
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "last_words::tests::child", "--nocapture", "--quiet", "--test-threads=1"]);
    command.env("PE_WORDS_CHILD", how).env("PE_WORDS_FILE", &words.0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(words.stderr());
    (command, words)
}
const PATIENCE: Duration = Duration::from_secs(20);

#[test]
fn a_panic_is_quoted_with_how_the_process_ended() {
    let (mut command, words) = worker("panic");
    words.follow(command.spawn().unwrap());
    let told = words.quote(PATIENCE);
    assert!(told.starts_with(" It ended (") && told.contains("101") && told.contains("panicked at") && told.contains("no such page"), "{told}");
    assert!(!told.contains("scene.bin") && !told.contains("RUST_BACKTRACE"), "{told}");
    words.clear();
    assert!(!words.0.parent().unwrap().exists());
}
#[test]
fn a_silent_end_has_its_code() {
    let (mut command, words) = worker("code");
    let mut process = command.spawn().unwrap();
    process.wait().unwrap();
    let told = words.quote_child(&mut process);
    assert!(told.contains('7') && told.ends_with("and said nothing."), "{told}");
    words.clear();
}
#[test]
fn a_worker_stopped_from_outside_is_not_a_panic() {
    let (mut command, words) = worker("wait");
    let mut process = command.spawn().unwrap();
    let start = Instant::now();
    while words.end().is_empty() && start.elapsed() < PATIENCE {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(words.quote(Duration::ZERO), " It last said: ready", "it is still there");
    process.kill().unwrap();
    words.follow(process);
    let told = words.quote(PATIENCE);
    assert!(told.starts_with(" It ended (") && told.ends_with("and last said: ready"), "{told}");
    words.clear();
}
/// Windows must let the worker delete the file that its own standard error goes to.
#[test]
fn a_healthy_worker_leaves_nothing_behind() {
    let (mut command, words) = worker("close");
    let mut process = command.spawn().unwrap();
    assert!(process.wait().unwrap().success());
    words.follow(process);
    assert!(words.quote(PATIENCE).contains("closed in order"));
    thread::sleep(Duration::from_millis(100));
    assert!(!words.0.parent().unwrap().exists());
}
#[test]
fn a_long_file_is_cut_down_while_the_worker_writes() {
    let (_, words) = worker("long");
    let mut worker = OpenOptions::new().append(true).open(&words.0).unwrap();
    worker.write_all(&vec![b'x'; LONGEST as usize + 1]).unwrap();
    worker.write_all(b"\nthe last line\n").unwrap();
    words.trim();
    worker.write_all(b"and one more\n").unwrap();
    assert!(fs::metadata(&words.0).unwrap().len() < 2 * KEPT);
    let told = words.quote(Duration::ZERO);
    assert!(told.ends_with("the last line | and one more"), "{told}");
    words.clear();
}
#[test]
fn a_quote_is_short_and_names_nobody() {
    let text = "a warning\nthread 'preview-gpu' panicked at crates/render/src/a.rs:1:2:\nlost D:\\Private\\x.bin\nnote: run with it\nstack backtrace:\n   0: std::panicking\n             at /rustc/x.rs\n";
    assert_eq!(quote(text, Some("exit code: 101")), " It ended (exit code: 101) and last said: thread 'preview-gpu' panicked at crates/render/src/a.rs:1:2: | lost <folder>\\x.bin");
    let long = "word ".repeat(1000) + "\n";
    assert!(quote(&long.repeat(50), None).len() < LINES * (LINE + 3) + 20);
    assert_eq!(quote("\n \n", None), " It said nothing.");
    assert!(tail(&vec![b'a'; 1 << 20][..]).len() <= 2 * KEPT as usize);
}
