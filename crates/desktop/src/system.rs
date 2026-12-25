//! What the system tells a program that should end, and winit does not pass on.
//!
//! On Windows at sign-out and shutdown Windows asks every program with `WM_QUERYENDSESSION` and then says
//! `WM_ENDSESSION`. It can end the program as soon as that message returns. So the game closes and writes
//! its saves inside it.
//!
//! Before the computer sleeps and after it wakes Windows sends `WM_POWERBROADCAST`. A computer that only
//! turns its screen off and rests sends it to programs that ask. Elsewhere [`Sleep`] compares two clocks.
//!
//! macOS asks the application's delegate before it ends a program. Winit's has no answer, and then AppKit
//! ends it at once. So Command+Q and Quit in the Dock are called off here and become a request to close the
//! window. At the end of the session the program ends through winit's `exiting`.
use std::sync::atomic::{AtomicBool, Ordering};

static ENDING: AtomicBool = AtomicBool::new(false);
static SLEPT: AtomicBool = AtomicBool::new(false);
static WATCHED: AtomicBool = AtomicBool::new(false);

/// Somebody plays with a controller or watches. Then no screen saver starts.
pub fn watched(yes: bool) {
    WATCHED.store(yes, Ordering::SeqCst);
}

/// Notices that the computer goes to sleep or has slept.
pub struct Sleep {
    #[cfg(not(windows))]
    seen: (std::time::SystemTime, std::time::Instant),
}
impl Sleep {
    pub fn new() -> Self {
        Self {
            #[cfg(not(windows))]
            seen: (std::time::SystemTime::now(), std::time::Instant::now()),
        }
    }
    /// Whether that happened since the last call.
    pub fn noticed(&mut self) -> bool {
        #[cfg(not(windows))]
        {
            let now = (std::time::SystemTime::now(), std::time::Instant::now());
            let seen = std::mem::replace(&mut self.seen, now);
            let wall = now.0.duration_since(seen.0).unwrap_or_default();
            if missed(wall, now.1.duration_since(seen.1)) {
                return true;
            }
        }
        SLEPT.swap(false, Ordering::SeqCst)
    }
}
/// The clock on the wall goes on while a Mac or a Linux computer sleeps. The one that programs measure with
/// does not. Less than this can be a clock that was set right.
#[cfg(any(test, not(windows)))]
fn missed(wall: std::time::Duration, ran: std::time::Duration) -> bool {
    wall.saturating_sub(ran) > std::time::Duration::from_secs(5)
}

/// Whether the computer shuts down or the player signs out, so that a close request leaves no time to ask.
pub fn ending() -> bool {
    ENDING.load(Ordering::SeqCst)
}

/// This program was just started, so Windows would let its window come to the front. It hands that on to the
/// copy that already runs.
pub fn let_front() {
    #[cfg(windows)]
    // SAFETY: It takes a number and changes nothing here.
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        AllowSetForegroundWindow(ASFW_ANY);
    }
}
/// The player started the game again and wants to see it.
pub fn front(window: &winit::window::Window) {
    window.set_minimized(false);
    #[cfg(windows)]
    if let Some(handle) = handle(window) {
        // SAFETY: The window lives and belongs to this thread. If Windows refuses, its button blinks.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(handle) };
    }
    #[cfg(not(windows))]
    {
        window.focus_window();
        // Wayland lets no program take the focus. The desktop can point to it.
        window.request_user_attention(Some(winit::window::UserAttentionType::Informational));
    }
}
#[cfg(windows)]
pub fn handle(window: &winit::window::Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as _),
        _ => None,
    }
}

static QUIT: AtomicBool = AtomicBool::new(false);

