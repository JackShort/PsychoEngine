//! Find the edges an agent means. A feature edge separates two surfaces, or
//! two faces of one free surface that meet sharply. Edges between the same
//! two surfaces join into chains, so a selection is "where the bore meets the
//! top" and never a list of indices.
use crate::kernel::{
    doc::{Axis, EdgeQuery, EdgeRule},
    fault::{Fault, Result, nearest},
    solid::{Solid, SurfaceKind},
};
use glam::DVec3;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Faces meeting flatter than this have no visible edge to bevel.
pub const FLAT: f64 = 0.0524; // 3 degrees
/// Neighbouring faces of a free surface split into an edge above this.
pub use unwrap::CREASE;

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    /// Directed as `left` winds it.
    pub ends: [u32; 2],
    /// The triangles on either side. `left` contains `ends` in order.
    pub left: u32,
    pub right: u32,
    /// Angle between the outward normals. Zero is flat.
    pub angle: f64,
    /// True where the solid sticks out, as on a box. False in an inner corner.
    pub convex: bool,
}

/// Consecutive edges between one pair of surfaces.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    /// `[left, right]` surfaces for every edge of the chain.
    pub surfaces: [u32; 2],
    pub edges: Vec<Edge>,
    pub closed: bool,
    /// All edges agree. A mixed chain is split, so this is always meaningful.
    pub convex: bool,
}
impl Chain {
    /// Points in order. A closed chain does not repeat its first point.
    pub fn points(&self) -> Vec<u32> {
        let mut out: Vec<u32> = self.edges.iter().map(|e| e.ends[0]).collect();
        if !self.closed {
            out.extend(self.edges.last().map(|e| e.ends[1]));
        }
        out
    }
    pub fn length(&self, solid: &Solid) -> f64 {
        self.edges.iter().map(|e| ends(solid, e)).map(|[a, b]| a.distance(b)).sum()
    }
    /// The angle halfway along by count.
    pub fn angle(&self) -> f64 {
        self.edges.get(self.edges.len() / 2).map_or(0., |e| e.angle)
    }
    /// `top / bore.side`, for messages and reports.
    pub fn label(&self, solid: &Solid) -> String {
        let [a, b] = self.surfaces.map(|s| solid.surfaces[s as usize].name.as_str());
        format!("{a} / {b}")
    }
}
fn ends(solid: &Solid, e: &Edge) -> [DVec3; 2] {
    e.ends.map(|i| solid.points[i as usize])
}

/// Every feature edge, in a stable order.
pub fn features(solid: &Solid) -> Vec<Edge> {
    let directed = solid.directed();
    let mut out = vec![];
    for (left, t) in solid.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if a > b {
                continue;
            }
            let Some(&right) = directed.get(&(b, a)) else { continue };
            let (sl, sr) = (solid.owner[left], solid.owner[right as usize]);
            let (nl, nr) = (solid.normal(left), solid.normal(right as usize));
            let angle = nl.cross(nr).length().atan2(nl.dot(nr));
            let free = [sl, sr].iter().all(|&s| solid.surfaces[s as usize].kind == SurfaceKind::Free);
            if (sl == sr && !free) || angle < if free { CREASE } else { FLAT } {
                continue;
            }
            let along = solid.points[b as usize] - solid.points[a as usize];
            out.push(Edge {
                ends: [a, b],
                left: left as u32,
                right,
                angle,
                convex: nl.cross(nr).dot(along) > 0.,
            });
        }
    }
    out
}

