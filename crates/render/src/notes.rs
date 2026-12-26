//! Opaque custom materials that draw their geometry once.
//!
//! The thin G-buffer pass of `custom_gbuf.wgsl` draws every object a second time after the depth
//! prepass, and the rasterizer shades each triangle in blocks of two by two pixels. A scene of many
//! small triangles pays for both. Where the device can tell a fragment its triangle, these objects
//! draw last in the depth prepass and note object and triangle per pixel instead. A pass over the
//! screen then fills the same thin G-buffer from the notes, once per pixel.
//!
//! A material takes slopes (`dpdx`, `dpdy`, `fwidth`), which a pass over the screen cannot get from
//! the pixels beside it: those may show something else. So `source` writes three copies of the code
//! of a material. Two of them run for the neighbours on the plane of the same triangle and keep
//! what a slope is taken of. The third takes the slopes from that. They are the values that the
//! rasterizer's blocks give, and cost little, since the compiler drops the rest of the first two.

use crate::gpu::{CompileRecord, buf, module_timed, raster_with_constants_timed, tex};
use std::collections::BTreeMap;
use wgpu::{self as w, naga};

pub(crate) const FORMAT: w::TextureFormat = w::TextureFormat::Rg32Uint;
/// Sorts the pixels of the screen by material, so that each only runs its own.
const SORT: w::TextureFormat = w::TextureFormat::Depth32Float;
/// Bits of a note that tell the object. Those above tell the material, and the last whether the
/// object is a `plain_model`. Match notes.wgsl.
const OBJECT_BITS: u32 = 22;
/// What the last bit adds to the number of a material.
pub(crate) const PLAIN: u32 = 1 << (31 - OBJECT_BITS);
/// Marks an object that a cut draws. Match notes.wgsl.
pub(crate) const CUT: u32 = 1 << 31;
/// More slopes than this would hold too many values at once. No material of ours comes near.
const MAX_SLOPES: usize = 48;

