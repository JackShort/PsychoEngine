//! The model as one object: size, budgets, standing, balance and symmetry.
use super::{
    Finding, Level,
    parts::Stats,
    scene::Scene,
    text::{count, length, listed, names, point, short, size, stem},
};
use crate::kernel::{doc::Budget, solid::SurfaceKind, weight};
use glam::{DVec2, DVec3};

/// A model that is `held` need not stand by itself.
pub fn findings(scene: &Scene, stats: &[Stats], budget: &Budget, held: bool) -> Vec<Finding> {
    let Some(bounds) = scene.bounds else {
        return vec![
            Finding::new(Level::Problem, "model_empty", "The model has no geometry.")
                .fix("Return at least one part with a solid."),
        ];
    };
    let mut out = vec![];
    out.extend(scale(bounds.size(), budget));
    out.extend(budgets(scene, budget));
    if !held {
        let ground = ground(scene, bounds);
        if ground.is_none() {
            out.extend(balance(scene, stats, bounds));
        }
        out.extend(ground);
    }
    out.extend(sides(scene));
    out.extend(off_centre(scene));
    out
}

const UNITS: [(f64, &str, &str); 9] = [
    (1000., "millimetres", "Write lengths with `mm(...)`"),
    (100., "centimetres", "Write lengths with `cm(...)`"),
    (39.37, "inches", "Multiply lengths by 0.0254"),
    (3.281, "feet", "Multiply lengths by 0.3048"),
    (10., "decimetres", "Divide lengths by 10"),
    (1e-3, "kilometres", "Multiply lengths by 1000"),
    (0.1, "tens of metres", "Multiply lengths by 10"),
    (0.01, "hundreds of metres", "Multiply lengths by 100"),
    (0.0254, "metres that were converted from inches twice", "Drop one conversion"),
];

fn scale(got: DVec3, budget: &Budget) -> Option<Finding> {
    let Some(want) = budget.size.map(DVec3::from) else {
        let most = got.max_element();
        return if most > 200. {
            Some(
                Finding::new(Level::Warning, "wrong_size", format!("The model is {} across.", length(most)))
                    .fix("Recipes use metres. If the numbers are millimetres, write them as `mm(...)`. Otherwise set `budget.size` to confirm the size."),
            )
        } else if most < 5e-3 {
            Some(
                Finding::new(Level::Warning, "wrong_size", format!("The whole model is only {} across.", length(most)))
                    .fix("Recipes use metres. Set `budget.size` to confirm the size, or scale the numbers up."),
            )
        } else {
            None
        };
    };
    let ratio = got / want.max(DVec3::splat(1e-9));
    let near = |a: f64, b: f64, by: f64| (a / b).ln().abs() < by;
    // A budget is a round guess, so a quarter off is still what was meant.
    if ratio.to_array().iter().all(|&r| near(r.max(1e-12), 1., 0.3)) {
        return None;
    }
    let message = format!("The model is {}, but `budget.size` asks for {}.", size(got), size(want));
    let mean = (ratio.x.max(1e-12) * ratio.y.max(1e-12) * ratio.z.max(1e-12)).cbrt();
    let even = ratio.to_array().iter().all(|&r| near(r.max(1e-12), mean, 0.25));
    if even
        && let Some((_, unit, fix)) = UNITS.iter().find(|u| near(mean, u.0, 0.15))
    {
        return Some(
            Finding::new(Level::Problem, "wrong_units", format!("{message} The numbers look like {unit}."))
                .fix(format!("{fix}. Recipes use metres.")),
        );
    }
    let swaps = [([2, 1, 0], "x and z"), ([1, 0, 2], "x and y"), ([0, 2, 1], "y and z"), ([1, 2, 0], "all three axes"), ([2, 0, 1], "all three axes")];
    if let Some((_, axes)) =
        swaps.iter().find(|(s, _)| (0..3).all(|k| near(got[s[k]].max(1e-12), want[k].max(1e-12), 0.15)))
    {
        return Some(
            Finding::new(Level::Warning, "wrong_axis", format!("{message} The sizes fit with {axes} swapped."))
                .fix("Y is up, X is the model's right and its front faces -Z. Turn the model by 90 degrees."),
        );
    }
    let worst = (0..3).max_by(|&a, &b| ratio[a].max(1e-12).ln().abs().total_cmp(&ratio[b].max(1e-12).ln().abs()));
    let k = worst.unwrap_or(0);
    let off = ratio[k];
    let axis = ["Width (x)", "Height (y)", "Depth (z)"][k];
    // While the first parts are built, the model is only smaller than it will be.
    let unfinished = ratio.max_element() < 1.35;
    let level = if unfinished || near(off.max(1e-12), 1., 1.6) { Level::Warning } else { Level::Problem };
    let fix = if unfinished {
        "Leave it if parts are still missing. Otherwise correct the measurements, or change `budget.size` if this size is right."
    } else {
        "Correct the measurements, or change `budget.size` if this size is right."
    };
    Some(Finding::new(level, "wrong_size", format!("{message} {axis} is {} times what was asked.", short(off))).fix(fix))
}

