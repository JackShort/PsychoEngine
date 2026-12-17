//! Validate proposed controls before any writer can observe a peer. Ownership
//! is an exclusive, one-tick claim on a single placed joint and stage.
use super::*;
use glam::Quat;
use joints::{Influence, Layers};

pub(in crate::plugins::simulation) struct Write {
    entity: u32,
    path: u32,
    asset: u32,
    node: u32,
    mesh: [u32; 8],
    stage: u32,
    target: Local,
    weights: [f32; 3],
}

fn validate(row: wire::JointWrite) -> Result<Local> {
    if row.version != wire::JOINT_VERSION || !matches!(row.stage, wire::BEFORE_IK | wire::AFTER_IK)
    {
        return Err("expected JointWrite version 1 and BEFORE_IK or AFTER_IK".into());
    }
    if !row.weights.iter().all(|v| (0.0..=1.0).contains(v)) || row.weights == [0.; 3] {
        return Err("joint weights require 0..1 and at least one active channel".into());
    }
    if row
        .translation
        .iter()
        .any(|v| !v.is_finite() || v.abs() > 10_000.)
        || row
            .scale
            .iter()
            .any(|v| !v.is_finite() || (row.weights[2] > 0. && !(0.0001..=1024.).contains(v)))
    {
        return Err(
            "joint translation must fit ±10000 and active scale must be within 0.0001..1024".into(),
        );
    }
    let q = Quat::from_array(row.rotation);
    if !q.is_finite() || (row.weights[1] > 0. && !q.is_normalized()) {
        return Err("joint rotation requires a finite unit quaternion when active".into());
    }
    let mut target = Local::default();
    if row.weights[0] > 0. {
        target.translation = row.translation
    }
    if row.weights[1] > 0. {
        target.rotation = q.normalize().to_array()
    }
    if row.weights[2] > 0. {
        target.scale = row.scale
    }
    Ok(target)
}

impl guest::Call<'_> {
    pub(in crate::plugins::simulation) fn joint_write(
        &mut self,
        args: [u32; 5],
        mem: &mut memory::Window<'_>,
    ) -> Result<i32> {
        if self.method.is_some() || self.token != wire::ANIMATION {
            return Err("joint_write is restricted to the animation hook".into());
        }
        self.output()?;
        let [entity, path, asset, node, addr] = args;
        let row: wire::JointWrite = mem.get(addr)?;
        let target = validate(row)?;
        let result =
            read::resolve(self.view, entity, path, asset, row.mesh_id, node).map_err(|s| {
                format!("unavailable joint {entity:#x}/{path:#x}/{node}, bone status {s}")
            })?;
        let name = self.entity(entity)?;
        if !self.instance.components.contains_key(name) {
            return Err(format!(
                "{name}: joint control requires a component binding"
            ));
        }
        if result.data.rig.nodes[node as usize].matrix.is_some()
            || result.data.flags[node as usize] & wire::BONE_SOCKET != 0
        {
            return Err(format!(
                "{name}: fixed or socket node {node} cannot receive joint writes"
            ));
        }
        self.effects.joints.push(Write {
            entity,
            path,
            asset,
            node,
            mesh: row.mesh_id,
            stage: row.stage,
            target,
            weights: row.weights,
        });
        Ok(1)
    }
}

fn claim(layers: &mut Layers, write: Write, owner: &str) -> Result<()> {
    let slot = if write.stage == wire::BEFORE_IK {
        &mut layers.before
    } else {
        &mut layers.after
    };
    if let Some(previous) = slot.get(&write.node) {
        return Err(format!(
            "joint owner conflict for entity {:#x} part {:#x} node {} stage {}: {:#x} and {owner}",
            write.entity, write.path, write.node, write.stage, previous.owner
        ));
    }
    slot.insert(
        write.node,
        Influence {
            owner: key(owner),
            target: write.target,
            weights: write.weights,
        },
    );
    Ok(())
}

pub(in crate::plugins::simulation) fn solve(
    view: guest::View<'_>,
    locks: Option<&crate::Locks>,
    writes: Vec<(&str, Write)>,
) -> Result<joints::Frame> {
    let mut frame = view.joint_layers.current.clone();
    let plan = view.portfolio()?;
    for (owner, write) in writes {
        if locks.is_some_and(|l| l.actors.contains(&plan.symbols[&write.entity])) {
            continue;
        }
        let layers = frame
            .entry(write.entity)
            .or_default()
            .entry(write.path)
            .or_insert_with(|| Layers {
                asset: write.asset,
                mesh: write.mesh,
                tick: view.tick,
                ..Default::default()
            });
        claim(layers, write, owner)?;
    }
    // Validate composed matrices, not just the individual local components.
    // One finite scale multiplied across a deep chain can still overflow.
    let mut nodes = 0;
    let mut units = 0;
    for (&entity, parts) in &frame {
        for (&path, layers) in parts {
            if layers.tick != view.tick {
                continue;
            }
            let read::Target {
                actor, part, data, ..
            } = read::resolve(view, entity, path, layers.asset, layers.mesh, 0)
                .map_err(|s| format!("joint binding lost before commit, bone status {s}"))?;
            nodes += data.rig.nodes.len();
            units += work(view.poses, actor, data);
            if nodes > MAX_SAMPLED_NODES || units > MAX_SAMPLE_WORK {
                return Err(
                    "joint validation budget exceeded (16384 nodes or 1048576 work)".into(),
                );
            }
            let verified = sample(
                view,
                false,
                Some(&frame),
                actor,
                part,
                data,
                view.pose_tick,
                Blend::exact(Some(layers), false),
                None,
            )?;
            if let (Some(pose), Some(profile)) = (&verified.actor, &data.actor) {
                for index in 0..data.rig.nodes.len() {
                    pose.record(profile, index)?;
                }
            }
        }
    }
    Ok(frame)
}
