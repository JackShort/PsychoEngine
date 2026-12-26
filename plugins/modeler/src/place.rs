//! Put a built model in a scene so that its joints work. Parts that cannot
//! move against each other become one rigid body. Every body draws its own
//! pieces of the same asset, so one build moves, swings and rolls without
//! being split into files.
//!
//! Placing again changes what the recipe changed and keeps what somebody set
//! in the scene. `draft` says what a recipe gives, `past` what it gave before,
//! and `keep` compares both with the scene.
mod draft;
mod figure;
mod floor;
mod keep;
mod level;
mod clearing;
mod links;
pub mod past;
mod pieces;
mod pose;
mod screw;
mod shapes;
mod shine;
mod sight;
mod stand;
mod ties;
mod weight;

pub use draft::Source;
pub use keep::{alike, forget, keep, tell};
pub use links::level as unlink;
pub use past::{Old, joints, read};
pub use pieces::{condense, owners, pieces};
pub use shine::mirrored;
pub use stand::{Stand, stand};
pub use crate::kernel::weight::density;
#[cfg(test)]
pub use crate::kernel::weight::known;

use super::{
    drive,
    drive::{garage, slope},
    graft::unknown,
    record::{Record, tidy},
    stored_at,
};
use anyhow::{Context, Result, ensure};
use draft::{Draft, Way, draft};
use engine::{
    error::{self, Args},
    store::{Db, Session},
};
use glam::{DAffine3, DQuat, DVec3};
use crate::kernel::model::Model;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use world::{Asset, Entity, Project};

/// Bits in `Visual.sectionMask`.
pub const SECTIONS: usize = crate::kernel::check::PIECES;
struct Group {
    /// The part that carries the joint, or the first fixed one.
    lead: usize,
    parts: Vec<usize>,
}
/// Parts joined without a joint form one body.
fn groups(model: &Model) -> (Vec<Group>, Vec<usize>) {
    let of = model.bodies();
    let mut out: Vec<Group> = vec![];
    for (i, &g) in of.iter().enumerate() {
        if g == out.len() {
            out.push(Group { lead: i, parts: vec![] });
        }
        out[g].parts.push(i);
    }
    (out, of)
}

/// Where and how to stand the model.
struct Request {
    name: String,
    at: Option<[f32; 3]>,
    turn: Option<f64>,
    /// None lets the model decide: a figure with bones stands as a character,
    /// anything else is fixed.
    fixed: Option<bool>,
    /// A clip to play, or false for none. None plays the first.
    clip: Option<Value>,
    /// Roll on the engine's wheels. None stays what it was.
    drive: Option<bool>,
    /// Settings of the car's `tune` that come with it.
    tune: serde_json::Map<String, Value>,
}
fn request(id: &str, a: &Value) -> Result<Request> {
    const FIELDS: &[&str] = &["as", "at", "turn", "fixed", "clip", "drive"];
    if let Some(k) = a.as_object().context("place must be an object")?.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(super::explain(unknown("place_field", k, FIELDS)));
    }
    let at = a.get("at").map(|v| serde_json::from_value(v.clone())).transpose().context("place.at must be [x, y, z] in metres")?;
    let turn = a.get("turn").map(|v| v.as_f64().context("place.turn must be degrees about the vertical axis")).transpose()?;
    Ok(Request {
        name: error::id(a.opt("as").unwrap_or(id))?.to_owned(),
        at,
        turn,
        fixed: a.get("fixed").map(|v| v.as_bool().context("place.fixed must be true or false")).transpose()?,
        clip: a.get("clip").filter(|v| **v != json!(true)).cloned(),
        drive: a.get("drive").map(|v| v.as_bool().or(v.is_object().then_some(true)).context("place.drive must be true, false or settings such as {\"bounce\": 4, \"top\": 5}")).transpose()?,
        tune: garage::tune(a.get("drive"))?,
    })
}

pub struct Placed {
    /// Edits for `scene.patch` that put it in the project.
    pub ops: Vec<Value>,
    pub joints: Vec<Value>,
    /// A short table for the caller.
    pub bodies: Value,
    pub notices: Vec<String>,
    /// How to drive it, for a model on wheels.
    pub drives: Option<Value>,
    /// For a model with screws: a game script that links them.
    pub script: Option<String>,
    /// The reflection probe that `ops` give the scene.
    pub probe: Option<String>,
}

