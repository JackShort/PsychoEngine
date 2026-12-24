//! Hydrostatics and current drag. Use the match clock at both ends of
//! every split substep, including the first tick after a level transition.
//! Sample displaced volume and its first moment to recover righting torque.
use super::*;
use crate::plugin::services::{WaterField, WaterSurfaceSample};

/// Weighted impulses per unit mass. Accumulate each component first so
/// swapping the order of the two sides of a hull cannot integrate time twice.
struct Forces {
    lift: f64,
    drag: f64,
    flow: V,
    moment: V,
    arm: V,
    resistance: Mat,
}
impl Default for Forces {
    fn default() -> Self {
        Self {
            lift: 0.,
            drag: 0.,
            flow: V::ZERO,
            moment: V::ZERO,
            arm: V::ZERO,
            resistance: Mat::ZERO,
        }
    }
}
impl Forces {
    fn add(
        &mut self,
        s: &WaterSurfaceSample,
        weight: f64,
        offset: V,
        gravity: V,
        buoyancy: f64,
    ) {
        if weight <= 0. {
            return;
        }
        let lift = weight * f64::from(s.density) * buoyancy;
        let drag = weight * f64::from(s.drag);
        let flow = s.velocity.as_dvec3() * drag;
        self.lift += lift;
        self.drag += drag;
        self.flow += flow;
        self.arm += offset * drag;
        self.moment += offset.cross(flow - gravity * lift);
        // The point velocity is v + angular_velocity × offset. Treat the
        // angular drag implicitly for stability on thin, light hulls.
        let projection = Mat::from_cols(offset * offset.x, offset * offset.y, offset * offset.z);
        self.resistance += (Mat::IDENTITY * offset.length_squared() - projection) * drag;
    }
}
type DeckPose<'a> = &'a dyn Fn(&str) -> Option<(glam::Vec3, glam::Quat)>;

