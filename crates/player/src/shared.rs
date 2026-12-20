//! State handed to GPU map callbacks and packets streamed in bounded slices.
//! The browser module keeps its single-threaded cells and JS-owned buffers.
//! A native device may complete a mapping on another thread, so the desktop
//! player uses locked equivalents with the same accessors.
#[cfg(target_arch = "wasm32")]
mod imp {
    pub(crate) type Shared<T> = std::rc::Rc<std::cell::RefCell<T>>;
    pub(crate) type Flag = std::rc::Rc<std::cell::Cell<bool>>;
    pub(crate) use js_sys::Uint8Array as Packet;
    pub(crate) fn same(a: &Packet, b: &Packet) -> bool {
        js_sys::Object::is(a, b)
    }
}
#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    };
    pub(crate) struct Shared<T>(Arc<Mutex<T>>);
    impl<T> Clone for Shared<T> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }
    impl<T: Default> Default for Shared<T> {
        fn default() -> Self {
            Self(Arc::default())
        }
    }
    impl<T> Shared<T> {
        pub(crate) fn borrow(&self) -> MutexGuard<'_, T> {
            self.0.lock().unwrap_or_else(PoisonError::into_inner)
        }
        pub(crate) fn borrow_mut(&self) -> MutexGuard<'_, T> {
            self.borrow()
        }
    }
    #[derive(Clone, Default)]
    pub(crate) struct Flag(Arc<AtomicBool>);
    impl Flag {
        pub(crate) fn get(&self) -> bool {
            self.0.load(Ordering::Acquire)
        }
        pub(crate) fn set(&self, value: bool) {
            self.0.store(value, Ordering::Release)
        }
    }
    /// An immutable prepared upload. Slices identify the packet by address,
    /// like the transferred typed array on the page.
    #[derive(Clone)]
    pub struct Packet(Arc<Vec<u8>>);
    pub struct Rows<'a>(&'a [u8]);
    impl Packet {
        pub fn new(bytes: Vec<u8>) -> Self {
            Self(Arc::new(bytes))
        }
        pub fn length(&self) -> u32 {
            self.0.len() as u32
        }
        pub fn subarray(&self, begin: u32, end: u32) -> Rows<'_> {
            Rows(&self.0[begin as usize..end as usize])
        }
    }
    impl std::ops::Deref for Packet {
        type Target = [u8];
        fn deref(&self) -> &[u8] {
            &self.0
        }
    }
    impl Rows<'_> {
        pub fn copy_to(&self, out: &mut [u8]) {
            out.copy_from_slice(self.0)
        }
    }
    pub(crate) fn same(a: &Packet, b: &Packet) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
}
pub(crate) use imp::{Flag, Shared, same};
#[cfg(target_arch = "wasm32")]
pub(crate) use imp::Packet;
#[cfg(not(target_arch = "wasm32"))]
pub use imp::Packet;
