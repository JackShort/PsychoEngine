//! Client-only motion prediction. No authoritative tick, physics body or RNG
//! is modified. The caller answers read-only collision probes on the same
//! world and returns the result before another command is accepted.
use crate::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::VecDeque;

type Point = [f64; 3];
fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
fn norm(v: Point) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}
fn number(row: &Value, key: &str, default: f64) -> f64 {
    row[key].as_f64().unwrap_or(default)
}
fn positive(row: &Value, key: &str, default: f64) -> f64 {
    row[key].as_f64().filter(|v| *v > 0.0).unwrap_or(default)
}
fn vec_at<const N: usize>(value: &Value, default: [f64; N]) -> [f64; N] {
    if value.as_array().is_some_and(|a| a.len() == N) {
        std::array::from_fn(|i| value[i].as_f64().unwrap_or(default[i]))
    } else {
        default
    }
}

#[derive(Clone, Copy, Serialize)]
struct Pose {
    at: Point,
    rotation: [f64; 4],
    vel: Point,
    #[serde(skip_serializing_if = "Option::is_none")]
    grounded: Option<bool>,
}

impl Pose {
    fn read(value: &Value) -> Self {
        Self {
            at: vec_at(&value["at"], [0.; 3]),
            rotation: vec_at(&value["rotation"], [0., 0., 0., 1.]),
            vel: vec_at(&value["vel"], [0.; 3]),
            grounded: value["grounded"].as_bool(),
        }
    }
    fn cast(mut self, answer: &Value) -> Option<Self> {
        if answer["translation"].as_array()?.len() != 3 {
            return None;
        }
        self.at = vec_at(&answer["translation"], [0.; 3]);
        self.grounded = Some(answer["grounded"] == true);
        if self.grounded == Some(true) && self.vel[1] < 0. {
            self.vel[1] = 0.;
        }
        if answer["blocked"] == true
            && let Some(hits) = answer["hits"].as_array()
        {
            for contact in hits {
                let n = vec_at(&contact["normal"], [0.; 3]);
                let inward = self.vel[0] * n[0] + self.vel[1] * n[1] + self.vel[2] * n[2];
                if inward < 0. {
                    for (v, normal) in self.vel.iter_mut().zip(n) {
                        *v -= inward * normal;
                    }
                }
            }
        }
        Some(self)
    }
}

#[derive(Serialize)]
struct Entry {
    seq: u64,
    tick: u64,
    dt: f64,
    input: Value,
    #[serde(rename = "predictedPose")]
    predicted: Pose,
}

struct Rules {
    max: usize,
    dt: f64,
    speed: f64,
    strafe: f64,
    jump: f64,
    gravity: f64,
    floor: f64,
    epsilon: f64,
    snap: f64,
    rate: f64,
    collider: bool,
    custom: bool,
    options: Value,
}

impl Rules {
    fn read(mut o: Value) -> Self {
        let hz = positive(&o, "tickRate", 60.);
        let half = positive(&o, "smoothingHalfLifeMs", 60.);
        let speed = number(&o, "moveSpeed", 6.);
        let epsilon = o["epsilon"].as_f64().filter(|v| *v >= 0.).unwrap_or(0.01);
        let max = o["maxPending"].as_u64().filter(|n| *n > 0).unwrap_or(128).min(1024) as usize;
        let model = Self {
            max,
            dt: 1. / hz,
            speed,
            strafe: number(&o, "strafeSpeed", speed),
            jump: number(&o, "jumpSpeed", 6.5),
            gravity: number(&o, "gravity", -18.),
            floor: number(&o, "groundY", 0.),
            epsilon,
            snap: positive(&o, "snapThreshold", 2.5),
            rate: positive(&o, "smoothingRate", std::f64::consts::LN_2 / (half / 1000.)),
            collider: o["hasCollider"] == true && o["collision"] != false,
            custom: o["custom"] == true,
            options: Value::Null,
        };
        o["tickRate"] = json!(hz);
        o["maxPending"] = json!(max);
        o["dt"] = json!(model.dt);
        o["moveSpeed"] = json!(speed);
        o["strafeSpeed"] = json!(model.strafe);
        o["jumpSpeed"] = json!(model.jump);
        o["gravity"] = json!(model.gravity);
        o["groundY"] = json!(model.floor);
        o["epsilon"] = json!(epsilon);
        o["snapThreshold"] = json!(model.snap);
        o["smoothingRate"] = json!(model.rate);
        o["staticOnly"] = json!(o["staticOnly"] != false);
        Self { options: o, ..model }
    }

