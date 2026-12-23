//! Plugins such as detailed fire or a rough sea step a simulation on the GPU and show where it
//! has come to. A film takes them there from rest before it draws an exposure, one tick at a
//! time, and keeps what they had come to so that every pass goes on from the same state.
use super::cinema::{Film, Run};
use super::*;
use crate::plugin::{GpuCtx, HeldHistory, Kept, RenderStage};

#[derive(Default)]
pub(super) struct PluginLead {
    /// Which plugins of the level the exposure at hand needs a history for.
    keeps: Vec<bool>,
    held: Vec<Moment>,
    at: Option<Place>,
    advancing: bool,
    clock: u32,
}

/// Where the plugins are now: the last tick they stepped, or the one before the run starts.
#[derive(Clone, Copy)]
struct Place {
    run: Run,
    tick: i64,
    /// Whether a draw has taken them there, with a camera inside the shutter.
    drawn: bool,
}

struct Moment {
    run: Run,
    tick: i64,
    /// How far the origin of a streamed world had moved then.
    origin: Vec3,
    used: u32,
    keeps: Vec<bool>,
    plugins: Vec<HeldHistory>,
}

impl Moment {
    fn bytes(&self) -> usize {
        self.plugins.iter().map(HeldHistory::bytes).sum()
    }
}

/// Memory for moments beyond the one the exposure at hand needs. Detailed fluids take 15 MiB
/// each, a sea 3 MiB.
const HISTORY_BYTES: usize = 128 << 20;
/// Ticks between the moments held for a shot that runs backwards or is drawn again.
const HISTORY_STRIDE: i64 = 64;
fn on_stride(run: Run, tick: i64) -> bool {
    (tick - i64::from(run.1)) % HISTORY_STRIDE == 0
}

/// How many of the moments that only one exposure asked for stay: a frame shows itself and, for
/// its motion, the one before, on either side of a cut.
const HISTORY_FRAMES: usize = 4;

/// The moments to let go of, given the last use, tick and bytes of each and whether a stride
/// ended there. Those of single frames go first, then the least used and earliest until the
/// rest fit. The last one stays.
fn surplus(held: &[(u32, i64, usize, bool)], limit: usize) -> Vec<usize> {
    let last = held.len().saturating_sub(1);
    let mut order = (0..last).collect::<Vec<_>>();
    order.sort_by_key(|&i| (held[i].0, held[i].1));
    let frames = order.iter().filter(|&&i| !held[i].3).count() + usize::from(held.last().is_some_and(|m| !m.3));
    let (mut spare, mut total) = (frames.saturating_sub(HISTORY_FRAMES), held.iter().map(|m| m.2).sum::<usize>());
    let mut out = vec![];
    for &i in order.iter().filter(|&&i| !held[i].3) {
        if spare > 0 {
            spare -= 1;
            out.push(i);
            total -= held[i].2;
        }
    }
    for i in order {
        if total > limit && !out.contains(&i) {
            out.push(i);
            total -= held[i].2;
        }
    }
    out.sort_unstable();
    out
}

impl PluginLead {
    pub(super) fn bytes(&self) -> usize {
        self.held.iter().map(Moment::bytes).sum()
    }
    pub(super) fn advancing(&self) -> bool {
        self.advancing
    }
    /// The plugins are other ones, or were drawn without a run.
    pub(super) fn leave(&mut self) {
        self.at = None;
    }
}

fn started<'a>(film: &'a mut Option<Film>) -> JsResult<&'a mut PluginLead> {
    film.as_mut().map(Film::plugins).ok_or_else(|| err("film not started"))
}

#[wasm_bindgen]
impl Renderer {
    /// Whether a plugin shows at the game's tick what it has simulated on the GPU until then. The
    /// draws of the exposure then name the run as `filmHistory`.
    #[wasm_bindgen(js_name = filmHistory)]
    pub fn film_history(&mut self, game: &Game) -> bool {
        let Some(film) = &mut self.film else { return false };
        let keeps = self.native_plugins.iter()
            .map(|p| p.keeps_history(game.run.plugin_state(p.id())))
            .collect::<Vec<_>>();
        let any = keeps.contains(&true);
        let lead = film.plugins();
        if lead.keeps != keeps {
            lead.keeps = keeps;
            lead.at = None;
        }
        any
    }

    /// Bring the plugins as near to the start of `tick` as is known, for a draw of it, and return
    /// the last tick they have stepped. `afresh` starts an exposure, which must not go on from
    /// where the draws of another ended.
    #[wasm_bindgen(js_name = filmHistoryOpen)]
    pub fn film_history_open(&mut self, shot: u32, from: u32, tick: u32, afresh: bool) -> JsResult<i32> {
        let (run, tick) = (Run(shot, from), i64::from(tick));
        let lead = started(&mut self.film)?;
        lead.clock += 1;
        let live = lead.at.filter(|p| !afresh && p.run == run && (p.tick < tick || p.drawn && p.tick == tick));
        let held = (0..lead.held.len())
            .filter(|&i| lead.held[i].run == run && lead.held[i].tick < tick && lead.held[i].keeps == lead.keeps)
            .max_by_key(|&i| lead.held[i].tick);
        if live.is_none() {
            let mut place = Place { run, tick: i64::from(from) - 1, drawn: false };
            if let Some(i) = held {
                let m = &mut lead.held[i];
                m.used = lead.clock;
                place.tick = m.tick;
            }
            lead.at = Some(place);
            self.put_history(held)?;
        }
        Ok(started(&mut self.film)?.at.map_or(-1, |p| p.tick as i32))
    }

