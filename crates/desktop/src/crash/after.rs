//! What is left to say after a game on Windows ended in a way that no handler
//! in it can see: a fast fail, memory that the system refused, or an end from
//! outside.
//!
//! The game starts its own program a second time, which only waits for the
//! game to end. Both share a page of memory with the facts and messages of a
//! report. If the game neither closed nor left a report, the second process
//! writes one with the exit code. Then it ends too.
//!
//! It gets two handles and nothing else, neither a name that another copy
//! could find nor a file or folder of the game.
use super::{FACTS, LINES, RECENT, Time, lock, told, write};
use render::journal;
use std::{
    cell::UnsafeCell,
    ffi::c_void,
    io,
    mem::{size_of, zeroed},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering::SeqCst},
};
use windows_sys::Win32::{
    Foundation::{DuplicateHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
    System::{
        LibraryLoader::GetModuleFileNameW,
        Memory::{CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE},
        SystemInformation::GetSystemDirectoryW,
        Threading::{
            CREATE_NO_WINDOW, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, INFINITE,
            InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
            SetProcessWorkingSetSize, UpdateProcThreadAttribute, WaitForSingleObject,
        },
        WindowsProgramming::QueryUnbiasedInterruptTime,
    },
};

/// The program's first argument in the second process.
pub const ROLE: &str = "--after-game";
/// Windows itself says that a window does not answer after so long.
const HANGS: u64 = 5000;

/// What has happened to the game so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Mark {
    /// The player or the game has closed it.
    Closing = 1,
    /// The game has written a report itself.
    Reported = 2,
    /// The game has shown its message itself.
    Told = 4,
    /// Messages go to a terminal or nowhere, not to a box on the screen.
    Quiet = 8,
}
/// A text that is whole or missing, even if the game ends while it is written.
#[repr(C)]
struct Slot<const N: usize> {
    /// One more than the bytes. Zero is no text.
    length: AtomicU32,
    text: UnsafeCell<[u8; N]>,
}
impl<const N: usize> Slot<N> {
    /// Only one thread at a time, which the callers' locks see to.
    fn put(&self, text: &str) {
        self.length.store(0, SeqCst);
        if text.len() <= N {
            // SAFETY: the slot has room, and nobody reads it while the length is zero.
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), self.text.get().cast(), text.len()) };
            self.length.store(text.len() as u32 + 1, SeqCst);
        }
    }
    /// Only after the game has ended.
    fn get(&self) -> Option<String> {
        let length = (self.length.load(SeqCst) as usize).checked_sub(1).filter(|n| *n <= N)?;
        // SAFETY: nobody writes any more.
        let text = unsafe { &*self.text.get() };
        String::from_utf8(text[..length].to_vec()).ok()
    }
}
#[repr(C)]
struct Page {
    marks: AtomicU32,
    /// Since when the main thread has been at work without a pause, or zero.
    busy: AtomicU64,
    folder: Slot<4096>,
    name: Slot<1024>,
    game: Slot<1024>,
    version: Slot<256>,
    card: Slot<1024>,
    /// How many messages there were.
    count: AtomicU32,
    lines: [(AtomicU64, Slot<1016>); LINES],
}
const _: () = assert!(size_of::<Page>() < 1 << 16 && super::LENGTH + 4 <= 1016);
static PAGE: AtomicPtr<Page> = AtomicPtr::new(null_mut());
/// The second process has started.
static RUNS: AtomicBool = AtomicBool::new(false);
pub fn runs() -> bool {
    RUNS.load(SeqCst)
}
fn page() -> Option<&'static Page> {
    // SAFETY: the memory stays until the process ends.
    unsafe { PAGE.load(SeqCst).as_ref() }
}

