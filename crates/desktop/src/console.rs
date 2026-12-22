//! Where the player's messages go on Windows.
//!
//! The player is a windowed program there, so opening a game shows no console.
//! Windows then gives it no standard output unless its caller redirected it.
//! Started from a terminal it writes to that terminal, as on other systems.
//! Started from Explorer it has nowhere to write, so a failure is shown in a
//! message box instead of being lost.
#[cfg(windows)]
mod host {
    use std::{ffi::c_void, os::windows::io::AsRawHandle, ptr};

    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const MB_ICONERROR: u32 = 0x10;
    const MB_SETFOREGROUND: u32 = 0x1_0000;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn SetStdHandle(which: u32, handle: *mut c_void) -> i32;
        fn GetFileType(handle: *mut c_void) -> u32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(owner: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
        fn GetProcessWindowStation() -> *mut c_void;
        fn GetUserObjectInformationW(object: *mut c_void, index: i32, out: *mut c_void, bytes: u32, needed: *mut u32) -> i32;
    }

    /// Whether this program's windows can be on a screen. Those of a service
    /// cannot, and nobody could close them.
    fn seen() -> bool {
        const FLAGS: i32 = 1;
        const VISIBLE: u32 = 1;
        // Two booleans, then the flags.
        let mut info = [0u32; 3];
        // SAFETY: the buffer holds the structure and its size is given. The
        // station's handle belongs to the process and is not closed.
        let known = unsafe { GetUserObjectInformationW(GetProcessWindowStation(), FLAGS, info.as_mut_ptr().cast(), size_of_val(&info) as u32, ptr::null_mut()) };
        known != 0 && info[2] & VISIBLE != 0
    }

    pub fn open() {
        // Input, output and error, where they lead somewhere. Git Bash on a
        // Windows console passes a handle that refers to nothing.
        let given = [-10i32, -11, -12].map(|n| n as u32).map(|which| {
            // SAFETY: a call on a handle that is not open only fails.
            let handle = unsafe { GetStdHandle(which) };
            let dead = unsafe { GetFileType(handle) } == 0 && std::io::Error::last_os_error().raw_os_error() != Some(0);
            (which, if dead { ptr::null_mut() } else { handle })
        });
        // A handle that is not null can be kept, so the dead ones go first.
        // Those that cmd redirected are replaced all the same, and come back
        // after. AttachConsole fails without effect when the caller has no
        // console.
        // SAFETY: nothing else uses these handles yet, and none is closed.
        unsafe {
            given.iter().for_each(|&(which, handle)| _ = SetStdHandle(which, handle));
            AttachConsole(ATTACH_PARENT_PROCESS);
            given.iter().filter(|(_, handle)| !handle.is_null()).for_each(|&(which, handle)| _ = SetStdHandle(which, handle));
        }
        // A fault ends the process at once, so it is shown from the hook.
        let report = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |fault| {
            report(fault);
            show(&fault.to_string());
        }));
    }
    pub fn show(reason: &str) {
        // No standard error is null, or -1 from GetStdHandle. An automated run
        // must end, not wait for a click.
        let handle = std::io::stderr().as_raw_handle();
        let automated = std::env::args_os().any(|a| a == "--script" || a == "--route");
        if !handle.is_null() && handle as isize != -1 || automated || !seen() {
            return;
        }
        let wide = |s: &str| s.encode_utf16().filter(|&c| c != 0).chain([0]).collect::<Vec<u16>>();
        let name = std::env::current_exe().ok().and_then(|p| Some(p.file_stem()?.to_string_lossy().into_owned()));
        let (text, caption) = (wide(reason), wide(name.as_deref().unwrap_or("PsychoEngine")));
        // SAFETY: both strings end in NUL and outlive the call.
        unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), caption.as_ptr(), MB_ICONERROR | MB_SETFOREGROUND) };
    }
}
#[cfg(windows)]
pub use host::{open, show};

/// Write a line for whoever listens. `println!` would end the program when the
/// reader has gone, and PowerShell closes the pipe of `$v = & game.exe` at once.
pub fn say(mut to: impl std::io::Write, text: &str) {
    let _ = writeln!(to, "{text}");
}

#[cfg(not(windows))]
pub fn open() {}
#[cfg(not(windows))]
pub fn show(_: &str) {}
