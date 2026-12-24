//! Cloth, hair, ribbons and droplets show where they have been, and detailed fire, splashes and the
//! sea's foam what the graphics card has simulated until then. A picture takes them there from
//! rest, tick by tick, as a film does on the way to a shot
//! (docs/cinema.md#stills-and-clips). Mirrors `follow` in `tests/runtime/harness.mjs`.
use super::{ProgressTracker, diagnose::wait_on, session::HeadlessView};
use crate::{bundle::Res, runtime::parse};
use render::{Game, Renderer};
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

/// Ticks from rest before a picture. Keep in step with `LEAD` in `plugins/cinema/src/lead.rs`.
const LEAD: u32 = 480;

/// How to look at the simulation at the tick that it is at.
pub(super) type Lens<'a> = &'a dyn Fn(&Game) -> Res<Value>;

/// The way to the last picture. The next one can go on from there if its own way starts at the same
/// tick and with the same camera.
pub(super) struct Way {
    from: u32,
    camera: Value,
    /// Whether the level has plugins with such a past, and cloth, hair or particles.
    plugins: bool,
    models: bool,
}

/// The level that the simulation is in and when it was entered.
fn level(game: &Game) -> (Value, u32) {
    let mut status = parse(&game.level_status());
    (status["id"].take(), status["entered"].as_u64().unwrap_or(0) as u32)
}

/// Add what a draw needs in its options to show the way.
pub(super) fn attach(way: &Option<Way>, options: &mut Map<String, Value>) {
    let Some(way) = way else { return };
    for (name, there) in [("filmHistory", way.plugins), ("filmRun", way.models)] {
        if there {
            options.insert(name.into(), json!([0, way.from]));
        }
    }
}

/// Take what has a past to the game's tick, `models` with cloth, hair and particles. The next draws
/// each go on from there if `keep`.
fn step(r: &mut Renderer, game: &Game, way: &Way, lens: Lens, [plugins, models]: [bool; 2], keep: bool) -> Res<()> {
    let mut view = lens(game)?;
    let tick = game.tick();
    for (key, value) in [
        ("scale", json!(1)),
        ("alpha", json!(1)),
        ("seconds", json!(f64::from(tick) / 60.)),
        ("jitter", json!(false)),
        ("cut", json!(true)),
        ("clearGi", json!(false)),
        ("audit", json!(false)),
        ("shadowAttribution", json!(false)),
    ] {
        view[key] = value;
    }
    let run = json!([0, way.from]);
    if models {
        view["filmRun"] = run.clone();
        r.film_simulation_step(game, &view.to_string(), keep)?;
        view["filmRun"] = Value::Null;
    }
    if plugins {
        view["filmHistory"] = run;
        r.film_history_step(game, &view.to_string(), false)?;
    }
    if tick.is_multiple_of(16) {
        // Bound the backlog.
        wait_on(r, r.linear_pixels(0, 0, 1, 1))?;
    }
    Ok(())
}

/// Go to `tick` with `advance`, which takes the game there. What the last picture has come to goes
/// along, so that the next one doesn't have to come back for it.
pub(super) fn along(
    view: &mut HeadlessView,
    game: &mut Game,
    way: &Option<Way>,
    camera: &Value,
    lens: Lens,
    tick: u32,
    mut advance: impl FnMut(&mut HeadlessView, &mut Game, u32) -> Res<()>,
) -> Res<()> {
    if let Some(way) = way.as_ref().filter(|way| way.camera == *camera && game.tick() < tick) {
        let here = level(game);
        // The draws of the last picture moved the models on from the tick before it, each anew.
        if let Some(r) = view.spatial_mut().filter(|_| way.models) {
            step(r, game, way, lens, [false, true], game.tick() + 1 == tick)?;
        }
        while game.tick() + 1 < tick {
            let next = game.tick() + 1;
            advance(view, game, next)?;
            // Another level brings other plugins and models.
            if game.tick() != next || level(game) != here {
                break;
            }
            if let Some(r) = view.spatial_mut() {
                step(r, game, way, lens, [way.plugins, way.models], next + 1 == tick)?;
            }
        }
    }
    advance(view, game, tick)
}

/// Where the way to a picture of `tick` starts, unless its level was entered later.
pub(super) fn start(tick: u32) -> u32 {
    tick.saturating_sub(LEAD)
}

/// Bring everything with a past to the tick before the game's, from which the next draws go on.
/// Without a `start` it is that of the last picture, as for the frames of one clip. A `bare` picture
/// shows no plugins.
#[allow(clippy::too_many_arguments)]
pub(super) fn follow(
    r: &mut Renderer,
    game: &mut Game,
    way: &mut Option<Way>,
    camera: &Value,
    lens: Lens,
    start: Option<u32>,
    bare: bool,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<()> {
    let last = way.take();
    let (plugins, models) = (r.film_history(game) && !bare, r.film_simulates());
    if !plugins && !models {
        return Ok(());
    }
    let tick = game.tick();
    let from = start.or(last.as_ref().map(|way| way.from)).unwrap_or_else(|| self::start(tick)).max(level(game).1);
    let last = last.filter(|way| way.from == from);
    let next = Way { from, camera: camera.clone(), plugins, models };
    // The last tick that each is at.
    let mut at = [tick as i32 - 1; 2];
    if plugins {
        at[0] = r.film_history_open(0, from, tick, !last.as_ref().is_some_and(|way| way.plugins && way.camera == *camera))?;
    }
    if models && tick > from {
        // These don't depend on the camera, so the next view of a tick takes them over.
        at[1] = r.film_simulation_open(0, from, &[tick - 1], !last.as_ref().is_some_and(|way| way.models))?[0];
    }
    let first = (at[0].min(at[1]) + 1) as u32;
    if first < tick {
        game.seek(first)?;
        while game.tick() < tick {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            let now = game.tick();
            step(r, game, &next, lens, at.map(|at| at < now as i32), now + 1 == tick)?;
            progress.step_tick();
            game.advance(1)?;
        }
    }
    *way = Some(next);
    Ok(())
}
