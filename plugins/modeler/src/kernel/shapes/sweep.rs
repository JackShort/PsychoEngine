//! An outline carried along a path. Looking along the path, the outline's
//! first coordinate points right and its second points up.
use super::{
    budget,
    cross::Rows,
    curve::Scale,
    extrude::widest,
    path::{Stop, Trace, trace},
    skin::{Skin, Station, build, walls},
};
use crate::kernel::{
    doc::{self, Profile},
    fault::{Fault, Result},
    profile::{CORNER, Region, TOLERANCE, circle_count, degrees, finite, region, show, unseen},
    solid::Solid,
};
use glam::DVec3;

/// Between two directions, accurate near zero.
fn angle(a: DVec3, b: DVec3) -> f64 {
    libm::atan2(a.cross(b).length(), a.dot(b))
}
/// Rotate `v` as the shortest turn from direction a to direction b does.
fn swing(v: DVec3, a: DVec3, b: DVec3) -> DVec3 {
    let h = a + b;
    let l = h.length_squared();
    if l < 1e-12 { v } else { v - h * (2. * v.dot(h) / l) + b * (2. * v.dot(a)) }
}

/// Carry the up direction from one stop to the next with the least rotation
/// about the path: the double reflection method of Wang, Jüttler, Zheng and
/// Liu 2008, "Computation of Rotation Minimizing Frames".
fn carry(up: DVec3, a: &Stop, b: &Stop) -> DVec3 {
    let v1 = b.at - a.at;
    let c1 = v1.length_squared();
    if c1 < 1e-24 {
        return swing(up, a.out, b.into);
    }
    let up = up - v1 * (2. / c1 * v1.dot(up));
    let along = a.out - v1 * (2. / c1 * v1.dot(a.out));
    let v2 = b.into - along;
    let c2 = v2.length_squared();
    if c2 < 1e-24 { up } else { up - v2 * (2. / c2 * v2.dot(up)) }
}

/// Up at the start: world up, or for a path that starts vertically the
/// direction that puts the outline's first coordinate on +X.
fn first_up(d: DVec3) -> DVec3 {
    let right = if d.y.abs() > 0.95 { DVec3::X } else { d.cross(DVec3::Y) };
    let right = (right - d * d.dot(right)).normalize();
    right.cross(d)
}

/// The up direction at every stop, for the path leaving it.
fn frames(trace: &Trace, stops: &[Stop]) -> Vec<DVec3> {
    if let Some(axis) = trace.axis {
        return stops
            .iter()
            .map(|s| {
                let out = (s.at - axis * s.at.dot(axis)).normalize();
                let up = out.cross(s.out).normalize();
                if up.dot(axis) < 0. { -up } else { up }
            })
            .collect();
    }
    let mut up = vec![first_up(stops[0].out)];
    for w in stops.windows(2) {
        let v = carry(up[up.len() - 1], &w[0], &w[1]);
        let v = swing(v, w[1].into, w[1].out);
        up.push((v - w[1].out * v.dot(w[1].out)).normalize());
    }
    if trace.closed {
        // Whatever turn is left after one lap is spread along it.
        let (first, last) = (&stops[0], stops.len() - 1);
        let end = swing(carry(up[last], &stops[last], first), first.into, first.out);
        let left = libm::atan2(end.cross(up[0]).dot(first.out), end.dot(up[0]));
        for (v, s) in up.iter_mut().zip(stops) {
            let a = left * s.walked;
            *v = *v * libm::cos(a) + s.out.cross(*v) * libm::sin(a);
        }
    }
    up
}

pub fn sweep(profile: &Profile, path: &doc::Path, scale: &[f64], twist: f64, segments: Option<u32>) -> Result<Solid> {
    let plan = plan(profile, path, scale, twist, segments)?;
    let (region, closed) = (&plan.region, plan.trace.closed);
    let (bands, stations) = bands(plan.stops, plan.stations, closed);
    let skin = Skin { walls: walls(region), region, stations, bands, closed, caps: ["start", "end"], thin: if segments.is_some() { 0. } else { plan.thin } };
    build(&skin, plan.hand > 0.)
}

