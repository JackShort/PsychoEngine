//! A new fade starts at the composed source pose, even when its predecessor
//! is still moving. Keep only clocks and clip identities in the recording.
use super::{Animation, Presentation, Transition, advance};
use serde::{Deserialize, Serialize};

// At most eight base samples even under a new request every tick. This
// matches the separate layer limit and needs only two reusable poses.
const MAX_PRIOR: usize = 6;

#[cfg(test)]
#[path = "fades/tests.rs"]
mod tests;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    pub clip: Transition,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub looping: Option<bool>,
    // Fraction of this branch left after an older mix was compacted.
    retain: f32,
}
impl Source {
    pub fn weight(&self) -> f32 {
        let t = self.clip.weight();
        if self.retain == 1. {
            t
        } else {
            1. - (1. - t) * self.retain
        }
    }
}

/// Oldest first. Only the simulation may introduce a previous clip, never
/// script input. Simple fades keep their existing serialized representation.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(try_from = "Vec<Source>")]
pub struct FadeHistory(Vec<Source>);

impl TryFrom<Vec<Source>> for FadeHistory {
    type Error = String;
    fn try_from(v: Vec<Source>) -> Result<Self, String> {
        if v.len() > MAX_PRIOR
            || v.iter().any(|s| {
                let t = &s.clip;
                !(0.0..=1.).contains(&s.retain)
                    || !t.seconds.is_finite()
                    || !(0.0..=32.).contains(&t.rate)
                    || !(0.0..=60.).contains(&t.duration)
                    || !(0.0..t.duration).contains(&t.elapsed)
                    || t.clip.as_ref().is_some_and(|id| !super::valid_name(id))
            })
        {
            return Err("invalid or oversized fade history".into());
        }
        Ok(Self(v))
    }
}

impl Transition {
    pub(super) fn step(&mut self) {
        self.seconds = advance(self.seconds, self.rate);
        self.elapsed = advance(self.elapsed, 1.);
    }
    fn between(&self, t: f32) -> Self {
        let mut next = self.clone();
        next.step();
        next.seconds = self.seconds + (next.seconds - self.seconds) * t;
        next.elapsed = self.elapsed + (next.elapsed - self.elapsed) * t;
        next
    }
}

impl FadeHistory {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
    pub(crate) fn sources(&self) -> &[Source] {
        &self.0
    }

    pub(crate) fn replace(
        &mut self,
        current: &mut Option<Transition>,
        next: Option<Transition>,
        looping: Option<bool>,
    ) {
        let old = std::mem::replace(current, next);
        if let (Some(_), Some(source)) = (current.as_ref(), old) {
            self.hold(source, looping);
        } else {
            self.0.clear();
        }
    }

    fn hold(&mut self, clip: Transition, looping: Option<bool>) {
        self.0.push(Source {
            clip,
            looping,
            retain: 1.,
        });
        if self.len() <= MAX_PRIOR {
            return;
        }

        // Product of subsequent residuals gives the contribution of each
        // source. Keep the newest transition. Fold the least visible older
        // source into its successor, preserving all other scalar weights.
        let mut remaining = 1.;
        let mut weakest = (0, f32::INFINITY);
        for i in (0..self.len()).rev() {
            let w = self.0[i].weight();
            if i + 1 < self.len() && remaining * w < weakest.1 {
                weakest = (i + 1, remaining * w);
            }
            remaining *= 1. - w;
        }
        let index = if remaining <= weakest.1 { 0 } else { weakest.0 };
        let dropped = self.0.remove(index);
        if index > 0 {
            self.0[index - 1].retain *= 1. - dropped.weight();
        }
    }

    fn trim(&mut self) {
        if let Some(i) = self
            .0
            .iter()
            .rposition(|s| s.clip.elapsed >= s.clip.duration || s.retain == 0.)
        {
            self.0.drain(..=i);
        }
    }
    pub(super) fn step(&mut self, active: bool) {
        if !active {
            self.0.clear();
        } else if !self.is_empty() {
            for s in &mut self.0 {
                s.clip.step()
            }
            self.trim();
        }
    }

    /// Contact predictors and extracted displacement follow the same
    /// chronological local-space mix as the skeleton and morph channels.
    pub(crate) fn carry<T: Copy>(
        &self,
        target: T,
        mut sample: impl FnMut(&Source) -> Option<T>,
        mut mix: impl FnMut(T, T, f32) -> T,
    ) -> T {
        let mut from = None;
        for s in &self.0 {
            let next = sample(s).unwrap_or(target);
            let blended = from.map_or(next, |(p, w)| mix(p, next, w));
            from = Some((blended, s.weight()));
        }
        from.map_or(target, |(p, w)| mix(p, target, w))
    }
}

impl Animation {
    /// On the tick where a script changes clips, the source has already
    /// advanced once. Recover the interval, including the final fractional
    /// tick of a fade, instead of displaying the endpoint for every sample.
    pub(super) fn subframe(&mut self, current: &Presentation, old: &Presentation, t: f32) {
        if t >= 1. {
            return;
        }
        let last = old.animation.as_ref();
        self.inertialize = super::Inertialize::subframe_from(
            self.inertialize.as_deref(),
            last.and_then(|a| a.inertialize.as_deref()),
            t,
        );
        let before = last.and_then(|a| a.transition.as_ref());
        let switched =
            old.clip != current.clip || self.locomotion.as_ref().is_some_and(|g| g.jumped);
        let starting = self
            .transition
            .as_ref()
            .is_some_and(|b| switched && b.elapsed == 0. && b.clip == old.clip);
        if starting {
            let b = self.transition.as_mut().unwrap();
            b.seconds = old.seconds + (b.seconds - old.seconds) * t;
        } else if switched {
            return;
        }
        let (Some(last), Some(a)) = (last, before) else {
            return;
        };
        if !starting {
            if let Some(b) = self.transition.as_mut() {
                if b.clip != a.clip || b.elapsed <= a.elapsed {
                    return;
                }
                b.seconds = a.seconds + (b.seconds - a.seconds) * t;
                b.elapsed = a.elapsed + (b.elapsed - a.elapsed) * t;
            } else if advance(a.elapsed, 1.) >= a.duration {
                let ended = a.between(t);
                if ended.elapsed >= ended.duration {
                    return;
                }
                self.transition = Some(ended);
            } else {
                return;
            }
        }
        self.history.clone_from(&last.history);
        for s in &mut self.history.0 {
            s.clip = s.clip.between(t);
        }
        if starting {
            self.history.hold(
                a.between(t),
                last.locomotion.as_ref().map(|g| g.previous_looping),
            );
        }
        self.history.trim();
    }
}
