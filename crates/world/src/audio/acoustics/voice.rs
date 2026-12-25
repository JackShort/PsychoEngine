//! Per-voice state of the spatial renderer. The owner calls `retarget` on the
//! control lattice and `frame` once per sample.
use super::head::Shadow;
use super::path::{Aim, Path};
use super::*;
use crate::audio::quiet::Loudness;
use std::sync::Arc;

/// Immutable context shared by every voice of one mix or stream. When a room
/// moves, `with` makes the next one.
#[derive(Clone)]
pub struct Scene {
    pub spatial: Arc<Spatial>,
    pub zones: Arc<[Zone]>,
    pub shadow: Shadow,
    pub(super) links: Arc<[[usize; 2]]>,
    pub places: Places,
}
impl Scene {
    pub fn new(routing: &Routing) -> Option<Arc<Self>> {
        let spatial = routing.spatial.clone()?;
        Some(Arc::new(Self {
            shadow: Shadow::new(spatial.head_radius, spatial.speed_of_sound),
            links: Self::link(&spatial, &routing.zones).into(),
            zones: routing.zones.clone().into(),
            places: Places::new(&routing.zones),
            spatial: spatial.into(),
        }))
    }
    pub fn with(&self, places: &Places) -> Arc<Self> {
        Arc::new(Self { places: places.clone(), ..self.clone() })
    }
    /// Level, corner and direction of one path as the renderer's controls.
    pub(super) fn aim(&self, panning: Panning, head: &Head, dir: Vec3, gain: f32, hz: f32) -> Aim {
        let (x, y, z) = (dir.dot(head.right), dir.dot(head.up()), dir.dot(head.forward));
        match panning {
            Panning::Binaural => {
                let s = &self.spatial;
                let ears = head::ears(x, y, z, s.head_radius, s.speed_of_sound);
                Aim::new(gain, hz, 0., Some(ears))
            }
            Panning::Pan => {
                let behind = (-z).clamp(0., 1.);
                let rear = if behind == 0. { OPEN } else { OPEN * (1. - 0.78 * behind) };
                Aim::new(
                    gain * (1. - 0.14 * behind),
                    air::series(hz, rear),
                    x.clamp(-0.97, 0.97),
                    None,
                )
            }
        }
    }
}

/// Where a voice was first heard, for the mix report.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Placed {
    pub panning: Panning,
    /// Degrees to the listener's right and above the horizon.
    pub azimuth: f32,
    pub elevation: f32,
    pub distance: f32,
    pub attenuation: f32,
    /// Lowest direct transmission and loudest bent path heard so far.
    pub transmission: f32,
    pub routed: f32,
    pub rate: [f32; 2],
}

#[derive(Clone, Copy)]
struct Ramp {
    now: f32,
    step: f32,
    to: f32,
}
impl Ramp {
    fn aim(&mut self, to: f32, frames: u32) {
        self.to = to;
        if frames == 0 {
            self.now = to;
            self.step = 0.;
        } else {
            self.step = (to - self.now) / frames as f32
        }
    }
    /// The value `n` samples from now, when `left` are left to its aim.
    fn ahead(&self, n: u32, left: u32) -> f32 {
        if n >= left { self.to } else { self.now + self.step * n as f32 }
    }
}
/// How much louder than its input both ears of the head model get, over the
/// bands of a noise, and how much one side of the stereo fold does.
const EARS: f32 = 3.;
const FOLD: f32 = 1.42;

