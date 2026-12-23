use super::*;
use recipe::{Part, bit};

type Matrix = [V; 3];
pub fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn scale(a: V, s: f64) -> V {
    a.map(|x| x * s)
}
pub fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn inverse(q: Q) -> Q {
    [-q[0], -q[1], -q[2], q[3]]
}
pub fn turn(q: Q, p: V) -> V {
    let v = [q[0], q[1], q[2]];
    let t = scale(cross(v, p), 2.);
    add(p, add(scale(t, q[3]), cross(v, t)))
}

pub struct Proxy {
    pub pivot: V,
    pub centre: V,
    pub q: Q,
    pub mass: f64,
    pub volume: f64,
    pub inertia: V,
    pub half: V,
    pub offset: V,
    pub excess: f64,
}

fn quaternion(m: Matrix) -> Q {
    let t = m[0][0] + m[1][1] + m[2][2];
    let mut q = if t > 0. {
        let f = 0.5 / (1. + t).sqrt();
        [
            (m[2][1] - m[1][2]) * f,
            (m[0][2] - m[2][0]) * f,
            (m[1][0] - m[0][1]) * f,
            0.25 / f,
        ]
    } else {
        let mut i = 0;
        for j in 1..3 {
            if m[j][j] > m[i][i] {
                i = j
            }
        }
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        let f = 0.5 / (1. + m[i][i] - m[j][j] - m[k][k]).sqrt();
        let mut q = [0., 0., 0., (m[k][j] - m[j][k]) * f];
        q[i] = 0.25 / f;
        q[j] = (m[j][i] + m[i][j]) * f;
        q[k] = (m[k][i] + m[i][k]) * f;
        q
    };
    let length = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    for x in &mut q {
        *x /= length;
    }
    q
}

// The local body axes carry the principal moments. Transform every member's
// corners into that frame before fitting a conservative oriented collider.
fn diagonalize(mut a: Matrix) -> (Q, V) {
    let mut axes = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    for _ in 0..24 {
        let (mut p, mut q) = (0, 1);
        for (i, j) in [(0, 2), (1, 2)] {
            if a[i][j].abs() > a[p][q].abs() {
                (p, q) = (i, j)
            }
        }
        let max = a[0][0].abs().max(a[1][1].abs()).max(a[2][2].abs());
        if a[p][q].abs() < 1e-18f64.max(1e-14 * max) {
            break;
        }
        let angle = 0.5 * (2. * a[p][q]).atan2(a[p][p] - a[q][q]);
        let (s, c) = angle.sin_cos();
        for row in a.iter_mut().chain(axes.iter_mut()) {
            (row[p], row[q]) = (c * row[p] + s * row[q], c * row[q] - s * row[p]);
        }
        for i in 0..3 {
            (a[p][i], a[q][i]) = (c * a[p][i] + s * a[q][i], c * a[q][i] - s * a[p][i]);
        }
    }
    (quaternion(axes), [a[0][0], a[1][1], a[2][2]])
}
pub fn proxy(parts: &[Part], mask: u32, dynamic: bool) -> Result<Proxy> {
    let mut centre = ZERO;
    let mut mass = 0.;
    let mut volume = 0.;
    let chosen = || {
        parts
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (mask & bit(i) != 0).then_some(p))
    };
    for p in chosen() {
        mass += p.mass;
        volume += p.volume;
        centre = add(centre, scale(p.centre, p.mass));
    }
    require(
        mass > 0. && mass <= 1e6,
        "Aggregate mass outside supported range",
    )?;
    centre = scale(centre, 1. / mass);
    let mut tensor = [[0.; 3]; 3];
    for p in chosen() {
        let d = sub(p.centre, centre);
        for i in 0..3 {
            for j in 0..3 {
                if let Some(solid) = &p.solid {
                    let displacement = if i == j { dot(d, d) } else { 0. };
                    tensor[i][j] += p.mass * (solid.inertia[i][j] + displacement - d[i] * d[j]);
                    continue;
                }
                let diagonal = if i == j {
                    let u = p.size[(i + 1) % 3];
                    let v = p.size[(i + 2) % 3];
                    (u * u + v * v) / 12. + dot(d, d)
                } else {
                    0.
                };
                tensor[i][j] += p.mass * (diagonal - d[i] * d[j]);
            }
        }
    }
    let (q, inertia) = if dynamic {
        diagonalize(tensor)
    } else {
        (UNIT, ZERO)
    };
    let inv = inverse(q);
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in chosen() {
        if let Some(solid) = &p.solid {
            for point in &solid.vertices {
                let at = turn(inv, sub(*point, centre));
                for j in 0..3 {
                    lo[j] = lo[j].min(at[j]);
                    hi[j] = hi[j].max(at[j]);
                }
            }
            continue;
        }
        let delta = sub(p.centre, centre);
        for i in 0..8 {
            let corner = std::array::from_fn(|j| {
                delta[j] + p.size[j] * if i & (1 << j) != 0 { 0.5 } else { -0.5 }
            });
            let at = turn(inv, corner);
            for j in 0..3 {
                lo[j] = lo[j].min(at[j]);
                hi[j] = hi[j].max(at[j]);
            }
        }
    }
    let half = scale(sub(hi, lo), 0.5);
    require(
        half.iter().all(|v| *v >= 0.001 - 1e-10 && *v <= 1000.),
        "Collider outside [0.001,1000] m half extents",
    )?;
    let offset = scale(add(lo, hi), -0.5);
    let pivot = sub(centre, turn(q, offset));
    if dynamic {
        require(
            inertia.iter().all(|x| x.is_finite() && *x > 0.),
            "Invalid principal moments",
        )?;
    }
    let excess = (8. * half[0] * half[1] * half[2] / volume - 1.).max(0.);
    Ok(Proxy {
        pivot,
        centre,
        q,
        half: half.map(|v| v.max(0.001)),
        offset,
        mass,
        inertia,
        excess,
        volume,
    })
}
// Fit a box *inside* a cut cell. Solve for its centre and half extents in
// the chosen axes. Each supporting face is one linear constraint because
// the corner furthest along n projects to n·centre + abs(n)·half.
// The objective is log volume, with a log barrier on each face.
fn solve(mut h: [[f64; 6]; 6], mut v: [f64; 6]) -> Option<[f64; 6]> {
    for j in 0..6 {
        let p = (j..6).max_by(|&a, &b| h[a][j].abs().total_cmp(&h[b][j].abs()))?;
        h.swap(j, p);
        v.swap(j, p);
        let pivot = h[j][j];
        if pivot.abs() < 1e-18 {
            return None;
        }
        for i in j + 1..6 {
            let a = h[i][j] / pivot;
            for k in j + 1..6 {
                h[i][k] -= a * h[j][k]
            }
            v[i] -= a * v[j];
        }
    }
    for i in (0..6).rev() {
        for j in i + 1..6 {
            v[i] -= h[i][j] * v[j]
        }
        v[i] /= h[i][i];
    }
    Some(v)
}

