//! Compile a group of pipelines on several threads.
//!
//! The first launch of a game, or of an update with changed shaders, finds
//! nothing in the system's shader cache. Pipelines created one after another
//! then compile in sequence, for most of a minute on a busy machine. Drivers
//! compile on whichever thread asks, so `together` runs a constructor twice:
//! the first run only collects its pipelines and returns stand-ins, then every
//! pipeline compiles at once, and the second run receives the results. The
//! browser player does the same with asynchronous pipelines.
//!
//! A pipeline that fails is left out and created again in the second run, on
//! the calling thread, so its error reaches that thread's error scopes.
//! `try_together` instead stops at the first failure the group cannot do
//! without, and leaves behind the compiles still running: a slow compiler can
//! take minutes, and no compiler can be interrupted.
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};
use wgpu as w;

/// Aggregated DXIL disk-cache telemetry (populated on Windows D3D12; zeros elsewhere).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DxilStats {
    pub hits: u64,
    pub misses: u64,
    pub unsigned_skipped: u64,
    pub compile_ms: f64,
    pub read_ms: f64,
}

impl DxilStats {
    pub fn add(&mut self, other: Self) {
        self.hits = self.hits.saturating_add(other.hits);
        self.misses = self.misses.saturating_add(other.misses);
        self.unsigned_skipped = self.unsigned_skipped.saturating_add(other.unsigned_skipped);
        self.compile_ms += other.compile_ms;
        self.read_ms += other.read_ms;
    }
}

/// Compile timing & DXIL attribution for a single pipeline or shader module.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CompileRecord {
    pub elapsed_ms: f64,
    pub dxil: DxilStats,
}

impl CompileRecord {
    pub fn add(&mut self, other: Self) {
        self.elapsed_ms += other.elapsed_ms;
        self.dxil.add(other.dxil);
    }
}

#[cfg(windows)]
fn from_dxil_cache(stats: crate::dxil_cache::DxilStats) -> DxilStats {
    DxilStats {
        hits: stats.hits,
        misses: stats.misses,
        unsigned_skipped: stats.unsigned_skipped,
        compile_ms: stats.compile_ms(),
        read_ms: stats.read_ms(),
    }
}

