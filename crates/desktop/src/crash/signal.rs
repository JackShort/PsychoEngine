//! Native faults on macOS: a wrong address, a stack overflow, or a call to
//! `abort` in the player or in a library such as a graphics driver.
//!
//! The thread that failed notes its calls and wakes the one that waits here.
//! That one writes the text without allocating, since the heap may be locked.
//! Then the fault takes its course, so macOS ends the program with the usual
//! signal, keeps its own crash log of all threads and shows its own message.
use super::{FACTS, Name, PATIENCE, RECENT, SAVED, TAKEN, head, lock, peek, tidy};
use libc::{c_int, c_void};
use std::{
    ffi::CStr,
    fmt,
    fs::File,
    io::{self, Read, Write},
    mem::zeroed,
    os::fd::{FromRawFd, OwnedFd},
    path::Path,
    ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering::SeqCst},
};

/// The most frames of a stack.
const FRAMES: usize = 100;
/// The bits of an address. Libraries of the system sign return addresses above them.
const ADDRESS: usize = (1 << 47) - 1;
const SIGNALS: [(c_int, &str, &str); 6] = [
    (libc::SIGSEGV, "SIGSEGV", "access violation"),
    (libc::SIGBUS, "SIGBUS", "access violation"),
    (libc::SIGILL, "SIGILL", "illegal instruction"),
    (libc::SIGFPE, "SIGFPE", "arithmetic error"),
    (libc::SIGTRAP, "SIGTRAP", "a check in the program or a library failed"),
    (libc::SIGABRT, "SIGABRT", "the program or a library gave up"),
];

/// Pipes that wake the thread that waits, and the one that failed once the report is written.
static WAKE: AtomicI32 = AtomicI32::new(-1);
static DONE: AtomicI32 = AtomicI32::new(-1);
static WATCHER: AtomicUsize = AtomicUsize::new(0);
static FAILED: AtomicUsize = AtomicUsize::new(0);
static MAIN: AtomicBool = AtomicBool::new(false);
static SIGNAL: AtomicI32 = AtomicI32::new(0);
static OVERFLOW: AtomicBool = AtomicBool::new(false);
/// The address that a wrong access asked for, and 1 for reading, 2 for writing, 3 for code.
static ASKED: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// Where the thread failed, and the callers, innermost first.
static CALLS: [AtomicUsize; FRAMES] = [const { AtomicUsize::new(0) }; FRAMES];
/// Where the innermost function returns to, if it has not saved that itself.
static BACK: AtomicUsize = AtomicUsize::new(0);
/// Set by the thread that tells the player.
static TOLD: AtomicBool = AtomicBool::new(false);

