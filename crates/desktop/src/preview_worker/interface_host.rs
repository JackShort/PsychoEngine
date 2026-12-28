//! The packaged interface as the player shows it in a run.
//!
//! It gets one frame per tick from the start, so transitions and captions
//! stand where they stood in the game, whatever is drawn. Menu choices are not
//! part of a recording, so the interface has the state it opens with.
//! `installInterface` in `tests/runtime/harness.mjs` does the same for the
//! browser worker, and films use that one. Keep the two alike.
use super::ProgressTracker;
use crate::Res;
use crate::audio::mixer::audio_config;
use render::{Game, PlanarRenderer, Renderer};
use serde_json::{Map, Value, json};
use render::playback::captions::Captions;
use std::sync::atomic::{AtomicBool, Ordering};

/// A renderer with an interface to step.
pub trait Stage {
    /// Start over with the interface of `pack`.
    fn load(&mut self, pack: &[u8], apart: bool) -> Res<()>;
    fn frame(&mut self, data: &str) -> Res<()>;
    /// Run the frame given last for the tick the game is at.
    fn step(&mut self, game: &Game) -> Res<()>;
}
impl Stage for Renderer {
    fn load(&mut self, pack: &[u8], apart: bool) -> Res<()> {
        self.interface_close();
        self.interface_load(pack)?;
        self.set_interface_apart(apart);
        Ok(())
    }
    fn frame(&mut self, data: &str) -> Res<()> {
        Ok(self.interface_frame(data)?)
    }
    fn step(&mut self, game: &Game) -> Res<()> {
        Ok(self.interface_layer(game, 1., false)?)
    }
}
impl Stage for PlanarRenderer {
    fn load(&mut self, pack: &[u8], _: bool) -> Res<()> {
        self.interface_close();
        self.interface_load(pack)?;
        Ok(())
    }
    fn frame(&mut self, data: &str) -> Res<()> {
        Ok(self.interface_frame(data)?)
    }
    fn step(&mut self, game: &Game) -> Res<()> {
        self.draw(game, r#"{"alpha":1.0}"#)?;
        self.pump();
        Ok(())
    }
}

/// Report progress after this many ticks.
const REPORT: u32 = 64;

pub struct InterfaceHost {
    pack: Vec<u8>,
    /// Drawn beside the picture and not into it.
    pub apart: bool,
    model: Value,
    view: Value,
    captions: Captions,
    /// The tick the interface has reached. `None` before it is loaded.
    at: Option<u32>,
}

impl InterfaceHost {
    /// `options` is the request's `interface`, as the engine checked it.
    pub fn new(
        options: &Value,
        pack: Vec<u8>,
        game: &Game,
        world: &Value,
        presentation: &Value,
        size: [u32; 2],
        profile: &str,
    ) -> Res<Self> {
        let config = &world["game"];
        let phase = options["phase"].as_str().unwrap_or("playing");
        let cameras: Map<String, Value> = world["scene"]["entities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["components"]["Camera"].is_object())
            .filter_map(|e| {
                let c = &e["components"];
                let camera = overlay(json!({"eye": c["Transform"]["translation"]}), &c["Camera"]);
                Some((e["id"].as_str()?.to_owned(), camera))
            })
            .collect();
        let settings = overlay(
            json!({"sound":true,"volume":0.76,"ambient":0.78,"music":0.55,"effects":0.94,"ui":0.7,"dialogue":1,"captions":true}),
            &options["settings"],
        );
        // The window in CSS pixels.
        let css = match options["size"].as_array() {
            Some(v) => [v[0].clone(), v[1].clone()],
            None => size.map(Value::from),
        };
        let ratio = f64::from(size[0]) / css[0].as_f64().unwrap_or(1.);
        let view = overlay(
            json!({"locale":"","theme":"","scale":1,"textScale":1,"variables":{},"reducedMotion":false,"contrast":false,"safeArea":[0,0,0,0]}),
            &options["viewport"],
        );
        let view = overlay(view, &json!({"size":css,"pixelRatio":ratio}));

        let mut model = json!({"phase":phase});
        if phase != "playing" {
            let controls = &presentation["controls"];
            let controls = if controls.is_null() { &config["play"]["controls"] } else { controls };
            let bindings = serde_json::from_str(&game.bindings(&controls.to_string(), "{}")?)
                .map_err(|e| format!("Invalid controls: {e}"))?;
            model["input"] = overlay(bindings, &json!({"mode":"default"}));
        }
        // Undefined there, so without the key here.
        if let Some(camera) = presentation["camera"].as_str().and_then(|id| cameras.get(id)) {
            model["view"] = camera.clone();
        }
        let model = overlay(
            model,
            &json!({
                "title":config["name"],"description":config["description"],"selected":[],"teams":config["armies"],"cameras":cameras,
                "cursor":{"mode":"visible","actual":"visible","supported":false,"locked":false,"pending":false,"attempts":0},
                "display":{"profile":profile,"resolution":"fixed","scale":1,"relief":null,"output":{"requested":"sdr","mode":"sdr"},"xr":{"supported":false,"active":false}},
                "settings":settings,"hasSave":false,"otherSaves":[],"persistence":{"mode":"none"},"touch":false,
                "quit":{"supported":false,"requested":false}
            }),
        );
        Ok(Self {
            pack,
            apart: options["mode"] == "layer",
            model,
            view,
            captions: Captions::new(audio_config(&config["play"]["audio"], &presentation["audio"])),
            at: None,
        })
    }

    /// Go to `tick`, which the game must reach, one tick at a time.
    pub fn advance(
        &mut self,
        stage: &mut dyn Stage,
        game: &mut Game,
        tick: u32,
        cancelled: &AtomicBool,
        progress: &ProgressTracker,
    ) -> Res<()> {
        if self.at.is_none_or(|at| at > tick) {
            stage.load(&self.pack, self.apart)?;
            self.restart();
            game.seek(0)?;
        }
        while self.at.is_none_or(|at| at < tick) {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            let next = match self.at {
                Some(at) => {
                    game.advance(1)?;
                    at + 1
                }
                None => 0,
            };
            if game.tick() != next {
                return Err(format!("Simulation ended before tick {tick}"));
            }
            self.at = Some(next);
            self.captions.listen(game)?;
            stage.frame(&self.data())?;
            stage.step(game)?;
            if next.is_multiple_of(REPORT) {
                progress.step_phase("interface", Some(u64::from(next)), Some(u64::from(tick)));
            }
        }
        Ok(())
    }

    /// Begin again at tick 0 on the next `advance`, as for another run.
    pub fn restart(&mut self) {
        self.at = None;
        self.captions.restart();
    }

    /// The layer over the scene just drawn at this tick, as RGBA bytes whose
    /// colour is multiplied by its alpha.
    pub fn pixels(&self, renderer: &mut Renderer, game: &Game) -> Res<Vec<u8>> {
        renderer.interface_frame(&self.data())?;
        renderer.interface_layer(game, 1., true)?;
        renderer.interface_pixels_now().map_err(Into::into)
    }

    fn data(&self) -> String {
        let at = self.at.unwrap_or(0);
        let model = overlay(self.model.clone(), &json!({"caption":self.captions.shown(at)}));
        let time = f64::from(at) * 1000. / 60.;
        json!({"model":model,"viewport":self.view,"timeMs":time,"events":[]}).to_string()
    }
}

/// `base` with the fields of `top` over it, as `{...base,...top}`.
fn overlay(mut base: Value, top: &Value) -> Value {
    if let (Some(base), Some(top)) = (base.as_object_mut(), top.as_object()) {
        base.extend(top.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    base
}
