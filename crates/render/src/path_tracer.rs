//! Path-traced pictures of the committed frame. An offline renderer for
//! stills and film: the real-time picture that players see never uses it.
//!
//! A caller arms it, draws the frame as usual, starts a job from what that
//! draw committed, runs steps until enough samples are in, then draws the
//! same frame once more with the traced colours in place of the shaded ones.
//! That last draw does everything a real-time frame does after shading, so
//! exposure, grading, bloom, installed post passes and the interface match.
//! See docs/path-tracer.md.
//!
//! Only the feature `path-tracer` compiles this into a player, and no game has
//! it. The tests below always run, because they notice when the renderer's own
//! shaders change under it.
use super::*;
use scene::{Chunk, Eye, List, Prop};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use wgpu::BufferUsages as Usage;

#[path = "path_tracer/scene.rs"]
pub(crate) mod scene;
#[path = "path_tracer/slopes.rs"]
mod slopes;
#[path = "path_tracer/volumes.rs"]
mod volumes;
#[path = "path_tracer/bake.rs"]
mod bake;
use volumes::Volumes;

/// Buffers that describe the surface in the middle of each pixel, by the number
/// that `pt_view` in path_trace.wgsl knows them by.
const VIEWS: &[(&str, u32)] = &[
    ("sight", 1),
    ("albedo", 2),
    ("material", 3),
    ("normals", 4),
    ("uv", 30),
    ("position", 31),
    ("geomNormals", 32),
    ("backfaces", 33),
    ("matcap", 34),
    ("tangents", 35),
    ("bitangents", 36),
    ("tangentSign", 37),
];
/// Parts of the light, which add up to `color`: the picture before the noise
/// filter and everything that is drawn over it.
const LIGHT: [&str; 3] = ["direct", "indirect", "emission"];

/// Milliseconds of tracing between two waits. Everything else on the
/// machine gets the GPU at least this often.
const JOB_MS: f64 = 50.;
/// No submission shall take longer. Windows resets a card after two seconds.
const LONG_MS: f64 = 200.;
/// Bits of `custom_mat.z`: the material cuts holes, and moves vertices.
const CUTS: u32 = 2;
const MOVES: u32 = 16;

#[derive(Deserialize, serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(crate) struct Options {
    /// Paths a pixel, at most.
    samples: u32,
    /// Times a path may scatter after the surface the camera sees.
    bounces: u32,
    /// Seconds of tracing after which the picture is finished as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    time_limit: Option<f64>,
    /// Stop once the picture's relative noise is below this.
    #[serde(skip_serializing_if = "Option::is_none")]
    noise: Option<f64>,
    /// The brightest a bounce sample may be. Absent, nothing is clamped.
    #[serde(skip_serializing_if = "Option::is_none")]
    clamp: Option<f32>,
    seed: u32,
    /// Whether the camera sees the shapes of area lamps.
    show_lamps: bool,
    /// Take out what noise is left with the filter in path_clean.wgsl.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    denoise: bool,
    /// Places in the picture, from 0 to 1 across and down, whose light the
    /// report should hold as numbers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    points: Vec<[f32; 2]>,
    /// Buffers to keep beside the picture: names of `LIGHT` and `VIEWS`, or `color`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    passes: Vec<String>,
    /// The first sample's number, for a film frame in several parts.
    #[serde(skip_serializing_if = "is_zero")]
    offset: u32,
    /// A film lens: pupil radius and focus distance in metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    lens: Option<[f32; 2]>,
}
fn is_zero(n: &u32) -> bool {
    *n == 0
}
impl Default for Options {
    fn default() -> Self {
        Self { samples: 256, bounces: 8, time_limit: None, noise: None, clamp: None, seed: 0, show_lamps: false, denoise: false, points: vec![], passes: vec![], offset: 0, lens: None }
    }
}
impl Options {
    /// Whether the light is kept in its parts too.
    fn parts(&self) -> bool {
        self.passes.iter().any(|p| LIGHT.contains(&p.as_str()))
    }
    /// Pictures of four floats that the sums take: the picture, what the noise
    /// filter keeps, and the parts of the light or one view after another.
    fn blocks(&self) -> u64 {
        let own = if self.parts() { 3 } else { u64::from(!self.passes.is_empty()) };
        if self.denoise { 3 + own } else { 1 + own }
    }
    fn check(&self) -> Result<(), String> {
        if !(1..=65536).contains(&self.samples) {
            return Err("pathTrace samples must be 1 to 65536".into());
        }
        if self.bounces > 64 {
            return Err("pathTrace bounces must be 0 to 64".into());
        }
        if self.time_limit.is_some_and(|v| !(v > 0. && v <= 86400.)) {
            return Err("pathTrace timeLimit must be above 0 and at most 86400 seconds".into());
        }
        if self.noise.is_some_and(|v| !(v > 0. && v < 1.)) {
            return Err("pathTrace noise must be between 0 and 1".into());
        }
        if self.clamp.is_some_and(|v| !(v > 0. && v.is_finite())) {
            return Err("pathTrace clamp must be above 0".into());
        }
        if self.denoise && self.samples < 8 {
            return Err("pathTrace denoise needs at least 8 samples, in a film for each moment of a frame".into());
        }
        if self.lens.is_some_and(|[r, focus]| !(r >= 0. && r.is_finite() && focus > 0. && focus.is_finite())) {
            return Err("pathTrace lens needs a radius and a focus distance in metres".into());
        }
        if let Some(p) = self.passes.iter().find(|p| p.as_str() != "color" && !LIGHT.contains(&p.as_str()) && !VIEWS.iter().any(|(v, _)| v == p)) {
            return Err(format!("the path tracer has no buffer {p}"));
        }
        if self.points.len() > 128 || self.points.iter().flatten().any(|v| !(0. ..=1.).contains(v)) {
            return Err("pathTrace points are at most 128 pairs from 0 to 1".into());
        }
        Ok(())
    }
}

/// `PathRun` in path_surface.wgsl, before its table.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Run {
    size: [u32; 4],
    sample: [u32; 4],
    places: [u32; 4],
    limits: [f32; 4],
    world: [f32; 4],
}

