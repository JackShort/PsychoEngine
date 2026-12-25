//! Native faults on Windows: access violations, stack overflows and
//! exceptions nobody caught, in the player or in a library such as a graphics
//! driver.
//!
//! The thread that failed only wakes the one that waits here, because it may
//! have no stack left. The text is written first and without allocating, since
//! the heap may be locked or damaged. Then come the memory dump and the
//! message box, which Windows' own functions make and which can hang on such a
//! heap. The player ends after a while if they do.
//!
//! Windows ends a program past its filter for faults when the heap is damaged
//! or a library gives up. `watch` has a handler for each of these. What still
//! leaves no report is an end without any exception, and a fast fail, which no
//! handler sees.
use super::{DAMAGE, FACTS, Name, PATIENCE, SAVED, TAKEN, head, peek, now, tidy, told};
use std::{
    fmt,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    mem::{size_of, transmute, zeroed},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicUsize, Ordering::SeqCst},
};
use windows_sys::Wdk::{
    Foundation::OBJECT_ATTRIBUTES,
    Storage::FileSystem::{FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN_IF, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile},
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, HMODULE, OBJ_CASE_INSENSITIVE, S_FALSE, UNICODE_STRING, WAIT_TIMEOUT},
    Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, SYNCHRONIZE},
    System::{
        Diagnostics::Debug::{
            AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, EXCEPTION_RECORD, FunctionTableStream, IncludeThreadCallback, IsProcessSnapshotCallback, MINIDUMP_CALLBACK_INFORMATION, MINIDUMP_CALLBACK_INPUT, MINIDUMP_CALLBACK_OUTPUT, MINIDUMP_EXCEPTION_INFORMATION, MINIDUMP_TYPE, MiniDumpFilterMemory, MiniDumpFilterModulePaths, MiniDumpWithUnloadedModules, RtlCaptureContext, RtlCaptureStackBackTrace, RtlLookupFunctionEntry, RtlVirtualUnwind,
            SetUnhandledExceptionFilter,
        },
        Diagnostics::ProcessSnapshotting::{PSS_CAPTURE_THREAD_CONTEXT, PSS_CAPTURE_THREADS, PSS_CAPTURE_VA_CLONE, PssCaptureSnapshot, PssFreeSnapshot},
        LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        SystemInformation::OSVERSIONINFOW,
        Threading::{CreateEventW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetCurrentThreadStackLimits, INFINITE, SetEvent, Sleep, TerminateProcess, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::ClipCursor,
};
#[cfg(target_arch = "x86_64")]
use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_ALL_AMD64;
#[cfg(target_arch = "aarch64")]
use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_ALL_ARM64;
use windows_sys::core::BOOL;

/// All registers of a thread.
#[cfg(target_arch = "x86_64")]
const REGISTERS: u32 = CONTEXT_ALL_AMD64;
#[cfg(target_arch = "aarch64")]
const REGISTERS: u32 = CONTEXT_ALL_ARM64;
/// Windows gives this when it finds the heap damaged.
const DAMAGED: u32 = 0xc000_0374;
/// A program that gives up, and Windows' numbers for the two reasons that come
/// here. Without the handlers it would end with the same.
const GAVE_UP: u32 = 0xc000_0409;
const ABORTED: usize = 7;
const INVALID: usize = 5;
/// The most frames of a stack.
const FRAMES: usize = 100;

static WAKE: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
static DONE: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
static FAULT: AtomicPtr<EXCEPTION_POINTERS> = AtomicPtr::new(null_mut());
static FAILED: AtomicU32 = AtomicU32::new(0);
static MAIN: AtomicU32 = AtomicU32::new(0);
static WATCHER: AtomicU32 = AtomicU32::new(0);
/// The stack of the thread that failed.
static STACK: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
/// Counts the parts that are done. The last one waits for the player.
static PART: AtomicU32 = AtomicU32::new(0);
const SHOWING: u32 = 3;
/// Whether the text of the report is whole.
static READY: AtomicBool = AtomicBool::new(false);
static KEPT: AtomicBool = AtomicBool::new(false);
/// Set by the thread that tells the player.
static TOLD: AtomicBool = AtomicBool::new(false);

/// Watch for faults from now on. Called on the main thread.
pub fn watch() {
    // SAFETY: plain calls. The events stay open until the process ends.
    unsafe {
        MAIN.store(GetCurrentThreadId(), SeqCst);
        WAKE.store(CreateEventW(null(), 0, 0, null()), SeqCst);
        DONE.store(CreateEventW(null(), 0, 0, null()), SeqCst);
    }
    if WAKE.load(SeqCst).is_null() || DONE.load(SeqCst).is_null() {
        return;
    }
    let watcher = std::thread::Builder::new().name("crash report".into()).stack_size(1 << 20).spawn(|| {
        // SAFETY: a plain call.
        WATCHER.store(unsafe { GetCurrentThreadId() }, SeqCst);
        // Loading a library later could wait for a lock of the thread that failed.
        let dump = writer();
        // SAFETY: the event is open. The filter below waits until DONE is
        // set, so what it points to stays valid.
        unsafe {
            WaitForSingleObject(WAKE.load(SeqCst), INFINITE);
            report(&*FAULT.load(SeqCst), dump);
            SetEvent(DONE.load(SeqCst));
        }
    });
    if watcher.is_ok() {
        // SAFETY: the handler lives as long as the program.
        unsafe { AddVectoredExceptionHandler(1, Some(damaged)) };
        READY.store(true, SeqCst);
        again();
    }
}
/// Take the places back that a library may have taken for itself, such as a
/// graphics driver or a program that draws over games.
pub fn again() {
    if READY.load(SeqCst) {
        // SAFETY: the functions live as long as the program.
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        }
        let runtime = shared();
        if !runtime.is_null() {
            // SAFETY: the two functions have these types in every version.
            unsafe {
                SHARED[0].store(GetProcAddress(runtime, windows_sys::s!("signal")).map_or(0, |f| f as usize), SeqCst);
                SHARED[1].store(GetProcAddress(runtime, windows_sys::s!("_set_invalid_parameter_handler")).map_or(0, |f| f as usize), SeqCst);
            }
        }
        catch();
    }
}
/// The C runtime that comes with Windows, which many libraries share. The
/// player has one of its own inside, except in a build for development.
fn shared() -> HMODULE {
    // SAFETY: a plain call. Null if no library has asked for it.
    unsafe { GetModuleHandleW(windows_sys::w!("ucrtbase.dll")) }
}
/// Its `signal` and `_set_invalid_parameter_handler`, or zero.
static SHARED: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// Hear of it when either runtime gives up. After `abort` the program ends
/// even if a handler returns, so ours takes the place of any other. After an
/// invalid argument it goes on if the handler returns: the call only fails. So
/// a library that has set such a handler keeps it.
fn catch() {
    // SAFETY: the handlers live as long as the program. `SHARED` holds
    // functions of these types, and an `Option` of one is null for zero.
    unsafe {
        let theirs = SHARED.each_ref().map(|f| f.load(SeqCst));
        for set in [Some(signal as Signal), std::mem::transmute::<usize, Option<Signal>>(theirs[0])].into_iter().flatten() {
            set(SIGABRT, Some(aborted));
        }
        for set in [Some(_set_invalid_parameter_handler as SetInvalid), std::mem::transmute::<usize, Option<SetInvalid>>(theirs[1])].into_iter().flatten() {
            let before = set(Some(invalid));
            if before.is_some_and(|f| f as usize != invalid as Invalid as usize) {
                set(before);
            }
        }
    }
}
type Abort = unsafe extern "C" fn(i32);
type Signal = unsafe extern "C" fn(i32, Option<Abort>) -> Option<Abort>;
type SetInvalid = unsafe extern "C" fn(Option<Invalid>) -> Option<Invalid>;
const SIGABRT: i32 = 22;
type Invalid = unsafe extern "C" fn(*const u16, *const u16, *const u16, u32, usize);
// Of the C runtime in this program. A library that brings a third one ends by
// a fast fail.
unsafe extern "C" {
    fn signal(which: i32, handler: Option<Abort>) -> Option<Abort>;
    fn _set_invalid_parameter_handler(handler: Option<Invalid>) -> Option<Invalid>;
}
/// Sees every exception first, also those that a library catches itself. So it
/// does nothing but compare.
unsafe extern "system" fn damaged(fault: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: Windows passes a valid record.
    unsafe {
        if (*(*fault).ExceptionRecord).ExceptionCode as u32 != DAMAGED {
            return 0;
        }
        filter(fault)
    }
}
unsafe extern "C" fn aborted(_: i32) {
    // The runtime forgets a handler that it has called. Another thread that
    // gives up must not end the program during the report.
    catch();
    gave_up(ABORTED)
}
unsafe extern "C" fn invalid(_: *const u16, _: *const u16, _: *const u16, _: u32, _: usize) {
    gave_up(INVALID)
}
/// Report a library that found an error, as if it were a fault at the place
/// that called the C runtime.
fn gave_up(why: usize) {
    // SAFETY: plain data, and Windows fills in the registers of this thread.
    // `filter` does not return.
    unsafe {
        let mut registers: Registers = zeroed();
        RtlCaptureContext(&mut registers.0);
        let mut calls = [null_mut(); 16];
        let count = RtlCaptureStackBackTrace(2, calls.len() as u32, calls.as_mut_ptr(), null_mut());
        let runtime = shared();
        let caller = calls[..count.into()].iter().find(|at| module(**at as usize) != runtime).copied().unwrap_or(null_mut());
        let mut record = EXCEPTION_RECORD { ExceptionCode: GAVE_UP as i32, ExceptionAddress: caller, NumberParameters: 1, ..zeroed() };
        record.ExceptionInformation[0] = why;
        filter(&EXCEPTION_POINTERS { ExceptionRecord: &mut record, ContextRecord: &mut registers.0 });
    }
}
/// The module that an address belongs to. Takes no reference.
fn module(at: usize) -> HMODULE {
    let mut module = null_mut();
    // SAFETY: the flags make this look an address up.
    unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, at as *const u16, &mut module) };
    module
}
/// End the process without Windows' own error reporting, which may send a report.
pub fn end(code: u32) -> ! {
    // SAFETY: nothing runs after it.
    unsafe { TerminateProcess(GetCurrentProcess(), code) };
    std::process::abort()
}
/// Let the thread that reports end the process.
pub fn wait() -> ! {
    loop {
        // SAFETY: a plain call.
        unsafe { Sleep(INFINITE) }
    }
}
/// Runs on the thread that failed, with as little of its stack as possible.
unsafe extern "system" fn filter(fault: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: Windows passes a valid record. The rest are plain calls.
    unsafe {
        let code = (*(*fault).ExceptionRecord).ExceptionCode as u32;
        let me = GetCurrentThreadId();
        // The report itself failed.
        if me == WATCHER.load(SeqCst) || me == FAILED.load(SeqCst) {
            end(code);
        }
        if TAKEN.swap(true, SeqCst) {
            wait();
        }
        let (mut low, mut high) = (0, 0);
        GetCurrentThreadStackLimits(&mut low, &mut high);
        STACK[0].store(low, SeqCst);
        STACK[1].store(high, SeqCst);
        FAILED.store(me, SeqCst);
        FAULT.store(fault.cast_mut(), SeqCst);
        SetEvent(WAKE.load(SeqCst));
        loop {
            let part = PART.load(SeqCst);
            if WaitForSingleObject(DONE.load(SeqCst), PATIENCE.as_millis() as u32) != WAIT_TIMEOUT {
                if code == DAMAGED {
                    tell_without_memory(&*fault);
                }
                end(code);
            }
            if part == PART.load(SeqCst) && part != SHOWING {
                // It hangs, mostly on a lock that this thread holds, such as
                // the heap's. So this thread can go on where that one cannot.
                tell(&*fault, KEPT.load(SeqCst).then(folder).as_deref());
                end(code);
            }
        }
    }
}

