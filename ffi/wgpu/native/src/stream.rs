//! Runs the command stream of packages/pe-gpu-abi.
//!
//! A command is one word with its number and its length in words, and then its
//! operands. The commands 1 to 36 are those that web/player.mjs knows too. The
//! ones from 40 on say all that WebGPU can, for a renderer that needs it.
use crate::{
    codes,
    context::{Context, Slot},
};
use std::{num::NonZeroU64, sync::RwLockReadGuard};
use wgpu as w;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Report {
    pub packets_decoded: u32,
    pub resources_created: u32,
    pub resources_destroyed: u32,
    pub shader_modules_ok: u32,
    pub render_pipelines_ok: u32,
    pub compute_pipelines_ok: u32,
    pub buffer_writes: u32,
    pub texture_writes: u32,
    pub compute_passes: u32,
    pub compute_dispatches: u32,
    pub render_passes: u32,
    pub draw_calls: u32,
    pub readbacks_completed: u32,
    pub submits: u32,
    pub validation_errors: u32,
    pub surfaces_presented: u32,
}

/// Why a stream stops. What wgpu refuses is only counted.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// A command that does not exist, or is too short for what it says.
    Broken,
    /// Only `execute` makes, writes and shows things.
    NotWhileRecording,
}
type Step<T = ()> = Result<T, Stop>;

/// The operands of one command, in order.
struct Words<'a> {
    words: &'a [u32],
    at: usize,
    payload: &'a [u8],
}
impl<'a> Words<'a> {
    fn u(&mut self) -> Step<u32> {
        let v = *self.words.get(self.at).ok_or(Stop::Broken)?;
        self.at += 1;
        Ok(v)
    }
    fn f(&mut self) -> Step<f32> {
        self.u().map(f32::from_bits)
    }
    fn bytes(&mut self) -> Step<&'a [u8]> {
        let (from, len) = (self.u()? as usize, self.u()? as usize);
        from.checked_add(len).and_then(|to| self.payload.get(from..to)).ok_or(Stop::Broken)
    }
    fn text(&mut self) -> Step<&'a str> {
        std::str::from_utf8(self.bytes()?).map_err(|_| Stop::Broken)
    }
    /// A number that is counted first, with room for `each` words of every one.
    fn count(&mut self, each: usize) -> Step<usize> {
        let n = self.u()? as usize;
        if n.checked_mul(each).is_none_or(|need| need > self.words.len() - self.at) { Err(Stop::Broken) } else { Ok(n) }
    }
}
/// 0 for the rest of it.
fn some(n: u32) -> Option<u32> {
    (n != 0).then_some(n)
}
/// All ones for none.
fn index(n: u32) -> Option<u32> {
    (n != u32::MAX).then_some(n)
}
fn label(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}
/// The names and values of `override` constants: pairs of a text and a double.
fn constants<'a>(r: &mut Words<'a>) -> Step<Vec<(&'a str, f64)>> {
    let n = r.count(4)?;
    (0..n)
        .map(|_| {
            let name = r.text()?;
            let (low, high) = (r.u()?, r.u()?);
            Ok((name, f64::from_bits(u64::from(high) << 32 | u64::from(low))))
        })
        .collect()
}

macro_rules! find {
    ($name:ident, $slot:ident, $kind:ty) => {
        fn $name(slots: &[Slot], id: u32) -> Option<&$kind> {
            match slots.get(id as usize) {
                Some(Slot::$slot(found)) => Some(found),
                _ => None,
            }
        }
    };
}
find!(buffer, Buffer, w::Buffer);
find!(texture, Texture, w::Texture);
find!(view, View, w::TextureView);
find!(sampler, Sampler, w::Sampler);
find!(module, Module, w::ShaderModule);
find!(group_layout, GroupLayout, w::BindGroupLayout);
find!(pipeline_layout, PipelineLayout, w::PipelineLayout);
find!(group, Group, w::BindGroup);
find!(render_pipeline, Render, w::RenderPipeline);
find!(compute_pipeline, Compute, w::ComputePipeline);
find!(queries, Queries, w::QuerySet);

/// Beside the usage of an image: views may also take it in the other of the two formats that
/// differ only in sRGB. `TEX_OTHER_GAMMA` in `packages/pe-gpu-abi/src/wide.blood`.
const OTHER_GAMMA: u32 = 1 << 31;
/// How a compute program is made: memory that a workgroup shares keeps what was in it.
/// `GpuDevice.create_uncleared_compute` in `packages/pe-gpu-abi/src/device.blood`.
const UNCLEARED: u32 = 2;
const RENDER: u32 = 0;

/// The command list that grows while a stream is read.
#[derive(Default)]
struct Recorder {
    // Passes end before the encoder that they belong to.
    render: Option<w::RenderPass<'static>>,
    compute: Option<w::ComputePass<'static>>,
    encoder: Option<w::CommandEncoder>,
    capture: Option<crate::timing::FrameCapture>,
    capture_tried: bool,
}
impl Recorder {
    fn encoder(&mut self, c: &Context) -> &mut w::CommandEncoder {
        (self.render, self.compute) = (None, None);
        self.encoder.get_or_insert_with(|| c.device.create_command_encoder(&Default::default()))
    }
    fn auto_time<'a>(&mut self, c: &'a Context, recording: bool, name: &str) -> Option<(&'a w::QuerySet, Option<u32>, Option<u32>)> {
        if recording || name.is_empty() {
            return None;
        }
        let timing = c.timing.as_ref()?;
        if !self.capture_tried {
            self.capture_tried = true;
            self.capture = timing.try_begin();
            if let Some(cap) = self.capture.take() {
                let mut cap = cap;
                timing.begin_marks(&mut cap, self.encoder(c));
                self.capture = Some(cap);
            }
        }
        let cap = self.capture.as_mut()?;
        let (a, b) = timing.record_pass(cap, name)?;
        Some((&timing.queries, a, b))
    }
    fn finish(&mut self, c: &Context) -> (Option<w::CommandBuffer>, Option<crate::timing::FrameCapture>) {
        (self.render, self.compute) = (None, None);
        self.capture_tried = false;
        let cap = self.capture.take();
        match self.encoder.take() {
            Some(mut encoder) => {
                let resolved = match (&c.timing, cap) {
                    (Some(timing), Some(cap)) => timing.resolve(cap, &mut encoder),
                    _ => None,
                };
                (Some(encoder.finish()), resolved)
            }
            None => {
                if let (Some(timing), Some(cap)) = (&c.timing, cap) {
                    timing.cancel(cap);
                }
                (None, None)
            }
        }
    }
    fn cancel_capture(&mut self, c: &Context) {
        self.capture_tried = false;
        if let (Some(timing), Some(cap)) = (&c.timing, self.capture.take()) {
            timing.cancel(cap);
        }
    }
}

struct Run<'a> {
    c: &'a Context,
    report: &'a mut Report,
    list: Recorder,
    /// Read back once the commands before them are on their way.
    waiting: Vec<(u32, u32, u64, u64, bool)>,
    /// Only commands of a list are allowed.
    recording: bool,
    last_submission: u64,
    /// A late acquisition can leave a complete scene but no destination.
    /// Window passes are then skipped. Resource commands still take effect.
    missed_display: bool,
    skip_surface_pass: bool,
}

/// Read a stream on the thread that owns the card.
pub fn execute(c: &Context, commands: &[u32], payload: &[u8], report: &mut Report) -> Step<u64> {
    c.errors.lock().unwrap().start();
    let mut run = Run { c, report, list: Recorder::default(), waiting: vec![], recording: false, last_submission: 0, missed_display: false, skip_surface_pass: false };
    let res = run.all(commands, payload);
    run.list.cancel_capture(c);
    res?;
    Ok(run.last_submission)
}