struct Kernels {
    key: String,
    /// The trace reads the parameters of the project's own materials.
    params: bool,
    /// Materials that ask for a screen derivative which stays at zero.
    level: Vec<String>,
    models: w::ComputePipeline,
    /// The same for each material that moves vertices, by its number, and
    /// whether it reads parameters. Built when a frame first shows one.
    movers: RefCell<BTreeMap<u32, (w::ComputePipeline, bool)>>,
    props: w::ComputePipeline,
    /// Streamed ground, and what stands on it.
    field: [w::ComputePipeline; 2],
    /// Surfaces that plugins give.
    given: w::ComputePipeline,
    /// The shader that traces and what a bake adds to it, compiled when each
    /// is first used.
    code: String,
    trace: OnceCell<w::ComputePipeline>,
    bake: OnceCell<w::ComputePipeline>,
    air: OnceCell<w::ComputePipeline>,
    mirror: OnceCell<w::ComputePipeline>,
    noise: w::ComputePipeline,
    picture: RenderPipeline,
    resolve: RenderPipeline,
    /// The noise filter's two steps, once a picture asks for it.
    clean: OnceCell<[w::ComputePipeline; 2]>,
    table: Vec<[f32; 2]>,
    /// Milliseconds that each step of making these took.
    steps: Value,
}
/// main.wgsl's vertex stages as plain functions, and its camera direction as
/// the ray's. Every text must be found once: a changed renderer fails here,
/// not in a picture.
fn retarget(forward: &str, edits: &[(&str, &str)]) -> Result<String, String> {
    let mut code = forward.to_owned();
    for (from, to) in edits {
        if code.matches(from).count() != 1 {
            return Err(format!("the path tracer no longer matches main.wgsl at `{from}`"));
        }
        code = code.replace(from, to);
    }
    Ok(code)
}
pub(crate) fn capture_source(forward: &str) -> Result<String, String> {
    let code = retarget(
        forward,
        &[
            (
                "@vertex fn visual(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->Varying{",
                "fn visual(inst:u32,corner:u32)->Varying{",
            ),
            ("@vertex fn scenery(v:Vertex,obj:Object)->Varying{", "fn scenery(v:Vertex,obj:Object)->Varying{"),
        ],
    )?;
    Ok([code.as_str(), include_str!("shaders/path_capture.wgsl")].join("\n"))
}
/// The shader that traces, and the material hooks in it whose screen
/// derivatives could not be given.
pub(crate) fn trace_source(forward: &str, rtt: bool, project: Option<&world::Project>, plugins: &[(String, String)]) -> Result<(String, Vec<String>), String> {
    let code = retarget(
        forward,
        &[(
            "let dir=v.p-f.eye.xyz;let dist=length(dir);let V=-dir/max(.001,dist);",
            "let dist=pt_eye.w;let V=pt_eye.xyz;",
        )],
    )?;
    let picture = if rtt {
        "if slot>=RTT_FIRST&&slot<RTT_END&&(f.rtt.y&(1u<<(slot-RTT_FIRST)))!=0u{
            glow=v.dye.xyz*textureSampleGrad(rtt_targets,rtt_sampler,clamp(v.uv,vec2f(0.),vec2f(1.)),i32(slot-RTT_FIRST),q.ds,q.dt).rgb;
        }"
    } else {
        ""
    };
    let surface = include_str!("shaders/path_surface.wgsl").replace("/*PT_PICTURE*/", picture);
    let part = |source: &'static str, end: &str| {
        source.split_once(end).map(|(head, _)| head).ok_or_else(|| format!("the path tracer no longer finds `{end}`"))
    };
    let air = part(include_str!("shaders/air.wgsl"), "// Local sources scatter")?;
    let ground = part(include_str!("shaders/far_field.wgsl"), "// ---- End of what is shared ----")?;
    let (_, ground) = ground.split_once("// ---- Shared with the path tracer").ok_or("the path tracer no longer finds the streamed ground")?;
    let ground = ground.split_once('\n').map_or("", |(_, code)| code);
    let code = [&code, ground, &surface, air, include_str!("shaders/path_media.wgsl"), &volumes::source(plugins), include_str!("shaders/path_dry.wgsl"), include_str!("shaders/surface_views.wgsl"), include_str!("shaders/path_trace.wgsl")].join("\n");
    let Some(project) = project.filter(|p| own_materials(p)) else { return Ok(slopes::give(&code)) };
    // Every material of the project in one kernel, picked by its number: a
    // path can meet any of them. A cut-out answers where the raster discards.
    let code = world::materials::apply_custom_materials(project, &code)
        .replace("/*PT_CUSTOM_OPEN*/", "if row.custom.x!=0u{let own=pt_own_open(at_tri,bary,d,width,coverage);if own<0.{return vec3f(1.);}if row.data.y>.5{opacity=own;}}");
    let at = code.find("fn pt_masked(").ok_or("the path tracer lost its cut-out test")?;
    let (head, tail) = code.split_at(at);
    if tail.matches("{ discard; }").count() != 1 {
        return Err("the path tracer no longer finds the cut-out of a custom material".into());
    }
    Ok(slopes::give(&[head, &tail.replace("{ discard; }", "{ return true; }"), include_str!("shaders/path_custom.wgsl")].concat()))
}
/// Whether surfaces of this project run WGSL of their own.
fn own_materials(p: &world::Project) -> bool {
    world::materials::has_programmable_materials(p)
}
/// Whether those read the parameter table.
fn own_params(p: &world::Project) -> bool {
    own_materials(p)
        && p.materials.keys().any(|id| {
            world::materials::compile_master_shader(p, id).is_ok_and(|m| m.bindings.surface_uses_params || m.bindings.mask_uses_params)
        })
}
pub(crate) fn show_source() -> String {
    include_str!("shaders/path_show.wgsl").to_owned()
}

