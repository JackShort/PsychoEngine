//! Legacy 96-sample `MotionBank` + `Performer` motion search, C¹ wrist inertialization,
//! and procedural torso anticipation/breathing.

use crate::impl_bin_struct;
use crate::math::{
    V2, V3, V4, add, fnv1a_32, len_sq, lerp, normalized, saturate, scale, sq, sqrt_f32, sub, wave,
    xyz,
};
use crate::schema::{MAX_BANK_SAMPLES, MotionBankComponent, PerformerComponent};
use crate::speech::{self, Face};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub type Sample = [V4; 8];

pub struct Intent {
    pub velocity: V2,
    pub facing: V2,
    pub path: [V2; 3],
    pub weights: V4,
    pub style: f32,
    pub hold: u32,
    pub supported: bool,
    pub interval: u32,
    pub reach: [V4; 2],
}

pub fn extract_bank(bank: &MotionBankComponent) -> Option<Vec<Sample>> {
    let n = bank.count as usize;
    if n == 0 || n > MAX_BANK_SAMPLES {
        return None;
    }
    let single_slice = bank.middle.is_empty() && bank.last.is_empty() && bank.first.len() >= n * 8;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (chunk, local) = if single_slice {
            (&bank.first, i)
        } else if i < 32 {
            (&bank.first, i)
        } else if i < 64 {
            (&bank.middle, i - 32)
        } else {
            (&bank.last, i - 64)
        };
        let base = local * 8;
        if base + 8 > chunk.len() {
            return None;
        }
        let mut s = [[0.0; 4]; 8];
        s.copy_from_slice(&chunk[base..base + 8]);
        out.push(s);
    }
    if valid(&out) { Some(out) } else { None }
}

pub fn valid(bank: &[Sample]) -> bool {
    let mut last = -1.0f32;
    let mut stamp = 0.0f32;
    let mut period = 0.0f32;
    for s in bank {
        let [clip, t, duration, contact] = s[0];
        if clip < 0.0
            || clip as u32 as f32 != clip
            || contact < 0.0
            || contact as u32 as f32 != contact
            || contact > 3.0
            || duration < 0.04
            || t >= duration
            || !(0.0..=1.0).contains(&s[3][3])
            || s[4][3] < 0.0
        {
            return false;
        }
        if clip == last {
            if t - stamp < 0.0001 || duration != period {
                return false;
            }
        } else if clip != last + 1.0 || t != 0.0 {
            return false;
        }
        last = clip;
        stamp = t;
        period = duration;
    }
    !bank.is_empty()
}

fn rate(s: &Sample, speed: f32) -> f32 {
    let ref_speed = s[4][3];
    if ref_speed < 0.08 {
        1.0
    } else {
        (speed / ref_speed).clamp(0.78, 1.24)
    }
}

fn path_cost(s: &Sample, speed: f32, intent: &Intent) -> f32 {
    let k = rate(s, speed);
    let mut sum = 0.0;
    for i in 0..3 {
        let j = 2 * i;
        let point = &s[1 + i / 2];
        sum +=
            sq(point[j % 4] * k - intent.path[i][0]) + sq(point[j % 4 + 1] * k - intent.path[i][1]);
    }
    let heading = sq(s[2][2] - intent.facing[0]) + sq(s[2][3] - intent.facing[1]);
    sum + 0.52 * heading + 0.055 * sq(speed - s[4][3])
}

fn pose_cost(a: &Sample, b: &Sample, v_a: f32, v_b: f32) -> f32 {
    #[inline(always)]
    fn gap(a: V4, b: V4) -> f32 {
        sq(a[0] - b[0]) + sq(a[1] - b[1]) + sq(a[2] - b[2])
    }
    let feet = gap(a[3], b[3]) + gap(a[4], b[4]);
    let wrists = gap(a[6], b[6]) + gap(a[7], b[7]);
    let v = a[5];
    let u = b[5];
    let drift = sq(v[0] * v_a - u[0] * v_b)
        + sq(v[1] * v_a - u[1] * v_b)
        + sq(v[2] * v_a - u[2] * v_b)
        + sq(v[3] * v_a - u[3] * v_b);
    0.78 * feet + 0.47 * wrists + 0.018 * drift
}