/// Join feature edges. A chain ends where it branches, where the pair of
/// surfaces changes, or where it turns from convex to concave.
pub fn chains(solid: &Solid) -> Vec<Chain> {
    let mut edges = features(solid);
    // Lead with the lower surface on the left so a chain has one orientation.
    for e in &mut edges {
        if solid.owner[e.left as usize] > solid.owner[e.right as usize] {
            std::mem::swap(&mut e.left, &mut e.right);
            e.ends.swap(0, 1);
        }
    }
    type Key = (u32, u32, bool);
    let key = |e: &Edge| -> Key { (solid.owner[e.left as usize], solid.owner[e.right as usize], e.convex) };
    let mut degree: HashMap<u32, u32> = HashMap::new();
    let mut from: BTreeMap<(Key, u32), Vec<usize>> = BTreeMap::new();
    let mut into: BTreeMap<(Key, u32), usize> = BTreeMap::new();
    for (i, e) in edges.iter().enumerate() {
        for v in e.ends {
            *degree.entry(v).or_default() += 1;
        }
        from.entry((key(e), e.ends[0])).or_default().push(i);
        *into.entry((key(e), e.ends[1])).or_default() += 1;
    }
    let passes = |k: Key, v: u32| {
        degree[&v] == 2 && from.get(&(k, v)).is_some_and(|f| f.len() == 1) && into.get(&(k, v)) == Some(&1)
    };
    let mut used = vec![false; edges.len()];
    let mut out = vec![];
    // Open chains first, from their true start. What is left forms loops.
    for loops in [false, true] {
        for i in 0..edges.len() {
            if used[i] || (!loops && passes(key(&edges[i]), edges[i].ends[0])) {
                continue;
            }
            let k = key(&edges[i]);
            let start = edges[i].ends[0];
            let (mut at, mut list) = (i, vec![]);
            let closed = loop {
                used[at] = true;
                let end = edges[at].ends[1];
                list.push(edges[at].clone());
                if end == start && loops {
                    break true;
                }
                if !passes(k, end) {
                    break false;
                }
                let next = from[&(k, end)][0];
                if used[next] {
                    break false;
                }
                at = next;
            };
            out.push(Chain { surfaces: [k.0, k.1], edges: list, closed, convex: k.2 });
        }
    }
    out
}

/// Chains that answer a query. An empty selection is an error that lists what
/// the solid does have, because a silent miss looks like a broken bevel.
pub fn select(solid: &Solid, query: &EdgeQuery) -> Result<Vec<Chain>> {
    let all = chains(solid);
    let mut picked: Vec<Chain> = all.iter().filter(|c| matches(solid, c, query)).cloned().collect();
    if picked.is_empty() {
        return Err(missing(solid, &all, query));
    }
    // A word means the edges a person would see. Lines where a round already
    // flows into its neighbour are skipped unless a rule asks for them.
    if !by_rule(query) {
        picked.retain(|c| !flows(solid, c));
        if picked.is_empty() {
            return Err(Fault::new("already_round", "These edges are already rounded or beveled, so there is no sharp edge left to pick.")
                .fix("Remove this bevel, or bevel first and change the earlier width."));
        }
    }
    Ok(picked)
}
fn by_rule(query: &EdgeQuery) -> bool {
    match query {
        EdgeQuery::Word(_) => false,
        EdgeQuery::Any(list) => list.iter().any(by_rule),
        EdgeQuery::Rule(r) => r.between.is_some() || r.angle.is_some(),
    }
}
/// The first facet of a round turns away from its neighbour by half a step,
/// which is well below this for any round of two or more segments.
fn flows(solid: &Solid, c: &Chain) -> bool {
    let bevel = c.surfaces.iter().any(|&s| solid.surfaces[s as usize].kind == SurfaceKind::Bevel);
    bevel && c.edges.iter().all(|e| e.angle < 30_f64.to_radians())
}

