//! Findings about parts at rest.
use super::{Contact, Contacts, Island, Space, faces, hidden, space};
use crate::kernel::check::{
    Finding, Level,
    scene::Scene,
    text::{area, count, group, length, names, point, range, size, stem, volume},
};
use rayon::prelude::*;

pub fn findings(scene: &Scene, contacts: &Contacts) -> Vec<Finding> {
    let mut out = floating(scene, &contacts.islands);
    out.extend(loose(scene, &contacts.islands));
    out.extend(overlaps(scene, contacts));
    let uneven = uneven(scene, contacts);
    let told: Vec<String> = uneven.iter().flat_map(|f| f.parts.clone()).collect();
    out.extend(uneven);
    out.extend(misses(scene, contacts, &told));
    out.extend(flicker(scene, contacts));
    out.extend(unseen(scene, contacts));
    out
}

fn floating(scene: &Scene, islands: &[Island]) -> Vec<Finding> {
    let whole: Vec<&Island> = islands.iter().filter(|i| !i.parts.is_empty()).collect();
    let key = |i: &&Island| (stem(scene.name(i.parts[0])), i.parts.len(), i.nearest.map(|n| stem(scene.name(n.0))));
    group(whole, key)
        .into_iter()
        .map(|family| {
            let lead = family[0];
            let who: Vec<&str> = family.iter().map(|i| scene.name(i.parts[0])).collect();
            let all = family.iter().flat_map(|i| i.parts.iter().map(|&p| scene.name(p)));
            let verb = if who.len() == 1 { "floats" } else { "float" };
            let mut message = format!("{} {verb}.", names(&who));
            if lead.parts.len() > 1 {
                let more: Vec<&str> = lead.parts[1..].iter().map(|&p| scene.name(p)).collect();
                let held = if who.len() == 1 { names(&more) } else { count(more.len(), "attached part") };
                message = format!("{} {verb} together with {held}.", names(&who));
            }
            let finding = |message: String| Finding::new(Level::Problem, "floating_part", message);
            let Some((other, gap)) = lead.nearest else {
                return finding(message).fix("Attach it to another part.").parts(all).at(Some(lead.at));
            };
            let gaps = family.iter().filter_map(|i| i.nearest.map(|n| n.1.distance));
            let mut nearest: Vec<&str> = family.iter().filter_map(|i| i.nearest).map(|n| scene.name(n.0)).collect();
            nearest.sort_unstable();
            nearest.dedup();
            message += &format!(" The nearest other part is {}, {} away.", names(&nearest), range(gaps));
            let step = gap.to - gap.from;
            let same = family.iter().all(|i| i.nearest.is_some_and(|n| (n.1.to - n.1.from - step).length() < 2e-4));
            let each = if who.len() > 1 && same { "each of them" } else { &format!("`{}`", who[0]) };
            finding(message)
                .fix(format!(
                    "Move {each} by {} to touch `{}`, or snap it there. If the gap is meant, add `{}` to its `touches`.",
                    point(step),
                    scene.name(other),
                    scene.name(other)
                ))
                .parts(all.chain(nearest))
                .at(Some((gap.from + gap.to) * 0.5))
        })
        .collect()
}

