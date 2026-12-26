//! The last pass of a player, which brings the finished picture into its window, with the stream
//! and the shader of `targets/player-desktop/src/game_picture.blood`.
mod card;

use pe_wgpu::*;
use std::path::Path;

const LINE: &str = "WINDOW_COPY_WGSL: str = \"";
const RGBA8: u32 = 4;
const BGRA8: u32 = 6;
/// Whatever format the window has
const WINDOW: u32 = 0;

#[derive(Default)]
struct Stream {
    words: Vec<u32>,
    payload: Vec<u8>,
}
impl Stream {
    fn op(&mut self, code: u32, body: &[u32]) {
        self.words.push((body.len() as u32 + 1) << 16 | code);
        self.words.extend(body);
    }
    fn bytes(&mut self, bytes: &[u8]) -> [u32; 2] {
        let at = self.payload.len() as u32;
        self.payload.extend(bytes);
        self.payload.resize(self.payload.len().next_multiple_of(4), 0);
        [at, bytes.len() as u32]
    }
    /// An image and the view of it, which has the next number
    fn image(&mut self, id: u32, [w, h]: [u32; 2], format: u32, usage: u32) {
        let [name, n] = self.bytes(b"image");
        self.op(40, &[id, w, h, 1, 1, 1, format, usage, 1, name, n]);
        self.op(41, &[id + 1, id, 0xff, 0, 0, 0, 1, 0, 1, 0]);
    }
    /// Fills the image behind a view with one colour.
    fn fill(&mut self, view: u32) {
        let [name, n] = self.bytes(b"picture");
        self.op(44, &[name, n, 1, view, 0, 1, 1, 0, 0, 0, 0, 0, 2, 1, 0, 0, 0, 0, 0, u32::MAX, u32::MAX, 0]);
        self.op(19, &[0]);
    }
    /// The program for targets of a format, and the group that reads the picture behind view 2
    fn program(&mut self, id: u32, format: u32) {
        let [[name, n], [corner, c], [shown, s]] = [&b"window copy"[..], b"corner", b"shown"].map(|t| self.bytes(t));
        self.op(60, &[id, 0, name, n, 3, corner, c, 0, 3, shown, s, 0, 0, 0, 0, 0, 0xff, 1, u32::MAX, 0, 0, 1, format, 15, 0]);
        self.op(8, &[id + 1, id, 1, 0, 2, 0, 3, 2, 0, 0, 1, 4, 4, 0, 0]);
    }
    fn copy(&mut self, program: u32, view: u32) {
        let [name, n] = self.bytes(b"window");
        self.op(44, &[name, n, 1, view, 0, 1, 1, 0, 0, 0, 0, 0, 2, 1, 0, 0, 0, 0, 0, u32::MAX, u32::MAX, 0]);
        self.op(25, &[0, program]);
        self.op(26, &[0, 0, program + 1, 0]);
        self.op(31, &[3, 1, 0, 0]);
        self.op(19, &[0]);
    }
    /// Sends it: how many images of the window were shown, and the errors.
    fn send(mut self, card: u64) -> [u32; 2] {
        self.op(16, &[0]);
        let mut report = [0u32; 16];
        // SAFETY: the pointers and lengths are of these, and a report is 16 words.
        let done = unsafe { pe_wgpu_execute_stream(card, self.words.as_ptr(), self.words.len(), self.payload.as_ptr(), self.payload.len(), report.as_mut_ptr().cast()) };
        assert_eq!(done, 0);
        [report[15], report[14]]
    }
}

fn shader() -> String {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../targets/player-desktop/src/game_picture.blood");
    let text = std::fs::read_to_string(&file).unwrap();
    let from = text.find(LINE).unwrap() + LINE.len();
    let line = text[from..].lines().next().unwrap();
    line.strip_suffix('"').unwrap().replace("\\n", "\n")
}

/// Image 1 with view 2, the shader 3, the sampler 4, and 5 and 6 for the window.
fn prepare(s: &mut Stream, texels: &[u8; 16]) {
    s.image(1, [2, 2], RGBA8, 2 | 4 | 16);
    let [at, n] = s.bytes(texels);
    s.op(62, &[1, 0, 0, 0, 0, 2, 2, 1, 8, 2, 0, at, n]);
    let [code, c] = s.bytes(shader().as_bytes());
    let [name, l] = s.bytes(b"window copy");
    s.op(5, &[3, code, c, name, l]);
    s.op(42, &[4, 0, 0, 0, 1, 1, 0, 0, 32f32.to_bits(), 0xff, 1, 0]);
    s.program(5, WINDOW);
}

