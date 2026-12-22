//! The hierarchy pages' pool follows its budget while the game plays. Pages
//! that no view needs leave first, the others slide to the front a few per
//! frame, and then smaller or larger buffers take a copy of them on the
//! graphics card. The old buffers go once the last frame that reads them is
//! done. Nothing loads again, so the picture keeps every page it needs.
use super::*;
use crate::residency::Fit;

impl Visuals {
    /// Take a new budget for the hierarchy pages.
    pub fn retarget_pool(&mut self, budget: usize) {
        let Some(r) = &mut self.residency else { return };
        if budget > r.budget && let Some(c) = &mut self.cuts {
            c.forgive();
        }
        r.retarget(budget);
    }
    /// One frame's step toward the budget. True when the model buffers were
    /// replaced and their bindings must be made again.
    pub fn fit_pool(&mut self, q: &Queue) -> bool {
        let (Some(r), Some(cuts)) = (&mut self.residency, &mut self.cuts) else { return false };
        // The first slide needs a shader, which can take longer to compile
        // than a frame. The pages wait for it where they are.
        if r.shrinking() && self.relocation.is_none() {
            let Some(work) = self.warming.take_if(|w| w.is_finished()) else {
                let (device, largest) = (self.device.clone(), self.largest_page);
                self.warming.get_or_insert_with(|| std::thread::spawn(move || Relocation::new(&device, largest)));
                return false;
            };
            self.relocation = work.join().ok();
        }
        let stride = std::mem::size_of::<ModelVertex>();
        let limits = self.device.limits();
        let storage = limits.max_storage_buffer_binding_size as usize;
        // The software rasterizer reads the vertices as storage.
        let vertex_room = if self.vis_supported { storage } else { limits.max_buffer_size as usize } / stride;
        let index_room = storage.min(limits.max_buffer_size as usize) / 4;
        let most = [vertex_room - self.fixed_vertices, index_room - self.fixed_indices].map(|n| n.min(u32::MAX as usize) as u32);
        let held = (self.vertices.size() + self.indices.size()) as usize;
        let mut store = Store {
            device: &self.device,
            vertices: &mut self.vertices,
            indices: &mut self.indices,
            fixed: (self.fixed_vertices, self.fixed_indices),
            relocation: &mut self.relocation,
            making: &mut self.making,
            largest: self.largest_page,
        };
        match store.step(q, r, most) {
            Step::Still => false,
            Step::Moved(moves) => {
                Relocation::publish(q, cuts, self.fixed_indices, &moves);
                false
            }
            Step::Replaced => {
                self.bytes = self.bytes + (self.vertices.size() + self.indices.size()) as usize - held;
                cuts.unbind();
                true
            }
        }
    }
}

enum Step {
    Still,
    /// These pages have new addresses.
    Moved(Vec<crate::residency::Move>),
    /// The buffers are new. Every page kept its place.
    Replaced,
}

/// Vertex and index buffers of a size, in the making off the main thread. The
/// card can take longer than a frame to find room. None when it has none.
pub(super) struct Making {
    size: [u32; 2],
    work: std::thread::JoinHandle<Option<[Buffer; 2]>>,
}

/// The two model buffers and what a step needs to move pages in them.
struct Store<'a> {
    device: &'a Device,
    vertices: &'a mut Buffer,
    indices: &'a mut Buffer,
    /// Vertices and indices in front of the pool, which never move.
    fixed: (usize, usize),
    relocation: &'a mut Option<Relocation>,
    making: &'a mut Option<Making>,
    largest: (u32, u32),
}
impl Store<'_> {
    fn make(&self, size: [u32; 2]) -> Making {
        let device = self.device.clone();
        let stride = std::mem::size_of::<ModelVertex>();
        let (vertices, indices) = (self.fixed.0 + size[0] as usize, self.fixed.1 + size[1] as usize);
        let usage = [self.vertices.usage(), self.indices.usage()];
        let work = std::thread::spawn(move || {
            let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let made = [
                empty(&device, "model vertices", usage[0], (vertices * stride).max(stride)),
                empty(&device, "model indices", usage[1], (indices * 4).max(4)),
            ];
            (!refused(scope)).then_some(made)
        });
        Making { size, work }
    }
    fn step(&mut self, q: &Queue, r: &mut crate::residency::Residency, most: [u32; 2]) -> Step {
        let stride = std::mem::size_of::<ModelVertex>();
        match r.fit(most) {
            Fit::Settled | Fit::Crowded => Step::Still,
            Fit::Slide(moves) => {
                self.relocation.get_or_insert_with(|| Relocation::new(self.device, self.largest))
                    .apply(self.device, q, self.vertices, self.indices, self.fixed, &moves);
                Step::Moved(moves)
            }
            Fit::Swap(size) => {
                // The budget can change again before the buffers are there.
                let Some(made) = self.making.take_if(|m| m.size != size || m.work.is_finished()).filter(|m| m.size == size) else {
                    if self.making.is_none() {
                        *self.making = Some(self.make(size));
                    }
                    return Step::Still;
                };
                let Ok(Some([vertices, indices])) = made.work.join() else {
                    r.stay();
                    return Step::Still;
                };
                let end = r.ends();
                let mut e = self.device.create_command_encoder(&Default::default());
                for (old, new, elements, unit) in [
                    (&*self.vertices, &vertices, self.fixed.0 + end[0] as usize, stride),
                    (&*self.indices, &indices, self.fixed.1 + end[1] as usize, 4),
                ] {
                    if elements > 0 {
                        e.copy_buffer_to_buffer(old, 0, new, 0, (elements * unit) as u64);
                    }
                }
                q.submit([e.finish()]);
                (*self.vertices, *self.indices) = (vertices, indices);
                r.swapped(size);
                Step::Replaced
            }
        }
    }
}

/// Whether the card had no room for what was created inside the scope. The
/// native device answers at once.
fn refused(scope: wgpu::ErrorScopeGuard) -> bool {
    let mut answer = std::pin::pin!(scope.pop());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    !matches!(answer.as_mut().poll(&mut context), std::task::Poll::Ready(None))
}

#[cfg(test)]
#[path = "visual_pool_tests.rs"]
mod tests;
