//! Reconstructible particle emission. Only counts cross the simulation boundary.
//! GPU state is cosmetic. No device, mutable RNG, or previous frame is required.
use crate::{Emitter, Project, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_CAPACITY: u32 = 32768;
pub const MAX_SOURCE: u32 = 8192;
pub const MAX_TRAIL_SAMPLES: usize = 4096;
/// Metres. A sheet of a large explosion or a dust storm fills most of a view.
pub const MAX_RADIUS: f32 = 200.;
/// Births per second. A one-tick pulse at this rate throws 333 particles, and an emitter that
/// never rests counts its births in 32 bits for over two days.
pub const MAX_RATE: f32 = 20_000.;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum Space {
    #[default]
    Local,
    World,
}

fn is_local(space: &Space) -> bool {
    *space == Space::Local
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn is_zero(v: &f32) -> bool {
    *v == 0.
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// 3D divergence-free curl-noise turbulence acceleration for stateful GPU particles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Turbulence {
    /// Peak curl acceleration in m/s² (0..100).
    pub strength: f32,
    /// Spatial noise frequency in cycles/m (0.01..20).
    pub frequency: f32,
    /// Domain scroll speed in m/s (0..50).
    pub scroll_speed: f32,
}
impl Default for Turbulence {
    fn default() -> Self {
        Self {
            strength: 2.0,
            frequency: 0.75,
            scroll_speed: 0.6,
        }
    }
}

/// Opt-in 3D scene collision (against the scene `BoxProxy` BVH and/or Reverse-Z depth buffer).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SceneCollision {
    pub enabled: bool,
    /// Tangential sliding friction in [0, 1].
    pub friction: f32,
    /// Normal rebound restitution in [0, 1].
    pub restitution: f32,
    /// Fallback screen-space Reverse-Z depth buffer bounce test.
    pub depth_buffer: bool,
    /// Collision sphere radius multiplier relative to sprite radius (0.1..4).
    pub radius_scale: f32,
}
impl Default for SceneCollision {
    fn default() -> Self {
        Self {
            enabled: true,
            friction: 0.25,
            restitution: 0.45,
            depth_buffer: true,
            radius_scale: 1.0,
        }
    }
}

/// Point / vortex force center for stateful GPU particles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Attractor {
    /// Center position in metres (world space, or offset from emitter when `local` is true).
    pub center: [f32; 3],
    /// Force magnitude in m/s² (-200..200; positive attracts, negative repels).
    pub strength: f32,
    /// Radial pull weight (-10..10).
    pub radial: f32,
    /// Tangential swirl weight around `axis` (-10..10).
    pub swirl: f32,
    /// Vortex axis (normalized on GPU).
    pub axis: [f32; 3],
    /// Falloff radius in metres (0 = soft inverse-distance falloff; 0.1..500 = finite radius).
    pub radius: f32,
    /// Interpret `center` relative to emitter origin when true.
    pub local: bool,
}
impl Default for Attractor {
    fn default() -> Self {
        Self {
            center: [0., 0., 0.],
            strength: 5.0,
            radial: 1.0,
            swirl: 0.0,
            axis: [0., 1., 0.],
            radius: 12.0,
            local: true,
        }
    }
}

/// Velocity-stretched sparks (`segments == 1`) or connected multi-segment ribbons (`segments >= 2`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Ribbon {
    pub enabled: bool,
    /// Ribbon half-width in metres (0 uses particle radius; 0..4).
    pub width: f32,
    /// Connected segments per particle (1 = velocity-stretched spark, 2..=256 = trail ribbon).
    pub segments: u32,
    /// Velocity stretch scale for sparks (0..10).
    pub stretch: f32,
}
impl Default for Ribbon {
    fn default() -> Self {
        Self {
            enabled: true,
            width: 0.0,
            segments: 1,
            stretch: 1.0,
        }
    }
}

/// Secondary burst emitter triggered on collision or water impact via GPU atomic sub-spawn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SubEmitter {
    /// Particles spawned per impact event (1..=4096).
    pub burst_count: u32,
    /// Random velocity spread in m/s (0..50).
    pub spread: f32,
    /// Launch speed along impact reflection / normal in m/s (0..100).
    pub speed: f32,
    /// Hex color "#RRGGBB".
    pub color: String,
    /// Sub-particle lifetime in seconds (0.05..10).
    pub lifetime: f32,
    /// Sub-particle start radius in metres (0.002..4).
    pub radius: f32,
    /// Trigger burst on floor / scene BVH / depth impact.
    pub on_collision: bool,
    /// Trigger burst on water surface entry.
    pub on_water: bool,
}
impl Default for SubEmitter {
    fn default() -> Self {
        Self {
            burst_count: 4,
            spread: 1.5,
            speed: 3.0,
            color: "#ffd27d".into(),
            lifetime: 0.6,
            radius: 0.03,
            on_collision: true,
            on_water: true,
        }
    }
}

