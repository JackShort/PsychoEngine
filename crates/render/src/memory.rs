//! The memory of the browser player.
//!
//! The allocator of the standard library joins every freed block with its free neighbours and
//! sorts what comes of it, and cuts it up again for the next request. A game asks for thousands
//! of small blocks in every frame, and gives most of them back in the same one. In a large
//! battle that took a seventh of the frame. So blocks of the same size wait here for the next
//! request of that size, up to 16 MiB in all.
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
#[cfg(not(target_feature="atomics"))]
const MOST: usize = 16 << 20;

#[cfg(not(target_feature="atomics"))]
struct Waiting {
    /// The first block of each size. A waiting block starts with the address of the next.
    first: [*mut u8; LISTS],
    bytes: usize,
    /// The list that gives blocks back when there are too many.
    next: usize,
}
#[cfg(not(target_feature="atomics"))]
struct Memory(UnsafeCell<Waiting>);
#[cfg(not(target_feature="atomics"))]
#[global_allocator]
static MEMORY: Memory = Memory(UnsafeCell::new(Waiting { first: [null_mut(); LISTS], bytes: 0, next: 0 }));

// SAFETY: a WebAssembly module without shared memory has one thread.
#[cfg(not(target_feature="atomics"))]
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

#[cfg(not(target_feature="atomics"))]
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

#[cfg(not(target_feature="atomics"))]
impl Memory {
    unsafe fn take(&self, k: usize) -> *mut u8 {
        unsafe {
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
    unsafe fn put(&self, k: usize, block: *mut u8) {
        unsafe {
            let waiting = &mut *self.0.get();
            block.cast::<*mut u8>().write(waiting.first[k]);
            waiting.first[k] = block;
            waiting.bytes += k * STEP;
            if waiting.bytes > MOST {
                waiting.shed();
            }
        }
    }
}


// The thread that presents a tick also frees blocks from the simulation.
// Share short lists across workers. No thread waits for another worker:
// if a bin is busy, fall back to System, always with the same rounded
// layout. No thread locals are needed during worker stack or TLS setup.
#[cfg(target_feature="atomics")]
use shared::Memory;
#[cfg(target_feature="atomics")]
mod shared {
    use super::{LISTS, STEP, whole, GlobalAlloc, System, UnsafeCell, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct List {
        head: *mut u8,
        bytes: usize,
    }

    #[repr(align(64))]
    struct Bin {
        busy: AtomicBool,
        list: UnsafeCell<List>,
    }
    // SAFETY: only the worker that acquired busy can touch this list, until
    // the release store. All blocks in it came from System.
    unsafe impl Sync for Bin {}

    pub(super) struct Memory([Bin; LISTS]);
    #[global_allocator]
    static MEMORY: Memory = Memory([const {
        Bin { busy: AtomicBool::new(false), list: UnsafeCell::new(List { head: null_mut(), bytes: 0 }) }
    }; LISTS]);

    impl Bin {
        #[inline(always)]
        fn access<T>(&self, f: impl FnOnce(&mut List) -> T) -> Option<T> {
            if self.busy.swap(true, Ordering::Acquire) {
                return None;
            }
            // SAFETY: exclusive until the release below. Neither operation
            // calls the allocator or any user code.
            let result = f(unsafe { &mut *self.list.get() });
            self.busy.store(false, Ordering::Release);
            Some(result)
        }
    }

    impl Memory {
        pub(super) unsafe fn take(&self, k: usize) -> *mut u8 {
            let block = self.0[k].access(|list| {
                let block = list.head;
                if !block.is_null() {
                    // SAFETY: put stored the previous head in this block.
                    list.head = unsafe { block.cast::<*mut u8>().read() };
                    list.bytes -= k * STEP;
                }
                block
            }).unwrap_or(null_mut());
            if block.is_null() { unsafe { System.alloc(whole(k)) } } else { block }
        }

        pub(super) unsafe fn put(&self, k: usize, block: *mut u8) {
            // At most 16 MiB across the player. Give the small sizes used
            // by strings, map nodes and transforms more room than rare ones.
            let limit = if k <= 128 { 64 << 10 } else { 8 << 10 };
            let kept = self.0[k].access(|list| {
                if list.bytes + k * STEP > limit {
                    return false;
                }
                // SAFETY: this freed block is aligned and has room for a
                // wasm32 pointer even in the smallest list.
                unsafe { block.cast::<*mut u8>().write(list.head) };
                list.head = block;
                list.bytes += k * STEP;
                true
            });
            if kept != Some(true) { unsafe { System.dealloc(block, whole(k)) } }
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
            self.take(k)
        }
    }
    #[inline(never)]
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe {
            let Some(k) = list(layout) else { return System.dealloc(block, layout) };
            self.put(k, block);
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
pub unsafe extern "C" fn memcmp(a: *const std::ffi::c_void, b: *const std::ffi::c_void, n: usize) -> i32 {
    // WebAssembly words are little-endian. Only look up the first pair
    // that differs. Word equality needs no byte swaps or endianness fix.
    let (a, b) = (a.cast::<u8>(), b.cast::<u8>());
    unsafe {
        let difference = |i: usize| i32::from(*a.add(i)) - i32::from(*b.add(i));
        if n >= 8 {
            let mut i = 0;
            loop {
                let xor = a.add(i).cast::<u64>().read_unaligned() ^ b.add(i).cast::<u64>().read_unaligned();
                if xor != 0 {
                    return difference(i + (xor.trailing_zeros() as usize >> 3));
                }
                if i == n - 8 { return 0; }
                i = (i + 8).min(n - 8);
            }
        }
        for i in 0..n {
            let d = difference(i);
            if d != 0 { return d; }
        }
        0
    }
}
