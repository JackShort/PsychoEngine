//! A dynamic compound is one owner of many watertight disjoint boundaries.
//! Each boundary samples the local water independently. Air between floats
//! never displaces water and the whole body receives just one force and torque.
use super::*;

const MAX: usize = 16;
const PREPARED: u32 = key("PieceParts");
const EXACT_STATUS: u32 = 11;
const PROXY_STATUS: u32 = 12;
const INVALID_RANGE: u32 = 13;

#[derive(Clone, Copy, Default)]
struct Contact {
    point: V,
    half: V,
    area: f32,
    wet: f32,
    normal: V,
    flow: V,
}

/// Solve pressure per member and distribute resistance at its submerged
/// centroid. Principal moments belong to the complete, possibly ballasted
/// assembly. No individual member changes mass or acquires a wake slot.
pub(super) fn solve(
    b: &mut Body,
    model: u32,
    frame: &Frame,
    receiving: &mut impl FnMut(u32, V, [f32; 2]) -> u32,
    sample: &mut impl FnMut(u32, f32, f32) -> (f32, V, V),
) -> Result<(), u32> {
    let mut ranges = [[0; 4]; MAX];
    let count = psy::mesh_parts(b.id, 0, &mut ranges);
    if count == 0 || count as f32 != b.dimensions[0] {
        return Err(INVALID_RANGE);
    }
    let mut columns = [[0.; 4]; MAX];
    let mut orientations = [[0., 0., 0., 1.]; MAX];
    let mut extents = [[0.; 3]; MAX];
    let prepared = model == 1;
    if prepared {
        let mut n = 0u32;
        if !psy::get(b.id, PREPARED, key("count"), &mut n)
            || n as usize != count
            || !psy::get(b.id, PREPARED, key("orientations"), &mut orientations)
            || !psy::get(b.id, PREPARED, key("columns"), &mut columns)
            || !psy::get(b.id, PREPARED, key("halfExtents"), &mut extents)
        {
            return Err(piece::INVALID);
        }
    }
    let mass = psy::mass_frame(b.id).ok_or(INVALID_RANGE)?;
    let principal = axes(mass.inertia_orientation);
    b.inertia = mass.inertia;
    let a = axes(b.rotation);
    let pivot_world = world(&a, mass.center_of_mass);
    let mut h = piece::read_piece(b);
    let mut total = geometry::Plane {
        status: if prepared { PROXY_STATUS } else { EXACT_STATUS },
        ..Default::default()
    };
    let mut contacts = [Contact::default(); MAX];
    let mut pressure_moment = [0.; 3];
    let mut volume = 0.;
    let mut area = 0.;
    let (mut vertex, mut face) = (0, 0);
    for i in 0..count {
        let [v0, vertices, t0, faces] = ranges[i];
        if v0 != vertex
            || t0 != face
            || !(4..=64).contains(&vertices)
            || !(4..=124).contains(&faces)
        {
            return Err(INVALID_RANGE);
        }
        vertex += vertices;
        face += faces;
        let mut bounds = geometry::Bounds::default();
        if prepared && piece::prepare(columns[i], extents[i], &mut bounds) != Some(piece::COLUMN) {
            return Err(piece::INVALID);
        }
        let subshape = geometry::Part {
            range: ranges[i],
            orientation: orientations[i],
            pivot: mass.center_of_mass,
            principal,
        };
        let mut plane = geometry::Plane::default();
        h.columns[0] = [0.; 4];
        h.heights[0] = 0.;
        geometry::load(
            b,
            false,
            prepared,
            &a,
            &mut h,
            &mut bounds,
            &mut plane,
            Some(&subshape),
            receiving,
            sample,
        )?;
        total.capacity += plane.capacity;
        total.area += plane.area;
        total.second = add(total.second, plane.second);
        let [x, keel, z, s] = h.columns[0];
        let wet = h.heights[0];
        if wet <= 0. || s < MIN_AREA {
            continue;
        }
        let point = [x, keel + 0.5 * wet, z];
        let dv = s * wet;
        volume += dv;
        pressure_moment = add(pressure_moment, mul(world(&a, point), dv));
        area += s;
        // Model 1 reuses one sample for the plane and incident motion. Model
        // 0 samples the actual current at the centre of displaced volume.
        let (_, normal, flow) = if prepared {
            plane.incident
        } else {
            let p = add(b.translation, world(&a, point));
            sample(plane.mask, p[0], p[2])
        };
        contacts[i] = Contact {
            point,
            half: bounds[1],
            area: s,
            wet,
            normal,
            flow,
        };
    }
    if vertex != b.vertices || face != b.triangles {
        return Err(INVALID_RANGE);
    }

    // Defer all publication until every boundary has been checked. Area
    // fractions partition this body's resistance and impulse budget.
    let gravity = (-frame.gravity[1] * b.gravity_scale).max(0.);
    let heave = 2. * h.damping * sqrt(h.density * gravity * area * b.mass);
    h.area = area;
    let mut drag = [0.; 3];
    let mut moment = [0.; 3];
    for c in &contacts[..count] {
        if c.wet <= 0. {
            continue;
        }
        let r = sub(c.point, mass.center_of_mass);
        let lever = world(&a, r);
        let velocity = add(b.velocity, cross(b.angular_velocity, lever));
        b.dimensions = c.half;
        let (local_drag, _) = resistance(
            &h,
            b,
            frame,
            r,
            local(&a, sub(velocity, c.flow)),
            local(&a, c.normal),
            c.area,
            c.wet,
            heave,
            Some(&principal),
        );
        let force = world(&a, local_drag);
        drag = add(drag, force);
        moment = add(moment, cross(lever, force));
    }
    let buoyancy = [0., volume * h.density * gravity, 0.];
    let principal_world = principal.map(|column| world(&a, column));
    finish(
        b,
        frame,
        piece::COMPONENT,
        &h,
        principal_world,
        pivot_world,
        &total,
        total.second,
        volume,
        total.capacity,
        pressure_moment,
        buoyancy,
        drag,
        [0.; 3],
        moment,
        [0.; N],
    );
    Ok(())
}
