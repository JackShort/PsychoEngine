//! Strands grown on hair cards.
//!
//! A card's texture runs from root to tip along V. A strand is a line of
//! nearly constant U on its card, so it lies in the card's surface, follows
//! its bends and ends where the painted hair ends. Every strand point is a
//! point on one of the card's triangles. Joints, weights and blend shapes
//! come from that triangle, and the strand moves as the card does.
//!
//! A strand is stored as a ribbon lying flat on the card: two vertices per
//! point, each half the width to one side along `normal × direction`. The
//! signed half width is in U of the vertex and the place along the strand in
//! V. The player turns the ribbon to face the eye from those. Alpha of the
//! vertex colour holds a number that differs from strand to strand, which
//! the player uses to thin each one on its own where it is under a pixel.
use super::{ModelVertex, flow};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

/// Minimum strands grown from card width when `Spec::strands == 0`.
const MIN_DENSITY_STRANDS: f32 = 200.;
/// Overflow-safe upper bound for density-derived strand counts (matches UE5 hero grooms).
pub const MAX_DENSITY_STRANDS: u32 = 1_000_000;
/// Maximum straight base segments per strand (matches UE5 Groom curve point resolution).
pub const MAX_STRAND_SEGMENTS: u32 = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    /// Strands asked for over the whole piece. Zero asks for `density`.
    pub strands: u32,
    /// Strands to a unit of card width (at least 200, up to `MAX_DENSITY_STRANDS`),
    /// when no number is asked for.
    pub density: f32,
    /// Straight pieces to a strand.
    pub segments: u32,
    /// Least width at the root, in the units of the vertices.
    pub width: f32,
    /// Strand widths that lie across each point of a card, summed over its
    /// strands. The width grows until they do, so few strands still hide
    /// what is under them. Zero keeps the width as given.
    pub cover: f32,
    /// The most the width grows to. Cards stacked many deep hide what is
    /// under them together and need no wide strands.
    pub widest: f32,
    /// How far a straight piece of a strand may sink under a curved card
    /// before it takes more points, up to four times `segments`.
    pub sag: f32,
    /// How far above the card the strands are spread, in the same units.
    /// It gives the hair its depth.
    pub depth: f32,
    /// Share of the length over which a strand narrows to its tip.
    pub taper: f32,
    /// How far strands gather into locks towards the tip, 0 to 1.
    pub clump: f32,
    /// Where strands root, 0 to 1. At 0 all root at the card's own root and
    /// run its length, as on a strip of long hair. At 1 they root anywhere
    /// on it and run part of the way, as on a cap of short hair. A negative
    /// value picks by shape: a piece wider than it is long is a cap.
    pub spread: f32,
    /// Texture cover below which no hair grows.
    pub bare: f32,
    pub seed: u32,
}
impl Default for Spec {
    fn default() -> Self {
        Self { strands: 0, density: 18_000., segments: 6, width: 1e-4, cover: 3.5, widest: 3e-4, sag: 1.5e-3, depth: 2.5e-3, taper: 0.4, clump: 0.5, spread: -1., bare: 0.1, seed: 1 }
    }
}

/// Colour and cover of the cards' texture, small enough to keep: square,
/// sRGB bytes, alpha as cover.
#[derive(Clone, Debug)]
pub struct Pigment {
    pub edge: u32,
    pub rgba: Vec<u8>,
}
impl Pigment {
    /// Alpha-weighted reduction of a square RGBA image, so clear texels do
    /// not darken the hair beside them.
    pub fn reduce(rgba: &[u8], edge: u32, to: u32) -> Option<Self> {
        let expected = (edge as usize).checked_mul(edge as usize)?.checked_mul(4)?;
        if edge == 0 || rgba.len() != expected {
            return None;
        }
        let to = to.clamp(1, edge);
        let out_len = (to as usize).checked_mul(to as usize)?.checked_mul(4)?;
        let mut out = vec![0u8; out_len];
        for y in 0..to {
            for x in 0..to {
                let (x0, x1) = (x * edge / to, ((x + 1) * edge / to).max(x * edge / to + 1));
                let (y0, y1) = (y * edge / to, ((y + 1) * edge / to).max(y * edge / to + 1));
                let (mut sum, mut cover) = ([0f32; 3], 0f32);
                for j in y0..y1 {
                    for i in x0..x1 {
                        let p = &rgba[(j as usize * edge as usize + i as usize) * 4..][..4];
                        let a = p[3] as f32 / 255.;
                        cover += a;
                        for k in 0..3 {
                            sum[k] += p[k] as f32 * a;
                        }
                    }
                }
                let count = ((x1 - x0) * (y1 - y0)) as f32;
                let o = &mut out[((y * to + x) * 4) as usize..][..4];
                for k in 0..3 {
                    o[k] = if cover > 0. { (sum[k] / cover).round() as u8 } else { 0 };
                }
                o[3] = (cover / count * 255.).round() as u8;
            }
        }
        Some(Self { edge: to, rgba: out })
    }
    /// Colour in 0 to 1 as stored and cover, bilinear, repeating.
    fn at(&self, uv: Vec2) -> ([f32; 3], f32) {
        let n = self.edge as f32;
        let p = (uv - uv.floor()) * n - 0.5;
        let base = p.floor();
        let f = p - base;
        let (mut colour, mut cover) = ([0f32; 3], 0f32);
        for (dx, dy, w) in [(0, 0, (1. - f.x) * (1. - f.y)), (1, 0, f.x * (1. - f.y)), (0, 1, (1. - f.x) * f.y), (1, 1, f.x * f.y)] {
            let x = (base.x as i64 + dx).rem_euclid(self.edge as i64) as usize;
            let y = (base.y as i64 + dy).rem_euclid(self.edge as i64) as usize;
            let t = &self.rgba[(y * self.edge as usize + x) * 4..][..4];
            let a = t[3] as f32 / 255. * w;
            cover += a;
            for k in 0..3 {
                colour[k] += t[k] as f32 / 255. * a;
            }
        }
        if cover > 0. {
            colour = colour.map(|c| c / cover);
        }
        (colour, cover)
    }
}

/// Where a strand vertex sits on the cards.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    pub corners: [u32; 3],
    pub weights: [f32; 3],
}