pub fn mark(what: Mark) {
    if let Some(page) = page() {
        page.marks.fetch_or(what as u32, SeqCst);
    }
}
/// The main thread begins or ends a piece of work.
pub fn busy(works: bool) {
    if let Some(page) = page() {
        page.busy.store(if works { clock() } else { 0 }, SeqCst);
    }
}
/// The window of a main thread at work has just answered Windows, as while a
/// player drags it.
pub fn answers() {
    if let Some(page) = page().filter(|p| p.busy.load(SeqCst) != 0) {
        page.busy.store(clock(), SeqCst);
    }
}
/// Milliseconds that this computer was awake. The same in every process.
fn clock() -> u64 {
    let mut time = 0;
    // SAFETY: a plain call.
    unsafe { QueryUnbiasedInterruptTime(&mut time) };
    (time / 10_000).max(1)
}
/// The facts have changed. The caller holds their lock.
pub fn facts(facts: &super::Facts) {
    if let Some(page) = page() {
        page.folder.put(&facts.folder);
        page.name.put(&facts.name);
        page.game.put(&facts.game);
        page.version.put(&facts.version);
        page.card.put(&facts.card);
    }
}
/// A new message. The caller holds the lock of the messages.
pub fn line(at: f64, text: &str) {
    if let Some(page) = page() {
        let count = page.count.load(SeqCst);
        let (time, slot) = &page.lines[count as usize % LINES];
        slot.length.store(0, SeqCst);
        time.store(at.to_bits(), SeqCst);
        slot.put(text);
        page.count.store(count + 1, SeqCst);
    }
}

fn check(done: i32) -> io::Result<()> {
    if done == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}
/// Start the second process beside the game, which goes on without it if that
/// fails. `quiet` if nobody is there to read a message box.
pub fn start(quiet: bool) {
    let begin = move || {
        if let Err(e) = begin(quiet) {
            journal::say(&format!("Some crashes will leave no report, because the process that watches for them did not start: {e}"));
        }
    };
    let _ = std::thread::Builder::new().name("after the game".into()).spawn(begin);
}
/// Returns the ID of the second process.
pub fn begin(quiet: bool) -> io::Result<u32> {
    // SAFETY: plain calls. Each handle has one owner here, and the memory is
    // never given back.
    unsafe {
        let memory = CreateFileMappingW(INVALID_HANDLE_VALUE, null(), PAGE_READWRITE, 0, size_of::<Page>() as u32, null());
        check(i32::from(!memory.is_null()))?;
        let memory = OwnedHandle::from_raw_handle(memory);
        let shared = MapViewOfFile(memory.as_raw_handle(), FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, size_of::<Page>()).Value.cast::<Page>();
        check(i32::from(!shared.is_null()))?;
        // Windows hands it out filled with zeros, which is a page without texts.
        if quiet {
            (*shared).marks.store(Mark::Quiet as u32, SeqCst);
        }
        {
            // Both locks, so that nothing is lost or comes twice.
            let (now, recent) = (lock(&FACTS), lock(&RECENT));
            PAGE.store(shared, SeqCst);
            facts(&now);
            recent.iter().for_each(|(at, text)| line(*at, text));
        }
        let inherited = |handle: HANDLE, access: u32| {
            let mut copy = null_mut();
            check(DuplicateHandle(GetCurrentProcess(), handle, GetCurrentProcess(), &mut copy, access, 1, 0)).map(|()| OwnedHandle::from_raw_handle(copy))
        };
        let game = inherited(GetCurrentProcess(), PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION)?;
        let memory = inherited(memory.as_raw_handle(), FILE_MAP_READ)?;
        let id = second(&[game.as_raw_handle(), memory.as_raw_handle()])?;
        RUNS.store(true, SeqCst);
        Ok(id)
    }
}
/// Run this program again with these handles and no others.
fn second(handles: &[HANDLE; 2]) -> io::Result<u32> {
    let mut exe = vec![0u16; 1 << 15];
    let mut folder = [0u16; 512];
    // SAFETY: every length is that of its buffer. The list of attributes and
    // what it points to outlive the call that uses them.
    unsafe {
        let length = GetModuleFileNameW(null_mut(), exe.as_mut_ptr(), exe.len() as u32) as usize;
        check(length as i32)?;
        exe.truncate(length);
        // Not the game's folder, which could then not be moved or deleted.
        check(GetSystemDirectoryW(folder.as_mut_ptr(), folder.len() as u32 - 1) as i32)?;
        // A test's program takes the names of tests.
        let role = if cfg!(test) { "crash::tests::second --exact" } else { ROLE };
        let quote = u16::from(b'"');
        let rest = format!(" {role} {:x} {:x}\0", handles[0] as usize, handles[1] as usize);
        let mut line: Vec<u16> = [quote].into_iter().chain(exe.iter().copied()).chain([quote]).chain(rest.encode_utf16()).collect();
        exe.push(0);

        let mut size = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = list.as_mut_ptr().cast::<c_void>();
        check(InitializeProcThreadAttributeList(list, 1, 0, &mut size))?;
        let mut about: STARTUPINFOEXW = zeroed();
        about.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        about.lpAttributeList = list;
        // No terminal and no file that the game writes to.
        about.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        let mut made: PROCESS_INFORMATION = zeroed();
        let done = check(UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, handles.as_ptr().cast(), size_of_val(handles), null_mut(), null())).and_then(|()| {
            check(CreateProcessW(exe.as_ptr(), line.as_mut_ptr(), null(), null(), 1, EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW, null(), folder.as_ptr(), &about.StartupInfo, &mut made))
        });
        DeleteProcThreadAttributeList(list);
        done?;
        drop((OwnedHandle::from_raw_handle(made.hProcess), OwnedHandle::from_raw_handle(made.hThread)));
        Ok(made.dwProcessId)
    }
}

