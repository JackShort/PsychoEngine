//! Distributed flotation and hydrodynamics. The host owns integration, inertia,
//! gravity and contact resolution. This file uses only the public guest ABI.
//! A Hull's X axis points to the bow. See hydro.py for field units.
use crate::psy::{self, Body, Frame, key};

#[path = "compound.rs"]
mod compound;
#[path = "geometry.rs"]
mod geometry;
#[path = "piece.rs"]
mod piece;
type V = [f32; 3];
type Axes = [V; 3];
const HULL: u32 = key("Hull");
const N: usize = 12;
const MIN_AREA: f32 = 1e-8; // 0.01 mm², well below the minimum collider size
const MAX_HULLS: usize = 4;
pub type Packet = [[f32; 4]; 1 + 4 * MAX_HULLS];

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V, s: f32) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross([x, y, z]: V, [a, b, c]: V) -> V {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}
fn sqrt(x: f32) -> f32 {
    if x < 1e-20 {
        return 0.;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc00000);
    for _ in 0..3 {
        y = 0.5 * (y + x / y);
    }
    y
}
fn axes([x, y, z, w]: [f32; 4]) -> Axes {
    [
        [
            1. - 2. * (y * y + z * z),
            2. * (x * y + z * w),
            2. * (x * z - y * w),
        ],
        [
            2. * (x * y - z * w),
            1. - 2. * (x * x + z * z),
            2. * (y * z + x * w),
        ],
        [
            2. * (x * z + y * w),
            2. * (y * z - x * w),
            1. - 2. * (x * x + y * y),
        ],
    ]
}
fn world(a: &Axes, v: V) -> V {
    add(add(mul(a[0], v[0]), mul(a[1], v[1])), mul(a[2], v[2]))
}
fn local(a: &Axes, v: V) -> V {
    [dot(a[0], v), dot(a[1], v), dot(a[2], v)]
}

fn dimensions(b: &Body) -> V {
    let [x, y, z] = b.dimensions;
    match b.shape {
        psy::SPHERE => [x; 3],
        psy::CAPSULE => [x, y + x, x],
        _ => [x, y, z],
    }
}
fn read<T: psy::Words + Default>(id: u32, field: u32) -> T {
    let mut data = T::default();
    psy::get(id, HULL, field, &mut data);
    data
}

// Convert body-local -Z forward assemblies into the solver's longitudinal
// +X frame exactly once. Body inertia and dimensions follow the same basis
// permutation. Contact positions, forces, and angular velocity remain world.
fn vessel_frame(b: &mut Body) -> bool {
    let minus_z = read::<u32>(b.id, key("bowMinusZ")) != 0;
    if minus_z {
        let c = core::f32::consts::FRAC_1_SQRT_2;
        let [x, y, z, w] = b.rotation;
        b.rotation = [(x - z) * c, (w + y) * c, (x + z) * c, (w - y) * c];
        b.inertia.swap(0, 2);
        if b.shape == psy::BOX || b.shape == psy::MESH {
            b.dimensions.swap(0, 2);
        }
    }
    minus_z
}

struct Hull {
    custom: bool,
    columns: [[f32; 4]; N],
    heights: [f32; N],
    area: f32,
    density: f32,
    drag: V,
    lift: [f32; 2],
    damping: f32,
    friction: f32,
    spin: f32,
    ballast: f32,
    wake: f32,
}

