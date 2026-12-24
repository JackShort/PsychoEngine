//! Outline booleans and offsets. i_overlay does the overlay on an integer grid.
//! What comes back is matched to the input, so points keep their exact place
//! and still know whether they lie on a curve.
use super::{Area, Detail, Name, Region, Ring, finite, show};
use crate::kernel::fault::{Fault, Result};
use glam::DVec2;
use i_overlay::{
    core::{fill_rule::FillRule, overlay_rule::OverlayRule},
    float::overlay::FloatOverlay,
};
use std::collections::{HashMap, HashSet};

type Paths = Vec<Vec<[f64; 2]>>;

/// An input point, with the directions around it if it lies on a curve.
type Known = (DVec2, Option<[DVec2; 2]>);
/// Where the input points were, by grid cell.
struct Memory {
    size: f64,
    cells: HashMap<[i64; 2], Vec<Known>>,
    /// Edges that the recipe named.
    named: Vec<([DVec2; 2], Name)>,
}
impl Memory {
    fn new<'a>(rings: impl Iterator<Item = &'a Ring>) -> Self {
        let rings: Vec<&Ring> = rings.collect();
        let extent = rings.iter().flat_map(|r| &r.points).map(|p| p.abs().max_element()).fold(0., f64::max);
        let mut memory = Self { size: (extent * 1e-8).max(1e-8), cells: HashMap::new(), named: vec![] };
        for r in rings {
            for i in 0..r.len() {
                let turn = r.smooth[i].then(|| r.directions(i));
                memory.cells.entry(memory.cell(r.points[i])).or_default().push((r.points[i], turn));
                if r.names[i].is_some() {
                    memory.named.push(([r.at(i), r.at(i + 1)], r.names[i].clone()));
                }
            }
        }
        memory
    }
    fn cell(&self, p: DVec2) -> [i64; 2] {
        (p / self.size).round().to_array().map(|x| x as i64)
    }
    fn near(&self, p: DVec2) -> impl Iterator<Item = &Known> {
        let c = self.cell(p);
        (-1..=1)
            .flat_map(move |x| (-1..=1).map(move |y| [c[0] + x, c[1] + y]))
            .filter_map(|c| self.cells.get(&c))
            .flatten()
            .filter(move |(q, _)| q.distance(p) <= self.size)
    }
    /// The name of the input edge that this one is a piece of.
    fn name(&self, a: DVec2, b: DVec2) -> Name {
        let p = (a + b) * 0.5;
        let way = (b - a).normalize_or_zero();
        let on = |[c, d]: [DVec2; 2]| {
            let (e, long) = ((d - c).normalize_or_zero(), c.distance(d));
            let along = (p - c).dot(e);
            e.perp_dot(p - c).abs() <= self.size * 4. && along > 0. && along < long && e.perp_dot(way).abs() < 1e-3
        };
        self.named.iter().find(|(ends, _)| on(*ends)).and_then(|(_, name)| name.clone())
    }
    fn restore(&self, points: Vec<DVec2>) -> Ring {
        let mut r = Ring::new(points);
        for p in &mut r.points {
            if let Some((q, _)) = self.near(*p).next() {
                *p = *q;
            }
        }
        for i in 0..r.len() {
            r.names[i] = self.name(r.at(i), r.at(i + 1));
        }
        r.simplify(self.size);
        for i in 0..r.len() {
            let [a, b] = r.directions(i);
            // A tool's outline runs the other way round the hole it leaves.
            r.smooth[i] = self.near(r.points[i]).any(|(_, turn)| {
                turn.is_some_and(|[c, d]| {
                    let same = |p: DVec2, q: DVec2| p.distance(q) < 1e-3;
                    (same(a, c) && same(b, d)) || (same(a, -d) && same(b, -c))
                })
            });
        }
        r
    }
}

fn paths(regions: &[Region]) -> Paths {
    regions.iter().flat_map(Region::rings).map(path).collect()
}
fn path(r: &Ring) -> Vec<[f64; 2]> {
    r.points.iter().map(|p| p.to_array()).collect()
}

/// Lowest point first, then leftmost, so equal shapes get equal rings.
fn low(p: DVec2) -> [i64; 2] {
    super::check::cell(DVec2::new(p.y, p.x))
}
fn settle(r: &mut Ring) {
    if let Some(i) = (0..r.len()).min_by_key(|&i| (!r.ends_surface(i), low(r.points[i]))) {
        r.rotate_left(i);
    }
}

fn overlay(subject: &Paths, clip: &Paths, rule: OverlayRule, fill: FillRule, memory: &Memory) -> Region {
    let shapes = FloatOverlay::with_subj_and_clip(subject, clip).overlay(rule, fill);
    let mut out = Region::default();
    for shape in shapes {
        let mut rings = shape.into_iter().map(|c| memory.restore(c.into_iter().map(DVec2::from_array).collect()));
        let Some(mut outer) = rings.next() else { continue };
        // Slivers thinner than the grid are rounding, not shape.
        let solid = |r: &Ring| r.len() >= 3 && r.area().abs() > r.perimeter() * memory.size * 2.;
        if !solid(&outer) {
            continue;
        }
        if outer.area() < 0. {
            outer.reverse();
        }
        settle(&mut outer);
        let mut holes: Vec<Ring> = rings.filter(|r| solid(r)).collect();
        for h in &mut holes {
            if h.area() > 0. {
                h.reverse();
            }
            settle(h);
        }
        holes.sort_by_key(|h| low(h.points[0]));
        out.areas.push(Area { outer, holes });
    }
    out.areas.sort_by_key(|a| low(a.outer.points[0]));
    out
}

