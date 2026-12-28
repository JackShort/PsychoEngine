//! Buffer uploads must be visible to their submission, even when issued in
//! another packet, and a reused staging chunk must not overwrite in-flight data.
mod card;

use pe_wgpu::*;
use std::path::Path;

fn execute(card: u64, commands: &[(u32, &[u32])], payload: &[u8]) -> [u32; 16] {
    let mut words = vec![];
    for (op, operands) in commands {
        words.push((operands.len() as u32 + 1) << 16 | op);
        words.extend(*operands);
    }
    let mut report = [0; 16];
    // SAFETY: words, payload and the sixteen-word report remain live during the call.
    let rc = unsafe {
        pe_wgpu_execute_stream(card, words.as_ptr(), words.len(), payload.as_ptr(), payload.len(), report.as_mut_ptr().cast())
    };
    assert_eq!((rc, report[14]), (0, 0), "{report:?}");
    report
}

fn read(card: u64, request: u32, expected: &[u8]) {
    let mut seen = vec![0; expected.len()];
    // SAFETY: the allocation has the advertised size.
    let count = unsafe { pe_wgpu_take_readback(card, request, seen.as_mut_ptr(), seen.len()) };
    assert_eq!(count, expected.len() as i64);
    assert_eq!(seen, expected);
}

#[test]
fn ordinary_and_late_uploads_are_recalled_in_order() {
    for (backend, name) in [(1, "Vulkan"), (2, "Metal"), (4, "Direct3D 12")] {
        let card = card::open(backend, false, Path::new("off"));
        if card == 0 {
            println!("{name}: skipped, no card");
            continue;
        }
        const SIZE: u32 = (4 << 20) + 64;
        execute(card, &[(1, &[1, SIZE, 0x0c, 0, 0]), (1, &[2, 16, 0x09, 0, 0])], &[]);
        // The first upload spans a chunk. A submission can arrive later.
        let made = execute(card, &[(14, &[1, 0, 0, SIZE])], &vec![0x55; SIZE as usize]);
        assert_eq!((made[6], made[13]), (1, 0));
        for n in 1..=48u8 {
            let payload = [n, 1, 2, 3, n, 5, 6, 7, n, 9, 10, 11];
            // OP_WRITE_BUFFER with a final 1 is a late write; legacy ordinary
            // writes are four operands. Even a range touched by both stays ordered.
            let stats = execute(card, &[
                (14, &[1, SIZE-16, 0, 4]),
                (14, &[1, SIZE-12, 0, 4, 1]),
                (14, &[1, SIZE-12, 4, 4]),
                (14, &[1, SIZE-8, 8, 4, 1]),
                (20, &[1, SIZE-16, 2, 0, 16]),
                (36, &[20, 2, 0, 16]),
                (63, &[]),
            ], &payload);
            assert_eq!((stats[6], stats[12], stats[13]), (4, 1, 1));
            let mut expected = payload.to_vec();
            expected.extend([0x55; 4]);
            read(card, 20, &expected);
        }
        // Keep several requests in flight before reading any answers. Each
        // one needs the bytes of its own submission.
        for n in 1..=12u8 {
            let slot = 8 + u32::from(n);
            let stats = execute(card, &[
                (1, &[slot, 16, 0x09, 0, 0]),
                (14, &[1, 0, 0, 16, 1]),
                (20, &[1, 0, slot, 0, 16]),
                (65, &[slot, slot, 0, 16]),
                (63, &[]),
            ], &[n; 16]);
            assert_eq!((stats[6], stats[13]), (1, 1));
        }
        // An upload to a staging target is itself enough to require a submit,
        // even when no draw or compute command has opened a regular encoder.
        let bytes = [0xa4; 16];
        let stats = execute(card, &[(14, &[2, 0, 0, 16, 1]), (36, &[21, 2, 0, 16]), (63, &[])], &bytes);
        read(card, 21, &bytes);
        assert_eq!((stats[6], stats[12], stats[13]), (1, 1, 1));
        for n in 1..=12u8 {
            read(card, 8 + u32::from(n), &[n; 16]);
        }
        println!("{name}: verified 48 frames, chunk rollover, mixed uploads and upload-only readback");
        pe_wgpu_context_destroy(card);
    }
}
