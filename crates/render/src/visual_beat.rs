//! A crowd in the distance keeps each pose for a few pictures.
//!
//! To pose a character and to fit the boxes that stand for it in the bounce
//! light costs the same at any size. Up to `BUDGET` every character is posed
//! for every picture. Beyond it, those whose limbs would move less than a pixel
//! meanwhile keep their pose for up to `LONGEST` pictures, the smallest first
//! and longest. They take turns, so that every picture has as much to do.
//!
//! What is kept goes along with the character: its bounds and its boxes only
//! move. Their number stays, so no light probe starts again because of it.
//! Nothing is kept across a cut, in a film, while time stands still, or for a
//! character with cloth or simulated hair. The simulation poses on its own and
//! knows nothing of this.
use super::*;

/// The work that a picture always does, in joints that play one clip. Posed and
/// with their boxes they take one thread about 0.8 ms.
const BUDGET: usize = 8000;
const LONGEST: u32 = 4;
/// The most that a limb may lag behind, in pixels, the gentlest limit first.
const LAGS: [f32; 4] = [0.25, 0.5, 0.75, 1.];
/// How fast a limb moves against its body when somebody walks, in body sizes a second.
const STRIDE: f32 = 0.7;
/// Beyond this much of a turn the boxes are fitted again.
const TURN: f32 = 0.05;

/// What a piece keeps with the pose.
#[derive(Default)]
pub(super) struct Row {
    pub bounds: Bounds,
    pub solid: Bounds,
    pub offset: Option<Bounds>,
    /// Only those of a skin. The others have planes, which lie in the world.
    pub leaves: Option<rest::Leaves>,
}
/// What a part keeps until it is posed again.
#[derive(Default)]
pub(super) struct Held {
    /// Where the part stood then.
    pub world: Mat4,
    pub rows: Vec<Row>,
}
impl Held {
    /// How far the part has gone and turned since, unless it has turned too much.
    pub fn moved(&self, world: Mat4) -> Option<Moved> {
        let by = world - self.world;
        let turn = [by.x_axis, by.y_axis, by.z_axis].map(|c| c.length_squared()).iter().sum::<f32>().sqrt();
        (turn <= TURN && by.is_finite()).then(|| Moved { by: by.w_axis.truncate(), turn, from: self.world.w_axis.truncate() })
    }
}
#[derive(Clone, Copy)]
pub(super) struct Moved {
    by: Vec3,
    turn: f32,
    from: Vec3,
}
impl Moved {
    /// A box that holds what `b` held, wherever the turn has taken it.
    pub fn around(&self, b: Bounds) -> Bounds {
        let reach = (b.lo - self.from).abs().max((b.hi - self.from).abs()).length() * self.turn;
        Bounds { lo: b.lo + self.by - reach, hi: b.hi + self.by + reach }
    }
    pub fn along(&self, b: Bounds) -> Bounds {
        Bounds { lo: b.lo + self.by, hi: b.hi + self.by }
    }
    pub fn leaf(&self, mut proxy: BoxProxy) -> BoxProxy {
        for (i, by) in self.by.to_array().into_iter().enumerate() {
            proxy.min[i] += by;
            proxy.max[i] += by;
        }
        proxy
    }
}

/// How often an actor is posed.
#[derive(Clone, Copy)]
pub(super) struct Beat {
    /// Its work and its size on screen in the last picture. Zero for one that is always posed.
    pub load: usize,
    pub px: f32,
    /// Posed once in so many pictures.
    pub every: u32,
    /// For how many pictures it has kept its pose.
    since: u32,
    pub holds: bool,
}
impl Default for Beat {
    fn default() -> Self {
        Self { load: 0, px: f32::MAX, every: 1, since: 0, holds: false }
    }
}
#[derive(Default)]
pub(super) struct Beats {
    picture: u32,
    seconds: f32,
    /// Set by tests in place of `BUDGET`.
    #[cfg(test)]
    pub budget: Option<usize>,
}
impl Beats {
    fn budget(&self) -> usize {
        #[cfg(test)]
        if let Some(n) = self.budget {
            return n;
        }
        BUDGET
    }
    /// Decide for every actor whether it keeps its pose in the picture at `seconds`.
    pub fn plan(&mut self, roots: &mut [Root], paced: impl Iterator<Item = usize> + Clone, seconds: f32, all: bool) {
        self.picture = self.picture.wrapping_add(1);
        let step = seconds - std::mem::replace(&mut self.seconds, seconds);
        let load: usize = paced.clone().map(|i| roots[i].beat.load).sum();
        if all || !(step > 0. && step < 0.1) || load <= self.budget() {
            for i in paced {
                let r = &mut roots[i];
                (r.beat.every, r.beat.since, r.beat.holds) = (1, 0, false);
            }
            return;
        }
        let every = |b: &Beat, lag: f32| match b.load {
            0 => 1,
            _ => 1 + (lag / (STRIDE * b.px.max(1.) * step)).min((LONGEST - 1) as f32) as u32,
        };
        let work = |lag: f32| paced.clone().map(|i| roots[i].beat.load / every(&roots[i].beat, lag) as usize).sum::<usize>();
        let lag = LAGS.into_iter().find(|&lag| work(lag) <= self.budget()).unwrap_or(LAGS[LAGS.len() - 1]);
        for i in paced {
            let b = &mut roots[i].beat;
            b.every = every(b, lag);
            // Neighbours in the list are posed in different pictures.
            b.holds = !(self.picture.wrapping_add(i as u32)).is_multiple_of(b.every) && b.since + 1 < b.every;
            b.since = if b.holds { b.since + 1 } else { 0 };
        }
    }
}
/// The work of a part, in joints that play one clip. A blend of clips makes the pose dearer,
/// but not the boxes.
pub(super) fn load(rig: &Rig, blends: bool) -> usize {
    (rig.nodes.len() + rig.joint_count()) / 2 * if blends { 3 } else { 2 } / 2
}
