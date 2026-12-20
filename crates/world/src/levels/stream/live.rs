//! The live set and the floating frame. At the end of every committed tick
//! the engine reads the focus actors, keeps cells within `release`, adds
//! cells within `load` up to the per-tick budget and moves the frame origin
//! when the primary focus has travelled far enough. All inputs are poses and
//! this record, so a replay reproduces every membership change exactly.
use super::*;
use crate::{Arcade, Presentation, Stage, Step};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Resident {
    pub cell: Cell,
    /// Tick at which the cell became live. Its actors use `since + 1` as
    /// their handle generation.
    pub since: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Waiting {
    pub cell: Cell,
    pub reason: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Departure {
    pub cell: Cell,
    pub tick: u32,
    pub reason: String,
}
/// A moved actor whose cell left the region. Only its pose survives.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Parked {
    pub id: String,
    pub at: Address,
    pub rotation: [f32; 4],
    pub since: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Live {
    pub origin: Cell,
    /// Sorted by address.
    pub cells: Vec<Resident>,
    /// Cells that qualify but wait for a budget, nearest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<Waiting>,
    /// The 16 most recent releases.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub released: Vec<Departure>,
    /// Sorted by ID.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parked: Vec<Parked>,
    /// Actors whose home cell is live but who are parked elsewhere. Sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absent: Vec<String>,
    /// Present actors whose home cell is not live. Sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visitors: Vec<String>,
    pub rebases: u32,
    pub changes: u32,
    /// Cells added and removed by the last change, for inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Value>,
}

const HISTORY: usize = 16;
const MAX_VISITORS: usize = 1024;

/// Every cell that qualifies for a focus set, nearest first. `held` are
/// the cells live now, which stay within `release`.
pub(super) fn rule(w: &World, origin: Cell, foci: &[Address], held: &[Cell]) -> Vec<(Cell, f64, &'static str)> {
    let size = w.size();
    let (load, release) = (w.stream.load(size).powi(2), w.stream.release(size).powi(2));
    let reach = (w.stream.release(size) / f64::from(size)).ceil() as i32 + 1;
    let mut found = Map::<Cell, (f64, &'static str)>::new();
    let limit = 10_000. - f64::from(size) * 0.5;
    for f in foci {
        for dy in -reach..=reach {
            for dz in -reach..=reach {
                for dx in -reach..=reach {
                    let Some(c) = (|| Some([f.cell[0].checked_add(dx)?, f.cell[1].checked_add(dy)?, f.cell[2].checked_add(dz)?]))() else {
                        continue;
                    };
                    if !w.exists(c) || offset(c, origin, size).iter().any(|v| v.abs() > limit) {
                        continue;
                    }
                    let d = gap2(f, c, size);
                    let why = if d <= load {
                        "near"
                    } else if d <= release && held.binary_search(&c).is_ok() {
                        "retained"
                    } else {
                        continue;
                    };
                    let slot = found.entry(c).or_insert((d, why));
                    if d < slot.0 {
                        *slot = (d, why)
                    }
                }
            }
        }
    }
    let mut list = found.into_iter().map(|(c, (d, why))| (c, d, why)).collect::<Vec<_>>();
    list.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    list
}

/// Cells within `limit2` square metres of one focus, without hysteresis.
pub(super) fn ring(w: &World, origin: Cell, f: &Address, limit2: f64) -> Vec<(Cell, f64, &'static str)> {
    let size = w.size();
    let reach = (limit2.sqrt() / f64::from(size)).ceil() as i32 + 1;
    let mut out = vec![];
    for dz in -reach..=reach {
        for dx in -reach..=reach {
            let c = [f.cell[0].saturating_add(dx), f.cell[1], f.cell[2].saturating_add(dz)];
            let d = gap2(f, c, size);
            if d <= limit2 && w.exists(c) && offset(c, origin, size).iter().all(|v| v.abs() <= 9000.) {
                out.push((c, d, "ahead"))
            }
        }
    }
    out
}

impl Live {
    pub fn cells(&self) -> Vec<Cell> {
        self.cells.iter().map(|r| r.cell).collect()
    }
    pub fn contains(&self, c: Cell) -> bool {
        self.cells.binary_search_by(|r| r.cell.cmp(&c)).is_ok()
    }
    /// Identity of the derived region. Equal keys denote equal stages.
    pub fn key(&self) -> String {
        crate::fingerprint(&(self.origin, self.cells(), &self.absent, &self.visitors))
    }
    /// The first live set, before any tick runs.
    pub fn open(w: &World, origin: Cell, focus: &[Address]) -> Self {
        let mut want = rule(w, origin, focus, &[]);
        let mut pending = vec![];
        for (c, _, _) in want.split_off((w.stream.budget.max_live as usize).min(want.len())) {
            pending.push(Waiting { cell: c, reason: "maxLive".into() })
        }
        let mut cells = want.into_iter().map(|(c, _, _)| Resident { cell: c, since: 0 }).collect::<Vec<_>>();
        cells.sort_by(|a, b| a.cell.cmp(&b.cell));
        Self { origin, cells, pending, released: vec![], parked: vec![], absent: vec![], visitors: vec![], rebases: 0, changes: 0, last: None }
    }
    fn depart(&mut self, cell: Cell, tick: u32, reason: &str) {
        self.released.push(Departure { cell, tick, reason: reason.into() });
        if self.released.len() > HISTORY {
            self.released.remove(0);
        }
    }
    fn mark(list: &mut Vec<String>, id: &str, on: bool) {
        match (list.binary_search_by(|v| v.as_str().cmp(id)), on) {
            (Err(i), true) => list.insert(i, id.into()),
            (Ok(i), false) => {
                list.remove(i);
            }
            _ => {}
        }
    }
    /// Report with reasons, for `f.level.stream` and `play.inspect`.
    pub fn view(&self, w: &World, foci: &[Address]) -> Value {
        let size = w.size();
        let live = self
            .cells
            .iter()
            .map(|r| {
                let d = foci.iter().map(|f| gap2(f, r.cell, size)).fold(f64::INFINITY, f64::min).sqrt();
                let why = if d <= w.stream.load(size) { "near" } else { "retained" };
                json!({"cell":r.cell,"name":w.name(r.cell),"since":r.since,"distance":(d*1000.).round()/1000.,"reason":why})
            })
            .collect::<Vec<_>>();
        let focus = foci.first().map(|f| w.name(f.cell));
        json!({"origin":self.origin,"focus":focus,"size":size,"live":live,"pending":self.pending,"released":self.released,
            "parked":self.parked.iter().map(|p|json!({"id":p.id,"cell":p.at.cell,"since":p.since})).collect::<Vec<_>>(),
            "absent":self.absent,"visitors":self.visitors,"rebases":self.rebases,"changes":self.changes,"last":self.last,
            "load":w.stream.load(size),"release":w.stream.release(size),"recenter":w.stream.recenter(),"budget":w.stream.budget})
    }
}

/// Current focus addresses, primary first.
pub(crate) fn foci(game: &Arcade, region: &Region) -> Result<Vec<Address>> {
    let w = &region.world;
    let size = w.size();
    let primary = match &w.grid.focus {
        Some(id) => game.poses.get(id).ok_or("stream focus actor missing")?.translation,
        None => game.camera.eye,
    };
    let mut out = vec![Address::new(region.origin, primary, size)?];
    for id in &w.stream.focus {
        if let Some(p) = game.poses.get(id) {
            out.push(Address::new(region.origin, p.translation, size)?)
        }
    }
    Ok(out)
}

impl Arcade {
    fn shift_frame(&mut self, delta: [f32; 3]) -> Result<()> {
        let add = |p: &mut [f32; 3]| {
            for i in 0..3 {
                p[i] += delta[i]
            }
        };
        for pose in self.poses.values_mut().chain(self.previous.values_mut()) {
            add(&mut pose.translation)
        }
        self.physics.shift(delta)?;
        for lens in [&mut self.camera, &mut self.previous_camera] {
            add(&mut lens.eye);
            add(&mut lens.target);
            if let Some(arm) = &mut lens.arm {
                for s in &mut arm.subjects {
                    for i in 0..3 {
                        s[i] += delta[i]
                    }
                }
            }
        }
        if let Some(nav) = &mut self.navigation {
            nav.shift(delta)
        }
        self.camera.validate()
    }
    fn release_actor(&mut self, id: &str) -> Result<()> {
        self.poses.remove(id);
        self.previous.remove(id);
        if self.physics.body(id).is_some() {
            self.physics.remove(id)?;
        }
        if let Some(level) = &mut self.level {
            level.generations.remove(id);
        }
        if let Some(locks) = &mut self.locks {
            locks.actors.remove(id);
        }
        if let Some(nav) = &mut self.navigation {
            nav.forget(id)
        }
        Ok(())
    }
    fn insert_actor(&mut self, e: &crate::Entity, translation: [f32; 3], rotation: [f32; 4], tick: u32) -> Result<()> {
        let c = &e.components;
        let rotation = glam::Quat::from_array(rotation).normalize().to_array();
        if let Some(b) = &c.body {
            self.physics.insert(&e.id, b, translation, rotation)?;
        }
        let hidden = c.driver.as_ref().is_some_and(|d| d.hidden);
        let pose = Presentation {
            light: c.light.as_ref().map(|v| v.runtime()),
            emitter: c.emitter.as_ref().map(Into::into),
            translation,
            rotation,
            scale: c.transform.scale,
            visible: !hidden && c.visual.as_ref().is_none_or(|v| v.visible),
            clip: c.visual.as_ref().and_then(|v| v.clip.clone()),
            ..Default::default()
        };
        self.previous.insert(e.id.clone(), pose.clone());
        self.poses.insert(e.id.clone(), pose);
        if let Some(level) = &mut self.level {
            level.generations.insert(e.id.clone(), tick.checked_add(1).ok_or("actor generation exhausted")?);
        }
        Ok(())
    }

    /// Apply the live-set rule after a committed tick.
    pub(crate) fn advance_stream(&mut self, stage: &Stage, tick: u32, step: &mut Step) -> Result<()> {
        let Some(region) = stage.level.as_ref().and_then(|c| c.stream.clone()) else {
            return Ok(());
        };
        let w = region.world.clone();
        let size = w.size();
        let mut live = self.level.as_ref().and_then(|l| l.stream.clone()).ok_or("missing stream state")?;
        if live.origin != region.origin {
            return Err("stream frame does not match its stage".into());
        }
        let foci = foci(self, &region)?;
        let held = live.cells();
        let want = rule(&w, live.origin, &foci, &held);
        let budget = w.stream.budget;
        let mut keep = Set::new();
        let mut adds = vec![];
        let mut pending = vec![];
        let mut entities = 0usize;
        // Retained cells first, then new cells in distance order. A new cell
        // must fit the live and entity budgets and the per-tick load budget.
        for (c, _, _) in &want {
            if live.contains(*c) && keep.len() < budget.max_live as usize {
                keep.insert(*c);
                entities += w.content(*c)?.weight();
            }
        }
        for (c, _, _) in &want {
            if live.contains(*c) {
                if !keep.contains(c) {
                    pending.push(Waiting { cell: *c, reason: "maxLive".into() })
                }
                continue;
            }
            let reason = if keep.len() + adds.len() >= budget.max_live as usize {
                "maxLive"
            } else if adds.len() >= budget.loads_per_tick as usize {
                "loadsPerTick"
            } else {
                let weight = w.content(*c)?.weight();
                if entities + weight > budget.max_entities as usize {
                    "maxEntities"
                } else {
                    entities += weight;
                    adds.push(*c);
                    continue;
                }
            };
            pending.push(Waiting { cell: *c, reason: reason.into() });
        }
        let drops = held.iter().copied().filter(|c| !keep.contains(c)).collect::<Vec<_>>();
        let mut changed = false;
        // Releases. Static actors leave with their home cell. Mobile actors
        // leave with the cell that holds them, below.
        for &c in &drops {
            live.cells.retain(|r| r.cell != c);
            let why = if want.iter().any(|(x, _, _)| *x == c) { "maxLive" } else { "distance" };
            live.depart(c, tick, why);
            changed = true;
            let content = w.content(c)?;
            for id in &content.actors {
                let e = content.root(id).unwrap();
                if !world::mobile(&e.components) {
                    if self.poses.contains_key(id) {
                        self.release_actor(id)?;
                    }
                    Live::mark(&mut live.absent, id, false);
                }
            }
            for &(start, end) in &content.trees {
                if end > start + 1 {
                    for child in &content.entities[start + 1..end] {
                        if !world::mobile(&child.components) && self.poses.contains_key(&child.id) {
                            self.release_actor(&child.id)?;
                        }
                    }
                }
            }
            // A home cell that leaves forgets who was missing from it.
            let gone = live.absent.iter().filter(|id| w.home(id) == Some(c)).cloned().collect::<Vec<_>>();
            for id in gone {
                Live::mark(&mut live.absent, &id, false)
            }
        }
        // Residency: a cell-owned mobile actor outside every live cell parks.
        let movers = self
            .poses
            .iter()
            .filter_map(|(id, p)| Some((id.clone(), w.home(id)?, p.translation, p.rotation)))
            .collect::<Vec<_>>();
        for (id, home, at, rotation) in movers {
            let content = w.content(home)?;
            let Some(e) = content.root(&id) else { continue };
            if !world::mobile(&e.components) {
                continue;
            }
            let address = Address::new(live.origin, at, size)?;
            let here = live.contains(address.cell);
            let home_live = live.contains(home);
            if here {
                Live::mark(&mut live.visitors, &id, !home_live);
                continue;
            }
            self.release_actor(&id)?;
            Live::mark(&mut live.visitors, &id, false);
            Live::mark(&mut live.absent, &id, home_live);
            changed = true;
            let authored = e.components.transform.translation;
            let ground = content.ground.height(authored[0], authored[2]);
            let spawn = Address::new(home, [authored[0], authored[1] + ground, authored[2]], size)?;
            let moved = spawn.cell != address.cell
                || (0..3).any(|i| (spawn.local[i] - address.local[i]).abs() > 0.05)
                || rotation != glam::Quat::from_array(e.components.transform.rotation).normalize().to_array();
            if moved && budget.max_parked > 0 {
                if live.parked.len() >= budget.max_parked as usize {
                    let oldest = live.parked.iter().enumerate().min_by_key(|(_, p)| (p.since, p.id.clone())).map(|(i, _)| i).unwrap();
                    let dropped = live.parked.remove(oldest);
                    Live::mark(&mut live.absent, &dropped.id, false);
                }
                let row = Parked { id: id.clone(), at: address, rotation, since: tick };
                let i = live.parked.binary_search_by(|p| p.id.cmp(&id)).unwrap_or_else(|i| i);
                live.parked.insert(i, row);
            } else {
                // Unmoved actors respawn with their home cell.
                Live::mark(&mut live.absent, &id, false);
            }
            step.events.push(crate::Event::new(tick, "level.parked", None, None, None, &json!({"id":id,"cell":address.cell,"kept":moved}).to_string()));
        }
        if live.visitors.len() > MAX_VISITORS {
            return Err("more than 1024 actors outside their home cells".into());
        }
        // Recenter on the primary focus.
        let target = foci[0].cell;
        if cells::distance(target, live.origin) > w.stream.recenter() {
            let from = live.origin;
            let delta = std::array::from_fn(|i| ((i64::from(from[i]) - i64::from(target[i])) * i64::from(size)) as f32);
            self.shift_frame(delta)?;
            live.origin = target;
            live.rebases += 1;
            if let Some(storage) = self.level.as_mut().and_then(|l| l.cells.as_mut()) {
                storage.recenter(target);
            }
            step.events.push(crate::Event::new(tick, "level.rebased", None, None, None, &json!({"from":from,"to":target,"shift":delta}).to_string()));
            self.camera.cut = true;
            changed = true;
        }
        // Loads.
        for &c in &adds {
            let content = w.content(c)?;
            let mut count = 0;
            for id in &content.actors {
                if self.poses.contains_key(id) || live.parked.iter().any(|p| &p.id == id) {
                    if !self.poses.contains_key(id) {
                        Live::mark(&mut live.absent, id, true);
                    } else {
                        Live::mark(&mut live.visitors, id, false);
                    }
                    continue;
                }
                let e = content.root(id).unwrap();
                let local = e.components.transform.translation;
                let mut at = place(c, local, live.origin, size);
                at[1] += content.ground.height(local[0], local[2]);
                self.insert_actor(e, at, e.components.transform.rotation, tick)?;
                count += 1;
            }
            // Also install static child colliders from nested Scene Graph prefabs at composed world poses.
            for &(start, end) in &content.trees {
                if end <= start + 1 {
                    continue;
                }
                let root = &content.entities[start];
                let r_local = root.components.transform.translation;
                let mut r_at = place(c, r_local, live.origin, size);
                r_at[1] += content.ground.height(r_local[0], r_local[2]);
                let r_q = glam::Quat::from_array(root.components.transform.rotation).normalize();
                let mut frames: Map<&str, (glam::Vec3, glam::Quat, glam::Vec3)> = Map::new();
                frames.insert(
                    root.id.as_str(),
                    (
                        glam::Vec3::from_array(r_at),
                        r_q,
                        glam::Vec3::from_array(root.components.transform.scale),
                    ),
                );
                for child in &content.entities[start + 1..end] {
                    let (pt, pq, ps) = child
                        .parent
                        .as_deref()
                        .and_then(|pid| frames.get(pid).copied())
                        .unwrap_or((glam::Vec3::from_array(r_at), r_q, glam::Vec3::ONE));
                    let tr = &child.components.transform;
                    let wt = pt + pq * (ps * glam::Vec3::from_array(tr.translation));
                    let wq = (pq * glam::Quat::from_array(tr.rotation).normalize()).normalize();
                    let ws = ps * glam::Vec3::from_array(tr.scale);
                    frames.insert(child.id.as_str(), (wt, wq, ws));
                    if !self.poses.contains_key(&child.id)
                        && child.components.driver.is_none()
                        && child.components.body.as_ref().is_some_and(|b| b.kind == crate::BodyKind::Static)
                    {
                        self.insert_actor(child, wt.to_array(), wq.to_array(), tick)?;
                        count += 1;
                    }
                }
            }
            let back = live.parked.iter().filter(|p| p.at.cell == c).map(|p| p.id.clone()).collect::<Vec<_>>();
            for id in back {
                let i = live.parked.binary_search_by(|p| p.id.cmp(&id)).unwrap();
                let row = live.parked.remove(i);
                let home = w.home(&id).ok_or("parked actor without a home")?;
                let source = w.content(home)?;
                let e = source.root(&id).ok_or("parked actor missing from its cell")?;
                let at = place(row.at.cell, row.at.local, live.origin, size);
                self.insert_actor(e, at, row.rotation, tick)?;
                Live::mark(&mut live.absent, &id, false);
                let away = home != c && !live.contains(home) && !adds.contains(&home);
                Live::mark(&mut live.visitors, &id, away);
                count += 1;
            }
            let i = live.cells.binary_search_by(|r| r.cell.cmp(&c)).unwrap_err();
            live.cells.insert(i, Resident { cell: c, since: tick });
            step.events.push(crate::Event::new(tick, "level.cellLoaded", None, None, None, &json!({"cell":c,"name":content.name,"actors":count}).to_string()));
            changed = true;
        }
        // A visitor whose home just became live is an ordinary resident.
        let settled = live.visitors.iter().filter(|id| w.home(id).is_some_and(|h| live.contains(h))).cloned().collect::<Vec<_>>();
        for id in settled {
            Live::mark(&mut live.visitors, &id, false)
        }
        for &c in &drops {
            let name = w.name(c);
            step.events.push(crate::Event::new(tick, "level.cellReleased", None, None, None, &json!({"cell":c,"name":name}).to_string()));
        }
        live.pending = pending;
        if changed {
            live.changes += 1;
            live.last = Some(json!({"tick":tick,"loaded":adds,"released":drops}));
        }
        // The level ID stays the opened cell. Package swaps key on it.
        self.level.as_mut().ok_or("missing active level")?.stream = Some(live);
        Ok(())
    }
}
