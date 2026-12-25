//! Obstruction measured against the physics world, the way NPC hearing tests
//! a line to its listener. The mixer has no world access. A host that owns a
//! tick's committed poses runs this probe and hands the result to the mix as
//! plain rows, so the samples stay a function of the request alone.
use super::*;
use crate::{
    Landform, Physics, Terrain,
    physics::{GROUND_ID, PhysicsQuery, QueryFilter, QueryIndex},
};
use std::sync::Arc;

fn muffled() -> f32 {
    900.
}
fn open() -> f32 {
    OPEN
}

/// How much of a sound one obstacle lets through, and the corner of the
/// low-pass it leaves behind.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Material {
    pub transmission: f32,
    #[serde(default = "muffled")]
    pub lowpass: f32,
}
impl Material {
    fn valid(&self) -> bool {
        (0.0..=1.).contains(&self.transmission) && (20.0..=OPEN).contains(&self.lowpass)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LayerMaterial {
    pub mask: u32,
    pub material: String,
}

/// `graphMix.spatial.occlusion`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Occlusion {
    pub enabled: bool,
    /// Named acoustic materials.
    pub materials: BTreeMap<String, Material>,
    /// Body ID to material name.
    pub surfaces: BTreeMap<String, String>,
    /// The first rule whose mask shares a bit with a body's layer applies.
    pub layers: Vec<LayerMaterial>,
    /// Any other body, and the ground.
    pub default: Material,
    pub terrain: Material,
    /// Bodies that never block, such as the player's own capsule.
    pub ignore: Vec<String>,
    /// Rays per voice, 1–64. The extra rays fan out around the source so an
    /// edge closes gradually.
    pub rays: u32,
    pub radius: f32,
    /// Hits this close to either end belong to the source or the listener.
    pub clearance: f32,
    /// Rays per tick shared by every voice.
    pub budget: u32,
    pub smooth_ms: f32,
    pub layer: u32,
    pub mask: u32,
    /// Optional obstacle-edge diffraction probing around blocking colliders.
    #[serde(default)]
    pub diffraction: Diffraction,
}
impl Default for Occlusion {
    fn default() -> Self {
        Self {
            enabled: true,
            materials: BTreeMap::new(),
            surfaces: BTreeMap::new(),
            layers: vec![],
            default: Material { transmission: 0.12, lowpass: 900. },
            terrain: Material { transmission: 0.03, lowpass: 500. },
            ignore: vec![],
            rays: 5,
            radius: 0.35,
            clearance: 0.5,
            budget: 96,
            smooth_ms: 90.,
            layer: u32::MAX,
            mask: u32::MAX,
            diffraction: Diffraction::default(),
        }
    }
}
impl Occlusion {
    pub(super) fn validate(&self) -> Result<()> {
        let named = |name: &String| self.materials.contains_key(name);
        if self.materials.len() > 1024
            || self.surfaces.len() > 65_536
            || self.layers.len() > 32
            || self.ignore.len() > 1024
            || !self.materials.iter().all(|(k, m)| valid_id(k) && m.valid())
            || !self.surfaces.values().all(named)
            || !self.layers.iter().all(|l| named(&l.material))
            || !self.default.valid()
            || !self.terrain.valid()
            || !(1..=64).contains(&self.rays)
            || !(0.0..=10.).contains(&self.radius)
            || !(0.0..=10.).contains(&self.clearance)
            || !(1..=65_536).contains(&self.budget)
            || !(0.0..=2000.).contains(&self.smooth_ms)
        {
            return Err("graphMix.spatial.occlusion accepts up to 1024 materials {transmission 0–1, lowpass 20–20000 Hz}, up to 65536 surfaces and layers naming them, up to 1024 ignored bodies, rays 1–64, radius and clearance 0–10 m, budget 1–65536 rays per tick and smoothMs 0–2000".into());
        }
        self.diffraction.validate()
    }
    fn material(&self, id: &str, physics: &Physics) -> Material {
        if id == GROUND_ID {
            return self.terrain;
        }
        let name = self.surfaces.get(id).or_else(|| {
            let layer = physics.body(id)?.layer;
            self.layers.iter().find(|l| l.mask & layer != 0).map(|l| &l.material)
        });
        name.and_then(|n| self.materials.get(n)).copied().unwrap_or(self.default)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Obstruction {
    pub transmission: f32,
    pub lowpass: f32,
}
impl Obstruction {
    pub const CLEAR: Self = Self { transmission: 1., lowpass: OPEN };
}

/// One measurement for one voice, as carried by `mix.acoustics`. A voice is
/// a trigger ID or a continuous instance. `start` picks one start of an
/// instance that starts more than once, counted from 0 in time order, so the
/// release of an earlier start keeps its own rows. Without it a row belongs
/// to the latest start at that sample. Values hold before the first row and
/// after the last, and interpolate in between.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Acoustic {
    pub voice: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick: Option<u32>,
    #[serde(default = "one")]
    pub transmission: f32,
    #[serde(default = "open")]
    pub lowpass: f32,
    #[serde(default = "one")]
    pub portal_transmission: f32,
    #[serde(default = "open")]
    pub portal_lowpass: f32,
    /// Optional diffracted path around an obstacle edge when direct sight is
    /// blocked without a portal route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diffraction: Option<DiffractionPath>,
}
impl Acoustic {
    pub(in crate::audio) fn row(&self) -> Result<[f32; 4]> {
        let row = [self.transmission, self.lowpass, self.portal_transmission, self.portal_lowpass];
        if !(0.0..=1.).contains(&row[0])
            || !(0.0..=1.).contains(&row[2])
            || !(20.0..=OPEN).contains(&row[1])
            || !(20.0..=OPEN).contains(&row[3])
        {
            return Err(format!(
                "acoustics for {}: transmission 0–1 and lowpass 20–20000 Hz",
                self.voice
            ));
        }
        if let Some(diff) = &self.diffraction {
            diff.validate()?;
        }
        Ok(row)
    }
}

const DISC: [[f32; 2]; 8] = [
    [1., 0.],
    [-1., 0.],
    [0., 1.],
    [0., -1.],
    [0.70710677, 0.70710677],
    [-0.70710677, -0.70710677],
    [0.70710677, -0.70710677],
    [-0.70710677, 0.70710677],
];

fn disc_offset(j: usize, extra_total: usize) -> [f32; 2] {
    if let Some(&p) = DISC.get(j) {
        return p;
    }
    let idx = (j - DISC.len()) as f32 + 0.5;
    let count = extra_total.saturating_sub(DISC.len()).max(1) as f32;
    let r = (idx / count).sqrt().min(1.0);
    let dir = glam::Vec2::from_angle(idx * 2.3999632);
    [dir.x * r, dir.y * r]
}

/// Rays against one immutable frame. The collider tree is built on first use.
pub struct Tracer<'a> {
    physics: &'a Physics,
    terrain: &'a Terrain,
    config: &'a Occlusion,
    index: Option<Arc<QueryIndex<'a>>>,
    /// How far the frame of the colliders lies from the one of the places given here.
    shift: Vec3,
    pub rays: u32,
}
impl<'a> Tracer<'a> {
    pub fn new(physics: &'a Physics, terrain: &'a Terrain, config: &'a Occlusion) -> Self {
        Self { physics, terrain, config, index: None, shift: Vec3::ZERO, rays: 0 }
    }
    /// For places that count from where a streamed level opened.
    pub fn shifted(self, shift: [f32; 3]) -> Self {
        Self { shift: shift.into(), ..self }
    }
    /// One that counts its own rays, for another thread.
    fn beside(&self) -> Self {
        Self { index: self.index.clone(), rays: 0, ..*self }
    }
    fn index(&mut self) -> &QueryIndex<'a> {
        self.index.get_or_insert_with(|| Arc::new(self.physics.query_index()))
    }
    /// Fold every new collider between two points into `out`. Hits within
    /// `near` of the start or `far` of the end are not obstacles.
    fn cast(
        &mut self,
        from: Vec3,
        to: Vec3,
        [near, far]: [f32; 2],
        seen: &mut Vec<String>,
        out: &mut Obstruction,
    ) -> Result<()> {
        let (from, to) = (from + self.shift, to + self.shift);
        let (mut a, mut b) = (from.as_dvec3(), to.as_dvec3());
        if let Some(plane) = self.physics.config().plane {
            a = plane.project(a);
            b = plane.project(b);
        } else if self.terrain.form != Landform::Void {
            // A source resting on the ground is not under it, unless it hangs
            // below the ceiling of a room there.
            for (p, own, other) in [(&mut a, from, to), (&mut b, to, from)] {
                let Some(h) = self.terrain.ground(own.x, own.z).map(f64::from) else {
                    continue;
                };
                if p.y - h < 0.05 && p.y - h > -0.5 && !self.terrain.under_facing(own, other) {
                    p.y = h + 0.05
                }
            }
        }
        let delta = b - a;
        let distance = delta.length();
        self.rays += 1;
        if distance < 0.002 {
            return Ok(());
        }
        let query = PhysicsQuery::Ray {
            origin: a.as_vec3().into(),
            direction: (delta / distance).as_vec3().into(),
            distance: (distance - 0.001) as f32,
            filter: QueryFilter {
                limit: 8,
                ignore: None,
                sensors: false,
                terrain: true,
                layer: self.config.layer,
                mask: self.config.mask,
                hit_regions: false,
                subtick: None,
            },
        };
        let terrain = self.terrain;
        for hit in self.index().query(terrain, &query)? {
            if hit.distance < near
                || hit.distance > distance as f32 - far
                || self.config.ignore.contains(&hit.id)
                || seen.contains(&hit.id)
            {
                continue;
            }
            let m = self.config.material(&hit.id, self.physics);
            out.transmission *= m.transmission;
            out.lowpass = out.lowpass.min(m.lowpass);
            seen.push(hit.id);
        }
        Ok(())
    }
    /// Mean obstruction of `rays` lines from the listener to the source and
    /// to points on a disc around it that faces the listener.
    pub fn path(&mut self, listener: Vec3, source: Vec3, rays: u32) -> Result<Obstruction> {
        Ok(self.path_with_blocker(listener, source, rays)?.0)
    }
    /// Same as `path`, also returning the first non-terrain blocking collider
    /// hit by the centre ray so edge diffraction can inspect it without extra rays.
    fn path_with_blocker(
        &mut self,
        listener: Vec3,
        source: Vec3,
        rays: u32,
    ) -> Result<(Obstruction, Option<String>)> {
        let line = source - listener;
        let Some(dir) = line.try_normalize() else {
            return Ok((Obstruction::CLEAR, None));
        };
        let pole = if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
        let u = dir.cross(pole).normalize();
        let v = dir.cross(u);
        let c = self.config;
        let ends = [c.clearance.min(0.5 * line.length()), c.clearance];
        let (mut pass, mut hz) = (0., 0.);
        let mut blocker = None;
        let extra = (rays as usize).saturating_sub(1);
        for i in 0..rays as usize {
            let to = match i.checked_sub(1) {
                Some(j) => {
                    let [dx, dy] = disc_offset(j, extra);
                    source + (u * dx + v * dy) * c.radius
                }
                None => source,
            };
            let mut one = Obstruction::CLEAR;
            let mut seen = vec![];
            self.cast(listener, to, ends, &mut seen, &mut one)?;
            if i == 0 {
                blocker = seen.into_iter().find(|id| id != GROUND_ID);
            }
            pass += one.transmission;
            hz += one.lowpass;
        }
        Ok((
            Obstruction {
                transmission: pass / rays as f32,
                lowpass: hz / rays as f32,
            },
            blocker,
        ))
    }
    /// Obstruction of a bent path through every leg of a portal chain:
    /// source to first opening, every intermediate leg between openings, and
    /// last opening to listener. A door standing in an opening counts once.
    pub fn bent(&mut self, listener: Vec3, source: Vec3, route: &Route) -> Result<Obstruction> {
        let c = self.config.clearance;
        let (mut seen, mut out) = (vec![], Obstruction::CLEAR);
        let hops = route.hops.max(1).min(MAX_HOPS);
        let first = if route.hops > 0 { route.legs[0] } else { route.probe[0] };
        let last = if route.hops > 0 {
            route.legs[hops - 1]
        } else {
            route.probe[1]
        };
        let through = (first - source).try_normalize().unwrap_or(Vec3::ZERO) * 0.25;
        self.cast(
            source,
            first + through,
            [c.min(0.5 * (first - source).length()), 0.],
            &mut seen,
            &mut out,
        )?;
        if route.hops > 1 {
            for m in 0..hops - 1 {
                self.cast(route.legs[m], route.legs[m + 1], [0., 0.], &mut seen, &mut out)?;
            }
        }
        self.cast(
            last,
            listener,
            [0., c.min(0.5 * (listener - last).length())],
            &mut seen,
            &mut out,
        )?;
        Ok(out)
    }
    /// Estimate the strongest bounded edge-diffraction path around `blocker`
    /// using at most `max_rays` verification rays (2 rays per candidate edge).
    pub fn diffract(
        &mut self,
        listener: Vec3,
        source: Vec3,
        blocker: &str,
        max_rays: u32,
    ) -> Result<Option<DiffractionPath>> {
        let max_edges = (max_rays / 2) as usize;
        if max_edges == 0 {
            return Ok(None);
        }
        let direct = (source - listener).length();
        let edges = diffraction::candidates(
            listener + self.shift,
            source + self.shift,
            blocker,
            self.physics,
            &self.config.diffraction,
        );
        let c = self.config.clearance;
        let mut best: Option<(f32, DiffractionPath)> = None;
        for (edge, length) in edges.into_iter().take(max_edges) {
            let edge = edge - self.shift;
            let mut seen = vec![];
            let mut leg = Obstruction::CLEAR;
            let d_se = (edge - source).length();
            let d_el = (listener - edge).length();
            self.cast(source, edge, [c.min(0.5 * d_se), 0.], &mut seen, &mut leg)?;
            self.cast(edge, listener, [0., c.min(0.5 * d_el)], &mut seen, &mut leg)?;
            if leg.transmission <= 0.01 {
                continue;
            }
            let (Some(dir_in), Some(dir_out)) =
                ((edge - source).try_normalize(), (listener - edge).try_normalize())
            else {
                continue;
            };
            let (gain, lowpass) = diffraction::evaluate(length - direct, dir_in, dir_out, leg);
            if gain <= 0.005 {
                continue;
            }
            let score = gain / length.max(1.0);
            if best.is_none_or(|(prev, _)| score > prev) {
                best = Some((
                    score,
                    DiffractionPath {
                        edge: edge.into(),
                        length,
                        gain,
                        lowpass,
                    },
                ));
            }
        }
        Ok(best.map(|(_, path)| path))
    }
}