/// The clip to play, by name. One that plays goes on, and a model that was
/// told to stay still does. `now` is what the scene has, if it is there, and
/// whether the model had clips then.
fn playing(model: &Model, want: &Request, bodies: usize, now: Option<(Option<&String>, bool)>, notices: &mut Vec<String>) -> Result<Option<String>> {
    let names: Vec<&str> = model.clips.iter().map(|c| c.name.as_str()).collect();
    match &want.clip {
        Some(Value::Bool(false)) => Ok(None),
        // Joints move these parts, and a clip would move them a second time.
        Some(_) if bodies > 1 => error::fault(
            "clip_needs_one_body",
            "The joints of this model move its parts, so it cannot play a clip as well.",
            json!({"fix":"Leave out clip and drive the joints from a script, or place the model by hand with a Visual that has the clip."}),
        ),
        Some(Value::String(name)) => match model.clips.iter().find(|c| c.name == *name) {
            Some(c) => Ok(Some(c.name.clone())),
            None => Err(super::explain(unknown("clip", name, &names))),
        },
        Some(_) => anyhow::bail!("place.clip must be the name of a clip, or false"),
        None => {
            let Some(first) = names.first().filter(|_| bodies == 1).map(|n| (*n).to_owned()) else { return Ok(None) };
            match now {
                Some((None, true)) => {
                    notices.push(format!("`{}` plays no clip, as before. `clip: \"{first}\"` starts one.", want.name));
                    Ok(None)
                }
                Some((Some(old), _)) if names.contains(&old.as_str()) => Ok(Some(old.clone())),
                Some((Some(old), _)) => {
                    notices.push(format!("`{}` played `{old}`, which the model no longer has. It plays `{first}` now.", want.name));
                    Ok(Some(first))
                }
                _ => Ok(Some(first)),
            }
        }
    }
}

/// How the model is to stand, from what was asked, how it stands and what it is.
fn choose(p: &Project, want: &Request, model: &Model, before: Option<&Stand>, olds: &[Old], notices: &mut Vec<String>) -> Result<Way> {
    let bodies = groups(model).0.len();
    let scale = before.map_or(DVec3::ONE, |b| b.scale);
    let now = before.map(|b| past::way(b.entity, model, scale));
    let drives = want.drive.unwrap_or_else(|| want.fixed != Some(true) && now.as_ref().is_some_and(|w| w.drives));
    let had_bones = olds.first().is_none_or(|o| o.bones);
    // It stays what it is. Without bones until now, it had no choice.
    let figure = want.fixed.is_none() && bodies == 1 && figure::capsule(model).is_some() && now.as_ref().is_none_or(|w| w.figure || w.fixed && !had_bones);
    // Only the base tells whether the model stands or falls.
    let same = now.as_ref().filter(|w| w.drives == drives && p.by_id(&want.name).is_some());
    let fixed = want.fixed.unwrap_or_else(|| same.map_or(!drives, |w| w.fixed));
    ensure!(!(fixed && drives), "a model that drives cannot be fixed. Leave out fixed");
    ensure!(!drives || scale == DVec3::ONE, "`{}` has a scale in the scene, and a model that drives needs its true size. Set its scale to 1 and make the recipe larger or smaller", want.name);
    let set = before.and_then(|b| garage::bounce(b.entity, "tune"));
    let bounce = want.tune.get("bounce").and_then(Value::as_f64).or(set).unwrap_or(drive::BOUNCE);
    let had_clips = olds.first().map_or(!model.clips.is_empty(), |o| o.clips);
    let shown = before.and_then(|b| b.entity.components.visual.as_ref()).map(|v| (v.clip.as_ref(), had_clips));
    Ok(Way { drives, fixed, figure, clip: playing(model, want, bodies, shown, notices)?, scale, bounce })
}
/// Every name that the model needs must be free, or already show this model.
fn vacant(p: &Project, id: &str, name: &str, needs: &[&str]) -> Result<()> {
    let other = |e: &&Entity| !stand::shows(e, id) && !stand::slides(p, e, id);
    let Some(e) = needs.iter().find_map(|k| p.by_id(k).filter(other)) else { return Ok(()) };
    let clear = |n: &String| !p.scene.entities.iter().any(|e| e.id == *n || stand::within(&e.id, n));
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('_');
    let free = (1..).map(|i| format!("{stem}_{i}")).find(clear).unwrap_or_default();
    error::fault(
        "name_taken",
        &format!("The scene has another `{}`, which does not show the model `{id}`. Placing would replace it.", e.id),
        json!({"entity":e.id,"free":free,"fix":format!("place: {{\"as\": \"{free}\"}}, or rename or remove `{}` first.", e.id)}),
    )
}