#[cfg(test)]
thread_local! {
    /// Lets a test draw a picture the ordinary way.
    pub(crate) static OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// Whether the device can note triangles and fill the G-buffer from that. Not on Vulkan: with an
/// NVIDIA driver, a normal that a material makes from slopes came out wrong there, though every
/// slope was right. `gpu_geometry_that_draws_once_looks_the_same` shows it.
pub(crate) fn served(d: &w::Device) -> bool {
    let limits = d.limits();
    d.adapter_info().backend != w::Backend::Vulkan
        && d.features().contains(w::Features::PRIMITIVE_INDEX)
        && limits.max_storage_buffers_per_shader_stage >= 16
        && limits.max_color_attachment_bytes_per_sample >= 36
}
/// Whether notes can tell all of these objects and materials apart.
pub(crate) fn fits(objects: usize, masters: impl IntoIterator<Item = u32>) -> bool {
    objects < (1 << OBJECT_BITS) - 1 && masters.into_iter().all(|m| m < PLAIN)
}

fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}
/// The source with every comment blanked, at the same places.
fn without_comments(src: &str) -> Vec<u8> {
    let mut out = src.as_bytes().to_vec();
    let mut i = 0;
    while i + 1 < out.len() {
        if out[i] == b'/' && out[i + 1] == b'/' {
            while i < out.len() && out[i] != b'\n' {
                out[i] = b' ';
                i += 1;
            }
        } else if out[i] == b'/' && out[i + 1] == b'*' {
            let mut depth = 0;
            while i < out.len() {
                let two = [out[i], out.get(i + 1).copied().unwrap_or(0)];
                let step = match &two {
                    b"/*" => {
                        depth += 1;
                        2
                    }
                    b"*/" => {
                        depth -= 1;
                        2
                    }
                    _ => 1,
                };
                for c in out.iter_mut().skip(i).take(step) {
                    if *c != b'\n' {
                        *c = b' ';
                    }
                }
                i += step;
                if depth == 0 {
                    break;
                }
            }
        } else {
            i += 1;
        }
    }
    out
}
/// The place after the bracket that closes the one at `open`.
fn closed(code: &[u8], open: usize) -> Option<usize> {
    let (a, b) = match code[open] {
        b'(' => (b'(', b')'),
        b'{' => (b'{', b'}'),
        _ => return None,
    };
    let mut depth = 0;
    for (i, &c) in code.iter().enumerate().skip(open) {
        if c == a {
            depth += 1;
        } else if c == b {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Along {
    X,
    Y,
    Both,
}
/// Something in a function that depends on the pixels beside it.
#[derive(Clone, Debug)]
enum Site {
    /// The slope of the text in `of`, which has this many lanes.
    Slope { along: Along, lanes: usize, of: std::ops::Range<usize> },
    /// A call of another such function: its place in the list, and whether it takes arguments.
    Call { callee: usize, bare: bool },
}
struct Function {
    name: String,
    /// Between its brackets, then what it returns with the arrow, then between its braces.
    takes: std::ops::Range<usize>,
    gives: std::ops::Range<usize>,
    body: std::ops::Range<usize>,
    /// In the order of the text, with where each starts and ends. A slope of a slope holds the inner one.
    sites: Vec<(std::ops::Range<usize>, Site)>,
}

/// Which of the three copies.
#[derive(Clone, Copy, PartialEq)]
enum Copy {
    KeepX,
    KeepY,
    Noted,
}
impl Copy {
    fn tail(self) -> &'static str {
        match self {
            Copy::KeepX => "_x",
            Copy::KeepY => "_y",
            Copy::Noted => "_noted",
        }
    }
}

struct Writer<'a> {
    src: &'a str,
    list: Vec<Function>,
    /// How many slopes a call of each function takes, by its place in the list.
    weight: Vec<usize>,
}
impl Writer<'_> {
    fn weigh(&mut self, i: usize) -> usize {
        if self.weight[i] == 0 {
            let sum = (0..self.list[i].sites.len())
                .map(|k| match self.list[i].sites[k].1 {
                    Site::Slope { .. } => 1,
                    Site::Call { callee, .. } => self.weigh(callee),
                })
                .sum();
            self.weight[i] = sum;
        }
        self.weight[i]
    }
    /// Copy a stretch of the text of a function. `next` counts the slopes before it, and goes on
    /// alike in all copies.
    fn put(&self, f: &Function, part: std::ops::Range<usize>, copy: Copy, next: &mut usize, out: &mut String) {
        let mut at = part.start;
        for (place, site) in &f.sites {
            if place.start < at || place.start >= part.end {
                continue;
            }
            out.push_str(&self.src[at..place.start]);
            match site {
                Site::Call { callee, bare } => {
                    let (name, comma) = (&self.list[*callee].name, if *bare { "" } else { "," });
                    out.push_str(&format!("{name}{}(oe_at+{next}u{comma}", copy.tail()));
                    *next += self.weight[*callee];
                    at = place.end;
                }
                Site::Slope { along, lanes, of } => {
                    let call = match (copy, along) {
                        (Copy::KeepX, Along::X | Along::Both) => "note_keep_x",
                        (Copy::KeepY, Along::Y | Along::Both) => "note_keep_y",
                        (Copy::KeepX | Copy::KeepY, _) => "note_skip",
                        (Copy::Noted, Along::X) => "note_dx",
                        (Copy::Noted, Along::Y) => "note_dy",
                        (Copy::Noted, Along::Both) => "note_width",
                    };
                    out.push_str(&format!("{call}{lanes}(oe_at+{next}u,"));
                    *next += 1;
                    self.put(f, of.clone(), copy, next, out);
                    out.push(')');
                    at = place.end;
                }
            }
        }
        out.push_str(&self.src[at..part.end]);
    }
}

/// See custom_gbuf.wgsl.
const NOT_PLAIN: &str = "const PLAIN:bool=false;";
/// Where the first two copies of `told_surface` may stop.
const SPOKEN: &str = "/*OE_MATERIAL_HAS_SPOKEN*/";