/// Everything about a sweep but its skin.
struct Plan {
    region: Region,
    trace: Trace,
    stops: Vec<Stop>,
    stations: Vec<Station>,
    hand: f64,
    /// How far points left out of a small row may lie from the rest.
    thin: f64,
}
/// Where each row of points lies, and the stop it belongs to.
pub fn rows(profile: &Profile, path: &doc::Path, scale: &[f64], twist: f64, segments: Option<u32>) -> Result<(Rows, Walk)> {
    let p = plan(profile, path, scale, twist, segments)?;
    let rows = p.stations.iter().map(|s| p.region.points().map(|q| s.place(q)).collect()).collect();
    Ok((Rows { rows }, Walk { length: p.trace.length(), closed: p.trace.closed, stops: p.stops }))
}
pub struct Walk {
    length: f64,
    closed: bool,
    stops: Vec<Stop>,
}

/// Two stretches of a sweep meet at `at`. Says so when they are far apart
/// along the path, and gives a fault when the path only bends too tightly
/// between them.
pub fn meets(path: &doc::Path, rows: &Rows, walk: &Walk, pair: [usize; 2], at: DVec3) -> Result<String> {
    let n = walk.stops.len();
    let [mut from, mut to] = [pair[0].min(pair[1]), pair[0].max(pair[1])];
    let run = |a: usize, b: usize| {
        let share = walk.stops[b].walked - walk.stops[a].walked;
        (if walk.closed { share.rem_euclid(1.) } else { share }) * walk.length
    };
    if walk.closed && run(to, from) < run(from, to) {
        (from, to) = (to, from);
    }
    // Each row ends one step further on.
    let last = if walk.closed { (to + 1) % n } else { (to + 1).min(n - 1) };
    let between = (0..n).map(|k| (from + k) % n).take_while(|&k| k != last);
    let turn: f64 = between.map(|k| {
        let (s, t) = (&walk.stops[k], &walk.stops[(k + 1) % n]);
        angle(s.out, t.into) + if k == from { 0. } else { angle(s.into, s.out) }
    }).sum();
    let reach = |k: usize| rows.rows[k].iter().map(|p| p.distance(walk.stops[k].at)).fold(0., f64::max);
    let wide = reach(from).max(reach(to));
    let length = run(from, last);
    if length > wide * 8. {
        let [a, b] = [walk.stops[from].at, walk.stops[to].at];
        let ends = !walk.closed && from == 0 && to + 2 >= n;
        return Ok(if ends {
            "The two ends of the path run into each other".into()
        } else {
            format!("The path comes back within {} m of itself, but the outline reaches {} m to each side, so it passes through itself", show(round(a.distance(b))), show(round(wide)))
        });
    }
    let radius = length / turn.max(1e-6);
    // The path's own point nearest to the middle of the bend.
    let middle = walk.stops[from].at.midpoint(walk.stops[to].at);
    let near = |list: &[[f64; 3]]| {
        let d = |p: &[f64; 3]| DVec3::from_array(*p).distance_squared(middle);
        (0..list.len()).min_by(|&a, &b| d(&list[a]).total_cmp(&d(&list[b]))).unwrap_or(0)
    };
    let least = show((wide * 1.1 * 1e3).ceil() / 1e3);
    let (which, fix) = match path {
        doc::Path::Line { points, .. } => (format!(" at `points[{}]`", near(points)), format!("use `round: {least}` or more with points far enough apart for it, or a smaller outline")),
        doc::Path::Spline { points, .. } => (
            format!(" at `points[{}]`", near(points)),
            format!("spread the points around it, so that the bend has a radius of at least {least}, or make the outline smaller"),
        ),
        doc::Path::Helix { .. } => (String::new(), format!("`radius: {least}` or more, or a smaller outline")),
    };
    Err(Fault::new(
        "bend_too_tight",
        format!(
            "The path turns with a radius of about {} m{which}, but the outline reaches {} m to each side, so it passes through itself near {}.",
            show(round(radius)),
            show(round(wide)),
            super::cross::place(at)
        ),
    )
    .fix(fix))
}
fn round(x: f64) -> f64 {
    (x * 1e4).round() / 1e4
}

