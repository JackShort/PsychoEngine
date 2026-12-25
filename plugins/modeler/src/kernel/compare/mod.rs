//! How true one mesh is to another: a cheap one to the detailed one it stands
//! for. Distances follow Cignoni, Rocchini and Scopigno, "Metro: Measuring
//! Error on Simplified Surfaces" (1998): both ways, on samples spread by area.
//! The samples have a fixed seed, so the same meshes give the same numbers.
//!
//! Metres and degrees.
mod near;
mod outline;
#[cfg(test)]
mod tests;
mod uv;

pub use near::{Found, Ground, Spot, spread};
pub use uv::{Layout, layout};

use crate::kernel::{
    fault::{Fault, Result},
    finish::ray::{self, Scene},
    glb,
    mesh::{Mesh, Set},
    solid::Bounds,
};
use glam::{DVec3, Vec3};
use outline::{Cover, Window};
use rayon::prelude::*;
use serde::{Serialize, Serializer};

/// Samples on each of the two meshes.
pub const SAMPLES: usize = 40_000;
pub const MOST_SAMPLES: usize = 1_000_000;
const SEED: u64 = 0x5EED;
/// A low mesh passes while, in pixels, 99 of 100 visible places are within
/// the first of these, the worst place is within the second, and the outline
/// is within the third. A texture may slide by the fourth. 99 of 100 places in
/// the views show the same material no further away than the fifth. A gap that
/// one can look through is no wider than the sixth, and a bar that is gone no
/// wider than the last.
const LIMITS: [f64; 7] = [1., 3., 2., 2., 1., 2., 1.];
/// A set of UVs whose usual shift is larger than this is a layout of its own.
const OWN_LAYOUT: f64 = 0.03;

#[derive(Clone, Copy, Debug)]
pub struct Ask {
    pub samples: usize,
    pub seed: u64,
    /// How large the model is on the screen, in pixels across its bounds from
    /// corner to corner. The player's `threshold` counts the same way.
    pub pixels: Option<f64>,
    /// The low one has maps that were baked for it, so its colours are right
    /// wherever its materials end and however its texture lies.
    pub baked: bool,
}
impl Default for Ask {
    fn default() -> Self {
        Self { samples: SAMPLES, seed: SEED, pixels: None, baked: false }
    }
}

/// Six digits are enough for people and agents.
fn round(x: f64) -> f64 {
    // Less than a nanometre is noise.
    if x.abs() < 1e-9 || !x.is_finite() {
        return 0.;
    }
    let scale = 10f64.powi(5 - x.abs().log10().floor() as i32);
    (x * scale).round() / scale
}
fn short<S: Serializer>(x: &f64, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_f64(round(*x))
}
fn place<S: Serializer>(p: &DVec3, s: S) -> std::result::Result<S::Ok, S::Error> {
    p.to_array().map(|x| (x * 1e4).round() / 1e4 + 0.).serialize(s)
}