/// Global DXIL disk-cache totals on Windows, or `None` on non-Windows targets.
pub fn dxil_global_stats() -> Option<DxilStats> {
    #[cfg(windows)]
    {
        Some(from_dxil_cache(crate::dxil_cache::global_stats()))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
type DxilSnapshot = crate::dxil_cache::DxilStats;
#[cfg(not(windows))]
type DxilSnapshot = ();

fn dxil_thread_snapshot() -> DxilSnapshot {
    #[cfg(windows)]
    {
        crate::dxil_cache::thread_snapshot()
    }
}

fn dxil_delta(before: DxilSnapshot, after: DxilSnapshot) -> DxilStats {
    #[cfg(windows)]
    {
        from_dxil_cache(crate::dxil_cache::stats_delta(before, after))
    }
    #[cfg(not(windows))]
    {
        let _ = (before, after);
        DxilStats::default()
    }
}

fn measure<T>(f: impl FnOnce() -> T) -> (T, CompileRecord) {
    let before = dxil_thread_snapshot();
    let start = Instant::now();
    let value = f();
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let dxil = dxil_delta(before, dxil_thread_snapshot());
    (value, CompileRecord { elapsed_ms, dxil })
}

/// How far a group is, for whoever waits for it.
#[derive(Default)]
pub struct Progress(Mutex<Counts>);
#[derive(Default)]
struct Counts {
    done: usize,
    /// The work that is over and all there is, by `weight`.
    share: [f32; 2],
    /// The recipes that have not come back, in the order they started.
    left: Vec<String>,
}
/// About how long a pipeline compiles, next to the others. Most take a tenth
/// of a second and are ready together. The few that light a surface take many
/// times as long, and a line that counted them alike would be nearly full from
/// the start.
fn weight(recipe: &str) -> f32 {
    let has = |names: &[&str]| names.iter().any(|n| recipe.contains(n));
    if has(&["surface", "transparent", "vis_resolve"]) {
        30.
    } else if has(&["compose_lit", "update_probes"]) {
        5.
    } else {
        1.
    }
}
impl Progress {
    /// How much of the work is over, from 0 to 1.
    pub fn share(&self) -> f32 {
        let [done, all] = self.0.lock().unwrap().share;
        done / all.max(1.)
    }
    /// Pipelines that are compiled, and all there are. Both are zero until the
    /// group is known.
    pub fn count(&self) -> (usize, usize) {
        let c = self.0.lock().unwrap();
        (c.done, c.done + c.left.len())
    }
    /// The first few that the graphics driver still has.
    pub fn waiting(&self) -> String {
        let c = self.0.lock().unwrap();
        let mut names: Vec<String> = c.left.iter().take(3).map(|n| n.chars().take(60).collect()).collect();
        if c.left.len() > names.len() {
            names.push(format!("{} more", c.left.len() - names.len()));
        }
        names.join(", ")
    }
    fn begin(&self, jobs: &[Job]) {
        *self.0.lock().unwrap() = Counts {
            done: 0,
            share: [0., jobs.iter().map(|j| weight(&j.key.1)).sum()],
            left: jobs.iter().map(|j| j.key.1.clone()).collect(),
        };
    }
    fn end(&self, recipe: &str) {
        let mut c = self.0.lock().unwrap();
        if let Some(i) = c.left.iter().position(|n| n == recipe) {
            c.left.remove(i);
            c.done += 1;
            c.share[0] += weight(recipe);
        }
    }
}

#[derive(Clone)]
pub enum Pipeline {
    Render(w::RenderPipeline),
    Compute(w::ComputePipeline),
}
/// The module, and everything else that tells two of its pipelines apart.
type Key = (w::ShaderModule, String);
type Make = Box<dyn FnOnce() -> Pipeline + Send>;
struct Job {
    key: Key,
    make: Make,
    /// The caller catches this pipeline's failure and has another way.
    optional: bool,
}

const RECENT_TIMING_CAP: usize = 64;

struct Batch {
    /// Modules by source, so that both runs name the same ones.
    modules: HashMap<String, w::ShaderModule>,
    /// Shader module compile timings recorded when created in this batch.
    module_timings: HashMap<w::ShaderModule, CompileRecord>,
    stand_ins: (w::RenderPipeline, w::ComputePipeline),
    jobs: Vec<Job>,
    /// How deep in `recoverable` the group itself runs.
    depth: u32,
    /// The compiled pipelines, once the first run is over.
    ready: Option<HashMap<Key, Pipeline>>,
    /// Per-pipeline compile timings (populated from workers and fallback compiles).
    pipeline_timings: HashMap<Key, CompileRecord>,
}
thread_local! {
    static BATCH: RefCell<Option<Batch>> = const { RefCell::new(None) };
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    static RECENT_MODULES: RefCell<VecDeque<(u64, CompileRecord)>> = const { RefCell::new(VecDeque::new()) };
    static RECENT_PIPELINES: RefCell<VecDeque<((u64, String), CompileRecord)>> = const { RefCell::new(VecDeque::new()) };
}

/// What tells a module from the others while it exists. The recent timings must
/// not hold a module itself: that keeps its device open, and the main thread's
/// lists go only after the graphics driver has shut down, which crashes there.
/// A later module with the same number replaces the entry as it is made.
fn identity(module: &w::ShaderModule) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(module)
}

fn record_recent_module(module: &w::ShaderModule, record: CompileRecord) {
    let module = identity(module);
    RECENT_MODULES.with_borrow_mut(|recent| {
        if let Some(entry) = recent.iter_mut().find(|(m, _)| *m == module) {
            entry.1 = record;
            return;
        }
        if recent.len() >= RECENT_TIMING_CAP {
            recent.pop_front();
        }
        recent.push_back((module, record));
    });
}

fn record_recent_pipeline((module, recipe): &Key, record: CompileRecord) {
    let key = (identity(module), recipe.clone());
    RECENT_PIPELINES.with_borrow_mut(|recent| {
        if let Some(entry) = recent.iter_mut().find(|(k, _)| *k == key) {
            entry.1 = record;
            return;
        }
        if recent.len() >= RECENT_TIMING_CAP {
            recent.pop_front();
        }
        recent.push_back((key, record));
    });
}

/// Recorded compile timing for a shader module created via [`module`] or [`module_timed`].
pub fn module_timing(module: &w::ShaderModule) -> CompileRecord {
    if let Some(record) = BATCH.with_borrow(|b| b.as_ref()?.module_timings.get(module).copied()) {
        return record;
    }
    let module = identity(module);
    RECENT_MODULES.with_borrow(|recent| recent.iter().rev().find(|(m, _)| *m == module).map(|(_, r)| *r).unwrap_or_default())
}

/// Recorded compile timing for a pipeline created via [`render`]/[`render_timed`] or [`compute`]/[`compute_timed`].
pub fn pipeline_timing(module: &w::ShaderModule, recipe: &str) -> CompileRecord {
    let key = (module.clone(), recipe.to_owned());
    let in_batch = BATCH.with_borrow(|b| {
        let batch = b.as_ref()?;
        if batch.ready.is_none() {
            return Some(CompileRecord::default());
        }
        Some(batch.pipeline_timings.get(&key).copied().unwrap_or_default())
    });
    if let Some(record) = in_batch {
        return record;
    }
    let key = (identity(module), key.1);
    RECENT_PIPELINES.with_borrow(|recent| recent.iter().rev().find(|(k, _)| *k == key).map(|(_, r)| *r).unwrap_or_default())
}

/// Run `f`, whose failed pipelines the caller catches and replaces.
pub fn recoverable<T>(f: impl FnOnce() -> T) -> T {
    DEPTH.set(DEPTH.get() + 1);
    let value = f();
    DEPTH.set(DEPTH.get() - 1);
    value
}

fn stand_ins(d: &w::Device) -> (w::RenderPipeline, w::ComputePipeline) {
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("stand-in"),
        source: w::ShaderSource::Wgsl("@vertex fn v()->@builtin(position) vec4f{return vec4f(0.);}\n@compute @workgroup_size(1) fn c(){}".into()),
    });
    let render = d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("stand-in"),
        layout: None,
        vertex: w::VertexState { module: &module, entry_point: Some("v"), compilation_options: Default::default(), buffers: &[] },
        primitive: Default::default(),
        depth_stencil: Some(w::DepthStencilState {
            format: crate::gpu::DEPTH,
            depth_write_enabled: Some(false),
            depth_compare: Some(w::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: None,
        multiview_mask: None,
        cache: None,
    });
    let compute = d.create_compute_pipeline(&w::ComputePipelineDescriptor {
        label: Some("stand-in"),
        layout: None,
        module: &module,
        entry_point: Some("c"),
        compilation_options: Default::default(),
        cache: None,
    });
    (render, compute)
}

