//! Attribute-aware mesh repair and constrained triangular remeshing. Edges
//! split consistently in metre space. UV islands and material boundaries
//! remain independent even when they share a geometric position.
use super::*;
use art::vec3;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Options {
    mode: String,
    weld: f32,
    passes: u32,
    max_edge: Option<f32>,
    relax: f32,
    flips: bool,
    normals: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            mode: "repair".into(),
            weld: 0.,
            passes: 1,
            max_edge: None,
            relax: 0.,
            flips: true,
            normals: false,
        }
    }
}
#[derive(Default)]
struct Counts {
    welded: usize,
    degenerate: usize,
    duplicates: usize,
    splits: usize,
    flips: usize,
    relaxed: usize,
}

fn edge(a: u32, b: u32) -> [u32; 2] {
    [a.min(b), a.max(b)]
}
fn pos(v: &ModelVertex) -> Vec3 {
    Vec3::from_array(v.pos)
}
fn normal(v: &ModelVertex) -> Vec3 {
    vec3(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32).normalize_or(Vec3::Y)
}
fn geometric(vertices: &[ModelVertex], [a, b, c]: [u32; 3]) -> Vec3 {
    let [a, b, c] = [a, b, c].map(|i| pos(&vertices[i as usize]));
    (b - a).cross(c - a)
}
fn metric(part: &RawPiece, xf: Mat4, pose: &Pose) -> Vec<Vec3> {
    let p = Piece {
        node: part.node,
        skin: part.skin,
        ..Default::default()
    };
    part.vertices
        .iter()
        .enumerate()
        .map(|(i, v)| model_point(xf, &p, pose, v, part.position(i, pose)))
        .collect()
}
fn repair(p: &mut RawPiece, points: &[Vec3], tolerance: f32, count: &mut Counts) {
    let mut lookup = HashMap::new();
    let mut remap = Vec::with_capacity(p.vertices.len());
    let mut compact = vec![];
    let mut origins = vec![];
    for (i, v) in p.vertices.iter().enumerate() {
        let position = if tolerance == 0. {
            v.pos
                .map(|x| if x == 0. { 0 } else { i64::from(x.to_bits()) })
        } else {
            points[i]
                .to_array()
                .map(|x| (x as f64 / tolerance as f64).round() as i64)
        };
        let key = (
            position,
            v.normal,
            v.color,
            v.uv.map(|x| if x == 0. { 0 } else { x.to_bits() }),
            v.joints,
            v.weights,
            p.targets
                .iter()
                .map(|shape| {
                    let d = shape[i];
                    (
                        d.position.to_array().map(f32::to_bits),
                        d.normal.to_array().map(f32::to_bits),
                    )
                })
                .collect::<Vec<_>>(),
        );
        let k = lookup.entry(key).or_insert_with(|| {
            let k = compact.len();
            compact.push(*v);
            if !p.targets.is_empty() {
                origins.push(i);
            }
            k as u32
        });
        remap.push(*k);
    }
    count.welded += p.vertices.len() - compact.len();
    let mut clean = vec![];
    let mut unique = HashSet::new();
    for t in p.indices.chunks_exact(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| remap[i as usize]);
        if a == b || a == c || b == c || geometric(&compact, [a, b, c]).length_squared() <= 1e-30 {
            count.degenerate += 1;
            continue;
        }
        let key = if b < a && b < c {
            [b, c, a]
        } else if c < a && c < b {
            [c, a, b]
        } else {
            [a, b, c]
        };
        if !unique.insert(key) {
            count.duplicates += 1;
            continue;
        }
        clean.extend([a, b, c]);
    }
    p.vertices = compact;
    for target in &mut p.targets {
        *target = origins.iter().map(|&i| target[i]).collect();
    }
    p.indices = clean;
}
fn midpoint(a: &ModelVertex, b: &ModelVertex) -> Result<ModelVertex> {
    let uv = (Vec2::from_array(a.uv) + Vec2::from_array(b.uv)) * 0.5;
    let mut v = ModelVertex::new(
        (pos(a) + pos(b)) * 0.5,
        (normal(a) + normal(b)).normalize_or(normal(a)),
        uv,
    );
    v.color = std::array::from_fn(|i| {
        let x = a.color[i] as f32;
        let y = b.color[i] as f32;
        if i == 3 {
            ((x + y) * 0.5).round() as u8
        } else {
            ((x * x + y * y) * 0.5).sqrt().round() as u8
        }
    });
    if a.joints == b.joints && a.weights == b.weights {
        v.joints = a.joints;
        v.weights = a.weights;
    } else {
        let mut influences = [(0u16, 0f32); 8];
        let mut n = 0;
        for source in [a, b] {
            for (joint, weight) in source.joints.into_iter().zip(source.weights) {
                if weight == 0 {
                    continue;
                }
                if let Some(slot) = influences[..n].iter_mut().find(|v| v.0 == joint) {
                    slot.1 += weight as f32;
                } else {
                    influences[n] = (joint, weight as f32);
                    n += 1;
                }
            }
        }
        weights(&mut v, influences[..n].iter().copied(), MAX_NODES)?;
    }
    Ok(v)
}
fn refine(p: &mut RawPiece, metric: &[Vec3], limit: Option<f32>, count: &mut Counts) -> Result<()> {
    let mut split = HashMap::new();
    let mut output = vec![];
    let max = limit.unwrap_or(0.).powi(2);
    for tri in p.indices.chunks_exact(3) {
        let mut mid = [None; 3];
        for k in 0..3 {
            let a = tri[k];
            let b = tri[(k + 1) % 3];
            if metric[a as usize].distance_squared(metric[b as usize]) <= max {
                continue;
            }
            let key = edge(a, b);
            let index = if let Some(&i) = split.get(&key) {
                i
            } else {
                let v = midpoint(&p.vertices[a as usize], &p.vertices[b as usize])?;
                let i = p.vertices.len() as u32;
                ensure!(
                    (i as usize + 1) * p.targets.len() <= morph::MAX_SOURCE_DELTAS,
                    "subdivision exceeds source blend shape budget"
                );
                for shape in &mut p.targets {
                    let (a, b) = (shape[a as usize], shape[b as usize]);
                    shape.push(RawDelta {
                        position: (a.position + b.position) * 0.5,
                        normal: (a.normal + b.normal) * 0.5,
                    });
                }
                p.vertices.push(v);
                split.insert(key, i);
                i
            };
            mid[k] = Some(index);
        }
        let n = mid.iter().flatten().count();
        match n {
            0 => output.extend_from_slice(tri),
            1 => {
                let k = mid.iter().position(Option::is_some).unwrap();
                let [a, b, c] = [tri[k], tri[(k + 1) % 3], tri[(k + 2) % 3]];
                let m = mid[k].unwrap();
                output.extend([a, m, c, m, b, c]);
            }
            2 => {
                let k = (mid.iter().position(Option::is_none).unwrap() + 1) % 3;
                let [a, b, c] = [tri[k], tri[(k + 1) % 3], tri[(k + 2) % 3]];
                let m = mid[k].unwrap();
                let n = mid[(k + 1) % 3].unwrap();
                output.extend([m, b, n]);
                let q = |i: u32| pos(&p.vertices[i as usize]);
                if q(a).distance_squared(q(n)) <= q(m).distance_squared(q(c)) {
                    output.extend([a, m, n, a, n, c]);
                } else {
                    output.extend([a, m, c, m, n, c]);
                }
            }
            _ => {
                let [a, b, c] = [tri[0], tri[1], tri[2]];
                let [m, n, q] = mid.map(Option::unwrap);
                output.extend([a, m, q, m, b, n, q, n, c, m, n, q]);
            }
        }
        ensure!(
            output.len() <= MAX_TRIANGLES * 3 && p.vertices.len() <= MAX_VERTICES,
            "retopology subdivision exceeds capacity"
        );
    }
    count.splits += split.len();
    p.indices = output;
    Ok(())
}
fn quality(vertices: &[ModelVertex], t: [u32; 3]) -> f32 {
    let [a, b, c] = t.map(|i| pos(&vertices[i as usize]));
    (b - a).cross(c - a).length()
        / (a.distance_squared(b) + b.distance_squared(c) + c.distance_squared(a)).max(1e-30)
}
fn winding(vertices: &[ModelVertex], t: [u32; 3]) -> f32 {
    let [a, b, c] = t.map(|i| Vec2::from_array(vertices[i as usize].uv));
    (b - a).perp_dot(c - a)
}

