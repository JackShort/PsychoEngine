//! Isolated physical route validation. Steps the same rigid bodies and
//! locomotion controller as gameplay. Does not invoke level scripts or
//! silently substitute a placement for an unreachable point.
use super::*;
use crate::BodyAction;

fn ticks() -> u32 {
    360
}
fn stride() -> u32 {
    20
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Action {
    pub tick: u32,
    pub id: String,
    pub action: BodyAction,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Proof {
    pub actor: String,
    pub goal: Goal,
    #[serde(default = "ticks")]
    pub ticks: u32,
    #[serde(default = "stride")]
    pub stride: u32,
    #[serde(default)]
    pub changes: Vec<Action>,
}
impl Mesh {
    pub fn prove(
        &self,
        terrain: &Terrain,
        water_y: f32,
        p: &Physics,
        clock: u32,
        q: &Proof,
    ) -> Result<Value> {
        if q.goal.to_level.is_some() || q.goal.exit.is_some() {
            return Err("navigation.prove drives one level and does not take toLevel or exit; prove each level's part on its own".into());
        }
        let profile = &self.layer(&q.goal.profile)?.profile;
        let start = profile.check_actor(p, &q.actor)?;
        if !(1..=1200).contains(&q.ticks)
            || !(1..=1200).contains(&q.stride)
            || q.changes.len() > 512
            || p.len().saturating_mul(q.ticks as usize) > 400_000
            || clock > crate::MAX_TICKS
        {
            return Err("proof accepts 1–1200 ticks, stride 1–1200, up to 512 actions and 400000 body steps".into());
        }
        let mut schedule = BTreeMap::<u32, Vec<&Action>>::new();
        for a in &q.changes {
            if a.id == q.actor
                || p.body(&a.id).is_none()
                || self.fixed.contains_key(&a.id)
                || !(1..=q.ticks).contains(&a.tick)
                || !matches!(
                    a.action,
                    BodyAction::Enabled(_)
                        | BodyAction::Velocity(_)
                        | BodyAction::Rotation(_)
                        | BodyAction::AngularVelocity(_)
                        | BodyAction::Teleport { .. }
                        | BodyAction::KinematicTarget { .. }
                )
            {
                return Err("proof changes target another live body with enabled, velocity, angularVelocity, rotation, teleport or kinematicTarget at a relative tick inside the proof".into());
            }
            schedule.entry(a.tick).or_default().push(a);
        }
        let mut physics = p.clone();
        let mut agents = Agents::default();
        let goals = BTreeMap::from([(q.actor.clone(), q.goal.clone())]);
        let mut trace = vec![];
        let mut last = String::new();
        let mut ends = start;
        let mut phases = BTreeMap::<String, usize>::new();
        let mut supports = BTreeSet::new();
        let mut links = BTreeSet::new();
        let (mut arrived, mut elapsed, mut steps, mut unsupported, mut blocked) =
            (false, 0, 0, 0, 0);
        let (mut travel, mut penetration, mut max_rise) = (0.0f32, 0.0f32, 0.0f32);
        let mut previous = start;
        let mut clipped = 0;
        for i in 1..=q.ticks {
            let next = clock + i;
            let intents = agents.moves(self, terrain, &physics, next, &goals)?;
            if let Some(edits) = schedule.get(&i) {
                for a in edits {
                    physics.apply(&a.id, a.action.clone())?
                }
            }
            physics.apply(
                &q.actor,
                BodyAction::MoveAndSlide(intents[&q.actor].clone()),
            )?;
            physics.step_at(terrain, water_y, next)?;
            elapsed = i;
            let pose = physics.pose(&q.actor).ok_or("proof lost actor")?;
            let m = pose
                .movement
                .as_ref()
                .ok_or("proof controller unavailable")?;
            if m.stepped {
                steps += 1
            }
            if !m.grounded {
                unsupported += 1
            }
            if m.blocked {
                blocked += 1
            }
            if let Some(k) = &m.support {
                supports.insert(k.clone());
            }
            for h in &m.hits {
                penetration = penetration.max(h.penetration)
            }
            ends = profile.check_actor(&physics, &q.actor)?;
            travel += Vec3::from(previous).distance(Vec3::from(ends));
            max_rise = max_rise.max(ends[1] - previous[1]);
            previous = ends;
            let r = agents.report(&q.actor).unwrap();
            let status = r["status"].as_str().unwrap();
            *phases.entry(status.into()).or_default() += 1;
            if let Some(l) = r["link"].as_str() {
                links.insert(l.to_string());
            }
            arrived = status == "arrived"
                && m.grounded
                && dist(ends, q.goal.to) <= q.goal.acceptance + 0.0001;
            if i == 1
                || i % q.stride == 0
                || last != status
                || m.stepped
                || !m.grounded
                || arrived
                || i == q.ticks
            {
                if trace.len() < 256 {
                    trace.push(json!({"step":i,"tick":next,"foot":ends,"status":status,
                        "index":r["index"],"link":r["link"],"expansions":r["expansions"],
                        "support":m.support,"normal":m.normal,"stepped":m.stepped,"blocked":m.blocked}))
                } else {
                    clipped += 1
                }
            }
            if arrived {
                break;
            }
            last = status.into();
        }
        let report = agents.report(&q.actor).unwrap();
        Ok(
            json!({"controllerVerified":arrived&&unsupported==0,"arrived":arrived,
            "scope":"isolated fixed-rate physics and held navigate intent","actor":q.actor,
            "startTick":clock,"duration":elapsed,"rate":crate::HZ,"start":start,"end":ends,"target":q.goal.to,
            "distance":travel,"remaining":dist(ends,q.goal.to),"verticalError":(ends[1]-q.goal.to[1]).abs(),"unsupportedTicks":unsupported,
            "steppedTicks":steps,"blockedTicks":blocked,"maxRise":max_rise,"maxPenetration":penetration,
            "supports":supports,"links":links,"phases":phases,"trace":trace,"omitted":clipped,"changes":q.changes.len(),
            "meshRevision":self.revision,"navigationRevision":report["navigationRevision"],"agent":report}),
        )
    }
}
