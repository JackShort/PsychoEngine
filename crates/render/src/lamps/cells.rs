//! Lamps in the cells of a streamed world. Like the models of a cell they come
//! from content that is already there, so none arrives late. Placed lamps shine
//! as far as distant models are drawn. Those that a script or a body can move
//! shine while their cell is live, and brighten and dim over the ticks in which
//! a cell trades its distant boxes. A lamp keeps its row of the light list for
//! as long as it shines, which keeps its shadow maps.
use super::*;
use crate::visual::cells::{HANDOVER, handover, leaving};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use world::illumination::Shadow;
use world::levels::cells::Cell;
use world::levels::stream::{Content, World, offset};
use world::visual::placement;

/// The part of its reach over which a full light list dims its last lamps, and
/// over which lamps fade out where the known cells end.
const EDGE: f32 = 0.15;
/// How much farther live play sees lamps per millisecond while it still finds
/// out what far cells hold. A lamp takes about as long as a handover.
const SPREAD: f32 = 0.0004;
/// How much distant lamps may change at once in live play, about. Any change to the
/// list lights the scene anew, so they keep their light until they would
/// change by this much. More would show as a step.
const STEP: f32 = 1. / 32.;

struct Lit {
    id: String,
    /// The tree that it belongs to.
    root: String,
    home: Cell,
    controller: Option<String>,
    /// Whether nothing can move or change it.
    still: bool,
    relative: Mat4,
    /// Its light where it rests, in the frame of its own cell.
    rest: Radiance,
    light: world::Light,
    profile: Option<(crate::light_profiles::Slot, f32)>,
    /// Whether it is live, or was a moment ago.
    on: bool,
    /// Tick from which it brightens. Zero for a lamp of the opening cells.
    since: u32,
    /// Tick from which it dims, because its cell or its actor left.
    gone: Option<u32>,
    row: Option<usize>,
    /// Its shadow in this frame.
    shadow: Shadow,
    /// The last sample while it was live, before the limit of the list, in the
    /// current frame.
    last: Option<Radiance>,
    /// How far it shines past what stands around it, for as long as its cell is
    /// not live.
    table: Option<Box<reach::Table>>,
}
impl Lit {
    fn new(content: &Content, tree: (usize, usize), index: usize, profiles: &Profiles) -> Option<Self> {
        let tree = &content.entities[tree.0..tree.1];
        let e = &content.entities[index];
        let light = e.components.light.clone()?;
        let by_id = |id: &str| tree.iter().find(|e| e.id == id);
        let anchor = placement::Anchor::resolve(e, by_id, |x, z| content.ground.height(x, z)).ok()?;
        let profile = light.profile.as_ref().and_then(|q| Some((*profiles.get(&q.asset)?, q.roll)));
        let mut still = true;
        let mut up = Some(e);
        while let Some(e) = up {
            let c = &e.components;
            still &= c.driver.is_none() && c.body.as_ref().is_none_or(|b| b.kind == world::physics::BodyKind::Static);
            up = e.parent.as_deref().and_then(by_id);
        }
        let mut rest = Radiance::local(&light, anchor.fallback);
        if let Some((slot, roll)) = profile {
            rest.profile(anchor.fallback, slot.layer, slot.projected, roll);
        }
        Some(Self {
            id: e.id.clone(),
            root: tree[0].id.clone(),
            home: content.cell,
            still,
            controller: anchor.controller,
            relative: anchor.relative,
            rest,
            light,
            profile,
            on: false,
            since: 0,
            gone: None,
            row: None,
            shadow: Shadow::None,
            last: None,
            table: None,
        })
    }
    /// Whether walls matter to it while its cell is not live.
    fn shaded(&self) -> bool {
        self.still && self.light.shadow.unwrap_or_default() != Shadow::None
    }
    fn at(&self, light: &world::Light, m: Mat4) -> Radiance {
        let mut lamp = Radiance::local(light, m);
        if let Some((slot, roll)) = self.profile {
            lamp.profile(m, slot.layer, slot.projected, roll);
        }
        lamp
    }
    fn resting(&self, frame: Vec3) -> Radiance {
        let [x, y, z, r] = self.rest.pos_radius;
        Radiance { pos_radius: [x + frame.x, y + frame.y, z + frame.z, r], ..self.rest }
    }
    /// Its light at `now`, while it is live.
    fn live(&self, state: &State, alpha: f32, frame: impl Fn(Cell) -> Vec3) -> Option<Radiance> {
        let Some(id) = &self.controller else { return Some(self.resting(frame(self.home))) };
        // An actor that is not there has no light either.
        let pose = state.root_presentation(id, alpha).filter(|p| p.visible)?;
        let own = pose.light.as_ref().filter(|_| *id == self.id);
        Some(self.at(own.unwrap_or(&self.light), placement::driven(&pose, self.relative)))
    }
}
type Profiles = BTreeMap<String, crate::light_profiles::Slot>;

fn distance(eyes: &[Vec3], at: Vec3) -> f32 {
    eyes.iter().map(|e| e.distance(at)).fold(f32::MAX, f32::min)
}

