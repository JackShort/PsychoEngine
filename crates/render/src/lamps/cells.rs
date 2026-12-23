//! Lamps that the live cells of a streamed world hold. Like the models of a
//! cell they come from the content that the simulation already has, so none
//! arrives late. A lamp takes a row of the light list when its cell goes live
//! and keeps it until it is gone, which keeps its shadow maps. It brightens
//! and dims over the ticks in which a cell trades its distant boxes.
use super::*;
use crate::lighting::clusters::MAX_LAMPS;
use crate::visual::cells::{HANDOVER, handover, leaving};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use world::illumination::Shadow;
use world::levels::cells::Cell;
use world::levels::stream::{Content, World, offset};
use world::visual::placement;

/// Rows left for the lamps that a film adds.
const FILM: usize = 8;
/// The part of its reach over which a full light list dims its last lamps.
const EDGE: f32 = 0.15;

struct Lit {
    id: String,
    home: Cell,
    controller: Option<String>,
    relative: Mat4,
    /// Where it rests, in the frame of its own cell.
    rest: Mat4,
    light: world::Light,
    profile: Option<(crate::light_profiles::Slot, f32)>,
    /// Tick from which it brightens. Zero for a lamp of the opening cells.
    since: u32,
    /// Tick from which it dims, because its cell or its actor left.
    gone: Option<u32>,
    row: Option<usize>,
    /// The last sample, before the limit of the list, in the current frame.
    last: Option<Radiance>,
}
impl Lit {
    fn new(content: &Content, tree: (usize, usize), index: usize, profiles: &Profiles) -> Option<Self> {
        let tree = &content.entities[tree.0..tree.1];
        let e = &content.entities[index];
        let light = e.components.light.clone()?;
        let by_id = |id: &str| tree.iter().find(|e| e.id == id);
        let anchor = placement::Anchor::resolve(e, by_id, |x, z| content.ground.height(x, z)).ok()?;
        let profile = light.profile.as_ref().and_then(|q| Some((*profiles.get(&q.asset)?, q.roll)));
        Some(Self {
            id: e.id.clone(),
            home: content.cell,
            controller: anchor.controller,
            relative: anchor.relative,
            rest: anchor.fallback,
            light,
            profile,
            since: 0,
            gone: None,
            row: None,
            last: None,
        })
    }
    fn at(&self, light: &world::Light, m: Mat4) -> Radiance {
        let mut lamp = Radiance::local(light, m);
        if let Some((slot, roll)) = self.profile {
            lamp.profile(m, slot.layer, slot.projected, roll);
        }
        lamp
    }
    /// Its light at `now`, while it is live.
    fn live(&self, state: &State, alpha: f32, frame: impl Fn(Cell) -> Vec3) -> Option<Radiance> {
        let Some(id) = &self.controller else {
            return Some(self.at(&self.light, Mat4::from_translation(frame(self.home)) * self.rest));
        };
        // An actor that is not there has no light either.
        let pose = state.presentation(id, alpha).filter(|p| p.visible)?;
        let own = pose.light.as_ref().filter(|_| *id == self.id);
        Some(self.at(own.unwrap_or(&self.light), placement::driven(&pose, self.relative)))
    }
}
type Profiles = std::collections::BTreeMap<String, crate::light_profiles::Slot>;

#[derive(Default)]
pub(super) struct Cells {
    profiles: Profiles,
    /// Rows that they may take.
    room: usize,
    world: Option<Arc<World>>,
    key: (String, Vec<(Cell, u32)>),
    origin: Cell,
    tick: u32,
    lamps: Vec<Lit>,
    /// Rows up to the last one in use.
    rows: usize,
}

