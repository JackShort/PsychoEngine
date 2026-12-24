//! A skin stretched over a row of outlines.
use super::{
    budget,
    cross::Rows,
    curve::{hermite, slopes},
    skin::{Walls, caps, sharp, walls_at, weave},
};
use crate::kernel::{
    doc::Section,
    fault::{Fault, Result},
    profile::{CORNER, Name, Region, Ring, SMALLEST, TOLERANCE, count, finite, matched, show, spread_out, unseen},
    solid::Solid,
};
use glam::{DMat3, DVec2, DVec3};

/// Points of one ring in every section, matched one to one.
struct Column {
    rings: Vec<Vec<DVec2>>,
    /// A corner in any section divides the skin along its whole length.
    corners: Vec<bool>,
    /// What the recipe calls the skin from each point to the next.
    names: Vec<Name>,
}

/// The rotation of `b` that puts its points nearest to those of `a`.
fn turned(a: &[DVec2], b: &[DVec2]) -> usize {
    let settle = |p: &[DVec2]| -> Vec<DVec2> {
        let c = p.iter().sum::<DVec2>() / p.len() as f64;
        let size = (p.iter().map(|q| q.distance_squared(c)).sum::<f64>() / p.len() as f64).sqrt().max(1e-12);
        p.iter().map(|q| (*q - c) / size).collect()
    };
    let (a, b) = (settle(a), settle(b));
    let n = a.len();
    let gap = |k: usize| (0..n).map(|i| a[i].distance_squared(b[(i + k) % n])).sum::<f64>();
    let mut best = (0, gap(0) - 1e-6);
    for k in 1..n {
        let g = gap(k);
        if g < best.1 {
            best = (k, g);
        }
    }
    best.0
}

