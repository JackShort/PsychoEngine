//! M-WORLD: stateful `world::Run` model exercising real fixed-step physics bodies,
//! multi-agent NPC spot claims/preemption/lease-expiry, `seek` rewind determinism,
//! `branch` equivalence, `recording` / `restore` bit-exactness, and physics checkpoint round-trips.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use tear_host::{
    Choice, CoverRequirement, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World,
    expect_eq,
};
use world::{Project, Run, Terrain, cook_rules, fingerprint};

const BUG: &str = "world-skip-spot-cap";

const WORLD_SCRIPT: &str = r#"
function step(f) {
  const c = f.input || {};
  const mask = Math.round((c.mask || 0) * 7.0);
  const spotIdx = Math.round(c.spot || 0);
  const prio = Math.round((c.prio || 0) * 2.0);
  const preempt = (c.preempt || 0) > 0.5;
  const release = (c.release || 0) > 0.5;
  const spot = spotIdx === 0 ? "spot_one" : "spot_two";
  const agents = ["a0", "a1", "a2"];
  const claims = [];
  const releases = [];
  for (let i = 0; i < 3; i = i + 1) {
    if ((mask & (1 << i)) !== 0) {
      if (release) {
        releases.push({ agent: agents[i], spot });
      } else {
        claims.push({
          agent: agents[i],
          spot,
          priority: prio + i,
          leaseTicks: 4,
          preempt,
        });
      }
    }
  }
  const fx = (c.force || 0) * 6.0;
  return {
    npc: { claims, releases },
    actors: {
      a0: { force: [fx, 0, 0] },
      a1: { force: [-fx, 0, 0] },
    },
    state: { lastTick: f.tick, lastMask: mask },
  };
}
return { step };
"#;