/// The program of one material that writes notes and fills the thin G-buffer from them. `linked`
/// is its ordinary program. `tiles` says whether that asks for tiles of virtual materials.
pub(crate) fn source(linked: &str, tiles: bool) -> Result<String, String> {
    let mut src = linked.to_owned();
    // The vertex stage becomes functions that the screen pass can call too.
    for name in ["visual", "visual_depth"] {
        let head = format!("@vertex fn {name}(@location(6) inst:u32,@builtin(vertex_index) corner:u32)");
        if src.matches(&head).count() != 1 {
            return Err(format!("the program has no vertex stage {name}"));
        }
        src = src.replace(&head, &format!("fn {name}(inst:u32,corner:u32)"));
    }
    // Pipelines of it may say that they only ever see such models.
    if src.matches(NOT_PLAIN).count() != 1 {
        return Err("the program does not say whether its models are plain".into());
    }
    src = src.replace(NOT_PLAIN, "override PLAIN:bool=false;");
    let copies = copies(&src)?;
    let (fields, out) = if tiles {
        ("@location(2) tiles:u32,", "out.tiles=virtual_request_grad_local(v,by.dx,by.dy,by.ds,by.dt,by.ldx,by.ldy);")
    } else {
        ("", "")
    };
    let own = include_str!("shaders/notes.wgsl").replace("/*OE_NOTE_FIELDS*/", fields).replace("/*OE_NOTE_OUT*/", out);
    Ok(["enable primitive_index;", &src, &own, &copies].join("\n"))
}

