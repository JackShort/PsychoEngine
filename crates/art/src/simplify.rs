//! Deterministic quadric-error mesh simplification ported from meshoptimizer 0.25
//! by Arseny Kapoulkine (2016–2025, MIT license).
//!
//! Every floating-point contraction site uses exact single-rounding IEEE-754 binary32
//! FMA (`q_fma`) and matches the canonical Apple Clang ARM64 `meshoptimizer 0.25`
//! reduction order bit-for-bit across Windows MSVC x86_64, macOS ARM64, Linux, and
//! Wasm32 without depending on C++ compiler flags or architecture-specific contraction.

use glam::Vec3;

/// Lock a vertex so it is never collapsed onto another vertex.
pub const VERTEX_LOCK: u8 = 1;
/// Protect an attribute-seam vertex under [`OPT_PERMISSIVE`].
pub const VERTEX_PROTECT: u8 = 2;

/// Option flags matching `meshopt::SimplifyOptions` / `meshoptimizer.h`.
pub const OPT_NONE: u32 = 0;
pub const OPT_LOCK_BORDER: u32 = 1;
pub const OPT_SPARSE: u32 = 2;
pub const OPT_ERROR_ABSOLUTE: u32 = 4;
pub const OPT_PRUNE: u32 = 8;
pub const OPT_REGULARIZE: u32 = 16;
pub const OPT_PERMISSIVE: u32 = 32;

const Q_NONE: u32 = 0xffff_ffff;
const Q_MANIFOLD: u8 = 0;
const Q_BORDER: u8 = 1;
const Q_SEAM: u8 = 2;
const Q_COMPLEX: u8 = 3;
const Q_LOCKED: u8 = 4;

#[derive(Clone, Copy, Default)]
struct QEdge {
    next: u32,
    prev: u32,
}

struct QAdjacency {
    starts: Vec<u32>,
    edges: Vec<QEdge>,
}

impl QAdjacency {
    fn new(n: usize, count: usize) -> Self {
        Self {
            starts: vec![0; n + 1],
            edges: vec![QEdge::default(); count],
        }
    }

    /// Populate adjacency in face order using counts as insertion cursors.
    /// Before insertion `starts[v + 1]` gives the first slot for `v`.
    /// After insertion it gives the first slot for `v + 1`.
    fn rebuild(&mut self, indices: &[u32], remap: &[u32]) {
        self.starts.fill(0);
        let starts = self.starts.as_mut_slice();
        let edges = self.edges.as_mut_slice();
        let has_remap = !remap.is_empty();
        if has_remap {
            for &idx in indices {
                starts[remap[idx as usize] as usize + 1] =
                    starts[remap[idx as usize] as usize + 1].wrapping_add(1);
            }
        } else {
            for &idx in indices {
                starts[idx as usize + 1] = starts[idx as usize + 1].wrapping_add(1);
            }
        }
        let mut at = 0u32;
        for slot in &mut starts[1..] {
            let count = *slot;
            *slot = at;
            at = at.wrapping_add(count);
        }
        if has_remap {
            for tri in indices.chunks_exact(3) {
                let a = remap[tri[0] as usize];
                let b = remap[tri[1] as usize];
                let c = remap[tri[2] as usize];
                let p = a as usize + 1;
                let q = b as usize + 1;
                let r = c as usize + 1;
                let ep = starts[p];
                starts[p] = ep.wrapping_add(1);
                edges[ep as usize] = QEdge { next: b, prev: c };
                let eq = starts[q];
                starts[q] = eq.wrapping_add(1);
                edges[eq as usize] = QEdge { next: c, prev: a };
                let er = starts[r];
                starts[r] = er.wrapping_add(1);
                edges[er as usize] = QEdge { next: a, prev: b };
            }
        } else {
            for tri in indices.chunks_exact(3) {
                let a = tri[0];
                let b = tri[1];
                let c = tri[2];
                let p = a as usize + 1;
                let q = b as usize + 1;
                let r = c as usize + 1;
                let ep = starts[p];
                starts[p] = ep.wrapping_add(1);
                edges[ep as usize] = QEdge { next: b, prev: c };
                let eq = starts[q];
                starts[q] = eq.wrapping_add(1);
                edges[eq as usize] = QEdge { next: c, prev: a };
                let er = starts[r];
                starts[r] = er.wrapping_add(1);
                edges[er as usize] = QEdge { next: a, prev: b };
            }
        }
    }
}

#[inline(always)]
fn q_adj_has(starts: &[u32], edges: &[QEdge], a: u32, b: u32) -> bool {
    let v = a as usize;
    for e in &edges[starts[v] as usize..starts[v + 1] as usize] {
        if e.next == b {
            return true;
        }
    }
    false
}

struct QTopology {
    root: Vec<u32>,
    wedge: Vec<u32>,
    kind: Vec<u8>,
    forward: Vec<u32>,
    reverse: Vec<u32>,
}

fn q_has_edge(roots: &[u32], wedges: &[u32], starts: &[u32], edges: &[QEdge], a: u32, b: u32) -> bool {
    let rb = roots[b as usize];
    let mut v = a as usize;
    loop {
        for e in &edges[starts[v] as usize..starts[v + 1] as usize] {
            if roots[e.next as usize] == rb {
                return true;
            }
        }
        v = wedges[v] as usize;
        if v == a as usize {
            break;
        }
    }
    false
}

fn q_buckets(n: usize) -> usize {
    let mut size = 1usize;
    let bound = n + n / 4 + 1;
    while size < bound {
        size <<= 1;
    }
    size
}

/// First-appearance order avoids a full vertex-sized remap for a small
/// cluster using a subset of a much larger source mesh.
fn q_sparse(indices: &mut [u32], n: usize) -> Vec<u32> {
    let mut seen = vec![0u8; n.div_ceil(8)];
    let mut unique = 0usize;
    for &v in indices.iter() {
        let at = (v as usize) >> 3;
        let bit = 1u8 << (v & 7);
        if seen[at] & bit == 0 {
            unique += 1;
            seen[at] |= bit;
        }
    }
    let size = q_buckets(unique);
    let mask = size - 1;
    let mut table = vec![Q_NONE; size];
    let mut source = Vec::with_capacity(unique);
    for slot in indices.iter_mut() {
        let v = *slot;
        let mut key = ((v as u64).wrapping_mul(2654435761) as usize) & mask;
        let mut step = 1usize;
        while table[key] != Q_NONE && source[table[key] as usize] != v {
            key = (key + step) & mask;
            step += 1;
        }
        if table[key] == Q_NONE {
            table[key] = source.len() as u32;
            source.push(v);
        }
        *slot = table[key];
    }
    source
}

#[inline(always)]
fn q_bits(f: f32) -> u32 {
    let v = if f == 0.0 { 0 } else { f.to_bits() };
    v ^ (v >> 17)
}

#[inline(always)]
fn q_hash(p: Vec3) -> u32 {
    q_bits(p.x)
        .wrapping_mul(73856093)
        ^ q_bits(p.y).wrapping_mul(19349663)
        ^ q_bits(p.z).wrapping_mul(83492791)
}

