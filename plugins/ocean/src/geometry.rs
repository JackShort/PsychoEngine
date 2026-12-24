//! Polyhedron hydrostatics directly from validated local `world::Shape` geometry.
//!
//! Computes exact submerged volume, centroid, and waterplane second-moment tensor
//! for closed convex polyhedra (`Shape::Convex`) and analytic `prism_cut` for
//! prepared assembly members.

use crate::hydro::{Axes, BodyView, Hull, N, V, add, axes, cross, dot, local_vec, mul, sub, world_vec};
use crate::piece;
use crate::trail::DipoleSet;
use crate::waves::Sample;
use world::{BodyKind, Shape};

pub const VERTICES: usize = 256;
pub const TRIANGLES: usize = 508;
const SECTIONS: usize = 4;
const BINS: usize = SECTIONS * 2;

pub const CLIPPED: u32 = 2;
pub const OPEN_MESH: u32 = 3;
pub const SIZE: u32 = 4;
pub const READ: u32 = 5;
pub const FLAT: u32 = 6;
pub const INDEX: u32 = 7;

pub fn is_poly(shape: &Shape) -> bool {
    matches!(shape, Shape::Convex { .. } | Shape::Mesh { .. })
}

fn rotated([x, y, z]: V, minus_z: bool) -> V {
    if minus_z { [-z, y, x] } else { [x, y, z] }
}

/// Shape centre, half extents, and mass pivot, all in the +X bow basis.
pub type Bounds = [V; 3];

#[derive(Default)]
pub struct Plane {
    pub status: u32,
    pub mask: DipoleSet,
    pub capacity: f32,
    pub area: f32,
    pub second: V,
    pub incident: Sample,
}

