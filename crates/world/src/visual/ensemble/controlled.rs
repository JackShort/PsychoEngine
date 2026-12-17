//! ACT1 stores rigid transforms that take bind-space positions to world.
//! Bring each pivot back into the parent's frame for local reads and control.
//! Skinning continues to receive the original palette convention.
use super::solver::{Pose, REST, contacts::Step};
use super::*;
use crate::visual::{evaluator::Local, joints::Blend};

fn pivot(rig: &Animation, pose: &Pose, index: usize) -> Mat4 {
    pose[16 + index] * Mat4::from_translation(rig.rest(index))
}
fn parent(root: Mat4, rig: &Animation, pose: &Pose, links: &[usize], index: usize) -> Mat4 {
    if index == 0 {
        root
    } else {
        pivot(rig, pose, links[index])
    }
}
fn local(m: Mat4) -> Option<Local> {
    let d = m.determinant();
    if !d.is_finite() || d.abs() < 1.0e-18 {
        return None;
    }
    let (s, r, t) = m.to_scale_rotation_translation();
    if !s.is_finite() || !r.is_finite() || !t.is_finite() || r.length_squared() < 1.0e-8 {
        return None;
    }
    Some(Local {
        translation: t.to_array(),
        rotation: r.normalize().to_array(),
        scale: s.to_array(),
    })
}

pub(super) fn apply(rig: &Animation, root: Mat4, pose: &mut Pose, layer: Blend<'_>, after: bool) {
    let mask = layer.retained_mask(after);
    if mask == 0 {
        return;
    }
    let links = if rig.info.kind == "human" {
        &HUMAN_LINKS[..]
    } else {
        &HORSE_LINKS[..]
    };
    let mut locals = [Local::default(); PALETTE];
    for i in 0..links.len() {
        if mask & (1 << i) == 0 {
            continue;
        }
        let matrix = parent(root, rig, pose, links, i).inverse() * pivot(rig, pose, i);
        let Some(v) = local(matrix) else {
            pose[16] = Mat4::NAN;
            return;
        };
        locals[i] = v;
    }
    let raw = locals;
    if !layer.apply(&mut locals[..links.len()], after) {
        return;
    }
    let mut changes = [None; PALETTE];
    for i in 0..links.len() {
        if locals[i] != raw[i] {
            let incoming = pose[16 + i];
            let corrected = parent(root, rig, pose, links, i)
                * locals[i].matrix()
                * Mat4::from_translation(-rig.rest(i));
            changes[i] = Some(corrected * incoming.inverse());
            pose[16 + i] = corrected;
        } else if i != 0
            && let Some(delta) = changes[links[i]]
        {
            // Apply the ancestor's affine delta exactly. This preserves any
            // shear inherited by an unedited descendant.
            changes[i] = Some(delta);
            pose[16 + i] = delta * pose[16 + i];
        }
    }
}

fn anchor(rig: &Animation, slot: usize) -> (usize, Vec3) {
    if rig.info.kind == "horse" {
        let joint = 12 + 5 * slot;
        let hoof = rig.rest(joint);
        (
            joint,
            vec3(hoof.x, if slot < 2 { -0.0048 } else { -0.0038 }, hoof.z),
        )
    } else {
        let joint = [18, 19, 22, 23][slot];
        (joint, rig.rest(joint))
    }
}

impl Drive {
    fn anchors(&self, rig: &Animation) -> Option<Pose> {
        let supports = self.supports?;
        let mut last = REST;
        for (i, prior) in supports.into_iter().enumerate() {
            let (joint, patch) = anchor(rig, i);
            last[16 + joint] = Mat4::from_translation(Vec3::from_array(prior) - patch);
        }
        Some(last)
    }
    /// Four world anchors are sufficient to resume the core contact solve.
    /// Store only those, independently of camera frequency or display tier.
    pub(crate) fn contacts(&self, rig: &Animation, pose: &Pose) -> world::Result<[[f32; 3]; 4]> {
        let mut out = [[0.; 3]; 4];
        for (i, p) in out.iter_mut().enumerate() {
            let (joint, patch) = anchor(rig, i);
            let target = pose[16 + joint].transform_point3(patch);
            if !target.is_finite() {
                return Err("nonfinite ACT1 contact anchor".into());
            }
            *p = target.to_array();
        }
        Ok(out)
    }

    /// Advance the persistent contact points even when no reads occurred.
    /// This projection never creates a new palette cache entry.
    pub(crate) fn advance_contacts(
        &self,
        t: &world::Terrain,
        rig: &Animation,
    ) -> world::Result<[[f32; 3]; 4]> {
        let anchors = self.anchors(rig);
        let step = anchors.as_ref().map(|previous| Step {
            previous,
            dt: 1. / world::HZ as f32,
        });
        let mut projected = REST;
        solver::project_supports(t, rig, self, step, &mut projected);
        self.contacts(rig, &projected)
    }
    pub fn mount(&self, t: &world::Terrain, rig: Option<&Animation>, layer: Blend<'_>) -> Pose {
        let base = self.origin();
        let mut pose = solver::horsemotion(t, base, &self.motion, self.seconds, self.seed);
        if let Some(rig) = rig {
            let anchors = self.anchors(rig);
            let step = anchors.as_ref().map(|previous| Step {
                previous,
                dt: 1. / world::HZ as f32,
            });
            solver::courser(
                t,
                rig,
                &mut pose,
                base,
                &self.motion,
                self.seconds,
                self.seed,
                step,
                true,
                layer,
            );
        }
        pose
    }
    pub fn person(
        &self,
        t: &world::Terrain,
        rig: Option<&Animation>,
        layer: Blend<'_>,
        mount: Option<&Pose>,
    ) -> Pose {
        let base = self.origin();
        let mut pose = solver::bodymotion(
            t,
            base,
            &self.motion,
            self.seconds,
            self.seed,
            self.gesture,
            mount,
        );
        if let Some(rig) = rig {
            let anchors = if self.ride { None } else { self.anchors(rig) };
            let step = anchors.as_ref().map(|previous| Step {
                previous,
                dt: 1. / world::HZ as f32,
            });
            solver::retarget(
                t,
                rig,
                &mut pose,
                base,
                &self.motion,
                self.seconds,
                self.seed,
                self.gesture,
                self.ride,
                step,
                layer,
            );
        }
        pose
    }

    pub(crate) fn record(
        &self,
        rig: &Animation,
        pose: &Pose,
        index: usize,
    ) -> world::Result<(Mat4, Local)> {
        let links = rig.info.parents()?;
        let raw = parent(self.root(), rig, pose, links, index).inverse() * pivot(rig, pose, index);
        let local = local(raw).ok_or("degenerate fixed actor local pose")?;
        let matrix =
            (self.retirement() * pose[16 + index]) * Mat4::from_translation(rig.rest(index));
        if !matrix.is_finite() {
            return Err("nonfinite fixed actor pose".into());
        }
        Ok((matrix, local))
    }

    /// Only the retained pivot range is exposed by the simulation ABI.
    /// Render-only helper joints stay on the ordinary player path.
    pub(crate) fn late(&self, rig: &Animation, pose: &mut Pose, layer: Blend<'_>) {
        let root = pose[16];
        apply(rig, self.root(), pose, layer, true);
        if rig.info.kind == "horse" && root != pose[16] {
            pose[0] = pose[16] * tr(0., MOUNT, 0.);
        }
    }
}
