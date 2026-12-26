//! Which submissions the card has finished, so that a program knows when memory is
//! really free. On every interface that this computer has a card for.
mod card;

use pe_wgpu::*;
use std::{
    path::Path,
    time::{Duration, Instant},
};

/// About a tenth of a second for any card, as every step needs the one before it.
/// Far from the two seconds after which Windows takes a card away.
const WORK: &str = "@group(0) @binding(0) var<storage,read_write> x:array<u32>;
@compute @workgroup_size(1) fn main(){var a=x[0]+3u;for(var i=0u;i<4000000u;i++){a=(a*a+i)^(a>>7u);}x[0]=a;}";

fn progress(card: u64) -> (u64, u64) {
    let mut out = [0u64; 2];
    // SAFETY: the struct has two numbers of 64 bits.
    assert_eq!(unsafe { pe_wgpu_context_submissions(card, out.as_mut_ptr().cast()) }, 0);
    (out[0], out[1])
}
/// The answer to a stream and its errors.
fn execute(card: u64, commands: &[(u32, &[u32])]) -> (i32, u32) {
    let mut words = vec![];
    for (command, operands) in commands {
        words.push((operands.len() as u32 + 1) << 16 | command);
        words.extend(*operands);
    }
    let mut report = [0u32; 16];
    // SAFETY: the pointers and lengths are of these two, and a report is 16 words.
    let done = unsafe { pe_wgpu_execute_stream(card, words.as_ptr(), words.len(), WORK.as_ptr(), WORK.len(), report.as_mut_ptr().cast()) };
    (done, report[14])
}
/// A buffer, the program and what it writes to.
fn prepare(card: u64) {
    let main = [WORK.find("main").unwrap() as u32, 4];
    let made = execute(
        card,
        &[
            (1, &[1, 4, 0x80, 0, 0]),
            (5, &[2, 0, WORK.len() as u32, 0, 0]),
            (10, &[3, 0, 2, main[0], main[1], 0]),
            (8, &[4, 3, 2, 0, 1, 0, 1, 1, 0, 0]),
        ],
    );
    assert_eq!(made, (0, 0));
}
/// One submission with the work.
fn send(card: u64) -> (i32, u32) {
    execute(card, &[(18, &[0, 0]), (25, &[1, 3]), (26, &[1, 0, 4, 0]), (34, &[1, 1, 1]), (19, &[1]), (63, &[])])
}

#[test]
fn work_counts_as_done_when_the_card_has_finished_it() {
    for (backend, name) in [(1, "Vulkan"), (2, "Metal"), (4, "Direct3D 12")] {
        let card = card::open(backend, false, Path::new("off"));
        if card == 0 {
            println!("{name}: skipped, no card");
            continue;
        }
        prepare(card);
        assert_eq!(progress(card), (0, 0));

        for _ in 0..3 {
            assert_eq!(send(card), (0, 0));
        }
        assert_eq!(progress(card).0, 3);
        assert_eq!(pe_wgpu_context_poll_timeout(card, 0, 5000), 0);
        assert_eq!(progress(card), (3, 3));

        // Nobody waits here: the numbers go up one after the other all the same.
        let start = Instant::now();
        for _ in 0..3 {
            assert_eq!(send(card), (0, 0));
        }
        let mut seen = vec![progress(card)];
        let (mut calls, mut longest) = (1, Duration::ZERO);
        while seen[seen.len() - 1].1 < 6 {
            assert!(start.elapsed() < Duration::from_secs(10), "{seen:?}");
            let call = Instant::now();
            let now = progress(card);
            longest = longest.max(call.elapsed());
            calls += 1;
            if seen[seen.len() - 1] != now {
                seen.push(now);
            }
        }
        println!("{name}: {seen:?} in {:?}, {calls} calls, the longest {longest:?}", start.elapsed());
        assert_eq!(seen[0], (6, 3), "the first answer comes before the work is done");
        assert!(seen.is_sorted_by_key(|&(_, done)| done) && seen.iter().all(|&(sent, _)| sent == 6));
        pe_wgpu_context_destroy(card);
    }
}

#[test]
fn nothing_is_left_to_wait_for_after_a_loss() {
    // Without a card, so that no other program loses one.
    let card = card::open(4, true, Path::new("off"));
    if card == 0 {
        return println!("skipped: only Direct3D 12 can take a device away");
    }
    prepare(card);
    assert_eq!((send(card), progress(card)), ((0, 0), (1, 0)));
    assert_eq!(pe_wgpu_context_dx12_remove_device(card), 0);
    // Direct3D 12 ends the work at once. wgpu only notices when it makes something.
    assert_eq!((pe_wgpu_context_is_device_lost(card), progress(card)), (0, (1, 1)));
    execute(card, &[(1, &[5, 4, 0x80, 0, 0])]);
    assert_eq!((pe_wgpu_context_is_device_lost(card), progress(card)), (1, (1, 1)));
    pe_wgpu_context_destroy(card);
}

#[test]
fn without_a_context_there_is_no_answer() {
    let mut out = [7u64; 2];
    // SAFETY: the struct has two numbers of 64 bits, and null is no place.
    unsafe {
        assert_eq!(pe_wgpu_context_submissions(0, out.as_mut_ptr().cast()), -1);
        assert_eq!(pe_wgpu_context_submissions(999, out.as_mut_ptr().cast()), -1);
    }
    assert_eq!(out, [7, 7]);
}