impl Hull {
    fn read(b: &Body) -> Self {
        let id = b.id;
        let [length, height, beam] = dimensions(b);
        let mut columns: [[f32; 4]; N] = read(id, key("columns"));
        let mut heights: [f32; N] = read(id, key("heights"));
        let mut ballast: f32 = read(id, key("ballast"));
        let custom = columns.iter().any(|c| c[3] >= MIN_AREA);
        if !custom && !geometry::poly(b) {
            // Six unequal transverse sections with two-point Gauss quadrature
            // across each beam. Shift X to the centre of displacement at y=0.
            let widths = [0.66, 0.80, 0.91, 0.83, 0.64, 0.34];
            let depths = [0.60, 0.84, 0.95, 0.94, 0.76, 0.49];
            for i in 0..6 {
                let x = (i as f32 / 3. - 5. / 6. + 0.088545226) * length;
                let y = -height * depths[i];
                let z = beam * widths[i];
                let area = length * z / 3.;
                columns[i * 2] = [x, y, -z * 0.57735026, area];
                columns[i * 2 + 1] = [x, y, z * 0.57735026, area];
                heights[i * 2] = height - y;
                heights[i * 2 + 1] = height - y;
            }
        }
        if ballast < 0. {
            ballast = if custom || geometry::poly(b) {
                0.
            } else {
                0.52 * height
            };
        }
        let mut area = 0.;
        for i in 0..N {
            if columns[i][3] >= MIN_AREA {
                area += columns[i][3];
            }
            if heights[i] == 0. {
                heights[i] = 2. * height;
            }
        }
        Self {
            custom,
            columns,
            heights,
            area,
            ballast,
            density: read(id, key("density")),
            drag: read(id, key("drag")),
            lift: read(id, key("lift")),
            damping: read(id, key("damping")),
            friction: read(id, key("friction")),
            spin: read(id, key("spin")),
            wake: read(id, key("wake")),
        }
    }
}

/// Inverse mass quadratic form at a local application point. Includes the
/// additional angular kinetic energy caused by a lever arm.
fn compliance(force: V, r: V, mass: f32, inertia: V) -> f32 {
    let t = cross(r, force);
    dot(force, force) / mass
        + t[0] * t[0] / inertia[0]
        + t[1] * t[1] / inertia[1]
        + t[2] * t[2] / inertia[2]
}

/// Drag and two perpendicular lift planes. All quantities here are body-local.
fn resistance(
    h: &Hull,
    b: &Body,
    frame: &Frame,
    r: V,
    relative: V,
    normal: V,
    area: f32,
    wet: f32,
    heave: f32,
    principal: Option<&Axes>,
) -> (V, V) {
    let [length, _, beam] = dimensions(b);
    let fraction = area / h.area;
    let mass = b.mass * fraction;
    let volume = area * wet;
    // Scale the wetted surfaces continuously near entry and exit.
    let contact = (wet * h.area * h.density / b.mass).min(1.);
    let projected = [volume / (2. * length), area * contact, volume / (2. * beam)];
    let mut d = mul(normal, -heave * contact * fraction * dot(normal, relative));
    for j in 0..3 {
        let speed = relative[j];
        let c = 0.5 * h.density * projected[j] * h.drag[j] * speed.abs();
        d[j] -= (c + mass * h.friction * contact) * speed;
    }
    // CL = C * sin(2*incidence), lift direction [v,-u]. Both terms
    // vanish in pure cross-flow and reverse consistently astern.
    let mut lift = [0.; 3];
    let u = relative[0];
    for j in 1..3 {
        let v = relative[j];
        let speed = sqrt(u * u + v * v);
        if speed > 1e-5 {
            let k = h.density * projected[j] * h.lift[j - 1] * u * v / speed;
            lift[0] += k * v;
            lift[j] -= k * u;
        }
    }
    // A continuous perpendicular force does zero work, but a finite explicit
    // impulse adds kinetic energy. Compensate its second-order error along
    // flow and cap the combined impulse if it would overshoot. Area fractions
    // partition the inertia budget over all points (weighted Cauchy bound).
    let in_principal = |v| {
        if let Some(basis) = principal {
            local(basis, v)
        } else {
            v
        }
    };
    let lever = in_principal(r);
    let dt = frame.dt / fraction;
    let speed2 = dot(relative, relative);
    if speed2 > 1e-12 {
        let correction = dt * compliance(in_principal(lift), lever, b.mass, b.inertia) / speed2;
        d = sub(d, mul(relative, correction));
    }
    let jump = dt * compliance(in_principal(add(d, lift)), lever, b.mass, b.inertia);
    if jump > 1e-12 {
        let scale = (-dot(d, relative) / jump).clamp(0., 1.);
        d = mul(d, scale);
        lift = mul(lift, scale);
    }
    (d, lift)
}

// The pinned SDK accepts at most 1e8 per world component. Preserve the
// direction of the resultant and leave a small margin for f32 rounding.
fn action_scale(v: V) -> f32 {
    let peak = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if peak > 99_999_000. {
        99_999_000. / peak
    } else {
        1.
    }
}

