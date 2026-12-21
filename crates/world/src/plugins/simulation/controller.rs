//! Versioned guest access to the engine's navigation and physical controller.
//! Moves stage ordinary BodyAction values. No guest integrates its own body.
use super::{guest::Call, memory::Window, wire as w, *};
use crate::navigation::walk::guest::Rows;

#[cfg(any(feature = "compiler", test))]
pub fn catalog() -> Value {
    json!({
        "version":w::CONTROLLER_VERSION, "guide":"docs/controller-extensions.md",
        "page":w::CONTROLLER_PAGE, "maxMovesPerStage":w::CONTROLLER_MAX, "hitsPerActor":w::CONTROLLER_HITS,
        "move":{"import":"psy_v2.move","grant":"controller.write","phase":"prePhysics",
            "record":"Move","bytes":size_of::<w::Move>(),"binding":"entity.components.Extensions[plugin]",
            "body":"enabled solid kinematic", "outputsPerRequest":1, "ownersPerBody":1},
        "movement":{"import":"psy_v2.movement","grant":"controller.read","phase":"postPhysics",
            "record":"Movement","bytes":size_of::<w::Movement>(),"hitBytes":size_of::<w::Hit>()},
        "navigation":{"version":w::NAV_VERSION,"import":"psy_v2.navigation","grant":"navigation.read",
            "page":w::NAV_PAGE,"queryBytes":size_of::<w::NavQuery>(),"count":"capacity=0",
            "tables":{"NavProfile":w::NAV_PROFILES,"NavCell":w::NAV_CELLS,"NavEdge":w::NAV_EDGES,"NavLink":w::NAV_LINKS},
            "bytes":{"NavProfile":size_of::<w::NavProfile>(),"NavCell":size_of::<w::NavCell>(),
                     "NavEdge":size_of::<w::NavEdge>(),"NavLink":size_of::<w::NavLink>()},
            "maxViews":8,"maxRows":65536,"maxChecks":4096,"maxCandidateBound":2097152}
    })
}