/// Blank the dump's table of functions. Windows writes parts of its heap there
/// that it never filled, where pieces of any text can be left, such as paths.
/// Debuggers read the table from the programs themselves.
fn without_scraps(mut file: &File) -> io::Result<()> {
    let mut read = |at: u32| {
        let mut word = [0; 4];
        file.seek(SeekFrom::Start(at.into()))?;
        file.read_exact(&mut word).map(|()| u32::from_le_bytes(word))
    };
    // The header holds the count and place of the streams, which are a kind,
    // a size and a place each.
    let (count, list) = (read(8)?, read(12)?);
    for i in 0..count {
        let entry = list + 12 * i;
        if read(entry)? == FunctionTableStream as u32 {
            let (size, at) = (read(entry + 4)?, read(entry + 8)?);
            file.seek(SeekFrom::Start(at.into()))?;
            io::copy(&mut io::repeat(0).take(size.into()), &mut file)?;
            file.seek(SeekFrom::Start(entry.into()))?;
            file.write_all(&[0; 12])?;
            return without_scraps(file);
        }
    }
    Ok(())
}
type Writer = unsafe extern "system" fn(HANDLE, u32, HANDLE, MINIDUMP_TYPE, *const MINIDUMP_EXCEPTION_INFORMATION, *const core::ffi::c_void, *const MINIDUMP_CALLBACK_INFORMATION) -> BOOL;
/// `MiniDumpWriteDump` from the system folder, not from beside the game.
fn writer() -> Option<Writer> {
    let name: Vec<u16> = "dbghelp.dll\0".encode_utf16().collect();
    // SAFETY: both names end in NUL, and the type is the one Windows documents.
    unsafe {
        let library = LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if library.is_null() {
            return None;
        }
        GetProcAddress(library, c"MiniDumpWriteDump".as_ptr().cast()).map(|f| transmute::<unsafe extern "system" fn() -> isize, Writer>(f))
    }
}

