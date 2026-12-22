//! One in-flight scene per run. Native preparation can progress while the old
//! level ticks. Wasm hosts schedule preparation on the existing game worker.
//! Wall time, task ordering and readiness never enter simulation state.
use super::*;

type Candidate = Result<(Arcade, Navigation)>;

pub(crate) struct Loader {
    id: String,
    world: Option<Arc<stream::World>>,
    plugins: Arc<crate::plugin::PluginRegistry>,
    seed: u32,
    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<std::thread::JoinHandle<Candidate>>,
    result: Option<Candidate>,
}
impl Loader {
    pub fn begin_with_plugins(
        project: &Arc<Project>,
        id: &str,
        world: Option<Arc<stream::World>>,
        plugins: Arc<crate::plugin::PluginRegistry>,
        seed: u32,
    ) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let worker = {
            let source = project.clone();
            let catalog = world.clone();
            let reg = plugins.clone();
            let target = id.to_owned();
            std::thread::Builder::new()
                .name("prepare level".into())
                .spawn(move || load_with_plugins(&source, &target, catalog.as_ref(), reg, seed))
                .ok()
        };
        #[cfg(target_arch = "wasm32")]
        let _ = project;
        Self {
            id: id.to_owned(),
            world,
            plugins,
            seed,
            #[cfg(not(target_arch = "wasm32"))]
            worker,
            result: None,
        }
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn ready_stage(&self) -> Option<&Stage> {
        self.result.as_ref()?.as_ref().ok()?.1.stage.as_deref()
    }
    pub fn prepare(&mut self, p: &Project) {
        if self.result.is_some() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(worker) = self.worker.take() {
            // A worker failure cannot pick an alternate branch. Retry locally.
            if let Ok(candidate) = worker.join() {
                self.result = Some(candidate);
                return;
            }
        }
        self.result = Some(load_with_plugins(
            p,
            &self.id,
            self.world.as_ref(),
            self.plugins.clone(),
            self.seed,
        ));
    }
    pub fn finish(mut self, p: &Project) -> Candidate {
        self.prepare(p);
        self.result
            .take()
            .ok_or("level loader produced no result")?
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl Drop for Loader {
    fn drop(&mut self) {
        // A seek, cancellation or reset cannot leak an unbounded task queue.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