/// The lamps of one cell.
struct Home {
    lamps: Vec<Lit>,
    /// A ball around where they rest, in the frame of the cell.
    ball: (Vec3, f32),
    /// Whether the lamps have their tables. See `enclose`.
    enclosed: bool,
}
impl Home {
    fn new(content: &Content, profiles: &Profiles) -> Self {
        let mut lamps = vec![];
        for &tree in &content.trees {
            lamps.extend((tree.0..tree.1).filter_map(|i| Lit::new(content, tree, i, profiles)));
        }
        let at = |l: &Lit| Vec3::from_slice(&l.rest.pos_radius);
        let (lo, hi) = lamps.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), l| (lo.min(at(l)), hi.max(at(l))));
        let middle = (lo + hi) * 0.5;
        let radius = lamps.iter().map(|l| at(l).distance(middle)).fold(0., f32::max);
        Self { lamps, ball: (middle, radius), enclosed: false }
    }
}
/// How far from the first eye every lamp is known.
#[derive(Default)]
struct Reach {
    metres: f32,
    /// When live play last looked, in milliseconds.
    at: f64,
}

/// What the light of distant lamps is measured from.
#[derive(Default)]
struct Held {
    eyes: Vec<Vec3>,
    metres: f32,
    /// Distance at which a full list ends.
    end: Option<f32>,
    /// Cells of the ring within reach, nearest first.
    order: Vec<(f32, Cell)>,
    /// The rows, when nothing but the eye can change them.
    rows: Option<Vec<Radiance>>,
}
impl Held {
    /// Whether these eyes and this reach would change a lamp by a `STEP`.
    fn moved(&self, eyes: &[Vec3], metres: f32) -> bool {
        // Without a limit nothing fades. The eye still may not be far off when
        // the list fills up.
        let fade = [Some(self.metres).filter(|&m| m > 0.), self.end].into_iter().flatten().fold(1000., f32::min) * EDGE;
        let far = |a: &Vec3| self.eyes.iter().all(|b| a.distance(*b) > fade * STEP);
        self.eyes.first().is_none_or(|b| eyes[0].distance(*b) > fade * STEP) || eyes.iter().any(far) || (metres - self.metres).abs() > fade * STEP
    }
}

#[derive(Default)]
pub(super) struct Cells {
    profiles: Profiles,
    /// Rows that they may take.
    room: usize,
    world: Option<Arc<World>>,
    key: (String, Vec<(Cell, u32)>),
    origin: Cell,
    tick: Option<u32>,
    homes: BTreeMap<Cell, Home>,
    /// Cells of `homes` that are known without being live, with their balls.
    ring: Vec<(Cell, (Vec3, f32))>,
    reach: Reach,
    held: Held,
    live: BTreeSet<Cell>,
    /// Lamps that are on, as a cell and an index into its lamps.
    on: Vec<(Cell, usize)>,
    /// The lamp of each row.
    rows: Vec<Option<(Cell, usize)>>,
    /// Whose table the graphics card holds in the place of each row.
    tables: Vec<Option<(Cell, usize)>>,
    /// Lamps that would shine if the list had no end.
    count: usize,
}