#[derive(Default)]
pub struct Grown {
    pub vertices: Vec<ModelVertex>,
    pub indices: Vec<u32>,
    /// One per vertex, for data this module does not see.
    pub anchors: Vec<Anchor>,
    pub strands: usize,
    /// Cards that hold at least one strand.
    pub cards: usize,
    /// Strands left out where the texture is clear.
    pub bare: usize,
    /// Summed length in the units of the vertices.
    pub length: f32,
    /// Root width the strands were given, in the same units.
    pub width: f32,
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}
/// Uniform in 0 to 1 for a strand and a purpose.
fn chance(seed: u32, strand: u32, purpose: u32) -> f32 {
    (hash(hash(seed ^ 0x9e37_79b9).wrapping_add(strand).wrapping_mul(747_796_405).wrapping_add(purpose)) >> 8) as f32 / 16_777_216.
}
fn srgb(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

struct Island {
    triangles: Vec<[u32; 3]>,
    lo: Vec2,
    hi: Vec2,
    cells: u32,
    grid: Vec<Vec<u32>>,
}
impl Island {
    fn new(triangles: Vec<[u32; 3]>, vertices: &[ModelVertex]) -> Self {
        let uv = |i: u32| Vec2::from_array(vertices[i as usize].uv);
        let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
        for t in &triangles {
            for &i in t {
                lo = lo.min(uv(i));
                hi = hi.max(uv(i));
            }
        }
        let cells = ((triangles.len() as f32).sqrt().ceil() as u32).clamp(1, 256);
        let mut island = Self { triangles, lo, hi, cells, grid: vec![vec![]; (cells * cells) as usize] };
        for (k, t) in island.triangles.iter().enumerate() {
            let a = t.iter().fold(Vec2::MAX, |m, &i| m.min(uv(i)));
            let b = t.iter().fold(Vec2::MIN, |m, &i| m.max(uv(i)));
            let (x0, y0) = island.cell(a);
            let (x1, y1) = island.cell(b);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    island.grid[(y * cells + x) as usize].push(k as u32);
                }
            }
        }
        island
    }
    fn cell(&self, uv: Vec2) -> (u32, u32) {
        let size = (self.hi - self.lo).max(Vec2::splat(1e-12));
        let p = ((uv - self.lo) / size * self.cells as f32).floor();
        ((p.x.max(0.) as u32).min(self.cells - 1), (p.y.max(0.) as u32).min(self.cells - 1))
    }
    /// The triangle under a texture point and the point's weights on it.
    fn locate(&self, at: Vec2, vertices: &[ModelVertex]) -> Option<Anchor> {
        if at.cmplt(self.lo).any() || at.cmpgt(self.hi).any() {
            return None;
        }
        let (x, y) = self.cell(at);
        for &k in &self.grid[(y * self.cells + x) as usize] {
            let corners = self.triangles[k as usize];
            let [a, b, c] = corners.map(|i| Vec2::from_array(vertices[i as usize].uv));
            let whole = (b - a).perp_dot(c - a);
            if whole.abs() < 1e-14 {
                continue;
            }
            let wb = (at - a).perp_dot(c - a) / whole;
            let wc = (b - a).perp_dot(at - a) / whole;
            let wa = 1. - wb - wc;
            if wa >= -1e-4 && wb >= -1e-4 && wc >= -1e-4 {
                return Some(Anchor { corners, weights: [wa, wb, wc] });
            }
        }
        None
    }
}

fn place(anchor: &Anchor, vertices: &[ModelVertex]) -> (Vec3, Vec3) {
    let (mut p, mut n) = (Vec3::ZERO, Vec3::ZERO);
    for (&i, &w) in anchor.corners.iter().zip(&anchor.weights) {
        let v = &vertices[i as usize];
        p += Vec3::from_array(v.pos) * w;
        n += Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32) * w;
    }
    (p, n.normalize_or(Vec3::Y))
}
/// The four strongest joints of the triangle at this point.
fn bind(anchor: &Anchor, vertices: &[ModelVertex]) -> ([u16; 4], [u8; 4]) {
    let mut sum = Vec::<(u16, f32)>::with_capacity(12);
    for (&i, &w) in anchor.corners.iter().zip(&anchor.weights) {
        let v = &vertices[i as usize];
        for k in 0..4 {
            let share = v.weights[k] as f32 * w.max(0.);
            if share <= 0. {
                continue;
            }
            match sum.iter_mut().find(|s| s.0 == v.joints[k]) {
                Some(s) => s.1 += share,
                None => sum.push((v.joints[k], share)),
            }
        }
    }
    sum.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    sum.truncate(4);
    let total = sum.iter().map(|s| s.1).sum::<f32>();
    if !(total > 0.) {
        let v = &vertices[anchor.corners[0] as usize];
        return (v.joints, v.weights);
    }
    let (mut joints, mut weights) = ([0u16; 4], [0u8; 4]);
    let mut left = 255i32;
    for (k, s) in sum.iter().enumerate() {
        joints[k] = s.0;
        let w = ((s.1 / total * 255.).round() as i32).min(left);
        weights[k] = w as u8;
        left -= w;
    }
    // Rounding leaves a step or two. The strongest joint takes it.
    weights[0] = (weights[0] as i32 + left) as u8;
    (joints, weights)
}

/// The cards of a piece, each with its width across the hair and its length
/// from root to tip, in the units of the vertices.
fn cards(vertices: &[ModelVertex], indices: &[u32]) -> (Vec<Island>, Vec<(f32, f32)>) {
    // Cards: triangles joined through shared vertices.
    let mut parent = (0..vertices.len() as u32).collect::<Vec<_>>();
    fn root(parent: &mut [u32], mut i: u32) -> u32 {
        while parent[i as usize] != i {
            parent[i as usize] = parent[parent[i as usize] as usize];
            i = parent[i as usize];
        }
        i
    }
    let triangles = indices
        .chunks_exact(3)
        .filter(|t| t.iter().all(|&i| (i as usize) < vertices.len()))
        .map(|t| [t[0], t[1], t[2]])
        .collect::<Vec<_>>();
    for t in &triangles {
        let a = root(&mut parent, t[0]);
        for &i in &t[1..] {
            let b = root(&mut parent, i);
            parent[b as usize] = a;
        }
    }
    let mut groups = std::collections::BTreeMap::<u32, Vec<[u32; 3]>>::new();
    for t in triangles {
        groups.entry(root(&mut parent, t[0])).or_default().push(t);
    }
    let islands = groups.into_values().map(|t| Island::new(t, vertices)).collect::<Vec<_>>();
    // A card's share of the strands follows its width across the hair: its
    // area over its length from root to tip.
    let widths = islands
        .iter()
        .map(|island| {
            let area = island
                .triangles
                .iter()
                .map(|t| {
                    let [a, b, c] = t.map(|i| Vec3::from_array(vertices[i as usize].pos));
                    (b - a).cross(c - a).length() * 0.5
                })
                .sum::<f32>();
            let span = island.hi - island.lo;
            let mut longest = 0f32;
            for line in 0..5 {
                let u = island.lo.x + span.x * (line as f32 + 0.5) / 5.;
                let (mut length, mut last) = (0f32, None::<Vec3>);
                for step in 0..=16 {
                    let at = Vec2::new(u, island.lo.y + span.y * step as f32 / 16.);
                    let here = island.locate(at, vertices).map(|a| place(&a, vertices).0);
                    if let (Some(a), Some(b)) = (last, here) {
                        length += a.distance(b);
                    }
                    last = here;
                }
                longest = longest.max(length);
            }
            if longest > 0. && area.is_finite() { (area / longest, longest) } else { (0., 0.) }
        })
        .collect::<Vec<_>>();
    (islands, widths)
}
/// Summed width of a piece's cards across the hair, which sets how many
/// strands it grows when no number is asked for.
pub fn across(vertices: &[ModelVertex], indices: &[u32]) -> f32 {
    if vertices.is_empty() {
        return 0.;
    }
    cards(vertices, indices).1.iter().map(|w| w.0).sum()
}

