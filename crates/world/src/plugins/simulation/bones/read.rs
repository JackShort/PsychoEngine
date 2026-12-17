use super::*;

pub(super) struct Target<'a> {
    pub actor: &'a Actor,
    pub part: &'a Part,
    pub data: &'a asset::Data,
    flags: u32,
    copies: usize,
}

pub(super) fn resolve(
    view: guest::View<'_>,
    entity: u32,
    path: u32,
    asset: u32,
    mesh: [u32; 8],
    node: u32,
) -> std::result::Result<Target<'_>, u32> {
    if view
        .stage
        .level
        .as_ref()
        .is_some_and(|l| l.inactive_animation.contains(&entity))
    {
        return Err(wire::BONE_UNLOADED);
    }
    let portfolio = view.portfolio().map_err(|_| wire::BONE_UNBOUND)?;
    if !portfolio.symbols.contains_key(&entity) {
        return Err(wire::BONE_MISSING);
    }
    let catalog = portfolio.animation.as_ref().ok_or(wire::BONE_UNBOUND)?;
    let actor = catalog.actors.get(&entity).ok_or(wire::BONE_UNAUTHORED)?;
    let part = actor
        .parts
        .get(&path)
        .ok_or(wire::BONE_NO_PART)?
        .as_ref()
        .ok_or(wire::BONE_UNAUTHORED)?;
    if part.asset != asset {
        return Err(wire::BONE_STALE);
    }
    let data = catalog
        .models
        .get(&asset)
        .and_then(Option::as_ref)
        .ok_or(wire::BONE_UNBOUND)?;
    if mesh != data.mesh {
        return Err(wire::BONE_STALE);
    }
    let flags = *data.flags.get(node as usize).ok_or(wire::BONE_NO_NODE)?;
    Ok(Target {
        actor,
        part,
        data,
        flags,
        copies: catalog.repeats.get(&asset).copied().unwrap_or(1),
    })
}

impl Sample {
    fn record(&self, data: &asset::Data, index: usize) -> Result<(Mat4, Local)> {
        if let Some(actor) = &self.actor {
            return actor.record(
                data.actor.as_ref().ok_or("missing retained profile")?,
                index,
            );
        }
        Ok((
            self.nodes[index],
            self.local(index, data.rig.nodes[index].matrix),
        ))
    }
    fn local(&self, index: usize, fixed: Option<[f32; 16]>) -> Local {
        let Some(matrix) = fixed else {
            return self.locals[index];
        };
        let m = Mat4::from_cols_array(&matrix);
        // Matrix-authored nodes (including socket offsets) are immutable.
        // Keep exact world matrices, decompose locals only for usable TRS.
        if m.determinant().abs() > 1.0e-12 {
            let (s, r, t) = m.to_scale_rotation_translation();
            if s.is_finite() && r.is_finite() && r.length_squared() > 1.0e-8 {
                return Local {
                    scale: s.to_array(),
                    rotation: r.normalize().to_array(),
                    translation: t.to_array(),
                };
            }
        }
        Local {
            translation: m.w_axis.truncate().to_array(),
            scale: [0.; 3],
            ..Default::default()
        }
    }
}