/// Solids need outlines whose edges bound one area each.
fn pinched(region: &Region) -> Result<()> {
    let mut seen = HashSet::new();
    for p in region.points() {
        if !seen.insert((p * 1e7).round().to_array().map(|x| x as i64)) {
            return Err(Fault::new(
                "outline_pinched",
                format!("Two parts of the outline touch at the single point [{}, {}], which no solid can follow.", show(p.x), show(p.y)),
            )
            .fix("move them until they overlap or stand clearly apart"));
        }
    }
    Ok(())
}

fn nothing(what: &str, why: &str, fix: &str) -> Box<Fault> {
    Fault::new("outline_empty", format!("The {what} of these outlines is empty{why}.")).fix(fix)
}
fn some(items: &[Region], what: &str) -> Result<()> {
    if items.is_empty() {
        return Err(Fault::new("no_items", format!("The outline {what} has no items.")).fix("give it at least one outline"));
    }
    Ok(())
}

pub fn union(items: &[Region]) -> Result<Region> {
    some(items, "union")?;
    if let [one] = items {
        return Ok(one.clone());
    }
    let memory = Memory::new(items.iter().flat_map(Region::rings));
    // An outline winds once round what it holds and not at all round its holes,
    // so a point is in one of them where the sum is not zero. All go at once:
    // one after another, a thousand holes would be read a thousand times.
    let out = overlay(&paths(items), &vec![], OverlayRule::Subject, FillRule::NonZero, &memory);
    pinched(&out)?;
    Ok(out)
}

pub fn cut(from: &Region, tools: &[Region]) -> Result<Region> {
    let memory = Memory::new(std::iter::once(from).chain(tools).flat_map(Region::rings));
    let out = match tools {
        [] => from.clone(),
        _ => overlay(&paths(std::slice::from_ref(from)), &paths(tools), OverlayRule::Difference, FillRule::NonZero, &memory),
    };
    if out.areas.is_empty() {
        return Err(nothing("cut", " because the tools cover all of it", "make the tools smaller or move them"));
    }
    pinched(&out)?;
    Ok(out)
}

pub fn intersect(items: &[Region]) -> Result<Region> {
    some(items, "intersection")?;
    let memory = Memory::new(items.iter().flat_map(Region::rings));
    let mut out = items[0].clone();
    for item in &items[1..] {
        out = overlay(&paths(&[out]), &paths(std::slice::from_ref(item)), OverlayRule::Intersect, FillRule::NonZero, &memory);
    }
    if out.areas.is_empty() {
        return Err(nothing("intersection", " because they do not overlap", "move them until they overlap"));
    }
    pinched(&out)?;
    Ok(out)
}

/// Move every edge sideways. Loops that turn inside out wind the other way
/// and are dropped by the positive fill rule (Chen and McMains 2005, "Polygon
/// Offsetting by Computing Winding Numbers").
fn grown(region: &Region, by: f64, round: bool, detail: &Detail) -> Region {
    let raw: Vec<Ring> = region.rings().map(|r| moved(r, by, round, detail)).collect();
    let memory = Memory::new(raw.iter());
    let subject: Paths = raw.iter().map(path).collect();
    overlay(&subject, &vec![], OverlayRule::Subject, FillRule::Positive, &memory)
}
fn moved(r: &Ring, by: f64, round: bool, detail: &Detail) -> Ring {
    let n = r.len();
    let mut out = Ring::default();
    for i in 0..n {
        let (p, [a, b]) = (r.at(i), r.directions(i));
        // The solid is on the left, so out is to the right.
        let (na, nb) = (-a.perp(), -b.perp());
        let turn = r.turn(i);
        let mitre = p + (na + nb) * by / (1. + na.dot(nb)).max(1e-9);
        let reach = by.abs() * libm::tan(turn.abs() * 0.5);
        if turn * by >= 0. {
            if r.smooth[i] || turn.abs() < 0.01 {
                out.push(mitre, r.smooth[i]);
            } else if round {
                let pieces = detail.pieces(by.abs(), turn);
                for k in 0..=pieces {
                    let a = turn * f64::from(k) / f64::from(pieces);
                    out.push(p + DVec2::new(libm::cos(a), libm::sin(a)).rotate(na) * by, true);
                }
            } else if turn.abs() < 2.5 {
                out.push(mitre, false);
            } else {
                // A mitre this sharp would shoot far out, so square it off.
                out.push(p + (na + a * by.signum()) * by, false);
                out.push(p + (nb - b * by.signum()) * by, false);
            }
        } else if reach < 0.5 * p.distance(r.at(i + n - 1)).min(p.distance(r.at(i + 1))) {
            out.push(mitre, r.smooth[i]);
        } else {
            out.push(p + na * by, false);
            out.push(p, false);
            out.push(p + nb * by, false);
        }
        // What the last of these points starts is the moved edge.
        if let Some(name) = out.names.last_mut() {
            *name = r.names[i].clone();
        }
    }
    out
}

pub fn offset(region: &Region, by: f64, round: bool, detail: &Detail) -> Result<Region> {
    finite("by", &[by])?;
    if by == 0. {
        return Ok(region.clone());
    }
    let out = grown(region, by, round, detail);
    if out.areas.is_empty() {
        // The largest inset that leaves something, by halving.
        let (mut low, mut high) = (0., by.abs());
        for _ in 0..30 {
            let middle = (low + high) * 0.5;
            if grown(region, -middle, round, detail).areas.is_empty() {
                high = middle;
            } else {
                low = middle;
            }
        }
        return Err(Fault::new(
            "offset_too_big",
            format!("An offset of {} leaves nothing. This outline vanishes at about {}.", show(by), show(-low)),
        )
        .fix(format!("`by: {}`", show(-(low * 0.5 * 1e4).floor() / 1e4))));
    }
    pinched(&out)?;
    Ok(out)
}
