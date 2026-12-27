//! The particles that a picture draws, without the empty places between them.

use render::gpu::{self, buf};
use wgpu::{self as w, Buffer, BufferUsages as Usage, Device};

/// Places that one workgroup looks through. Mirrors `STRETCH` in particle_gather.wgsl.
const STRETCH: u32 = 1024;
/// Bytes of one particle.
const SPRITE: usize = 48;

pub(crate) struct GatherPipelines {
    tally: w::ComputePipeline,
    place: w::ComputePipeline,
    gather: w::ComputePipeline,
}

impl GatherPipelines {
    pub fn new(d: &Device, module: &w::ShaderModule) -> Self {
        let pass = |name| gpu::cs(d, module, name);
        Self { tally: pass("tally"), place: pass("place"), gather: pass("gather") }
    }
}

/// The buffers that a draw reads: those that play a sheet from the farthest to the nearest, then
/// all others in the order of their places.
pub(crate) struct Drawn {
    pub sprites: Buffer,
    /// Of an indirect draw of them all.
    pub arguments: Buffer,
    pub quad: Buffer,
    pub(crate) stretches: Buffer,
}

impl Drawn {
    /// Room for what `slots` places can hold.
    pub fn new(d: &Device, slots: usize) -> Self {
        let storage = |name, usage, bytes| gpu::empty(d, name, Usage::STORAGE | usage, bytes);
        Self {
            sprites: storage("drawn particles", Usage::COPY_SRC, slots.max(1) * SPRITE),
            // The two triangles use identical vertices at corners 2/3 and 1/4 of
            // billboard(). Keep both their winding and the first corner of each
            // triangle (the ribbons light the two ends separately).
            quad: gpu::upload(d, "particle corners", Usage::INDEX, &[0u16, 1, 2, 2, 1, 5]),
            arguments: storage("particle draw", Usage::INDIRECT | Usage::COPY_DST | Usage::COPY_SRC, 20),
            stretches: storage("particle stretches", Usage::empty(), slots.div_ceil(STRETCH as usize).max(1) * 8),
        }
    }
    pub fn bytes(&self) -> u64 {
        [&self.sprites, &self.arguments, &self.stretches, &self.quad].iter().map(|b| b.size()).sum()
    }
    /// Compact the first `count` places. Sheet slots go to `ranks` for sorting,
    /// other sprites go directly behind them in the draw.
    pub fn record(
        &self,
        d: &Device,
        pass: &mut w::ComputePass<'_>,
        passes: &GatherPipelines,
        [table, ranks, sprites]: [&Buffer; 3],
        count: u32,
    ) {
        let (table, ranks, sprites) = (buf(9, table), buf(11, ranks), buf(2, sprites));
        let (drawn, stretches) = (buf(13, &self.sprites), buf(14, &self.stretches));
        let groups = count.div_ceil(STRETCH);
        let mut run = |pipeline: &w::ComputePipeline, inputs: &[w::BindGroupEntry<'_>], groups| {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &gpu::group(d, pipeline, inputs), &[]);
            pass.dispatch_workgroups(groups, 1, 1);
        };
        run(&passes.tally, &[table.clone(), sprites.clone(), stretches.clone()], groups);
        run(&passes.place, &[table.clone(), stretches.clone(), buf(15, &self.arguments)], 1);
        run(&passes.gather, &[table, sprites, ranks, drawn, stretches], groups);
    }
}
