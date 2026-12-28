//! Standalone browser transfer reader. It must run before the player is available.
use brotli_decompressor::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};
use std::cell::RefCell;
const MAX: usize = 512 * 1024 * 1024;
thread_local! { static BUFFER: RefCell<(Vec<u8>,usize)> = const { RefCell::new((Vec::new(),0)) }; }

#[unsafe(no_mangle)]
pub extern "C" fn pe_transfer_prepare(encoded: usize, decoded: usize) -> usize {
    BUFFER.with_borrow_mut(|(data, split)| {
        data.clear();
        *split = 0;
        if encoded == 0 || decoded == 0 || encoded > MAX || decoded > MAX {
            return 0;
        }
        let n = encoded + decoded;
        if data.try_reserve_exact(n).is_err() {
            return 0;
        }
        data.resize(n, 0);
        *split = encoded;
        data.as_mut_ptr() as usize
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pe_transfer_unpack() -> usize {
    BUFFER.with_borrow_mut(|(data, split)| {
        if *split == 0 || data[0] & 15 != 11 {
            return 0;
        }
        let (input, output) = data.split_at_mut(*split);
        let mut i = input.len();
        let mut o = output.len();
        let mut state = BrotliState::new_strict(
            StandardAlloc::default(), StandardAlloc::default(), StandardAlloc::default()
        );
        let result = BrotliDecompressStream(
            &mut i, &mut 0, input, &mut o, &mut 0, output, &mut 0, &mut state
        );
        if matches!(result, BrotliResult::ResultSuccess) && i == 0 && o == 0 {
            output.as_ptr() as usize
        } else {
            0
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pe_transfer_release() {
    BUFFER.with_borrow_mut(|buf| *buf = (Vec::new(), 0));
}
