//! Breakable models: a finished model that loses the pieces that are hit, falls when nothing
//! carries it any more, and ends as chunks and heaps.
//!
//! `destruction.breakable` cuts the model into pieces ahead of time. Here an entity is whole, and
//! takes neither memory nor time, until something strikes it. What a piece takes comes off the
//! health of the whole. A worn-out piece flies off or crumbles, the loads find new ways to the
//! ground, and what they break or miss comes down as well. Loose pieces are bodies of the game's
//! own physics. They break up where they land, come to rest and then cost nothing again.
mod cache;
mod cuts;
mod fall;
mod fracture;
pub mod hull;
mod live;
mod script;
mod support;
pub(crate) mod table;
#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests;

pub use cache::CacheTrack;
pub use script::{command, methods, query};
use crate::entity_key;
use crate::schema::BreakableComponent;
use glam::{DQuat, DVec3, IVec3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, OnceLock};
use table::Table;
use world::physics::Body;
use world::plugin::TickCtx;
use world::visual::{Form, Pieces, Visual, placement};
use world::{Entity, Lent, Project, Result};

pub(crate) fn random(seed: u32, at: IVec3, lane: u32) -> f32 {
    let mut h = seed ^ lane.wrapping_mul(0x9e37_79b9);
    for v in [at.x, at.y, at.z] {
        h = (h ^ v as u32).wrapping_mul(0x85eb_ca6b);
        h ^= h >> 13;
        h = h.wrapping_mul(0xc2b2_ae35);
        h ^= h >> 16;
    }
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// Events that a script can still ask for.
const LOG: usize = 512;
/// Ticks in which a crumbling piece sinks away under its dust.
const CRUMBLE: u32 = 10;
/// Ticks between two looks at what still carries what, so that a building falls floor by floor.
const PACE: u32 = 2;

/// A turn and a move, in the frame of the entity.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Motion {
    pub t: [f32; 3],
    pub q: [f32; 4],
}
impl Motion {
    pub const STILL: Self = Self { t: [0.; 3], q: [0., 0., 0., 1.] };
    fn new(t: DVec3, q: DQuat) -> Self {
        // Same scalar operations as DQuat::normalize, with the native,
        // correctly rounded square root (f64.sqrt on WebAssembly).
        let q = q * q.length_squared().sqrt().recip();
        Self { t: t.as_vec3().to_array(), q: q.as_quat().to_array() }
    }
    fn move_(&self) -> DVec3 {
        Vec3::from_array(self.t).as_dvec3()
    }
    fn turn(&self) -> DQuat {
        DQuat::from_array(self.q.map(f64::from))
    }
    fn at(&self, p: Vec3) -> Vec3 {
        (self.move_() + self.turn() * p.as_dvec3()).as_vec3()
    }
    fn back(&self, p: Vec3) -> Vec3 {
        (self.turn().conjugate() * (p.as_dvec3() - self.move_())).as_vec3()
    }
    /// This motion after the other one.
    fn after(&self, o: &Self) -> Self {
        Self::new(self.move_() + self.turn() * o.move_(), self.turn() * o.turn())
    }
    fn undo(&self) -> Self {
        let q = self.turn().conjugate();
        Self::new(-(q * self.move_()), q)
    }
    fn mix(&self, o: &Self, a: f32) -> Mat4 {
        let q = Quat::from_array(self.q).slerp(Quat::from_array(o.q), a);
        Mat4::from_rotation_translation(q, Vec3::from_array(self.t).lerp(o.t.into(), a))
    }
}

