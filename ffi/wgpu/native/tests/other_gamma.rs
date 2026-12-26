//! An image that shaders draw into and read both with sRGB and without, on every
//! interface that this computer has a card for.
mod card;

use pe_wgpu::*;
use std::path::Path;

const PLAIN: u32 = 4;
const GAMMA: u32 = 5;
/// To copy to and from, to read in shaders and to draw into.
const USES: u32 = 1 | 2 | 4 | 16;
const OTHER_GAMMA: u32 = 1 << 31;
const READ: &str = "@group(0) @binding(0) var<storage,read_write> x:array<u32>;
@group(0) @binding(1) var plain:texture_2d<f32>;
@group(0) @binding(2) var gamma:texture_2d<f32>;
@compute @workgroup_size(1) fn main(){
  x[0]=u32(round(textureLoad(plain,vec2i(1,1),0).r*1000.));
  x[1]=u32(round(textureLoad(gamma,vec2i(1,1),0).r*1000.));
}";

/// The errors of a stream that is not broken.
fn run(card: u64, commands: &[(u32, &[u32])]) -> u32 {
    let mut words = vec![];
    for (command, operands) in commands {
        words.push((operands.len() as u32 + 1) << 16 | command);
        words.extend(*operands);
    }
    let mut report = [0u32; 16];
    // SAFETY: the pointers and lengths are of these two, and a report is 16 words.
    let done = unsafe { pe_wgpu_execute_stream(card, words.as_ptr(), words.len(), READ.as_ptr(), READ.len(), report.as_mut_ptr().cast()) };
    assert_eq!(done, 0);
    report[14]
}

#[test]
fn an_image_is_drawn_and_read_with_and_without_srgb() {
    for (backend, name) in [(1, "Vulkan"), (2, "Metal"), (4, "Direct3D 12")] {
        let card = card::open(backend, false, Path::new("off"));
        if card == 0 {
            println!("{name}: skipped, no card");
            continue;
        }
        let main = READ.find("main").unwrap() as u32;
        let setup: [(u32, &[u32]); 4] = [
            (1, &[1, 8, 0x80 | 4, 0, 0]),
            (1, &[2, 8, 1 | 8, 0, 0]),
            (5, &[3, 0, READ.len() as u32, 0, 0]),
            (10, &[4, 0, 3, main, 4, 0]),
        ];
        assert_eq!(run(card, &setup), 0);

        // Without the bit there is only the image's own format.
        let image = |own, usage| [5, 4, 4, 3, 1, 1, own, usage];
        // Layer 1 of its three, as the renderer keeps what lies on surfaces.
        let layer = |id, format| [id, 5, format, 0, 0, 0, 1, 1, 1, 0];
        assert_eq!(run(card, &[(2, &image(PLAIN, USES)), (41, &layer(6, PLAIN))]), 0);
        assert_eq!(run(card, &[(2, &image(PLAIN, USES)), (41, &layer(7, GAMMA))]), 1);

        for own in [PLAIN, GAMMA] {
            let made: [(u32, &[u32]); 4] = [
                (2, &image(own, USES | OTHER_GAMMA)),
                (41, &layer(6, PLAIN)),
                (41, &layer(7, GAMMA)),
                (8, &[8, 4, 2, 0, 3, 0, 1, 1, 0, 0, 1, 3, 6, 0, 0, 2, 3, 7, 0, 0]),
            ];
            assert_eq!(run(card, &made), 0);
            // Half of the light is byte 128 without sRGB and 188 with it.
            for (view, bytes) in [(6, [502, 216]), (7, [737, 503])] {
                let half = 0.5f32.to_bits();
                let request = view;
                let drawn: [(u32, &[u32]); 10] = [
                    (17, &[view, 1, half, half, half, half, 0, 0, 0, 0, 0]),
                    (19, &[0]),
                    (18, &[0, 0]),
                    (25, &[1, 4]),
                    (26, &[1, 0, 8, 0]),
                    (34, &[1, 1, 1]),
                    (19, &[1]),
                    (20, &[1, 0, 2, 0, 8]),
                    (36, &[request, 2, 0, 8]),
                    (63, &[]),
                ];
                assert_eq!(run(card, &drawn), 0);
                let mut read = [0u32; 2];
                // SAFETY: there is room for the 8 bytes.
                assert_eq!(unsafe { pe_wgpu_take_readback(card, request, read.as_mut_ptr().cast(), 8) }, 8);
                println!("{name}: own format {own}, drawn through {}, read {read:?}", if view == 6 { PLAIN } else { GAMMA });
                // One byte more or less, as cards round.
                assert!(read.iter().zip(bytes).all(|(&a, b)| a.abs_diff(b) <= 5), "{read:?} instead of {bytes:?}");
            }
        }
        pe_wgpu_context_destroy(card);
    }
}
