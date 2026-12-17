//! Pose-space contact correction. Physics already supplied stable world
//! anchors. The solver can move the animated pelvis but never the actor.
use super::*;
use crate::visual::{Ik, Locomotion, Plant};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Footprint {
    pub node: String,
    pub support: String,
    pub since: u32,
    pub contact: bool,
    pub weight: f32,
    pub solved: bool,
    pub normal: [f32; 3],
    pub anchor: [f32; 3],
    pub raw_sole: [f32; 3],
    pub raw_local: [f32; 3],
    pub world_sole: [f32; 3],
    pub local: [f32; 3],
    pub error: f32,
    pub angle: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toe: Option<ToeContact>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToeContact {
    pub node: usize,
    pub weight: f32,
    pub raw_angle: f32,
    pub angle: f32,
}

fn sole(m: Mat4, p: &Plant) -> Vec3 {
    m.transform_point3(p.foot.sole.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_editable_toe_can_hold_pitch_without_dropping_twist() {
        let mut rig = Rig::default();
        rig.nodes.push(Node {
            name: "ankle".into(),
            ..Default::default()
        });
        let child = |name: &str| Node {
            name: name.into(),
            parent: Some(0),
            ..Default::default()
        };
        rig.nodes.push(child("mixamorig:LeftToeBase"));
        rig.nodes.push(child("ToeEnd"));
        assert_eq!(rig.toe_node(0, None), Some(1));
        rig.nodes.push(child("ball_l"));
        assert_eq!(rig.toe_node(0, None), None);
        assert_eq!(rig.toe_node(0, Some("ball_l")), Some(3));
        assert_eq!(rig.toe_node(0, Some("ankle")), None);
        let p: Plant = serde_json::from_value(serde_json::json!({
            "foot":{"node":"ankle","root":"hip","joint":"knee","toe":"ball_l","height":0.09,
                "up":[0,1,0],"sole":[0,-0.09,0],"forward":[0,0,1]},
            "support":"plane","contact":true,"since":11,"weight":1.0,"origin":[0,0,0],
            "rotation":[0,0,0,1],"normal":[0,1,0],"anchor":[0,0,0],"target":[0,0.09,0],
            "raw":[0,0,0],"local":[0,0,0],"rawDrift":0,"bend":[0,0,1]
        }))
        .unwrap();
        let mut pose = Pose::default();
        let yaw = Quat::from_rotation_y(0.3);
        let q = yaw * Quat::from_rotation_x(0.35);
        for weight in [0., 0.5, 1.] {
            rig.sample(&[], None, 0., false, &mut pose);
            pose.local[3].rotation = q.to_array();
            rig.compose(&mut pose, 3);
            let row = rig
                .plant_toe(&mut pose, 0, &p, weight, Mat4::IDENTITY)
                .unwrap();
            let toe = pose.world[3];
            assert!(toe.transform_vector3(Vec3::X).distance(yaw * Vec3::X) < 1e-5);
            assert!((row.raw_angle - 0.35).abs() < 1e-5);
            let pitch = toe
                .transform_vector3(Vec3::Y)
                .z
                .hypot(toe.transform_vector3(Vec3::Y).x);
            assert!((pitch - (0.35 * (1. - weight)).sin()).abs() < 1e-5);
            assert_eq!(pose.world[0], Mat4::IDENTITY)
        }
    }
}

impl Rig {
    // One explicit joint or one unambiguous articulated ball of the foot.
    // End markers, fixed matrices and multi-digit rigs are left alone unless
    // the profile names an editable child. Avoid allocating normalized names
    // in this per-pose path.
    fn toe_node(&self, ankle: usize, explicit: Option<&str>) -> Option<usize> {
        let valid =
            |i: usize| self.nodes[i].parent == Some(ankle) && self.nodes[i].matrix.is_none();
        if let Some(name) = explicit {
            return self.node_index(name).filter(|&i| valid(i));
        }
        let mut toes = (ankle + 1..self.nodes.len()).filter(|&i| {
            if !valid(i) {
                return false;
            }
            let name = self.nodes[i].name.as_bytes();
            let has = |key: &[u8]| name.windows(key.len()).any(|s| s.eq_ignore_ascii_case(key));
            (has(b"toe") || has(b"ball")) && !has(b"end") && !has(b"tip")
        });
        let i = toes.next()?;
        toes.next().is_none().then_some(i)
    }

    // A second hinge can carry the shoe through the support after the ankle
    // is already planted. Align its bind up vector with the corrected sole.
    // The shortest swing preserves authored twist. Limiting the swing keeps
    // atypical rest orientations bounded, and toe-off returns to the clip.
    fn plant_toe(
        &self,
        out: &mut Pose,
        ankle: usize,
        p: &Plant,
        strength: f32,
        model: Mat4,
    ) -> Option<ToeContact> {
        let i = self.toe_node(ankle, p.foot.toe.as_deref())?;
        let local = self.nodes[i].rest.matrix().inverse();
        let axis = local.transform_vector3(p.foot.up.into()).try_normalize()?;
        let normal = Vec3::from_array(p.normal);
        let up = (model * out.world[i])
            .transform_vector3(axis)
            .try_normalize()?;
        let raw_angle = angle_from_dot(up.dot(normal));
        let weight = p.weight * strength;
        if weight > 0. {
            let target = out.world[i].w_axis.truncate()
                + out.world[ankle].transform_vector3(p.foot.up.into());
            if !self.aim(out, i, axis, target, weight, 0.65) {
                return None;
            }
        }
        Some(ToeContact {
            node: i,
            weight,
            raw_angle,
            angle: raw_angle,
        })
    }
    /// Smallest world-vertical drop that brings both targets within reach.
    /// Measure lengths in rig space, including any source-unit conversion.
    fn pelvis_drop(&self, out: &Pose, gait: &Locomotion, inverse: Mat4) -> f32 {
        let vertical = inverse.transform_vector3(Vec3::Y);
        let units = vertical.length();
        if !(units > 1e-12 && units.is_finite()) {
            return 0.;
        }
        let axis = vertical / units;
        let mut drop = 0f32;
        for p in &gait.feet {
            let node = |key: &str| self.node_index(key).map(|i| out.world[i].w_axis.truncate());
            let (Some(a), Some(b), Some(c)) =
                (node(&p.foot.root), node(&p.foot.joint), node(&p.foot.node))
            else {
                continue;
            };
            let radius = 0.998 * (a.distance(b) + b.distance(c));
            let v = a - inverse.transform_point3(p.target.into());
            let h = axis.dot(v);
            let lateral = (v - axis * h).length_squared();
            let required = (h - (radius * radius - lateral).max(0.).sqrt()) / units;
            drop = drop.max(required.min(gait.request.max_drop) * p.weight);
        }
        drop
    }

    pub(super) fn plant(
        &self,
        out: &mut Pose,
        gait: &Locomotion,
        model: Mat4,
        stats: &mut PoseStats,
    ) {
        if gait.feet.is_empty() {
            return;
        }
        let Some(pelvis) = self
            .node_index(&gait.pelvis)
            .filter(|&i| self.nodes[i].matrix.is_none())
        else {
            stats.unresolved += gait.feet.len();
            return;
        };
        let inverse = model.inverse();
        if !inverse.is_finite() {
            stats.unresolved += gait.feet.len();
            return;
        }
        for p in &gait.feet {
            let Some(node) = self.node_index(&p.foot.node) else {
                stats.unresolved += 1;
                continue;
            };
            let raw = sole(model * out.world[node], p);
            out.footprints.push(Footprint {
                node: p.foot.node.clone(),
                support: p.support.clone(),
                since: p.since,
                contact: p.contact,
                weight: p.weight,
                normal: p.normal,
                anchor: p.anchor,
                raw_sole: raw.to_array(),
                raw_local: p.to_local(raw).to_array(),
                solved: false,
                world_sole: raw.to_array(),
                local: p.to_local(raw).to_array(),
                error: 0.,
                angle: 0.,
                toe: None,
            })
        }
        let drop = self.pelvis_drop(out, gait, inverse);
        if drop > 0. {
            let parent = self.nodes[pelvis]
                .parent
                .map_or(model, |n| model * out.world[n]);
            let offset = parent.inverse().transform_vector3(Vec3::NEG_Y * drop);
            if offset.is_finite() {
                let t = Vec3::from_array(out.local[pelvis].translation) + offset;
                out.local[pelvis].translation = t.to_array();
                self.compose(out, pelvis);
                stats.pelvis_drop = drop;
            }
        }
        for p in &gait.feet {
            if p.weight <= 0. {
                continue;
            }
            let Some(i) = self.node_index(&p.foot.root) else {
                stats.unresolved += 1;
                continue;
            };
            let Some(k) = self.node_index(&p.foot.node) else {
                continue;
            };
            let hip = model.transform_point3(out.world[i].w_axis.truncate());
            let pole = hip + Vec3::from_array(p.bend) * gait.scale;
            let chain = Ik {
                root: p.foot.root.clone(),
                joint: p.foot.joint.clone(),
                end: p.foot.node.clone(),
                pole: Some(pole.to_array()),
                target: p.target,
                weight: p.weight,
            };
            if self.solve(out, &chain, inverse).is_none() {
                stats.unresolved += 1;
                continue;
            }
            // Swing the stored local up vector onto the support normal while
            // preserving the twist authored in the ankle rotation.
            let point = out.world[k].w_axis.truncate();
            let aim = point + inverse.transform_vector3(Vec3::from_array(p.normal) * gait.scale);
            if !self.aim(out, k, p.foot.up.into(), aim, p.weight, PI) {
                stats.unresolved += 1;
                continue;
            }
            stats.plants += 1;
            let toe = self.plant_toe(out, k, p, gait.request.toe_plant, model);
            if let Some(record) = out.footprints.iter_mut().find(|f| f.node == p.foot.node) {
                record.solved = true;
                record.toe = toe;
            }
        }
    }
    /// Measure the actual pose after *all* animation layers and IK, so a
    /// conflicting hand chain cannot hide a displaced foot.
    pub(super) fn measure_feet(&self, out: &mut Pose, gait: &Locomotion, model: Mat4) {
        for row in &mut out.footprints {
            let Some(p) = gait.feet.iter().find(|p| p.foot.node == row.node) else {
                continue;
            };
            let Some(node) = self.node_index(&row.node) else {
                continue;
            };
            let m = model * out.world[node];
            let point = sole(m, p);
            let normal = m.transform_vector3(p.foot.up.into()).normalize_or(Vec3::Y);
            row.world_sole = point.to_array();
            row.local = p.to_local(point).to_array();
            row.error = point.distance(p.anchor.into());
            row.angle = angle_from_dot(normal.dot(p.normal.into()));
            if let Some(toe) = &mut row.toe {
                let local = self.nodes[toe.node].rest.matrix().inverse();
                let up = local.transform_vector3(p.foot.up.into());
                let current = (model * out.world[toe.node])
                    .transform_vector3(up)
                    .normalize_or(Vec3::Y);
                toe.angle = angle_from_dot(current.dot(p.normal.into()));
            }
        }
    }
}