pub struct Part<'a> {
    pub vertices: &'a [[f32; 3]],
    pub triangles: &'a [[u16; 3]],
    pub pivot: V,
    pub principal: Axes,
    pub orientation: [f32; 4],
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn measure(
    b: &mut BodyView<'_>,
    minus_z: bool,
    prepared: bool,
    axes_mat: &Axes,
    h: &mut Hull,
    bounds: &mut Bounds,
    receiving: &mut impl FnMut(u64, V, [f32; 2]) -> DipoleSet,
    sample: &mut impl FnMut(&DipoleSet, V) -> Sample,
) -> Plane {
    let mut result = Plane::default();
    if !is_poly(b.shape) && !prepared {
        if b.kind == BodyKind::Dynamic {
            bounds[2] = rotated(b.center_of_mass, minus_z);
        }
        result.status = u32::from(h.custom);
        return result;
    }
    match load(
        b,
        minus_z,
        prepared,
        axes_mat,
        h,
        bounds,
        &mut result,
        None,
        receiving,
        sample,
    ) {
        Ok(()) => {}
        Err(status) => {
            h.columns = [[0.0; 4]; N];
            h.heights = [0.0; N];
            h.area = 0.0;
            b.dimensions = [0.0; 3];
            *bounds = [[0.0; 3]; 3];
            result = Plane {
                status,
                ..Plane::default()
            };
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn load(
    b: &mut BodyView<'_>,
    minus_z: bool,
    prepared: bool,
    a: &Axes,
    h: &mut Hull,
    bounds: &mut Bounds,
    plane: &mut Plane,
    part: Option<&Part<'_>>,
    receiving: &mut impl FnMut(u64, V, [f32; 2]) -> DipoleSet,
    sample: &mut impl FnMut(&DipoleSet, V) -> Sample,
) -> Result<(), u32> {
    if !prepared && matches!(b.shape, Shape::Mesh { .. }) && !h.custom {
        return Err(OPEN_MESH);
    }
    if prepared && let Some(member) = part {
        if prism_cut(b, member, a, h, bounds, plane, receiving, sample) {
            return Ok(());
        }
    }
    let (src_verts, src_tris): (&[[f32; 3]], &[[u16; 3]]) = if let Some(p) = part {
        (p.vertices, p.triangles)
    } else {
        match b.shape {
            Shape::Convex {
                vertices,
                triangles,
            }
            | Shape::Mesh {
                vertices,
                triangles,
            } => (vertices.as_slice(), triangles.as_slice()),
            _ => (&[][..], &[][..]),
        }
    };
    let (count, facets) = if prepared {
        (8usize, 12usize)
    } else {
        (src_verts.len(), src_tris.len())
    };
    if !(4..=VERTICES).contains(&count) || (!h.custom && !(4..=TRIANGLES).contains(&facets)) {
        return Err(SIZE);
    }
    let mut v = [[0.0; 3]; VERTICES];
    if prepared {
        let [x, y, z] = bounds[1];
        let points = [
            [-x, -y, -z],
            [x, -y, -z],
            [x, y, -z],
            [-x, y, -z],
            [-x, -y, z],
            [x, -y, z],
            [x, y, z],
            [-x, y, z],
        ];
        let rotation = part.map_or([0.0, 0.0, 0.0, 1.0], |p| p.orientation);
        if rotation[0] == 0.0 && rotation[1] == 0.0 && rotation[2] == 0.0 {
            for i in 0..8 {
                v[i] = add(bounds[0], points[i]);
            }
        } else {
            let basis = axes(rotation);
            for i in 0..8 {
                v[i] = add(bounds[0], world_vec(&basis, points[i]));
            }
        }
    } else {
        v[..count].copy_from_slice(&src_verts[..count]);
    }
    let mut balance = [0.0; 3];
    let mut low = [f32::MAX; 3];
    let mut high = [f32::MIN; 3];
    for w in &mut v[..count] {
        *w = rotated(*w, minus_z);
        balance = add(balance, *w);
        for j in 0..3 {
            low[j] = low[j].min(w[j]);
            high[j] = high[j].max(w[j]);
        }
    }
    let center = mul(add(low, high), 0.5);
    let half = mul(sub(high, low), 0.5);
    if half.iter().any(|&x| x < 1e-5) {
        return Err(FLAT);
    }
    let pivot = if let Some(p) = part {
        p.pivot
    } else if b.kind == BodyKind::Dynamic {
        rotated(b.center_of_mass, minus_z)
    } else {
        [0.0; 3]
    };
    *bounds = [center, half, pivot];
    b.dimensions = half;
    if h.custom {
        for y in &mut h.heights {
            if *y <= 0.0 {
                *y = 2.0 * half[1];
            }
        }
        plane.status = 1;
        return Ok(());
    }
    let mut tris = [[0u32; 3]; TRIANGLES];
    if prepared {
        tris[..12].copy_from_slice(&[
            [0, 3, 2],
            [0, 2, 1],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [3, 7, 6],
            [3, 6, 2],
            [0, 4, 7],
            [0, 7, 3],
            [1, 2, 6],
            [1, 6, 5],
        ]);
    } else {
        for (dst, src) in tris[..facets].iter_mut().zip(src_tris.iter()) {
            *dst = [u32::from(src[0]), u32::from(src[1]), u32::from(src[2])];
        }
    }
    let mut reference = center;
    if part.is_some() && !prepared {
        let origin = mul(balance, 1.0 / count as f32);
        let mut volume6 = 0.0;
        let mut weighted = [0.0; 3];
        for face in &tris[..facets] {
            if face.iter().any(|&idx| idx as usize >= count) {
                return Err(INDEX);
            }
            let [x, y, z] = face.map(|i| sub(v[i as usize], origin));
            let six = dot(x, cross(y, z)).max(0.0);
            volume6 += six;
            weighted = add(weighted, mul(add(x, add(y, z)), six));
        }
        if volume6 < 1e-8 {
            return Err(FLAT);
        }
        reference = add(origin, mul(weighted, 0.25 / volume6));
    }
    let p = add(b.translation, world_vec(a, reference));
    let reach = if part.is_some() {
        add(half, sub(reference, center).map(f32::abs))
    } else {
        half
    };
    let radii = [0, 2]
        .map(|k| a[0][k].abs() * reach[0] + a[1][k].abs() * reach[1] + a[2][k].abs() * reach[2]);
    if !(prepared && part.is_some()) {
        if b.kind == BodyKind::Dynamic {
            plane.mask = receiving(b.owner, p, radii);
        }
        plane.incident = sample(&plane.mask, p);
    }
    let (level, slope, _) = plane.incident;
    let n = local_vec(a, slope);
    let distance = (level - p[1]) * slope[1];
    let mut signed = [0.0; VERTICES];
    let (mut min_idx, mut max_idx) = (0, 0);
    for j in 0..count {
        signed[j] = dot(sub(v[j], reference), n) - distance;
        if signed[j] < signed[min_idx] {
            min_idx = j;
        }
        if signed[j] > signed[max_idx] {
            max_idx = j;
        }
    }
    let dry = signed[min_idx] >= 0.0;
    let full = signed[max_idx] <= 0.0;
    let origin = if full || dry {
        mul(balance, 1.0 / count as f32)
    } else {
        add(
            v[min_idx],
            mul(
                sub(v[max_idx], v[min_idx]),
                signed[min_idx] / (signed[min_idx] - signed[max_idx]),
            ),
        )
    };
    let vertical = local_vec(a, [0.0, 1.0, 0.0]);
    let tangent = |r| {
        let t = cross(r, vertical);
        if let Some(p) = part {
            local_vec(&p.principal, t)
        } else {
            t
        }
    };
    let base = tangent(sub(origin, pivot));
    let mut volume6 = 0.0;
    let mut wet6 = 0.0;
    let mut moment = [[0.0; 4]; BINS];
    let assembly = part.is_some();
    for t in &tris[..facets] {
        let [mut i, mut j, mut k] = t.map(|u| u as usize);
        if i >= count || j >= count || k >= count {
            return Err(INDEX);
        }
        let q0 = signed[i] <= 0.0;
        let q1 = signed[j] <= 0.0;
        let q2 = signed[k] <= 0.0;
        let all = q0 == q1 && q1 == q2;
        if !all {
            if q0 == q2 {
                (i, j, k) = (j, k, i);
            } else if q0 == q1 {
                (i, j, k) = (k, i, j);
            }
        }
        let x = sub(v[i], origin);
        let y = sub(v[j], origin);
        let z = sub(v[k], origin);
        let six = dot(x, cross(y, z)).max(0.0);
        volume6 += six;
        if dry || (all && !q0) {
            continue;
        }
        let frac;
        let weighted;
        if all {
            frac = 1.0;
            weighted = add(x, add(y, z));
        } else {
            let f = signed[i] / (signed[i] - signed[j]);
            let g = signed[i] / (signed[i] - signed[k]);
            let u = add(x, mul(sub(y, x), f));
            let w = add(x, mul(sub(z, x), g));
            let area = 0.5 * dot(cross(u, w), n).abs();
            plane.area += area;
            let left = add(base, tangent(u));
            let right = add(base, tangent(w));
            for axis in 0..3 {
                let (lo, hi, mid) = (left[axis], right[axis], base[axis]);
                let sum = lo + hi + mid;
                plane.second[axis] += area * (sum * sum + lo * lo + hi * hi + mid * mid) / 12.0;
            }
            let fraction = f * g;
            let small = mul(add(x, add(u, w)), fraction);
            if signed[i] <= 0.0 {
                frac = fraction;
                weighted = small;
            } else {
                frac = 1.0 - fraction;
                weighted = sub(add(x, add(y, z)), small);
            }
        }
        let displaced = six * frac;
        if displaced <= 0.0 {
            continue;
        }
        wet6 += displaced;
        let centroid = add(origin, mul(weighted, 0.25 / frac));
        let along = ((centroid[0] - low[0]) * (0.5 * SECTIONS as f32) / half[0]) as usize;
        let bin = if assembly {
            0
        } else {
            2 * along.min(SECTIONS - 1) + usize::from(centroid[2] > center[2])
        };
        for dim in 0..3 {
            moment[bin][dim] += centroid[dim] * displaced;
        }
        moment[bin][3] += displaced;
    }
    if volume6 < 1e-8 {
        return Err(FLAT);
    }
    plane.status = if prepared { piece::COLUMN } else { CLIPPED };
    plane.capacity = volume6 / 6.0;
    h.area = plane.area.max(plane.capacity / (2.0 * half[1]));
    let thickness = (wet6 / 6.0) / h.area;
    if thickness > 1e-9 {
        for (index, [x, y, z, w]) in moment.into_iter().enumerate() {
            if w > 0.0 {
                h.columns[index] = [x / w, y / w - 0.5 * thickness, z / w, (w / 6.0) / thickness];
                h.heights[index] = thickness;
            }
        }
    }
    Ok(())
}

/// Analytic prism integration when the wet boundary spans two complete box axes.
#[allow(clippy::too_many_arguments)]
fn prism_cut(
    b: &mut BodyView<'_>,
    member: &Part<'_>,
    a: &Axes,
    h: &mut Hull,
    bounds: &mut Bounds,
    plane: &mut Plane,
    receiving: &mut impl FnMut(u64, V, [f32; 2]) -> DipoleSet,
    sample: &mut impl FnMut(&DipoleSet, V) -> Sample,
) -> bool {
    let [origin, extent, _] = *bounds;
    let basis = axes(member.orientation);
    let edge = [0, 1, 2].map(|i| mul(basis[i], extent[i]));
    let half = [0, 1, 2].map(|i| edge[0][i].abs() + edge[1][i].abs() + edge[2][i].abs());
    let p = add(b.translation, world_vec(a, origin));
    let radii =
        [0, 2].map(|k| a[0][k].abs() * half[0] + a[1][k].abs() * half[1] + a[2][k].abs() * half[2]);
    plane.mask = receiving(b.owner, p, radii);
    plane.incident = sample(&plane.mask, p);
    let (level, normal, _) = plane.incident;
    let n = local_vec(a, normal);
    let d = (level - p[1]) * normal[1];
    let span = edge.map(|e| dot(e, n));
    let [x, y, z] = span.map(f32::abs);
    let support = x + y + z;
    let volume = 8.0 * extent[0] * extent[1] * extent[2];
    let mut displaced = volume;
    let mut center = origin;
    if d <= -support {
        displaced = 0.0;
    } else if d < support {
        let k = if x > y.max(z) {
            0
        } else if y > z {
            1
        } else {
            2
        };
        let u = (k + 1) % 3;
        let v = (k + 2) % 3;
        let r = span[k].abs();
        if d.abs() + span[u].abs() + span[v].abs() > r || r < 1e-8 {
            return false;
        }
        let major = if span[k] < 0.0 {
            mul(edge[k], -1.0)
        } else {
            edge[k]
        };
        let t = d / r;
        let b_slope = -span[u] / r;
        let c_slope = -span[v] / r;
        let q = 1.0 + t;
        if q < 1e-5 {
            return false;
        }
        displaced = 0.5 * q * volume;
        let w = 0.5 * (t - 1.0) + (b_slope * b_slope + c_slope * c_slope) / (6.0 * q);
        let lateral = mul(
            add(mul(edge[u], b_slope), mul(edge[v], c_slope)),
            1.0 / (3.0 * q),
        );
        center = add(origin, add(mul(major, w), lateral));
        let up = local_vec(a, [0.0, 1.0, 0.0]);
        let arm = |pt| local_vec(&member.principal, cross(pt, up));
        let base = arm(add(sub(origin, member.pivot), mul(major, t)));
        let du = arm(add(edge[u], mul(major, b_slope)));
        let dv = arm(add(edge[v], mul(major, c_slope)));
        plane.area = 0.5 * volume / r;
        plane.second = [0, 1, 2]
            .map(|i| plane.area * (base[i] * base[i] + (du[i] * du[i] + dv[i] * dv[i]) / 3.0));
    }
    b.dimensions = half;
    *bounds = [origin, half, member.pivot];
    plane.capacity = volume;
    plane.status = piece::COLUMN;
    h.area = plane.area.max(volume / (2.0 * half[1]));
    if displaced > 0.0 {
        let depth = displaced / h.area;
        h.columns[0] = [center[0], center[1] - 0.5 * depth, center[2], h.area];
        h.heights[0] = depth;
    }
    true
}
