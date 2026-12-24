//! What is written over a tile: its label, a scale bar, the model's axes and
//! numbered marks for findings.
use super::{
    Picture,
    camera::Camera,
    canvas::{ADVANCE, DARK, Ink, LINE, WHITE, width},
};
use crate::kernel::check::Level;
use glam::{DVec3, Vec3};

/// A finding to point at, already numbered.
pub struct Mark {
    pub number: usize,
    pub level: Level,
    /// Relative to the scene's centre.
    pub at: DVec3,
}

/// Letter size for a tile.
pub fn letters(size: [u32; 2]) -> i32 {
    (size[0].min(size[1]) as i32 / 240).max(1)
}
/// Rows that the label and the scale bar take from the tile.
pub fn margins(size: [u32; 2]) -> [f64; 2] {
    let s = f64::from(letters(size));
    [s * (f64::from(LINE) + 5.), s * (f64::from(LINE) + 9.)]
}

/// `240 mm`, `1.5 m`.
pub fn metres(x: f64) -> String {
    let trim = |s: String| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s };
    if x.abs() >= 1. {
        trim(format!("{x:.2}")) + " m"
    } else if x.abs() >= 0.01 {
        trim(format!("{:.1}", x * 1e3)) + " mm"
    } else {
        trim(format!("{:.2}", x * 1e3)) + " mm"
    }
}

/// A round length that fills a good part of the tile's width.
pub fn round_length(widest: f64) -> f64 {
    let ten = libm::pow(10., libm::floor(libm::log10(widest)));
    [5., 2., 1.].into_iter().map(|k| k * ten).find(|&x| x <= widest * 1.000_001).unwrap_or(ten)
}

pub fn scale_bar(p: &mut Picture, camera: &Camera, depth: f64, any_ground: bool) {
    let s = letters([p.width, p.height]);
    let k = camera.scale_at(depth);
    let length = round_length(f64::from(p.width) * 0.3 / k);
    let pixels = (length * k).round() as i32;
    let (x, y) = (6 * s, p.height as i32 - 6 * s);
    // Alternating halves read as a ruler on any background.
    p.fill([x - 1, y - 2 * s - 1, pixels + 2, 2 * s + 2], WHITE, 1.);
    p.fill([x, y - 2 * s, pixels, 2 * s], DARK, 1.);
    p.fill([x + pixels / 2, y - 2 * s + 1, pixels - pixels / 2 - 1, 2 * s - 2], WHITE, 1.);
    // With perspective the bar is true only at the middle of the subject.
    let text = if camera.perspective { format!("~{}", metres(length)) } else { metres(length) };
    let above = y - (LINE + 3) * s;
    if any_ground {
        p.plate(0, above - 2 * s, s, &text);
    } else {
        p.text(x, above, s, &text, DARK);
    }
}

const AXES: [(DVec3, &str, Ink); 3] =
    [(DVec3::X, "X", [214, 48, 49]), (DVec3::Y, "Y", [30, 140, 62]), (DVec3::Z, "Z", [36, 92, 214])];

/// Drawn on the right, in whichever corner hides less of the model. Returns the
/// box it takes.
pub fn axes(p: &mut Picture, camera: &Camera, depth: &[f32]) -> [i32; 4] {
    let s = letters([p.width, p.height]);
    let radius = 13 * s;
    let half = radius + 9 * s;
    let x = p.width as i32 - half;
    let covered = |y: i32| {
        let rows = (y - half).max(0) as usize..((y + half) as usize).min(p.height as usize);
        let hits = |row: usize| {
            let end = (row + 1) * p.width as usize;
            depth[end - (2 * half as usize).min(p.width as usize)..end].iter().filter(|d| d.is_finite()).count()
        };
        rows.map(hits).sum::<usize>()
    };
    let (low, high) = (p.height as i32 - half, half + s);
    let middle = [x, if covered(high) < covered(low) { high } else { low }];
    let at = middle.map(|x| x as f32);
    p.disc(at, half as f32 - s as f32, WHITE, 0.3);
    let mut order: Vec<_> = AXES.iter().map(|&(d, name, ink)| (d.dot(camera.back), d, name, ink)).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (toward, d, name, ink) in order {
        let (dx, dy) = (d.dot(camera.right) as f32, -d.dot(camera.up) as f32);
        let end = [at[0] + dx * radius as f32, at[1] + dy * radius as f32];
        let flat = (dx * dx + dy * dy).sqrt();
        if flat < 0.15 {
            // Straight at or away from the viewer.
            if toward > 0. {
                p.disc(at, 3.2 * s as f32, ink, 1.);
            } else {
                p.ring(at, 3.2 * s as f32, s as f32, false, ink);
            }
            p.text(middle[0] + 5 * s, middle[1] + 2 * s, s, name, ink);
            continue;
        }
        p.line(at, end, 0.8 * s as f32, ink, 1.);
        let reach = 5. * s as f32;
        let text = [end[0] + dx / flat * reach, end[1] + dy / flat * reach];
        p.text(text[0] as i32 - 2 * s, text[1] as i32 - 3 * s, s, name, ink);
    }
    [middle[0] - half, middle[1] - half, half * 2, half * 2]
}