    fn velocity(&self, mut pose: Pose, entry: &Entry, cast: bool) -> Pose {
        let axis = |names: &[&str]| names.iter().find_map(|k| entry.input[*k].as_f64()).unwrap_or(0.).clamp(-1., 1.);
        let sprint = 1. + 0.5 * axis(&["sprint", "boost"]).max(0.);
        pose.vel[0] = axis(&["moveX", "x"]) * self.speed * sprint;
        pose.vel[2] = axis(&["moveZ", "z", "moveY"]) * self.strafe * sprint;
        let grounded = pose.grounded.unwrap_or(pose.at[1] <= self.floor + 1e-4);
        if axis(&["jump"]) > 0. && grounded && pose.vel[1] <= 0. {
            pose.vel[1] = self.jump;
            if cast {
                return pose;
            }
        }
        if !grounded || pose.vel[1] > 0. {
            pose.vel[1] += self.gravity * entry.dt;
        } else if cast {
            pose.vel[1] = pose.vel[1].min(-0.05);
        }
        pose
    }

    fn flat(&self, pose: Pose, entry: &Entry) -> Pose {
        let mut p = self.velocity(pose, entry, false);
        for (x, v) in p.at.iter_mut().zip(p.vel) {
            *x += v * entry.dt;
        }
        p.grounded = Some(p.at[1] <= self.floor);
        if p.grounded == Some(true) {
            p.at[1] = self.floor;
            p.vel[1] = 0.;
        }
        p
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Ready,
    Record,
    Probe,
    Replay,
}

/// Reconciliation runs synchronously. Collision queries suspend at a single
/// input, preserving the original order of casts and avoiding an extra tick.
pub struct Predictor {
    rules: Rules,
    pending: VecDeque<Entry>,
    current: Pose,
    offset: Point,
    initialized: bool,
    last_ack: u64,
    reconciled: u64,
    corrections: u64,
    casts: u64,
    maximum: f64,
    phase: Phase,
    authority: Pose,
    cursor: usize,
    working: Pose,
    previous: Point,
    error: f64,
}

impl Predictor {
    pub fn new(options: Value) -> Self {
        let pose = Pose::read(&Value::Null);
        Self {
            rules: Rules::read(options),
            pending: VecDeque::new(),
            current: pose,
            initialized: false,
            offset: [0.; 3],
            last_ack: 0,
            reconciled: 0,
            corrections: 0,
            casts: 0,
            maximum: 0.,
            phase: Phase::Ready,
            authority: pose,
            cursor: 0,
            working: pose,
            previous: [0.; 3],
            error: 0.,
        }
    }

    fn visual_at(&self) -> Point {
        std::array::from_fn(|i| self.current.at[i] + self.offset[i])
    }
    fn visual(&self) -> Value {
        json!({"at": self.visual_at(), "rotation": self.current.rotation})
    }
    fn residual(&self, was: Point) -> Point {
        let d = sub(was, self.current.at);
        if norm(d) <= self.rules.snap { d } else { [0.; 3] }
    }
    fn reset(&mut self, pose: Pose, ack: u64, preserve: bool) {
        let was = self.visual_at();
        self.current = pose;
        self.last_ack = ack;
        self.pending.retain(|e| e.seq > ack);
        self.offset = if preserve && self.initialized { self.residual(was) } else { [0.; 3] };
        self.initialized = true;
    }
    fn stats(&self) -> Value {
        let rounded = |d: f64| (d * 10000.).round() / 10000.;
        json!({
            "pendingInputs":self.pending.len(), "lastAckSeq":self.last_ack,
            "reconciliations":self.reconciled, "mispredictions":self.corrections,
            "collisionSteps":self.casts, "collisionEnabled":self.rules.collider,
            "maxErrorM":rounded(self.maximum), "smoothingOffsetM":rounded(norm(self.offset)),
        })
    }
    fn summary(&self, changed: bool, corrected: bool, error: f64) -> Value {
        json!({"reconciled":changed,"mispredicted":corrected,"errorM":error,"visual":self.visual()})
    }