/// What is known about a breakable entity before anything happens to it.
pub struct Def {
    pub(crate) table: Arc<Table>,
    pub(crate) traits: BreakableComponent,
    /// The body that the scene gave it.
    body: Option<Body>,
    seed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Place {
    Stands,
    /// Moves with one of the groups.
    Loose,
    /// Lies where it came to rest.
    Rests,
    /// Turns into rubble, for so many more ticks.
    Crumbles(u32),
    Gone,
}

/// Pieces that fall as one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Group {
    id: u32,
    // The membership of a flying group only changes when it breaks up.
    parts: Lent<Vec<u32>>,
    /// The middle of its weight while it still stood.
    pivot: [f32; 3],
    /// Where that is now, in the frame of the entity, and where it was a tick ago.
    at: Motion,
    was: Motion,
    /// Where it was when it began to lie still.
    mark: Motion,
    /// In the world, metres and radians per second.
    speed: [f32; 3],
    spin: [f32; 3],
    /// Has a body. One without falls on its own and hits only the ground.
    solid: bool,
    /// Touches the building it came off.
    free: bool,
    /// A blow threw it out of its place.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    thrown: bool,
    /// Currently below the ocean/water surface for one-shot splash emission.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    submerged: bool,
    age: u32,
    quiet: u32,
}
impl Group {
    fn body(&self, entity: &str) -> String {
        let id = format!("{entity}.loose{}", self.id);
        if id.len() <= 96 { id } else { format!("loose{:08x}.{}", entity_key(entity), self.id) }
    }
    /// What moved its pieces from their old places.
    fn motion(&self, at: &Motion) -> Motion {
        at.after(&Motion { t: self.pivot.map(|v| -v), q: Motion::STILL.q })
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Heap {
    /// Shares of the full heap: how much shows, showed a tick ago, and lies there.
    shows: f32,
    showed: f32,
    holds: f32,
    /// Collision only follows the volume held, independent of the growing visual.
    #[serde(skip)]
    solid: OnceLock<Option<Arc<world::physics::Solid>>>,
}

/// An entity that was struck.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Wreck {
    /// Damage that each piece took, as a share of what it holds.
    worn: Lent<Vec<f32>>,
    place: Vec<Place>,
    /// Joins that gave way. The set and the resting poses often stay unchanged
    /// for hundreds of ticks while groups fall. Share them with the previous tick.
    cut: Lent<cuts::Cuts>,
    /// Where the pieces lie that came to rest or crumble.
    lies: Lent<BTreeMap<u32, Motion>>,
    groups: Vec<Group>,
    heaps: Vec<Heap>,
    next: u32,
    /// Counts changes of what shows.
    version: u32,
    /// A piece has left its place, so the pieces show and not the whole.
    broken: bool,
    /// The rest is coming down.
    falling: bool,
    /// The loads or the shape of what stands are out of date.
    unsure: bool,
    reshape: bool,
    /// Middles and reaches of what gave way, until what lay on it has fallen after it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    holes: Lent<Vec<([f32; 3], f32)>>,
    /// Runtime anchor overrides from Anchor Fields (`true` = pinned, `false` = released).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    anchors: BTreeMap<u32, bool>,
    /// Ticks each resting piece has lain still, for optional removal-on-sleep into rubble.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    rest_age: Lent<BTreeMap<u32, u32>>,
    cause: u32,
    /// Whether the pieces or heaps are still changing after the last group landed.
    /// A settled model can stay in the scene for thousands of ticks.
    #[serde(skip)]
    changing: OnceLock<bool>,
    #[serde(skip)]
    still: OnceLock<Arc<[Mat4]>>,
}
impl Wreck {
    fn new(t: &Table) -> Self {
        Self {
            worn: vec![0.; t.parts.len()].into(),
            place: vec![Place::Stands; t.parts.len()],
            heaps: vec![Heap::default(); t.mounds.len()],
            next: 1,
            ..Default::default()
        }
    }
    fn stands(&self, part: usize) -> bool {
        self.place[part] == Place::Stands
    }
    pub(super) fn is_anchored(&self, t: &Table, part: usize) -> bool {
        self.anchors.get(&(part as u32)).copied().unwrap_or(t.parts[part].foot)
    }
    fn moves(&self) -> bool {
        !self.groups.is_empty() || *self.changing.get_or_init(|| {
            self.place.iter().any(|p| matches!(p, Place::Crumbles(_)))
                || self.heaps.iter().any(|h| h.shows != h.holds || h.shows != h.showed)
        })
    }
    /// The share of the health that is left.
    fn left(&self, t: &Table) -> f32 {
        (0..t.parts.len()).filter(|&i| self.stands(i)).map(|i| t.share[i] * (1. - self.worn[i]).max(0.)).sum()
    }
    /// How firm a join is after what its ends took.
    fn firm(&self, t: &Table, join: usize) -> f32 {
        let j = &t.joins[join];
        (1. - 0.5 * self.worn[j.a]) * (1. - 0.5 * self.worn[j.b])
    }
    fn joints(&self, t: &Table, alpha: f32) -> Arc<[Mat4]> {
        // Fill the final shared palette directly, without a second full matrix buffer.
        let mut palette: Arc<[Mat4]> = std::iter::repeat_n(Mat4::IDENTITY, t.parts.len() + t.mounds.len()).collect();
        let own = Arc::get_mut(&mut palette).expect("a new joint palette has one owner");
        for g in &self.groups {
            // Around the pivot, so that a turning piece keeps its size between two ticks.
            let m = g.was.mix(&g.at, alpha) * Mat4::from_translation(-Vec3::from_array(g.pivot));
            g.parts.iter().for_each(|&p| own[p as usize] = m);
        }
        for (&p, m) in self.lies.iter() {
            own[p as usize] = m.mix(m, 0.);
        }
        for (i, place) in self.place.iter().enumerate() {
            match place {
                Place::Gone => own[i] = Mat4::ZERO,
                Place::Crumbles(left) => {
                    let part = &t.parts[i];
                    let size = ((*left as f32 - alpha) / CRUMBLE as f32).clamp(0.02, 1.);
                    let foot = part.center - Vec3::Y * part.half.y;
                    own[i] *= Mat4::from_translation(foot) * Mat4::from_scale(Vec3::new(0.5 + 0.5 * size, size, 0.5 + 0.5 * size)) * Mat4::from_translation(-foot);
                }
                _ => {}
            }
        }
        for (i, (h, m)) in self.heaps.iter().zip(&t.mounds).enumerate() {
            let full = h.showed + (h.shows - h.showed) * alpha;
            own[t.parts.len() + i] = if full <= 0. {
                Mat4::ZERO
            } else {
                let wide = 0.4 + 0.6 * full.sqrt();
                Mat4::from_translation(m.at) * Mat4::from_scale(Vec3::new(wide, full, wide)) * Mat4::from_translation(-m.at)
            };
        }
        if let Some([place, back]) = &t.place {
            own.iter_mut().for_each(|m| *m = if *m == Mat4::ZERO { *m } else { *back * *m * *place });
        }
        palette
    }
}

/// Something that happened to a building, for effects, sounds and what stands near it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// Damage that broke nothing yet.
    Hit,
    /// Pieces came off in one lump.
    Loose,
    /// A piece turned into rubble and dust.
    Crumble,
    /// A lump hit something.
    Land,
    /// The whole began to come down.
    Collapse,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Break {
    pub sequence: u32,
    pub tick: u32,
    pub target: String,
    pub kind: Kind,
    pub point: [f32; 3],
    /// Metres from the middle to the rim.
    pub size: f32,
    /// Cubic metres of solid material.
    pub volume: f32,
    /// Metres per second.
    pub speed: f32,
    pub cause: u32,
    /// Material slot index in the target's table (`0` for single-material models).
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub material: u16,
    /// World Y height of the landing floor below this event for GPU debris bounce.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub floor: f32,
    /// Linear RGB tint for GPU cosmetic shards (`[0,0,0]` falls back to material default).
    #[serde(default, skip_serializing_if = "is_zero_vec3")]
    pub color: [f32; 3],
    /// Outward launch direction hint in world space for GPU cosmetic shards.
    #[serde(default, skip_serializing_if = "is_zero_vec3")]
    pub dir: [f32; 3],
    /// True when a loose lump plunged into water (emits splash droplets on the GPU).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub water: bool,
}
fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}
fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}
fn is_zero_vec3(v: &[f32; 3]) -> bool {
    *v == [0.0; 3]
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Log {
    rows: VecDeque<Break>,
    sequence: u32,
}
impl Log {
    fn add(&mut self, mut row: Break) {
        self.sequence += 1;
        row.sequence = self.sequence;
        if self.rows.len() == LOG {
            self.rows.pop_front();
        }
        self.rows.push_back(row);
    }
    /// All that happened in another one, after what happened here.
    fn append(&mut self, other: Self) {
        self.sequence += other.sequence - other.rows.len() as u32;
        other.rows.into_iter().for_each(|row| self.add(row));
    }
}

/// Spatial shape of a runtime field on breakable models.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldShape {
    Uniform,
    #[default]
    Sphere,
    Box,
    Slab,
    Cylinder,
    Ray,
}

