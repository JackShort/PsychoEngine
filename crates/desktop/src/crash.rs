//! A readable report on disk when a game stops on an error, for the player
//! to pass on. Nothing here sends anything. docs/native-player.md describes
//! what a report holds.
//!
//! Panics are reported from the panic hook. A native fault, such as one in a
//! graphics driver, can leave the heap locked or the stack used up. A thread
//! that waits from the start then writes the report, and everything up to the
//! last line of the text works without allocating.
use serde_json::Value;
use std::{
    collections::VecDeque,
    fmt,
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Reports to keep. The oldest go first.
const KEPT: usize = 5;
/// Messages to keep, and the bytes of each.
const LINES: usize = 40;
const LENGTH: usize = 1000;
/// The longest wait for each part of a report.
const PATIENCE: Duration = Duration::from_secs(5);
const FOLDER: &str = "crash-reports";
#[cfg(windows)]
const DAMAGE: &str = "a damaged heap: something wrote past its memory or freed it twice, maybe long before";
const SAVED: &str = "A report was saved on this computer. It has not been sent to anyone.";

struct Facts {
    /// The folder for reports, with a separator at its end.
    folder: String,
    name: String,
    game: String,
    /// The game's own version. Empty for a game that gives none.
    version: String,
    card: String,
    known: bool,
}
static FACTS: Mutex<Facts> = Mutex::new(Facts { folder: String::new(), name: String::new(), game: String::new(), version: String::new(), card: String::new(), known: false });
static RECENT: Mutex<VecDeque<(f64, String)>> = Mutex::new(VecDeque::new());
static HIDDEN: Mutex<Hidden> = Mutex::new(Hidden { folders: vec![], names: vec![] });
/// Set by the first fault or panic. The others are its consequences.
static TAKEN: AtomicBool = AtomicBool::new(false);
/// Set once the player has asked to close the game.
static CLOSING: AtomicBool = AtomicBool::new(false);

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}
/// The thread that holds a lock may be the one that failed.
fn peek<T>(of: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match of.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// What a report must not repeat: where the player keeps files, and who they are.
struct Hidden {
    /// Folders and what stands for each. The longest is first.
    folders: Vec<(String, &'static str)>,
    names: Vec<(String, &'static str)>,
}
impl Hidden {
    fn new(own: &[(PathBuf, &'static str)]) -> Self {
        let var = |name: &str| std::env::var(name).ok();
        let around = [("LOCALAPPDATA", "<local data>"), ("APPDATA", "<user data>"), ("TEMP", "<temporary files>"), ("TMPDIR", "<temporary files>"), ("USERPROFILE", "<user folder>"), ("HOME", "<user folder>")];
        let mut folders: Vec<_> = own.iter().map(|(p, label)| (p.to_string_lossy().into_owned(), *label)).chain(around.iter().filter_map(|(name, label)| Some((var(name)?, *label)))).collect();
        for (folder, _) in &mut folders {
            *folder = folder.trim_start_matches(r"\\?\").trim_end_matches(['/', '\\']).to_string();
        }
        // The root of a drive says nothing about the player.
        folders.retain(|(folder, _)| folder.len() > 3);
        folders.sort_by_key(|(folder, _)| std::cmp::Reverse(folder.len()));
        let names = [("USERNAME", "<user>"), ("USER", "<user>"), ("COMPUTERNAME", "<computer>")];
        let names = names.iter().filter_map(|(name, label)| Some((var(name)?, *label))).filter(|(name, _)| name.chars().count() > 1).collect();
        Self { folders, names }
    }
    /// The text without the player's name and with only the last part of each path.
    fn clean(&self, text: &str) -> String {
        let separator = |c: char| c == '/' || c == '\\';
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while let Some(c) = text[at..].chars().next() {
            let rest = &text[at..];
            let apart = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            if apart(out.chars().next_back()) {
                let known = |list: &[(String, &'static str)]| list.iter().find_map(|(what, label)| Some((starts(rest, what).filter(|n| apart(rest[*n..].chars().next()))?, *label)));
                if let Some((n, label)) = known(&self.folders).or_else(|| known(&self.names)) {
                    out.push_str(label);
                    at += n;
                    continue;
                }
                if let Some(root) = root(rest, out.chars().next_back()) {
                    // A path can hold spaces, so it goes on to a character it
                    // cannot hold or to the next path.
                    let mut before = c;
                    let end = rest[root..].char_indices().find(|(i, c)| {
                        let next = before == ' ' && self::root(&rest[root + i..], None).is_some();
                        before = *c;
                        next || "\"<>|*?:•".contains(*c) || c.is_control()
                    });
                    let path = &rest[..end.map_or(rest.len(), |(i, _)| root + i)];
                    if let Some((last, c)) = path.char_indices().rfind(|(_, c)| separator(*c)) {
                        out.push_str("<folder>");
                        out.push(c);
                        at += last + 1;
                        continue;
                    }
                }
            }
            out.push(c);
            at += c.len_utf8();
        }
        out
    }
}
/// Whether `text` begins with `what`, in any case and with any separators.
/// Returns the bytes it takes. Debug output doubles backslashes.
fn starts(text: &str, what: &str) -> Option<usize> {
    let separator = |c: char| c == '/' || c == '\\';
    let mut from = text.char_indices().peekable();
    for c in what.chars() {
        let (_, found) = from.next()?;
        if separator(c) {
            if !separator(found) {
                return None;
            }
            from.next_if(|(_, c)| *c == '\\');
        } else if found != c && !found.to_lowercase().eq(c.to_lowercase()) {
            return None;
        }
    }
    Some(from.peek().map_or(text.len(), |(i, _)| *i))
}
/// The length of a path's beginning: a drive, a server or a home folder.
fn root(text: &str, before: Option<char>) -> Option<usize> {
    let b = text.as_bytes();
    let separator = |b: Option<&u8>| matches!(b, Some(b'/' | b'\\'));
    if b.first()?.is_ascii_alphabetic() && b.get(1) == Some(&b':') && separator(b.get(2)) {
        return Some(2);
    }
    let server = text.starts_with(r"\\") && b.get(2).is_some_and(|b| b.is_ascii_alphanumeric());
    // Not the rest of a path whose folder is replaced already.
    if server && before != Some('>') {
        return Some(2);
    }
    ["/Users/", "/home/", "/root/", "/Volumes/", "/media/", "/mnt/"].iter().any(|home| text.starts_with(home)).then_some(0)
}

/// Keep a message for the report.
fn line(text: &str) {
    let mut text = lock(&HIDDEN).clean(text);
    if text.len() > LENGTH {
        text.truncate((0..=LENGTH).rev().find(|n| text.is_char_boundary(*n)).unwrap_or(0));
        text.push_str(" ...");
    }
    let mut recent = lock(&RECENT);
    if recent.len() == LINES {
        recent.pop_front();
    }
    let at = render::timestamp();
    #[cfg(windows)]
    after::line(at, &text);
    recent.push_back((at, text));
}
fn change(how: impl FnOnce(&mut Facts)) {
    let mut facts = lock(&FACTS);
    how(&mut facts);
    #[cfg(windows)]
    after::facts(&facts);
}
/// A graphics card is chosen, and with it the driver's libraries are there.
fn card(text: &str) {
    change(|facts| facts.card = text.into());
    again();
}
/// A graphics device has opened. A driver, or a program that draws over games,
/// may have put handlers of its own in the place of these.
pub fn again() {
    #[cfg(windows)]
    fault::again();
}
/// Be ready for a crash from now on. Until the game is known, its program's name stands for it.
pub fn open() {
    let exe = std::env::current_exe().unwrap_or_default();
    let stem = exe.file_stem().map_or("game".into(), |s| s.to_string_lossy().into_owned());
    set(&crate::storage::data_dir(&stem, None), None, &stem, "unknown, the crash came before it was read".into());
    render::journal::keep(render::journal::Keep { line, card });
    #[cfg(any(windows, target_os = "macos"))]
    fault::watch();
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        let first = !TAKEN.swap(true, Ordering::SeqCst);
        if first {
            let saved = save(panic.to_string(), Some(Calls::here()));
            if let Some(path) = &saved {
                crate::console::say(io::stderr(), &format!("{SAVED}\n{}", path.display()));
            }
            show(&told(&panic.to_string(), saved.as_deref()));
        }
        // The program aborts after a panic, which would start Windows' own
        // error reporting. That may send its report.
        #[cfg(all(windows, panic = "abort"))]
        if first { fault::end(101) } else { fault::wait() }
        // Elsewhere it aborts by itself. A second failure must not do that
        // before the first is reported.
        #[cfg(all(not(windows), panic = "abort"))]
        if !first {
            loop {
                std::thread::park();
            }
        }
        #[cfg(all(target_os = "macos", panic = "abort"))]
        fault::let_go();
        // This panic can be caught, and another failure may follow.
        #[cfg(not(panic = "abort"))]
        if first {
            TAKEN.store(false, Ordering::SeqCst);
        }
    }));
}
/// The game is closing. A driver that fails from here on is reported, but
/// nobody who closed a game wants to click a message away.
pub fn closing() {
    CLOSING.store(true, Ordering::SeqCst);
    #[cfg(windows)]
    after::mark(after::Mark::Closing);
}
/// The program has said all it had to say and returns.
pub fn over() {
    #[cfg(windows)]
    {
        after::mark(after::Mark::Told);
        after::mark(after::Mark::Closing);
    }
}
/// Have a second process report what this one cannot, on Windows. Only for a
/// game that somebody plays. See `after`.
pub fn accompany() {
    #[cfg(windows)]
    after::start(crate::console::quiet());
}
/// Whether this process is that second one. Then it has done its work.
pub fn second() -> bool {
    #[cfg(windows)]
    {
        let mut args = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned());
        if args.next().as_deref() == Some(after::ROLE) {
            after::wait(args);
            return true;
        }
    }
    false
}
/// The main thread is at work until this is dropped or it says so again.
pub struct Rest;
impl Drop for Rest {
    fn drop(&mut self) {
        #[cfg(windows)]
        after::busy(false);
    }
}
pub fn busy() {
    #[cfg(windows)]
    after::busy(true);
}
#[cfg(windows)]
pub use after::answers;
fn show(text: &str) {
    #[cfg(windows)]
    after::mark(after::Mark::Told);
    if !CLOSING.load(Ordering::SeqCst) {
        #[cfg(windows)]
        fault::release_mouse();
        crate::console::show(text);
    }
}
/// Name the game the reports are about. `content` and `data` are its folders.
pub fn game(content: &Path, data: &Path, manifest: &Value) {
    let text = |key: &str| manifest[key].as_str().unwrap_or("unknown");
    set(data, Some(content), text("project"), format!("{}, build {}", text("project"), text("build")));
    lock(&FACTS).known = true;
}
/// The game's name for people and its version, once its settings are read.
pub fn settings(game: &Value) {
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_string();
    let (name, version) = (text(&game["name"]), text(&game["release"]["version"]));
    change(|facts| {
        if !name.is_empty() {
            facts.name = name;
        }
        facts.version = version;
    });
}
fn set(data: &Path, content: Option<&Path>, name: &str, game: String) {
    let whole = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.into());
    let exe = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_path_buf()));
    let mut own = vec![(whole(data), "<game data>")];
    own.extend(content.map(|p| (whole(p), "<game content>")));
    own.extend(exe.map(|p| (p, "<game folder>")));
    *lock(&HIDDEN) = Hidden::new(&own);
    let mut folder = whole(data).join(FOLDER).to_string_lossy().into_owned();
    folder.push(std::path::MAIN_SEPARATOR);
    change(|facts| (facts.folder, facts.name, facts.game, facts.version) = (folder, name.into(), game, String::new()));
}
/// Report a failure that ends the game in order. Returns what to tell the
/// player. A game that was never found has nothing to report.
pub fn ended(reason: &str) -> String {
    if !lock(&FACTS).known {
        return reason.into();
    }
    told(reason, save(reason.into(), None).as_deref())
}
fn told(what: &str, saved: Option<&Path>) -> String {
    match saved {
        Some(path) => format!("{what}\n\n{SAVED}\n{}", path.display()),
        None => what.into(),
    }
}
/// Write a report beside this thread. Whatever holds that up, a lock of the
/// thread that failed or a drive that does not answer, the game still ends.
fn save(what: String, calls: Option<Calls>) -> Option<PathBuf> {
    let (done, wait) = std::sync::mpsc::channel();
    let write = move || {
        let saved = match calls {
            Some(calls) => write(&what, now(), format_args!("\nStack, innermost call first\n{calls}")),
            None => write(&what, now(), format_args!("")),
        };
        #[cfg(windows)]
        if saved.is_some() {
            after::mark(after::Mark::Reported);
        }
        _ = done.send(saved);
    };
    std::thread::Builder::new().name("report".into()).spawn(write).ok()?;
    wait.recv_timeout(PATIENCE).ok()?
}
/// `when` is the time of the failure and how many milliseconds after the start that was.
fn write(what: &str, when: (Time, f64), rest: fmt::Arguments) -> Option<PathBuf> {
    let what = lock(&HIDDEN).clean(what);
    let folder = PathBuf::from(&lock(&FACTS).folder);
    std::fs::create_dir_all(&folder).ok()?;
    let path = folder.join(format!("{}.txt", Name::now()));
    let mut out = File::create_new(&path).ok()?;
    let kept = (|| {
        head(&mut out, format_args!("{what}"), when)?;
        out.write_fmt(rest)?;
        out.flush()
    })();
    if kept.is_err() {
        // Such as a full drive.
        let _ = std::fs::remove_file(&path);
        return None;
    }
    tidy(&folder);
    Some(path)
}
#[cfg(any(windows, target_os = "macos"))]
use fault::Calls;
/// The calls that led to a panic.
#[cfg(not(any(windows, target_os = "macos")))]
struct Calls(std::backtrace::Backtrace);
#[cfg(not(any(windows, target_os = "macos")))]
impl Calls {
    fn here() -> Self {
        Self(std::backtrace::Backtrace::force_capture())
    }
}
#[cfg(not(any(windows, target_os = "macos")))]
impl fmt::Display for Calls {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&lock(&HIDDEN).clean(&self.0.to_string()))
    }
}
fn now() -> (Time, f64) {
    (Time::now(), render::timestamp())
}
/// The part of a report that needs nothing from the thread that failed.
/// It must not allocate.
fn head(out: &mut impl Write, what: fmt::Arguments, (time, after): (Time, f64)) -> io::Result<()> {
    let facts = peek(&FACTS);
    let unknown = "unknown";
    let fact = |pick: fn(&Facts) -> &String| facts.as_deref().map_or(unknown, |f| pick(f).as_str());
    let card = fact(|f| &f.card);
    write!(out, "{} stopped because of an error.\nThis file was written on this computer and has not been sent to anyone.\n\n", fact(|f| &f.name))?;
    writeln!(out, "What happened: {what}")?;
    writeln!(out, "Time:          {time} UTC, {:.1} s after the start", after / 1000.)?;
    writeln!(out, "Game:          {}", fact(|f| &f.game))?;
    let version = fact(|f| &f.version);
    if !version.is_empty() {
        writeln!(out, "Version:       {version}")?;
    }
    writeln!(out, "Engine:        PsychoEngine {}", env!("CARGO_PKG_VERSION"))?;
    writeln!(out, "System:        {}, {}", System, std::env::consts::ARCH)?;
    #[cfg(any(windows, target_os = "macos"))]
    writeln!(out, "Symbols:       {}", fault::Symbols)?;
    writeln!(out, "Graphics card: {}", if card.is_empty() { "none opened" } else { card })?;
    write!(out, "\nLast messages, in seconds after the start\n")?;
    match peek(&RECENT) {
        Some(recent) if recent.is_empty() => writeln!(out, "  none"),
        Some(recent) => recent.iter().try_for_each(|(at, text)| writeln!(out, "  {:.3}  {text}", at / 1000.)),
        None => writeln!(out, "  lost, the crash came while one was written"),
    }
}
/// Keep the newest reports, each with its dump. Other files are left alone.
fn tidy(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut names: Vec<String> = entries.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| ours(n)).collect();
    names.sort();
    let mut stems: Vec<&str> = names.iter().map(|n| &n[..n.len() - 4]).collect();
    stems.dedup();
    let old = &stems[..stems.len().saturating_sub(KEPT)];
    for name in names.iter().filter(|n| old.contains(&&n[..n.len() - 4])) {
        let _ = std::fs::remove_file(folder.join(name));
    }
}
/// Whether a file has the name of a report: `2026-12-23-141530250-1234.txt` or `.dmp`.
fn ours(name: &str) -> bool {
    let Some((stem, "txt" | "dmp")) = name.rsplit_once('.') else { return false };
    let parts: Vec<_> = stem.split('-').collect();
    parts.len() == 5 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) && [4, 2, 2, 9].iter().zip(&parts).all(|(n, p)| p.len() == *n)
}