struct Tracked {
    /// The name moves and stops use. Several starts can share it.
    name: String,
    /// What this one start's rows are called.
    voice: String,
    number: Option<u32>,
    /// A later start has taken the name, so moves and stops pass this one by.
    replaced: bool,
    stopped: bool,
    start: u64,
    end: u64,
    at: Vec3,
    velocity: Vec3,
    /// When the source was at `at`: its start, or its latest move.
    epoch: u64,
    source: Source,
    last: Option<u64>,
}
/// A voice whose turn it is.
struct Due {
    source: usize,
    sample: u64,
    at: Vec3,
    route: Option<Route>,
    /// Its rays, and how many more it may take to look around a corner.
    cost: u32,
    corners: u32,
}
impl Due {
    fn measure(&self, tracer: &mut Tracer, eye: Vec3) -> Result<(Obstruction, Obstruction, Option<DiffractionPath>)> {
        let config = tracer.config;
        let (direct, blocker) = tracer.path_with_blocker(eye, self.at, config.rays)?;
        let bent = match &self.route {
            Some(route) => tracer.bent(eye, self.at, route)?,
            None => Obstruction::CLEAR,
        };
        let diffraction = if config.diffraction.enabled
            && self.route.is_none()
            && direct.transmission < 0.999
            && let Some(hit_id) = blocker
        {
            let max_rays = config.budget.saturating_sub(tracer.rays).min(config.diffraction.max_edges * 2);
            let budget_rays = if max_rays < 2 && tracer.rays == config.rays { 2 } else { max_rays };
            tracer.diffract(eye, self.at, &hit_id, budget_rays)?
        } else {
            None
        };
        Ok((direct, bent, diffraction))
    }
}
struct Moved {
    sample: u64,
    source: usize,
    at: Option<Vec3>,
    velocity: Vec3,
}
impl Tracked {
    fn shift(&mut self, at: Option<Vec3>, velocity: Vec3, sample: u64) {
        self.at = at.unwrap_or(self.at + self.velocity * (sample.saturating_sub(self.epoch) as f32 / HZ));
        self.velocity = velocity;
        self.epoch = sample;
    }
    /// Its release, up to a second long, is still heard.
    fn halt(&mut self, sample: u64) {
        self.stopped = true;
        self.end = self.end.min(sample.saturating_add(u64::from(RATE)))
    }
    /// A start under the same name takes over. A sound that was never stopped
    /// ends there. One that was keeps its release, where it is.
    fn replace(&mut self, sample: u64) {
        self.replaced = true;
        if !self.stopped {
            self.end = self.end.min(sample)
        }
    }
}