/// Frames of a film on one surface, played by every particle from its own birth.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Sheet {
    /// Asset ID of the surface with the frames, in rows from the top left.
    pub surface: String,
    /// Frames across and down (1..=32).
    pub columns: u32,
    pub rows: u32,
    /// Frames in use (0 = every cell).
    pub frames: u32,
    /// Seconds one run takes (0 = the particle's lifetime; 0..600).
    pub seconds: f32,
    /// How much the film slows down toward its end, as an exponent: 1 is even, 2 starts at twice
    /// the pace and comes to rest (1..8). Not with `loop`.
    pub ease: f32,
    /// Start over at the end instead of holding the last frame.
    #[serde(rename = "loop")]
    pub looped: bool,
    /// Begin each particle at a random frame.
    pub random_start: bool,
    /// Blend each frame into the next.
    pub blend: bool,
    /// Mirror a random half of the particles left to right.
    pub mirror: bool,
    /// Greatest random turn at birth, either way, in radians (0..π).
    pub turn: f32,
    /// Where on the frame the particle sits, from its lower edge (0) to its upper one (1).
    pub foot: f32,
    /// Metres over which the picture fades into geometry behind it (0 = by its size; 0..100).
    pub soft: f32,
    /// Shares of the lifetime spent fading in and out.
    pub fade: [f32; 2],
    /// Width of the first frame as a share of `radius`, and the exponent with which it grows to
    /// all of it, for a film shot through a lens that pulls back. `[1, 1]` for any other.
    pub zoom: [f32; 2],
    /// How far a full value of the surface's normal map moves a frame on toward the next while
    /// they blend, as a share of the frame's width and height (0 = the map says nothing; 0..1).
    #[serde(skip_serializing_if = "is_zero")]
    pub motion: f32,
    /// Read the frames as gas that the scene lights: red is sunlight reaching it, blue light from
    /// the sky, metallic its heat and alpha how much it hides.
    pub gas: bool,
    /// With `gas`: the sun of the film stood to its right. The picture is mirrored to agree with
    /// the scene's sun, so `mirror` has no effect.
    pub sun_right: bool,
    /// With `gas`: never mirrored, for a film that fits one side of a thing beside it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub one_sided: bool,
    /// With `gas`: brightness of what is hot (0..1000).
    pub fire: f32,
    /// With `gas`: the surface's roughness says how bright the fire is at each place, and its
    /// metallic only which colour it has. A texel of r (0..255) is ((r - 4) / 251)² of `fire`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fire_map: bool,
    /// With `gas`: colour of what is hot, "#RRGGBB". The hottest parts turn white.
    pub fire_color: String,
}
impl Default for Sheet {
    fn default() -> Self {
        Self {
            surface: String::new(),
            columns: 8,
            rows: 8,
            frames: 0,
            seconds: 0.,
            ease: 1.,
            looped: false,
            random_start: false,
            blend: true,
            mirror: false,
            turn: 0.,
            foot: 0.5,
            soft: 0.,
            fade: [0., 0.2],
            zoom: [1., 1.],
            motion: 0.,
            gas: false,
            sun_right: false,
            fire: 5.,
            fire_map: false,
            one_sided: false,
            fire_color: "#ff7e23".into(),
        }
    }
}
impl Sheet {
    /// Frames in use, at least one.
    pub fn frame_count(&self) -> u32 {
        let cells = self.columns * self.rows;
        if self.frames == 0 { cells } else { self.frames }
    }
    fn validate(&self) -> Result<()> {
        let range = |v: f32, a: f32, b: f32| (a..=b).contains(&v);
        if self.surface.is_empty() {
            return Err("sheet.surface must name a surface asset that holds the frames".into());
        }
        if !(1..=32).contains(&self.columns)
            || !(1..=32).contains(&self.rows)
            || self.frames > self.columns * self.rows
        {
            return Err(format!(
                "sheet requires columns and rows 1..32 and frames 0..columns × rows (got {} × {} and {})",
                self.columns, self.rows, self.frames
            ));
        }
        if !range(self.seconds, 0., 600.)
            || !range(self.ease, 1., 8.)
            || !range(self.turn, 0., std::f32::consts::PI)
            || !range(self.foot, 0., 1.)
            || !range(self.soft, 0., 100.)
            || !self.fade.iter().all(|v| range(*v, 0., 1.))
            || self.fade[0] + self.fade[1] > 1.
        {
            return Err(
                "sheet requires seconds 0..600, ease 1..8, turn 0..π, foot 0..1, soft 0..100 and two fade shares that add up to 1 at most"
                    .into(),
            );
        }
        if !range(self.zoom[0], 0.01, 1.)
            || !range(self.zoom[1], 0.05, 8.)
            || !range(self.motion, 0., 1.)
            || !range(self.fire, 0., 1000.)
            || !crate::valid_color(&self.fire_color)
        {
            return Err(
                "sheet requires zoom [0.01..1, 0.05..8], motion 0..1, fire 0..1000 and a #RRGGBB fireColor"
                    .into(),
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    #[serde(default, skip_serializing_if = "is_local")]
    pub space: Space,
    pub capacity: u32,
    /// Particles born at once when a pulse starts, on top of the rate (0..=capacity).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub burst: u32,
    pub lifetime: f32,
    pub start: f32,
    pub seed: u32,
    pub velocity: [f32; 3],
    pub spread: [f32; 3],
    pub volume: [f32; 3],
    /// Speed at birth away from the emitter's upright axis, in m/s. Births then fill a disc of
    /// `volume` evenly by direction, not a box, so that a burst leaves as a ring.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub outward: f32,
    pub acceleration: [f32; 3],
    pub drag: f32,
    pub wind: f32,
    pub rain: f32,
    pub radius: [f32; 2],
    /// How far a particle's size may lie from `radius`, either way, as a share of it (0..=0.95).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub size_spread: f32,
    pub opacity: f32,
    pub spin: f32,
    pub aspect: f32,
    pub collision: Option<Collision>,
    /// Light every sprite of this emitter, trails and collision bursts included, with the
    /// scene's sun, sky and lamps instead of its kind's own brightness.
    #[serde(default, skip_serializing_if = "is_false")]
    pub scene_light: bool,
    /// Play a film on every particle instead of the look of the emitter's kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<Sheet>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub gpu_sim: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turbulence: Option<Turbulence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collide_scene: Option<SceneCollision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attractor: Option<Attractor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ribbon: Option<Ribbon>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_emitter: Option<SubEmitter>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Collision {
    pub floor: Option<f32>,
    pub restitution: f32,
    pub extinguish_in_water: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            space: Space::Local,
            capacity: 256,
            burst: 0,
            lifetime: 3.,
            start: 0.,
            seed: 1,
            velocity: [0., 2., 0.],
            spread: [0.6, 0.5, 0.6],
            volume: [0.; 3],
            outward: 0.,
            acceleration: [0.; 3],
            drag: 0.,
            wind: 0.5,
            rain: 0.,
            radius: [0.04, 0.01],
            size_spread: 0.,
            opacity: 0.9,
            spin: 0.3,
            aspect: 1.,
            collision: None,
            scene_light: false,
            sheet: None,
            gpu_sim: false,
            turbulence: None,
            collide_scene: None,
            attractor: None,
            ribbon: None,
            sub_emitter: None,
        }
    }
}
impl Config {
    /// Returns true when this emitter opts into the ping-pong stateful GPU compute
    /// presentation simulation rather than the stateless analytic kernel.
    pub fn uses_gpu_sim(&self) -> bool {
        self.gpu_sim
            || self.turbulence.as_ref().is_some_and(|t| t.strength > 0.)
            || self.collide_scene.as_ref().is_some_and(|c| c.enabled)
            || self
                .attractor
                .as_ref()
                .is_some_and(|a| a.strength.abs() > 0.)
            || self.ribbon.as_ref().is_some_and(|r| r.enabled)
            || self
                .sub_emitter
                .as_ref()
                .is_some_and(|s| s.burst_count > 0 && (s.on_collision || s.on_water))
    }
    pub fn validate(&self) -> Result<()> {
        self.validate_with_max(MAX_SOURCE)
    }
    pub fn validate_with_max(&self, max_source: u32) -> Result<()> {
        let range = |v: f32, a: f32, b: f32| (a..=b).contains(&v);
        let vec = |v: [f32; 3], a: f32, b: f32| v.into_iter().all(|n| range(n, a, b));
        if !(1..=max_source).contains(&self.capacity)
            || !range(self.lifetime, 0.01, 3600.)
            || !range(self.start, 0., 86400.)
        {
            return Err(format!(
                "capacity must be 1..{max_source} (got {}), lifetime 0.01..3600 s and start 0..86400 s",
                self.capacity
            ));
        }
        if self.burst > self.capacity {
            return Err(format!(
                "burst must be 0..capacity (got {} with capacity {}). Raise capacity to at least burst + rate × lifetime",
                self.burst, self.capacity
            ));
        }
        if !vec(self.velocity, -100., 100.)
            || !vec(self.spread, 0., 100.)
            || !vec(self.volume, 0., 200.)
            || !range(self.outward, -200., 200.)
            || !vec(self.acceleration, -100., 100.)
            || !range(self.drag, 0., 20.)
            || !range(self.wind, -10., 10.)
            || !range(self.rain, 0., 1.)
        {
            return Err("Check emitter volume, outward speed, force or environmental response".into());
        }
        if !self.radius.iter().all(|n| range(*n, 0., MAX_RADIUS))
            || self.radius == [0., 0.]
            || !range(self.size_spread, 0., 0.95)
            || !range(self.opacity, 0., 1.)
            || !range(self.spin, -100., 100.)
            || !range(self.aspect, 0.02, 4.)
        {
            return Err(format!(
                "Emitter requires a start or end radius above 0 and up to {MAX_RADIUS} m, sizeSpread 0..0.95, opacity 0..1, spin -100..100 and aspect 0.02..4"
            ));
        }
        if let Some(c) = &self.collision {
            if !range(c.restitution, 0., 1.)
                || c.floor.is_some_and(|y| !range(y, -2000., 2000.))
                || c.floor.is_none() && !c.extinguish_in_water
            {
                return Err(
                    "Specify a floor height or extinguishInWater, and restitution 0..1".into(),
                );
            }
            if c.floor.is_some() && self.acceleration[1] > -0.001 {
                return Err(
                    "Floor collisions require downward acceleration of at least 0.001 m/s²".into(),
                );
            }
        }
        if let Some(t) = &self.turbulence
            && (!range(t.strength, 0., 100.)
                || !range(t.frequency, 0.01, 20.)
                || !range(t.scroll_speed, 0., 50.))
        {
            return Err(
                "turbulence requires strength 0..100, frequency 0.01..20 and scrollSpeed 0..50"
                    .into(),
            );
        }
        if let Some(sc) = &self.collide_scene
            && (!range(sc.friction, 0., 1.)
                || !range(sc.restitution, 0., 1.)
                || !range(sc.radius_scale, 0.1, 4.))
        {
            return Err(
                "collideScene requires friction 0..1, restitution 0..1 and radiusScale 0.1..4"
                    .into(),
            );
        }
        if let Some(a) = &self.attractor {
            let axis_len_sq =
                a.axis[0] * a.axis[0] + a.axis[1] * a.axis[1] + a.axis[2] * a.axis[2];
            if !vec(a.center, -2000., 2000.)
                || !range(a.strength, -200., 200.)
                || !range(a.radial, -10., 10.)
                || !range(a.swirl, -10., 10.)
                || !vec(a.axis, -100., 100.)
                || !(axis_len_sq.is_finite() && axis_len_sq > 1e-6)
                || !range(a.radius, 0., 500.)
            {
                return Err(
                    "attractor requires finite center, non-zero axis, strength -200..200, radial/swirl -10..10 and radius 0..500"
                        .into(),
                );
            }
        }
        if let Some(sheet) = &self.sheet {
            sheet.validate()?;
            if self.ribbon.as_ref().is_some_and(|r| r.enabled) {
                return Err("An emitter draws a sheet or a ribbon, not both".into());
            }
        }
        if let Some(r) = &self.ribbon
            && (!range(r.width, 0., 4.)
                || !(1..=256).contains(&r.segments)
                || !range(r.stretch, 0., 10.))
        {
            return Err(
                "ribbon requires width 0..4, segments 1..256 and stretch 0..10".into(),
            );
        }
        if let Some(se) = &self.sub_emitter
            && (!(1..=4096).contains(&se.burst_count)
                || !range(se.spread, 0., 50.)
                || !range(se.speed, 0., 100.)
                || !crate::valid_color(&se.color)
                || !range(se.lifetime, 0.05, 10.)
                || !range(se.radius, 0.002, 4.))
        {
            return Err(
                "subEmitter requires burstCount 1..4096, spread 0..50, speed 0..100, #RRGGBB color, lifetime 0.05..10 and radius 0.002..4"
                    .into(),
            );
        }
        Ok(())
    }
    /// The age of a particle is strictly less than lifetime, including at
    /// exact emission boundaries. A repeated, evenly thinned set of birth
    /// indices limits live slots without ad hoc frame-dependent eviction.
    pub fn window(&self, rate: f32, seconds: f64) -> Window {
        if self.burst > 0 {
            return RateLog::authored(rate, seconds, self).window(RateLog::ticks(seconds), self);
        }
        let age = seconds - f64::from(self.start);
        let rate = f64::from(rate);
        let period = (rate * f64::from(self.lifetime)).ceil().max(1.) as u32;
        let slots = self.capacity.min(period);
        let ticks = |s: f64| {
            if s < 0. || rate <= 0. {
                0
            } else {
                (s * rate).floor() as u32 + 1
            }
        };
        let admitted = |n: u32| admitted(n, slots, period);
        let births = ticks(age);
        let expired = ticks(age - f64::from(self.lifetime));
        let first = admitted(expired);
        let end = admitted(births);
        Window {
            period,
            slots,
            first,
            active: end - first,
            requested: births - expired,
            births,
            admitted: end,
            dropped: births - end,
            phase: (age.max(0.) * rate).fract() as f32,
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Default, PartialEq)]
pub struct Window {
    pub period: u32,
    pub slots: u32,
    pub first: u32,
    pub active: u32,
    pub requested: u32,
    pub births: u32,
    pub admitted: u32,
    pub dropped: u32,
    pub phase: f32,
}
/// How many of the first `n` births get one of the `slots` that `period` births share.
fn admitted(n: u32, slots: u32, period: u32) -> u32 {
    // No thinning. Avoid two integer divisions per endpoint, including
    // a software 64-bit divide on players without a native one.
    if slots == period {
        return n;
    }
    let rest = u64::from(n % period) * u64::from(slots);
    n / period * slots + rest.div_ceil(u64::from(period)) as u32
}
impl Window {
    /// Live births `first..end`, thinned evenly over `period` once they exceed `capacity`.
    /// `period` is the one held since demand last did.
    fn thinned(first: u32, end: u32, period: u32, capacity: u32) -> Self {
        let requested = end.saturating_sub(first);
        let period = if requested <= capacity && period <= capacity {
            1
        } else {
            period.max(requested).max(1)
        };
        let slots = capacity.min(period).max(1);
        let admitted = |n: u32| admitted(n, slots, period);
        let (first, admitted) = (admitted(first), admitted(end));
        Self {
            period,
            slots,
            first,
            active: admitted.saturating_sub(first),
            requested,
            births: end,
            admitted,
            dropped: end.saturating_sub(admitted),
            phase: 0.,
        }
    }
    pub fn report(&self, id: &str, source: &Emitter, c: &Config) -> Value {
        let peak = match c.space {
            Space::Local => {
                if source.rate == 0. {
                    0
                } else if c.burst > 0 {
                    c.burst + (source.rate * c.lifetime).ceil() as u32
                } else {
                    self.period
                }
            }
            Space::World => self.requested.max(if self.period > 1 { self.period } else { 0 }),
        };
        let mut report = json!({"id":id,"kind":source.kind,"space":c.space,"rate":source.rate,"capacity":c.capacity,"lifetime":c.lifetime,
   "originHalfExtents":c.volume,"velocitySpread":c.spread,"peakDemand":peak,
   "active":self.active,"liveDemand":self.requested,"liveDeficit":self.requested-self.active,
   "births":self.births,"admitted":self.admitted,"drops":self.dropped,
   "firstOrdinal":self.first,"collision":c.collision,"wind":c.wind,"rain":c.rain,"seed":c.seed});
        if c.burst > 0 {
            report["burst"] = json!(c.burst);
        }
        if c.uses_gpu_sim() {
            report["gpuSim"] = json!(true);
        }
        report
    }
}

/// Evaluation time in seconds aligned with `State::presentation(id, alpha)`:
/// interpolates `[tick - 1, tick]` while advancing and freezes at `tick / HZ`
/// when paused (`alpha = 1`) or during replay/seek.
pub fn trail_seconds(tick: u32, alpha: f32) -> f64 {
    let a = f64::from(alpha.clamp(0., 1.));
    if tick == 0 {
        0.
    } else {
        (f64::from(tick - 1) + a) / f64::from(crate::HZ)
    }
}

/// How much larger and faster than authored an emitter's particles are, fixed at their birth.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Scale {
    /// Multiplies the radius and the spawn volume.
    pub size: f32,
    /// Multiplies the launch velocity and its spread.
    pub speed: f32,
}
impl Default for Scale {
    fn default() -> Self {
        Self { size: 1., speed: 1. }
    }
}
impl Scale {
    fn is_authored(&self) -> bool {
        *self == Self::default()
    }
}

/// One deterministic fixed-tick sample of a world-space emitter's transform,
/// cumulative birth count and appearance.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrailSample {
    pub tick: u32,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub births: u32,
    pub color: [f32; 3],
    pub opacity: f32,
    /// Of the births since the sample before.
    #[serde(default, skip_serializing_if = "Scale::is_authored")]
    pub scale: Scale,
}

/// Bounded deterministic emission history stored per `space: "world"` emitter
/// inside `Arcade` so moving trails, rate cuts, pauses and replays match.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct EmitterTrail {
    pub samples: Vec<TrailSample>,
    pub total_births: u32,
    pub carry: f32,
    pub last_tick: u32,
    pub last_rate: f32,
    pub last_visible: bool,
    #[serde(default, skip_serializing_if = "Scale::is_authored")]
    pub last_scale: Scale,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub admit_period: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub peak_tick: u32,
    /// Hidden with its rate above 0. Showing it again does not start a pulse. Kept for emitters
    /// with a `burst` only.
    #[serde(default, skip_serializing_if = "is_false")]
    pub held: bool,
}
crate::refill!(EmitterTrail { samples, total_births, carry, last_tick, last_rate, last_visible, last_scale, admit_period, peak_tick, held });
crate::refill!(TrailSample, Scale);

/// Evaluated world-space emission state for a single birth ordinal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BirthSample {
    pub age: f32,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub color: [f32; 3],
    pub opacity: f32,
    pub scale: Scale,
}

impl EmitterTrail {
    /// Copy into a recycled trail immediately before recording this tick. The
    /// prefix record() would remove can stay in the previous snapshot. Keep
    /// at least the last three, so even the two-sample idle case is unchanged.
    pub(crate) fn refill_for_record(&mut self, from: &Self, tick: u32, config: &Config) {
        let mut keep = from.samples.as_slice();
        if keep.len() > 3 && from.last_tick.checked_add(1) == Some(tick) {
            let life = (f64::from(config.lifetime) * f64::from(crate::HZ)).ceil() as u32;
            if let Some(cutoff) = tick.checked_sub(life.saturating_add(2)) {
                while keep.len() > 3 && keep[1].tick <= cutoff {
                    keep = &keep[1..];
                }
            }
        }
        self.samples.clear();
        self.samples.extend_from_slice(keep);
        *self = Self { samples: std::mem::take(&mut self.samples), ..*from };
    }