/// A ring measured from a chosen start, so that other rings can be read at
/// the same places.
struct Measured {
    points: Vec<DVec2>,
    /// Where each point is, from 0 up. The whole ring is `whole` long.
    at: Vec<f64>,
    corner: Vec<bool>,
    names: Vec<Name>,
    whole: f64,
}
impl Measured {
    /// By share of the length, from where a ray out of the middle leaves the
    /// ring.
    fn by_length(r: &Ring, ray: DVec2) -> Self {
        let n = r.len();
        let total = r.perimeter();
        let mut walked = 0.;
        let mut out = Self { points: r.points.clone(), at: vec![], corner: sharp(r), names: r.names.clone(), whole: 1. };
        for i in 0..n {
            out.at.push(walked / total);
            walked += r.at(i).distance(r.at(i + 1));
        }
        let c = out.middle();
        let mut start = (0., f64::NEG_INFINITY);
        for i in 0..n {
            // Turned so that the ray is +x.
            let (a, b) = (r.at(i) - c, r.at(i + 1) - c);
            let turn = |p: DVec2| DVec2::new(p.dot(ray), ray.perp_dot(p));
            let (a, b) = (turn(a), turn(b));
            if a.y <= 0. && b.y > 0. {
                let t = -a.y / (b.y - a.y);
                let x = a.x + (b.x - a.x) * t;
                if x > start.1 {
                    start = (out.at[i] + t * a.distance(b) / total, x);
                }
            }
        }
        out.shift(start.0);
        out
    }
    fn even(&self, shift: f64) -> impl Iterator<Item = DVec2> + '_ {
        const SAMPLES: u32 = 96;
        (0..SAMPLES).map(move |i| self.read((f64::from(i) / f64::from(SAMPLES) * self.whole + shift).rem_euclid(self.whole)))
    }
    fn middle(&self) -> DVec2 {
        self.even(0.).sum::<DVec2>() / self.even(0.).count() as f64
    }
    /// Move the start along the ring.
    fn shift(&mut self, by: f64) {
        for a in &mut self.at {
            *a = (*a - by).rem_euclid(self.whole);
            // Rounding must not send the start to the far end.
            if *a > self.whole * (1. - 1e-12) {
                *a = 0.;
            }
        }
        let first = (0..self.at.len()).min_by(|&a, &b| self.at[a].total_cmp(&self.at[b])).unwrap_or(0);
        self.points.rotate_left(first);
        self.at.rotate_left(first);
        self.corner.rotate_left(first);
        self.names.rotate_left(first);
    }
    /// How far two rings lie apart after shifting one, ignoring their size and
    /// place.
    fn gap(&self, other: &Self, shift: f64) -> f64 {
        let settle = |points: Vec<DVec2>| {
            let c = points.iter().sum::<DVec2>() / points.len() as f64;
            let size = (points.iter().map(|p| p.distance_squared(c)).sum::<f64>() / points.len() as f64).sqrt().max(1e-12);
            points.into_iter().map(|p| (p - c) / size).collect::<Vec<_>>()
        };
        let (a, b) = (settle(self.even(shift).collect()), settle(other.even(0.).collect()));
        a.iter().zip(&b).map(|(a, b)| a.distance_squared(*b)).sum()
    }
    /// Move the start to where the two rings lie closest, unless they already
    /// agree about as well as they can.
    fn align(&mut self, other: &Self) {
        let gap = |shift: f64| self.gap(other, shift);
        let step = self.whole / 96.;
        let mut best = (0., gap(0.));
        for i in 1..96 {
            let g = gap(f64::from(i) * step);
            if g < best.1 - 1e-6 {
                best = (f64::from(i) * step, g);
            }
        }
        let (mut low, mut high) = (best.0 - step, best.0 + step);
        for _ in 0..60 {
            let (a, b) = (low + (high - low) * 0.382, low + (high - low) * 0.618);
            if gap(a) <= gap(b) { high = b } else { low = a }
        }
        let fine = (low + high) * 0.5;
        if gap(fine) < gap(0.) * 0.9 - 1e-6 {
            self.shift(fine);
        }
    }
    /// By corner, then by share of the length to the next one.
    fn by_corner(r: &Ring, list: &[usize], first: usize) -> Self {
        let mut out = Self { points: vec![], at: vec![], corner: vec![], names: vec![], whole: list.len() as f64 };
        let n = r.len();
        for k in 0..list.len() {
            let (from, to) = (list[(first + k) % list.len()], list[(first + k + 1) % list.len()]);
            let steps = if list.len() == 1 { n } else { (to + n - from) % n };
            let edges: Vec<f64> = (0..steps).map(|i| r.at(from + i).distance(r.at(from + i + 1))).collect();
            let total: f64 = edges.iter().sum();
            let mut walked = 0.;
            for (i, e) in edges.iter().enumerate() {
                out.points.push(r.at(from + i));
                out.at.push(k as f64 + walked / total);
                out.corner.push(i == 0);
                out.names.push(r.names[(from + i) % n].clone());
                walked += e;
            }
        }
        out
    }
    fn read(&self, at: f64) -> DVec2 {
        let n = self.at.len();
        let j = self.at.partition_point(|&x| x <= at);
        let (a, b) = ((j + n - 1) % n, j % n);
        let from = if j == 0 { self.at[a] - self.whole } else { self.at[a] };
        let to = if j == n { self.at[b] + self.whole } else { self.at[b] };
        self.points[a].lerp(self.points[b], ((at - from) / (to - from).max(1e-12)).clamp(0., 1.))
    }
}

/// Shortest way from b to a around a ring of this length.
fn wrap(d: f64, whole: f64) -> f64 {
    d - (d / whole).round() * whole
}
/// Read a map between two rings of equal length, given at some places as
/// (from, step to add), linearly in between.
fn bent(pairs: &[(f64, f64)], at: f64, whole: f64) -> f64 {
    let ahead = |x: f64| (x - at).rem_euclid(whole);
    let behind = |x: f64| (at - x).rem_euclid(whole);
    let next = pairs.iter().min_by(|a, b| ahead(a.0).total_cmp(&ahead(b.0)));
    let last = pairs.iter().min_by(|a, b| behind(a.0).total_cmp(&behind(b.0)));
    let (Some(next), Some(last)) = (next, last) else { return at };
    let (u, v) = (behind(last.0), ahead(next.0));
    at + if u + v < 1e-12 { last.1 } else { (last.1 * v + next.1 * u) / (u + v) }
}