/// Loose places of one part that are told by size and place.
const TOLD: usize = 4;
/// What a cut leaves behind is tiny or as thin as paper. A nut is neither.
fn crumb(i: &Island) -> bool {
    i.share < 1e-3 && (i.size.max_element() < 4e-3 || i.size.min_element() < 3e-4)
}
/// Pieces inside one part that hold to nothing.
fn loose(scene: &Scene, islands: &[Island]) -> Vec<Finding> {
    let list: Vec<&Island> = islands.iter().filter(|i| i.parts.is_empty()).collect();
    group(list, |i| i.pieces[0].0)
        .into_iter()
        .map(|mut family| {
            let extent = |i: &Island| i.size.length();
            family.sort_by(|a, b| extent(b).total_cmp(&extent(a)));
            let part = family[0].pieces[0].0;
            let name = scene.name(part);
            let n: usize = family.iter().map(|i| i.pieces[0].1).sum();
            let all = scene.items[part].body.shells;
            let (be, gap) = (if n == 1 { "is" } else { "are" }, family[0].nearest);
            let mut message = format!("{n} of the {all} separate pieces in `{name}` {be} not joined to anything.");
            if let Some((o, g)) = gap {
                let where_ = if o == part { "the rest of it".to_string() } else { format!("`{}`", scene.name(o)) };
                message += &format!(" The gap to {where_} is {}.", length(g.distance));
            }
            // Which they are, or one is fixed only to meet the next.
            let each: Vec<String> = family.iter().take(TOLD).map(|i| format!("{} at {}", size(i.size), point(i.at))).collect();
            let more = if family.len() > TOLD { format!(", and {} smaller", family.len() - TOLD) } else { String::new() };
            message += &format!(" Loose: {}{more}.", each.join(", "));
            let fix = if family.iter().all(|i| crumb(i)) {
                "They look like crumbs left by a cut. Make the tool a little larger so it removes them.".to_string()
            } else {
                let (it, them) = if n == 1 { ("it", "it") } else { ("one of them", "each") };
                match gap {
                    Some((o, g)) => {
                        let to = if o == part { "the rest".into() } else { format!("`{}`", scene.name(o)) };
                        format!("Move {it} by {} so that it reaches into {to}.", point(g.to - g.from))
                    }
                    None => format!("Move {them} until it reaches into the rest."),
                }
            };
            Finding::new(Level::Warning, "loose_pieces", message).fix(fix).parts([name]).at(Some(family[0].at))
        })
        .collect()
}

fn overlaps(scene: &Scene, contacts: &Contacts) -> Vec<Finding> {
    struct Row<'a> {
        small: usize,
        large: usize,
        pair: &'a Contact,
        level: Level,
    }
    let size = |i: usize| scene.part(i).solid.volume().abs();
    let mut rows = vec![];
    for pair in &contacts.pairs {
        let [a, b] = pair.parts;
        let Some(o) = pair.overlap.filter(|_| !scene.intended(a, b)) else { continue };
        let (small, large) = if size(a) < size(b) { (a, b) } else { (b, a) };
        let shared = o.volume.unwrap_or(0.) / size(small).max(1e-300);
        let thin = scene.items[small].bounds.map_or(0., |b| b.size().min_element());
        // Sinking a fixed part a little into its neighbour is ordinary practice.
        let level = if !scene.rigid(a, b) {
            if pinned(scene, a, b, o.at) { Level::Warning } else { Level::Problem }
        } else if shared < 0.3 && o.depth < thin {
            Level::Note
        } else {
            Level::Warning
        };
        rows.push(Row { small, large, pair, level });
    }
    // One line for every fixed part that is merely sunk in.
    let (sunk, rest): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(|r| r.level == Level::Note);
    let mut families = group(rest, |r| (r.level, stem(scene.name(r.small)), r.large));
    if sunk.len() > 3 {
        families.push(sunk);
    } else {
        families.extend(group(sunk, |r| (r.level, stem(scene.name(r.small)), r.large)));
    }
    families
        .into_iter()
        .map(|family| {
            let worst = family.iter().max_by(|a, b| depth(a.pair).total_cmp(&depth(b.pair))).unwrap_or(&family[0]);
            let who: Vec<&str> = dedup(family.iter().map(|r| scene.name(r.small)));
            let into: Vec<&str> = dedup(family.iter().map(|r| scene.name(r.large)));
            let total: Option<f64> = family.iter().map(|r| r.pair.overlap.and_then(|o| o.volume)).sum();
            let (reach, share) = if who.len() == 1 { ("reaches", "shares") } else { ("reach", "share") };
            let mut message =
                format!("{} {reach} {} into {}", names(&who), range(family.iter().map(|r| depth(r.pair))), names(&into));
            if let Some(v) = total.filter(|v| *v > 0.) {
                message += &format!(" and {share} {}", volume(v));
                let part = v / family.iter().map(|r| size(r.small)).sum::<f64>().max(1e-300);
                if part > 0.95 {
                    message += ", all of it";
                }
            }
            let [a, b] = [worst.small, worst.large].map(|i| scene.name(i));
            let fix = match worst.level {
                Level::Note => format!("Nothing to do if it is meant to sink in. Add `{b}` to its `touches` to say so."),
                _ => format!("Move `{a}` out or cut its shape from `{b}`. If they are meant to overlap, add `{b}` to the `touches` of `{a}`."),
            };
            Finding::new(worst.level, "parts_overlap", message + ".")
                .fix(fix)
                .parts(who.iter().chain(&into).copied())
                .at(worst.pair.overlap.map(|o| o.at))
        })
        .collect()
}
fn depth(c: &Contact) -> f64 {
    c.overlap.map_or(0., |o| o.depth)
}
fn dedup<'a>(all: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out: Vec<&str> = vec![];
    for x in all {
        if !out.contains(&x) {
            out.push(x);
        }
    }
    out
}
/// One joint apart and overlapping at its axis, as a hinge pin does.
fn pinned(scene: &Scene, a: usize, b: usize, at: glam::DVec3) -> bool {
    let between = scene.between(a, b);
    let [j] = between[..] else { return false };
    let Some(joint) = &scene.part(j).joint else { return false };
    let off = scene.world[j].inverse().transform_point3(at).reject_from(joint.axis).length();
    joint.kind != crate::kernel::doc::JointKind::Slider && off < scene.items[j].diagonal * 0.15
}

