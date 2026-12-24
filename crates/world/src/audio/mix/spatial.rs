use super::*;
use crate::audio::acoustics::Head;

#[derive(Clone, Copy)]
pub(in crate::audio) struct Key {
    pub sample: u64,
    pub cut: bool,
    pub gains: Gains,
    pub tension: f32,
    pub send: f32,
    pub zone_sends: [f32; zone::MAX_ZONES],
    eye: Vec3,
    forward: Vec3,
    side: Vec3,
    velocity: Option<Vec3>,
}
impl Key {
    pub fn new(v: &Listener, zones: &[Zone]) -> Result<Self> {
        let sample = when(v.sample, v.tick)?;
        if !point(v.eye)
            || !point(v.target)
            || v.roll.abs() > 1000.
            || !v.roll.is_finite()
            || !(0.0..=1.).contains(&v.tension)
            || !v.gains.valid()
            || v.velocity.is_some_and(|v| !v.iter().all(|x| x.abs() <= 1000.))
        {
            return Err("invalid listener coordinates, roll, tension or gains".into());
        }
        let eye = Vec3::from(v.eye);
        let forward = (Vec3::from(v.target) - eye)
            .try_normalize()
            .ok_or("listener target coincides with eye")?;
        let pole = if let Some(axis) = v.up {
            let up = Vec3::from(axis)
                .try_normalize()
                .ok_or("listener up must be a finite nonzero vector")?;
            if forward.cross(up).length_squared() <= 1e-10 {
                return Err("listener up parallel to view".into());
            }
            up
        } else if forward.y.abs() > 0.99995 {
            -Vec3::Z
        } else {
            Vec3::Y
        };
        let right = forward.cross(pole).normalize();
        let up = right.cross(forward);
        let rot = Vec2::from_angle(v.roll);
        let side = right * rot.x + up * rot.y;
        let (zone_sends, send) = zone::zone_sends(zones, v.eye);
        Ok(Self {
            sample,
            cut: v.cut,
            gains: v.gains,
            tension: v.tension,
            send,
            zone_sends,
            eye,
            forward,
            side,
            velocity: v.velocity.map(Vec3::from),
        })
    }
    pub fn keys(listeners: &[Listener], zones: &[Zone]) -> Result<Vec<Self>> {
        if listeners.len() > crate::budgets::SAFE_MAX_COUNT {
            return Err(format!(
                "at most {} listener keys",
                crate::budgets::SAFE_MAX_COUNT
            ));
        }
        if listeners.is_empty() {
            return Ok(vec![Self::new(&Listener::default(), zones)?]);
        }
        let mut result = Vec::with_capacity(listeners.len());
        for listener in listeners {
            let key = Self::new(listener, zones)?;
            if result
                .last()
                .is_some_and(|prev: &Self| key.sample <= prev.sample)
            {
                return Err("listener keys must be strictly increasing".into());
            }
            result.push(key)
        }
        Ok(result)
    }
    fn head(&self, velocity: Vec3) -> Head {
        Head {
            eye: self.eye,
            forward: self.forward,
            right: self.side,
            velocity: self.velocity.unwrap_or(velocity),
        }
    }
    /// Metres per second from this key to the next, unless that one cuts.
    fn drift(&self, next: &Self) -> Vec3 {
        if next.cut || next.sample <= self.sample {
            Vec3::ZERO
        } else {
            (next.eye - self.eye) * (HZ / (next.sample - self.sample) as f32)
        }
    }
    pub fn moving(&self) -> bool {
        self.velocity.is_some()
    }
    /// Both ends of the glide from one key to the next.
    pub fn span(left: &Self, right: &Self) -> (Head, Head) {
        let drift = left.drift(right);
        if right.cut {
            (left.head(drift), left.head(drift))
        } else {
            (left.head(drift), right.head(drift))
        }
    }
    /// A single key for a stream, moving at the velocity it reports.
    pub fn still(&self) -> Head {
        self.head(Vec3::ZERO)
    }
    /// The listener at any sample. A cut holds the previous key until it lands.
    pub fn at(keys: &[Self], sample: u64) -> Head {
        let i = keys.partition_point(|k| k.sample <= sample).saturating_sub(1);
        let left = &keys[i];
        let Some(right) = keys.get(i + 1).filter(|_| sample >= left.sample) else {
            return left.still();
        };
        let drift = left.drift(right);
        if right.cut {
            return left.head(drift);
        }
        let t = (sample - left.sample) as f32 / (right.sample - left.sample) as f32;
        left.head(drift).lerp(&right.head(drift), t)
    }
    /// The listener at `sample` as rooms that stand still from `now` meet it: a
    /// cut on the way there may lead to another frame, so it waits just before.
    pub fn ahead(keys: &[Self], now: u64, sample: u64) -> Head {
        let next = keys.partition_point(|k| k.sample <= now);
        let cut = keys[next..].iter().take_while(|k| k.sample <= sample).find(|k| k.cut);
        Self::at(keys, cut.map_or(sample, |k| k.sample - 1))
    }
    /// The greatest listener speed anywhere on the path.
    pub fn speed(keys: &[Self]) -> f32 {
        let moving = keys.windows(2).map(|w| w[0].drift(&w[1]).length());
        let stated = keys.iter().filter_map(|k| k.velocity).map(Vec3::length);
        moving.chain(stated).fold(0., f32::max)
    }
    pub fn locate(&self, p: Option<[f32; 3]>, range: f32) -> Location {
        let Some(p) = p else {
            return Location::default();
        };
        let v = Vec3::from(p) - self.eye;
        let distance = v.length();
        let n = v / distance.max(0.001);
        let pan = n.dot(self.side).clamp(-0.97, 0.97);
        let behind = (-n.dot(self.forward)).clamp(0., 1.);
        let ratio = distance / range;
        let dry = 1. / (1. + ratio * ratio);
        Location {
            gain: dry * (1. - 0.14 * behind),
            pan,
            hz: 1300. + 17400. * dry.sqrt() * (1. - 0.78 * behind),
        }
    }
}
#[derive(Clone, Copy)]
pub(in crate::audio) struct Location {
    pub gain: f32,
    pub pan: f32,
    pub hz: f32,
}
impl Default for Location {
    fn default() -> Self {
        Self {
            gain: 1.,
            pan: 0.,
            hz: 20000.,
        }
    }
}
impl Location {
    pub fn interpolate(self, other: Self, t: f32) -> Self {
        Self {
            gain: lerp(self.gain, other.gain, t),
            pan: lerp(self.pan, other.pan, t),
            hz: lerp(self.hz, other.hz, t),
        }
    }
    /// Stereo equal-power folding, matching a moving StereoPannerNode.
    pub fn apply(self, x: Vec2, f: &mut Filter) -> Vec2 {
        let v = f.process(x * self.gain, self.hz);
        if self.pan == 0. {
            return v;
        }
        let turns = self.pan.abs() * 0.25;
        let rot = vec2(dsp::sin(0.25 - turns), dsp::sin(turns));
        if self.pan < 0. {
            vec2(v.x + v.y * rot.y, v.y * rot.x)
        } else {
            vec2(v.x * rot.x, v.y + v.x * rot.y)
        }
    }
}

#[cfg(test)]
mod orientation_tests {
    use super::*;

    #[test]
    fn resolved_up_preserves_pole_pan_without_double_bank() {
        let mut l = Listener { target: [0., -1., 0.], ..Default::default() };
        assert!(serde_json::to_value(&l).unwrap().get("up").is_none());
        let pan = |l: &Listener| Key::new(l, &[]).unwrap().locate(Some([1., 0., 0.]), 4.).pan;
        assert_eq!(pan(&l), 0.97); // default downward view faces screen up along -Z
        l.up = Some([0., 0., 1.]);
        assert_eq!(pan(&l), -0.97);
        l.roll = core::f32::consts::FRAC_PI_2;
        assert!(pan(&l).abs() < 1e-6);
        for invalid in [[0.; 3], [0., 1., 0.], [f32::NAN; 3]] {
            l.up = Some(invalid);
            assert!(Key::new(&l, &[]).is_err());
        }
    }
}