    /// Whether `record` can have left this at `tick`. A trail from a file has to pass, because
    /// everything after it counts on the order of the samples.
    pub(crate) fn fits(&self, tick: u32) -> bool {
        let last = self.samples.last();
        self.samples.len() <= MAX_TRAIL_SAMPLES
            && self.samples.is_sorted_by(|a, b| a.tick <= b.tick && a.births <= b.births)
            && last.is_none_or(|s| s.tick <= tick && s.births <= self.total_births)
            && self.last_tick <= tick
            && self.peak_tick <= tick
            && (0. ..=MAX_RATE).contains(&self.last_rate)
            && (0. ..=1.).contains(&self.carry)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        tick: u32,
        position: [f32; 3],
        rotation: [f32; 4],
        prev_position: [f32; 3],
        prev_rotation: [f32; 4],
        rate: f32,
        scale: Scale,
        color: [f32; 3],
        opacity: f32,
        visible: bool,
        config: &Config,
    ) {
        let effective_rate = if visible && rate.is_finite() {
            rate.clamp(0., MAX_RATE)
        } else {
            0.
        };
        let norm_rot = |r: [f32; 4]| {
            let q = glam::Quat::from_array(r);
            let squared = q.length_squared();
            if squared == 1. {
                r
            } else if q.is_finite() && squared > 1e-8 {
                q.normalize().to_array()
            } else {
                [0., 0., 0., 1.]
            }
        };
        let rot = norm_rot(rotation);
        let opacity = if opacity.is_finite() {
            opacity.clamp(0., 1.)
        } else {
            0.
        };

        // Initialize on tick 0 or re-anchor across non-contiguous jumps (e.g. level entry).
        if self.samples.is_empty()
            || tick <= self.last_tick
            || tick > self.last_tick.saturating_add(1)
        {
            self.samples.clear();
            self.carry = 0.;
            self.admit_period = 0;
            self.peak_tick = 0;
            if tick == 0 {
                self.total_births = 0;
                self.last_tick = 0;
                self.last_rate = effective_rate;
                self.last_visible = visible;
                self.samples.push(TrailSample {
                    tick: 0,
                    position,
                    rotation: rot,
                    births: 0,
                    color,
                    opacity,
                    scale,
                });
                return;
            }
            self.last_tick = tick - 1;
            // An emitter that enters with its rate set starts a pulse.
            self.last_rate = if config.burst > 0 { 0. } else { effective_rate };
            self.held = false;
            self.last_visible = visible;
            self.samples.push(TrailSample {
                tick: tick - 1,
                position: prev_position,
                rotation: norm_rot(prev_rotation),
                births: self.total_births,
                color,
                opacity,
                scale,
            });
        }

        let prev_births = self.total_births;

        // Break the trail cleanly across teleports (`snap: true`) so births never streak.
        if let Some(last) = self.samples.last() {
            let jumped = (glam::Vec3::from_array(prev_position)
                - glam::Vec3::from_array(last.position))
            .length_squared()
                > 1e-6;
            if jumped {
                self.samples.push(TrailSample {
                    tick: self.last_tick,
                    position: prev_position,
                    rotation: norm_rot(prev_rotation),
                    births: prev_births,
                    color,
                    opacity,
                    scale,
                });
            }
        }

        // Idle emitters need their latest pose, but no birth times or pulse checks.
        let mut pulse = false;
        if effective_rate > 0. {
            let t_prev = f64::from(self.last_tick) / f64::from(crate::HZ);
            let t_cur = f64::from(tick) / f64::from(crate::HZ);
            let start = f64::from(config.start);
            pulse = config.burst > 0
                && t_cur > start
                && !((self.last_rate > 0. || self.held) && t_prev > start);
            if pulse {
                // Two samples at one moment, so the whole burst is born then and there.
                let prev_rot = norm_rot(prev_rotation);
                for births in [prev_births, prev_births.saturating_add(config.burst)] {
                    self.samples.push(TrailSample {
                        tick: self.last_tick,
                        position: prev_position,
                        rotation: prev_rot,
                        births,
                        color,
                        opacity,
                        scale,
                    });
                    self.total_births = births;
                }
            }
            let added = if t_prev >= start {
                f64::from(effective_rate) * f64::from(tick.saturating_sub(self.last_tick))
                    / f64::from(crate::HZ)
            } else if t_cur > start {
                f64::from(effective_rate) * (t_cur - start)
            } else {
                0.
            };
            if added > 0. {
                let acc = f64::from(self.carry) + added;
                let mut whole = acc.floor() as u32;
                let mut rem = (acc - f64::from(whole)) as f32;
                if rem >= 1. {
                    whole = whole.saturating_add(1);
                    rem = 0.;
                }
                self.carry = rem;
                self.total_births = self.total_births.saturating_add(whole);
            }
        } else {
            self.carry = 0.;
        }

        #[cfg(fault = "emitter_ignore_world_space")]
        for old in &mut self.samples {
            old.position = position;
        }
        let sample = TrailSample {
            tick,
            position,
            rotation: rot,
            births: self.total_births,
            color,
            opacity,
            scale,
        };

        let (last_rate, last_visible, last_scale) = (self.last_rate, self.last_visible, self.last_scale);
        self.last_tick = tick;
        self.last_rate = effective_rate;
        self.last_visible = visible;
        self.last_scale = scale;
        self.held = config.burst > 0 && !visible && rate > 0.;

        let len = self.samples.len();
        let zero_birth_tail = len >= 2
            && self.samples[len - 2].births == self.total_births
            && self.samples[len - 1].births == self.total_births;
        if zero_birth_tail && len == 2 {
            // Only the anchor and the latest pose remain. The latter is where
            // interpolation must start if the next tick turns the emitter on.
            self.samples[1] = sample;
            self.admit_period = 0;
            self.peak_tick = 0;
            return;
        }
        let lifetime_ticks = (f64::from(config.lifetime) * f64::from(crate::HZ)).ceil() as u32;
        let stride = (lifetime_ticks + 4)
            .div_ceil((MAX_TRAIL_SAMPLES - 4) as u32)
            .max(1);
        let collinear = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| -> bool {
            let va = glam::Vec3::from_array(a);
            let vb = glam::Vec3::from_array(b);
            let vc = glam::Vec3::from_array(c);
            let ac = vc - va;
            let len_sq = ac.length_squared();
            if len_sq <= 1e-8 {
                return (vb - va).length_squared() <= 1e-6;
            }
            let t = ((vb - va).dot(ac) / len_sq).clamp(0., 1.);
            let proj = va + ac * t;
            (vb - proj).length_squared() <= 1e-4
        };
        let can_coalesce_stride = stride > 1
            && !(pulse || (effective_rate - last_rate).abs() > 1e-3 || visible != last_visible || scale != last_scale)
            && len >= 2
            && self.samples[len - 1].births > self.samples[len - 2].births
            && self.total_births > self.samples[len - 1].births
            && tick.saturating_sub(self.samples[len - 2].tick) <= stride
            && collinear(
                self.samples[len - 2].position,
                self.samples[len - 1].position,
                position,
            );

        if zero_birth_tail || can_coalesce_stride {
            self.samples[len - 1] = sample;
        } else {
            self.samples.push(sample);
        }

        // Losslessly prune samples whose successor is strictly older than `lifetime + 2 ticks`.
        // Until then all of them count, a burst on the first tick included.
        let cutoff_tick = tick.checked_sub(lifetime_ticks.saturating_add(2));
        let mut drop_prefix = 0usize;
        while drop_prefix + 1 < self.samples.len()
            && cutoff_tick.is_some_and(|cutoff| self.samples[drop_prefix + 1].tick <= cutoff)
        {
            drop_prefix += 1;
        }
        if drop_prefix > 0 {
            self.samples.drain(..drop_prefix);
        }

        // Hard memory bound: never exceed MAX_TRAIL_SAMPLES even under rapid rate toggling.
        while self.samples.len() > MAX_TRAIL_SAMPLES {
            let mut best = 1usize;
            let mut best_span = u32::MAX;
            // Losing either end of a burst would spread its births over the ticks around it.
            let burst = |i: usize| {
                let (a, b) = (&self.samples[i], &self.samples[i + 1]);
                a.tick == b.tick && a.births < b.births
            };
            for i in 1..self.samples.len().saturating_sub(2) {
                if config.burst > 0 && (burst(i - 1) || burst(i)) {
                    continue;
                }
                let span = self.samples[i + 1]
                    .tick
                    .saturating_sub(self.samples[i - 1].tick);
                if span < best_span {
                    best_span = span;
                    best = i;
                }
            }
            self.samples.remove(best);
        }

        // Maintain a stable thinning period while over capacity so fade-outs never flicker.
        // The retained samples include every live birth, plus a few ticks of history.
        // If even that upper bound fits, there is no thinning to start or retire.
        if self.admit_period == 0 && self.peak_tick == 0
            && self.total_births.saturating_sub(self.samples[0].births) <= config.capacity
        {
            return;
        }
        // At the sample just appended the end of the live range is already known.
        let t_cur = f64::from(tick) / f64::from(crate::HZ);
        let expired = self.births_at_or_before(t_cur - f64::from(config.lifetime));
        let requested = self.total_births.saturating_sub(expired.max(self.samples[0].births));
        if requested == 0 {
            self.admit_period = 0;
            self.peak_tick = 0;
        } else if requested > config.capacity {
            // The most this pulse can reach, so the selection does not shift while it grows.
            let mut most = (f64::from(effective_rate) * f64::from(config.lifetime)).ceil() as u32;
            if config.burst > 0 {
                let live = tick.saturating_sub(lifetime_ticks);
                most += (self.samples.windows(2))
                    .filter(|s| s[0].tick == s[1].tick && s[0].tick >= live)
                    .map(|s| s[1].births - s[0].births)
                    .sum::<u32>();
            }
            self.admit_period = self.admit_period.max(requested.max(most));
            self.peak_tick = tick;
        } else if self.admit_period > 0 && tick.saturating_sub(self.peak_tick) > lifetime_ticks {
            self.admit_period = 0;
            self.peak_tick = 0;
        }
    }