/// Members of a family that miss what their siblings touch.
fn uneven(scene: &Scene, contacts: &Contacts) -> Vec<Finding> {
    let afloat: Vec<usize> = contacts.islands.iter().flat_map(|i| i.parts.clone()).collect();
    let mut out = vec![];
    for family in group(scene.solid().collect(), |&i| stem(scene.name(i))).into_iter().filter(|f| f.len() > 2) {
        for other in scene.solid().filter(|o| !family.contains(o)) {
            let touches = |i: usize| contacts.pair(i, other).is_some_and(|c| c.touching(scene));
            let (on, off): (Vec<usize>, Vec<usize>) = family.iter().partition(|&&i| touches(i));
            if on.len() < 2 || off.is_empty() || off.len() * 2 > on.len() {
                continue;
            }
            let near = scene.size * 0.05;
            let gaps: Vec<(usize, Space)> = off
                .into_iter()
                .filter(|i| !afloat.contains(i) && !scene.intended(*i, other))
                .filter_map(|i| {
                    let place = Scene::place(&scene.world, i, other);
                    let (distance, g) = space(&scene.items[i].body, &scene.items[other].body, &place, near)?;
                    let to = |x| scene.world[i].transform_point3(x);
                    Some((i, Space { distance, from: to(g.from), to: to(g.to), facing: true }))
                })
                .filter(|(_, s)| s.distance > scene.touch)
                .collect();
            let Some(&(_, first)) = gaps.first() else { continue };
            let who: Vec<&str> = gaps.iter().map(|g| scene.name(g.0)).collect();
            let peers: Vec<&str> = on.iter().map(|&i| scene.name(i)).collect();
            let miss = if who.len() == 1 { "misses" } else { "miss" };
            out.push(
                Finding::new(
                    Level::Warning,
                    "uneven_contact",
                    format!(
                        "{} {miss} `{}` by {}, but {} touch it.",
                        names(&who),
                        scene.name(other),
                        range(gaps.iter().map(|g| g.1.distance)),
                        names(&peers)
                    ),
                )
                .fix(format!("Move it by {} or make it as long as its siblings.", point(first.to - first.from)))
                .parts(who.iter().copied().chain([scene.name(other)]))
                .at(Some((first.from + first.to) * 0.5)),
            );
        }
    }
    out
}