impl Call<'_> {
    pub(super) fn navigation(
        &mut self,
        [ptr, dst, cap, start, reserved]: [u32; 5],
        mem: &mut Window<'_>,
    ) -> Result<i32> {
        if reserved != 0 {
            return Err("reserved navigation argument must be zero".into());
        }
        let q = mem.get::<w::NavQuery>(ptr)?;
        let actor = if q.ignore != 0 {
            Some(self.entity(q.ignore)?.to_owned())
        } else {
            None
        };
        let rows = self.navigation.read(
            self.view.stage,
            self.view.walk,
            self.view.physics,
            self.view.tick,
            &q,
            actor.as_deref(),
            cap,
            start,
        )?;
        self.visit(self.navigation.work.visits)?;
        let c = &mut self.effects.cost;
        c.nav_rows = self.navigation.work.rows;
        c.nav_views = self.navigation.work.views;
        c.nav_checks = self.navigation.work.checks;
        c.nav_candidate_bound = self.navigation.work.candidate_bound;
        match rows {
            Rows::Count(n) => Ok(n),
            Rows::Profiles(v) => mem.put(dst, &v),
            Rows::Cells(v) => mem.put(dst, &v),
            Rows::Edges(v) => mem.put(dst, &v),
            Rows::Links(v) => mem.put(dst, &v),
        }
    }

    pub(super) fn move_batch(
        &mut self,
        [ptr, n, c, d, e]: [u32; 5],
        mem: &mut Window<'_>,
    ) -> Result<i32> {
        if self.method.is_some() || self.token != w::PRE_PHYSICS {
            return Err("move requires prePhysics".into());
        }
        if n > w::CONTROLLER_PAGE || c | d | e != 0 {
            return Err("move expects up to 64 rows and zero reserved arguments".into());
        }
        if self.effects.cost.controller_moves + n > w::CONTROLLER_MAX {
            return Err("more than 256 controller moves in a stage".into());
        }
        self.visit(n as usize)?;
        let requests = mem.take::<w::Move>(ptr, n as usize)?;
        for q in requests {
            self.mutable()?;
            if q.version != w::CONTROLLER_VERSION || q.flags & !w::MOVE_CARRY != 0 {
                return Err("move expects version 1 and known flags".into());
            }

            let id = self.entity(q.entity)?.to_owned();
            if !self
                .instance
                .components
                .get(&id)
                .is_some_and(|v| !v.is_empty())
            {
                return Err(format!(
                    "{id}: controller.write requires an extension binding on the actor"
                ));
            }
            let physics = self.view.physics;
            if !physics
                .body(&id)
                .is_some_and(|b| b.kind == crate::BodyKind::Kinematic && !b.sensor)
                || !physics.pose(&id).is_some_and(|p| p.enabled)
            {
                return Err(format!(
                    "{id}: move requires an enabled solid kinematic body"
                ));
            }
            let motion = crate::physics::CharacterMove {
                displacement: q.displacement,
                step_height: q.step_height,
                snap_distance: q.snap_distance,
                max_slope_degrees: q.max_slope_degrees,
                max_slides: u8::try_from(q.max_slides)
                    .map_err(|_| "move expects max_slides in 1..8")?,
                carry: q.flags & w::MOVE_CARRY != 0,
                ..Default::default()
            };
            motion.validate()?;
            self.effects
                .actions
                .push((id, crate::BodyAction::MoveAndSlide(motion)));
        }
        self.effects.cost.controller_moves += n;
        Ok(n as i32)
    }

    pub(super) fn movement(
        &mut self,
        [src, dst, n, out, cap]: [u32; 5],
        mem: &mut Window<'_>,
    ) -> Result<i32> {
        if self.method.is_some() || self.token != w::POST_PHYSICS {
            return Err("movement requires postPhysics".into());
        }
        if n > w::CONTROLLER_PAGE || cap > w::CONTROLLER_PAGE * w::CONTROLLER_HITS {
            return Err("movement expects up to 64 rows and 1024 hits".into());
        }
        self.visit(n as usize)?;
        let ids = mem.take::<u32>(src, n as usize)?;
        let mut hits = Vec::with_capacity((n * w::CONTROLLER_HITS).min(cap) as usize);
        let mut rows = Vec::with_capacity(n as usize);
        let physics = self.view.physics;
        for entity in ids {
            let id = self.entity(entity)?;

            let pose = physics
                .pose(id)
                .ok_or_else(|| format!("{id}: missing controller body"))?;
            if !physics
                .body(id)
                .is_some_and(|b| b.kind == crate::BodyKind::Kinematic && !b.sensor)
            {
                return Err(format!("{id}: movement requires a solid kinematic body"));
            }
            let mut row = w::Movement {
                version: w::CONTROLLER_VERSION,
                entity,
                tick: self.view.tick,
                translation: pose.translation,
                first_hit: hits.len() as u32,
                ..Default::default()
            };
            if self.view.locks.is_some_and(|l| l.actors.contains(id)) {
                // Frozen bodies intentionally retain their previous pose. Never
                // label that old movement as a new controller report.
                row.flags = w::MOVEMENT_LOCKED;
            } else if pose.enabled
                && let Some(m) = &pose.movement
            {
                row.flags = w::MOVEMENT_READY;
                if m.grounded {
                    row.flags |= w::MOVEMENT_GROUNDED;
                }
                if m.blocked {
                    row.flags |= w::MOVEMENT_BLOCKED;
                }
                if m.stepped {
                    row.flags |= w::MOVEMENT_STEPPED;
                }
                row.normal = m.normal;
                row.support = m.support.as_deref().map_or(0, w::key);
                row.displacement = m.displacement;
                row.total_hits = m.hits.len() as u32;
                row.hit_count = row.total_hits.min(cap - row.first_hit);
                if row.hit_count < row.total_hits {
                    row.flags |= w::MOVEMENT_TRUNCATED;
                }
                hits.extend(m.hits.iter().take(row.hit_count as usize).map(|h| w::Hit {
                    id: w::key(&h.id),
                    sensor: u32::from(h.sensor),
                    point: h.point,
                    normal: h.normal,
                    distance: h.distance,
                    fraction: h.fraction,
                    penetration: h.penetration,
                }));
            }
            rows.push(row);
        }
        self.visit(hits.len())?;
        self.effects.cost.movement_rows += n;

        if !hits.is_empty() {
            let row_end = u64::from(dst) + (rows.len() * size_of::<w::Movement>()) as u64;
            let hit_end = u64::from(out) + (hits.len() * size_of::<w::Hit>()) as u64;
            if u64::from(dst) < hit_end && u64::from(out) < row_end {
                return Err("movement outputs overlap".into());
            }
            mem.put(out, &hits)?;
        }
        mem.put(dst, &rows)
    }
}