/// The time in UTC, worked out here because it must not allocate.
#[derive(Clone, Copy)]
struct Time {
    date: [u64; 3],
    clock: [u64; 3],
}
impl Time {
    fn now() -> Self {
        Self::at(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs()))
    }
    fn at(seconds: u64) -> Self {
        // Days are counted from 1 March of year 0, so a leap day ends its year.
        let days = seconds / 86400 + 719_468;
        let (era, day) = (days / 146_097, days % 146_097);
        let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
        let day = day - (365 * year + year / 4 - year / 100);
        let month = (5 * day + 2) / 153;
        let date = [era * 400 + year + u64::from(month >= 10), if month < 10 { month + 3 } else { month - 9 }, day - (153 * month + 2) / 5 + 1];
        Self { date, clock: [seconds / 3600 % 24, seconds / 60 % 60, seconds % 60] }
    }
}
impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let ([y, m, d], [h, min, s]) = (self.date, self.clock);
        write!(f, "{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}")
    }
}
/// A report's file name without its ending. Names sort by time.
struct Name(Time, u32, u32);
impl Name {
    fn now() -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self(Time::at(now.as_secs()), now.subsec_millis(), std::process::id())
    }
}
impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let ([y, m, d], [h, min, s]) = (self.0.date, self.0.clock);
        write!(f, "{y:04}-{m:02}-{d:02}-{h:02}{min:02}{s:02}{:03}-{}", self.1, self.2)
    }
}
struct System;
impl fmt::Display for System {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        #[cfg(windows)]
        if let Some([major, minor, build]) = fault::version() {
            return write!(f, "Windows {major}.{minor}.{build}");
        }
        #[cfg(target_os = "macos")]
        return fault::Version.fmt(f);
        #[cfg(not(target_os = "macos"))]
        f.write_str(std::env::consts::OS)
    }
}