/// Place a model in the scene `p`, which is what the revision `rev` has.
#[allow(clippy::too_many_arguments)]
pub fn place(db: &Db, s: &Session, rev: &str, p: &Project, id: &str, record: &Record, model: &Model, asset: &Asset, bytes: &[u8], a: &Value) -> Result<Placed> {
    let olds = read(db, s, rev, p, id, &request(id, a)?.name)?;
    let mut out = over(&olds, p, &Source { id, record, model, owners: owners(model, asset, bytes)? }, a)?;
    out.notices.extend(others(p, id, &request(id, a)?.name, |old| old.same_bodies(record), stored_at(db, id, rev).ok()));
    Ok(out)
}
/// Another copy in the scene keeps the bodies of the version before.
fn others(p: &Project, id: &str, name: &str, same: impl Fn(&Record) -> bool, before: Option<Record>) -> Option<String> {
    before.filter(|old| !same(old))?;
    let of = |e: &Entity| (e.components.body.is_some() && stand::shows(e, id) && e.id != name && !stand::within(&e.id, name)).then(|| e.id.split('.').next().unwrap_or(&e.id).to_owned());
    let all: BTreeSet<String> = p.scene.entities.iter().filter_map(of).collect();
    let first = all.first()?;
    let named: Vec<String> = all.iter().map(|n| format!("`{n}`")).collect();
    Some(format!("{} in the scene still has the old colliders and joints of this model. Refresh with place: {{\"as\": \"{first}\"}}.", named.join(", ")))
}
/// The same over drafts that may have written what the scene has.
pub fn over(olds: &[Old], p: &Project, source: &Source, a: &Value) -> Result<Placed> {
    let (id, model) = (source.id, source.model);
    let want = request(id, a)?;
    let mut notices = vec![];
    let before = stand(p, id, &want.name);
    if let Some(b) = &before {
        vacant(p, id, &want.name, &[&b.entity.id])?;
    }
    let way = choose(p, &want, model, before.as_ref(), olds, &mut notices)?;
    let masses = past::masses(p, olds);
    let new = draft(source, &want.name, &way, &masses)?;
    vacant(p, id, &want.name, &new.made.iter().map(|m| m.key.as_str()).collect::<Vec<_>>())?;
    notices.extend(new.notices.iter().cloned());
    // Also for a body that something else put there under its name.
    let guess = [Old::guess(&new, model, p)?];
    let olds = if olds.is_empty() && before.is_some() {
        notices.push(format!("The history does not tell what was set by hand on `{}`, so it has the recipe's weight, shapes and joints now.", want.name));
        &guess[..]
    } else {
        olds
    };

    // Keep an existing placement where it stands, as large as it is.
    let mut at = want.at.or(before.as_ref().map(|b| b.at.as_vec3().to_array())).unwrap_or_default();
    let mut rotation = want.turn.map(|t| DQuat::from_rotation_y(t.to_radians())).or(before.as_ref().map(|b| b.turn)).unwrap_or_default();
    let terrain = level::Level::of(p, before.as_ref().map_or(&want.name, |b| &b.entity.id));
    let ground = f64::from(terrain.height(at[0], at[2]));
    let floors = terrain.floors(p, at[0], at[2]);
    let settles = before.is_none() || want.at.is_some();
    if settles && let Some(top) = floors.last() {
        at[1] += top;
        if floors.len() > 1 {
            let lower = floors.iter().rev().skip(1).map(|y| format!("{:.2}", y - top)).collect::<Vec<_>>().join(" or ");
            notices.push(format!("The terrain has {} floors above each other here, and `{}` stands on the highest. For a lower one, give {lower} as the height in `at`.", floors.len(), want.name));
        }
    }
    let near = |floors: &[f32], y: f32| floors.iter().copied().min_by(|a, b| (a - y).abs().total_cmp(&(b - y).abs()));
    let level = near(&floors, at[1]).unwrap_or(0.);
    // A car that is put somewhere stands on its wheels there, also on a hill.
    if way.drives && (settles || want.turn.is_some()) {
        let heading = slope::heading(rotation);
        let under = |spot: DVec3| {
            let spot = heading * spot;
            let (x, z) = (at[0] + spot.x as f32, at[2] + spot.z as f32);
            let step = near(&terrain.floors(p, x, z), level).unwrap_or(level) - level;
            f64::from(terrain.height(x, z)) - ground + f64::from(step)
        };
        let (lean, up) = slope::lean(&new.wheels, under);
        rotation = heading * lean;
        if settles {
            at[1] += up as f32;
        }
    }
    if !terrain.empty() && floors.is_empty() {
        notices.extend(floor::notice(&want.name, model, floor::stood(at, rotation, way.scale)));
    }
    let spot = DVec3::from(at.map(f64::from)) + DVec3::Y * ground;
    let spots = pose::Spots::new(p, olds, &new, &terrain, DAffine3::from_rotation_translation(rotation, spot), way.scale);

    let low = !terrain.empty() && !terrain.streamed() && floors.is_empty() && at[1].abs() < 0.3;
    let cleared = clearing::change(new.clearing.as_ref(), before.as_ref().map(|b| b.entity), olds, low, settles);

    // Wheels come after the body that they hang on.
    let (mut ops, mut riders) = (vec![], vec![]);
    for m in &new.made {
        let e = p.by_id(&m.key);
        if e.is_none() && olds.iter().any(|o| o.find(&m.key).is_some()) {
            notices.push(format!("`{}` was gone from the scene and is back, because the model has it.", m.key));
        }
        let mut parts = vec![("Transform", spots.transform(m, e, &want.name))];
        for (component, value, has, spell) in [
            ("Body", &m.body, e.and_then(|e| e.components.body.as_ref()).map(|b| json!(b)), past::body as fn(&Value) -> Result<Value>),
            ("Visual", &m.visual, e.and_then(|e| e.components.visual.as_ref()).map(|v| json!(v)), past::visual),
        ] {
            let Some(value) = value else { continue };
            let Some(has) = has else {
                parts.push((component, value.clone()));
                continue;
            };
            let of = |all: &'_ [Old]| -> Vec<Value> { all.iter().filter_map(|o| if component == "Body" { o.find(&m.key)?.body.clone() } else { o.find(&m.key)?.visual.clone() }).collect() };
            let old = Some(of(olds)).filter(|o| !o.is_empty()).unwrap_or_else(|| of(&guess));
            let mut kept = vec![];
            let mut now = keep(&has, &old.iter().collect::<Vec<_>>(), &spell(value)?, &mut kept);
            if component == "Body" && m.key == want.name && want.fixed.is_some() {
                // Asked for in this very call.
                now["kind"] = value["kind"].clone();
                kept.retain(|k| k.what != "kind");
            }
            notices.extend(tell(&m.key, &kept, value));
            parts.push((component, now));
        }
        if let Some(up) = &m.rides {
            riders.extend(ride(e, &m.key, up, &parts));
            continue;
        }
        // It may have been a wheel that drives, or a part that reached.
        let rode = |e: &&Entity| e.parent.as_deref() == Some(&want.name) || e.components.body.is_none() && e.parent.as_ref().is_some_and(|up| stand::within(up, &want.name));
        if let Some(e) = e.filter(rode) {
            ops.push(json!({"op":"reparent","entity":m.key}));
            if e.components.driver == Some(Default::default()) {
                ops.push(json!({"op":"component.remove","entity":m.key,"component":"Driver"}));
            }
        }
        ops.extend(put(p, &m.key, &parts));
    }
    ops.extend(riders);
    match cleared {
        Some(Some(value)) => {
            ops.push(json!({"op":"component.set","entity":want.name,"component":"Clearing","value":value}));
            if p.game.environment.vegetation > 0. && before.as_ref().is_none_or(|b| b.entity.components.clearing.is_none()) {
                notices.push(format!("Grass of the ground stays out of the floor of `{}`, because it has a `Clearing` there now. The component moves with it, and its `areas` can be changed.", want.name));
            }
        }
        Some(None) => ops.push(json!({"op":"component.remove","entity":want.name,"component":"Clearing"})),
        None => {}
    }

    let bodies: BTreeSet<String> = new.made.iter().map(|m| m.key.clone()).collect();
    let stale = stand::stale(p, id, &want.name, &bodies);
    ops.extend(stand::clear(p, &stale, &mut notices));
    let gone = |id: &str| stale.iter().any(|s| s == id);

    let mut play = p.game.play.as_ref().map(serde_json::to_value).transpose()?.unwrap_or_else(|| json!({}));
    let untouched = play.clone();
    let hangs = |id: &str| p.by_id(id).and_then(|e| e.parent.as_deref()).is_some_and(|up| up != want.name);
    let roots: BTreeSet<String> = new.made.iter().filter(|m| m.rides.is_none() && !hangs(&m.key)).map(|m| m.key.clone()).collect();
    let several = new.made.iter().filter(|m| m.rides.is_none()).count() > 1 || way.drives;
    let none = BTreeSet::new();
    terrain.enlist(&mut play, if several { &roots } else { &none }, |id| gone(id) || several && bodies.contains(id) && !roots.contains(id) && !hangs(id), &mut notices);
    let joints = ties::connect(p, olds, &new, &mut play, &gone, &mut notices)?;
    let (told, script, linked) = wheels(p, &want, model, &new, olds, &joints, &terrain, &mut play, &mut ops, &mut notices)?;
    links::link(p, &want.name, &new, &mut play, &mut ops, &mut notices)?;
    notices.extend(screw::notice(&new.screws, linked));
    if play != untouched {
        ops.push(json!({"op":"game.set","field":"play","value":play}));
    }
    // A car brings a camera that follows it.
    let pose = DAffine3::from_scale_rotation_translation(way.scale, rotation, spot);
    if let Some(ops) = sight::sight(p, model, pose).filter(|_| told.is_none()) {
        notices.push(format!("The scene's camera still stands where a new project puts it. To see `{}`, send this to `scene.patch`: {}", want.name, json!({"ops":ops})));
    }
    let mut probe = None;
    if let Some(row) = shine::shine(p, &want.name, model, spot) {
        let given = json!({"op":"game.set","field":"environment.reflectionProbes","value":[row]});
        if shine::bare(p) {
            ops.push(given);
            probe = Some(want.name.clone());
            notices.push(format!("The scene had nothing for metal to reflect, so a reflection probe `{}` now surrounds the model.", want.name));
        } else {
            notices.push(format!(
                "The scene has no reflection probe, so its metal looks flat. Send this to `scene.patch`, with the capture in open space and the box as large as the room: {given}"
            ));
        }
    }
    Ok(Placed { ops, joints, bodies: json!(new.table), notices, drives: told, script, probe })
}
/// Make an entity, or set these components on the one that has this id.
fn put(p: &Project, id: &str, components: &[(&str, Value)]) -> Vec<Value> {
    if p.by_id(id).is_some() {
        return components.iter().map(|(k, v)| json!({"op":"component.set","entity":id,"component":k,"value":v})).collect();
    }
    let all: serde_json::Map<String, Value> = components.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    vec![json!({"op":"create","id":id,"components":all})]
}
/// Make a wheel a child of the body. It has a `Driver`, because the player
/// draws a child without one in the place of its parent and with the pieces
/// of its parent.
fn ride(e: Option<&Entity>, key: &str, up: &str, parts: &[(&str, Value)]) -> Vec<Value> {
    let Some(e) = e else {
        let mut all: serde_json::Map<String, Value> = parts.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
        all.insert("Driver".into(), json!({}));
        return vec![json!({"op":"create","id":key,"parent":up,"components":all})];
    };
    let mut ops = vec![];
    if e.components.body.is_some() {
        ops.push(json!({"op":"component.remove","entity":key,"component":"Body"}));
    }
    ops.push(json!({"op":"reparent","entity":key,"parent":up}));
    ops.extend(parts.iter().map(|(k, v)| json!({"op":"component.set","entity":key,"component":k,"value":v})));
    if e.components.driver.is_none() {
        ops.push(json!({"op":"component.set","entity":key,"component":"Driver","value":{}}));
    }
    ops
}
/// Set up the driving, or take it away. Gives how to drive it, the script that
/// a model with screws needs, and whether the game has that script already.
#[allow(clippy::too_many_arguments)]
fn wheels(
    p: &Project,
    want: &Request,
    model: &Model,
    new: &Draft,
    olds: &[Old],
    joints: &[Value],
    terrain: &level::Level,
    play: &mut Value,
    ops: &mut Vec<Value>,
    notices: &mut Vec<String>,
) -> Result<(Option<Value>, Option<String>, bool)> {
    let name = want.name.as_str();
    let own = (!new.screws.is_empty()).then(|| screw::link(&new.screws, None));
    let before: Vec<_> = olds.iter().filter(|o| !o.car.is_empty()).map(|o| o.car.as_slice()).collect();
    let Some(car) = &new.car else {
        if let Some(e) = p.by_id(name) {
            let (more, lost) = garage::leave(e, &before);
            ops.extend(more);
            notices.extend(lost);
        }
        return Ok((None, own, false));
    };
    let mut car = car.clone();
    car.script["doors"] = drive::doors(model, &new.leads, joints, &|g| new.names[g].clone());
    if let Some(helm) = &new.helm {
        car.script["helm"] = helm.clone();
    }
    let camera = garage::camera(name, &car.script);
    let rules = if new.screws.is_empty() { camera } else { screw::link(&new.screws, Some(&camera)) };
    let made = garage::park(p, name, car, &want.tune, &before, &rules, play)?;
    if made.player {
        terrain.follow(play, name, notices);
    }
    ops.extend(made.ops);
    notices.extend(made.notices);
    Ok((Some(made.told), own.map(|_| rules), made.rules))
}