fn solve(
    b: &mut Body,
    minus_z: bool,
    component: u32,
    bounds: &mut geometry::Bounds,
    frame: &Frame,
    receiving: &mut impl FnMut(u32, V, [f32; 2]) -> u32,
    sample: &mut impl FnMut(u32, f32, f32) -> (f32, V, V),
) -> f32 {
    let vessel = component == HULL;
    let mut h = if vessel {
        Hull::read(b)
    } else {
        piece::read_piece(b)
    };
    let a = axes(b.rotation);
    let mode = if vessel {
        None
    } else {
        piece::shape(b, bounds)
    };
    let plane = match mode {
        Some(piece::COLUMN) => {
            geometry::measure(b, false, false, true, &a, &mut h, bounds, receiving, sample)
        }
        Some(status) => geometry::Plane {
            status,
            ..Default::default()
        },
        None => geometry::measure(
            b, minus_z, vessel, false, &a, &mut h, bounds, receiving, sample,
        ),
    };
    let clipped = matches!(plane.status, geometry::CLIPPED | piece::COLUMN);
    let pivot = bounds[2];
    let pivot_world = world(&a, pivot);
    let dynamic = b.kind == psy::DYNAMIC;
    let gravity = (-frame.gravity[1] * b.gravity_scale).max(0.);
    let heave = 2. * h.damping * sqrt(h.density * gravity * h.area * b.mass);
    let mut load = [0.; N];
    let mut volume = 0.;
    let mut capacity = 0.;
    let mut center = [0.; 3];
    let mut buoyancy = [0.; 3];
    let mut drag = [0.; 3];
    let mut lift = [0.; 3];
    let mut moment = [0.; 3];
    let mut waterplane = plane.second;
    let vertical = local(&a, [0., 1., 0.]);
    // Compute the exact XZ sample bounds once, including off-centre or
    // asymmetric custom quadrature. Never approximate by the collider.
    let mut points = [[0.; 3]; N];
    let mut reach = [0.0_f32; 2];
    for (i, [x, keel, z, area]) in h.columns.into_iter().enumerate() {
        if area < MIN_AREA {
            continue;
        }
        let offset = world(&a, [x, keel + 0.5 * h.heights[i], z]);
        points[i] = add(b.translation, offset);
        reach[0] = reach[0].max(offset[0].abs());
        reach[1] = reach[1].max(offset[2].abs());
    }
    let mask = if clipped {
        plane.mask
    } else if dynamic {
        receiving(b.id, b.translation, reach)
    } else {
        0
    };
    for (i, [x, keel, z, area]) in h.columns.into_iter().enumerate() {
        if area < MIN_AREA {
            continue;
        }
        let height = h.heights[i];
        capacity += area * height;
        let point = points[i];
        let (level, normal, fluid) = if plane.status == piece::COLUMN {
            plane.incident
        } else {
            sample(mask, point[0], point[2])
        };
        // Clip the tilted filled column against the local tangent plane, even
        // when the deck is under water or the hull has rolled upside down.
        let slope = dot(a[1], normal);
        let depth = (level - point[1]) * normal[1];
        // For a sealed convex body these records are already submerged.
        // They preserve displacement, first moment and force sampling points.
        let wet = if clipped {
            height
        } else {
            (0.5 * height + depth / slope.abs().max(1e-5)).clamp(0., height)
        };
        if wet < 1e-10 {
            continue;
        }
        let y = if slope >= 0. {
            keel + 0.5 * wet
        } else {
            keel + height - 0.5 * wet
        };
        let local_point = [x, y, z];
        let r = sub(local_point, pivot);
        let offset = world(&a, local_point);
        let lever = sub(offset, pivot_world);
        let dv = area * wet;
        volume += dv;
        center = add(center, mul(offset, dv));
        if !dynamic {
            continue;
        }
        // Waterplane second moments along the local principal axes give a
        // diagonal approximation to angular stiffness. Fully dipped columns
        // are already saturated and contribute no extra waterplane area.
        if wet < height {
            let waterline = if slope >= 0. {
                keel + wet
            } else {
                keel + height - wet
            };
            let tangent = cross(sub([x, waterline, z], pivot), vertical);
            for j in 0..3 {
                waterplane[j] += area * tangent[j] * tangent[j];
            }
        }
        // Archimedes' force at this segment's displaced-volume centroid.
        load[i] = dv * h.density * gravity;
        buoyancy[1] += load[i];
        let velocity = add(b.velocity, cross(b.angular_velocity, lever));
        let (d, l) = resistance(
            &h,
            b,
            frame,
            r,
            local(&a, sub(velocity, fluid)),
            local(&a, normal),
            area,
            wet,
            heave,
            None,
        );
        let d = world(&a, d);
        let l = world(&a, l);
        drag = add(drag, d);
        lift = add(lift, l);
        moment = add(moment, cross(lever, add(d, l)));
    }
    if clipped {
        capacity = plane.capacity;
    }
    finish(
        b,
        frame,
        component,
        &h,
        a,
        pivot_world,
        &plane,
        waterplane,
        volume,
        capacity,
        center,
        buoyancy,
        drag,
        lift,
        moment,
        load,
    )
}

