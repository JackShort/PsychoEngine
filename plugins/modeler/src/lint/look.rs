//! What is a fault and what is meant. Geometry alone cannot tell a band that
//! runs over a door from a gate in its frame, so two fixed things in each
//! other are only counted. What is told moves, hides, flickers or floats.
use super::{Finding, Kind, Who, gather::{Scene, Thing}, more};
use crate::kernel::{
    lint::{Cross, HEAVY, Placed, Rays, Stand, close, cross, crossing, flicker, gap, stand, swallowed, weigh},
    solid::Bounds,
};
use glam::{DAffine3, DVec3};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use world::BodyKind;

/// Depth that a resting thing may have: what a solver leaves, and more for
/// larger things, whose uneven undersides nobody sees.
const GIVE: [f64; 2] = [2e-3, 1e-2];
/// Less flush surface than this does not catch the eye, in square metres.
const FLUSH: f64 = 1e-3;
/// How far from a face to look for somebody who sees it, and how high above
/// the floor an eye may be, in metres.
const REACH: f64 = 10.;
const EYE: f64 = 2.2;
/// Planes of one pair that are looked at.
const LOOKED: usize = 4;
/// A thing higher up than this was put into the air on purpose.
const AIR: f64 = 0.5;

pub struct Ask {
    pub kinds: BTreeSet<Kind>,
    /// Pairs of names, ids or assets that may be in each other. A star at the
    /// end stands for any rest.
    pub allow: Vec<[String; 2]>,
    /// Metres that must stay between two things of which one moves.
    pub near: Option<f64>,
    /// Fixed things in each other are only counted, so that nobody asks how
    /// deep they are.
    pub count: bool,
    /// Pairs of triangles for one pair of things.
    pub most: usize,
}
/// What the game stands on.
pub struct World<'a> {
    /// The height of the terrain, if there is one.
    pub ground: &'a (dyn Fn(f64, f64) -> Option<f64> + Sync),
    /// Whether something that holds a person lies within a distance below.
    pub floor: &'a dyn Fn(DVec3, f64) -> bool,
    /// What physics has. Empty when nobody asked for colliders.
    pub hulls: Vec<super::more::Hull>,
}
/// Where everything is at some moments. An empty list is the scene at rest.
#[derive(Default)]
pub struct Moments {
    pub ticks: Vec<u32>,
    /// For each thing that moved, its place at each tick. None: not shown.
    pub places: BTreeMap<usize, Vec<Option<DAffine3>>>,
}

fn named(t: &Thing, name: &str) -> bool {
    let fits = |s: &str| name.strip_suffix('*').map_or(s == name, |start| s.starts_with(start));
    fits(&t.id) || fits(&t.group) || fits(&t.what)
}
fn is(w: &Who, name: &str) -> bool {
    let fits = |s: &str| name.strip_suffix('*').map_or(s == name, |start| s.starts_with(start));
    fits(&w.id) || fits(&w.what)
}
fn allowed(ask: &Ask, a: &Thing, b: &Thing) -> bool {
    ask.allow.iter().any(|[x, y]| (named(a, x) && named(b, y)) || (named(a, y) && named(b, x)))
}
pub fn give(a: &Thing, b: &Thing) -> f64 {
    let size = |t: &Thing| t.placed.shape.bounds.map_or(0., |b| b.size().max_element());
    (0.01 * size(a).min(size(b))).clamp(GIVE[0], GIVE[1])
}
pub fn who(t: &Thing) -> Who {
    Who { id: t.id.clone(), what: t.what.clone(), at: t.placed.place.translation.to_array() }
}
pub fn finding(kind: Kind, who: Vec<Who>, metres: f64, at: DVec3, message: String, hint: &str) -> Finding {
    Finding { kind, who, mm: metres * 1e3, at: at.to_array(), ticks: None, worst: None, message, hint: hint.into() }
}
/// Held by a solver or a script, so that it was not built into anything.
fn loose(t: &Thing) -> bool {
    t.moves && matches!(t.body, Some(BodyKind::Dynamic | BodyKind::Kinematic))
}

/// Do something for pairs, the many light ones side by side and the heavy ones
/// one after the other. Those over the limit are given up and named.
fn each<T: Send>(things: &[Thing], pairs: Vec<[usize; 2]>, most: usize, given_up: &mut BTreeSet<[usize; 2]>, work: impl Fn(usize, usize) -> Option<T> + Sync) -> Vec<T> {
    let weighed: Vec<([usize; 2], usize)> = pairs.into_par_iter().map(|[a, b]| ([a, b], weigh(&things[a].placed, &things[b].placed, 1e-3, most))).collect();
    given_up.extend(weighed.iter().filter(|w| w.1 > most).map(|w| w.0));
    let (heavy, light): (Vec<_>, Vec<_>) = weighed.into_iter().filter(|w| w.1 <= most).partition(|w| w.1 > HEAVY);
    let mut out: Vec<T> = light.into_par_iter().filter_map(|([a, b], _)| work(a, b)).collect();
    out.extend(heavy.into_iter().filter_map(|([a, b], _)| work(a, b)));
    out
}