/// One place around the skin, and the point each section already has there.
struct Place {
    at: f64,
    corner: bool,
    own: Vec<Option<usize>>,
}

/// Read every ring at the places where any of them has a point. Corners that
/// are close enough pair up, then points on curves do the same between them.
fn merged(list: &[Measured]) -> Column {
    let whole = list[0].whole;
    let count = |m: &Measured, corner: bool| m.corner.iter().filter(|&&c| c == corner).count();
    let mut places: Vec<Place> = vec![];
    // For each section, (place, own position minus place) of the pairs so far.
    let mut pairs: Vec<Vec<(f64, f64)>> = vec![vec![]; list.len()];
    for corner in [true, false] {
        let mut order: Vec<usize> = (0..list.len()).collect();
        order.sort_by_key(|&s| (std::cmp::Reverse(count(&list[s], corner)), s));
        let most = list.iter().map(|m| if corner { count(m, true) } else { m.points.len() }).max().unwrap_or(1).max(1);
        let room = 0.34 * whole / most as f64;
        for s in order {
            let m = &list[s];
            // Where each point would be, after the corners moved.
            let back: Vec<(f64, f64)> = pairs[s].iter().map(|&(p, d)| (p + d, -d)).collect();
            let marks: Vec<(usize, f64)> =
                (0..m.points.len()).filter(|&i| m.corner[i] == corner).map(|i| (i, bent(&back, m.at[i], whole))).collect();
            let mut near: Vec<(f64, usize, usize)> = vec![];
            for (k, &(_, at)) in marks.iter().enumerate() {
                near.extend(places.iter().enumerate().map(|(p, x)| (wrap(at - x.at, whole).abs(), k, p)).filter(|x| x.0 <= room));
            }
            near.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
            let mut done = vec![false; marks.len()];
            for (_, k, p) in near {
                let (i, _) = marks[k];
                let (at, step) = (places[p].at, wrap(m.at[i] - places[p].at, whole));
                // Points must stay in order around the ring.
                let ordered = pairs[s].iter().all(|&(q, d)| {
                    let gap = wrap(at - q, whole);
                    gap * (gap + step - d) > 0.
                });
                if !done[k] && places[p].own[s].is_none() && ordered {
                    done[k] = true;
                    places[p].own[s] = Some(i);
                    places[p].corner |= corner;
                    pairs[s].push((at, step));
                }
            }
            for (_, &(i, at)) in done.iter().zip(&marks).filter(|(done, _)| !**done) {
                let at = at.rem_euclid(whole);
                let mut own = vec![None; list.len()];
                own[s] = Some(i);
                places.push(Place { at, corner, own });
                pairs[s].push((at, wrap(m.at[i] - at, whole)));
            }
        }
    }
    places.sort_by(|a, b| a.at.total_cmp(&b.at));
    let rings = (0..list.len())
        .map(|s| {
            let read = |p: &Place| match p.own[s] {
                Some(i) => list[s].points[i],
                None => list[s].read(bent(&pairs[s], p.at, whole).rem_euclid(whole)),
            };
            places.iter().map(read).collect()
        })
        .collect();
    // Names come from the first section that has any, and hold until its next
    // point.
    let mut names = vec![None; places.len()];
    if let Some(s) = list.iter().position(|m| m.names.iter().any(Option::is_some)) {
        let own = |p: &Place| p.own[s].map(|i| list[s].names[i].clone());
        let mut now = places.iter().rev().find_map(own).flatten();
        for (name, p) in names.iter_mut().zip(&places) {
            now = own(p).unwrap_or(now);
            name.clone_from(&now);
        }
    }
    Column { rings, corners: places.iter().map(|p| p.corner).collect(), names }
}