/// One thing that takes many triangles: a kind of surface on a part, or on all
/// parts that share a name.
struct Cause {
    family: String,
    /// The first of those parts.
    part: usize,
    /// What the surfaces are, and how a recipe makes fewer triangles of them.
    kind: (&'static str, &'static str),
    count: usize,
}
/// The largest causes, at most three, the first one first.
fn causes(scene: &Scene) -> Vec<Cause> {
    let mut all: Vec<Cause> = vec![];
    for (part, p) in scene.model.parts.iter().enumerate() {
        let family = stem(scene.name(part));
        for &o in &p.solid.owner {
            let kind = match p.solid.surfaces[o as usize].kind {
                SurfaceKind::Bevel => ("bevels", "Give bevels fewer `segments`, and leave out those that nobody sees."),
                SurfaceKind::Curved => ("round surfaces", "Lower `segments` on round shapes."),
                SurfaceKind::Free => ("free forms", "Give free forms a larger `size` in `even` and `displace`, or `reduce` them, and leave fine roughness to a material's `relief`."),
                SurfaceKind::Flat => ("flat faces", "Flat faces are divided by what meets them, so make round holes and joints there coarser, or a part of their own."),
            };
            match all.iter_mut().rev().find(|c| c.kind.0 == kind.0 && c.family == family) {
                Some(c) => c.count += 1,
                None => all.push(Cause { family: family.clone(), part, kind, count: 1 }),
            }
        }
    }
    all.sort_by_key(|c| (std::cmp::Reverse(c.count), c.part));
    // What takes little is no cause, however long the list.
    let least = all.first().map_or(0, |c| c.count / 8);
    all.retain(|c| c.count >= least);
    all.truncate(3);
    all
}

fn budgets(scene: &Scene, budget: &Budget) -> Vec<Finding> {
    let mut out = vec![];
    let total = scene.model.triangles();
    if let Some(most) = budget.triangles.map(|t| t as usize).filter(|&t| total > t) {
        let causes = causes(scene);
        let list: Vec<String> = causes.iter().map(|c| format!("the {} of `{}` ({}, {:.0} %)", c.kind.0, c.family, c.count, 100. * c.count as f64 / total as f64)).collect();
        let mut ways: Vec<&str> = causes.iter().map(|c| c.kind.1).collect();
        ways.sort_by_key(|w| causes.iter().position(|c| c.kind.1 == *w));
        ways.dedup();
        let mut fix = ways.join(" ");
        fix.push_str(" Or raise `budget.triangles`.");
        out.push(
            Finding::new(Level::Warning, "too_many_triangles", format!("{total} triangles is over the budget of {most}. Most are in {}.", listed(&list)))
                .fix(fix)
                .parts(causes.iter().map(|c| scene.name(c.part))),
        );
    }
    let mut used: Vec<u32> = scene
        .model
        .parts
        .iter()
        .flat_map(|p| p.solid.surfaces.iter().filter_map(|s| s.material.or(p.material)))
        .collect();
    used.sort_unstable();
    used.dedup();
    if let Some(most) = budget.materials.map(|m| m as usize).filter(|&m| used.len() > m) {
        let list: Vec<&str> =
            used.iter().filter_map(|&m| scene.model.materials.get(m as usize)).map(|m| m.name.as_str()).collect();
        out.push(
            Finding::new(
                Level::Warning,
                "too_many_materials",
                format!("The model uses {}, over the budget of {most}: {}.", count(used.len(), "material"), names(&list)),
            )
            .fix("Merge similar ones. Each material costs a draw call for every part that uses it."),
        );
    }
    out
}