impl Kernels {
    fn new(r: &Renderer, key: String, project: &world::Project, plugins: &[(String, String)]) -> Result<Self, String> {
        let d = &r.device;
        let p = &r.program;
        let mut steps = serde_json::Map::new();
        let mut last = super::super::timestamp();
        let mut lap = |name: &str| {
            let now = super::super::timestamp();
            steps.insert(name.into(), json!(now - last));
            last = now;
        };
        let forward = r.path_forward();
        let capture = shader(d, "path tracer capture", &capture_source(&forward)?, true);
        lap("captureShaderMs");
        let (code, level) = trace_source(&forward, p.rtt, Some(project), plugins)?;
        lap("traceTextMs");
        let numbers = world::materials::master_indices(project);
        let owner = |hook: &String| {
            let (kind, number) = hook.rsplit_once('_').unwrap_or_default();
            let number = number.parse::<u32>().unwrap_or(u32::MAX);
            match (kind, p.graph.spec.as_ref()) {
                ("custom_surface", Some(spec)) => spec.materials.get(number as usize).map(|m| m.id.clone()),
                _ => numbers.iter().find(|&(_, &n)| n == number).map(|(id, _)| id.to_string()),
            }
        };
        let mut level: Vec<String> = level.iter().filter_map(owner).collect();
        level.dedup();
        let show = shader(d, "path tracer picture", &show_source(), false);
        let screen = |entry: &'static str, writes: w::ColorWrites| {
            d.create_render_pipeline(&w::RenderPipelineDescriptor {
                label: Some(entry),
                layout: None,
                vertex: w::VertexState { module: &show, entry_point: Some("fullscreen"), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(w::FragmentState {
                    module: &show,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(w::ColorTargetState { format: HDR, blend: None, write_mask: writes })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let models = cs(d, &capture, "capture_models");
        let props = cs(d, &capture, "capture_props");
        let field = [cs(d, &capture, "capture_ground"), cs(d, &capture, "capture_copies")];
        lap("capturePipelinesMs");
        let table = scene::lobe_table();
        lap("tableMs");
        Ok(Self {
            key,
            steps: Value::Object(steps),
            params: own_params(project),
            level,
            movers: Default::default(),
            models,
            props,
            field,
            given: cs(d, &capture, "capture_given"),
            code,
            trace: Default::default(),
            bake: Default::default(),
            air: Default::default(),
            mirror: Default::default(),
            noise: cs(d, &show, "path_noise"),
            // The distance that the frame keeps in alpha stays: particles read it.
            picture: screen("path_picture", w::ColorWrites::RED | w::ColorWrites::GREEN | w::ColorWrites::BLUE),
            resolve: screen("path_resolve", w::ColorWrites::ALL),
            clean: Default::default(),
            table,
        })
    }
    /// The pipeline that traces pictures.
    fn trace(&self, d: &Device) -> &w::ComputePipeline {
        self.trace.get_or_init(|| cs(d, &shader(d, "path tracer", &self.code, true), "path_trace"))
    }
    /// The pipeline that bakes surfaces, the air (`path_air`) or mirrors (`path_mirror`).
    fn baker(&self, d: &Device, entry: &str) -> &w::ComputePipeline {
        let slot = match entry {
            "path_air" => &self.air,
            "path_mirror" => &self.mirror,
            _ => &self.bake,
        };
        slot.get_or_init(|| cs(d, &shader(d, "light baker", &bake::bake_source(&self.code), true), entry))
    }
    /// The two steps of the noise filter.
    fn filter(&self, d: &Device) -> [w::ComputePipeline; 2] {
        let make = || {
            let code = shader(d, "path tracer noise filter", include_str!("shaders/path_clean.wgsl"), false);
            [cs(d, &code, "clean_ready"), cs(d, &code, "clean_picture")]
        };
        self.clean.get_or_init(make).clone()
    }
}

/// The bindings of main.wgsl that its material code reads from the path
/// tracer, before the optional detail, tiles and pictures.
#[cfg(test)]
const SCENE_BINDINGS: [u32; 13] = [0, 8, 9, 10, 11, 12, 22, 23, 28, 29, 45, 46, 47];

/// One picture being traced.
struct Job {
    options: Options,
    size: [u32; 2],
    /// Samples finished over the whole picture, and rows of the next one.
    samples: u32,
    row: u32,
    pace: Pace,
    traced_ms: f64,
    noise: Option<f64>,
    measured: u32,
    done: Option<&'static str>,
    /// The time limit passed inside a sample, which is the last one.
    late: bool,
    run: Run,
    uniform: Buffer,
    show: Buffer,
    mark: Buffer,
    noise_out: Buffer,
    groups: [BindGroup; 2],
    volumes: Option<BindGroup>,
    /// Plugins that are in the picture, so that none draws over it.
    drawn: Vec<&'static str>,
    noise_group: BindGroup,
    picture: BindGroup,
    clean: Option<Clean>,
    report: Value,
    _held: Vec<Buffer>,
}
impl Job {
    fn bind(&self, pass: &mut w::ComputePass<'_>) {
        pass.set_bind_group(0, &self.groups[0], &[]);
        pass.set_bind_group(1, &self.groups[1], &[]);
        if let Some(volumes) = &self.volumes {
            pass.set_bind_group(2, volumes, &[]);
        }
    }
}
/// What each strip of a picture costs. Rows of sky take next to nothing and
/// rows of glass under many lamps take long, so the time of the rows above says
/// nothing about those below: a driver resets the card when one submission
/// runs for about two seconds. A strip that was not traced yet goes alone, and
/// one that takes longer than LONG_MS is cut into more submissions each time.
/// A piece lasts as long as its slowest path, so cutting shortens a strip's
/// submissions but makes the whole strip slower. Most pictures need none.
///
/// What remains: nothing cuts a strip the first time. The dearest scene tried,
/// 400 balls of glass under 200 lamps, took 280 ms for one on an RTX 4090
/// Laptop GPU. One about seven times as dear could reach the two seconds in its
/// first sample. Strips of fewer pixels are the way out, at the price of speed.
struct Pace {
    rows: u32,
    /// Milliseconds, by strip.
    cost: Vec<Option<f64>>,
    /// Submissions for each strip.
    parts: Vec<u32>,
}
impl Pace {
    fn new([width, height]: [u32; 2]) -> Self {
        // Fewer pixels leave a large card idle while it waits for the slowest path.
        let rows = 65_536u32.div_ceil(width.max(1)).next_multiple_of(8);
        let strips = height.div_ceil(rows) as usize;
        Self { rows, cost: vec![None; strips], parts: vec![1; strips] }
    }
    /// How many strips from `strip` on take at most `room` milliseconds, and
    /// what they are expected to take. `None` for one that is not known.
    fn next(&self, strip: usize, room: f64) -> (usize, Option<f64>) {
        let mut sum = 0.;
        for (n, cost) in self.cost[strip..].iter().enumerate() {
            match cost {
                Some(ms) if sum + ms <= room => sum += ms,
                Some(ms) if n == 0 => return (1, Some(*ms)),
                None if n == 0 => return (1, None),
                _ => return (n, Some(sum)),
            }
        }
        (self.cost.len() - strip, Some(sum))
    }
    /// How many submissions the strips from `strip` on are cut into. One that
    /// was not traced yet starts with as many as the one above it.
    fn pieces(&self, width: u32, strip: usize, cost: Option<f64>) -> u32 {
        let like = if cost.is_none() { strip.saturating_sub(1) } else { strip };
        self.parts[like].min(width.div_ceil(8).max(1))
    }
    /// The strips in `bands` took `ms` together.
    fn learn(&mut self, bands: &[std::ops::Range<usize>], ms: f64) {
        if let [band] = bands
            && band.len() == 1
        {
            let had = self.pieces(u32::MAX, band.start, self.cost[band.start]);
            self.parts[band.start] = had.saturating_mul((ms / f64::from(had) / LONG_MS).ceil().max(1.) as u32);
        }
        let known: f64 = bands.iter().flat_map(|b| &self.cost[b.clone()]).map(|c| c.unwrap_or(1.)).sum();
        let mut seen = vec![false; self.cost.len()];
        for i in bands.iter().flat_map(|b| b.clone()) {
            // More than one sample of the picture may be among them.
            if !std::mem::replace(&mut seen[i], true) {
                self.cost[i] = Some((self.cost[i].unwrap_or(1.) * ms / known).max(1e-3));
            }
        }
    }
}
/// The noise filter of one picture.
struct Clean {
    uniform: Buffer,
    groups: [BindGroup; 2],
    picture: BindGroup,
    out: Buffer,
    finished: bool,
}
#[derive(Default)]
pub(super) struct Tracer {
    kernels: RefCell<Option<std::rc::Rc<Kernels>>>,
    job: RefCell<Option<Job>>,
    bake: RefCell<Option<bake::Bake>>,
    shown: Cell<bool>,
    stop: Cell<bool>,
}
impl Tracer {
    /// Whether this draw shows the traced picture.
    pub fn shown(&self) -> bool {
        self.shown.get()
    }
    /// Take the plugins that the traced picture shows out of what is drawn
    /// over it. `put_back` undoes it.
    pub fn set_aside(&self, plugins: &mut Vec<Box<dyn crate::plugin::RenderPluginInstance>>) -> Vec<(usize, Box<dyn crate::plugin::RenderPluginInstance>)> {
        match self.job.borrow().as_ref().filter(|_| self.shown()) {
            Some(job) => volumes::set_aside(plugins, &job.drawn),
            None => vec![],
        }
    }
    pub fn put_back(&self, plugins: &mut Vec<Box<dyn crate::plugin::RenderPluginInstance>>, aside: Vec<(usize, Box<dyn crate::plugin::RenderPluginInstance>)>) {
        volumes::restore(plugins, aside);
    }
    /// Lay the traced colours over the composed frame.
    pub fn draw(&self, pass: &mut w::RenderPass<'_>) {
        if let (Some(k), Some(job)) = (self.kernels.borrow().as_ref(), self.job.borrow().as_ref()) {
            pass.set_pipeline(&k.picture);
            pass.set_bind_group(0, job.clean.as_ref().map_or(&job.picture, |c| &c.picture), &[]);
            pass.draw(0..3, 0..1);
        }
    }
    /// Hand the finished colours on as they are. The real-time filters
    /// between samples and edges have nothing to do here.
    pub fn resolve(&self, d: &Device, e: &mut w::CommandEncoder, from: &w::TextureView, to: &w::TextureView) {
        if let Some(k) = self.kernels.borrow().as_ref() {
            let inputs = group(d, &k.resolve, &[tex(0, from)]);
            quad(e, "path-traced picture", &k.resolve, &inputs, to, None);
        }
    }
}

/// The triangles of one frame, by where their vertices lie.
struct Lists {
    /// By the number of the material that moves them, or 0.
    models: BTreeMap<u32, List>,
    fixed: List,
    props: Vec<Prop>,
    /// In the order of `Field::laid`.
    field: Vec<List>,
    total: u32,
}
/// A frame ready to be traced.
struct Scene {
    nodes: Buffer,
    triangles: Buffer,
    uniform: Buffer,
    mesh: Buffer,
    flat: u32,
    total: u32,
    world: [f32; 3],
    report: Value,
    /// For a bake: the triangles by where they came from, their corners, and
    /// their order in the leaves.
    models: BTreeMap<u32, List>,
    corners: Vec<f32>,
    order: Vec<u32>,
}
/// The triangle flags that a model's placement gives.
fn model_flags(g: &crate::visual::Gathered) -> u32 {
    let mut flags = if g.matrix.determinant() < 0. { scene::MIRROR } else { 0 };
    if g.casts {
        flags |= scene::SHADE;
    }
    if g.blend || g.opacity < 0.9999 || g.cutoff != 0. || g.object.custom_mat[2] & CUTS != 0 {
        flags |= scene::TEST;
    }
    flags |= match g.family {
        2 if g.weight > 0. => scene::GLASS,
        3 => scene::SKIN,
        4 | 6 => scene::LEAF,
        _ => 0,
    };
    flags
}
/// Procedural kinds of the older scenery whose normals do not follow the
/// face: grass, leaves and cards. Match `organic` in main.wgsl.
fn leafy(kind: u32) -> bool {
    matches!(kind, 2 | 3 | 11 | 22 | 23) || (29..64).contains(&kind)
}

impl Renderer {
    /// What this frame shows that a path-traced picture of it does not
    /// trace, in the order a reader would look for it.
    fn path_gaps(&self, kernels: &Kernels, volumes: &Volumes) -> Vec<Value> {
        let f = &self.frame;
        let r = &self.steady;
        let mut out = vec![];
        let mut add = |feature: &str, instead: &str| out.push(json!({"feature": feature, "instead": instead}));
        if f.cloud_ctrl[0] != 0 {
            add("volumetric clouds", "the clouds' shadows and their light on the scene are kept; the sky shows their low-resolution image");
        }
        if r.fx.marks() > 0 {
            add("ground marks", "laid over the picture by the real-time renderer");
        }
        if r.fx.airborne() {
            add("particles", "laid over the picture by the real-time renderer: no reflection, no shadow and no traced light");
        }
        for plugin in &self.native_plugins {
            use crate::plugin::RenderStage as At;
            if !volumes.shown.contains(&plugin.id()) && plugin.stages().iter().any(|s| matches!(s, At::SkyAndAtmosphere | At::Water | At::Translucent)) {
                add(&format!("what the plugin {} draws", plugin.id()), "laid over the picture by the real-time renderer: no reflection, no shadow and no traced light");
            }
        }
        for [feature, instead] in &volumes.left_out {
            add(feature, instead);
        }
        for id in &kernels.level {
            add(&format!("a screen derivative in the material {id}"), "taken as zero, because its type could not be read from the code");
        }
        if self.viewmodel_active {
            add("first-person viewmodel", "laid over the picture by the real-time renderer");
        }
        let trees = self.cells.pictured();
        if trees > 0 {
            add(&format!("{trees} distant trees that the real-time renderer draws as pictures"), "not drawn: the ground or the sky shows in their place");
        }
        out
    }

    /// The forward shader as this renderer links it, before any material of
    /// the project's own.
    fn path_forward(&self) -> String {
        let p = &self.program;
        // It follows light itself, and reads none that was baked.
        let signals = opaque::Demand { baked: false, ..p.signals };
        signals.link(graphics::forward(p.graph.spec.as_ref(), p.detail, p.signals.feedback, p.rtt))
    }
    fn path_kernels(&self, project: &world::Project, plugins: &[(String, String)]) -> Result<std::rc::Rc<Kernels>, String> {
        let p = &self.program;
        let own: Vec<_> = project.materials.keys().filter_map(|id| world::materials::master_shader_fingerprint(project, id)).collect();
        let key = format!("{own:?} {plugins:?} {} {} {} {}", p.detail, p.signals.feedback, p.rtt, p.graph.spec.as_ref().map_or(String::new(), world::fingerprint));
        let mut slot = self.path.kernels.borrow_mut();
        if slot.as_ref().is_none_or(|k| k.key != key) {
            *slot = Some(std::rc::Rc::new(Kernels::new(self, key, project, plugins)?));
        }
        Ok(slot.as_ref().unwrap().clone())
    }

    /// Every triangle of the frame, in the pose the frame draws it.
    fn path_lists(&self, eye: Eye, bake: bool) -> Lists {
        let world = &self.steady.world;
        let mut next = 0;
        let mut models = BTreeMap::<u32, List>::new();
        if let Some(v) = &world.visuals {
            for (i, g) in v.gathered().iter().enumerate().filter(|(_, g)| !bake || !g.moves) {
                let flags = model_flags(g);
                let [own, _, traits, _] = g.object.custom_mat;
                let models = models.entry(if traits & MOVES != 0 { own } else { 0 }).or_default();
                match (g.job, &v.cuts) {
                    (Some(job), Some(cuts)) => {
                        scene::cut(cuts, &world.manifest.visuals.hierarchy, job, g.matrix, eye, |first, count, page| models.put(first, count, page, i as u32, flags, &mut next))
                    }
                    _ => models.add(g.start, g.count, i as u32, flags, &mut next),
                }
            }
        }
        let (mut props, mut fixed) = (vec![], List::default());
        scene::scenery(world, eye, &mut props, &mut fixed, &mut next);
        let shows = self.cells.copies().map_or(&[][..], |c| c.1);
        let mut field = vec![];
        for part in self.cells.laid() {
            let mut list = List::default();
            match part.copies {
                None => list.add(0, part.count, 0, scene::SHADE, &mut next),
                Some(copies) => {
                    for (i, &(share, plant)) in copies.clone().zip(&shows[copies.start as usize..copies.end as usize]) {
                        let flags = scene::SHADE | if share < 0.999 { scene::TEST } else { 0 } | if plant { scene::LEAF } else { 0 };
                        list.add(0, part.count, i, flags, &mut next);
                    }
                }
            }
            field.push(list);
        }
        Lists { models, fixed, props, field, total: next }
    }

    /// One capture for each material that moves vertices, with its own code.
    fn path_movers(&self, k: &Kernels, project: &world::Project, wanted: impl Iterator<Item = u32>) -> Result<(), String> {
        let mut held = k.movers.borrow_mut();
        let numbers = world::materials::master_indices(project);
        for own in wanted.filter(|&n| n != 0) {
            if held.contains_key(&own) {
                continue;
            }
            let id = numbers.iter().find(|&(_, &n)| n == own).map(|(id, _)| id).ok_or("a material of this frame is not in the project")?;
            let m = world::materials::compile_master_shader(project, id)?;
            let source = m.apply_to_main(&capture_source(&self.path_forward())?);
            let module = shader(&self.device, "path tracer capture", &source, true);
            held.insert(own, (cs(&self.device, &module, "capture_models"), m.bindings.vertex_uses_params));
        }
        Ok(())
    }

    /// Everything that light can meet in the frame, ready to be traced. A
    /// bake leaves out what moves and takes every detail.
    async fn path_world(&self, kernels: &Kernels, volumes: &Volumes, project: &world::Project, bake: bool) -> JsResult<Scene> {
        let started = super::super::timestamp();
        let d = &self.device;
        let storage = d.limits().max_storage_buffer_binding_size as usize;
        let world = &self.steady.world;
        let film = self.film.is_some();
        let mut given = vec![];
        for (id, mesh) in &volumes.meshes {
            let count: Vec<u32> = bytemuck::pod_collect_to_vec(&self.copy_buffer(&mesh.count).await?);
            let count = count[0];
            if count > mesh.most {
                return Err(err(format!("the surface of the plugin {id} has {count} triangles and room for {}", mesh.most)));
            }
            given.push(count);
        }
        let given_total: u32 = given.iter().sum();
        // A scene that does not fit gives up detail evenly until it does.
        let own = if self.steady.decals.sticks() { scene::OWN_WORDS } else { 0 };
        let most = (storage / ((scene::TRIANGLE_WORDS + own) * 4) * 31 / 32).saturating_sub(given_total as usize);
        let mut eye = Eye {
            at: self.frame.eye.truncate(),
            px: self.frame.lens.x,
            near: self.frame.clip_planes.x.max(0.01),
            coarser: 1.,
            limit: (film || bake).then_some(0.),
        };
        let mut lists = self.path_lists(eye, bake);
        while lists.total as usize > most {
            if eye.coarser >= 1024. {
                return Err(err(format!(
                    "the scene has {} triangles at its coarsest and this device can trace {most}",
                    lists.total
                )));
            }
            if eye.limit == Some(0.) {
                eye.limit = None;
            }
            eye.coarser *= 1.5;
            lists = self.path_lists(eye, bake);
        }
        let Lists { models, fixed, props, field, mut total } = lists;
        let given: Vec<List> = given
            .iter()
            .map(|&count| {
                let mut list = List::default();
                list.add(0, count * 3, 0, scene::SHADE | scene::GLASS | scene::SOLID, &mut total);
                list
            })
            .collect();
        self.path_movers(kernels, project, models.keys().copied()).map_err(err)?;
        let gathered = world.visuals.as_ref().map_or(&[][..], |v| v.gathered());
        let rows = gathered.len();
        // The triangles, their corners in the actors' own space, the rows, the chunks.
        let corners = total as usize * scene::TRIANGLE_WORDS;
        let flat = corners + total as usize * own;
        let own = if own > 0 { corners as u32 } else { 0 };
        let points = empty(d, "path tracer corners", Usage::STORAGE | Usage::COPY_SRC, (total as usize * scene::POINT_WORDS * 4).max(16));
        let mut listed = flat + rows * scene::ROW_WORDS;
        let chunks = models.values().chain([&fixed]).chain(&field).chain(&given).map(|l| l.chunks.len()).sum::<usize>();
        let words = listed + chunks * scene::CHUNK_WORDS;
        let mesh = empty(d, "path tracer triangles", Usage::STORAGE | Usage::COPY_DST, (words * 4).max(16));
        // The path tracer's own frame: the next draw writes over the shared one.
        let mut frame = self.frame.clone();
        frame.rtt[0] = 0;
        let uniform = upload(d, "path tracer frame", Usage::UNIFORM, std::slice::from_ref(&*frame));

        let mut encoder = d.create_command_encoder(&Default::default());
        // Vertex buffers that no shader reads elsewhere are copied to be read here.
        let mut readable = |from: &Buffer| -> JsResult<Buffer> {
            if from.usage().contains(Usage::STORAGE) {
                return Ok(from.clone());
            }
            if from.size() as usize > storage {
                return Err(err("the scene's vertices are larger than this device can trace"));
            }
            let copy = empty(d, "path tracer vertices", Usage::STORAGE | Usage::COPY_DST, from.size() as usize);
            encoder.copy_buffer_to_buffer(from, 0, &copy, 0, from.size());
            Ok(copy)
        };
        let [east, above, south] = self.cells.world();
        let mut passes = vec![];
        let mut plan = |name: &'static str, pipeline: &w::ComputePipeline, list: &List, vertices: Option<Buffer>, indices: Option<&Buffer>, scene: &[w::BindGroupEntry<'_>], extra: Option<(u32, &Buffer)>| {
            let count = list.chunks.len() as u32;
            self.queue.write_buffer(&mesh, listed as u64 * 4, bytemuck::cast_slice(&list.chunks));
            let params = upload(d, name, Usage::UNIFORM, &[count, flat as u32, east.to_bits(), south.to_bits(), own, listed as u32, 0, 0]);
            listed += list.chunks.len() * scene::CHUNK_WORDS;
            let mut inputs = vec![buf(3, &points), buf(4, &mesh), buf(6, &params)];
            inputs.extend(vertices.as_ref().map(|b| buf(0, b)));
            inputs.extend(indices.map(|b| buf(1, b)));
            if let Some((slot, rows)) = extra {
                inputs.push(buf(slot, rows));
            }
            let own = d.create_bind_group(&w::BindGroupDescriptor { label: Some(name), layout: &pipeline.get_bind_group_layout(1), entries: &inputs });
            passes.push((pipeline.clone(), group(d, pipeline, scene), own, count));
        };
        if let Some(v) = world.visuals.as_ref().filter(|_| !models.is_empty()) {
            let instances = upload(d, "path tracer instances", Usage::STORAGE, &gathered.iter().map(|g| g.object).collect::<Vec<_>>());
            let movers = kernels.movers.borrow();
            for (own, list) in &models {
                let mut scene = vec![buf(0, &uniform), buf(14, &v.joints), buf(15, &instances), buf(26, &v.deltas), buf(60, &v.vertices)];
                let (pipeline, params) = movers.get(own).map_or((&kernels.models, false), |(p, params)| (p, *params));
                if params {
                    scene.push(buf(16, &self.steady.custom_materials.buffer));
                }
                plan("path tracer models", pipeline, list, None, Some(&v.indices), &scene, None);
            }
        }
        if !fixed.chunks.is_empty() {
            let rows = upload(d, "path tracer placements", Usage::STORAGE, &props);
            plan("path tracer scenery", &kernels.props, &fixed, Some(readable(&world.fixed)?), Some(&world.source), &[buf(0, &uniform)], Some((5, &rows)));
        }
        let [ground, copies] = &kernels.field;
        let rows = self.cells.copies().map(|c| c.0);
        for (part, list) in self.cells.laid().iter().zip(&field) {
            let vertices = Some(part.vertices.clone());
            match (&part.copies, rows) {
                (Some(_), Some(rows)) => plan("path tracer distant shapes", copies, list, vertices, Some(part.indices), &[buf(0, &uniform)], Some((7, rows))),
                _ => plan("path tracer ground", ground, list, vertices, Some(part.indices), &[], None),
            }
        }
        for ((_, mesh), list) in volumes.meshes.iter().zip(&given).filter(|(_, l)| !l.chunks.is_empty()) {
            plan("path tracer plugin surfaces", &kernels.given, list, Some(mesh.corners.clone()), None, &[], None);
        }
        for (pipeline, inputs, own, count) in &passes {
            let mut pass = encoder.begin_compute_pass(&w::ComputePassDescriptor { label: Some("path tracer capture"), timestamp_writes: None });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, inputs, &[]);
            pass.set_bind_group(1, own, &[]);
            pass.dispatch_workgroups((*count).min(65535), count.div_ceil(65535), 1);
        }
        self.queue.submit([encoder.finish()]);
        let corners: Vec<f32> = bytemuck::pod_collect_to_vec(&self.copy_buffer(&points).await?);
        points.destroy();
        let captured = super::super::timestamp();

        let mut flags = vec![0u32; total as usize];
        let mut glass = BTreeMap::<u32, Vec<u32>>::new();
        let spread = |list: &List, flags: &mut [u32], each: &mut dyn FnMut(u32, &Chunk, u32)| {
            for (chunk, &f) in list.chunks.iter().zip(&list.flags) {
                for i in chunk.out..chunk.out + chunk.triangles {
                    flags[i as usize] = f;
                    each(i, chunk, f);
                }
            }
        };
        for list in models.values() {
            spread(list, &mut flags, &mut |i, chunk, f| {
                if f & scene::GLASS != 0 {
                    glass.entry(chunk.placement).or_default().push(i);
                }
            });
        }
        for list in std::iter::once(&fixed).chain(&field).chain(&given) {
            spread(list, &mut flags, &mut |_, _, _| {});
        }
        for chunk in &fixed.chunks {
            for i in chunk.out..chunk.out + chunk.triangles {
                let kind = corners[i as usize * scene::POINT_WORDS + 9].to_bits() >> 16 & 255;
                let flag = &mut flags[i as usize];
                if !(29..64).contains(&kind) {
                    *flag &= !scene::TEST;
                }
                if leafy(kind) {
                    *flag |= scene::LEAF;
                }
            }
        }
        let field_triangles = field.iter().flat_map(|l| &l.chunks).map(|c| c.triangles).sum::<u32>();
        let solids = scene::mark_solids(&corners, &mut flags, glass.values());
        let mirrored = |i: &u32| gathered.get(*i as usize).is_some_and(|g| g.matrix.determinant() < 0.);
        let (panes, faces) = scene::mark_panes(&corners, &mut flags, glass.iter().map(|(i, list)| (list, mirrored(i))));
        let bodies = if bake {
            let mut whole = BTreeMap::<u32, Vec<u32>>::new();
            for list in models.values() {
                spread(list, &mut flags, &mut |i, chunk, f| {
                    if f & (scene::GLASS | scene::TEST | scene::LEAF) == 0 {
                        whole.entry(chunk.placement).or_default().push(i);
                    }
                });
            }
            scene::mark_bodies(&corners, &mut flags, whole.iter().map(|(i, list)| (list, mirrored(i))))
        } else {
            0
        };
        let (nodes, triangles) = scene::build(&corners, &flags, &panes);
        let mut gaps = self.path_gaps(kernels, volumes);
        let broken = scene::broken(&corners);
        if broken > 0 {
            gaps.push(json!({"feature": format!("{broken} triangles with a corner that is not a finite number"), "instead": "not drawn, and they cast no shadow: a fault in the model or in the engine"}));
        }
        let built = super::super::timestamp();
        let report = json!({
            "triangles": triangles.len(),
            "models": gathered.len(),
            "props": props.len() - 1,
            "groundTriangles": field_triangles,
            "pluginTriangles": given_total,
            "solidGlass": solids,
            "closedBodies": bodies,
            "paneTriangles": faces,
            "nodes": nodes.len(),
            "detailLimit": eye.coarser,
            "captureMs": captured - started,
            "hierarchyMs": built - captured,
            "notTraced": gaps,
        });
        let order = if bake { triangles.iter().map(|t| t.id).collect() } else { vec![] };
        Ok(Scene {
            nodes: upload(d, "path tracer hierarchy", Usage::STORAGE, &nodes),
            triangles: upload(d, "path tracer leaves", Usage::STORAGE, &triangles),
            uniform,
            mesh,
            flat: flat as u32,
            total,
            world: [east, above, south],
            report,
            models,
            corners: if bake { corners } else { vec![] },
            order,
        })
    }

    async fn path_build(&self, options: Options, project: &world::Project) -> JsResult<Job> {
        let started = super::super::timestamp();
        let d = &self.device;
        let ready = self.path.kernels.borrow().is_some();
        let volumes = Volumes::gather(&self.native_plugins, &crate::plugin::TraceCtx { device: d, queue: &self.queue }).map_err(err)?;
        let kernels = self.path_kernels(project, &volumes.code).map_err(err)?;
        let trace = kernels.trace(d);
        let compiled = super::super::timestamp();
        let film = self.film.is_some();
        let Scene { nodes, triangles, uniform, mesh, flat, total, world: [east, above, south], report, .. } = self.path_world(&kernels, &volumes, project, false).await?;
        let [width, height, _, _] = self.targets.dimensions();
        let picture_bytes = width as usize * height as usize * 16;
        let sums = empty(d, "path tracer sums", Usage::STORAGE | Usage::COPY_SRC, picture_bytes * options.blocks() as usize);
        let switches = u32::from(options.show_lamps) | u32::from(!film) << 1 | u32::from(options.denoise) << 2 | u32::from(options.parts()) << 3;
        let [radius, focus] = options.lens.unwrap_or_default();
        let run = Run {
            size: [width, height, 0, 0],
            sample: [options.offset, options.bounces, options.seed, total],
            places: [flat, switches, options.offset, 0],
            limits: [options.clamp.unwrap_or(0.), 1. / self.frame.lens.x, radius, focus],
            world: [east, above, south, 0.],
        };
        let mut params = bytemuck::bytes_of(&run).to_vec();
        params.extend_from_slice(bytemuck::cast_slice(&kernels.table));
        let params = upload(d, "path tracer run", Usage::UNIFORM | Usage::COPY_DST, &params);
        let own = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("path tracer"),
            layout: &trace.get_bind_group_layout(1),
            entries: &[buf(0, &nodes), buf(1, &triangles), buf(2, &mesh), buf(3, &sums), buf(4, &params)],
        });
        let shared = self.path_group(&kernels, trace, &uniform);
        let show = empty(d, "path tracer picture", Usage::UNIFORM | Usage::COPY_DST, 32);
        let noise_out = empty(d, "path tracer noise", Usage::STORAGE | Usage::COPY_SRC, width.div_ceil(16) as usize * height.div_ceil(16) as usize * 16);
        let clean = options.denoise.then(|| {
            let [ready, picture] = &kernels.filter(d);
            let uniform = empty(d, "path tracer noise filter", Usage::UNIFORM | Usage::COPY_DST, 32);
            let work = empty(d, "path tracer light over colour", Usage::STORAGE, picture_bytes * 2);
            let out = empty(d, "path tracer clean picture", Usage::STORAGE | Usage::COPY_SRC, picture_bytes);
            let whole: [u32; 8] = [width, height, 0, 0, 1f32.to_bits(), 1f32.to_bits(), 0, 0];
            let shown = upload(d, "path tracer clean picture", Usage::UNIFORM, &whole);
            Clean {
                groups: [
                    group(d, ready, &[buf(0, &uniform), buf(1, &sums), buf(2, &work)]),
                    group(d, picture, &[buf(0, &uniform), buf(1, &sums), buf(2, &work), buf(3, &out)]),
                ],
                picture: group(d, &kernels.picture, &[buf(1, &out), buf(2, &shown)]),
                uniform,
                out,
                finished: false,
            }
        });
        let bytes: u64 = [&mesh, &nodes, &triangles, &sums, &noise_out].iter().map(|b| b.size()).sum::<u64>() + if options.denoise { picture_bytes as u64 * 3 } else { 0 };
        let mut report = report;
        report["size"] = json!([width, height]);
        report["bytes"] = json!(bytes);
        report["setupMs"] = json!(compiled - started);
        if !ready {
            report["setup"] = kernels.steps.clone();
        }
        Ok(Job {
            size: [width, height],
            samples: 0,
            row: 0,
            pace: Pace::new([width, height]),
            traced_ms: 0.,
            noise: None,
            measured: 0,
            done: None,
            late: false,
            run,
            groups: [shared, own],
            volumes: volumes.group(d, trace),
            drawn: volumes.shown,
            noise_group: group(d, &kernels.noise, &[buf(1, &sums), buf(2, &show), buf(3, &noise_out)]),
            picture: group(d, &kernels.picture, &[buf(1, &sums), buf(2, &show)]),
            clean,
            uniform: params,
            show,
            mark: empty(d, "path tracer mark", Usage::COPY_SRC, 4),
            noise_out,
            options,
            report,
            _held: vec![uniform, mesh, nodes, triangles, sums],
        })
    }

    /// The scene as the material code reads it: main.wgsl's own bindings.
    fn path_group(&self, k: &Kernels, kernel: &w::ComputePipeline, uniform: &Buffer) -> BindGroup {
        let (d, p, r) = (&self.device, &self.program, &self.steady);
        let mut list = vec![buf(0, uniform)];
        list.extend(self.path_scene());
        if k.params {
            list.push(buf(16, &r.custom_materials.buffer));
        }
        if p.rtt {
            list.extend([tex(52, r.rtt.view()), sample(53, r.rtt.sampler())]);
        }
        // Detail and virtual tiles are bound as the forward pass binds them.
        if !p.detail && !p.signals.feedback {
            return group(d, kernel, &list);
        }
        if p.detail {
            let [small, large] = r.materials.detail_views();
            list.extend([tex(35, small), tex(36, large)]);
        }
        if p.signals.feedback {
            let (pages, cache) = r.materials.tiles.views();
            list.extend([buf(40, pages), tex(41, cache), buf(42, &r.materials.tiles.table), sample(43, &r.materials.tiles.sampler)]);
        }
        group(d, kernel, &list)
    }
    /// In the order of SCENE_BINDINGS after the frame itself.
    fn path_scene(&self) -> Vec<w::BindGroupEntry<'_>> {
        let (p, r) = (&self.program, &self.steady);
        let t = &r.transport;
        vec![
            tex(8, &r.noise),
            sample(9, &p.tile),
            tex(10, &r.materials.maps[0]),
            tex(11, &r.materials.maps[1]),
            buf(12, &r.materials.settings),
            tex(22, r.dome.reflection_view(r.clouds.sky_coupled())),
            sample(23, &p.tile),
            buf(28, &t.lights),
            buf(29, &t.cluster_words),
            tex(45, &r.local.profiles.view),
            buf(46, &r.local.tables),
            tex(47, r.clouds.shadow_view()),
        ]
    }