// Share the bounded integrator and publication path. For a compound the
// angular limits and waterplane stiffness use true principal coordinates.
fn finish(
    b: &Body,
    frame: &Frame,
    component: u32,
    h: &Hull,
    a: Axes,
    pivot_world: V,
    plane: &geometry::Plane,
    waterplane: V,
    volume: f32,
    capacity: f32,
    mut center: V,
    mut buoyancy: V,
    mut drag: V,
    mut lift: V,
    mut moment: V,
    mut load: [f32; N],
) -> f32 {
    let dynamic = b.kind == psy::DYNAMIC;
    let vessel = component == HULL;
    let gravity = (-frame.gravity[1] * b.gravity_scale).max(0.);
    let weight = b.mass * gravity;
    let immersion = if capacity > 0. { volume / capacity } else { 0. };
    let arm = if volume > 0. {
        mul(center, 1. / volume)
    } else {
        [0.; 3]
    };
    center = add(b.translation, arm);
    if dynamic && volume > 0. {
        // Limit the restoring slope for small craft whose heave period is
        // under-resolved at 60 Hz. Relax only excess displacement and preserve
        // the static force and pressure centre at every equilibrium.
        if buoyancy[1] > weight {
            let stiffness = h.density * gravity * h.area * frame.dt * frame.dt / b.mass;
            let factor = (0.125 / stiffness).min(1.);
            let limited = (weight + (buoyancy[1] - weight) * factor).min(weight * 12.);
            let scale = limited / buoyancy[1];
            for force in &mut load {
                *force *= scale;
            }
            buoyancy[1] = limited;
        }
        moment = add(moment, cross(sub(arm, pivot_world), buoyancy));
        // Effective keel ballast as a weight couple. No assumed target angles.
        // Both this couple and angular damping disappear on leaving the water.
        let support = (h.density * volume / b.mass).min(1.);
        moment = add(moment, cross(a[1], [0., h.ballast * weight * support, 0.]));
        let mut torque = local(&a, moment);
        let angular = local(&a, b.angular_velocity);
        let rate = h.spin * support;
        for i in 0..3 {
            // Treat unresolved angular stiffness implicitly. The velocity
            // term here is the predicted change in righting torque over dt.
            let stiffness =
                h.density * gravity * waterplane[i] * frame.dt * frame.dt / b.inertia[i];
            let implicit = (stiffness - 0.1).max(0.);
            let damping = rate * frame.dt + implicit;
            let limit = b.inertia[i] * 0.2 / frame.dt;
            let capped = (torque[i] / (1. + damping)).clamp(-limit, limit);
            torque[i] = capped - b.inertia[i] * angular[i] * damping / ((1. + damping) * frame.dt);
        }
        moment = world(&a, torque);
        // Equivalent resultant of distributed point loads, with just two SDK
        // actions per hull. Report actual submissions even for severe impacts.
        let resultant = add(buoyancy, add(drag, lift));
        let scale = action_scale(resultant);
        if scale < 1. {
            for force in &mut load {
                *force *= scale;
            }
            buoyancy = mul(buoyancy, scale);
            drag = mul(drag, scale);
            lift = mul(lift, scale);
        }
        moment = mul(moment, scale.min(action_scale(moment)));
        psy::force(b.id, mul(resultant, scale));
        psy::torque(b.id, moment);
    }
    psy::set(b.id, component, key("geometry"), &plane.status);
    psy::set(b.id, component, key("capacity"), &capacity);
    psy::set(b.id, component, key("sectionArea"), &plane.area);
    psy::set(b.id, component, key("displacement"), &volume);
    psy::set(b.id, component, key("center"), &center);
    if vessel {
        psy::set(b.id, HULL, key("immersion"), &immersion);
    }
    if vessel {
        psy::set(b.id, HULL, key("load"), &load);
    }
    psy::set(b.id, component, key("buoyancy"), &buoyancy);
    psy::set(b.id, component, key("dragForce"), &drag);
    if vessel {
        psy::set(b.id, HULL, key("liftForce"), &lift);
    }
    psy::set(b.id, component, key("moment"), &moment);
    emission(immersion, h.wake)
}

