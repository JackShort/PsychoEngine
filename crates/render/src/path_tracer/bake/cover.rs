//! What a part's texels lie on: spots on its triangles for the rays to start
//! from, and the edges where two charts of one smooth surface meet.
use art::Vec3;
use std::collections::HashMap;

/// A spot on a triangle of the traced scene: its number and barycentrics.
pub type Spot = (u32, [f32; 2]);
/// Spots a texel, one in each of its quarters.
pub const SPOTS: usize = 4;
/// Faces that meet at less than this angle are taken for one smooth surface.
const SMOOTH: f32 = 0.766;

pub struct Face {
    /// Its place among the leaves of the hierarchy.
    pub id: u32,
    /// Texels from the corner of the part's block.
    pub uv: [[f32; 2]; 3],
    pub corners: [Vec3; 3],
}
/// One texel that some triangle covers.
pub struct Texel {
    pub index: u32,
    pub spots: [Spot; SPOTS],
}
pub struct Cover {
    pub size: [u32; 2],
    pub texels: Vec<Texel>,
    /// The chart of each texel of the block, from 1, or 0.
    pub chart: Vec<u32>,
    /// Pairs of places that show the same point of a surface.
    pub seams: Vec<[[f32; 2]; 2]>,
}

/// Four places to try in each quarter of a texel, the middle ones first and
/// then toward the rim, where a chart may only just reach in.
fn places() -> impl Iterator<Item = (usize, usize, [f32; 2])> {
    const TRY: [[f32; 2]; 4] = [[0.21, 0.29], [0.38, 0.12], [0.08, 0.42], [0.47, 0.47]];
    (0..4).flat_map(|q| {
        let sign = |b: usize| if b == 0 { -1. } else { 1. };
        TRY.iter().enumerate().map(move |(rank, p)| (q, rank, [p[0] * sign(q & 1), p[1] * sign(q >> 1)]))
    })
}
fn cross(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}
fn less(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}
fn charts(faces: &[Face]) -> Vec<u32> {
    fn top(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    let mut ids = HashMap::<[u32; 2], u32>::new();
    let mut root: Vec<u32> = vec![];
    let mut first = vec![];
    for f in faces {
        let id = f.uv.map(|p| {
            *ids.entry(p.map(f32::to_bits)).or_insert_with(|| {
                root.push(root.len() as u32);
                root.len() as u32 - 1
            })
        });
        for k in 1..3 {
            let (a, b) = (top(&mut root, id[0]), top(&mut root, id[k]));
            root[b as usize] = a;
        }
        first.push(id[0]);
    }
    first.into_iter().map(|i| top(&mut root, i) + 1).collect()
}

pub fn cover(faces: &[Face], size: [u32; 2]) -> Cover {
    let [w, h] = size.map(|s| s as usize);
    let of = charts(faces);
    let none = (u32::MAX, [0.; 2]);
    // The best spot of each quarter so far and its rank.
    let mut found = vec![[(u8::MAX, none); SPOTS]; w * h];
    let mut chart = vec![0u32; w * h];
    for (f, &own) in faces.iter().zip(&of) {
        let (e1, e2) = (less(f.uv[1], f.uv[0]), less(f.uv[2], f.uv[0]));
        let area = cross(e1, e2);
        if area == 0. {
            continue;
        }
        let end = |k: usize, up: bool| f.uv.iter().map(|p| p[k]).fold(if up { f32::MIN } else { f32::MAX }, if up { f32::max } else { f32::min });
        let range = |k: usize, n: usize| (end(k, false).floor().max(0.) as usize)..(end(k, true).floor() as usize + 1).min(n);
        for y in range(1, h) {
            for x in range(0, w) {
                let at = y * w + x;
                for (quarter, rank, p) in places() {
                    let best = &mut found[at][quarter];
                    if best.0 <= rank as u8 {
                        continue;
                    }
                    let q = less([x as f32 + 0.5 + p[0], y as f32 + 0.5 + p[1]], f.uv[0]);
                    let (u, v) = (cross(q, e2) / area, cross(e1, q) / area);
                    if u >= -1e-5 && v >= -1e-5 && u + v <= 1.00001 {
                        *best = (rank as u8, (f.id, [u.max(0.), v.max(0.)]));
                        chart[at] = own;
                    }
                }
            }
        }
    }
    let texels = found
        .iter()
        .enumerate()
        .filter_map(|(i, spots)| {
            let some = spots.iter().find(|s| s.0 != u8::MAX)?.1;
            Some(Texel { index: i as u32, spots: spots.map(|s| if s.0 == u8::MAX { some } else { s.1 }) })
        })
        .collect();
    Cover { size, texels, chart, seams: seams(faces) }
}

/// Points along every edge that two faces of a smooth surface share in space
/// but not in the atlas.
fn seams(faces: &[Face]) -> Vec<[[f32; 2]; 2]> {
    type Edge = [[u32; 3]; 2];
    let mut edges = HashMap::<Edge, Vec<(usize, usize, bool)>>::new();
    let mut order = vec![];
    for (i, f) in faces.iter().enumerate() {
        let key = f.corners.map(|p| (p + Vec3::ZERO).to_array().map(f32::to_bits));
        for k in 0..3 {
            let (a, b) = (key[k], key[(k + 1) % 3]);
            if a != b {
                let e = if a < b { [a, b] } else { [b, a] };
                edges.entry(e).or_insert_with(|| {
                    order.push(e);
                    vec![]
                })
                .push((i, k, a < b));
            }
        }
    }
    let normal = |f: &Face| (f.corners[1] - f.corners[0]).cross(f.corners[2] - f.corners[0]).normalize_or_zero();
    let mut out = vec![];
    for e in order {
        let [a, b] = edges[&e][..] else { continue };
        if normal(&faces[a.0]).dot(normal(&faces[b.0])) < SMOOTH {
            continue;
        }
        let ends = |(i, k, forward): (usize, usize, bool)| {
            let uv = &faces[i].uv;
            if forward { [uv[k], uv[(k + 1) % 3]] } else { [uv[(k + 1) % 3], uv[k]] }
        };
        let (p, q) = (ends(a), ends(b));
        if p == q {
            continue;
        }
        let long = |e: [[f32; 2]; 2]| (e[1][0] - e[0][0]).hypot(e[1][1] - e[0][1]);
        let steps = (long(p).max(long(q)) * 2.).ceil().clamp(1., 65536.) as usize;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let on = |e: [[f32; 2]; 2]| [0, 1].map(|k| e[0][k] + (e[1][k] - e[0][k]) * t);
            out.push([on(p), on(q)]);
        }
    }
    out
}