#[allow(clippy::too_many_arguments)]
fn score(
    s: &Sample,
    speed: f32,
    intent: &Intent,
    reference: &Sample,
    continuing: bool,
    previous_rate: f32,
    incumbent: bool,
    limit: f32,
) -> V4 {
    let [path, pose, contact, style] = intent.weights;
    let mut contacts_d = 0.0;
    let mut continuity = 0.0;
    let mask = s[0][3] as u32;
    if continuing {
        let last = reference[0][3] as u32;
        if !incumbent {
            continuity = if s[0][0] == reference[0][0] {
                0.012
            } else {
                0.042
            };
        }
        contacts_d += 0.087 * (last ^ mask).count_ones() as f32;
        contacts_d += 0.063 * (last & !mask).count_ones() as f32;
    }
    contacts_d += 1.75 * (intent.hold & !mask).count_ones() as f32;
    let mut terms = [
        path * path_cost(s, speed, intent),
        0.0,
        if intent.supported {
            contact * contacts_d
        } else {
            0.0
        },
        style * sq(s[3][3] - intent.style) + continuity,
    ];
    if continuing && !incumbent && pose > 0.0 && sum(terms) < limit {
        terms[1] = pose * pose_cost(s, reference, rate(s, speed), previous_rate);
    }
    terms
}

fn sum(c: V4) -> f32 {
    c[0] + c[1] + c[2] + c[3]
}