/// Watch for faults from now on.
pub fn watch() {
    let (mut wake, mut done) = ([0; 2], [0; 2]);
    // SAFETY: both arrays have room for two ends. They stay open until the process ends.
    unsafe {
        if libc::pipe(wake.as_mut_ptr()) != 0 || libc::pipe(done.as_mut_ptr()) != 0 {
            return;
        }
        for end in [wake, done].as_flattened() {
            libc::fcntl(*end, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    WAKE.store(wake[1], SeqCst);
    DONE.store(done[0], SeqCst);
    // The first use of a lock allocates.
    drop(lock(&RECENT));
    let watcher = std::thread::Builder::new().name("crash report".into()).stack_size(1 << 20).spawn(move || {
        // SAFETY: plain calls, and nothing else owns these ends.
        let (mut wake, mut done) = unsafe {
            WATCHER.store(libc::pthread_self(), SeqCst);
            (File::from_raw_fd(wake[0]), File::from_raw_fd(done[1]))
        };
        if wake.read_exact(&mut [0]).is_ok() {
            report();
            let _ = done.write_all(&[1]);
        }
    });
    if watcher.is_ok() {
        // SAFETY: the structure is plain data. Threads made by the standard library have
        // a second stack for signals, so a thread without stack can still get here.
        unsafe {
            let mut action: libc::sigaction = zeroed();
            action.sa_sigaction = failed as *const () as usize;
            action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            for (signal, ..) in SIGNALS {
                libc::sigaction(signal, &action, null_mut());
            }
        }
    }
}
/// The program aborts after a panic that is reported already.
#[cfg(panic = "abort")]
pub fn let_go() {
    // SAFETY: a plain call.
    unsafe { libc::signal(libc::SIGABRT, libc::SIG_DFL) };
}

/// What the registers say about a fault.
struct Registers {
    code: usize,
    stack: usize,
    frame: usize,
    back: usize,
    /// As in ASKED.
    how: usize,
}
impl Registers {
    /// SAFETY: `context` is the one that a signal's handler was given.
    #[cfg(target_arch = "aarch64")]
    unsafe fn read(context: *mut c_void) -> Self {
        // SAFETY: the system fills both structures before it calls the handler.
        let (r, e) = unsafe {
            let all = &*(*context.cast::<libc::ucontext_t>()).uc_mcontext;
            (&all.__ss, &all.__es)
        };
        // The class of the exception, and for data whether it was written.
        let how = match e.__esr >> 26 {
            0x20 | 0x21 => 3,
            0x24 | 0x25 => 1 + (e.__esr >> 6 & 1) as usize,
            _ => 0,
        };
        Self { code: r.__pc as usize, stack: r.__sp as usize, frame: r.__fp as usize, back: r.__lr as usize, how }
    }
    /// SAFETY: as above.
    #[cfg(target_arch = "x86_64")]
    unsafe fn read(context: *mut c_void) -> Self {
        // SAFETY: as above.
        let (r, e) = unsafe {
            let all = &*(*context.cast::<libc::ucontext_t>()).uc_mcontext;
            (&all.__ss, &all.__es)
        };
        // A page fault says whether it was code or a write.
        let how = match e.__trapno {
            14 if e.__err & 16 != 0 => 3,
            14 => 1 + (e.__err >> 1 & 1) as usize,
            _ => 0,
        };
        Self { code: r.__rip as usize, stack: r.__rsp as usize, frame: r.__rbp as usize, back: 0, how }
    }
}

/// Runs on the thread that failed, so it only notes numbers and wakes the other.
extern "C" fn failed(signal: c_int, info: *mut libc::siginfo_t, context: *mut c_void) {
    // SAFETY: the system passes valid structures, and every call here may be made in a handler.
    unsafe {
        let me = libc::pthread_self();
        // The report itself failed.
        if me == WATCHER.load(SeqCst) || me == FAILED.load(SeqCst) {
            return end(signal, &*info);
        }
        if TAKEN.swap(true, SeqCst) {
            loop {
                libc::pause();
            }
        }
        FAILED.store(me, SeqCst);
        MAIN.store(libc::pthread_main_np() != 0, SeqCst);
        SIGNAL.store(signal, SeqCst);
        let r = Registers::read(context);
        let high = libc::pthread_get_stackaddr_np(me) as usize;
        let low = high.saturating_sub(libc::pthread_get_stacksize_np(me));
        if signal == libc::SIGSEGV || signal == libc::SIGBUS {
            let at = (*info).si_addr as usize;
            ASKED[0].store(at, SeqCst);
            ASKED[1].store(r.how, SeqCst);
            // Both at the end of the stack, where a page is kept free.
            let page = libc::vm_page_size;
            OVERFLOW.store(at < low + page && at.abs_diff(r.stack) < 1 << 20, SeqCst);
        }
        CALLS[0].store(r.code & ADDRESS, SeqCst);
        BACK.store(r.back & ADDRESS, SeqCst);
        // Every function keeps the place of its caller's frame and, beside it, where it returns to.
        let mut frame = r.frame;
        for call in &CALLS[1..] {
            // A damaged frame must not end the report.
            if frame % 8 != 0 || frame < low || frame.saturating_add(16) > high {
                break;
            }
            let [next, back] = *(frame as *const [usize; 2]);
            call.store(back & ADDRESS, SeqCst);
            if back == 0 || next <= frame {
                break;
            }
            frame = next;
        }
        libc::write(WAKE.load(SeqCst), [1u8].as_ptr().cast(), 1);
        let mut done = libc::pollfd { fd: DONE.load(SeqCst), events: libc::POLLIN, revents: 0 };
        while libc::poll(&mut done, 1, PATIENCE.as_millis() as c_int) < 0 {}
        // It may hang on a lock that this thread holds. Then this one can go on where that one cannot.
        tell(None);
        end(signal, &*info);
    }
}
/// Let the system deal with the signal once the handler returns.
///
/// SAFETY: runs in the handler.
unsafe fn end(signal: c_int, info: &libc::siginfo_t) {
    // What another program sent with `kill`, or this one with `raise`.
    const SENT: [c_int; 2] = [0, 0x10001];
    // SAFETY: plain calls, allowed in a handler.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        // A fault happens again by itself.
        if signal == libc::SIGABRT || SENT.contains(&info.si_code) {
            libc::raise(signal);
        }
    }
}

fn report() {
    let name = Name::now();
    let mut path = Text { bytes: [0; 1024], length: 0 };
    let saved = create(&name, &mut path).is_some_and(|mut out| {
        let kept = (|| {
            head(&mut out, format_args!("{What}"), super::now())?;
            write!(out, "\nStack of the {} thread, innermost call first\n", if MAIN.load(SeqCst) { "main" } else { "failed" })?;
            stack(&mut out)?;
            out.write_all(b"\nmacOS keeps a crash log of all threads too. The Console app lists it under Crash Reports.\n")
        })();
        if kept.is_err() {
            // Such as a full drive. SAFETY: the path ends in NUL.
            unsafe { libc::unlink(path.bytes.as_ptr().cast()) };
        }
        kept.is_ok()
    });
    tell(saved.then_some(path.text()));
    // From here on the heap has to work.
    if saved && let Some(folder) = Path::new(path.text()).parent() {
        tidy(folder);
    }
}
fn stack(out: &mut impl Write) -> io::Result<()> {
    let first = CALLS[0].load(SeqCst);
    let back = BACK.load(SeqCst);
    // A small function never saves where it returns to. In others the register still holds
    // the place after the last call they made, which says nothing.
    let known = |at: usize| Image::of(at).filter(|i| i.symbol.is_some()).map(|i| i.symbol_at);
    let extra = (back != CALLS[1].load(SeqCst) && Image::of(back).is_some() && (known(first).is_none() || known(first) != known(back))).then_some(back);
    let rest = CALLS[1..].iter().map(|c| c.load(SeqCst)).take_while(|c| *c != 0);
    let calls = [first].into_iter().chain(extra).chain(rest);
    calls.enumerate().try_for_each(|(i, at)| writeln!(out, "  {i:>3}  {}", Place(at)))
}
/// Tell whoever listens. macOS shows a message of its own to everyone else.
fn tell(saved: Option<&str>) {
    /// Standard error without its lock.
    struct Plain;
    impl Write for Plain {
        fn write(&mut self, text: &[u8]) -> io::Result<usize> {
            // SAFETY: the pointer and length are those of the slice.
            let n = unsafe { libc::write(2, text.as_ptr().cast(), text.len()) };
            usize::try_from(n).map_err(|_| io::Error::last_os_error())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    if !TOLD.swap(true, SeqCst) {
        let _ = writeln!(Plain, "The game stopped because of an error: {What}.");
        if let Some(path) = saved {
            let _ = writeln!(Plain, "\n{SAVED}\n{path}");
        }
    }
}

/// A path in place, with a NUL after it.
struct Text {
    bytes: [u8; 1024],
    length: usize,
}
impl Text {
    fn text(&self) -> &str {
        str::from_utf8(&self.bytes[..self.length]).unwrap_or_default()
    }
}
impl fmt::Write for Text {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.length + s.len();
        if end >= self.bytes.len() {
            return Err(fmt::Error);
        }
        self.bytes[self.length..end].copy_from_slice(s.as_bytes());
        self.length = end;
        Ok(())
    }
}
/// A new file in the folder for reports, which is made when it is missing.
fn create(name: &Name, path: &mut Text) -> Option<File> {
    fmt::Write::write_fmt(path, format_args!("{}{name}.txt", peek(&FACTS)?.folder)).ok()?;
    // SAFETY: the path ends in NUL, here at each separator, and a new file has no other owner.
    unsafe {
        for i in 1..path.length {
            if path.bytes[i] == b'/' {
                path.bytes[i] = 0;
                libc::mkdir(path.bytes.as_ptr().cast(), 0o755);
                path.bytes[i] = b'/';
            }
        }
        let file = libc::open(path.bytes.as_ptr().cast(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC, 0o644);
        (file >= 0).then(|| OwnedFd::from_raw_fd(file).into())
    }
}

/// What the fault means, in words.
struct What;
impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let signal = SIGNAL.load(SeqCst);
        let (_, name, what) = SIGNALS.into_iter().find(|s| s.0 == signal).unwrap_or((signal, "unknown", "an error"));
        if OVERFLOW.load(SeqCst) {
            f.write_str("stack overflow")?;
        } else {
            f.write_str(what)?;
            let how = [None, Some("reading"), Some("writing"), Some("running code at")][ASKED[1].load(SeqCst) & 3];
            if let Some(how) = how {
                write!(f, " {how} address {:#x}", ASKED[0].load(SeqCst))?;
            }
        }
        write!(f, " (signal {signal}, {name}) in ")?;
        Place(CALLS[0].load(SeqCst)).plain(f)
    }
}
/// The program or library that an address lies in.
struct Image {
    base: usize,
    name: &'static str,
    /// The name before the address, where the file still has names.
    symbol: Option<&'static str>,
    symbol_at: usize,
}
impl Image {
    fn of(at: usize) -> Option<Self> {
        // SAFETY: the structure is plain data. The strings belong to an image that holds
        // code on a thread's stack, so it stays.
        unsafe {
            let mut info: libc::Dl_info = zeroed();
            if libc::dladdr(at as *const c_void, &mut info) == 0 {
                return None;
            }
            let text = |s: *const libc::c_char| (!s.is_null()).then(|| CStr::from_ptr(s).to_str().ok()).flatten();
            let path = text(info.dli_fname).unwrap_or("?");
            let (base, symbol_at) = (info.dli_fbase as usize, info.dli_saddr as usize);
            // A program without symbols names its beginning for every address.
            let symbol = text(info.dli_sname).filter(|_| symbol_at > base);
            Some(Self { base, name: path.rsplit('/').next().unwrap_or(path), symbol, symbol_at })
        }
    }
}
/// An address as image and offset, which scripts/crash_symbols.py turns into a function.
struct Place(usize);
impl Place {
    fn plain(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match Image::of(self.0) {
            Some(image) => write!(f, "{}+{:#x}", image.name, self.0 - image.base),
            None => write!(f, "no module, {:#x}", self.0),
        }
    }
}
/// With the function, where the image still has names. Those of the system do.
impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.plain(f)?;
        Image::of(self.0).and_then(|image| image.symbol).map_or(Ok(()), |name| write!(f, "  {name}"))
    }
}
/// The ID of this program's file, which its symbols have too, and its name.
pub struct Symbols;
// The bindings meant to replace these are a crate of their own.
#[allow(deprecated)]
impl fmt::Display for Symbols {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        const UUID: u32 = 0x1b;
        // SAFETY: the first image is this program. The system has loaded it, so its header
        // is whole, and the reads follow the documented layout.
        unsafe {
            let base = libc::_dyld_get_image_header(0).cast::<libc::mach_header_64>();
            let mut at = base.add(1).cast::<u32>();
            for _ in 0..(*base).ncmds {
                let (kind, bytes) = (*at, *at.add(1));
                if kind == UUID {
                    let id = *at.add(2).cast::<[u8; 16]>();
                    id.iter().try_for_each(|b| write!(f, "{b:02X}"))?;
                    return write!(f, " ({})", Image::of(base as usize).map_or("?", |i| i.name));
                }
                at = at.byte_add(bytes as usize);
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
        let count = unsafe { libc::backtrace(frames.as_mut_ptr(), FRAMES as c_int) };
        Self(frames[..count as usize].iter().map(|at| *at as usize & ADDRESS).collect())
    }
}
impl fmt::Display for Calls {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.iter().enumerate().try_for_each(|(i, at)| writeln!(f, "  {i:>3}  {}", Place(*at)))
    }
}
/// The version of macOS.
pub struct Version;
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut text = [0u8; 32];
        let mut length = text.len();
        // SAFETY: the buffer's length is given, and the name ends in NUL.
        let failed = unsafe { libc::sysctlbyname(c"kern.osproductversion".as_ptr(), text.as_mut_ptr().cast(), &mut length, null_mut(), 0) };
        let version = CStr::from_bytes_until_nul(&text).ok().and_then(|t| t.to_str().ok()).filter(|_| failed == 0);
        write!(f, "macOS {}", version.unwrap_or("unknown"))
    }
}
#[cfg(test)]
pub fn lock_heap() {
    // SAFETY: the layout is that of malloc/malloc.h. The test's process ends with the lock
    // held, which is the point.
    unsafe {
        let zone = libc::malloc_default_zone();
        let inside = *zone.cast::<*const unsafe extern "C" fn(*mut libc::malloc_zone_t)>().add(12);
        (*inside.add(5))(zone);
    }
}
