//! Membership and frame changes for streamed worlds. A released body leaves
//! the solver together with every pending contact that names it. A shifted
//! frame moves each stored point by the same metre offset, so relative
//! geometry, velocities and contact phases are unchanged.
use super::*;
use std::collections::BTreeSet;

fn add(p: &mut [f32; 3], d: [f32; 3]) {
    for i in 0..3 {
        p[i] = zero(p[i] + d[i])
    }
}
fn hit(h: &mut Hit, d: [f32; 3]) {
    add(&mut h.point, d)
}

impl Physics {
    /// Remove one body. Joints may not name a streamed body, so the
    /// remaining configuration stays valid.
    #[allow(dead_code)]
    pub(crate) fn remove(&mut self, id: &str) -> Result<()> {
        if self.0.config.joints.iter().any(|j| j.a == id || j.b == id) {
            return Err(format!("{id}: a jointed body cannot leave a streamed region"));
        }
        self.0.bodies.remove(id).ok_or_else(|| format!("unknown streamed body {id}"))?;
        self.0.cell_owners.remove(id);
        self.0.events.retain(|c| c.a != id && c.b != id);
        self.0.contact_impulses.retain(|m| m.a != id && m.b != id);
        for entry in self.0.bodies.values_mut() {
            let pose = &mut entry.pose;
            if pose.support.as_deref() == Some(id) {
                pose.support = None;
                pose.grounded = false;
            }
            if pose.frame.as_deref() == Some(id) {
                pose.frame = None;
            }
            if let Some(m) = &mut pose.movement {
                m.hits.retain(|h| h.id != id);
                if m.support.as_deref() == Some(id) {
                    m.support = None;
                    m.grounded = false;
                }
            }
            for w in &mut pose.wheels {
                if w.hit.as_ref().is_some_and(|h| h.id == id) {
                    w.hit = None
                }
            }
        }
        self.0.broad.invalidate();
        self.0.step_cache.invalidate_all();
        Ok(())
    }
    /// Remove a batch of bodies in a single pass over events and remaining bodies.
    /// Produces bit-identical state to calling `remove` on each ID.
    pub(crate) fn remove_many(&mut self, ids: &BTreeSet<String>) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        for j in &self.0.config.joints {
            if ids.contains(&j.a) {
                return Err(format!("{}: a jointed body cannot leave a streamed region", j.a));
            }
            if ids.contains(&j.b) {
                return Err(format!("{}: a jointed body cannot leave a streamed region", j.b));
            }
        }
        for id in ids {
            self.0
                .bodies
                .remove(id)
                .ok_or_else(|| format!("unknown streamed body {id}"))?;
            self.0.cell_owners.remove(id);
        }
        self.0
            .events
            .retain(|c| !ids.contains(&c.a) && !ids.contains(&c.b));
        self.0
            .contact_impulses
            .retain(|m| !ids.contains(&m.a) && !ids.contains(&m.b));
        for entry in self.0.bodies.values_mut() {
            let pose = &mut entry.pose;
            if pose.support.as_ref().is_some_and(|s| ids.contains(s)) {
                pose.support = None;
                pose.grounded = false;
            }
            if let Some(m) = &mut pose.movement {
                m.hits.retain(|h| !ids.contains(&h.id));
                if m.support.as_ref().is_some_and(|s| ids.contains(s)) {
                    m.support = None;
                    m.grounded = false;
                }
            }
            for w in &mut pose.wheels {
                if w.hit.as_ref().is_some_and(|h| ids.contains(&h.id)) {
                    w.hit = None;
                }
            }
        }
        self.0.broad.invalidate();
        self.0.step_cache.invalidate_all();
        Ok(())
    }
    /// Express every stored point in a frame whose origin moved by `-delta`.
    pub(crate) fn shift(&mut self, delta: [f32; 3]) -> Result<()> {
        if !delta.iter().all(|v| v.is_finite()) {
            return Err("invalid frame shift".into());
        }
        for entry in self.0.bodies.values_mut() {
            add(&mut entry.pose.translation, delta);
            if let Some((t, _)) = &mut entry.target {
                add(t, delta)
            }
            if let Some(m) = &mut entry.pose.movement {
                add(&mut m.translation, delta);
                m.hits.iter_mut().for_each(|h| hit(h, delta));
            }
            for w in &mut entry.pose.wheels {
                add(&mut w.center, delta);
                if let Some(h) = &mut w.hit {
                    hit(h, delta)
                }
            }
        }
        for c in &mut self.0.events {
            add(&mut c.point, delta)
        }
        for m in &mut self.0.contact_impulses {
            if m.b == GROUND_ID {
                for p in &mut m.points {
                    add(&mut p.local_b, delta);
                }
            }
        }
        self.0.broad.shift_origin(vec(delta));
        self.0.step_cache.on_shift();
        Ok(())
    }
}
