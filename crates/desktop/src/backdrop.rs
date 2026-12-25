//! A new window is black from its first moment. Windows otherwise leaves it white until the graphics device
//! is ready to draw, which takes a second or more, and macOS doesn't show it until the game is read.
use winit::{
    error::OsError,
    event_loop::ActiveEventLoop,
    window::{Window, WindowAttributes},
};

#[cfg(not(any(windows, target_os = "macos")))]
pub fn open(event_loop: &ActiveEventLoop, attributes: WindowAttributes, _scripted: bool) -> Result<Window, OsError> {
    event_loop.create_window(attributes)
}
#[cfg(target_os = "macos")]
pub fn open(event_loop: &ActiveEventLoop, attributes: WindowAttributes, _scripted: bool) -> Result<Window, OsError> {
    use objc2::{class, msg_send, msg_send_id, rc::Retained};
    use objc2_app_kit::{NSColor, NSView};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let window = event_loop.create_window(attributes)?;
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::AppKit(handle) = handle.as_raw()
    {
        // SAFETY: The handle is the view of a live window, and winit creates windows on the main thread only.
        unsafe {
            let view: &NSView = handle.ns_view.cast().as_ref();
            let black: Retained<NSColor> = msg_send_id![class!(NSColor), blackColor];
            if let Some(frame) = view.window() {
                frame.setBackgroundColor(Some(&black));
                frame.displayIfNeeded();
            }
            // Otherwise it waits for the event loop, which goes on after the game is read.
            let _: () = msg_send![class!(CATransaction), flush];
        }
    }
    Ok(window)
}
/// A script's window keeps the way it was opened, because showing one later would take the focus.
#[cfg(windows)]
pub fn open(event_loop: &ActiveEventLoop, attributes: WindowAttributes, scripted: bool) -> Result<Window, OsError> {
    // To fill the monitor a window has to be on screen, so that waits for the black too.
    let maximized = attributes.maximized;
    let window = event_loop.create_window(attributes.with_visible(scripted).with_maximized(false))?;
    blacken(&window, || {
        if !scripted {
            window.set_visible(true);
        }
        if maximized {
            window.set_maximized(true);
        }
    });
    Ok(window)
}
/// Give the window's class a black background, `show` it and have it painted at once.
#[cfg(windows)]
fn blacken(window: &Window, show: impl FnOnce()) {
    use windows_sys::Win32::{
        Graphics::Gdi::{BLACK_BRUSH, GetStockObject, RDW_ERASE, RDW_ERASENOW, RDW_INVALIDATE, RedrawWindow},
        UI::WindowsAndMessaging::{GCLP_HBRBACKGROUND, SetClassLongPtrW},
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.window_handle().ok().and_then(|h| match h.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as _),
        _ => None,
    });
    // SAFETY: The window lives, belongs to this thread, and a stock brush is never freed.
    if let Some(hwnd) = handle {
        unsafe { SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, GetStockObject(BLACK_BRUSH) as isize) };
    }
    show();
    if let Some(hwnd) = handle {
        // Its messages are not read while the game's files load, so do not wait for them.
        unsafe { RedrawWindow(hwnd, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ERASENOW) };
    }
}