fn matches(solid: &Solid, c: &Chain, query: &EdgeQuery) -> bool {
    match query {
        EdgeQuery::Word(word) => match word.as_str() {
            "all" => true,
            "convex" | "outer" => c.convex,
            "concave" | "inner" => !c.convex,
            "vertical" => along(solid, c, DVec3::Y),
            "horizontal" => level(solid, c),
            name if named(solid, name) => touches(solid, c, name),
            name => side(name).is_some_and(|d| on_side(solid, c, d)),
        },
        EdgeQuery::Any(list) => list.iter().any(|q| matches(solid, c, q)),
        EdgeQuery::Rule(rule) => obeys(solid, c, rule),
    }
}
fn named(solid: &Solid, name: &str) -> bool {
    solid.surfaces.iter().any(|s| s.answers(name))
}
/// Anchors read `right` as a side of the bounds, so edges do too when no
/// surface has that name, as on a cylinder lying along X.
fn side(name: &str) -> Option<DVec3> {
    Some(match name {
        "top" => DVec3::Y,
        "bottom" => -DVec3::Y,
        "front" => -DVec3::Z,
        "back" => DVec3::Z,
        "left" => -DVec3::X,
        "right" => DVec3::X,
        _ => return None,
    })
}
fn on_side(solid: &Solid, c: &Chain, out: DVec3) -> bool {
    let far = |points: &mut dyn Iterator<Item = DVec3>| points.map(|p| p.dot(out)).fold(f64::MIN, f64::max);
    let limit = far(&mut solid.points.iter().copied());
    let reach = solid.bounds().map_or(1., |b| b.size().max_element());
    inside(solid, c, |p| p.dot(out) >= limit - reach * 1e-6)
}
fn touches(solid: &Solid, c: &Chain, name: &str) -> bool {
    c.surfaces.iter().any(|&s| solid.surfaces[s as usize].answers(name))
}
fn along(solid: &Solid, c: &Chain, axis: DVec3) -> bool {
    c.edges.iter().all(|e| {
        let [a, b] = ends(solid, e);
        (b - a).normalize_or_zero().dot(axis).abs() > 0.996
    })
}
fn level(solid: &Solid, c: &Chain) -> bool {
    c.edges.iter().all(|e| {
        let [a, b] = ends(solid, e);
        (b - a).normalize_or_zero().y.abs() < 0.09
    })
}
fn obeys(solid: &Solid, c: &Chain, r: &EdgeRule) -> bool {
    let name = |i: usize, q: &str| solid.surfaces[c.surfaces[i] as usize].answers(q);
    r.between.as_ref().is_none_or(|[a, b]| (name(0, a) && name(1, b)) || (name(0, b) && name(1, a)))
        && r.of.as_ref().is_none_or(|q| matches(solid, c, &EdgeQuery::Word(q.clone())))
        && r.convex.is_none_or(|x| x == c.convex)
        && r.axis.is_none_or(|a: Axis| along(solid, c, a.vector()))
        && r.angle.is_none_or(|[lo, hi]| (lo..=hi).contains(&c.angle().to_degrees()))
        && r.longer.is_none_or(|x| c.length(solid) > x)
        && r.min.is_none_or(|m| inside(solid, c, |p| p.cmpge(DVec3::from_array(m) - 1e-6).all()))
        && r.max.is_none_or(|m| inside(solid, c, |p| p.cmple(DVec3::from_array(m) + 1e-6).all()))
        && r.not.as_ref().is_none_or(|q| !matches(solid, c, q))
}
fn inside(solid: &Solid, c: &Chain, test: impl Fn(DVec3) -> bool) -> bool {
    c.points().into_iter().all(|i| test(solid.points[i as usize]))
}

fn missing(solid: &Solid, all: &[Chain], query: &EdgeQuery) -> Box<Fault> {
    if all.is_empty() {
        return Fault::new("no_edges", "This shape has no sharp edge to pick. Its surfaces all run smoothly into each other.")
            .fix("Remove this step, or put it before the one that smoothed the shape.");
    }
    let labels: BTreeSet<String> = all.iter().map(|c| c.label(solid)).collect();
    let mut list = labels.iter().take(12).cloned().collect::<Vec<_>>().join("; ");
    if labels.len() > 12 {
        list += &format!("; and {} more", labels.len() - 12);
    }
    let asked = serde_json::to_string(query).unwrap_or_default();
    let fault = Fault::new("no_edges", format!("No edge matches {asked}. This shape has: {list}."));
    let hint = if let EdgeQuery::Word(w) = query {
        let names: BTreeSet<&str> = solid
            .surfaces
            .iter()
            .flat_map(|s| s.name.split('.').chain([s.name.as_str()]))
            .chain(["all", "convex", "concave", "vertical", "horizontal"])
            .collect();
        match w.as_str() {
            "convex" | "outer" => Some("Every edge here turns inward. Use `concave` or `all`.".into()),
            "concave" | "inner" => Some("Every edge here turns outward. Use `convex` or `all`.".into()),
            // A word that is spelled right needs no other spelling.
            w if names.contains(w) || side(w).is_some() => None,
            w => nearest(w, names)
                .filter(|n| all.iter().any(|c| matches(solid, c, &EdgeQuery::Word((*n).into()))))
                .map(|n| format!("`{n}`")),
        }
    } else {
        rule_of(query).and_then(|r| pair_that_meets(solid, all, r))
    };
    fault.fix(hint.unwrap_or_else(|| "use a surface name from the list, or `all`".into()))
}