pub fn look(scene: &Scene, moments: &Moments, ask: &Ask, world: &World) -> (Vec<Finding>, Vec<[String; 2]>) {
    let things = &scene.things;
    let mut given_up: BTreeSet<[usize; 2]> = BTreeSet::new();
    let boxes: Vec<_> = things.iter().map(|t| t.placed.bounds()).collect();
    let apart = |a: usize, b: usize| things[a].group != things[b].group && !allowed(ask, &things[a], &things[b]);
    let wants = |k: Kind| ask.kinds.contains(&k);
    let mut out = vec![];
    let still = moments.ticks.is_empty();
    if still || [Kind::Built, Kind::Hidden].into_iter().any(wants) {
        let still = |&[a, b]: &[usize; 2]| apart(a, b) && !(moments.places.contains_key(&a) || moments.places.contains_key(&b));
        let pairs = close(&boxes, 0.).into_iter().filter(still).collect();
        out.extend(each(things, pairs, ask.most, &mut given_up, |a, b| rest(&things[a], &things[b], ask.count)));
    }
    if !still {
        out.extend(motion(things, moments, ask, &apart, &mut given_up));
    }
    if wants(Kind::Flicker) {
        out.extend(flush(things, &boxes, ask.most, &apart, world, &mut given_up));
    }
    if wants(Kind::Floats) || wants(Kind::Buried) {
        out.extend(standing(things, world.ground));
    }
    if wants(Kind::Dark) {
        out.extend(more::lamps(scene, world.ground).into_iter().filter(|f| f.who.get(1).is_none_or(|b| !ask.allow.iter().any(|[x, y]| is(&f.who[0], x) && is(b, y) || is(&f.who[0], y) && is(b, x)))));
    }
    if wants(Kind::Collider) {
        out.extend(more::colliders(scene, world));
    }
    if wants(Kind::Texture) {
        out.extend(more::pictures(scene));
    }
    if wants(Kind::Coarse) {
        out.extend(more::coarse(scene));
    }
    out.retain(|f| wants(f.kind));
    out.sort_by(|a, b| a.kind.cmp(&b.kind).then(b.mm.total_cmp(&a.mm)).then_with(|| a.who.iter().map(|w| &w.id).cmp(b.who.iter().map(|w| &w.id))));
    (out, given_up.into_iter().map(|p| p.map(|i| things[i].id.clone())).collect())
}

fn rest(a: &Thing, b: &Thing, count: bool) -> Option<Finding> {
    let most = if count && !loose(a) && !loose(b) { give(a, b) } else { f64::INFINITY };
    let c = crossing(&a.placed, &b.placed, 1e-4, most)?;
    for (a, b) in [(a, b), (b, a)] {
        if !b.clear && !a.moves && swallowed(&a.placed, &b.placed) {
            let c = cross(&a.placed, &b.placed, 1e-4)?;
            let text = format!("`{}` lies in `{}` as a whole, where nobody sees it.", a.id, b.id);
            return Some(finding(Kind::Hidden, vec![who(a), who(b)], c.depth, c.at, text, "Move it out, or remove it."));
        }
    }
    if c.depth <= give(a, b) {
        return None;
    }
    let (a, b) = if loose(b) && !loose(a) { (b, a) } else { (a, b) };
    let text = format!("`{}` stands {} in `{}`.", a.id, length(c.depth), b.id);
    Some(if loose(a) {
        finding(Kind::Inside, vec![who(a), who(b)], c.depth, c.at, text, "Move it by that much, or name the pair in allow if it is meant.")
    } else {
        finding(Kind::Built, vec![who(a), who(b)], c.depth, c.at, text, "Both are fixed. That is how walls, posts and rocks are built, so look before you change it.")
    })
}