/// Make one command list. Several threads can do this at the same time.
pub fn record(c: &Context, commands: &[u32], payload: &[u8], report: &mut Report) -> Step<Option<w::CommandBuffer>> {
    let mut run = Run { c, report, list: Recorder::default(), waiting: vec![], recording: true, last_submission: 0, missed_display: false, skip_surface_pass: false };
    let res = run.all(commands, payload);
    if res.is_err() {
        run.list.cancel_capture(c);
        return Err(res.unwrap_err());
    }
    let list = c.checked(|| run.list.finish(c).0);
    run.report.validation_errors += u32::from(list.is_none());
    Ok(list.flatten())
}

impl Run<'_> {
    fn all(&mut self, commands: &[u32], payload: &[u8]) -> Step {
        let c = self.c;
        let mut slots: Option<RwLockReadGuard<Vec<Slot>>> = None;
        let mut at = 0;
        while at < commands.len() {
            let (op, words) = (commands[at] & 0xffff, (commands[at] >> 16) as usize);
            let operands = if words == 0 { None } else { commands.get(at + 1..at + words) };
            let mut r = Words { words: operands.ok_or(Stop::Broken)?, at: 0, payload };
            self.report.packets_decoded += 1;
            // Commands of a list read the table many times and never change it.
            if matches!(op, 17..=34 | 44..=59) {
                let slots = slots.get_or_insert_with(|| c.slots.read().unwrap());
                self.command(op, &mut r, slots)?;
            } else {
                drop(slots.take());
                if self.recording {
                    return Err(Stop::NotWhileRecording);
                }
                self.make(op, &mut r)?;
            }
            at += words;
        }
        Ok(())
    }

    /// Count `made` as a new resource, or as an error where there is none.
    fn keep(&mut self, id: u32, made: Option<Slot>) {
        match made {
            Some(slot) => {
                self.report.resources_created += 1;
                match slot {
                    Slot::Module(_) => self.report.shader_modules_ok += 1,
                    Slot::Render(_) => self.report.render_pipelines_ok += 1,
                    Slot::Compute(_) => self.report.compute_pipelines_ok += 1,
                    _ => {}
                }
                self.c.store(id, slot);
            }
            None => self.report.validation_errors += 1,
        }
    }
    fn refuse(&mut self) {
        self.report.validation_errors += 1;
    }

    /// Count an upload, or its refusal. wgpu says nothing about an `id` that is none.
    fn upload(&mut self, id: u32, known: bool, done: Option<()>, count: impl FnOnce(&mut Report) -> &mut u32) {
        if done.is_some() {
            *count(self.report) += 1;
            return;
        }
        if !known {
            self.c.errors.lock().unwrap().add(format!("an upload goes to number {id}, which is nothing that can take it"));
        }
        self.refuse();
    }

    /// Everything that is not part of a command list.
    fn make(&mut self, op: u32, r: &mut Words) -> Step {
        let c = self.c;
        let d = &c.device;
        let slots = || c.slots.read().unwrap();
        let window = c.window.lock().unwrap().format;
        match op {
            1 => {
                let (id, size, usage, name) = (r.u()?, r.u()?, r.u()?, r.text()?);
                let size = u64::from(size).next_multiple_of(4).max(4);
                let usage = codes::buffer_usages(usage);
                let made = c.checked(|| d.create_buffer(&w::BufferDescriptor { label: label(name), size, usage, mapped_at_creation: false }));
                self.keep(id, made.map(Slot::Buffer));
            }
            2 => {
                let [id, width, height, layers, mips, samples, format, usage] = many(r)?;
                self.image(id, [width, height, layers], mips, samples, format, usage, 1, "")?;
            }
            // 40: the same with its dimension and a name.
            40 => {
                let [id, width, height, layers, mips, samples, format, usage, dimension] = many(r)?;
                let name = r.text()?;
                self.image(id, [width, height, layers], mips, samples, format, usage, dimension, name)?;
            }
            3 => {
                let [id, of, format, mip, mips, dimension] = many(r)?;
                let format = codes::format(format, window).ok_or(Stop::Broken)?;
                let table = slots();
                let made = texture(&table, of).and_then(|t| {
                    c.checked(|| {
                        t.create_view(&w::TextureViewDescriptor {
                            format: Some(format),
                            base_mip_level: mip,
                            mip_level_count: Some(mips.max(1)),
                            dimension: codes::dimension(dimension),
                            ..Default::default()
                        })
                    })
                });
                drop(table);
                self.keep(id, made.map(Slot::View));
            }
            // 41: a view of some layers and one aspect, where 0 is all that is left.
            41 => {
                let [id, of, format, dimension, aspect, mip, mips, layer, layers, usage] = many(r)?;
                let format = if format == 0xff { None } else { Some(codes::format(format, window).ok_or(Stop::Broken)?) };
                let table = slots();
                let made = texture(&table, of).and_then(|t| {
                    c.checked(|| {
                        t.create_view(&w::TextureViewDescriptor {
                            label: None,
                            format,
                            dimension: codes::dimension(dimension),
                            usage: some(usage).map(w::TextureUsages::from_bits_retain),
                            aspect: codes::aspect(aspect),
                            base_mip_level: mip,
                            mip_level_count: some(mips),
                            base_array_layer: layer,
                            array_layer_count: some(layers),
                            ..Default::default()
                        })
                    })
                });
                drop(table);
                self.keep(id, made.map(Slot::View));
            }
            4 => {
                let [id, address, magnify, minify, compare] = many(r)?;
                let address = codes::address(address);
                let made = c.checked(|| {
                    d.create_sampler(&w::SamplerDescriptor {
                        address_mode_u: address,
                        address_mode_v: address,
                        address_mode_w: address,
                        mag_filter: codes::filter(magnify),
                        min_filter: codes::filter(minify),
                        mipmap_filter: mip_filter(minify),
                        compare: codes::compare(compare),
                        ..Default::default()
                    })
                });
                self.keep(id, made.map(Slot::Sampler));
            }
            42 => {
                let [id, u, v, along, magnify, minify, mips] = many(r)?;
                let (least, most) = (r.f()?, r.f()?);
                let [compare, anisotropy, border] = many(r)?;
                let border_color = [w::SamplerBorderColor::TransparentBlack, w::SamplerBorderColor::OpaqueBlack, w::SamplerBorderColor::OpaqueWhite].get(border as usize).copied();
                let made = c.checked(|| {
                    d.create_sampler(&w::SamplerDescriptor {
                        label: None,
                        address_mode_u: codes::address(u),
                        address_mode_v: codes::address(v),
                        address_mode_w: codes::address(along),
                        mag_filter: codes::filter(magnify),
                        min_filter: codes::filter(minify),
                        mipmap_filter: mip_filter(mips),
                        lod_min_clamp: least,
                        lod_max_clamp: most,
                        compare: codes::compare(compare),
                        anisotropy_clamp: anisotropy.max(1) as u16,
                        border_color,
                    })
                });
                self.keep(id, made.map(Slot::Sampler));
            }
            5 => {
                let (id, code, name) = (r.u()?, r.text()?, r.text()?);
                let swapped = if name == "probe traversal" {
                    let mut hook = c.ray_probes.lock().unwrap();
                    if let Some(h) = hook.as_mut() {
                        h.probe_module_id = Some(id);
                        Some(h.hw_wgsl.clone())
                    } else {
                        None
                    }
                } else {
                    None
                };
                let base_wgsl = swapped.as_deref().unwrap_or(code);
                const F32_ALIASES: &str = "alias hp = f32;\nalias hp2 = vec2f;\nalias hp3 = vec3f;\nalias hp4 = vec4f;";
                const F16_ALIASES: &str = "enable f16;\nalias hp = f16;\nalias hp2 = vec2<f16>;\nalias hp3 = vec3<f16>;\nalias hp4 = vec4<f16>;";
                let made = if (c.features & (1 << 1)) != 0 && name == "image formation" && base_wgsl.starts_with(F32_ALIASES) {
                    let f16_wgsl = format!("{F16_ALIASES}{}", &base_wgsl[F32_ALIASES.len()..]);
                    c.shader(label(name), &f16_wgsl).or_else(|| {
                        c.errors.lock().unwrap().start();
                        c.shader(label(name), base_wgsl)
                    })
                } else {
                    c.shader(label(name), base_wgsl)
                };
                self.keep(id, made.map(Slot::Module));
            }
            6 => {
                let id = r.u()?;
                let n = r.count(4)?;
                let mut entries = Vec::with_capacity(n);
                for _ in 0..n {
                    let [binding, visibility, kind, extra] = many(r)?;
                    let storage = |read_only| w::BufferBindingType::Storage { read_only };
                    let buffer = |ty| w::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
                    let ty = match kind {
                        1 => buffer(match extra {
                            1 => storage(false),
                            2 => storage(true),
                            _ => w::BufferBindingType::Uniform,
                        }),
                        3 => w::BindingType::Texture {
                            sample_type: w::TextureSampleType::Float { filterable: true },
                            view_dimension: w::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        4 => w::BindingType::Sampler(w::SamplerBindingType::Filtering),
                        _ => buffer(storage(extra != 1)),
                    };
                    entries.push(w::BindGroupLayoutEntry { binding, visibility: codes::stages(visibility), ty, count: None });
                }
                let made = c.checked(|| d.create_bind_group_layout(&w::BindGroupLayoutDescriptor { label: None, entries: &entries }));
                self.keep(id, made.map(Slot::GroupLayout));
            }
            43 => {
                let id = r.u()?;
                let n = r.count(6)?;
                let entries = (0..n).map(|_| layout_entry(r, window)).collect::<Step<Vec<_>>>()?;
                let made = c.checked(|| d.create_bind_group_layout(&w::BindGroupLayoutDescriptor { label: None, entries: &entries }));
                self.keep(id, made.map(Slot::GroupLayout));
            }
            7 => {
                let id = r.u()?;
                let n = r.count(1)?;
                let ids = (0..n).map(|_| r.u()).collect::<Step<Vec<_>>>()?;
                let table = slots();
                // 0 leaves a gap between the groups.
                let groups: Option<Vec<_>> = ids.iter().map(|&id| if id == 0 { Some(None) } else { group_layout(&table, id).map(Some) }).collect();
                let made = groups.and_then(|groups| {
                    c.checked(|| d.create_pipeline_layout(&w::PipelineLayoutDescriptor { label: None, bind_group_layouts: &groups, immediate_size: 0 }))
                });
                drop(table);
                self.keep(id, made.map(Slot::PipelineLayout));
            }
            8 => self.group(r)?,
            9 => self.simple_pipeline(r)?,
            60 => self.pipeline(r)?,
            10 => {
                let (id, layout, code, entry, how) = (r.u()?, r.u()?, r.u()?, r.text()?, r.u()?);
                self.compute(id, layout, code, entry, &[], "", how & UNCLEARED == 0);
            }
            61 => {
                let (id, layout, code, entry) = (r.u()?, r.u()?, r.u()?, r.text()?);
                let constants = constants(r)?;
                let name = r.text()?;
                self.compute(id, layout, code, entry, &constants, name, true);
            }
            11 => {
                let [id, kind, count] = many(r)?;
                // A card without a clock still draws.
                if kind == 1 && c.features & 1 == 0 {
                    return Ok(());
                }
                let ty = if kind == 1 { w::QueryType::Timestamp } else { w::QueryType::Occlusion };
                let made = c.checked(|| d.create_query_set(&w::QuerySetDescriptor { label: None, ty, count }));
                self.keep(id, made.map(Slot::Queries));
            }
            12 => {
                let (_kind, id) = (r.u()?, r.u()?);
                if let Some(slot) = c.slots.write().unwrap().get_mut(id as usize)
                    && !matches!(slot, Slot::Empty)
                {
                    *slot = Slot::Empty;
                    self.report.resources_destroyed += 1;
                }
            }
            13 => {
                let [width, height, format, alpha] = many(r)?;
                if !c.configure((width, height), format, 0, 0, if alpha == 1 { 2 } else { 1 }, 0, 2) {
                    self.refuse();
                }
            }
            14 => {
                let (id, to, bytes) = (r.u()?, r.u()?, r.bytes()?);
                // Older streams have four operands. The extra word marks
                // uploads consumed by the passes that close a picture.
                let late = r.words.get(r.at) == Some(&1);
                let table = slots();
                let to_buffer = buffer(&table, id);
                let done = to_buffer.and_then(|b| {
                    let off = u64::from(to);
                    let len = bytes.len() as u64;
                    if b.usage().contains(w::BufferUsages::COPY_DST) && off % 4 == 0 && len % 4 == 0 && off.saturating_add(len) <= b.size() {
                        c.upload(b, off, bytes, late);
                        Some(())
                    } else {
                        c.checked(|| c.queue.write_buffer(b, off, bytes))
                    }
                });
                self.upload(id, to_buffer.is_some(), done, |r| &mut r.buffer_writes);
            }
            15 => {
                let [id, mip, x, y, width, height, row] = many(r)?;
                let bytes = r.bytes()?;
                self.fill(id, mip, [x, y, 0], [width, height, 1], row, height, 0, bytes);
            }
            62 => {
                let [id, mip, x, y, z, width, height, layers, row, rows, aspect] = many(r)?;
                let bytes = r.bytes()?;
                self.fill(id, mip, [x, y, z], [width, height, layers], row, rows, aspect, bytes);
            }
            16 => {
                r.u()?;
                self.submit(true);
            }
            // 63: send off without showing the image of the window.
            63 => self.submit(false),
            68 => {
                if !r.words.is_empty() || self.list.render.is_some() || self.list.compute.is_some() {
                    return Err(Stop::Broken);
                }
                if c.pending_window() {
                    // Finish the scene encoder only. Its timestamps stay in
                    // the open capture until the display encoder resolves
                    // both halves together, once per presented frame.
                    if let Some(scene) = self.list.encoder.take() {
                        self.send(vec![scene.finish()], None);
                    }
                    self.missed_display = !c.ask_window(self.last_submission);
                    if self.missed_display {
                        self.list.cancel_capture(c);
                        self.list.capture_tried = true;
                    }
                }
            }
            // 64: lists that `record` made, in this order, after what is here already.
            64 => {
                let n = r.count(2)?;
                let (head, cap) = match c.checked(|| self.list.finish(c)) {
                    Some(pair) => pair,
                    None => (None, None),
                };
                let mut lists: Vec<_> = head.into_iter().collect();
                let mut kept = c.lists.lock().unwrap();
                for _ in 0..n {
                    let id = u64::from(r.u()?) | u64::from(r.u()?) << 32;
                    match kept.remove(&id) {
                        Some(list) => lists.push(list),
                        None => self.report.validation_errors += 1,
                    }
                }
                drop(kept);
                self.send(lists, cap);
            }
            35 => {
                // Every error is counted already, whatever scope a stream opens.
                r.u()?;
                r.u()?;
            }
            36 | 65 => {
                let [request, id, from, size] = many(r)?;
                self.waiting.push((request, id, u64::from(from), u64::from(size), op == 36));
            }
            66 => {
                let (id, flags) = (r.u()?, r.u()?);
                let n = r.count(4)?;
                let mut sizes = Vec::with_capacity(n);
                for _ in 0..n {
                    let [format, vertices, indices, opaque] = many(r)?;
                    sizes.push(w::BlasTriangleGeometrySizeDescriptor {
                        vertex_format: codes::vertex_format(format).ok_or(Stop::Broken)?,
                        vertex_count: vertices,
                        index_format: some(indices).map(|_| w::IndexFormat::Uint32),
                        index_count: some(indices),
                        flags: if opaque == 1 { w::AccelerationStructureGeometryFlags::OPAQUE } else { w::AccelerationStructureGeometryFlags::empty() },
                    });
                }
                let made = c.checked(|| {
                    let descriptors = w::BlasGeometrySizeDescriptors::Triangles { descriptors: sizes.clone() };
                    d.create_blas(
                        &w::CreateBlasDescriptor { label: None, flags: w::AccelerationStructureFlags::from_bits_truncate(flags as u8), update_mode: w::AccelerationStructureUpdateMode::Build },
                        descriptors,
                    )
                });
                self.keep(id, made.map(|b| Slot::Blas(b, sizes)));
            }
            67 => {
                let [id, flags, most] = many(r)?;
                let made = c.checked(|| {
                    d.create_tlas(&w::CreateTlasDescriptor {
                        label: None,
                        max_instances: most,
                        flags: w::AccelerationStructureFlags::from_bits_truncate(flags as u8),
                        update_mode: w::AccelerationStructureUpdateMode::Build,
                    })
                });
                self.keep(id, made.map(|t| Slot::Tlas(t.into())));
            }
            _ => return Err(Stop::Broken),
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn image(&mut self, id: u32, size: [u32; 3], mips: u32, samples: u32, format: u32, usage: u32, dimension: u32, name: &str) -> Step {
        let c = self.c;
        let window = c.window.lock().unwrap().format;
        let made = c.checked(|| {
            let own = codes::format(format, window)?;
            let other = [if own != own.remove_srgb_suffix() { own.remove_srgb_suffix() } else { own.add_srgb_suffix() }];
            Some(c.device.create_texture(&w::TextureDescriptor {
                label: label(name),
                size: w::Extent3d { width: size[0], height: size[1], depth_or_array_layers: size[2].max(1) },
                mip_level_count: mips.max(1),
                sample_count: samples.max(1),
                dimension: [w::TextureDimension::D1, w::TextureDimension::D2, w::TextureDimension::D3].get(dimension as usize).copied()?,
                format: own,
                usage: w::TextureUsages::from_bits_retain(usage & !OTHER_GAMMA),
                view_formats: if usage & OTHER_GAMMA != 0 { &other } else { &[] },
                texture_binding_view_dimension: None,
            }))
        });
        self.keep(id, made.flatten().map(Slot::Texture));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn fill(&mut self, id: u32, mip: u32, [x, y, z]: [u32; 3], [width, height, layers]: [u32; 3], row: u32, rows: u32, aspect: u32, bytes: &[u8]) {
        let c = self.c;
        let table = c.slots.read().unwrap();
        let to = texture(&table, id);
        let done = to.and_then(|texture| {
            c.checked(|| {
                c.queue.write_texture(
                    w::TexelCopyTextureInfo { texture, mip_level: mip, origin: w::Origin3d { x, y, z }, aspect: codes::aspect(aspect) },
                    bytes,
                    w::TexelCopyBufferLayout { offset: 0, bytes_per_row: some(row), rows_per_image: some(rows) },
                    w::Extent3d { width, height, depth_or_array_layers: layers.max(1) },
                )
            })
        });
        if done.is_some() {
            c.texture_queued();
        }
        self.upload(id, to.is_some(), done, |r| &mut r.texture_writes);
    }

    fn group(&mut self, r: &mut Words) -> Step {
        let c = self.c;
        let [id, owner, kind, at] = many(r)?;
        let n = r.count(5)?;
        let table = c.slots.read().unwrap();
        // A pipeline without a layout of its own has one of its groups.
        let layout = match kind {
            0 => group_layout(&table, owner).cloned(),
            1 => render_pipeline(&table, owner).and_then(|p| c.checked(|| p.get_bind_group_layout(at))),
            2 => compute_pipeline(&table, owner).and_then(|p| c.checked(|| p.get_bind_group_layout(at))),
            _ => return Err(Stop::Broken),
        };
        let mut trees = Vec::new();
        let mut wanted = (0..n).map(|_| many::<5>(r)).collect::<Step<Vec<_>>>()?;
        if kind == 2 && at == 0 {
            let extra = {
                let hook = c.ray_probes.lock().unwrap();
                hook.as_ref().filter(|h| h.probe_pipe_id == Some(owner)).map(|h| (h.tlas_id, h.rows_id))
            };
            if let Some((tlas_id, rows_id)) = extra {
                if !wanted.iter().any(|e| e[0] == 58) {
                    wanted.push([58, 13, tlas_id, 0, 0]);
                }
                if !wanted.iter().any(|e| e[0] == 59) {
                    wanted.push([59, 1, rows_id, 0, 0]);
                }
            }
        }
        for [_, kind, id, ..] in &wanted {
            if *kind == 13
                && let Some(Slot::Tlas(t)) = table.get(*id as usize)
            {
                trees.push(t.lock().unwrap());
            }
        }
        let mut tree = trees.iter();
        let entries: Option<Vec<_>> = wanted
            .iter()
            .map(|&[binding, kind, id, from, size]| {
                let resource = match kind {
                    1 => w::BindingResource::Buffer(w::BufferBinding { buffer: buffer(&table, id)?, offset: u64::from(from), size: NonZeroU64::new(u64::from(size)) }),
                    3 => w::BindingResource::TextureView(view(&table, id)?),
                    4 => w::BindingResource::Sampler(sampler(&table, id)?),
                    13 => tree.next()?.as_binding(),
                    _ => return None,
                };
                Some(w::BindGroupEntry { binding, resource })
            })
            .collect();
        let made = layout.zip(entries).and_then(|(layout, entries)| c.checked(|| c.device.create_bind_group(&w::BindGroupDescriptor { label: None, layout: &layout, entries: &entries })));
        drop(trees);
        drop(table);
        self.keep(id, made.map(Slot::Group));
        Ok(())
    }

    fn compute(&mut self, id: u32, layout: u32, code: u32, entry: &str, constants: &[(&str, f64)], name: &str, cleared: bool) {
        let c = self.c;
        let table = c.slots.read().unwrap();
        let made = module(&table, code).filter(|_| layout == 0 || pipeline_layout(&table, layout).is_some()).and_then(|module| {
            c.checked(|| {
                c.device.create_compute_pipeline(&w::ComputePipelineDescriptor {
                    label: label(name),
                    layout: pipeline_layout(&table, layout),
                    module,
                    entry_point: label(entry),
                    compilation_options: w::PipelineCompilationOptions { constants, zero_initialize_workgroup_memory: cleared },
                    cache: None,
                })
            })
        });
        drop(table);
        if made.is_some() && entry == "update_probes" {
            let mut hook = c.ray_probes.lock().unwrap();
            if let Some(h) = hook.as_mut() && h.probe_module_id == Some(code) {
                h.probe_pipe_id = Some(id);
            }
        }
        self.keep(id, made.map(Slot::Compute));
    }

    /// One target, blended or not, and vertices of a place, a normal and a
    /// texture coordinate as far as the stride has room.
    fn simple_pipeline(&mut self, r: &mut Words) -> Step {
        let c = self.c;
        let window = c.window.lock().unwrap().format;
        let (id, layout, code, vertex, fragment) = (r.u()?, r.u()?, r.u()?, r.text()?, r.text()?);
        let [color, depth, stride, cull, flags, samples, _later] = many(r)?;
        let color = codes::format(color, window).ok_or(Stop::Broken)?;
        let depth = if depth == 0xff { None } else { Some(codes::format(depth, window).ok_or(Stop::Broken)?) };
        let attribute = |format, offset, shader_location| w::VertexAttribute { format, offset, shader_location };
        let attributes = [attribute(w::VertexFormat::Float32x3, 0, 0), attribute(w::VertexFormat::Float32x3, 12, 1), attribute(w::VertexFormat::Float32x2, 24, 2)];
        let used = if stride >= 32 { 3 } else if stride >= 24 { 2 } else { 1 };
        let buffers = [Some(w::VertexBufferLayout { array_stride: u64::from(stride), step_mode: w::VertexStepMode::Vertex, attributes: &attributes[..used] })];
        let table = c.slots.read().unwrap();
        let made = module(&table, code).filter(|_| layout == 0 || pipeline_layout(&table, layout).is_some()).and_then(|module| {
            c.checked(|| {
                c.device.create_render_pipeline(&w::RenderPipelineDescriptor {
                    label: None,
                    layout: pipeline_layout(&table, layout),
                    vertex: w::VertexState { module, entry_point: label(vertex), compilation_options: Default::default(), buffers: if stride > 0 { &buffers } else { &[] } },
                    primitive: w::PrimitiveState { cull_mode: codes::cull(cull), ..Default::default() },
                    depth_stencil: depth.map(|format| w::DepthStencilState {
                        format,
                        depth_write_enabled: Some(flags & 1 != 0),
                        depth_compare: codes::compare(flags >> 1 & 7),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: w::MultisampleState { count: samples.max(1), ..Default::default() },
                    fragment: Some(w::FragmentState {
                        module,
                        entry_point: label(fragment),
                        compilation_options: Default::default(),
                        targets: &[Some(w::ColorTargetState { format: color, blend: (flags & 32 != 0).then_some(w::BlendState::ALPHA_BLENDING), write_mask: w::ColorWrites::ALL })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            })
        });
        drop(table);
        self.keep(id, made.map(Slot::Render));
        Ok(())
    }

    /// All that a pipeline can say, in the order of `RenderPipeline.full` in Venom.
    fn pipeline(&mut self, r: &mut Words) -> Step {
        let c = self.c;
        let window = c.window.lock().unwrap().format;
        let [id, layout] = many(r)?;
        let name = r.text()?;
        let (vertex_code, vertex, vertex_constants) = (r.u()?, r.text()?, constants(r)?);
        let (fragment_code, fragment, fragment_constants) = (r.u()?, r.text()?, constants(r)?);
        let [topology, front, cull, unclipped] = many(r)?;
        let depth = depth_state(r, window)?;
        let [samples, mask, coverage] = many(r)?;
        let n = r.count(3)?;
        let mut layouts = Vec::with_capacity(n);
        for _ in 0..n {
            let [stride, each] = many(r)?;
            let n = r.count(3)?;
            let attributes = (0..n)
                .map(|_| {
                    let [format, offset, shader_location] = many(r)?;
                    Ok(w::VertexAttribute { format: codes::vertex_format(format).ok_or(Stop::Broken)?, offset: u64::from(offset), shader_location })
                })
                .collect::<Step<Vec<_>>>()?;
            layouts.push((stride, each, attributes));
        }
        let buffers: Vec<_> = layouts
            .iter()
            .map(|(stride, each, attributes)| {
                let step_mode = if *each == 1 { w::VertexStepMode::Instance } else { w::VertexStepMode::Vertex };
                // A slot that no attribute reads stays free.
                (*stride > 0 || !attributes.is_empty()).then_some(w::VertexBufferLayout { array_stride: u64::from(*stride), step_mode, attributes })
            })
            .collect();
        let n = r.count(2)?;
        let targets = (0..n).map(|_| target(r, window)).collect::<Step<Vec<_>>>()?;
        let table = c.slots.read().unwrap();
        let known = (layout == 0 || pipeline_layout(&table, layout).is_some()) && (fragment_code == 0 || module(&table, fragment_code).is_some());
        let made = module(&table, vertex_code).filter(|_| known).and_then(|vertex_module| {
            c.checked(|| {
                c.device.create_render_pipeline(&w::RenderPipelineDescriptor {
                    label: label(name),
                    layout: pipeline_layout(&table, layout),
                    vertex: w::VertexState {
                        module: vertex_module,
                        entry_point: label(vertex),
                        compilation_options: w::PipelineCompilationOptions { constants: &vertex_constants, ..Default::default() },
                        buffers: &buffers,
                    },
                    primitive: w::PrimitiveState {
                        topology: codes::topology(topology),
                        strip_index_format: None,
                        front_face: if front == 1 { w::FrontFace::Cw } else { w::FrontFace::Ccw },
                        cull_mode: codes::cull(cull),
                        unclipped_depth: unclipped == 1,
                        ..Default::default()
                    },
                    depth_stencil: depth,
                    multisample: w::MultisampleState { count: samples.max(1), mask: u64::from(mask), alpha_to_coverage_enabled: coverage == 1 },
                    fragment: module(&table, fragment_code).map(|module| w::FragmentState {
                        module,
                        entry_point: label(fragment),
                        compilation_options: w::PipelineCompilationOptions { constants: &fragment_constants, ..Default::default() },
                        targets: &targets,
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            })
        });
        drop(table);
        self.keep(id, made.map(Slot::Render));
        Ok(())
    }

    fn submit(&mut self, show: bool) {
        if self.missed_display {
            self.list.cancel_capture(self.c);
        }
        let (list, cap) = self.list.finish(self.c);
        self.send(list.into_iter().collect(), cap);
        if show && self.c.present() {
            self.report.surfaces_presented += 1;
        }
        self.answer();
    }
    fn send(&mut self, lists: Vec<w::CommandBuffer>, cap: Option<crate::timing::FrameCapture>) {
        if (lists.is_empty() && !self.c.has_uploads()) || self.c.is_lost() {
            if let (Some(timing), Some(cap)) = (&self.c.timing, cap) {
                timing.cancel(cap);
            }
            return;
        }
        match self.c.checked(|| self.c.submit(lists)) {
            Some(id) => {
                self.last_submission = id;
                self.report.submits += 1;
                if let (Some(timing), Some(cap)) = (&self.c.timing, cap) {
                    timing.map_after_submit(cap);
                }
            }
            None => {
                if let (Some(timing), Some(cap)) = (&self.c.timing, cap) {
                    timing.cancel(cap);
                }
                self.refuse();
            }
        }
        self.answer();
    }
    fn answer(&mut self) {
        for (request, id, from, size, now) in std::mem::take(&mut self.waiting) {
            let c = self.c;
            let found = buffer(&c.slots.read().unwrap(), id).cloned();
            let Some(buffer) = found else {
                self.report.validation_errors += 1;
                continue;
            };
            c.fetch(request, &buffer, from, size);
            if now {
                let _ = c.device.poll(w::PollType::wait_indefinitely());
                match c.readbacks.lock().unwrap().ready.get(&request) {
                    Some(Ok(_)) => self.report.readbacks_completed += 1,
                    _ => self.report.validation_errors += 1,
                }
            }
        }
    }

    /// One command of a list.
    fn command(&mut self, op: u32, r: &mut Words, slots: &[Slot]) -> Step {
        if self.skip_surface_pass {
            if op == 19 {
                self.skip_surface_pass = false;
            }
            return Ok(());
        }
        let c = self.c;
        match op {
            17 => {
                let [color, clear] = many(r)?;
                let value = w::Color { r: r.f()?.into(), g: r.f()?.into(), b: r.f()?.into(), a: r.f()?.into() };
                let [depth, clear_depth] = many(r)?;
                let (far, name) = (r.f()?, r.text()?);
                let own;
                let color = if color == 0 {
                    if self.missed_display {
                        self.skip_surface_pass = true;
                        return Ok(());
                    }
                    own = c.window_view();
                    own.as_ref()
                } else {
                    view(slots, color)
                };
                let Some(color) = color else {
                    self.refuse();
                    return Ok(());
                };
                let load = if clear != 0 { w::LoadOp::Clear(value) } else { w::LoadOp::Load };
                let auto = self.list.auto_time(c, self.recording, name);
                let pass = self.list.encoder(c).begin_render_pass(&w::RenderPassDescriptor {
                    label: label(name),
                    color_attachments: &[Some(w::RenderPassColorAttachment { view: color, depth_slice: None, resolve_target: None, ops: w::Operations { load, store: w::StoreOp::Store } })],
                    depth_stencil_attachment: view(slots, depth).map(|view| w::RenderPassDepthStencilAttachment {
                        view,
                        depth_ops: Some(w::Operations { load: if clear_depth != 0 { w::LoadOp::Clear(far) } else { w::LoadOp::Load }, store: w::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: auto.map(|(query_set, a, b)| w::RenderPassTimestampWrites { query_set, beginning_of_pass_write_index: a, end_of_pass_write_index: b }),
                    ..Default::default()
                });
                self.list.render = Some(pass.forget_lifetime());
                self.report.render_passes += 1;
            }
            44 => self.pass(r, slots)?,
            18 | 45 => {
                let name = r.text()?;
                let times = if op == 45 { times(r, slots)? } else { None };
                let auto = if times.is_none() { self.list.auto_time(c, self.recording, name) } else { None };
                let chosen = times.or(auto);
                let timestamp_writes =
                    chosen.map(|(query_set, a, b)| w::ComputePassTimestampWrites { query_set, beginning_of_pass_write_index: a, end_of_pass_write_index: b });
                let pass = self.list.encoder(c).begin_compute_pass(&w::ComputePassDescriptor { label: label(name), timestamp_writes });
                self.list.compute = Some(pass.forget_lifetime());
                self.report.compute_passes += 1;
            }
            19 => {
                if r.u()? == RENDER { self.list.render = None } else { self.list.compute = None }
            }
            20 => {
                let [from, at, to, place, size] = many(r)?;
                match (buffer(slots, from), buffer(slots, to)) {
                    (Some(a), Some(b)) => self.list.encoder(c).copy_buffer_to_buffer(a, u64::from(at), b, u64::from(place), u64::from(size)),
                    _ => self.refuse(),
                }
            }
            21 => {
                let [from, mip, to, offset, row, rows, width, height] = many(r)?;
                self.copy_out(slots, from, mip, [0; 3], [width, height, 1], 0, to, offset, row, rows);
            }
            46 => {
                let [from, mip, x, y, z, width, height, layers, aspect, to, offset, row, rows] = many(r)?;
                self.copy_out(slots, from, mip, [x, y, z], [width, height, layers], aspect, to, offset, row, rows);
            }
            47 => {
                let [from, offset, row, rows, to, mip, x, y, z, width, height, layers, aspect] = many(r)?;
                match (buffer(slots, from), texture(slots, to)) {
                    (Some(buffer), Some(texture)) => self.list.encoder(c).copy_buffer_to_texture(
                        w::TexelCopyBufferInfo { buffer, layout: w::TexelCopyBufferLayout { offset: u64::from(offset), bytes_per_row: some(row), rows_per_image: some(rows) } },
                        w::TexelCopyTextureInfo { texture, mip_level: mip, origin: w::Origin3d { x, y, z }, aspect: codes::aspect(aspect) },
                        w::Extent3d { width, height, depth_or_array_layers: layers.max(1) },
                    ),
                    _ => self.refuse(),
                }
            }
            22 => {
                let [from, from_mip, to, to_mip, x, y, width, height] = many(r)?;
                self.copy_image(slots, from, from_mip, [x, y, 0], to, to_mip, [x, y, 0], [width, height, 1]);
            }
            48 => {
                let [from, from_mip, x, y, z, to, to_mip, u, v, t, width, height, layers] = many(r)?;
                self.copy_image(slots, from, from_mip, [x, y, z], to, to_mip, [u, v, t], [width, height, layers]);
            }
            23 => {
                let [id, from, size] = many(r)?;
                match buffer(slots, id) {
                    Some(b) => self.list.encoder(c).clear_buffer(b, u64::from(from), some(size).map(u64::from)),
                    None => self.refuse(),
                }
            }
            24 => {
                let [id, first, n, to, offset] = many(r)?;
                match (queries(slots, id), buffer(slots, to)) {
                    (Some(q), Some(b)) => self.list.encoder(c).resolve_query_set(q, first..first + n, b, u64::from(offset)),
                    // A card without a clock has no set of times.
                    _ if c.features & 1 == 0 => {}
                    _ => self.refuse(),
                }
            }
            25 => {
                let [kind, id] = many(r)?;
                let done = if kind == RENDER {
                    self.list.render.as_mut().zip(render_pipeline(slots, id)).map(|(pass, p)| pass.set_pipeline(p))
                } else {
                    self.list.compute.as_mut().zip(compute_pipeline(slots, id)).map(|(pass, p)| pass.set_pipeline(p))
                };
                if done.is_none() {
                    self.refuse();
                }
            }
            26 => {
                let [kind, at, id] = many(r)?;
                let n = r.count(1)?;
                let offsets = &r.words[r.at..r.at + n];
                let group = group(slots, id);
                let done = if kind == RENDER {
                    self.list.render.as_mut().zip(group).map(|(pass, g)| pass.set_bind_group(at, g, offsets))
                } else {
                    self.list.compute.as_mut().zip(group).map(|(pass, g)| pass.set_bind_group(at, g, offsets))
                };
                if done.is_none() {
                    self.refuse();
                }
            }
            27 | 28 => {
                let [a, b, from, size] = many(r)?;
                let id = if op == 27 { b } else { a };
                let (Some(pass), Some(buffer)) = (self.list.render.as_mut(), buffer(slots, id)) else {
                    self.refuse();
                    return Ok(());
                };
                let (from, size) = (u64::from(from), u64::from(size));
                let slice = if size == 0 { buffer.slice(from..) } else { buffer.slice(from..from + size) };
                if op == 27 {
                    pass.set_vertex_buffer(a, slice);
                } else {
                    pass.set_index_buffer(slice, if b == 0 { w::IndexFormat::Uint16 } else { w::IndexFormat::Uint32 });
                }
            }
            31 => {
                let [vertices, instances, first, first_instance] = many(r)?;
                self.draws(|pass| pass.draw(first..first + vertices, first_instance..first_instance + instances));
            }
            32 => {
                let [indices, instances, first, base, first_instance] = many(r)?;
                self.draws(|pass| pass.draw_indexed(first..first + indices, base as i32, first_instance..first_instance + instances));
            }
            33 => {
                let [indexed, id, from] = many(r)?;
                let Some(b) = buffer(slots, id) else {
                    self.refuse();
                    return Ok(());
                };
                let from = u64::from(from);
                self.draws(|pass| if indexed == 0 { pass.draw_indirect(b, from) } else { pass.draw_indexed_indirect(b, from) });
            }
            49 => {
                let [indexed, id, from, n] = many(r)?;
                let Some(b) = buffer(slots, id) else {
                    self.refuse();
                    return Ok(());
                };
                let from = u64::from(from);
                self.draws(|pass| if indexed == 0 { pass.multi_draw_indirect(b, from, n) } else { pass.multi_draw_indexed_indirect(b, from, n) });
            }
            34 => {
                let [x, y, z] = many(r)?;
                match &mut self.list.compute {
                    Some(pass) => pass.dispatch_workgroups(x, y, z),
                    None => self.refuse(),
                }
                self.report.compute_dispatches += 1;
            }
            50 => {
                let [id, from] = many(r)?;
                match (&mut self.list.compute, buffer(slots, id)) {
                    (Some(pass), Some(b)) => pass.dispatch_workgroups_indirect(b, u64::from(from)),
                    _ => self.refuse(),
                }
                self.report.compute_dispatches += 1;
            }
            29 => {
                let v = [r.f()?, r.f()?, r.f()?, r.f()?, r.f()?, r.f()?];
                self.pass_state(|pass| pass.set_viewport(v[0], v[1], v[2], v[3], v[4], v[5]));
            }
            30 => {
                let [x, y, width, height] = many(r)?;
                self.pass_state(|pass| pass.set_scissor_rect(x, y, width, height));
            }
            51 => {
                let color = w::Color { r: r.f()?.into(), g: r.f()?.into(), b: r.f()?.into(), a: r.f()?.into() };
                self.pass_state(|pass| pass.set_blend_constant(color));
            }
            52 => {
                let reference = r.u()?;
                self.pass_state(|pass| pass.set_stencil_reference(reference));
            }
            53 => {
                let [begins, at] = many(r)?;
                self.pass_state(|pass| if begins == 1 { pass.begin_occlusion_query(at) } else { pass.end_occlusion_query() });
            }
            54 => self.trees(r, slots)?,
            55 => self.place(r, slots)?,
            _ => return Err(Stop::Broken),
        }
        Ok(())
    }

    fn draws(&mut self, draw: impl FnOnce(&mut w::RenderPass<'static>)) {
        self.pass_state(draw);
        self.report.draw_calls += 1;
    }
    fn pass_state(&mut self, set: impl FnOnce(&mut w::RenderPass<'static>)) {
        match &mut self.list.render {
            Some(pass) => set(pass),
            None => self.refuse(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn copy_out(&mut self, slots: &[Slot], from: u32, mip: u32, [x, y, z]: [u32; 3], [width, height, layers]: [u32; 3], aspect: u32, to: u32, offset: u32, row: u32, rows: u32) {
        match (texture(slots, from), buffer(slots, to)) {
            (Some(texture), Some(buffer)) => self.list.encoder(self.c).copy_texture_to_buffer(
                w::TexelCopyTextureInfo { texture, mip_level: mip, origin: w::Origin3d { x, y, z }, aspect: codes::aspect(aspect) },
                w::TexelCopyBufferInfo { buffer, layout: w::TexelCopyBufferLayout { offset: u64::from(offset), bytes_per_row: some(row), rows_per_image: some(rows) } },
                w::Extent3d { width, height, depth_or_array_layers: layers.max(1) },
            ),
            _ => self.refuse(),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn copy_image(&mut self, slots: &[Slot], from: u32, from_mip: u32, a: [u32; 3], to: u32, to_mip: u32, b: [u32; 3], [width, height, layers]: [u32; 3]) {
        let place = |texture, mip_level, [x, y, z]: [u32; 3]| w::TexelCopyTextureInfo { texture, mip_level, origin: w::Origin3d { x, y, z }, aspect: w::TextureAspect::All };
        match (texture(slots, from), texture(slots, to)) {
            (Some(s), Some(t)) => self.list.encoder(self.c).copy_texture_to_texture(place(s, from_mip, a), place(t, to_mip, b), w::Extent3d { width, height, depth_or_array_layers: layers.max(1) }),
            _ => self.refuse(),
        }
    }

    /// A pass with any number of targets, resolves, a stencil and queries.
    fn pass(&mut self, r: &mut Words, slots: &[Slot]) -> Step {
        let c = self.c;
        let name = r.text()?;
        let n = r.count(8)?;
        let mut colors = Vec::with_capacity(n);
        let mut missing = false;
        let window = std::cell::OnceCell::new();
        for _ in 0..n {
            let [id, resolve, clears, keeps] = many(r)?;
            let value = w::Color { r: r.f()?.into(), g: r.f()?.into(), b: r.f()?.into(), a: r.f()?.into() };
            // All ones leaves the place of a target free, and 0 is the window.
            let found = match index(id) {
                None => {
                    colors.push(None);
                    continue;
                }
                Some(0) if self.missed_display => {
                    self.skip_surface_pass = true;
                    return Ok(());
                }
                Some(0) => window.get_or_init(|| c.window_view()).as_ref(),
                Some(id) => view(slots, id),
            };
            missing |= found.is_none() || (resolve != 0 && view(slots, resolve).is_none());
            let ops = w::Operations { load: if clears == 1 { w::LoadOp::Clear(value) } else { w::LoadOp::Load }, store: store(keeps) };
            colors.push(found.map(|v| w::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: view(slots, resolve), ops }));
        }
        // How each half is used: 0 not at all or only read, 1 loaded, 2 cleared.
        let [depth, depth_load, depth_keeps] = many(r)?;
        let far = r.f()?;
        let [stencil_load, stencil_keeps, stencil_value] = many(r)?;
        let times = times(r, slots)?;
        let occlusion = r.u()?;
        missing |= depth != 0 && view(slots, depth).is_none();
        if missing {
            self.refuse();
            return Ok(());
        }
        let depth_stencil_attachment = view(slots, depth).map(|view| w::RenderPassDepthStencilAttachment {
            view,
            depth_ops: some(depth_load).map(|how| w::Operations { load: if how == 2 { w::LoadOp::Clear(far) } else { w::LoadOp::Load }, store: store(depth_keeps) }),
            stencil_ops: some(stencil_load).map(|how| w::Operations { load: if how == 2 { w::LoadOp::Clear(stencil_value) } else { w::LoadOp::Load }, store: store(stencil_keeps) }),
        });
        let auto = if times.is_none() { self.list.auto_time(c, self.recording, name) } else { None };
        let chosen = times.or(auto);
        let pass = self.list.encoder(c).begin_render_pass(&w::RenderPassDescriptor {
            label: label(name),
            color_attachments: &colors,
            depth_stencil_attachment,
            timestamp_writes: chosen.map(|(query_set, a, b)| w::RenderPassTimestampWrites { query_set, beginning_of_pass_write_index: a, end_of_pass_write_index: b }),
            occlusion_query_set: queries(slots, occlusion),
            multiview_mask: None,
        });
        self.list.render = Some(pass.forget_lifetime());
        self.report.render_passes += 1;
        Ok(())
    }

    /// Build trees of triangles, then the one tree over the instances.
    fn trees(&mut self, r: &mut Words, slots: &[Slot]) -> Step {
        let n = r.count(2)?;
        let mut parts = Vec::with_capacity(n);
        for _ in 0..n {
            let id = r.u()?;
            let n = r.count(5)?;
            parts.push((id, (0..n).map(|_| many::<5>(r)).collect::<Step<Vec<_>>>()?));
        }
        let built: Option<Vec<_>> = parts
            .iter()
            .map(|(id, geometries)| {
                let Some(Slot::Blas(blas, sizes)) = slots.get(*id as usize) else { return None };
                let geometries: Option<Vec<_>> = geometries
                    .iter()
                    .zip(sizes)
                    .map(|(&[vertices, first_vertex, stride, indices, first_index], size)| {
                        Some(w::BlasTriangleGeometry {
                            size,
                            vertex_buffer: buffer(slots, vertices)?,
                            first_vertex,
                            vertex_stride: u64::from(stride),
                            index_buffer: buffer(slots, indices),
                            first_index: buffer(slots, indices).map(|_| first_index),
                            transform_buffer: None,
                            transform_buffer_offset: None,
                        })
                    })
                    .collect();
                Some(w::BlasBuildEntry { blas, geometry: w::BlasGeometries::TriangleGeometries(geometries?) })
            })
            .collect();
        // The tree of the instances, and how many of its places are in use.
        let [tree, used] = many(r)?;
        let Some(built) = built else {
            self.refuse();
            return Ok(());
        };
        let clock = if self.c.timing.as_ref().is_some_and(|t| t.marks_available()) {
            self.list.auto_time(self.c, self.recording, "rayStructures")
        } else {
            None
        };
        let encoder = self.list.encoder(self.c);
        if let Some((set, Some(start), _)) = clock {
            encoder.write_timestamp(set, start);
        }
        match slots.get(tree as usize) {
            Some(Slot::Tlas(tlas)) => {
                let mut tlas = tlas.lock().unwrap();
                let room = tlas.get().len();
                for row in tlas.get_mut_slice(room.min(used as usize)..room).into_iter().flatten() {
                    if row.is_some() {
                        *row = None;
                    }
                }
                encoder.build_acceleration_structures(built.iter(), std::iter::once(&*tlas));
            }
            _ => encoder.build_acceleration_structures(built.iter(), std::iter::empty()),
        }
        if let Some((set, _, Some(end))) = clock {
            encoder.write_timestamp(set, end);
        }
        Ok(())
    }

    /// Fill places of a tree of instances, 15 words each. The next build reads them.
    fn place(&mut self, r: &mut Words, slots: &[Slot]) -> Step {
        let [tree, first] = many(r)?;
        let n = r.count(15)?;
        let Some(Slot::Tlas(tlas)) = slots.get(tree as usize) else {
            self.refuse();
            return Ok(());
        };
        let mut tlas = tlas.lock().unwrap();
        let first = first as usize;
        let Some(rows) = tlas.get_mut_slice(first..first + n) else {
            self.refuse();
            return Ok(());
        };
        for row in rows {
            let [id, custom, mask] = many(r)?;
            let mut matrix = [0.; 12];
            for v in &mut matrix {
                *v = r.f()?;
            }
            *row = match slots.get(id as usize) {
                Some(Slot::Blas(blas, _)) => Some(w::TlasInstance::new(blas, matrix, custom, mask as u8, 0, w::AccelerationStructureInstanceFlags::empty())),
                _ => None,
            };
        }
        Ok(())
    }
}

fn many<const N: usize>(r: &mut Words) -> Step<[u32; N]> {
    let from = r.words.get(r.at..r.at + N).ok_or(Stop::Broken)?;
    r.at += N;
    Ok(from.try_into().unwrap())
}
fn store(keeps: u32) -> w::StoreOp {
    if keeps == 1 { w::StoreOp::Store } else { w::StoreOp::Discard }
}
fn mip_filter(code: u32) -> w::MipmapFilterMode {
    if code == 0 { w::MipmapFilterMode::Nearest } else { w::MipmapFilterMode::Linear }
}
/// A set of times and the two places in it, or a set 0.
fn times<'a>(r: &mut Words, slots: &'a [Slot]) -> Step<Option<(&'a w::QuerySet, Option<u32>, Option<u32>)>> {
    let [set, begin, end] = many(r)?;
    Ok(queries(slots, set).map(|q| (q, index(begin), index(end))))
}

fn layout_entry(r: &mut Words, window: w::TextureFormat) -> Step<w::BindGroupLayoutEntry> {
    let [binding, visibility, kind, a, b, c] = many(r)?;
    let buffer = |ty| w::BindingType::Buffer { ty, has_dynamic_offset: a == 1, min_binding_size: NonZeroU64::new(u64::from(b)) };
    let ty = match kind {
        1 => buffer(w::BufferBindingType::Uniform),
        2 => buffer(w::BufferBindingType::Storage { read_only: false }),
        3 => buffer(w::BufferBindingType::Storage { read_only: true }),
        4 => w::BindingType::Sampler(*[w::SamplerBindingType::Filtering, w::SamplerBindingType::NonFiltering, w::SamplerBindingType::Comparison].get(a as usize).ok_or(Stop::Broken)?),
        5 => w::BindingType::Texture {
            sample_type: codes::sample_type(a).ok_or(Stop::Broken)?,
            view_dimension: codes::dimension(b).ok_or(Stop::Broken)?,
            multisampled: c == 1,
        },
        6 => w::BindingType::StorageTexture {
            access: codes::access(a).ok_or(Stop::Broken)?,
            format: codes::format(b, window).ok_or(Stop::Broken)?,
            view_dimension: codes::dimension(c).ok_or(Stop::Broken)?,
        },
        7 => w::BindingType::AccelerationStructure { vertex_return: false },
        _ => return Err(Stop::Broken),
    };
    Ok(w::BindGroupLayoutEntry { binding, visibility: codes::stages(visibility), ty, count: None })
}

fn depth_state(r: &mut Words, window: w::TextureFormat) -> Step<Option<w::DepthStencilState>> {
    let format = r.u()?;
    if format == 0xff {
        return Ok(None);
    }
    let [writes, compare] = many(r)?;
    let mut face = || -> Step<w::StencilFaceState> {
        let [compare, fail, depth_fail, pass] = many(r)?;
        let op = |code| codes::stencil_operation(code).ok_or(Stop::Broken);
        Ok(w::StencilFaceState { compare: codes::compare(compare).ok_or(Stop::Broken)?, fail_op: op(fail)?, depth_fail_op: op(depth_fail)?, pass_op: op(pass)? })
    };
    let (front, back) = (face()?, face()?);
    let [read_mask, write_mask, constant] = many(r)?;
    Ok(Some(w::DepthStencilState {
        format: codes::format(format, window).ok_or(Stop::Broken)?,
        depth_write_enabled: Some(writes == 1),
        depth_compare: codes::compare(compare),
        stencil: w::StencilState { front, back, read_mask, write_mask },
        bias: w::DepthBiasState { constant: constant as i32, slope_scale: r.f()?, clamp: r.f()? },
    }))
}

fn target(r: &mut Words, window: w::TextureFormat) -> Step<Option<w::ColorTargetState>> {
    let format = r.u()?;
    if format == 0xff {
        return Ok(None);
    }
    let [mask, blends] = many(r)?;
    let mut part = || -> Step<w::BlendComponent> {
        let [source, destination, operation] = many(r)?;
        let factor = |code| codes::blend_factor(code).ok_or(Stop::Broken);
        Ok(w::BlendComponent { src_factor: factor(source)?, dst_factor: factor(destination)?, operation: codes::blend_operation(operation).ok_or(Stop::Broken)? })
    };
    let blend = if blends == 1 { Some(w::BlendState { color: part()?, alpha: part()? }) } else { None };
    Ok(Some(w::ColorTargetState { format: codes::format(format, window).ok_or(Stop::Broken)?, blend, write_mask: w::ColorWrites::from_bits_truncate(mask) }))
}
