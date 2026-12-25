//! Outlines made from a few numbers.
use super::{Area, Detail, Name, Region, Ring, check, count, degrees, finite, positive, round, show, show_most, slight};
use crate::kernel::{
    doc::Segment,
    fault::{Fault, Result},
};
use glam::DVec2;
use std::{
    f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_4, PI, TAU},
    sync::Arc,
};

/// Large circles may leave this share of their radius as a gap.
const RELATIVE: f64 = 0.0025;
/// Neighbouring pieces of an outline that turn less than this join smoothly.
const TANGENT: f64 = 0.0524; // 3 degrees

/// Segments of a full circle: a multiple of four, so that it touches its bounds
/// on both axes. A 4 mm bolt gets 8 and a 0.3 m drum gets 48.
pub fn circle_count(radius: f64, tolerance: f64) -> u32 {
    let gap = (tolerance / radius).clamp(RELATIVE, 1.);
    let n = PI / libm::acos(1. - gap);
    ((n / 4. - 1e-9).ceil() as u32).max(2) * 4
}

/// The largest gap that does not show on a round shape this wide. Every curve
/// of the shape may leave as much, so its small features need fewer segments.
pub fn unseen(radius: f64) -> f64 {
    super::TOLERANCE.max(RELATIVE * radius)
}

/// The direction `part / whole` of a turn, mirrored exactly between octants.
pub fn unit(part: u32, whole: u32) -> DVec2 {
    fn reduce(p: u64, q: u64) -> DVec2 {
        if 2 * p > q {
            let v = reduce(q - p, q);
            DVec2::new(v.x, -v.y)
        } else if 4 * p > q {
            let v = reduce(q - 2 * p, 2 * q);
            DVec2::new(-v.x, v.y)
        } else if 8 * p > q {
            let v = reduce(q - 4 * p, 4 * q);
            DVec2::new(v.y, v.x)
        } else if 8 * p == q {
            DVec2::splat(FRAC_1_SQRT_2)
        } else {
            let a = TAU * p as f64 / q as f64;
            DVec2::new(libm::cos(a), libm::sin(a))
        }
    }
    reduce(u64::from(part % whole), u64::from(whole))
}
/// Signed angle from one direction to another. Left is positive.
fn turn(a: DVec2, b: DVec2) -> f64 {
    libm::atan2(a.perp_dot(b), a.dot(b))
}
/// Through `libm`, which gives the same bits on every platform.
fn polar(radius: f64, angle: f64) -> DVec2 {
    DVec2::new(libm::cos(angle), libm::sin(angle)) * radius
}

pub fn ellipse(radii: [f64; 2], segments: Option<u32>, name: &str, detail: &Detail) -> Result<Region> {
    for r in radii {
        positive(name, r)?;
    }
    count("segments", segments, 3, 1024)?;
    let wide = radii[0].max(radii[1]);
    let n = segments.unwrap_or_else(|| detail.pieces(wide, TAU).div_ceil(4) * 4);
    Ok(Region::one(Ring::curve((0..n).map(|i| unit(i, n) * DVec2::from_array(radii)).collect())))
}

pub fn rect(size: [f64; 2], radius: f64, detail: &Detail) -> Result<Region> {
    positive("size[0]", size[0])?;
    positive("size[1]", size[1])?;
    let h = DVec2::from_array(size) * 0.5;
    let ring = Ring::new(vec![-h, DVec2::new(h.x, -h.y), h, DVec2::new(-h.x, h.y)]);
    Ok(Region::one(rounded(ring, radius, h.min_element(), "half the shorter side", detail)?))
}

pub fn ngon(sides: u32, radius: f64, round: f64, detail: &Detail) -> Result<Region> {
    positive("radius", radius)?;
    count("sides", Some(sides), 3, 1024)?;
    // Flat side down, starting at its left end.
    let points = (0..sides).map(|i| unit(2 * i + 2 * sides - 1, 2 * sides)).map(|v| DVec2::new(v.y, -v.x) * radius).collect();
    let most = radius * libm::cos(PI / f64::from(sides));
    Ok(Region::one(rounded(Ring::new(points), round, most, "the distance from the centre to a side", detail)?))
}
fn rounded(ring: Ring, radius: f64, most: f64, what: &str, detail: &Detail) -> Result<Ring> {
    let radius = slight("round", radius)?;
    if radius == 0. {
        return Ok(ring);
    }
    if radius > most * (1. + 1e-9) {
        return Err(Fault::new(
            "round_too_big",
            format!("`round` is {}. The largest that fits is {}, {what}.", show(radius), show_most(most)),
        )
        .fix(format!("`round: {}`", show_most(most))));
    }
    Ok(round::corners(&ring, radius.min(most), detail))
}