    pub fn command(&mut self, op: &str, value: Value) -> Result<Value> {
        if op == "reply" {
            if self.phase == Phase::Ready {
                return Err("No prediction probe is waiting".into());
            }
            return Ok(self.advance(Some(value)));
        }
        if self.phase != Phase::Ready {
            return Err("Finish the pending prediction probe first".into());
        }
        let ack = value["ack"].as_u64().unwrap_or(0);
        Ok(match op {
            "reset" => {
                self.reset(Pose::read(&value["pose"]), ack, value["preserve"] == true);
                self.visual()
            }
            "predict" => {
                let seq = value["seq"].as_u64().unwrap_or(0);
                let entry = Entry {
                    seq,
                    tick: value["tick"].as_u64().unwrap_or(0),
                    dt: positive(&value, "dt", self.rules.dt),
                    input: value.get("input").cloned().unwrap_or_else(|| json!({})),
                    predicted: self.current,
                };
                self.initialized = true;
                self.cursor = self.pending.iter().position(|e| e.seq == seq).unwrap_or(self.pending.len());
                if self.cursor < self.pending.len() {
                    self.pending[self.cursor] = entry;
                } else {
                    self.pending.push_back(entry);
                }
                self.working = self.current;
                self.phase = Phase::Record;
                self.advance(None)
            }
            "reconcile" => self.reconcile(Pose::read(&value["pose"]), ack, value["force"] == true),
            "smooth" => {
                let dt = number(&value, "dt", self.rules.dt);
                if dt > 0. {
                    let factor = (-self.rules.rate * dt).exp();
                    self.offset = self.offset.map(|x| x * factor);
                    if norm(self.offset) < 1e-4 {
                        self.offset = [0.; 3];
                    }
                }
                self.visual()
            }
            "visual" => self.visual(),
            "pose" => json!(self.current),
            "offset" => json!(self.offset),
            "telemetry" => self.stats(),
            "pending" => json!(self.pending),
            "since" => {
                let min = value["seq"].as_u64().unwrap_or(0);
                Value::Array(
                    self.pending
                        .iter()
                        .filter(|e| e.seq >= min)
                        .map(|e| json!({"seq":e.seq, "tick":e.tick, "dt":e.dt, "input":e.input}))
                        .collect(),
                )
            }
            "ready" => json!(self.initialized),
            "entity" => self.rules.options["entityId"].clone(),
            "assign" => {
                self.rules.options["entityId"] = value;
                Value::Null
            }
            _ => return Err("Unknown predictor command".into()),
        })
    }

    fn reconcile(&mut self, authority: Pose, ack: u64, force: bool) -> Value {
        if !force && self.initialized && ack < self.last_ack {
            return self.summary(false, false, 0.);
        }
        self.reconciled += 1;
        if !self.initialized {
            self.reset(authority, ack, false);
            return self.summary(true, false, 0.);
        }
        self.previous = self.visual_at();
        let mut seen = None;
        while self.pending.front().is_some_and(|e| e.seq <= ack) {
            let old = self.pending.pop_front().unwrap();
            if old.seq == ack {
                seen = Some(old.predicted);
            }
        }
        self.last_ack = ack;
        self.authority = authority;
        self.working = authority;
        self.cursor = 0;
        if let Some(comparison) = seen.or_else(|| self.pending.is_empty().then_some(self.current)) {
            self.error = norm(sub(authority.at, comparison.at));
            if let Some(result) = self.decide() {
                return result;
            }
        } else {
            self.phase = Phase::Probe;
        }
        self.advance(None)
    }

