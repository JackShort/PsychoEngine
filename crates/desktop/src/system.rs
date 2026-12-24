//! What Windows tells a window and winit does not pass on.
//!
//! At sign-out and shutdown Windows asks every program with `WM_QUERYENDSESSION` and then says
//! `WM_ENDSESSION`. It can end the program as soon as that message returns. So the game closes and writes
//! its saves inside it. macOS ends programs through winit's `exiting`. This does nothing on other systems.
use std::sync::atomic::{AtomicBool, Ordering};

static ENDING: AtomicBool = AtomicBool::new(false);

/// Whether the computer shuts down or the player signs out, so that a close request leaves no time to ask.
pub fn ending() -> bool {
    ENDING.load(Ordering::SeqCst)
}

#[cfg(not(windows))]
pub fn listen(_: &winit::window::Window) {}

/// Read the window's messages before winit does.
#[cfg(windows)]
pub fn listen(window: &winit::window::Window) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_WNDPROC, SetWindowLongPtrW};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    let ours = received as unsafe extern "system" fn(_, _, _, _) -> _;
    // SAFETY: The window lives and belongs to this thread. No message comes between the two lines, because
    // only this thread would receive it.
    unsafe {
        let theirs = SetWindowLongPtrW(handle.hwnd.get() as _, GWLP_WNDPROC, ours as *const () as isize);
        WINIT.store(theirs, Ordering::SeqCst);
    }
}
#[cfg(windows)]
static WINIT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(windows)]
unsafe extern "system" fn received(
    window: windows_sys::Win32::Foundation::HWND,
    message: u32,
    wide: windows_sys::Win32::Foundation::WPARAM,
    long: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, DefWindowProcW, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDPROC};
    // SAFETY: Windows gave this pointer for the window, or it is null, which reads as None.
    let theirs: WNDPROC = unsafe { std::mem::transmute(WINIT.load(Ordering::SeqCst)) };
    let pass = |message, wide, long| match theirs {
        // SAFETY: The arguments are the ones Windows gave, or a message without any.
        Some(_) => unsafe { CallWindowProcW(theirs, window, message, wide, long) },
        None => unsafe { DefWindowProcW(window, message, wide, long) },
    };
    match message {
        // A game has nothing to object. The player already chose to leave.
        WM_QUERYENDSESSION => 1,
        // Zero says that another program called it off.
        WM_ENDSESSION if wide != 0 => {
            ENDING.store(true, Ordering::SeqCst);
            pass(WM_CLOSE, 0, 0);
            0
        }
        _ => pass(message, wide, long),
    }
}