/// Steps along a segment at which a strand may take another point.
const STEPS: usize = 4;

/// Grow strands on the cards of one hair piece. `pigment` trims them to the
/// painted hair and colours them. Without it they run the length of each card.
pub fn grow(vertices: &[ModelVertex], indices: &[u32], spec: &Spec, pigment: Option<&Pigment>) -> Grown {
    let mut grown = Grown::default();
    let segments = spec.segments.clamp(1, MAX_STRAND_SEGMENTS) as usize;
    if (spec.strands == 0 && !(spec.density.is_finite() && spec.density > 0.))
        || !(spec.width.is_finite() && spec.width > 0.)
        || vertices.is_empty()
    {
        return grown;
    }
    let (islands, widths) = cards(vertices, indices);
    let total = widths.iter().map(|w| w.0).sum::<f32>();
    if !(total.is_finite() && total > 0.) {
        return grown;
    }
    let strands = if spec.strands > 0 {
        spec.strands
    } else {
        (total * spec.density)
            .round()
            .clamp(MIN_DENSITY_STRANDS, MAX_DENSITY_STRANDS as f32) as u32
    };
    let spread = |across: f32, long: f32| if spec.spread < 0. { if across > long { 0.65 } else { 0. } } else { spec.spread.min(1.) };
    // A strand that runs part of the way covers that much less.
    let reach = |spread: f32| 1. - 0.5 * spread;
    let run = widths.iter().map(|&(across, long)| across * reach(spread(across, long))).sum::<f32>() / total;
    let width = spec.width.max((spec.cover.max(0.) * total / (strands as f32 * run)).min(spec.widest));
    grown.width = width;
    let half = width * 0.5;
    let fine = segments * 4;
    let mut owed = 0.5f32;
    let mut serial = 0u32;
    for (island, &(across, long)) in islands.iter().zip(&widths) {
        owed += strands as f32 * across / total;
        let spread = spread(across, long);
        let clump = spec.clump.clamp(0., 1.);
        let count = owed.floor() as u32;
        owed -= count as f32;
        let span = island.hi - island.lo;
        let before = grown.strands;
        for k in 0..count {
            let id = serial;
            serial += 1;
            let spacing = span.x / count as f32;
            let home = island.lo.x + (k as f32 + chance(spec.seed, id, 0)) * spacing;
            // Rooted at the card's root, or somewhere down it and shorter.
            let share = 1. - spread * (0.4 + 0.3 * chance(spec.seed, id, 5));
            let root = chance(spec.seed, id, 6) * (1. - share);
            // Locks a fortieth of the hair's length wide. A strand leans to
            // the middle of its lock towards the tip, and locks sway.
            let locks = ((across / (0.025 * long)).round().max(1.) as u32).min(count);
            let group = (k as u64 * locks as u64 / count as u64) as u32;
            let lock = island.lo.x + (group as f32 + 0.5) / locks as f32 * span.x;
            let phase = chance(spec.seed, (id - k).wrapping_mul(31).wrapping_add(group), 1);
            let own = chance(spec.seed, id, 7);
            // Sway in U for three hundredths of the strand's length.
            let swing = 0.03 * clump * long * share / across.max(1e-12) * span.x;
            let path = |t: f32| {
                let lean = clump * 0.8 * t * t;
                let sway = swing * t * ((std::f32::consts::TAU * (t * 1.3 + phase)).sin() + 0.3 * (std::f32::consts::TAU * (t * 2.7 + own)).sin());
                (home + (lock - home) * lean + sway).clamp(island.lo.x, island.hi.x)
            };
            let along = |t: f32| island.lo.y + span.y * (root + share * t);
            // Where along the card hair is painted under this strand.
            let cover = (0..=fine)
                .map(|j| {
                    let t = j as f32 / fine as f32;
                    let at = Vec2::new(path(t), along(t));
                    island.locate(at, vertices).map(|_| pigment.map_or(1., |p| p.at(at).1))
                })
                .collect::<Vec<_>>();
            // The stretch with the most paint. It runs on over thin paint
            // for up to a quarter of the way and stops where the card does.
            let mut best = (0usize, 0usize, 0usize);
            let mut run = None::<(usize, usize, usize)>;
            for j in 0..=fine + 1 {
                let painted = if j <= fine { cover[j].map(|c| c >= spec.bare) } else { None };
                match (painted, run) {
                    (Some(true), Some((first, _, count))) => run = Some((first, j, count + 1)),
                    (Some(true), None) => run = Some((j, j, 1)),
                    (Some(false), Some((_, last, _))) if j - last <= fine / 4 => {}
                    (_, Some(ended)) => {
                        if ended.2 > best.2 {
                            best = ended;
                        }
                        run = None;
                    }
                    (_, None) => {}
                }
            }
            if best.1 - best.0 < 2 {
                grown.bare += 1;
                continue;
            }
            let mean = cover[best.0..=best.1].iter().flatten().sum::<f32>() / (best.1 - best.0 + 1) as f32;
            // Thin paint holds fewer strands.
            if chance(spec.seed, id, 2) > (mean / 0.3).clamp(0.3, 1.) {
                grown.bare += 1;
                continue;
            }
            let (from, to) = (best.0 as f32 / fine as f32, best.1 as f32 / fine as f32);
            // Just clear of the card, or some way above it: cards that lie
            // on the scalp have nothing under them to hold hair. Short hair
            // lifts further towards the tip.
            let lift = width + spec.depth.max(0.) * chance(spec.seed, id, 3);
            let fluff = spec.depth.max(0.) * spread * (0.3 + 0.9 * chance(spec.seed, id, 8));
            let mark = 1 + (hash(spec.seed ^ id.wrapping_mul(0x9e37_79b9)) % 255) as u8;
            let shade = 1. + 0.18 * (chance(spec.seed, id, 4) - 0.5);
            // The card under the strand, four steps to a segment.
            let mut line = Vec::with_capacity(segments * STEPS + 1);
            for j in 0..=segments * STEPS {
                let t = from + (to - from) * j as f32 / (segments * STEPS) as f32;
                let at = Vec2::new(path(t), along(t));
                let Some(anchor) = island.locate(at, vertices) else { break };
                let (p, n) = place(&anchor, vertices);
                line.push((p + n * (lift + fluff * t * t), n, at, anchor));
            }
            if line.len() < 2 {
                grown.bare += 1;
                continue;
            }
            // A point at each segment's end, and more where a straight
            // piece would sink under a curved card.
            let end = line.len() - 1;
            let mut keep = vec![false; line.len()];
            let mut spans = vec![];
            for a in (0..end).step_by(STEPS) {
                keep[a] = true;
                spans.push((a, (a + STEPS).min(end)));
            }
            keep[end] = true;
            while let Some((a, b)) = spans.pop() {
                let (p, q) = (line[a].0, line[b].0);
                let deepest = (a + 1..b)
                    .map(|j| {
                        let straight = p + (q - p) * ((j - a) as f32 / (b - a) as f32);
                        (j, (line[j].0 - straight).dot(line[j].1))
                    })
                    .max_by(|x, y| x.1.total_cmp(&y.1));
                if let Some((j, _)) = deepest.filter(|d| d.1 > spec.sag) {
                    keep[j] = true;
                    spans.extend([(a, j), (j, b)]);
                }
            }
            let kept = (0..=end).filter(|&j| keep[j]).collect::<Vec<_>>();
            // What a straight piece still sinks: under the card's samples
            // beneath it, and by the card's turn between samples. Its ends
            // rise by that much, so the piece clears the card.
            let sink = |a: usize, b: usize| {
                let (p, q) = (line[a].0, line[b].0);
                let under = (a + 1..b)
                    .map(|j| (line[j].0 - (p + (q - p) * ((j - a) as f32 / (b - a) as f32))).dot(line[j].1))
                    .fold(0f32, f32::max);
                let turn = (a..b)
                    .map(|j| {
                        let (step, lean) = (line[j + 1].0 - line[j].0, line[j + 1].1 - line[j].1);
                        if lean.dot(step) > 0. { step.length() * line[j].1.angle_between(line[j + 1].1) / 8. } else { 0. }
                    })
                    .fold(0f32, f32::max);
                (under + turn).min(3. * spec.sag)
            };
            let sinks = kept.windows(2).map(|w| sink(w[0], w[1])).collect::<Vec<_>>();
            let points = kept
                .iter()
                .enumerate()
                .map(|(k, &j)| {
                    let rise = sinks[k.saturating_sub(1)].max(sinks[k.min(sinks.len() - 1)]);
                    (j, line[j].0 + line[j].1 * rise, &line[j])
                })
                .collect::<Vec<_>>();
            if grown.vertices.len().saturating_add(points.len().saturating_mul(2)) > u32::MAX as usize {
                break;
            }
            let first = grown.vertices.len() as u32;
            let last = points.len() - 1;
            for (j, &(step, ref p, (_, n, at, anchor))) in points.iter().enumerate() {
                let along = points[(j + 1).min(last)].1 - points[j.saturating_sub(1)].1;
                if j > 0 {
                    grown.length += p.distance(points[j - 1].1);
                }
                let place = step as f32 / end as f32;
                let narrow = {
                    let x = ((place - (1. - spec.taper.clamp(0.01, 1.))) / spec.taper.clamp(0.01, 1.)).clamp(0., 1.);
                    1. - 0.85 * x * x * (3. - 2. * x)
                };
                let mut v = ModelVertex::new(*p, *n, Vec2::ZERO);
                v.normal[3] = flow::encode(v.normal, along);
                // The side the player will rebuild from the same bytes.
                let stored = Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32).normalize_or(Vec3::Y);
                let side = stored.cross(flow::decode(v.normal).unwrap_or(along)).normalize_or(Vec3::X);
                let (joints, weights) = bind(anchor, vertices);
                v.joints = joints;
                v.weights = weights;
                let tint = pigment.map_or([1.; 3], |p| p.at(*at).0.map(srgb));
                for c in 0..3 {
                    // Linear colour in the vertex's gamma two bytes.
                    v.color[c] = ((tint[c] * shade).clamp(0., 1.).sqrt() * 255.).round() as u8;
                }
                v.color[3] = mark;
                for sign in [-1f32, 1.] {
                    let mut v = v;
                    v.pos = (*p + side * (sign * half * narrow)).to_array();
                    v.uv = [sign * half * narrow, place];
                    grown.vertices.push(v);
                    grown.anchors.push(*anchor);
                }
            }
            for j in 0..last as u32 {
                let a = first + 2 * j;
                grown.indices.extend([a, a + 2, a + 1, a + 1, a + 2, a + 3]);
            }
            grown.strands += 1;
        }
        grown.cards += (grown.strands > before) as usize;
    }
    grown
}