impl Cache {
    fn lookup(
        &mut self,
        view: guest::View<'_>,
        [entity, path, asset, node, _]: [u32; 5],
        row: &mut wire::JointRead,
    ) -> Result<u32> {
        let Target {
            actor,
            part,
            data,
            flags,
            copies,
        } = match resolve(view, entity, path, asset, row.mesh_id, node) {
            Ok(target) => target,
            Err(status) => return Ok(status),
        };
        let index = node as usize;
        let tick = part
            .slot
            .and_then(|i| view.ensemble.current.get(i))
            .map_or(view.pose_tick, |v| v.motion.last);
        let prev = tick.saturating_sub(1);
        let base = row.stage == wire::JOINT_BASE;
        let choose = |frame| {
            joints::layers(frame, entity, path, asset)
                .filter(|v| v.mesh == data.mesh && row.stage == wire::JOINT_SOLVED)
        };
        let current = choose(&view.joint_layers.current);
        let previous = choose(&view.joint_layers.previous);
        let pair = match self.samples.entry((entity, path, row.stage)) {
            std::collections::btree_map::Entry::Occupied(v) => v.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                self.nodes += data.rig.nodes.len();
                self.work += work(view.poses, actor, data) + work(view.previous, actor, data);
                if self.nodes > MAX_SAMPLED_NODES || self.work > MAX_SAMPLE_WORK {
                    return Err(
                        "animated pose sampling budget exceeded (16384 nodes or 1048576 work)"
                            .into(),
                    );
                }
                let mut shared = (copies > 1 && data.actor.is_none()).then(|| {
                    self.reused.entry(part.asset).or_insert_with(|| {
                        let mut remaining = MAX_SAMPLED_NODES - self.reserved;
                        let cache = ClipSamples::for_model(&data.rig, copies * 2, &mut remaining);
                        self.reserved = MAX_SAMPLED_NODES - remaining;
                        cache
                    })
                });
                e.insert(Pair {
                    current: sample(
                        view,
                        false,
                        (row.stage == wire::JOINT_SOLVED).then_some(&view.joint_layers.current),
                        actor,
                        part,
                        data,
                        tick,
                        Blend::exact(current, base),
                        shared.as_deref_mut(),
                    )?,
                    previous: sample(
                        view,
                        true,
                        (row.stage == wire::JOINT_SOLVED).then_some(&view.joint_layers.previous),
                        actor,
                        part,
                        data,
                        prev,
                        Blend::exact(previous, base),
                        shared,
                    )?,
                })
            }
        };
        let (current_world, now) = pair.current.record(data, index)?;
        let (previous_world, then) = pair.previous.record(data, index)?;
        row.current = current_world.to_cols_array();
        row.previous = previous_world.to_cols_array();
        row.tick = tick;
        row.previous_tick = prev;
        row.source_tick = current.map_or(tick, |e| e.tick);
        row.observed_tick = view.tick;
        row.flags = flags;
        row.node = node;
        if pair.current.visible
            && actor
                .anchor
                .controller
                .as_deref()
                .and_then(|id| view.physics.pose(id))
                .is_none_or(|p| p.enabled)
        {
            row.flags |= wire::BONE_VISIBLE;
        }
        if let Some(layers) = current {
            row.before_owner = layers.before.get(&node).map_or(0, |v| v.owner);
            row.after_owner = layers.after.get(&node).map_or(0, |v| v.owner);
            if row.before_owner != 0 || row.after_owner != 0 {
                row.flags |= wire::JOINT_OVERRIDDEN;
            }
        }
        let fixed = data.rig.nodes[index].matrix;
        if fixed.is_some() {
            row.flags |= wire::JOINT_FIXED;
        }
        row.translation = now.translation;
        row.rotation = now.rotation;
        row.scale = now.scale;
        row.previous_translation = then.translation;
        row.previous_rotation = then.rotation;
        row.previous_scale = then.scale;
        Ok(wire::BONE_READY)
    }
}

impl guest::Call<'_> {
    fn read_pose(&mut self, args: [u32; 5], row: &mut wire::JointRead) -> Result<i32> {
        let status = self.animation.lookup(self.view, args, row)?;
        if status == wire::BONE_READY && self.method.is_none() && self.token == wire::PRE_PHYSICS {
            row.flags |= wire::BONE_PRE_PHYSICS;
        }
        self.effects.cost.pose_nodes = self.animation.nodes as u32;
        self.effects.cost.pose_work = self.animation.work as u32;
        Ok(status as i32)
    }
    pub(in crate::plugins::simulation) fn bone(
        &mut self,
        args: [u32; 5],
        mem: &mut memory::Window<'_>,
    ) -> Result<i32> {
        let mut row = wire::JointRead {
            mesh_id: mem.get(args[4])?,
            stage: wire::JOINT_SOLVED,
            ..Default::default()
        };
        let status = self.read_pose(args, &mut row)?;
        mem.one(
            args[4],
            wire::BonePose {
                mesh_id: row.mesh_id,
                current: row.current,
                previous: row.previous,
                tick: row.tick,
                previous_tick: row.previous_tick,
                flags: row.flags & 15,
                node: row.node,
            },
        )?;
        Ok(status)
    }
    pub(in crate::plugins::simulation) fn joint_read(
        &mut self,
        args: [u32; 5],
        mem: &mut memory::Window<'_>,
    ) -> Result<i32> {
        let header: [u32; 10] = mem.get(args[4])?;
        if header[0] != wire::JOINT_VERSION
            || !matches!(
                header[1],
                wire::JOINT_BASE | wire::JOINT_CORE | wire::JOINT_SOLVED
            )
        {
            return Err("expected JointRead version 1, stage BASE, CORE or SOLVED".into());
        }
        let mut row = wire::JointRead {
            version: header[0],
            stage: header[1],
            mesh_id: header[2..].try_into().unwrap(),
            ..Default::default()
        };
        let status = self.read_pose(args, &mut row)?;
        mem.one(args[4], row)?;
        Ok(status)
    }
}
