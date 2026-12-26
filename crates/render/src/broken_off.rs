//! Work of the graphics card that the system broke off.
//!
//! macOS stops work that keeps the card from drawing windows, and Metal says so
//! only to whoever asks the command buffer. wgpu does not ask, so what the work
//! should have written is missing without a word. Here every command buffer gets
//! a listener as it is made, wgpu's own included: a queue of our own stands
//! between wgpu and Metal's.
//!
//! Only a program that called `listen` gets that queue. It keeps results, so it
//! asks `total` or `count` before and after, and does the work again if they grew.
//! A game that somebody plays goes on with the next frame anyway, so it opens
//! wgpu's own device and nothing tells it.
//!
//! Listening opens the device a second time, which took 25 ms more on a busy
//! M2 Max, the median of 20 times. A loss then costs the work that is done again,
//! and `rest` before it.
use std::{
    sync::{
        Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
#[cfg(target_vendor = "apple")]
use std::sync::Arc;
use wgpu as w;
pub use world::broken_off::listen;

/// For hunting a fault in a game's window: set, a game listens too and writes
/// what it lost to its log.
const HEAR: &str = "PSYCHOENGINE_HEAR_LOSSES";
/// What a program says when it gives up.
pub const WHY: &str = "the system broke off work of the graphics card, because other programs needed the card";
/// How often the log hears of it at most.
const QUIET: Duration = Duration::from_secs(60);

static TOTAL: AtomicU32 = AtomicU32::new(0);
/// A device was opened that tells nothing.
static DEAF: AtomicBool = AtomicBool::new(false);
static DEVICES: Mutex<Vec<(u64, Weak<AtomicU32>)>> = Mutex::new(Vec::new());
fn key(d: &w::Device) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    d.hash(&mut h);
    h.finish()
}
/// Command buffers of all devices of this program that never came to their end.
/// Work counts once a `poll` or a mapped buffer has waited for it.
pub fn total() -> u32 {
    listening();
    TOTAL.load(Relaxed)
}
/// The same for one device.
pub fn count(d: &w::Device) -> u32 {
    listening();
    let k = key(d);
    DEVICES.lock().unwrap().iter().find(|(other, _)| *other == k).and_then(|(_, lost)| lost.upgrade()).map_or(0, |lost| lost.load(Relaxed))
}
/// Without this, a program that forgot to listen would take half a result for a whole one.
fn listening() {
    assert!(world::broken_off::listens() && !DEAF.load(Relaxed), "call `render::broken_off::listen` before the program opens the graphics card");
}
/// Wait before the work runs again for the `n`th time, from 0. For a moment
/// after a few losses macOS takes no work of the program at all.
pub fn rest(n: u32) {
    std::thread::sleep(Duration::from_millis(250 << n.min(4)));
}
/// Take note of a loss on a device that `thread` opened.
fn note(lost: &AtomicU32, thread: &str, reason: &str) {
    lost.fetch_add(1, Relaxed);
    let all = TOTAL.fetch_add(1, Relaxed) + 1;
    world::broken_off::tell(thread);
    static SAID: Mutex<Option<Instant>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.is_none_or(|t| t.elapsed() > QUIET) {
        *said = Some(Instant::now());
        crate::journal::say(&format!("Work of the graphics card did not come to its end, {all} times so far: {reason}"));
    }
}

/// `Adapter::request_device`. In a program that listens, `count` knows about the device.
pub async fn request_device(adapter: &w::Adapter, descriptor: &w::DeviceDescriptor<'_>) -> Result<(w::Device, w::Queue), w::RequestDeviceError> {
    let listens = world::broken_off::listens();
    DEAF.fetch_or(!listens, Relaxed);
    open(adapter, descriptor, listens || std::env::var_os(HEAR).is_some()).await
}
async fn open(adapter: &w::Adapter, descriptor: &w::DeviceDescriptor<'_>, listens: bool) -> Result<(w::Device, w::Queue), w::RequestDeviceError> {
    let opened = adapter.request_device(descriptor).await?;
    if !listens {
        return Ok(opened);
    }
    #[cfg(target_vendor = "apple")]
    if adapter.get_info().backend == w::Backend::Metal {
        let lost = Arc::new(AtomicU32::new(0));
        if let Some((device, queue)) = metal::listen(adapter, descriptor, &opened.0, lost.clone()) {
            let mut devices = DEVICES.lock().unwrap();
            devices.retain(|(_, lost)| lost.strong_count() > 0);
            devices.push((key(&device), Arc::downgrade(&lost)));
            return Ok((device, queue));
        }
        crate::journal::say("Nothing will tell when the system breaks off work of the graphics card: Metal's queue took no listener");
    }
    Ok(opened)
}

#[cfg(target_vendor = "apple")]
mod metal {
    use super::*;
    use block2::RcBlock;
    use objc2::{AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::{AnyObject, NSObject, ProtocolObject, Sel}};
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
        let thread = std::thread::current().name().unwrap_or_default().to_owned();
        let listener = RcBlock::new(move |buffer: NonNull<Buffer>| {
            // SAFETY: Metal hands over a live buffer.
            let buffer = unsafe { buffer.as_ref() };
            if buffer.status() == MTLCommandBufferStatus::Error {
                let reason = buffer.error().map_or("no reason given".into(), |e| e.localizedDescription().to_string());
                note(&lost, &thread, &reason);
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
#[cfg(test)]
#[path = "broken_off_tests.rs"]
mod tests;
