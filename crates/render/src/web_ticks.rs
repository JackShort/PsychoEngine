//! Overlap the next simulation tick with rendering, using the same speculative
//! state as the desktop player. The worker never gets a renderer or a JS handle.
use super::{Game, JsResult};
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen]
pub fn pe_cpu_run() {
    world::parallel::background::run()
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
    }

    pub fn start(&mut self, game: &mut Game, count: u32) -> bool {
        if game.ended() || self.epoch != game.renderer_epoch || self.tick != game.tick() {
            self.stop();
        }
        if game.ended() {
            return false;
        }
        // Short lookahead bounds the cost of a new input or a camera cut.
        let count = count.clamp(1, 2);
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

    /// Only take completed ticks, and only as many as the host actually asked
    /// for. Run::take_ahead checks for new commands before publishing. A late
    /// worker, pulse, or control change falls through to normal simulation.
    pub fn advance(&mut self, game: &mut Game, n: u32) -> JsResult<u32> {
        let mut left = n.min(30);
        if self.epoch == game.renderer_epoch && self.tick == game.tick() {
            while left > 0 && !game.ended() {
                let Some(ahead) = self.pending.as_mut() else { break };
                if !ahead.ready() || !game.take_ahead(ahead)? {
                    break;
                }
                left -= 1;
                self.tick = game.tick();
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