/// Follows the positional voices of one request through its ticks and
/// collects their measurements under the per-tick ray budget.
pub struct Probe {
    scene: Arc<Scene>,
    sources: Vec<Tracked>,
    /// Moves of continuous instances still ahead, in time order.
    moves: Vec<Moved>,
    rows: Vec<Acoustic>,
    rays: u32,
    probes: u32,
    deferred: u32,
    peak: u32,
    shift: [f32; 3],
}
impl Probe {
    /// `None` when the bank has no spatial block, occlusion is disabled or no
    /// scheduled voice has a position.
    pub fn new(bank: &Bank, request: &Request) -> Result<Option<Self>> {
        let Some(scene) = Scene::new(&bank.routing) else {
            return Ok(None);
        };
        if !scene.spatial.occlusion.enabled {
            return Ok(None);
        }
        let mut finite = 0;
        let mut events = vec![];
        for (i, e) in request.events.iter().enumerate() {
            let stream = e.stream_event(bank)?.is_some();
            let index = finite;
            finite += usize::from(!stream);
            let sample = mix::when(e.sample, e.tick)?.saturating_add(u64::from(e.offset_samples));
            events.push((sample, i, e, (!stream).then_some(index)));
        }
        // Moves and stops reach the start that holds the name by then, in the
        // order the stream takes them.
        events.sort_by_key(|e| e.0);
        let starts = mix::Starts::new(bank, request)?;
        let mut sources = Vec::<(usize, Tracked)>::new();
        let mut moves = vec![];
        for (sample, i, e, finite) in events {
            if let Some(name) = &e.moved {
                if let Some(source) = sources.iter().rposition(|(_, s)| s.number.is_some() && s.name == *name && !s.replaced) {
                    moves.push(Moved { sample, source, at: e.at.map(Vec3::from), velocity: e.velocity.unwrap_or_default().into() })
                }
                continue;
            }
            if let Some(name) = &e.stop {
                if let Some((_, s)) = sources.iter_mut().rfind(|(_, s)| s.number.is_some() && s.name == *name && !s.replaced) {
                    s.halt(sample)
                }
                continue;
            }
            let Some(binding) = bank.bindings.get(&e.cue) else {
                continue;
            };
            let name = match finite {
                Some(index) => e.id.clone().unwrap_or_else(|| format!("voice-{index}")),
                None => e.instance.clone().unwrap_or_else(|| e.cue.clone()),
            };
            let number = starts.number(i);
            if number.is_some() {
                for (_, s) in sources.iter_mut().filter(|(_, s)| s.number.is_some() && s.name == name) {
                    s.replace(sample)
                }
            }
            let Some(at) = e.at else {
                continue;
            };
            let emitter = e.spatial.clone().unwrap_or_default().over(&binding.spatial);
            let source = scene.spatial.source(&emitter, e.range.unwrap_or(binding.range));
            if source.occlusion == 0. {
                continue;
            }
            let end = if number.is_some() {
                u64::MAX
            } else {
                let pitch = (e.pitch.unwrap_or(1.) * binding.pitch).clamp(0.22, 4.);
                let frames = bank.plans[&binding.graph].samples as f64 / f64::from(pitch) * 1.25;
                e.window.map_or(sample.saturating_add(frames as u64 + u64::from(TICK)), |w| w.until_sample)
            };
            sources.push((i, Tracked {
                voice: name.clone(),
                name,
                number,
                replaced: false,
                stopped: false,
                start: sample,
                end,
                at: at.into(),
                velocity: e.velocity.unwrap_or_default().into(),
                epoch: sample,
                source,
                last: None,
            }))
        }
        // Voices of equal age share the ray budget in the order they were given.
        let mut order = (0..sources.len()).collect::<Vec<_>>();
        order.sort_by_key(|&k| sources[k].0);
        for m in &mut moves {
            m.source = order.iter().position(|&k| k == m.source).unwrap_or_default()
        }
        sources.sort_by_key(|s| s.0);
        let sources = sources.into_iter().map(|(_, mut s)| {
            s.number = s.number.filter(|_| starts.repeats(&s.name));
            s
        }).collect::<Vec<_>>();
        Ok((!sources.is_empty()).then_some(Self {
            scene,
            sources,
            moves,
            rows: vec![],
            rays: 0,
            probes: 0,
            deferred: 0,
            peak: 0, shift: [0.; 3],
        }))
    }
    /// Where the zones tied to an entity stand from the next `tick` on.
    /// How far the frame of the colliders has moved since the level opened, where
    /// the places of sounds, rooms and the listener count from. See `Run::frame_shift`.
    pub fn frame(&mut self, shift: [f32; 3]) {
        self.shift = shift
    }
    pub fn rooms(&mut self, rooms: &[RoomPose]) {
        let mut places = self.scene.places.clone();
        places.set(&self.scene.zones, rooms, 0);
        self.scene = self.scene.with(&places)
    }
    /// Measure the voices sounding during the tick that starts at `sample`.
    /// New voices go first, then the ones measured longest ago.
    pub fn tick(&mut self, sample: u64, eye: [f32; 3], physics: &Physics, terrain: &Terrain) -> Result<()> {
        let scene = self.scene.clone();
        let config = &scene.spatial.occlusion;
        let eye = Vec3::from(eye);
        let next_tick = sample.saturating_add(u64::from(TICK));
        let ahead = self.moves.partition_point(|m| m.sample < next_tick);
        for m in self.moves.drain(..ahead).collect::<Vec<_>>() {
            self.sources[m.source].shift(m.at, m.velocity, m.sample)
        }
        let place = |s: &Tracked| {
            let t = sample.max(s.start);
            (t, s.at + s.velocity * (t.saturating_sub(s.epoch) as f32 / HZ))
        };
        let mut due = (0..self.sources.len())
            .filter(|&i| {
                let s = &self.sources[i];
                s.start < next_tick
                    && s.end > sample.max(s.start)
                    && s.source.distance.gain((place(s).1 - eye).length(), s.source.range) >= 0.001
            })
            .collect::<Vec<_>>();
        due.sort_by_key(|&i| (self.sources[i].last.map_or(0, |t| t.saturating_add(1)), i));
        let mut tracer = Tracer::new(physics, terrain, config).shifted(self.shift);
        let due = due.into_iter().map(|i| {
            let (t, at) = place(&self.sources[i]);
            let route = scene.route(at, eye);
            let cost = config.rays + route.as_ref().map_or(0, |r| r.hops.max(1) as u32 + 1);
            // How many rays its corners may need on top.
            let corners = if config.diffraction.enabled && route.is_none() { config.diffraction.max_edges * 2 } else { 0 };
            Due { source: i, sample: t, at, route, cost, corners }
        });
        let due = due.collect::<Vec<_>>();
        let mut rest = &due[..];
        while let Some(first) = rest.first() {
            // Those that have room even if each needs as many rays as it may don't wait for each other.
            let mut most = tracer.rays;
            let fit = rest.iter().take_while(|d| {
                most = most.saturating_add(d.cost + d.corners);
                most <= config.budget
            });
            #[cfg(test)]
            let fit = fit.take(if ALONE.get() { 1 } else { usize::MAX });
            let (now, later) = rest.split_at(fit.count().max(1));
            rest = later;
            let measured = if now.len() > 1 {
                tracer.index();
                let all = crate::parallel::par_map_indexed(now, 2, |_, d| {
                    let mut tracer = tracer.beside();
                    d.measure(&mut tracer, eye).map(|m| (m, tracer.rays))
                });
                let all = all.into_iter().map(|m| m.map(|(m, rays)| {
                    tracer.rays += rays;
                    m
                }));
                all.collect::<Result<Vec<_>>>()?
            } else if tracer.rays > 0 && tracer.rays + first.cost > config.budget {
                self.deferred += 1;
                continue;
            } else {
                vec![first.measure(&mut tracer, eye)?]
            };
            for (d, (direct, bent, diffraction)) in now.iter().zip(measured) {
                let s = &mut self.sources[d.source];
                s.last = Some(sample);
                self.probes += 1;
                self.rows.push(Acoustic {
                    voice: s.voice.clone(),
                    start: s.number,
                    sample: Some(d.sample),
                    tick: None,
                    transmission: direct.transmission,
                    lowpass: direct.lowpass,
                    portal_transmission: bent.transmission,
                    portal_lowpass: bent.lowpass,
                    diffraction,
                })
            }
        }
        self.rays += tracer.rays;
        self.peak = self.peak.max(tracer.rays);
        Ok(())
    }
    /// A probe for a host that learns of each voice as it starts. Follow
    /// voices with `track`, measure with `tick` and collect with `drain`.
    pub fn live(bank: &Bank) -> Option<Self> {
        let scene = Scene::new(&bank.routing).filter(|s| s.spatial.occlusion.enabled)?;
        Some(Self { scene, sources: vec![], moves: vec![], rows: vec![], rays: 0, probes: 0, deferred: 0, peak: 0, shift: [0.; 3] })
    }
    /// Follow a trigger that starts at `start` on the mix clock under the
    /// name the host gives its voice. False when the voice needs no rays:
    /// it has no position or its occlusion is zero.
    pub fn track(&mut self, bank: &Bank, voice: &str, e: &Trigger, start: u64) -> bool {
        self.follow(bank, voice, voice, e, start)
    }
    /// `track` for a start whose rows go by `voice` while moves and stops use
    /// `name`. A stopped start of that name is followed through its release.
    fn follow(&mut self, bank: &Bank, name: &str, voice: &str, e: &Trigger, start: u64) -> bool {
        self.sources.retain(|s| s.voice != voice);
        for s in self.sources.iter_mut().filter(|s| s.name == name) {
            s.replace(start)
        }
        let (Some(at), Some(binding)) = (e.at, bank.bindings.get(&e.cue)) else {
            return false;
        };
        let emitter = e.spatial.clone().unwrap_or_default().over(&binding.spatial);
        let source = self.scene.spatial.source(&emitter, e.range.unwrap_or(binding.range));
        if source.occlusion == 0. {
            return false;
        }
        if self.sources.len() >= 256 {
            // A release that lost its name keeps the last row it was given.
            let Some(i) = self.sources.iter().position(|s| s.replaced) else {
                return false;
            };
            self.sources.remove(i);
        }
        let plan = &bank.plans[&binding.graph];
        let end = if plan.spec.continuous {
            u64::MAX
        } else {
            // Long enough for the slowest Doppler rate a live one-shot allows.
            let pitch = (e.pitch.unwrap_or(1.) * binding.pitch).clamp(0.22, 4.);
            start.saturating_add((plan.samples as f64 / f64::from(pitch) * 2.) as u64 + u64::from(TICK))
        };
        self.sources.push(Tracked {
            name: name.into(),
            voice: voice.into(),
            number: None,
            replaced: false,
            stopped: false,
            start,
            end,
            at: at.into(),
            velocity: e.velocity.unwrap_or_default().into(),
            epoch: start,
            source,
            last: None,
        });
        true
    }
    /// Apply one sound packet of a running game: a start, a move or a stop.
    /// `voice` is the name the host gave this start, and its rows carry it. A
    /// continuous sound without one goes by its instance. True when the packet
    /// started a voice that is measured.
    pub fn observe(&mut self, bank: &Bank, voice: Option<&str>, e: &Trigger, sample: u64) -> bool {
        if let Some(id) = &e.moved {
            self.moved(id, e.at, e.velocity.unwrap_or_default(), sample);
            return false;
        }
        if let Some(id) = &e.stop {
            self.halt(id, sample);
            return false;
        }
        let Some(binding) = bank.bindings.get(&e.cue) else {
            return false;
        };
        let name = match (bank.plans[&binding.graph].spec.continuous, voice) {
            (true, _) => e.instance.as_deref().unwrap_or(&e.cue),
            (false, Some(voice)) => voice,
            (false, None) => return false,
        };
        if self.sources.len() >= 256 {
            // After a load, a whole run's sounds come before the next `drain`.
            self.sources.retain(|s| s.end > sample)
        }
        self.follow(bank, name, voice.unwrap_or(name), e, sample)
    }
    /// A followed voice is at `at`, or where it had got to, from `sample` on.
    pub fn moved(&mut self, voice: &str, at: Option<[f32; 3]>, velocity: [f32; 3], sample: u64) {
        for s in self.sources.iter_mut().filter(|s| s.name == voice && !s.replaced) {
            s.shift(at.map(Vec3::from), velocity.into(), sample)
        }
    }
    /// A followed voice was stopped at `sample`. Its release is still heard.
    pub fn halt(&mut self, voice: &str, sample: u64) {
        for s in self.sources.iter_mut().filter(|s| s.name == voice && !s.replaced) {
            s.halt(sample)
        }
    }
    /// Take the rows measured since the last call and forget the voices
    /// that ended before `sample`.
    pub fn drain(&mut self, sample: u64) -> Vec<Acoustic> {
        self.sources.retain(|s| s.end > sample);
        std::mem::take(&mut self.rows)
    }
    pub fn following(&self) -> usize {
        self.sources.len()
    }
    /// Move the measurements into the request and report the work done.
    pub fn finish(self, request: &mut Request) -> Value {
        let report = json!({"voices":self.sources.len(),"rows":self.rows.len(),"probes":self.probes,
            "rays":self.rays,"peakRaysPerTick":self.peak,"deferred":self.deferred,
            "budget":self.scene.spatial.occlusion.budget});
        request.acoustics.extend(self.rows);
        report
    }
}

