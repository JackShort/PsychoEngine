//! The glow around what is very bright: five levels from half the size of the
//! picture down to a thirty-second of it.
//!
//! A picture in motion takes it from the finished picture before it, moved to
//! where everything is now. So a glow follows its light one frame later, and the
//! card can work on it at a time when it would wait for reflections. After the
//! upscaler comes nothing but the display then. The first triangles of the next
//! picture need that: Metal lets them run ahead of no more than about four passes
//! that have yet to draw their pixels. After a cut, or without a history, the
//! glow comes from the picture itself.
//!
//! These are passes over the screen, although one compute pass would do. Metal
//! deals compute passes out to three queues in turn, and in a queue one that
//! waits holds up all behind it.
use crate::gpu::{HDR, Image, buf, group, quad, sample, screen, tex};
use wgpu::{self as w, BindGroup, Device, RenderPipeline, ShaderModule};

pub(crate) struct Programs {
    pub prefilter: RenderPipeline,
    before: RenderPipeline,
    eighth: RenderPipeline,
    small: RenderPipeline,
    join: RenderPipeline,
}

impl Programs {
    pub fn new(d: &Device, post: &ShaderModule) -> Self {
        let [prefilter, before, eighth, small, join] = ["bloom_prefilter", "bloom_before", "bloom_eighth", "bloom_small", "bloom_join"].map(|name| screen(d, post, name, HDR));
        Self { prefilter, before, eighth, small, join }
    }
}

pub(crate) struct Pyramid {
    /// The largest level. Its size in bytes stands for all of them.
    pub half: Image,
    /// All smaller levels together, at a quarter of the size of the picture.
    pub quarter: Image,
    eighth: Image,
    /// The two smallest side by side, see `bloom_sizes` in screen.wgsl.
    small: Image,
    from_half: BindGroup,
    from_eighth: BindGroup,
    join: BindGroup,
    /// Stands for the particles over the picture before when it had none. Its size of
    /// one texel tells `bloom_before` so.
    none: Image,
    /// This picture has its glow already.
    ready: std::cell::Cell<bool>,
}

impl Pyramid {
    pub fn new(d: &Device, p: &Programs, sampler: &w::Sampler, size: [u32; 2]) -> Self {
        let halve = |size: [u32; 2]| size.map(|n| n.div_ceil(2).max(1));
        let first = halve(size);
        let second = halve(first);
        let third = halve(second);
        let [a, b] = [halve(third), halve(halve(third))];
        let make = |name, [width, height]: [u32; 2]| Image::new(d, name, width, height, HDR);
        let mut half = make("bloom", first);
        let quarter = make("bloom joined", second);
        let eighth = make("bloom, an eighth", third);
        let small = make("bloom small levels", [a[0] + b[0], a[1]]);
        half.bytes += quarter.bytes + eighth.bytes + small.bytes;
        let from_half = group(d, &p.eighth, &[sample(4, sampler), tex(6, &half.view)]);
        let from_eighth = group(d, &p.small, &[sample(4, sampler), tex(6, &eighth.view)]);
        let join = group(d, &p.join, &[sample(4, sampler), tex(6, &half.view), tex(10, &eighth.view), tex(12, &small.view)]);
        let none = make("no particles over the picture", [1, 1]);
        Self { half, quarter, eighth, small, from_half, from_eighth, join, none, ready: Default::default() }
    }

    /// Binds the picture before this one for `ahead`: the picture, how things have moved
    /// since, and the particles that lay over it.
    pub fn bind_before(&self, d: &Device, p: &Programs, uniform: &w::Buffer, sampler: &w::Sampler, [picture, motion]: [&Image; 2], particles: Option<&Image>) -> BindGroup {
        let entries = [buf(0, uniform), tex(1, &picture.view), tex(2, &motion.view), sample(4, sampler), tex(54, &particles.unwrap_or(&self.none).view)];
        group(d, &p.before, &entries)
    }

    /// Take the glow from the picture before this one, which `source` binds.
    pub fn ahead(&self, e: &mut w::CommandEncoder, p: &Programs, source: &BindGroup, times: Option<w::RenderPassTimestampWrites<'_>>) {
        self.make(e, p, ("bloom of the last picture", &p.before, source), times);
        self.ready.set(true);
    }
    /// A new picture begins.
    pub fn forget(&self) {
        self.ready.set(false);
    }
    pub fn is_ready(&self) -> bool {
        self.ready.get()
    }

    /// `source` binds the picture to `prefilter`. Whether anything was left to draw.
    pub fn record(&self, e: &mut w::CommandEncoder, p: &Programs, source: &BindGroup, times: Option<w::RenderPassTimestampWrites<'_>>) -> bool {
        if self.ready.replace(false) {
            return false;
        }
        self.make(e, p, ("bloom", &p.prefilter, source), times);
        true
    }

    fn make(&self, e: &mut w::CommandEncoder, p: &Programs, (name, first, source): (&str, &RenderPipeline, &BindGroup), times: Option<w::RenderPassTimestampWrites<'_>>) {
        let [start, end] = match times {
            Some(all) => [
                Some(w::RenderPassTimestampWrites { end_of_pass_write_index: None, ..all.clone() }),
                Some(w::RenderPassTimestampWrites { beginning_of_pass_write_index: None, ..all }),
            ],
            None => [None, None],
        };
        quad(e, name, first, source, &self.half.view, start);
        quad(e, "bloom, an eighth", &p.eighth, &self.from_half, &self.eighth.view, None);
        quad(e, "bloom, small levels", &p.small, &self.from_eighth, &self.small.view, None);
        quad(e, "bloom, joined", &p.join, &self.join, &self.quarter.view, end);
    }
}
