//! The memory of the browser player.
//!
//! The allocator of the standard library joins every freed block with its free neighbours and
//! sorts what comes of it, and cuts it up again for the next request. A game asks for thousands
//! of small blocks in every frame, and gives most of them back in the same one. In a battle of
//! Meridian that took a seventh of the frame. So blocks of the same size wait here for the next
//! request of that size, up to `MOST` bytes in all.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::ptr::null_mut;

/// The allocator below puts four bytes before each block and rounds up to eight in all. Blocks
/// here have what is left of that, so none takes more room than without the lists.
const HEAD: usize = 4;
const STEP: usize = 8;
/// Sizes with a list of their own: up to 8 KiB.
const LISTS: usize = 1025;
/// Far more than a frame gives back, and little beside a game's level.
const MOST: usize = 16 << 20;

struct Waiting {
    /// The first block of each size. A waiting block starts with the address of the next.
    first: [*mut u8; LISTS],
    bytes: usize,
    /// The list that gives blocks back when there are too many.
    next: usize,
}
struct Memory(UnsafeCell<Waiting>);
#[global_allocator]
static MEMORY: Memory = Memory(UnsafeCell::new(Waiting { first: [null_mut(); LISTS], bytes: 0, next: 0 }));

// SAFETY: a WebAssembly module without shared memory has one thread.
unsafe impl Sync for Memory {}

#[inline(always)]
fn list(layout: Layout) -> Option<usize> {
    let k = (layout.size() + HEAD + STEP - 1) / STEP;
    (k < LISTS && layout.align() <= STEP).then_some(k)
}
/// What the block of a list was asked for with.
#[inline(always)]
fn whole(k: usize) -> Layout {
    // SAFETY: the size is small and the alignment a power of two.
    unsafe { Layout::from_size_align_unchecked(k * STEP - HEAD, STEP) }
}

impl Waiting {
    /// Give two blocks back for each that comes, one list after the other, so that no single
    /// call takes long.
    #[cold]
    unsafe fn shed(&mut self) {
        for _ in 0..2 {
            for _ in 0..LISTS {
                if !self.first[self.next].is_null() {
                    break;
                }
                self.next = (self.next + 1) % LISTS;
            }
            let block = self.first[self.next];
            if block.is_null() {
                return;
            }
            // SAFETY: a waiting block is large enough for an address, and nobody else has it.
            unsafe {
                self.first[self.next] = block.cast::<*mut u8>().read();
                System.dealloc(block, whole(self.next));
            }
            self.bytes -= self.next * STEP;
        }
    }
}
// SAFETY: a block belongs to one list by its size alone, comes from the allocator below with that
// list's own layout, and is either in the list or with the program.
unsafe impl GlobalAlloc for Memory {
    // Copied into every place that asks for memory, these two would add 0.5 MB to the player.
    #[inline(never)]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe {
            let Some(k) = list(layout) else { return System.alloc(layout) };
            let waiting = &mut *self.0.get();
            let block = waiting.first[k];
            if block.is_null() {
                return System.alloc(whole(k));
            }
            waiting.first[k] = block.cast::<*mut u8>().read();
            waiting.bytes -= k * STEP;
            block
        }
    }
    #[inline(never)]
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe {
            let Some(k) = list(layout) else { return System.dealloc(block, layout) };
            let waiting = &mut *self.0.get();
            block.cast::<*mut u8>().write(waiting.first[k]);
            waiting.first[k] = block;
            waiting.bytes += k * STEP;
            if waiting.bytes > MOST {
                waiting.shed();
            }
        }
    }
    #[inline(never)]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        unsafe {
            if list(layout).is_none() {
                return System.alloc_zeroed(layout);
            }
            let block = self.alloc(layout);
            if !block.is_null() {
                block.write_bytes(0, layout.size());
            }
            block
        }
    }
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        unsafe {
            let new = Layout::from_size_align_unchecked(size, layout.align());
            match (list(layout), list(new)) {
                (None, None) => System.realloc(block, layout, size),
                (Some(a), Some(b)) if a == b => block,
                _ => {
                    let to = self.alloc(new);
                    if !to.is_null() {
                        to.copy_from_nonoverlapping(block, layout.size().min(size));
                        self.dealloc(block, layout);
                    }
                    to
                }
            }
        }
    }
}

/// Compares two runs of bytes, eight at a time. The one of the standard library goes byte by
/// byte in WebAssembly, and maps with names as their keys spend most of their time there.
/// This definition takes the place of the other, which gives way to any.
///
/// # Safety
/// Both runs have `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    #[inline(always)]
    fn order(x: u64, y: u64) -> i32 {
        i32::from(x > y) - i32::from(x < y)
    }
    // SAFETY: all reads lie within the `n` bytes. What is left at the end is read together with
    // some bytes before it, which are known to be equal by then.
    unsafe {
        let eight = |p: *const u8, i: usize| p.add(i).cast::<u64>().read_unaligned();
        let four = |p: *const u8, i: usize| u64::from(p.add(i).cast::<u32>().read_unaligned().swap_bytes());
        let one = |p: *const u8, i: usize| u64::from(*p.add(i));
        if n >= 8 {
            let mut i = 0;
            loop {
                let (x, y) = (eight(a, i), eight(b, i));
                if x != y {
                    return order(x.swap_bytes(), y.swap_bytes());
                }
                if i == n - 8 {
                    return 0;
                }
                i = (i + 8).min(n - 8);
            }
        }
        if n >= 4 {
            let all = |p| four(p, 0) << 32 | four(p, n - 4);
            return order(all(a), all(b));
        }
        if n == 0 {
            return 0;
        }
        let all = |p| one(p, 0) << 16 | one(p, n / 2) << 8 | one(p, n - 1);
        order(all(a), all(b))
    }
}
