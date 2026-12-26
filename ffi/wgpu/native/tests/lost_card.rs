//! A game loses its card, as with a new driver, closes it and opens it again in the same window.
#![cfg(windows)]
mod card;

use pe_wgpu::*;
use std::{ffi::c_void, path::Path, ptr::null_mut};

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExA(more: u32, class: *const u8, name: *const u8, style: u32, x: i32, y: i32, w: i32, h: i32, of: *mut c_void, menu: *mut c_void, module: *mut c_void, with: *mut c_void) -> *mut c_void;
    fn DestroyWindow(window: *mut c_void) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
}

const READY: i32 = 0;
const GONE: i32 = 3;

fn configure(card: u64) -> i32 {
    // 320 by 200, BGRA8, for drawing, in step with the screen, opaque, sRGB, two frames.
    let config = [320u32, 200, 6, 0x10, 0, 1, 0, 2];
    // SAFETY: the struct has eight numbers of 32 bits.
    unsafe { pe_wgpu_context_configure_surface(card, config.as_ptr().cast()) }
}
/// Fills the window with a colour and shows it: the answer, how many were shown, and the errors.
fn frame(card: u64) -> (i32, u32, u32) {
    let words = [12 << 16 | 17, 0, 1, 0, 0, 0, 1f32.to_bits(), 0, 0, 0, 0, 0, 2 << 16 | 19, 0, 2 << 16 | 16, 0];
    let mut report = [0u32; 16];
    // SAFETY: the pointers and lengths are of these two, and a report is 16 words.
    let done = unsafe { pe_wgpu_execute_stream(card, words.as_ptr(), words.len(), words.as_ptr().cast(), 0, report.as_mut_ptr().cast()) };
    (done, report[15], report[14])
}
fn reason(card: u64) -> u32 {
    let mut code = 0;
    // SAFETY: one number.
    assert_eq!(unsafe { pe_wgpu_context_dx12_removed_reason(card, &mut code) }, 0);
    code
}
fn draws(card: u64) {
    assert_eq!((pe_wgpu_context_window_image(card), frame(card)), (READY, (0, 1, 0)));
}

/// A window that is never shown, and its module
fn window() -> [*mut c_void; 2] {
    // SAFETY: the texts end with a zero.
    unsafe {
        let module = GetModuleHandleA(std::ptr::null());
        let window = CreateWindowExA(0, c"STATIC".as_ptr().cast(), c"lost card".as_ptr().cast(), 0x8000_0000, 0, 0, 320, 200, null_mut(), null_mut(), module, null_mut());
        assert!(!window.is_null());
        [window, module]
    }
}

#[test]
fn a_lost_card_opens_again_in_its_window_once_it_is_closed() {
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lost_card");
    let [window, module] = window();
    // Drawn without a card, so that no other program loses one.
    let open = || card::open_in(4, (2, window as u64, module as u64), true, &cache);
    // Three in a row, and each time the image of the window is taken already or not.
    for taken in [true, false, true] {
        let card = open();
        if card == 0 {
            return println!("skipped: only Direct3D 12 can take a device away");
        }
        assert_eq!(configure(card), 0);
        draws(card);
        draws(card);
        if taken {
            assert_eq!(pe_wgpu_context_window_image(card), READY);
        }
        assert_eq!(reason(card), 0);
        assert_eq!(pe_wgpu_context_dx12_remove_device(card), 0);
        // Direct3D 12 knows it at once, and wgpu only after the next frame, which it calls a good one.
        assert_eq!((reason(card), pe_wgpu_context_is_device_lost(card)), (0x887a_0005, 0));
        assert_eq!(frame(card).0, 0);
        assert_eq!((reason(card), pe_wgpu_context_is_device_lost(card)), (0x887a_0005, 1));
        assert_eq!((pe_wgpu_context_window_image(card), frame(card).0, configure(card)), (GONE, -1, -1));
        // The program gets no other device while it holds this one.
        assert_eq!(open(), 0);
        pe_wgpu_context_destroy(card);

        let again = open();
        assert_ne!(again, 0);
        assert_eq!((configure(again), reason(again)), (0, 0));
        draws(again);
        draws(again);
        pe_wgpu_context_destroy(again);
    }
    // SAFETY: nothing draws into it any more.
    unsafe { DestroyWindow(window) };
}

/// Another card or interface can take the place of the lost one.
#[test]
fn a_window_takes_one_card_after_another() {
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lost_card");
    let [window, module] = window();
    for backend in [1, 4, 1] {
        let card = card::open_in(backend, (2, window as u64, module as u64), false, &cache);
        if card != 0 {
            assert_eq!(configure(card), 0, "{backend}");
            draws(card);
            pe_wgpu_context_destroy(card);
        }
    }
    // SAFETY: nothing draws into it any more.
    unsafe { DestroyWindow(window) };
}