impl Cells {
    pub(super) fn new(profiles: Profiles, shared: usize) -> Self {
        Self { profiles, room: MAX_LAMPS.saturating_sub(shared + FILM), ..Default::default() }
    }
    fn clear(&mut self) {
        *self = Self { profiles: std::mem::take(&mut self.profiles), room: self.room, ..Default::default() };
    }
    /// Whether it already follows this world. If not, it does from now on.
    pub(super) fn enter(&mut self, world: &Arc<World>) -> bool {
        let same = self.world.as_ref().is_some_and(|v| Arc::ptr_eq(v, world));
        if !same {
            self.clear();
            self.world = Some(world.clone());
        }
        same
    }
    /// Take up a cell whose lamps count although it is not live. Tells whether
    /// what stands around them is still to be given to `enclose`.
    pub(super) fn learn(&mut self, content: &Content) -> bool {
        let c = content.cell;
        if !self.homes.contains_key(&c) {
            let home = Home::new(content, &self.profiles);
            if home.lamps.is_empty() {
                return false;
            }
            self.homes.insert(c, home);
        }
        if let Err(at) = self.ring.binary_search_by_key(&c, |v| v.0) {
            self.ring.insert(at, (c, self.homes[&c].ball));
            self.held.eyes.clear();
        }
        let home = &self.homes[&c];
        !home.enclosed && home.lamps.iter().any(Lit::shaded)
    }
    /// Let the walls of a learned cell stop the light of its lamps.
    pub(super) fn enclose(&mut self, cell: Cell, walls: &[reach::Wall]) {
        let Some(home) = self.homes.get_mut(&cell) else { return };
        home.enclosed = true;
        for l in home.lamps.iter_mut().filter(|l| l.shaded()) {
            let [x, y, z, radius] = l.rest.pos_radius;
            l.table = reach::table(Vec3::new(x, y, z), radius, walls);
        }
    }
    /// The rows whose lamp has a table that counts now.
    fn enclosed(&self) -> impl Iterator<Item = (usize, (Cell, usize), &reach::Table)> {
        self.rows.iter().enumerate().take(reach::MOST).filter_map(|(row, v)| {
            let l = self.lamp((*v)?);
            Some((row, (*v)?, l.table.as_deref().filter(|_| !l.on || l.gone.is_some())?))
        })
    }
    /// Bring the tables on the graphics card up to date. Answers with the rows
    /// that have one, each in the place of its row.
    pub(super) fn tables(&mut self, mut write: impl FnMut(usize, &reach::Table)) -> Vec<usize> {
        let mut held = std::mem::take(&mut self.tables);
        held.resize(self.rows.len().min(reach::MOST).max(held.len()), None);
        let rows = self.enclosed().map(|(row, key, table)| {
            if held[row].replace(key) != Some(key) {
                write(row, table);
            }
            row
        }).collect();
        self.tables = held;
        rows
    }
    /// Name the learned cells whose lamps still count. `keep` tells which
    /// others will not be learned again.
    pub(super) fn around(&mut self, ring: impl Iterator<Item = Cell>, keep: impl Fn(Cell) -> bool) {
        self.ring = ring.filter_map(|c| Some((c, self.homes.get(&c)?.ball))).collect();
        self.ring.sort_unstable_by_key(|v| v.0);
        self.held.eyes.clear();
        let used = self.on.iter().chain(self.rows.iter().flatten()).map(|v| v.0).collect::<BTreeSet<_>>();
        self.homes.retain(|&c, _| keep(c) || used.contains(&c));
    }
    /// Every lamp within `metres` of the eye is known. Live play spreads to
    /// that distance, `whole` pictures are there at once.
    pub(super) fn reach(&mut self, metres: f32, start: f32, whole: bool) -> bool {
        let at = crate::timestamp();
        let step = ((at - self.reach.at).clamp(0., 100.)) as f32 * SPREAD;
        let grown = self.reach.metres.max(start) * (1. + step);
        self.reach = Reach { metres: if whole { metres } else { metres.min(grown) }, at };
        self.reach.metres >= metres
    }
    pub(super) fn rows(&self) -> usize {
        self.rows.len()
    }
    pub(super) fn index(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|v| v.is_some_and(|v| self.lamp(v).id == id))
    }
    pub(super) fn known(&self) -> bool {
        self.world.is_some()
    }
    fn lamp(&self, (cell, i): (Cell, usize)) -> &Lit {
        &self.homes[&cell].lamps[i]
    }
    /// ID and lamp of every row that shines from a live cell. Hundreds more can
    /// shine from afar, which `report` counts.
    pub(super) fn listed(&self) -> Vec<Option<(&str, &world::Light, Option<&str>)>> {
        self.rows.iter().map(|v| v.map(|v| self.lamp(v)).filter(|l| l.on).map(|l| (l.id.as_str(), &l.light, l.controller.as_deref()))).collect()
    }
    /// Match the lamps to the live set. Returns how far the frame has moved.
    pub(super) fn sync(&mut self, run: &world::Run) -> Result<Vec3, String> {
        let tick = run.state.tick;
        let (Some(region), Some(live)) = (run.stream_region(), run.active_level().and_then(|a| a.stream.as_ref())) else {
            self.clear();
            return Ok(Vec3::ZERO);
        };
        let w = &region.world;
        let same = self.enter(w) && self.tick.is_some();
        // A run that was here a moment ago shows its changes. One that starts,
        // or jumps to another moment, shows what is there.
        let before = self.tick.unwrap_or(0);
        let going = same && tick.abs_diff(before) <= HANDOVER;
        if !going {
            for (c, i) in std::mem::take(&mut self.on) {
                let l = &mut self.homes.get_mut(&c).unwrap().lamps[i];
                (l.on, l.since, l.gone, l.last) = (false, 0, None, None);
            }
            for v in std::mem::take(&mut self.rows).into_iter().flatten() {
                self.homes.get_mut(&v.0).unwrap().lamps[v.1].row = None;
            }
            self.key = Default::default();
            self.held.rows = None;
        }
        let shift = if same { Vec3::from_array(offset(self.origin, live.origin, w.size()).map(|v| v as f32)) } else { Vec3::ZERO };
        if shift != Vec3::ZERO {
            self.held.eyes.iter_mut().for_each(|e| *e += shift);
            self.held.rows = None;
            for &(c, i) in &self.on {
                if let Some(last) = &mut self.homes.get_mut(&c).unwrap().lamps[i].last {
                    for i in 0..3 {
                        last.pos_radius[i] += shift[i];
                    }
                }
            }
        }
        (self.origin, self.tick) = (live.origin, Some(tick));
        let homes = &mut self.homes;
        self.on.retain(|&(c, i)| {
            let l = &mut homes.get_mut(&c).unwrap().lamps[i];
            if l.gone.is_some_and(|t| handover(t, tick as f32) >= 1.) {
                (l.on, l.since, l.gone, l.last) = (false, 0, None, None);
            }
            l.on
        });
        let left = leaving(live, tick).collect::<Vec<_>>();
        if self.key.0 == region.key && self.key.1 == left {
            return Ok(shift);
        }
        let mut found = BTreeSet::<(Cell, usize)>::new();
        let mut mark = |cell: Cell, i: usize, l: &mut Lit, since: u32, gone: Option<u32>| {
            if !l.on {
                // Nobody knows how a script had left it.
                if gone.is_some() && !l.still {
                    return;
                }
                // One that is new although its cell is not has just come back.
                // Otherwise the cell says since when, so that a film which
                // skips ticks shows each of them as it is on its own.
                l.since = if going && since > 0 && since <= before { tick } else { since };
                l.on = true;
            }
            if let (None, Some(t)) = (gone, l.gone) {
                // It goes on from where it had dimmed to.
                l.since = tick.saturating_sub(HANDOVER.saturating_sub(tick.saturating_sub(t))).max(1);
            }
            l.gone = gone.map(|t| l.gone.unwrap_or(t));
            found.insert((cell, i));
        };
        for r in &live.cells {
            if !homes.contains_key(&r.cell) {
                homes.insert(r.cell, Home::new(&*w.content(r.cell)?, &self.profiles));
            }
            for (i, l) in homes.get_mut(&r.cell).unwrap().lamps.iter_mut().enumerate() {
                if live.absent.binary_search(&l.root).is_err() {
                    mark(r.cell, i, l, r.since, None);
                }
            }
        }
        for id in &live.visitors {
            let Some(cell) = w.home(id) else { continue };
            if !homes.contains_key(&cell) {
                homes.insert(cell, Home::new(&*w.content(cell)?, &self.profiles));
            }
            for (i, l) in homes.get_mut(&cell).unwrap().lamps.iter_mut().enumerate().filter(|(_, l)| l.root == *id) {
                mark(cell, i, l, 1, None);
            }
        }
        for &(cell, since) in &left {
            if !homes.contains_key(&cell) {
                if !w.cached(cell) {
                    continue;
                }
                homes.insert(cell, Home::new(&*w.content(cell)?, &self.profiles));
            }
            for (i, l) in homes.get_mut(&cell).unwrap().lamps.iter_mut().enumerate().filter(|(_, l)| l.still) {
                mark(cell, i, l, 0, Some(since));
            }
        }
        // An actor that parked, wherever it stood.
        for (c, i) in std::mem::take(&mut self.on) {
            if found.contains(&(c, i)) {
                continue;
            }
            let l = &mut homes.get_mut(&c).unwrap().lamps[i];
            if l.last.is_some_and(|v| v.color_watts[3] > 0.) {
                l.gone.get_or_insert(tick);
                found.insert((c, i));
            } else {
                (l.on, l.since, l.gone, l.last) = (false, 0, None, None);
            }
        }
        self.on = found.into_iter().collect();
        self.live = live.cells.iter().map(|r| r.cell).collect();
        self.held.rows = None;
        self.key = (region.key.clone(), left);
        Ok(shift)
    }
    /// Add this frame's lamps to the list. When there are more than it holds,
    /// the nearest to a camera stay, and the last of them dim towards the
    /// distance of the first one that is left out, so none appears at once.
    /// Lamps of known cells have their place in that order before their cell
    /// goes live, so a cell that arrives does not move the end of the list.
    /// `whole` pictures measure from the very eyes that they are seen from, so
    /// one that is drawn alone is the same.
    pub(super) fn sample(&mut self, state: &State, alpha: f32, eyes: &[Vec3], whole: bool, out: &mut Vec<Radiance>) {
        let Some(world) = &self.world else { return };
        let size = world.size();
        let origin = self.origin;
        let frame = |c: Cell| Vec3::from_array(offset(c, origin, size).map(|v| v as f32));
        let now = state.tick as f32 - 1. + alpha;
        if whole || self.held.moved(eyes, self.reach.metres) {
            let metres = self.reach.metres;
            let from = |c: Cell, (at, radius): (Vec3, f32)| (distance(eyes, frame(c) + at) - radius).max(0.);
            let mut order = self.ring.iter().map(|&(c, ball)| (from(c, ball), c)).filter(|v| v.0 < metres).collect::<Vec<_>>();
            order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            self.held = Held { eyes: eyes.to_vec(), metres, end: self.held.end, order, rows: None };
        }
        if let Some(rows) = &self.held.rows {
            out.extend_from_slice(rows);
            return;
        }
        let metres = self.held.metres;
        let eye = self.held.eyes[0];
        let far = |at: Vec3| distance(&self.held.eyes, at);
        // What a lamp of a known cell gives without being live.
        let edge = |at: Vec3| if metres > 0. { ((metres - eye.distance(at)) / (metres * EDGE)).clamp(0., 1.) } else { 0. };
        let mut order: Vec<(f32, (Cell, usize), Option<Radiance>)> = vec![];
        let mut rests = true;
        for &(c, i) in &self.on {
            let l = &mut self.homes.get_mut(&c).unwrap().lamps[i];
            rests &= l.controller.is_none() && l.gone.is_none() && (l.since == 0 || handover(l.since, now) >= 1.);
            let lamp = match l.gone {
                Some(t) => l.last.or_else(|| l.still.then(|| l.resting(frame(c)))).map(|mut v| {
                    v.color_watts[3] *= 1. - handover(t, now);
                    v
                }),
                None => {
                    l.last = l.live(state, alpha, frame).map(|mut v| {
                        if l.since > 0 {
                            v.color_watts[3] *= handover(l.since, now);
                        }
                        v
                    });
                    l.last
                }
            };
            let Some(mut v) = lamp else { continue };
            let at = Vec3::from_slice(&v.pos_radius[..3]);
            if l.still && self.ring.binary_search_by_key(&c, |v| v.0).is_ok() {
                let full = l.resting(frame(c)).color_watts[3];
                v.color_watts[3] = v.color_watts[3].max(full * edge(at));
            }
            l.shadow = l.light.shadow.unwrap_or_default();
            order.push((far(at), (c, i), Some(v)));
        }
        // Cells that are not live, until the list is full.
        for &(from, c) in &self.held.order {
            if order.len() > self.room && order.iter().filter(|v| v.0 < from).count() > self.room {
                break;
            }
            let live = self.live.contains(&c);
            for (i, l) in self.homes[&c].lamps.iter().enumerate().filter(|(_, l)| !l.on) {
                let at = frame(c) + Vec3::from_slice(&l.rest.pos_radius);
                // One that moves takes its place in the order and stays dark.
                let lamp = (l.still && !live).then(|| {
                    let mut v = l.resting(frame(c));
                    v.color_watts[3] *= edge(at);
                    v
                });
                if lamp.is_some_and(|v| v.color_watts[3] > 0.) || lamp.is_none() && !live {
                    order.push((far(at), (c, i), lamp));
                }
            }
        }
        self.count = order.iter().filter(|v| v.2.is_some()).count();
        let mut limit = None;
        if order.len() > self.room {
            order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let end = order[self.room].0;
            limit = Some(end);
            order.truncate(self.room);
            for (d, _, v) in &mut order {
                if let Some(v) = v {
                    v.color_watts[3] *= ((end - *d) / (end * EDGE).max(1e-3)).clamp(0., 1.);
                }
            }
        }
        self.held.end = limit;
        let lit = order.into_iter().filter_map(|(_, key, v)| Some((key, v?))).collect::<Vec<_>>();
        let kept = lit.iter().map(|v| v.0).collect::<HashSet<_>>();
        for v in self.rows.iter_mut() {
            if let Some((c, i)) = v.filter(|v| !kept.contains(v)) {
                if let Some(home) = self.homes.get_mut(&c) {
                    home.lamps[i].row = None;
                }
                *v = None;
            }
        }
        for &(key, _) in &lit {
            if self.lamp(key).row.is_none() {
                let row = self.rows.iter().position(|v| v.is_none()).unwrap_or(self.rows.len());
                if row == self.rows.len() {
                    self.rows.push(None);
                }
                self.rows[row] = Some(key);
                self.homes.get_mut(&key.0).unwrap().lamps[key.1].row = Some(row);
            }
        }
        while self.rows.last() == Some(&None) {
            self.rows.pop();
        }
        let base = out.len();
        out.resize(base + self.rows.len(), Radiance::default());
        for ((c, i), v) in lit {
            // Shadow maps wait until the cell is live. What stands in its own
            // cell is in its table. Boxes stand only in live cells, so
            // elsewhere there is nothing to test against.
            let near = self.live.iter().any(|&l| {
                let to = (Vec3::from_slice(&v.pos_radius[..3]) - frame(l)).abs() - Vec3::splat(size as f32 * 0.5);
                to.with_y(0.).max(Vec3::ZERO).length_squared() < v.pos_radius[3].powi(2)
            });
            let l = &mut self.homes.get_mut(&c).unwrap().lamps[i];
            if !l.on {
                l.shadow = if near && l.light.shadow.unwrap_or_default() != Shadow::None { Shadow::Proxy } else { Shadow::None };
            }
            out[base + l.row.unwrap()] = v;
        }
        self.held.rows = rests.then(|| out[base..].to_vec());
    }
    pub(super) fn shadows(&self) -> impl Iterator<Item = (&str, Shadow)> {
        self.rows.iter().map(|v| v.map_or(("", Shadow::None), |v| (self.lamp(v).id.as_str(), self.lamp(v).shadow)))
    }
    /// Lamps that shine in the cells, and those that found no room.
    pub(super) fn report(&self) -> Value {
        let placed = self.rows.iter().flatten().count();
        let distant = self.rows.iter().flatten().filter(|v| !self.lamp(**v).on).count();
        json!({"lamps":self.count,"distant":distant,"enclosed":self.enclosed().count(),"room":self.room,"withoutRoom":self.count-placed.min(self.count)})
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use world::illumination::Shadow;

    /// A hero flies along +X past the lamps of every cell, `count` stamped in each.
    fn town(count: u32) -> (Project, world::Run) {
        let source = "return {step(f){return f.tick===40?{actors:{lantern:{light:{lumens:900}}}}:{}}}";
        let mut p = world::fixtures::example();
        p.game.terrain = Some(serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap());
        let mut stamps = Vec::new();
        let mut left = count;
        let mut batch = 0u32;
        while left > 0 {
            let take = left.min(64);
            let id = if batch == 0 { "post".to_string() } else { format!("post{batch}") };
            stamps.push(json!({"id":id,"prefab":"post","count":take,"seed":4+batch,"margin":2,"lift":3}));
            left -= take;
            batch += 1;
        }
        p.game.play = Some(serde_json::from_value(json!({"state":{},"physics":{"gravity":[0,0,0]},"levels":{
            "version":1,"initial":"start","shared":["camera","hero","moon"],"references":["hero","lantern"],"scenes":{"start":{}},
            "cells":{"size":32,"origins":{"start":[0,0,0]},"focus":"hero",
                "stream":{"extent":{"min":[-20,0,-4],"max":[20,0,4]},"assign":true,
                    "budget":{"maxLive":25,"loadsPerTick":4,"maxEntities":4096,"maxParked":32},
                    "stamps":stamps}}}}))
        .unwrap());
        p.scene.prefabs = serde_json::from_value(json!({"post":{"Light":{"color":"#ffffff","lumens":100,"radius":8,"shadow":"map"}}})).unwrap();
        p.scene.entities = serde_json::from_value(json!([
            {"id":"camera","name":"Eye","components":{"Transform":{"translation":[0,6,9]},"Camera":{"target":[0,0,0],"fov":55}}},
            {"id":"moon","name":"Moon","components":{"Transform":{"translation":[0,20,0]},"Light":{"color":"#ffffff","lumens":50,"radius":30}}},
            {"id":"lantern","name":"Lantern","components":{"Transform":{"translation":[9,2,0]},"Driver":{},"Light":{"color":"#ffffff","lumens":300,"radius":6}}},
            {"id":"hero","name":"Hero","components":{"Transform":{"translation":[0,3,0]},
                "Body":{"velocity":[40,0,0],"linearDamping":0,"shape":{"type":"sphere","radius":0.4}},"Driver":{}}}
        ]))
        .unwrap();
        p.scripts = std::collections::BTreeMap::from([(p.game.rules.clone(), source.to_string())]);
        let code = world::cook_rules(&world::sdk::link(&p, source).unwrap()).unwrap();
        let run = world::Run::new(&p, &code, 17, 0).unwrap();
        (world::levels::stream::region::shell(&run.stream_world().unwrap(), "start").unwrap(), run)
    }
    /// Place in the world and light of every row, by ID.
    fn look(lamps: &mut Lamps, run: &world::Run) -> std::collections::BTreeMap<String, (usize, Vec3, f32)> {
        let eye = Vec3::from_array(run.state.presentation("hero", 1.).unwrap().translation);
        look_from(lamps, run, eye, true)
    }
    fn look_from(lamps: &mut Lamps, run: &world::Run, eye: Vec3, whole: bool) -> std::collections::BTreeMap<String, (usize, Vec3, f32)> {
        lamps.sync(run).unwrap();
        let rows = lamps.sample(&Manifest::default(), &run.state, 1., &[eye], whole, None).to_vec();
        assert!(rows.len() <= crate::lighting::clusters::MAX_LAMPS - 8);
        let frame = Vec3::from_array(run.frame_shift());
        let shared = lamps.sources.iter().map(|s| Some(s.id.clone()));
        let ids = shared.chain(lamps.cells.rows.iter().map(|v| v.map(|v| lamps.cells.lamp(v).id.clone())));
        ids.zip(&rows).enumerate().filter_map(|(i, (id, l))| Some((id?, (i, Vec3::from_slice(&l.pos_radius[..3]) - frame, l.color_watts[3])))).collect()
    }

    #[test]
    fn lamps_of_live_cells_keep_their_row_and_come_and_go_without_a_jump() {
        let (shell, mut run) = town(2);
        let w = run.stream_world().unwrap();
        let mut lamps = Lamps::new(&shell, Some(&w));
        let mut last = look(&mut lamps, &run);
        let full = Radiance::local(&w.project.scene.prefabs["post"].light.clone().unwrap(), Mat4::IDENTITY).color_watts[3];
        assert!(last.len() > 10 && last.values().filter(|v| v.2 == full).count() > 8, "the opening cells are lit at once");
        assert_eq!(last["moon"].0, 0);
        let step = |id: &str| if id == "lantern" { 900. * 0.0159 } else { full } / super::HANDOVER as f32 * 1.01;
        let (mut rebases, mut parked) = (0, false);
        // A film looks at every other tick or fewer.
        let mut film = Lamps::new(&shell, Some(&w));
        for tick in 0..300 {
            run.step().unwrap();
            let now = look(&mut lamps, &run);
            if tick % 5 == 0 {
                for (id, v) in look(&mut film, &run).iter().filter(|(id, _)| *id != "lantern") {
                    assert!((v.2 - now[id].2).abs() < 1e-3, "tick {tick}: {id} gives {} in a film and {} in the game", v.2, now[id].2);
                }
            }
            let live = run.active_level().unwrap().stream.as_ref().unwrap();
            rebases = live.rebases;
            for cell in live.cells() {
                for e in &w.content(cell).unwrap().entities {
                    assert!(now.contains_key(&e.id) || live.absent.contains(&e.id), "tick {tick}: {} is dark", e.id);
                }
            }
            for (id, v) in &now {
                // The jump at tick 40 is the script's own.
                let step = step(id);
                let before = last.get(id).map_or(0., |v| v.2);
                assert!((v.2 - before).abs() <= step || id == "lantern" && run.state.tick.abs_diff(41) < 2 || id == "moon", "tick {tick}: {id} jumps from {before} to {}", v.2);
                if let Some(b) = last.get(id) {
                    assert_eq!(v.0, b.0, "tick {tick}: {id} changes its row");
                    assert!(v.1.distance(b.1) < 0.01, "tick {tick}: {id} moves from {} to {}", b.1, v.1);
                }
            }
            for (id, v) in last.iter().filter(|(id, _)| !now.contains_key(*id)) {
                assert!(v.2 <= step(id), "tick {tick}: {id} vanishes at {}", v.2);
            }
            parked |= run.state.presentation("lantern", 1.).is_none();
            last = now;
        }
        assert!(rebases >= 2 && parked, "{rebases} {parked}");
        // A picture of this moment alone shows the same lamps that are not on their way.
        let mut still = Lamps::new(&shell, Some(&w));
        for (id, v) in look(&mut still, &run) {
            assert!((v.2 - last[&id].2).abs() < full / 12. && v.1.distance(last[&id].1) < 0.01, "{id}");
        }
    }

    /// Let the lamps know the cells around the hero, as the renderer does for
    /// a film. Returns how far they may shine.
    fn far(lamps: &mut Lamps, run: &world::Run) -> f32 {
        let w = run.stream_world().unwrap();
        lamps.enter(&w);
        let origin = run.active_level().unwrap().stream.as_ref().unwrap().origin;
        let eye = Vec3::from_array(run.state.presentation("hero", 1.).unwrap().translation);
        let at = world::levels::cells::Address::new(origin, eye.to_array(), 32).unwrap();
        let ring = (-4..=4).flat_map(|z| (-12..=12).map(move |x| [at.cell[0] + x, 0, z])).filter(|&c| w.exists(c)).collect::<Vec<_>>();
        // A roof over the whole cell.
        let roof = crate::lamps::reach::Wall::new(Mat4::from_translation(Vec3::Y * 40.), Vec3::new(-16., -34., -16.), Vec3::new(16., 0., 16.));
        for &c in &ring {
            if lamps.learn(&w.content(c).unwrap()) {
                lamps.enclose(c, roof.as_slice());
            }
        }
        lamps.around(ring.iter().copied(), |c| ring.contains(&c));
        let metres = 11. * 32. + 16. - at.local[0].abs().max(at.local[2].abs());
        lamps.reach(metres, 40., true);
        metres
    }

    #[test]
    fn distant_lamps_rest_while_the_eye_moves_a_little() {
        let (shell, run) = town(40);
        let w = run.stream_world().unwrap();
        let full = Radiance::local(&w.project.scene.prefabs["post"].light.clone().unwrap(), Mat4::IDENTITY).color_watts[3];
        let mut lamps = Lamps::new(&shell, Some(&w));
        far(&mut lamps, &run);
        let start = Vec3::from_array(run.state.presentation("hero", 1.).unwrap().translation);
        let first = look_from(&mut lamps, &run, start, false);
        // A camera that stands still differs in its last digits.
        assert_eq!(first, look_from(&mut lamps, &run, start * (1. + f32::EPSILON) + 1e-5, false));
        let (mut last, mut changes) = (first, 0);
        for step in 1..=400 {
            let eye = start + Vec3::X * step as f32 * 0.02;
            let now = look_from(&mut lamps, &run, eye, false);
            changes += usize::from(now != last);
            for id in now.keys().chain(last.keys()) {
                let of = |m: &std::collections::BTreeMap<String, (usize, Vec3, f32)>| m.get(id).map_or(0., |v| v.2);
                assert!((of(&now) - of(&last)).abs() < full * 0.09, "step {step}: {id} jumps from {} to {}", of(&last), of(&now));
            }
            // A still sees from its own eye, whatever came before.
            if step % 100 == 0 {
                let mut still = Lamps::new(&shell, Some(&w));
                far(&mut still, &run);
                let light = |m: std::collections::BTreeMap<String, (usize, Vec3, f32)>| m.into_iter().filter(|v| v.1.2 > 0.).map(|(id, v)| (id, v.2)).collect::<Vec<_>>();
                assert_eq!(light(look_from(&mut still, &run, eye, true)), light(look_from(&mut lamps, &run, eye, true)));
            }
            last = now;
        }
        assert!((8..=80).contains(&changes), "{changes} of 400");
    }

    #[test]
    fn placed_lamps_shine_past_the_live_cells() {
        let (shell, mut run) = town(1);
        let w = run.stream_world().unwrap();
        let full = Radiance::local(&w.project.scene.prefabs["post"].light.clone().unwrap(), Mat4::IDENTITY).color_watts[3];
        let mut lamps = Lamps::new(&shell, Some(&w));
        let metres = far(&mut lamps, &run);
        let mut last = look(&mut lamps, &run);
        let mut distant = 0;
        for tick in 0..240 {
            run.step().unwrap();
            far(&mut lamps, &run);
            let now = look(&mut lamps, &run);
            let hero = Vec3::from_array(run.state.presentation("hero", 1.).unwrap().translation) - Vec3::from_array(run.frame_shift());
            let live = run.active_level().unwrap().stream.as_ref().unwrap();
            for (id, v) in now.iter().filter(|(id, _)| !["moon", "lantern"].contains(&id.as_str())) {
                if v.1.distance(hero) < 0.8 * metres {
                    assert_eq!(v.2, full, "tick {tick}: {id}");
                }
                let before = last.get(id).copied().unwrap_or((v.0, v.1, 0.));
                assert!((v.2 - before.2).abs() < full / 35., "tick {tick}: {id} jumps from {} to {}", before.2, v.2);
                assert_eq!(v.0, before.0, "tick {tick}: {id} changes its row");
            }
            for (id, v) in last.iter().filter(|(id, _)| !now.contains_key(*id)) {
                assert!(v.2 < full / 35. || id == "lantern", "tick {tick}: {id} vanishes at {}", v.2);
            }
            // Shadow maps are for lamps of live cells.
            let maps = lamps.named().1.filter(|v| v.1 == Shadow::Map).map(|v| v.0.to_owned()).collect::<std::collections::BTreeSet<_>>();
            for cell in live.cells() {
                assert!(w.content(cell).unwrap().entities.iter().all(|e| e.id == "lantern" || maps.contains(&e.id)));
            }
            distant = distant.max(now.len() - maps.len());
            // Every other one shines from under its roof. A table is written once.
            let mut written = vec![];
            let tables = lamps.cells.tables(|row, table| written.push((row, *table)));
            let id = |row: usize| &lamps.cells.lamp(lamps.cells.rows[row].unwrap()).id;
            let with = tables.iter().map(|&row| id(row).clone()).collect::<std::collections::BTreeSet<_>>();
            for row in (0..lamps.cells.rows.len()).filter(|&row| lamps.cells.rows[row].is_some()) {
                assert!(with.contains(id(row)) || maps.contains(id(row)) || id(row) == "lantern", "tick {tick}: {}", id(row));
            }
            for cell in live.cells() {
                assert!(w.content(cell).unwrap().entities.iter().all(|e| !with.contains(&e.id)), "tick {tick}");
            }
            assert!(tick == 0 || written.len() < 12, "tick {tick}: {}", written.len());
            assert!(lamps.cells.tables(|row, _| panic!("{row} is written again")) == tables);
            if tick % 40 == 0 {
                let mut film = Lamps::new(&shell, Some(&w));
                far(&mut film, &run);
                for (id, v) in look(&mut film, &run).iter().filter(|(id, _)| *id != "lantern") {
                    assert_eq!((v.1, v.2), (now[id].1, now[id].2), "tick {tick}: {id} in a film");
                }
            }
            last = now;
        }
        assert!(distant > 100, "{distant}");
        // The report names the lamps of live cells and counts the others.
        let named = lamps.report().as_array().unwrap().len();
        assert_eq!(named + lamps.cells_report()["distant"].as_u64().unwrap() as usize, last.len());
        assert!(named < last.len() - 100);
        // A driven lamp waits for its cell, because a script may have changed it.
        assert!(!last.contains_key("lantern"));
    }

    #[test]
    fn a_full_list_does_not_dim_when_a_cell_arrives() {
        let (shell, mut run) = town(40);
        let w = run.stream_world().unwrap();
        let full = Radiance::local(&w.project.scene.prefabs["post"].light.clone().unwrap(), Mat4::IDENTITY).color_watts[3];
        let mut lamps = Lamps::new(&shell, Some(&w));
        let mut last = std::collections::BTreeMap::<String, (usize, Vec3, f32)>::new();
        for tick in 0..150 {
            far(&mut lamps, &run);
            let now = look(&mut lamps, &run);
            let hero = Vec3::from_array(run.state.presentation("hero", 1.).unwrap().translation) - Vec3::from_array(run.frame_shift());
            let end = now.iter().filter(|(id, _)| *id != "moon").map(|(_, v)| v.1.distance(hero)).fold(0., f32::max);
            // The hero and the end of the list each move by 40 m in 60 ticks.
            let most = full * 1.05 * 2. * (40. / 60.) / (end * super::EDGE);
            for id in now.keys().chain(last.keys()).filter(|id| tick > 0 && *id != "lantern") {
                let of = |m: &std::collections::BTreeMap<String, (usize, Vec3, f32)>| m.get(id).map_or(0., |v| v.2);
                assert!((of(&now) - of(&last)).abs() < most, "tick {tick}: {id} jumps from {} to {}", of(&last), of(&now));
            }
            last = now;
            run.step().unwrap();
        }
    }

    #[test]
    fn a_full_list_keeps_the_nearest_lamps_and_dims_the_last() {
        let (shell, mut run) = town(130);
        let w = run.stream_world().unwrap();
        let mut lamps = Lamps::new(&shell, Some(&w));
        let mut last = look(&mut lamps, &run);
        assert_eq!(last.len(), crate::lighting::clusters::MAX_LAMPS - 8);
        assert!(lamps.cells_report()["withoutRoom"].as_u64().unwrap() > 100);
        // Until new cells arrive, what enters and leaves the list is dark.
        for _ in 0..10 {
            run.step().unwrap();
            let now = look(&mut lamps, &run);
            for (id, v) in now.iter().filter(|(id, _)| !last.contains_key(*id)) {
                assert!(v.2 < 0.3, "{id} appears at {}", v.2);
            }
            last = now;
        }
        let shadows = lamps.named().1.filter(|v| v.1 == Shadow::Map).count();
        assert_eq!(shadows, last.len() - 1 - usize::from(last.contains_key("lantern")));
    }
}