fn column(rings: &[&Ring]) -> Column {
    let n = rings[0].len();
    let corners: Vec<Vec<bool>> = rings.iter().map(|r| sharp(r)).collect();
    let any = |shift: &[usize]| (0..n).map(|i| (0..rings.len()).any(|s| corners[s][(i + shift[s]) % n])).collect::<Vec<_>>();
    if rings.iter().all(|r| r.len() == n) && n <= 512 {
        let shift: Vec<usize> = rings.iter().map(|r| turned(&rings[0].points, &r.points)).collect();
        let count = corners[0].iter().filter(|c| **c).count();
        let all = any(&shift);
        // Points pair up when their corners do.
        if all.iter().filter(|c| **c).count() == count {
            let from = rings.iter().zip(&shift).find(|(r, _)| r.names.iter().any(Option::is_some));
            let names = from.map_or(vec![None; n], |(r, k)| (0..n).map(|i| r.names[(i + k) % n].clone()).collect());
            let rings = rings.iter().zip(&shift).map(|(r, k)| (0..n).map(|i| r.at(i + k)).collect()).collect();
            return Column { rings, corners: all, names };
        }
    }
    let lists: Vec<Vec<usize>> = corners.iter().map(|c| (0..c.len()).filter(|&i| c[i]).collect()).collect();
    let count = lists[0].len();
    if count > 0 && lists.iter().all(|l| l.len() == count) {
        let at = |s: usize| lists[s].iter().map(|&i| rings[s].at(i)).collect::<Vec<_>>();
        let first = at(0);
        let list: Vec<Measured> =
            (0..rings.len()).map(|s| Measured::by_corner(rings[s], &lists[s], turned(&first, &at(s)))).collect();
        return merged(&list);
    }
    // Measure from the side where the outlines agree best, so that shapes with
    // a mirror line keep it.
    let from = |ray: DVec2| -> (f64, Vec<Measured>) {
        let list: Vec<Measured> = rings.iter().map(|r| Measured::by_length(r, ray)).collect();
        (list.windows(2).map(|w| w[1].gap(&w[0], 0.)).sum(), list)
    };
    let mut best = from(DVec2::Y);
    for ray in [DVec2::X, DVec2::NEG_Y, DVec2::NEG_X] {
        let next = from(ray);
        if next.0 < best.0 - 1e-6 {
            best = next;
        }
    }
    let mut list = best.1;
    for i in 1..list.len() {
        let (done, rest) = list.split_at_mut(i);
        rest[0].align(&done[i - 1]);
    }
    merged(&list)
}

pub fn loft(sections: &[Section], smooth: bool, segments: Option<u32>) -> Result<Solid> {
    let last = sections.len().saturating_sub(1);
    let Plan { rows, bands, regions, walls, names, .. } = plan(sections, smooth, segments)?;
    // Triangles of each end come from its own outline.
    let point = [0, last].map(|i| sections[i].scale == 0.);
    let flat = [caps_of(&regions[0], point[0])?, caps_of(&regions[last], point[1])?];
    // Points that a small row can spare, by the size of the whole loft.
    let wide = rows.iter().map(|r| spread(r)).fold(0., f64::max);
    let thin = if segments.is_some() { 0. } else { unseen(wide) * 0.75 };
    let mut s = weave(&rows, &walls, &bands, Some(&flat), names, false, thin)?;
    if s.volume() < 0. {
        s.turn();
    }
    Ok(s)
}

/// Half the size of a row.
fn spread(row: &[DVec3]) -> f64 {
    let middle = row.iter().sum::<DVec3>() / row.len().max(1) as f64;
    row.iter().map(|p| p.distance(middle)).fold(0., f64::max)
}

