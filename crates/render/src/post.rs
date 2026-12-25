//! The queue of the renderer, with a place of its own for what goes to the
//! graphics card in every picture. `Queue::write_buffer` makes a buffer for
//! each call and throws it away, which in a full scene takes longer than to
//! copy the contents. `Post::write` puts them into buffers that are used again.
//!
//! What is written arrives before the next `submit` on this type. A bare
//! `Queue` does not know of it, so whoever submits through one must not read
//! what was written here. `Queue::write_buffer` to the same place would arrive
//! first, whatever the order of the calls: a range belongs to one of the two.

use std::ops::Deref;
use wgpu as w;

/// Takes what goes to the graphics card in every picture: a `Post`, or a bare
/// queue, which writes it like anything else.
pub trait Mail: w::WasmNotSendSync {
    fn queue(&self) -> &w::Queue;
    fn write(&self, to: &w::Buffer, at: u64, bytes: &[u8]) {
        self.queue().write_buffer(to, at, bytes);
    }
}

impl Mail for w::Queue {
    fn queue(&self) -> &w::Queue {
        self
    }
}

impl Deref for dyn Mail + '_ {
    type Target = w::Queue;
    fn deref(&self) -> &w::Queue {
        self.queue()
    }
}

pub(crate) struct Post {
    queue: w::Queue,
    #[cfg(not(target_arch = "wasm32"))]
    belt: std::sync::Mutex<Belt>,
}

#[cfg(not(target_arch = "wasm32"))]
struct Belt {
    device: w::Device,
    chunks: w::util::StagingBelt,
    copies: Option<w::CommandEncoder>,
}

impl Deref for Post {
    type Target = w::Queue;
    fn deref(&self) -> &w::Queue {
        &self.queue
    }
}

impl Post {
    /// Most of what one picture writes fits into a few of these.
    #[cfg(not(target_arch = "wasm32"))]
    const CHUNK: u64 = 4 << 20;

    pub fn new(_device: &w::Device, queue: w::Queue) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            belt: std::sync::Mutex::new(Belt {
                device: _device.clone(),
                chunks: w::util::StagingBelt::new(_device.clone(), Self::CHUNK),
                copies: None,
            }),
            queue,
        }
    }

    /// Submit after all that was written before.
    pub fn submit(&self, lists: impl IntoIterator<Item = w::CommandBuffer>) -> Option<w::SubmissionIndex> {
        #[cfg(target_arch = "wasm32")]
        return self.queue.submit(lists);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let first = {
                let belt = &mut *self.belt.lock().unwrap();
                belt.copies.take().map(|copies| {
                    belt.chunks.finish_and_recall_on_submit(&copies);
                    copies.finish()
                })
            };
            self.queue.submit(first.into_iter().chain(lists))
        }
    }
}

impl Mail for Post {
    fn queue(&self) -> &w::Queue {
        &self.queue
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn write(&self, to: &w::Buffer, at: u64, bytes: &[u8]) {
        let Some(size) = std::num::NonZeroU64::new(bytes.len() as u64) else { return };
        let belt = &mut *self.belt.lock().unwrap();
        let copies = belt.copies.get_or_insert_with(|| {
            belt.device.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("picture, contents") })
        });
        belt.chunks.write_buffer(copies, to, at, size).copy_from_slice(bytes);
    }
}