    /// Run samples for about `budget` milliseconds.
    async fn path_run(&self, job: &mut Job, budget: f64) -> JsResult<()> {
        let kernels = self.path.kernels.borrow().as_ref().cloned().ok_or_else(|| err("path tracer not started"))?;
        let begun = super::super::timestamp();
        let [width, height] = job.size;
        while job.done.is_none() && super::super::timestamp() - begun < budget && !self.path.stop.get() {
            // One submission is a band of rows of one sample, sized so that
            // a wait comes round about every JOB_MS.
            let tick = super::super::timestamp();
            let mut bands = vec![];
            let mut room = JOB_MS;
            while bands.len() < 16 && job.done.is_none() {
                let strip = (job.row / job.pace.rows) as usize;
                let (strips, cost) = job.pace.next(strip, room);
                let left = room - cost.unwrap_or(JOB_MS);
                if left < 0. && !bands.is_empty() {
                    break;
                }
                room = left;
                bands.push(strip..strip + strips);
                let rows = (height - job.row).min(strips as u32 * job.pace.rows).next_multiple_of(8);
                let pieces = job.pace.pieces(width, strip, cost);
                let groups = width.div_ceil(8);
                let wide = groups.div_ceil(pieces);
                job.run.sample[0] = job.options.offset + job.samples;
                for first in (0..groups).step_by(wide as usize) {
                    job.run.size = [width, height, job.row, rows | first << 16];
                    self.queue.write_buffer(&job.uniform, 0, bytemuck::bytes_of(&job.run));
                    let mut e = self.device.create_command_encoder(&Default::default());
                    {
                        let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor { label: Some("path tracer"), timestamp_writes: None });
                        pass.set_pipeline(kernels.trace(&self.device));
                        job.bind(&mut pass);
                        pass.dispatch_workgroups(wide.min(groups - first), rows.div_ceil(8), 1);
                    }
                    self.queue.submit([e.finish()]);
                    if pieces > 1 {
                        self.copy_buffer(&job.mark).await?;
                    }
                }
                job.row += rows;
                if job.row >= height {
                    job.row = 0;
                    job.samples += 1;
                    if job.late || job.samples >= job.options.samples {
                        job.done = Some(if job.late { "time" } else { "samples" });
                    }
                }
                if room <= 0. {
                    break;
                }
            }
            self.copy_buffer(&job.mark).await?;
            let ms = (super::super::timestamp() - tick).max(0.1);
            job.traced_ms += ms;
            job.pace.learn(&bands, ms);
            // Whole samples only: a limit never leaves half a picture behind.
            if job.done.is_none() && job.row == 0 {
                if job.options.time_limit.is_some_and(|s| job.traced_ms >= s * 1000.) {
                    job.done = Some("time");
                } else if job.options.noise.is_some() && job.samples >= 16 && job.samples >= job.measured + job.measured / 4 {
                    self.path_noise(job, &kernels).await?;
                    if job.noise.zip(job.options.noise).is_some_and(|(now, goal)| now <= goal) {
                        job.done = Some("noise");
                    }
                }
            } else if job.done.is_none() && job.samples > 0 && job.options.time_limit.is_some_and(|s| job.traced_ms >= s * 1000.) {
                // Finish the sample that is under way, then stop.
                job.late = true;
            }
        }
        if job.done.is_some() && job.measured != job.samples && job.samples > 1 {
            self.path_noise(job, &kernels).await?;
        }
        if job.done.is_some() && job.clean.as_ref().is_some_and(|c| !c.finished) {
            self.path_clean(job, &kernels).await?;
        }
        if job.done.is_some() && !job.options.points.is_empty() && job.report["points"].is_null() {
            self.path_points(job).await?;
        }
        Ok(())
    }
    /// Take the noise out of the finished samples, in bands of rows that
    /// leave the GPU to others as often as the samples do.
    async fn path_clean(&self, job: &mut Job, kernels: &Kernels) -> JsResult<()> {
        let begun = super::super::timestamp();
        let [width, height] = job.size;
        // A time limit may leave too few samples to tell light from noise.
        if job.samples < 8 {
            job.clean = None;
            job.report["denoiseSkipped"] = json!("fewer than 8 samples were finished");
            return Ok(());
        }
        let Some((clean, pipelines)) = job.clean.as_mut().zip(kernels.clean.get().cloned()) else { return Ok(()) };
        let second = job.samples / 2;
        let counts = [(job.samples - second) as f32, second as f32, job.samples as f32, 0.];
        // The second pass reads rows around its own, so the first is done with all before.
        let (mut row, mut rows, mut step) = (0, 8, 0);
        while !self.path.stop.get() {
            let tick = super::super::timestamp();
            self.queue.write_buffer(&clean.uniform, 0, bytemuck::cast_slice(&[width, height, row, rows]));
            self.queue.write_buffer(&clean.uniform, 16, bytemuck::cast_slice(&counts));
            let mut e = self.device.create_command_encoder(&Default::default());
            dispatch(&mut e, "path tracer noise filter", &pipelines[step], &clean.groups[step], width.div_ceil(8), rows.div_ceil(8), None);
            self.queue.submit([e.finish()]);
            self.copy_buffer(&job.mark).await?;
            row += rows;
            if row >= height {
                if step == 1 {
                    break;
                }
                (row, rows, step) = (0, 8, 1);
                continue;
            }
            let ms = (super::super::timestamp() - tick).max(0.1);
            rows = ((f64::from(rows) * JOB_MS / ms).min(f64::from(rows) * 2.) as u32).clamp(8, height).next_multiple_of(8);
        }
        clean.finished = true;
        job.report["denoiseMs"] = json!(super::super::timestamp() - begun);
        Ok(())
    }
    /// The average, over blocks of 16 pixels, of the root mean square error of
    /// a pixel's brightness relative to the block's.
    async fn path_noise(&self, job: &mut Job, kernels: &Kernels) -> JsResult<()> {
        self.path_scale(job);
        let [width, height] = job.size;
        let mut e = self.device.create_command_encoder(&Default::default());
        dispatch(&mut e, "path tracer noise", &kernels.noise, &job.noise_group, width.div_ceil(16), height.div_ceil(16), None);
        self.queue.submit([e.finish()]);
        let blocks: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(&self.copy_buffer(&job.noise_out).await?);
        let (light, pixels) = blocks.iter().fold((0f64, 0f64), |(a, b), v| (a + f64::from(v[1]), b + f64::from(v[2])));
        let floor = 0.05 * light / pixels.max(1.);
        let sum: f64 = blocks
            .iter()
            .map(|&v| {
                let [variance, light, pixels] = [v[0], v[1], v[2]].map(f64::from);
                (variance / pixels.max(1.)).sqrt() / (light / pixels.max(1.) + floor).max(1e-12)
            })
            .sum();
        job.noise = Some(sum / blocks.len().max(1) as f64);
        job.measured = job.samples;
        Ok(())
    }
    /// Linear light at the asked places: the mean of 5 by 5 pixels, and the
    /// standard error of its brightness.
    async fn path_points(&self, job: &mut Job) -> JsResult<()> {
        let sums: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(&self.copy_buffer(job._held.last().unwrap()).await?);
        let [width, height] = job.size.map(i64::from);
        let n = f64::from(job.samples);
        let rows: Vec<Value> = job
            .options
            .points
            .iter()
            .map(|&[u, v]| {
                let at = |x: f32, size: i64| (f64::from(x) * size as f64) as i64;
                let (mut rgb, mut spread, mut pixels) = ([0f64; 3], 0., 0.);
                for y in at(v, height) - 2..=at(v, height) + 2 {
                    for x in at(u, width) - 2..=at(u, width) + 2 {
                        if (0..width).contains(&x) && (0..height).contains(&y) {
                            let c = sums[(y * width + x) as usize].map(f64::from);
                            let mean = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]) / n;
                            (0..3).for_each(|k| rgb[k] += c[k] / n);
                            spread += (c[3] / n - mean * mean).max(0.) / (n - 1.).max(1.);
                            pixels += 1.;
                        }
                    }
                }
                let pixels = f64::max(pixels, 1.);
                json!({"uv": [u, v], "rgb": rgb.map(|c| c / pixels), "error": spread.sqrt() / pixels})
            })
            .collect();
        job.report["points"] = Value::Array(rows);
        Ok(())
    }
    fn path_scale(&self, job: &Job) {
        let n = job.samples.max(1) as f32;
        let [width, height] = job.size;
        self.queue.write_buffer(&job.show, 0, bytemuck::cast_slice(&[width, height, 0, 0]));
        self.queue.write_buffer(&job.show, 16, bytemuck::cast_slice(&[1. / n, n, 0., 0.]));
    }
    fn path_status(job: &Job) -> Value {
        let mut out = job.report.clone();
        let o = &job.options;
        out["samples"] = json!(job.samples);
        out["wanted"] = json!(o.samples);
        out["row"] = json!(job.row);
        out["bounces"] = json!(o.bounces);
        out["seed"] = json!(o.seed);
        out["clamp"] = json!(o.clamp);
        out["showLamps"] = json!(o.show_lamps);
        out["denoised"] = json!(job.clean.as_ref().is_some_and(|c| c.finished));
        out["noise"] = json!(job.noise);
        out["traceMs"] = json!(job.traced_ms);
        out["done"] = json!(job.done);
        out
    }
}