/// Everything about a loft but its skin.
struct Plan {
    rows: Vec<Vec<DVec3>>,
    bands: Vec<usize>,
    /// The section that each step between rows starts from.
    spans: Vec<usize>,
    regions: Vec<Region>,
    walls: Walls,
    names: [&'static str; 2],
}
/// Where each row of points lies, and the section below each step.
pub fn rows(sections: &[Section], smooth: bool, segments: Option<u32>) -> Result<(Rows, Vec<usize>)> {
    let p = plan(sections, smooth, segments)?;
    Ok((Rows { rows: p.rows }, p.spans))
}
/// The skin above two sections meets at `at`. Far apart that is a loft that
/// comes back to itself, and otherwise a fault.
pub fn meets(spans: [usize; 2], count: usize, at: DVec3) -> Result<String> {
    let (a, b) = (spans[0].min(spans[1]), spans[0].max(spans[1]));
    if b > a + 2 {
        return Ok(format!("The skin above `sections[{a}]` passes through the skin above `sections[{b}]`"));
    }
    let end = (b + 1).min(count - 1);
    Err(Fault::new(
        "loft_crosses",
        format!("The skin between `sections[{a}]` and `sections[{end}]` passes through itself near {}.", super::cross::place(at)),
    )
    .fix(if a == b {
        format!("add a section halfway between `sections[{a}]` and `sections[{end}]` with an outline between the two, or turn them less against each other")
    } else {
        format!("move `sections[{b}]` further from its neighbours, or turn it less")
    }))
}

fn plan(sections: &[Section], smooth: bool, segments: Option<u32>) -> Result<Plan> {
    count("segments", segments, 1, 256)?;
    if sections.len() < 2 {
        return Err(Fault::new("loft_too_short", format!("The loft has {} sections. It needs at least 2.", sections.len()))
            .fix("add a section at the other end"));
    }
    let last = sections.len() - 1;
    for (i, s) in sections.iter().enumerate() {
        finite(&format!("sections[{i}].at"), &s.at)?;
        finite(&format!("sections[{i}].rotate"), &s.rotate)?;
        finite(&format!("sections[{i}].scale"), &[s.scale])?;
        if s.scale < 0. || (s.scale == 0. && i != 0 && i != last) {
            return Err(Fault::new(
                "scale_range",
                format!("`sections[{i}].scale` is {}. It must be greater than 0. Only the first or last section may shrink to 0.", show(s.scale)),
            )
            .fix("`scale: 1`"));
        }
    }
    if sections.iter().all(|s| s.scale == 0.) {
        return Err(Fault::new("scale_range", "Every section has scale 0, which leaves nothing.").fix("`scale: 1`"));
    }
    let profiles: Vec<_> = sections.iter().map(|s| &s.profile).collect();
    let regions = matched(&profiles, TOLERANCE)?;
    let shape = |r: &Region| r.areas.iter().map(|a| a.holes.len()).collect::<Vec<_>>();
    if let Some(i) = (1..regions.len()).find(|&i| shape(&regions[i]) != shape(&regions[0])) {
        let tell = |r: &Region| format!("{} areas and {} holes", r.areas.len(), shape(r).iter().sum::<usize>());
        return Err(Fault::new(
            "loft_outlines_differ",
            format!("`sections[0]` has {} but `sections[{i}]` has {}. Every section needs the same.", tell(&regions[0]), tell(&regions[i])),
        )
        .fix("loft the outside and the hole separately, then cut one from the other"));
    }

    // Match each ring with its counterparts and lay them side by side.
    let count = regions[0].rings().count();
    let columns: Vec<Column> =
        (0..count).map(|k| column(&regions.iter().filter_map(|r| r.rings().nth(k)).collect::<Vec<_>>())).collect();
    let mut resampled = regions;
    for (s, region) in resampled.iter_mut().enumerate() {
        let mut k = 0;
        for a in &mut region.areas {
            for r in std::iter::once(&mut a.outer).chain(&mut a.holes) {
                *r = Ring::new(columns[k].rings[s].clone());
                r.names.clone_from(&columns[k].names);
                k += 1;
            }
        }
    }
    let walls: Walls = walls_at(&resampled[0], |k, _| columns[k].corners.clone());
    let frames: Vec<(DMat3, DVec3)> = sections.iter().map(frame).collect();
    let rows: Vec<Vec<DVec3>> = resampled
        .iter()
        .zip(&frames)
        .map(|(r, (m, at))| r.points().map(|p| *at + *m * DVec3::new(p.x, 0., p.y)).collect())
        .collect();
    advance(sections, &frames, &rows)?;

    let down = {
        let d = frames[last].1 - frames[0].1;
        d.y < -0.5 * d.length()
    };
    let names = if down { ["top", "bottom"] } else { ["bottom", "top"] };
    let sections = rows.len() - 1;
    let (rows, bands, spans) = if smooth && rows.len() > 2 {
        smoothed(&rows, segments)?
    } else {
        let (rows, bands) = straight(rows, segments, smooth);
        let each = bands.len() / sections;
        let spans = (0..bands.len()).map(|i| i / each).collect();
        (rows, bands, spans)
    };
    Ok(Plan { rows, bands, spans, regions: resampled, walls, names })
}

fn caps_of(region: &Region, point: bool) -> Result<Vec<[u32; 3]>> {
    if point { Ok(vec![]) } else { caps(region) }
}

/// The outline lies in XZ, turned about X, then Y, then Z, then moved.
fn frame(s: &Section) -> (DMat3, DVec3) {
    let turn = |angle: f64, a: usize, b: usize| {
        let v = crate::kernel::profile::degrees(angle);
        let mut m = DMat3::IDENTITY;
        m.col_mut(a)[a] = v.x;
        m.col_mut(a)[b] = v.y;
        m.col_mut(b)[a] = -v.y;
        m.col_mut(b)[b] = v.x;
        m
    };
    let [x, y, z] = s.rotate;
    (turn(z, 0, 1) * turn(y, 2, 0) * turn(x, 1, 2) * s.scale, DVec3::from_array(s.at))
}

/// Every wall must leave its section on the same side.
fn advance(sections: &[Section], frames: &[(DMat3, DVec3)], rows: &[Vec<DVec3>]) -> Result<()> {
    let facing = |i: usize| {
        let mut s = sections[i].clone();
        s.scale = 1.;
        frame(&s).0.y_axis
    };
    let size = rows.iter().flatten().map(|p| p.distance(rows[0][0])).fold(0., f64::max);
    let mut way = 0.;
    for i in 0..rows.len() - 1 {
        let steps = |n: DVec3| {
            let d = rows[i].iter().zip(&rows[i + 1]).map(move |(a, b)| (*b - *a).dot(n));
            d.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)))
        };
        for (k, n) in [(i, facing(i)), (i + 1, facing(i + 1))] {
            let (lo, hi) = steps(n);
            if hi - lo < 1e-12 && hi.abs() < SMALLEST || lo.abs().max(hi.abs()) < size * 1e-7 {
                return Err(Fault::new(
                    "loft_flat",
                    format!("`sections[{i}]` and `sections[{}]` lie in the same plane, so there is nothing between them.", i + 1),
                )
                .fix(if frames[i].1 == frames[i + 1].1 {
                    "move one of them with `at`"
                } else {
                    "outlines lie flat in XZ. For a loft along X use `rotate: [-90, -90, 0]`, and along Z use `rotate: [-90, 0, 0]`. Both keep the outline's second coordinate up"
                }));
            }
            let sign = if hi > -lo { 1. } else { -1. };
            let back = if sign > 0. { -lo } else { hi };
            if back > size * 1e-9 {
                return Err(Fault::new(
                    "loft_crosses",
                    format!("Part of the skin between `sections[{i}]` and `sections[{}]` starts out backwards by {} m, so the sections cut through each other at `sections[{k}]`.", i + 1, show(back)),
                )
                .fix("move the sections further apart, or turn them less"));
            }
            if way * sign < 0. {
                return Err(Fault::new(
                    "loft_crosses",
                    format!("The loft turns back on itself at `sections[{k}]`."),
                )
                .fix("list the sections in order from one end to the other, each turned to face along the loft"));
            }
            way = sign;
        }
    }
    Ok(())
}