fn position_remap(points: &[Vec3]) -> Vec<u32> {
    let n = points.len();
    let size = q_buckets(n);
    let mask = size - 1;
    let mut table = vec![Q_NONE; size];
    let mut root = vec![0u32; n];
    for (i, &p) in points.iter().enumerate() {
        let mut key = (q_hash(p) as usize) & mask;
        let mut step = 1usize;
        while table[key] != Q_NONE {
            let q = points[table[key] as usize];
            if p.x == q.x && p.y == q.y && p.z == q.z {
                break;
            }
            key = (key + step) & mask;
            step += 1;
        }
        if table[key] == Q_NONE {
            table[key] = i as u32;
        }
        root[i] = table[key];
    }
    root
}

fn q_weld(points: &[Vec3]) -> QTopology {
    let n = points.len();
    let root = position_remap(points);
    let mut wedge = vec![0u32; n];
    for i in 0..n {
        let r = root[i] as usize;
        wedge[i] = if r == i { i as u32 } else { wedge[r] };
        wedge[r] = i as u32;
    }
    QTopology {
        root,
        wedge,
        kind: vec![Q_LOCKED; n],
        forward: vec![Q_NONE; n],
        reverse: vec![Q_NONE; n],
    }
}

impl QTopology {
    /// Self-links denote multiple open edges. One wedge with two open edges
    /// meeting the same position terminates a seam. Two opposite wedge pairs
    /// can move only together along the seam.
    fn classify(&mut self, adj: &QAdjacency, locks: &[u8], options: u32) {
        let n = self.root.len();
        let roots = self.root.as_slice();
        let wedges = self.wedge.as_slice();
        let kind = self.kind.as_mut_slice();
        let forward = self.forward.as_mut_slice();
        let reverse = self.reverse.as_mut_slice();
        let starts = adj.starts.as_slice();
        let edges = adj.edges.as_slice();

        for i in 0..n {
            let v = i as u32;
            for e in &edges[starts[i] as usize..starts[i + 1] as usize] {
                let q = e.next;
                let k = q as usize;
                if q == v {
                    reverse[i] = v;
                    forward[i] = v;
                } else if !q_adj_has(starts, edges, q, v) {
                    reverse[k] = if reverse[k] == Q_NONE { v } else { q };
                    forward[i] = if forward[i] == Q_NONE { q } else { v };
                }
            }
        }

        for i in 0..n {
            let v = i as u32;
            if roots[i] != v {
                kind[i] = kind[roots[i] as usize];
                continue;
            }
            let a = reverse[i];
            let b = forward[i];
            let w = wedges[i];
            if w == v {
                if a == Q_NONE && b == Q_NONE {
                    kind[i] = Q_MANIFOLD;
                } else if a != Q_NONE && b != Q_NONE && roots[a as usize] == roots[b as usize] && a != v {
                    kind[i] = Q_SEAM;
                } else if a != v && b != v {
                    kind[i] = Q_BORDER;
                }
            } else if wedges[w as usize] == v {
                let c = reverse[w as usize];
                let d = forward[w as usize];
                if a != Q_NONE
                    && a != v
                    && b != Q_NONE
                    && b != v
                    && c != Q_NONE
                    && c != w
                    && d != Q_NONE
                    && d != w
                    && roots[a as usize] == roots[d as usize]
                    && roots[b as usize] == roots[c as usize]
                    && roots[a as usize] != roots[b as usize]
                {
                    kind[i] = Q_SEAM;
                }
            }
        }

        if options & OPT_PERMISSIVE != 0 {
            for i in 0..n {
                if kind[i] != Q_SEAM && kind[i] != Q_LOCKED {
                    continue;
                }
                if roots[i] != i as u32 {
                    kind[i] = kind[roots[i] as usize];
                    continue;
                }
                let mut v = i;
                let mut protect = false;
                loop {
                    if !locks.is_empty() && locks[v] & VERTEX_PROTECT != 0 {
                        protect = true;
                        break;
                    }
                    for e in &edges[starts[v] as usize..starts[v + 1] as usize] {
                        if !q_has_edge(roots, wedges, starts, edges, e.next, v as u32) {
                            protect = true;
                            break;
                        }
                    }
                    v = wedges[v] as usize;
                    if protect || v == i {
                        break;
                    }
                }
                if !protect {
                    kind[i] = Q_COMPLEX;
                }
            }
        }

        if !locks.is_empty() {
            for i in 0..n {
                if locks[i] & VERTEX_LOCK != 0 {
                    kind[roots[i] as usize] = Q_LOCKED;
                }
            }
        }

        let lock_border = options & OPT_LOCK_BORDER != 0;
        for i in 0..n {
            if kind[roots[i] as usize] == Q_LOCKED || (lock_border && kind[i] == Q_BORDER) {
                kind[i] = Q_LOCKED;
            }
        }
    }
}

/// Exact single-rounding IEEE-754 binary32 fused multiply-add on every target.
///
/// Uses the single-instruction hardware FMA intrinsic on ARM64 and x86 targets with
/// hardware FMA enabled. On baseline SSE2 x86_64 and Wasm32, evaluates the exact
/// binary64 product and resolves binary32 midpoints/subnormals via TwoSum, avoiding
/// external `fmaf` DLL/libm call overhead while staying bit-identical to hardware FMA.
#[inline(always)]
fn q_fma(x: f32, y: f32, z: f32) -> f32 {
    #[cfg(any(target_arch = "aarch64", target_feature = "fma"))]
    {
        x.mul_add(y, z)
    }
    #[cfg(not(any(target_arch = "aarch64", target_feature = "fma")))]
    {
        q_fma_soft(x, y, z)
    }
}

#[inline(always)]
#[cfg_attr(any(target_arch = "aarch64", target_feature = "fma"), allow(dead_code))]
fn q_fma_soft(x: f32, y: f32, z: f32) -> f32 {
    let product = (x as f64) * (y as f64);
    let addend = z as f64;
    let sum = product + addend;
    let bits = sum.to_bits();
    let magnitude = bits & 0x7fff_ffff_ffff_ffff;
    if magnitude >= 0x3810_0000_0000_0000 && (bits & 0x1fff_ffff) != 0x1000_0000 {
        return sum as f32;
    }
    let part = sum - product;
    let residual = (product - (sum - part)) + (addend - part);
    if residual == 0.0 || sum == 0.0 || !sum.is_finite() {
        return sum as f32;
    }
    let toward = if (residual > 0.0) == (sum > 0.0) {
        bits + 1
    } else {
        bits - 1
    };
    f64::from_bits(toward) as f32
}

#[inline(always)]
fn q_dot(a: Vec3, b: Vec3) -> f32 {
    q_fma(a.z, b.z, q_fma(a.x, b.x, a.y * b.y))
}

#[inline(always)]
fn q_length(a: Vec3) -> f32 {
    q_dot(a, a).sqrt()
}

#[inline(always)]
fn q_cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        q_fma(a.y, b.z, -a.z * b.y),
        q_fma(a.z, b.x, -a.x * b.z),
        q_fma(a.x, b.y, -a.y * b.x),
    )
}

#[inline(always)]
fn q_madd(a: Vec3, scale: f32, b: Vec3) -> Vec3 {
    Vec3::new(
        q_fma(a.x, scale, b.x),
        q_fma(a.y, scale, b.y),
        q_fma(a.z, scale, b.z),
    )
}