struct Vessel<'a, 'b> {
    body: &'a Rigid<'b>,
    terrain: &'a Terrain,
    /// The hull floats in a room below the ground, which does not cover it.
    below: bool,
    water: &'a dyn WaterField,
    deck_pose: DeckPose<'a>,
    gravity: V,
    time: f32,
    saw_waterfall: bool,
    forces: Forces,
}
impl<'a, 'b> Vessel<'a, 'b> {
    fn waterline(&mut self, offset: V) -> Result<Option<WaterSurfaceSample>> {
        let p = (self.body.origin() + offset).as_vec3();
        let Some(mut s) = self.water.sample_for_body(
            p,
            self.time,
            Some(self.body.id),
            Some(self.deck_pose),
        ) else {
            return Ok(None);
        };
        if s.is_waterfall {
            self.saw_waterfall = true;
            return Ok(None);
        }
        let n = crate::plugin::services::validate_water_sample(&s)?;
        s.normal = n;
        if !self.below && self.terrain.ground(p.x, p.z).is_some_and(|h| h >= s.height) {
            return Ok(None);
        }
        Ok(Some(s))
    }
    fn contribute(&mut self, s: &WaterSurfaceSample, weight: f64, offset: V) {
        if weight > 0.
            && !self.water.is_clipped(
                (self.body.origin() + offset).as_vec3(),
                Some(self.body.id),
                Some(self.deck_pose),
            )
        {
            self.forces.add(
                s,
                weight,
                offset - self.body.q * vec(self.body.body.center_of_mass),
                self.gravity,
                f64::from(self.body.body.buoyancy),
            );
        }
    }
    fn sphere(&mut self, r: f64) -> Result<()> {
        let Some(s) = self.waterline(V::ZERO)? else {
            return Ok(());
        };
        let n = s.normal.as_dvec3();
        let d = ((f64::from(s.height) - self.body.origin().y) * n.y).clamp(-r, r);
        let f = (d + r) / (2. * r);
        // Closed form for a spherical cap below the tangent plane.
        let volume = f * f * (3. - 2. * f);
        let center = -0.75 * (r - d) * (r - d) / (2. * r - d);
        self.contribute(&s, volume, center * n);
        Ok(())
    }
    fn column(&mut self, offset: V, extent: V, weight: f64) -> Result<()> {
        let Some(s) = self.waterline(offset)? else {
            return Ok(());
        };
        let n = s.normal.as_dvec3();
        let d = (f64::from(s.height) - self.body.origin().y - offset.y) * n.y;
        let projection = extent.dot(n);
        let fraction = (0.5 + 0.5 * d / projection.abs().max(1e-10)).clamp(0., 1.);
        let center = offset - extent * (projection.signum() * (1. - fraction));
        self.contribute(&s, weight * fraction, center);
        Ok(())
    }
    fn hull(&mut self, h: V) -> Result<()> {
        let basis = Mat::from_quat(self.body.q);
        let up = basis.row(1).abs().max_position();
        let axes = [basis.x_axis * h.x, basis.y_axis * h.y, basis.z_axis * h.z];
        let u = axes[(up + 1) % 3];
        let v = axes[(up + 2) % 3];
        const G: f64 = 0.7745966692414834; // sqrt(3 / 5)
        const N: [(f64, f64); 3] = [(-G, 5. / 18.), (0., 8. / 18.), (G, 5. / 18.)];
        for (x, wx) in N {
            for (y, wy) in N {
                self.column(u * x + v * y, axes[up], wx * wy)?
            }
        }
        Ok(())
    }
    /// Area and centroid of the wet circular segment at a capsule station.
    fn section(&mut self, axis: V, offset: V, r: f64, weight: f64) -> Result<()> {
        let Some(s) = self.waterline(offset)? else {
            return Ok(());
        };
        let n = s.normal.as_dvec3();
        let radial = n - axis * axis.dot(n);
        let d = (f64::from(s.height) - self.body.origin().y - offset.y) * n.y;
        let t = (d / (r * radial.length()).max(1e-10)).clamp(-1., 1.);
        if t <= -1. {
            return Ok(());
        }
        if t >= 1. {
            self.contribute(&s, weight, offset);
            return Ok(());
        }
        let c = (1. - t * t).sqrt();
        let area = glam::dvec2(-t, c).to_angle() + t * c;
        let center = (2. * r * c * c * c / (3. * area.max(1e-12))).min(r);
        self.contribute(
            &s,
            weight * area / std::f64::consts::PI,
            offset - radial.normalize_or_zero() * center,
        );
        Ok(())
    }
    fn capsule(&mut self, r: f64, h: f64) -> Result<()> {
        if h < 1e-7 {
            self.sphere(r)?;
            return Ok(());
        }
        let q = self.body.q;
        let axis = q * V::Y;
        if axis.y.abs() > 0.75 {
            // A vertical stack of disks would alias an almost horizontal
            // surface. Integrate columns through the end caps instead.
            let span = r * (2_f64 / 3.).sqrt();
            let extent = h + r / 3_f64.sqrt();
            let weight = (h + r) + 3. * extent;
            self.column(V::ZERO, axis * (h + r), (h + r) / weight)?;
            for lateral in [V::X, -V::X, V::Z, -V::Z] {
                self.column(q * lateral * span, axis * extent, 0.75 * extent / weight)?
            }
        } else {
            let volume = 2. * h + 4. * r / 3.; // divided by pi * r²
            for (t, w) in [
                (-0.7745966692414834, 5. / 9.),
                (0., 8. / 9.),
                (0.7745966692414834, 5. / 9.),
            ] {
                self.section(axis, axis * (t * h), r, w * h / volume)?;
            }
            for t in [0.5 - 0.5 / 3_f64.sqrt(), 0.5 + 0.5 / 3_f64.sqrt()] {
                let radial = 1. - t * t;
                for sign in [-1., 1.] {
                    self.section(
                        axis,
                        axis * ((h + t * r) * sign),
                        r * radial.sqrt(),
                        0.5 * radial * r / volume,
                    )?
                }
            }
        }
        Ok(())
    }
}
impl Rigid<'_> {
    pub(super) fn water_kick(
        &mut self,
        gravity: V,
        terrain: &Terrain,
        field: &dyn WaterField,
        deck_pose: DeckPose<'_>,
        seconds: f32,
        dt: f64,
    ) -> Result<()> {
        let gravity = gravity * f64::from(self.body.gravity_scale);
        let mut vessel = Vessel {
            body: self,
            terrain,
            below: geometry::surface::under(self.collider(), terrain),
            water: field,
            deck_pose,
            gravity,
            time: seconds,
            saw_waterfall: false,
            forces: Forces::default(),
        };
        match self.body.shape {
            Shape::Sphere { radius } => vessel.sphere(radius.into())?,
            Shape::Box { half_extents } => vessel.hull(vec(half_extents))?,
            Shape::Capsule {
                radius,
                half_height,
            } => vessel.capsule(radius.into(), half_height.into())?,
            Shape::Convex { .. }
            | Shape::Compound { .. }
            | Shape::Cylinder { .. }
            | Shape::Cone { .. } => {
                let group = self.body.hull().unwrap();
                for h in group.leaves() {
                    let offset = self.q * h.centroid();
                    if let Some(s) = vessel.waterline(offset)? {
                        let n = s.normal.as_dvec3();
                        let d = n.dot(offset)
                            + (f64::from(s.height) - self.origin().y - offset.y) * n.y;
                        let (weight, center) = h.submerged(self.q.conjugate() * n, d);
                        vessel.contribute(&s, weight * (h.volume() / group.volume()), self.q * center);
                    }
                }
            }
            Shape::Mesh { .. } => {} // never dynamic
        }
        let saw_waterfall = vessel.saw_waterfall;
        let mut water = vessel.forces;
        let origin = self.origin().as_vec3();
        let fall = if let Some(s) = field.waterfall(origin, Some(self.id), Some(deck_pose)) {
            if field
                .sample_for_body(origin, seconds, Some(self.id), Some(deck_pose))
                .is_some_and(|q| q.is_waterfall)
            {
                Some(s)
            } else {
                None
            }
        } else if saw_waterfall {
            field
                .sample_for_body(origin, seconds, Some(self.id), Some(deck_pose))
                .filter(|q| q.is_waterfall)
        } else {
            None
        };
        if let Some(s) = fall {
            crate::plugin::services::validate_water_sample(&s)?;
            // A falling curtain imparts momentum but displaces no standing water.
            water.add(&s, 1., -(self.q * vec(self.body.center_of_mass)), gravity, 0.);
        }
        // Waves come and go under a body that lies on something, but one that only
        // hangs on joints follows them. As long as its lift stays the same, the
        // joints hold it, also against more than its weight.
        let held = (!self.sleeping || self.hangs) && self.sleeps_on(water.lift);
        if self.sleeping {
            if (held || water.lift <= 1.00001)
                && water.flow.length_squared() < 0.0001
                && water.moment.length_squared() < 0.0001
            {
                return Ok(());
            }
            self.wake();
        }
        let accel = gravity * (1. - water.lift) + self.force * self.mass_inv + water.flow
            - self.w.cross(water.arm);
        self.v =
            (self.v + dt * accel) / (1. + dt * (f64::from(self.body.linear_damping) + water.drag));
        if self.moments != V::ZERO {
            let torque = self.torque + (water.moment - water.arm.cross(self.v)) / self.mass_inv;
            let scale = 1. + dt * (f64::from(self.body.angular_damping) + 0.4 * water.drag);
            let resistance =
                Mat::IDENTITY * scale + self.inverse * water.resistance * (dt / self.mass_inv);
            self.w = resistance.inverse() * (self.w + self.inverse * torque * dt);
        }
        self.check()
    }
}