/// Spatial falloff curve from field center (`0`) to outer boundary (`1`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldFalloff {
    None,
    Linear,
    #[default]
    Quadratic,
}

/// Operation performed by a runtime field on breakable pieces and active lumps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldMode {
    #[default]
    Strain,
    Impulse,
    RadialVelocity,
    Crumble,
    Anchor,
    ReleaseAnchor,
    Wake,
    Sleep,
    Repair,
}

/// Immediate or scheduled spatial field targeting one or all breakable entities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Field {
    pub shape: FieldShape,
    pub mode: FieldMode,
    pub falloff: FieldFalloff,
    pub point: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<[f32; 3]>,
    pub extent: [f32; 3],
    pub amount: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impulse: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<[f32; 3]>,
    pub cause: u32,
    pub delay: u32,
    pub duration: u32,
}
impl Default for Field {
    fn default() -> Self {
        Self {
            shape: FieldShape::Sphere,
            mode: FieldMode::Strain,
            falloff: FieldFalloff::Quadratic,
            point: [0.; 3],
            to: None,
            extent: [3., 3., 3.],
            amount: 0.,
            impulse: None,
            direction: None,
            cause: 0,
            delay: 0,
            duration: 1,
        }
    }
}

/// Active scheduled field waiting for or spanning multiple simulation ticks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledField {
    pub id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub start: u32,
    pub end: u32,
    pub field: Field,
}