#[cfg(test)]
thread_local! {
    /// Measure one voice after the other.
    static ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Body, BodyKind, Shape};
    use serde_json::json;

    /// Voices measured beside each other get the rows, the turns and the rays they get one by one.
    #[test]
    fn voices_measured_together_hear_what_they_hear_one_by_one() {
        let mut physics = Physics::default();
        for i in 0..24 {
            let at = glam::Vec2::from_angle(i as f32 * 0.7) * (4. + i as f32 * 0.5);
            let body = Body { kind: BodyKind::Static, shape: Shape::Box { half_extents: [1.1, 2., 0.2] }, ..Default::default() };
            physics.insert(&format!("wall{i}"), &body, [at.x, 1., at.y], [0., 0., 0., 1.]).unwrap();
        }
        let terrain = Terrain { form: Landform::Void, ..Default::default() };
        let run = |alone: bool, budget: u32, corners: bool| {
            ALONE.set(alone);
            let bank = Bank::compile(&json!({
                "graphs":{"hum":{"continuous":true,"gain":0.4,"nodes":[{"id":"n","type":"oscillator","hz":500}]}},
                "graphMix":{"spatial":{"occlusion":{"rays":3,"budget":budget,"default":{"transmission":0.25,"lowpass":800},
                    "diffraction":{"enabled":corners,"margin":0.2,"maxDetour":16,"maxEdges":4}}}},
            })).unwrap();
            let mut probe = Probe::live(&bank).unwrap();
            for i in 0..40 {
                let at = glam::Vec2::from_angle(i as f32) * (6. + i as f32 * 0.4);
                let e: Trigger = serde_json::from_value(json!({"cue":"hum","at":[at.x, 1. + (i % 3) as f32, at.y]})).unwrap();
                assert!(probe.track(&bank, &format!("v{i}"), &e, 0));
            }
            for tick in 0..6 {
                probe.tick(tick * u64::from(TICK), [0., 1.5, 0.], &physics, &terrain).unwrap();
            }
            ALONE.set(false);
            (probe.rows.iter().map(|r| serde_json::to_string(r).unwrap()).collect::<Vec<_>>(), probe.rays, probe.peak, probe.deferred, probe.probes)
        };
        for budget in [1, 5, 11, 12, 40, 96, 1000] {
            for corners in [false, true] {
                let (together, one) = (run(false, budget, corners), run(true, budget, corners));
                assert_eq!(together, one, "budget {budget}, corners {corners}");
                assert!(!one.0.is_empty());
            }
        }
    }
}
