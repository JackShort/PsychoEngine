//! Compact authoritative state for animation providers. Rendering interpolates
//! the two fixed motion samples without reading a prior camera or frame.
use super::*;
use crate::plugins::simulation::key;
use crate::{Arcade, Result, Role, Stage, State};
use solver::{Motion, facing, wrap};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub entity: u32,
    pub asset: u32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub human: Option<Binding>,
    pub horse: Option<Binding>,
}
impl Slot {
    pub fn bind(&mut self, placement: &Placement) {
        let target = Binding {
            entity: key(&placement.entity),
            asset: key(&placement.asset),
        };
        match placement.kind.as_str() {
            "human" => self.human = Some(target),
            "horse" => self.horse = Some(target),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    pub slot: Slot,
    pub motion: Motion,
    pub base: [f32; 3],
    pub seconds: f32,
    pub seed: f32,
    pub gesture: f32,
    pub ride: bool,
    pub visible: bool,
    pub size: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports: Option<[[f32; 3]; 4]>,
}

// Each fixed capture owns an opaque identity. A fork at the same tick has
// different input and must never use another drive's cached skin matrices.
// Identity has no bearing on serialization, equality or replay checksums.
#[derive(Clone, Debug, Default)]
struct Stamp(Option<Arc<()>>);
impl PartialEq for Stamp {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tracks {
    #[serde(skip)]
    prior: Stamp,
    #[serde(skip)]
    now: Stamp,
    pub(crate) previous: Vec<Drive>,
    pub(crate) current: Vec<Drive>,
}
impl Tracks {
    pub(crate) fn stamp(&self, previous: bool) -> Option<&Arc<()>> {
        if previous {
            self.prior.0.as_ref()
        } else {
            self.now.0.as_ref()
        }
    }
    pub fn is_empty(&self) -> bool {
        self.current.is_empty()
    }
    pub fn at(&self, index: usize, alpha: f32) -> Option<Drive> {
        let b = *self.current.get(index)?;
        if alpha >= 1. {
            return Some(b);
        }
        let old = *self.previous.get(index).unwrap_or(&b);
        if alpha <= 0. {
            return Some(old);
        }
        Some(old.blend(b, alpha))
    }
}

impl Drive {
    pub fn origin(&self) -> Vec3 {
        Vec3::from_array(self.base)
    }
    pub fn root(&self) -> Mat4 {
        Mat4::from_translation(self.origin()) * rot(self.motion.heading)
    }
    pub fn retirement(&self) -> Mat4 {
        if self.size == 1. {
            return Mat4::IDENTITY;
        }
        Mat4::from_translation(self.origin())
            * Mat4::from_scale(Vec3::splat(self.size))
            * Mat4::from_translation(-self.origin())
    }
    fn blend(self, mut new: Self, t: f32) -> Self {
        let f = |a: f32, b: f32| a + (b - a) * t;
        let v =
            |a: [f32; 3], b: [f32; 3]| Vec3::from_array(a).lerp(Vec3::from_array(b), t).to_array();
        let a = self.motion;
        let b = &mut new.motion;
        b.cycle = (a.cycle + ((b.cycle - a.cycle + 0.5).rem_euclid(1.) - 0.5) * t).rem_euclid(1.);
        b.heading = a.heading + wrap(b.heading - a.heading) * t;
        b.speed = f(a.speed, b.speed);
        b.guard = f(a.guard, b.guard);
        new.base = v(self.base, new.base);
        new.seconds = f(self.seconds, new.seconds);
        new.gesture = f(self.gesture, new.gesture);
        new.size = f(self.size, new.size);
        if let (Some(a), Some(b)) = (self.supports, new.supports) {
            new.supports = Some(std::array::from_fn(|i| v(a[i], b[i])));
        }
        new
    }
}

impl Arcade {
    pub fn capture_ensemble(&mut self, stage: &Stage, state: &State) -> Result<()> {
        let Some(catalog) = crate::plugins::simulation::bones::ensemble(stage) else {
            return Ok(());
        };
        if catalog.slots.is_empty() {
            return Ok(());
        }
        let n = state.units.len() + usize::from(state.walker.is_some());
        if n != catalog.slots.len() {
            return Err("fixed actor placement count changed".into());
        }
        let tracks = &mut self.ensemble;
        tracks.prior = std::mem::replace(&mut tracks.now, Stamp(Some(Arc::new(()))));
        std::mem::swap(&mut tracks.previous, &mut tracks.current);
        tracks.current.clear();
        tracks.current.reserve(n);
        let seconds = state.tick as f32 / crate::HZ as f32;
        for (i, slot) in catalog.slots.iter().copied().enumerate() {
            let old = tracks.previous.get(i).copied();
            let mut motion = old.map_or_else(Motion::default, |v| v.motion);
            let (pos, dir, seed, ride, gesture, visible, size) = if let Some(w) = &state.walker {
                motion.track(
                    state,
                    old.is_none(),
                    0.37,
                    w.dir,
                    w.walked,
                    (w.p - w.prev).len(),
                    false,
                    false,
                    None,
                );
                (w.p, w.dir, 0.37, false, 0., true, 1.)
            } else {
                let u = &state.units[i];
                let seed = (crate::mix(i as u32 * 915 + 4191) % 65536) as f32 / 65536.;
                let ride = state.groups[u.group].role == Role::Cavalry;
                let gesture = if u.gesture > 0 {
                    sin((state.tick.saturating_sub(u.gesture) as f32 * 0.102).min(PI))
                } else {
                    0.
                };
                motion.sample(i, state, old.is_none(), seed);
                let age = state.tick.saturating_sub(u.out_at);
                let size = if u.alive() {
                    1.
                } else {
                    1. - landscape::smooth(0., 36., age as f32) * 0.999
                };
                (
                    u.p,
                    u.dir,
                    seed,
                    ride,
                    gesture,
                    u.alive() || age <= 36,
                    size,
                )
            };
            if let Some(last) = old {
                let limit = if ride { 4.4 } else { 7.8 } / crate::HZ as f32;
                motion.heading = wrap(
                    last.motion.heading
                        + wrap(facing(dir) - last.motion.heading).clamp(-limit, limit),
                );
            }
            let [x, z] = pos.xy();
            let base = stage.terrain.position(x, z).to_array();
            let supports = if let Some(old) = old.filter(|v| v.visible && visible) {
                catalog.supports(&stage.terrain, tracks.stamp(true), i, old)?
            } else {
                None
            };
            tracks.current.push(Drive {
                slot,
                motion,
                base,
                seconds,
                seed,
                gesture,
                ride,
                visible,
                size,
                supports,
            });
        }
        if tracks.previous.is_empty() {
            tracks.previous.clone_from(&tracks.current)
        }
        Ok(())
    }
}