pub fn star(points: u32, outer: f64, inner: f64) -> Result<Region> {
    count("points", Some(points), 2, 512)?;
    positive("outer", outer)?;
    positive("inner", inner)?;
    if inner >= outer {
        return Err(Fault::new(
            "star_inside_out",
            format!("`inner` is {} and `outer` is {}. `inner` must be the smaller one.", show(inner), show(outer)),
        )
        .fix(format!("`inner: {}`", show(outer * 0.5))));
    }
    let n = points * 2;
    // The first point is straight up.
    let ring = (0..n).map(|i| unit(i, n).perp() * if i % 2 == 0 { outer } else { inner }).collect();
    Ok(Region::one(Ring::new(ring)))
}

pub fn slot(length: f64, width: f64, detail: &Detail) -> Result<Region> {
    positive("length", length)?;
    positive("width", width)?;
    if length < width {
        return Err(Fault::new(
            "slot_too_short",
            format!(
                "`length` is {} and `width` is {}. `length` includes both round ends, so it must be at least `width`.",
                show(length),
                show(width)
            ),
        )
        .fix(format!("`length: {}, width: {}`", show(width), show(length))));
    }
    if length - width < 1e-7 {
        return ellipse([width * 0.5; 2], None, "width", detail);
    }
    rect([length, width], width * 0.5, detail)
}

