//! Distributed flotation and hydrodynamics (up to 4 wake-emitting `ocean.Hull` vessels
//! plus up to 40 detached `ocean.Piece` dynamic bodies).
//!
//! A Hull's local +X axis points to the bow (unless `bow_minus_z` is true, which
//! rotates local -Z into +X once). Uses `world::Physics` directly without Wasm ABI marshalling.

use crate::schema::{
    HullComponent, HullDiagnostics, MAX_HULLS, PieceComponent, PieceDiagnostics,
    PiecePartsComponent,
};
use crate::trail::owner_key;
use crate::waves::{Sample, sqrt_f32};
use std::collections::BTreeMap;
use world::physics::Pose;
use world::{Body, BodyAction, BodyKind, Physics, Shape};

use crate::geometry;
use crate::piece;

pub type V = [f32; 3];
pub type Axes = [V; 3];
pub const N: usize = 12;
pub const MIN_AREA: f32 = 1e-8;
pub type Packet = [[f32; 4]; 1 + 4 * MAX_HULLS];

#[derive(Clone, Debug, PartialEq)]
pub struct HullEntry {
    pub config: HullComponent,
    pub diag: HullDiagnostics,
}

impl HullEntry {
    pub fn new(config: HullComponent) -> Self {
        Self {
            config,
            diag: HullDiagnostics::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PieceEntry {
    pub config: PieceComponent,
    pub diag: PieceDiagnostics,
}

impl PieceEntry {
    pub fn new(config: PieceComponent) -> Self {
        Self {
            config,
            diag: PieceDiagnostics::default(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct StepFrame {
    pub dt: f32,
    pub gravity: V,
}

#[derive(Clone, Copy, Debug)]
pub struct Wrench {
    pub force: V,
    pub torque: V,
}

pub(crate) struct BodyView<'a> {
    pub owner: u64,
    pub kind: BodyKind,
    pub enabled: bool,
    pub shape: &'a Shape,
    pub translation: V,
    pub rotation: [f32; 4],
    pub velocity: V,
    pub angular_velocity: V,
    pub mass: f32,
    pub gravity_scale: f32,
    pub center_of_mass: V,
    pub inertia: V,
    pub inertia_orientation: [f32; 4],
    pub dimensions: V,
}

impl<'a> BodyView<'a> {
    pub fn from_physics(id: &str, physics: &'a Physics) -> Option<Self> {
        let body = physics.body(id)?;
        let pose = physics.pose(id)?;
        Some(Self::from_parts(id, body, pose, physics))
    }

    pub fn from_parts(id: &str, body: &'a Body, pose: &'a Pose, physics: &'a Physics) -> Self {
        let inertia = physics
            .principal_inertia(id)
            .unwrap_or_else(|| body.principal_inertia());
        let inertia_orientation = physics
            .principal_orientation(id)
            .unwrap_or_else(|| body.principal_orientation());
        let dimensions = shape_dimensions(&body.shape);
        Self {
            owner: owner_key(id),
            kind: body.kind,
            enabled: pose.enabled,
            shape: &body.shape,
            translation: pose.translation,
            rotation: pose.rotation,
            velocity: pose.velocity,
            angular_velocity: pose.angular_velocity,
            mass: body.mass,
            gravity_scale: body.gravity_scale,
            center_of_mass: body.center_of_mass,
            inertia,
            inertia_orientation,
            dimensions,
        }
    }
}

pub(crate) fn shape_dimensions(shape: &Shape) -> V {
    match shape {
        Shape::Box { half_extents } => *half_extents,
        Shape::Sphere { radius } => [*radius; 3],
        Shape::Capsule {
            radius,
            half_height,
        } => [*radius, half_height + radius, *radius],
        Shape::Cylinder {
            radius,
            half_height,
            ..
        }
        | Shape::Cone {
            radius,
            half_height,
            ..
        } => [*radius, *half_height, *radius],
        Shape::Compound { parts } => [parts.len() as f32, 0.0, 0.0],
        Shape::Convex { .. } | Shape::Mesh { .. } => [0.0; 3],
    }
}

#[inline]
pub(crate) fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub(crate) fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub(crate) fn mul(a: V, s: f32) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
pub(crate) fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub(crate) fn cross([x, y, z]: V, [a, b, c]: V) -> V {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}
#[inline]
pub(crate) fn axes([x, y, z, w]: [f32; 4]) -> Axes {
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + z * w),
            2.0 * (x * z - y * w),
        ],
        [
            2.0 * (x * y - z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + x * w),
        ],
        [
            2.0 * (x * z + y * w),
            2.0 * (y * z - x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}
#[inline]
pub(crate) fn world_vec(a: &Axes, v: V) -> V {
    add(add(mul(a[0], v[0]), mul(a[1], v[1])), mul(a[2], v[2]))
}
#[inline]
pub(crate) fn local_vec(a: &Axes, v: V) -> V {
    [dot(a[0], v), dot(a[1], v), dot(a[2], v)]
}

pub(crate) fn vessel_frame(b: &mut BodyView<'_>, bow_minus_z: bool) -> bool {
    if bow_minus_z {
        let c = std::f32::consts::FRAC_1_SQRT_2;
        let [x, y, z, w] = b.rotation;
        b.rotation = [(x - z) * c, (w + y) * c, (x + z) * c, (w - y) * c];
        b.inertia.swap(0, 2);
        if matches!(b.shape, Shape::Box { .. } | Shape::Mesh { .. }) {
            b.dimensions.swap(0, 2);
        }
    }
    bow_minus_z
}

pub(crate) struct Hull {
    pub custom: bool,
    pub columns: [[f32; 4]; N],
    pub heights: [f32; N],
    pub area: f32,
    pub density: f32,
    pub drag: V,
    pub lift: [f32; 2],
    pub damping: f32,
    pub friction: f32,
    pub spin: f32,
    pub ballast: f32,
    pub wake: f32,
}

impl Hull {
    fn from_component(b: &BodyView<'_>, cfg: &HullComponent) -> Self {
        let [length, height, beam] = b.dimensions;
        let mut columns = cfg.columns;
        let mut heights = cfg.heights;
        let mut ballast = cfg.ballast;
        let custom = columns.iter().any(|c| c[3] >= MIN_AREA);
        if !custom && !geometry::is_poly(b.shape) {
            let widths = [0.66, 0.80, 0.91, 0.83, 0.64, 0.34];
            let depths = [0.60, 0.84, 0.95, 0.94, 0.76, 0.49];
            for i in 0..6 {
                let x = (i as f32 / 3.0 - 5.0 / 6.0 + 0.088545226) * length;
                let y = -height * depths[i];
                let z = beam * widths[i];
                let area = length * z / 3.0;
                columns[i * 2] = [x, y, -z * 0.57735026, area];
                columns[i * 2 + 1] = [x, y, z * 0.57735026, area];
                heights[i * 2] = height - y;
                heights[i * 2 + 1] = height - y;
            }
        }
        if ballast < 0.0 {
            ballast = if custom || geometry::is_poly(b.shape) {
                0.0
            } else {
                0.52 * height
            };
        }
        let mut area = 0.0;
        for i in 0..N {
            if columns[i][3] >= MIN_AREA {
                area += columns[i][3];
            }
            if heights[i] == 0.0 {
                heights[i] = 2.0 * height;
            }
        }
        Self {
            custom,
            columns,
            heights,
            area,
            ballast,
            density: cfg.density,
            drag: cfg.drag,
            lift: cfg.lift,
            damping: cfg.damping,
            friction: cfg.friction,
            spin: cfg.spin,
            wake: cfg.wake,
        }
    }
}

fn compliance(force: V, r: V, mass: f32, inertia: V) -> f32 {
    let t = cross(r, force);
    dot(force, force) / mass
        + t[0] * t[0] / inertia[0]
        + t[1] * t[1] / inertia[1]
        + t[2] * t[2] / inertia[2]
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resistance(
    h: &Hull,
    b: &BodyView<'_>,
    frame: &StepFrame,
    r: V,
    relative: V,
    normal: V,
    area: f32,
    wet: f32,
    heave: f32,
    principal: Option<&Axes>,
) -> (V, V) {
    let [length, _, beam] = b.dimensions;
    let fraction = area / h.area;
    let mass = b.mass * fraction;
    let volume = area * wet;
    let contact = (wet * h.area * h.density / b.mass).min(1.0);
    let projected = [
        volume / (2.0 * length.max(1e-5)),
        area * contact,
        volume / (2.0 * beam.max(1e-5)),
    ];
    let mut d = mul(normal, -heave * contact * fraction * dot(normal, relative));
    for j in 0..3 {
        let speed = relative[j];
        let c = 0.5 * h.density * projected[j] * h.drag[j] * speed.abs();
        d[j] -= (c + mass * h.friction * contact) * speed;
    }
    let mut lift = [0.0; 3];
    let u = relative[0];
    for j in 1..3 {
        let v = relative[j];
        let speed = sqrt_f32(u * u + v * v);
        if speed > 1e-5 {
            let k = h.density * projected[j] * h.lift[j - 1] * u * v / speed;
            lift[0] += k * v;
            lift[j] -= k * u;
        }
    }
    let in_principal = |v| {
        if let Some(basis) = principal {
            local_vec(basis, v)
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
        let scale = (-dot(d, relative) / jump).clamp(0.0, 1.0);
        d = mul(d, scale);
        lift = mul(lift, scale);
    }
    (d, lift)
}

fn action_scale(v: V) -> f32 {
    let peak = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if peak > 99_999_000.0 {
        99_999_000.0 / peak
    } else {
        1.0
    }
}

pub(crate) enum DiagSink<'a> {
    Hull(&'a mut HullDiagnostics),
    Piece(&'a mut PieceDiagnostics),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn solve_body(
    b: &mut BodyView<'_>,
    minus_z: bool,
    mut h: Hull,
    piece_mode: Option<u32>,
    bounds: &mut geometry::Bounds,
    frame: &StepFrame,
    sink: &mut DiagSink<'_>,
    receiving: &mut impl FnMut(u64, V, [f32; 2]) -> u32,
    sample: &mut impl FnMut(u32, f32, f32) -> Sample,
) -> (f32, Option<Wrench>) {
    let vessel = matches!(sink, DiagSink::Hull(_));
    let a = axes(b.rotation);
    let plane = match piece_mode {
        Some(piece::COLUMN) => geometry::measure(b, false, true, &a, &mut h, bounds, receiving, sample),
        Some(status) => geometry::Plane {
            status,
            ..Default::default()
        },
        None => geometry::measure(b, minus_z, false, &a, &mut h, bounds, receiving, sample),
    };
    if let DiagSink::Hull(diag) = sink
        && geometry::is_poly(b.shape)
    {
        diag.contact_frame = *bounds;
    }
    let clipped = matches!(plane.status, geometry::CLIPPED | piece::COLUMN);
    let pivot = bounds[2];
    let pivot_world = world_vec(&a, pivot);
    let dynamic = b.kind == BodyKind::Dynamic;
    let gravity = (-frame.gravity[1] * b.gravity_scale).max(0.0);
    let heave = 2.0 * h.damping * sqrt_f32(h.density * gravity * h.area * b.mass);
    let mut load = [0.0; N];
    let mut volume = 0.0;
    let mut capacity = 0.0;
    let mut center = [0.0; 3];
    let mut buoyancy = [0.0; 3];
    let mut drag = [0.0; 3];
    let mut lift = [0.0; 3];
    let mut moment = [0.0; 3];
    let mut waterplane = plane.second;
    let vertical = local_vec(&a, [0.0, 1.0, 0.0]);
    let mut points = [[0.0; 3]; N];
    let mut reach = [0.0_f32; 2];
    for (i, [x, keel, z, area]) in h.columns.into_iter().enumerate() {
        if area < MIN_AREA {
            continue;
        }
        let offset = world_vec(&a, [x, keel + 0.5 * h.heights[i], z]);
        points[i] = add(b.translation, offset);
        reach[0] = reach[0].max(offset[0].abs());
        reach[1] = reach[1].max(offset[2].abs());
    }
    let mask = if clipped {
        plane.mask
    } else if dynamic {
        receiving(b.owner, b.translation, reach)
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
        let slope = dot(a[1], normal);
        let depth = (level - point[1]) * normal[1];
        let wet = if clipped {
            height
        } else {
            (0.5 * height + depth / slope.abs().max(1e-5)).clamp(0.0, height)
        };
        if wet < 1e-10 {
            continue;
        }
        let y = if slope >= 0.0 {
            keel + 0.5 * wet
        } else {
            keel + height - 0.5 * wet
        };
        let local_point = [x, y, z];
        let r = sub(local_point, pivot);
        let offset = world_vec(&a, local_point);
        let lever = sub(offset, pivot_world);
        let dv = area * wet;
        volume += dv;
        center = add(center, mul(offset, dv));
        if !dynamic {
            continue;
        }
        if wet < height {
            let waterline = if slope >= 0.0 {
                keel + wet
            } else {
                keel + height - wet
            };
            let tangent = cross(sub([x, waterline, z], pivot), vertical);
            for j in 0..3 {
                waterplane[j] += area * tangent[j] * tangent[j];
            }
        }
        load[i] = dv * h.density * gravity;
        buoyancy[1] += load[i];
        let velocity = add(b.velocity, cross(b.angular_velocity, lever));
        let (d, l) = resistance(
            &h,
            b,
            frame,
            r,
            local_vec(&a, sub(velocity, fluid)),
            local_vec(&a, normal),
            area,
            wet,
            heave,
            None,
        );
        let d = world_vec(&a, d);
        let l = world_vec(&a, l);
        drag = add(drag, d);
        lift = add(lift, l);
        moment = add(moment, cross(lever, add(d, l)));
    }
    if clipped {
        capacity = plane.capacity;
    }
    let _ = vessel;
    finish(
        b,
        frame,
        sink,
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn finish(
    b: &BodyView<'_>,
    frame: &StepFrame,
    sink: &mut DiagSink<'_>,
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
) -> (f32, Option<Wrench>) {
    let dynamic = b.kind == BodyKind::Dynamic;
    let gravity = (-frame.gravity[1] * b.gravity_scale).max(0.0);
    let weight = b.mass * gravity;
    let immersion = if capacity > 0.0 {
        volume / capacity
    } else {
        0.0
    };
    let arm = if volume > 0.0 {
        mul(center, 1.0 / volume)
    } else {
        [0.0; 3]
    };
    center = add(b.translation, arm);
    let mut wrench = None;
    if dynamic && volume > 0.0 {
        if buoyancy[1] > weight {
            let stiffness = h.density * gravity * h.area * frame.dt * frame.dt / b.mass;
            let factor = (0.125 / stiffness).min(1.0);
            let limited = (weight + (buoyancy[1] - weight) * factor).min(weight * 12.0);
            let scale = limited / buoyancy[1];
            for force in &mut load {
                *force *= scale;
            }
            buoyancy[1] = limited;
        }
        moment = add(moment, cross(sub(arm, pivot_world), buoyancy));
        let support = (h.density * volume / b.mass).min(1.0);
        moment = add(moment, cross(a[1], [0.0, h.ballast * weight * support, 0.0]));
        let mut torque = local_vec(&a, moment);
        let angular = local_vec(&a, b.angular_velocity);
        let rate = h.spin * support;
        for i in 0..3 {
            let stiffness =
                h.density * gravity * waterplane[i] * frame.dt * frame.dt / b.inertia[i];
            let implicit = (stiffness - 0.1).max(0.0);
            let damping = rate * frame.dt + implicit;
            let limit = b.inertia[i] * 0.2 / frame.dt;
            let capped = (torque[i] / (1.0 + damping)).clamp(-limit, limit);
            torque[i] =
                capped - b.inertia[i] * angular[i] * damping / ((1.0 + damping) * frame.dt);
        }
        moment = world_vec(&a, torque);
        let resultant = add(buoyancy, add(drag, lift));
        let scale = action_scale(resultant);
        if scale < 1.0 {
            for force in &mut load {
                *force *= scale;
            }
            buoyancy = mul(buoyancy, scale);
            drag = mul(drag, scale);
            lift = mul(lift, scale);
        }
        moment = mul(moment, scale.min(action_scale(moment)));
        wrench = Some(Wrench {
            force: mul(resultant, scale),
            torque: moment,
        });
    }
    match sink {
        DiagSink::Hull(d) => {
            d.geometry = plane.status;
            d.capacity = capacity;
            d.section_area = plane.area;
            d.displacement = volume;
            d.center = center;
            d.immersion = immersion;
            d.load = load;
            d.buoyancy = buoyancy;
            d.drag_force = drag;
            d.lift_force = lift;
            d.moment = moment;
        }
        DiagSink::Piece(d) => {
            d.geometry = plane.status;
            d.capacity = capacity;
            d.section_area = plane.area;
            d.displacement = volume;
            d.center = center;
            d.buoyancy = buoyancy;
            d.drag_force = drag;
            d.moment = moment;
        }
    }
    (emission(immersion, h.wake), wrench)
}

#[inline]
pub(crate) fn emission(fraction: f32, gain: f32) -> f32 {
    gain * (4.0 * fraction * (1.0 - fraction)).max(0.0)
}

/// Pre-physics step: solves up to 4 active `Hull` vessels and up to 40 `Piece` bodies,
/// applying resulting forces & torques directly into `physics`.
#[allow(clippy::too_many_arguments)]
pub fn step(
    frame: &StepFrame,
    physics: &mut Physics,
    hulls: &mut BTreeMap<String, HullEntry>,
    pieces: &mut BTreeMap<String, PieceEntry>,
    piece_parts: &BTreeMap<String, PiecePartsComponent>,
    mut receiving: impl FnMut(u64, V, [f32; 2]) -> u32,
    mut sample: impl FnMut(u32, f32, f32) -> Sample,
) -> Result<(Packet, [Option<String>; MAX_HULLS]), String> {
    if hulls.len() > MAX_HULLS {
        return Err(format!("ocean supports at most {MAX_HULLS} Hull entities"));
    }
    let mut packet = [[0.0; 4]; 1 + MAX_HULLS * 4];
    let mut active_owners: [Option<String>; MAX_HULLS] = Default::default();
    let mut wrenches: Vec<(String, Wrench)> = Vec::new();
    let mut n = 0usize;

    for (id, entry) in hulls.iter_mut() {
        let Some(mut b) = BodyView::from_physics(id, physics) else {
            continue;
        };
        if !b.enabled || !matches!(b.kind, BodyKind::Dynamic | BodyKind::Kinematic) {
            continue;
        }
        let minus_z = vessel_frame(&mut b, entry.config.bow_minus_z);
        let h = Hull::from_component(&b, &entry.config);
        let mut bounds = geometry::Bounds::default();
        let mut sink = DiagSink::Hull(&mut entry.diag);
        let (gain, wrench) = solve_body(
            &mut b,
            minus_z,
            h,
            None,
            &mut bounds,
            frame,
            &mut sink,
            &mut receiving,
            &mut sample,
        );
        if let Some(w) = wrench {
            wrenches.push((id.clone(), w));
        }
        let [length, height, beam] = b.dimensions;
        let a = axes(b.rotation);
        let [front, up, _] = a;
        if geometry::is_poly(b.shape) {
            let arm = world_vec(&a, sub(bounds[0], bounds[2]));
            b.translation = add(b.translation, world_vec(&a, bounds[0]));
            b.velocity = add(b.velocity, cross(b.angular_velocity, arm));
        }
        let [x, y, z] = b.translation;
        let [u, v, w] = b.velocity;
        let i = 1 + n * 4;
        packet[i] = [x, y, z, length];
        packet[i + 1] = [u, v, w, beam];
        packet[i + 2] = [front[0], front[1], front[2], height];
        packet[i + 3] = [up[0], up[1], up[2], gain];
        active_owners[n] = Some(id.clone());
        n += 1;
        packet[0][0] = n as f32;
        if n == MAX_HULLS {
            break;
        }
    }

    piece::solve_pieces(
        frame,
        physics,
        hulls,
        pieces,
        piece_parts,
        &mut wrenches,
        &mut receiving,
        &mut sample,
    )?;

    for (id, w) in wrenches {
        let _ = physics.apply(&id, BodyAction::Force(w.force));
        let _ = physics.apply(&id, BodyAction::Torque(w.torque));
    }

    Ok((packet, active_owners))
}

/// Post-physics refresh: updates hull packet poses/velocities from committed `physics` poses
/// while keeping pre-physics immersion wake emission strength.
pub fn refresh(
    packet: &mut Packet,
    physics: &Physics,
    hulls: &BTreeMap<String, HullEntry>,
) -> ([u64; MAX_HULLS], [Option<String>; MAX_HULLS]) {
    *packet = [[0.0; 4]; 1 + MAX_HULLS * 4];
    let mut keys = [0u64; MAX_HULLS];
    let mut owners: [Option<String>; MAX_HULLS] = Default::default();
    let mut n = 0usize;

    for (id, entry) in hulls.iter() {
        let Some(mut b) = BodyView::from_physics(id, physics) else {
            continue;
        };
        if !b.enabled || !matches!(b.kind, BodyKind::Dynamic | BodyKind::Kinematic) {
            continue;
        }
        let _ = vessel_frame(&mut b, entry.config.bow_minus_z);
        let mut bounds = geometry::Bounds::default();
        if geometry::is_poly(b.shape) {
            bounds = entry.diag.contact_frame;
            b.dimensions = bounds[1];
        }
        let gain = emission(entry.diag.immersion, entry.config.wake);
        let [length, height, beam] = b.dimensions;
        let a = axes(b.rotation);
        let [front, up, _] = a;
        if geometry::is_poly(b.shape) {
            let arm = world_vec(&a, sub(bounds[0], bounds[2]));
            b.translation = add(b.translation, world_vec(&a, bounds[0]));
            b.velocity = add(b.velocity, cross(b.angular_velocity, arm));
        }
        let [x, y, z] = b.translation;
        let [u, v, w] = b.velocity;
        let i = 1 + n * 4;
        packet[i] = [x, y, z, length];
        packet[i + 1] = [u, v, w, beam];
        packet[i + 2] = [front[0], front[1], front[2], height];
        packet[i + 3] = [up[0], up[1], up[2], gain];
        keys[n] = b.owner;
        owners[n] = Some(id.clone());
        n += 1;
        packet[0][0] = n as f32;
        if n == MAX_HULLS {
            break;
        }
    }

    (keys, owners)
}