const TEXELS: [u8; 16] = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 200, 100, 50, 255];

#[test]
fn the_picture_fills_a_larger_image_the_right_way_up() {
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("window_copy");
    for backend in if cfg!(target_vendor = "apple") { vec![2] } else { vec![1, 4] } {
        let card = card::open(backend, false, &cache);
        if card == 0 {
            continue;
        }
        // BGRA8, for drawing, in step with the screen, opaque, sRGB, two frames.
        let config = [64, 32, BGRA8, 0x10, 0, 1, 0, 2];
        // SAFETY: the struct has eight numbers of 32 bits.
        assert_eq!(unsafe { pe_wgpu_context_configure_surface(card, config.as_ptr().cast()) }, 0);
        let mut s = Stream::default();
        prepare(&mut s, &TEXELS);
        s.copy(5, 0);
        // The same into an image that can be read, larger than the picture
        s.program(7, BGRA8);
        s.image(9, [64, 32], BGRA8, 1 | 16);
        s.copy(7, 10);
        let [name, n] = s.bytes(b"pixels");
        s.op(1, &[11, 256 * 32, 1 | 8, name, n]);
        s.op(46, &[9, 0, 0, 0, 0, 64, 32, 1, 0, 11, 0, 256, 32]);
        s.op(36, &[1, 11, 0, 256 * 32]);
        assert_eq!(s.send(card)[1], 0, "{backend}");
        assert_eq!(pe_wgpu_context_poll_timeout(card, 0, 5000), 0);
        let mut pixels = vec![0u8; 256 * 32];
        // SAFETY: the length is the one of the buffer.
        assert_eq!(unsafe { pe_wgpu_take_readback(card, 1, pixels.as_mut_ptr(), pixels.len()) }, 256 * 32);
        for (x, y, texel) in [(0, 0, 0), (63, 0, 1), (0, 31, 2), (63, 31, 3)] {
            let got = &pixels[y * 256 + x * 4..][..4];
            let own = &TEXELS[texel * 4..][..4];
            assert_eq!(got, [own[2], own[1], own[0], 255], "{backend}: {x}, {y}");
        }
        pe_wgpu_context_destroy(card);
    }
}

/// A window that is never shown.
#[cfg(windows)]
#[test]
fn only_the_pass_into_the_window_shows_its_image() {
    use std::{ffi::c_void, ptr::null_mut};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExA(more: u32, class: *const u8, name: *const u8, style: u32, x: i32, y: i32, w: i32, h: i32, of: *mut c_void, menu: *mut c_void, module: *mut c_void, with: *mut c_void) -> *mut c_void;
        fn DestroyWindow(window: *mut c_void) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    }
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("window_copy");
    for backend in [1, 4] {
        // SAFETY: the texts end with a zero, and the window outlives its context.
        unsafe {
            let module = GetModuleHandleA(std::ptr::null());
            let window = CreateWindowExA(0, c"STATIC".as_ptr().cast(), c"window copy".as_ptr().cast(), 0x8000_0000, 0, 0, 320, 200, null_mut(), null_mut(), module, null_mut());
            assert!(!window.is_null());
            let card = card::open_in(backend, (2, window as u64, module as u64), false, &cache);
            if card != 0 {
                let config = [320, 200, BGRA8, 0x10, 0, 1, 0, 2];
                assert_eq!(pe_wgpu_context_configure_surface(card, config.as_ptr().cast()), 0);
                let mut first = Stream::default();
                prepare(&mut first, &TEXELS);
                for turn in 0..4 {
                    // The picture goes to the card without the window.
                    first.fill(2);
                    assert_eq!(std::mem::take(&mut first).send(card), [0, 0], "{backend}, {turn}");
                    assert_eq!(pe_wgpu_context_window_image(card), 0, "{backend}, {turn}");
                    let mut last = Stream::default();
                    last.copy(5, 0);
                    assert_eq!(last.send(card), [1, 0], "{backend}, {turn}");
                }
                // The other way round, the window would show an image that nothing was drawn into.
                assert_eq!(pe_wgpu_context_window_image(card), 0);
                first.fill(2);
                assert_eq!(first.send(card), [1, 0], "{backend}");
                pe_wgpu_context_destroy(card);
            }
            DestroyWindow(window);
        }
    }
}
