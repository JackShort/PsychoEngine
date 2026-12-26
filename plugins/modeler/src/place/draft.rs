//! What a recipe makes of a placement, before anyone touches it: bodies,
//! pictures and joints in the model's own space. The same draft of an earlier
//! version of the model tells which values in a scene a person set.
use super::{
    Group, SECTIONS,
    figure::capsule,
    groups, pieces, screw,
    shapes::{closed, colliders, combine, filled, label, skin, standing, stretch, volume},
    weight::{GRAVITY, boxed, carried, centroid, doubt, hold, thick},
};
use crate::{
    drive::{self, Car, Wheel},
    record::{Record, tidy},
};
use anyhow::{Context, Result, ensure};
use glam::{DAffine3, DVec3};
use crate::kernel::{
    Solid,
    doc::{ColliderKind, JointKind, MASS},
    follow::{self, Way as Led},
    model::Model,
    reach::Reach,
    weight::{density, told},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::Shape;

/// One version of a model.
pub struct Source<'a> {
    pub id: &'a str,
    pub record: &'a Record,
    pub model: &'a Model,
    /// The part that each piece of the stored asset belongs to.
    pub owners: Vec<Option<usize>>,
}
/// How it stands in the scene.
#[derive(Clone, Debug)]
pub struct Way {
    pub drives: bool,
    /// The base does not move.
    pub fixed: bool,
    /// A character, moved by a script.
    pub figure: bool,
    pub clip: Option<String>,
    pub scale: DVec3,
    /// How often a model that drives bounces on its springs in a second.
    pub bounce: f64,
}
/// One entity.
#[derive(Clone)]
pub struct Made {
    pub key: String,
    /// Its origin in the model.
    pub from: DVec3,
    /// What carries it, and how it moves on that.
    pub up: Option<(String, JointKind, DVec3)>,
    /// Has no body of its own and is a child of one, or of another such: a
    /// wheel of a car, or a part that reaches.
    pub rides: Option<String>,
    /// For a part that reaches, where it lies between its ends.
    pub link: Option<Link>,
    pub body: Option<Value>,
    pub visual: Option<Value>,
}
/// A part that reaches from the body it is a child of to another.
#[derive(Clone)]
pub struct Link {
    pub far: String,
    /// With its two places in the space of the two bodies.
    pub reach: Reach,
}
pub struct Draft {
    pub made: Vec<Made>,
    pub joints: Vec<Value>,
    pub screws: Vec<Value>,
    /// What the script that moves parts between their ends has to know.
    pub links: Vec<Value>,
    /// Joints that lead others, and those that follow, for the script that
    /// moves them.
    pub heads: Vec<Value>,
    pub follows: Vec<Value>,
    /// Where the floor keeps plants of the ground out.
    pub clearing: Option<Value>,
    pub wheels: Vec<Wheel>,
    pub helm: Option<Value>,
    pub car: Option<Car>,
    /// A short table for the caller.
    pub table: Vec<Value>,
    pub notices: Vec<String>,
    /// First part and name of each body.
    pub leads: Vec<usize>,
    pub names: Vec<String>,
}

/// The most parts that one behavior may move in a tick, with some to spare.
const MOVES: usize = 240;

/// How many times its weight a joint that follows can move.
const DRIVEN: f64 = 50.;

