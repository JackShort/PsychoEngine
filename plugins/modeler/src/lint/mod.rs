//! `scene.lint`: faults of a whole scene that its pictures hide.
mod baseline;
mod gather;
mod look;
mod more;
mod pictures;
#[cfg(test)]
mod tests;

use crate::{
    kernel::{lint::PAIRS, preview},
    pictures::keep,
};
use anyhow::{Context, Result, bail, ensure};
use baseline::{Baseline, Kept, Who};
use engine::{
    error::Args,
    project, runner,
    store::{self, Db, Session},
};
use gather::{Scene, gather};
use glam::DVec3;
use look::{Ask, Moments, World, look};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use world::{
    Landform, Project, Run,
    geometry::AuthoredSpace,
    physics::{PhysicsQuery, QueryFilter},
    visual::placement,
};

/// In the order in which they matter to a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Moving,
    Inside,
    Floats,
    Buried,
    Flicker,
    Hidden,
    /// A lamp whose light goes nowhere.
    Dark,
    Texture,
    Near,
    Built,
    Collider,
    Coarse,
}
impl Kind {
    pub const ALL: [Self; 12] = [Self::Moving, Self::Inside, Self::Floats, Self::Buried, Self::Flicker, Self::Hidden, Self::Dark, Self::Texture, Self::Near, Self::Built, Self::Collider, Self::Coarse];
    pub fn name(self) -> &'static str {
        match self {
            Self::Moving => "moving",
            Self::Inside => "inside",
            Self::Floats => "floats",
            Self::Buried => "buried",
            Self::Flicker => "flicker",
            Self::Hidden => "hidden",
            Self::Dark => "dark",
            Self::Texture => "texture",
            Self::Near => "near",
            Self::Built => "built",
            Self::Collider => "collider",
            Self::Coarse => "coarse",
        }
    }
    /// Worth a look, but often meant.
    fn info(self) -> bool {
        matches!(self, Self::Built | Self::Near | Self::Collider | Self::Coarse)
    }
    fn find(name: &str) -> Result<Self> {
        let names = || Self::ALL.map(Self::name).join(", ");
        Self::ALL.into_iter().find(|k| k.name() == name).with_context(|| format!("There is no kind `{name}`. There are {}.", names()))
    }
}

/// Square centimetres for `flicker`, millimetres for all others.
#[derive(Clone, Debug)]
pub struct Finding {
    pub kind: Kind,
    /// The one to change comes first.
    pub who: Vec<Who>,
    pub mm: f64,
    pub at: [f64; 3],
    /// From where to where it lasts, and when it is worst.
    pub ticks: Option<[u32; 2]>,
    pub worst: Option<u32>,
    pub message: String,
    pub hint: String,
}
impl Finding {
    fn json(&self) -> Value {
        let round = |x: f64, by: f64| (x * by).round() / by;
        let mut out = json!({
            "severity": if self.kind.info() { "info" } else { "warning" },
            "kind": self.kind.name(),
            "target": self.who[0].id,
            "message": self.message,
            "hint": self.hint,
            "at": self.at.map(|x| round(x, 1e3)),
        });
        out[if self.kind == Kind::Flicker { "cm2" } else { "mm" }] = json!(round(self.mm, 10.));
        if let Some(other) = self.who.get(1) {
            out["with"] = json!(other.id);
        }
        if let Some(ticks) = self.ticks {
            out["ticks"] = json!(ticks);
            out["worstAt"] = json!(self.worst);
        }
        out
    }
}

/// Findings in one answer, and the most ticks that a run is asked for.
const SHOWN: usize = 20;
const TICKS: usize = 600;