    fn decide(&mut self) -> Option<Value> {
        self.maximum = self.maximum.max(self.error);
        if self.error > self.rules.epsilon {
            self.corrections += 1;
            self.phase = Phase::Replay;
            self.cursor = 0;
            self.working = self.authority;
            None
        } else {
            self.phase = Phase::Ready;
            if self.pending.is_empty() {
                self.current = self.authority;
            }
            Some(self.summary(true, false, self.error))
        }
    }

    fn advance(&mut self, mut reply: Option<Value>) -> Value {
        loop {
            if self.cursor == self.pending.len() {
                if self.phase == Phase::Probe {
                    self.error = norm(sub(self.working.at, self.current.at));
                    if let Some(result) = self.decide() {
                        return result;
                    }
                    continue;
                }
                self.phase = Phase::Ready;
                self.current = self.working;
                self.offset = self.residual(self.previous);
                return self.summary(true, true, self.error);
            }
            let entry = &self.pending[self.cursor];
            let pose = self.working;
            self.working = if let Some(answer) = reply.take() {
                if self.rules.custom {
                    Pose::read(&answer)
                } else {
                    self.rules.velocity(pose, entry, true).cast(&answer).unwrap_or_else(|| self.rules.flat(pose, entry))
                }
            } else if self.rules.custom {
                return json!({"step":{"pose":pose,"input":entry.input,"dt":entry.dt,"config":self.rules.options}});
            } else if self.rules.collider {
                self.casts += 1;
                let v = self.rules.velocity(pose, entry, true);
                let mut req = json!({
                    "translation":pose.at,"rotation":pose.rotation,
                    "displacement":v.vel.map(|x|x*entry.dt),"staticOnly":self.rules.options["staticOnly"]
                });
                for name in ["entityId", "radius", "halfHeight", "stepHeight", "snapDistance", "maxSlopeDegrees"] {
                    if let Some(v) = self
                        .rules
                        .options
                        .get(name)
                        .filter(|v| v.is_number() || (name == "entityId" && v.as_str().is_some_and(|s| !s.is_empty())))
                    {
                        req[name] = v.clone();
                    }
                }
                return json!({"cast":req});
            } else {
                self.rules.flat(pose, entry)
            };
            if self.phase != Phase::Probe {
                self.pending[self.cursor].predicted = self.working;
            }
            if self.phase == Phase::Record {
                self.current = self.working;
                while self.pending.len() > self.rules.max {
                    self.pending.pop_front();
                }
                self.phase = Phase::Ready;
                return self.visual();
            }
            self.cursor += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ring_and_server_correction_replay_only_unacknowledged_motion() {
        let mut p = Predictor::new(json!({"maxPending":2}));
        p.command("reset", json!({"pose":{"at":[0,0,0]}})).unwrap();
        for seq in 1..=3 {
            p.command("predict", json!({"seq":seq,"tick":seq,"input":{"moveX":1}})).unwrap();
        }
        assert_eq!(p.pending.len(), 2);
        let r = p.command("reconcile", json!({"ack":2,"pose":{"at":[0,0,0]}})).unwrap();
        assert_eq!(r["mispredicted"], true);
        assert!((p.current.at[0] - 0.1).abs() < 1e-10);
        assert!((p.visual_at()[0] - 0.3).abs() < 1e-10);
        let r = p.command("reconcile", json!({"ack":1,"pose":{"at":[100,0,0]}})).unwrap();
        assert_eq!(r["reconciled"], false);
        assert_eq!(p.pending.len(), 1);
    }
    #[test]
    fn collision_probe_cancels_velocity_normal_to_wall() {
        let mut p = Predictor::new(json!({"hasCollider":true,"entityId":"player"}));
        let r = p.command("predict", json!({"seq":1,"input":{"moveX":1,"moveZ":1}})).unwrap();
        assert_eq!(r["cast"]["entityId"], "player");
        let _ = p
            .command("reply", json!({"translation":[0,0,0.1],"grounded":true,"blocked":true,"hits":[{"normal":[-1,0,0]}]}))
            .unwrap();
        assert_eq!(p.current.vel, [0., 0., 6.]);
        assert_eq!(p.casts, 1);
    }
}
