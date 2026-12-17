//! Detached bodies receive incident waves without taking a vessel wake slot.
//! Projects select computational cost explicitly, independent of load.
use super::*;

pub(super) const COMPONENT: u32 = key("Piece");
const MAX: usize = 40;
pub(super) const COLUMN: u32 = 8;
const UNSUPPORTED: u32 = 9;
pub(super) const INVALID: u32 = 10;

fn field<T: psy::Words + Default>(id: u32, name: u32) -> T {
    let mut value = T::default();
    psy::get(id, COMPONENT, name, &mut value);
    value
}

pub(super) fn read_piece(b: &Body) -> Hull {
    let id = b.id;
    Hull {
        custom: false,
        columns: [[0.; 4]; N],
        heights: [0.; N],
        area: 0.,
        density: field(id, key("density")),
        drag: field(id, key("drag")),
        lift: [0.; 2],
        damping: field(id, key("damping")),
        friction: field(id, key("friction")),
        spin: field(id, key("spin")),
        ballast: 0.,
        wake: 0.,
    }
}

/// None selects exact local clipping of the closed shape.
/// The prepared column accepts authored volume and geometric centroid,
/// both independent of the local pivot chosen by the loaded body.
pub(super) fn shape(b: &mut Body, bounds: &mut geometry::Bounds) -> Option<u32> {
    if b.kind != psy::DYNAMIC {
        return Some(UNSUPPORTED);
    }
    if field::<u32>(b.id, key("model")) == 0 {
        return if b.shape == psy::CONVEX {
            None
        } else {
            Some(UNSUPPORTED)
        };
    }
    let [x, y, z, volume] = field::<[f32; 4]>(b.id, key("column"));
    let half = field::<V>(b.id, key("halfExtents"));
    prepare([x, y, z, volume], half, bounds)
}
pub(super) fn prepare(
    [x, y, z, volume]: [f32; 4],
    half: V,
    bounds: &mut geometry::Bounds,
) -> Option<u32> {
    let [a, d, c] = half;
    if x.abs() > 1000.
        || y.abs() > 1000.
        || z.abs() > 1000.
        || half.iter().any(|&r| r < 1e-5)
        || volume < 1e-8
        || volume > 8.001 * a * d * c
        || volume < (2. * MIN_AREA) * d
    {
        return Some(INVALID);
    }
    // Keep full volume, geometric centroid, height and horizontal aspect
    // ratio. Tilt the prepared prism with the body. The resulting waterplane
    // contributes to righting torque even if the centreline is submerged.
    let k = sqrt(volume / (8. * a * d * c));
    bounds[0] = [x, y, z];
    bounds[1] = [a * k, d, c * k];
    Some(COLUMN)
}
fn clear(id: u32, status: u32) {
    let zero = [0f32; 3];
    psy::set(id, COMPONENT, key("geometry"), &status);
    for key in [key("capacity"), key("displacement"), key("sectionArea")] {
        psy::set(id, COMPONENT, key, &0f32);
    }
    for key in [
        key("center"),
        key("dragForce"),
        key("buoyancy"),
        key("moment"),
    ] {
        psy::set(id, COMPONENT, key, &zero);
    }
}

pub(super) fn solve_pieces(
    frame: &Frame,
    receiving: &mut impl FnMut(u32, V, [f32; 2]) -> u32,
    sample: &mut impl FnMut(u32, f32, f32) -> (f32, V, V),
) -> i32 {
    let mut ids = [0u32; MAX + 1];
    let count = psy::members(COMPONENT, 0, &mut ids);
    if count > MAX {
        return 5;
    }
    for &id in &ids[..count] {
        if psy::get(id, HULL, key("bowMinusZ"), &mut 0u32) {
            return 6;
        }
        let Some(mut b) = psy::body(id) else {
            clear(id, UNSUPPORTED);
            continue;
        };
        if b.flags & psy::ENABLED == 0 {
            clear(id, 0);
            continue;
        }
        if b.shape == psy::COMPOUND {
            if b.kind != psy::DYNAMIC {
                clear(id, UNSUPPORTED);
            } else if let Err(status) =
                compound::solve(&mut b, field(id, key("model")), frame, receiving, sample)
            {
                clear(id, status);
            }
            continue;
        }
        let mut bounds = geometry::Bounds::default();
        solve(
            &mut b,
            false,
            COMPONENT,
            &mut bounds,
            frame,
            receiving,
            sample,
        );
    }
    0
}
