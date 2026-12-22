//! Tell a person who started the game by double-click why it stopped. The
//! console that Windows opened for it closes with the program, and takes the
//! message on standard error along.
#[cfg(windows)]
pub fn show(reason: &str) {
    use std::{ffi::c_void, io::IsTerminal, os::windows::io::AsRawHandle};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(window: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    // Someone else reads standard error when it is a file or a pipe, or when a
    // shell shares the console. A box would then wait for a click unseen.
    let stderr = std::io::stderr();
    let mut others = [0; 2];
    // SAFETY: The list has the length given with it.
    let alone = stderr.as_raw_handle().is_null()
        || stderr.is_terminal() && unsafe { GetConsoleProcessList(others.as_mut_ptr(), 2) } == 1;
    if !alone {
        return;
    }
    let name = std::env::current_exe().ok().and_then(|p| Some(p.file_stem()?.to_string_lossy().into_owned()));
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
    let (text, caption) = (wide(reason), wide(&name.unwrap_or_default()));
    const ERROR_ICON_IN_FRONT: u32 = 0x10 | 0x1_0000;
    // SAFETY: Both strings end in a null, and no window owns the box.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), ERROR_ICON_IN_FRONT) };
}
#[cfg(not(windows))]
pub fn show(_: &str) {}
