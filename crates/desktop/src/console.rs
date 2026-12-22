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
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(owner: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    pub fn open() {
        // SAFETY: no pointers. It fails without effect when the caller has no
        // console. Windows keeps the handles a caller redirected.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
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
        if !handle.is_null() && handle as isize != -1 || automated {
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

#[cfg(not(windows))]
pub fn open() {}
#[cfg(not(windows))]
pub fn show(_: &str) {}
