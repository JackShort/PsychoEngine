//! Unit primitives have explicit UV seams, split cap normals and no zero-area
//! pole triangles. The instance transform supplies authored dimensions.
use super::*;
use world::Visual;
pub(super) fn key(v: &Visual) -> String {
    let base = shape_key(v);
    if let Some(tile) = v.uv_meters {
        format!("{base}/metres/{:?}/{tile:?}", v.size)
    } else {
        base
    }
}
fn shape_key(v: &Visual) -> String {
    match v.kind.as_str() {
        "mesh" => world::fingerprint(&(&v.positions, &v.indices, &v.normals, &v.uv)),
        "box" if v.bevel > 0. => format!("bevel/{:?}/{}/{}", v.size, v.bevel, v.segments),
        "box" | "plane" => v.kind.clone(),
        "capsule" => format!("capsule/{}/{}", v.segments, cap_height(v)),
        "tube" | "torus" => format!("{}/{}/{}", v.kind, v.segments, v.tube),
        _ => format!("{}/{}", v.kind, v.segments),
    }
}
fn cap_height(v: &Visual) -> f32 {
    0.5 * Vec3::from_array(v.size).min_element() / v.size[1]
}
/// Generate one local mesh. Call Visual::validate before resolving asset references.
pub fn build(v: &Visual) -> Result<Imported, String> {
    if !(3..=128).contains(&v.segments)
        || v.kind == "mesh"
            && (v.positions.len() > 240000
                || v.indices.iter().any(|&i| i as usize >= v.positions.len())
                || !v.normals.is_empty() && v.normals.len() != v.positions.len())
    {
        return Err("invalid primitive".into());
    }
    let mut out = Imported::default();
    let dst = &mut out.stream;
    match v.kind.as_str() {
        "plane" => plane(dst, v),
        "box" => cube(dst, v),
        "mesh" => polygon(dst, v),
        "cylinder" | "cone" | "tube" | "torus" | "sphere" | "capsule" => lathe(dst, v),
        other => return Err(format!("unsupported primitive {other}")),
    }
    super::tangent::generate(&mut dst.vertices, &dst.indices);
    out.model.source = v.kind.clone();
    out.model.pieces.push(Piece::measure(dst, 0)?);
    Ok(out)
}
fn polygon(g: &mut Stream, v: &Visual) {
    if v.indices.is_empty() {
        g.indices.extend(0..v.positions.len() as u32)
    } else {
        g.indices.clone_from(&v.indices);
    }
    let mut normals = v
        .normals
        .iter()
        .copied()
        .map(Vec3::from_array)
        .collect::<Vec<_>>();
    if normals.is_empty() {
        normals.resize(v.positions.len(), Vec3::ZERO);
        for tri in g.indices.chunks_exact(3) {
            let [a, b, c] =
                [tri[0], tri[1], tri[2]].map(|i| Vec3::from_array(v.positions[i as usize]));
            let normal = (b - a).cross(c - a);
            for &i in tri {
                normals[i as usize] += normal;
            }
        }
    }
    for (i, &p) in v.positions.iter().enumerate() {
        let uv = v.uv.get(i).copied().map_or(Vec2::ZERO, Vec2::from_array);
        g.vertices
            .push(ModelVertex::new(Vec3::from_array(p), normals[i], uv));
    }
}
fn plane(g: &mut Stream, v: &Visual) {
    let span = v
        .uv_meters
        .map_or(Vec2::ONE, |m| vec2(v.size[0] / m[0], v.size[2] / m[1]));
    for uv in [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y] {
        g.vertices.push(ModelVertex::new(
            vec3(uv.x - 0.5, 0., 0.5 - uv.y),
            Vec3::Y,
            uv * span,
        ));
    }
    g.indices.extend([0, 1, 2, 0, 2, 3]);
}
fn cube(g: &mut Stream, v: &Visual) {
    let size = Vec3::from_array(v.size);
    let radius = v.bevel.min(size.min_element() * 0.499);
    let core = size * 0.5 - Vec3::splat(radius);
    let side = |axis: Vec3| {
        let half = size.dot(axis) * 0.5;
        if radius == 0. {
            return vec![-half, half];
        }
        let steps = (v.segments / 12).clamp(1, 6);
        let mut points = (0..=steps)
            .map(|i| -half + radius * i as f32 / steps as f32)
            .collect::<Vec<_>>();
        for i in (0..=steps).rev() {
            points.push(-points[i as usize]);
        }
        points
    };
    for (u, w, n) in [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::Y, Vec3::Z, Vec3::X),
    ] {
        let xs = side(u);
        let ys = side(w);
        for sign in [-1., 1.] {
            let front = n * sign;
            let stride = xs.len() as u32;
            for (j, &y) in ys.iter().enumerate() {
                for (i, &x) in xs.iter().enumerate() {
                    let p = front * size * 0.5 + u * x * sign + w * y;
                    let center = p.clamp(-core, core);
                    let normal = if radius > 0. {
                        (p - center).normalize_or(front)
                    } else {
                        front
                    };
                    let pos = if radius > 0. {
                        center + normal * radius
                    } else {
                        p
                    };
                    let mut uv = vec2(x / size.dot(u) + 0.5, 0.5 - y / size.dot(w));
                    if let Some(m) = v.uv_meters {
                        uv *= vec2(size.dot(u) / m[0], size.dot(w) / m[1]);
                    }
                    let k = g.vertices.len() as u32;
                    g.vertices
                        .push(ModelVertex::new(pos / size, normal * size, uv));
                    if i > 0 && j > 0 {
                        g.indices
                            .extend([k - stride - 1, k - stride, k, k - stride - 1, k, k - 1]);
                    }
                }
            }
        }
    }
}
/// A row holds radius, height, radial normal, vertical normal and V.
type Row = [f32; 5];
fn revolve(g: &mut Stream, segments: u32, rows: &[Row], reverse: bool) {
    for (j, &[r, y, radial, up, v]) in rows.iter().enumerate() {
        for i in 0..=segments {
            let u = i as f32 / segments as f32;
            let (z, x) = if i == segments {
                (0., 1.)
            } else {
                (TAU * u).sin_cos()
            };
            let p = vec3(r * x, y, r * z);
            let normal = vec3(x * radial, up, z * radial);
            let k = g.vertices.len() as u32;
            g.vertices.push(ModelVertex::new(p, normal, vec2(u, v)));
            if i > 0 && j > 0 {
                let a = k - segments - 2;
                let mut index = |a, b, c| {
                    if reverse {
                        g.indices.extend([c, b, a])
                    } else {
                        g.indices.extend([a, b, c])
                    }
                };
                if r > 0. {
                    index(a, k - 1, k);
                }
                if rows[j - 1][0] > 0. {
                    index(a, k, a + 1);
                }
            }
        }
    }
}
fn cap(g: &mut Stream, n: u32, sign: f32, inner: f32) {
    let base = g.vertices.len() as u32;
    for radius in [inner, 0.5] {
        for i in 0..n {
            let (z, x) = (TAU * i as f32 / n as f32).sin_cos();
            let p = vec3(x * radius, 0.5 * sign, z * radius);
            g.vertices.push(ModelVertex::new(
                p,
                Vec3::Y * sign,
                vec2(p.x + 0.5, 0.5 - p.z * sign),
            ));
        }
    }
    for i in 0..n {
        let a = base + i;
        let b = base + (i + 1) % n;
        let mut index = |i, j, k| {
            if sign > 0. {
                g.indices.extend([i, j, k])
            } else {
                g.indices.extend([k, j, i])
            }
        };
        index(a, b + n, a + n);
        if inner > 0. {
            index(a, b, b + n);
        }
    }
}
fn lathe(g: &mut Stream, v: &Visual) {
    let n = v.segments;
    let mut rows = vec![];
    match v.kind.as_str() {
        "sphere" | "capsule" => {
            let h = if v.kind == "sphere" {
                0.5
            } else {
                cap_height(v)
            };
            let m = (n / 4).max(2);
            for sign in [-1., 1.] {
                for j in 0..=m {
                    if sign > 0. && j == 0 && h >= 0.5 {
                        continue;
                    }
                    let k = if sign > 0. { j } else { m - j };
                    let (a, r) = if k == m {
                        (1., 0.)
                    } else {
                        (FRAC_PI_2 * k as f32 / m as f32).sin_cos()
                    };
                    let y = sign * (0.5 - h + h * a);
                    rows.push([0.5 * r, y, r * 2., a * sign / h, 0.5 - y]);
                }
            }
        }
        "torus" => {
            let m = (n / 2).max(6);
            for j in 0..=m {
                let t = j as f32 / m as f32;
                let (s, c) = if j == m {
                    (0., 1.)
                } else {
                    (TAU * t).sin_cos()
                };
                rows.push([0.5 - v.tube + v.tube * c, v.tube * s, c, s, 1. - t]);
            }
        }
        _ => {
            let cone = v.kind == "cone";
            let radius = if cone { 0. } else { 0.5 };
            let inner = if v.kind == "tube" { 0.5 - v.tube } else { 0. };
            let slope = 0.5 - radius;
            rows.extend([[0.5, -0.5, 1., slope, 1.], [radius, 0.5, 1., slope, 0.]]);
            cap(g, n, -1., inner);
            if !cone {
                cap(g, n, 1., inner);
            }
            if inner > 0. {
                revolve(
                    g,
                    n,
                    &[[inner, -0.5, -1., 0., 1.], [inner, 0.5, -1., 0., 0.]],
                    true,
                );
            }
        }
    }
    revolve(g, n, &rows, false);
    if let Some([u, w]) = v.uv_meters {
        let [a, h, b] = v.size;
        // Measure a full loop of the generated ellipse, including the
        // actual segment count. Cap islands use their planar dimensions.
        let mut loop_length = 0.;
        let mut previous = vec2(a * 0.5, 0.);
        for i in 1..=n {
            let (s, c) = (TAU * i as f32 / n as f32).sin_cos();
            let current = vec2(c * a * 0.5, s * b * 0.5);
            loop_length += current.distance(previous);
            previous = current;
        }
        let cap_end = n as usize * if v.kind == "cone" { 2 } else { 4 };
        for (i, vertex) in g.vertices.iter_mut().enumerate() {
            let span = if i < cap_end {
                vec2(a, b)
            } else {
                let factor = if v.kind == "tube" && i < cap_end + 2 * (n as usize + 1) {
                    1. - v.tube * 2.
                } else {
                    1.
                };
                vec2(loop_length * factor, h)
            };
            vertex.uv = (Vec2::from_array(vertex.uv) * span / vec2(u, w)).to_array();
        }
    }
}