    /// Step the plugins to the game's tick, from the one before, and draw nothing. `keep` holds
    /// the result for the exposure at hand.
    #[wasm_bindgen(js_name = filmHistoryStep)]
    pub fn film_history_step(&mut self, game: &Game, options: &str, keep: bool) -> JsResult<()> {
        started(&mut self.film)?.advancing = true;
        // Between two samples of an exposure their light goes on.
        let light = (self.light_frame, self.generation);
        let outcome = self.draw(game, options);
        (self.light_frame, self.generation) = light;
        let lead = started(&mut self.film)?;
        lead.advancing = false;
        outcome?;
        let Place { run, tick, drawn } = lead.at.ok_or_else(|| err("the plugins did not step"))?;
        if drawn || !keep && !on_stride(run, tick) {
            return Ok(());
        }
        let mut commands = self.device.create_command_encoder(&Default::default());
        let plugins = self.native_plugins.iter().zip(&lead.keeps)
            .map(|(p, &keeps)| if keeps { HeldHistory::copy(&self.device, &mut commands, p.as_ref()) } else { HeldHistory::default() })
            .collect();
        self.queue.submit([commands.finish()]);
        lead.held.retain(|m| m.run != run || m.tick != tick);
        let origin = game.run.frame_shift().into();
        lead.held.push(Moment { run, tick, origin, used: lead.clock, keeps: lead.keeps.clone(), plugins });
        let sizes = lead.held.iter().map(|m| (m.used, m.tick, m.bytes(), on_stride(m.run, m.tick))).collect::<Vec<_>>();
        for i in surplus(&sizes, HISTORY_BYTES).into_iter().rev() {
            lead.held.remove(i);
        }
        Ok(())
    }
}

impl Renderer {
    /// Put the plugins where they were at a held moment, or at rest.
    fn put_history(&mut self, held: Option<usize>) -> JsResult<()> {
        let lead = started(&mut self.film)?;
        let held = held.map(|i| &lead.held[i]);
        let extent = [self.targets.color.width, self.targets.color.height];
        let gpu = GpuCtx { device: &self.device, queue: &self.queue, hdr_format: HDR, depth_format: DEPTH, extent,
            frame_bind_group_layout: &self.program.plugin_frame_layout };
        let mut commands = self.device.create_command_encoder(&Default::default());
        for (i, plugin) in self.native_plugins.iter_mut().enumerate().filter(|(i, _)| lead.keeps[*i]) {
            plugin.resume(&gpu, held.map(|m| Kept { tick: m.tick as u32, origin: m.origin, size: m.plugins[i].size }));
            HeldHistory::restore(held.map(|m| &m.plugins[i]), &self.device, &mut commands, &plugin.history());
        }
        self.queue.submit([commands.finish()]);
        Ok(())
    }

    /// The plugins that this draw of a film shows with their history. Without a run they start
    /// again, as in any other draw.
    pub(super) fn film_history_draw(&mut self, game: &Game, run: Option<Run>) -> JsResult<Vec<bool>> {
        let Some(film) = &mut self.film else { return Ok(vec![]) };
        let lead = film.plugins();
        let Some(run) = run else {
            lead.at = None;
            return Ok(vec![]);
        };
        let tick = i64::from(game.run.state.tick);
        lead.at.filter(|p| p.run == run && (p.tick == tick && p.drawn || p.tick + 1 == tick))
            .ok_or_else(|| err(format!("the film did not step its plugins to tick {tick}")))?;
        lead.at = Some(Place { run, tick, drawn: true });
        Ok(lead.keeps.clone())
    }

    /// The part of a draw that steps the plugins by one tick.
    pub(super) fn advance_history(&mut self, game: &Game, f: &Frame, camera: &Camera, alpha: f32) -> JsResult<()> {
        let tick = game.run.state.tick;
        let lead = started(&mut self.film)?;
        let place = lead.at.filter(|p| Some(p.run) == camera.film_history && p.tick + 1 == i64::from(tick))
            .ok_or_else(|| err(format!("the film cannot step its plugins to tick {tick}")))?;
        lead.at = Some(Place { tick: i64::from(tick), ..place });
        let keeps = lead.keeps.clone();
        let extent = [self.targets.color.width, self.targets.color.height];
        self.prepare_native_plugins_for_frame(game, f, extent, camera.seconds, 1. / world::HZ as f32, tick, alpha,
            false, true, false, true, &keeps, true);
        let mut commands = self.device.create_command_encoder(&Default::default());
        let (v, i) = (&self.targets, (self.frames % 2) as usize);
        encode_kept_plugins(&mut self.native_plugins, RenderStage::PreCompute, &mut commands, &self.device, &self.queue,
            &self.program, &self.steady, &v.depth, &v.motion, &v.color, &self.bind.plugin_frame[i], None, Some(&keeps));
        self.queue.submit([commands.finish()]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn moments_go_by_last_use_and_the_newest_stays() {
        let m = |used, tick| (used, tick, 10, true);
        assert!(surplus(&[m(1, 3), m(2, 4)], 20).is_empty());
        assert_eq!(surplus(&[m(2, 9), m(1, 3), m(1, 1), m(2, 4)], 20), [1, 2]);
        // Of one way through a shot, its end is worth the most to a shot that runs backwards.
        assert_eq!(surplus(&[m(1, 0), m(1, 64), m(1, 128), m(1, 150)], 25), [0, 1]);
        assert!(surplus(&[m(1, 3)], 5).is_empty());
        // Frames that have passed do not push the strides out.
        let f = |used, tick| (used, tick, 10, false);
        assert_eq!(surplus(&[m(1, 64), f(3, 90), f(2, 91), f(4, 89), f(5, 88), f(6, 87)], 100), [2]);
    }
}