fn sample_pose(bank: &[Sample], index: usize, at: f32) -> (usize, Sample) {
    let [clip, _, duration, _] = bank[index][0];
    let mut i = index;
    if at < bank[i][0][1] {
        while i > 0 && bank[i - 1][0][0] == clip && at < bank[i][0][1] {
            i -= 1;
        }
    }
    while i + 1 < bank.len() && bank[i + 1][0][0] == clip && bank[i + 1][0][1] <= at {
        i += 1;
    }
    let mut j = i + 1;
    let end = if j < bank.len() && bank[j][0][0] == clip {
        bank[j][0][1]
    } else {
        j = i;
        while j > 0 && bank[j - 1][0][0] == clip {
            j -= 1;
        }
        duration
    };
    let start = bank[i][0][1];
    let u = saturate((at - start) / (end - start).max(1e-5));
    let mut blended = bank[i];
    for k in 1..8 {
        blended[k] = lerp(bank[i][k], bank[j][k], u);
    }
    blended[0][1] = at;
    (i, blended)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wrist {
    last: V3,
    velocity: V3,
    offset: V3,
    derivative: V3,
    previous_base: V3,
    weight: f32,
    pub target: V4,
}

impl_bin_struct!(Wrist {
    last,
    velocity,
    offset,
    derivative,
    previous_base,
    weight,
    target
});

impl Wrist {
    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        base: V3,
        reach: V4,
        travel: f32,
        transition: bool,
        first: bool,
        anticipate: V3,
        dt: f32,
    ) -> (f32, f32) {
        let goal = lerp(base, xyz(reach), saturate(reach[3]));
        self.weight += 0.24 * (saturate(reach[3]) - self.weight);
        let prior = self.last;
        let diff = sub(goal, prior);
        if first {
            self.offset = [0.0; 3];
            self.derivative = [0.0; 3];
        } else {
            if transition {
                self.offset = sub(prior, goal);
                let entry = scale(sub(anticipate, base), (1.0 - saturate(reach[3])) / dt);
                self.derivative = sub(self.velocity, entry);
            } else {
                let adjustment = sub(
                    scale(sub(base, self.previous_base), 1.0 - saturate(reach[3])),
                    sub(goal, sub(prior, self.offset)),
                );
                self.offset = add(self.offset, adjustment);
            }
            // Exact critically damped evolution at 60 Hz (omega = 21 rad/s, exp(-21/60) = 0.7046881).
            let decay = libm::expf(-21.0 * dt);
            let slope = add(self.derivative, scale(self.offset, 21.0));
            self.offset = scale(add(self.offset, scale(slope, dt)), decay);
            self.derivative = scale(sub(self.derivative, scale(slope, 21.0 * dt)), decay);
        }
        self.last = add(goal, self.offset);
        self.previous_base = base;
        self.velocity = if first {
            [0.0; 3]
        } else {
            scale(sub(self.last, prior), 1.0 / dt)
        };
        let correction = sqrt_f32(len_sq(self.offset));
        let mix = saturate(0.14 + 0.10 * travel + self.weight + 6.0 * correction);
        self.target = [self.last[0], self.last[1], self.last[2], mix];
        (
            sqrt_f32(len_sq(diff)),
            sqrt_f32(len_sq(sub(self.last, prior))),
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    pub index: u32,
    pub clip: u32,
    pub seconds: f32,
    pub period: f32,
    pub rate: f32,
    pub contacts: u32,
    pub transition: u32,
    pub switches: u32,
    pub searched: u32,
    pub costs: V4,
    pub hands: [Wrist; 2],
    pub torso: V3,
    pub inertia: V4,
    last_search: u32,
    last_hold: u32,
    last_speed: f32,
    last_facing: V2,
    last_lead: V2,
    last_style: f32,
    last_grounded: u32,
}

impl_bin_struct!(Motion {
    index,
    clip,
    seconds,
    period,
    rate,
    contacts,
    transition,
    switches,
    searched,
    costs,
    hands,
    torso,
    inertia,
    last_search,
    last_hold,
    last_speed,
    last_facing,
    last_lead,
    last_style,
    last_grounded
});

impl Motion {
    pub fn update(&mut self, tick: u32, dt: f32, bank: &[Sample], intent: &Intent) {
        let speed = sqrt_f32(len_sq(intent.velocity));
        let first = self.period <= 0.0
            || self.index as usize >= bank.len()
            || bank[self.index as usize][0][0] != self.clip as f32
            || bank[self.index as usize][0][2] != self.period;
        let mut index = self.index as usize;
        let mut current = [[0.0; 4]; 8];
        if !first {
            self.seconds += dt * self.rate;
            self.seconds %= self.period;
            (index, current) = sample_pose(bank, index, self.seconds);
        }
        self.transition = 0;
        self.searched = 0;
        if first
            || tick.wrapping_sub(self.last_search) >= intent.interval
            || (speed - self.last_speed).abs() > 0.26
            || intent.hold != self.last_hold
            || intent.supported as u32 != self.last_grounded
            || (intent.style - self.last_style).abs() > 0.15
            || len_sq(sub(intent.facing, self.last_facing)) > 0.04
            || len_sq(sub(intent.path[2], self.last_lead)) > 0.04
        {
            let mut cost = if first {
                [f32::MAX, 0.0, 0.0, 0.0]
            } else {
                score(
                    &current,
                    speed,
                    intent,
                    &current,
                    true,
                    self.rate,
                    true,
                    f32::MAX,
                )
            };
            let mut best = None;
            for (i, s) in bank.iter().enumerate() {
                let c = score(
                    s,
                    speed,
                    intent,
                    &current,
                    !first,
                    self.rate,
                    false,
                    sum(cost),
                );
                if sum(c) + 1e-6 < sum(cost) {
                    best = Some(i);
                    cost = c;
                }
            }
            if let Some(i) = best {
                index = i;
                current = bank[i];
                self.seconds = current[0][1];
                self.period = current[0][2];
                self.clip = current[0][0] as u32;
                self.transition = 1;
                if !first {
                    self.switches = self.switches.wrapping_add(1);
                }
            }
            self.costs = cost;
            self.last_search = tick;
            self.last_speed = speed;
            self.last_hold = intent.hold;
            self.last_grounded = intent.supported as u32;
            self.last_style = intent.style;
            self.last_facing = intent.facing;
            self.last_lead = intent.path[2];
            self.searched = bank.len() as u32;
        }
        self.index = index as u32;
        self.contacts = if intent.supported {
            current[0][3] as u32
        } else {
            0
        };
        self.rate = rate(&current, speed);
        let upcoming = if self.transition > 0 && !first {
            sample_pose(bank, index, (self.seconds + dt * self.rate) % self.period).1
        } else {
            current
        };
        let phase = self.seconds / self.period.max(1e-4);
        let pace = saturate(speed * 0.37);
        let breath = wave((tick % 246) as f32 / 246.0);
        let anticipatory = 0.23 * intent.facing[0] + 0.048 * intent.path[2][0];
        let goal = [
            anticipatory.clamp(-0.32, 0.32) + wave(phase) * pace * 0.036,
            1.0,
            0.049 * intent.velocity[1].clamp(-3.5, 3.5) + 0.013 * breath,
        ];
        self.torso = if first {
            goal
        } else {
            lerp(self.torso, goal, 0.18)
        };
        self.inertia = [0.0; 4];
        for i in 0..2 {
            let swing = if i == 0 { 1.0 } else { -1.0 };
            let offset = [
                swing * 0.019 * pace,
                0.008 * breath + 0.044 * pace,
                0.045 * pace * wave(phase) * swing,
            ];
            let base = add(xyz(current[6 + i]), offset);
            let entry = add(xyz(upcoming[6 + i]), offset);
            let (gap, actual) = self.hands[i].update(
                base,
                intent.reach[i],
                pace,
                self.transition > 0,
                first,
                entry,
                dt,
            );
            if self.transition > 0 && !first {
                self.inertia[2 * i] = gap;
                self.inertia[2 * i + 1] = actual;
            }
        }
    }
}

/// Persistent per-performer runtime track (unbounded `BTreeMap` replaces legacy 16-slot array).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PerformerTrack {
    pub tick: u32,
    pub bank: Option<String>,
    pub status: u32,
    pub motion: Motion,
    pub face: Face,
}

impl_bin_struct!(PerformerTrack {
    tick,
    bank,
    status,
    motion,
    face
});

impl PerformerTrack {
    pub fn to_inspect_json(&self, available: bool) -> Value {
        let m = &self.motion;
        json!({
            "available": available,
            "status": self.status,
            "solvedTick": self.tick,
            "clip": m.clip,
            "seconds": m.seconds,
            "period": m.period,
            "phase": m.seconds / m.period.max(0.001),
            "rate": m.rate,
            "contacts": m.contacts,
            "sample": m.index,
            "searched": m.searched,
            "costs": m.costs,
            "switches": m.switches,
            "transition": m.transition != 0,
            "handL": m.hands[0].target,
            "handR": m.hands[1].target,
            "torso": m.torso,
            "focus": self.face.focus,
            "mouth": self.face.mouth,
            "expression": self.face.expression,
            "eyes": self.face.eyes,
            "inertia": m.inertia,
        })
    }
}

/// Advance all `Performer` actors during `PrePhysics`.
pub fn update_performers(
    tick: u32,
    dt: f32,
    seed: u32,
    banks: &BTreeMap<String, MotionBankComponent>,
    performers: &mut BTreeMap<String, PerformerComponent>,
    tracks: &mut BTreeMap<String, PerformerTrack>,
) {
    tracks.retain(|id, _| performers.contains_key(id));
    for (id, perf) in performers.iter_mut() {
        let track = tracks.entry(id.clone()).or_default();
        let asset = perf.bank.as_deref();
        let extracted = asset
            .and_then(|bank_id| banks.get(bank_id))
            .and_then(extract_bank);
        let usable = extracted.is_some();
        let fresh = track.tick == 0 || track.bank.as_deref() != asset;
        if fresh || !usable {
            track.motion = Motion::default();
        }
        if let Some(samples) = &extracted {
            let path = if perf.manual_path {
                perf.path
            } else {
                [0.2, 0.4, 0.7].map(|k| scale(perf.velocity, k))
            };
            let intent = Intent {
                velocity: perf.velocity,
                path,
                facing: normalized(perf.facing, [0.0, 1.0]),
                weights: perf.weights,
                style: perf.style,
                hold: perf.hold_feet,
                supported: perf.grounded,
                interval: perf.interval.max(1),
                reach: [perf.reach_l, perf.reach_r],
            };
            track.motion.update(tick, dt, samples, &intent);
        }
        let seconds = tick.saturating_sub(perf.speech_tick) as f32 * dt * perf.speech_rate;
        let (mouth, _, valid_speech) = speech::articulate(seconds, &perf.speech);
        let actor_key = fnv1a_32(id);
        track.face.drive(
            tick,
            seed ^ actor_key,
            perf.gaze,
            perf.mood,
            perf.auto_blink,
            perf.blink,
            if tick >= perf.speech_tick {
                mouth
            } else {
                [0.0; 4]
            },
            fresh,
        );
        track.tick = tick;
        track.bank = perf.bank.clone();
        track.status = if asset.is_none() {
            1
        } else if !usable {
            2
        } else {
            0
        };
        if !valid_speech {
            track.status |= 4;
        }

        // Write solved outputs back to PerformerComponent.
        let m = &track.motion;
        perf.status = track.status;
        perf.solved_tick = track.tick;
        perf.clip = m.clip;
        perf.seconds = m.seconds;
        perf.period = m.period;
        perf.phase = m.seconds / m.period.max(0.001);
        perf.rate = m.rate;
        perf.contacts = m.contacts;
        perf.sample = m.index;
        perf.searched = m.searched;
        perf.costs = m.costs;
        perf.switches = m.switches;
        perf.transition = m.transition != 0;
        perf.hand_l = m.hands[0].target;
        perf.hand_r = m.hands[1].target;
        perf.torso = m.torso;
        perf.focus = track.face.focus;
        perf.mouth = track.face.mouth;
        perf.expression = track.face.expression;
        perf.eyes = track.face.eyes;
        perf.inertia = m.inertia;
    }
}