/// Maximum concurrent scheduled fields across breakable models.
const MAX_WRECK_FIELDS: usize = 64;

/// The first held tick and the length of completed holds. Commands run
/// before physics, so holding tick n preserves the end of tick n - 1.
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
struct Clock {
    since: Option<u32>,
    skipped: u32,
}
impl Clock {
    fn tick(self, world: u32) -> u32 {
        self.since.map_or(world, |n| n.saturating_sub(1).min(world)).saturating_sub(self.skipped)
    }

    /// Enter the wreck timeline once per command or phase. Never change the
    /// caller's clock, which is shared with assemblies and other plugins.
    fn local<'a>(self, ctx: &'a mut TickCtx<'_>) -> TickCtx<'a> {
        TickCtx {
            tick: self.tick(ctx.tick),
            dt: ctx.dt,
            seed: ctx.seed,
            stage: ctx.stage,
            physics: ctx.physics,
            poses: ctx.poses,
            other_states: ctx.other_states,
            registry: ctx.registry,
        }
    }
}

/// All breakable entities of a running game.
#[derive(Clone, Default)]
pub struct Wrecks {
    defs: Arc<BTreeMap<String, Def>>,
    /// Only projects with removal timers need to revisit sleeping pieces.
    removes_sleepers: bool,
    clock: Clock,
    live: live::Live,
    log: Log,
    fields: Vec<ScheduledField>,
    next_field: u32,
    /// Cross-entity Cluster Unions (`group_name -> sorted member entity IDs`).
    unions: BTreeMap<String, BTreeSet<String>>,
    /// True once runtime `union` / `unweld` diverged from authored `cluster_group` defaults.
    unions_dirty: bool,
    /// Recorded or imported deterministic destruction cache tracks (`name -> track`).
    caches: BTreeMap<String, cache::CacheTrack>,
    /// Active cache recorders keyed by breakable entity ID.
    recorders: BTreeMap<String, cache::Recorder>,
    /// Active zero-physics cache playbacks keyed by breakable entity ID.
    playbacks: BTreeMap<String, cache::Playback>,
}
impl std::fmt::Debug for Wrecks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wrecks").field("breakable", &self.defs.len()).field("live", &self.live).finish()
    }
}