/// Maximum sampled guide roots stored in cooked groom metadata.
pub const MAX_GUIDE_ROOTS: usize = 4096;

/// A representative strand/guide root sample on a hair card or groom asset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideRoot {
    pub position: [f32; 3],
    pub direction: [f32; 3],
    pub uv: [f32; 2],
    pub width: f32,
    pub length: f32,
    pub card_index: u32,
}

/// Summary of width, flow and guide attributes available on a groom or card mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttributeCoverage {
    pub has_width: bool,
    pub min_width: f32,
    pub max_width: f32,
    pub mean_width: f32,
    pub has_flow: bool,
    pub authored_flow_vertices: usize,
    pub uv_flow_vertices: usize,
    pub total_vertices: usize,
    pub has_root_uv: bool,
    pub has_guide_flags: bool,
}

/// Cooked inspection metadata extracted from hair cards without changing geometry.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardGroomMetadata {
    pub card_count: usize,
    pub estimated_curves: usize,
    pub total_card_width: f32,
    pub mean_card_length: f32,
    pub guide_roots: Vec<GuideRoot>,
    pub attributes: AttributeCoverage,
    pub recommended_spread: f32,
}

/// Cooked inspection metadata extracted from a grown strand ribbon mesh.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrownMetadata {
    pub curve_count: usize,
    pub card_count: usize,
    pub guide_roots: Vec<GuideRoot>,
    pub attributes: AttributeCoverage,
}