pub struct Renderer {
    scene: Arc<Scene>,
    source: Source,
    bounds: [f32; 2],
    direct: Path,
    bent: Option<Box<Path>>,
    rate: Ramp,
    /// Per-zone reverb sends ramped smoothly across boundaries so crossing
    /// between zones crossfades without resetting or dropping outgoing tails.
    sends: Vec<Ramp>,
    left: u32,
    keys: Vec<(u64, [f32; 4])>,
    cursor: usize,
    heard: [f32; 4],
    diff_keys: Vec<(u64, Option<DiffractionPath>)>,
    diff_cursor: usize,
    heard_diff: Option<DiffractionPath>,
    time: u64,
    fresh: bool,
    pub placed: Placed,
}
const CLEAR: [f32; 4] = [1., OPEN, 1., OPEN];
impl Renderer {
    /// `source` and `listener` are the greatest speeds either will reach.
    pub fn new(scene: &Arc<Scene>, emitter: &Emitter, range: f32, source: f32, listener: f32) -> Self {
        let resolved = scene.spatial.source(emitter, range);
        let flat = Ramp { now: 0., step: 0., to: 0. };
        Self {
            bounds: resolved.rates(scene.spatial.speed_of_sound, source, listener),
            source: resolved,
            scene: scene.clone(),
            direct: Path::new(Aim::new(0., OPEN, 0., None)),
            bent: None,
            rate: Ramp { now: 1., to: 1., ..flat },
            sends: vec![flat; scene.zones.len()],
            left: 0,
            keys: vec![],
            cursor: 0,
            heard: CLEAR,
            diff_keys: vec![],
            diff_cursor: 0,
            heard_diff: None,
            time: 0,
            fresh: true,
            placed: Placed { panning: resolved.panning, transmission: 1., rate: [1.; 2], ..Default::default() },
        }
    }
    /// The rooms stand elsewhere from the next `retarget` on.
    pub fn enter(&mut self, scene: &Arc<Scene>) {
        self.scene = scene.clone()
    }
    pub fn bounds(&self) -> [f32; 2] {
        self.bounds
    }
    /// The smoothed obstruction now applied, zone walls included: direct
    /// transmission and lowpass, then the same for the path through portals.
    pub fn heard(&self) -> [f32; 4] {
        self.heard
    }
    pub fn moving(&self) -> bool {
        self.bounds != [1.; 2]
    }
    /// Playback-rate ratio of the sample about to be rendered.
    pub fn rate(&self) -> f32 {
        self.rate.now
    }
    /// Measured obstruction of the direct and bent paths from `sample` on.
    /// Rows arrive in time order: transmission, corner, then the same for the
    /// bent path.
    pub fn obstruct(&mut self, sample: u64, row: [f32; 4]) {
        if self.cursor > 0 {
            self.keys.drain(..self.cursor);
            self.cursor = 0;
        }
        self.keys.push((sample, row))
    }
    /// Measured obstacle-edge diffraction path from `sample` on (`None` clears).
    pub fn diffract(&mut self, sample: u64, path: Option<DiffractionPath>) {
        if self.diff_cursor > 0 {
            self.diff_keys.drain(..self.diff_cursor);
            self.diff_cursor = 0;
        }
        self.diff_keys.push((sample, path));
    }
    fn keyed_diff(&mut self, sample: u64) -> Option<DiffractionPath> {
        while self.diff_cursor + 1 < self.diff_keys.len()
            && self.diff_keys[self.diff_cursor + 1].0 <= sample
        {
            self.diff_cursor += 1;
        }
        let &(start, a) = self.diff_keys.get(self.diff_cursor)?;
        match self.diff_keys.get(self.diff_cursor + 1) {
            Some(&(end, b)) if sample > start => {
                let t = (sample - start) as f32 / (end - start) as f32;
                match (a, b) {
                    (Some(da), Some(db)) => Some(da.lerp(db, t)),
                    (Some(da), None) => Some(DiffractionPath {
                        gain: da.gain * (1. - t),
                        ..da
                    }),
                    (None, Some(db)) => Some(DiffractionPath {
                        gain: db.gain * t,
                        ..db
                    }),
                    (None, None) => None,
                }
            }
            _ => a,
        }
    }
    fn keyed(&mut self, sample: u64) -> [f32; 4] {
        while self.cursor + 1 < self.keys.len() && self.keys[self.cursor + 1].0 <= sample {
            self.cursor += 1
        }
        let Some(&(start, a)) = self.keys.get(self.cursor) else {
            return CLEAR;
        };
        match self.keys.get(self.cursor + 1) {
            Some(&(end, b)) if sample > start => {
                let t = (sample - start) as f32 / (end - start) as f32;
                std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
            }
            _ => a,
        }
    }
    /// Aim every control at the listener and source `frames` samples after
    /// `sample`. The first call places the voice without a ramp.
    pub fn retarget(&mut self, head: &Head, at: Vec3, velocity: Vec3, sample: u64, frames: u32) {
        let scene = self.scene.clone();
        let s = &scene.spatial;
        let frames = if self.fresh { 0 } else { frames };
        let due = sample + u64::from(frames);
        let offset = at - head.eye;
        let d = offset.length();
        let dir = if d > 1e-4 { offset / d } else { head.forward };

        // Probe keys, declared zone walls and the source's own sensitivity.
        let mut o = self.keyed(due);
        let (wall, corner) = scene.walls(at, head.eye);
        o[0] *= wall;
        o[1] = air::series(o[1], corner);
        let k = self.source.occlusion;
        for i in [0, 2] {
            o[i] = 1. - k * (1. - o[i]);
            o[i + 1] += (OPEN - o[i + 1]) * (1. - k);
        }
        let diff_target = self.keyed_diff(due);
        if self.fresh {
            self.heard = o;
            self.heard_diff = diff_target;
        } else {
            // Glide toward a new measurement so an edge never switches.
            let elapsed = due.saturating_sub(self.time) as f32;
            let k = 1. - Vec2::splat(-elapsed / (s.occlusion.smooth_ms * 48.).max(1.)).exp().x;
            for i in 0..4 {
                self.heard[i] += (o[i] - self.heard[i]) * k
            }
            self.heard_diff = match (self.heard_diff, diff_target) {
                (Some(cur), Some(next)) => Some(cur.lerp(next, k)),
                (Some(cur), None) => {
                    let g = cur.gain * (1. - k);
                    (g > 1e-4).then_some(DiffractionPath { gain: g, ..cur })
                }
                (None, Some(next)) => Some(DiffractionPath {
                    gain: next.gain * k,
                    ..next
                }),
                (None, None) => None,
            };
        }
        self.time = due;
        let o = self.heard;

        let level = self.source.distance.gain(d, self.source.range);
        let panning = self.source.panning;
        let hz = air::series(air::cutoff(d, self.source.air), o[1]);
        self.direct.aim(scene.aim(panning, head, dir, level * o[0], hz), frames);

        // The same source again, bent through the openings toward it — or
        // diffracted around a blocking collider's silhouette edge when no
        // portal connects source and listener. Takes over as direct sight closes.
        let mut routed = 0.;
        let bent_aim = match scene.route(at, head.eye) {
            Some(route) if o[0] < 1. => {
                let near = route.point - head.eye;
                let dir = near.try_normalize().unwrap_or(head.forward);
                routed = self.source.distance.gain(route.length, self.source.range)
                    * route.gain
                    * o[2]
                    * (1. - o[0]);
                let hz = air::series(air::series(air::cutoff(route.length, self.source.air), route.hz), o[3]);
                Some(scene.aim(panning, head, dir, routed, hz))
            }
            _ => match self.heard_diff {
                Some(diff) if o[0] < 1. && diff.gain > 1e-4 => {
                    let near = Vec3::from(diff.edge) - head.eye;
                    let dir = near.try_normalize().unwrap_or(head.forward);
                    routed = self.source.distance.gain(diff.length, self.source.range)
                        * diff.gain
                        * (1. - o[0]);
                    let hz = air::series(air::cutoff(diff.length, self.source.air), diff.lowpass);
                    Some(scene.aim(panning, head, dir, routed, hz))
                }
                _ => None,
            },
        };
        match bent_aim {
            Some(aim) => match &mut self.bent {
                Some(path) => path.aim(aim, frames),
                None => {
                    let mut path = Path::new(aim.muted());
                    path.aim(aim, frames);
                    self.bent = Some(Box::new(path))
                }
            },
            None => {
                if let Some(path) = &mut self.bent {
                    path.aim(path.target().muted(), frames)
                }
            }
        }

        let ratio = doppler::ratio(s.speed_of_sound, self.source.doppler, -dir, velocity, head.velocity, self.bounds);
        self.rate.aim(ratio, frames);
        if !self.sends.is_empty() {
            let (mut weights, _) = zone::zone_sends(&scene.zones, at.into());
            scene.places.add(&scene.zones, at, &mut weights);
            for (z, ramp) in self.sends.iter_mut().enumerate() {
                ramp.aim(weights[z] * self.source.reverb, frames);
            }
        }
        self.left = frames;

        let p = &mut self.placed;
        if self.fresh {
            let (x, y, z) = (dir.dot(head.right), dir.dot(head.up()), dir.dot(head.forward));
            p.azimuth = vec2(z, x).to_angle().to_degrees();
            p.elevation = vec2((x * x + z * z).sqrt(), y).to_angle().to_degrees();
            p.distance = d;
            p.attenuation = level;
            p.rate = [ratio; 2];
        }
        p.transmission = p.transmission.min(o[0]);
        p.routed = p.routed.max(routed);
        p.rate = [p.rate[0].min(ratio), p.rate[1].max(ratio)];
        self.fresh = false;
    }
    /// Greatest amplitudes of a source of amplitude `level` until the next `retarget`.
    pub fn loudness(&self, level: f32) -> Loudness {
        let ears = if self.source.panning == Panning::Binaural { EARS } else { FOLD };
        let paths = self.direct.loudest() + self.bent.as_ref().map_or(0., |p| p.loudest());
        let sends = self.sends.iter().map(|r| r.now.max(r.to)).sum::<f32>();
        Loudness { heard: level * ears * paths, sent: level * dsp::WET * sends }
    }
    /// The playback-rate ratio `n` samples from now.
    pub fn rate_ahead(&self, n: u32) -> f32 {
        self.rate.ahead(n, self.left)
    }
    /// Feed the rooms with the sample `n` from now, without the paths to the ears.
    pub fn feed(&self, x: Vec2, bus: Bus, rooms: Option<&mut Rooms>, n: u32) {
        let Some(rooms) = rooms else { return };
        let mono = (x.x + x.y) * 0.5;
        for (z, ramp) in self.sends.iter().enumerate() {
            let send = ramp.ahead(n, self.left);
            if send > 0. {
                rooms.feed(z, bus, mono * send)
            }
        }
    }
    /// `n` samples pass that nobody renders.
    pub fn pass(&mut self, n: u32) {
        for ramp in self.sends.iter_mut().chain([&mut self.rate]) {
            ramp.now = ramp.ahead(n, self.left)
        }
        self.left = self.left.saturating_sub(n);
        self.direct.pass(n);
        if let Some(path) = &mut self.bent {
            path.pass(n)
        }
    }
    /// Fill the filters after a rest with the samples before this one.
    pub fn warm(&mut self, past: &[Vec2]) {
        let (panning, shadow) = (self.source.panning, &self.scene.shadow);
        self.direct.warm(past, panning, shadow);
        if let Some(path) = &mut self.bent {
            path.warm(past, panning, shadow)
        }
    }
    /// Let the paths to the ears begin in silence, until the ramps of the last `retarget` end.
    pub fn fade_in(&mut self) {
        self.direct.fade_in();
        if let Some(path) = &mut self.bent {
            path.fade_in()
        }
    }
    pub fn frame(&mut self, x: Vec2, bus: Bus, rooms: Option<&mut Rooms>) -> Vec2 {
        let (panning, shadow) = (self.source.panning, &self.scene.shadow);
        let mut out = self.direct.frame(x, panning, shadow);
        if let Some(path) = &mut self.bent {
            out += path.frame(x, panning, shadow)
        }
        if let Some(rooms) = rooms {
            let mono = (x.x + x.y) * 0.5;
            for (z, ramp) in self.sends.iter().enumerate() {
                if ramp.now > 0. {
                    rooms.feed(z, bus, mono * ramp.now);
                }
            }
        }
        if self.left > 0 {
            self.left -= 1;
            if self.left == 0 {
                self.rate.now = self.rate.to;
                for ramp in &mut self.sends {
                    ramp.now = ramp.to;
                }
            } else {
                self.rate.now += self.rate.step;
                for ramp in &mut self.sends {
                    ramp.now += ramp.step;
                }
            }
        }
        out
    }
}