/// The part of a Visual that shows the pieces, and the way from its model to the entity.
fn broken_part(v: &Visual, parent: Mat4, form: Option<Form>) -> Option<(&Visual, Mat4)> {
    let form = v.form.or(form);
    let local = placement::local(parent, v);
    if form == Some(Form::Broken) && v.kind == "model" {
        return Some((v, placement::fit(local, v.size, None)));
    }
    v.parts.iter().find_map(|p| broken_part(p, local, form))
}
/// Read what an entity breaks into. `None` when it does not break.
fn define(project: &Project, e: &Entity, known: &mut Vec<(String, Mat4, Arc<Table>)>) -> Result<Option<Def>> {
    let Some(raw) = crate::schema::read_entity_component_raw(e, "Breakable") else { return Ok(None) };
    let traits = BreakableComponent::read(raw)?;
    let shown = e.components.visual.as_ref().and_then(|v| broken_part(v, Mat4::IDENTITY, None));
    let Some((part, local)) = shown.filter(|(p, _)| p.asset.as_deref() == Some(&traits.model)) else {
        return Err(format!("its Visual needs a part of form broken that shows {}", traits.model));
    };
    let _ = part;
    let mut place = local;
    // The scale of the entity and of what holds it. Its place and turn come from the game.
    let mut held = Some(e);
    for _ in 0..64 {
        let Some(e) = held else { break };
        place = Mat4::from_scale(e.components.transform.scale.into()) * place;
        held = e.parent.as_deref().and_then(|id| project.by_id(id));
    }
    let same = |k: &&(String, Mat4, Arc<Table>)| k.0 == traits.model && k.1 == place;
    let table = match known.iter().find(same) {
        Some(k) => k.2.clone(),
        None => {
            let asset = project.assets.get(&traits.model).ok_or_else(|| format!("unknown asset {}", traits.model))?;
            let pieces = asset.settings.get("breakable").ok_or_else(|| format!("{} holds no pieces. destruction.breakable makes them", traits.model))?;
            let made = Arc::new(Table::read(pieces, place).map_err(|m| format!("{}: {m}", traits.model))?);
            known.push((traits.model.clone(), place, made.clone()));
            made
        }
    };
    Ok(Some(Def { table, body: e.components.body.clone(), seed: entity_key(&e.id), traits }))
}

