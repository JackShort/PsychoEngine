//! Mass and center are independent of the body's transform origin. Resolve a
//! set of retained solids in stable slot order and publish a single edit.
use crate::{
    Body, N, key,
    math::*,
    parts::PARTS,
    psy,
    signals::{self, GROUND},
};

pub const MASS: u32 = key("Mass");
fn get<T: psy::Words + Default>(id: u32, k: u32) -> T {
    signals::get(id, MASS, k)
}
fn set<T: psy::Words>(id: u32, k: u32, x: T) {
    signals::set(id, MASS, k, &x)
}
fn point(row: Q) -> V {
    [row[1], row[2], row[3]]
}
pub fn world(b: &Body, local: V) -> V {
    add(b.translation, Axes::of(b.rotation).world(local))
}
fn close(x: f32, y: f32) -> bool {
    (x - y).abs() <= 2e-5 * (1. + x.abs().max(y.abs()))
}
fn same(a: V, b: V) -> bool {
    (0..3).all(|i| close(a[i], b[i]))
}

/// Host poses use single precision. At a distant origin permit a few ulps,
/// while keeping the velocity and angular checks independent of that origin.
fn same_origin(a: V, b: V) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() <= 2e-5 + 3. * f32::EPSILON * a[i].abs().max(b[i].abs()))
}

