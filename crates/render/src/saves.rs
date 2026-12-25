//! A save that opens in parts, while the game that is there goes on. See `world::Replay`.
use super::*;

/// What `Game::begin_save` gives. In a browser it goes on between two pictures.
#[wasm_bindgen]
pub struct SaveReplay(world::Replay);
#[wasm_bindgen]
impl SaveReplay {
    /// Go on for `ms`, or a bit longer, since a tick is never cut. Returns whether it is at the end.
    pub fn advance(&mut self, ms: f64) -> JsResult<bool> {
        let until = timestamp() + ms;
        self.0.advance(|| timestamp() >= until).map_err(err)
    }
    pub fn tick(&self) -> u32 {
        self.0.progress()[0]
    }
    pub fn ticks(&self) -> u32 {
        self.0.progress()[1]
    }
}
fn recording(text: &str) -> world::Result<Recording> {
    world::parse_json(text).map_err(|e| format!("{}: {e}", world::OTHER_VERSION))
}
#[wasm_bindgen]
impl Game {
    /// Begin what `openSave` does at once.
    #[wasm_bindgen(js_name=beginSave)]
    pub fn begin_save(&self, text: &str, state: &[u8], build: &str) -> JsResult<SaveReplay> {
        recording(text).and_then(|r| self.run.replay(&r, state, build)).map(SaveReplay).map_err(err)
    }
    /// Take over the run of a replay that is at its end, if it is the one that was saved. Until
    /// then, and if not, this game stays as it is. Returns whether the kept state spared the replay.
    #[wasm_bindgen(js_name=finishSave)]
    pub fn finish_save(&mut self, replay: SaveReplay) -> JsResult<bool> {
        let spared = replay.0.spared();
        let run = replay.0.finish().map_err(err)?;
        self.take_run(run)?;
        Ok(spared)
    }
    /// Open a save of any version of this game. See `Run::restore_across`.
    #[wasm_bindgen(js_name=restoreSave)]
    pub fn restore_save(&mut self, text: &str) -> JsResult<()> {
        self.open_save(text, &[], "").map(drop)
    }
    /// Open a save with the state that this build kept for it, if there is one. Returns whether
    /// that spared the replay. See `Run::open`.
    #[wasm_bindgen(js_name=openSave)]
    pub fn open_save(&mut self, text: &str, state: &[u8], build: &str) -> JsResult<bool> {
        let mut replay = self.begin_save(text, state, build)?;
        while !replay.0.advance(|| false).map_err(err)? {}
        self.finish_save(replay)
    }
}
impl Game {
    /// Go on with another run of the same game.
    pub fn take_run(&mut self, mut run: Run) -> JsResult<()> {
        run.instrument(self.monitoring);
        self.run = run;
        self.renderer_epoch = scene_epoch();
        self.preview_params.clear();
        self.sync_level()
    }
    /// Another run of this game for `open_run`, which may be on another thread.
    pub fn blank_run(&self) -> world::Result<Run<world::Resting>> {
        self.run.blank()
    }
}
/// What `Game::open_save` does, away from the game, which takes the run with `take_run`. `stop` hears
/// how many ticks there are and how many of them are done, and ends it by saying so. Then nothing
/// comes back.
pub fn open_run(blank: Run<world::Resting>, text: &str, state: &[u8], build: &str, mut stop: impl FnMut(u32, u32) -> bool) -> world::Result<Option<Run<world::Resting>>> {
    let r = recording(text)?;
    if stop(0, r.ticks) {
        return Ok(None);
    }
    let mut replay = blank.wake()?.replay(&r, state, build)?;
    loop {
        let mut left = false;
        let mut at = replay.progress()[0];
        let end = replay.advance(|| {
            at += 1;
            left = stop(at, r.ticks);
            left
        })?;
        if left {
            return Ok(None);
        }
        if end {
            return Ok(Some(replay.finish()?.rest()));
        }
    }
}