/// Whether the player has asked to quit the program, and not only to close its window, since the last call.
pub fn quit() -> bool {
    QUIT.swap(false, Ordering::SeqCst)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn listen(_: &winit::window::Window) {}

/// Give winit's delegate the answer that it lacks. Winit needs its own one, so another can't take its place.
#[cfg(target_os = "macos")]
pub fn listen(_: &winit::window::Window) {
    use objc2::{ffi, runtime::{AnyObject, Imp}, sel};
    use objc2_app_kit::NSApplication;
    let Some(main) = objc2_foundation::MainThreadMarker::new() else { return };
    // SAFETY: called on the main thread.
    let Some(delegate) = (unsafe { NSApplication::sharedApplication(main).delegate() }) else { return };
    let object = std::ptr::from_ref(&*delegate).cast::<AnyObject>();
    // SAFETY: Every delegate is an object. The function has the signature that AppKit calls: an unsigned
    // word from the object, the selector and the application. The class is registered, and a method that it
    // has already stays.
    unsafe {
        let answer = std::mem::transmute::<ShouldTerminate, Imp>(should_terminate);
        let class = std::ptr::from_ref((*object).class());
        ffi::class_addMethod(class.cast_mut().cast(), sel!(applicationShouldTerminate:).as_ptr(), Some(answer), c"Q@:@".as_ptr());
    }
}
#[cfg(target_os = "macos")]
type ShouldTerminate = extern "C" fn(&objc2::runtime::AnyObject, objc2::runtime::Sel, *const objc2::runtime::AnyObject) -> objc2_app_kit::NSApplicationTerminateReply;

#[cfg(target_os = "macos")]
extern "C" fn should_terminate(_: &objc2::runtime::AnyObject, _: objc2::runtime::Sel, _: *const objc2::runtime::AnyObject) -> objc2_app_kit::NSApplicationTerminateReply {
    use objc2_app_kit::NSApplicationTerminateReply as Reply;
    if session_ends() {
        // A game has nothing to object. The player already chose to leave.
        return Reply::NSTerminateNow;
    }
    QUIT.store(true, Ordering::SeqCst);
    Reply::NSTerminateCancel
}
/// Only the end of the session gives a reason (`kAEQuitReason`): to sign out, restart or shut down.
#[cfg(target_os = "macos")]
fn session_ends() -> bool {
    use objc2::{msg_send_id, rc::Retained};
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};
    // SAFETY: documented calls on the main thread. Command+Q comes without an event.
    unsafe {
        let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else { return false };
        let reason: Option<Retained<NSAppleEventDescriptor>> = msg_send_id![&event, attributeDescriptorForKeyword: u32::from_be_bytes(*b"why?")];
        reason.is_some()
    }
}

/// Read the window's messages before winit does.
#[cfg(windows)]
pub fn listen(window: &winit::window::Window) {
    use windows_sys::Win32::{
        System::Power::RegisterSuspendResumeNotification,
        UI::WindowsAndMessaging::{DEVICE_NOTIFY_WINDOW_HANDLE, GWLP_WNDPROC, SetWindowLongPtrW},
    };
    let Some(window) = handle(window) else { return };
    let ours = received as unsafe extern "system" fn(_, _, _, _) -> _;
    // SAFETY: The window lives and belongs to this thread. No message comes between the two lines, because
    // only this thread would receive it.
    unsafe {
        let theirs = SetWindowLongPtrW(window, GWLP_WNDPROC, ours as *const () as isize);
        WINIT.store(theirs, Ordering::SeqCst);
        // It ends with the window.
        RegisterSuspendResumeNotification(window, DEVICE_NOTIFY_WINDOW_HANDLE);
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
    use windows_sys::Win32::{
        Graphics::Gdi::SC_SCREENSAVE,
        UI::WindowsAndMessaging::{
            CallWindowProcW, DefWindowProcW, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, WM_CLOSE, WM_DESTROY, WM_ENDSESSION, WM_GETOBJECT, WM_POWERBROADCAST,
            WM_QUERYENDSESSION, WM_SYSCOMMAND, WNDPROC,
        },
    };
    crate::crash::answers();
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
            // The close request can wait behind another event or find a game
            // that still loads, and Windows waits for neither.
            crate::crash::closing();
            pass(WM_CLOSE, 0, 0);
            0
        }
        WM_POWERBROADCAST if wide == PBT_APMSUSPEND as usize || wide == PBT_APMRESUMEAUTOMATIC as usize => {
            SLEPT.store(true, Ordering::SeqCst);
            pass(message, wide, long)
        }
        WM_GETOBJECT => crate::screen_reader::windows::answer(window as isize, wide, long).unwrap_or_else(|| pass(message, wide, long)),
        WM_DESTROY => {
            crate::screen_reader::windows::close(window as isize);
            pass(message, wide, long)
        }
        WM_SYSCOMMAND if wide & 0xfff0 == SC_SCREENSAVE as usize && WATCHED.load(Ordering::SeqCst) => 0,
        _ => pass(message, wide, long),
    }
}

#[test]
fn only_a_clock_that_ran_on_alone_means_sleep() {
    use std::time::Duration;
    let seconds = Duration::from_secs_f64;
    assert!(!missed(seconds(0.016), seconds(0.016)));
    // A slow frame, a clock set back and one set right.
    assert!(!missed(seconds(40.), seconds(40.)) && !missed(seconds(0.), seconds(3.)) && !missed(seconds(2.), seconds(0.02)));
    assert!(missed(seconds(3600.), seconds(0.02)));
}