fn plan(profile: &Profile, path: &doc::Path, scale: &[f64], twist: f64, segments: Option<u32>) -> Result<Plan> {
    finite("twist", &[twist])?;
    let mut region = region(profile, TOLERANCE)?;
    let closed = matches!(path, doc::Path::Line { closed: true, .. } | doc::Path::Spline { closed: true, .. });
    let scale = Scale::new(scale, closed)?;
    let reach = region.reach() * scale.max();
    if closed && (twist / 360. - (twist / 360.).round()).abs() > 1e-9 {
        return Err(Fault::new(
            "seam_mismatch",
            format!("The path is closed, so `twist` must be whole turns to meet itself. It is {} degrees.", show(twist)),
        )
        .fix(format!("`twist: {}`", show(((twist / 360.).round() * 360.).max(360.)))));
    }
    if twist.abs() > 360_000. {
        return Err(Fault::new("twist_too_big", format!("`twist` is {} degrees. The limit is 360000.", show(twist))).fix("`twist: 360`"));
    }
    let trace = trace(path, reach, segments)?;
    let length = trace.length();
    let mut most = f64::INFINITY;
    let spans = if scale.is_even() { 1 } else { scale.spans() };
    if spans > 1 || !scale.is_even() {
        most = length / (spans as f64 * scale.steps(region.reach(), TOLERANCE * 2.));
    }
    if twist != 0. {
        // A thin cord has many turns, and nobody sees the facets of a few
        // millimetres.
        let least = if reach < 0.005 { 12 } else { 24 };
        let around = segments.map_or(circle_count(reach.max(1e-3), TOLERANCE).max(least), |n| n.max(4));
        let step = 360. / f64::from(around);
        most = most.min(length / (twist.abs() / step).ceil().max(1.));
        // Fewer steps would only cut the outline finer. A tenth of a
        // millimetre is enough, and whoever sets the steps chose the facets.
        let wide = widest(&region, step.to_radians()).max(8e-4 / step.to_radians());
        region.split(if segments.is_some() { wide * 4. } else { wide });
    }
    let stops = trace.stops(most, spans as u32);
    budget(stops.len().saturating_mul(region.points().count()).saturating_mul(2))?;
    if let doc::Path::Helix { pitch, turns, .. } = path {
        clear_of_itself(&region, scale.max(), twist, *pitch, *turns)?;
    }
    let up = frames(&trace, &stops);
    // On a helix `right` points away from the axis. A left-handed one is a
    // mirror image.
    let hand = if matches!(path, doc::Path::Helix { turns, .. } if *turns < 0.) { -1. } else { 1. };
    let stations: Vec<Station> =
        stops.iter().zip(&up).map(|(s, &up)| station(s, up, hand, twist, scale.at(s.walked))).collect();
    folds(path, &region, &stops, &stations, closed)?;
    let thin = if scale.is_even() { 0. } else { unseen(reach) * 0.75 };
    Ok(Plan { region, trace, stops, stations, hand, thin })
}

fn station(s: &Stop, up: DVec3, hand: f64, twist: f64, scale: f64) -> Station {
    // Twist is counter-clockwise seen from the far end.
    let r = degrees(-hand * twist * s.walked);
    let right = s.out.cross(up) * hand;
    let (u, v) = ((right * r.x + up * r.y) * scale, (up * r.x - right * r.y) * scale);
    // At a corner the outline lies in the plane that halves the turn. Slide
    // each point along the path onto it.
    let half = (s.into + s.out).normalize();
    let slide = |o: DVec3| o - s.out * (o.dot(half) / s.out.dot(half));
    if s.into.dot(s.out) > 1. - 1e-14 {
        Station { origin: s.at, u, v }
    } else {
        Station { origin: s.at, u: slide(u), v: slide(v) }
    }
}