/// Distances from one mesh to the nearest place on the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Way {
    #[serde(serialize_with = "short")]
    pub mean: f64,
    /// Root mean square.
    #[serde(serialize_with = "short")]
    pub rms: f64,
    /// 99 of 100 places are nearer than this.
    #[serde(serialize_with = "short")]
    pub p99: f64,
    #[serde(serialize_with = "short")]
    pub max: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Worst {
    #[serde(serialize_with = "place")]
    pub at: DVec3,
    /// The nearest place on the other mesh.
    #[serde(serialize_with = "place")]
    pub nearest: DVec3,
    pub part: String,
    /// `missing` where the low mesh lacks something, `added` where it has too
    /// much.
    pub what: &'static str,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Surface {
    /// Both means added up: the Chamfer distance.
    #[serde(serialize_with = "short")]
    pub chamfer: f64,
    /// The larger root mean square of the two ways.
    #[serde(serialize_with = "short")]
    pub rms: f64,
    /// The largest distance of all: the Hausdorff distance.
    #[serde(serialize_with = "short")]
    pub hausdorff: f64,
    /// Of the length of the bounds from corner to corner.
    #[serde(serialize_with = "short")]
    pub hausdorff_share: f64,
    pub worst: Worst,
    pub high_to_low: Way,
    pub low_to_high: Way,
    /// The same, both ways, only where the surface can be seen from outside.
    pub visible: Way,
    /// Where the largest visible distance is.
    pub visible_worst: Worst,
    /// How far normals lean from each other.
    pub normals: Lean,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Lean {
    #[serde(serialize_with = "short")]
    pub mean: f64,
    #[serde(serialize_with = "short")]
    pub p95: f64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct View {
    pub view: &'static str,
    /// Shared area over the area of either outline.
    #[serde(serialize_with = "short")]
    pub overlap: f64,
    /// How far the outline moves at most.
    #[serde(serialize_with = "short")]
    pub off: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Outline {
    #[serde(serialize_with = "short")]
    pub mean: f64,
    #[serde(serialize_with = "short")]
    pub least: f64,
    #[serde(serialize_with = "short")]
    pub off: f64,
    /// The widest gap: the high one shows a surface there, and the low one
    /// what lies well behind it, or nothing. Not measured with a coat.
    #[serde(serialize_with = "short")]
    pub gap: f64,
    /// The width of the widest bar that the low one does not show at all.
    #[serde(serialize_with = "short")]
    pub lost: f64,
    pub views: Vec<View>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Drift {
    /// How far the lower and the upper corner of the bounds moved.
    #[serde(serialize_with = "place")]
    pub min: DVec3,
    #[serde(serialize_with = "place")]
    pub max: DVec3,
    /// The part of the same name whose pivot moved most, and how far.
    #[serde(serialize_with = "short")]
    pub pivot: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub part: String,
    /// Parts that the low one does not have.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Uv {
    pub set: String,
    pub high: Layout,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low: Option<Layout>,
    /// How far a place slides in the texture, in texture sides. Nothing where
    /// the low mesh has a layout of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shift: Option<Shift>,
}
/// What the views show, from both ends of each.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Materials {
    /// 99 of 100 places show the same material on the other mesh no further
    /// away than this.
    #[serde(serialize_with = "short")]
    pub off: f64,
    /// Share of the low mesh's places where only the inner sides of triangles
    /// face the view, so light falls on them from behind, beyond what the high one has.
    #[serde(serialize_with = "short")]
    pub inside_out: f64,
    /// What the high mesh shows and the low one does not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Shift {
    #[serde(serialize_with = "short")]
    pub median: f64,
    /// Three of four places slide less than this.
    #[serde(serialize_with = "short")]
    pub p75: f64,
    /// The median in metres on the surface.
    #[serde(serialize_with = "short")]
    pub metres: f64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub triangles: usize,
    pub vertices: usize,
    /// In the memory of the player.
    pub bytes: usize,
    pub open_edges: usize,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Saved {
    #[serde(serialize_with = "short")]
    pub triangles: f64,
    #[serde(serialize_with = "short")]
    pub vertices: f64,
    #[serde(serialize_with = "short")]
    pub bytes: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Whether the low one will do, and why.
    pub verdict: String,
    /// The answer for the size that was asked about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub good: Option<bool>,
    /// The largest size on the screen, in pixels from corner to corner of the
    /// bounds, at which the low one passes.
    pub good_to: u32,
    pub surface: Surface,
    pub outline: Outline,
    pub drift: Drift,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uvs: Vec<Uv>,
    /// Mean share of the skin weights that moved to other joints.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skin: Option<f64>,
    pub materials: Materials,
    pub high: Counts,
    pub low: Counts,
    /// Shares of the high one that the low one does without.
    pub saved: Saved,
    /// The same request with the same meshes gives the same numbers.
    pub samples: usize,
}

struct Side<'a> {
    ground: Ground<'a>,
    /// Where the triangles of each piece end.
    ends: Vec<usize>,
    names: Vec<&'a str>,
}
impl<'a> Side<'a> {
    fn new(set: &'a Set, mesh: &'a Mesh) -> Self {
        Self {
            ground: Ground::new(mesh),
            ends: set.pieces.iter().scan(0, |n, p| { *n += p.mesh.triangles.len(); Some(*n) }).collect(),
            names: set.pieces.iter().map(|p| p.name.as_str()).collect(),
        }
    }
    fn part(&self, triangle: u32) -> String {
        let k = self.ends.partition_point(|&e| e <= triangle as usize);
        self.names.get(k).map_or_else(String::new, |n| (*n).to_owned())
    }
}

/// One sample and what lies nearest to it on the other mesh.
struct Pair {
    from: Spot,
    point: DVec3,
    to: Found,
    seen: bool,
    /// Degrees between the normals.
    lean: f64,
}

fn way(distances: impl Iterator<Item = f64>) -> Way {
    let mut all: Vec<f64> = distances.collect();
    if all.is_empty() {
        return Way::default();
    }
    all.sort_by(f64::total_cmp);
    let n = all.len() as f64;
    Way {
        mean: all.iter().sum::<f64>() / n,
        rms: (all.iter().map(|d| d * d).sum::<f64>() / n).sqrt(),
        p99: share(&all, 0.99),
        max: all[all.len() - 1],
    }
}
fn share(sorted: &[f64], at: f64) -> f64 {
    sorted.get(((sorted.len() as f64 * at) as usize).min(sorted.len().saturating_sub(1))).copied().unwrap_or(0.)
}

pub fn compare(high: &Set, low: &Set, ask: &Ask) -> Result<Report> {
    High::new(high, &high.whole())?.compare(low, ask)
}
/// The detailed one, ready to be compared with several cheap ones.
pub struct High<'a> {
    set: &'a Set,
    side: Side<'a>,
    bounds: Bounds,
    covers: Vec<Cover>,
    /// To look around from its places, made when it is first needed.
    rays: std::sync::OnceLock<Scene>,
}
fn windows(bounds: Bounds) -> Vec<Window> {
    outline::views().into_iter().map(|(_, d)| Window::new(d, bounds)).collect()
}
fn covers(mesh: &Mesh, windows: &[Window]) -> Vec<Cover> {
    windows.par_iter().map(|w| Cover::new(mesh, *w)).collect()
}
fn bounds(mesh: &Mesh) -> Result<Bounds> {
    let bounds = mesh.bounds().ok_or_else(|| Fault::new("compare_empty", "One of the two has no triangles.").fix("compare two models that have a surface"))?;
    if mesh.area() <= 0. {
        return Err(Fault::new("compare_empty", "One of the two has no area.").fix("compare two models that have a surface"));
    }
    Ok(bounds)
}
impl<'a> High<'a> {
    /// `whole` is all of the set in one mesh.
    pub fn new(set: &'a Set, whole: &'a Mesh) -> Result<Self> {
        let bounds = bounds(whole)?;
        Ok(Self { set, side: Side::new(set, whole), bounds, covers: covers(whole, &windows(bounds)), rays: Default::default() })
    }
    /// How far below the outside the place lies that is nearest and faces the
    /// eye. None if one can see it from somewhere.
    fn under(&self, p: DVec3, way: DVec3) -> Option<f64> {
        const RAYS: u32 = 24;
        const OPEN: f32 = 0.1;
        let mesh = self.side.ground.mesh;
        let scene = self.rays.get_or_init(|| Scene::new(&mesh.triangles.iter().map(|t| t.map(|i| mesh.positions[i as usize])).collect::<Vec<_>>()));
        let normal = |t: u32| mesh.cross(t as usize).normalize_or_zero();
        let size = self.bounds.size().length() as f32;
        let (_, t, q) = scene.closest(p.as_vec3(), size, |t| normal(t).dot(way) < -0.2)?;
        let (n, lift) = (normal(t).as_vec3(), size * 1e-5);
        let open = |q: Vec3, n: Vec3| ray::open(scene, &[(q, n)], RAYS, size * 1e4, lift)[0] >= OPEN;
        if open(q, n) {
            return None;
        }
        // Straight out through all that lies over it, up to what can be seen.
        const LAYERS: usize = 6;
        let mut far = lift;
        for _ in 0..LAYERS {
            let Some(h) = scene.first(q + n * far, n, size, |_, front| !front) else { break };
            far += h.distance + lift;
            if open(q + n * far, normal(h.triangle).as_vec3()) {
                return Some(far.into());
            }
        }
        Some(size.into())
    }
    /// The largest distance alone, which is `surface.hausdorff` of the report.
    pub fn off(&self, low: &Set, ask: &Ask) -> Result<f64> {
        let mesh = low.whole();
        bounds(&mesh)?;
        let (one, two) = (&self.side.ground, &Ground::new(&mesh));
        let most = |from: &Ground, to: &Ground| spots(from.mesh, ask).into_par_iter().filter_map(|s| to.nearest(s.point(from.mesh))).map(|f| f.distance).reduce(|| 0., f64::max);
        Ok(most(one, two).max(most(two, one)))
    }
    pub fn compare(&self, low: &Set, ask: &Ask) -> Result<Report> {
        report(self, low, ask)
    }
}
fn report(first: &High, low: &Set, ask: &Ask) -> Result<Report> {
    if !(100..=MOST_SAMPLES).contains(&ask.samples) {
        return Err(Fault::new("compare_samples", format!("samples is {}. It may be 100 to {MOST_SAMPLES}.", ask.samples)).fix("leave it out"));
    }
    if ask.pixels.is_some_and(|p| !(1. ..=16_384.).contains(&p)) {
        return Err(Fault::new("compare_pixels", "pixels is how large the model is on the screen from corner to corner, 1 to 16384.").fix("pixels: 400"));
    }
    let (high, one, a, ba) = (first.set, &first.side, first.side.ground.mesh, first.bounds);
    let b = &low.whole();
    let bb = bounds(b)?;
    let two = &Side::new(low, b);
    // One scale for both. It is the detailed one's own if that is the larger.
    let both = ba.union(bb);
    let windows = windows(both);
    let own = (both != ba).then(|| covers(a, &windows));
    let seen = [own.as_deref().unwrap_or(&first.covers), &covers(b, &windows)];

    let there = pairs(one, two, seen[0], ask);
    let back = pairs(two, one, seen[1], ask);
    let worst = |seen: bool| {
        let most = |list: &[Pair]| list.iter().enumerate().filter(|(_, p)| p.seen || !seen).max_by(|x, y| x.1.to.distance.total_cmp(&y.1.to.distance)).map(|(i, p)| (i, p.to.distance));
        let (x, y) = (most(&there), most(&back));
        let missing = x.map_or(0., |x| x.1) >= y.map_or(0., |y| y.1);
        let (list, side, at) = if missing { (&there, one, x) } else { (&back, two, y) };
        at.map_or_else(Worst::default, |(i, _)| Worst {
            at: list[i].point,
            nearest: list[i].to.point,
            part: side.part(list[i].from.triangle),
            what: if missing { "missing" } else { "added" },
        })
    };
    let (ab, ba_way) = (way(there.iter().map(|p| p.to.distance)), way(back.iter().map(|p| p.to.distance)));
    let mut lean: Vec<f64> = there.iter().filter(|p| p.seen).map(|p| p.lean).collect();
    lean.sort_by(f64::total_cmp);
    let hausdorff = ab.max.max(ba_way.max);
    let surface = Surface {
        chamfer: ab.mean + ba_way.mean,
        rms: ab.rms.max(ba_way.rms),
        hausdorff,
        hausdorff_share: hausdorff / ba.size().length().max(1e-12),
        worst: worst(false),
        high_to_low: ab,
        low_to_high: ba_way,
        visible: way(there.iter().chain(&back).filter(|p| p.seen).map(|p| p.to.distance)),
        visible_worst: worst(true),
        normals: Lean { mean: lean.iter().sum::<f64>() / lean.len().max(1) as f64, p95: share(&lean, 0.95) },
    };
    let (views, lost): (Vec<View>, Vec<f64>) = outline::views()
        .into_par_iter()
        .enumerate()
        .map(|(i, (view, _))| {
            let m = outline::compare(&seen[0][i], &seen[1][i]);
            (View { view, overlap: m.overlap, off: m.off }, m.lost)
        })
        .unzip();
    let worn = high.materials.iter().chain(&low.materials).any(|m| glb::is_coat(m));
    let outline = Outline {
        mean: views.iter().map(|v| v.overlap).sum::<f64>() / views.len() as f64,
        least: views.iter().map(|v| v.overlap).fold(1., f64::min),
        off: views.iter().map(|v| v.off).fold(0., f64::max),
        gap: if worn { 0. } else {
            // Without maps the colours that show tell it.
            let bared = |a, b| if ask.baked { outline::bared(a, b, &|p, way| first.under(p, way)) } else { 0. };
            seen[0].par_iter().zip(seen[1]).map(|(a, b)| outline::gap(a, b).max(bared(a, b))).reduce(|| 0., f64::max)
        },
        lost: if worn { 0. } else { lost.into_iter().fold(0., f64::max) },
        views,
    };
    let uvs = textures(a, b, &there);
    let count = |set: &Set, m: &Mesh| Counts {
        triangles: set.triangles(),
        vertices: set.vertices(),
        bytes: set.bytes(),
        open_edges: m.topology().open(),
    };
    let (ca, cb) = (count(high, a), count(low, b));
    let less = |x: usize, y: usize| 1. - y as f64 / x.max(1) as f64;
    let mut out = Report {
        surface,
        outline,
        drift: drift(high, low, ba, bb),
        uvs,
        skin: weights(a, b, &there),
        materials: materials([high, low], [one, two], seen, ba.size().length()),
        saved: Saved { triangles: less(ca.triangles, cb.triangles), vertices: less(ca.vertices, cb.vertices), bytes: less(ca.bytes, cb.bytes) },
        high: ca,
        low: cb,
        samples: ask.samples,
        ..Report::default()
    };
    judge(&mut out, ba.size().length(), ask);
    Ok(out)
}

/// Samples of one side and every vertex of it, because the worst place of a
/// flat triangle is at a corner. Vertices only count for the largest distance.
fn spots(mesh: &Mesh, ask: &Ask) -> Vec<Spot> {
    let mut out = spread(mesh, ask.samples, ask.seed);
    out.extend(tips(mesh, ask.samples));
    out
}
fn pairs(from: &Side, to: &Side, covers: &[Cover], ask: &Ask) -> Vec<Pair> {
    spots(from.ground.mesh, ask)
        .into_par_iter()
        .filter_map(|spot| {
            let mesh = from.ground.mesh;
            let point = spot.point(mesh);
            let found = to.ground.nearest(point)?;
            let lean = spot.normal(mesh).angle_between(found.spot.normal(to.ground.mesh)).to_degrees();
            Some(Pair { from: spot, point, to: found, seen: covers.iter().any(|c| c.shows(point)), lean })
        })
        .collect()
}
/// The most outlying corners: the ones furthest along many directions. There
/// are few, so they do not weigh on the means.
fn tips(mesh: &Mesh, samples: usize) -> Vec<Spot> {
    let mut first = vec![None; mesh.positions.len()];
    for (t, tri) in mesh.triangles.iter().enumerate() {
        for (k, &i) in tri.iter().enumerate() {
            first[i as usize].get_or_insert(Spot { triangle: t as u32, weights: [0, 1, 2].map(|j| f64::from(u8::from(j == k))) });
        }
    }
    let count = (samples / 200).max(50);
    let golden = std::f64::consts::PI * (3. - 5f64.sqrt());
    let mut chosen: Vec<usize> = (0..count)
        .into_par_iter()
        .filter_map(|i| {
            let y = 1. - (i as f64 + 0.5) * 2. / count as f64;
            let (r, a) = ((1. - y * y).sqrt(), golden * i as f64);
            let way = DVec3::new(r * a.cos(), y, r * a.sin()).as_vec3();
            (0..first.len()).filter(|&v| first[v].is_some()).max_by(|&x, &y| mesh.positions[x].dot(way).total_cmp(&mesh.positions[y].dot(way)))
        })
        .collect();
    chosen.sort_unstable();
    chosen.dedup();
    chosen.into_iter().filter_map(|v| first[v]).collect()
}

fn drift(high: &Set, low: &Set, a: Bounds, b: Bounds) -> Drift {
    let mut out = Drift { min: b.min - a.min, max: b.max - a.max, ..Drift::default() };
    // One mesh may stand for all parts.
    let named = low.pieces.iter().any(|p| high.pieces.iter().any(|q| q.name == p.name));
    for p in high.pieces.iter().filter(|_| named) {
        match low.pieces.iter().find(|q| q.name == p.name) {
            None => out.gone.push(p.name.clone()),
            Some(q) => {
                let far = p.place.translation.distance(q.place.translation);
                if far > out.pivot + 1e-9 {
                    (out.pivot, out.part) = (far, p.name.clone());
                }
            }
        }
    }
    out.gone.dedup();
    out
}

fn textures(a: &Mesh, b: &Mesh, there: &[Pair]) -> Vec<Uv> {
    a.uvs
        .iter()
        .enumerate()
        .map(|(k, set)| {
            // Names get lost in files, so the first set stands for the first.
            let other = b.uv(&set.name).or(b.uvs.get(k));
            let high = layout(a, &set.at);
            let shift = other.and_then(|o| {
                let zero = glam::Vec2::ZERO;
                let mut slides: Vec<f64> = there
                    .iter()
                    .map(|p| {
                        let x = p.from.mix(a, &set.at, zero, |s, v, w| s + v * w);
                        let y = p.to.spot.mix(b, &o.at, zero, |s, v, w| s + v * w);
                        f64::from(x.distance(y))
                    })
                    .collect();
                slides.sort_by(f64::total_cmp);
                // Beside a seam the nearest place may lie across it, which
                // says nothing about the texture.
                let (median, p75) = (share(&slides, 0.5), share(&slides, 0.75));
                (median < OWN_LAYOUT).then(|| Shift { median, p75, metres: median / high.density.max(1e-9) })
            });
            Uv { set: set.name.clone(), high, low: other.map(|o| layout(b, &o.at)), shift }
        })
        .collect()
}

fn weights(a: &Mesh, b: &Mesh, there: &[Pair]) -> Option<f64> {
    if a.weights.is_empty() || b.weights.is_empty() {
        return None;
    }
    let of = |m: &Mesh, s: &Spot| {
        let mut out: std::collections::BTreeMap<u16, f64> = Default::default();
        for (&i, w) in m.triangles[s.triangle as usize].iter().zip(s.weights) {
            for (j, x) in m.joints[i as usize].iter().zip(m.weights[i as usize]) {
                *out.entry(*j).or_default() += f64::from(x) * w;
            }
        }
        out
    };
    let moved = |p: &Pair| {
        let (x, mut y) = (of(a, &p.from), of(b, &p.to.spot));
        let mine: f64 = x.iter().map(|(j, w)| (w - y.remove(j).unwrap_or(0.)).abs()).sum();
        (mine + y.values().sum::<f64>()) / 2.
    };
    Some(round(there.par_iter().map(moved).collect::<Vec<_>>().iter().sum::<f64>() / there.len().max(1) as f64))
}

fn materials([high, low]: [&Set; 2], [one, two]: [&Side; 2], covers: [&[Cover]; 2], size: f64) -> Materials {
    const INSIDE: u32 = u32::MAX - 1;
    let names = |s: &Set| -> Vec<String> { s.materials.iter().map(|m| glb::plain_name(m).to_owned()).collect() };
    let (x, y) = (names(high), names(low));
    // Two lists without a common name say nothing about colour.
    // Nor does a coat, whose colours are its own and which goes from afar.
    let worn = high.materials.iter().chain(&low.materials).any(|m| glb::is_coat(m));
    let known = !worn && x.iter().any(|m| y.contains(m));
    let number = |list: &[String]| -> Vec<u32> {
        let at = |m| x.iter().chain(&y).position(|n| n == m).unwrap_or(0) as u32;
        list.iter().map(|m| if known { at(m) } else { 0 }).collect()
    };
    let (nx, ny) = (number(&x), number(&y));
    // Its pieces have two right sides.
    let sheet = |side: &Side, set: &Set, t: u32| worn && set.materials.get(side.ground.mesh.material(t as usize) as usize).is_some_and(|m| glb::is_coat(m));
    let of = |side: &Side, list: &[u32], t: u32, out: bool| if out { list.get(side.ground.mesh.material(t as usize) as usize).copied().unwrap_or(0) } else { INSIDE };
    let (a, b) = (|t, out| of(one, &nx, t, out || sheet(one, high, t)), |t, out| of(two, &ny, t, out || sheet(two, low, t)));
    let mut off: Vec<f64> = covers[0].par_iter().zip(covers[1]).flat_map(|(p, q)| outline::wander(p, q, [&a, &b], size)).map(f64::from).collect();
    off.par_sort_unstable_by(f64::total_cmp);
    // What shows, and how much of it is inside out.
    let seen = |covers: &[Cover], of: &dyn Fn(u32, bool) -> u32| {
        let mut count = std::collections::BTreeMap::<u32, usize>::new();
        covers.iter().flat_map(Cover::shown).for_each(|(t, out)| *count.entry(of(t, out)).or_default() += 1);
        count
    };
    let (sa, sb) = (seen(covers[0], &a), seen(covers[1], &b));
    let inside = |s: &std::collections::BTreeMap<u32, usize>| s.get(&INSIDE).copied().unwrap_or(0) as f64 / s.values().sum::<usize>().max(1) as f64;
    // A few pixels come and go with the corners of triangles.
    const FEW: usize = 20;
    let lost = sa.iter().filter(|(k, n)| known && **k != INSIDE && **n > FEW && !sb.contains_key(k)).map(|(k, _)| x[*k as usize].clone()).collect();
    Materials { off: share(&off, 0.99), inside_out: (inside(&sb) - inside(&sa)).max(0.), lost }
}

/// Millimetres where that reads better.
pub fn length(metres: f64) -> String {
    match metres {
        m if m < 0.0001 => "less than 0.1 mm".into(),
        m if m < 0.01 => format!("{:.1} mm", m * 1e3),
        m if m < 1. => format!("{:.1} cm", m * 1e2),
        m => format!("{m:.2} m"),
    }
}

fn judge(r: &mut Report, size: f64, ask: &Ask) {
    let pixels = ask.pixels;
    let worn = if ask.baked { 0. } else { 1. };
    let s = &r.surface;
    let near = |w: &Worst| if w.part.is_empty() { String::new() } else { format!(" at `{}`", w.part) };
    let slide = r.uvs.iter().filter_map(|u| u.shift).map(|s| s.metres).fold(0., f64::max);
    let reasons = [
        (s.visible.p99, "99 of 100 visible places are within", String::new()),
        (s.visible.max, "the worst visible place is off by", near(&s.visible_worst)),
        (r.outline.off, "the outline moves by up to", String::new()),
        (slide * worn, "the texture slides by", String::new()),
        (r.materials.off * worn, "99 of 100 visible places show the same material within", String::new()),
        (r.outline.gap, "a gap shows what is behind the surface or the background, and is as wide as", String::new()),
        (r.outline.lost, "a bar is gone that is as wide as", String::new()),
    ];
    // The size at which each error is as many pixels as it may be.
    let most = |k: usize| LIMITS[k] * size / reasons[k].0.max(1e-12);
    let first = (0..LIMITS.len()).min_by(|&x, &y| most(x).total_cmp(&most(y))).unwrap_or(0);
    let limit = most(first).min(16_384.);
    r.good_to = limit.floor() as u32;
    let (far, why, at) = &reasons[first];
    let why = |shown: f64| format!("{why} {}{at}, which is {:.1} pixels there and may be {}", length(*far), far * shown / size, LIMITS[first]);
    let less = format!("It has {} of {} triangles.", r.low.triangles, r.high.triangles);
    r.good = pixels.map(|p| p <= limit);
    r.verdict = match pixels {
        Some(p) if p <= limit => format!("Good enough at {p:.0} pixels: {}. It stays good up to {} pixels. {less}", why(p), r.good_to),
        Some(p) => format!("Not good enough at {p:.0} pixels: {}. It is good up to {} pixels. {less}", why(p), r.good_to),
        None if limit >= 16_384. => format!("Good at any size: no difference that a screen shows. {less}"),
        None => format!("Good up to {} pixels from corner to corner: {}. {less}", r.good_to, why(f64::from(r.good_to))),
    };
    if !r.materials.lost.is_empty() {
        r.verdict.push_str(&format!(" It no longer shows {}.", r.materials.lost.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ")));
    }
    if r.materials.inside_out > 0.002 {
        r.verdict.push_str(&format!(" {:.1}% of what is seen is inside out, which leaves holes.", r.materials.inside_out * 100.));
    }
    // Light is no question of size.
    if s.normals.mean > 8. && !ask.baked {
        r.verdict.push_str(&format!(" Normals lean by {:.0} degrees on average, so light falls differently. Bake the detail into a normal map.", s.normals.mean));
    }
}