/// Flip only disjoint, two-sided interior edges that improve both triangles'
/// minimum quality and preserve normal direction and texture orientation.
fn improve(p: &mut RawPiece, opts: &Options, count: &mut Counts) {
    let triangles = p.indices.len() / 3;
    let mut incident = HashMap::<[u32; 2], (usize, usize)>::new();
    let mut links = if opts.relax > 0. {
        vec![vec![]; p.vertices.len()]
    } else {
        vec![]
    };
    for (i, t) in p.indices.chunks_exact(3).enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let item = incident.entry(edge(a, b)).or_insert((i, 0));
            item.1 += 1;
            if opts.relax > 0. {
                links[a as usize].push(b);
                links[b as usize].push(a);
            }
        }
    }
    if opts.flips {
        let mut used = vec![false; triangles];
        let mut created = HashSet::new();
        for i in 0..triangles {
            if used[i] {
                continue;
            }
            for k in 0..3 {
                let [a, b, c] = [0, 1, 2].map(|d| p.indices[i * 3 + (d + k) % 3]);
                let Some(&(j, 2)) = incident.get(&edge(a, b)) else {
                    continue;
                };
                if j >= i || used[j] {
                    continue;
                }
                let Some(index) = (0..3)
                    .find(|&d| p.indices[j * 3 + d] == b && p.indices[j * 3 + (d + 1) % 3] == a)
                else {
                    continue;
                };
                let d = p.indices[j * 3 + (index + 2) % 3];
                if d == c || incident.contains_key(&edge(c, d)) || created.contains(&edge(c, d)) {
                    continue;
                }
                let old = [[a, b, c], [b, a, d]];
                let new = [[c, d, b], [d, c, a]];
                let min = |faces: [[u32; 3]; 2]| {
                    quality(&p.vertices, faces[0]).min(quality(&p.vertices, faces[1]))
                };
                if min(new) <= min(old) + 0.005 {
                    continue;
                }
                let up = geometric(&p.vertices, old[0]).normalize_or_zero();
                if [old[1], new[0], new[1]]
                    .iter()
                    .any(|&f| geometric(&p.vertices, f).normalize_or_zero().dot(up) < 0.965)
                {
                    continue;
                }
                let uv = winding(&p.vertices, old[0]);
                if uv.abs() > 1e-10
                    && [old[1], new[0], new[1]]
                        .iter()
                        .any(|&f| winding(&p.vertices, f) * uv <= 0.)
                {
                    continue;
                }
                p.indices[i * 3..i * 3 + 3].copy_from_slice(&new[0]);
                p.indices[j * 3..j * 3 + 3].copy_from_slice(&new[1]);
                used[i] = true;
                used[j] = true;
                created.insert(edge(c, d));
                count.flips += 1;
                break;
            }
        }
    }
    if opts.relax > 0. {
        let mut vertices = p.vertices.clone();
        let mut moved = 0usize;
        for (i, adjacent) in links.iter_mut().enumerate() {
            adjacent.sort_unstable();
            adjacent.dedup();
            if adjacent.len() < 3
                || adjacent
                    .iter()
                    .any(|&j| incident[&edge(i as u32, j)].1 != 2)
            {
                continue;
            }
            let center = adjacent
                .iter()
                .map(|&j| pos(&p.vertices[j as usize]))
                .sum::<Vec3>()
                / adjacent.len() as f32;
            let point = pos(&p.vertices[i]);
            let n = normal(&p.vertices[i]);
            let delta = center - point;
            let shifted = point + (delta - n * delta.dot(n)) * opts.relax;
            vertices[i].pos = shifted.to_array();
            moved += usize::from(point != shifted);
        }
        let valid = p.indices.chunks_exact(3).all(|t| {
            let tri = [t[0], t[1], t[2]];
            geometric(&vertices, tri).dot(geometric(&p.vertices, tri)) > 0.
        });
        if valid {
            p.vertices = vertices;
            count.relaxed += moved;
        }
    }
}
fn recalculate(p: &mut RawPiece) {
    let mut normals = vec![Vec3::ZERO; p.vertices.len()];
    for t in p.indices.chunks_exact(3) {
        let n = geometric(&p.vertices, [t[0], t[1], t[2]]);
        for &i in t {
            normals[i as usize] += n;
        }
    }
    for (v, n) in p.vertices.iter_mut().zip(normals) {
        v.normal = n
            .normalize_or(normal(v))
            .extend(0.)
            .to_array()
            .map(|x| (x * 127.).round() as i8);
    }
}
pub(super) fn rebuild(source: &mut Source, value: &Value) -> Result<Value> {
    let opts = if let Some(mode) = value.as_str() {
        Options {
            mode: mode.into(),
            ..Default::default()
        }
    } else {
        serde_json::from_value(value.clone())?
    };
    ensure!(
        matches!(opts.mode.as_str(), "repair" | "rebuild")
            && (0.0..=0.25).contains(&opts.weld)
            && (1..=3).contains(&opts.passes)
            && (0.0..=0.45).contains(&opts.relax)
            && opts.max_edge.is_none_or(|m| (1e-6..=10_000.).contains(&m)),
        "topology expects repair or rebuild, weld 0..0.25 m, 1..3 passes, relax 0..0.45 and positive maxEdge in metres"
    );
    let xf = source.basis.unwrap_or(Mat4::IDENTITY);
    let mut pose = Pose::default();
    source.rig.sample(&source.keys, None, 0., false, &mut pose);
    let mut count = Counts::default();
    for p in &mut source.pieces {
        let points = metric(p, xf, &pose);
        repair(p, &points, opts.weld, &mut count);
    }
    source.pieces.retain(|p| !p.indices.is_empty());
    source.recount()?;
    let repaired = source.triangles;
    if opts.mode == "rebuild" {
        for _ in 0..opts.passes {
            ensure!(
                source.triangles <= 750_000 || opts.max_edge.is_some(),
                "lower the source triangle count or use maxEdge"
            );
            let mut total = 0;
            for p in &mut source.pieces {
                let points = metric(p, xf, &pose);
                refine(p, &points, opts.max_edge, &mut count)?;
                total += p.indices.len() / 3;
                ensure!(total <= MAX_TRIANGLES, "rebuild exceeds triangle budget");
                if opts.flips || opts.relax > 0. {
                    improve(p, &opts, &mut count);
                }
            }
            source.recount()?;
        }
    }
    // New and moved vertices, or new normals, need a frame of their own:
    // every tangent is made again when the model is stored.
    if opts.mode == "rebuild" || opts.normals {
        for v in source.pieces.iter_mut().flat_map(|p| &mut p.vertices) {
            v.tangent = [0; 4];
        }
    }
    if opts.normals {
        for p in &mut source.pieces {
            recalculate(p);
            for target in &mut p.targets {
                morph::generate_normals(&p.vertices, &p.indices, target);
            }
        }
    }
    Ok(
        json!({"mode":opts.mode,"repairedTriangles":repaired,"rebuiltTriangles":source.triangles,
        "weldedVertices":count.welded,"removedDegenerate":count.degenerate,"removedDuplicate":count.duplicates,
        "splitEdges":count.splits,"flippedEdges":count.flips,"relaxedVertices":count.relaxed,"recalculatedNormals":opts.normals}),
    )
}
