//! Polyhedron hydrostatics from the validated local Body geometry.
//!
//! Compute displacement and first moments in solver coordinates. The core
//! guarantees a closed, outward-wound boundary for CONVEX. An arbitrary
//! triangle mesh has no such guarantee and needs authored columns.
use super::*;

const VERTICES: usize = 64;
const TRIANGLES: usize = 124;
const SECTIONS: usize = 4;
const BINS: usize = SECTIONS * 2;
pub(super) const CLIPPED: u32 = 2;
const OPEN_MESH: u32 = 3;
const SIZE: u32 = 4;
const READ: u32 = 5;
const FLAT: u32 = 6;
const INDEX: u32 = 7;

pub(super) fn poly(b: &Body) -> bool {
    b.shape == psy::CONVEX || b.shape == psy::MESH
}
fn rotated([x, y, z]: V, minus_z: bool) -> V {
    if minus_z { [-z, y, x] } else { [x, y, z] }
}

/// Shape centre, half extents and mass pivot, all in the +X bow basis.
/// The post step needs only this frame and uses the new rigid pose.
pub(super) type Bounds = [V; 3];

#[derive(Default)]
pub(super) struct Plane {
    pub status: u32,
    pub mask: u32,
    pub capacity: f32,
    pub area: f32,
    pub second: V,
    pub incident: (f32, V, V),
}

// A compound's authored ranges address one concatenated mesh. Each member
// is independently closed. Its clipping plane and dry-ground test belong
// to that member alone, whereas inertia and pivot are properties of the body.
pub(super) struct Part {
    pub range: [u32; 4],
    pub pivot: V,
    pub principal: Axes,
    pub orientation: [f32; 4],
}

pub(super) fn measure(
    b: &mut Body,
    minus_z: bool,
    vessel: bool,
    prepared: bool,
    axes: &Axes,
    h: &mut Hull,
    bounds: &mut Bounds,
    receiving: &mut impl FnMut(u32, V, [f32; 2]) -> u32,
    sample: &mut impl FnMut(u32, f32, f32) -> (f32, V, V),
) -> Plane {
    let mut result = Plane::default();
    if !poly(b) && !prepared {
        if b.kind == psy::DYNAMIC {
            if let Some(mass) = psy::mass_frame(b.id) {
                bounds[2] = rotated(mass.center_of_mass, minus_z);
            }
        }
        result.status = h.custom as u32;
        return result;
    }
    match load(
        b,
        minus_z,
        prepared,
        axes,
        h,
        bounds,
        &mut result,
        None,
        receiving,
        sample,
    ) {
        Ok(()) => {}
        Err(status) => {
            // Do not emit, apply forces or publish fabricated dimensions.
            h.columns = [[0.; 4]; N];
            h.heights = [0.; N];
            h.area = 0.;
            b.dimensions = [0.; 3];
            *bounds = [[0.; 3]; 3];
            result = Plane {
                status,
                ..Plane::default()
            };
        }
    }
    if vessel {
        psy::set(b.id, HULL, key("contactFrame"), bounds);
    }
    result
}