/// Involute teeth with a 20 degree pressure angle. `radius` reaches the tips.
pub fn gear(teeth: u32, radius: f64, depth: f64, bore: f64, detail: &Detail) -> Result<Region> {
    count("teeth", Some(teeth), 3, 512)?;
    positive("radius", radius)?;
    positive("depth", depth)?;
    super::not_negative("bore", bore)?;
    let root = radius - depth;
    if root < radius * 0.1 {
        return Err(Fault::new(
            "teeth_too_deep",
            format!("`depth` is {} on a gear of radius {}. It must be less than {}.", show(depth), show(radius), show_most(radius * 0.9)),
        )
        .fix(format!("`depth: {}`, the usual depth for {teeth} teeth", show((2.25 * 2. * radius / f64::from(teeth + 2)).min(radius * 0.5)))));
    }
    if bore >= root {
        return Err(Fault::new(
            "bore_too_big",
            format!("`bore` is {}. The teeth start at radius {}, so it must be smaller than that.", show(bore), show(root)),
        )
        .fix(format!("`bore: {}`", show_most(root * 0.6))));
    }
    // Standard proportions: 1 module above the pitch circle, 1.25 below.
    let pitch = radius - depth / 2.25;
    let half = FRAC_PI_2 / f64::from(teeth);
    let base = pitch * libm::cos(PI / 9.);
    let involute = |r: f64| {
        let a = libm::acos((base / r).min(1.));
        libm::tan(a) - a
    };
    // Half the tooth's angle at a radius.
    let raw = |r: f64| half + involute(pitch) - involute(r);
    // Teeth finer or deeper than standard would end in a point or close the
    // gap between them, so lean the flanks less.
    let shrink = |spread: f64, room: f64| if spread > room { room / spread } else { 1. };
    let up = shrink(half - raw(radius), half * 0.6);
    let down = shrink(raw(root) - half, half * 0.6);
    let width = |r: f64| half + (raw(r) - half) * if r > pitch { up } else { down };

    // A fillet of 0.38 modules joins the flank to the root circle.
    let gap = |w: f64| 2. * (2. * half - w);
    let fillet = (depth / 2.25 * 0.38).min(root * gap(width(root)) * 0.45);
    let start = root + fillet;
    let mut flank: Vec<DVec2> = (0..2)
        .map(|i| degrees(45. * f64::from(i)))
        .map(|v| (start - v.x * fillet, (1. - v.y) * fillet))
        .map(|(r, side)| DVec2::new(r, width(r) + side / r))
        .collect();
    let foot = start.max(base.min(pitch));
    if foot > start + depth * 0.05 {
        flank.push(DVec2::new(start, width(start)));
    }
    flank.extend((0..=3).map(|i| foot + (radius - foot) * f64::from(i) / 3.).map(|r| DVec2::new(r, width(r))));
    let tip = detail.pieces(radius, 2. * width(radius));
    let low = flank[0].y;
    let valley = detail.pieces(root, gap(low));
    let mut ring = Ring::default();
    for t in 0..teeth {
        // The first tooth points up.
        let middle = unit(t, teeth).perp();
        let mut put = |r: f64, a: f64, smooth| ring.push(polar(r, a).rotate(middle), smooth);
        for (i, f) in flank.iter().enumerate() {
            put(f.x, -f.y, i + 1 < flank.len());
        }
        let w = width(radius);
        for i in 1..tip {
            put(radius, w * (2. * f64::from(i) / f64::from(tip) - 1.), true);
        }
        for (i, f) in flank.iter().enumerate().rev() {
            put(f.x, f.y, i + 1 < flank.len());
        }
        for i in 1..valley {
            put(root, low + gap(low) * f64::from(i) / f64::from(valley), true);
        }
    }
    let mut holes = vec![];
    if bore > 0. {
        let mut hole = ellipse([bore; 2], None, "bore", detail)?.areas.remove(0).outer;
        hole.reverse();
        holes.push(hole);
    }
    Ok(Region { areas: vec![Area { outer: ring, holes }] })
}
pub fn outline(start: [f64; 2], segments: &[Segment], detail: &Detail) -> Result<Region> {
    finite("start", &start)?;
    if segments.is_empty() {
        return Err(Fault::new("outline_empty", "The outline has a start but no segments.")
            .fix("add at least two lines, or one line and an arc"));
    }
    let start = DVec2::from_array(start);
    let mut ring = Ring::default();
    // Directions where each piece begins and ends, to see which joins are smooth.
    let mut ends: Vec<(usize, DVec2, DVec2)> = vec![];
    let mut from = start;
    for (i, s) in segments.iter().enumerate() {
        let name = format!("segments[{i}]");
        finite(&name, &s.end())?;
        let end = DVec2::from_array(s.end());
        let at = ring.len();
        ring.push(from, false);
        let (first, last) = match s {
            Segment::Line { .. } => {
                if from.distance(end) < 1e-7 {
                    ring.points.pop();
                    ring.smooth.pop();
                    ring.names.pop();
                    continue;
                }
                (end - from, end - from)
            }
            Segment::Arc { through, .. } => {
                finite(&name, through)?;
                arc(&mut ring, from, DVec2::from_array(*through), end, &name, detail)?
            }
            Segment::Curve { controls, .. } => curve(&mut ring, from, controls, end, &name, detail)?,
        };
        let called: Name = s.name().map(Arc::from);
        ring.names[at..].fill(called);
        ends.push((at, first, last));
        from = end;
    }
    if from.distance(start) > 1e-7 {
        ends.push((ring.len(), start - from, start - from));
        ring.push(from, false);
    }
    for i in 0..ends.len() {
        let (at, first, _) = ends[i];
        let last = ends[(i + ends.len() - 1) % ends.len()].2;
        ring.smooth[at] = turn(last, first).abs() < TANGENT;
    }
    check::ring(&mut ring, "outline")?;
    Ok(Region::one(ring))
}

/// Points after `a` and before `b`. Returns the directions at both ends.
fn arc(ring: &mut Ring, a: DVec2, m: DVec2, b: DVec2, name: &str, detail: &Detail) -> Result<(DVec2, DVec2)> {
    let (p, q) = (m - a, b - a);
    let cross = p.perp_dot(q);
    if q.length() < 1e-7 || p.length() < 1e-7 || m.distance(b) < 1e-7 {
        return Err(Fault::new(
            "arc_points_repeat",
            format!("`{name}` is an arc whose start, `through` and `end` are not three different points."),
        )
        .fix("end the arc somewhere else, or use two arcs for a full circle"));
    }
    if cross.abs() < 1e-9 * q.length_squared() {
        if p.dot(q) > 0. && p.length_squared() < q.length_squared() {
            return Ok((q, q));
        }
        return Err(Fault::new(
            "arc_is_straight",
            format!("`{name}` is an arc, but `through` lies on the straight line past its ends, so no circle fits."),
        )
        .fix("put `through` between the start and the end, beside the line"));
    }
    let c = a + DVec2::new(q.y * p.length_squared() - p.y * q.length_squared(), p.x * q.length_squared() - q.x * p.length_squared()) / (2. * cross);
    let radius = a.distance(c);
    // From a to b the way that passes m.
    let side = cross.signum();
    let mut angle = turn(a - c, b - c) * side;
    if angle <= 0. {
        angle += TAU;
    }
    let angle = side * angle;
    let n = detail.pieces(radius, angle);
    for i in 1..n {
        ring.push(c + polar(1., angle * f64::from(i) / f64::from(n)).rotate(a - c), true);
    }
    Ok(((a - c).perp() * side, (b - c).perp() * side))
}

