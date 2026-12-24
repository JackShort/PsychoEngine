//! Detailed fire, splashes and the sea's foam show what the graphics card has simulated until then.
//! A picture takes them there from rest, tick by tick, as a film does on the way to a shot
//! (docs/cinema.md#fire-splashes-and-foam). Mirrors `installHistory` in `tests/runtime/harness.mjs`.
use super::{ProgressTracker, diagnose::wait_on, session::HeadlessView};
use crate::{bundle::Res, runtime::parse};
use render::{Game, Renderer};
use serde_json::{Value, json};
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
}

/// The level that the simulation is in and when it was entered.
fn level(game: &Game) -> (Value, u32) {
    let mut status = parse(&game.level_status());
    (status["id"].take(), status["entered"].as_u64().unwrap_or(0) as u32)
}

/// What a draw needs in its options to show the way.
pub(super) fn option(way: &Option<Way>) -> Option<Value> {
    way.as_ref().map(|way| json!([0, way.from]))
}

fn step(r: &mut Renderer, game: &Game, from: u32, lens: Lens) -> Res<()> {
    let mut view = lens(game)?;
    let tick = game.tick();
    for (key, value) in [
        ("scale", json!(1)),
        ("alpha", json!(1)),
        ("seconds", json!(f64::from(tick) / 60.)),
        ("jitter", json!(false)),
        ("cut", json!(true)),
        ("clearGi", json!(true)),
        ("audit", json!(false)),
        ("shadowAttribution", json!(false)),
        ("filmHistory", json!([0, from])),
    ] {
        view[key] = value;
    }
    r.film_history_step(game, &view.to_string(), false)?;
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
    if let Some(way) = way.as_ref().filter(|way| way.camera == *camera) {
        let here = level(game);
        while game.tick() + 1 < tick {
            let next = game.tick() + 1;
            advance(view, game, next)?;
            // Another level brings other plugins.
            if game.tick() != next || level(game) != here {
                break;
            }
            if let Some(r) = view.spatial_mut() {
                step(r, game, way.from, lens)?;
            }
        }
    }
    advance(view, game, tick)
}

/// Where the way to a picture of `tick` starts, unless its level was entered later.
pub(super) fn start(tick: u32) -> u32 {
    tick.saturating_sub(LEAD)
}

/// Bring the plugins to the tick before the game's, which the next draw steps itself. Without a
/// `start` it is that of the last picture, as for the frames of one clip.
#[allow(clippy::too_many_arguments)]
pub(super) fn follow(
    r: &mut Renderer,
    game: &mut Game,
    way: &mut Option<Way>,
    camera: &Value,
    lens: Lens,
    start: Option<u32>,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<()> {
    let last = way.take();
    if !r.film_history(game) {
        return Ok(());
    }
    let tick = game.tick();
    let from = start.or(last.as_ref().map(|way| way.from)).unwrap_or_else(|| self::start(tick)).max(level(game).1);
    let afresh = last.is_none_or(|way| way.from != from || way.camera != *camera);
    *way = Some(Way { from, camera: camera.clone() });
    let next = (r.film_history_open(0, from, tick, afresh)? + 1) as u32;
    if next >= tick {
        return Ok(());
    }
    game.seek(next)?;
    while game.tick() < tick {
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        step(r, game, from, lens)?;
        progress.step_tick();
        game.advance(1)?;
    }
    Ok(())
}