/// Pairs of which at least one moves against the other in the given moments.
fn motion(things: &[Thing], moments: &Moments, ask: &Ask, apart: &(dyn Fn(usize, usize) -> bool + Sync), given_up: &mut BTreeSet<[usize; 2]>) -> Vec<Finding> {
    let n = moments.ticks.len();
    let place = |i: usize, k: usize| moments.places.get(&i).map_or(Some(things[i].placed.place), |p| p[k]);
    let at = |i: usize, k: usize| Some(Placed { shape: things[i].placed.shape.clone(), place: place(i, k)? });
    let reach = ask.near.unwrap_or(0.);
    let mut pairs: BTreeMap<[usize; 2], Vec<usize>> = BTreeMap::new();
    for k in 0..n {
        let boxes: Vec<Option<Bounds>> = (0..things.len()).map(|i| at(i, k)?.bounds()).collect();
        for [a, b] in close(&boxes, reach) {
            if moments.places.contains_key(&a) || moments.places.contains_key(&b) {
                pairs.entry([a, b]).or_default().push(k);
            }
        }
    }
    let pairs: Vec<_> = pairs.into_iter().filter(|([a, b], _)| apart(*a, *b)).collect();
    // The heaviest moment decides about all of them.
    let weighed: Vec<_> = pairs
        .into_par_iter()
        .map(|(pair, when)| {
            let one = |k: usize| Some(weigh(&at(pair[0], k)?, &at(pair[1], k)?, reach, ask.most));
            let worst = when.iter().filter_map(|&k| one(k)).max().unwrap_or(0);
            (pair, when, worst)
        })
        .collect();
    given_up.extend(weighed.iter().filter(|w| w.2 > ask.most).map(|w| w.0));
    let (heavy, light): (Vec<_>, Vec<_>) = weighed.into_iter().filter(|w| w.2 <= ask.most).partition(|w| w.2 > HEAVY);
    let one = |([a, b], when, _): ([usize; 2], Vec<usize>, usize)| {
            let between = |k: usize| Some(place(a, k)?.inverse() * place(b, k)?);
            let first = (0..n).find_map(between)?;
            let steady = (0..n).filter_map(between).all(|m| m.abs_diff_eq(first, 1e-5));
            let slack = give(&things[a], &things[b]);
            let mut deep: Vec<(usize, Cross)> = vec![];
            let mut least: Option<(usize, f64, DVec3)> = None;
            for &k in when.iter().take(if steady { 1 } else { n }) {
                let (p, q) = (at(a, k)?, at(b, k)?);
                match cross(&p, &q, 1e-4) {
                    Some(c) if c.depth > slack => deep.push((k, c)),
                    Some(_) => {}
                    None if reach > 0. => {
                        if let Some((g, at)) = gap(&p, &q, least.map_or(reach, |l| l.1)) {
                            least = Some((k, g, at));
                        }
                    }
                    None => {}
                }
            }
            let (mut a, mut b) = (&things[a], &things[b]);
            if !a.moves || (!loose(a) && loose(b)) {
                std::mem::swap(&mut a, &mut b);
            }
            let ids = vec![who(a), who(b)];
            if let Some((k, c)) = deep.iter().max_by(|x, y| x.1.depth.total_cmp(&y.1.depth)) {
                let [from, to, worst] = [deep[0].0, deep[deep.len() - 1].0, *k].map(|k| moments.ticks[k]);
                let hint = "Change its path or its size, or name the pair in allow if it is meant.";
                let mut f = if steady {
                    let kind = if loose(a) { Kind::Inside } else { Kind::Built };
                    finding(kind, ids, c.depth, c.at, format!("`{}` stands {} in `{}` and moves along with it.", a.id, length(c.depth), b.id), hint)
                } else {
                    let text = format!("`{}` goes {} into `{}`, deepest at tick {worst}.", a.id, length(c.depth), b.id);
                    finding(Kind::Moving, ids, c.depth, c.at, text, hint)
                };
                f.ticks = Some(if steady { [moments.ticks[0], moments.ticks[n - 1]] } else { [from, to] });
                f.worst = Some(worst);
                return Some(f);
            }
            let (k, g, at) = least.filter(|_| !steady)?;
            let tick = moments.ticks[k];
            let text = format!("`{}` passes `{}` with {} between them at tick {tick}.", a.id, b.id, length(g));
            let mut f = finding(Kind::Near, ids, reach - g, at, text, "Leave more room, or ask for a smaller `near`.");
            f.ticks = Some([tick, tick]);
            f.worst = Some(tick);
            Some(f)
    };
    let mut out: Vec<Finding> = light.into_par_iter().filter_map(one).collect();
    out.extend(heavy.into_iter().filter_map(one));
    out
}
fn flush(things: &[Thing], boxes: &[Option<Bounds>], most: usize, apart: &(dyn Fn(usize, usize) -> bool + Sync), world: &World, given_up: &mut BTreeSet<[usize; 2]>) -> Vec<Finding> {
    let still = |&[a, b]: &[usize; 2]| apart(a, b) && !things[a].moves && !things[b].moves && !things[a].clear && !things[b].clear;
    let pairs: Vec<_> = close(boxes, 1e-3).into_iter().filter(still).collect();
    let looked: Vec<_> = pairs.into_par_iter().map(|[a, b]| ([a, b], flicker(&things[a].placed, &things[b].placed, most))).collect();
    let rays = Rays::new(things.iter().enumerate().filter(|(_, t)| !t.clear).map(|(i, t)| (i, &t.placed)));
    let mut found = vec![];
    for (pair, planes) in looked {
        match planes {
            // The largest ones say enough.
            Ok(mut p) => {
                p.retain(|f| f.area > FLUSH);
                p.sort_by(|x, y| y.area.total_cmp(&x.area));
                p.truncate(LOOKED);
                found.push((pair, p));
            }
            Err(_) => drop(given_up.insert(pair)),
        }
    }
    let with_eyes: Vec<_> = found.into_par_iter().map(|(pair, p)| (pair, p.into_iter().map(|f| (f, eyes(&rays, f.at + f.normal * 1e-3, f.normal))).collect::<Vec<_>>())).collect();
    let mut out = vec![];
    for (pair, mut planes) in with_eyes {
        // The ground hides what is under it.
        let there = |e: &DVec3| !(world.ground)(e.x, e.z).is_some_and(|h| e.y < h) && (world.floor)(*e, EYE);
        planes.retain(|(_, eyes)| eyes.iter().any(there));
        let Some((largest, _)) = planes.first() else { continue };
        let area = planes.iter().map(|f| f.0.area).sum::<f64>() * 1e4;
        let [a, b] = pair.map(|i| &things[i]);
        let text = format!("{area:.0} cm\u{b2} of `{}` and `{}` lie in one plane and flicker.", a.id, b.id);
        out.push(Finding { mm: area, ..finding(Kind::Flicker, vec![who(a), who(b)], 0., largest.at, text, "Move one of them by a few millimetres.") });
    }
    out
}
/// Where an eye would see a face from the front, if somebody could be there:
/// straight ahead, and around at two slopes.
fn eyes(rays: &Rays, from: DVec3, normal: DVec3) -> Vec<DVec3> {
    let (u, v) = normal.any_orthonormal_pair();
    let ways = [0.5_f64, 1.1].into_iter().flat_map(|lean| (0..8).map(move |k| (lean, f64::from(k) * std::f64::consts::FRAC_PI_4)));
    ways.chain([(0., 0.)])
        .flat_map(|(lean, turn)| {
            let way = normal * lean.cos() + (u * turn.cos() + v * turn.sin()) * lean.sin();
            let free = rays.first(from, way, REACH).map_or(REACH, |f| f.0);
            [0.5, 1., 2., 4., 8.].into_iter().filter(move |d| *d < free).map(move |d| from + way * d)
        })
        .collect()
}

