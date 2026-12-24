//! Multi-part `Shape::Compound` flotation (up to 16 disjoint watertight parts).
//!
//! Each part samples the local free surface independently so air gaps between
//! pontoons/floats never displace water; the whole rigid body receives a single
//! net force and torque in its true principal inertia frame.

use crate::geometry;
use crate::hydro::{
    BodyView, DiagSink, MIN_AREA, N, StepFrame, V, Wrench, add, axes, cross, finish, local_vec,
    mul, resistance, sub, world_vec,
};
use crate::piece;
use crate::schema::{
    MAX_COMPOUND_PARTS, PieceComponent, PieceDiagnostics, PiecePartsComponent,
};
use crate::trail::DipoleSet;
use crate::waves::{Sample, sqrt_f32};

pub const EXACT_STATUS: u32 = 11;
pub const PROXY_STATUS: u32 = 12;
pub const INVALID_RANGE: u32 = 13;

#[derive(Clone, Copy, Default)]
struct Contact {
    point: V,
    half: V,
    area: f32,
    wet: f32,
    normal: V,
    flow: V,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn solve(
    b: &mut BodyView<'_>,
    cfg: &PieceComponent,
    parts_cfg: Option<&PiecePartsComponent>,
    diag: &mut PieceDiagnostics,
    frame: &StepFrame,
    receiving: &mut impl FnMut(u64, V, [f32; 2]) -> DipoleSet,
    sample: &mut impl FnMut(&DipoleSet, V) -> Sample,
) -> Result<Option<Wrench>, u32> {
    let indexed: Vec<(&[[f32; 3]], &[[u16; 3]])> = b.shape.indexed_parts().collect();
    let count = indexed.len();
    if count == 0 || count > MAX_COMPOUND_PARTS || count as f32 != b.dimensions[0] {
        return Err(INVALID_RANGE);
    }
    let prepared = cfg.model == 1;
    let parts_ref = if prepared {
        let Some(p) = parts_cfg else {
            return Err(piece::INVALID);
        };
        if p.count as usize != count {
            return Err(piece::INVALID);
        }
        Some(p)
    } else {
        None
    };
    let principal = axes(b.inertia_orientation);
    let a = axes(b.rotation);
    let pivot_world = world_vec(&a, b.center_of_mass);
    let mut h = piece::read_piece(cfg);
    let mut total = geometry::Plane {
        status: if prepared { PROXY_STATUS } else { EXACT_STATUS },
        ..Default::default()
    };
    let mut contacts = vec![Contact::default(); count];
    let mut pressure_moment = [0.0; 3];
    let mut volume = 0.0;
    let mut area = 0.0;
    for (i, &(verts, tris)) in indexed.iter().enumerate() {
        if !(4..=geometry::VERTICES).contains(&verts.len())
            || !(4..=geometry::TRIANGLES).contains(&tris.len())
        {
            return Err(INVALID_RANGE);
        }
        let mut bounds = geometry::Bounds::default();
        let orientation = parts_ref
            .and_then(|p| p.orientations.get(i).copied())
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        if let Some(p) = parts_ref {
            let col = p.columns.get(i).copied().unwrap_or([0.0; 4]);
            let ext = p.half_extents.get(i).copied().unwrap_or([0.0; 3]);
            if piece::prepare(col, ext, &mut bounds) != Some(piece::COLUMN) {
                return Err(piece::INVALID);
            }
        }
        let subshape = geometry::Part {
            vertices: verts,
            triangles: tris,
            orientation,
            pivot: b.center_of_mass,
            principal,
        };
        let mut plane = geometry::Plane::default();
        h.columns[0] = [0.0; 4];
        h.heights[0] = 0.0;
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
        if wet <= 0.0 || s < MIN_AREA {
            continue;
        }
        let point = [x, keel + 0.5 * wet, z];
        let dv = s * wet;
        volume += dv;
        pressure_moment = add(pressure_moment, mul(world_vec(&a, point), dv));
        area += s;
        let (_, normal, flow) = if prepared {
            plane.incident
        } else {
            let p = add(b.translation, world_vec(&a, point));
            sample(&plane.mask, p)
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

    let gravity = (-frame.gravity[1] * b.gravity_scale).max(0.0);
    let heave = 2.0 * h.damping * sqrt_f32(h.density * gravity * area * b.mass);
    h.area = area;
    let mut drag = [0.0; 3];
    let mut moment = [0.0; 3];
    for c in &contacts[..count] {
        if c.wet <= 0.0 {
            continue;
        }
        let r = sub(c.point, b.center_of_mass);
        let lever = world_vec(&a, r);
        let velocity = add(b.velocity, cross(b.angular_velocity, lever));
        b.dimensions = c.half;
        let (local_drag, _) = resistance(
            &h,
            b,
            frame,
            r,
            local_vec(&a, sub(velocity, c.flow)),
            local_vec(&a, c.normal),
            c.area,
            c.wet,
            heave,
            Some(&principal),
        );
        let force = world_vec(&a, local_drag);
        drag = add(drag, force);
        moment = add(moment, cross(lever, force));
    }
    let buoyancy = [0.0, volume * h.density * gravity, 0.0];
    let principal_world = principal.map(|column| world_vec(&a, column));
    let mut sink = DiagSink::Piece(diag);
    let (_, wrench) = finish(
        b,
        frame,
        &mut sink,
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
        [0.0; 3],
        moment,
        [0.0; N],
    );
    Ok(wrench)
}
