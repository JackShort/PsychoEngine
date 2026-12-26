//! The most layers that a context names are the most that it takes, on every
//! interface that this computer has a card for.
use pe_wgpu::*;
use std::ptr::null;

#[test]
fn an_image_can_have_as_many_layers_as_the_limits_say() {
    for (backend, name) in [(1, "Vulkan"), (2, "Metal"), (4, "Direct3D 12")] {
        // SAFETY: there is no path and no window.
        let card = unsafe { pe_wgpu_context_create(backend, 0, 0, null(), 0, 0, 0, 0, 0, 0, 0) };
        if card == 0 {
            println!("{name}: skipped, no card");
            continue;
        }
        // Three numbers of 64 bits, then six of 32.
        let mut limits = [0u64; 6];
        // SAFETY: that is the struct in lib.rs, which has 48 bytes.
        assert_eq!(unsafe { pe_wgpu_context_limits(card, limits.as_mut_ptr().cast()) }, 0);
        let layers = (limits[5] >> 32) as u32;
        println!("{name}: {layers} layers, {} pixels wide", limits[3] as u32);
        assert!(layers >= 256);
        for (layers, refused) in [(layers, 0), (layers + 1, 1)] {
            let mut report = [0u32; 16];
            // An image of one pixel in RGBA8 that shaders read.
            let words = [9 << 16 | 2, 1, 1, 1, layers, 1, 1, 4, 4];
            // SAFETY: the pointers and lengths are of these arrays, and a report is 16 words.
            let done = unsafe { pe_wgpu_execute_stream(card, words.as_ptr(), words.len(), null(), 0, report.as_mut_ptr().cast()) };
            assert_eq!((done, report[14]), (0, refused), "{layers} layers");
        }
        pe_wgpu_context_destroy(card);
    }
}