/// Somebody is watching a loading screen until this thread is done. A macOS
/// thread otherwise compiles at default priority, behind any build that runs in
/// the background, and Metal's compiler process works at the caller's priority.
pub(crate) fn awaited() {
    #[cfg(target_os = "macos")]
    {
        const USER_INITIATED: u32 = 0x19;
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(class: u32, relative: i32) -> i32;
        }
        // Safety: it only changes how this thread is scheduled.
        unsafe { pthread_set_qos_class_self_np(USER_INITIATED, 0) };
    }
}
/// A group that compiles behind a running game, which leaves half of the
/// processor to the game unless the game is `awaited` until it is done. Once
/// `stop` is set, no further pipeline begins.
struct Behind {
    stop: Arc<AtomicBool>,
    awaited: bool,
}
fn compile(d: &w::Device, jobs: Vec<Job>, strict: bool, progress: &Progress, behind: Option<&Behind>) -> Result<(HashMap<Key, Pipeline>, HashMap<Key, CompileRecord>), String> {
    progress.begin(&jobs);
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let waited_for = behind.is_none_or(|b| b.awaited);
    let threads = if waited_for { cores } else { cores.div_ceil(2) }.min(jobs.len());
    let stop = behind.map(|b| b.stop.clone());
    let queue = Arc::new(Mutex::new(jobs.into_iter()));
    let (sender, results) = mpsc::channel();
    for _ in 0..threads {
        let (d, queue, sender, stop) = (d.clone(), queue.clone(), sender.clone(), stop.clone());
        // Shader translation recurses deeply in unoptimized builds.
        let worker = std::thread::Builder::new().name("pipelines".into()).stack_size(16 << 20);
        // Without a thread the second run creates what is left.
        let _ = worker.spawn(move || {
            if waited_for {
                awaited();
            }
            while !stop.as_ref().is_some_and(|s| s.load(Ordering::Relaxed)) {
                let Some(job) = queue.lock().unwrap().next() else { break };
                // Error scopes belong to a thread, so each job has its own.
                let ((pipeline, failure), record) = measure(|| crate::ray_query::caught(&d, job.make));
                if sender.send((job.key, job.optional, pipeline, failure, record)).is_err() {
                    break;
                }
            }
        });
    }
    drop(sender);
    let mut ready = HashMap::new();
    let mut timings = HashMap::new();
    for (key, optional, pipeline, failure, record) in results {
        progress.end(&key.1);
        match failure {
            None => {
                timings.insert(key.clone(), record);
                ready.insert(key, pipeline);
            }
            Some(reason) if strict && !optional => {
                queue.lock().unwrap().by_ref().for_each(drop);
                return Err(reason);
            }
            Some(_) => {}
        }
    }
    // The second run would create what is left.
    if stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
        return Err("the group is no longer wanted".into());
    }
    Ok((ready, timings))
}

