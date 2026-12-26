use super::*;
use serde_json::json;
use std::{fs, process::Command};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pe-crash-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}
/// Fails as `PE_CRASH_CHILD` says, in a process of its own.
#[test]
fn child() {
    let Ok(how) = std::env::var("PE_CRASH_CHILD") else { return };
    open();
    #[cfg(windows)]
    if let Some(how) = how.strip_prefix("after ") {
        return beside(how);
    }
    if how == "early" {
        panic!("before the game was read");
    }
    let data = crate::storage::data_dir("unused", None);
    game(Path::new("content"), &data, &json!({"project":"bell-yard","build":"b1"}));
    settings(&json!({"name":"Bell Yard","release":{"version":"1.4.0-beta.2"}}));
    render::journal::say(&format!("Could not load {}", data.join("saves").join("slot.json").display()));
    let trial = match how.as_str() {
        "held" => {
            let _held = lock(&HIDDEN);
            panic!("with a lock held");
        }
        "heap" => {
            // The thread that waits has begun by then.
            std::thread::sleep(std::time::Duration::from_millis(500));
            #[cfg(any(windows, target_os = "macos"))]
            fault::lock_heap();
            // At once, because macOS kills a thread that needs memory while it holds this lock itself.
            return Trial::Fault.fail(|| {});
        }
        // Threads that hold the locks of Windows most of the time.
        #[cfg(windows)]
        "busy" => {
            for i in 0..8 {
                std::thread::spawn(move || loop {
                    if i % 2 == 0 {
                        fault::load_a_library();
                    } else {
                        std::hint::black_box(vec![1u8; 100_000]);
                    }
                });
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
            Trial::Fault
        }
        "ended" => {
            println!("{}", ended("the device was lost"));
            return;
        }
        #[cfg(windows)]
        "abort" | "invalid" | "shared abort" | "shared invalid" | "kept" | "twice" | "past" | "taken" => {
            // As above.
            std::thread::sleep(std::time::Duration::from_millis(500));
            fault::give_up(&how);
            return;
        }
        // As a library does that finds an error.
        #[cfg(unix)]
        // SAFETY: the end of the program is what was asked for.
        "abort" => unsafe { libc::abort() },
        other => Trial::parse(other).unwrap(),
    };
    trial.run(|| {});
}
/// A game with a second process beside it, which ends as `how` says.
#[cfg(windows)]
fn beside(how: &str) {
    use windows_sys::Win32::System::Threading::{ExitProcess, GetCurrentProcess, TerminateProcess};
    game(Path::new("content"), &crate::storage::data_dir("unused", None), &json!({"project":"bell-yard","build":"b1"}));
    render::journal::say("said before");
    let helper = after::begin(true).unwrap();
    settings(&json!({"name":format!("Bell Yard {how}"),"release":{"version":"1.4.0-beta.2"}}));
    (0..LINES).for_each(|i| render::journal::say(&format!("said after {i}")));
    println!("helper {helper}.");
    busy();
    if how == "resting" {
        drop(Rest);
    }
    if matches!(how, "hanging" | "dragged") {
        std::thread::sleep(Duration::from_millis(5300));
    }
    if how == "dragged" {
        after::answers();
    }
    // SAFETY: the end of the program is what was asked for.
    unsafe {
        match how {
            "refused" => drop(std::hint::black_box(Vec::<u8>::with_capacity(std::hint::black_box(1 << 46)))),
            "exit" => ExitProcess(3),
            "hanging" | "resting" | "dragged" => _ = TerminateProcess(GetCurrentProcess(), 1),
            "killed" => std::thread::sleep(Duration::from_secs(60)),
            "twice" | "past" => fault::give_up(how),
            "closed" => {
                closing();
                TerminateProcess(GetCurrentProcess(), 0);
            }
            other => Trial::parse(other).unwrap().fail(|| {}),
        }
    }
}
/// The second process of these games. It takes the place of the player's own start.
#[cfg(windows)]
#[test]
fn second() {
    if let Some(at) = std::env::args().position(|a| a == "crash::tests::second").filter(|_| std::env::args().count() == 5) {
        after::wait(std::env::args().skip(at + 2));
    }
}
/// Wait until a process has ended.
#[cfg(windows)]
fn gone(id: u32) {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject}};
    // SAFETY: plain calls. No handle is a process that is gone already.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
        if !process.is_null() {
            let waited = WaitForSingleObject(process, 10_000);
            CloseHandle(process);
            assert_eq!(waited, 0, "the second process stayed");
        }
    }
}
#[cfg(windows)]
#[test]
fn an_end_that_no_handler_sees_is_reported_by_the_second_process() {
    for (how, code, what) in [
        ("abort", 0xc000_0409u32, Some("the game stopped itself at once, because it found its memory damaged, got no more of it, or a library gave up (code 0xc0000409)")),
        ("refused", 0xc000_0409, Some("the game stopped itself at once")),
        ("exit", 3, Some("the game was ended from outside, such as by the Task Manager, or by a library (code 0x00000003)")),
        ("resting", 1, Some("the game was ended from outside")),
        ("dragged", 1, Some("the game was ended from outside")),
        ("hanging", 1, Some("the game was hanging, its main thread had not answered for 5 s. Then: the game was ended from outside")),
        ("closed", 0, None),
        // The game reports these itself.
        ("fault", 0xc000_0005, Some("access violation writing address 0x8")),
        ("panic", 101, Some("panicked at ")),
        ("twice", 0xc000_0374, Some("a damaged heap: ")),
        ("past", 0xc000_0409, Some("the game stopped itself at once")),
    ] {
        let data = scratch(&format!("after {how}")).join("Zoë");
        let (exit, said) = run(&format!("after {how}"), &data);
        assert_eq!(exit.map(|c| c as u32), Some(code), "{said}");
        gone(said.split("helper ").nth(1).and_then(|s| s.split('.').next()).unwrap().parse().unwrap());
        let texts: Vec<_> = fs::read_dir(data.join(FOLDER)).into_iter().flatten().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "txt")).map(|p| fs::read_to_string(p).unwrap()).collect();
        assert_eq!(texts.len(), usize::from(what.is_some()), "{how}: {texts:?}");
        if let Some(what) = what {
            let text = &texts[0];
            assert!(text.starts_with(&format!("Bell Yard {how} stopped because of an error.")) && text.contains(&format!("What happened: {what}")), "{text}");
            assert!(text.contains("\nGame:          bell-yard, build b1\nVersion:       1.4.0-beta.2\n") && !text.contains(&*data.to_string_lossy()), "{text}");
            // The newest messages, in order and none twice.
            assert!(!text.contains("said before") && text.contains("  said after 0\n") && text.matches("said after").count() == LINES, "{text}");
            let seconds: f64 = text.split(" UTC, ").nth(1).and_then(|s| s.split(' ').next()).unwrap().parse().unwrap();
            // Windows' own reporting can hold a game that stopped itself, for longer when the
            // processor is busy.
            assert!((if matches!(how, "hanging" | "dragged") { 5.3 } else { 0. }..60.).contains(&seconds), "{text}");
        }
        fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }
}
/// Neither a space nor a letter in the path is a hindrance, and a game that has
/// ended can be deleted.
#[cfg(windows)]
#[test]
fn the_second_process_leaves_the_games_folder_alone() {
    let dir = scratch("folder");
    let home = dir.join("Zoës Spiele \u{65e5}\u{672c} & 100%");
    fs::create_dir_all(&home).unwrap();
    let exe = home.join("Bell Yard.exe");
    fs::hard_link(program(), &exe).unwrap();
    let game = Command::new(&exe).args(["crash::tests::child", "--exact", "--nocapture"]).env("PE_CRASH_CHILD", "after abort").env("PSYCHOENGINE_PLAYER_DATA", dir.join("data")).current_dir(&home).output().unwrap();
    let said = String::from_utf8_lossy(&game.stdout).into_owned();
    gone(said.split("helper ").nth(1).and_then(|s| s.split('.').next()).unwrap().parse().unwrap());
    fs::remove_dir_all(&home).unwrap();
    assert_eq!(fs::read_dir(dir.join("data").join(FOLDER)).unwrap().count(), 1, "{said}");
    // No report can be written where a file has the folder's name. The second process still ends.
    fs::create_dir(dir.join("full")).unwrap();
    fs::write(dir.join("full").join(FOLDER), "").unwrap();
    let (exit, said) = run("after abort", &dir.join("full"));
    assert_eq!(exit.map(|c| c as u32), Some(0xc000_0409));
    gone(said.split("helper ").nth(1).and_then(|s| s.split('.').next()).unwrap().parse().unwrap());
    fs::remove_dir_all(dir).unwrap();
}
/// Two copies of a game at once, one of which is ended from outside.
#[cfg(windows)]
#[test]
fn two_games_do_not_mix_up_their_reports() {
    use std::io::{BufRead, BufReader};
    let dir = scratch("two games");
    let mut games = ["one", "two"].map(|name| {
        let mut game = Command::new(program())
            .args(["crash::tests::child", "--exact", "--nocapture"])
            .env("PE_CRASH_CHILD", "after killed")
            .env("PSYCHOENGINE_PLAYER_DATA", dir.join(name))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let helper = BufReader::new(game.stdout.take().unwrap()).lines().map_while(Result::ok).find_map(|l| l.split("helper ").nth(1)?.trim_end_matches('.').parse::<u32>().ok()).unwrap();
        (game, helper)
    });
    let count = |name: &str| fs::read_dir(dir.join(name).join(FOLDER)).map_or(0, |d| d.count());
    for (i, (game, helper)) in games.iter_mut().enumerate() {
        assert_eq!((count("one"), count("two")), (i, 0));
        game.kill().unwrap();
        game.wait().unwrap();
        gone(*helper);
    }
    assert_eq!((count("one"), count("two")), (1, 1));
    fs::remove_dir_all(dir).unwrap();
}
/// The report of a child that failed, its dump and its exit code.
fn fail(how: &str) -> (String, Option<Vec<u8>>, Option<i32>, String) {
    // Two folders that do not exist yet, with a character beyond ASCII.
    let dir = scratch(how);
    let data = dir.join("Zoë").join("saves");
    let (code, said) = run(how, &data);
    let mut files: Vec<_> = fs::read_dir(data.join(FOLDER)).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    assert!(files.iter().all(|f| ours(f.file_name().unwrap().to_str().unwrap())), "{files:?}");
    let read = |kind: &str| files.iter().find(|f| f.extension().unwrap() == kind).map(|f| fs::read(f).unwrap());
    let text = String::from_utf8(read("txt").unwrap()).unwrap();
    let dump = read("dmp");
    fs::remove_dir_all(dir).unwrap();
    // Nobody can be recognised in it.
    let folder = data.parent().unwrap().parent().unwrap().to_string_lossy().into_owned();
    assert!(!text.contains(&folder) && !text.contains(":\\"), "{text}");
    for name in ["USERNAME", "USER", "COMPUTERNAME"] {
        if let Ok(name) = std::env::var(name) {
            assert!(!text.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w == name.to_lowercase()), "{text}");
        }
    }
    println!("{text}");
    (text, dump, code, said)
}
/// This program as a game is on Windows: with the player's manifest, which asks
/// for the segment heap. Children without it have "old " before their kind.
#[cfg(windows)]
fn program() -> PathBuf {
    use std::{os::windows::ffi::OsStrExt, sync::OnceLock};
    use windows_sys::Win32::System::LibraryLoader::{BeginUpdateResourceW, EndUpdateResourceW, UpdateResourceW};
    static MADE: OnceLock<PathBuf> = OnceLock::new();
    let make = || {
        let exe = std::env::current_exe().unwrap();
        let (made, new) = (exe.with_extension("segment.exe"), exe.with_extension(format!("{}.exe", std::process::id())));
        fs::copy(&exe, &new).unwrap();
        let wide: Vec<u16> = new.as_os_str().encode_wide().chain([0]).collect();
        let manifest = include_bytes!("../../player.manifest");
        // SAFETY: the name ends in NUL, and the length is that of the manifest. Kind 24, ID 1.
        unsafe {
            let update = BeginUpdateResourceW(wide.as_ptr(), 0);
            assert!(!update.is_null() && UpdateResourceW(update, 24 as _, 1 as _, 1033, manifest.as_ptr().cast(), manifest.len() as u32) != 0 && EndUpdateResourceW(update, 0) != 0);
        }
        // Another run of these tests may hold the older one.
        if fs::rename(&new, &made).is_ok() { made } else { new }
    };
    MADE.get_or_init(make).clone()
}
#[cfg(not(windows))]
fn program() -> PathBuf {
    std::env::current_exe().unwrap()
}
/// Exit code and output of a child that failed.
fn run(how: &str, data: &Path) -> (Option<i32>, String) {
    let (program, how) = match how.strip_prefix("old ") {
        Some(how) => (std::env::current_exe().unwrap(), how),
        None => (program(), how),
    };
    let run = Command::new(program)
        .args(["crash::tests::child", "--exact", "--nocapture"])
        .env("PE_CRASH_CHILD", how)
        .env("PSYCHOENGINE_PLAYER_DATA", data)
        .output()
        .unwrap();
    (run.status.code(), String::from_utf8_lossy(&[run.stdout, run.stderr].concat()).into_owned())
}
#[test]
fn a_report_that_cannot_be_written_holds_nothing_up() {
    // No folder can be made below a file.
    let dir = scratch("refused");
    fs::write(dir.join("file"), "x").unwrap();
    let native = [("fault", 0xc000_0005u32 as i32, "The game stopped because of an error: access violation")];
    for (how, code, what) in [("panic", 101, "--crash-test asked for this panic"), ("held", 101, "with a lock held")].iter().chain(native.iter().filter(|_| cfg!(windows))) {
        let begun = std::time::Instant::now();
        let (got, said) = run(how, &dir.join("file").join("saves"));
        assert!(got == Some(*code) && said.contains(what) && !said.contains(SAVED), "{how}: {got:?}\n{said}");
        assert!(begun.elapsed() < PATIENCE * 2, "{how} took {:?}", begun.elapsed());
    }
    fs::remove_dir_all(dir).unwrap();
}
fn complete(text: &str) {
    assert!(text.starts_with("Bell Yard stopped because of an error."), "{text}");
    for part in ["Game:          bell-yard, build b1\n", concat!("PsychoEngine ", env!("CARGO_PKG_VERSION"), "\n"), "Graphics card: none opened\n", "Could not load <game data>", "slot.json\n"] {
        assert!(text.contains(part), "{part:?} is missing in\n{text}");
    }
}
#[test]
fn a_panic_leaves_a_readable_report() {
    let (text, dump, code, said) = fail("panic");
    complete(&text);
    assert!(text.contains("--crash-test asked for this panic") && dump.is_none(), "{text}");
    assert!(text.contains("\nVersion:       1.4.0-beta.2\n"), "{text}");
    assert!(code.is_some_and(|c| c != 0) && said.contains("--crash-test asked for this panic") && said.contains(SAVED), "{said}");
    #[cfg(any(windows, target_os = "macos"))]
    assert!(text.matches("+0x").count() > 5 && text.contains(if cfg!(windows) { "System:        Windows 1" } else { "System:        macOS " }), "{text}");
    #[cfg(target_os = "macos")]
    symbols(&text);
    #[cfg(windows)]
    assert!(text.lines().find_map(|l| l.strip_prefix("Symbols:")).is_some_and(|id| id.trim().len() > 32 && id.trim().bytes().all(|b| b.is_ascii_hexdigit())), "{text}");
}
#[test]
fn a_crash_before_the_game_is_known_is_reported_too() {
    let (text, ..) = fail("early");
    assert!(text.contains("before the game was read") && text.contains("Game:          unknown") && !text.contains("Version:"), "{text}");
}
#[test]
fn a_failure_that_ends_the_game_in_order_is_reported() {
    let (text, dump, code, said) = fail("ended");
    complete(&text);
    assert!(text.contains("What happened: the device was lost\n") && !text.contains("Stack") && dump.is_none(), "{text}");
    assert!(code == Some(0) && said.contains("the device was lost\n\nA report was saved on this computer. It has not been sent to anyone.\n"), "{said}");
}
/// The ID in a report is the one in the program's file.
#[cfg(target_os = "macos")]
fn symbols(text: &str) {
    let exe = std::env::current_exe().unwrap();
    let tool = Command::new("dwarfdump").arg("--uuid").arg(&exe).output().unwrap();
    let id = String::from_utf8(tool.stdout).unwrap().split_whitespace().nth(1).unwrap().replace('-', "");
    assert!(text.contains(&format!("\nSymbols:       {id} ({})\n", exe.file_name().unwrap().to_str().unwrap())), "{id}\n{text}");
}
#[cfg(target_os = "macos")]
#[test]
fn a_native_fault_leaves_a_report() {
    for (how, signal, what) in [("fault", libc::SIGSEGV, "access violation writing address 0x8"), ("overflow", 0, "stack overflow"), ("abort", libc::SIGABRT, "the program or a library gave up")] {
        let begun = std::time::Instant::now();
        let (text, _, exit, said) = fail(how);
        complete(&text);
        symbols(&text);
        assert!(text.contains(&format!("What happened: {what} (signal ")), "{text}");
        // The function that failed and its callers, by name because a test's program has names.
        assert!(text.matches("+0x").count() > 5 && text.contains(if how == "abort" { "5child" } else { "5Trial4fail" }), "{text}");
        assert!(exit.is_none() && said.contains(&format!("The game stopped because of an error: {what}")) && said.contains(SAVED), "{exit:?} {said}");
        assert!(signal == 0 || text.contains(&format!("(signal {signal}, ")), "{text}");
        assert!(begun.elapsed() < PATIENCE, "{how} took {:?}", begun.elapsed());
    }
}
#[cfg(target_os = "macos")]
#[test]
fn a_fault_with_the_heap_locked_still_leaves_the_text() {
    let begun = std::time::Instant::now();
    let (text, _, exit, said) = fail("heap");
    assert!(begun.elapsed() < PATIENCE * 3, "{:?}", begun.elapsed());
    assert!(said.contains("The game stopped because of an error: access violation") && said.contains(SAVED), "{said}");
    complete(&text);
    assert!(text.matches("+0x").count() > 5 && text.contains("Crash Reports.") && exit.is_none(), "{text}");
}
#[cfg(windows)]
#[test]
fn a_native_fault_leaves_a_report_and_a_dump() {
    for (how, code, what) in [("fault", 0xc000_0005u32, "access violation writing address 0x8 "), ("overflow", 0xc000_00fd, "stack overflow ")] {
        let (text, dump, exit, said) = fail(how);
        complete(&text);
        assert!(text.contains(&format!("What happened: {what}(code {code:#010x}) in ")), "{text}");
        assert!(text.matches("+0x").count() > 5 && text.contains(".dmp, beside this file"), "{text}");
        assert_eq!(exit.map(|c| c as u32), Some(code), "{said}");
        assert!(said.contains("A report was saved on this computer"), "{said}");
        let dump = dump.unwrap();
        assert!(dump.starts_with(b"MDMP") && dump.len() < 16 << 20, "{} bytes", dump.len());
        // Neither where the program lies nor who runs it.
        let exe = std::env::current_exe().unwrap();
        let secrets = [exe.parent().unwrap().to_string_lossy().into_owned(), std::env::var("USERPROFILE").unwrap(), "Zoë".into()];
        for secret in secrets {
            let wide: Vec<u8> = secret.encode_utf16().flat_map(u16::to_le_bytes).collect();
            for what in [secret.as_bytes(), &wide] {
                let at = dump.windows(what.len()).position(|w| w.eq_ignore_ascii_case(what));
                assert!(at.is_none(), "the dump holds {secret}: {:x?}", &dump[at.unwrap().saturating_sub(64)..][..192]);
            }
        }
    }
}
#[cfg(windows)]
#[test]
fn a_fault_with_the_heap_locked_still_leaves_the_text() {
    // Without the player's manifest the program has the older heap, which locks in another way.
    for how in ["heap", "old heap"] {
        let begun = std::time::Instant::now();
        let (text, _, exit, said) = fail(how);
        assert!(begun.elapsed() < PATIENCE * 4, "{how} took {:?}", begun.elapsed());
        // The thread that has the lock tells the player.
        assert!(said.contains("The game stopped because of an error: access violation") && said.contains(SAVED), "{how}: {said}");
        complete(&text);
        assert!(text.contains("access violation") && text.matches("+0x").count() > 5, "{how}: {text}");
        assert_eq!(exit.map(|c| c as u32), Some(0xc000_0005), "{how}");
    }
}
/// Windows ends the program past the filter for faults in all of these.
#[cfg(windows)]
#[test]
fn a_program_that_gives_up_leaves_a_report() {
    for (how, code, what, dumped) in [
        ("abort", 0xc000_0409u32, "the program or a library gave up (code 0xc0000409) in ", true),
        ("invalid", 0xc000_0409, "a library called the C runtime with an invalid argument (code 0xc0000409) in ", true),
        ("shared abort", 0xc000_0409, "the program or a library gave up (code 0xc0000409) in ", true),
        ("shared invalid", 0xc000_0409, "a library called the C runtime with an invalid argument (code 0xc0000409) in ", true),
        ("twice", 0xc000_0374, "a damaged heap: ", false),
        // The segment heap ends the program over this one, see `after past`.
        ("old past", 0xc000_0374, "a damaged heap: ", false),
        ("old twice", 0xc000_0374, "a damaged heap: ", false),
        ("taken", 0xc000_0005, "access violation writing address 0x8 ", true),
    ] {
        let begun = std::time::Instant::now();
        let (text, dump, exit, said) = fail(how);
        complete(&text);
        assert!(text.contains(&format!("What happened: {what}")) && text.matches("+0x").count() > 5, "{text}");
        assert!(dump.is_some() == dumped && text.contains(if dumped { ".dmp, beside" } else { "none, because the heap is damaged" }), "{text}");
        assert_eq!(exit.map(|c| c as u32), Some(code), "{said}");
        assert!(said.contains(&format!("The game stopped because of an error: {}", &what[..14])) && said.contains(SAVED), "{how}: {said}");
        assert!(begun.elapsed() < PATIENCE, "{how} took {:?}", begun.elapsed());
        // Where the library called from, not the C runtime.
        let first = text.lines().find(|l| l.starts_with("What happened")).unwrap();
        assert!(!first.contains("ucrtbase"), "{first}");
    }
}
#[cfg(windows)]
#[test]
fn a_library_that_forgives_invalid_arguments_goes_on() {
    // Its handler is in place when ours are set again.
    let data = scratch("kept");
    let (exit, said) = run("kept", &data);
    assert_eq!(exit, Some(7), "{said}");
    assert!(!data.join(FOLDER).exists(), "{said}");
}
/// Whoever pauses the threads that hold a lock must not wait for it.
#[cfg(windows)]
#[test]
fn a_fault_among_busy_threads_leaves_a_dump() {
    for _ in 0..10 {
        let begun = std::time::Instant::now();
        let (text, dump, code, _) = fail("busy");
        assert_eq!(code, Some(0xc000_0005u32 as i32));
        assert!(text.contains("Memory dump: 2") && dump.is_some_and(|d| d.starts_with(b"MDMP")), "{text}");
        assert!(begun.elapsed().as_secs() < 10, "{:?}", begun.elapsed());
    }
}
#[test]
fn paths_and_names_stay_out() {
    let hidden = Hidden {
        folders: [(r"C:\Users\Bo Li\AppData\Roaming\game", "<game data>"), (r"C:\Users\Bo Li", "<user folder>")].map(|(p, l)| (p.to_string(), l)).to_vec(),
        names: vec![("Bo Li".into(), "<user>"), ("PC-7".into(), "<computer>")],
    };
    for (text, want) in [
        ("nothing to hide: a/b.rs:12:3", "nothing to hide: a/b.rs:12:3"),
        (r"read C:\Users\Bo Li\AppData\Roaming\game\storage\a.json (os error 2)", r"read <game data>\storage\a.json (os error 2)"),
        (r#"read "c:/users/bo li\\x.json""#, r#"read "<user folder>\\x.json""#),
        (r"D:\Private Games\Echo\x.mesh: missing", r"<folder>\x.mesh: missing"),
        (r"D:\Games (new)\a b.txt and E:\c\d.txt", r"<folder>\a b.txt and <folder>\d.txt"),
        (r"\\?\D:\deep\er\x", r"\\?\<folder>\x"),
        (r"from \\server\share\x.bin", r"from <folder>\x.bin"),
        ("/home/bo/games/x.pak, https://example.com/a", "<folder>/x.pak, https://example.com/a"),
        ("saved by bo li on pc-7", "saved by <user> on <computer>"),
        ("Bo Lisa stays", "Bo Lisa stays"),
        (r"C:\Users\Bo Li2\x", r"<folder>\x"),
        ("Zoë • 日本 C:", "Zoë • 日本 C:"),
    ] {
        assert_eq!(hidden.clean(text), want, "{text}");
    }
}
#[test]
fn old_reports_go_and_other_files_stay() {
    let dir = scratch("tidy");
    let write = |name: &str| fs::write(dir.join(name), "x").unwrap();
    for day in 1..=8 {
        write(&format!("2026-12-0{day}-101500000-77.txt"));
        write(&format!("2026-12-0{day}-101500000-77.dmp"));
    }
    write("notes.txt");
    write("2026-12-01.txt");
    tidy(&dir);
    let mut left: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left.len(), 12, "{left:?}");
    assert_eq!((left[0].as_str(), left[1].as_str(), left[11].as_str()), ("2026-12-01.txt", "2026-12-04-101500000-77.dmp", "notes.txt"));
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn times_are_dates() {
    for (seconds, want) in [(0, "1970-01-01 00:00:00"), (951_782_400, "2000-02-29 00:00:00"), (1_798_035_330, "2026-12-23 14:15:30"), (4_107_542_399, "2100-02-28 23:59:59"), (4_107_542_400, "2100-03-01 00:00:00")] {
        assert_eq!(Time::at(seconds).to_string(), want);
    }
}
#[test]
fn the_newest_messages_are_kept() {
    for i in 0..LINES + 3 {
        line(&format!("line {i}"));
    }
    line(&"é".repeat(LENGTH));
    let recent = lock(&RECENT);
    assert!(recent.len() == LINES && recent.back().is_some_and(|(_, l)| l.len() == LENGTH + 4));
}