fn volume(h: V) -> f64 {
    8. * h[0] * h[1] * h[2]
}

fn inner_box(limits: &[(V, f64)], anchor: V, q: Q) -> Option<(V, V)> {
    let mut scale_by = [f64::INFINITY; 3];
    let inv = inverse(q);
    let mut rows = Vec::with_capacity(limits.len());
    for &(dir, b) in limits {
        let slack = b - dot(dir, anchor);
        if slack < 1e-7 {
            return None;
        }
        let n = scale(turn(inv, dir), 1. / slack);
        for i in 0..3 {
            scale_by[i] = scale_by[i].min(1. / n[i].abs());
        }
        rows.push([n[0], n[1], n[2], n[0].abs(), n[1].abs(), n[2].abs()]);
    }
    for row in &mut rows {
        for i in 0..6 {
            row[i] *= scale_by[i % 3]
        }
    }
    let mut x = [0., 0., 0., 0.23, 0.23, 0.23];
    let point = |r: [f64; 6]| [r[0] * scale_by[0], r[1] * scale_by[1], r[2] * scale_by[2]];
    let size = |r: [f64; 6]| [r[3] * scale_by[0], r[4] * scale_by[1], r[5] * scale_by[2]];
    let project = |r: &[f64; 6], x: &[f64; 6]| {
        r[0] * x[0] + r[1] * x[1] + r[2] * x[2] + r[3] * x[3] + r[4] * x[4] + r[5] * x[5]
    };
    let mut best = x;
    for barrier in [0.15, 0.018, 0.002, 0.0002] {
        for _ in 0..6 {
            let mut h = [[0.; 6]; 6];
            let mut g = [0.; 6];
            for i in 3..6 {
                g[i] = 1. / x[i];
                h[i][i] = g[i] * g[i];
            }
            for row in &rows {
                let slack = 1. - project(row, &x);
                if slack <= 0. {
                    return None;
                }
                let a = row.map(|v| v / slack);
                for i in 0..6 {
                    g[i] -= barrier * a[i];
                    for j in 0..=i {
                        h[i][j] += barrier * a[i] * a[j]
                    }
                }
            }
            for i in 0..6 {
                for j in 0..i {
                    h[j][i] = h[i][j]
                }
            }
            let Some(dx) = solve(h, g) else { break };
            let mut step: f64 = 1.;
            for row in &rows {
                let amount = project(row, &dx);
                if amount > 0. {
                    step = step.min(0.92 * (1. - project(row, &x)) / amount)
                }
            }
            for i in 3..6 {
                if dx[i] < 0. {
                    step = step.min(-0.92 * x[i] / dx[i])
                }
            }
            for i in 0..6 {
                x[i] += step * dx[i]
            }
            if volume(size(x)) > volume(size(best)) {
                best = x
            }
            if project(&dx, &g) < 1e-10 {
                break;
            }
        }
    }
    let half = scale(size(best), 0.99997);
    let c = add(anchor, turn(q, point(best)));
    if half
        .iter()
        .any(|&v| !v.is_finite() || v < 0.001 || v > 1000.)
        || limits
            .iter()
            .any(|(n, b)| dot(c, *n) + dot(half, turn(inv, *n).map(f64::abs)) > *b + 1e-9)
    {
        return None;
    }
    Some((c, half))
}