/// Upper triangle of a symmetric 4x4 quadric form.
#[derive(Clone, Copy, Default)]
struct QForm {
    diagonal: Vec3,
    mixed: Vec3,
    linear: Vec3,
    constant: f32,
    weight: f32,
}

#[derive(Clone, Copy, Default)]
struct QGradient {
    dir: Vec3,
    offset: f32,
}

impl QForm {
    #[inline(always)]
    fn zero() -> Self {
        Self::default()
    }

    #[inline(always)]
    fn add(&mut self, r: &Self) {
        self.diagonal += r.diagonal;
        self.mixed += r.mixed;
        self.linear += r.linear;
        self.constant += r.constant;
        self.weight += r.weight;
    }

    #[inline(always)]
    fn eval(&self, v: Vec3) -> f32 {
        let x = q_fma(self.diagonal.x, v.x, q_fma(self.mixed.x, v.y, self.linear.x) * 2.0);
        let y = q_fma(self.diagonal.y, v.y, q_fma(self.mixed.z, v.z, self.linear.y) * 2.0);
        let z = q_fma(self.diagonal.z, v.z, q_fma(self.mixed.y, v.x, self.linear.z) * 2.0);
        q_fma(z, v.z, q_fma(y, v.y, q_fma(x, v.x, self.constant)))
    }

    #[inline(always)]
    fn distance(&self, v: Vec3) -> f32 {
        let scale = if self.weight == 0.0 { 0.0 } else { 1.0 / self.weight };
        self.eval(v).abs() * scale
    }

    #[inline(always)]
    fn plane(normal: Vec3, d: f32, w: f32) -> Self {
        let v = normal * w;
        let dw = d * w;
        Self {
            diagonal: normal * v,
            mixed: Vec3::new(normal.x * v.y, normal.x * v.z, normal.y * v.z),
            linear: normal * dw,
            constant: d * dw,
            weight: w,
        }
    }

    #[inline(always)]
    fn triangle(a: Vec3, b: Vec3, c: Vec3, w: f32) -> Self {
        let mut normal = q_cross(b - a, c - a);
        let area = q_length(normal);
        if area > 0.0 {
            normal = Vec3::new(normal.x / area, normal.y / area, normal.z / area);
        }
        Self::plane(normal, -q_dot(normal, a), area.sqrt() * w)
    }

    #[inline(always)]
    fn edge(a: Vec3, b: Vec3, c: Vec3, w: f32) -> Self {
        let u = b - a;
        let v = c - a;
        let sq = q_dot(u, u);
        let mut normal = q_madd(v, sq, u * (-q_dot(v, u)));
        let size = q_length(normal);
        if size > 0.0 {
            normal = Vec3::new(normal.x / size, normal.y / size, normal.z / size);
        }
        let mut q = Self::plane(normal, -q_dot(normal, a), sq.sqrt() * w);
        let mut face = Self::triangle(a, b, c, w);
        face.weight = 0.0;
        q.add(&face);
        q
    }
}

impl QGradient {
    #[inline(always)]
    fn add(&mut self, r: &Self) {
        self.dir += r.dir;
        self.offset += r.offset;
    }
}

struct QMetric {
    points: Vec<Vec3>,
    geometry: Vec<QForm>,
    channels: usize,
    samples: Vec<f32>,
    attributes: Vec<QForm>,
    gradients: Vec<QGradient>,
}

#[inline(always)]
fn q_rim(kind: u8) -> bool {
    kind == Q_BORDER || kind == Q_SEAM
}

impl QMetric {
    fn new(
        points: Vec<Vec3>,
        samples: Vec<f32>,
        channels: usize,
        ids: &[u32],
        t: &QTopology,
        regularize: bool,
    ) -> Self {
        let n = points.len();
        let pts = points.as_slice();
        let roots = t.root.as_slice();
        let kinds = t.kind.as_slice();
        let fwd = t.forward.as_slice();
        let rev = t.reverse.as_slice();
        let mut geo = vec![QForm::zero(); n];

        for tri in ids.chunks_exact(3) {
            let a = tri[0] as usize;
            let b = tri[1] as usize;
            let c = tri[2] as usize;
            let q = QForm::triangle(pts[a], pts[b], pts[c], 1.0);
            geo[roots[a] as usize].add(&q);
            geo[roots[b] as usize].add(&q);
            geo[roots[c] as usize].add(&q);
        }

        let factor = if regularize { 0.1 } else { 1e-7 };
        for i in 0..n {
            if roots[i] as usize != i {
                continue;
            }
            let v = pts[i];
            let w = geo[i].weight * factor;
            let reg = QForm {
                diagonal: Vec3::splat(w),
                mixed: Vec3::ZERO,
                linear: v * (-w),
                constant: q_dot(v, v) * w,
                weight: w,
            };
            geo[i].add(&reg);
        }

        for tri in ids.chunks_exact(3) {
            let tri_v = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            for k in 0..3 {
                let a = tri_v[k];
                let b = tri_v[(k + 1) % 3];
                let ka = kinds[a];
                let kb = kinds[b];
                if !q_rim(ka) && !q_rim(kb) {
                    continue;
                }
                if q_rim(ka) && fwd[a] != b as u32 {
                    continue;
                }
                if q_rim(kb) && rev[b] != a as u32 {
                    continue;
                }
                let c = tri_v[(k + 2) % 3];
                let w = if ka == Q_BORDER || kb == Q_BORDER { 10.0 } else { 0.5 };
                let q = QForm::edge(pts[a], pts[b], pts[c], w);
                geo[roots[a] as usize].add(&q);
                geo[roots[b] as usize].add(&q);
            }
        }

        let mut attrs = vec![QForm::zero(); if channels == 0 { 0 } else { n }];
        let mut grads = vec![QGradient::default(); n * channels];
        if channels > 0 {
            let samps = samples.as_slice();
            let split = channels & !3;
            for tri in ids.chunks_exact(3) {
                q_add_attributes_slices(
                    pts,
                    samps,
                    channels,
                    split,
                    attrs.as_mut_slice(),
                    grads.as_mut_slice(),
                    tri[0] as usize,
                    tri[1] as usize,
                    tri[2] as usize,
                );
            }
        }

        Self {
            points,
            geometry: geo,
            channels,
            samples,
            attributes: attrs,
            gradients: grads,
        }
    }

