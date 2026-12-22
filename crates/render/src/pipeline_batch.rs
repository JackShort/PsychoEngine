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
    collections::HashMap,
    sync::{Arc, Mutex, mpsc},
};
use wgpu as w;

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

struct Batch {
    /// Modules by source, so that both runs name the same ones.
    modules: HashMap<String, w::ShaderModule>,
    stand_ins: (w::RenderPipeline, w::ComputePipeline),
    jobs: Vec<Job>,
    /// How deep in `recoverable` the group itself runs.
    depth: u32,
    /// The compiled pipelines, once the first run is over.
    ready: Option<HashMap<Key, Pipeline>>,
}
thread_local! {
    static BATCH: RefCell<Option<Batch>> = const { RefCell::new(None) };
    static DEPTH: Cell<u32> = const { Cell::new(0) };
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
fn compile(d: &w::Device, jobs: Vec<Job>, strict: bool, progress: &Progress) -> Result<HashMap<Key, Pipeline>, String> {
    progress.begin(&jobs);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(jobs.len());
    let queue = Arc::new(Mutex::new(jobs.into_iter()));
    let (sender, results) = mpsc::channel();
    for _ in 0..threads {
        let (d, queue, sender) = (d.clone(), queue.clone(), sender.clone());
        // Shader translation recurses deeply in unoptimized builds.
        let worker = std::thread::Builder::new().name("pipelines".into()).stack_size(16 << 20);
        // Without a thread the second run creates what is left.
        let _ = worker.spawn(move || {
            awaited();
            loop {
                let Some(job) = queue.lock().unwrap().next() else { break };
                // Error scopes belong to a thread, so each job has its own.
                let (pipeline, failure) = crate::ray_query::caught(&d, job.make);
                if sender.send((job.key, job.optional, pipeline, failure)).is_err() {
                    break;
                }
            }
        });
    }
    drop(sender);
    let mut ready = HashMap::new();
    for (key, optional, pipeline, failure) in results {
        progress.end(&key.1);
        match failure {
            None => _ = ready.insert(key, pipeline),
            Some(reason) if strict && !optional => {
                queue.lock().unwrap().by_ref().for_each(drop);
                return Err(reason);
            }
            Some(_) => {}
        }
    }
    Ok(ready)
}

fn run<T>(d: &w::Device, build: impl Fn() -> T, strict: bool, progress: &Progress) -> Result<T, String> {
    if BATCH.with_borrow(Option::is_some) {
        return Ok(build());
    }
    BATCH.set(Some(Batch { modules: HashMap::new(), stand_ins: stand_ins(d), jobs: vec![], depth: DEPTH.get(), ready: None }));
    drop(build());
    let jobs = BATCH.with_borrow_mut(|b| b.as_mut().map(|b| std::mem::take(&mut b.jobs))).unwrap_or_default();
    let value = compile(d, jobs, strict, progress).map(|ready| {
        BATCH.with_borrow_mut(|b| {
            if let Some(b) = b {
                b.ready = Some(ready);
            }
        });
        build()
    });
    BATCH.set(None);
    value
}
/// Run `build` with its pipelines compiled together. It runs twice, so it
/// must only create device objects, and must not read from the pipelines.
/// Inside another call it runs once, as part of that group.
pub fn together<T>(d: &w::Device, build: impl Fn() -> T) -> T {
    run(d, build, false, &Default::default()).unwrap_or_else(|_| unreachable!("only a strict group fails"))
}
/// `together`, stopping at the first pipeline that fails outside
/// `recoverable`. The error is the compiler's.
pub fn try_together<T>(d: &w::Device, progress: &Progress, build: impl Fn() -> T) -> Result<T, String> {
    run(d, build, true, progress)
}

/// A shader module, shared by both runs of a group.
pub fn module(d: &w::Device, name: &str, code: String) -> w::ShaderModule {
    if let Some(known) = BATCH.with_borrow(|b| b.as_ref()?.modules.get(&code).cloned()) {
        return known;
    }
    let made = d.create_shader_module(w::ShaderModuleDescriptor { label: Some(name), source: w::ShaderSource::Wgsl(code.as_str().into()) });
    BATCH.with_borrow_mut(|b| {
        if let Some(b) = b {
            b.modules.insert(code, made.clone());
        }
    });
    made
}

fn get(module: &w::ShaderModule, recipe: String, stand_in: impl Fn(&Batch) -> Pipeline, make: impl Fn() -> Pipeline + Clone + Send + 'static) -> Pipeline {
    let held = BATCH.with_borrow_mut(|b| {
        let batch = b.as_mut()?;
        let key = (module.clone(), recipe);
        if let Some(ready) = &batch.ready {
            return ready.get(&key).cloned();
        }
        // Nothing is created while the batch is borrowed.
        let optional = DEPTH.get() > batch.depth;
        Some(stand_in(batch)).inspect(|_| batch.jobs.push(Job { key, make: Box::new(make.clone()), optional }))
    });
    held.unwrap_or_else(make)
}
/// A render pipeline. `recipe` tells it from the module's other pipelines.
pub fn render(d: &w::Device, module: &w::ShaderModule, recipe: String, make: impl Fn(&w::Device, &w::ShaderModule) -> w::RenderPipeline + Clone + Send + 'static) -> w::RenderPipeline {
    let (device, source) = (d.clone(), module.clone());
    match get(module, recipe, |b| Pipeline::Render(b.stand_ins.0.clone()), move || Pipeline::Render(make(&device, &source))) {
        Pipeline::Render(p) => p,
        Pipeline::Compute(_) => unreachable!("one recipe names one kind of pipeline"),
    }
}
/// A compute pipeline. `recipe` tells it from the module's other pipelines.
pub fn compute(d: &w::Device, module: &w::ShaderModule, recipe: String, make: impl Fn(&w::Device, &w::ShaderModule) -> w::ComputePipeline + Clone + Send + 'static) -> w::ComputePipeline {
    let (device, source) = (d.clone(), module.clone());
    match get(module, recipe, |b| Pipeline::Compute(b.stand_ins.1.clone()), move || Pipeline::Compute(make(&device, &source))) {
        Pipeline::Compute(p) => p,
        Pipeline::Render(_) => unreachable!("one recipe names one kind of pipeline"),
    }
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
    fn a_group_compiles_each_pipeline_once_and_returns_the_real_ones() {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let instance = w::Instance::default();
        let Ok(adapter) = block_on(instance.request_adapter(&Default::default())) else { return };
        let Ok((d, _queue)) = block_on(adapter.request_device(&Default::default())) else { return };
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
}
