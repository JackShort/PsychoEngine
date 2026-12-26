//! Work of the graphics card that the system broke off.
//!
//! macOS stops work that keeps the card from drawing windows, and Metal says so
//! only to whoever asks the command buffer. wgpu does not ask, so what the work
//! should have written is missing without a word. In a program that listens every
//! command buffer gets a listener as it is made, wgpu's own included: a queue of
//! our own stands between wgpu and Metal's.
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};
use wgpu as w;

pub static LISTENS: AtomicBool = AtomicBool::new(false);
pub static TOTAL: AtomicU32 = AtomicU32::new(0);

pub fn note(lost: &AtomicU32, count: u32) {
    lost.fetch_add(count, Relaxed);
    TOTAL.fetch_add(count, Relaxed);
}

/// `opened` with a queue that counts losses in `lost`, where the program listens
/// and the system can tell.
pub fn with_listener(adapter: &w::Adapter, descriptor: &w::DeviceDescriptor<'_>, opened: (w::Device, w::Queue), lost: &Arc<AtomicU32>) -> (w::Device, w::Queue) {
    #[cfg(target_vendor = "apple")]
    if LISTENS.load(Relaxed)
        && let Some(listening) = metal::listen(adapter, descriptor, &opened.0, lost.clone())
    {
        return listening;
    }
    let _ = (adapter, descriptor, lost);
    opened
}

#[cfg(target_vendor = "apple")]
mod metal {
    use super::*;
    use block2::RcBlock;
    use objc2::{
        AnyThread, DefinedClass, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, NSObject, ProtocolObject, Sel},
    };
    use objc2_metal::{MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandQueue};
    use std::ptr::NonNull;
    use w::hal::{Adapter as _, Queue as _, api::Metal};

    type Buffer = ProtocolObject<dyn MTLCommandBuffer>;
    type Queue = ProtocolObject<dyn MTLCommandQueue>;
    struct Between {
        real: Retained<Queue>,
        listener: RcBlock<dyn Fn(NonNull<Buffer>)>,
    }
    define_class!(
        // SAFETY: NSObject asks nothing of its subclasses, and this one has no Drop.
        #[unsafe(super(NSObject))]
        #[ivars = Between]
        struct Listening;
        impl Listening {
            #[unsafe(method_id(commandBuffer))]
            fn command_buffer(&self) -> Option<Retained<Buffer>> {
                self.heard(self.ivars().real.commandBuffer())
            }
            #[unsafe(method_id(commandBufferWithUnretainedReferences))]
            fn command_buffer_with_unretained_references(&self) -> Option<Retained<Buffer>> {
                self.heard(self.ivars().real.commandBufferWithUnretainedReferences())
            }
            /// Everything else is for Metal's queue.
            #[unsafe(method(forwardingTargetForSelector:))]
            fn forwarding_target(&self, _: Sel) -> *const AnyObject {
                Retained::as_ptr(&self.ivars().real).cast()
            }
        }
    );
    impl Listening {
        fn heard(&self, buffer: Option<Retained<Buffer>>) -> Option<Retained<Buffer>> {
            let buffer = buffer?;
            // SAFETY: the block lives as long as the buffer, which keeps a copy.
            unsafe { buffer.addCompletedHandler(RcBlock::as_ptr(&self.ivars().listener)) };
            Some(buffer)
        }
    }
    /// The same device again with a queue that listens. wgpu checks what a
    /// program asks of a device only where it opens it itself, so that comes first.
    pub(super) fn listen(adapter: &w::Adapter, descriptor: &w::DeviceDescriptor<'_>, checked: &w::Device, lost: Arc<AtomicU32>) -> Option<(w::Device, w::Queue)> {
        let mut granted = descriptor.clone();
        (granted.required_features, granted.required_limits) = (checked.features(), checked.limits());
        let listener = RcBlock::new(move |buffer: NonNull<Buffer>| {
            // SAFETY: Metal hands over a live buffer.
            if unsafe { buffer.as_ref() }.status() == MTLCommandBufferStatus::Error {
                note(&lost, 1);
            }
        });
        // SAFETY: wgpu granted these features and limits a moment ago. The queue
        // answers all that Metal's does, and nobody destroys either by hand.
        unsafe {
            let mut open = adapter.as_hal::<Metal>()?.open(granted.required_features, &granted.required_limits, &granted.memory_hints).ok()?;
            let real = Retained::retain(std::ptr::from_ref(open.queue.as_raw()).cast_mut())?;
            let new = Listening::alloc().set_ivars(Between { real, listener });
            let listening: Retained<Listening> = msg_send![super(new), init];
            open.queue = w::hal::metal::Queue::queue_from_raw(Retained::cast_unchecked(listening), open.queue.get_timestamp_period());
            adapter.create_device_from_hal(open, &granted).ok()
        }
    }
}