fn copies(src: &str) -> Result<String, String> {
    let module = naga::front::wgsl::parse_str(src).map_err(|e| e.emit_to_string(src))?;
    let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::empty(), naga::valid::Capabilities::all());
    let info = validator.validate(&module).map_err(|e| e.emit_to_string(src))?;
    let code = without_comments(src);

    // Every function with its place in the text and the slopes it takes itself.
    let mut all: Vec<Function> = Vec::new();
    let mut calls: Vec<std::collections::BTreeSet<String>> = Vec::new();
    for (handle, function) in module.functions.iter() {
        let Some(name) = function.name.clone() else { continue };
        let head = format!("fn {name}");
        let found = src.match_indices(&head).map(|(i, _)| i).find(|&i| {
            code[i..].starts_with(head.as_bytes()) && !code.get(i + head.len()).copied().is_some_and(word) && (i == 0 || !word(code[i - 1]))
        });
        let Some(start) = found else { continue };
        let open = start + code[start..].iter().position(|&c| c == b'(').ok_or("a function without brackets")?;
        let shut = closed(&code, open).ok_or("a function without an end")?;
        let brace = shut + code[shut..].iter().position(|&c| c == b'{').ok_or("a function without a body")?;
        let end = closed(&code, brace).ok_or("a function without an end")?;
        let mut sites = vec![];
        for (h, e) in function.expressions.iter() {
            let naga::Expression::Derivative { axis, expr, .. } = e else { continue };
            let place = function.expressions.get_span(h).to_range().ok_or("a slope without a place")?;
            let lanes = match info[handle][*expr].ty.inner_with(&module.types) {
                naga::TypeInner::Scalar(_) => 1,
                naga::TypeInner::Vector { size, .. } => *size as usize,
                _ => return Err(format!("{name} takes a slope of neither a number nor a vector")),
            };
            let open = place.start + code[place.start..].iter().position(|&c| c == b'(').ok_or("a slope without brackets")?;
            let shut = closed(&code, open).ok_or("a slope without an end")?;
            let along = match axis {
                naga::DerivativeAxis::X => Along::X,
                naga::DerivativeAxis::Y => Along::Y,
                naga::DerivativeAxis::Width => Along::Both,
            };
            sites.push((place.start..shut, Site::Slope { along, lanes, of: open + 1..shut - 1 }));
        }
        let mut names = std::collections::BTreeSet::new();
        let mut i = brace;
        while i < end {
            if word(code[i]) && (i == 0 || !word(code[i - 1])) {
                let stop = i + code[i..end].iter().position(|&c| !word(c)).unwrap_or(end - i);
                names.insert(src[i..stop].to_owned());
                i = stop;
            } else {
                i += 1;
            }
        }
        all.push(Function { name, takes: open + 1..shut - 1, gives: shut..brace, body: brace + 1..end - 1, sites });
        calls.push(names);
    }

    // Those that `told_surface` reaches, and of them those that take a slope themselves or below.
    let by_name: std::collections::BTreeMap<&str, usize> = all.iter().enumerate().map(|(i, f)| (f.name.as_str(), i)).collect();
    let told = *by_name.get("told_surface").ok_or("the program tells no surface")?;
    // The material has spoken there. What follows belongs to the last copy alone.
    let spoken = src[all[told].body.clone()].find(SPOKEN).ok_or("told_surface does not say where the material has spoken")? + all[told].body.start;
    let mut reached = vec![false; all.len()];
    let mut open = vec![told];
    while let Some(i) = open.pop() {
        if !std::mem::replace(&mut reached[i], true) {
            open.extend(calls[i].iter().filter_map(|n| by_name.get(n.as_str())));
        }
    }
    let mut slopes: Vec<bool> = (0..all.len()).map(|i| i == told || reached[i] && !all[i].sites.is_empty()).collect();
    loop {
        let more: Vec<usize> = (0..all.len())
            .filter(|&i| reached[i] && !slopes[i] && calls[i].iter().any(|n| by_name.get(n.as_str()).is_some_and(|&k| slopes[k])))
            .collect();
        if more.is_empty() {
            break;
        }
        more.into_iter().for_each(|i| slopes[i] = true);
    }
    // Where each calls another of them.
    for i in (0..all.len()).filter(|&i| slopes[i]) {
        let body = all[i].body.clone();
        let mut found = vec![];
        for k in (0..all.len()).filter(|&k| slopes[k]) {
            let name = all[k].name.as_bytes();
            let mut at = body.start;
            while let Some(p) = code[at..body.end].windows(name.len()).position(|w| w == name) {
                let start = at + p;
                let end = start + name.len();
                at = end;
                if word(code[start - 1]) || word(code[end]) {
                    continue;
                }
                let Some(open) = code[end..body.end].iter().position(|c| !c.is_ascii_whitespace()).map(|p| p + end).filter(|&p| code[p] == b'(') else { continue };
                let shut = closed(&code, open).ok_or("a call without an end")?;
                let bare = code[open + 1..shut - 1].iter().all(u8::is_ascii_whitespace);
                found.push((start..open + 1, Site::Call { callee: k, bare }));
            }
        }
        all[i].sites.extend(found);
        all[i].sites.sort_by_key(|s| (s.0.start, std::cmp::Reverse(s.0.end)));
    }

    let count = all.len();
    let mut writer = Writer { src, list: all, weight: vec![0; count] };
    let total = writer.weigh(told);
    if total > MAX_SLOPES {
        return Err(format!("a material that takes {total} slopes"));
    }
    for i in (0..count).filter(|&i| slopes[i]) {
        writer.weigh(i);
    }
    let room = total.max(1);
    let mut out = format!("var<private> note_side:vec2f;\nvar<private> note_at_x:array<vec4f,{room}>;\nvar<private> note_at_y:array<vec4f,{room}>;\n");
    for lanes in 1..=4 {
        let (t, pad, get) = [("f32", ",0.,0.,0.", ".x"), ("vec2f", ",0.,0.", ".xy"), ("vec3f", ",0.", ".xyz"), ("vec4f", "", "")][lanes - 1];
        for (axis, lane) in [("x", "x"), ("y", "y")] {
            out.push_str(&format!("fn note_keep_{axis}{lanes}(at:u32,v:{t})->{t}{{note_at_{axis}[at]=vec4f(v{pad});return {t}();}}\n"));
            out.push_str(&format!("fn note_d{axis}{lanes}(at:u32,v:{t})->{t}{{return (note_at_{axis}[at]{get}-v)*note_side.{lane};}}\n"));
        }
        out.push_str(&format!("fn note_skip{lanes}(at:u32,v:{t})->{t}{{return {t}();}}\n"));
        out.push_str(&format!("fn note_width{lanes}(at:u32,v:{t})->{t}{{return abs(note_at_x[at]{get}-v)+abs(note_at_y[at]{get}-v);}}\n"));
    }
    for copy in [Copy::KeepX, Copy::KeepY, Copy::Noted] {
        for i in (0..count).filter(|&i| slopes[i]) {
            let f = &writer.list[i];
            let short = i == told && copy != Copy::Noted;
            let takes = &src[f.takes.clone()];
            let comma = if takes.trim().is_empty() { "" } else { "," };
            out.push_str(&format!("fn {}{}(oe_at:u32{comma}{takes}){}{{", f.name, copy.tail(), if short { "" } else { &src[f.gives.clone()] }));
            let mut next = 0;
            let body = f.body.start..if short { spoken } else { f.body.end };
            writer.put(f, body, copy, &mut next, &mut out);
            out.push_str("}\n");
        }
    }
    Ok(out)
}

