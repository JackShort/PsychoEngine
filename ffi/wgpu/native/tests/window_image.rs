//! Whether a frame has an image of the window to draw into. A frame without one is left
//! out, and the game goes on.
mod card;

use pe_wgpu::*;
use std::path::Path;

const READY: i32 = 0;
const NOT_NOW: i32 = 1;
const OUTDATED: i32 = 2;
const GONE: i32 = 3;

fn configure(card: u64, size: [u32; 2]) -> i32 {
    // BGRA8, for drawing, in step with the screen, opaque, sRGB, two frames.
    let config = [size[0], size[1], 6, 0x10, 0, 1, 0, 2];
    // SAFETY: the struct has eight numbers of 32 bits.
    unsafe { pe_wgpu_context_configure_surface(card, config.as_ptr().cast()) }
}
/// Fills the image with a colour and shows it: how many were shown, and the errors.
fn frame(card: u64) -> [u32; 2] {
    let green = 0.5f32.to_bits();
    let words = [12 << 16 | 17, 0, 1, 0, green, 0, 1f32.to_bits(), 0, 0, 0, 0, 0, 2 << 16 | 19, 0, 2 << 16 | 16, 0];
    let mut report = [0u32; 16];
    // SAFETY: the pointers and lengths are of these two, and a report is 16 words.
    let done = unsafe { pe_wgpu_execute_stream(card, words.as_ptr(), words.len(), words.as_ptr().cast(), 0, report.as_mut_ptr().cast()) };
    assert_eq!(done, 0);
    [report[15], report[14]]
}

#[test]
fn a_context_without_a_window_has_its_image_once_that_has_a_size() {
    assert_eq!(pe_wgpu_context_window_image(u64::MAX), GONE);
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("window_image");
    let card = card::open(if cfg!(target_vendor = "apple") { 2 } else { 1 }, false, &cache);
    if card == 0 {
        return;
    }
    assert_eq!(pe_wgpu_context_window_image(card), OUTDATED);
    assert_eq!(configure(card, [64, 48]), 0);
    assert_eq!(pe_wgpu_context_window_image(card), READY);
    assert_eq!(frame(card)[1], 0);
    pe_wgpu_context_destroy(card);
    assert_eq!(pe_wgpu_context_window_image(card), GONE);
}

/// A window that is never shown. Its size changes behind the back of the card, as when
/// somebody drags its corner.
#[cfg(windows)]
#[test]
fn a_window_that_changed_wants_to_be_configured_and_goes_on() {
    use std::{ffi::c_void, ptr::null_mut};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExA(more: u32, class: *const u8, name: *const u8, style: u32, x: i32, y: i32, w: i32, h: i32, of: *mut c_void, menu: *mut c_void, module: *mut c_void, with: *mut c_void) -> *mut c_void;
        fn SetWindowPos(window: *mut c_void, after: *mut c_void, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
        fn DestroyWindow(window: *mut c_void) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    }
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("window_image");
    for backend in [1, 4] {
        // SAFETY: the texts end with a zero, and the window outlives its context.
        unsafe {
            let module = GetModuleHandleA(std::ptr::null());
            // A frameless window, so that all of it is drawn into.
            let window = CreateWindowExA(0, c"STATIC".as_ptr().cast(), c"window image".as_ptr().cast(), 0x8000_0000, 0, 0, 320, 200, null_mut(), null_mut(), module, null_mut());
            assert!(!window.is_null());
            let resize = |w, h| assert_ne!(SetWindowPos(window, null_mut(), 0, 0, w, h, 0x2 | 0x4 | 0x10), 0);
            let card = card::open_in(backend, (2, window as u64, module as u64), false, &cache);
            if card != 0 {
                assert_eq!(pe_wgpu_context_window_image(card), OUTDATED, "{backend}");
                assert_eq!(configure(card, [320, 200]), 0);
                for _ in 0..3 {
                    assert_eq!(pe_wgpu_context_window_image(card), READY, "{backend}");
                    // Asked twice, it is still the same image.
                    assert_eq!(pe_wgpu_context_window_image(card), READY, "{backend}");
                    assert_eq!(frame(card), [1, 0], "{backend}");
                }
                for size in [[640, 400], [200, 120], [1, 1]] {
                    resize(size[0], size[1]);
                    let mut asked = vec![];
                    // What the interface says of a window that changed is its own affair, but
                    // the frame is drawn at the latest after the window is configured again.
                    for _ in 0..8 {
                        asked.push(pe_wgpu_context_window_image(card));
                        match asked[asked.len() - 1] {
                            READY => break,
                            NOT_NOW => std::thread::sleep(std::time::Duration::from_millis(5)),
                            OUTDATED => assert_eq!(configure(card, size.map(|v| v as u32)), 0),
                            other => panic!("{backend}: {other}"),
                        }
                    }
                    println!("interface {backend}, {size:?}: {asked:?}");
                    assert_eq!(asked.last(), Some(&READY), "{backend}: {asked:?}");
                    assert_eq!(frame(card), [1, 0], "{backend}");
                }
                // Nothing to draw into, as while a window is minimized. No answer ends the game.
                resize(0, 0);
                let empty = pe_wgpu_context_window_image(card);
                println!("interface {backend}, empty: {empty}");
                assert_ne!(empty, GONE, "{backend}");
                pe_wgpu_context_destroy(card);
            }
            DestroyWindow(window);
        }
    }
}