    fn merge(&mut self, t: &QTopology, changes: &[u32], geometric_error: &mut f32) {
        let n = changes.len();
        let roots = t.root.as_slice();
        let pts = self.points.as_slice();
        let geo = self.geometry.as_mut_slice();
        let ch = self.channels;
        if ch == 0 {
            for (i, &chg) in changes.iter().enumerate() {
                let j = chg as usize;
                if i == j {
                    continue;
                }
                if roots[i] as usize == i {
                    let root = roots[j] as usize;
                    let old = geo[i];
                    geo[root].add(&old);
                }
            }
            return;
        }
        let attrs = self.attributes.as_mut_slice();
        let grads = self.gradients.as_mut_slice();
        for i in 0..n {
            let j = changes[i] as usize;
            if i == j {
                continue;
            }
            if roots[i] as usize == i {
                let root = roots[j] as usize;
                let old = geo[i];
                geo[root].add(&old);
                let d = old.distance(pts[root]);
                if *geometric_error < d {
                    *geometric_error = d;
                }
            }
            let form = attrs[i];
            attrs[j].add(&form);
            let bi = i * ch;
            let bj = j * ch;
            for k in 0..ch {
                let g = grads[bi + k];
                grads[bj + k].add(&g);
            }
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn q_add_attr_chan_add(
    p: Vec3,
    gu: Vec3,
    gv: Vec3,
    w: f32,
    samps: &[f32],
    q: &mut QForm,
    grads: &mut [QGradient],
    ia: usize,
    ib: usize,
    ic: usize,
) {
    let x = samps[ia];
    let g = q_madd(gu, samps[ib] - x, gv * (samps[ic] - x));
    let h = q_fma(-p.z, g.z, q_fma(-p.y, g.y, q_fma(-p.x, g.x, x)));
    let terms = Vec3::new(g.y * g.x, g.z * g.x, g.z * g.y);
    q.diagonal += (g * g) * w;
    q.mixed += terms * w;
    q.linear += (g * h) * w;
    q.constant += w * (h * h);
    let gradient = QGradient { dir: g * w, offset: w * h };
    grads[ia].add(&gradient);
    grads[ib].add(&gradient);
    grads[ic].add(&gradient);
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn q_add_attr_chan_fma(
    p: Vec3,
    gu: Vec3,
    gv: Vec3,
    w: f32,
    samps: &[f32],
    q: &mut QForm,
    grads: &mut [QGradient],
    ia: usize,
    ib: usize,
    ic: usize,
) {
    let x = samps[ia];
    let g = q_madd(gu, samps[ib] - x, gv * (samps[ic] - x));
    let h = q_fma(-p.z, g.z, q_fma(-p.y, g.y, q_fma(-p.x, g.x, x)));
    let terms = Vec3::new(g.y * g.x, g.z * g.x, g.z * g.y);
    q.diagonal = q_madd(g * g, w, q.diagonal);
    q.mixed = q_madd(terms, w, q.mixed);
    q.linear = q_madd(g * h, w, q.linear);
    q.constant = q_fma(w, h * h, q.constant);
    let gradient = QGradient { dir: g * w, offset: w * h };
    grads[ia].add(&gradient);
    grads[ib].add(&gradient);
    grads[ic].add(&gradient);
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn q_add_attributes_slices(
    pts: &[Vec3],
    samps: &[f32],
    ch: usize,
    split: usize,
    attrs: &mut [QForm],
    grads: &mut [QGradient],
    a: usize,
    b: usize,
    c: usize,
) {
    let p = pts[a];
    let u = pts[b] - p;
    let v = pts[c] - p;
    let w = q_length(q_cross(u, v)) * 0.5;
    let uu = q_dot(u, u);
    let uv = q_dot(u, v);
    let vv = q_dot(v, v);
    let d = q_fma(uu, vv, -uv * uv);
    let scale = if d == 0.0 { 0.0 } else { 1.0 / d };
    let gu = q_madd(u, vv, v * (-uv)) * scale;
    let gv = q_madd(v, uu, u * (-uv)) * scale;
    let mut q = QForm::zero();
    q.weight = w;
    let ba = a * ch;
    let bb = b * ch;
    let bc = c * ch;
    if ch == 5 {
        q_add_attr_chan_add(p, gu, gv, w, samps, &mut q, grads, ba, bb, bc);
        q_add_attr_chan_add(p, gu, gv, w, samps, &mut q, grads, ba + 1, bb + 1, bc + 1);
        q_add_attr_chan_add(p, gu, gv, w, samps, &mut q, grads, ba + 2, bb + 2, bc + 2);
        q_add_attr_chan_add(p, gu, gv, w, samps, &mut q, grads, ba + 3, bb + 3, bc + 3);
        q_add_attr_chan_fma(p, gu, gv, w, samps, &mut q, grads, ba + 4, bb + 4, bc + 4);
    } else {
        for k in 0..split {
            q_add_attr_chan_add(p, gu, gv, w, samps, &mut q, grads, ba + k, bb + k, bc + k);
        }
        for k in split..ch {
            q_add_attr_chan_fma(p, gu, gv, w, samps, &mut q, grads, ba + k, bb + k, bc + k);
        }
    }
    attrs[a].add(&q);
    attrs[b].add(&q);
    attrs[c].add(&q);
}

#[inline(always)]
fn q_attr_step_add(r: f32, p: Vec3, qw: f32, g: &QGradient, x: f32) -> f32 {
    let y = q_dot(p, g.dir) + g.offset;
    let factor = q_fma(x, qw, -2.0 * y);
    r + x * factor
}

#[inline(always)]
fn q_attr_step_fma(r: f32, p: Vec3, qw: f32, g: &QGradient, x: f32) -> f32 {
    let y = q_dot(p, g.dir) + g.offset;
    let factor = q_fma(x, qw, -2.0 * y);
    q_fma(x, factor, r)
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn q_attr_error_slices(
    points: &[Vec3],
    attributes: &[QForm],
    gradients: &[QGradient],
    samples: &[f32],
    ch: usize,
    a: usize,
    b: usize,
) -> f32 {
    let q = &attributes[a];
    let p = points[b];
    let mut r = q.eval(p);
    let qw = q.weight;
    let ba = a * ch;
    let bb = b * ch;
    if ch == 5 {
        r = q_attr_step_add(r, p, qw, &gradients[ba], samples[bb]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 1], samples[bb + 1]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 2], samples[bb + 2]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 3], samples[bb + 3]);
        r = q_attr_step_fma(r, p, qw, &gradients[ba + 4], samples[bb + 4]);
        return r.abs();
    }
    if ch == 9 {
        r = q_attr_step_add(r, p, qw, &gradients[ba], samples[bb]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 1], samples[bb + 1]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 2], samples[bb + 2]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 3], samples[bb + 3]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 4], samples[bb + 4]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 5], samples[bb + 5]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 6], samples[bb + 6]);
        r = q_attr_step_add(r, p, qw, &gradients[ba + 7], samples[bb + 7]);
        r = q_attr_step_fma(r, p, qw, &gradients[ba + 8], samples[bb + 8]);
        return r.abs();
    }
    let split = ch & !3;
    for k in 0..split {
        r = q_attr_step_add(r, p, qw, &gradients[ba + k], samples[bb + k]);
    }
    for k in split..ch {
        r = q_attr_step_fma(r, p, qw, &gradients[ba + k], samples[bb + k]);
    }
    r.abs()
}

#[derive(Clone, Copy)]
struct QCollapse {
    src: u32,
    dst: u32,
    cost: f32,
}

#[inline(always)]
fn q_can_collapse(a: u8, b: u8) -> bool {
    a != Q_LOCKED && (a == Q_MANIFOLD || a == b || b == Q_LOCKED)
}

#[inline(always)]
fn q_has_opposite(a: u8, b: u8) -> bool {
    a == Q_MANIFOLD
        || b == Q_MANIFOLD
        || (a == Q_SEAM && b != Q_COMPLEX)
        || (b == Q_SEAM && a != Q_COMPLEX)
}