pub(super) fn load(
    b: &mut Body,
    minus_z: bool,
    prepared: bool,
    a: &Axes,
    h: &mut Hull,
    bounds: &mut Bounds,
    plane: &mut Plane,
    part: Option<&Part>,
    receiving: &mut impl FnMut(u32, V, [f32; 2]) -> u32,
    sample: &mut impl FnMut(u32, f32, f32) -> (f32, V, V),
) -> Result<(), u32> {
    if !prepared && b.shape == psy::MESH && !h.custom {
        return Err(OPEN_MESH);
    }
    if prepared && let Some(member) = part {
        if prism_cut(b, member, a, h, bounds, plane, receiving, sample) {
            return Ok(());
        }
    }
    let [vertex0, vertices, face0, triangles] =
        part.map_or([0, b.vertices, 0, b.triangles], |p| p.range);
    let (count, facets) = if prepared {
        (8, 12)
    } else {
        (vertices as usize, triangles as usize)
    };
    if !(4..=VERTICES).contains(&count) || (!h.custom && !(4..=TRIANGLES).contains(&facets)) {
        return Err(SIZE);
    }
    let mut v = [[0.; 3]; VERTICES];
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
        let rotation = part.map_or([0., 0., 0., 1.], |p| p.orientation);
        if rotation[0] == 0. && rotation[1] == 0. && rotation[2] == 0. {
            for i in 0..8 {
                v[i] = add(bounds[0], points[i]);
            }
        } else {
            let basis = axes(rotation);
            for i in 0..8 {
                v[i] = add(bounds[0], world(&basis, points[i]));
            }
        }
    } else if psy::mesh_vertices(b.id, vertex0 as usize, &mut v[..count]) != count {
        return Err(READ);
    }
    let mut balance = [0.; 3];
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
    } else if b.kind == psy::DYNAMIC {
        rotated(psy::mass_frame(b.id).ok_or(READ)?.center_of_mass, minus_z)
    } else {
        [0.; 3]
    };
    *bounds = [center, half, pivot];
    b.dimensions = half;
    if h.custom {
        for y in &mut h.heights {
            if *y <= 0. {
                *y = 2. * half[1];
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
    } else if psy::mesh_triangles(b.id, face0 as usize, &mut tris[..facets]) != facets {
        return Err(READ);
    }
    // Compound clipping starts at the actual geometric centroid, keeping
    // asymmetric members on the same side of a shore as their baked proxies.
    // Accumulating about an interior point avoids subtracting large volumes
    // when the member is far from the assembly pivot.
    let mut reference = center;
    if part.is_some() && !prepared {
        let origin = mul(balance, 1. / count as f32);
        let mut volume6 = 0.;
        let mut weighted = [0.; 3];
        for face in &mut tris[..facets] {
            for index in &mut *face {
                *index = index.wrapping_sub(vertex0);
                if *index >= vertices {
                    return Err(INDEX);
                }
            }
            let [x, y, z] = face.map(|i| sub(v[i as usize], origin));
            let six = dot(x, cross(y, z)).max(0.);
            volume6 += six;
            weighted = add(weighted, mul(add(x, add(y, z)), six));
        }
        if volume6 < 1e-8 {
            return Err(FLAT);
        }
        reference = add(origin, mul(weighted, 0.25 / volume6));
    }
    // Sample one local incident plane for hydrostatics, then query the
    // true flow at up to eight displaced-volume centroids for resistance.
    let p = add(b.translation, world(a, reference));
    let reach = if part.is_some() {
        add(half, sub(reference, center).map(f32::abs))
    } else {
        half
    };
    let radii = [0, 2]
        .map(|k| a[0][k].abs() * reach[0] + a[1][k].abs() * reach[1] + a[2][k].abs() * reach[2]);
    // A corner cut uses exactly the incident plane already sampled above.
    if !(prepared && part.is_some()) {
        if b.kind == psy::DYNAMIC {
            plane.mask = receiving(b.id, p, radii);
        }
        plane.incident = sample(plane.mask, p[0], p[2]);
    }
    let (level, slope, _) = plane.incident;
    let n = local(a, slope);
    let distance = (level - p[1]) * slope[1];
    let mut signed = [0.; VERTICES];
    let (mut min, mut max) = (0, 0);
    for j in 0..count {
        signed[j] = dot(sub(v[j], reference), n) - distance;
        if signed[j] < signed[min] {
            min = j;
        }
        if signed[j] > signed[max] {
            max = j;
        }
    }
    let dry = signed[min] >= 0.;
    let full = signed[max] <= 0.;
    // A point inside the cut polygon is a common tetrahedron vertex.
    // The cap lies in its plane, so it contributes exactly zero volume.
    let origin = if full || dry {
        // The AABB centre of a tetrahedron can lie outside its hull.
        // Every convex combination of its vertices lies on or within it.
        mul(balance, 1. / count as f32)
    } else {
        add(
            v[min],
            mul(
                sub(v[max], v[min]),
                signed[min] / (signed[min] - signed[max]),
            ),
        )
    };
    let vertical = local(a, [0., 1., 0.]);
    let tangent = |r| {
        let t = cross(r, vertical);
        if let Some(p) = part {
            local(&p.principal, t)
        } else {
            t
        }
    };
    let base = tangent(sub(origin, pivot));
    let mut volume6 = 0.;
    let mut wet6 = 0.;
    let mut moment = [[0.; 4]; BINS];
    let assembly = part.is_some();
    for t in &tris[..facets] {
        let [mut i, mut j, mut k] = t.map(|u| u as usize);
        if i >= count || j >= count || k >= count {
            return Err(INDEX);
        }
        let q0 = signed[i] <= 0.;
        let q1 = signed[j] <= 0.;
        let q2 = signed[k] <= 0.;
        let all = q0 == q1 && q1 == q2;
        // Put the lone vertex on one side of the plane first. These
        // cyclic permutations preserve the orientation of the face.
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
        let six = dot(x, cross(y, z)).max(0.);
        volume6 += six;
        if dry || (all && !q0) {
            continue;
        }
        let part;
        let weighted;
        if all {
            part = 1.;
            weighted = add(x, add(y, z));
        } else {
            // The small triangle cut by the plane occupies a fraction
            // f*g of the face. Its opposite polygon is the complement.
            let f = signed[i] / (signed[i] - signed[j]);
            let g = signed[i] / (signed[i] - signed[k]);
            let u = add(x, mul(sub(y, x), f));
            let w = add(x, mul(sub(z, x), g));
            let area = 0.5 * dot(cross(u, w), n).abs();
            plane.area += area;
            let left = add(base, tangent(u));
            let right = add(base, tangent(w));
            // Integrate the quadratic stiffening term over the cap fan.
            for axis in 0..3 {
                let (lo, hi, mid) = (left[axis], right[axis], base[axis]);
                let sum = lo + hi + mid;
                plane.second[axis] += area * (sum * sum + lo * lo + hi * hi + mid * mid) / 12.;
            }
            let fraction = f * g;
            let small = mul(add(x, add(u, w)), fraction);
            if signed[i] <= 0. {
                part = fraction;
                weighted = small;
            } else {
                part = 1. - fraction;
                weighted = sub(add(x, add(y, z)), small);
            }
        }
        let displaced = six * part;
        if displaced <= 0. {
            continue;
        }
        wet6 += displaced;
        let centroid = add(origin, mul(weighted, 0.25 / part));
        let along = ((centroid[0] - low[0]) * (0.5 * SECTIONS as f32) / half[0]) as usize;
        // Each compound member receives its own point of pressure. Keep
        // the higher-order section quadrature for isolated solids.
        let bin = if assembly {
            0
        } else {
            2 * along.min(SECTIONS - 1) + (centroid[2] > center[2]) as usize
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
    plane.capacity = volume6 / 6.;
    // A common effective wetted depth partitions area and inertia by
    // displaced volume. Preserve volume and first moments in every bin.
    h.area = plane.area.max(plane.capacity / (2. * half[1]));
    let thickness = (wet6 / 6.) / h.area;
    if thickness > 1e-9 {
        for (index, [x, y, z, w]) in moment.into_iter().enumerate() {
            if w > 0. {
                h.columns[index] = [x / w, y / w - 0.5 * thickness, z / w, (w / 6.) / thickness];
                h.heights[index] = thickness;
            }
        }
    }
    Ok(())
}

/// Integrate a prepared assembly member when the wet boundary spans two
/// complete box axes. For u,v in [-1,1] the remaining upper coordinate is
/// w = t + b*u + c*v. Integrate exactly using E[u²] = E[v²] = 1/3.
/// A corner or edge cut falls through to the general face-fraction solver.
fn prism_cut(
    b: &mut Body,
    member: &Part,
    a: &Axes,
    h: &mut Hull,
    bounds: &mut Bounds,
    plane: &mut Plane,
    receiving: &mut impl FnMut(u32, V, [f32; 2]) -> u32,
    sample: &mut impl FnMut(u32, f32, f32) -> (f32, V, V),
) -> bool {
    let [origin, extent, _] = *bounds;
    let basis = axes(member.orientation);
    let edge = [0, 1, 2].map(|i| mul(basis[i], extent[i]));
    let half = [0, 1, 2].map(|i| edge[0][i].abs() + edge[1][i].abs() + edge[2][i].abs());
    let p = add(b.translation, world(a, origin));
    let radii =
        [0, 2].map(|k| a[0][k].abs() * half[0] + a[1][k].abs() * half[1] + a[2][k].abs() * half[2]);
    plane.mask = receiving(b.id, p, radii);
    plane.incident = sample(plane.mask, p[0], p[2]);
    let (level, normal, _) = plane.incident;
    let n = local(a, normal);
    let d = (level - p[1]) * normal[1];
    let span = edge.map(|e| dot(e, n));
    let [x, y, z] = span.map(f32::abs);
    let support = x + y + z;
    let volume = 8. * extent[0] * extent[1] * extent[2];
    let mut displaced = volume;
    let mut center = origin;
    if d <= -support {
        displaced = 0.;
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
        let major = if span[k] < 0. {
            mul(edge[k], -1.)
        } else {
            edge[k]
        };
        let t = d / r;
        let b = -span[u] / r;
        let c = -span[v] / r;
        let q = 1. + t;
        if q < 1e-5 {
            return false;
        }
        displaced = 0.5 * q * volume;
        let w = 0.5 * (t - 1.) + (b * b + c * c) / (6. * q);
        let lateral = mul(add(mul(edge[u], b), mul(edge[v], c)), 1. / (3. * q));
        center = add(origin, add(mul(major, w), lateral));
        let up = local(a, [0., 1., 0.]);
        let arm = |p| local(&member.principal, cross(p, up));
        let base = arm(add(sub(origin, member.pivot), mul(major, t)));
        let du = arm(add(edge[u], mul(major, b)));
        let dv = arm(add(edge[v], mul(major, c)));
        plane.area = 0.5 * volume / r;
        plane.second = [0, 1, 2]
            .map(|i| plane.area * (base[i] * base[i] + (du[i] * du[i] + dv[i] * dv[i]) / 3.));
    }
    b.dimensions = half;
    *bounds = [origin, half, member.pivot];
    plane.capacity = volume;
    plane.status = piece::COLUMN;
    h.area = plane.area.max(volume / (2. * half[1]));
    if displaced > 0. {
        let depth = displaced / h.area;
        h.columns[0] = [center[0], center[1] - 0.5 * depth, center[2], h.area];
        h.heights[0] = depth;
    }
    true
}