/// Take the loader's lock for a while.
#[cfg(test)]
pub fn load_a_library() {
    let name: Vec<u16> = "winmm.dll\0".encode_utf16().collect();
    // SAFETY: the name ends in NUL, and the handle is this call's own.
    unsafe {
        windows_sys::Win32::Foundation::FreeLibrary(LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32));
    }
}
/// Leaves this thread out of the dump. It knows the report's path, and Windows
/// does not filter the stack of the thread that writes. Also says that the dump
/// is of a snapshot.
unsafe extern "system" fn others(_: *mut core::ffi::c_void, about: *const MINIDUMP_CALLBACK_INPUT, answer: *mut MINIDUMP_CALLBACK_OUTPUT) -> BOOL {
    // SAFETY: Windows passes valid structures, and the kind names the unions' field.
    unsafe {
        if (*about).CallbackType == IsProcessSnapshotCallback as u32 {
            (*answer).Anonymous.Status = S_FALSE;
            return 1;
        }
        ((*about).CallbackType != IncludeThreadCallback as u32 || (*about).Anonymous.IncludeThread.ThreadId != WATCHER.load(SeqCst)) as BOOL
    }
}

/// SAFETY: `fault` is the record of a thread that is still held in the filter.
unsafe fn report(fault: &EXCEPTION_POINTERS, dump: Option<Writer>) {
    let what = What(fault);
    let name = Name::now();
    let text = create(&name, "txt");
    if let Some(file) = &text {
        let mut out = file;
        let kept = (|| {
            head(&mut out, format_args!("{what}"), now())?;
            let main = FAILED.load(SeqCst) == MAIN.load(SeqCst);
            write!(out, "\nStack of the {} thread, innermost call first\n", if main { "main" } else { "failed" })?;
            // SAFETY: as above.
            unsafe { stack_of(&mut out, *fault.ContextRecord) }
        })()
        .is_ok();
        KEPT.store(kept, SeqCst);
        if kept {
            super::after::mark(super::after::Mark::Reported);
        }
    }
    if (unsafe { *fault.ExceptionRecord }).ExceptionCode as u32 == DAMAGED {
        // All that follows needs the heap. The thread that failed tells the
        // player, because it may hold the heap's lock.
        if let Some(file) = &text {
            let mut out = file;
            let _ = write!(out, "\nMemory dump: none, because the heap is damaged.\n");
        }
        return;
    }
    PART.store(1, SeqCst);
    let made = dump.and_then(|dump| {
        let file = create(&name, "dmp")?;
        let about = MINIDUMP_EXCEPTION_INFORMATION { ThreadId: FAILED.load(SeqCst), ExceptionPointers: std::ptr::from_ref(fault).cast_mut(), ClientPointers: 0 };
        // The filters leave out what a stack holds besides addresses, and the
        // folders of the modules.
        let kind = MiniDumpFilterMemory | MiniDumpFilterModulePaths | MiniDumpWithUnloadedModules;
        let others = MINIDUMP_CALLBACK_INFORMATION { CallbackRoutine: Some(others), CallbackParam: null_mut() };
        // Of a process that runs, Windows would pause every other thread. One
        // that holds a lock the dump needs would hold it for good, and the
        // thread that ends the player after a while would be paused with it.
        // SAFETY: the handles are open and the record outlives the calls.
        let done = unsafe {
            let mut snapshot = null_mut();
            let what = PSS_CAPTURE_VA_CLONE | PSS_CAPTURE_THREADS | PSS_CAPTURE_THREAD_CONTEXT;
            if PssCaptureSnapshot(GetCurrentProcess(), what, REGISTERS, &mut snapshot) != 0 {
                return None;
            }
            let done = dump(snapshot, GetCurrentProcessId(), file.as_raw_handle(), kind, &about, null(), &others);
            PssFreeSnapshot(GetCurrentProcess(), snapshot);
            done
        };
        // Better none than one that may name the player.
        if done == 0 || without_scraps(&file).is_err() {
            return None;
        }
        Some(())
    });
    if let Some(file) = &text {
        let mut out = file;
        let _ = match made {
            Some(()) => write!(out, "\nMemory dump: {name}.dmp, beside this file. It holds the stacks of all threads.\n"),
            None => write!(out, "\nMemory dump: none, Windows could not write it.\n"),
        };
    }
    PART.store(2, SeqCst);
    // From here on the heap has to work.
    let folder = folder();
    let path = KEPT.load(SeqCst).then(|| folder.join(format!("{name}.txt")));
    if made.is_none() {
        let _ = std::fs::remove_file(folder.join(format!("{name}.dmp")));
    }
    tidy(&folder);
    PART.store(SHOWING, SeqCst);
    tell(fault, path.as_deref());
}
fn folder() -> PathBuf {
    peek(&FACTS).map(|f| PathBuf::from(f.folder.trim_start_matches(r"\\?\"))).unwrap_or_default()
}
fn tell(fault: &EXCEPTION_POINTERS, saved: Option<&Path>) {
    if !TOLD.swap(true, SeqCst) {
        let said = told(&format!("The game stopped because of an error: {}.", What(fault)), saved);
        crate::console::say(io::stderr(), &said);
        super::show(&said);
    }
}

/// As `tell` for a damaged heap, which may refuse any memory. The second process
/// has a sound one, so it shows the message box where there is one.
fn tell_without_memory(fault: &EXCEPTION_POINTERS) {
    let mut out = io::stderr();
    let _ = writeln!(out, "The game stopped because of an error: {}.", What(fault));
    if KEPT.load(SeqCst)
        && let Some(facts) = peek(&FACTS)
    {
        let _ = writeln!(out, "\n{SAVED}\n{}", facts.folder.trim_start_matches(r"\\?\"));
    }
    if !super::after::runs() && !crate::console::quiet() {
        tell(fault, KEPT.load(SeqCst).then(folder).as_deref());
    }
}

/// A path in UTF-16, in place.
struct Wide {
    text: [u16; 1024],
    length: usize,
}
impl fmt::Write for Wide {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for unit in s.encode_utf16() {
            *self.text.get_mut(self.length).ok_or(fmt::Error)? = unit;
            self.length += 1;
        }
        Ok(())
    }
}
fn show_wide(f: &mut fmt::Formatter, text: &[u16]) -> fmt::Result {
    char::decode_utf16(text.iter().copied()).try_for_each(|c| fmt::Write::write_char(f, c.unwrap_or('\u{fffd}')))
}
/// A new file in the folder for reports, which is made when it is missing.
fn create(name: &Name, kind: &str) -> Option<File> {
    use fmt::Write;
    let mut path = Wide { text: [0; 1024], length: 0 };
    let start = {
        let facts = peek(&FACTS)?;
        let folder = facts.folder.strip_prefix(r"\\?\").unwrap_or(&facts.folder);
        // The kernel's names for a server's folder and for a drive.
        match folder.strip_prefix(r"\\") {
            Some(share) => write!(path, r"\??\UNC\{share}"),
            None => write!(path, r"\??\{folder}"),
        }
        .ok()?;
        if folder.starts_with(r"\\") { 8 } else { 7 }
    };
    for i in start..path.length {
        if path.text[i] == u16::from(b'\\') {
            // Where the folder exists, or is a server's, this does nothing.
            open(&path.text[..i], GENERIC_READ, FILE_OPEN_IF, FILE_DIRECTORY_FILE);
        }
    }
    write!(path, "{name}.{kind}").ok()?;
    open(&path.text[..path.length], GENERIC_READ | GENERIC_WRITE, FILE_CREATE, FILE_NON_DIRECTORY_FILE).map(File::from)
}
/// Open a file by its name in the kernel. `CreateFileW` would need the heap.
fn open(path: &[u16], access: u32, how: u32, kind: u32) -> Option<OwnedHandle> {
    let bytes = size_of_val(path) as u16;
    let name = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: path.as_ptr().cast_mut() };
    // SAFETY: all it points to outlives the call, and a new handle has no other owner.
    unsafe {
        let about = OBJECT_ATTRIBUTES { Length: size_of::<OBJECT_ATTRIBUTES>() as u32, ObjectName: &name, Attributes: OBJ_CASE_INSENSITIVE, ..zeroed() };
        let (mut handle, mut status) = (null_mut(), zeroed());
        let made = NtCreateFile(&mut handle, access | SYNCHRONIZE, &about, &mut status, null(), FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ | FILE_SHARE_WRITE, how, kind | FILE_SYNCHRONOUS_IO_NONALERT, null(), 0);
        (made >= 0).then(|| OwnedHandle::from_raw_handle(handle))
    }
}

/// What a fault means, in words.
struct What<'a>(&'a EXCEPTION_POINTERS);
impl fmt::Display for What<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        // SAFETY: the record stays valid while its thread is held.
        let record = unsafe { &*self.0.ExceptionRecord };
        let code = record.ExceptionCode as u32;
        let [how, address] = [record.ExceptionInformation[0], record.ExceptionInformation[1]];
        match code {
            0xc000_0005 | 0xc000_0006 if record.NumberParameters >= 2 => {
                let how = match how {
                    0 => "reading",
                    1 => "writing",
                    _ => "running code at",
                };
                write!(f, "{} {how} address {address:#x}", if code == 0xc000_0005 { "access violation" } else { "a file or its drive became unreadable while" })?;
            }
            0xc000_0005 => f.write_str("access violation")?,
            0xc000_00fd => f.write_str("stack overflow")?,
            0xc000_001d => f.write_str("illegal instruction")?,
            0xc000_0094 => f.write_str("division by zero")?,
            0xc000_0017 => f.write_str("out of memory")?,
            DAMAGED => return write!(f, "{DAMAGE} (code {code:#010x})"),
            GAVE_UP if how == ABORTED => f.write_str("the program or a library gave up")?,
            GAVE_UP if how == INVALID => f.write_str("a library called the C runtime with an invalid argument")?,
            0xe06d_7363 => f.write_str("an exception in a C++ library that nothing caught")?,
            _ => f.write_str("an exception that nothing caught")?,
        }
        write!(f, " (code {code:#010x}) in {}", Place(record.ExceptionAddress as usize))
    }
}
/// An address as module and offset, which a PDB turns into a function.
struct Place(usize);
impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (module, mut path) = (module(self.0), [0u16; 1024]);
        if module.is_null() {
            return write!(f, "no module, {:#x}", self.0);
        }
        // SAFETY: the length is that of the buffer.
        let length = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) as usize };
        let path = &path[..length.min(path.len())];
        show_wide(f, path.rsplit(|c| *c == u16::from(b'\\')).next().unwrap_or(path))?;
        write!(f, "+{:#x}", self.0 - module as usize)
    }
}
/// The ID of the PDB that belongs to this program, as its header names it.
pub struct Symbols;
impl fmt::Display for Symbols {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        // SAFETY: Windows has loaded this program, so its headers are whole.
        // They stay in memory, and the reads follow their documented layout.
        unsafe {
            let base = GetModuleHandleW(null()).cast::<u8>();
            let word = |at: usize| base.add(at).cast::<u32>().read_unaligned();
            // The seventh directory of the optional header lists debug data.
            let list = word(60) as usize + 24 + 112 + 8 * 6;
            for entry in (word(list) as usize..).step_by(28).take(word(list + 4) as usize / 28) {
                let at = word(entry + 20) as usize;
                if word(entry + 12) == 2 && word(at) == u32::from_le_bytes(*b"RSDS") {
                    write!(f, "{:08X}{:08X}{:08X}{:08X}", word(at + 4), word(at + 8).rotate_left(16), word(at + 12).swap_bytes(), word(at + 16).swap_bytes())?;
                    return write!(f, "{:X}", word(at + 20));
                }
            }
        }
        f.write_str("none")
    }
}
/// The calls that led to a panic.
pub struct Calls(Vec<usize>);
impl Calls {
    pub fn here() -> Self {
        let mut frames = [null_mut(); FRAMES];
        // SAFETY: the array holds as many frames as are asked for.
        let count = unsafe { RtlCaptureStackBackTrace(0, FRAMES as u32, frames.as_mut_ptr(), null_mut()) };
        Self(frames[..count as usize].iter().map(|at| *at as usize).collect())
    }
}
impl fmt::Display for Calls {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.iter().enumerate().try_for_each(|(i, at)| writeln!(f, "  {i:>3}  {}", Place(*at)))
    }
}
#[repr(align(16))]
struct Registers(CONTEXT);
/// The calls of a thread that is held, from its registers.
///
/// SAFETY: `registers` are those of the thread in STACK, which does not run.
unsafe fn stack_of(out: &mut impl Write, registers: CONTEXT) -> io::Result<()> {
    let mut at = Registers(registers);
    for i in 0..FRAMES {
        #[cfg(target_arch = "x86_64")]
        let (code, stack) = (at.0.Rip, at.0.Rsp as usize);
        // SAFETY: the union only gives the registers names.
        #[cfg(target_arch = "aarch64")]
        let (code, stack) = (at.0.Pc as usize, at.0.Sp as usize);
        if code == 0 && i > 0 {
            break;
        }
        writeln!(out, "  {i:>3}  {}", Place(code as usize))?;
        // A damaged stack pointer must not end the report.
        if stack % 8 != 0 || stack < STACK[0].load(SeqCst) || stack + 8 > STACK[1].load(SeqCst) {
            break;
        }
        // SAFETY: the stack pointer lies on the thread's stack, and Windows
        // walks a copy of its registers.
        unsafe {
            let mut base = 0;
            let function = RtlLookupFunctionEntry(code, &mut base, null_mut());
            if function.is_null() {
                // A function without an entry has only its return address there.
                #[cfg(target_arch = "x86_64")]
                {
                    at.0.Rip = *(stack as *const u64);
                    at.0.Rsp += 8;
                }
                #[cfg(target_arch = "aarch64")]
                {
                    if at.0.Pc == at.0.Anonymous.Anonymous.Lr {
                        break;
                    }
                    at.0.Pc = at.0.Anonymous.Anonymous.Lr;
                }
            } else {
                let (mut data, mut frame) = (null_mut(), zeroed());
                RtlVirtualUnwind(0, base, code, function, &mut at.0, &mut data, &mut frame, null_mut());
            }
        }
    }
    Ok(())
}
/// Windows' version. `GetVersionEx` would name the one a manifest asks for.
pub fn version() -> Option<[u32; 3]> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
    }
    // SAFETY: the structure is plain data and its size is given.
    unsafe {
        let mut info: OSVERSIONINFOW = zeroed();
        info.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
        (RtlGetVersion(&mut info) == 0).then_some([info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber])
    }
}
/// Give the mouse back. A game may have confined it to its window.
pub fn release_mouse() {
    // SAFETY: a plain call.
    unsafe { ClipCursor(null()) };
}
/// The ends that the handlers above catch, for the tests.
#[cfg(test)]
pub fn give_up(how: &str) {
    use windows_sys::Win32::System::{LibraryLoader::LoadLibraryW, Memory::{GetProcessHeap, HeapAlloc, HeapFree}};
    unsafe extern "C" {
        fn abort() -> !;
        fn _invalid_parameter_noinfo_noreturn() -> !;
    }
    // SAFETY: none, the end of the program is what was asked for.
    unsafe {
        match how {
            "abort" => abort(),
            "invalid" => _invalid_parameter_noinfo_noreturn(),
            // As a library does that shares its runtime with others and is loaded with the graphics.
            "shared abort" | "shared invalid" | "kept" => {
                let runtime = LoadLibraryW(windows_sys::w!("ucrtbase.dll"));
                let find = |name| GetProcAddress(runtime, name).unwrap();
                if how == "shared abort" {
                    // It would return, and the program would end without a report.
                    unsafe extern "C" fn returns(_: i32) {}
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, Signal>(find(windows_sys::s!("signal")))(SIGABRT, Some(returns));
                }
                if how == "kept" {
                    unsafe extern "C" fn goes_on(_: *const u16, _: *const u16, _: *const u16, _: u32, _: usize) {}
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, SetInvalid>(find(windows_sys::s!("_set_invalid_parameter_handler")))(Some(goes_on));
                }
                again();
                find(match how {
                    "shared abort" => windows_sys::s!("abort"),
                    "shared invalid" => windows_sys::s!("_invalid_parameter_noinfo_noreturn"),
                    _ => windows_sys::s!("_invalid_parameter_noinfo"),
                })();
                std::process::exit(7);
            }
            "twice" => {
                let p = HeapAlloc(GetProcessHeap(), 0, 4000);
                HeapFree(GetProcessHeap(), 0, p);
                HeapFree(GetProcessHeap(), 0, p);
            }
            "past" => {
                let all = [(); 64].map(|()| HeapAlloc(GetProcessHeap(), 0, 4000).cast::<u8>());
                all.iter().for_each(|p| p.add(4000).write_bytes(0x41, 64));
                all.iter().for_each(|p| _ = HeapFree(GetProcessHeap(), 0, p.cast()));
                (0..1000).for_each(|_| _ = HeapAlloc(GetProcessHeap(), 0, 4000));
            }
            // As a library does that has a report of its own.
            "taken" => {
                SetUnhandledExceptionFilter(None);
                signal(SIGABRT, None);
                again();
                (std::hint::black_box(8usize) as *mut u64).write_volatile(1);
            }
            _ => {}
        }
    }
}
#[cfg(test)]
pub fn lock_heap() {
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapLock};
    // SAFETY: the test's process ends with the lock held, which is the point.
    unsafe { HeapLock(GetProcessHeap()) };
}