fn rotate_axes(a: Q, b: Q) -> Q {
    let u = cross([a[0], a[1], a[2]], [b[0], b[1], b[2]]);
    let mut c = [0.; 4];
    for i in 0..3 {
        c[i] = a[3] * b[i] + b[3] * a[i] + u[i];
    }
    c[3] = a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2];
    c
}
fn align(n: V) -> Q {
    let axis = (0..3)
        .max_by(|&i, &j| n[i].abs().total_cmp(&n[j].abs()))
        .unwrap();
    let mut base = ZERO;
    base[axis] = n[axis].signum();
    let v = cross(base, n);
    let w = 1. + n[axis].abs();
    let t = 1. / (2. * w).sqrt();
    [t * v[0], t * v[1], t * v[2], t * w]
}
fn push_unique(dst: &mut Vec<(V, f64)>, n: V, b: f64) {
    if !dst
        .iter()
        .any(|(d, c)| dot(*d, n) > 1. - 1e-12 && (c - b).abs() < 1e-8)
    {
        dst.push((n, b))
    }
}
// A non-convex joined set cannot be represented by a single tight box.
// Retain the outer planes and separate it from every non-member by a
// supporting plane. This bounds the retained volume inside the true union.
fn constraints(parts: &[Part], mask: u32, anchor: V) -> Option<Vec<(V, f64)>> {
    let mut result = vec![];
    let vertices = || {
        parts
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & bit(*i) != 0)
            .flat_map(|(_, p)| p.solid.as_ref().unwrap().vertices.iter())
    };
    for (i, p) in parts.iter().enumerate() {
        let shape = p.solid.as_ref()?;
        if mask == bit(i) {
            for &(n, b, _) in &shape.planes {
                push_unique(&mut result, n, b)
            }
            return Some(result);
        }
    }
    for (i, p) in parts.iter().enumerate() {
        let mut separator = None;
        let mut best = f64::NEG_INFINITY;
        let member = mask & bit(i) != 0;
        for &(n, b, outer) in &p.solid.as_ref()?.planes {
            if outer {
                push_unique(&mut result, n, b);
            } else if !member {
                let d = dot(n, anchor) - b;
                if d > 1e-7 {
                    let support = vertices()
                        .map(|v| dot(n, *v) - b)
                        .fold(f64::INFINITY, f64::min);
                    let score = support.min(0.) + d * 1e-5;
                    if score > best {
                        best = score;
                        separator = Some((scale(n, -1.), -b))
                    }
                }
            }
        }
        if !member {
            let (n, b) = separator?;
            push_unique(&mut result, n, b)
        }
    }
    Some(result)
}

pub fn fit(parts: &[Part], mask: u32, p: &mut Proxy) -> Result<Q> {
    let principal = p.q;
    let mut anchor = p.centre;
    let cs = if let Some(rows) = constraints(parts, mask, anchor) {
        rows
    } else {
        // The COM of a concave grouping can be inside a required opening.
        let member = parts
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & bit(*i) != 0)
            .max_by(|a, b| a.1.volume.total_cmp(&b.1.volume))
            .unwrap()
            .1;
        anchor = member.centre;
        constraints(parts, mask, anchor).ok_or("Cannot separate this owner from its neighbours")?
    };
    let mut options = vec![UNIT];
    if cs.len() < 36 {
        if principal[3].abs() < 0.999999 {
            options.push(principal)
        }
        if let Some((n, _)) = cs
            .iter()
            .filter(|(n, _)| !n.iter().any(|c| c.abs() > 0.999999))
            .min_by(|a, b| (a.1 - dot(a.0, anchor)).total_cmp(&(b.1 - dot(b.0, anchor))))
        {
            options.push(align(*n));
        }
    }
    let mut best = 0.;
    for q in options {
        if let Some((c, h)) = inner_box(&cs, anchor, q) {
            let size = volume(h);
            if size > best {
                p.pivot = c;
                p.half = h;
                p.q = q;
                best = size;
            }
        }
    }
    require(
        best > 0.,
        "A disjoint interior box is thinner than 2 mm. Adjust the pattern or simplify this region",
    )?;
    p.excess = (best / p.volume - 1.).max(0.);
    require(p.excess < 1e-6, "Invalid interior proxy volume")?;
    p.offset = turn(inverse(p.q), sub(p.centre, p.pivot));
    Ok(rotate_axes(inverse(p.q), principal))
}