fn ground(scene: &Scene, b: crate::kernel::solid::Bounds) -> Option<Finding> {
    let (low, tall) = (b.min.y, b.size().y);
    if low.abs() <= (tall * 5e-3).clamp(1e-3, 0.01) {
        return None;
    }
    let up = format!("Move every part by [0, {}, 0].", short(-low));
    let lowest = scene.solid().min_by(|&p, &q| {
        let y = |i: usize| scene.items[i].bounds.map_or(f64::INFINITY, |b| b.min.y);
        y(p).total_cmp(&y(q))
    })?;
    let at = DVec3::new(b.center().x, low, b.center().z);
    let centred = b.center().y.abs() < tall * 0.02;
    let (level, message) = if centred {
        (Level::Warning, format!("The model is centred on the ground, so its lower {} is buried.", length(-low)))
    } else if low < 0. {
        (Level::Warning, format!("The model reaches {} below the ground at y = 0. `{}` is lowest.", length(-low), scene.name(lowest)))
    } else {
        // Lamps and signs hang on purpose.
        (Level::Note, format!("The model hangs {} above the ground at y = 0. `{}` is lowest.", length(low), scene.name(lowest)))
    };
    let fix = if low > 0. { format!("{up} For something that hangs or is held, write `budget({{ held: true }})`.") } else { up };
    Some(Finding::new(level, "off_ground", message).fix(fix).parts([scene.name(lowest)]).at(Some(at)))
}

/// Volume and centre of mass of one part in model space.
pub fn mass(scene: &Scene, i: usize) -> (f64, DVec3) {
    let s = &scene.part(i).solid;
    let origin = s.bounds().map_or(DVec3::ZERO, |b| b.center());
    let (mut volume, mut moment) = (0., DVec3::ZERO);
    for t in 0..s.triangles.len() {
        let [a, b, c] = s.corners(t).map(|p| p - origin);
        let v = a.dot(b.cross(c)) / 6.;
        volume += v;
        moment += (a + b + c) * 0.25 * v;
    }
    let c = if volume.abs() > 0. { origin + moment / volume } else { origin };
    (volume, scene.world[i].transform_point3(c))
}

fn balance(scene: &Scene, stats: &[Stats], b: crate::kernel::solid::Bounds) -> Option<Finding> {
    let (mut total, mut sum) = (0., DVec3::ZERO);
    let parts: Vec<usize> = scene.solid().filter(|&i| stats[i].volume > 0.).collect();
    for &i in &parts {
        let heavy = weight::kilograms(scene.model, i);
        total += heavy;
        sum += mass(scene, i).1 * heavy;
    }
    if total <= 0. {
        return None;
    }
    let centre = sum / total;
    let reach = scene.touch.max(b.size().y * 2e-3);
    let mut feet: Vec<DVec2> = vec![];
    for i in scene.solid() {
        let near = scene.items[i].bounds.is_some_and(|q| q.min.y <= b.min.y + reach);
        for p in scene.part(i).solid.points.iter().filter(|_| near) {
            let p = scene.world[i].transform_point3(*p);
            if p.y <= b.min.y + reach {
                feet.push(DVec2::new(p.x, p.z));
            }
        }
    }
    let base = outline(feet);
    let c = DVec2::new(centre.x, centre.z);
    let (out, toward) = outside(&base, c)?;
    let wide = b.size().x.max(b.size().z);
    if out <= wide * 0.01 {
        return None;
    }
    let way = toward.normalize_or_zero();
    let side = if way.x.abs() > way.y.abs() {
        if way.x > 0. { "its right (+X)" } else { "its left (-X)" }
    } else if way.y > 0. {
        "its back (+Z)"
    } else {
        "its front (-Z)"
    };
    Some(
        Finding::new(
            Level::Warning,
            "tips_over",
            format!(
                "The centre of mass at {} is {} outside the base, so it would fall toward {side}. Weights: {}.",
                point(centre),
                length(out),
                weight::told(scene.model, parts.into_iter())
            ),
        )
        .fix("Widen the base on that side or move weight back over it. If a part really weighs something else, state it in kilograms with `mass`. If it is held, or fixed to the ground or a wall, write `budget({ held: true })`.")
        .at(Some(centre)),
    )
}
/// Convex hull, counter-clockwise (Andrew, 1979).
fn outline(mut p: Vec<DVec2>) -> Vec<DVec2> {
    p.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let half = |points: &mut dyn Iterator<Item = &DVec2>| {
        let mut out: Vec<DVec2> = vec![];
        for &q in points {
            while out.len() > 1 && (out[out.len() - 1] - out[out.len() - 2]).perp_dot(q - out[out.len() - 1]) <= 0. {
                out.pop();
            }
            out.push(q);
        }
        out.pop();
        out
    };
    let mut lower = half(&mut p.iter());
    lower.extend(half(&mut p.iter().rev()));
    lower
}
/// How far a point lies outside a convex outline, and the way from it.
fn outside(base: &[DVec2], p: DVec2) -> Option<(f64, DVec2)> {
    let nearest = |a: DVec2, b: DVec2| {
        let d = b - a;
        a + d * ((p - a).dot(d) / d.length_squared().max(1e-300)).clamp(0., 1.)
    };
    let edges = || (0..base.len()).map(|i| (base[i], base[(i + 1) % base.len()]));
    if base.is_empty() || (base.len() > 2 && edges().all(|(a, b)| (b - a).perp_dot(p - a) >= 0.)) {
        return None;
    }
    let q = edges().map(|(a, b)| nearest(a, b)).min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))?;
    Some((q.distance(p), p - q))
}