#[inline(always)]
fn q_seam_end_slices(wedges: &[u32], forward: &[u32], reverse: &[u32], a: usize, b: usize) -> u32 {
    let other = wedges[a] as usize;
    let end = if forward[a] as usize == b {
        reverse[other]
    } else {
        forward[other]
    };
    if end == Q_NONE { wedges[b] } else { end }
}

/// Preserve the original triangle and edge ordering on ties. Reverse a
/// bidirectional candidate only for a strictly lower combined error.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn q_rank_slices(
    geometry: &[QForm],
    points: &[Vec3],
    attributes: &[QForm],
    gradients: &[QGradient],
    samples: &[f32],
    ch: usize,
    roots: &[u32],
    kinds: &[u8],
    wedges: &[u32],
    forward: &[u32],
    reverse: &[u32],
    a: usize,
    b: usize,
    both: bool,
) -> QCollapse {
    let mut f = geometry[roots[a] as usize].distance(points[b]);
    let mut r = if both {
        geometry[roots[b] as usize].distance(points[a])
    } else {
        f32::MAX
    };
    if ch > 0 {
        f += q_attr_error_slices(points, attributes, gradients, samples, ch, a, b);
        if both {
            r += q_attr_error_slices(points, attributes, gradients, samples, ch, b, a);
        }
        let ka = kinds[a];
        if ka == Q_SEAM {
            let s = wedges[a] as usize;
            let e = q_seam_end_slices(wedges, forward, reverse, a, b) as usize;
            f += q_attr_error_slices(points, attributes, gradients, samples, ch, s, e);
            if both {
                r += q_attr_error_slices(points, attributes, gradients, samples, ch, e, s);
            }
        } else {
            if ka == Q_COMPLEX {
                let mut v = wedges[a] as usize;
                while v != a {
                    f += q_attr_error_slices(points, attributes, gradients, samples, ch, v, b);
                    v = wedges[v] as usize;
                }
            }
            if both && kinds[b] == Q_COMPLEX {
                let mut v = wedges[b] as usize;
                while v != b {
                    r += q_attr_error_slices(points, attributes, gradients, samples, ch, v, a);
                    v = wedges[v] as usize;
                }
            }
        }
    }
    if both && r < f {
        QCollapse { src: b as u32, dst: a as u32, cost: r }
    } else {
        QCollapse {
            src: a as u32,
            dst: b as u32,
            cost: if r < f { r } else { f },
        }
    }
}