fn ink(level: Level) -> Ink {
    match level {
        Level::Problem => [205, 24, 30],
        Level::Warning => [196, 98, 0],
        Level::Note => [28, 96, 200],
    }
}

/// A numbered pointer at a place in the picture.
pub struct Callout {
    pub number: usize,
    pub at: [f32; 2],
    pub ink: Ink,
    pub ring: bool,
    /// Behind something in this view, which dashes the ring.
    pub hidden: bool,
}

/// Turn findings into callouts, leaving out those beyond the tile.
pub fn point_at(size: [u32; 2], camera: &Camera, depth: &[f32], marks: &[Mark]) -> Vec<Callout> {
    let one = |m: &Mark| {
        let q = camera.project(m.at);
        let at = [q.x as f32, q.y as f32];
        let inside = at[0] >= 0. && at[1] >= 0. && at[0] < size[0] as f32 && at[1] < size[1] as f32;
        if (camera.perspective && q.z <= camera.near) || !inside {
            return None;
        }
        let seen = depth[at[1] as usize * size[0] as usize + at[0] as usize];
        // Forgive a little depth, because findings sit on or just in surfaces.
        let hidden = q.z > f64::from(seen) + 8. / camera.scale_at(q.z);
        Some(Callout { number: m.number, at, ink: ink(m.level), ring: true, hidden })
    };
    marks.iter().filter_map(one).collect()
}

/// A place for each number beside what it points at, clear of the other numbers
/// and of the boxes already `taken`: the middle and half the size of its pill.
fn arrange(size: [u32; 2], list: &[Callout], taken: &[[i32; 4]]) -> Vec<([f32; 2], [f32; 2])> {
    let s = letters(size);
    let unit = s as f32;
    let [w, h] = size.map(|x| x as f32);
    let radius = 5.5 * unit;
    let mut boxes: Vec<[f32; 4]> = taken.iter().map(|b| b.map(|x| x as f32)).collect();
    let mut placed: Vec<([f32; 2], [f32; 2])> = vec![];
    for one in list {
        let at = one.at;
        let half = [(width(&one.number.to_string(), s) as f32 * 0.5 + 3. * unit).max(6. * unit), 6. * unit];
        let mut best = (f32::INFINITY, at);
        for step in 0..80 {
            let (sin, cos) = libm::sincosf(((step % 16) as f32 + 0.5) / 16. * std::f32::consts::TAU);
            let far = radius * (2.6 + (step / 16) as f32 * 1.7);
            let c = [at[0] + cos * (far + half[0] * 0.6), at[1] + sin * far];
            let own = [c[0] - half[0], c[1] - half[1], half[0] * 2., half[1] * 2.];
            if own[0] < 1. || own[1] < 1. || own[0] + own[2] > w - 1. || own[1] + own[3] > h - 1. {
                continue;
            }
            let over: f32 = boxes.iter().map(|b| overlap(own, *b)).sum();
            let ring = |q: &Callout| overlap(own, [q.at[0] - radius, q.at[1] - radius, radius * 2., radius * 2.]);
            let covers: f32 = list.iter().map(ring).sum();
            // Outward keeps the subject visible.
            let out = (c[0] - at[0]) * (at[0] - w * 0.5) + (c[1] - at[1]) * (at[1] - h * 0.5);
            let cost = over * 50. + covers * 10. + far - out.signum() * radius * 0.8;
            if cost < best.0 {
                best = (cost, c);
            }
        }
        let c = best.1;
        boxes.push([c[0] - half[0] - unit, c[1] - half[1] - unit, (half[0] + unit) * 2., (half[1] + unit) * 2.]);
        placed.push((c, half));
    }
    placed
}