/// Gaps too small to be meant between parts that never move apart.
fn misses(scene: &Scene, contacts: &Contacts, told: &[String]) -> Vec<Finding> {
    let afloat: Vec<usize> = contacts.islands.iter().flat_map(|i| i.parts.clone()).collect();
    let near: Vec<(&Contact, Space)> = contacts
        .pairs
        .iter()
        .filter_map(|c| {
            let [a, b] = c.parts;
            let gap = c.gap.filter(|_| c.overlap.is_none())?;
            let small = scene.items[a].diagonal.min(scene.items[b].diagonal);
            let limit = (small * 5e-3).clamp(2e-4, 2e-3);
            let twins = stem(scene.name(a)) == stem(scene.name(b));
            let known = told.iter().any(|t| t == scene.name(a)) && told.iter().any(|t| t == scene.name(b));
            (gap.distance > scene.touch
                && gap.distance <= limit
                && gap.facing
                && scene.rigid(a, b)
                && !twins
                && !known
                && !scene.intended(a, b)
                && !afloat.contains(&a)
                && !afloat.contains(&b))
            .then_some((c, gap))
        })
        .collect();
    let stems = |c: &Contact| c.parts.map(|i| stem(scene.name(i)));
    group(near, |(c, _)| stems(c))
        .into_iter()
        .map(|family| {
            let (pair, gap) = family[0];
            let [a, b] = pair.parts.map(|i| scene.name(i));
            let gaps = range(family.iter().map(|f| f.1.distance));
            let message = if family.len() == 1 {
                format!("`{a}` and `{b}` almost touch. The gap is {gaps}.")
            } else {
                format!("{} pairs such as `{a}` and `{b}` almost touch. The gaps are {gaps}.", family.len())
            };
            Finding::new(Level::Warning, "near_miss", message)
                .fix(format!(
                    "Move `{b}` by {} to close it, or widen it to at least 3 mm if it is meant to show.",
                    point(gap.from - gap.to)
                ))
                .parts(family.iter().flat_map(|f| f.0.parts.map(|i| scene.name(i))))
                .at(Some((gap.from + gap.to) * 0.5))
        })
        .collect()
}

fn flicker(scene: &Scene, contacts: &Contacts) -> Vec<Finding> {
    let all: Vec<faces::Flush> = faces::find(scene)
        .into_iter()
        .filter(|f| {
            // An overlap that is already reported covers its own faces.
            let [a, b] = f.parts;
            contacts.depth(a, b) == 0. || scene.intended(a, b)
        })
        .collect();
    group(all, |f| (f.same, f.parts.map(|i| stem(scene.name(i)))))
        .into_iter()
        .map(|family| {
            let worst = family.iter().max_by(|a, b| a.area.total_cmp(&b.area)).unwrap_or(&family[0]);
            let [a, b] = worst.parts.map(|i| scene.name(i));
            let total: f64 = family.iter().map(|f| f.area).sum();
            let more = match family.len() {
                1 => String::new(),
                n => format!(" So do {} like them.", count(n - 1, "other pair")),
            };
            let level = if worst.same { Level::Note } else { Level::Warning };
            let kind = if worst.same { " They share a material, so it shows only once they have textures." } else { "" };
            Finding::new(
                level,
                "flickering_faces",
                format!("`{a}` and `{b}` have {} of faces in the same plane, which will flicker.{more}{kind}", area(total)),
            )
            .fix(format!(
                "Move or resize `{b}` by 1 mm along {}, or cut one part from the other.",
                axis(worst.normal)
            ))
            .parts(family.iter().flat_map(|f| f.parts.map(|i| scene.name(i))))
            .at(Some(worst.at))
        })
        .collect()
}
fn axis(n: glam::DVec3) -> &'static str {
    let a = n.abs();
    if a.x >= a.y && a.x >= a.z {
        "x"
    } else if a.y >= a.z {
        "y"
    } else {
        "z"
    }
}

fn unseen(scene: &Scene, contacts: &Contacts) -> Vec<Finding> {
    let hidden = hidden::find(scene);
    if hidden.is_empty() {
        return vec![];
    }
    // Fully inside one other part is more likely a mistake than a filling.
    let inside = |i: usize| {
        contacts.pairs.par_iter().find_first(|c| {
            c.has(i)
                && c.overlap.and_then(|o| o.volume).is_some_and(|v| v > scene.part(i).solid.volume().abs() * 0.95)
        })
    };
    let (sunk, covered): (Vec<usize>, Vec<usize>) = hidden.into_iter().partition(|&i| inside(i).is_some());
    let mut out = vec![];
    for (list, level, message, fix) in [
        (sunk, Level::Warning, "inside another part, where nothing of it shows", "Move it out, or drop it."),
        (covered, Level::Note, "enclosed by other parts and cannot be seen from outside", "Drop it to save triangles, unless an opening will show it."),
    ] {
        if list.is_empty() {
            continue;
        }
        let who: Vec<&str> = list.iter().map(|&i| scene.name(i)).collect();
        let is = if who.len() == 1 { "is" } else { "are" };
        let at = scene.items[list[0]].bounds.map(|b| b.center());
        out.push(
            Finding::new(level, "hidden_part", format!("{} {is} {message}.", names(&who))).fix(fix).parts(who).at(at),
        );
    }
    out
}
