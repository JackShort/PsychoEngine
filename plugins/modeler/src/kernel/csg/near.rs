//! Explains tools that miss: how far, which surfaces were closest, and the
//! move that would make them meet.
use super::{
    kernel::{Bench, Role, export},
    snap::planes,
};
use crate::kernel::{
    check::body::Body,
    fault::Fault,
    solid::{Solid, WELD},
};
use glam::{DAffine3, DVec3};
use manifold_rust::manifold::Manifold;

/// `12.5 mm` or `1.2 m`.
pub fn length(x: f64) -> String {
    if x.abs() < 1. { format!("{} mm", trim(x * 1000.)) } else { format!("{} m", trim(x)) }
}
fn trim(x: f64) -> String {
    let s = format!("{x:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.into() }
}
pub fn triple(p: DVec3) -> String {
    format!("[{}, {}, {}]", trim(p.x), trim(p.y), trim(p.z))
}
pub fn sizes(from: &Solid, tools: &[&Solid]) -> String {
    let size = |s: &Solid| s.bounds().map_or(DVec3::ZERO, |b| b.size());
    let all = tools.iter().filter_map(|t| t.bounds()).reduce(crate::kernel::solid::Bounds::union);
    format!("It measures {} and the tools {}.", triple(size(from)), triple(all.map_or(DVec3::ZERO, |b| b.size())))
}

struct Pair {
    gap: f64,
    /// From the first solid to the second.
    way: DVec3,
    names: [String; 2],
}

/// The closest corner of either solid to a face of the other.
fn closest(a: &Solid, b: &Solid) -> Option<Pair> {
    let one = |points: &Solid, faces: &Solid| {
        // Work grows with the product, so a dense pair is sampled.
        let step = (points.triangles.len() * faces.triangles.len() / 4_000_000).max(1);
        let mut best: Option<(f64, DVec3, usize, usize)> = None;
        // A corner belongs to several faces. Name the ones that look across.
        let facing = |way: DVec3, t: usize, f: usize| {
            let (n, m) = (points.normal(t), faces.normal(f));
            if way.length() < WELD { -n.dot(m) } else { (n - m).dot(way.normalize()) }
        };
        for t in (0..points.triangles.len()).step_by(step) {
            for p in points.corners(t) {
                for f in 0..faces.triangles.len() {
                    let q = on_triangle(p, faces.corners(f));
                    let d = p.distance_squared(q);
                    let better = best.is_none_or(|b| {
                        d < b.0 - 1e-15 || d < b.0 + 1e-15 && facing(q - p, t, f) > facing(b.1, b.2, b.3) + 1e-9
                    });
                    if better {
                        best = Some((d, q - p, t, f));
                    }
                }
            }
        }
        best
    };
    let name = |s: &Solid, t: usize| s.surfaces[s.owner[t] as usize].name.clone();
    let near = one(a, b).map(|(d, way, t, f)| Pair { gap: d.sqrt(), way, names: [name(a, t), name(b, f)] });
    let far = one(b, a).map(|(d, way, t, f)| Pair { gap: d.sqrt(), way: -way, names: [name(a, f), name(b, t)] });
    [near, far].into_iter().flatten().reduce(|a, b| if b.gap < a.gap - 1e-12 { b } else { a })
}

/// Ericson, Real-Time Collision Detection, 5.1.5.
pub fn on_triangle(p: DVec3, [a, b, c]: [DVec3; 3]) -> DVec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0. && d2 <= 0. {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0. && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0. && d1 >= 0. && d3 <= 0. {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0. && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0. && d2 >= 0. && d6 <= 0. {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0. && d4 - d3 >= 0. && d5 - d6 >= 0. {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let sum = va + vb + vc;
    if sum == 0. { a } else { a + ab * (vb / sum) + ac * (vc / sum) }
}

/// Which solids certainly shaped a cut: those with a face left in the result
/// that does not lie in a face of the body. The others may only touch it.
pub fn cutters(bench: &Bench, left: &Manifold) -> Vec<bool> {
    let solids = &bench.stage.solids;
    let mut owner: Vec<usize> = vec![];
    for (i, s) in solids.iter().enumerate() {
        owner.extend(std::iter::repeat_n(i, s.surfaces.len()));
    }
    let body = planes(&solids[0]);
    let mut out = vec![false; solids.len()];
    let raw = export(left);
    for (t, &f) in raw.face.iter().enumerate() {
        let i = owner[bench.pool.faces[f as usize] as usize];
        if i > 0 && !out[i] {
            let (n, p) = (raw.cross(t).normalize_or_zero(), raw.points[raw.triangles[t][0] as usize]);
            out[i] = !body.iter().any(|b| b.normal.dot(n).abs() > 1. - 1e-9 && (b.normal.dot(p) - b.offset).abs() < WELD);
        }
    }
    out
}

/// Every corner of the tool that matters already lies on a surface this cut
/// would have made, so the same cut was made before.
pub fn already_cut(from: &Solid, tool: &Solid, label: Option<&str>) -> bool {
    let mine = |name: &str| tool.surfaces.iter().any(|s| label.map_or(s.name == name, |l| name == format!("{l}.{}", s.name)));
    let made: Vec<usize> =
        (0..from.triangles.len()).filter(|&t| mine(&from.surfaces[from.owner[t] as usize].name)).collect();
    let step = (made.len() * tool.triangles.len() / 4_000_000).max(1);
    !made.is_empty()
        && made.iter().step_by(step).flat_map(|&t| from.corners(t)).all(|p| {
            (0..tool.triangles.len()).any(|f| p.distance(on_triangle(p, tool.corners(f))) <= WELD)
        })
}

fn gap(a: &Solid, b: &Solid) -> Option<Pair> {
    let mut pair = closest(a, b)?;
    // Two edges can be closer than any corner.
    let edges = Body::new(a).gap(&Body::new(b), &DAffine3::IDENTITY, pair.gap.max(WELD));
    pair.gap = edges.map_or(pair.gap, |g| g.distance);
    Some(pair)
}

pub fn missed(from: &Solid, tool: &Solid, (role, label): (Role, Option<&str>)) -> Box<Fault> {
    let who = role.name(tool) + &label.map_or(String::new(), |l| format!(" of the cut `{l}`"));
    let Some(p) = gap(from, tool) else { return Fault::new("cut_missed", format!("{who} removes nothing.")) };
    let [near, own] = &p.names;
    if p.gap <= WELD {
        return Fault::new("cut_missed", format!("{who} only touches the solid: `{own}` lies on `{near}`, so it removes nothing."))
            .fix("move the tool into the solid, or check which side of the surface it is on");
    }
    let depth = tool.bounds().map_or(0., |b| b.size().min_element()) * 0.5;
    let by = -p.way.normalize_or_zero() * (p.way.length() + depth);
    Fault::new(
        "cut_missed",
        format!("{who} misses the solid by {}. The closest surfaces are its `{own}` and the solid's `{near}`.", length(p.gap)),
    )
    .fix(format!("move the tool by {}", triple(by)))
}

pub fn apart(a: &Solid, b: &Solid, ra: Role, rb: Role) -> Box<Fault> {
    let (x, y) = (ra.name(a), rb.name(b));
    let Some(p) = gap(a, b) else { return Fault::new("intersect_empty", format!("{x} and {y} share no volume.")) };
    let [i, j] = &p.names;
    let how = if p.gap <= WELD {
        format!("They only touch, at `{i}` and `{j}`.")
    } else {
        format!("They are {} apart, between `{i}` and `{j}`.", length(p.gap))
    };
    let by = -p.way.normalize_or_zero() * (p.way.length() + b.bounds().map_or(0., |b| b.size().min_element()) * 0.5);
    Fault::new("intersect_empty", format!("{x} and {y} share no volume. {how}"))
        .fix(if by == DVec3::ZERO { "move them into each other".into() } else { format!("move the second by {}", triple(by)) })
}


/// The chosen faces that some point comes closer to than `gap`. A step lower
/// than the wall can bring a moved corner near a face it does not belong to.
pub fn closer(points: &[DVec3], solid: &Solid, gap: f64, chosen: impl Fn(usize) -> bool) -> Vec<usize> {
    // Sorted along one axis, only points in reach are measured.
    let mut points = points.to_vec();
    points.sort_by(|a, b| a.x.total_cmp(&b.x));
    let near = |&t: &usize| {
        let f = solid.corners(t);
        let (min, max) = (f[0].min(f[1]).min(f[2]) - gap, f[0].max(f[1]).max(f[2]) + gap);
        let start = points.partition_point(|p| p.x < min.x);
        points[start..].iter().take_while(|p| p.x <= max.x).any(|&p| {
            p.cmpge(min).all() && p.cmple(max).all() && on_triangle(p, f).distance(p) < gap
        })
    };
    (0..solid.triangles.len()).filter(|&t| chosen(t)).filter(near).collect()
}
