//! Optional suspension and tyre forces. Each wheel is a sphere cast and a
//! damped spring, evaluated against the same static, kinematic and dynamic
//! collision layers as other queries. Chassis and contacted dynamic surface
//! receive equal and opposite forces at the contact point.
use super::geometry::Collider;
use super::motion::{rotation_delta, transform_tensor};
use super::query::ScanTime;
use super::*;

pub const MAX_WHEELS: usize = 64;
const WHEEL_PARALLEL_THRESHOLD: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Wheel {
    /// Suspension endpoint in the local frame of the chassis.
    pub mount: [f32; 3],
    pub axis: [f32; 3],
    pub forward: [f32; 3],
    pub radius: f32,
    pub rest_length: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub friction: f32,
    /// Signed driving force and nonnegative maximum braking force, in N.
    pub drive: f32,
    pub brake: f32,
}
impl Default for Wheel {
    fn default() -> Self {
        Self {
            mount: [0.; 3],
            axis: [0., -1., 0.],
            forward: [0., 0., -1.],
            radius: 0.3,
            rest_length: 0.35,
            stiffness: 30000.,
            damping: 3500.,
            friction: 1.,
            drive: 0.,
            brake: 0.,
        }
    }
}
impl Wheel {
    pub fn validate(&self) -> Result<()> {
        let (axis, forward) = (vec(self.axis), vec(self.forward));
        if !bounded(self.mount, 100.)
            || !bounded(self.axis, 1.)
            || !bounded(self.forward, 1.)
            || (axis.length_squared() - 1.).abs() > 0.001
            || (forward.length_squared() - 1.).abs() > 0.001
            || axis.dot(forward).abs() > 0.001
            || !(0.01..=10.).contains(&self.radius)
            || !(0.01..=10.).contains(&self.rest_length)
            || !(0.0..=1.0e7).contains(&self.stiffness)
            || !(0.0..=1.0e6).contains(&self.damping)
            || !(0.0..=8.).contains(&self.friction)
            || !(-1.0e6..=1.0e6).contains(&self.drive)
            || !(0.0..=1.0e6).contains(&self.brake)
        {
            return Err("Wheel needs perpendicular unit vectors, valid spring dimensions, damping, grip and drive forces".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WheelContact {
    pub hit: Option<Hit>,
    pub center: [f32; 3],
    pub compression: f32,
    pub forward_speed: f32,
    pub lateral_speed: f32,
    pub force: [f32; 3],
}
impl WheelContact {
    pub(super) fn valid(&self) -> bool {
        self.hit.as_ref().is_none_or(Hit::valid)
            && bounded(self.center, 2. * MAX_POSITION)
            && (0.0..=20.).contains(&self.compression)
            && self.forward_speed.is_finite()
            && self.lateral_speed.is_finite()
            && bounded(self.force, MAX_FORCE)
    }
}

#[derive(Default)]
pub(super) struct WheelPlan {
    pub contacts: BTreeMap<String, Vec<WheelContact>>,
    pub forces: BTreeMap<String, (V, V)>,
}
impl WheelPlan {
    fn apply(&mut self, id: &str, e: &Entry, point: V, force: V) {
        if e.body.kind != BodyKind::Dynamic {
            return;
        }
        let entry = self.forces.entry(id.to_owned()).or_default();
        entry.0 += force;
        if !e.body.lock_rotation {
            entry.1 += (point - e.center()).cross(force);
        }
    }
}

fn velocity(e: &Entry, p: V) -> V {
    let (v, w) = if let Some((t, q)) = e.target {
        let hz = f64::from(crate::HZ);
        (
            (vec(t) - vec(e.pose.translation)) * hz,
            rotation_delta(quat(e.pose.rotation), quat(q)) * hz,
        )
    } else {
        (vec(e.pose.velocity), vec(e.pose.angular_velocity))
    };
    v + w.cross(p - e.center())
}

fn inverse_mass(e: &Entry, p: V, axis: V) -> f64 {
    if e.body.kind != BodyKind::Dynamic {
        return 0.;
    }
    let mut inv = 1. / f64::from(e.body.mass);
    if !e.body.lock_rotation {
        let lever = (p - e.center()).cross(axis);
        inv += lever.dot(transform_tensor(
            e.body.principal_rotation(quat(e.pose.rotation)),
            e.body.moments().recip(),
            lever,
        ));
    }
    inv
}

impl Physics {
    /// Sample a set of wheels on one chassis without applying the resulting
    /// forces. Submitting them as actions uses this same batch before stepping.
    pub fn wheel_contacts(
        &self,
        terrain: &Terrain,
        id: &str,
        wheels: &[Wheel],
    ) -> Result<Vec<WheelContact>> {
        self.wheel_contacts_at(terrain, id, wheels, ScanTime::Current)
    }
    fn wheel_contacts_at(
        &self,
        terrain: &Terrain,
        id: &str,
        wheels: &[Wheel],
        time: ScanTime<'_>,
    ) -> Result<Vec<WheelContact>> {
        let entry = self
            .0
            .bodies
            .get(id)
            .ok_or_else(|| format!("Unknown chassis {id}"))?;
        let body = &entry.body;
        if body.kind != BodyKind::Dynamic
            || body.sensor
            || !entry.pose.enabled
            || wheels.len() > MAX_WHEELS
        {
            return Err(format!(
                "Wheel contacts require a solid dynamic chassis and at most {MAX_WHEELS} wheels"
            ));
        }
        let q = quat(entry.pose.rotation);
        let filter = QueryFilter {
            layer: body.layer,
            mask: body.mask,
            ignore: Some(id.into()),
            sensors: false,
            terrain: body.terrain,
            limit: 1,
            hit_regions: false,
        };
        let mut contacts = Vec::with_capacity(wheels.len());
        for wheel in wheels {
            wheel.validate()?;
            let p = vec(entry.pose.translation) + q * vec(wheel.mount);
            let axis = (q * vec(wheel.axis)).normalize();
            let d = axis * f64::from(wheel.rest_length);
            let shape = Shape::Sphere {
                radius: wheel.radius,
            };
            let origin = Collider {
                shape: &shape,
                tree: None,
                hull: None,
                p,
                q,
            };
            let hit = self
                .scan(terrain, origin, d, &filter, time, |h| {
                    vec(h.normal).dot(axis) < -0.15
                })?
                .into_iter()
                .next();
            let mut c = WheelContact {
                hit,
                center: arr(p + d),
                compression: 0.,
                forward_speed: 0.,
                lateral_speed: 0.,
                force: [0.; 3],
            };
            if let Some(h) = &c.hit {
                let point = vec(h.point);
                let n = vec(h.normal).normalize();
                let surface = self.0.bodies.get(&h.id);
                let relative =
                    velocity(entry, point) - surface.map_or(V::ZERO, |e| velocity(e, point));
                let direction = q * vec(wheel.forward);
                let forward = (direction - n * direction.dot(n)).normalize();
                let lateral = forward.cross(n);
                c.center = arr(p + axis * f64::from(h.distance));
                c.forward_speed = zero(relative.dot(forward) as f32);
                c.lateral_speed = zero(relative.dot(lateral) as f32);
                c.compression = (wheel.rest_length - h.distance + h.penetration)
                    .clamp(0., wheel.rest_length + wheel.radius);
                let spring = f64::from(wheel.stiffness) * f64::from(c.compression);
                let damper = f64::from(wheel.damping) * relative.dot(n);
                let normal = (spring - damper).max(0.);
                let material = surface.map_or(self.config().terrain_friction, |e| e.body.friction);
                let grip = normal * (f64::from(material) * f64::from(wheel.friction)).sqrt();
                // Each wheel gets one share of the impulse needed to cancel
                // slip. This bounds the response on light chassis.
                let resist = |t: V| {
                    let inverse = inverse_mass(entry, point, t)
                        + surface.map_or(0., |e| inverse_mass(e, point, t));
                    -relative.dot(t) * f64::from(crate::HZ) / (inverse * wheels.len() as f64)
                };
                let brake = f64::from(wheel.brake);
                let drive = f64::from(wheel.drive) + resist(forward).clamp(-brake, brake);
                let tyre = forward * drive + lateral * resist(lateral);
                c.force = arr(n * normal + tyre.clamp_length_max(grip));
            }
            if !c.valid() {
                return Err(format!("Invalid wheel force on {id}"));
            }
            contacts.push(c);
        }
        Ok(contacts)
    }
    /// The forces of the wheels on `entries`. They can act on any body.
    pub(super) fn wheels(&self, terrain: &Terrain, entries: &[(&String, &Entry)]) -> Result<WheelPlan> {
        let mut plan = WheelPlan::default();
        let wheeled: Vec<(&String, &Entry)> =
            entries.iter().copied().filter(|(_, e)| e.pose.enabled && !e.wheels.is_empty()).collect();
        if wheeled.is_empty() {
            return Ok(plan);
        }
        let index = (wheeled.len() >= 2 && self.len() >= 32).then(|| self.query_index());
        let index_ref = index.as_ref();
        let all_contacts = if wheeled.len() >= WHEEL_PARALLEL_THRESHOLD
            && crate::parallel::configured_threads() > 1
        {
            crate::parallel::par_try_map_indexed(
                &wheeled,
                WHEEL_PARALLEL_THRESHOLD,
                |_, &(id, e)| {
                    let time = index_ref.map_or(ScanTime::Current, ScanTime::Indexed);
                    self.wheel_contacts_at(terrain, id, &e.wheels, time)
                },
            )?
        } else {
            let time = index_ref.map_or(ScanTime::Current, ScanTime::Indexed);
            wheeled
                .iter()
                .map(|&(id, e)| self.wheel_contacts_at(terrain, id, &e.wheels, time))
                .collect::<Result<Vec<_>>>()?
        };
        for ((id, e), contacts) in wheeled.into_iter().zip(all_contacts) {
            for wheel in &contacts {
                if let Some(h) = &wheel.hit {
                    let p = vec(h.point);
                    let f = vec(wheel.force);
                    plan.apply(id, e, p, f);
                    if let Some(other) = self.0.bodies.get(&h.id) {
                        plan.apply(&h.id, other, p, -f);
                    }
                }
            }
            plan.contacts.insert(id.clone(), contacts);
        }
        for (id, (f, t)) in &plan.forces {
            if !bounded(arr(*f), MAX_FORCE) || !bounded(arr(*t), MAX_FORCE) {
                return Err(format!("Wheel forces exceed body limits on {id}"));
            }
        }
        Ok(plan)
    }
}