impl Wrecks {
    pub fn from_project(project: &Project) -> Result<Self> {
        let (mut defs, mut known) = (BTreeMap::new(), vec![]);
        let mut unions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for e in &project.scene.entities {
            if let Some(def) = define(project, e, &mut known).map_err(|m| format!("entity {} destruction.Breakable: {m}", e.id))? {
                if let Some(ref g) = def.traits.cluster_group {
                    unions.entry(g.clone()).or_default().insert(e.id.clone());
                }
                defs.insert(e.id.clone(), def);
            }
        }
        let removes_sleepers = defs.values().any(|def| def.traits.remove_after_ticks > 0);
        Ok(Self { defs: Arc::new(defs), removes_sleepers, unions, ..Default::default() })
    }
    /// What is wrong with the breakable entities, as entity and message.
    pub fn check(project: &Project) -> Vec<(String, String)> {
        let mut known = vec![];
        project.scene.entities.iter().filter_map(|e| define(project, e, &mut known).err().map(|m| (e.id.clone(), m))).collect()
    }
    pub(crate) fn debris_time(&self, world: u32) -> (u32, bool) {
        (self.clock.tick(world), self.clock.since.is_some())
    }
    pub fn is_empty(&self) -> bool {
        self.clock == Clock::default()
            && self.live.is_empty()
            && self.log.sequence == 0
            && self.fields.is_empty()
            && !self.unions_dirty
            && self.caches.is_empty()
            && self.recorders.is_empty()
            && self.playbacks.is_empty()
    }
    pub fn pieces(&self, entity: &str, alpha: f32) -> Option<Pieces> {
        let alpha = if self.clock.since.is_some() { 1. } else { alpha };
        if !self.playbacks.is_empty() && let Some(cached) = self.playback_pieces(entity, alpha) {
            return cached;
        }
        let w = self.live.shown(entity)?;
        let high = u64::from(w.version) << 32;
        if let Some(joints) = w.still.get() {
            return Some(Pieces { version: high | 1, joints: joints.clone() });
        }
        let t = &self.defs.get(entity)?.table;
        Some(if w.moves() {
            Pieces { version: high | u64::from(alpha.to_bits()) | 1, joints: w.joints(t, alpha) }
        } else {
            Pieces { version: high | 1, joints: w.still.get_or_init(|| w.joints(t, 1.)).clone() }
        })
    }
    /// Whether `pieces` has any for it.
    pub fn broken(&self, entity: &str) -> bool {
        if !self.playbacks.is_empty() && let Some(cached) = self.playback_pieces(entity, 1.) {
            return cached.is_some();
        }
        self.live.shown(entity).is_some()
    }
    pub fn save(&self) -> Vec<u8> {
        let v1_only = self.clock == Clock::default()
            && self.fields.is_empty()
            && self.next_field == 0
            && !self.unions_dirty
            && self.caches.is_empty()
            && self.recorders.is_empty()
            && self.playbacks.is_empty();
        if v1_only {
            serde_json::to_vec(&(&self.live, &self.log)).unwrap_or_default()
        } else {
            let mut saved = serde_json::json!({
                "v": 2,
                "live": &self.live,
                "log": &self.log,
                "fields": &self.fields,
                "nextField": self.next_field,
                "unions": self.unions_dirty.then_some(&self.unions),
                "caches": &self.caches,
                "recorders": &self.recorders,
                "playbacks": &self.playbacks,
            });
            if self.clock != Clock::default() {
                saved["clock"] = serde_json::json!(self.clock);
            }
            serde_json::to_vec(&saved).unwrap_or_default()
        }
    }
    pub fn load(&mut self, bytes: &[u8]) -> Result<()> {
        #[derive(Default, Deserialize)]
        struct Saved {
            #[serde(default)]
            clock: Clock,
            live: BTreeMap<String, Lent<Wreck>>,
            log: Log,
            #[serde(default)]
            fields: Vec<ScheduledField>,
            #[serde(default, rename = "nextField")]
            next_field: u32,
            #[serde(default)]
            unions: Option<BTreeMap<String, BTreeSet<String>>>,
            #[serde(default)]
            caches: BTreeMap<String, cache::CacheTrack>,
            #[serde(default)]
            recorders: BTreeMap<String, cache::Recorder>,
            #[serde(default)]
            playbacks: BTreeMap<String, cache::Playback>,
        }
        // Decode directly from JSON so numeric piece keys in lies, anchors and
        // rest_age reach serde_json's map-key decoder. An untagged enum buffers
        // them as ordinary strings before trying its alternatives.
        let bad = |e| format!("breakable models: {e}");
        let Saved { clock, live, log, fields, next_field, unions: saved_unions, caches, recorders, playbacks } =
            if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'[') {
                let (live, log) = serde_json::from_slice(bytes).map_err(bad)?;
                Saved { live, log, ..Default::default() }
            } else {
                serde_json::from_slice(bytes).map_err(bad)?
            };
        for (id, w) in &live {
            let t = &self.defs.get(id).ok_or_else(|| format!("{id} does not break in this scene"))?.table;
            let known = |p: &u32| (*p as usize) < t.parts.len();
            if w.worn.len() != t.parts.len()
                || w.place.len() != t.parts.len()
                || w.heaps.len() != t.mounds.len()
                || !w.cut.iter().all(|j| (j as usize) < t.joins.len())
                || !w.lies.keys().all(known)
                || !w.anchors.keys().all(known)
                || !w.rest_age.keys().all(known)
                || !w.groups.iter().all(|g| !g.parts.is_empty() && g.parts.iter().all(known))
            {
                return Err(format!("{id} was saved with other pieces"));
            }
        }
        if fields.len() > MAX_WRECK_FIELDS {
            return Err("breakable models: too many scheduled fields".into());
        }
        for track in caches.values() {
            track.validate()?;
        }
        for rec in recorders.values() {
            rec.track.validate()?;
        }
        let (unions, unions_dirty) = match saved_unions {
            Some(u) => (u, true),
            None => (self.authored_unions(), false),
        };
        self.clock = clock;
        self.live = live.into();
        self.log = log;
        self.fields = fields;
        self.next_field = next_field;
        self.unions = unions;
        self.unions_dirty = unions_dirty;
        self.caches = caches;
        self.recorders = recorders;
        self.playbacks = playbacks;
        Ok(())
    }
    fn authored_unions(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (id, def) in self.defs.iter() {
            if let Some(ref g) = def.traits.cluster_group {
                out.entry(g.clone()).or_default().insert(id.clone());
            }
        }
        out
    }
    pub fn clear(&mut self) {
        self.clock = Clock::default();
        self.live = live::Live::default();
        self.log = Log::default();
        self.fields.clear();
        self.next_field = 0;
        self.unions = self.authored_unions();
        self.unions_dirty = false;
        self.caches.clear();
        self.recorders.clear();
        self.playbacks.clear();
    }
    /// Dynamically weld breakable entities into a shared Cluster Union.
    pub fn join_union(&mut self, group: &str, targets: &[String]) -> u32 {
        let mut added = 0u32;
        for id in targets {
            if !self.defs.contains_key(id) {
                continue;
            }
            for members in self.unions.values_mut() {
                members.remove(id);
            }
            self.unions.entry(group.to_owned()).or_default().insert(id.clone());
            added += 1;
        }
        self.unions.retain(|_, m| !m.is_empty());
        if added > 0 {
            self.unions_dirty = true;
            if let Some(members) = self.unions.get(group) {
                for id in members {
                    if let Some(w) = self.live.get_mut(id) {
                        w.unsure = true;
                    }
                }
            }
        }
        added
    }
    /// Remove a breakable entity from its Cluster Union and trigger structural re-evaluation on
    /// both the detached entity and its former union partners.
    pub fn leave_union(&mut self, target: &str) -> bool {
        let mut affected_group = None;
        for (g, members) in &mut self.unions {
            if members.remove(target) {
                affected_group = Some((g.clone(), members.clone()));
                break;
            }
        }
        let Some((_, others)) = affected_group else {
            return false;
        };
        self.unions.retain(|_, m| !m.is_empty());
        self.unions_dirty = true;
        let defs = self.defs.clone();
        for id in std::iter::once(target.to_owned()).chain(others) {
            if let Some(def) = defs.get(&id) {
                let w = self.live.ensure(&id, || Wreck::new(&def.table).into());
                w.unsure = true;
                w.broken = true;
                w.change();
            }
        }
        true
    }
    pub fn unions(&self) -> &BTreeMap<String, BTreeSet<String>> {
        &self.unions
    }
    pub fn shift(&mut self, by: [f32; 3]) {
        // The pieces are kept around their entity, which moves by itself.
        for row in &mut self.log.rows {
            for (p, d) in row.point.iter_mut().zip(by) {
                *p += d;
            }
            row.floor += by[1];
        }
        for sf in &mut self.fields {
            for (p, d) in sf.field.point.iter_mut().zip(by) {
                *p += d;
            }
            if let Some(ref mut to) = sf.field.to {
                for (p, d) in to.iter_mut().zip(by) {
                    *p += d;
                }
            }
        }
    }
    /// Recent break events eligible for WebGPU cosmetic shard emission, newest first.
    pub(crate) fn debris_events(&self) -> impl Iterator<Item = (&Break, &Def, &table::Matter)> {
        self.log.rows.iter().rev().filter_map(|row| {
            let def = self.defs.get(&row.target)?;
            if !def.traits.debris {
                return None;
            }
            let matter = def
                .table
                .materials
                .get(usize::from(row.material))
                .unwrap_or(&def.table.matter);
            Some((row, def, matter))
        })
    }
    /// Take over what happened to entities that come along to another level. What was still
    /// falling lies where it was.
    pub fn carry(&mut self, from: &Self, wanted: impl Fn(&str) -> bool) {
        for (id, w) in from.live.iter().filter(|(id, _)| wanted(id)) {
            let fits = match (from.defs.get(id), self.defs.get(id)) {
                (Some(a), Some(b)) => a.table.parts.len() == b.table.parts.len() && a.table.joins.len() == b.table.joins.len() && a.table.mounds.len() == b.table.mounds.len(),
                _ => false,
            };
            if fits {
                let mut w = Wreck::clone(w);
                for g in std::mem::take(&mut w.groups) {
                    let m = g.motion(&g.at);
                    for &p in g.parts.iter() {
                        w.place[p as usize] = Place::Rests;
                        w.lies.insert(p, m);
                    }
                }
                // A level can use another scale or mound layout for the same model.
                for heap in &mut w.heaps {
                    heap.solid.take();
                }
                w.change();
                w.reshape = true;
                if let Some(slot) = self.live.get_mut(id) {
                    *slot = w.into();
                } else {
                    self.live.ensure(id, || w.into());
                }
            }
        }
    }
}
impl Wreck {
    fn change(&mut self) {
        self.version = self.version.wrapping_add(1);
        self.changing.take();
        self.still = OnceLock::new();
    }
}

/// Where an entity stands in the world.
fn stand(ctx: &TickCtx<'_>, id: &str) -> Option<Motion> {
    ctx.poses.get(id).map(placement_of)
}
fn placement_of(p: &world::Presentation) -> Motion {
    Motion { t: p.translation, q: p.rotation }
}