fn emission(fraction: f32, gain: f32) -> f32 {
    // No surface trace from a dry or wholly submerged hull.
    gain * (4. * fraction * (1. - fraction)).max(0.)
}
fn visit(
    packet: &mut Packet,
    mut strength: impl FnMut(&mut Body, bool, &mut geometry::Bounds) -> f32,
) {
    *packet = [[0.; 4]; 1 + MAX_HULLS * 4];
    let mut ids = [0; 16];
    let mut start = 0;
    let mut n = 0;
    loop {
        let count = psy::members(HULL, start, &mut ids);
        for &id in &ids[..count] {
            let Some(mut b) = psy::body(id) else { continue };
            if b.flags & psy::ENABLED == 0 || !matches!(b.kind, psy::DYNAMIC | psy::KINEMATIC) {
                continue;
            }
            let minus_z = vessel_frame(&mut b);
            let mut bounds = geometry::Bounds::default();
            let gain = strength(&mut b, minus_z, &mut bounds);
            let [length, height, beam] = dimensions(&b);
            let a = axes(b.rotation);
            let [front, up, _] = a;
            if geometry::poly(&b) {
                let arm = world(&a, sub(bounds[0], bounds[2]));
                b.translation = add(b.translation, world(&a, bounds[0]));
                b.velocity = add(b.velocity, cross(b.angular_velocity, arm));
            }
            let [x, y, z] = b.translation;
            let [u, v, w] = b.velocity;
            let i = 1 + n * 4;
            packet[i] = [x, y, z, length];
            packet[i + 1] = [u, v, w, beam];
            packet[i + 2] = [front[0], front[1], front[2], height];
            packet[i + 3] = [up[0], up[1], up[2], gain];
            n += 1;
            packet[0][0] = n as f32;
            if n == MAX_HULLS {
                return;
            }
        }
        if count < ids.len() {
            return;
        }
        start += count;
    }
}

/// At prePhysics, sample world height, unit normal and total fluid velocity
/// including current at each local (X,Z) column projected into world XZ.
pub fn step(
    frame: &Frame,
    mut receiving: impl FnMut(u32, V, [f32; 2]) -> u32,
    mut sample: impl FnMut(u32, f32, f32) -> (f32, V, V),
) -> Result<Packet, i32> {
    let mut packet = [[0.; 4]; 1 + MAX_HULLS * 4];
    visit(&mut packet, |b, minus_z, bounds| {
        solve(b, minus_z, HULL, bounds, frame, &mut receiving, &mut sample)
    });
    let status = piece::solve_pieces(frame, &mut receiving, &mut sample);
    if status != 0 { Err(status) } else { Ok(packet) }
}

/// At postPhysics, update emission origins to the newly committed body poses.
/// Strength remains the contact measured during that same integration step.
pub fn refresh(packet: &mut Packet) -> [u32; 4] {
    let mut ids = [0; 4];
    let mut count = 0;
    visit(packet, |b, _, bounds| {
        if geometry::poly(b) {
            *bounds = read(b.id, key("contactFrame"));
            b.dimensions = bounds[1];
        }
        ids[count] = b.id;
        count += 1;
        emission(read(b.id, key("immersion")), read(b.id, key("wake")))
    });
    ids
}