/// What the script needs to move the joints that follow others: those that
/// lead, and a row for each of the rest, after the one that it follows.
fn linkage(model: &Model, leads: &[usize], name: &dyn Fn(usize) -> String, rides: &dyn Fn(usize) -> bool, scale: DVec3, joints: &[Value], notices: &mut Vec<String>) -> (Vec<Value>, Vec<Value>) {
    let parts = &model.parts;
    let group = |i: usize| leads.iter().position(|&l| l == i);
    // Metres in the scene for one of the model.
    let long = |i: usize| parts[i].joint.as_ref().filter(|j| j.kind == JointKind::Slider).map_or(1., |j| (scale * j.axis.normalize()).length());
    let common = |i: usize| -> Option<Value> {
        let (j, key) = (parts[i].joint.as_ref()?, name(group(i)?));
        let screw = j.kind == JointKind::Screw;
        let mut out = json!({"joint":if screw { screw::slide(&key) } else { key }});
        if screw || j.kind == JointKind::Slider {
            out["travel"] = json!(true);
        }
        if screw {
            out["climb"] = json!(tidy(j.climb(1.) * (scale * j.axis.normalize()).length()));
        }
        // Which turn an angle is read on, unless there are several.
        if let (false, Some([lo, hi])) = (out["travel"] == true, j.limits.filter(|l| l[1] - l[0] < 6.3)) {
            out["middle"] = json!(tidy((lo + hi) * 0.5));
        }
        joints.iter().any(|j| j["id"] == out["joint"]).then_some(out)
    };
    let (mut heads, mut rows): (Vec<(usize, Value)>, Vec<(usize, Value)>) = (vec![], vec![]);
    let mut open: Vec<usize> = (0..parts.len()).filter(|&i| follow::of(&parts[i]).is_some()).collect();
    // Those that wait for another one get their turn after it.
    for _ in 0..open.len() {
        let waiting = std::mem::take(&mut open);
        for i in waiting {
            let Some(f) = follow::of(&parts[i]) else { continue };
            if follow::of(&parts[f.leader]).is_some() && !rows.iter().any(|r| r.0 == f.leader) {
                open.push(i);
                continue;
            }
            // The script of a car turns what it carries.
            if group(i).is_some_and(rides) {
                continue;
            }
            let Some(mut row) = common(i) else { continue };
            if let Some(k) = rows.iter().position(|r| r.0 == f.leader) {
                row["after"] = json!(k);
            } else {
                let known = heads.iter().position(|h| h.0 == f.leader);
                let Some(k) = known.or_else(|| {
                    let mut head = common(f.leader)?;
                    if let Some(l) = parts[f.leader].joint.as_ref().and_then(|j| j.limits) {
                        head["stops"] = json!(l.map(|x| tidy(x * long(f.leader))));
                    }
                    heads.push((f.leader, head));
                    Some(heads.len() - 1)
                }) else {
                    notices.push(format!("`{}` follows `{}`, which has no joint here, so it stays where it is.", parts[i].name, parts[f.leader].name));
                    continue;
                };
                row["head"] = json!(k);
            }
            let (x, y) = (long(f.leader), long(i));
            let fine = |x: f64| (x * 1e9).round() / 1e9;
            match &f.way {
                Led::Times(k) => row["times"] = json!(k * y / x),
                Led::Values(p) => row["points"] = p.iter().map(|q| json!([fine(q[0] * x), fine(q[1] * y)])).collect(),
                Led::Curve(p) => row["points"] = p.iter().map(|q| json!([fine(q[0] * x), fine(q[1] * y), fine(q[2] * y / x)])).collect(),
            }
            if f.round && !matches!(f.way, Led::Times(_)) {
                row["round"] = json!(true);
            }
            if parts[i].joint.as_ref().is_some_and(|j| j.limits.is_none() && j.kind != JointKind::Slider) {
                row["free"] = json!(true);
            }
            rows.push((i, row));
        }
    }
    (heads.into_iter().map(|h| h.1).collect(), rows.into_iter().map(|r| r.1).collect())
}

/// Which cooked pieces each body draws.
fn masks(source: &Source, list: &[Group], of: &[usize]) -> Result<Vec<u32>> {
    let (model, owners) = (source.model, &source.owners);
    if list.len() == 1 {
        return Ok(vec![u32::MAX]);
    }
    if owners.len() > SECTIONS {
        let first = format!("the model has {} pieces, one for each part and material, and a body can only pick from {SECTIONS}.", owners.len());
        if let Some((clip, part)) = pieces::stuck(model, list, of) {
            let lead = &model.parts[list[of[part]].lead].name;
            let name = &model.parts[part].name;
            anyhow::bail!(
                "{first} Fixed parts are joined to make fewer, but the clip `{clip}` moves `{name}`, which is fixed to `{lead}`. \
                 A placed model with joints plays no clips, so leave that track out, or give `{name}` a joint that a script moves"
            );
        }
        anyhow::bail!("{first} Use fewer materials on the moving parts, or fewer jointed parts");
    }
    let mut masks = vec![0u32; list.len()];
    for (i, part) in owners.iter().enumerate() {
        if let Some(part) = part {
            masks[of[*part]] |= 1 << i;
        }
    }
    // All pieces of one that stretches look alike.
    for g in 0..list.len() {
        if let Some(run) = model.parts[list[g].lead].reach.as_ref().and_then(|r| r.run) {
            masks[g] = masks[of[run.first]];
        }
    }
    Ok(masks)
}