/// Inspect a hair-card piece to report card count, estimated strand curve count,
/// representative guide roots, and width/flow attribute coverage.
pub fn inspect_cards(vertices: &[ModelVertex], indices: &[u32], spec: &Spec) -> CardGroomMetadata {
    let mut meta = CardGroomMetadata::default();
    if vertices.is_empty() || indices.len() < 3 {
        return meta;
    }
    let (islands, widths) = cards(vertices, indices);
    let total: f32 = widths.iter().map(|w| w.0).sum();
    let authored_flow = vertices
        .iter()
        .filter(|v| flow::decode(v.normal).is_some())
        .count();
    let mut uv_flow_flags = vec![false; vertices.len()];
    for tri in indices.chunks_exact(3) {
        if tri.iter().any(|&i| (i as usize) >= vertices.len()) {
            continue;
        }
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| Vec2::from_array(vertices[i as usize].uv));
        let area = (b - a).perp_dot(c - a).abs();
        if area > 1e-12 && (b.y - a.y).abs().max((c.y - a.y).abs()) > 1e-6 {
            for &i in tri {
                uv_flow_flags[i as usize] = true;
            }
        }
    }
    let uv_flow = uv_flow_flags.into_iter().filter(|&x| x).count();
    let has_root_uv = islands.iter().any(|i| (i.hi.y - i.lo.y) > 1e-6);

    if !(total > 0.) {
        meta.card_count = islands.len();
        meta.attributes = AttributeCoverage {
            has_width: spec.width > 0.,
            min_width: spec.width.max(0.),
            max_width: spec.width.max(0.),
            mean_width: spec.width.max(0.),
            has_flow: authored_flow > 0 || uv_flow > 0,
            authored_flow_vertices: authored_flow,
            uv_flow_vertices: uv_flow,
            total_vertices: vertices.len(),
            has_root_uv,
            has_guide_flags: false,
        };
        return meta;
    }

    let strands = if spec.strands > 0 {
        spec.strands as usize
    } else if spec.density.is_finite() && spec.density > 0. {
        (total * spec.density)
            .round()
            .clamp(MIN_DENSITY_STRANDS, MAX_DENSITY_STRANDS as f32) as usize
    } else {
        0
    };
    let spread_for = |across: f32, long: f32| {
        if spec.spread < 0. {
            if across > long { 0.65 } else { 0. }
        } else {
            spec.spread.min(1.)
        }
    };
    let reach = |spread: f32| 1. - 0.5 * spread;
    let run = widths
        .iter()
        .map(|&(across, long)| across * reach(spread_for(across, long)))
        .sum::<f32>()
        / total;
    let recommended_spread = widths
        .iter()
        .map(|&(across, long)| across * spread_for(across, long))
        .sum::<f32>()
        / total;
    let effective_width = if strands > 0 && spec.width > 0. && run > 0. {
        spec.width
            .max((spec.cover.max(0.) * total / (strands as f32 * run)).min(spec.widest))
    } else {
        spec.width.max(0.)
    };
    let tip_width = effective_width * 0.15;

    let mut length_sum = 0.0f32;
    let mut valid_cards = 0usize;
    let total_islands = islands.len();
    for (idx, (island, &(across, long))) in islands.iter().zip(&widths).enumerate() {
        if across > 0. && long > 0. {
            length_sum += long;
            valid_cards += 1;
        }
        let sampled = meta.guide_roots.len();
        if sampled >= MAX_GUIDE_ROOTS
            || (idx as u64) * (MAX_GUIDE_ROOTS as u64) < (sampled as u64) * (total_islands as u64)
        {
            continue;
        }
        let span = island.hi - island.lo;
        let u_mid = island.lo.x + span.x * 0.5;
        let root_uv = Vec2::new(u_mid, island.lo.y + span.y * 0.02);
        let tip_uv = Vec2::new(u_mid, island.lo.y + span.y * 0.25);
        let root_anchor = island
            .locate(root_uv, vertices)
            .or_else(|| island.locate(Vec2::new(u_mid, island.lo.y + span.y * 0.5), vertices));
        let Some(anchor) = root_anchor else {
            continue;
        };
        let (root_pos, _) = place(&anchor, vertices);
        let dir = island
            .locate(tip_uv, vertices)
            .map(|next| (place(&next, vertices).0 - root_pos).normalize_or_zero())
            .filter(|d| d.length_squared() > 1e-6)
            .or_else(|| flow::decode(vertices[anchor.corners[0] as usize].normal))
            .unwrap_or(Vec3::NEG_Y)
            .normalize_or(Vec3::NEG_Y);
        meta.guide_roots.push(GuideRoot {
            position: root_pos.to_array(),
            direction: dir.to_array(),
            uv: root_uv.to_array(),
            width: effective_width,
            length: long,
            card_index: idx as u32,
        });
    }

    meta.card_count = islands.len();
    meta.estimated_curves = strands;
    meta.total_card_width = total;
    meta.mean_card_length = if valid_cards > 0 {
        length_sum / valid_cards as f32
    } else {
        0.
    };
    meta.recommended_spread = recommended_spread;
    meta.attributes = AttributeCoverage {
        has_width: effective_width > 0.,
        min_width: tip_width.min(effective_width),
        max_width: effective_width,
        mean_width: effective_width,
        has_flow: authored_flow > 0 || uv_flow > 0,
        authored_flow_vertices: authored_flow,
        uv_flow_vertices: uv_flow,
        total_vertices: vertices.len(),
        has_root_uv,
        has_guide_flags: false,
    };
    meta
}