/// What draws one material in this way: `note` along with the depth, and `fill` over the screen.
pub(crate) struct Programs {
    /// For what draws first, and for what turns out to be in sight after that.
    pub note: [w::RenderPipeline; 2],
    /// For any model, and for a `plain_model`.
    pub fill: [w::RenderPipeline; 2],
}
impl Programs {
    pub fn new(d: &w::Device, linked: &str, tiles: bool) -> Result<(Self, [CompileRecord; 3]), String> {
        let (module, a) = module_timed(d, "geometry drawn once", source(linked, tiles)?);
        let start = crate::timestamp();
        let note = [0., f64::from(1u32 << 31)].map(|late| raster_with_constants_timed(d, &module, "visual_note", Some("note"), &[FORMAT], true, &[("LATE", late)]).0);
        let b = CompileRecord { elapsed_ms: (crate::timestamp() - start).max(0.), dxil: Default::default() };
        let start = crate::timestamp();
        let stages = ["screen_note", "custom_gbuf_noted"];
        let fill = [("surface from notes", false), ("surface of plain models from notes", true)]
            .map(|(label, plain)| over_screen(d, label, &module, stages, tiles, Some(plain)));
        let c = CompileRecord { elapsed_ms: (crate::timestamp() - start).max(0.), dxil: Default::default() };
        Ok((Self { note, fill }, [a, b, c]))
    }
}

/// The attachments of the pass over the screen: the thin G-buffer, and the tiles that virtual
/// materials want.
fn formats(tiles: bool) -> Vec<w::TextureFormat> {
    let mut list = crate::custom_gbuf::CUSTOM_GBUF_FORMATS.to_vec();
    if tiles {
        list.push(w::TextureFormat::R32Uint);
    }
    list
}
/// A pipeline over the screen. One that `fills` runs where the sorted depth is its own, and says
/// whether it does so for plain models only. Without that it only sorts.
fn over_screen(
    d: &w::Device,
    label: &str,
    module: &w::ShaderModule,
    [vertex, fragment]: [&str; 2],
    tiles: bool,
    fills: Option<bool>,
) -> w::RenderPipeline {
    let constants: &[(&str, f64)] = if fills == Some(true) { &[("PLAIN", 1.)] } else { &[] };
    let compilation_options = w::PipelineCompilationOptions { constants, ..Default::default() };
    let fills = fills.is_some();
    let targets: Vec<_> = formats(tiles).into_iter().filter(|_| fills).map(|format| Some(format.into())).collect();
    d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: w::VertexState { module, entry_point: Some(vertex), compilation_options: compilation_options.clone(), buffers: &[] },
        primitive: Default::default(),
        depth_stencil: Some(w::DepthStencilState {
            format: SORT,
            depth_write_enabled: Some(!fills),
            depth_compare: Some(if fills { w::CompareFunction::Equal } else { w::CompareFunction::Always }),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(w::FragmentState { module, entry_point: Some(fragment), compilation_options, targets: &targets }),
        multiview_mask: None,
        cache: None,
    })
}

