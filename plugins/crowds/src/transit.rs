//! Explicit logical pedestrian strips (`stream`), planar two-way crossings (`junction`),
//! barriers, redirects, and decorative audience banks (`audience`).
//!
//! Uses dynamic `Vec` storage sized from `CrowdsBudgets` while preserving exact GPU
//! `district` and `drawRows` packet layouts for `district.wgsl`.

use crate::junction::{Arm, Zone};
use crate::math::{DT, Row, V, ZERO, add, det_xz, dot, flat, length, mul, noise, row, side, sub, unit};
use crate::schema::{
    DEFAULT_MAX_AMBIENT, DEFAULT_MAX_LOGICAL, DEFAULT_MAX_MEMBERS, DEFAULT_MAX_STREAMS,
};
use crate::sim::Ack;
use serde_json::{Value, json};
use world::plugin::shift_place;

pub const GPU_STREAMS: usize = 8;
pub const DISTRICT_HEAD: usize = 8 + 5 * GPU_STREAMS; // 48 vec4f header rows
pub const DRAW_LAYERS: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lane {
    pub first: u32,
    pub n: u32,
    pub columns: u32,
    pub created: u32,
    pub seed: u32,
    pub stride: u32,
    pub origin: V,
    pub heading: V,
    pub step: [f32; 2],
    pub travel: f32,
    pub speed: [f32; 2],
    pub accel: f32,
    pub radius: f32,
    pub tint: V,
    pub film_ids: bool,
    pub closed: u32,
    pub stop: f32,
    pub revision: u32,
    pub changed: u32,
    pub replans: u32,
    pub checked: u32,
    pub updated: u32,
    pub age: u32,
    pub held: u32,
    pub reached: u32,
    pub busiest: u32,
    pub least: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct District {
    pub max_logical: usize,
    pub max_ambient: usize,
    pub max_streams: usize,
    pub base_id: u32,
    pub balance: Vec<Vec<[u16; 2]>>,
    /// Header rows `[0..DISTRICT_HEAD]` + logical traveller rows `[DISTRICT_HEAD..]`.
    pub records: Vec<Row>,
    pub lanes: Vec<Lane>,
    pub n: u32,
    pub ambient: u32,
    pub paused: u32,
    pub arms: Vec<Arm>,
    pub zones: Vec<Zone>,
    pub integrated: u32,
    pub had_gpu_data: bool,
}

impl Default for District {
    fn default() -> Self {
        Self::with_capacities(
            DEFAULT_MAX_LOGICAL,
            DEFAULT_MAX_AMBIENT,
            DEFAULT_MAX_STREAMS,
            DEFAULT_MAX_MEMBERS as u32 + 1,
        )
    }
}

#[inline]
fn phase(column: u32, stride: u32, tick: u32) -> u32 {
    (tick + column) % stride.max(1)
}

#[inline]
fn lane_position(l: &Lane, i: u32, d: f32) -> V {
    let x = ((i % l.columns) as f32 - 0.5 * (l.columns - 1) as f32) * l.step[0];
    add(l.origin, add(mul(side(l.heading), x), mul(l.heading, d)))
}

impl District {
    pub fn with_capacities(
        max_logical: usize,
        max_ambient: usize,
        max_streams: usize,
        base_id: u32,
    ) -> Self {
        let max_streams = max_streams.max(1);
        let max_zones = (max_streams / 2).max(1);
        Self {
            max_logical,
            max_ambient,
            max_streams,
            base_id,
            balance: vec![vec![[0u16; 2]; 256]; max_streams],
            records: vec![[0.0; 4]; DISTRICT_HEAD],
            lanes: vec![Lane::default(); max_streams],
            n: 0,
            ambient: 0,
            paused: 0,
            arms: vec![Arm::default(); max_streams],
            zones: vec![Zone::default(); max_zones],
            integrated: 0,
            had_gpu_data: false,
        }
    }

    /// Move the seats, the lanes and the crossings, and the rows made from them.
    pub fn shift(&mut self, delta: V) {
        if self.ambient != 0 {
            shift_place(&mut self.records[1], delta);
        }
        for (index, lane) in self.lanes.iter_mut().enumerate().filter(|(_, l)| l.n != 0) {
            shift_place(&mut lane.origin, delta);
            if index < GPU_STREAMS {
                shift_place(&mut self.records[8 + index * 5], delta);
            }
        }
        for zone in self.zones.iter_mut().filter(|z| z.pair != [0; 2]) {
            shift_place(&mut zone.center, delta);
        }
    }

    pub fn pause(&mut self, value: u32) {
        self.paused = value;
    }

    pub fn set_audience(
        &mut self,
        count: u32,
        columns: u32,
        origin: V,
        step: V,
        tint: V,
        seated: bool,
        film_ids: bool,
    ) -> Ack {
        if count as usize > self.max_ambient {
            return Err((6, self.max_ambient as u32));
        }
        if columns == 0 || columns > 1000 {
            return Err((4, columns));
        }
        if step[0].abs() < 0.48 || step[2].abs() < 0.52 {
            return Err((8, columns));
        }
        self.records[1] = row(origin, count as f32);
        self.records[2] = row(step, columns as f32);
        self.records[3] = row(tint, if seated { 1.0 } else { 0.0 });
        self.ambient = count;
        self.records[4][0] = if film_ids { 1.0 } else { 0.0 };
        Ok(count)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_stream(
        &mut self,
        stream: usize,
        count: u32,
        columns: u32,
        origin: V,
        direction: V,
        spacing: [f32; 2],
        distance: f32,
        speed: [f32; 2],
        acceleration: f32,
        radius: f32,
        stride: u32,
        seed: u32,
        tint: V,
        film_ids: bool,
        tick: u32,
    ) -> Ack {
        if stream == 0 || stream > self.max_streams {
            return Err((6, self.max_streams as u32));
        }
        let index = stream - 1;
        let heading = unit(flat(direction));
        if self.lanes[index].n != 0 {
            return Err((15, stream as u32));
        }
        if (self.n as usize) + (count as usize) > self.max_logical {
            return Err((6, self.max_logical as u32));
        }
        if spacing[0] < radius * 2.0 + 0.04
            || spacing[1] < radius * 2.0 + 0.04
            || columns == 0
            || columns > 256
            || columns > count
        {
            return Err((8, columns));
        }
        if speed[0] > speed[1] || length(heading) < 0.99 {
            return Err((4, columns));
        }

        let first = self.n + self.base_id;
        self.lanes[index] = Lane {
            first,
            n: count,
            columns,
            created: tick,
            seed,
            stride: stride.max(1),
            origin,
            heading,
            step: spacing,
            travel: distance,
            speed,
            accel: acceleration,
            radius,
            tint,
            film_ids,
            revision: 1,
            changed: tick,
            least: spacing[1],
            ..Default::default()
        };
        let variability = (spacing[1] - 2.0 * radius - 0.04) * 0.62;
        let start_row = DISTRICT_HEAD + self.n as usize;
        let needed = start_row + count as usize;
        if self.records.len() < needed {
            self.records.resize(needed, [0.0; 4]);
        }
        for i in 0..count {
            let home = -((i / columns) as f32) * spacing[1];
            let jitter = noise((first + i) ^ seed) * variability;
            self.records[start_row + i as usize] = [home, 0.0, home + distance + jitter, 0.0];
        }
        if index < GPU_STREAMS {
            self.records[5 + index / 4][index % 4] = if film_ids { 1.0 } else { 0.0 };
        }
        self.n += count;
        Ok(first)
    }

    pub fn connect_junction(
        &mut self,
        stream_a: usize,
        stream_b: usize,
        quantum: u32,
        clearance: f32,
        tick: u32,
    ) -> Ack {
        if stream_a == 0
            || stream_a > self.max_streams
            || stream_b == 0
            || stream_b > self.max_streams
        {
            return Err((1, stream_a as u32));
        }
        let i = (stream_a - 1).min(stream_b - 1);
        let j = (stream_a - 1).max(stream_b - 1);
        let pair = [i as u32 + 1, j as u32 + 1];
        if i == j {
            return Err((4, pair[0]));
        }
        for k in [i, j] {
            let l = &self.lanes[k];
            let id = k as u32 + 1;
            if l.n == 0 {
                return Err((1, id));
            }
            if self.arms[k].zone != 0 {
                return Err((15, id));
            }
            if l.stride != 1 {
                return Err((21, id));
            }
        }
        let a = self.lanes[i];
        let b = self.lanes[j];
        let delta = sub(b.origin, a.origin);
        let sine = det_xz(a.heading, b.heading);
        if delta[1].abs() > 0.02 || sine.abs() < 0.1 {
            return Err((21, pair[0]));
        }
        let distance = [
            det_xz(delta, b.heading) / sine,
            det_xz(delta, a.heading) / sine,
        ];
        let center = add(a.origin, mul(a.heading, distance[0]));
        let cosine = dot(a.heading, b.heading).abs();
        let Some(slot) = self.zones.iter().position(|z| z.pair[0] == 0) else {
            return Err((6, self.zones.len() as u32));
        };
        let margin = clearance + a.radius + b.radius + 0.05;
        let half_w = |lane: &Lane| 0.5 * (lane.columns - 1) as f32 * lane.step[0];
        let widths = [half_w(&a), half_w(&b)];
        let mut new_arms = [Arm::default(); 2];
        for k in 0..2 {
            let id = pair[k];
            let l = &self.lanes[(id - 1) as usize];
            let half = (widths[1 - k] + widths[k] * cosine + margin) / sine.abs();
            let lo = distance[k] - half;
            let hi = distance[k] + half;
            if lo <= 0.01 || hi >= l.travel || (l.closed != 0 && l.stop >= lo) {
                return Err((22, id));
            }
            let trigger = (lo - 0.6 * l.speed[1]).max(lo * 0.2);
            let base = DISTRICT_HEAD + (l.first - self.base_id) as usize;
            for c in 0..l.columns {
                let back = c + ((l.n - 1 - c) / l.columns) * l.columns;
                if self.records[base + c as usize][0] >= trigger
                    || self.records[base + back as usize][2] <= hi + 0.02
                {
                    return Err((22, id));
                }
            }
            new_arms[k] = Arm {
                zone: slot as u32 + 1,
                other: pair[1 - k],
                lo,
                hi,
                trigger,
                ..Default::default()
            };
        }
        self.zones[slot] = Zone {
            pair,
            center,
            clearance,
            quantum: quantum.max(1),
            ..Default::default()
        };
        self.arms[i] = new_arms[0];
        self.arms[j] = new_arms[1];
        for k in [i, j] {
            let l = &mut self.lanes[k];
            l.revision += 1;
            l.changed = tick;
        }
        Ok(slot as u32 + 1)
    }

    pub fn set_admission(&mut self, stream: usize, open: bool, tick: u32) -> Ack {
        if stream == 0 || stream > self.max_streams {
            return Err((1, stream as u32));
        }
        let index = stream - 1;
        let a = &mut self.arms[index];
        if a.zone == 0 {
            return Err((1, stream as u32));
        }
        let closed = u32::from(!open);
        if a.closed != closed {
            a.closed = closed;
            let l = &mut self.lanes[index];
            l.revision += 1;
            l.replans += l.n.saturating_sub(a.entered);
            l.changed = tick;
        }
        Ok(self.lanes[index].revision)
    }

    pub fn set_barrier(&mut self, stream: usize, distance: f32, closed: bool, tick: u32) -> Ack {
        if stream == 0 || stream > self.max_streams {
            return Err((1, stream as u32));
        }
        let index = stream - 1;
        let l = &mut self.lanes[index];
        if l.n == 0 {
            return Err((1, stream as u32));
        }
        if distance < l.radius || distance > l.travel {
            return Err((4, stream as u32));
        }
        if self.arms[index].zone != 0 && closed && distance >= self.arms[index].lo {
            return Err((22, stream as u32));
        }
        let closed_u = u32::from(closed);
        if l.closed != closed_u || l.stop != distance {
            l.closed = closed_u;
            l.stop = distance;
            l.changed = tick;
            l.revision += 1;
            l.replans += l.n.saturating_sub(l.reached);
        }
        Ok(l.revision)
    }

    pub fn redirect(&mut self, stream: usize, id: u32, goal: f32) -> Ack {
        if stream == 0 || stream > self.max_streams {
            return Err((1, id));
        }
        let index = stream - 1;
        let l = &mut self.lanes[index];
        if l.n == 0 || id < l.first || id >= l.first + l.n {
            return Err((1, id));
        }
        if self.arms[index].zone != 0 && goal <= self.arms[index].hi + 0.02 {
            return Err((22, id));
        }
        let local = id - l.first;
        let k = (id - self.base_id) as usize + DISTRICT_HEAD;
        let gap = l.radius * 2.0 + 0.04;
        if goal < self.records[k][0]
            || (local >= l.columns && goal > self.records[k - l.columns as usize][2] - gap)
            || (local + l.columns < l.n && goal < self.records[k + l.columns as usize][2] + gap)
        {
            return Err((8, id));
        }
        self.records[k][2] = goal;
        self.records[k][3] = 0.0;
        l.replans += 1;
        l.revision += 1;
        Ok(id)
    }

    pub fn advance(&mut self, tick: u32) {
        let active = (self.n + self.ambient) as usize;
        if active == 0 {
            if self.had_gpu_data || self.records[0][1] > 0.0 {
                self.records[0] = [0.0; 4];
                self.had_gpu_data = false;
            }
            return;
        }
        self.had_gpu_data = true;
        self.integrated = tick;
        if self.paused == 0 {
            for z in &mut self.zones {
                if z.pair[0] != 0 {
                    z.decide(&mut self.arms);
                }
            }
        }
        self.records[0] = [self.n as f32, self.ambient as f32, tick as f32, 0.0];
        for (index, l) in self.lanes.iter_mut().enumerate() {
            if l.n == 0 {
                continue;
            }
            let arm = &mut self.arms[index];
            let controlled = arm.zone != 0 && self.paused == 0;
            if controlled {
                arm.reset();
            }
            l.updated = 0;
            l.checked = 0;
            l.age = 0;
            l.held = 0;
            l.reached = 0;
            l.busiest = 0;
            let gap = 2.0 * l.radius + 0.04;
            let age = tick.saturating_sub(l.created);
            for column in 0..l.columns {
                let lag = phase(column, l.stride, age).min(age);
                l.age = l.age.max(lag);
                let count = &mut self.balance[index][column as usize];
                if lag > 0 && self.paused == 0 {
                    l.held += count[0] as u32;
                    l.reached += count[1] as u32;
                    l.busiest = l.busiest.max(count[0] as u32);
                    continue;
                }
                let before = l.reached;
                let dt = l.stride.min(age.max(1)) as f32 * DT;
                let mut upper = 1.0e8f32;
                let mut i = column;
                let mut backlog = 0u32;
                while i < l.n {
                    let id = l.first + i;
                    let sample = &mut self.records[DISTRICT_HEAD + (id - self.base_id) as usize];
                    if sample[3] <= 0.0 {
                        l.updated += 1;
                        let desired = sample[2];
                        let current = sample[0];
                        let mut goal = desired.min(upper);
                        if l.closed != 0 && current < l.stop {
                            goal = goal.min(l.stop - l.radius);
                        }
                        if controlled && arm.grant == 0 && current <= arm.lo {
                            goal = goal.min(arm.lo);
                        }
                        let max_speed = l.speed[0]
                            + (l.speed[1] - l.speed[0]) * noise(l.seed ^ id.wrapping_mul(271));
                        let velocity = (sample[1] + dt * l.accel).min(max_speed);
                        let advance = if self.paused != 0 {
                            0.0
                        } else {
                            (velocity * dt).min((goal - current).max(0.0))
                        };
                        sample[0] += advance;
                        if controlled && current < arm.hi {
                            if arm.grant == 0 && current <= arm.lo {
                                sample[0] = sample[0].min(arm.lo);
                            }
                            arm.observe(current, sample, l.closed == 0 || sample[0] >= l.stop);
                        }
                        sample[1] = advance / dt;
                        if desired - sample[0] <= 0.0001 {
                            sample[3] = tick as f32;
                            sample[1] = 0.0;
                        }
                        if i >= l.columns {
                            l.checked += 1;
                            l.least = l.least.min(upper + gap - sample[0]);
                        }
                    }
                    if sample[3] > 0.0 {
                        l.reached += 1;
                    } else if sample[1] < 0.018 {
                        l.held += 1;
                        backlog += 1;
                    }
                    upper = sample[0] - gap;
                    i += l.columns;
                }
                *count = [
                    backlog.min(u16::MAX as u32) as u16,
                    (l.reached - before).min(u16::MAX as u32) as u16,
                ];
                l.busiest = l.busiest.max(backlog);
            }
            if index < GPU_STREAMS {
                let h = 8 + index * 5;
                self.records[h] = row(l.origin, (l.first - self.base_id) as f32);
                self.records[h + 1] = row(l.heading, l.n as f32);
                self.records[h + 2] =
                    [l.step[0], l.columns as f32, l.stride as f32, age as f32];
                self.records[h + 3] = row(l.tint, l.radius);
                self.records[h + 4] = [
                    l.closed as f32,
                    l.stop,
                    l.revision as f32,
                    l.checked as f32,
                ];
            }
        }
    }

    /// Build dense GPU district buffer slice & dense `drawRows` index table.
    pub fn build_gpu_packets(&self, out_district: &mut Vec<Row>, out_draw_rows: &mut Vec<u32>) {
        let active = (self.n + self.ambient) as usize;
        out_district.clear();
        out_draw_rows.clear();
        if active == 0 {
            return;
        }
        let end = (DISTRICT_HEAD + self.n as usize).min(self.records.len());
        out_district.extend_from_slice(&self.records[..end]);
        let used = active.div_ceil(DRAW_LAYERS);
        out_draw_rows.reserve(used);
        for i in 0..used {
            out_draw_rows.push(i as u32);
        }
    }

    pub fn query_crossing(&self, stream: usize, tick: u32) -> Value {
        let index = stream.saturating_sub(1);
        let a = self.arms.get(index).copied().unwrap_or_default();
        let zone = if a.zone == 0 {
            Zone::default()
        } else {
            self.zones
                .get((a.zone - 1) as usize)
                .copied()
                .unwrap_or_default()
        };
        json!({
            "integrated": self.integrated,
            "other": a.other,
            "owner": zone.owner,
            "token": zone.token,
            "draining": zone.draining != 0,
            "quantum": zone.quantum,
            "elapsed": zone.elapsed,
            "center": zone.center,
            "section": [a.lo, a.hi],
            "clearance": zone.clearance,
            "open": a.zone != 0 && a.closed == 0,
            "grant": a.grant != 0 && a.closed == 0 && self.paused == 0,
            "inside": a.entered.saturating_sub(a.exited),
            "admitted": a.entered,
            "exited": a.exited,
            "grants": a.grants,
            "demand": a.demand,
            "waiting": a.waiting,
            "oldest": a.oldest,
            "peak": a.peak,
            "checks": a.checks,
            "tick": tick,
        })
    }

    pub fn query_population(&self, stream: usize, tick: u32) -> Value {
        let l = self
            .lanes
            .get(stream.saturating_sub(1))
            .copied()
            .unwrap_or_default();
        json!({
            "integrated": self.integrated,
            "count": l.n,
            "first": l.first,
            "columns": l.columns,
            "tier": if l.stride > 1 { 3u32 } else { 2u32 },
            "stride": l.stride,
            "logical": self.n,
            "ambient": self.ambient,
            "revision": l.revision,
            "replans": l.replans,
            "checks": l.checked,
            "updated": l.updated,
            "age": l.age,
            "waiting": l.held,
            "arrived": l.reached,
            "longest": l.busiest,
            "minimum": l.least,
            "tick": tick,
        })
    }

    pub fn query_pedestrians(&self, stream: usize, offset: u32, tick: u32) -> Value {
        let l = self
            .lanes
            .get(stream.saturating_sub(1))
            .copied()
            .unwrap_or_default();
        let mut ids = [0u32; 32];
        let mut positions = [ZERO; 32];
        let mut goals = [ZERO; 32];
        let mut data = [[0.0f32; 4]; 32];
        let mut held = [0u32; 32];
        for j in 0..32 {
            let local = offset + j as u32;
            if local >= l.n {
                break;
            }
            let id = l.first + local;
            let rec_idx = DISTRICT_HEAD + (id - self.base_id) as usize;
            let q = self.records.get(rec_idx).copied().unwrap_or([0.0; 4]);
            let age = self.integrated.saturating_sub(l.created);
            ids[j] = id;
            held[j] = (-q[3]).max(0.0) as u32;
            positions[j] = lane_position(&l, local, q[0]);
            goals[j] = lane_position(&l, local, q[2]);
            data[j] = [
                q[1],
                q[2] - q[0],
                phase(local % l.columns.max(1), l.stride, age).min(age) as f32,
                q[3].max(0.0),
            ];
        }
        json!({
            "integrated": self.integrated,
            "ids": ids,
            "positions": positions,
            "goals": goals,
            "state": data,
            "heldTicks": held,
            "tick": tick,
        })
    }
}