impl Cells {
    pub(super) fn new(profiles: Profiles, shared: usize) -> Self {
        Self { profiles, room: MAX_LAMPS.saturating_sub(shared + FILM), ..Default::default() }
    }
    pub(super) fn rows(&self) -> usize {
        self.rows
    }
    pub(super) fn index(&self, id: &str) -> Option<usize> {
        self.lamps.iter().find(|l| l.id == id)?.row
    }
    pub(super) fn known(&self) -> bool {
        self.world.is_some()
    }
    /// ID and lamp of every row.
    pub(super) fn listed(&self) -> Vec<Option<(&str, &world::Light, Option<&str>)>> {
        let mut out = vec![None; self.rows];
        for l in &self.lamps {
            if let Some(row) = l.row {
                out[row] = Some((l.id.as_str(), &l.light, l.controller.as_deref()));
            }
        }
        out
    }
    /// Match the lamps to the live set. Returns how far the frame has moved.
    pub(super) fn sync(&mut self, run: &world::Run) -> Result<Vec3, String> {
        let tick = run.state.tick;
        let (Some(region), Some(live)) = (run.stream_region(), run.active_level().and_then(|a| a.stream.as_ref())) else {
            *self = Self { profiles: std::mem::take(&mut self.profiles), room: self.room, ..Default::default() };
            return Ok(Vec3::ZERO);
        };
        let w = &region.world;
        let same = self.world.as_ref().is_some_and(|v| Arc::ptr_eq(v, w));
        // A run that was here a moment ago shows its changes. One that starts,
        // or jumps to another moment, shows what is there.
        let before = self.tick;
        let going = same && tick.abs_diff(before) <= HANDOVER;
        if !going {
            self.lamps.clear();
            self.key = Default::default();
        }
        let shift = if same { Vec3::from_array(offset(self.origin, live.origin, w.size()).map(|v| v as f32)) } else { Vec3::ZERO };
        if shift != Vec3::ZERO {
            for last in self.lamps.iter_mut().filter_map(|l| l.last.as_mut()) {
                for i in 0..3 {
                    last.pos_radius[i] += shift[i];
                }
            }
        }
        (self.origin, self.tick) = (live.origin, tick);
        self.world = Some(w.clone());
        self.lamps.retain(|l| l.gone.is_none_or(|t| handover(t, tick as f32) < 1.));
        let left = leaving(live, tick).collect::<Vec<_>>();
        if self.key.0 == region.key && self.key.1 == left {
            return Ok(shift);
        }
        let mut old: HashMap<String, Lit> = self.lamps.drain(..).map(|l| (l.id.clone(), l)).collect();
        let mut seen = HashSet::<String>::new();
        let mut next = vec![];
        let profiles = &self.profiles;
        let mut add = |content: &Content, tree: (usize, usize), since: u32, gone: Option<u32>| {
            for index in tree.0..tree.1 {
                let e = &content.entities[index];
                if e.components.light.is_none() || !seen.insert(e.id.clone()) {
                    continue;
                }
                let mut lamp = old.remove(&e.id);
                if lamp.is_none() {
                    lamp = Lit::new(content, tree, index, profiles);
                    // One that is new although its cell is not has just come back.
                    // Otherwise the cell says since when, so that a film which
                    // skips ticks shows each of them as it is on its own.
                    if let Some(l) = &mut lamp {
                        l.since = if going && since > 0 && since <= before { tick } else { since };
                        // Nobody knows how a script had left it.
                        if gone.is_some() && l.controller.is_some() {
                            continue;
                        }
                    }
                }
                let Some(mut l) = lamp else { continue };
                if let (None, Some(t)) = (gone, l.gone) {
                    // It goes on from where it had dimmed to.
                    l.since = tick.saturating_sub(HANDOVER.saturating_sub(tick.saturating_sub(t))).max(1);
                }
                l.gone = gone.map(|t| l.gone.unwrap_or(t));
                next.push(l);
            }
        };
        for r in &live.cells {
            let content = w.content(r.cell)?;
            for &tree in &content.trees {
                if live.absent.binary_search(&content.entities[tree.0].id).is_err() {
                    add(&content, tree, r.since, None);
                }
            }
        }
        for id in &live.visitors {
            let Some(cell) = w.home(id) else { continue };
            let content = w.content(cell)?;
            if let Some(&tree) = content.trees.iter().find(|t| content.entities[t.0].id == *id) {
                add(&content, tree, 1, None);
            }
        }
        for &(cell, since) in left.iter().filter(|v| w.cached(v.0)) {
            let content = w.content(cell)?;
            for &tree in &content.trees {
                let c = &content.entities[tree.0].components;
                if c.driver.is_none() && c.body.as_ref().is_none_or(|b| b.kind == world::physics::BodyKind::Static) {
                    add(&content, tree, 0, Some(since));
                }
            }
        }
        // An actor that parked, wherever it stood.
        for (_, mut l) in old {
            if l.last.is_some_and(|v| v.color_watts[3] > 0.) {
                l.gone.get_or_insert(tick);
                next.push(l);
            }
        }
        next.sort_by(|a, b| a.id.cmp(&b.id));
        self.lamps = next;
        self.key = (region.key.clone(), left);
        Ok(shift)
    }
    /// Add this frame's lamps to the list. When there are more than it holds,
    /// the nearest to a camera stay, and the last of them dim towards the
    /// distance of the first one that is left out, so none appears at once.
    pub(super) fn sample(&mut self, state: &State, alpha: f32, far: impl Fn(Vec3) -> f32, out: &mut Vec<Radiance>) {
        let Some(world) = &self.world else { return };
        let size = world.size();
        let origin = self.origin;
        let frame = |c: Cell| Vec3::from_array(offset(c, origin, size).map(|v| v as f32));
        let now = state.tick as f32 - 1. + alpha;
        let mut lit = vec![];
        for (i, l) in self.lamps.iter_mut().enumerate() {
            let lamp = match l.gone {
                Some(t) => {
                    let rest = || (l.controller.is_none()).then(|| l.at(&l.light, Mat4::from_translation(frame(l.home)) * l.rest));
                    l.last.or_else(rest).map(|mut v| {
                        v.color_watts[3] *= 1. - handover(t, now);
                        v
                    })
                }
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
            if let Some(v) = lamp {
                lit.push((i, v));
            }
        }
        if lit.len() > self.room {
            let mut order = lit.into_iter().map(|(i, v)| (far(Vec3::from_slice(&v.pos_radius[..3])), i, v)).collect::<Vec<_>>();
            order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let end = order[self.room].0;
            order.truncate(self.room);
            lit = order
                .into_iter()
                .map(|(d, i, mut v)| {
                    v.color_watts[3] *= ((end - d) / (end * EDGE).max(1e-3)).clamp(0., 1.);
                    (i, v)
                })
                .collect();
        }
        let mut used = vec![false; self.room];
        let kept = lit.iter().map(|v| v.0).collect::<HashSet<_>>();
        for (i, l) in self.lamps.iter_mut().enumerate() {
            l.row = l.row.filter(|_| kept.contains(&i));
            if let Some(row) = l.row {
                used[row] = true;
            }
        }
        let mut free = (0..self.room).filter(|&r| !used[r]).collect::<Vec<_>>().into_iter();
        for (i, _) in &lit {
            let l = &mut self.lamps[*i];
            l.row = l.row.or_else(|| free.next());
        }
        self.rows = self.lamps.iter().filter_map(|l| l.row).max().map_or(0, |r| r + 1);
        let base = out.len();
        out.resize(base + self.rows, Radiance::default());
        for (i, v) in lit {
            if let Some(row) = self.lamps[i].row {
                out[base + row] = v;
            }
        }
    }
    pub(super) fn shadows(&self) -> impl Iterator<Item = (&str, Shadow)> {
        self.listed().into_iter().map(|v| v.map_or(("", Shadow::None), |(id, l, _)| (id, l.shadow.unwrap_or_default())))
    }
    /// Lamps of the live cells, and those that found no room.
    pub(super) fn report(&self) -> Value {
        json!({"lamps":self.lamps.len(),"room":self.room,"withoutRoom":self.lamps.iter().filter(|l|l.row.is_none()).count()})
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
        p.game.play = Some(serde_json::from_value(json!({"state":{},"physics":{"gravity":[0,0,0]},"levels":{
            "version":1,"initial":"start","shared":["camera","hero","moon"],"references":["hero","lantern"],"scenes":{"start":{}},
            "cells":{"size":32,"origins":{"start":[0,0,0]},"focus":"hero",
                "stream":{"extent":{"min":[-20,0,-4],"max":[20,0,4]},"assign":true,
                    "budget":{"maxLive":25,"loadsPerTick":4,"maxEntities":4096,"maxParked":32},
                    "stamps":[{"id":"post","prefab":"post","count":count,"seed":4,"margin":2,"lift":3}]}}}}))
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
        lamps.sync(run).unwrap();
        let eye = Vec3::from_array(run.state.presentation("hero", 1.).unwrap().translation);
        let rows = lamps.sample(&Manifest::default(), &run.state, 1., |p| p.distance(eye), None).to_vec();
        assert!(rows.len() <= crate::lighting::clusters::MAX_LAMPS - 8);
        let frame = Vec3::from_array(run.frame_shift());
        let report = lamps.report();
        report.as_array().unwrap().iter().map(|v| {
            let i = v["index"].as_u64().unwrap() as usize;
            (v["id"].as_str().unwrap().into(), (i, Vec3::from_slice(&rows[i].pos_radius[..3]) - frame, rows[i].color_watts[3]))
        }).collect()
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

    #[test]
    fn a_full_list_keeps_the_nearest_lamps_and_dims_the_last() {
        let (shell, mut run) = town(40);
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
        let shadows = lamps.cell_shadows().filter(|v| v.1 == Shadow::Map).count();
        assert_eq!(shadows, last.len() - 1 - usize::from(last.contains_key("lantern")));
    }
}
