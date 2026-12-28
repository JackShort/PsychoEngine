//! Overlap the next simulation tick with rendering, using the same speculative
//! state as the desktop player. The worker never gets a renderer or a JS handle.
use super::{Game, JsResult};
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen]
pub fn pe_cpu_run() {
    crate::prepare::install_tick_helpers();
    world::parallel::background::run()
}

#[wasm_bindgen]
pub fn pe_discard_run() {
    world::parallel::background::run_discard()
}

#[wasm_bindgen]
pub fn pe_cpu_async() -> bool {
    world::parallel::background::available()
}

/// Private to the player worker. The epoch changes when a game is replaced
/// even if the new game is at exactly the same tick.
#[wasm_bindgen]
#[derive(Default)]
pub struct PendingTick {
    epoch: u32,
    tick: u32,
    pending: Option<world::Ahead>,
    blocked_since: Option<f64>,
}

#[wasm_bindgen]
impl PendingTick {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop the outstanding request instead of joining a suspended worker.
    /// The scratch data belongs to the worker, with no renderer dependencies.
    pub fn stop(&mut self) {
        self.pending = None;
        self.blocked_since = None;
    }

    pub fn start(&mut self, game: &mut Game, count: u32) -> bool {
        if game.ended() || self.epoch != game.renderer_epoch || self.tick != game.tick() {
            self.stop();
        }
        if game.ended() {
            return false;
        }
        // Short lookahead bounds the cost of a new input or a camera cut.
        let count = count.clamp(1, 4);
        if let Some(ahead) = self.pending.as_mut() {
            while ahead.until.saturating_sub(game.tick()) < count {
                if !game.extend_ahead(ahead) {
                    break;
                }
            }
            if ahead.until > game.tick() {
                return true;
            }
            self.stop();
        }
        self.epoch = game.renderer_epoch;
        self.tick = game.tick();
        self.pending = game.begin_ahead(count);
        self.pending.is_some()
    }

    /// Publish only the prefix that has already been sent to the simulation
    /// worker. The controller below needs the first *unsent* tick, even when
    /// several steps became due between frames.
    pub fn publish_live(&mut self, game: &mut Game, n: u32) -> JsResult<u32> {
        let count = self.begun(game).saturating_sub(game.tick());
        if count == 0 {
            // A first frame, an edit or a worker that has gone away.
            return self.advance_live(game, n.min(1));
        }
        self.advance_live(game, n.min(count))
    }

    /// The desktop player's controls_after rule: queue a sample once, after
    /// already-started work. A control packet must never cancel every tick
    /// computed while drawing the previous picture.
    /// A save or pause can stop speculation. Already recorded inputs still
    /// own their place on the tape even when those steps must be recomputed.
    pub fn queue_live(&self, game: &mut Game, text: &str, recorded: u32) -> JsResult<u32> {
        let begun = self.begun(game).max(recorded);
        if begun >= game.run.state.limit {
            return Ok(0);
        }
        game.controls_after(begun, text)?;
        Ok(begun + 1)
    }

    /// Interactive playback can keep elapsed time due until the next frame.
    /// Discarding valid work whenever it is a few ms late otherwise makes
    /// the renderer do both jobs and causes a self-sustaining backlog.
    /// Queued input, seeks and exact advances still run synchronously.
    pub fn advance_live(&mut self, game: &mut Game, n: u32) -> JsResult<u32> {
        let mut left = n.min(30);
        if self.epoch == game.renderer_epoch && self.tick == game.tick() {
            while left > 0 && !game.ended() {
                let Some(ahead) = self.pending.as_mut() else { break };
                if ahead.until == game.tick() && !game.extend_ahead(ahead) {
                    break;
                }
                if !game.run.can_take_ahead(ahead) {
                    break;
                }
                if !ahead.ready() {
                    // Bound the stall if the worker has disappeared. A
                    // successful publication starts a fresh timeout.
                    let now = super::timestamp();
                    if now - *self.blocked_since.get_or_insert(now) < 100.0 {
                        return Ok(game.tick());
                    }
                    break;
                }
                if !game.take_ahead(ahead)? {
                    break;
                }
                self.tick = game.tick();
                self.blocked_since = None;
                left -= 1;
            }
        }
        if left == 0 || game.ended() {
            return Ok(game.tick());
        }
        self.stop();
        game.advance_profiled(left)
    }

    /// Only take completed ticks, and only as many as the host actually asked
    /// for. Run::take_ahead checks for new commands before publishing. A late
    /// worker, pulse, or control change falls through to normal simulation.
    pub fn advance(&mut self, game: &mut Game, n: u32) -> JsResult<u32> {
        let mut left = n.min(30);
        if self.epoch == game.renderer_epoch && self.tick == game.tick() {
            // One late result used to discard the entire queue. Recomputing
            // two steps while the worker finishes the very same work can make
            // the next picture late as well. Give a *valid* in-flight result a
            // little slack, shared by all steps of this advance. Only the
            // renderer worker calls this, never the page's main thread.
            let mut deadline = None;
            while left > 0 && !game.ended() {
                let Some(ahead) = self.pending.as_mut() else { break };
                if !ahead.ready() && game.run.can_take_ahead(ahead) {
                    let until = *deadline.get_or_insert_with(|| {
                        super::timestamp() + if n > 1 { 15.0 } else { 5.0 }
                    });
                    while super::timestamp() < until && !ahead.ready() {
                        std::thread::sleep(std::time::Duration::from_micros(200));
                    }
                }
                if !ahead.ready() || !game.take_ahead(ahead)? {
                    break;
                }
                left -= 1;
                self.tick = game.tick();
                self.blocked_since = None;
            }
        }
        if left > 0 {
            self.stop();
            game.advance_profiled(left)
        } else {
            Ok(game.tick())
        }
    }
}

impl PendingTick {
    fn begun(&self, game: &Game) -> u32 {
        if self.epoch == game.renderer_epoch && self.tick == game.tick() {
            if let Some(ahead) = self.pending.as_ref() {
                if game.run.can_take_ahead(ahead) {
                    return ahead.until;
                }
            }
        }
        game.tick()
    }
}