fn rule_of(query: &EdgeQuery) -> Option<&EdgeRule> {
    match query {
        EdgeQuery::Rule(r) => Some(r),
        EdgeQuery::Any(list) => list.iter().find_map(rule_of),
        EdgeQuery::Word(_) => None,
    }
}
/// Two surfaces that do share an edge, as near as possible to those asked for.
fn pair_that_meets(solid: &Solid, all: &[Chain], rule: &EdgeRule) -> Option<String> {
    let names = || solid.surfaces.iter().flat_map(|s| [s.name.as_str(), s.name.rsplit('.').next().unwrap_or_default()]);
    let known = |q: &str| if named(solid, q) { Some(q.to_owned()) } else { nearest(q, names()).map(str::to_owned) };
    let [a, b] = rule.between.as_ref()?.each_ref().map(|q| known(q));
    let meets = |a: &str, b: &str| {
        let between = Some([a.to_owned(), b.to_owned()]);
        all.iter().any(|c| obeys(solid, c, &EdgeRule { between: between.clone(), ..EdgeRule::default() }))
    };
    if let (Some(a), Some(b)) = (&a, &b)
        && meets(a, b)
    {
        return Some(if rule.between == Some([a.clone(), b.clone()]) {
            "These two do meet, but none of their edges fits the other conditions. Leave one of those out.".into()
        } else {
            format!("{{ between: [\"{a}\", \"{b}\"] }}")
        });
    }
    let one = a.or(b)?;
    let c = all.iter().find(|c| touches(solid, c, &one))?;
    let other = c.surfaces.map(|s| &solid.surfaces[s as usize]);
    let other = if other[0].answers(&one) { other[1] } else { other[0] };
    Some(format!("{{ between: [\"{one}\", \"{}\"] }}", other.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::solid::Surface;
    /// Extrude a counter-clockwise outline in XZ, seen from above.
    fn prism(outline: &[[f64; 2]], split: bool) -> Solid {
        let (mut s, n) = (Solid::default(), outline.len() as u32);
        let top = s.surface(Surface::new("top", SurfaceKind::Flat));
        let bottom = s.surface(Surface::new("bottom", SurfaceKind::Flat));
        for y in [0., 1.] {
            for p in outline {
                s.point(DVec3::new(p[0], y, -p[1]));
            }
        }
        let flat: Vec<f64> = outline.iter().flatten().copied().collect();
        for t in earcutr::earcut(&flat, &[], 2).unwrap().chunks(3) {
            let [a, b, c] = [t[0] as u32, t[1] as u32, t[2] as u32];
            let p = |i: u32| glam::DVec2::from_array(outline[i as usize]);
            let [a, b, c] = if (p(b) - p(a)).perp_dot(p(c) - p(a)) > 0. { [a, b, c] } else { [a, c, b] };
            s.triangle([a + n, b + n, c + n], top);
            s.triangle([a, c, b], bottom);
        }
        let mut side = 0;
        for i in 0..n {
            if i == 0 || split {
                let kind = if split { SurfaceKind::Flat } else { SurfaceKind::Curved };
                side = s.surface(Surface::new(if split { format!("side.{i}") } else { "side".into() }, kind));
            }
            let j = (i + 1) % n;
            s.fan(&[i, j, j + n, i + n], side);
        }
        assert!(s.closure().is_closed() && s.volume() > 0.);
        s
    }
    fn word(w: &str) -> EdgeQuery {
        EdgeQuery::Word(w.into())
    }
    #[test]
    fn a_box_has_twelve_convex_chains() {
        let s = prism(&[[0., 0.], [1., 0.], [1., 1.], [0., 1.]], true);
        let all = chains(&s);
        assert_eq!(all.len(), 12);
        assert!(all.iter().all(|c| c.convex && !c.closed && (c.angle().to_degrees() - 90.).abs() < 1e-9));
        assert_eq!(select(&s, &word("top")).unwrap().len(), 4);
        assert_eq!(select(&s, &word("vertical")).unwrap().len(), 4);
        assert_eq!(select(&s, &word("horizontal")).unwrap().len(), 8);
        let one = EdgeQuery::Rule(EdgeRule { between: Some(["side.1".into(), "top".into()]), ..EdgeRule::default() });
        assert_eq!(select(&s, &one).unwrap().len(), 1);
    }
    #[test]
    fn a_round_side_gives_two_closed_loops() {
        let ring: Vec<[f64; 2]> = (0..24).map(|i| f64::from(i) * std::f64::consts::TAU / 24.).map(|a| [a.cos(), a.sin()]).collect();
        let s = prism(&ring, false);
        let all = chains(&s);
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|c| c.closed && c.edges.len() == 24 && c.points().len() == 24));
    }
    #[test]
    fn a_side_word_finds_the_rim_of_a_lying_cylinder() {
        let ring: Vec<[f64; 2]> = (0..24).map(|i| f64::from(i) * std::f64::consts::TAU / 24.).map(|a| [a.cos(), a.sin()]).collect();
        let mut s = prism(&ring, false);
        s.transform(glam::DAffine3::from_rotation_z(-std::f64::consts::FRAC_PI_2));
        let right = select(&s, &word("right")).unwrap();
        assert_eq!(right.len(), 1);
        assert!(right[0].points().iter().all(|&i| (s.points[i as usize].x - 1.).abs() < 1e-9));
        // Its own names still win, and a side with no edge on it is a miss.
        assert_eq!(select(&s, &word("top")).unwrap(), right);
        let e = select(&s, &word("front")).unwrap_err();
        assert!(e.code == "no_edges" && !e.fix.contains("front"), "{}", e.fix);
    }
    #[test]
    fn lines_beside_a_round_are_not_edges_unless_asked_for() {
        let op = serde_json::from_value(serde_json::json!({"op":"box","size":[1.,1.,1.],"round":0.1})).unwrap();
        let s = crate::kernel::shapes::build(&op).unwrap();
        assert_eq!(select(&s, &word("all")).unwrap_err().code, "already_round");
        let asked = EdgeQuery::Rule(EdgeRule { between: Some(["top".into(), "round".into()]), ..EdgeRule::default() });
        assert!(!select(&s, &asked).unwrap().is_empty());
        // A cut through the round leaves real edges, and only those are picked.
        let half = crate::kernel::csg::slice(&s, DVec3::ZERO, DVec3::Y, None).unwrap();
        let rim = select(&half, &word("all")).unwrap();
        assert!(!rim.is_empty());
        assert!(rim.iter().flat_map(|c| c.points()).all(|i| half.points[i as usize].y.abs() < 1e-9));
    }
    #[test]
    fn a_shape_without_any_edge_says_so() {
        let e = select(&crate::kernel::preview::sample::sphere(1., 12), &word("all")).unwrap_err();
        assert_eq!(e.code, "no_edges");
        assert!(e.message.contains("no sharp edge") && !e.message.contains("has: ."), "{}", e.message);
        assert!(!e.fix.contains("`all`"), "{}", e.fix);
    }
    #[test]
    fn an_inner_corner_is_concave_and_misses_explain_themselves() {
        let s = prism(&[[0., 0.], [2., 0.], [2., 1.], [1., 1.], [1., 2.], [0., 2.]], true);
        let inner = select(&s, &word("concave")).unwrap();
        assert_eq!(inner.len(), 1);
        assert_eq!(chains(&s).len(), 18);
        let e = select(&s, &word("botom")).unwrap_err();
        assert_eq!((e.code.as_str(), e.fix.as_str()), ("no_edges", "`bottom`"));
        // Advice never repeats the word that just failed.
        let cube = prism(&[[0., 0.], [1., 0.], [1., 1.], [0., 1.]], true);
        let miss = select(&cube, &word("concave")).unwrap_err();
        assert_eq!((miss.code.as_str(), miss.fix.as_str()), ("no_edges", "Every edge here turns outward. Use `convex` or `all`."));
        let between = |a: &str, b: &str, axis| EdgeQuery::Rule(EdgeRule { between: Some([a.into(), b.into()]), axis, ..EdgeRule::default() });
        let fix = |q: EdgeQuery| select(&s, &q).unwrap_err().fix;
        assert_eq!(fix(between("tpo", "side.1", None)), "{ between: [\"top\", \"side.1\"] }");
        assert_eq!(fix(between("top", "bottom", None)), "{ between: [\"top\", \"side.4\"] }");
        assert!(fix(between("top", "side.0", Some(Axis::Y))).contains("other conditions"));
        assert!(e.message.contains("bottom / side.0") && e.message.contains("and 6 more"), "{}", e.message);
    }
}