    /// Cumulative births whose birth timestamp `t_birth <= query_seconds`.
    pub fn births_at_or_before(&self, query_seconds: f64) -> u32 {
        if self.samples.is_empty() {
            return 0;
        }
        let t_of = |s: &TrailSample| f64::from(s.tick) / f64::from(crate::HZ);
        if query_seconds < t_of(&self.samples[0]) {
            return self.samples[0].births;
        }
        let last = self.samples.last().unwrap();
        if query_seconds >= t_of(last) {
            return last.births;
        }
        let mut lo = 0usize;
        let mut hi = self.samples.len() - 1;
        // Presentation normally samples the most recent tick. Expiration
        // usually falls just after the two ticks kept as history. Use the
        // same upper-bound convention as the search, including equal ticks.
        if hi > 1 && t_of(&self.samples[hi - 1]) <= query_seconds {
            lo = hi - 1;
        } else if hi > 3 && t_of(&self.samples[3]) > query_seconds {
            hi = 3;
        }
        while lo + 1 < hi {
            let mid = (lo + hi) >> 1;
            if t_of(&self.samples[mid]) <= query_seconds {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let s0 = &self.samples[lo];
        let s1 = &self.samples[hi];
        let db = s1.births.saturating_sub(s0.births);
        if db == 0 {
            return s0.births;
        }
        let dt = t_of(s1) - t_of(s0);
        if dt <= 0. {
            return s1.births;
        }
        let u = ((query_seconds - t_of(s0)) / dt).clamp(0., 1.);
        let partial = (u * f64::from(db) + 0.5).floor().clamp(0., f64::from(db)) as u32;
        s0.births + partial
    }

    /// Half-open birth ordinal range `[first_live, end_live)` currently alive at `now_seconds`.
    pub fn live_birth_range(&self, now_seconds: f64, config: &Config) -> (u32, u32) {
        if self.samples.len() < 2 {
            return (0, 0);
        }
        // A spent trail retains an anchor and the latest pose, both at
        // the same cumulative ordinal. Rate zero alone says nothing about
        // particles still in flight. Compare the retained span instead.
        let first = self.samples[0].births;
        if first == self.samples[self.samples.len() - 1].births {
            return (first, first);
        }
        let end = self.births_at_or_before(now_seconds);
        let expired = self.births_at_or_before(now_seconds - f64::from(config.lifetime));
        let min_b = self.samples[0].births;
        let first = expired.max(min_b).min(end);
        (first, end)
    }

    /// Compute the admission window for `now_seconds`, matching `emission.wgsl`.
    pub fn window(&self, now_seconds: f64, config: &Config) -> Window {
        let (first_live, end_live) = self.live_birth_range(now_seconds, config);
        Window::thinned(first_live, end_live, self.admit_period, config.capacity)
    }

    /// Evaluate the world-space birth transform and age of one `birth` ordinal,
    /// mirroring the binary search in `crates/render/src/shaders/emission.wgsl`.
    pub fn evaluate_birth(
        &self,
        birth: u32,
        now_seconds: f64,
        config: &Config,
    ) -> Option<BirthSample> {
        if self.samples.len() < 2 {
            return None;
        }
        let mut lo = 0usize;
        let mut hi = self.samples.len() - 1;
        // In steady state the renderer normally asks just for births since
        // the last sample. Seek across the full history on a hitch or reset.
        if self.samples[hi - 1].births <= birth {
            lo = hi - 1;
        }
        while lo + 1 < hi {
            let mid = (lo + hi) >> 1;
            if self.samples[mid].births <= birth {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let s0 = &self.samples[lo];
        let s1 = &self.samples[hi];
        if birth < s0.births || birth >= s1.births {
            return None;
        }
        let span = s1.births - s0.births;
        let frac = ((f64::from(birth - s0.births) + 0.5) / f64::from(span)) as f32;
        let t0 = f64::from(s0.tick) / f64::from(crate::HZ);
        let t1 = f64::from(s1.tick) / f64::from(crate::HZ);
        let t_birth = t0 + (t1 - t0) * f64::from(frac);
        let age = (now_seconds - t_birth) as f32;
        if age < 0. || age >= config.lifetime {
            return None;
        }
        let p0 = glam::Vec3::from_array(s0.position);
        let p1 = glam::Vec3::from_array(s1.position);
        let position = p0.lerp(p1, frac).to_array();
        // The normalized lerp of two canonical identities is the identity.
        // Match bits so non-canonical signed zeros take the ordinary path.
        let identity = [0, 0, 0, 1f32.to_bits()];
        let rotation = if s0.rotation.map(f32::to_bits) == identity
            && s1.rotation.map(f32::to_bits) == identity
        {
            s0.rotation
        } else {
            let q0 = glam::Quat::from_array(s0.rotation);
            let mut q1 = glam::Quat::from_array(s1.rotation);
            if q0.dot(q1) < 0. {
                q1 = -q1;
            }
            let q = q0.lerp(q1, frac);
            if q.is_finite() && q.length_squared() > 1e-8 {
                q.normalize().to_array()
            } else {
                [0., 0., 0., 1.]
            }
        };
        let c0 = glam::Vec3::from_array(s0.color);
        let c1 = glam::Vec3::from_array(s1.color);
        let color = c0.lerp(c1, frac).to_array();
        let opacity = s0.opacity + (s1.opacity - s0.opacity) * frac;
        Some(BirthSample {
            age,
            position,
            rotation,
            color,
            opacity,
            scale: s1.scale,
        })
    }
}
/// Most steps a [`RateLog`] keeps. Each step takes at most two trail samples on the GPU.
pub const MAX_RATE_STEPS: usize = MAX_TRAIL_SAMPLES / 2;

/// A stretch of constant emission. Times are in ticks on the clock of [`trail_seconds`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct RateStep {
    from: f64,
    /// Cumulative births at `from`. Ordinal `n` is born when this passes `n + 1`.
    births: f64,
    /// Births per tick.
    rate: f64,
    /// Births at `from` itself, already part of `births`.
    burst: u32,
    #[serde(default, skip_serializing_if = "Scale::is_authored")]
    scale: Scale,
}

/// Evenly spaced births `first..first + count`, the first one at tick `at`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BirthRun {
    pub first: u32,
    pub count: u32,
    pub at: f64,
    /// Ticks between births, 0 for a burst.
    pub every: f64,
    pub scale: Scale,
}

/// Births of one local emitter whose rate has changed. A steady emitter needs none, because
/// [`Config::window`] follows from its rate and the time alone.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RateLog {
    steps: Vec<RateStep>,
    /// Births before the first step.
    base: u32,
    /// Thinning period while over capacity, and the last tick that was. See [`EmitterTrail`].
    period: u32,
    peak: u32,
}
fn whole(births: f64) -> u32 {
    // A pulse of exactly n births must not lose one to rounding.
    (births + 1e-9).floor() as u32
}
impl RateLog {
    /// See [`EmitterTrail::fits`].
    fn fits(&self, tick: u32) -> bool {
        let most = f64::from(MAX_RATE) / f64::from(crate::HZ) * 2.;
        let fine = |s: &RateStep| {
            (0. ..=f64::from(u32::MAX)).contains(&s.births) && (0. ..=most).contains(&s.rate) && whole(s.births) >= s.burst
        };
        let bursts = self.steps.iter().filter(|s| s.burst > 0).count();
        self.steps.len() + bursts <= MAX_RATE_STEPS + 2
            && self.steps.iter().all(fine)
            && self.steps.first().is_some_and(|s| whole(s.births) - s.burst >= self.base)
            && self.steps.iter().skip(1).all(|s| s.from <= f64::from(tick))
            && self.steps.is_sorted_by(|a, b| a.from < b.from && a.births <= b.births - f64::from(b.burst) + 1e-6)
            && self.peak <= tick
    }
    /// An emitter that ran at `rate` until `tick`, with the same birth times and ordinals as
    /// `Config::window`. The clock given to that function runs one tick ahead of the trails'.
    fn steady(rate: f32, tick: u32, c: &Config) -> Self {
        Self::running(rate, f64::from(tick) - 1., c)
    }
    /// An emitter without a gameplay state, at the time given to `Config::window`.
    pub fn authored(rate: f32, seconds: f64, c: &Config) -> Self {
        let at = Self::ticks(seconds);
        let mut log = Self::running(rate, at, c);
        log.settle(at, c);
        log
    }
    /// The log's time in ticks for the clock given to `Config::window`.
    pub fn ticks(seconds: f64) -> f64 {
        seconds * f64::from(crate::HZ) - 1.
    }
    fn running(rate: f32, from: f64, c: &Config) -> Self {
        let start = f64::from(c.start) * f64::from(crate::HZ) - 1.;
        let mut log = Self::default();
        if rate > 0. && start <= from {
            let demand = (rate * c.lifetime).ceil() as u32;
            log.steps.push(RateStep {
                from: start,
                births: 1. + f64::from(c.burst),
                rate: f64::from(rate) / f64::from(crate::HZ),
                burst: c.burst,
                scale: Scale::default(),
            });
            if demand > c.capacity {
                log.period = demand;
                log.peak = (from + 1.) as u32;
            }
        } else {
            // Starting halfway rounds a pulse to the nearest whole count.
            log.steps.push(RateStep {
                from: from.max(start),
                births: 0.5,
                rate: 0.,
                burst: 0,
                scale: Scale::default(),
            });
        }
        log
    }
    /// The emitter ran at `rate` and `scale` during `tick`.
    fn record(&mut self, tick: u32, rate: f32, scale: Scale, c: &Config) {
        let hz = f64::from(crate::HZ);
        let rate = f64::from(rate) / hz;
        let now = f64::from(tick);
        if let Some(last) = (self.steps.last_mut()).filter(|s| s.rate != rate || rate > 0. && s.scale != scale) {
            // The first step waits for `start`, so it can lie ahead of this tick.
            if last.from >= now - 1. {
                let burst = if rate > 0. { c.burst } else { 0 };
                last.births += f64::from(burst) - f64::from(last.burst);
                (last.rate, last.burst, last.scale) = (rate, burst, scale);
            } else {
                let burst = if last.rate == 0. { c.burst } else { 0 };
                let births = last.births + (now - 1. - last.from) * last.rate + f64::from(burst);
                self.steps.push(RateStep {
                    from: now - 1.,
                    births,
                    rate,
                    burst,
                    scale,
                });
            }
        }
        // Keep a lifetime, and at least the second a slow frame can span.
        let life = f64::from(c.lifetime) * hz;
        let keep = now - life.max(hz) - 2.;
        let mut gone = 0;
        while gone + 1 < self.steps.len() && self.steps[gone + 1].from <= keep {
            gone += 1;
        }
        if gone > 0 {
            // Move the surviving suffix once, even when a shorter lifetime expires many steps.
            self.steps.drain(..gone);
            // Its burst, if any, is over as well.
            self.steps[0].burst = 0;
            self.base = whole(self.steps[0].births);
        }
        // Join the two shortest neighbours, bursts last. Counts at every remaining step stay
        // exact. A burst is a run of its own, so it counts as a step.
        let bursts = |s: &[RateStep]| s.iter().filter(|s| s.burst > 0).count();
        while self.steps.len() > 2 && self.steps.len() + bursts(&self.steps) > MAX_RATE_STEPS {
            let span = |i: &usize| self.steps[i + 1].from - self.steps[i - 1].from;
            let burst = |i: &usize| self.steps[*i].burst > 0;
            let i = (1..self.steps.len() - 1)
                .min_by(|a, b| burst(a).cmp(&burst(b)).then(span(a).total_cmp(&span(b))))
                .unwrap();
            let next = self.steps[i + 1];
            let joined = &mut self.steps[i - 1];
            joined.rate =
                (next.births - f64::from(next.burst) - joined.births) / (next.from - joined.from);
            self.steps.remove(i);
        }
        self.settle(now, c);
    }
    /// Hold the thinning period while demand at tick `now` exceeds capacity, and for a lifetime
    /// after.
    fn settle(&mut self, now: f64, c: &Config) {
        let tick = now.max(0.) as u32;
        let rate = self.steps.last().map_or(0., |s| s.rate);
        let life = f64::from(c.lifetime) * f64::from(crate::HZ);
        let demand = self.count(now).saturating_sub(self.count(now - life));
        if demand > c.capacity {
            let live = self.steps.iter().filter(|s| s.from > now - life);
            let most = (rate * life).ceil() as u32 + live.map(|s| s.burst).sum::<u32>();
            self.period = self.period.max(demand).max(most);
            self.peak = tick;
        } else if demand == 0 || f64::from(tick.saturating_sub(self.peak)) > life {
            self.period = 0;
        }
    }
    /// The actor is gone, and its particles with it.
    fn retire(&mut self, tick: u32) {
        let from = f64::from(tick);
        self.base = self.count(from);
        self.period = 0;
        self.steps.clear();
        self.steps.push(RateStep {
            from,
            births: f64::from(self.base) + 0.5,
            rate: 0.,
            burst: 0,
            scale: Scale::default(),
        });
    }
    /// Births up to and including tick `at`.
    pub fn count(&self, at: f64) -> u32 {
        let i = self.steps.partition_point(|s| s.from <= at);
        if i == 0 {
            return self.base;
        }
        let s = &self.steps[i - 1];
        let n = whole(s.births + (at - s.from) * s.rate);
        // Read a step's end where the next one starts, so both agree to the last bit.
        self.steps.get(i).map_or(n, |next| n.min(whole(next.births) - next.burst))
    }
    /// Births `first..end` in order, as evenly spaced runs.
    pub fn runs(&self, first: u32, end: u32) -> impl Iterator<Item = BirthRun> + '_ {
        self.steps.iter().enumerate().flat_map(move |(i, s)| {
            let start = if i == 0 { self.base } else { whole(s.births) - s.burst };
            let to = (self.steps.get(i + 1)).map_or(end, |next| whole(next.births) - next.burst);
            let at_once = (start.max(first), (start + s.burst).min(end));
            let burst = (at_once.0 < at_once.1).then(|| BirthRun {
                first: at_once.0,
                count: at_once.1 - at_once.0,
                at: s.from,
                every: 0.,
                scale: s.scale,
            });
            let (from, to) = ((start + s.burst).max(first), to.min(end));
            let steady = (from < to && s.rate > 0.).then(|| BirthRun {
                first: from,
                count: to - from,
                at: s.from + (f64::from(from) + 1. - s.births) / s.rate,
                every: s.rate.recip(),
                scale: s.scale,
            });
            burst.into_iter().chain(steady)
        })
    }
    pub fn window(&self, at: f64, c: &Config) -> Window {
        let expired = self.count(at - f64::from(c.lifetime) * f64::from(crate::HZ));
        Window::thinned(expired, self.count(at), self.period, c.capacity)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum History {
    Local(RateLog),
    World(EmitterTrail),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    history: History,
    /// Counts how often the actor was destroyed. Particles do not outlive it.
    life: u32,
    gone: bool,
}

/// What the renderer needs to know about emission beyond the gameplay state: births of local
/// emitters whose rate has changed, and births of world emitters that hidden or destroyed actors
/// make differ from [`EmitterTrail`]. It is rebuilt by simulating, and never hashed or compared.
/// Only a state saved to go on from keeps it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ledger {
    entries: std::collections::BTreeMap<String, Entry>,
    /// The last tick recorded, `None` for a state that was just decoded.
    seen: Option<u32>,
}
impl PartialEq for Ledger {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Ledger {
    /// See [`EmitterTrail::fits`].
    pub(crate) fn fits(&self, tick: u32) -> bool {
        self.seen.is_none_or(|seen| seen <= tick)
            && self.entries.values().all(|e| {
                e.life <= tick
                    && match &e.history {
                        History::Local(log) => log.fits(tick),
                        History::World(trail) => trail.fits(tick),
                    }
            })
    }
    /// Every emitter of `tick` was recorded.
    pub(crate) fn recorded(&mut self, tick: u32) {
        self.seen = Some(tick);
    }
    /// The emitter ran at `rate` during `tick`, or `None` if its actor does not exist.
    pub(crate) fn local(
        &mut self,
        id: &str,
        tick: u32,
        rate: Option<f32>,
        scale: Scale,
        authored: f32,
        c: &Config,
    ) {
        // A tick that does not follow the last one is a new level's first.
        let entered = self.seen.is_some_and(|seen| tick > seen.saturating_add(1));
        if c.burst > 0 && entered {
            self.entries.remove(id);
        }
        if !self.entries.contains_key(id) {
            if rate == Some(authored) && scale.is_authored() && c.burst == 0 {
                return;
            }
            // An actor waiting in its pool has not started.
            let before = match (rate, self.seen) {
                (None, _) if tick == 0 => 0.,
                // An emitter that enters later starts a pulse.
                (_, Some(_)) if tick > 0 && c.burst > 0 => 0.,
                // A decoded state does not say when the pulse began. Its burst is over.
                (Some(rate), None) if tick > 0 && c.burst > 0 => rate,
                _ => authored,
            };
            self.entries.insert(
                id.into(),
                Entry {
                    history: History::Local(RateLog::steady(before, tick, c)),
                    life: 0,
                    gone: tick == 0 && rate.is_none(),
                },
            );
        }
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        let History::Local(log) = &mut entry.history else {
            return;
        };
        match rate {
            Some(rate) => {
                log.record(tick, rate, scale, c);
                entry.gone = false;
            }
            None if !entry.gone => {
                log.retire(tick);
                entry.gone = true;
                entry.life += 1;
            }
            None => {}
        }
    }
    /// Whether an emitter has a history of its own here.
    pub(crate) fn follows(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }
    /// Follow a world emitter that differs from its `trail` from this tick on. Give it the trail
    /// from before the tick.
    pub(crate) fn split(&mut self, id: &str, trail: EmitterTrail) {
        if !self.entries.contains_key(id) {
            self.entries.insert(
                id.into(),
                Entry {
                    history: History::World(trail),
                    life: 0,
                    gone: false,
                },
            );
        }
    }
    /// Give a world emitter that was split its next tick, or `None` if its actor does not exist.
    pub(crate) fn world(&mut self, id: &str, record: Option<impl FnOnce(&mut EmitterTrail)>) {
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        let History::World(trail) = &mut entry.history else {
            return;
        };
        match record {
            Some(record) => {
                record(trail);
                entry.gone = false;
            }
            None if !entry.gone => {
                trail.samples.clear();
                entry.gone = true;
                entry.life += 1;
            }
            None => {}
        }
    }
    pub(crate) fn remove(&mut self, id: &str) {
        self.entries.remove(id);
    }
    pub(crate) fn trails_mut(&mut self) -> impl Iterator<Item = &mut EmitterTrail> {
        self.entries.values_mut().filter_map(|e| match &mut e.history {
            History::World(trail) => Some(trail),
            History::Local(_) => None,
        })
    }
    pub fn trail(&self, id: &str) -> Option<&EmitterTrail> {
        match &self.entries.get(id)?.history {
            History::World(trail) => Some(trail),
            History::Local(_) => None,
        }
    }
    pub fn rates(&self, id: &str) -> Option<&RateLog> {
        match &self.entries.get(id)?.history {
            History::Local(log) => Some(log),
            History::World(_) => None,
        }
    }
    pub fn life(&self, id: &str) -> u32 {
        self.entries.get(id).map_or(0, |e| e.life)
    }
}
pub fn inspect(p: &Project, seconds: f64) -> Result<Value> {
    if !(0.0..=86400.).contains(&seconds) {
        return Err("seconds must be within 0..86400".into());
    }
    let mut capacity = 0;
    let mut active = 0;
    let mut dropped = 0u64;
    let mut sources = vec![];
    for e in &p.scene.entities {
        if let Some(src) = &e.components.emitter
            && let Some(c) = &src.simulation
        {
            c.validate()?;
            let w = c.window(src.rate, seconds);
            capacity += c.capacity;
            active += w.active;
            dropped += u64::from(w.dropped);
            sources.push(w.report(&e.id, src, c));
        }
    }
    Ok(
        json!({"seconds":seconds,"source":"modeled","policy":"evenly spaced admission per lifetime window",
 "scope":"Configured GPU emitters before visibility, weather and collisions. Drops are cumulative from each start.",
 "capacity":capacity,"active":active,"drops":dropped,"sources":sources,
 "observation":{"gpuMs":null,"drawn":null,"reason":"Headless. Inspect the live renderer for GPU counters."}}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_rate_expiration_keeps_the_last_anchor_and_its_birth_number() {
        let long = Config { burst: 3, lifetime: 6., capacity: 4096, ..Default::default() };
        let short = Config { lifetime: 1., ..long.clone() };
        let mut history = RateLog::steady(0., 1, &long);
        for tick in 1..=220 {
            let rate = if tick % 2 == 0 { 120. } else { 0. };
            history.record(tick, rate, Scale::default(), &long);
        }
        let mut compact = history.clone();
        history.record(221, 0., Scale::default(), &long);
        compact.record(221, 0., Scale::default(), &short);
        let mut expected = history.steps.split_off(history.steps.iter().position(|s| s.from == 159.).unwrap());
        assert_eq!(expected[0].burst, 3);
        expected[0].burst = 0;
        assert_eq!(compact.base, whole(expected[0].births));
        assert_eq!(compact.steps, expected);
        assert!(compact.fits(221));
    }

    #[test]
    fn admission_is_bounded_and_reversible() {
        for rate in [0., 0.3, 1., 6.78, 43., 100., 499.99, 500., 7919., MAX_RATE] {
            for capacity in [1, 7, 43, 64, 213, 8192, MAX_CAPACITY] {
                for lifetime in [0.01, 0.3, 1., 3., 30.] {
                    let c = Config {
                        lifetime,
                        capacity,
                        start: 0.625,
                        ..Default::default()
                    };
                    for t in [0., 0.625, 0.7, 1., 3.625, 5., 100., 1800., 86400.] {
                        let w = c.window(rate, t);
                        assert!(
                            w.active <= capacity && w.active <= w.requested,
                            "{c:?} {w:?} {t}"
                        );
                        assert_eq!(w.dropped + w.admitted, w.births);
                        // As `emit_particles` in `emission.wgsl` finds it, in 32 bits.
                        let ord = |n: u32| {
                            let (k, whole, rest) = (n % w.slots, w.period / w.slots, w.period % w.slots);
                            n / w.slots * w.period + k * whole + k * rest / w.slots
                        };
                        if w.active > 0 {
                            assert!(ord(w.first) >= w.births - w.requested);
                            assert!(ord(w.admitted - 1) < w.births);
                        }
                        if w.first > 0 {
                            assert!(ord(w.first - 1) < w.births - w.requested)
                        }
                        assert!(ord(w.admitted) >= w.births);
                    }
                }
            }
        }
    }
    #[test]
    fn exact_boundary_and_budget() {
        let c = Config {
            lifetime: 2.,
            capacity: 64,
            ..Default::default()
        };
        let w = c.window(100., 4.);
        assert_eq!(
            (w.active, w.requested, w.births, w.admitted, w.dropped),
            (64, 200, 401, 129, 272)
        );
        assert!(
            Config {
                capacity: 0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        let c = Config {
            collision: Some(Collision {
                floor: Some(0.),
                ..Default::default()
            }),
            ..c
        };
        assert!(c.validate().is_err());
        assert!(
            Config {
                acceleration: [0., -9.8, 0.],
                ..c
            }
            .validate()
            .is_ok()
        );
    }

    fn world_trail_run(src: &str, emitter_json: Value, extra_entities: Vec<Value>) -> crate::Run {
        let mut p = crate::fixtures::example();
        p.game.play = Some(crate::Play::default());
        p.game.terrain = Some(crate::Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        let mut entities = vec![
            json!({"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,12,25]},"Camera":{"target":[0,0,0],"fov":45}}}),
            json!({"id":"mover","name":"Mover","components":{"Transform":{"translation":[0,0,0]},"Driver":{},"Emitter":emitter_json}}),
        ];
        entities.extend(extra_entities);
        p.scene = serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":entities})).unwrap();
        p.scripts.insert(p.game.rules.clone(), src.into());
        crate::Run::new(&p, &crate::cook_rules(src).unwrap(), 119, 0).unwrap()
    }

    fn collect_live(trail: &EmitterTrail, now: f64, c: &Config) -> Vec<(u32, BirthSample)> {
        let w = trail.window(now, c);
        let mut out = Vec::with_capacity(w.active as usize);
        for n in w.first..w.admitted {
            let birth = (n / w.slots) * w.period + ((n % w.slots) * w.period) / w.slots;
            if let Some(sample) = trail.evaluate_birth(birth, now, c) {
                out.push((birth, sample));
            }
        }
        out
    }

    #[test]
    fn world_space_trail_preserves_90_degree_turn_and_rate_cut() {
        let config = Config {
            space: Space::World,
            capacity: 256,
            lifetime: 2.0,
            velocity: [0., 0., 0.],
            spread: [0., 0., 0.],
            volume: [0., 0., 0.],
            wind: 0.,
            ..Default::default()
        };
        let emitter = json!({"kind":"smoke","rate":60.0,"color":"#ff8844","simulation":config});
        let src = r#"
          return {step(f) {
            const t = f.tick;
            if (t <= 30) {
              return {actors:{mover:{translation:[t, 0, 0], emitter:{rate:60}}}};
            }
            if (t <= 60) {
              return {actors:{mover:{translation:[30, 0, -(t - 30)], emitter:{rate:60}}}};
            }
            return {actors:{mover:{translation:[30 + (t - 60) * 5, 0, -30], emitter:{rate:0}}}};
          }}
        "#;
        let mut run = world_trail_run(src, emitter, vec![]);

        // After 60 ticks (30 east + 30 north), both legs of the 90-degree turn exist in world space.
        run.advance(60).unwrap();
        let trail = &run.state.play.as_ref().unwrap().emitter_trails["mover"];
        let now60 = trail_seconds(run.state.tick, 1.0);
        let live60 = collect_live(trail, now60, &config);
        assert_eq!(live60.len(), 60);
        for &(birth, sample) in &live60 {
            if birth < 30 {
                // Born on the eastbound leg: stays on z == 0, x in (0, 30).
                assert!(sample.position[0] > 0. && sample.position[0] < 30., "birth {birth}: {:?}", sample.position);
                assert!(sample.position[2].abs() < 1e-5, "birth {birth} drifted off east leg: {:?}", sample.position);
            } else {
                // Born on the northbound leg: stays on x == 30, z in (-30, 0).
                assert!((sample.position[0] - 30.).abs() < 1e-5, "birth {birth} drifted off north leg: {:?}", sample.position);
                assert!(sample.position[2] < 0. && sample.position[2] > -30., "birth {birth}: {:?}", sample.position);
            }
        }

        // Cut rate to 0 for 30 ticks (0.5 s) while emitter runs far away (+150 m in X).
        run.advance(30).unwrap();
        let trail = &run.state.play.as_ref().unwrap().emitter_trails["mover"];
        let now90 = trail_seconds(run.state.tick, 1.0);
        let live90 = collect_live(trail, now90, &config);
        assert_eq!(live90.len(), 60, "cutting rate to 0 must not wipe already-born particles");
        for ((b60, s60), (b90, s90)) in live60.iter().zip(live90.iter()) {
            assert_eq!(b60, b90);
            assert_eq!(s60.position, s90.position, "birth {b60} moved after emitter cut rate and moved away");
            assert!(((s90.age - s60.age) - 0.5).abs() < 1e-4, "age did not advance by 0.5 s");
        }

        // At tick 150 (t = 2.5 s, lifetime = 2.0 s), leg 1 [0..0.5s] expired, leg 2 [0.5..1.0s] still alive.
        run.advance(60).unwrap();
        let trail = &run.state.play.as_ref().unwrap().emitter_trails["mover"];
        let live150 = collect_live(trail, trail_seconds(run.state.tick, 1.0), &config);
        assert_eq!(live150.len(), 30);
        assert!(live150.iter().all(|&(b, s)| b >= 30 && (s.position[0] - 30.).abs() < 1e-5));

        // At tick 185 (t > 3.0 s), every particle has aged out cleanly.
        run.advance(35).unwrap();
        let trail = &run.state.play.as_ref().unwrap().emitter_trails["mover"];
        let live185 = collect_live(trail, trail_seconds(run.state.tick, 1.0), &config);
        assert!(live185.is_empty(), "all particles should expire once age >= lifetime");
    }

    #[test]
    fn world_space_trail_matches_replay_seek_restore_and_pause() {
        let config = Config {
            space: Space::World,
            capacity: 256,
            lifetime: 2.0,
            velocity: [0., 0., 0.],
            spread: [0., 0., 0.],
            volume: [0., 0., 0.],
            wind: 0.,
            ..Default::default()
        };
        let emitter = json!({"kind":"smoke","rate":60.0,"color":"#44ccff","simulation":config});
        let src = r#"
          return {step(f) {
            const t = f.tick;
            const rate = t <= 30 ? 60 : (t <= 55 ? 0 : 120);
            const x = t <= 30 ? t : 30;
            const z = t <= 30 ? 0 : -(t - 30);
            return {actors:{mover:{translation:[x, 0, z], emitter:{rate}}}};
          }}
        "#;
        let mut run = world_trail_run(src, emitter, vec![]);
        run.advance(45).unwrap();
        let saved = run.recording();
        run.advance(45).unwrap();

        let end_digest = run.state.digest();
        let end_trail = run.state.play.as_ref().unwrap().emitter_trails["mover"].clone();
        let paused_now = trail_seconds(run.state.tick, 1.0);
        let live_paused = collect_live(&end_trail, paused_now, &config);
        let live_half = collect_live(&end_trail, trail_seconds(run.state.tick, 0.5), &config);
        assert!(!live_paused.is_empty());

        // Seek backward and re-simulate to tick 90.
        run.seek(20).unwrap();
        run.advance(70).unwrap();
        assert_eq!(run.state.digest(), end_digest);
        assert_eq!(run.state.play.as_ref().unwrap().emitter_trails["mover"], end_trail);
        assert_eq!(collect_live(&run.state.play.as_ref().unwrap().emitter_trails["mover"], paused_now, &config), live_paused);

        // Restore recording checkpoint and advance to tick 90.
        run.restore(&saved).unwrap();
        run.advance(45).unwrap();
        assert_eq!(run.state.digest(), end_digest);
        assert_eq!(run.state.play.as_ref().unwrap().emitter_trails["mover"], end_trail);
        assert_eq!(collect_live(&run.state.play.as_ref().unwrap().emitter_trails["mover"], trail_seconds(run.state.tick, 0.5), &config), live_half);

        // Paused presentation (speed = 0 -> tick fixed at 90, alpha = 1.0) is invariant across repeated frames.
        let paused_again = collect_live(&run.state.play.as_ref().unwrap().emitter_trails["mover"], trail_seconds(run.state.tick, 1.0), &config);
        assert_eq!(paused_again, live_paused);
    }

    #[test]
    fn world_space_trail_is_bounded_and_handles_snap_and_overcapacity() {
        // 1. Bounded sample history even with 30 s lifetime and rapid rate toggling over 3,000 ticks.
        let long_cfg = Config {
            space: Space::World,
            capacity: 64,
            lifetime: 30.0,
            ..Default::default()
        };
        let mut trail = EmitterTrail::default();
        trail.record(0, [0., 0., 0.], [0., 0., 0., 1.], [0., 0., 0.], [0., 0., 0., 1.], 100., Scale::default(), [1., 1., 1.], 1., true, &long_cfg);
        for t in 1..=3000u32 {
            let rate = match t % 3 {
                0 => 0.0,
                1 => 500.0,
                _ => 120.0,
            };
            let prev_x = (t - 1) as f32 * 0.1;
            let x = t as f32 * 0.1;
            trail.record(t, [x, 0., 0.], [0., 0., 0., 1.], [prev_x, 0., 0.], [0., 0., 0., 1.], rate, Scale::default(), [1., 1., 1.], 1., true, &long_cfg);
            assert!(trail.samples.len() <= MAX_TRAIL_SAMPLES, "tick {t} exceeded MAX_TRAIL_SAMPLES: {}", trail.samples.len());
            let w = trail.window(trail_seconds(t, 1.0), &long_cfg);
            assert!(w.active <= long_cfg.capacity, "tick {t} exceeded capacity: {} > {}", w.active, long_cfg.capacity);
        }

        // 2. Teleport (`snap: true`) never streaks particles across the jump.
        let snap_cfg = Config {
            space: Space::World,
            capacity: 256,
            lifetime: 2.0,
            ..Default::default()
        };
        let mut snap_trail = EmitterTrail::default();
        snap_trail.record(0, [0., 0., 0.], [0., 0., 0., 1.], [0., 0., 0.], [0., 0., 0., 1.], 60., Scale::default(), [1., 1., 1.], 1., true, &snap_cfg);
        for t in 1..=5u32 {
            snap_trail.record(t, [t as f32, 0., 0.], [0., 0., 0., 1.], [(t - 1) as f32, 0., 0.], [0., 0., 0., 1.], 60., Scale::default(), [1., 1., 1.], 1., true, &snap_cfg);
        }
        // Tick 6 snaps directly to x = 500 (prev_position is also 500 because Arcade updates `previous` on snap).
        snap_trail.record(6, [500., 0., 0.], [0., 0., 0., 1.], [500., 0., 0.], [0., 0., 0., 1.], 60., Scale::default(), [1., 1., 1.], 1., true, &snap_cfg);
        let live_snap = collect_live(&snap_trail, trail_seconds(6, 1.0), &snap_cfg);
        assert_eq!(live_snap.len(), 6);
        for &(b, s) in &live_snap {
            assert!(s.position[0] <= 5.0 || s.position[0] >= 499.9, "birth {b} streaked into teleport gap: {:?}", s.position);
        }

        // 3. Over-capacity fade-out preserves admitted birth indices without popping/flickering.
        let cap_cfg = Config {
            space: Space::World,
            capacity: 64,
            lifetime: 2.0,
            ..Default::default()
        };
        let mut cap_trail = EmitterTrail::default();
        cap_trail.record(0, [0., 0., 0.], [0., 0., 0., 1.], [0., 0., 0.], [0., 0., 0., 1.], 100., Scale::default(), [1., 1., 1.], 1., true, &cap_cfg);
        for t in 1..=120u32 {
            cap_trail.record(t, [t as f32, 0., 0.], [0., 0., 0., 1.], [(t - 1) as f32, 0., 0.], [0., 0., 0., 1.], 100., Scale::default(), [1., 1., 1.], 1., true, &cap_cfg);
        }
        let pre_cut: std::collections::BTreeSet<u32> = collect_live(&cap_trail, trail_seconds(120, 1.0), &cap_cfg)
            .into_iter()
            .map(|(b, _)| b)
            .collect();
        assert_eq!(pre_cut.len(), 64);
        for t in 121..=200u32 {
            cap_trail.record(t, [t as f32, 0., 0.], [0., 0., 0., 1.], [(t - 1) as f32, 0., 0.], [0., 0., 0., 1.], 0., Scale::default(), [1., 1., 1.], 1., true, &cap_cfg);
            let cur: std::collections::BTreeSet<u32> = collect_live(&cap_trail, trail_seconds(t, 1.0), &cap_cfg)
                .into_iter()
                .map(|(b, _)| b)
                .collect();
            assert!(cur.is_subset(&pre_cut), "tick {t} introduced unexpected births during fade-out");
        }
    }

    #[test]
    fn world_trail_crosses_capacity_then_keeps_its_period_until_the_last_birth_expires() {
        let c = Config { space: Space::World, capacity: 4, lifetime: 0.25, ..Default::default() };
        let mut trail = EmitterTrail::default();
        let rotation = [0., 0., 0., 1.];
        for tick in 0..=24 {
            let rate = if tick <= 5 { 60. } else { 0. };
            trail.record(tick, [0.; 3], rotation, [0.; 3], rotation, rate, Scale::default(), [1.; 3], 1., true, &c);
            let expected = match tick {
                5..=15 => (15, tick),
                16..=19 => (15, 15),
                _ => (0, 0),
            };
            assert_eq!((trail.admit_period, trail.peak_tick), expected, "tick {tick}");
            if matches!(tick, 4 | 16) {
                trail = serde_json::from_slice(&serde_json::to_vec(&trail).unwrap()).unwrap();
            }
        }
    }

    #[test]
    fn refilling_the_live_suffix_preserves_every_sample_and_counter() {
        for (lifetime, burst, capacity) in [(0.1, 0, 2), (0.2, 12, 8), (2.5, 0, 1024), (95., 1, 64)] {
            let c = Config { space: Space::World, lifetime, burst, capacity, ..Default::default() };
            let mut expected = EmitterTrail::default();
            let mut spare = EmitterTrail::default();
            let q = [0., 0., 0., 1.];
            for t in (0..=260u32).chain([260, 271, 272, 0, 1, 2]) {
                let x = t as f32;
                let rate = if (37..=90).contains(&t) || t % 27 == 14 { 0. } else { 127.5 };
                let prev = if t % 19 == 3 { x } else { x - 1. };
                let record = |trail: &mut EmitterTrail| {
                    trail.record(t, [x; 3], q, [prev; 3], q, rate, Scale::default(),
                        [1.; 3], 1., t % 17 != 8, &c);
                };
                spare.refill_for_record(&expected, t, &c);
                record(&mut expected);
                record(&mut spare);
                assert_eq!(spare, expected, "tick {t} lifetime {lifetime}");
            }
        }
    }

    #[test]
    fn shared_recording_preserves_copy_on_write_and_hidden_trail_forks() {
        let emitter = json!({"kind":"smoke","color":"#ffffff","rate":120,
            "simulation":Config { space:Space::World, lifetime:0.1, burst:4, ..Default::default() }});
        let run = world_trail_run("return {step(){return {}}}", emitter, vec![]);
        let stage = run.nav.stage.as_deref().unwrap();
        let mut game = run.state.play.unwrap();
        for tick in 1..=24 {
            game.previous.follow(&game.poses);
            let p = game.poses.get_mut("mover").unwrap();
            p.translation[0] = tick as f32;
            p.visible = tick != 12;
            let saved = game.emitter_trails.clone();
            let mut standard = game.clone();
            standard.emitter_trails = (*saved).clone().into();
            let old = saved["mover"].clone();
            game.record_emitter_trails(stage, tick);
            standard.record_emitter_trails(stage, tick);
            assert_eq!(saved["mover"], old);
            assert_eq!(game.emitter_trails, standard.emitter_trails);
            assert_eq!(game.emitter_trail("mover"), standard.emitter_trail("mover"));
            assert_eq!(serde_json::to_vec(&game.emission).unwrap(), serde_json::to_vec(&standard.emission).unwrap());
        }
    }

    #[test]
    fn ordinary_trail_ticks_reuse_storage_without_changing_snapshots_or_failed_ticks() {
        let emitter = json!({"kind":"smoke","color":"#ffffff","rate":60,
            "simulation":Config { space:Space::World, ..Default::default() }});
        let src = r#"return {step(f){return f.tick===4 ? {finish:{win:true,reason:""}} : {}}}"#;
        let mut run = world_trail_run(src, emitter, vec![]);
        let trails = |run: &crate::Run| std::ptr::from_ref(&run.state.play.as_ref().unwrap().emitter_trails["mover"]);
        run.step().unwrap();
        let first = trails(&run);
        run.step().unwrap();
        assert_eq!(first, trails(&run));
        let saved = run.state.play.as_ref().unwrap().emitter_trails.clone();
        run.step().unwrap();
        assert_eq!(saved["mover"].total_births, 2);
        assert_eq!(run.state.play.as_ref().unwrap().emitter_trails["mover"].total_births, 3);
        let digest = run.state.digest();
        assert!(run.step().unwrap_err().contains("finish"));
        assert_eq!(digest, run.state.digest());
    }

    #[test]
    fn an_idle_moving_trail_starts_at_its_last_pose_and_respects_snap() {
        let config = Config { space:Space::World, ..Default::default() };
        let emitter = json!({"kind":"smoke","color":"#ffffff","rate":0,"simulation":config});
        for (snap, expected) in [(false, 11.5), (true, 12.)] {
            let src = "return {step(f){const t=f.tick;return {actors:{mover:{translation:[t,0,0],snap:SNAP&&t===12,emitter:{rate:t<12?0:60}}}}}}";
            let mut run = world_trail_run(&src.replace("SNAP", &snap.to_string()), emitter.clone(), vec![]);
            run.advance(11).unwrap();
            let idle = &run.state.play.as_ref().unwrap().emitter_trails["mover"];
            assert_eq!(idle.samples.len(), 2);
            assert_eq!(idle.samples[1].position[0], 11.);
            run.step().unwrap();
            let trail = &run.state.play.as_ref().unwrap().emitter_trails["mover"];
            let birth = trail.evaluate_birth(0, 12. / 60., &config).unwrap();
            assert_eq!(birth.position[0], expected);
        }
    }

    #[test]
    fn recent_and_expiring_births_match_full_history_with_bursts_and_snaps() {
        let c = Config { space: Space::World, lifetime: 0.7, burst: 6, ..Default::default() };
        let mut trail = EmitterTrail::default();
        let q = [0., 0., 0., 1.];
        for tick in 0..=90 {
            let t = tick as f32;
            let rate = if tick % 7 == 1 { 0. } else { 130. };
            let prev = if tick % 11 == 5 { t } else { t - 1. };
            trail.record(tick, [t; 3], q, [prev; 3], q, rate, Scale::default(), [1.; 3], 1., true, &c);
        }
        let seconds = |s: &TrailSample| f64::from(s.tick) / f64::from(crate::HZ);
        let now = seconds(trail.samples.last().unwrap());
        let pair = |s: &[TrailSample]| EmitterTrail { samples: s.to_vec(), ..Default::default() };
        for tick in 44..=91 {
            for alpha in [0., 0.00001, 0.25, 0.75, 1.] {
                let t = trail_seconds(tick, alpha);
                let i = trail.samples.partition_point(|s| seconds(s) <= t);
                let lo = i.saturating_sub(1).min(trail.samples.len() - 2);
                let exact = pair(&trail.samples[lo..lo + 2]);
                assert_eq!(trail.births_at_or_before(t), exact.births_at_or_before(t));
            }
        }
        for ordinal in trail.samples[0].births..trail.total_births {
            let i = trail.samples.partition_point(|s| s.births <= ordinal);
            let exact = pair(&trail.samples[i - 1..i + 1]);
            let birth = trail.evaluate_birth(ordinal, now, &c);
            assert_eq!(birth, exact.evaluate_birth(ordinal, now, &c));
            if let Some(b) = birth {
                let span = exact.samples[1].births - exact.samples[0].births;
                let f = ((f64::from(ordinal - exact.samples[0].births) + 0.5) / f64::from(span)) as f32;
                let expected = glam::Quat::IDENTITY.lerp(glam::Quat::IDENTITY, f).normalize().to_array();
                assert_eq!(b.rotation.map(f32::to_bits), expected.map(f32::to_bits));
            }
        }
    }

    #[test]
    fn spent_trail_preserves_the_ordinal_and_a_new_burst_after_idle() {
        let c = Config { space: Space::World, lifetime: 0.2, burst: 8, capacity: 3, ..Default::default() };
        let mut trail = EmitterTrail::default();
        let q = [0., 0., 0., 1.];
        for tick in 0..=90 {
            let rate = if tick == 1 || tick == 90 { 60. } else { 0. };
            trail.record(tick, [1.; 3], q, [1.; 3], q, rate, Scale::default(), [1.; 3], 1., true, &c);
            for alpha in [0., 0.5, 1.] {
                let now = trail_seconds(tick, alpha);
                let end = trail.births_at_or_before(now);
                let first = trail.births_at_or_before(now - f64::from(c.lifetime)).min(end);
                let w = trail.window(now, &c);
                assert_eq!((w.births, w.requested), (end, end - first));
                if tick == 2 {
                    assert!(w.active > 0, "the rate cut must not cull a live burst");
                }
                if tick == 89 {
                    assert_eq!((w.births, w.active, w.admitted), (9, 0, 9));
                }
            }
        }
        assert_eq!(trail.total_births, 18);
        assert_eq!(admitted(u32::MAX, 7, 7), u32::MAX);
    }

    #[test]
    fn trail_pairing_keeps_mount_order_distinct_from_id_order() {
        let emitter = |rate| json!({
            "kind":"smoke","color":"#ffffff","rate":rate,
            "simulation":Config { space:Space::World, ..Default::default() }
        });
        // The two unmounted emitters precede the driver. Their first ID
        // matches the trail table, but the next one does not.
        let mut run = world_trail_run("return {step(){return {}}}", emitter(120), vec![
            json!({"id":"a","name":"A","components":{"Emitter":emitter(60)}}),
            json!({"id":"z","name":"Z","components":{"Emitter":emitter(180)}}),
        ]);
        let specs = &run.nav.stage.as_ref().unwrap().emitters;
        assert_eq!(specs.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a", "z", "mover"]);
        let rows = crate::arcade::EmitterSpec::recording_order(specs);
        assert_eq!(rows.map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a", "mover", "z"]);
        run.advance(3).unwrap();
        let trails = &run.state.play.as_ref().unwrap().emitter_trails;
        assert_eq!((trails["a"].total_births, trails["mover"].total_births, trails["z"].total_births), (3, 6, 9));
        // A restored table missing one ID must not double-record its matched prefix.
        run.state.play.as_mut().unwrap().emitter_trails.remove("z");
        run.step().unwrap();
        let trails = &run.state.play.as_ref().unwrap().emitter_trails;
        assert_eq!((trails["a"].total_births, trails["mover"].total_births, trails["z"].total_births), (4, 8, 3));
    }

    #[test]
    #[should_panic(expected = "duplicate emitter ID")]
    fn invalid_duplicate_mount_cannot_retry_pairing_forever() {
        let emitter = json!({"kind":"smoke","color":"#ffffff","rate":60,
            "simulation":Config { space:Space::World, ..Default::default() }});
        let mut run = world_trail_run("return {step(){return {}}}", emitter, vec![]);
        let mut stage = run.nav.stage.as_deref().unwrap().clone();
        stage.emitters.push(stage.emitters[0].clone());
        run.state.play.as_mut().unwrap().record_emitter_trails(&stage, 1);
    }

    #[test]
    fn mixed_emitter_batches_keep_the_same_gameplay_and_display_histories() {
        let emitter = |space| json!({"kind":"smoke","color":"#ffffff","rate":60,
            "simulation":Config { space, ..Default::default() }});
        let extras = (0..96).map(|i| {
            let space = if i % 5 == 0 { Space::Local } else { Space::World };
            json!({"id":format!("smoke-{i:02}"),"name":"Smoke","components":{"Driver":{},"Emitter":emitter(space)}})
        }).collect();
        let run = world_trail_run("return {step(){return {}}}", emitter(Space::World), extras);
        let stage = run.nav.stage.as_deref().unwrap();
        let mut game = run.state.play.unwrap();
        for tick in 1..=4 {
            game.previous.follow(&game.poses);
            for i in 0..96 {
                let id = format!("smoke-{i:02}");
                if tick >= 3 && i % 11 == 2 {
                    game.poses.remove(&id);
                    continue;
                }
                let pose = game.poses.get_mut(&id).unwrap();
                pose.translation[0] = tick as f32;
                if tick == 2 {
                    pose.visible = i % 7 != 1;
                    if i % 5 == 0 {
                        pose.emitter.as_mut().unwrap().rate = 120.;
                    }
                }
            }
            let mut parallel = game.clone();
            crate::parallel::with_threads(1, || game.record_emitter_trails(stage, tick));
            crate::parallel::with_threads(4, || parallel.record_emitter_trails(stage, tick));
            assert_eq!(parallel.emitter_trails, game.emitter_trails);
            // Ledger intentionally ignores its histories for PartialEq.
            assert_eq!(serde_json::to_vec(&parallel.emission).unwrap(), serde_json::to_vec(&game.emission).unwrap());
        }
        assert!(game.emission.rates("smoke-00").is_some());
        assert_eq!(game.emitter_trails["smoke-01"].total_births, 1);
        assert_eq!(game.emitter_trail("smoke-01").unwrap().total_births, 4);
        assert_eq!(game.emitter_trails["smoke-02"].total_births, 2);
        assert_eq!(game.emission.life("smoke-02"), 1);
    }

    #[test]
    fn world_space_child_mount_records_parent_motion() {
        let config = Config {
            space: Space::World,
            capacity: 128,
            lifetime: 2.0,
            velocity: [0., 0., 0.],
            spread: [0., 0., 0.],
            volume: [0., 0., 0.],
            wind: 0.,
            ..Default::default()
        };
        let mut p = crate::fixtures::example();
        p.game.play = Some(crate::Play::default());
        p.game.terrain = Some(crate::Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,12,25]},"Camera":{"target":[0,0,0],"fov":45}}},
                {"id":"ship","name":"Ship","components":{"Transform":{"translation":[0,0,0]},"Driver":{}}},
                {"id":"exhaust","name":"Exhaust","parent":"ship","components":{
                    "Transform":{"translation":[0,0,2]},
                    "Emitter":{"kind":"smoke","rate":60.0,"color":"#ffffff","simulation":config}
                }}
            ]
        })).unwrap();
        let src = r#"
          return {step(f) {
            return {actors:{ship:{translation:[f.tick, 0, 0]}}};
          }}
        "#;
        p.scripts.insert(p.game.rules.clone(), src.into());
        let mut run = crate::Run::new(&p, &crate::cook_rules(src).unwrap(), 119, 0).unwrap();
        run.advance(20).unwrap();
        let trail = &run.state.play.as_ref().unwrap().emitter_trails["exhaust"];
        let live = collect_live(trail, trail_seconds(run.state.tick, 1.0), &config);
        assert_eq!(live.len(), 20);
        // Child offset +2 in Z follows parent's X translation while leaving older particles behind.
        assert!((live[0].1.position[0] - 0.5).abs() < 1e-4);
        assert!((live[0].1.position[2] - 2.0).abs() < 1e-4);
        assert!((live[19].1.position[0] - 19.5).abs() < 1e-4);
        assert!((live[19].1.position[2] - 2.0).abs() < 1e-4);
    }

    #[test]
    fn gpu_sim_schema_defaults_validation_and_zero_digest_drift() {
        // 1. Default Config omits all new presentation-sim fields cleanly for backward compatibility.
        let def = Config::default();
        assert!(!def.uses_gpu_sim());
        let val = serde_json::to_value(&def).unwrap();
        let obj = val.as_object().unwrap();
        for absent in [
            "sceneLight",
            "gpuSim",
            "turbulence",
            "collideScene",
            "attractor",
            "ribbon",
            "subEmitter",
        ] {
            assert!(
                !obj.contains_key(absent),
                "default Config must omit {absent}: {val}"
            );
        }

        // 2. Opt-in GPU sim fields parse, validate, and round-trip cleanly.
        let full_json = json!({
            "capacity": 512,
            "lifetime": 2.5,
            "acceleration": [0.0, -9.81, 0.0],
            "sceneLight": true,
            "gpuSim": true,
            "turbulence": {"strength": 4.0, "frequency": 1.2, "scrollSpeed": 1.5},
            "collideScene": {"enabled": true, "friction": 0.3, "restitution": 0.65, "depthBuffer": true, "radiusScale": 1.2},
            "attractor": {"center": [0.0, 2.0, 0.0], "strength": 12.0, "radial": 1.0, "swirl": 2.5, "axis": [0.0, 1.0, 0.0], "radius": 15.0, "local": true},
            "ribbon": {"enabled": true, "width": 0.04, "segments": 6, "stretch": 1.5},
            "subEmitter": {"burstCount": 6, "spread": 2.0, "speed": 4.5, "color": "#ffaa44", "lifetime": 0.5, "radius": 0.02, "onCollision": true, "onWater": true}
        });
        let full: Config = serde_json::from_value(full_json).unwrap();
        assert!(full.uses_gpu_sim());
        full.validate().unwrap();
        let roundtrip: Config = serde_json::from_value(serde_json::to_value(&full).unwrap()).unwrap();
        assert_eq!(full, roundtrip);

        // 3. Invalid opt-in field ranges are rejected cleanly.
        let bad_cases = [
            json!({"turbulence": {"strength": -1.0}}),
            json!({"turbulence": {"frequency": 0.0}}),
            json!({"collideScene": {"restitution": 1.5}}),
            json!({"collideScene": {"friction": -0.1}}),
            json!({"attractor": {"axis": [0.0, 0.0, 0.0]}}),
            json!({"attractor": {"strength": 500.0}}),
            json!({"ribbon": {"segments": 0}}),
            json!({"ribbon": {"segments": 257}}),
            json!({"subEmitter": {"burstCount": 0}}),
            json!({"subEmitter": {"burstCount": 4097}}),
            json!({"subEmitter": {"color": "not-a-color"}}),
            json!({"subEmitter": {"lifetime": 0.01}}),
        ];
        for bad in bad_cases {
            let cfg: Config = serde_json::from_value(bad.clone()).unwrap();
            assert!(cfg.validate().is_err(), "expected validation failure for {bad}");
        }

        // 4. Zero gameplay digest drift between analytic emitter and full GPU-sim emitter.
        let src = r#"
          return {step(f) {
            const x = Math.sin(f.tick * 0.1) * 4.0;
            const z = Math.cos(f.tick * 0.1) * 4.0;
            return {actors:{mover:{translation:[x, 1.0, z], emitter:{rate: 90}}}};
          }}
        "#;
        let analytic_emitter = json!({"kind":"embers","rate":90.0,"color":"#ff8844","simulation":def});
        let gpu_emitter = json!({"kind":"embers","rate":90.0,"color":"#ff8844","simulation":full});
        let mut run_a = world_trail_run(src, analytic_emitter, vec![]);
        let mut run_b = world_trail_run(src, gpu_emitter, vec![]);
        assert_eq!(run_a.state.digest(), run_b.state.digest());
        for step in [30, 30, 60] {
            run_a.advance(step).unwrap();
            run_b.advance(step).unwrap();
            assert_eq!(
                run_a.state.digest(),
                run_b.state.digest(),
                "presentation GPU sim options must never change deterministic gameplay digest"
            );
        }

        // 5. A local emitter counts pulses from idle on every tick, outside the gameplay state.
        let pulses = Config { lifetime: 0.5, capacity: 64, ..Default::default() };
        let emitter = json!({"kind":"embers","rate":0.0,"color":"#ff8844","simulation":pulses});
        let src = "return {step(f){return {actors:{mover:{emitter:{rate:f.tick%40===0?300:0}}}}}}";
        let mut run = world_trail_run(src, emitter, vec![]);
        run.advance(130).unwrap();
        let log = run.state.play.as_ref().unwrap().emission.rates("mover").unwrap().clone();
        assert_eq!([79., 80., 119., 120.].map(|t| log.count(t)), [5, 10, 10, 15]);
        let last: Vec<_> = log.runs(10, 15).collect();
        assert!(matches!(last[..], [BirthRun { first: 10, count: 5, .. }]), "{last:?}");
        assert!((last[0].at - 119.1).abs() < 1e-6 && (last[0].every - 0.2).abs() < 1e-6);
        let w = log.window(125., &pulses);
        assert_eq!((w.births, w.requested, w.active), (15, 5, 5));
        assert!(!serde_json::to_string(&run.state).unwrap().contains("emission\":{"));
        run.seek(35).unwrap();
        run.advance(95).unwrap();
        assert_eq!(run.state.play.as_ref().unwrap().emission.rates("mover"), Some(&log));
        // Also when it goes on from a saved state, and then back to a tick after it.
        run.seek(45).unwrap();
        let mut late = world_trail_run(src, json!({"kind":"embers","rate":0.0,"color":"#ff8844","simulation":pulses}), vec![]);
        late.resume(&run.saved().unwrap()).unwrap();
        assert_eq!((late.nearest(60), late.nearest(44)), (45, 0));
        late.advance(85).unwrap();
        assert_eq!(late.state.play.as_ref().unwrap().emission.rates("mover"), Some(&log));
        assert_eq!(late.nearest(60), 45);
        late.seek(60).unwrap();
        late.advance(70).unwrap();
        assert_eq!(late.state.play.as_ref().unwrap().emission.rates("mover"), Some(&log));

        // 6. Up to its first change, the log agrees with the steady window it takes over from.
        for (rate, start) in [(7.3f32, 0.), (60., 0.4), (490., 0.)] {
            let c = Config { start, lifetime: 1.3, capacity: 100, ..Default::default() };
            let mut log = RateLog::steady(rate, 90, &c);
            log.record(90, 0., Scale::default(), &c);
            for tick in [40., 63.25, 89.] {
                let (steady, logged) = (c.window(rate, (tick + 1.) / 60.), log.window(tick, &c));
                assert_eq!((logged.births, logged.requested), (steady.births, steady.requested), "{rate} {tick}");
            }
            assert_eq!(log.window(300., &c).requested, 0);
        }

        // 7. Rates that change every tick stay bounded and keep every birth.
        let c = Config { lifetime: 30., ..Default::default() };
        let mut log = RateLog::steady(0., 1, &c);
        let mut total = 0.5;
        for tick in 1..=3000u32 {
            let rate = (tick % 7) as f32 * 60.;
            log.record(tick, rate, Scale::default(), &c);
            total += f64::from(tick % 7);
            assert!(log.steps.len() <= MAX_RATE_STEPS);
            assert_eq!(log.count(f64::from(tick)), total as u32, "tick {tick}");
        }

        // 8. A hidden world emitter carries on for the renderer. Its gameplay trail stops.
        let c = Config { space: Space::World, lifetime: 1., ..Default::default() };
        let emitter = json!({"kind":"embers","rate":60.0,"color":"#ff8844","simulation":c});
        let src = "return {step(f){return {actors:{mover:{visible:f.tick<=30||f.tick>60}}}}}";
        let mut run = world_trail_run(src, emitter, vec![]);
        for (ticks, gameplay, shown) in [(30, 30, 30), (30, 30, 60), (10, 40, 70)] {
            run.advance(ticks).unwrap();
            let game = run.state.play.as_ref().unwrap();
            assert_eq!(game.emitter_trails["mover"].total_births, gameplay);
            assert_eq!(game.emitter_trail("mover").unwrap().total_births, shown);
        }

        // 9. A burst is born whole at the start of a pulse, on top of the rate, and once per pulse.
        let births = |run: &crate::Run, at: f64, c: &Config| {
            let game = run.state.play.as_ref().unwrap();
            match c.space {
                Space::Local => game.emission.rates("mover").unwrap().count(at * 60.),
                Space::World => game.emitter_trail("mover").unwrap().births_at_or_before(at),
            }
        };
        for space in [Space::World, Space::Local] {
            let c = Config { space, burst: 20, lifetime: 0.5, capacity: 64, ..Default::default() };
            let emitter = |rate: f32| json!({"kind":"embers","rate":rate,"color":"#ff8844","simulation":c});
            // Rate rises at 10, changes at 12, falls at 16 and rises again at 40. The scene starts
            // with the rate set in the second case, which bursts at once.
            let rules = "return {step(f){const t=f.tick;return {actors:{mover:{emitter:{rate:t<START?60:t<10?0:t<12?60:t<16?120:t<40?0:60}}}}}}";
            // A local emitter's clock starts a tick before the first.
            let first = if space == Space::Local { 25 } else { 23 };
            for (start, early) in [(0, 0), (4, first)] {
                let src = rules.replace("START", &start.to_string());
                let mut run = world_trail_run(&src, emitter(if start > 0 { 60. } else { 0. }), vec![]);
                run.advance(9).unwrap();
                let before = births(&run, 9. / 60., &c);
                assert!(before.abs_diff(early) <= 1 && (before == 0) == (start == 0), "{space:?} {before}");
                run.advance(1).unwrap();
                // Every one of them at the first moment of the tick, whatever frame looks first.
                assert_eq!(births(&run, 9. / 60., &c) - before, 20, "{space:?}");
                run.advance(29).unwrap();
                assert_eq!(births(&run, 39. / 60., &c) - before, 30, "{space:?}");
                let digest = run.state.digest();
                run.advance(5).unwrap();
                assert_eq!(births(&run, 39. / 60., &c) - before, 50, "{space:?}");
                run.seek(39).unwrap();
                assert_eq!(run.state.digest(), digest);
            }
            // Hiding is no pulse. Showing and starting in one tick is, and so is coming back.
            let src = "return {step(f){const t=f.tick;return {actors:{mover:{visible:t>=5&&(t<20||t>=30),emitter:{rate:t<5?0:60}}}}}}";
            let mut run = world_trail_run(src, emitter(0.), vec![]);
            run.advance(45).unwrap();
            assert_eq!(births(&run, 45. / 60., &c), 20 + 41, "{space:?}");
            if space == Space::World {
                assert_eq!(run.state.play.as_ref().unwrap().emitter_trails["mover"].total_births, 20 + 31);
            }
            // A state from the network carries no local record. That is not a new pulse.
            let mut state = serde_json::from_value::<crate::State>(json!(run.state)).unwrap();
            assert_eq!(state.digest(), run.state.digest());
            let live = |s: &crate::State| {
                let game = s.play.as_ref().unwrap();
                match space {
                    Space::Local => game.emission.rates("mover").unwrap().window(46., &c).requested,
                    Space::World => game.emitter_trail("mover").unwrap().window(46. / 60., &c).requested,
                }
            };
            run.advance(1).unwrap();
            std::mem::swap(&mut state, &mut run.state);
            run.advance(1).unwrap();
            assert!(live(&run.state) <= live(&state) + 1, "{space:?}");
        }
        // The moment holds under pressure: pulses every other tick for the longest lifetime.
        let c = Config { burst: 3, lifetime: 30., capacity: 8192, ..Default::default() };
        let mut log = RateLog::steady(0., 1, &c);
        let mut trail = EmitterTrail::default();
        let o = [0.; 3];
        for tick in 0..=3000u32 {
            let rate = if tick % 2 == 1 { 60. } else { 0. };
            trail.record(tick, o, [0., 0., 0., 1.], o, [0., 0., 0., 1.], rate, Scale::default(), o, 1., true, &c);
            assert!(trail.samples.len() <= MAX_TRAIL_SAMPLES);
            assert!(trail.fits(trail.last_tick));
            if tick > 0 {
                log.record(tick, rate, Scale::default(), &c);
                let all: Vec<_> = log.runs(0, u32::MAX >> 1).collect();
                assert!(all.len() <= MAX_RATE_STEPS && all.windows(2).all(|r| r[0].first + r[0].count == r[1].first));
            }
        }
        assert_eq!((log.count(3000.), trail.total_births), (6000, 6000));
        // Without a game the settings alone say the same, and overflow keeps one selection.
        let c = Config { burst: 30, start: 0.5, lifetime: 1., capacity: 40, ..Default::default() };
        assert_eq!([0.49, 0.5, 0.75, 1.5].map(|s| c.window(20., s).requested), [0, 31, 36, 20]);
        assert_eq!([1.2, 1.3, 1.4].map(|s| c.window(20., s).period), [50; 3]);
        assert_eq!(c.window(0., 1.).births, 0);
        assert!(Config { burst: 41, ..c.clone() }.validate().unwrap_err().contains("burst must be 0..capacity"));
        assert!(!json!(Config::default()).to_string().contains("burst"));

        // 10. Size and speed belong to the births after a change. When and how many are born, and
        // the state of a game that leaves them alone, stay as they were.
        let big = Scale { size: 4., speed: 2. };
        for space in [Space::World, Space::Local] {
            let c = Config { space, burst: 8, lifetime: 1., capacity: 200, ..Default::default() };
            let emitter = json!({"kind":"dust","rate":0.0,"color":"#ff8844","simulation":c});
            let rules = "return {step(f){const t=f.tick;return {actors:{mover:{emitter:{rate:t<10?0:60 EDIT}}}}}}";
            let play = |edit: &str| {
                let mut run = world_trail_run(&rules.replace("EDIT", edit), emitter.clone(), vec![]);
                run.advance(40).unwrap();
                run
            };
            let (plain, scaled) = (play(""), play(",size:t<30?1:4,speed:t<30?1:2"));
            assert_eq!(births(&plain, 40. / 60., &c), births(&scaled, 40. / 60., &c));
            let of = |run: &crate::Run| -> Vec<Scale> {
                let game = run.state.play.as_ref().unwrap();
                let end = births(run, 40. / 60., &c);
                match space {
                    Space::Local => (game.emission.rates("mover").unwrap().runs(0, end))
                        .flat_map(|r| vec![r.scale; r.count as usize])
                        .collect(),
                    Space::World => (0..end)
                        .map(|n| game.emitter_trail("mover").unwrap().evaluate_birth(n, 40. / 60., &c).unwrap().scale)
                        .collect(),
                }
            };
            let (all, late) = (of(&scaled), of(&scaled).iter().filter(|s| **s == big).count());
            assert!(late == 11 && all[all.len() - 11..].iter().all(|s| *s == big), "{space:?} {all:?}");
            assert!(of(&plain).iter().all(Scale::is_authored));
            assert_eq!(plain.state.digest(), play(",size:1,speed:1").state.digest());
            assert!(!json!(plain.state).to_string().contains("\"speed\":1"));
            // A pulse and its size may start in one tick.
            let pulse = play(",size:t<10?1:4,speed:t<10?1:2");
            assert!(of(&pulse).iter().all(|s| *s == big), "{space:?}");
        }
        let mut e = crate::illumination::Emission { color: "#ffffff".into(), rate: 1., size: 1., speed: 1. };
        for bad in [json!({"size":0}), json!({"size":101}), json!({"speed":-1})] {
            assert!(e.edit(serde_json::from_value(bad).unwrap()).is_err());
        }
    }

    /// An emitter in the world that starts a pulse with the scene keeps its burst for a lifetime.
    #[test]
    fn a_burst_on_the_first_tick_lives_its_lifetime() {
        let c = Config { space: Space::World, capacity: 64, burst: 40, lifetime: 1., ..Default::default() };
        let mut trail = EmitterTrail::default();
        let still = ([0.; 3], [0., 0., 0., 1.]);
        for tick in 0..=70 {
            trail.record(
                tick, still.0, still.1, still.0, still.1, 0.5, Scale::default(), [1.; 3], 1., true, &c,
            );
            let live = trail.window(f64::from(tick) / f64::from(crate::HZ), &c).active;
            let expected = if (1..60).contains(&tick) { 40..=41 } else { 0..=1 };
            assert!(tick == 60 || expected.contains(&live), "{live} live at tick {tick}");
        }
    }

    #[test]
    fn a_sheet_is_checked_and_left_out_when_absent() {
        let sheet = Sheet { surface: "film".into(), ..Default::default() };
        let with = |edit: &dyn Fn(&mut Sheet)| {
            let mut s = sheet.clone();
            edit(&mut s);
            Config { sheet: Some(s), radius: [20., 34.], ..Default::default() }.validate()
        };
        with(&|_| ()).unwrap();
        with(&|s| s.frames = 64).unwrap();
        with(&|s| s.zoom = [0.36, 0.42]).unwrap();
        assert_eq!((sheet.frame_count(), Sheet { frames: 9, ..sheet.clone() }.frame_count()), (64, 9));
        let wrong: [&dyn Fn(&mut Sheet); 12] = [
            &|s| s.surface.clear(),
            &|s| s.columns = 0,
            &|s| s.rows = 33,
            &|s| s.frames = 65,
            &|s| s.seconds = -1.,
            &|s| s.ease = 0.5,
            &|s| s.turn = 4.,
            &|s| s.foot = f32::NAN,
            &|s| s.fade = [0.6, 0.5],
            &|s| s.zoom = [0., 1.],
            &|s| s.motion = 1.5,
            &|s| s.fire_color = "orange".into(),
        ];
        for (i, edit) in wrong.iter().enumerate() {
            assert!(with(edit).is_err(), "case {i}");
        }
        let both = Config { sheet: Some(sheet), ribbon: Some(Ribbon::default()), ..Default::default() };
        assert!(both.validate().is_err());
        assert!(Config { size_spread: 1., ..Default::default() }.validate().is_err());
        assert!(Config { outward: 60., ..Default::default() }.validate().is_ok());
        assert!(Config { outward: 201., ..Default::default() }.validate().is_err());
        // Emitters without the new settings are stored as before.
        let text = serde_json::to_string(&Config::default()).unwrap();
        assert!(["sheet", "sizeSpread", "outward"].iter().all(|k| !text.contains(k)), "{text}");
        let read: Config = serde_json::from_str(r#"{"sheet":{"surface":"film","loop":true,"sunRight":true}}"#).unwrap();
        let read = read.sheet.unwrap();
        assert!(read.looped && read.sun_right && read.columns == 8);
        assert!(!serde_json::to_string(&read).unwrap().contains("motion"), "sheets without it are stored as before");
    }
}