fn straight(rows: Vec<Vec<DVec3>>, segments: Option<u32>, smooth: bool) -> (Vec<Vec<DVec3>>, Vec<usize>) {
    let n = segments.unwrap_or(1) as usize;
    let mut bands = vec![];
    let mut band = 0;
    let mut out = vec![rows[0].clone()];
    for i in 0..rows.len() - 1 {
        if i > 0 && !smooth {
            let bent = |j: usize| {
                let (a, b) = (rows[i][j] - rows[i - 1][j], rows[i + 1][j] - rows[i][j]);
                libm::atan2(a.cross(b).length(), a.dot(b)) > CORNER + 1e-9
            };
            band += usize::from((0..rows[i].len()).any(bent));
        }
        for k in 1..=n {
            let t = k as f64 / n as f64;
            out.push(rows[i].iter().zip(&rows[i + 1]).map(|(a, b)| if k == n { *b } else { a.lerp(*b, t) }).collect());
            bands.push(band);
        }
    }
    (out, bands)
}

/// The rows, and two lists of row numbers.
type Smooth = (Vec<Vec<DVec3>>, Vec<usize>, Vec<usize>);
/// A curved skin through every section.
fn smoothed(rows: &[Vec<DVec3>], segments: Option<u32>) -> Result<Smooth> {
    let width = rows[0].len();
    let mut knots = vec![0.];
    for w in rows.windows(2) {
        let mean = w[0].iter().zip(&w[1]).map(|(a, b)| a.distance(*b)).sum::<f64>() / width as f64;
        knots.push(knots[knots.len() - 1] + mean.max(1e-9));
    }
    let tangents: Vec<Vec<DVec3>> = (0..width)
        .map(|j| {
            let [x, y, z] = [0, 1, 2].map(|k| slopes(&knots, &rows.iter().map(|r| r[j][k]).collect::<Vec<_>>()));
            (0..rows.len()).map(|i| DVec3::new(x[i], y[i], z[i])).collect()
        })
        .collect();
    let size = rows.iter().flatten().map(|p| p.distance(rows[0][0])).fold(0., f64::max);
    let gap = (TOLERANCE * 2.).max(size * 0.001);
    let mut out = vec![rows[0].clone()];
    let mut spans = vec![];
    for i in 0..rows.len() - 1 {
        let h = knots[i + 1] - knots[i];
        let bend = (0..width)
            .map(|j| {
                let d = (rows[i + 1][j] - rows[i][j]) / h;
                (tangents[j][i] - d).length().max((tangents[j][i + 1] - d).length()) * h
            })
            .fold(0., f64::max);
        let at = match segments {
            Some(n) => (1..n).map(|k| f64::from(k) / f64::from(n)).collect(),
            // Rows lie closer where the skin bends more, as on a curve.
            None => {
                let most = (0.5 * bend / gap).sqrt().ceil().clamp(1., 24.);
                let pull = |t: f64| {
                    let second = |j: usize| {
                        let d = (rows[i + 1][j] - rows[i][j]) / h;
                        ((d - tangents[j][i]) * (4. - 6. * t) + (tangents[j][i + 1] - d) * (6. * t - 2.)).length() * h
                    };
                    ((0..width).map(second).fold(0., f64::max) / (8. * gap)).sqrt()
                };
                spread_out(pull, most, 1., most)
            }
        };
        let n = at.len() + 1;
        spans.resize(spans.len() + n, i);
        for (k, t) in at.into_iter().chain([1.]).enumerate() {
            let k = k + 1;
            out.push(
                (0..width)
                    .map(|j| {
                        let (a, b, ma, mb) = (rows[i][j], rows[i + 1][j], tangents[j][i], tangents[j][i + 1]);
                        if k == n { b } else { DVec3::from_array([0, 1, 2].map(|c| hermite(a[c], b[c], ma[c], mb[c], h, t))) }
                    })
                    .collect(),
            );
        }
    }
    budget(out.len() * width * 2)?;
    let bands = vec![0; out.len() - 1];
    Ok((out, bands, spans))
}