/// Inspect already-grown strand ribbons to summarize curve count, guide roots,
/// width bounds and flow attribute coverage.
pub fn inspect_grown(grown: &Grown) -> GrownMetadata {
    let mut meta = GrownMetadata {
        curve_count: grown.strands,
        card_count: grown.cards,
        ..Default::default()
    };
    if grown.vertices.is_empty() || grown.strands == 0 {
        return meta;
    }
    let mut min_w = f32::MAX;
    let mut max_w = 0.0f32;
    let mut sum_w = 0.0f64;
    let mut flow_verts = 0usize;
    let mut root_pairs = Vec::new();
    for pair in grown.vertices.chunks_exact(2) {
        let [a, b] = [pair[0], pair[1]];
        let w = (a.uv[0].abs() + b.uv[0].abs()).max(0.);
        min_w = min_w.min(w);
        max_w = max_w.max(w);
        sum_w += w as f64;
        if flow::decode(a.normal).is_some() {
            flow_verts += 1;
        }
        if flow::decode(b.normal).is_some() {
            flow_verts += 1;
        }
        if a.uv[1] == 0.0 {
            let center = (Vec3::from_array(a.pos) + Vec3::from_array(b.pos)) * 0.5;
            let dir = flow::decode(a.normal).unwrap_or(Vec3::NEG_Y);
            root_pairs.push((center, dir, w));
        }
    }
    let mean_len = grown.length / grown.strands.max(1) as f32;
    let total_roots = root_pairs.len();
    for (idx, (pos, dir, w)) in root_pairs.into_iter().enumerate() {
        let sampled = meta.guide_roots.len();
        if sampled < MAX_GUIDE_ROOTS
            && (idx as u64) * (MAX_GUIDE_ROOTS as u64) >= (sampled as u64) * (total_roots as u64)
        {
            meta.guide_roots.push(GuideRoot {
                position: pos.to_array(),
                direction: dir.to_array(),
                uv: [0., 0.],
                width: w,
                length: mean_len,
                card_index: 0,
            });
        }
    }
    let pair_count = grown.vertices.len() / 2;
    meta.attributes = AttributeCoverage {
        has_width: max_w > 0.,
        min_width: if min_w.is_finite() { min_w } else { 0. },
        max_width: max_w,
        mean_width: if pair_count > 0 {
            (sum_w / pair_count as f64) as f32
        } else {
            0.
        },
        has_flow: flow_verts > 0,
        authored_flow_vertices: flow_verts,
        uv_flow_vertices: 0,
        total_vertices: grown.vertices.len(),
        has_root_uv: true,
        has_guide_flags: false,
    };
    meta
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One card a unit wide and two long, hanging down from y 2. V runs
    /// from the root at the top to the tip. `mirror` flips U.
    fn card(x: f32, mirror: bool) -> (Vec<ModelVertex>, Vec<u32>) {
        let u = |a: f32| if mirror { 1. - a } else { a };
        let mut vertices = vec![];
        for row in 0..=2 {
            for col in 0..=1 {
                let p = Vec3::new(x + col as f32, 2. - row as f32, 0.);
                let mut v = ModelVertex::new(p, Vec3::Z, Vec2::new(u(col as f32), row as f32 / 2.));
                v.joints = [row as u16, 0, 0, 0];
                v.weights = [255, 0, 0, 0];
                vertices.push(v);
            }
        }
        (vertices, vec![0, 2, 1, 1, 2, 3, 2, 4, 3, 3, 4, 5])
    }
    fn spec() -> Spec {
        Spec { strands: 20, density: 0., segments: 4, width: 0.01, cover: 0., widest: 1., sag: 1., depth: 0., taper: 0.5, clump: 0.5, spread: 0., bare: 0.1, seed: 7 }
    }

    #[test]
    fn strands_run_root_to_tip_on_the_card_and_face_its_normal() {
        for mirror in [false, true] {
            let (vertices, indices) = card(0., mirror);
            let grown = grow(&vertices, &indices, &spec(), None);
            assert_eq!((grown.strands, grown.cards, grown.bare), (20, 1, 0));
            assert_eq!(grown.vertices.len(), 20 * 5 * 2);
            assert_eq!(grown.indices.len(), 20 * 4 * 6);
            assert_eq!(grown.anchors.len(), grown.vertices.len());
            assert!((grown.length - 40.).abs() < 0.5, "{}", grown.length);
            for strand in grown.vertices.chunks_exact(10) {
                for (j, pair) in strand.chunks_exact(2).enumerate() {
                    let [a, b] = [pair[0], pair[1]];
                    // Root at the top, tip at the bottom, whichever way U runs.
                    let centre = (Vec3::from_array(a.pos) + Vec3::from_array(b.pos)) * 0.5;
                    assert!((centre.y - (2. - 0.5 * j as f32)).abs() < 1e-3, "{centre}");
                    assert!((-1e-3..=1.001).contains(&centre.x) && (centre.z - 0.01).abs() < 1e-6);
                    let along = flow::decode(a.normal).unwrap();
                    assert!(along.dot(Vec3::NEG_Y) > 0.97, "{along}");
                    assert_eq!(a.normal, b.normal);
                    // Half the width to each side, narrowing over the last half.
                    assert_eq!(a.uv[0], -b.uv[0]);
                    assert_eq!(a.uv[1], j as f32 / 4.);
                    let wide = Vec3::from_array(b.pos).distance(Vec3::from_array(a.pos));
                    assert!((wide - 2. * b.uv[0]).abs() < 1e-4);
                    let expected = [0.01, 0.01, 0.01, 0.00575, 0.0015][j];
                    assert!((wide - expected).abs() < 1e-4, "{j} {wide}");
                }
            }
            // The ribbon's own face looks the way the card does.
            for t in grown.indices.chunks_exact(3) {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from_array(grown.vertices[i as usize].pos));
                let face = (b - a).cross(c - a);
                assert!(face.z > 0. && face.z > 0.99 * face.length(), "{face}");
            }
            // One number to a strand, never zero, and not the same on all.
            assert!(grown.vertices.chunks_exact(10).all(|s| s[0].color[3] > 0 && s.iter().all(|v| v.color[3] == s[0].color[3])));
            assert!(grown.vertices.iter().any(|v| v.color[3] != grown.vertices[0].color[3]));
            assert_eq!(grown.width, 0.01);
            // Same seed, same hair.
            let again = grow(&vertices, &indices, &spec(), None);
            assert!(again.vertices.iter().zip(&grown.vertices).all(|(a, b)| a.pos == b.pos && a.uv == b.uv));
        }
    }

    #[test]
    fn strands_take_their_joints_and_their_share_from_the_card() {
        let (mut vertices, mut indices) = card(0., false);
        // A second card three times as wide takes three strands in four.
        let (wide, more) = card(10., false);
        let base = vertices.len() as u32;
        vertices.extend(wide.into_iter().map(|mut v| {
            v.pos[0] = 10. + (v.pos[0] - 10.) * 3.;
            v
        }));
        indices.extend(more.into_iter().map(|i| base + i));
        let grown = grow(&vertices, &indices, &Spec { strands: 40, ..spec() }, None);
        assert_eq!((grown.strands, grown.cards), (40, 2));
        let far = grown.vertices.chunks_exact(10).filter(|s| s[0].pos[0] > 5.).count();
        assert_eq!(far, 30);
        for (v, anchor) in grown.vertices.iter().zip(&grown.anchors) {
            assert_eq!(v.weights.iter().map(|&w| w as u32).sum::<u32>(), 255);
            assert!((anchor.weights.iter().sum::<f32>() - 1.).abs() < 1e-4);
            // Rows are bound to joints 0, 1 and 2 from the root down. A
            // point between two rows shares their joints by its place.
            let row = v.uv[1] * 2.;
            let weight = |joint: u16| (0..4).filter(|&k| v.joints[k] == joint).map(|k| v.weights[k] as f32 / 255.).sum::<f32>();
            for joint in 0..3u16 {
                let expected = (1. - (row - joint as f32).abs()).max(0.);
                assert!((weight(joint) - expected).abs() < 0.01, "{joint} {row} {}", weight(joint));
            }
        }
    }

    #[test]
    fn strands_end_where_the_paint_ends_and_take_its_colour() {
        let (vertices, indices) = card(0., false);
        // Red hair over the top half of the texture, nothing below.
        let mut rgba = vec![0u8; 16 * 16 * 4];
        for y in 0..8 {
            for x in 0..16 {
                rgba[(y * 16 + x) * 4..][..4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let pigment = Pigment::reduce(&rgba, 16, 16).unwrap();
        let grown = grow(&vertices, &indices, &spec(), Some(&pigment));
        assert_eq!(grown.strands, 20);
        for v in &grown.vertices {
            assert!(v.pos[1] > 0.9, "{:?}", v.pos);
            assert!(v.color[0] > 235 && v.color[1] == 0 && v.color[2] == 0, "{:?}", v.color);
        }
        // Tips reach the edge of the paint, and taper there.
        let lowest = grown.vertices.iter().map(|v| v.pos[1]).fold(f32::MAX, f32::min);
        assert!(lowest < 1.1, "{lowest}");
        // A clear texture grows nothing.
        let clear = Pigment::reduce(&vec![0u8; 16 * 16 * 4], 16, 8).unwrap();
        let none = grow(&vertices, &indices, &spec(), Some(&clear));
        assert_eq!((none.strands, none.bare, none.vertices.len()), (0, 20, 0));
        // Clear texels do not darken the reduced colour beside them.
        let small = Pigment::reduce(&rgba, 16, 2).unwrap();
        assert_eq!(&small.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(small.rgba[2 * 4 + 3], 0);
    }

    #[test]
    fn strands_widen_to_cover_their_card_and_spread_under_it() {
        let (vertices, indices) = card(0., false);
        // Twenty strands across a unit of card, three and a half deep.
        let grown = grow(&vertices, &indices, &Spec { cover: 3.5, depth: 0.2, ..spec() }, None);
        assert!((grown.width - 0.175).abs() < 1e-6, "{}", grown.width);
        let roots = grown.vertices.chunks_exact(10).map(|s| (s[0].pos[2] + s[1].pos[2]) * 0.5).collect::<Vec<_>>();
        let (low, high) = roots.iter().fold((f32::MAX, f32::MIN), |m, &z| (m.0.min(z), m.1.max(z)));
        assert!(high <= 0.3751 && low >= 0.1749 && high - low > 0.1, "{low} {high}");
        // The width stops growing at the widest allowed.
        assert_eq!(grow(&vertices, &indices, &Spec { cover: 3.5, widest: 0.05, ..spec() }, None).width, 0.05);
        // Without a number the card's width sets it: a unit across here.
        let dense = grow(&vertices, &indices, &Spec { strands: 0, density: 300., ..spec() }, None);
        assert_eq!(dense.strands, 300);
        assert_eq!(grow(&vertices, &indices, &Spec { strands: 0, density: 5., ..spec() }, None).strands, 200);
        // Enough strands keep the width they asked for.
        let fine = grow(&vertices, &indices, &Spec { strands: 2000, cover: 3.5, ..spec() }, None);
        assert_eq!(fine.width, 0.01);
    }

    #[test]
    fn short_hair_roots_all_over_a_cap_and_lifts_at_the_tip() {
        // Left to choose, a strip of long hair roots at its top edge and a
        // piece wider than it is long roots everywhere.
        let (strip, indices) = card(0., false);
        let cap = strip.iter().map(|v| ModelVertex { pos: [v.pos[0] * 6., v.pos[1], v.pos[2]], ..*v }).collect::<Vec<_>>();
        let choose = Spec { spread: -1., depth: 0.05, strands: 60, ..spec() };
        let roots = |grown: &Grown| grown.vertices.chunks_exact(10).map(|s| s[0].pos[1]).collect::<Vec<_>>();
        let long = grow(&strip, &indices, &choose, None);
        assert!(roots(&long).iter().all(|&y| (y - 2.).abs() < 1e-3));
        let short = grow(&cap, &indices, &choose, None);
        assert_eq!(short.strands, 60);
        let high = roots(&short);
        assert!(high.iter().any(|&y| y < 1.5) && high.iter().any(|&y| y > 1.9), "{high:?}");
        for strand in short.vertices.chunks_exact(10) {
            // Part of the cap's length, still root to tip, on the cap.
            let (root, tip) = (Vec3::from_array(strand[0].pos), Vec3::from_array(strand[8].pos));
            assert!((1.0..1.5).contains(&(root.y - tip.y)), "{root} {tip}");
            assert!(tip.y > -1e-3 && flow::decode(strand[4].normal).unwrap().y < -0.9);
            // The tip stands further off the surface than the root.
            assert!(tip.z > root.z, "{root} {tip}");
        }
        assert!((short.length / 60. - 1.285).abs() < 0.15, "{}", short.length);
    }

    #[test]
    fn a_strand_takes_more_points_where_its_card_curves() {
        // A card bent a quarter of the way round a unit cylinder, then
        // hanging straight for as far again.
        let turn = std::f32::consts::FRAC_PI_2;
        let rows = 32;
        let mut vertices = vec![];
        let mut indices = vec![];
        for row in 0..=rows {
            let s = row as f32 / rows as f32 * 2.;
            let (p, n) = if s < 1. {
                let a = s * turn;
                (Vec3::new(0., a.cos(), a.sin()), Vec3::new(0., a.cos(), a.sin()))
            } else {
                (Vec3::new(0., -(s - 1.) * turn, 1.), Vec3::Z)
            };
            for col in 0..=1 {
                vertices.push(ModelVertex::new(p + Vec3::X * col as f32 * 0.2, n, Vec2::new(col as f32, s * 0.5)));
            }
            if row < rows {
                let a = row as u32 * 2;
                indices.extend([a, a + 2, a + 1, a + 1, a + 2, a + 3]);
            }
        }
        let bent = |sag| Spec { strands: 4, segments: 2, clump: 0., sag, ..spec() };
        // Two straight pieces cut a quarter turn 0.29 deep.
        let coarse = grow(&vertices, &indices, &bent(1.), None);
        assert_eq!((coarse.strands, coarse.vertices.len()), (4, 4 * 3 * 2));
        let fine = grow(&vertices, &indices, &bent(0.03), None);
        assert_eq!(fine.strands, 4);
        // The bend takes all four steps of its segment, the fall none.
        assert_eq!(fine.vertices.len(), 4 * 6 * 2);
        let strand = &fine.vertices[..12];
        let places = strand.iter().step_by(2).map(|v| v.uv[1]).collect::<Vec<_>>();
        assert_eq!(places, [0., 0.125, 0.25, 0.375, 0.5, 1.]);
        for pair in strand.chunks(2).collect::<Vec<_>>().windows(2) {
            let mid = (Vec3::from(pair[0][0].pos) + Vec3::from(pair[1][0].pos)) * 0.5;
            if mid.z < 0.999 {
                assert!(Vec2::new(mid.y, mid.z).length() > 1. - 0.03, "{mid}");
            }
        }
        assert_eq!(fine.indices.len(), 4 * 5 * 6);
    }

    #[test]
    fn nothing_grows_without_a_surface_or_a_width() {
        let (vertices, indices) = card(0., false);
        assert_eq!(grow(&vertices, &indices, &Spec { strands: 0, ..spec() }, None).vertices.len(), 0);
        assert_eq!(grow(&vertices, &indices, &Spec { width: 0., ..spec() }, None).vertices.len(), 0);
        assert_eq!(grow(&[], &[], &spec(), None).vertices.len(), 0);
        // Texture coordinates that collapse leave no line to follow.
        let flat = vertices.iter().map(|v| ModelVertex { uv: [0.5, 0.5], ..*v }).collect::<Vec<_>>();
        assert_eq!(grow(&flat, &indices, &spec(), None).strands, 0);
    }

    #[test]
    fn inspect_cards_and_grown_report_curves_guide_roots_width_and_flow() {
        let (mut vertices, mut indices) = card(0., false);
        let (second, more) = card(3., true);
        let base = vertices.len() as u32;
        vertices.extend(second);
        indices.extend(more.into_iter().map(|i| base + i));

        let meta = inspect_cards(&vertices, &indices, &spec());
        assert_eq!(meta.card_count, 2);
        assert_eq!(meta.estimated_curves, 20);
        assert!((meta.total_card_width - 2.).abs() < 0.05);
        assert!((meta.mean_card_length - 2.).abs() < 0.05);
        assert_eq!(meta.guide_roots.len(), 2);
        for root in &meta.guide_roots {
            assert!(root.position[1] > 1.9, "{root:?}");
            assert!(Vec3::from_array(root.direction).dot(Vec3::NEG_Y) > 0.99, "{root:?}");
            assert!(root.width > 0. && root.length > 1.9);
        }
        assert!(meta.attributes.has_width && meta.attributes.has_flow && meta.attributes.has_root_uv);
        assert_eq!(meta.attributes.uv_flow_vertices, vertices.len());
        assert_eq!(meta.attributes.authored_flow_vertices, 0);
        assert_eq!(meta.recommended_spread, 0.);

        // Grown ribbons carry authored per-vertex flow and root samples.
        let grown = grow(&vertices, &indices, &spec(), None);
        let grown_meta = inspect_grown(&grown);
        assert_eq!(grown_meta.curve_count, 20);
        assert_eq!(grown_meta.card_count, 2);
        assert_eq!(grown_meta.guide_roots.len(), 20);
        assert!(grown_meta.attributes.has_flow && grown_meta.attributes.has_width);
        assert_eq!(grown_meta.attributes.authored_flow_vertices, grown.vertices.len());
        assert!(grown_meta.attributes.min_width > 0. && grown_meta.attributes.max_width >= grown_meta.attributes.min_width);

        // Empty card mesh produces clean zeroed metadata.
        let empty = inspect_cards(&[], &[], &spec());
        assert_eq!(empty.card_count, 0);
        assert_eq!(empty.estimated_curves, 0);
        assert!(empty.guide_roots.is_empty());
    }

    #[test]
    fn lifted_groom_caps_support_ue5_guide_counts_segments_and_density() {
        // 128 distinct hair cards exceed the legacy 64-guide metadata ceiling.
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for c in 0..128 {
            let (cv, ci) = card(c as f32 * 2.0, false);
            let base = vertices.len() as u32;
            vertices.extend(cv);
            indices.extend(ci.into_iter().map(|i| base + i));
        }
        let meta = inspect_cards(&vertices, &indices, &Spec { strands: 128, ..spec() });
        assert_eq!(meta.card_count, 128);
        assert_eq!(meta.guide_roots.len(), 128, "all 128 card guide roots must be retained");

        // High density exceeds the legacy 12,000 density-derived curve cap.
        let dense_meta = inspect_cards(
            &vertices[..6],
            &indices[..12],
            &Spec { strands: 0, density: 50_000., ..spec() },
        );
        assert_eq!(dense_meta.estimated_curves, 50_000);

        // Strands support > 32 segments (e.g. 48) and > 64 grown guide roots.
        let grown = grow(
            &vertices[..6],
            &indices[..12],
            &Spec { strands: 128, segments: 48, sag: 1., ..spec() },
            None,
        );
        assert_eq!(grown.strands, 128);
        assert_eq!(grown.vertices.len(), 128 * 49 * 2);
        let grown_meta = inspect_grown(&grown);
        assert_eq!(grown_meta.curve_count, 128);
        assert_eq!(grown_meta.guide_roots.len(), 128);
    }
}