fn run<T>(d: &w::Device, build: impl Fn() -> T, strict: bool, progress: &Progress, behind: Option<&Behind>) -> Result<T, String> {
    if BATCH.with_borrow(Option::is_some) {
        return Ok(build());
    }
    struct ClearBatch;
    impl Drop for ClearBatch {
        fn drop(&mut self) {
            BATCH.set(None);
        }
    }
    BATCH.set(Some(Batch {
        modules: HashMap::new(),
        module_timings: HashMap::new(),
        stand_ins: stand_ins(d),
        jobs: vec![],
        depth: DEPTH.get(),
        ready: None,
        pipeline_timings: HashMap::new(),
    }));
    let _clear = ClearBatch;
    drop(build());
    let jobs = BATCH.with_borrow_mut(|b| b.as_mut().map(|b| std::mem::take(&mut b.jobs))).unwrap_or_default();
    compile(d, jobs, strict, progress, behind).map(|(ready, timings)| {
        BATCH.with_borrow_mut(|b| {
            if let Some(b) = b {
                b.ready = Some(ready);
                b.pipeline_timings = timings;
            }
        });
        build()
    })
}
/// Run `build` with its pipelines compiled together. It runs twice, so it
/// must only create device objects, and must not read from the pipelines.
/// Inside another call it runs once, as part of that group.
pub fn together<T>(d: &w::Device, build: impl Fn() -> T) -> T {
    run(d, build, false, &Default::default(), None).unwrap_or_else(|_| unreachable!("only a strict group fails"))
}
/// `together` on a thread behind a running game, which can call it off. The
/// pipelines that have begun by then still finish.
pub(crate) fn together_behind<T>(d: &w::Device, stop: &Arc<AtomicBool>, awaited: bool, build: impl Fn() -> T) -> Option<T> {
    run(d, build, false, &Default::default(), Some(&Behind { stop: stop.clone(), awaited })).ok()
}
/// [`together`], also returning the wall-clock duration of the batch in milliseconds.
pub fn together_timed<T>(d: &w::Device, build: impl Fn() -> T) -> (T, f64) {
    let start = Instant::now();
    let value = together(d, build);
    (value, start.elapsed().as_secs_f64() * 1000.0)
}
/// `together`, stopping at the first pipeline that fails outside
/// `recoverable`. The error is the compiler's.
pub fn try_together<T>(d: &w::Device, progress: &Progress, build: impl Fn() -> T) -> Result<T, String> {
    run(d, build, true, progress, None)
}

fn source_for_device(code: &str) -> w::ShaderSource<'_> {
    // The native backend applies pipeline constants with Naga. Supply the
    // same representation used in author validation and avoid parsing twice.
    // Leave parser diagnostics to the device if the source is malformed.
    if code.contains("override")
        && let Ok(module) = world::override_emission::parse(code)
    {
        return w::ShaderSource::Naga(std::borrow::Cow::Owned(module));
    }
    w::ShaderSource::Wgsl(code.into())
}

/// A shader module and its compile timing, shared by both runs of a group.
pub fn module_timed(d: &w::Device, name: &str, code: String) -> (w::ShaderModule, CompileRecord) {
    let known = BATCH.with_borrow(|b| {
        let batch = b.as_ref()?;
        let module = batch.modules.get(&code)?.clone();
        let record = batch.module_timings.get(&module).copied().unwrap_or_default();
        Some((module, record))
    });
    if let Some(result) = known {
        return result;
    }
    let (made, record) = measure(|| d.create_shader_module(w::ShaderModuleDescriptor { label: Some(name), source: source_for_device(&code) }));
    BATCH.with_borrow_mut(|b| {
        if let Some(b) = b {
            b.modules.insert(code, made.clone());
            b.module_timings.insert(made.clone(), record);
        }
    });
    record_recent_module(&made, record);
    (made, record)
}