fn q_bound(adj: &QAdjacency, t: &QTopology, count: usize) -> usize {
    let kinds = t.kind.as_slice();
    let starts = adj.starts.as_slice();
    let mut paired = 0usize;
    for (i, &k) in kinds.iter().enumerate() {
        if k == Q_MANIFOLD || k == Q_SEAM {
            paired += starts[i + 1].wrapping_sub(starts[i]) as usize;
        }
    }
    count - paired / 2 + 3
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn q_pick_edge(
    candidates: &mut Vec<QCollapse>,
    a: usize,
    b: usize,
    geometry: &[QForm],
    points: &[Vec3],
    attributes: &[QForm],
    gradients: &[QGradient],
    samples: &[f32],
    ch: usize,
    roots: &[u32],
    kinds: &[u8],
    wedges: &[u32],
    forward: &[u32],
    reverse: &[u32],
) {
    let ra = roots[a];
    let rb = roots[b];
    if ra == rb {
        return;
    }
    let ka = kinds[a];
    let kb = kinds[b];
    let ab = q_can_collapse(ka, kb);
    let ba = q_can_collapse(kb, ka);
    if !ab && !ba {
        return;
    }
    if q_has_opposite(ka, kb) && rb > ra {
        return;
    }
    if q_rim(ka) && kb != Q_MANIFOLD && forward[a] as usize != b {
        return;
    }
    if q_rim(kb) && ka != Q_MANIFOLD && reverse[b] as usize != a {
        return;
    }
    candidates.push(if ab {
        q_rank_slices(geometry, points, attributes, gradients, samples, ch, roots, kinds, wedges, forward, reverse, a, b, ba)
    } else {
        q_rank_slices(geometry, points, attributes, gradients, samples, ch, roots, kinds, wedges, forward, reverse, b, a, false)
    });
}

fn q_pick(candidates: &mut Vec<QCollapse>, cap: usize, ids: &[u32], t: &QTopology, m: &QMetric) {
    candidates.clear();
    let geometry = m.geometry.as_slice();
    let points = m.points.as_slice();
    let attributes = m.attributes.as_slice();
    let gradients = m.gradients.as_slice();
    let samples = m.samples.as_slice();
    let ch = m.channels;
    let roots = t.root.as_slice();
    let kinds = t.kind.as_slice();
    let wedges = t.wedge.as_slice();
    let forward = t.forward.as_slice();
    let reverse = t.reverse.as_slice();
    for tri in ids.chunks_exact(3) {
        if candidates.len() + 3 > cap {
            break;
        }
        let v0 = tri[0] as usize;
        let v1 = tri[1] as usize;
        let v2 = tri[2] as usize;
        q_pick_edge(candidates, v0, v1, geometry, points, attributes, gradients, samples, ch, roots, kinds, wedges, forward, reverse);
        q_pick_edge(candidates, v1, v2, geometry, points, attributes, gradients, samples, ch, roots, kinds, wedges, forward, reverse);
        q_pick_edge(candidates, v2, v0, geometry, points, attributes, gradients, samples, ch, roots, kinds, wedges, forward, reverse);
    }
}

#[inline(always)]
fn q_bin(cost: f32) -> usize {
    (((cost.to_bits() >> 19) & 4095) as usize).min(2559)
}

/// Stable counting sort using the exponent and high four mantissa bits.
/// A comparison sort changes topology for equal and closely ranked costs.
fn q_order(order: &mut [u32], candidates: &[QCollapse]) {
    let mut bins = [0u32; 2560];
    for c in candidates {
        let b = q_bin(c.cost);
        bins[b] = bins[b].wrapping_add(1);
    }
    let mut at = 0u32;
    for slot in &mut bins {
        let count = *slot;
        *slot = at;
        at = at.wrapping_add(count);
    }
    for (i, c) in candidates.iter().enumerate() {
        let bin = q_bin(c.cost);
        let dst = bins[bin];
        order[dst as usize] = i as u32;
        bins[bin] = dst.wrapping_add(1);
    }
}

#[inline(always)]
fn q_flips_slices(
    starts: &[u32],
    edges: &[QEdge],
    points: &[Vec3],
    changes: &[u32],
    src: usize,
    dst: usize,
) -> bool {
    let p_src = points[src];
    let p_dst = points[dst];
    for e in &edges[starts[src] as usize..starts[src + 1] as usize] {
        let a = changes[e.next as usize] as usize;
        let b = changes[e.prev as usize] as usize;
        if a == b || a == dst || b == dst {
            continue;
        }
        let origin = points[a];
        let axis = points[b] - origin;
        let before = q_cross(axis, p_src - origin);
        let after = q_cross(axis, p_dst - origin);
        let d = q_dot(before, after);
        if d <= 0.0 {
            return true;
        }
        if d <= 0.25 * (q_dot(before, before) * q_dot(after, after)).sqrt() {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn q_commit(
    changes: &mut [u32],
    locked: &mut [bool],
    worst: &mut f32,
    candidates: &[QCollapse],
    order: &[u32],
    t: &QTopology,
    points: &[Vec3],
    adj: &QAdjacency,
    goal: usize,
    limit: f32,
) -> bool {
    for (i, slot) in changes.iter_mut().enumerate() {
        *slot = i as u32;
    }
    locked.fill(false);

    let roots = t.root.as_slice();
    let kinds = t.kind.as_slice();
    let wedges = t.wedge.as_slice();
    let fwd = t.forward.as_slice();
    let rev = t.reverse.as_slice();
    let starts = adj.starts.as_slice();
    let edges_s = adj.edges.as_slice();
    let ncand = candidates.len();
    let mut edges = goal / 2;
    let goal6 = goal / 6;
    let mut removed = 0usize;

    for &ord in &order[..ncand] {
        let c = candidates[ord as usize];
        if c.cost > limit || removed >= goal {
            break;
        }
        if edges < ncand
            && c.cost > 1.5 * candidates[order[edges] as usize].cost
            && c.cost > *worst
            && removed > goal6
        {
            break;
        }
        let a = c.src as usize;
        let b = c.dst as usize;
        let u = roots[a] as usize;
        let v = roots[b] as usize;
        if locked[u] || locked[v] {
            continue;
        }
        if q_flips_slices(starts, edges_s, points, changes, u, v) {
            edges += 1;
            continue;
        }
        changes[a] = c.dst;
        let ka = kinds[a];
        if ka == Q_COMPLEX {
            let mut w = wedges[a] as usize;
            while w != a {
                changes[w] = c.dst;
                w = wedges[w] as usize;
            }
        } else if ka == Q_SEAM {
            changes[wedges[a] as usize] = q_seam_end_slices(wedges, fwd, rev, a, b);
        }
        locked[u] = true;
        locked[v] = true;
        removed += if ka == Q_BORDER { 1 } else { 2 };
        if *worst < c.cost {
            *worst = c.cost;
        }
    }
    removed != 0
}

fn q_update_rim(links: &mut [u32], changes: &[u32]) {
    for i in 0..links.len() {
        let old = links[i];
        if old == Q_NONE {
            continue;
        }
        let v = changes[old as usize];
        if v as usize == i {
            let next = links[old as usize];
            links[i] = if next == Q_NONE { Q_NONE } else { changes[next as usize] };
        } else {
            links[i] = v;
        }
    }
}

fn q_remove_faces(ids: &mut Vec<u32>, changes: &[u32], roots: &[u32]) {
    let ntris = ids.len() / 3;
    let mut at = 0usize;
    for i in 0..ntris {
        let j = i * 3;
        let a = changes[ids[j] as usize];
        let b = changes[ids[j + 1] as usize];
        let c = changes[ids[j + 2] as usize];
        let ra = roots[a as usize];
        let rb = roots[b as usize];
        let rc = roots[c as usize];
        if ra == rb || rb == rc || ra == rc {
            continue;
        }
        ids[at] = a;
        ids[at + 1] = b;
        ids[at + 2] = c;
        at += 3;
    }
    ids.truncate(at);
}

#[inline(always)]
fn q_find_slice(parents: &mut [u32], mut v: u32) -> u32 {
    while parents[v as usize] != v {
        let p = parents[v as usize];
        parents[v as usize] = parents[p as usize];
        v = p;
    }
    v
}

struct QComponents {
    groups: Vec<u32>,
    radius: Vec<f32>,
    next: f32,
}

fn q_components(points: &[Vec3], ids: &[u32], roots: &[u32], prune: bool) -> QComponents {
    if !prune {
        return QComponents {
            groups: Vec::new(),
            radius: Vec::new(),
            next: f32::MAX,
        };
    }
    let n = points.len();
    let mut groups: Vec<u32> = (0..n as u32).collect();
    for tri in ids.chunks_exact(3) {
        let r0 = roots[tri[0] as usize];
        let r1 = roots[tri[1] as usize];
        let r2 = roots[tri[2] as usize];
        let a0 = q_find_slice(&mut groups, r0);
        let b0 = q_find_slice(&mut groups, r1);
        if a0 < b0 {
            groups[b0 as usize] = a0;
        } else if a0 > b0 {
            groups[a0 as usize] = b0;
        }
        let a1 = q_find_slice(&mut groups, r1);
        let b1 = q_find_slice(&mut groups, r2);
        if a1 < b1 {
            groups[b1 as usize] = a1;
        } else if a1 > b1 {
            groups[a1 as usize] = b1;
        }
        let a2 = q_find_slice(&mut groups, r2);
        let b2 = q_find_slice(&mut groups, r0);
        if a2 < b2 {
            groups[b2 as usize] = a2;
        } else if a2 > b2 {
            groups[a2 as usize] = b2;
        }
    }
    for i in 0..n {
        if roots[i] as usize == i {
            let leader = q_find_slice(&mut groups, i as u32);
            groups[i] = leader;
        }
    }
    let mut count = 0usize;
    for i in 0..n {
        let leader = if roots[i] as usize == i { groups[i] } else { roots[i] };
        if leader as usize == i {
            groups[i] = count as u32;
            count += 1;
        } else {
            groups[i] = groups[leader as usize];
        }
    }
    let mut centers = vec![Vec3::ZERO; count];
    let mut radius = vec![0.0f32; count];
    for (i, &p) in points.iter().enumerate() {
        let at = groups[i] as usize;
        centers[at] += p;
        radius[at] += 1.0;
    }
    for i in 0..count {
        centers[i] *= 1.0 / radius[i];
        radius[i] = 0.0;
    }
    for (i, &p) in points.iter().enumerate() {
        let at = groups[i] as usize;
        let delta = p - centers[at];
        let rsq = q_dot(delta, delta);
        if rsq > radius[at] {
            radius[at] = rsq;
        }
    }
    let mut next = f32::MAX;
    for &r in &radius {
        if r < next {
            next = r;
        }
    }
    QComponents { groups, radius, next }
}

impl QComponents {
    fn remove(&mut self, ids: &mut Vec<u32>, limit: f32) {
        self.next = f32::MAX;
        let groups = self.groups.as_slice();
        let radius = self.radius.as_slice();
        let ntris = ids.len() / 3;
        let mut at = 0usize;
        for i in 0..ntris {
            let j = i * 3;
            let r = radius[groups[ids[j] as usize] as usize];
            if r > limit {
                if self.next > r {
                    self.next = r;
                }
                ids[at] = ids[j];
                ids[at + 1] = ids[j + 1];
                ids[at + 2] = ids[j + 2];
                at += 3;
            }
        }
        ids.truncate(at);
    }
}

#[inline(always)]
fn read_pos(positions: &[u8], byte_offset: usize) -> Vec3 {
    let x = f32::from_ne_bytes(positions[byte_offset..byte_offset + 4].try_into().unwrap());
    let y = f32::from_ne_bytes(positions[byte_offset + 4..byte_offset + 8].try_into().unwrap());
    let z = f32::from_ne_bytes(positions[byte_offset + 8..byte_offset + 12].try_into().unwrap());
    Vec3::new(x, y, z)
}

#[allow(clippy::too_many_arguments)]
fn simplify_checked(
    indices: &[u32],
    positions: &[u8],
    vertex_count: usize,
    vertex_stride: usize,
    attributes: &[f32],
    attribute_weights: &[f32],
    vertex_locks: &[u8],
    target_index_count: usize,
    target_error: f32,
    options: u32,
) -> Option<(Vec<u32>, f32)> {
    let stride_f32 = vertex_stride / 4;
    let width = attribute_weights.len();
    if indices.len() % 3 != 0
        || indices.len() > u32::MAX as usize
        || options > 63
        || vertex_stride % 4 != 0
        || !(3..=64).contains(&stride_f32)
        || (vertex_count > 0 && positions.len() < (vertex_count - 1) * vertex_stride + 12)
        || width > 32
        || attributes.len() < vertex_count * width
        || (!vertex_locks.is_empty() && vertex_locks.len() < vertex_count)
        || !(target_error >= 0.0)
    {
        return None;
    }

    let mut active = [0usize; 32];
    let mut channels = 0usize;
    for (i, &w) in attribute_weights.iter().enumerate() {
        if !w.is_finite() || w < 0.0 {
            return None;
        }
        if w != 0.0 {
            active[channels] = i;
            channels += 1;
        }
    }

    let mut ids = Vec::with_capacity(indices.len());
    for &v in indices {
        if v as usize >= vertex_count {
            return None;
        }
        ids.push(v);
    }
    if ids.len() <= target_index_count {
        return Some((ids, 0.0));
    }

    let source = if options & OPT_SPARSE != 0 {
        q_sparse(&mut ids, vertex_count)
    } else {
        Vec::new()
    };
    let n = if source.is_empty() { vertex_count } else { source.len() };

    let mut points = vec![Vec3::ZERO; n];
    let mut samples = vec![0.0f32; n * channels];
    let mut pin = Vec::with_capacity(if vertex_locks.is_empty() { 0 } else { n });
    let mut low = Vec3::splat(f32::MAX);
    let mut high = Vec3::splat(-f32::MAX);
    let has_src = !source.is_empty();
    let has_locks = !vertex_locks.is_empty();

    for i in 0..n {
        let v = if has_src { source[i] as usize } else { i };
        let p = read_pos(positions, v * vertex_stride);
        if !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite() {
            return None;
        }
        points[i] = p;
        low = low.min(p);
        high = high.max(p);
        if has_locks {
            pin.push(vertex_locks[v]);
        }
        let dst_off = i * channels;
        let src_off = v * width;
        for k in 0..channels {
            let slot = active[k];
            let value = attributes[src_off + slot] * attribute_weights[slot];
            if !value.is_finite() {
                return None;
            }
            samples[dst_off + k] = value;
        }
    }

    let mut adj = QAdjacency::new(n, ids.len());
    adj.rebuild(&ids, &[]);
    let mut top = q_weld(&points);
    top.classify(&adj, &pin, options);

    let extent = (high - low).max_element();
    let scale = if extent == 0.0 { 0.0 } else { 1.0 / extent };
    for p in &mut points {
        *p = (*p - low) * scale;
    }

    let mut metric = QMetric::new(
        points,
        samples,
        channels,
        &ids,
        &top,
        options & OPT_REGULARIZE != 0,
    );
    let prune = options & OPT_PRUNE != 0;
    let mut components = q_components(&metric.points, &ids, &top.root, prune);
    let capacity = q_bound(&adj, &top, ids.len());
    let error_scale = if options & OPT_ERROR_ABSOLUTE != 0 { extent } else { 1.0 };
    let squared = target_error * target_error;
    let limit = if error_scale == 0.0 {
        f32::MAX
    } else {
        squared / (error_scale * error_scale)
    };

    let mut candidates = Vec::with_capacity(capacity);
    let mut order = vec![0u32; capacity];
    let mut changes = vec![0u32; n];
    let mut locked = vec![false; n];
    let mut worst = 0.0f32;
    let mut geometric_error = 0.0f32;

    while ids.len() > target_index_count {
        adj.rebuild(&ids, &top.root);
        q_pick(&mut candidates, capacity, &ids, &top, &metric);
        if candidates.is_empty() {
            break;
        }
        q_order(&mut order, &candidates);
        let goal = (ids.len() - target_index_count) / 3;
        if !q_commit(
            &mut changes,
            &mut locked,
            &mut worst,
            &candidates,
            &order,
            &top,
            &metric.points,
            &adj,
            goal,
            limit,
        ) {
            break;
        }
        metric.merge(&top, &changes, &mut geometric_error);
        if channels == 0 {
            geometric_error = worst;
        }
        q_update_rim(&mut top.forward, &changes);
        q_update_rim(&mut top.reverse, &changes);
        q_remove_faces(&mut ids, &changes, &top.root);
        if prune && ids.len() > target_index_count && components.next <= geometric_error {
            components.remove(&mut ids, geometric_error);
        }
    }

    // An entire connected component can disappear during an edge pass,
    // so the cached minimum radius may require one refresh.
    let mut stale = true;
    while prune && ids.len() > target_index_count && components.next <= limit {
        let cutoff = (components.next * 1.5).min(limit);
        let mut largest = 0.0f32;
        for &r in &components.radius {
            if r <= cutoff && r > largest {
                largest = r;
            }
        }
        let prior = ids.len();
        components.remove(&mut ids, cutoff);
        if prior == ids.len() && !stale {
            break;
        }
        stale = false;
        if largest > worst {
            worst = largest;
        }
    }

    if !source.is_empty() {
        for idx in &mut ids {
            *idx = source[*idx as usize];
        }
    }

    Some((ids, worst.sqrt() * error_scale))
}

/// Deterministic quadric-error mesh simplification with attribute gradients and per-vertex lock flags
/// (`VERTEX_LOCK` / `VERTEX_PROTECT`).
#[allow(clippy::too_many_arguments)]
pub fn simplify_with_attributes_and_locks(
    indices: &[u32],
    positions: &[u8],
    vertex_count: usize,
    vertex_stride: usize,
    attributes: &[f32],
    attribute_weights: &[f32],
    vertex_locks: &[u8],
    target_index_count: usize,
    target_error: f32,
    options: u32,
    result_error: Option<&mut f32>,
) -> Vec<u32> {
    match simplify_checked(
        indices,
        positions,
        vertex_count,
        vertex_stride,
        attributes,
        attribute_weights,
        vertex_locks,
        target_index_count,
        target_error,
        options,
    ) {
        Some((out, err)) => {
            if let Some(dst) = result_error {
                *dst = err;
            }
            out
        }
        None => {
            if let Some(dst) = result_error {
                *dst = 0.0;
            }
            Vec::new()
        }
    }
}

/// Deterministic simplification accepting boolean vertex locks (`true` -> `VERTEX_LOCK`).
#[allow(clippy::too_many_arguments)]
pub fn simplify_with_bool_locks(
    indices: &[u32],
    positions: &[u8],
    vertex_count: usize,
    vertex_stride: usize,
    attributes: &[f32],
    attribute_weights: &[f32],
    vertex_locks: &[bool],
    target_index_count: usize,
    target_error: f32,
    options: u32,
    result_error: Option<&mut f32>,
) -> Vec<u32> {
    let any_locked = vertex_locks.iter().any(|&b| b);
    let byte_locks: Vec<u8> = if any_locked {
        vertex_locks.iter().map(|&b| u8::from(b)).collect()
    } else {
        Vec::new()
    };
    simplify_with_attributes_and_locks(
        indices,
        positions,
        vertex_count,
        vertex_stride,
        attributes,
        attribute_weights,
        &byte_locks,
        target_index_count,
        target_error,
        options,
        result_error,
    )
}

/// Deterministic simplification for tightly packed `[f32; 3]` positions without attributes or locks.
pub fn simplify_positions(
    indices: &[u32],
    positions: &[[f32; 3]],
    target_index_count: usize,
    target_error: f32,
    options: u32,
    result_error: Option<&mut f32>,
) -> Vec<u32> {
    simplify_with_attributes_and_locks(
        indices,
        bytemuck::cast_slice(positions),
        positions.len(),
        12,
        &[],
        &[],
        &[],
        target_index_count,
        target_error,
        options,
        result_error,
    )
}

/// Deterministic simplification for tightly packed `[f32; 3]` positions with attribute gradients.
#[allow(clippy::too_many_arguments)]
pub fn simplify_positions_with_attributes(
    indices: &[u32],
    positions: &[[f32; 3]],
    attributes: &[f32],
    attribute_weights: &[f32],
    target_index_count: usize,
    target_error: f32,
    options: u32,
    result_error: Option<&mut f32>,
) -> Vec<u32> {
    simplify_with_attributes_and_locks(
        indices,
        bytemuck::cast_slice(positions),
        positions.len(),
        12,
        attributes,
        attribute_weights,
        &[],
        target_index_count,
        target_error,
        options,
        result_error,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reference values come from the canonical meshoptimizer 0.25 ARM64 build.
    // The right strip duplicates one column of positions on a discontinuity in the fourth channel.
    const SEAM_INDICES: [u32; 54] = [
        0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5,
        16, 3, 7, 16, 7, 17, 4, 5, 9, 4, 9, 8,
        5, 6, 10, 5, 10, 9, 17, 7, 11, 17, 11, 18,
        8, 9, 13, 8, 13, 12, 9, 10, 14, 9, 14, 13,
        18, 11, 15, 18, 15, 19,
    ];

    fn seam_reference(options: u32, protect: bool, expected: &[u32], error_bits: u32) {
        let mut pos = Vec::with_capacity(80);
        let mut attrs = Vec::with_capacity(120);
        for i in 0..20usize {
            let x = if i < 16 { i % 4 } else { 2 };
            let y = if i < 16 { i / 4 } else { i - 16 };
            pos.push(x as f32 * 0.25);
            pos.push(y as f32 * 0.125);
            pos.push(((x * y + 2 * y + x) % 5) as f32 * 0.0625);
            pos.push(123.0);
            attrs.push(x as f32 * 0.25);
            attrs.push(y as f32 * 0.25);
            attrs.push(0.25);
            attrs.push(if i >= 16 { 1.0 } else { -0.25 });
            attrs.push((x + y) as f32 * 0.03125);
            attrs.push((x as f32 - y as f32) * 0.0625);
        }
        let weights = [1.0f32, 0.7, 0.0, 0.125, 0.25, 0.01];
        let mut pins = [0u8; 20];
        pins[3] = VERTEX_LOCK;
        if protect {
            pins[17] = VERTEX_PROTECT;
            pins[18] = VERTEX_PROTECT;
        }
        let mut error = 0.0f32;
        let ids = simplify_with_attributes_and_locks(
            &SEAM_INDICES,
            bytemuck::cast_slice(&pos),
            20,
            16,
            &attrs,
            &weights,
            &pins,
            18,
            1.0,
            options,
            Some(&mut error),
        );
        assert_eq!(ids.as_slice(), expected);
        assert_eq!(
            error.to_bits(),
            error_bits,
            "expected error bits 0x{error_bits:08x}, got 0x{:08x}",
            error.to_bits()
        );
    }

    #[test]
    fn seam_indices_match_canonical_arm64_error_bits() {
        let flags = OPT_REGULARIZE | OPT_PERMISSIVE | OPT_ERROR_ABSOLUTE;
        seam_reference(
            flags,
            false,
            &[0, 2, 8, 8, 2, 14, 2, 3, 15, 2, 15, 14, 8, 14, 12],
            0x3e4d_ddd4,
        );
        seam_reference(
            flags,
            true,
            &[0, 2, 8, 8, 2, 14, 16, 3, 15, 16, 15, 19, 8, 14, 12],
            0x3e4a_a1a4,
        );
        seam_reference(
            OPT_SPARSE | OPT_ERROR_ABSOLUTE,
            false,
            &[0, 2, 8, 8, 2, 10, 16, 3, 18, 8, 10, 14, 8, 14, 12, 18, 3, 19],
            0x3e2c_70be,
        );
        seam_reference(
            OPT_LOCK_BORDER,
            false,
            &[
                0, 1, 4, 16, 3, 7, 4, 1, 8, 1, 2, 14, 16, 7, 11, 16, 11, 19, 8, 1, 13, 8, 13, 12,
                1, 14, 13, 19, 11, 15,
            ],
            0x3e82_6285,
        );
    }

    #[test]
    fn prunes_only_small_disconnected_components_under_target_error() {
        let pts: [[f32; 3]; 6] = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.125, 0.0, 0.0],
            [2.0, 0.125, 0.0],
        ];
        let src = [0u32, 1, 2, 3, 4, 5];
        let options = OPT_PRUNE | OPT_LOCK_BORDER | OPT_ERROR_ABSOLUTE;
        let mut error = 0.0f32;
        let ids = simplify_positions(&src, &pts, 3, 0.125, options, Some(&mut error));
        assert_eq!(ids.as_slice(), &src[..3]);
        assert_eq!(error.to_bits(), 0x3dbe_cfa6);

        let kept = simplify_positions(&src, &pts, 3, 0.01, options, None);
        assert_eq!(kept.len(), 6);

        assert!(simplify_checked(&src, bytemuck::cast_slice(&pts), 5, 12, &[], &[], &[], 3, 0.125, options).is_none());
    }

    #[test]
    fn soft_fma_matches_ieee_single_rounding_at_midpoints_and_subnormals() {
        let a = f32::from_bits(0x3f80_0001);
        let tiny = f32::from_bits(0x0d80_0000);
        // (1 + 2^-23) * 1.5 lies exactly between adjacent binary32 values.
        for (x, y, z, want) in [
            (a, 1.5f32, tiny, 0x3fc0_0002u32),
            (a, 1.5, -tiny, 0x3fc0_0001),
            (-a, 1.5, tiny, 0xbfc0_0001),
            (-a, 1.5, -tiny, 0xbfc0_0002),
            (0.5, f32::from_bits(1), 0.0, 0),
            (1.5, f32::from_bits(1), 0.0, 2),
        ] {
            assert_eq!(q_fma_soft(x, y, z).to_bits(), want);
            assert_eq!(q_fma(x, y, z).to_bits(), want);
            assert_eq!(x.mul_add(y, z).to_bits(), want);
        }
    }
}
