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
    /// Remove one body.
    pub(crate) fn remove(&mut self, id: &str) -> Result<()> {
        self.remove_many(&BTreeSet::from([id.to_owned()]))
    }
    /// Remove a batch of bodies in a single pass over events and remaining
    /// bodies. Joints may not name a streamed body, so the remaining
    /// configuration stays valid.
    pub(crate) fn remove_many(&mut self, ids: &BTreeSet<String>) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let jointed = self.0.config.joints.iter().flat_map(|j| [&j.a, &j.b]).find(|id| ids.contains(*id));
        if let Some(id) = jointed {
            return Err(format!("{id}: a jointed body cannot leave a streamed region"));
        }
        if let Some(id) = ids.iter().find(|id| !self.0.bodies.contains_key(*id)) {
            return Err(format!("unknown streamed body {id}"));
        }
        self.0.remove(ids);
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
        for c in self.0.events.iter_mut() {
            add(&mut c.point, delta)
        }
        for m in self.0.contact_impulses.iter_mut() {
            if m.b == GROUND_ID {
                for p in &mut m.points {
                    add(&mut p.local_b, delta);
                }
            }
        }
        self.0.broad.shift_origin(vec(delta));
        Ok(())
    }
}
