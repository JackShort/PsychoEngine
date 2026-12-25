//! Background preparation of cell content. Natively a worker thread derives
//! the cells the focus is heading toward. Wasm hosts call `warm_now` between
//! frames. The tick path derives a missing cell itself, so readiness and
//! delay change wall time only. `delay` injects latency for tests and tools.
use super::*;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::Ordering;

#[derive(Default)]
#[allow(dead_code)]
pub(super) struct Queue {
    wanted: Vec<Cell>,
    pub(super) running: bool,
    pub(super) derived: u64,
}
impl World {
    /// Replace the warm list with `cells`, nearest first.
    pub fn warm(self: &Arc<Self>, cells: Vec<Cell>) {
        let mut q = self.queue.lock().unwrap();
        q.wanted = cells.into_iter().filter(|&c| self.needs_warm(c)).rev().collect();
        #[cfg(not(target_arch = "wasm32"))]
        if !q.running && !q.wanted.is_empty() {
            q.running = true;
            let world = Arc::downgrade(self);
            let spawned = std::thread::Builder::new().name("warm cells".into()).spawn(move || {
                loop {
                    // Once the last run is over, nobody needs the other cells.
                    let Some(w) = world.upgrade() else { return };
                    let next = {
                        let mut q = w.queue.lock().unwrap();
                        let next = q.wanted.pop();
                        if next.is_none() {
                            q.running = false;
                        }
                        next
                    };
                    let Some(c) = next else { return };
                    let pause = w.delay.load(Ordering::Relaxed);
                    if pause > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(u64::from(pause)));
                    }
                    if w.needs_warm(c) && w.ready(c).is_ok() {
                        w.queue.lock().unwrap().derived += 1;
                    }
                }
            });
            if spawned.is_err() {
                q.running = false;
            }
        }
    }
    /// Derive up to `budget` wanted cells on this thread.
    pub fn warm_now(&self, budget: usize) -> usize {
        let mut done = 0;
        while done < budget {
            let Some(c) = self.queue.lock().unwrap().wanted.pop() else { break };
            if self.needs_warm(c) {
                // Count attempts even when static content was already present.
                done += 1;
                let _ = self.ready(c);
            }
        }
        done
    }
    /// Derive all that a cell needs to come in.
    fn ready(&self, c: Cell) -> Result<()> {
        self.bodies(&*self.content(c)?);
        self.tile(c).map(drop)
    }
    pub fn warming(&self) -> usize {
        self.queue.lock().unwrap().wanted.len()
    }
}

/// Queue the cells around the foci that are not live yet and drop cached
/// content far behind. Called after each committed tick.
pub fn prefetch(region: &Region, game: &crate::Arcade) {
    let w = &region.world;
    let size = w.size();
    let Some(live) = game.level.as_ref().and_then(|l| l.stream.as_ref()) else { return };
    let Ok(foci) = live::foci(game, region) else { return };
    let reach = (w.stream.release(size) / f64::from(size)).ceil() as u32 + 2;
    let ahead = (w.stream.load(size) + f64::from(size)).powi(2);
    let mut list = vec![];
    for f in &foci {
        for (c, d, _) in live::rule(w, live.origin, std::slice::from_ref(f), &[]).into_iter().chain(live::ring(w, live.origin, f, ahead)) {
            if !live.contains(c) && !list.iter().any(|(x, _)| *x == c) {
                list.push((c, d))
            }
        }
    }
    list.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    list.truncate(w.stream.budget.max_live as usize);
    w.trim(foci[0].cell, reach + w.stream.recenter() + 1);
    // Their meshes take much memory, so only the cells that may come in next have them. The other
    // foci can be further away.
    if foci.len() == 1 {
        w.trim_bodies(foci[0].cell, reach);
    }
    w.warm(list.into_iter().map(|v| v.0).collect())
}
