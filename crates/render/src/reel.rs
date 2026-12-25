//! The command lists of one picture. The graphics library only notes what is
//! recorded, and turns the notes into commands of the graphics card when a
//! list ends, which in a full scene takes longer than to record them. So a
//! picture is recorded in several lists, and each is encoded on a spare thread
//! while the next is being recorded. They are submitted together, in order.

use wgpu as w;

#[derive(Default)]
pub(crate) struct Reel {
    #[cfg(not(target_arch = "wasm32"))]
    ended: Vec<world::parallel::Errand<w::CommandBuffer>>,
    /// Where the list of `turn_ahead` goes.
    #[cfg(not(target_arch = "wasm32"))]
    ahead: Option<usize>,
}

impl Reel {
    /// The first list of a picture. Whatever a picture that failed left is gone.
    pub fn begin(&mut self, d: &w::Device) -> w::CommandEncoder {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.ended.clear();
            self.ahead = None;
        }
        d.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("valley frame") })
    }

    /// End the list in `e` and go on with a new one. No pass may be open. The
    /// browser encodes at once, so there it stays one list.
    ///
    /// An image that a pass discards has to be filled again in the same list.
    /// wgpu asks whether an image has contents while a list is recorded, but only
    /// takes note of what was discarded when the list is submitted. It would not
    /// notice the pass of a later list that fills the image, and would clear it
    /// before its next use. Where a list has to end in between, the pass stores
    /// the image instead.
    pub fn turn(&mut self, d: &w::Device, e: &mut w::CommandEncoder) {
        #[cfg(target_arch = "wasm32")]
        let _ = (d, e);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let next = d.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("picture, continued") });
            let full = std::mem::replace(e, next);
            self.ended.push(world::parallel::errand(move || {
                full.finish()
            }));
        }
    }

    /// The same, and keep the place behind this list free for that of `turn_ahead`.
    pub fn turn_and_wait(&mut self, d: &w::Device, e: &mut w::CommandEncoder) {
        self.turn(d, e);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.ahead = Some(self.ended.len());
        }
    }

    /// End the list in `e` and hand it over in the place kept free, in front of
    /// lists that were recorded before it. Nothing in those may touch what it does.
    pub fn turn_ahead(&mut self, d: &w::Device, e: &mut w::CommandEncoder) {
        self.turn(d, e);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(at) = self.ahead.take() {
            self.ended[at..].rotate_right(1);
        }
    }

    /// The lists that have ended so far, in order. The rest of the picture goes on.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn so_far(&mut self) -> Vec<w::CommandBuffer> {
        self.ended.drain(..).map(|list| list.wait()).collect()
    }

    /// All lists of the picture in order, with `last`.
    pub fn end(&mut self, last: w::CommandEncoder) -> Vec<w::CommandBuffer> {
        let last = last.finish();
        #[cfg(target_arch = "wasm32")]
        return vec![last];
        #[cfg(not(target_arch = "wasm32"))]
        self.ended.drain(..).map(|list| list.wait()).chain([last]).collect()
    }
}