/// Ring each place and set its number beside it.
pub fn callouts(p: &mut Picture, list: &[Callout], taken: &[[i32; 4]]) {
    let placed = arrange([p.width, p.height], list, taken);
    let unit = letters([p.width, p.height]) as f32;
    let radius = 5.5 * unit;
    for (one, (c, _)) in list.iter().zip(&placed) {
        let d = [c[0] - one.at[0], c[1] - one.at[1]];
        let long = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-3);
        let gap = if one.ring { radius } else { 0. };
        let start = [one.at[0] + d[0] / long * gap, one.at[1] + d[1] / long * gap];
        p.line(start, *c, 1.1 * unit, WHITE, 0.9);
        p.line(start, *c, 0.5 * unit, one.ink, 1.);
        if one.ring {
            p.ring(one.at, radius, 2.4 * unit, false, WHITE);
            p.ring(one.at, radius, 1.2 * unit, one.hidden, one.ink);
        }
    }
    for (one, (c, half)) in list.iter().zip(&placed) {
        badge(p, one.number, *c, *half, one.ink);
    }
}
/// A number in a coloured pill.
pub fn badge(p: &mut Picture, number: usize, c: [f32; 2], half: [f32; 2], ink: Ink) {
    let s = letters([p.width, p.height]);
    let r = half[1];
    let ends = [[c[0] - half[0] + r, c[1]], [c[0] + half[0] - r, c[1]]];
    p.line(ends[0], ends[1], r, WHITE, 1.);
    p.line(ends[0], ends[1], r - s as f32, ink, 1.);
    let text = number.to_string();
    let wide = (text.len() as i32 * ADVANCE - 1) * s;
    p.text((c[0] - wide as f32 * 0.5).round() as i32, (c[1] - 3.5 * s as f32).round() as i32, s, &text, WHITE);
}
fn overlap(a: [f32; 4], b: [f32; 4]) -> f32 {
    let side = |k: usize| ((a[k] + a[k + 2]).min(b[k] + b[k + 2]) - a[k].max(b[k])).max(0.);
    side(0) * side(1)
}

/// The middle of a set of points, for a scale bar at the subject's depth.
pub fn middle(points: &[DVec3]) -> DVec3 {
    let (lo, hi) = points.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
    if lo.is_finite() { (lo + hi) * 0.5 } else { DVec3::ZERO }
}
/// A sphere around a set of points: centre and radius.
pub fn around(points: &[DVec3]) -> (Vec3, f32) {
    let c = middle(points);
    let r = points.iter().fold(0f64, |r, p| r.max(p.distance_squared(c))).sqrt();
    (c.as_vec3(), (r as f32).max(1e-5))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_on_one_spot_do_not_cover_each_other() {
        let list: Vec<Callout> = (0..12)
            .map(|i| Callout { number: i + 1, at: [250. + i as f32, 240.], ink: DARK, ring: true, hidden: false })
            .collect();
        let placed = arrange([512, 512], &list, &[[0, 0, 200, 24]]);
        let boxed = |&(c, h): &([f32; 2], [f32; 2])| [c[0] - h[0], c[1] - h[1], h[0] * 2., h[1] * 2.];
        for (i, a) in placed.iter().enumerate() {
            let a = boxed(a);
            assert!(a[0] >= 0. && a[1] >= 0. && a[0] + a[2] <= 512. && a[1] + a[3] <= 512.);
            assert!(placed[..i].iter().all(|b| overlap(a, boxed(b)) == 0.), "{} is covered", i + 1);
        }
    }
    #[test]
    fn lengths_are_round_and_read_well() {
        assert_eq!([0.29, 0.1, 0.0999, 7.3].map(round_length).map(metres), ["200 mm", "100 mm", "50 mm", "5 m"]);
        assert_eq!([0.2075, 1.5, 0.0004, 12.].map(metres), ["207.5 mm", "1.5 m", "0.4 mm", "12 m"]);
    }
}
