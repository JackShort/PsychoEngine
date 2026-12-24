//! Deterministic exhaustive search. Graph mode visits one phase per eligible
//! clip. Matching evaluates every eligible phase in stable order.
use super::*;
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatchCost {
    pub pose: f32,
    pub speed: f32,
    pub contact: f32,
    pub trajectory: f32,
    pub facing: f32,
    pub transition: f32,
    pub total: f32,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Selection {
    pub mode: SearchMode,
    #[serde(default, skip_serializing_if = "TransitionMode::is_default")]
    pub transition_mode: TransitionMode,
    pub clip: String,
    pub kind: Gait,
    pub frame: usize,
    pub seconds: f32,
    pub rate: f32,
    pub nominal_speed: f32,
    pub reason: String,
    pub candidates: usize,
    pub contacts: u8,
    pub jump: bool,
    pub cost: MatchCost,
    /// Unblended local landmark errors at the selected boundary.
    pub position_rms: f32,
    pub velocity_rms: f32,
    pub changed_contacts: u32,
}

#[derive(Clone, Copy, Debug)]
struct Landmark {
    point: Vec3,
    velocity: Vec3,
}
#[derive(Debug)]
struct Descriptor {
    landmarks: Box<[Landmark]>,
    future: [Vec3; 3],
    contacts: u8,
}
#[derive(Debug)]
pub(super) struct IndexedClip {
    pub(super) kind: Gait,
    pub(super) seconds: f32,
    pub(super) looping: bool,
    stride: Vec2,
    yaw: f32,
    follow_joint: Vec<f32>,
    samples: Vec<Descriptor>,
    curved: Option<Box<[Vec3]>>,
}
#[derive(Debug)]
pub struct MotionIndex {
    pub(super) rig: GaitRig,
    pub(super) clips: BTreeMap<String, IndexedClip>,
}

// Compose repeated turns as planar rigid transforms. A later look-ahead
// may cross multiple short cycles. Integer powers keep this logarithmic.
fn path_at(t: f32, seconds: f32, looping: bool, end: usize, at: impl Fn(usize) -> Vec3) -> Vec3 {
    let u = t / seconds;
    let mut cycles = if looping {
        u.floor().max(0.) as usize
    } else {
        0
    };
    let f = (u - cycles as f32).clamp(0., 1.) * end as f32;
    let i = (f as usize).min(end - 1);
    let mut p = at(i).lerp(at(i + 1), f - i as f32);
    if cycles == 0 {
        return p;
    }
    let mut delta = at(end);
    if delta.z == 0. {
        return p + delta * cycles as f32;
    }
    let compose = |a: Vec3, b: Vec3| (a.xy() + rotate(b.xy(), a.z)).extend(a.z + b.z);
    while cycles > 0 {
        if cycles & 1 == 1 {
            p = compose(delta, p)
        }
        cycles >>= 1;
        if cycles > 0 {
            delta = compose(delta, delta)
        }
    }
    p
}
impl IndexedClip {
    fn new(t: &GaitTrack, seconds: f32) -> Self {
        let end = t.samples.len() - 1;
        let step = seconds / end as f32;
        let mut samples = Vec::with_capacity(end + 1);
        let at = |i: usize| Vec3::from_array(t.samples[i].path.map(|v| v as f32 * 0.001));
        let full = at(end);
        // A constant-speed, straight path only needs three look-ahead points.
        // Preserve non-linear cycles for exact prediction under time warping.
        let curved = (t.kind == Gait::Cycle
            && (0..=end).any(|i| {
                let v = at(i);
                v.z != 0. || v.distance(full * (i as f32 / end as f32)) > 0.0015
            }))
        .then(|| (0..=end).map(at).collect());
        for (i, s) in t.samples.iter().enumerate() {
            let time = i as f32 * step;
            let origin = at(i);
            let future = MOTION_HORIZONS.map(|h| {
                let path = path_at(time + h, seconds, t.looping, end, at) - origin;
                rotate(path.xy(), -origin.z).extend(wrap(path.z))
            });
            let a = if i == 0 && t.looping {
                end - 1
            } else {
                i.saturating_sub(1)
            };
            let b = if i == end && t.looping {
                1
            } else {
                (i + 1).min(end)
            };
            let span = if t.looping {
                step * 2.
            } else {
                (b - a) as f32 * step
            };
            let landmarks = s
                .pose
                .iter()
                .enumerate()
                .map(|(j, &p)| Landmark {
                    point: xyz(p),
                    velocity: (xyz(t.samples[b].pose[j]) - xyz(t.samples[a].pose[j])) / span,
                })
                .collect();
            samples.push(Descriptor {
                landmarks,
                future,
                contacts: s.contacts,
            })
        }
        Self {
            kind: t.kind,
            seconds,
            looping: t.looping,
            stride: full.xy() / seconds,
            yaw: full.z,
            follow_joint: t.follow_joint.clone(),
            samples,
            curved,
        }
    }
    fn predict(&self, frame: usize, rate: f32) -> [Vec3; 3] {
        let sample = &self.samples[frame];
        if rate == 1. {
            return sample.future;
        }
        let Some(keys) = &self.curved else {
            return sample.future.map(|v| (v.xy() * rate).extend(v.z));
        };
        let at = |i: usize| keys[i];
        let origin = at(frame);
        let t = self.time(frame);
        MOTION_HORIZONS.map(|h| {
            let path =
                path_at(t + h * rate, self.seconds, self.looping, keys.len() - 1, at) - origin;
            rotate(path.xy(), -origin.z).extend(wrap(path.z))
        })
    }
    fn count(&self) -> usize {
        self.samples.len() - usize::from(self.looping)
    }
    fn phase(&self, seconds: f32) -> f32 {
        let t = seconds / self.seconds;
        if self.looping {
            t.rem_euclid(1.)
        } else {
            t.clamp(0., 1.)
        }
    }
    fn frame(&self, seconds: f32) -> usize {
        let f = (self.phase(seconds) * (self.samples.len() - 1) as f32).round() as usize;
        if self.looping {
            f % self.count()
        } else {
            f.min(self.count() - 1)
        }
    }
    fn time(&self, index: usize) -> f32 {
        (index as f32 / (self.samples.len() - 1) as f32) * self.seconds
    }
    pub(super) fn follow_joint(&self, foot: usize) -> f32 {
        self.follow_joint.get(foot).copied().unwrap_or(0.)
    }
    pub(super) fn sole(&self, foot: usize, seconds: f32) -> (Vec3, bool) {
        let end = self.samples.len() - 1;
        let f = self.phase(seconds) * end as f32;
        let i = (f as usize).min(end - 1);
        let at = |j: usize| self.samples[j].landmarks[foot + 1].point;
        (
            at(i).lerp(at(i + 1), f - i as f32),
            (u32::from(self.samples[self.frame(seconds)].contacts) & (1u32 << foot)) != 0,
        )
    }
}
struct Goal {
    velocity: Vec2,
    angle: f32,
    path: [Vec2; 3],
}
impl Goal {
    fn from_request(q: &LocomotionRequest) -> Self {
        let v = Vec3::from_array(q.velocity.unwrap_or_default());
        // Match stride to distance along the support plane.
        let n = Vec3::from_array(q.normal.unwrap_or([0., 1., 0.])).normalize_or(Vec3::Y);
        let grade = (-v.xz().dot(n.xz()) / n.y.max(0.25)).clamp(-v.xz().length(), v.xz().length());
        let velocity = v.xz().normalize_or_zero() * Vec3::new(v.x, grade, v.z).length();
        let angle = q.facing.map_or(0., |v| heading(Vec2::from_array(v)));
        let path = q.path.map_or_else(
            || MOTION_HORIZONS.map(|s| velocity * s),
            |p| p.map(Vec2::from_array),
        );
        Self {
            velocity,
            angle,
            path,
        }
    }
}
struct Current<'a> {
    clip: &'a IndexedClip,
    frame: usize,
    rate: f32,
}
struct Candidate<'a> {
    name: &'a str,
    clip: &'a IndexedClip,
    frame: usize,
    rate: f32,
    continuing: bool,
    cost: MatchCost,
    rms: [f32; 2],
    mismatch: u32,
}
impl Candidate<'_> {
    fn evaluate(&mut self, goal: &Goal, old: Option<&Current<'_>>) {
        let s = &self.clip.samples[self.frame];
        let mut c = MatchCost::default();
        if let Some(current) = old {
            let previous = &current.clip.samples[current.frame];
            let n = previous.landmarks.len() as f32;
            let mut position = 0.;
            let mut velocity = 0.;
            for (a, b) in previous.landmarks.iter().zip(&s.landmarks) {
                position += a.point.distance_squared(b.point);
                velocity += (a.velocity * current.rate).distance_squared(b.velocity * self.rate)
            }
            self.rms = [(position / n).sqrt(), (velocity / n).sqrt()];
            self.mismatch = (s.contacts ^ previous.contacts).count_ones();
            c.pose = (2.2 * position / n).min(1.);
            c.speed = (0.012 * velocity / n).min(0.35);
            c.contact = self.mismatch as f32 * 0.065;
            c.transition = if self.continuing {
                0.
            } else if std::ptr::eq(self.clip, current.clip) {
                0.055
            } else {
                0.025
            };
        }
        let predictions = self.clip.predict(self.frame, self.rate);
        for (i, t) in MOTION_HORIZONS.iter().enumerate() {
            let predicted = predictions[i];
            let desire = goal.angle * (t / 0.4).min(1.);
            c.trajectory += predicted.xy().distance_squared(goal.path[i]) / 3.;
            c.facing += wrap(predicted.z - desire).powi(2) * 0.18;
        }
        // Penalise time warp explicitly. Otherwise a walk permanently sped
        // up to running speed wins a continuity tie against a running clip.
        if self.clip.kind == Gait::Cycle {
            c.trajectory += 0.13 * self.clip.stride.distance_squared(goal.velocity);
        }
        c.total = c.pose + c.speed + c.contact + c.trajectory + c.facing + c.transition;
        self.cost = c;
    }
}