impl Renderer {
    /// Ask the next draw to note every model it holds, in view or not.
    pub fn path_arm(&mut self) {
        self.path.shown.set(false);
        self.cells.stand_all();
        if let Some(v) = &mut self.steady.world.visuals {
            v.gather();
        }
    }
    /// Start tracing the frame that the last draw committed. Returns what
    /// the picture is made of and what it leaves out, as JSON.
    pub async fn path_start(&self, game: &Game, options: &str) -> JsResult<String> {
        let options: Options = world::parse_json(options).map_err(err)?;
        options.check().map_err(err)?;
        if self.frames == 0 || self.last_tick != game.tick() || self.frame.settings[2] != 0 {
            return Err(err("a path-traced picture needs a drawn frame at the current tick"));
        }
        let [width, height, out_w, out_h] = self.targets.dimensions();
        if [width, height] != [out_w, out_h] || !self.ports.is_empty() {
            return Err(err("a path-traced picture needs one full view at scale 1"));
        }
        let (needs, most) = (width as u64 * height as u64 * 16 * options.blocks(), self.device.limits().max_storage_buffer_binding_size);
        if needs > most {
            let help = if !options.passes.is_empty() { "Take a smaller picture, or ask for the passes by themselves and without denoise" } else if options.denoise { "Take a smaller picture, or leave out denoise, which needs three times the memory" } else { "Take a smaller picture" };
            return Err(err(format!("a path-traced picture of {width}x{height} needs a buffer of {needs} bytes and this device allows {most}. {help}")));
        }
        if self.steady.world.visuals.as_ref().is_some_and(|v| !v.is_gathered()) {
            return Err(err("call path_arm before the draw that path_start traces"));
        }
        let mut slot = self.path.job.try_borrow_mut().map_err(|_| err("a path-traced picture is already under way"))?;
        self.path.stop.set(false);
        self.path.shown.set(false);
        *slot = None;
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let oom = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let job = self.path_build(options, &game.project).await;
        let a = oom.pop().await;
        let b = validation.pop().await;
        if let Some(e) = a.or(b) {
            return Err(err(e));
        }
        let job = job?;
        let report = Self::path_status(&job).to_string();
        *slot = Some(job);
        Ok(report)
    }
    /// Trace for about `ms` milliseconds and return the progress as JSON.
    /// `done` names the limit that finished the picture, or is null.
    pub async fn path_step(&self, ms: f64) -> JsResult<String> {
        let mut slot = self.path.job.try_borrow_mut().map_err(|_| err("a path-traced picture is already under way"))?;
        let job = slot.as_mut().ok_or_else(|| err("path tracer not started"))?;
        let ran = self.path_run(job, ms).await;
        let status = Self::path_status(job).to_string();
        if self.path.stop.get() {
            *slot = None;
            return Err(err("path-traced picture cancelled"));
        }
        ran?;
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        Ok(status)
    }
    /// Let the next draws show the traced picture in place of the shaded one.
    pub fn path_show(&self) -> JsResult<()> {
        let slot = self.path.job.try_borrow().map_err(|_| err("a path-traced picture is still under way"))?;
        let job = slot.as_ref().filter(|j| j.samples > 0).ok_or_else(|| err("no path-traced picture to show"))?;
        self.path_scale(job);
        self.path.shown.set(true);
        Ok(())
    }
    /// Cancel, or let go of a finished picture. A step under way ends with
    /// its current job.
    pub fn path_stop(&self) {
        self.path.shown.set(false);
        self.path.stop.set(true);
        if let Ok(mut slot) = self.path.job.try_borrow_mut() {
            *slot = None;
        }
    }
    /// The traced picture's linear light, RGB and one spare float a pixel.
    pub async fn path_pixels(&self) -> JsResult<Vec<f32>> {
        let (sums, samples, bytes) = {
            let slot = self.path.job.try_borrow().map_err(|_| err("a path-traced picture is still under way"))?;
            let job = slot.as_ref().filter(|j| j.samples > 0).ok_or_else(|| err("no path-traced picture to read"))?;
            let bytes = u64::from(job.size[0]) * u64::from(job.size[1]) * 16;
            match job.clean.as_ref().filter(|c| c.finished) {
                Some(c) => (c.out.clone(), 1., bytes),
                None => (job._held.last().unwrap().clone(), job.samples as f32, bytes),
            }
        };
        self.path_block(&sums, 0, bytes, samples).await
    }
    /// One picture of a buffer of many, over the samples in it.
    async fn path_block(&self, from: &Buffer, at: u64, bytes: u64, samples: f32) -> JsResult<Vec<f32>> {
        let staging = self.staging(bytes as usize);
        let mut e = self.device.create_command_encoder(&Default::default());
        e.copy_buffer_to_buffer(from, at * bytes, &staging, 0, bytes);
        self.queue.submit([e.finish()]);
        let mut out: Vec<f32> = bytemuck::pod_collect_to_vec(&mapped(&staging).await?);
        if samples != 1. {
            for v in out.chunks_exact_mut(4) {
                v[..3].iter_mut().for_each(|c| *c /= samples);
                v[3] = 1.;
            }
        }
        Ok(out)
    }
    /// A buffer that `passes` asked for: four little-endian floats a pixel, rows
    /// from the top.
    /// Light is the mean of the samples so far, before the noise filter. The
    /// rest is one ray through the middle of each pixel, without any lens, and
    /// zero where it meets nothing. Read the light first: a view writes over it.
    pub async fn path_pass(&self, name: &str) -> JsResult<Vec<u8>> {
        let slot = self.path.job.try_borrow().map_err(|_| err("a path-traced picture is still under way"))?;
        let job = slot.as_ref().ok_or_else(|| err("no path-traced picture to read"))?;
        if !job.options.passes.iter().any(|p| p == name) {
            return Err(err(format!("this picture was not asked for {name}")));
        }
        let sums = job._held.last().unwrap();
        let [width, height] = job.size;
        let bytes = u64::from(width) * u64::from(height) * 16;
        let first = if job.options.denoise { 3 } else { 1 };
        let light = if name == "color" { Some(0) } else { LIGHT.iter().position(|l| *l == name).map(|i| first + i as u64) };
        if let Some(block) = light {
            if job.samples == 0 {
                return Err(err("no path-traced light to read"));
            }
            let light = self.path_block(sums, block, bytes, job.samples as f32).await?;
            return Ok(bytemuck::cast_slice(&light).to_vec());
        }
        let view = VIEWS.iter().find(|(v, _)| *v == name).ok_or_else(|| err("unknown pass"))?.1;
        let kernels = self.path.kernels.borrow().as_ref().cloned().ok_or_else(|| err("path tracer not started"))?;
        let mut run = job.run;
        run.places[3] = view;
        for row in (0..height).step_by(256) {
            run.size = [width, height, row, (height - row).min(256)];
            self.queue.write_buffer(&job.uniform, 0, bytemuck::bytes_of(&run));
            let mut e = self.device.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor { label: Some("path tracer view"), timestamp_writes: None });
                pass.set_pipeline(kernels.trace(&self.device));
                job.bind(&mut pass);
                pass.dispatch_workgroups(width.div_ceil(8), run.size[3].div_ceil(8), 1);
            }
            self.queue.submit([e.finish()]);
            self.copy_buffer(&job.mark).await?;
        }
        Ok(bytemuck::cast_slice(&self.path_block(sums, first, bytes, 1.).await?).to_vec())
    }
}

#[cfg(test)]
#[path = "path_tracer/tests.rs"]
mod tests;
#[cfg(test)]
#[path = "path_tracer/decal_tests.rs"]
mod decal_tests;
#[cfg(test)]
#[path = "path_tracer/packed_tests.rs"]
mod packed_tests;
#[cfg(test)]
#[path = "path_tracer/volume_tests.rs"]
mod volume_tests;