/// The second process, from its start to its end. `handles` are its arguments
/// after `ROLE`.
pub fn wait(mut handles: impl Iterator<Item = String>) -> Option<()> {
    let mut handle = || usize::from_str_radix(&handles.next()?, 16).ok().map(|h| h as HANDLE);
    let (game, memory) = (handle()?, handle()?);
    // SAFETY: the game passed these handles on. If somebody else wrote the
    // arguments, the calls fail.
    let (page, code, [begun, ended]) = unsafe {
        let page = MapViewOfFile(memory, FILE_MAP_READ, 0, 0, size_of::<Page>()).Value.cast::<Page>().as_ref()?;
        // It will not do anything for hours, so its memory can go to others.
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        if WaitForSingleObject(game, INFINITE) != WAIT_OBJECT_0 {
            return None;
        }
        let (mut code, mut times) = (0, [FILETIME::default(); 4]);
        let [begun, ended, kernel, user] = &mut times;
        check(GetExitCodeProcess(game, &mut code)).and(check(GetProcessTimes(game, begun, ended, kernel, user))).ok()?;
        (page, code, [times[0], times[1]].map(|t| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)))
    };
    let busy = page.busy.load(SeqCst);
    let hung = if busy == 0 { 0 } else { clock().saturating_sub(busy) };
    let End { what, write: writes, show } = end(page.marks.load(SeqCst), code, hung)?;
    {
        let mut facts = lock(&FACTS);
        let get = |text: Option<String>| text.unwrap_or_else(|| "unknown".into());
        // Without the folder there is no place for a report.
        facts.folder = page.folder.get()?;
        (facts.name, facts.game, facts.card) = (get(page.name.get()), get(page.game.get()), get(page.card.get()));
        facts.version = page.version.get().unwrap_or_default();
        let count = page.count.load(SeqCst);
        let lines = (count.saturating_sub(LINES as u32)..count).map(|i| &page.lines[i as usize % LINES]);
        *lock(&RECENT) = lines.filter_map(|(at, slot)| Some((f64::from_bits(at.load(SeqCst)), slot.get()?))).collect();
    }
    // Windows counts tenths of a microsecond since the year 1601.
    let when = (Time::at((ended / 10_000_000).saturating_sub(11_644_473_600)), ended.saturating_sub(begun) as f64 / 10_000.);
    let saved = if writes {
        write(&what, when, format_args!("\nStack: none. The game had ended already when this was written.\n"))
    } else {
        Some(PathBuf::from(&lock(&FACTS).folder))
    };
    if show {
        crate::console::show(&told(&format!("The game stopped because of an error: {what}."), saved.as_deref()));
    }
    Some(())
}
#[derive(Debug, PartialEq)]
struct End {
    what: String,
    /// The game left no report.
    write: bool,
    /// The player has not been told and should be.
    show: bool,
}
/// What an end means. Nothing if it is an ordinary one or the game has said
/// everything itself. `hung` is how long its main thread had not answered.
fn end(marks: u32, code: u32, hung: u64) -> Option<End> {
    let has = |mark: Mark| marks & mark as u32 != 0;
    // Windows' own codes for errors begin here. Ctrl+C in a terminal is one,
    // though it is no error, and so is the end of a window that does not answer.
    let error = code >= 0xc000_0000 && !matches!(code, 0xc000_013a | 0xcfff_ffff);
    if code == 0xc000_013a || has(Mark::Closing) && !error {
        return None;
    }
    let what = match code {
        0xc000_0409 => "the game stopped itself at once, because it found its memory damaged, got no more of it, or a library gave up",
        0xc000_0374 => super::DAMAGE,
        0xc000_0005 => "access violation",
        0xc000_00fd => "stack overflow",
        0xcfff_ffff => "Windows ended the game because it did not answer",
        _ if error => "an error that the game could not report itself",
        _ => "the game was ended from outside, such as by the Task Manager, or by a library",
    };
    // After an error Windows' own reporting can hold the process for seconds,
    // which looks the same from here.
    let hung = if hung >= HANGS && !error { format!("the game was hanging, its main thread had not answered for {} s. Then: ", hung / 1000) } else { String::new() };
    let end = End { what: format!("{hung}{what} (code {code:#010x})"), write: !has(Mark::Reported), show: error && !has(Mark::Told) && !has(Mark::Closing) && !has(Mark::Quiet) };
    (end.write || end.show).then_some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_end_says_nothing() {
        const CLOSING: u32 = Mark::Closing as u32;
        const DONE: u32 = Mark::Reported as u32 | Mark::Told as u32;
        let ends = |marks, code| end(marks, code, 0).map(|e| (e.write, e.show));
        // Closed, closed with a last save that took too long, ended by a click
        // on a closing game, and Ctrl+C.
        for (marks, code) in [(CLOSING, 0), (CLOSING, 1), (CLOSING, 0xcfff_ffff), (0, 0xc000_013a), (DONE, 101), (DONE, 0xc000_0005), (DONE | CLOSING, 1)] {
            assert_eq!(ends(marks, code), None, "{marks} {code:#x}");
        }
        // An error, one while it closes, and one that the game only half told.
        assert_eq!(ends(0, 0xc000_0409), Some((true, true)));
        assert_eq!(ends(CLOSING, 0xc000_0409), Some((true, false)));
        assert_eq!(ends(Mark::Reported as u32, 0xc000_0374), Some((false, true)));
        assert_eq!(ends(Mark::Told as u32, 0xc000_0005), Some((true, false)));
        assert_eq!(ends(Mark::Quiet as u32, 0xc000_0409), Some((true, false)));
        // From outside or by a library, which could also give zero.
        for code in [0, 1, 3, 0xcfff_ffff] {
            assert_eq!(ends(0, code), Some((true, false)));
        }
    }
    #[test]
    fn a_game_that_hung_is_said_to_have() {
        let what = |hung| end(0, 1, hung).unwrap().what;
        assert!(what(4999).starts_with("the game was ended from outside"));
        assert!(end(0, 0xc000_0409, 42_900).unwrap().what.starts_with("the game stopped itself at once"));
        assert!(end(0, 0xcfff_ffff, 42_900).unwrap().what.starts_with("the game was hanging"));
        assert!(what(42_900).starts_with("the game was hanging, its main thread had not answered for 42 s. Then: the game was ended from outside"));
    }
    #[test]
    fn a_text_is_whole_or_missing() {
        // SAFETY: a page of zeros is one without texts.
        let page: Box<Page> = unsafe { Box::new(zeroed()) };
        assert_eq!(page.name.get(), None);
        page.name.put("");
        assert_eq!(page.name.get().as_deref(), Some(""));
        page.name.put("Zoë");
        assert_eq!(page.name.get().as_deref(), Some("Zoë"));
        page.version.put(&"x".repeat(257));
        assert_eq!(page.version.get(), None);
        page.name.length.store(3, SeqCst);
        assert_eq!(page.name.get().as_deref(), Some("Zo"));
        page.name.length.store(u32::MAX, SeqCst);
        assert_eq!(page.name.get(), None);
    }
}