impl MotionIndex {
    pub fn new(tracks: &Motion) -> Result<Self> {
        validate_tracks(tracks)?;
        let rig = tracks
            .values()
            .find_map(|c| c.locomotion.as_ref().map(|t| t.rig.clone()))
            .ok_or("model has no sampled locomotion tracks. Prepare with settings.locomotion")?;
        let clips = tracks
            .iter()
            .filter_map(|(name, c)| {
                c.locomotion
                    .as_ref()
                    .map(|t| (name.clone(), IndexedClip::new(t, c.seconds)))
            })
            .collect();
        Ok(Self { rig, clips })
    }
    /// Feature payload sizes exclude allocation headers, padding and tracks
    /// not used by the search, such as markers and stripped root displacement.
    pub fn statistics(&self) -> Value {
        let n: usize = self.clips.values().map(|c| c.samples.len()).sum();
        let points = 1 + self.rig.feet.len() + self.rig.features.len();
        let graph: usize = self
            .clips
            .iter()
            .map(|(name, _)| name.len() + 4 * 4 + 2)
            .sum();
        let curved: usize = self
            .clips
            .values()
            .filter_map(|c| c.curved.as_ref())
            .map(|v| v.len() * 12)
            .sum();
        json!({"clips":self.clips.len(),"samples":n,"landmarks":points,"horizons":MOTION_HORIZONS,
        "graphFeatureBytes":graph,"matchFeatureBytes":graph+n*(points*24+36+1)+curved,"nonlinearPathBytes":curved})
    }
    fn has(&self, kind: Gait) -> bool {
        self.clips.values().any(|c| c.kind == kind)
    }
    fn intent(&self, goal: &Goal, old: Option<&Current<'_>>, seconds: f32) -> Result<Gait> {
        let moving = goal.velocity.length() > 0.08;
        let turning = goal.angle.abs() > 0.55;
        let previous = old.map(|p| p.clip.kind);
        if let Some(prior) = old {
            if prior.clip.phase(seconds) < 0.94
                && match prior.clip.kind {
                    Gait::Start => moving,
                    Gait::Stop => !moving,
                    Gait::Turn => turning,
                    _ => false,
                }
            {
                return Ok(prior.clip.kind);
            }
        }
        if turning && self.has(Gait::Turn) {
            return Ok(Gait::Turn);
        }
        if moving {
            if matches!(previous, Some(Gait::Idle | Gait::Stop))
                && self.has(Gait::Start)
                && self.has(Gait::Cycle)
            {
                return Ok(Gait::Start);
            }
            if self.has(Gait::Cycle) {
                return Ok(Gait::Cycle);
            }
        } else {
            if matches!(previous, Some(Gait::Cycle | Gait::Start)) && self.has(Gait::Stop) {
                return Ok(Gait::Stop);
            }
            if self.has(Gait::Idle) {
                return Ok(Gait::Idle);
            }
            // An incomplete database can end on a stop. Returning to the
            // walk here would restart the stop every other search.
            if previous == Some(Gait::Stop) {
                return Ok(Gait::Stop);
            }
        }
        if self.has(Gait::Cycle) {
            return Ok(Gait::Cycle);
        }
        if self.has(Gait::Idle) {
            return Ok(Gait::Idle);
        }
        Err(
            "no idle or cycle in locomotion database. Request an indexed action or use manual mode"
                .into(),
        )
    }
    /// Requests to this lower-level query are already in fitted model space.
    /// The simulation adapter converts world directions and actor scale once.
    pub fn select(
        &self,
        q: &LocomotionRequest,
        clip: Option<&str>,
        seconds: f32,
        rate: f32,
    ) -> Result<Selection> {
        q.validate()?;
        if !q.enabled || !(0.0..=1e7).contains(&seconds) || !(0.0..=32.).contains(&rate) {
            return Err(
                "match needs an enabled request, nonnegative time and playback rate".into(),
            );
        }
        let goal = Goal::from_request(q);
        let old = clip.and_then(|s| self.clips.get(s)).map(|c| Current {
            clip: c,
            frame: c.frame(seconds),
            rate,
        });
        let explicit = if q.mode == SearchMode::Manual {
            Some(clip.ok_or("manual locomotion needs a current clip")?)
        } else {
            q.action.as_deref()
        };
        let kind = if let Some(name) = explicit {
            self.clips
                .get(name)
                .ok_or_else(|| format!("unindexed clip {name}"))?
                .kind
        } else {
            self.intent(&goal, old.as_ref(), seconds)?
        };
        let hold = explicit.is_none()
            && goal.velocity.length() <= 0.08
            && (kind == Gait::Cycle
                || kind == Gait::Stop
                    && old
                        .as_ref()
                        .is_some_and(|p| p.clip.kind == Gait::Stop && seconds >= p.clip.seconds));
        let hold_current = hold && old.as_ref().is_some_and(|p| p.clip.kind == kind);
        let mut best = None;
        let mut score = u64::MAX;
        let mut visited = 0;
        for (name, c) in &self.clips {
            if c.kind != kind || explicit.is_some_and(|s| s != name) {
                continue;
            }
            let same = clip == Some(name.as_str());
            if hold_current && !same {
                continue;
            }
            let here = c.frame(seconds);
            let nominal = c.stride.length();
            let warp = if hold {
                0.
            } else if q.mode == SearchMode::Manual {
                rate
            } else if c.kind == Gait::Cycle && nominal > 0.05 {
                (goal.velocity.length() / nominal).clamp(q.min_rate, q.max_rate)
            } else {
                1.
            };
            let enter = !c.kind.loops() || explicit.is_some();
            let count = if hold_current
                || q.mode != SearchMode::Match
                || explicit.is_some()
                || (enter && same)
            {
                1
            } else if enter {
                c.count().div_ceil(5)
            } else {
                c.count()
            };
            for i in 0..count {
                let frame = if count == 1 && same { here } else { i };
                let mut trial = Candidate {
                    name,
                    clip: c,
                    frame,
                    rate: warp,
                    continuing: same && frame == here,
                    cost: MatchCost::default(),
                    rms: [0.; 2],
                    mismatch: 0,
                };
                let value = if q.mode != SearchMode::Match {
                    // The graph uses only average stride and total turn.
                    c.stride.distance_squared(goal.velocity)
                        + 0.5 * wrap(c.yaw - goal.angle).powi(2)
                        + if same { 0. } else { 0.01 }
                } else {
                    trial.evaluate(&goal, old.as_ref());
                    trial.cost.total
                };
                visited += 1;
                // Stable clip-name and frame order breaks quantised score ties.
                let key = (value as f64 * 1e6).round() as u64;
                if best.is_none() || key < score {
                    score = key;
                    best = Some(trial)
                }
            }
        }
        let mut b = best.ok_or("no eligible indexed clips")?;
        if q.mode != SearchMode::Match {
            b.evaluate(&goal, old.as_ref())
        }
        let reason = if hold {
            "stationary"
        } else if b.continuing {
            "continue"
        } else if explicit.is_some() {
            "action"
        } else if clip == Some(b.name) {
            "phase"
        } else {
            match b.clip.kind {
                Gait::Start => "start",
                Gait::Turn => "turn",
                Gait::Stop => "stop",
                Gait::Cycle => "stride",
                Gait::Idle => "idle",
                Gait::Action => "action",
            }
        };
        Ok(Selection {
            mode: q.mode,
            transition_mode: q.transition_mode,
            clip: b.name.into(),
            kind: b.clip.kind,
            frame: b.frame,
            seconds: if b.continuing {
                seconds
            } else {
                b.clip.time(b.frame)
            },
            rate: b.rate,
            nominal_speed: b.clip.stride.length(),
            reason: reason.into(),
            candidates: visited,
            contacts: b.clip.samples[b.frame].contacts,
            jump: !b.continuing,
            cost: b.cost,
            position_rms: b.rms[0],
            velocity_rms: b.rms[1],
            changed_contacts: b.mismatch,
        })
    }
}