pub fn lint(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let (rev, run) = match a.opt("run") {
        Some(id) => {
            let (rev, run) = runner::read_only_take(db, s, id)?;
            (rev, Some(run))
        }
        None => (runner::resolve(db, s, a)?, None),
    };
    ensure!(run.is_some() || a.get("ticks").is_none(), "`ticks` needs a `run`: start one with run.start, move it with run.step and give its ID.");
    let p = store::read(&db.sql, &rev)?;
    // One level at a time, since several may lie at the same place.
    let p = engine::levels::scope(&p, a)?.into_owned();
    let ask = ask(a, run.is_some())?;
    let limit = a.get("limit").and_then(Value::as_u64).map_or(SHOWN, |n| n.clamp(1, 200) as usize);
    let mut scene = gather(&db.root, &p, run.is_some())?;
    let moments = match run {
        Some(run) => moments(&mut scene, run, a)?,
        None => Moments::default(),
    };
    let (mut found, given_up) = with_world(&p, ask.kinds.contains(&Kind::Collider), |world| look(&scene, &moments, &ask, world))?;
    let mut out = json!({"revision":rev,"things":scene.things.len()});
    // What is fixed in each other is counted and shown when somebody asks.
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    found.iter().for_each(|f| *counts.entry(f.kind.name()).or_default() += 1);
    let listed = |k: Kind| k != Kind::Built || a.get("kinds").is_some_and(Value::is_array);
    found.retain(|f| listed(f.kind));
    out["counts"] = json!(counts);
    let kinds: Vec<String> = ask.kinds.iter().filter(|k| listed(**k)).map(|k| k.name().to_owned()).collect();
    if let Some(name) = a.opt("against") {
        against(db, name, &p, &mut found, &kinds, &mut out)?;
    }
    out["ok"] = json!(found.iter().all(|f| f.kind.info()));
    out["issues"] = json!(found.iter().take(limit).map(Finding::json).collect::<Vec<_>>());
    let mut notes = vec![];
    if found.len() > limit {
        notes.push(format!("{} more. Ask for one kind with `kinds`, or for more with `limit`.", found.len() - limit));
    }
    if let Some(n) = counts.get("built").filter(|_| a.get("kinds").is_none()) {
        notes.push(format!("{n} pairs of fixed things stand in each other, which is mostly how things are built. `kinds: [\"built\"]` lists them, the deepest first."));
    }
    if !given_up.is_empty() {
        notes.push(format!("{} pairs were given up: over {PAIRS} pairs of their triangles lie at the same place. Simpler models, or model.levels, would let them be measured.", given_up.len()));
        out["givenUp"] = json!(given_up.iter().take(SHOWN).collect::<Vec<_>>());
    }
    out["notes"] = json!(notes);
    if !scene.left.is_empty() {
        out["left"] = gather::told(&scene.left);
    }
    if let Some(name) = a.opt("save") {
        let kept = Baseline { revision: rev.clone(), kinds, findings: baseline::keep(&found) };
        project::save_json(file(db, name)?, &kept)?;
        out["saved"] = json!({"name":name,"findings":kept.findings.len()});
    }
    if a.get("pictures").is_some_and(|v| v.as_bool() != Some(false)) {
        draw(db, s, &scene, &moments, &found, a, &mut out)?;
    }
    Ok(out)
}

/// The terrain and the colliders of a project, to stand on.
fn with_world<T>(p: &Project, hulls: bool, work: impl FnOnce(&World) -> T) -> Result<T> {
    let terrain = p.game.terrain();
    let space = AuthoredSpace::new(p).map_err(anyhow::Error::msg)?;
    let index = space.physics.query_index();
    let ground = |x: f64, z: f64| Some(f64::from(terrain.height(x as f32, z as f32))).filter(|_| terrain.form != Landform::Void);
    let floor = |p: DVec3, below: f64| {
        let filter = QueryFilter { limit: 1, ..QueryFilter::default() };
        // The top of a wall is nothing to stand on.
        [[0., 0.], [0.25, 0.], [-0.25, 0.], [0., 0.25], [0., -0.25]].into_iter().all(|[x, z]| {
            let origin = (p + DVec3::new(x, 0., z)).as_vec3().to_array();
            let ray = PhysicsQuery::Ray { origin, direction: [0., -1., 0.], distance: below as f32, filter: filter.clone() };
            index.query(terrain, &ray).is_ok_and(|hits| !hits.is_empty())
        })
    };
    let hulls = if hulls { more::hulls(p, &space.physics) } else { vec![] };
    Ok(work(&World { ground: &ground, floor: &floor, hulls }))
}

