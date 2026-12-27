//! Fixed GPU addresses for the joints of breakable scenery. A large block
//! can have hundreds of pieces. Once they lie still the shader can keep
//! reading the same pair of matrices until the simulation changes them.
//! No extra GPU storage is needed. placement_counts_for already counted
//! each placed part, even when it does not show.

use super::{Form, Joint, Mat4, Root};

/// One address per permanent broken part, never reassigned to another actor.
pub(super) struct Slot {
    at: usize,
    /// Some only if BOTH poses in the buffer match this version.
    pub(super) still: Option<u64>,
}

/// The moving crowd grows from zero. Reserve the opposite end for fixed
/// scenery. Guests and streamed cells follow the usual per-picture path.
#[derive(Default)]
pub(super) struct Scenery {
    start: Option<usize>,
    writes: Vec<(usize, usize)>,
    data: Vec<Joint>,
}

impl Scenery {
    pub(super) fn reserve(
        &mut self,
        roots: &mut [Root],
        models: &super::Catalog,
        capacity: usize,
    ) -> Result<(), String> {
        let mut end = capacity;
        for part in roots
            .iter_mut()
            .flat_map(|r| &mut r.parts)
            .filter(|p| p.form == Some(Form::Broken))
        {
            let count = models.models[part.slot].rig.joint_count();
            if count > 0 {
                end = end
                    .checked_sub(count)
                    .ok_or("broken parts exceed joint capacity")?;
                part.debris = Some(Slot {
                    at: end,
                    still: None,
                });
            }
        }
        self.start = Some(end);
        Ok(())
    }

    pub(super) fn clear(&mut self) {
        self.writes.clear();
        self.data.clear();
    }

    pub(super) fn changed(
        &mut self,
        slot: &mut Slot,
        version: u64,
        pose: &[Mat4],
        previous: &[Mat4],
        reset: bool,
    ) -> usize {
        let at = slot.at;
        // The first settled picture after a change needs another upload:
        // the previous matrices may still contain motion. If the piece was
        // culled during a change the old version also cannot be reused.
        let still = reset.then_some(version);
        if still.is_some() && slot.still == still {
            return at;
        }
        slot.still = still;
        let old = if reset { pose } else { previous };
        debug_assert_eq!(pose.len(), old.len());
        self.writes.push((at, pose.len()));
        self.data.extend(
            pose.iter()
                .zip(old)
                .map(|(&current, &previous)| Joint { current, previous }),
        );
        at
    }

    pub(super) fn count(&self) -> usize {
        self.data.len()
    }

    pub(super) fn send(&self, low: usize, mut write: impl FnMut(usize, &[Joint])) {
        debug_assert!(self.start.is_none_or(|start| low <= start));
        let mut first = 0;
        for &(at, n) in &self.writes {
            write(at, &self.data[first..first + n]);
            first += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_poses_survive_a_cull_a_new_break_and_a_reset() {
        let a = Mat4::from_translation(super::super::Vec3::X);
        let b = Mat4::from_translation(super::super::Vec3::Y);
        let mut dirty = Scenery::default();
        let mut slot = Slot {
            at: 17,
            still: None,
        };
        let mut gpu = [Mat4::ZERO; 2];
        for (v, pose, prev, reset, uploads) in [
            (1, a, b, true, 1),
            (1, a, a, true, 0),
            (3, b, a, false, 1),
            (3, b, b, true, 1),
            (3, b, b, true, 0),
            (4, a, b, false, 1),
            (5, b, a, false, 1),
            (5, b, a, true, 1),
            (5, b, b, true, 0),
            (1, a, b, true, 1),
        ] {
            dirty.clear();
            assert_eq!(dirty.changed(&mut slot, v, &[pose], &[prev], reset), 17);
            assert_eq!(dirty.count(), uploads);
            dirty.send(12, |i, rows| {
                assert_eq!(i, 17);
                gpu = [rows[0].current, rows[0].previous];
            });
            assert_eq!(gpu, [pose, if reset { pose } else { prev }]);
        }
    }
}