fn spin_energy(b: &Body, frame: &psy::MassFrame) -> f64 {
    let w =
        Axes::of(frame.inertia_orientation).local(Axes::of(b.rotation).local(b.angular_velocity));
    let mut value = 0.;
    for (i, x) in w.into_iter().enumerate() {
        let rate = x as f64;
        value += 0.5 * frame.inertia[i] as f64 * rate * rate;
    }
    value
}
fn drift_energy(mass: f32, relative: V) -> f64 {
    let v = relative.map(f64::from);
    0.5 * mass as f64 * (v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
}
/// Body-space tensor. Offset calculations run in double precision so that
/// successive detachments do not subtract rounded principal moments.
#[derive(Clone, Copy)]
struct Tensor {
    diag: [f64; 3],
    off: [f64; 3],
}
impl Tensor {
    fn empty() -> Self {
        Self {
            diag: [0.; 3],
            off: [0.; 3],
        }
    }
    fn add(&mut self, solid: Q, principal: V, off: V, center: [f64; 3]) {
        let p = point(solid);
        for i in 0..3 {
            let j = (i + 1) % 3;
            let k = (i + 2) % 3;
            let x = p[j] as f64 - center[j];
            let y = p[k] as f64 - center[k];
            self.diag[i] += principal[i] as f64 + solid[0] as f64 * (x * x + y * y);
            self.off[i] += off[i] as f64 - solid[0] as f64 * x * y;
        }
    }
    fn project(moments: V, axes: Axes) -> Self {
        let mut t = Self::empty();
        for i in 0..3 {
            for k in 0..3 {
                let m = moments[k] as f64;
                let axis = axes.0[k].map(f64::from);
                t.diag[i] += m * axis[i] * axis[i];
                t.off[i] += m * axis[(i + 1) % 3] * axis[(i + 2) % 3];
            }
        }
        t
    }
    fn matches(&self, other: &Self) -> bool {
        let scale = self.diag.into_iter().fold(0f64, f64::max);
        let tolerance = 8e-6 * scale + 1e-12;
        (0..3).all(|i| {
            (other.diag[i] - self.diag[i]).abs() <= tolerance
                && (other.off[i] - self.off[i]).abs() <= tolerance
        })
    }
}
struct Assembly {
    slots: [u32; N],
    solids: [Q; N],
    moments: [V; N],
    products: [V; N],
    count: usize,
    base: Q,
    nominal: V,
    fixed: V,
}
impl Assembly {
    fn read(id: u32) -> Self {
        Self {
            slots: get(id, key("slots")),
            solids: get(id, key("solids")),
            moments: get(id, key("moments")),
            products: get(id, key("products")),
            count: get::<u32>(id, key("count")) as usize,
            base: get(id, key("base")),
            nominal: get(id, key("inertia")),
            fixed: get(id, key("fixedProducts")),
        }
    }
    fn aggregate(&self, mask: u32) -> Result<(f32, V, Tensor), i32> {
        let mut mass = self.base[0] as f64;
        let mut center = point(self.base).map(|x| mass * x as f64);
        for i in 0..self.count {
            if mask & (1 << self.slots[i]) == 0 {
                continue;
            }
            let solid = self.solids[i];
            let kg = solid[0] as f64;
            mass += kg;
            for k in 0..3 {
                center[k] += solid[1 + k] as f64 * kg;
            }
        }
        if self.base[0] < 0.001 || !(0.001..=1e6).contains(&mass) {
            return Err(45);
        }
        center = center.map(|x| x / mass);
        let mut tensor = Tensor::empty();
        tensor.add(self.base, self.nominal, self.fixed, center);
        for i in 0..self.count {
            if mask & (1 << self.slots[i]) != 0 {
                tensor.add(self.solids[i], self.moments[i], self.products[i], center);
            }
        }
        Ok((mass as f32, center.map(|x| x as f32), tensor))
    }
    fn released_frame(&self, i: usize, parent: &Body, child: &Body) -> Result<f64, i32> {
        let frame = psy::mass_frame(child.id).ok_or(46)?;
        if !same(frame.center_of_mass, [0.; 3]) || !close(frame.mass, self.solids[i][0]) {
            return Err(46);
        }
        let destination = Axes::of(parent.rotation);
        let child_space = Axes::of(child.rotation);
        let principal = Axes::of(frame.inertia_orientation);
        let axes = Axes(principal.0.map(|v| destination.local(child_space.world(v))));
        let desired = Tensor {
            diag: self.moments[i].map(f64::from),
            off: self.products[i].map(f64::from),
        };
        if !desired.matches(&Tensor::project(frame.inertia, axes)) {
            return Err(46);
        }
        Ok(spin_energy(child, &frame)
            + drift_energy(frame.mass, sub(child.velocity, parent.velocity)))
    }
}
/// Reconcile the enabled mask and replacement bodies as one transaction.
/// The host preserves the existing velocity field, including the spin. The
/// child starts with the point velocity of its own center. No reaction impulse
/// is appropriate for a purely passive separation.
pub fn prepare(b: &mut Body, tick: u32) -> Result<psy::MassFrame, i32> {
    let id = b.id;
    let Some(previous) = psy::mass_frame(id) else {
        return Err(40);
    };
    if !signals::has(id, MASS, key("count")) {
        return Ok(previous);
    }
    let flags = signals::get::<u32>(id, PARTS, key("active"))
        | (signals::get::<u32>(id, GROUND, key("active")) << N);
    let first = get::<u32>(id, key("updated")) == 0;
    let old = if first {
        u32::MAX
    } else {
        get::<u32>(id, key("mask"))
    };
    if !first && old == flags {
        return Ok(previous);
    }
    let assembly = Assembly::read(id);
    let free = get::<[u32; N]>(id, key("free"));
    let axes = Axes::of(b.rotation);
    let mut departing_j = 0.;
    let mut release = false;
    let mut attached = false;
    for i in 0..assembly.count {
        let slot = assembly.slots[i];
        let solid = assembly.solids[i];
        if solid[0] < 0.001
            || free[i] == 0
            || free[i] == id
            || free[..i].contains(&free[i])
            || assembly.slots[..i].contains(&slot)
        {
            return Err(41);
        }
        let bit = 1 << slot;
        if !first && (old ^ flags) & bit == 0 {
            continue;
        }
        let Some(child) = psy::body(free[i]) else {
            return Err(42);
        };
        let live = child.flags & psy::ENABLED != 0;
        if (flags & bit == 0) != live || child.kind != psy::DYNAMIC || !close(child.mass, solid[0])
        {
            return Err(43);
        }
        if live {
            let mount = world(b, point(solid));
            let v = add(
                b.velocity,
                cross(
                    b.angular_velocity,
                    axes.world(sub(point(solid), previous.center_of_mass)),
                ),
            );
            if !same_origin(child.translation, mount)
                || !same(child.velocity, v)
                || !same(child.angular_velocity, b.angular_velocity)
            {
                return Err(44);
            }
            departing_j += assembly.released_frame(i, b, &child)?;
            release = true;
        } else if !first {
            attached = true;
        }
    }
    if release && attached {
        return Err(47);
    }
    let previous_tensor = Tensor::project(previous.inertia, Axes::of(previous.inertia_orientation));
    if release {
        let (mass, center, expected) = assembly.aggregate(old)?;
        if !close(previous.mass, mass)
            || !same(previous.center_of_mass, center)
            || !expected.matches(&previous_tensor)
        {
            return Err(46);
        }
    }
    let (mass, center, tensor) = assembly.aggregate(flags)?;
    let update = release
        || attached
        || !close(previous.mass, mass)
        || !same(previous.center_of_mass, center)
        || !tensor.matches(&previous_tensor);
    let frame = if update {
        let (principal, q) = crate::principal::axes(tensor.diag, tensor.off).ok_or(48)?;
        let props = psy::MassFrame {
            mass,
            center_of_mass: center,
            flags: 0,
            inertia: principal.map(|x| x as f32),
            inertia_orientation: q.map(|x| x as f32),
        };
        if !tensor.matches(&Tensor::project(
            props.inertia,
            Axes::of(props.inertia_orientation),
        )) {
            return Err(48);
        }
        let shift = cross(
            b.angular_velocity,
            axes.world(sub(center, previous.center_of_mass)),
        );
        if release {
            // Evaluate the separated system in the incoming mass-center frame.
            // A large shared translation must never hide an accidental energy gain.
            let before = spin_energy(b, &previous);
            let after = departing_j + spin_energy(b, &props) + drift_energy(props.mass, shift);
            let delta = after - before;
            let limit = 1e-4 + 1e-3 * before;
            if !delta.is_finite() || delta.abs() > limit {
                return Err(49);
            }
            set(
                id,
                key("handoffEnergy"),
                [before as f32, after as f32, delta as f32, limit as f32],
            );
            set(id, key("handoffTick"), tick);
        }
        psy::set_mass_frame(id, props);
        b.mass = mass;
        // Body keeps its established diagonal-in-body-axes convention.
        b.inertia = tensor.diag.map(|x| x as f32);
        b.velocity = add(b.velocity, shift);
        props
    } else {
        previous
    };
    let c = frame.center_of_mass;
    set(id, key("updated"), tick);
    set(id, key("mask"), flags);
    set(id, key("current"), [frame.mass, c[0], c[1], c[2]]);
    set(id, key("currentInertia"), b.inertia);
    set(id, key("currentPrincipal"), frame.inertia);
    set(id, key("currentOrientation"), frame.inertia_orientation);
    Ok(frame)
}