fn ask(a: &Value, runs: bool) -> Result<Ask> {
    let mut kinds: BTreeSet<Kind> = match a.get("kinds") {
        Some(list) => {
            let list = list.as_array().context("`kinds` is a list, such as [\"moving\", \"floats\"]")?;
            list.iter().map(|k| Kind::find(k.as_str().unwrap_or_default())).collect::<Result<_>>()?
        }
        None => Kind::ALL.into_iter().filter(|k| !matches!(k, Kind::Near | Kind::Collider | Kind::Coarse)).collect(),
    };
    let near = match a.get("near") {
        Some(v) => {
            let mm = v.as_f64().filter(|mm| (0.1..=1000.).contains(mm)).context("`near` is a gap in millimetres, 0.1 to 1000")?;
            ensure!(runs, "`near` looks at things that move, so it needs a `run`.");
            kinds.insert(Kind::Near);
            Some(mm / 1e3)
        }
        None => None,
    };
    ensure!(near.is_some() || !kinds.contains(&Kind::Near), "Give the gap in millimetres as `near`.");
    ensure!(runs || a.get("kinds").is_none() || !kinds.contains(&Kind::Moving), "`moving` needs a `run`.");
    let mut allow = vec![];
    for pair in a.get("allow").and_then(Value::as_array).into_iter().flatten() {
        let names: Vec<&str> = pair.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let [x, y] = names[..] else { bail!("`allow` is a list of pairs of names, such as [[\"nozzle\", \"hearth\"], [\"rope*\", \"*\"]]") };
        allow.push([x.to_owned(), y.to_owned()]);
    }
    Ok(Ask { kinds, allow, near, count: a.get("kinds").is_none(), most: PAIRS })
}

/// Where the run has everything at each of the ticks.
fn moments(scene: &mut Scene, mut run: Run, a: &Value) -> Result<Moments> {
    let last = run.horizon;
    let list: Vec<u32> = a.get("ticks").and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.as_u64()?.try_into().ok()).collect();
    let [from, to, step] = match list[..] {
        [] => [0, last, (last / 60).max(1)],
        [from, to] => [from, to, 1],
        [from, to, step] => [from, to, step],
        _ => bail!("`ticks` is [from, to] or [from, to, step]"),
    };
    ensure!(from <= to && step > 0, "`ticks` runs from a tick to a later one: [{from}, {to}, {step}]");
    ensure!(to <= last, "The run has {last} ticks. Move it on with run.step first.");
    let ticks: Vec<u32> = (from..=to).step_by(step as usize).collect();
    ensure!(ticks.len() <= TICKS, "{} ticks are too many at once, {TICKS} is the most. Give a larger step.", ticks.len());
    let mut places: BTreeMap<usize, Vec<Option<glam::DAffine3>>> = BTreeMap::new();
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    let mut stretched: BTreeSet<usize> = BTreeSet::new();
    for &tick in &ticks {
        run.seek(tick).map_err(anyhow::Error::msg)?;
        for (i, t) in scene.things.iter().enumerate() {
            let Some((controller, relative)) = &t.anchor else { continue };
            let pose = run.state.presentation(controller, 1.);
            seen.extend(pose.is_some().then_some(i));
            let shown = pose.filter(|p| p.visible).map(|pose| {
                let (place, size) = gather::split(placement::driven(&pose, *relative));
                if !size.abs_diff_eq(t.size, 2e-3) {
                    stretched.insert(i);
                }
                place
            });
            places.entry(i).or_default().push(shown);
        }
    }
    // The run knows nothing of these: they stay where the scene has them.
    places.retain(|i, _| seen.contains(i));
    for &i in &stretched {
        places.insert(i, vec![None; ticks.len()]);
        scene.left.push((scene.things[i].id.clone(), "its size changes while the game runs".into()));
    }
    // What stood still belongs to the scene at rest, where it now stands.
    for (&i, list) in &places {
        if let Some(Some(p)) = list.first() {
            scene.things[i].placed.place = *p;
        }
    }
    Ok(Moments { ticks, places })
}