/// Ways to fail on purpose, for `--crash-test`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trial {
    Panic,
    Fault,
    Overflow,
    Abort,
    Device,
}
impl Trial {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "panic" => Self::Panic,
            "fault" => Self::Fault,
            "overflow" => Self::Overflow,
            "abort" => Self::Abort,
            "device" => Self::Device,
            _ => return None,
        })
    }
    /// `lose` takes the graphics device away.
    pub fn run(self, lose: impl FnOnce()) {
        render::journal::say(&format!("--crash-test: {self:?}"));
        self.fail(lose);
    }
    fn fail(self, lose: impl FnOnce()) {
        fn deeper(n: u64) -> u64 {
            let here = std::hint::black_box([n; 64]);
            if n == u64::MAX { 0 } else { deeper(n + 1) + here[7] }
        }
        match self {
            Self::Panic => panic!("--crash-test asked for this panic"),
            // SAFETY: none. No program has memory at this address, and the
            // fault is what was asked for.
            Self::Fault => unsafe { std::ptr::write_volatile(std::hint::black_box(8usize) as *mut u64, 1) },
            Self::Overflow => _ = std::hint::black_box(deeper(0)),
            // On Windows a fast fail, which no handler in the game sees.
            Self::Abort => std::process::abort(),
            Self::Device => lose(),
        }
    }
}

#[cfg(windows)]
#[path = "crash/after.rs"]
mod after;
#[cfg(windows)]
#[path = "crash/fault.rs"]
mod fault;
#[cfg(target_os = "macos")]
#[path = "crash/signal.rs"]
mod fault;
#[cfg(test)]
#[path = "crash/tests.rs"]
mod tests;