const SORTER: &str = "
@group(0) @binding(0) var notes:texture_2d<u32>;
@vertex fn screen(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(vec2f(f32((i<<1u)&2u),f32(i&2u))*2.-1.,0.,1.);
}
@fragment fn sort_notes(@builtin(position) at:vec4f)->@builtin(frag_depth) f32{
    return f32(textureLoad(notes,vec2i(at.xy),0).x>>22u)/1024.;
}
";
/// What sorts the pixels of the screen by material. It has a pass of its own: in the one that shades
/// them, a card that works tile by tile would wait in every tile until the depth is written.
pub(crate) fn sorter(d: &w::Device) -> w::RenderPipeline {
    let (module, _) = module_timed(d, "notes by material", SORTER.into());
    over_screen(d, "notes by material", &module, ["screen", "sort_notes"], false, None)
}

/// The notes of one view, and what reads them.
pub(crate) struct View {
    size: (u32, u32),
    pub notes: w::TextureView,
    pub sort: w::TextureView,
    pub sorted: w::BindGroup,
    /// Per material.
    pub groups: BTreeMap<u32, [w::BindGroup; 2]>,
    /// What the groups were made of.
    depth: w::TextureView,
    parts: [w::Buffer; 4],
    generation: u64,
    /// Stands in for a cut in a world without clusters.
    none: w::Buffer,
    pub bytes: usize,
}
impl View {
    fn new(d: &w::Device, size: (u32, u32), depth: &w::TextureView, sorter: &w::RenderPipeline) -> Self {
        let make = |label, format, usage| {
            d.create_texture(&w::TextureDescriptor {
                label: Some(label),
                size: w::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format,
                usage: w::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&Default::default())
        };
        let notes = make("triangle of each pixel", FORMAT, w::TextureUsages::TEXTURE_BINDING);
        let sort = make("material of each pixel", SORT, w::TextureUsages::empty());
        let sorted = crate::gpu::group(d, sorter, &[tex(0, &notes)]);
        let none = crate::gpu::empty(d, "no cut", w::BufferUsages::STORAGE, 32);
        let parts = std::array::from_fn(|_| none.clone());
        let bytes = size.0 as usize * size.1 as usize * 12;
        Self { size, notes, sort, sorted, groups: BTreeMap::new(), depth: depth.clone(), parts, generation: 0, none, bytes }
    }
    /// Make what a view needs, or keep what still fits. `own` are where the triangles of objects
    /// start and the indices of whole pieces, `cut` the indices and draws of the first cut.
    #[allow(clippy::too_many_arguments)]
    pub fn fit<'a>(
        held: &mut Option<Self>,
        d: &w::Device,
        size: (u32, u32),
        depth: &w::TextureView,
        sorter: &w::RenderPipeline,
        own: [&w::Buffer; 2],
        cut: Option<(&w::Buffer, &w::Buffer)>,
        generation: u64,
        masters: impl Iterator<Item = (u32, &'a Programs)>,
    ) {
        if held.as_ref().is_none_or(|v| v.size != size || v.depth != *depth) {
            *held = Some(Self::new(d, size, depth, sorter));
        }
        let v = held.as_mut().unwrap();
        let parts = [own[0].clone(), own[1].clone(), cut.map_or(&v.none, |c| c.0).clone(), cut.map_or(&v.none, |c| c.1).clone()];
        if v.generation != generation || v.parts != parts {
            v.groups.clear();
            (v.parts, v.generation) = (parts, generation);
        }
        for (master, programs) in masters {
            v.groups.entry(master).or_insert_with(|| {
                programs.fill.each_ref().map(|fill| {
                    d.create_bind_group(&w::BindGroupDescriptor {
                        label: Some("notes"),
                        layout: &fill.get_bind_group_layout(1),
                        entries: &[tex(0, &v.notes), tex(1, &v.depth), buf(2, &v.parts[0]), buf(3, &v.parts[1]), buf(4, &v.parts[2]), buf(5, &v.parts[3])],
                    })
                })
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "
fn told_surface(v:vec4f,by:f32)->f32{
    /* fn wide(x) is not one */
    let a=paint(v.xy)+wide(v.xyz);
    /*OE_MATERIAL_HAS_SPOKEN*/
    return a+flat();
}
fn wide(p:vec3f)->f32{ // fwidth(p) in a comment
    return length(fwidth(p*vec3f(1.,2.,(3.))))+soft(p.x);}
fn soft(x:f32)->f32{return dpdx(x)+dpdyFine(x*2.);}
fn paint(uv:vec2f)->f32{return soft(uv.x)+soft(uv.y)+plain(uv.x);}
fn plain(x:f32)->f32{return x*x;}
fn flat()->f32{return dpdx(gone);}
var<private> gone:f32;
fn unused(x:f32)->f32{return dpdx(x);}
";

    #[test]
    fn copies_keep_what_a_slope_is_taken_of_and_number_every_slope() {
        let out = copies(HOST).unwrap();
        // soft has two slopes, so paint has four, wide one and two, flat one.
        assert!(out.contains("note_at_x:array<vec4f,8>"), "{out}");
        assert!(out.contains("fn paint_noted(oe_at:u32,uv:vec2f)->f32{return soft_noted(oe_at+0u,uv.x)+soft_noted(oe_at+2u,uv.y)+plain(uv.x);}"), "{out}");
        assert!(out.contains("fn soft_x(oe_at:u32,x:f32)->f32{return note_keep_x1(oe_at+0u,x)+note_skip1(oe_at+1u,x*2.);}"), "{out}");
        assert!(out.contains("fn soft_y(oe_at:u32,x:f32)->f32{return note_skip1(oe_at+0u,x)+note_keep_y1(oe_at+1u,x*2.);}"), "{out}");
        assert!(out.contains("length(note_width3(oe_at+0u,p*vec3f(1.,2.,(3.))))+soft_noted(oe_at+1u,p.x)"), "{out}");
        assert!(out.contains("fn flat_noted(oe_at:u32)->f32{return note_dx1(oe_at+0u,gone);}"), "{out}");
        // The first copies stop where the material has spoken, the last goes on.
        assert!(out.contains("a+flat_noted(oe_at+7u)") && !out.contains("a+flat_x"), "{out}");
        assert!(!out.contains("unused") && !out.contains("plain_"), "{out}");
        naga::front::wgsl::parse_str(&format!("{HOST}{out}")).map_err(|e| e.emit_to_string(HOST)).unwrap();
    }

    #[test]
    fn an_inner_slope_keeps_its_number() {
        let host = "fn told_surface(x:f32)->f32{let a=dpdx(x+dpdy(x))+dpdy(x);/*OE_MATERIAL_HAS_SPOKEN*/return a;}";
        let out = copies(host).unwrap();
        assert!(out.contains("let a=note_dx1(oe_at+0u,x+note_dy1(oe_at+1u,x))+note_dy1(oe_at+2u,x);"), "{out}");
        assert!(out.contains("let a=note_keep_x1(oe_at+0u,x+note_skip1(oe_at+1u,x))+note_skip1(oe_at+2u,x);}"), "{out}");
    }

    /// wgpu ends the renderer's thread over a program that it accepts but cannot write for Vulkan.
    #[test]
    fn the_program_can_be_written_for_vulkan() {
        use crate::gpu::shader_source::{CUSTOM_GBUF, link_custom_gbuf, live_shader_tests::link_detail_and_virtual};
        use naga::back::{pipeline_constants::process_overrides, spv};
        let host = world::graphics::deformation::link(link_detail_and_virtual(CUSTOM_GBUF, true, true, false));
        let src = source(&link_custom_gbuf(&host, false), false).unwrap();
        let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
        let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
        let info = validator.validate(&module).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
        for entry in &module.entry_points {
            let stage = Some((entry.stage, entry.name.as_str()));
            let (module, info) = process_overrides(&module, &info, stage, &Default::default()).unwrap();
            let pipeline = spv::PipelineOptions { shader_stage: entry.stage, entry_point: entry.name.clone() };
            spv::write_vec(&module, &info, &Default::default(), Some(&pipeline)).unwrap_or_else(|e| panic!("{}: {e}", entry.name));
        }
    }
}
