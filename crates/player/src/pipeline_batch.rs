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
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::Mutex,
};
use wgpu as w;

#[derive(Clone)]
pub enum Pipeline {
    Render(w::RenderPipeline),
    Compute(w::ComputePipeline),
}
/// The module, and everything else that tells two of its pipelines apart.
type Key = (w::ShaderModule, String);
type Make = Box<dyn FnOnce() -> Pipeline + Send>;

struct Batch {
    /// Modules by source, so that both runs name the same ones.
    modules: HashMap<String, w::ShaderModule>,
    stand_ins: (w::RenderPipeline, w::ComputePipeline),
    jobs: Vec<(Key, Make)>,
    /// The compiled pipelines, once the first run is over.
    ready: Option<HashMap<Key, Pipeline>>,
}
thread_local! {
    static BATCH: RefCell<Option<Batch>> = const { RefCell::new(None) };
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

fn compile(d: &w::Device, jobs: Vec<(Key, Make)>) -> HashMap<Key, Pipeline> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(jobs.len());
    let queue = Mutex::new(jobs.into_iter());
    let ready = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            // Shader translation recurses deeply in unoptimized builds.
            let worker = std::thread::Builder::new().name("pipelines".into()).stack_size(16 << 20);
            // Without a thread the second run creates what is left.
            let _ = worker.spawn_scoped(scope, || loop {
                let Some((key, make)) = queue.lock().unwrap().next() else { break };
                // Error scopes belong to a thread, so each job has its own.
                if let (pipeline, None) = crate::ray_query::caught(d, make) {
                    ready.lock().unwrap().insert(key, pipeline);
                }
            });
        }
    });
    ready.into_inner().unwrap()
}

/// Run `build` with its pipelines compiled together. It runs twice, so it
/// must only create device objects, and must not read from the pipelines.
/// Inside another call it runs once, as part of that group.
pub fn together<T>(d: &w::Device, build: impl Fn() -> T) -> T {
    if BATCH.with_borrow(Option::is_some) {
        return build();
    }
    BATCH.set(Some(Batch { modules: HashMap::new(), stand_ins: stand_ins(d), jobs: vec![], ready: None }));
    drop(build());
    let jobs = BATCH.with_borrow_mut(|b| b.as_mut().map(|b| std::mem::take(&mut b.jobs))).unwrap_or_default();
    let ready = compile(d, jobs);
    BATCH.with_borrow_mut(|b| {
        if let Some(b) = b {
            b.ready = Some(ready);
        }
    });
    let value = build();
    BATCH.set(None);
    value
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
        Some(stand_in(batch)).inspect(|_| batch.jobs.push((key, Box::new(make.clone()))))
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
        cell::Cell,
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
        // Outside a group a pipeline is created at once.
        one(&module(&d, "alone", code.into()), "a");
        assert_eq!(MADE.load(Ordering::Relaxed), 1);
    }
}