/// A shader module, shared by both runs of a group.
pub fn module(d: &w::Device, name: &str, code: String) -> w::ShaderModule {
    module_timed(d, name, code).0
}

fn get_timed(
    module: &w::ShaderModule,
    recipe: String,
    stand_in: impl Fn(&Batch) -> Pipeline,
    make: impl Fn() -> Pipeline + Clone + Send + 'static,
) -> (Pipeline, CompileRecord) {
    let key = (module.clone(), recipe);
    let held = BATCH.with_borrow_mut(|b| {
        let batch = b.as_mut()?;
        if let Some(ready) = &batch.ready {
            return ready.get(&key).cloned().map(|pipeline| {
                let record = batch.pipeline_timings.get(&key).copied().unwrap_or_default();
                (pipeline, record, true)
            });
        }
        // Nothing is created while the batch is borrowed.
        let optional = DEPTH.get() > batch.depth;
        let pipeline = stand_in(batch);
        batch.jobs.push(Job { key: key.clone(), make: Box::new(make.clone()), optional });
        Some((pipeline, CompileRecord::default(), false))
    });
    if let Some((pipeline, record, compiled)) = held {
        if compiled {
            record_recent_pipeline(&key, record);
        }
        return (pipeline, record);
    }
    let (pipeline, record) = measure(make);
    BATCH.with_borrow_mut(|b| {
        if let Some(batch) = b {
            batch.pipeline_timings.insert(key.clone(), record);
        }
    });
    record_recent_pipeline(&key, record);
    (pipeline, record)
}

