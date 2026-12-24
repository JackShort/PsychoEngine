//! A tagged solid has exactly one authoritative transform. Neighbor copies
//! participate in ordinary casts, contacts and the navigation bake, but own
//! no controller, mutable gameplay state or render object.
use super::*;
use std::collections::BTreeSet;

impl Shape {
    /// Rotated shape extents relative to the authored pivot, in metres.
    /// The cell directory asks only once per source, before any mesh BVH is
    /// allocated. Compute mesh bounds from referenced vertices, ignoring
    /// unused positions in imported buffers.
    pub(crate) fn cell_extents(&self, rotation: [f32; 4]) -> Result<[[f64; 3]; 2]> {
        self.validate()?;
        check_transform([0.; 3], rotation)?;
        let q = quat(unit(rotation));
        if let Shape::Mesh {
            vertices,
            triangles,
        } = self
        {
            let (mut min, mut max) = (V::splat(f64::INFINITY), V::splat(f64::NEG_INFINITY));
            for i in triangles.iter().flatten() {
                let p = q * vec(vertices[*i as usize]);
                min = min.min(p);
                max = max.max(p);
            }
            Ok([min.to_array(), max.to_array()])
        } else {
            let bounds = geometry::Collider {
                shape: self,
                tree: None,
                hull: None,
                p: V::ZERO,
                q,
            }
            .bounds();
            Ok([bounds.min.to_array(), bounds.max.to_array()])
        }
    }
}

impl Physics {
    pub fn cell_owner(&self, id: &str) -> Option<&str> {
        self.0.cell_owners.get(id).map(String::as_str)
    }
    pub(crate) fn bind_cell(&mut self, id: &str, owner: &str) -> Result<()> {
        self.validate_cell(id, owner)?;
        self.0.aside().cell_owners.insert(id.into(), owner.into());
        Ok(())
    }
    pub(super) fn validate_cell(&self, id: &str, owner: &str) -> Result<()> {
        if !valid_id(owner)
            || self.0.config.plane.is_some()
            || !self.0.bodies.get(id).is_some_and(|e| {
                e.body.kind == BodyKind::Static
                    && !e.body.sensor
                    && e.body.enabled
                    && e.pose.enabled
            })
        {
            return Err(format!(
                "{id}: cell collision requires an enabled static solid in 3D with a valid owner"
            ));
        }
        Ok(())
    }

    /// Transfer the grounding fact and contact phase only when a physical
    /// surface is present on both sides in the same world pose. A placement,
    /// restart, distant jump or differing support starts a fresh manifold.
    pub(crate) fn inherit_cell_contacts(
        &mut self,
        old: &Self,
        carried: &BTreeSet<&str>,
        rebase: impl Fn([f32; 3]) -> Result<[f32; 3]>,
    ) -> Result<()> {
        let state = &mut *self.0;
        let mut common = BTreeSet::new();
        for (id, owner) in &state.cell_owners {
            if old.cell_owner(id) != Some(owner.as_str()) {
                continue;
            }
            let source = &old.0.bodies[id];
            let next = &state.bodies[id];
            let center = rebase(source.pose.translation)?;
            if source.body != next.body
                || source.pose.rotation != next.pose.rotation
                || center
                    .iter()
                    .zip(next.pose.translation)
                    .any(|(a, b)| (a - b).abs() > 0.001)
            {
                return Err(format!(
                    "cell collision on {id} disagrees across the boundary"
                ));
            }
            common.insert(id.as_str());
        }
        // A controller's report is an input to the next gameplay tick. Keep
        // the complete report if every hit still denotes the same surface.
        // Sleep, in contrast, also depends on the rest of the contact island.
        // Let affected stacks and constrained bodies settle in the new scene.
        let mut changed = BTreeSet::new();
        for link in old.0.config.joints.iter().chain(&state.config.joints) {
            changed.insert(link.a.as_str());
            changed.insert(link.b.as_str());
        }
        for c in old.events() {
            if !c.sensor && c.phase != ContactPhase::End {
                for (id, other) in [(&c.a, &c.b), (&c.b, &c.a)] {
                    if !common.contains(other.as_str()) {
                        changed.insert(id.as_str());
                    }
                }
            }
        }
        for &id in carried {
            let (Some(source), Some(after)) = (old.0.bodies.get(id), state.bodies.get_mut(id))
            else {
                continue;
            };
            let before = &source.pose;
            if !before
                .support
                .as_deref()
                .is_some_and(|s| common.contains(s))
            {
                continue;
            }
            after.pose.grounded = before.grounded;
            after.pose.support = before.support.clone();
            if let Some(motion) = &before.movement
                && motion
                    .hits
                    .iter()
                    .all(|hit| common.contains(hit.id.as_str()))
            {
                let mut movement = motion.clone();
                movement.translation = after.pose.translation;
                for hit in &mut movement.hits {
                    hit.point = rebase(hit.point)?.map(zero);
                }
                after.pose.movement = Some(movement);
            }
            if source.body.kind == BodyKind::Dynamic
                && source.body == after.body
                && old.0.config.effective_gravity() == state.config.effective_gravity()
                && !changed.contains(id)
            {
                after.pose.sleeping = before.sleeping;
                after.quiet = source.quiet;
                after.lift = source.lift;
            }
        }
        let pair = |a: &str, b: &str| carried.contains(a) && common.contains(b);
        for contact in old.events() {
            if contact.phase == ContactPhase::End {
                continue;
            }
            if pair(&contact.a, &contact.b) || pair(&contact.b, &contact.a) {
                let mut contact = contact.clone();
                contact.point = rebase(contact.point)?.map(zero);
                state.events.push(contact);
            }
        }
        for manifold in old.0.contact_impulses.iter() {
            if pair(&manifold.a, &manifold.b) || pair(&manifold.b, &manifold.a) {
                let mut manifold = manifold.clone();
                if manifold.b == GROUND_ID {
                    for pt in &mut manifold.points {
                        pt.local_b = rebase(pt.local_b)?.map(zero);
                    }
                }
                state.contact_impulses.push(manifold);
            }
        }
        state.callbacks_consumed = old.0.callbacks_consumed && !state.events.is_empty();
        self.validate()
    }
}