fn file(db: &Db, name: &str) -> Result<std::path::PathBuf> {
    let fits = (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
    ensure!(fits, "A baseline's name has letters, digits, `-` and `_`, 64 at most: `{name}`");
    project::local(&db.root, &format!(".engine/lint/{name}.json"))
}
/// Leave only what is new or worse than under that name.
fn against(db: &Db, name: &str, p: &Project, found: &mut Vec<Finding>, kinds: &[String], out: &mut Value) -> Result<()> {
    let path = file(db, name)?;
    ensure!(path.exists(), "Nothing was saved as `{name}`. Save the findings of an earlier revision with save: \"{name}\".");
    let old: Baseline = project::json_file(&path)?;
    let here: BTreeSet<&str> = p.scene.entities.iter().map(|e| e.id.as_str()).collect();
    let change = baseline::compare(&old, found, kinds, &here);
    let few = |list: &[Kept]| list.iter().take(SHOWN).map(|k| json!({"kind":k.kind,"between":k.who.iter().map(|w| &w.id).collect::<Vec<_>>(),"mm":(k.mm * 10.).round() / 10.})).collect::<Vec<_>>();
    out["against"] = json!({
        "name": name, "revision": old.revision, "new": change.new.len(), "worse": change.worse.len(), "same": change.same,
        "solved": change.solved.len(), "gone": change.gone.len(), "solvedList": few(&change.solved),
    });
    let unknown: Vec<&String> = kinds.iter().filter(|k| !old.kinds.contains(k)).collect();
    if !unknown.is_empty() {
        out["against"]["notLookedForThen"] = json!(unknown);
    }
    let was: BTreeMap<usize, f64> = change.worse.iter().copied().collect();
    let mut i = 0;
    found.retain_mut(|f| {
        let k = i;
        i += 1;
        if let Some(mm) = was.get(&k) {
            f.message = format!("{} It was {:.1} before.", f.message, mm);
        }
        was.contains_key(&k) || change.new.contains(&k)
    });
    Ok(())
}

/// The worst ones side by side, on one sheet.
fn draw(db: &Db, s: &Session, scene: &Scene, moments: &Moments, found: &[Finding], a: &Value, out: &mut Value) -> Result<()> {
    let most = a["pictures"].as_u64().unwrap_or(6).clamp(1, 12) as usize;
    let mut tiles = vec![];
    for (n, f) in found.iter().filter(|f| f.who.len() == 2).take(most).enumerate() {
        let find = |w: &Who| scene.things.iter().position(|t| t.id == w.id);
        let (Some(i), Some(j)) = (find(&f.who[0]), find(&f.who[1])) else { continue };
        // As they stand at the tick of the finding.
        let k = f.ticks.map(|_| moments.ticks.iter().position(|t| Some(*t) == f.worst).unwrap_or(0));
        let place = |i: usize| k.and_then(|k| moments.places.get(&i)?[k]).unwrap_or(scene.things[i].placed.place);
        let spot = pictures::Spot {
            shapes: [i, j].map(|i| (scene.things[i].placed.shape.as_ref(), place(i))),
            at: f.at.into(),
            depth: if f.kind == Kind::Flicker { 0. } else { f.mm / 1e3 },
            label: format!("{} {} x {}", n + 1, f.who[0].id, f.who[1].id),
        };
        tiles.push(pictures::draw(&spot, 420).map_err(|e| anyhow::anyhow!("{e:#}"))?);
    }
    if !tiles.is_empty() {
        let columns = if tiles.len() > 3 { 2 } else { 1 };
        let about = json!({"lint":found.len(),"pictures":tiles.len()});
        keep(db, s, &preview::grid(&tiles, columns), about, out)?;
    }
    Ok(())
}