/// A render pipeline and its compile timing. `recipe` tells it from the module's other pipelines.
pub fn render_timed(
    d: &w::Device,
    module: &w::ShaderModule,
    recipe: String,
    make: impl Fn(&w::Device, &w::ShaderModule) -> w::RenderPipeline + Clone + Send + 'static,
) -> (w::RenderPipeline, CompileRecord) {
    let (device, source) = (d.clone(), module.clone());
    match get_timed(module, recipe, |b| Pipeline::Render(b.stand_ins.0.clone()), move || Pipeline::Render(make(&device, &source))) {
        (Pipeline::Render(p), record) => (p, record),
        (Pipeline::Compute(_), _) => unreachable!("one recipe names one kind of pipeline"),
    }
}
/// A render pipeline. `recipe` tells it from the module's other pipelines.
pub fn render(d: &w::Device, module: &w::ShaderModule, recipe: String, make: impl Fn(&w::Device, &w::ShaderModule) -> w::RenderPipeline + Clone + Send + 'static) -> w::RenderPipeline {
    render_timed(d, module, recipe, make).0
}
/// A compute pipeline and its compile timing. `recipe` tells it from the module's other pipelines.
pub fn compute_timed(
    d: &w::Device,
    module: &w::ShaderModule,
    recipe: String,
    make: impl Fn(&w::Device, &w::ShaderModule) -> w::ComputePipeline + Clone + Send + 'static,
) -> (w::ComputePipeline, CompileRecord) {
    let (device, source) = (d.clone(), module.clone());
    match get_timed(module, recipe, |b| Pipeline::Compute(b.stand_ins.1.clone()), move || Pipeline::Compute(make(&device, &source))) {
        (Pipeline::Compute(p), record) => (p, record),
        (Pipeline::Render(_), _) => unreachable!("one recipe names one kind of pipeline"),
    }
}
/// A compute pipeline. `recipe` tells it from the module's other pipelines.
pub fn compute(d: &w::Device, module: &w::ShaderModule, recipe: String, make: impl Fn(&w::Device, &w::ShaderModule) -> w::ComputePipeline + Clone + Send + 'static) -> w::ComputePipeline {
    compute_timed(d, module, recipe, make).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicU32, Ordering},
    };

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(out) = f.as_mut().poll(&mut cx) {
                return out;
            }
            std::thread::yield_now();
        }
    }

    #[test]
    fn native_pipeline_specializes_a_folded_vector_without_re_emitting_its_operands() {
        let Some((d, _)) = crate::test_card::device() else { return };
        let code = r#"
            override weight: f32 = 0.4;
            @group(0) @binding(0) var<storage, read_write> result: array<f32>;
            @compute @workgroup_size(1) fn evaluate(@builtin(global_invocation_id) id: vec3u) {
                let foot = vec2f(0.5, 1.0 - 0.267);
                let q = foot + (vec2f(id.xy) - foot) * weight;
                let alpha = foot.y - q.y;
                result[id.x] = alpha;
            }
        "#;
        let (_, failure) = crate::ray_query::caught(&d, || {
            let shader = module(&d, "folded member", code.into());
            d.create_compute_pipeline(&w::ComputePipelineDescriptor {
                label: Some("folded member"),
                layout: None,
                module: &shader,
                entry_point: Some("evaluate"),
                compilation_options: w::PipelineCompilationOptions {
                    constants: &[("weight", 0.75)],
                    ..Default::default()
                },
                cache: None,
            })
        });
        assert_eq!(failure, None);
    }

    #[test]
    fn a_group_compiles_each_pipeline_once_and_returns_the_real_ones() {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let Some((d, _queue)) = crate::test_card::device() else { return };
        let runs = Cell::new(0);
        let code = "@compute @workgroup_size(1) fn a(){}\n@compute @workgroup_size(2) fn b(){}";
        let one = |module: &w::ShaderModule, entry: &'static str| {
            compute(&d, module, entry.into(), move |d, m| {
                MADE.fetch_add(1, Ordering::Relaxed);
                d.create_compute_pipeline(&w::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: None,
                    module: m,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
        };
        let good = || {
            runs.set(runs.get() + 1);
            let m = module(&d, "group", code.into());
            // A nested group joins this one.
            [one(&m, "a"), together(&d, || one(&m, "b"))]
        };
        let ([a, b], failure) = crate::ray_query::caught(&d, || together(&d, good));
        assert_eq!(failure, None);
        assert_eq!((runs.get(), MADE.swap(0, Ordering::Relaxed)), (2, 2));
        // Stand-ins of one kind are all the same pipeline.
        assert!(a != b);

        // A failure is made again here, where the caller's scope sees it.
        let bad = || one(&module(&d, "group", code.into()), "missing");
        let (_, failure) = crate::ray_query::caught(&d, || together(&d, bad));
        assert!(failure.is_some_and(|e| e.contains("missing")));
        assert_eq!(MADE.swap(0, Ordering::Relaxed), 2);
        // Somebody can follow the group, and learn what it still waits for.
        let progress = Progress::default();
        assert_eq!((progress.count(), progress.waiting()), ((0, 0), String::new()));
        assert_eq!(progress.share(), 0.);
        assert!(try_together(&d, &progress, good).is_ok());
        assert_eq!((progress.count(), progress.waiting()), ((2, 2), String::new()));
        assert_eq!(progress.share(), 1.);
        *progress.0.lock().unwrap() = Counts { done: 1, left: ["a", "b", "c", "d", "e"].map(String::from).into(), ..Default::default() };
        progress.end("b");
        assert_eq!((progress.count(), progress.waiting()), ((2, 6), "a, c, d, 1 more".into()));
        MADE.store(0, Ordering::Relaxed);
        // A strict group ends there instead, unless the caller can recover.
        assert!(try_together(&d, &Default::default(), bad).is_err_and(|e| e.contains("missing")));
        assert_eq!(MADE.swap(0, Ordering::Relaxed), 1);
        let kept = || crate::ray_query::caught(&d, bad).1;
        assert!(try_together(&d, &Default::default(), kept).unwrap().is_some_and(|e| e.contains("missing")));
        assert_eq!(MADE.swap(0, Ordering::Relaxed), 2);
        // Outside a group a pipeline is created at once.
        one(&module(&d, "alone", code.into()), "a");
        assert_eq!(MADE.load(Ordering::Relaxed), 1);
    }

    fn make_render(d: &w::Device, m: &w::ShaderModule, label: &str, entry: &str) -> w::RenderPipeline {
        d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some(label),
            layout: None,
            vertex: w::VertexState { module: m, entry_point: Some(entry), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: Some(w::DepthStencilState {
                format: crate::gpu::DEPTH,
                depth_write_enabled: Some(false),
                depth_compare: Some(w::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        })
    }

    fn make_compute(d: &w::Device, m: &w::ShaderModule, label: &str, entry: &str) -> w::ComputePipeline {
        d.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some(label),
            layout: None,
            module: m,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    }

    #[test]
    fn together_timed_reports_worker_thread_compile_and_module_timings_in_pass_two() {
        let Some((d, _queue)) = crate::test_card::device() else { return };
        let code = "@vertex fn v() -> @builtin(position) vec4f { return vec4f(0.); }\n@compute @workgroup_size(1) fn c() {}";
        let pass = Cell::new(0u32);
        let pass1_module = Cell::new(CompileRecord::default());
        let ((m, m_rec, _c, c_rec, _r, r_rec), wall_ms) = together_timed(&d, || {
            let current_pass = pass.get() + 1;
            pass.set(current_pass);
            let (m, m_rec) = module_timed(&d, "timed-batch", code.into());
            assert_eq!(module_timing(&m), m_rec);
            assert!(m_rec.elapsed_ms > 0.0, "shader module creation must record real duration");
            let (c, c_rec) = compute_timed(&d, &m, "slow-compute".into(), |d, m| {
                std::thread::sleep(std::time::Duration::from_millis(12));
                make_compute(d, m, "slow-compute", "c")
            });
            let (r, r_rec) = render_timed(&d, &m, "slow-render".into(), |d, m| {
                std::thread::sleep(std::time::Duration::from_millis(12));
                make_render(d, m, "slow-render", "v")
            });
            if current_pass == 1 {
                pass1_module.set(m_rec);
                assert_eq!(c_rec, CompileRecord::default());
                assert_eq!(r_rec, CompileRecord::default());
                assert_eq!(pipeline_timing(&m, "slow-compute"), CompileRecord::default());
                assert_eq!(pipeline_timing(&m, "slow-render"), CompileRecord::default());
            } else {
                assert_eq!(m_rec, pass1_module.get());
                assert!(c_rec.elapsed_ms >= 8.0, "expected worker-thread compute duration, got {} ms", c_rec.elapsed_ms);
                assert!(r_rec.elapsed_ms >= 8.0, "expected worker-thread render duration, got {} ms", r_rec.elapsed_ms);
                assert_eq!(pipeline_timing(&m, "slow-compute"), c_rec);
                assert_eq!(pipeline_timing(&m, "slow-render"), r_rec);
            }
            (m, m_rec, c, c_rec, r, r_rec)
        });
        assert_eq!(pass.get(), 2);
        assert!(wall_ms >= 8.0, "expected batch wall time >= 8 ms, got {wall_ms} ms");
        assert_eq!(module_timing(&m), m_rec);
        assert_eq!(pipeline_timing(&m, "slow-compute"), c_rec);
        assert_eq!(pipeline_timing(&m, "slow-render"), r_rec);

        // Pass 2 fallback (after a worker compile fails) also records real duration.
        let (fallback_rec, failure) = crate::ray_query::caught(&d, || {
            together(&d, || {
                let (m, _) = module_timed(&d, "fallback-batch", code.into());
                let (_, rec) = compute_timed(&d, &m, "bad-fallback".into(), |d, m| {
                    std::thread::sleep(std::time::Duration::from_millis(8));
                    make_compute(d, m, "bad-fallback", "missing_entry")
                });
                rec
            })
        });
        assert!(failure.is_some_and(|e| e.contains("missing_entry")));
        assert!(fallback_rec.elapsed_ms >= 5.0, "expected fallback duration >= 5 ms, got {} ms", fallback_rec.elapsed_ms);
    }

    #[test]
    fn standalone_timed_helpers_record_direct_compile_durations() {
        #[cfg(not(windows))]
        assert_eq!(dxil_global_stats(), None);
        #[cfg(windows)]
        assert!(dxil_global_stats().is_some());

        let Some((d, _queue)) = crate::test_card::device() else { return };
        let code = "@vertex fn v() -> @builtin(position) vec4f { return vec4f(0.); }\n@compute @workgroup_size(1) fn c() {}";

        let (m, m_rec) = module_timed(&d, "standalone", code.into());
        assert!(m_rec.elapsed_ms > 0.0, "expected module duration > 0 ms, got {} ms", m_rec.elapsed_ms);
        assert_eq!(module_timing(&m), m_rec);

        let (_c, c_rec) = compute_timed(&d, &m, "direct-compute".into(), |d, m| {
            std::thread::sleep(std::time::Duration::from_millis(8));
            make_compute(d, m, "direct-compute", "c")
        });
        assert!(c_rec.elapsed_ms >= 5.0, "expected compute duration >= 5 ms, got {} ms", c_rec.elapsed_ms);
        assert_eq!(pipeline_timing(&m, "direct-compute"), c_rec);

        let (_r, r_rec) = render_timed(&d, &m, "direct-render".into(), |d, m| {
            std::thread::sleep(std::time::Duration::from_millis(8));
            make_render(d, m, "direct-render", "v")
        });
        assert!(r_rec.elapsed_ms >= 5.0, "expected render duration >= 5 ms, got {} ms", r_rec.elapsed_ms);
        assert_eq!(pipeline_timing(&m, "direct-render"), r_rec);
    }

    #[test]
    fn recorded_timings_do_not_keep_a_device_open() {
        let Some((d, _)) = crate::test_card::device() else { return };
        // The device owns its callback, and with it this token.
        let token = Arc::new(());
        let held = token.clone();
        d.set_device_lost_callback(move |_, _| { let _ = &held; });
        let (m, _) = module_timed(&d, "short-lived", "@compute @workgroup_size(1) fn c() {}".into());
        let (c, _) = compute_timed(&d, &m, "short-lived".into(), |d, m| make_compute(d, m, "short-lived", "c"));
        assert_eq!(Arc::strong_count(&token), 2);
        drop((c, m, d));
        assert_eq!(Arc::strong_count(&token), 1, "something still holds the device");
    }

    #[test]
    fn dxil_stats_and_compile_record_accumulation_cross_platform() {
        #[cfg(not(windows))]
        assert_eq!(dxil_global_stats(), None);
        #[cfg(windows)]
        {
            let global = dxil_global_stats().expect("Windows target must expose global DXIL stats");
            assert!(global.compile_ms >= 0.0 && global.read_ms >= 0.0);
        }

        // Thread-local snapshot delta stays zero when no DXC compiles occur.
        let before = dxil_thread_snapshot();
        let after = dxil_thread_snapshot();
        assert_eq!(dxil_delta(before, after), DxilStats::default());

        // `measure` records wall time and clean DXIL delta without requiring a GPU device.
        let (value, measured) = measure(|| {
            std::thread::sleep(std::time::Duration::from_millis(2));
            1337u32
        });
        assert_eq!(value, 1337);
        assert!(measured.elapsed_ms >= 1.0, "expected elapsed_ms >= 1.0, got {}", measured.elapsed_ms);
        assert_eq!(measured.dxil, DxilStats::default());

        // `DxilStats::add` and `CompileRecord::add` accumulate saturating counts and float ms.
        let mut total = CompileRecord::default();
        total.add(CompileRecord {
            elapsed_ms: 14.5,
            dxil: DxilStats {
                hits: 2,
                misses: 1,
                unsigned_skipped: 0,
                compile_ms: 11.25,
                read_ms: 0.75,
            },
        });
        total.add(CompileRecord {
            elapsed_ms: 3.25,
            dxil: DxilStats {
                hits: 3,
                misses: 2,
                unsigned_skipped: 1,
                compile_ms: 22.5,
                read_ms: 1.25,
            },
        });
        assert_eq!(total.elapsed_ms, 17.75);
        assert_eq!(
            total.dxil,
            DxilStats {
                hits: 5,
                misses: 3,
                unsigned_skipped: 1,
                compile_ms: 33.75,
                read_ms: 2.0,
            }
        );

        let mut sat = DxilStats {
            hits: u64::MAX - 1,
            misses: u64::MAX,
            unsigned_skipped: u64::MAX,
            compile_ms: 1.0,
            read_ms: 0.5,
        };
        sat.add(DxilStats { hits: 10, misses: 1, unsigned_skipped: 2, compile_ms: 2.0, read_ms: 0.25 });
        assert_eq!((sat.hits, sat.misses, sat.unsigned_skipped), (u64::MAX, u64::MAX, u64::MAX));
        assert_eq!((sat.compile_ms, sat.read_ms), (3.0, 0.75));
    }
}