/// `masses` are kilograms that a person gave to bodies, by name. They count
/// for everything that hangs on a weight. The draft of the body itself keeps
/// what the recipe gives.
pub fn draft(source: &Source, called: &str, way: &Way, masses: &BTreeMap<String, f64>) -> Result<Draft> {
    let Source { id, record, model, .. } = *source;
    let scale = way.scale;
    let (list, of) = groups(model);
    ensure!(!list.is_empty(), "the model has no parts");
    let world = model.world(&BTreeMap::new());
    let reaches = |g: usize| model.parts[list[g].lead].reach.as_ref();
    let base = list.iter().position(|g| model.parts[g.lead].joint.is_none() && model.parts[g.lead].reach.is_none());
    let mut notices = vec![];
    let clip = way.clip.as_ref().and_then(|name| model.clips.iter().find(|c| c.name == *name)).filter(|_| list.len() == 1);
    let figure = if way.figure { capsule(model) } else { None };
    let leads: Vec<usize> = list.iter().map(|g| g.lead).collect();
    let wheels = if way.drives { drive::wheels(model, &leads, &of, base, &world)? } else { vec![] };
    let helm = way.drives.then(|| drive::helm(model, &leads, &of, base)).flatten();
    let rides = |g: usize| helm == Some(g) || wheels.iter().any(|w| w.group == g || w.hub == Some(g));
    // The body that carries what has none.
    let bearer = |g: usize| {
        let mut g = g;
        while let Some(up) = reaches(g).and(model.parts[list[g].lead].parent) {
            g = of[up];
        }
        if rides(g) { base.unwrap_or(g) } else { g }
    };
    let masks = masks(source, &list, &of)?;
    let names: Vec<String> = (0..list.len())
        .map(|g| if Some(g) == base || list.len() == 1 { called.to_owned() } else { format!("{called}.{}", model.parts[list[g].lead].name) })
        .collect();
    let name = |g: usize| names[g].clone();
    // The base stands where it was put, whatever its first part's origin is.
    let origin = |g: usize| if let Some((_, middle)) = &figure { *middle } else if Some(g) == base { DVec3::ZERO } else { world[list[g].lead].translation };

    let mut made: Vec<Made> = vec![];
    let mut table = vec![];
    let mut links: Vec<Value> = vec![];
    // Kilograms and centre of each body, to tell which joints would sag.
    let mut weights: Vec<(f64, DVec3)> = vec![];
    let weigh = |i: usize| {
        // Pieces that a chain gets when it is drawn out come from nowhere.
        if model.parts[i].reach.as_ref().and_then(|r| r.run).is_some_and(|r| r.piece > 0) {
            return (0., DVec3::ZERO);
        }
        let heavy = model.parts[i].mass.unwrap_or_else(|| {
            model.parts[i].solid.volume().abs() * record.parts[i].density.unwrap_or_else(|| density(model, i))
        });
        (heavy, heavy * (world[i].translation + centroid(&model.parts[i].solid)))
    };
    // Metal of the bodies that weigh what their materials do.
    let mut blocks = vec![];
    for (g, group) in list.iter().enumerate() {
        let still = Some(g) == base && way.fixed;
        let from = origin(g);
        if rides(g) {
            // The body carries it, so it has no weight or shape of its own.
            weights.push((0., world[group.lead].translation));
            let key = name(g);
            let visual = json!({"kind":"model","asset":id,"translation":(-from).to_array().map(tidy),"sectionMask":masks[g]});
            made.push(Made { key: key.clone(), from, up: None, rides: Some(called.to_owned()), link: None, body: None, visual: Some(visual) });
            table.push(json!({"id":key,"kind":"child of the body, moved by the script","parts":group.parts.iter().map(|&i| &model.parts[i].name).collect::<Vec<_>>()}));
            continue;
        }
        if let (Some(r), Some(up)) = (reaches(g), model.parts[group.lead].parent) {
            weights.push((0., world[group.lead].translation));
            let (near, far) = (of[up], of[r.to]);
            let reach = Reach { from: world[up].transform_point3(r.from) - origin(near), at: world[r.to].transform_point3(r.at) - origin(far), ..r.clone() };
            // Every piece shows the metal of the first.
            let shown = r.run.map_or(from, |run| world[run.first].translation);
            let visual = json!({"kind":"model","asset":id,"translation":(-shown).to_array().map(tidy),"sectionMask":masks[g]});
            let key = name(g);
            match r.run.filter(|r| r.piece > 0) {
                Some(run) => {
                    let first = name(of[run.first]);
                    if let Some(l) = links.iter_mut().find(|l| l["pieces"][0] == first).and_then(|l| l["pieces"].as_array_mut()) {
                        l.push(json!(key));
                    }
                }
                None => {
                    let mut link = json!({"near":name(near),"from":reach.from.to_array(),"far":name(far),"at":reach.at.to_array(),"way":reach.way.to_array(),"pieces":[key]});
                    if let Some(run) = r.run {
                        link["length"] = json!(run.length);
                        link["pitch"] = json!(run.pitch);
                    }
                    links.push(link);
                    let mut row = json!({"id":key,"kind":"follows its two ends, moved by the script","parts":group.parts.iter().map(|&i| &model.parts[i].name).collect::<Vec<_>>()});
                    if let Some(run) = r.run {
                        row["pieces"] = json!(run.count);
                    }
                    table.push(row);
                }
            }
            made.push(Made { key, from, up: None, rides: Some(name(near)), link: Some(Link { far: name(far), reach }), body: None, visual: Some(visual) });
            continue;
        }
        let mut shapes = vec![];
        let mut kilograms = 0.;
        let mut middle = DVec3::ZERO;
        // Parts of a still body that ask for nothing else collide as they look.
        let mut exact = Solid::default();
        let mut looks = vec![];
        for &i in &group.parts {
            let part = &model.parts[i];
            let shift = world[i].translation - from;
            let (heavy, moment) = weigh(i);
            kilograms += heavy;
            middle += moment;
            if figure.is_some() {
                continue;
            }
            if still && part.colliders.iter().all(|c| c.kind == ColliderKind::Auto && c.solid.is_none()) {
                let mut solid = (*part.solid).clone();
                solid.transform(DAffine3::from_translation(shift));
                exact.append(&solid);
                looks.push(i);
            } else {
                shapes.extend(colliders(record, model, i, shift)?);
            }
        }
        for i in (0..of.len()).filter(|&i| of[i] != g && bearer(of[i]) == g) {
            let (heavy, moment) = weigh(i);
            kilograms += heavy;
            middle += moment;
        }
        let shape = stretch(if let Some((shape, _)) = &figure {
            shape.clone()
        } else if still {
            let surface = skin(&exact);
            if surface.is_none() && !looks.is_empty() {
                // The stored table leaves the shapes of a very large model out.
                let far = |i: &usize| record.parts[*i].fits.as_ref().map(|f| f.iter().map(|f| f.error).fold(0., f64::max));
                for &i in &looks {
                    shapes.extend(colliders(record, model, i, world[i].translation - from)?);
                }
                let known: Option<Vec<f64>> = looks.iter().map(far).collect();
                let worst = known.and_then(|far| far.into_iter().zip(&looks).max_by(|a, b| a.0.total_cmp(&b.0)));
                if worst.is_none_or(|w| w.0 > 0.05) {
                    let most = worst.map_or(String::new(), |(far, &i)| format!(" At `{}` they stray up to {far:.2} m.", model.parts[i].name));
                    notices.push(format!(
                        "`{}` is too detailed to collide as it looks, so simple shapes stand in.{most} They may close an opening. \
                         Give the part around one `collider: \"hulls\"` or `collider: [...]` with plain shapes.",
                        name(g)
                    ));
                }
            }
            standing(surface, shapes)?
        } else {
            let mut melted = vec![];
            notices.extend(group.parts.iter().filter_map(|&i| filled(record, model, i, &shapes, &name(g))));
            let shape = combine(shapes, &mut melted)?;
            notices.extend(closed(&name(g), &melted, volume(&shape), model));
            shape
        }, scale)?;
        let kind = if figure.is_some() {
            "kinematic"
        } else if still {
            "static"
        } else {
            "dynamic"
        };
        let threaded = model.parts[group.lead].joint.as_ref().is_some_and(|j| j.kind == JointKind::Screw);
        let bears: Vec<usize> = (0..of.len()).filter(|&i| bearer(of[i]) == g).collect();
        // What somebody states holds as far as a body can weigh that.
        let stated = bears.iter().any(|&i| model.parts[i].mass.is_some());
        let (least, most) = if stated && !threaded { MASS.into_inner() } else { (0.05, 50_000.) };
        let own = (kilograms * scale.element_product()).clamp(least, most);
        // The body between the two joints of a screw takes a fifth of the
        // weight, so the whole weighs what it did and the solver sees no
        // featherweight.
        let share = if threaded { own * 0.2 } else { 0. };
        let set = masses.get(&names[g]).map(|m| m + share);
        let mass = set.unwrap_or(own);
        weights.push((mass, scale * if kilograms > 0. { middle / kilograms } else { world[group.lead].translation }));
        let mut body = json!({"kind":kind,"shape":shape});
        if list.len() > 1 {
            // Parts sit inside each other's outlines, and the joints already
            // hold them, so bodies of one placement pass through each other.
            body["group"] = json!(u32::from_str_radix(&world::fingerprint(&called)[..8], 16).map_or(1, |x| x.max(1)));
        }
        if figure.is_some() {
            body["ccd"] = json!(true);
        } else if !still {
            body["mass"] = json!(if threaded { tidy(own - share) } else { (own * 1000.).round() / 1000. });
            // Without this the engine balances a body on its pivot.
            body["centerOfMass"] = json!((weights[g].1 - scale * from).to_array().map(tidy));
            // The engine weighs a body by its collider. Where that leaves most of
            // it out, a light shape would carry a heavy load and tumble.
            let real: f64 = group.parts.iter().map(|&i| model.parts[i].solid.volume().abs()).sum();
            let bare = group.parts.iter().any(|&i| model.parts[i].colliders.iter().any(|c| c.kind == ColliderKind::None));
            if bare && volume(&shape) < real * scale.element_product() * 0.5 {
                body["inertia"] = json!(boxed(model, &group.parts, &world, mass, scale));
            }
            let settle = match model.parts[group.lead].joint.as_ref().map(|j| j.kind) {
                Some(JointKind::Hinge | JointKind::Ball) => 1.,
                Some(JointKind::Spin | JointKind::Screw) => 0.05,
                _ => 0.,
            };
            body["angularDamping"] = json!(settle);
            if matches!(model.parts[group.lead].joint.as_ref().map(|j| j.kind), Some(JointKind::Slider)) {
                body["linearDamping"] = json!(1.);
            }
        }
        let mut visual = json!({"kind":"model","asset":id});
        if from != DVec3::ZERO {
            visual["translation"] = json!((-from).to_array().map(tidy));
        }
        if masks[g] != u32::MAX {
            visual["sectionMask"] = json!(masks[g]);
        }
        if let Some(c) = clip {
            visual["clip"] = json!(c.name);
            visual["looping"] = json!(c.looping);
        }
        let key = name(g);
        if threaded {
            let light = json!({"kind":"dynamic","shape":Shape::Sphere { radius: 0.01 },"mass":tidy(share),"group":body["group"],
                "inertia":boxed(model, &group.parts, &world, share, scale)});
            made.push(Made { key: screw::slide(&key), from, up: None, rides: None, link: None, body: Some(light), visual: None });
        }
        let carrier = model.parts[group.lead].parent.map(|i| of[i]).or(base).filter(|&b| b != g);
        let up = model.parts[group.lead].joint.as_ref().zip(carrier).map(|(j, b)| (name(b), j.kind, j.axis.normalize()));
        made.push(Made { key: key.clone(), from, up, rides: None, link: None, body: Some(body), visual: Some(visual) });
        let mut named: Vec<String> = group.parts.iter().take(6).map(|&i| model.parts[i].name.clone()).collect();
        if group.parts.len() > named.len() {
            named.push(format!("and {} more", group.parts.len() - named.len()));
        }
        let mut row = json!({"id":key,"kind":kind,"parts":named,
            "shape":label(&shape)});
        if let Some(c) = clip {
            row["clip"] = json!(c.name);
        }
        if !still {
            if set.is_none() && figure.is_none() {
                let size = scale.element_product();
                blocks.push((name(g), mass, bears.iter().map(|&i| (i, thick(model, i) * size)).collect()));
            }
            row["kilograms"] = json!((mass * 100.).round() / 100.);
            row["weighs"] = json!(if set.is_some() { "as set in the scene".into() } else { told(model, bears.iter().copied()) });
        }
        table.push(row);
    }

    notices.extend(doubt(model, &blocks));

    let mut joints = vec![];
    let mut screws = vec![];
    for (g, group) in list.iter().enumerate() {
        let part = &model.parts[group.lead];
        let Some(j) = &part.joint else { continue };
        if rides(g) {
            continue;
        }
        let Some(b) = part.parent.map(|i| of[i]).or(base) else {
            notices.push(format!("`{}` has a joint but nothing to hold it, so it is a free body. Give it a parent.", part.name));
            continue;
        };
        let axis = j.axis.normalize().to_array().map(tidy);
        // Rounded towards zero. Half a turn rounded up is more than the physics allows.
        let long = if matches!(j.kind, JointKind::Slider | JointKind::Screw) { (scale * j.axis.normalize()).length() } else { 1. };
        let reach = if j.kind == JointKind::Screw { 1. } else { long };
        let limits = j.limits.map(|l| l.map(|x| (x * reach * 1e6).trunc() / 1e6));
        let pivot = scale * world[group.lead].translation;
        let mut kind = match j.kind {
            JointKind::Hinge => json!({"type":"hinge","axisA":axis,"axisB":axis}),
            JointKind::Spin => json!({"type":"hinge","axisA":axis,"axisB":axis}),
            // Stops half a turn away. The script moves them along.
            JointKind::Screw => json!({"type":"hinge","axisA":axis,"axisB":axis,"limits":limits.unwrap_or([-3., 3.]).map(|x| x.clamp(-3., 3.))}),
            JointKind::Slider => json!({"type":"slider","axisB":axis}),
            JointKind::Ball => json!({"type":"coneTwist","axisA":axis,"axisB":axis,
                "swing":limits.map_or(std::f64::consts::PI, |l| l[1].abs()).clamp(0.01, 3.141592)}),
        };
        if matches!(j.kind, JointKind::Hinge | JointKind::Slider)
            && let Some(l) = limits
        {
            kind["limits"] = json!(l);
        }
        if let Some((field, most)) = hold(j, pivot, &carried(&list, model, &of, &weights, g)) {
            kind[field] = json!(tidy(most));
            if let Some(row) = table.iter_mut().find(|r| r["id"] == name(g)) {
                row["holds"] = json!(format!("{} {}", tidy(most), if field == "maxForce" { "N" } else { "N m" }));
            }
        }
        // A door must not swing open when the car brakes or turns.
        if way.drives
            && (j.kind == JointKind::Slider || kind.get("maxTorque").is_none())
            && matches!(j.kind, JointKind::Hinge | JointKind::Slider)
            && !["motorSpeed", "spring"].iter().any(|k| j.physics.contains_key(*k))
        {
            let load = carried(&list, model, &of, &weights, g);
            let (field, most) = if j.kind == JointKind::Slider {
                ("maxForce", load.iter().map(|l| l.0).sum::<f64>())
            } else {
                ("maxTorque", load.iter().map(|(m, at)| m * (*at - pivot).reject_from(j.axis).length()).sum())
            };
            kind[field] = json!(tidy((most * drive::LATCH).max(kind[field].as_f64().unwrap_or(0.))));
        }
        if j.follows.is_some() {
            // Strong enough that it goes where the other joint takes it.
            let load = carried(&list, model, &of, &weights, g);
            let (field, most) = if j.kind == JointKind::Slider {
                ("maxForce", load.iter().map(|l| l.0).sum::<f64>())
            } else {
                ("maxTorque", load.iter().map(|(m, at)| m * (*at - pivot).reject_from(j.axis).length().max(0.05)).sum())
            };
            kind[field] = json!(tidy(most * GRAVITY * DRIVEN));
            // The stops are for the joint that leads. This one only comes near.
            if let Some(l) = kind["limits"].as_array().and_then(|l| Some([l.first()?.as_f64()?, l.get(1)?.as_f64()?])) {
                let spare = (l[1] - l[0]) * 0.02 + 0.002;
                let most = if j.kind == JointKind::Hinge { std::f64::consts::TAU - 1e-3 } else { f64::INFINITY };
                let spare = spare.min(((most - (l[1] - l[0])) * 0.5).max(0.));
                kind["limits"] = json!([tidy(l[0] - spare), tidy(l[1] + spare)]);
            }
        }
        // Whatever the recipe says about the joint wins.
        for (k, v) in &j.physics {
            kind[k] = v.clone();
        }
        let key = name(g);
        let anchor = (pivot - scale * origin(b)).to_array().map(tidy);
        let mut made = vec![json!({"id":key,"a":key,"b":name(b),"anchorA":[0, 0, 0],"anchorB":anchor,"kind":kind})];
        if j.kind == JointKind::Screw {
            let slide = screw::slide(&key);
            made[0]["b"] = json!(slide);
            made[0]["anchorB"] = json!([0, 0, 0]);
            // Strong enough that only the script moves it.
            let load: f64 = carried(&list, model, &of, &weights, g).iter().map(|l| l.0).sum();
            made.push(json!({"id":slide,"a":slide,"b":name(b),"anchorA":[0, 0, 0],"anchorB":anchor,
                "kind":{"type":"slider","axisB":axis,"maxForce":tidy(100. * GRAVITY * load + 100.)}}));
            screws.push(json!({"id":key,"slide":slide,"climb":tidy(j.climb(1.) * long),"limits":limits}));
        }
        for entry in made {
            let checked: world::physics::Joint = serde_json::from_value(entry.clone())
                .with_context(|| format!("the joint settings of `{}` do not fit a {} joint", part.name, entry["kind"]["type"]))?;
            checked.validate().map_err(anyhow::Error::msg).with_context(|| format!("joint of `{}`", part.name))?;
            joints.push(entry);
        }
    }
    let (heads, follows) = linkage(model, &leads, &name, &|g| rides(g), scale, &joints, &mut notices);
    ensure!(follows.len() <= MOVES, "{} joints follow another one. A script moves at most {MOVES} in one tick", follows.len());
    for row in &mut table {
        let part = row["id"].as_str().and_then(|k| names.iter().position(|n| n == k)).map(|g| &model.parts[leads[g]].name);
        if let Some(j) = part.and_then(|n| record.find(n)).filter(|r| r.joint.is_some()) {
            row["joint"] = json!(crate::changes::joint(j));
        }
    }
    let car = way.drives.then(|| {
        let mass: f64 = weights.iter().map(|w| w.0).sum();
        let centre = weights.iter().map(|w| w.1 * w.0).sum::<DVec3>() / mass;
        drive::table(model, &leads, &wheels, &name, mass, centre, &world, way.bounce)
    });
    ensure!(
        links.iter().map(|l| l["pieces"].as_array().map_or(0, Vec::len)).sum::<usize>() <= MOVES,
        "the parts that reach have more than {MOVES} pieces together, which a script cannot move in one tick. Model longer pieces of the ones that stretch"
    );
    let helm = helm.map(|g| drive::turned(model, leads[g], &name(g), &world));
    let clearing = if way.fixed { super::clearing::draft(model, scale) } else { None };
    Ok(Draft { made, joints, screws, links, heads, follows, clearing, wheels, helm, car, table, notices, leads, names })
}