/// Words that name opposite sides, and the axis between them.
const OPPOSITE: [(&str, &str, usize); 5] =
    [("left", "right", 0), ("l", "r", 0), ("front", "back", 2), ("fl", "fr", 0), ("bl", "br", 0)];

/// Two parts named as a left and right pair that are almost mirror images.
fn sides(scene: &Scene) -> Vec<Finding> {
    let Some(all) = scene.bounds else { return vec![] };
    let words = |i: usize| -> Vec<String> {
        scene.name(i).split(['.', '_', '-', ' ']).map(str::to_ascii_lowercase).collect()
    };
    let mut out = vec![];
    for a in scene.solid() {
        let own = words(a);
        for (one, two, axis) in OPPOSITE {
            let Some(k) = own.iter().position(|w| w == one) else { continue };
            let mut other = own.clone();
            other[k] = two.into();
            let Some(b) = scene.solid().find(|&b| words(b) == other) else { continue };
            let (Some(p), Some(q)) = (scene.items[a].bounds, scene.items[b].bounds) else { continue };
            // A mirror arm on one side moves the middle of the whole, and a
            // model need not stand on the origin. One of the two is meant.
            let across = |middle: f64| {
                let mut c = p.center();
                c[axis] = 2. * middle - c[axis];
                q.center() - c
            };
            let (here, there) = (across(0.), across(all.center()[axis]));
            let (off, grow) = (if here.length() <= there.length() { here } else { there }, q.size() - p.size());
            let near = scene.size * 0.08;
            let least = (scene.items[a].diagonal * 2e-3).clamp(5e-4, 5e-3);
            let bad = |v: DVec3| v.abs().max_element() > least && v.length() < near;
            // A different size moves the centre too, so report it first.
            let what = if bad(grow) {
                format!("is not the same size as `{}`. The difference is {}", scene.name(a), point(grow))
            } else if bad(off) {
                format!("is not opposite `{}`. It is off by {}", scene.name(a), point(off))
            } else {
                continue;
            };
            out.push(
                Finding::new(Level::Warning, "uneven_sides", format!("`{}` {what} metres.", scene.name(b)))
                    .fix(format!("Build one side and `mirror` it, or move `{}` by {}.", scene.name(b), point(-off)))
                    .parts([scene.name(b), scene.name(a)])
                    .at(Some(q.center())),
            );
        }
    }
    out
}

/// One part slightly off the centre line that everything else keeps.
fn off_centre(scene: &Scene) -> Option<Finding> {
    let all = scene.bounds?;
    let parts: Vec<(usize, DVec3, DVec3)> =
        scene.solid().filter_map(|i| scene.items[i].bounds.map(|b| (i, b.center(), b.size()))).collect();
    if parts.len() < 4 {
        return None;
    }
    let width = all.size().x;
    let (mut even, mut odd) = (0, vec![]);
    for &(i, c, s) in &parts {
        let x = c.x;
        let twin = parts.iter().any(|&(j, d, t)| {
            j != i && (d - DVec3::new(-c.x, c.y, c.z)).length() < 5e-4 && (s - t).length() < 5e-4
        });
        if x.abs() < 1e-4 || twin {
            even += 1;
        } else if x.abs() > 5e-4 && x.abs() < width * 0.012 {
            odd.push((i, x, c));
        }
    }
    if odd.len() != 1 || even + 1 < parts.len() {
        return None;
    }
    let (i, x, c) = odd[0];
    Some(
        Finding::new(
            Level::Note,
            "uneven_sides",
            format!("`{}` sits {} off the centre line. Every other part is symmetric about it.", scene.name(i), length(x.abs())),
        )
        .fix(format!("Move it by [{}, 0, 0] if it should be centred.", short(-x)))
        .parts([scene.name(i)])
        .at(Some(c)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_base_is_a_convex_outline() {
        let p = |x: f64, y: f64| DVec2::new(x, y);
        let base = outline(vec![p(0., 0.), p(1., 0.), p(1., 1.), p(0., 1.), p(0.5, 0.5), p(0.5, 0.)]);
        assert_eq!(base.len(), 4);
        assert!(outside(&base, p(0.2, 0.9)).is_none());
        let (d, way) = outside(&base, p(1.5, 0.5)).unwrap();
        assert!((d - 0.5).abs() < 1e-12 && way.x > 0.);
        // Two feet in a line hold nothing beside them.
        assert!(outside(&outline(vec![p(0., 0.), p(1., 0.)]), p(0.5, 0.2)).is_some());
    }
}