/// Split the length where the path has a corner that shows.
fn bands(mut stops: Vec<Stop>, mut stations: Vec<Station>, closed: bool) -> (Vec<usize>, Vec<Station>) {
    let sharp = |s: &Stop| angle(s.into, s.out) > CORNER + 1e-9;
    if closed && let Some(i) = stops.iter().position(sharp) {
        // Start a loop at a corner, so its first and last band are different.
        stops.rotate_left(i);
        stations.rotate_left(i);
    }
    let mut band = 0;
    let steps = if closed { stops.len() } else { stops.len() - 1 };
    let bands = (0..steps)
        .map(|i| {
            band += usize::from(i > 0 && sharp(&stops[i]));
            band
        })
        .collect();
    (bands, stations)
}

/// Every point of the outline must move forward with the path. Names every
/// bend where it does not, so that one correction can serve all of them.
fn folds(path: &doc::Path, region: &Region, stops: &[Stop], stations: &[Station], closed: bool) -> Result<()> {
    let n = stops.len();
    let (mut first, mut others, mut before) = (None::<Box<Fault>>, vec![], false);
    for i in 0..if closed { n } else { n - 1 } {
        let (a, b) = (&stations[i], &stations[(i + 1) % n]);
        let (s, t) = (&stops[i], &stops[(i + 1) % n]);
        let run = b.origin - a.origin;
        let worst = region.points().map(|p| (b.place(p) - a.place(p)).dot(run)).fold(f64::INFINITY, f64::min);
        let bad = worst <= run.length_squared() * 1e-6;
        // Steps in a row are one bend.
        if !bad || std::mem::replace(&mut before, true) {
            before = bad;
            continue;
        }
        let at = (s.at + t.at) * 0.5;
        let place = format!("[{}, {}, {}]", show(at.x), show(at.y), show(at.z));
        if first.is_some() {
            others.push(place);
            continue;
        }
        // How far the outline reaches towards the inside of the bend.
        let inside = (t.into - s.out).normalize_or(((t.out - t.into) - (s.into - s.out)).normalize_or_zero());
        let reach = region.points().map(|p| (a.place(p) - a.origin).dot(inside)).fold(0., f64::max);
        let turn = angle(s.out, t.into);
        if turn < 1e-6 {
            first = Some(Fault::new(
                "bend_too_tight",
                format!("Near {place} a straight run of {} m is too short for the corners at its ends: the outline reaches {} m and folds through itself.", show(run.length()), show(region.reach())),
            )
            .fix("move the path's points further apart, or make the outline smaller"));
            continue;
        }
        let up = |x: f64| show((x * 1.05 * 1e4).ceil() / 1e4);
        let fix = match path {
            doc::Path::Line { .. } => format!("`round: {}`, or a smaller outline", up(reach)),
            doc::Path::Helix { .. } => format!("`radius: {}`, or a smaller outline", up(reach)),
            doc::Path::Spline { .. } => "spread the points out around the bend, or make the outline smaller".into(),
        };
        first = Some(Fault::new(
            "bend_too_tight",
            format!(
                "Near {place} the path bends with a radius of {} m, but the outline reaches {} m towards the inside, so it folds through itself.",
                show(run.length() / turn),
                show(reach)
            ),
        )
        .fix(fix));
    }
    let Some(mut fault) = first else { return Ok(()) };
    if !others.is_empty() {
        let (shown, more) = (others.len().min(6), others.len().saturating_sub(6));
        fault.message += &format!(" It is too tight near {} as well{}.", others[..shown].join(", "), if more > 0 { format!(" and at {more} more places") } else { String::new() });
    }
    Err(fault)
}

/// Neighbouring turns of a helix must not run into each other.
fn clear_of_itself(region: &Region, scale: f64, twist: f64, pitch: f64, turns: f64) -> Result<()> {
    let [low, high] = region.bounds();
    let tall = if twist == 0. { high.y - low.y } else { region.reach() * 2. } * scale;
    if turns.abs() > 1. && tall >= pitch {
        return Err(Fault::new(
            "helix_overlaps",
            format!("`pitch` is {}, but the outline is {} tall along the axis, so each turn runs into the next.", show(pitch), show(tall)),
        )
        .fix(format!("`pitch: {}`, or a smaller outline", show((tall * 1.1 * 1e4).ceil() / 1e4))));
    }
    Ok(())
}