fn standing(things: &[Thing], ground: &(dyn Fn(f64, f64) -> Option<f64> + Sync)) -> Vec<Finding> {
    let groups: BTreeMap<&str, Vec<&Thing>> = things.iter().fold(BTreeMap::new(), |mut m, t| {
        m.entry(t.group.as_str()).or_insert_with(Vec::new).push(t);
        m
    });
    groups
        .into_par_iter()
        // What a solver or a script holds stands where the game puts it.
        .filter(|(_, own)| own.iter().any(|t| !t.moves))
        .filter_map(|(g, own)| {
            let placed: Vec<&Placed> = own.iter().map(|t| &t.placed).collect();
            let others: Vec<&Placed> = things.iter().filter(|t| t.group != g).map(|t| &t.placed).collect();
            let whole = own.iter().filter_map(|t| t.placed.bounds()).reduce(|a, b| Bounds { min: a.min.min(b.min), max: a.max.max(b.max) })?;
            let size = whole.size().max_element();
            let main = own.iter().find(|t| t.id == g).unwrap_or(&own[0]);
            match stand(&placed, &others, ground) {
                Stand::Held => None,
                Stand::Buried { share, at } => {
                    let text = if share >= 1. { format!("All of `{g}` is under the ground.") } else { format!("{:.0} % of `{g}` is under the ground.", share * 100.) };
                    Some(finding(Kind::Buried, vec![who(main)], share * whole.size().y, at, text, "Give it a height above the ground there."))
                }
                Stand::Floats { by, at, beside } => {
                    let by = by.filter(|by| *by < AIR)?;
                    // A window a finger away from its wall belongs to it.
                    let fixed = beside.is_some_and(|d| d < (0.02 * size).max(0.01) && d < by);
                    (!fixed && by > (0.002 * size).max(3e-3)).then(|| {
                        finding(Kind::Floats, vec![who(main)], by, at, format!("`{g}` hangs {} above what is under it, and touches nothing.", length(by)), "Lower it by that much, or place it with `on`.")
                    })
                }
            }
        })
        .collect()
}

pub fn length(m: f64) -> String {
    match m {
        m if m < 0.01 => format!("{:.1} mm", m * 1e3),
        m if m < 1. => format!("{:.0} mm", m * 1e3),
        m => format!("{m:.2} m"),
    }
}