/// Places between 0 and 1 with an even share of `pull` between them, and as
/// many as its whole amounts to. `even` is how many even steps would do. When it
/// grows with `pull`, a larger copy of a curve has its points in the same places,
/// so sections of a loft stay in line.
pub(in crate::kernel) fn spread(pull: impl Fn(f64) -> f64, even: f64, least: f64, most: f64) -> Vec<f64> {
    const FINE: usize = 96;
    let mut sum = vec![0.];
    for i in 0..FINE {
        let at = |k: f64| pull((i as f64 + k) / FINE as f64);
        // A little everywhere, so that no stretch goes without points.
        sum.push(sum[i] + (at(0.) + 4. * at(0.5) + at(1.)) / 6. + even * 0.05);
    }
    let whole = sum[FINE];
    let n = ((whole / FINE as f64 - even * 0.05).ceil()).clamp(least, most) as usize;
    (1..n)
        .map(|i| {
            let want = whole * i as f64 / n as f64;
            let k = sum.partition_point(|&x| x < want).clamp(1, FINE);
            let share = (want - sum[k - 1]) / (sum[k] - sum[k - 1]).max(1e-300);
            ((k - 1) as f64 + share) / FINE as f64
        })
        .collect()
}

fn curve(ring: &mut Ring, a: DVec2, controls: &[[f64; 2]], b: DVec2, name: &str, detail: &Detail) -> Result<(DVec2, DVec2)> {
    for c in controls {
        finite(name, c)?;
    }
    let c: Vec<DVec2> = match controls {
        [q] => {
            let q = DVec2::from_array(*q);
            vec![a, a.lerp(q, 2. / 3.), b.lerp(q, 2. / 3.), b]
        }
        [p, q] => vec![a, DVec2::from_array(*p), DVec2::from_array(*q), b],
        _ => {
            return Err(Fault::new(
                "curve_controls",
                format!("`{name}` has {} control points. A curve takes one or two.", controls.len()),
            )
            .fix("use one control for a simple bend, two for an S"));
        }
    };
    // Wang's bound on the gap between a cubic and its chords.
    let bend = (c[0] - 2. * c[1] + c[2]).length().max((c[1] - 2. * c[2] + c[3]).length());
    let polygon = c[0].distance(c[1]) + c[1].distance(c[2]) + c[2].distance(c[3]);
    let gap = detail.tolerance.max(RELATIVE * 0.5 * polygon);
    let even = (0.75 * bend / gap).sqrt();
    let most = even.ceil().clamp(1., 256.);
    // Points go where the curve bends. Across a chord it strays by its bend
    // times the length squared over 8, so even shares of the root of the bend
    // stray evenly.
    let pull = |t: f64| {
        let s = 1. - t;
        let first = (c[1] - c[0]) * (3. * s * s) + (c[2] - c[1]) * (6. * s * t) + (c[3] - c[2]) * (3. * t * t);
        let second = (c[2] - 2. * c[1] + c[0]) * (6. * s) + (c[3] - 2. * c[2] + c[1]) * (6. * t);
        // Where the curve all but stops, its whole second derivative counts.
        let across = first.perp_dot(second).abs() / first.length().max(1e-12);
        (across.min(second.length()) / (8. * gap)).sqrt()
    };
    let least = detail.step.map_or(1., |step| (FRAC_PI_4 / step).ceil());
    for t in spread(pull, even, least, most.max(least)) {
        let s = 1. - t;
        ring.push(c[0] * (s * s * s) + c[1] * (3. * s * s * t) + c[2] * (3. * s * t * t) + c[3] * (t * t * t), true);
    }
    let direction = |from: DVec2, rest: [DVec2; 3]| {
        rest.into_iter().map(|p| p - from).find(|d| d.length() > 1e-9).unwrap_or(DVec2::X)
    };
    Ok((direction(c[0], [c[1], c[2], c[3]]), -direction(c[3], [c[2], c[1], c[0]])))
}
