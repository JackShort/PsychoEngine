//! Breakable models: a finished model that loses the pieces that are hit, falls when nothing
//! carries it any more, and ends as chunks and heaps.
//!
//! `destruction.breakable` cuts the model into pieces ahead of time. Here an entity is whole, and
//! takes neither memory nor time, until something strikes it. What a piece takes comes off the
//! health of the whole. A worn-out piece flies off or crumbles, the loads find new ways to the
//! ground, and what they break or miss comes down as well. Loose pieces are bodies of the game's
//! own physics. They break up where they land, come to rest and then cost nothing again.
mod fall;
pub mod hull;
mod script;
mod support;
mod table;
#[cfg(test)]
mod tests;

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
use world::{Entity, Project, Result};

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
        Self { t: t.as_vec3().to_array(), q: q.normalize().as_quat().to_array() }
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
    table: Arc<Table>,
    traits: BreakableComponent,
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
    parts: Vec<u32>,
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Heap {
    /// Shares of the full heap: how much shows, showed a tick ago, and lies there.
    shows: f32,
    showed: f32,
    holds: f32,
}

/// An entity that was struck.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Wreck {
    /// Damage that each piece took, as a share of what it holds.
    worn: Vec<f32>,
    place: Vec<Place>,
    /// Joins that gave way.
    cut: BTreeSet<u32>,
    /// Where the pieces lie that came to rest or crumble.
    lies: BTreeMap<u32, Motion>,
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
    holes: Vec<([f32; 3], f32)>,
    cause: u32,
    #[serde(skip)]
    still: OnceLock<Arc<[Mat4]>>,
}
impl Wreck {
    fn new(t: &Table) -> Self {
        Self {
            worn: vec![0.; t.parts.len()],
            place: vec![Place::Stands; t.parts.len()],
            heaps: vec![Heap::default(); t.mounds.len()],
            next: 1,
            ..Default::default()
        }
    }
    fn stands(&self, part: usize) -> bool {
        self.place[part] == Place::Stands
    }
    fn moves(&self) -> bool {
        !self.groups.is_empty() || self.place.iter().any(|p| matches!(p, Place::Crumbles(_))) || self.heaps.iter().any(|h| h.shows != h.holds || h.shows != h.showed)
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
        let mut own = vec![Mat4::IDENTITY; t.parts.len() + t.mounds.len()];
        for g in &self.groups {
            // Around the pivot, so that a turning piece keeps its size between two ticks.
            let m = g.was.mix(&g.at, alpha) * Mat4::from_translation(-Vec3::from_array(g.pivot));
            g.parts.iter().for_each(|&p| own[p as usize] = m);
        }
        for (&p, m) in &self.lies {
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
        own.into()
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
}

/// All breakable entities of a running game.
#[derive(Clone, Default)]
pub struct Wrecks {
    defs: Arc<BTreeMap<String, Def>>,
    live: BTreeMap<String, Wreck>,
    log: Log,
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
        for e in &project.scene.entities {
            if let Some(def) = define(project, e, &mut known).map_err(|m| format!("entity {} destruction.Breakable: {m}", e.id))? {
                defs.insert(e.id.clone(), def);
            }
        }
        Ok(Self { defs: Arc::new(defs), ..Default::default() })
    }
    /// What is wrong with the breakable entities, as entity and message.
    pub fn check(project: &Project) -> Vec<(String, String)> {
        let mut known = vec![];
        project.scene.entities.iter().filter_map(|e| define(project, e, &mut known).err().map(|m| (e.id.clone(), m))).collect()
    }
    pub fn is_empty(&self) -> bool {
        self.live.is_empty() && self.log.sequence == 0
    }
    pub fn pieces(&self, entity: &str, alpha: f32) -> Option<Pieces> {
        let w = self.live.get(entity).filter(|w| w.broken)?;
        let t = &self.defs.get(entity)?.table;
        let high = u64::from(w.version) << 32;
        Some(if w.moves() {
            Pieces { version: high | u64::from(alpha.to_bits()) | 1, joints: w.joints(t, alpha) }
        } else {
            Pieces { version: high | 1, joints: w.still.get_or_init(|| w.joints(t, 1.)).clone() }
        })
    }
    pub fn save(&self) -> Vec<u8> {
        serde_json::to_vec(&(&self.live, &self.log)).unwrap_or_default()
    }
    pub fn load(&mut self, bytes: &[u8]) -> Result<()> {
        let (live, log): (BTreeMap<String, Wreck>, Log) = serde_json::from_slice(bytes).map_err(|e| format!("breakable models: {e}"))?;
        for (id, w) in &live {
            let t = &self.defs.get(id).ok_or_else(|| format!("{id} does not break in this scene"))?.table;
            let known = |p: &u32| (*p as usize) < t.parts.len();
            if w.worn.len() != t.parts.len()
                || w.place.len() != t.parts.len()
                || w.heaps.len() != t.mounds.len()
                || !w.cut.iter().all(|&j| (j as usize) < t.joins.len())
                || !w.lies.keys().all(known)
                || !w.groups.iter().all(|g| !g.parts.is_empty() && g.parts.iter().all(known))
            {
                return Err(format!("{id} was saved with other pieces"));
            }
        }
        (self.live, self.log) = (live, log);
        Ok(())
    }
    pub fn clear(&mut self) {
        self.live.clear();
        self.log = Log::default();
    }
    pub fn shift(&mut self, by: [f32; 3]) {
        // The pieces are kept around their entity, which moves by itself.
        for row in &mut self.log.rows {
            for (p, d) in row.point.iter_mut().zip(by) {
                *p += d;
            }
        }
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
                let mut w = w.clone();
                for g in std::mem::take(&mut w.groups) {
                    let m = g.motion(&g.at);
                    for p in g.parts {
                        w.place[p as usize] = Place::Rests;
                        w.lies.insert(p, m);
                    }
                }
                w.change();
                w.reshape = true;
                self.live.insert(id.clone(), w);
            }
        }
    }
}
impl Wreck {
    fn change(&mut self) {
        self.version = self.version.wrapping_add(1);
        self.still = OnceLock::new();
    }
}

/// Where an entity stands in the world.
fn stand(ctx: &TickCtx<'_>, id: &str) -> Option<Motion> {
    ctx.poses.get(id).map(|p| Motion { t: p.translation, q: p.rotation })
}