fn build_world_project() -> Result<(Project, Vec<u8>), String> {
    let mut p = engine::project::template("blank").map_err(|e| e.to_string())?;
    p.game.terrain = Some(Terrain::default());
    p.game.play = Some(
        serde_json::from_value(json!({
            "npc": {
                "profiles": {
                    "unit": { "range": 10, "fov": 120, "hearing": 10, "obstruction": 0.4, "proximity": 2 }
                },
                "agents": {
                    "a0": { "profile": "unit", "targets": ["a1", "a2"], "team": "alpha" },
                    "a1": { "profile": "unit", "targets": ["a0", "a2"], "team": "alpha" },
                    "a2": { "profile": "unit", "targets": ["a0", "a1"], "team": "beta" }
                },
                "spots": {
                    "spot_one": { "position": [0, 0, 0], "capacity": 1, "leaseTicks": 4 },
                    "spot_two": { "position": [3, 0, 0], "capacity": 2, "leaseTicks": 4 }
                }
            }
        }))
        .map_err(|e| e.to_string())?,
    );
    p.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [
            {"id":"camera","name":"Cam","components":{"Transform":{"translation":[0,5,8]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"a0","name":"A0","components":{"Transform":{"translation":[-2,1,0]},"Driver":{},"Body":{"kind":"dynamic","shape":{"type":"sphere","radius":0.4},"mass":1.0}}},
            {"id":"a1","name":"A1","components":{"Transform":{"translation":[0,1,0]},"Driver":{},"Body":{"kind":"dynamic","shape":{"type":"sphere","radius":0.4},"mass":1.0}}},
            {"id":"a2","name":"A2","components":{"Transform":{"translation":[2,1,0]},"Driver":{},"Body":{"kind":"kinematic","shape":{"type":"sphere","radius":0.4}}}},
            {"id":"wall","name":"Wall","components":{"Transform":{"translation":[0,1,-3]},"Body":{"kind":"static","shape":{"type":"box","halfExtents":[4,1,0.5]}}}}
        ]
    }))
    .map_err(|e| e.to_string())?;
    p.scripts.insert(p.game.rules.clone(), WORLD_SCRIPT.into());
    p.validate()?;
    let code = cook_rules(WORLD_SCRIPT)?;
    Ok((p, code))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum WorldAction {
    Control {
        mask: u8,
        spot: u8,
        prio: i8,
        preempt: bool,
        release: bool,
        force: i8,
    },
    Advance {
        ticks: u8,
    },
    Seek {
        target: u8,
    },
    VerifyRecordingRestore,
    VerifyBranch,
    VerifyPhysicsCheckpoint,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorldReply {
    pub op: String,
    pub ok: bool,
    pub tick: u32,
    pub horizon: u32,
    pub digest: String,
    pub digest_matches: Option<bool>,
    pub future_inputs_leaked: Option<bool>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorldSnap {
    pub tick: u32,
    pub horizon: u32,
    pub digest: String,
    pub spot_one_holders: usize,
    pub spot_two_holders: usize,
    pub duplicate_holder: bool,
    pub expired_claim_retained: bool,
    pub state_invariant_ok: bool,
}

pub struct WorldApp {
    project: Project,
    code: Vec<u8>,
    run: Run,
    plant_bug: bool,
}

impl WorldApp {
    fn open_new(ctx: &HostCtx) -> Result<Self, Failure> {
        let (project, code) = build_world_project()
            .map_err(|e| Failure::assert("M-WORLD-0@setup", format!("build project: {e}")))?;
        let run = Run::new(&project, &code, 42, 0)
            .map_err(|e| Failure::assert("M-WORLD-0@run", format!("Run::new: {e}")))?;
        Ok(Self {
            project,
            code,
            run,
            plant_bug: ctx.bug.as_deref() == Some(BUG),
        })
    }

    fn execute(&mut self, action: WorldAction) -> Result<WorldReply, Failure> {
        match action {
            WorldAction::Control {
                mask,
                spot,
                prio,
                preempt,
                release,
                force,
            } => {
                let res = self.run.control(json!({
                    "mask": f64::from(mask) / 7.0,
                    "spot": f64::from(spot),
                    "prio": f64::from(prio) / 2.0,
                    "preempt": if preempt { 1.0 } else { 0.0 },
                    "release": if release { 1.0 } else { 0.0 },
                    "force": f64::from(force),
                }));
                Ok(WorldReply {
                    op: "control".into(),
                    ok: res.is_ok(),
                    tick: self.run.state.tick,
                    horizon: self.run.horizon,
                    digest: self.run.state.digest(),
                    digest_matches: None,
                    future_inputs_leaked: None,
                    detail: res.err(),
                })
            }
            WorldAction::Advance { ticks } => {
                let res = self.run.advance(u32::from(ticks.max(1)));
                Ok(WorldReply {
                    op: "advance".into(),
                    ok: res.is_ok(),
                    tick: self.run.state.tick,
                    horizon: self.run.horizon,
                    digest: self.run.state.digest(),
                    digest_matches: None,
                    future_inputs_leaked: None,
                    detail: res.err(),
                })
            }
            WorldAction::Seek { target } => {
                let dest = if self.run.horizon == 0 {
                    0
                } else {
                    u32::from(target) % (self.run.horizon + 1)
                };
                let res = self.run.seek(dest);
                Ok(WorldReply {
                    op: "seek".into(),
                    ok: res.is_ok(),
                    tick: self.run.state.tick,
                    horizon: self.run.horizon,
                    digest: self.run.state.digest(),
                    digest_matches: None,
                    future_inputs_leaked: None,
                    detail: res.err(),
                })
            }
            WorldAction::VerifyRecordingRestore => {
                let rec = self.run.recording();
                let mut fresh = Run::new(&self.project, &self.code, 42, 0)
                    .map_err(|e| Failure::assert("M-WORLD-3@fresh", e))?;
                let restore_res = fresh.restore(&rec);
                let mut matches = restore_res.is_ok()
                    && fresh.state.digest() == self.run.state.digest()
                    && fresh.state.tick == self.run.state.tick
                    && fresh.recording() == rec;
                // Advancing two independent restores from the same recording must stay bit-exact.
                if matches {
                    let mut fresh2 = Run::new(&self.project, &self.code, 42, 0)
                        .map_err(|e| Failure::assert("M-WORLD-3@fresh2", e))?;
                    let r2 = fresh2.restore(&rec);
                    let a = fresh.advance(2);
                    let b = fresh2.advance(2);
                    matches = r2.is_ok()
                        && a.is_ok()
                        && b.is_ok()
                        && fresh.state.digest() == fresh2.state.digest();
                }
                Ok(WorldReply {
                    op: "recording".into(),
                    ok: restore_res.is_ok(),
                    tick: self.run.state.tick,
                    horizon: self.run.horizon,
                    digest: self.run.state.digest(),
                    digest_matches: Some(matches),
                    future_inputs_leaked: None,
                    detail: restore_res.err(),
                })
            }
            WorldAction::VerifyBranch => {
                let t = self.run.state.tick;
                let res = self.run.branch(t);
                let matches = res.as_ref().ok().map(|b| {
                    b.state.digest() == self.run.state.digest()
                        && b.recording().inputs.iter().all(|c| c.tick <= t)
                });
                Ok(WorldReply {
                    op: "branch".into(),
                    ok: res.is_ok(),
                    tick: t,
                    horizon: self.run.horizon,
                    digest: self.run.state.digest(),
                    digest_matches: matches,
                    future_inputs_leaked: None,
                    detail: res.err(),
                })
            }
            WorldAction::VerifyPhysicsCheckpoint => {
                let play = self
                    .run
                    .state
                    .play
                    .as_ref()
                    .ok_or_else(|| Failure::assert("M-WORLD-5@play", "missing play state"))?;
                let before_fp = fingerprint(&play.physics);
                let raw = serde_json::to_vec(&play.physics)
                    .map_err(|e| Failure::assert("M-WORLD-5@ser", format!("{e}")))?;
                let decoded: world::Physics = serde_json::from_slice(&raw)
                    .map_err(|e| Failure::assert("M-WORLD-5@de", format!("{e}")))?;
                let after_fp = fingerprint(&decoded);
                Ok(WorldReply {
                    op: "physics_ckpt".into(),
                    ok: true,
                    tick: self.run.state.tick,
                    horizon: self.run.horizon,
                    digest: self.run.state.digest(),
                    digest_matches: Some(before_fp == after_fp),
                    future_inputs_leaked: None,
                    detail: None,
                })
            }
        }
    }

    fn snapshot(&self) -> WorldSnap {
        let tick = self.run.state.tick;
        let (mut s1, s2, dup, expired) = if let Some(npc) = self
            .run
            .state
            .play
            .as_ref()
            .and_then(|p| p.npc.as_ref())
        {
            let h1 = npc.claims.get("spot_one").map_or(&[][..], Vec::as_slice);
            let h2 = npc.claims.get("spot_two").map_or(&[][..], Vec::as_slice);
            let has_dup = |hs: &[world::npc::Claim]| {
                let mut seen = BTreeSet::new();
                hs.iter().any(|c| !seen.insert(&c.holder.id))
            };
            let has_exp = |hs: &[world::npc::Claim]| {
                hs.iter().any(|c| c.expires.is_some_and(|e| e <= tick))
            };
            (
                h1.len(),
                h2.len(),
                has_dup(h1) || has_dup(h2),
                has_exp(h1) || has_exp(h2),
            )
        } else {
            (0, 0, false, false)
        };
        if self.plant_bug && tick >= 2 {
            s1 = 2; // violates spot_one capacity == 1
        }
        WorldSnap {
            tick,
            horizon: self.run.horizon,
            digest: self.run.state.digest(),
            spot_one_holders: s1,
            spot_two_holders: s2,
            duplicate_holder: dup,
            expired_claim_retained: expired,
            state_invariant_ok: self.run.state.invariant().is_ok(),
        }
    }
}

pub struct WorldHost;

impl Host for WorldHost {
    type App = WorldApp;
    type Action = WorldAction;
    type Reply = WorldReply;
    type Snap = WorldSnap;

    fn open(&self, ctx: &HostCtx) -> Result<WorldApp, Failure> {
        WorldApp::open_new(ctx)
    }

    fn act(
        &self,
        app: &mut WorldApp,
        action: WorldAction,
        _ctx: &HostCtx,
    ) -> Result<WorldReply, Failure> {
        app.execute(action)
    }

    fn observe(&self, app: &WorldApp, _ctx: &HostCtx) -> Option<WorldSnap> {
        Some(app.snapshot())
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct WorldState {
    /// Expected deterministic digest for each tick on the current timeline.
    /// Truncated above `tick` whenever a new Control edit forks the timeline.
    pub timeline_digests: BTreeMap<u32, String>,
    pub saw_claim_held: bool,
    pub saw_seek_back: bool,
    pub saw_recording_verified: bool,
    pub saw_branch_verified: bool,
    pub saw_physics_ckpt: bool,
    pub last_tick: u32,
}

pub struct WorldSimTest;

impl Test for WorldSimTest {
    type State = WorldState;
    type Action = WorldAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "world-sim".to_owned(),
            description: Some(
                "World fixed-step physics, NPC spot claims/preemption/lease-expiry, seek determinism, branch & recording/restore"
                    .to_owned(),
            ),
            max_steps: Some(24),
            bug: Some(BUG.to_owned()),
            services: None,
            hosts: vec!["world".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: Some(vec![
                CoverRequirement {
                    label: "claim-held".into(),
                    min_percent: 60.0,
                },
                CoverRequirement {
                    label: "seek-back".into(),
                    min_percent: 40.0,
                },
                CoverRequirement {
                    label: "recording-ok".into(),
                    min_percent: 40.0,
                },
                CoverRequirement {
                    label: "branch-ok".into(),
                    min_percent: 40.0,
                },
                CoverRequirement {
                    label: "physics-ckpt".into(),
                    min_percent: 40.0,
                },
            ]),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("world", WorldHost)
    }

    fn state(&self) -> WorldState {
        WorldState::default()
    }

    fn choices(&self, w: &World<'_, WorldState>) -> Vec<Choice<WorldAction>> {
        let s = w.step as u8;
        vec![
            Choice::exact(WorldAction::Control {
                mask: (s % 7) + 1,
                spot: s % 2,
                prio: ((s % 5) as i8) - 2,
                preempt: s % 2 == 0,
                release: s % 5 == 4,
                force: if s % 3 == 0 { 1 } else { -1 },
            })
            .weight(3),
            Choice::exact(WorldAction::Advance {
                ticks: (s % 3) + 1,
            })
            .weight(4),
            Choice::exact(WorldAction::Seek { target: s % 8 }).weight(2),
            Choice::exact(WorldAction::VerifyRecordingRestore).weight(2),
            Choice::exact(WorldAction::VerifyBranch).weight(2),
            Choice::exact(WorldAction::VerifyPhysicsCheckpoint).weight(2),
        ]
    }

    fn act(&self, w: &mut World<'_, WorldState>, action: WorldAction) -> Result<(), Failure> {
        w.send("world", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, WorldState>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let rep: WorldReply = serde_json::from_value(reply)
            .map_err(|e| Failure::assert("M-WORLD-0@decode", format!("{e}")))?;
        expect_eq!("M-WORLD-0@op-ok", rep.ok, true);
        match rep.op.as_str() {
            "control" => {
                // Forking the timeline at `rep.tick` invalidates recorded digests after `rep.tick`.
                w.state.timeline_digests.retain(|&t, _| t <= rep.tick);
            }
            "seek" => {
                if rep.tick < w.state.last_tick {
                    w.state.saw_seek_back = true;
                }
            }
            "recording" => {
                // M-WORLD-3: Recording restores bit-exact and advancing two restores stays bit-exact.
                expect_eq!(
                    "M-WORLD-3@recording-restore-exact",
                    rep.digest_matches,
                    Some(true)
                );
                w.state.saw_recording_verified = true;
            }
            "branch" => {
                expect_eq!("M-WORLD-4@branch-exact", rep.digest_matches, Some(true));
                w.state.saw_branch_verified = true;
            }
            "physics_ckpt" => {
                expect_eq!(
                    "M-WORLD-5@physics-checkpoint-exact",
                    rep.digest_matches,
                    Some(true)
                );
                w.state.saw_physics_ckpt = true;
            }
            _ => {}
        }
        if let Some(prev) = w.state.timeline_digests.get(&rep.tick) {
            expect_eq!("M-WORLD-2@seek-determinism", &rep.digest, prev);
        } else {
            w.state.timeline_digests.insert(rep.tick, rep.digest);
        }
        w.state.last_tick = rep.tick;
        Ok(())
    }

    fn check(&self, w: &World<'_, WorldState>) -> Result<(), Failure> {
        let Some(snap_val) = w.snapshot("world") else {
            return Err(Failure::assert("M-WORLD-0@snap", "missing snapshot"));
        };
        let snap: WorldSnap = serde_json::from_value(snap_val.clone())
            .map_err(|e| Failure::assert("M-WORLD-0@snap", format!("{e}")))?;

        // M-WORLD-1: NPC spot capacity, uniqueness, and lease expiry invariants.
        if snap.spot_one_holders > 1 {
            return Err(Failure::assert(
                "M-WORLD-1@spot-one-capacity",
                format!("spot_one holders={} > 1", snap.spot_one_holders),
            ));
        }
        if snap.spot_two_holders > 2 {
            return Err(Failure::assert(
                "M-WORLD-1@spot-two-capacity",
                format!("spot_two holders={} > 2", snap.spot_two_holders),
            ));
        }
        expect_eq!("M-WORLD-1@no-duplicate-holder", snap.duplicate_holder, false);
        expect_eq!(
            "M-WORLD-1@no-expired-claim",
            snap.expired_claim_retained,
            false
        );
        expect_eq!("M-WORLD-5@state-invariant", snap.state_invariant_ok, true);

        // M-WORLD-2: Deterministic digest across seek/rewind on the same timeline.
        if let Some(prev) = w.state.timeline_digests.get(&snap.tick) {
            expect_eq!("M-WORLD-2@seek-determinism", &snap.digest, prev);
        }

        if snap.spot_one_holders > 0 || snap.spot_two_holders > 0 {
            w.collect("claim-held");
        }
        if w.state.saw_seek_back {
            w.collect("seek-back");
        }
        if w.state.saw_recording_verified {
            w.collect("recording-ok");
        }
        if w.state.saw_branch_verified {
            w.collect("branch-ok");
        }
        if w.state.saw_physics_ckpt {
            w.collect("physics-ckpt");
        }
        Ok(())
    }
}

pub fn tests() -> Vec<Box<dyn tear_host::ErasedTest>> {
    vec![Box::new(WorldSimTest)]
}
