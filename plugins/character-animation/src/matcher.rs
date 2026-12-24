//! Shared paged motion-matching library (`Library` + `MotionPage` + optional `ContactIndex`),
//! per-actor `Mover` / `MotionDetails` C¹ Hermite inertialization, crowd `Follower`s,
//! bounded root `Warp`, and `intent` / `match` / `clocks` Psychoscript methods.

use crate::math::{
    ActorPose, FORWARD, V3, V4, actor_pose, add, fnv1a_32, hash_u32, hypot_f32, len_sq, length,
    limited, normalized, rot, row, saturate, scale, signed_angle_2d, sq, sqrt_f32, sub, xyz,
};
use crate::schema::{
    AdaptationComponent, ContactIndexComponent, FollowerComponent, LibraryComponent,
    MAX_LIBRARY_PAGES, MAX_LIBRARY_POINTS, MAX_RIG_CHAINS, MotionDetailsComponent,
    MotionPageComponent, MoverComponent, PostureComponent, RigComponent, WarpComponent,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::Result;
use world::arcade::Presentation;
use world::physics::Physics;

type Sample = Vec<V4>;
type MoverState = [V4; 6];

#[inline]
pub(crate) fn vel_block_offset(points: usize) -> usize {
    if points <= 8 { 8 } else { points }
}

#[inline]
pub(crate) fn sample_stride(points: usize) -> usize {
    let base = vel_block_offset(points);
    4 + base + base.div_ceil(2)
}

#[inline]
fn history_len(points: usize) -> usize {
    let base = vel_block_offset(points);
    base + base.div_ceil(2)
}

fn vel(s: &[V4], i: usize, vel_base: usize) -> V3 {
    let k = (i % 2) * 2;
    let vrow = s.get(vel_base + i / 2).copied().unwrap_or([0.0; 4]);
    let vy = s.get(i).map_or(0.0, |v| v[3]);
    [vrow[k], vy, vrow[k + 1]]
}

fn damped(dp: V3, dv: V3, u: f32, duration: f32) -> (V3, V3) {
    let t = saturate(u);
    let y = 1.0 - t;
    let d = add(
        scale(dp, y * y * (1.0 + 2.0 * t)),
        scale(dv, t * y * y * duration),
    );
    let v = add(
        scale(dp, -6.0 * t * y / duration),
        scale(dv, y * (1.0 - 3.0 * t)),
    );
    (d, v)
}

#[derive(Clone, Copy, Default)]
struct Candidate {
    clip: u32,
    page: usize,
    index: usize,
    local: usize,
    score: f32,
    costs: [V4; 2],
}

impl Candidate {
    fn wins(&self, other: &Self) -> bool {
        other.clip == 0
            || self.score < other.score
            || (self.score == other.score && (self.clip, self.index) < (other.clip, other.index))
    }

    fn pair(&self) -> V4 {
        [
            self.clip as f32,
            self.index as f32,
            self.score,
            self.page as f32,
        ]
    }
}

#[derive(Default)]
struct Choice {
    top: [Candidate; 4],
    data: Sample,
    rejected: [V4; 2],
    examined: u32,
    reason: u32,
    correction: [V4; 2],
}

impl Choice {
    fn insert(&mut self, c: Candidate, sample: &Sample) {
        self.examined += 1;
        let mut j = 4;
        while j > 0 && c.wins(&self.top[j - 1]) {
            j -= 1;
        }
        if j == 4 {
            return;
        }
        for i in ((j + 1)..4).rev() {
            self.top[i] = self.top[i - 1];
        }
        self.top[j] = c;
        if j == 0 {
            self.data = sample.clone();
        }
    }

    fn alternatives(&self) -> [V4; 3] {
        [self.top[1].pair(), self.top[2].pair(), self.top[3].pair()]
    }
}

fn support_pose(
    actor_id: &str,
    points: usize,
    mover_source_tick: u32,
    history: &mut [V4],
    adaptations: &BTreeMap<String, AdaptationComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    rigs: &BTreeMap<String, RigComponent>,
) {
    let Some(ad) = adaptations.get(actor_id) else {
        return;
    };
    if ad.owned == 0 || !ad.apply_contacts {
        return;
    }
    let Some(posture) = postures.get(actor_id) else {
        return;
    };
    if mover_source_tick == 0
        || mover_source_tick != posture.solved_tick
        || mover_source_tick != ad.source_tick
    {
        return;
    }
    let Some(rig) = posture.rig.as_deref().and_then(|r| rigs.get(r)) else {
        return;
    };
    let count = rig.chains.len().min(MAX_RIG_CHAINS);
    for i in 0..count {
        if i >= 32 || ad.owned & (1u32 << i) == 0 {
            continue;
        }
        let point = ad.landmarks.get(i).copied().unwrap_or(0) as usize;
        let chain = rig.chains[i];
        let joint = chain[2] as usize;
        let target_w = posture.targets.get(i).map_or(0.0, |t| t[3]);
        if chain[3] == 1.0
            && target_w >= 0.999
            && (1..=points).contains(&point)
            && let Some(pos) = posture.achieved.get(joint)
            && let Some(old) = history.get_mut(point - 1)
        {
            let shift_i = ad.shift.get(i).copied().unwrap_or([0.0; 4]);
            let position = sub(xyz(*pos), xyz(shift_i));
            *old = row(position, old[3]);
        }
    }
}

fn validate_library(
    lib: &LibraryComponent,
    contact_idx: Option<&ContactIndexComponent>,
) -> bool {
    let n = lib.count as usize;
    let pts = lib.points as usize;
    if n == 0 || n > MAX_LIBRARY_PAGES || pts == 0 || pts > MAX_LIBRARY_POINTS {
        return false;
    }
    if lib.pages.len() < n
        || lib.tags.len() < n
        || lib.format.len() < n
        || lib.centroid.len() < n
        || lib.span.len() < n
    {
        return false;
    }
    for i in 0..n {
        let f = lib.format[i];
        let common_bad = contact_idx.is_some_and(|ci| {
            ci.common
                .get(i)
                .is_some_and(|&c| c & !(lib.tags[i][3] as u32) != 0)
        });
        if lib.pages[i].as_deref().is_none_or(str::is_empty)
            || common_bad
            || lib.tags[i][0] < 1.0
            || f[0] < 1.0
            || f[0] > 16.0
            || f[1] < 0.0
            || !(0.01..=120.0).contains(&f[2])
            || f[3] < f[0] + f[1]
        {
            return false;
        }
    }
    true
}

fn page_sample(
    lib: &LibraryComponent,
    pages: &BTreeMap<String, MotionPageComponent>,
    page_idx: usize,
    local: usize,
) -> Option<Sample> {
    let page_id = lib.pages.get(page_idx)?.as_deref()?;
    let page = pages.get(page_id)?;
    let stride = sample_stride(lib.points as usize);
    let start = local * stride;
    if start + stride > page.samples.len() {
        return None;
    }
    Some(page.samples[start..start + stride].to_vec())
}

fn ongoing(lib: &LibraryComponent, prev: &MoverState) -> Option<(usize, usize)> {
    let n = lib.count as usize;
    let clip = prev[0][0];
    let k = (prev[3][2] as usize).wrapping_sub(1);
    if clip == 0.0 || k >= n || lib.tags[k][0] != clip {
        return None;
    }
    let f = lib.format[k];
    let index = ((prev[0][2] * f[2] + 0.5) as usize).min((f[3] as usize).saturating_sub(1));
    let j = k.checked_sub(f[1] as usize / 16)? + index / 16;
    if j >= n || lib.tags[j][0] != clip || index % 16 >= lib.format[j][0] as usize {
        return None;
    }
    Some((j, index % 16))
}

#[allow(clippy::too_many_arguments)]
fn search_library(
    actor_id: &str,
    mover: &MoverComponent,
    lib: &LibraryComponent,
    contact_idx: Option<&ContactIndexComponent>,
    pages: &BTreeMap<String, MotionPageComponent>,
    req: &MoverState,
    prev: &MoverState,
    details: Option<&MotionDetailsComponent>,
    adaptations: &BTreeMap<String, AdaptationComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    rigs: &BTreeMap<String, RigComponent>,
    out: &mut Choice,
) -> bool {
    let n_pages = lib.count as usize;
    let points = lib.points as usize;
    let mut weights = mover.weight;
    if weights == [[0.0; 4]; 2] {
        weights = [[1.0, 0.9, 1.0, 0.7], [1.2, 0.27, 0.45, 2.0]];
    }
    let [pose_w, velocity_w, path_w, heading_w] = weights[0];
    let [contact_w, switch_w, derivative_w, distance_w] = weights[1];
    let [vx, vz, dx, dz] = req[0];
    let dir = normalized([dx, dz], [0.0, 1.0]);
    let [style, action, hold, dist] = req[3];
    let must = hold as u32;
    let full = details.is_some();
    let vel_base = vel_block_offset(points);
    let hist_len = history_len(points);
    let history: Vec<V4> = if let Some(d) = details {
        let mut prior = d.history.clone();
        if prior.len() < hist_len {
            prior.resize(hist_len, [0.0; 4]);
        }
        if prev[0][0] > 0.0 && (req[0] != prev[4] || req[3] != prev[5]) {
            support_pose(
                actor_id,
                points,
                mover.source_tick,
                &mut prior,
                adaptations,
                postures,
                rigs,
            );
        }
        prior
    } else {
        vec![[0.0; 4]; hist_len]
    };

    let incumbent = ongoing(lib, prev);
    let playback = req[5][3] as u32;
    let free_phase = req[2][3] > 0.0 || req[5][2] > 0.0 || must != 0;
    let continue_clip = incumbent.is_some() && !free_phase && playback != 2;
    let first_frame = playback == 1 && !free_phase;
    let want = (req[4][0] as usize).clamp(1, 4);

    let mut finals = [(0usize, f32::MAX); 5];
    let mut length = 0usize;
    let mut fallback = None;
    let norm = lib.normalization.map(|v| 1.0 / (v * v));
    let mut allowed = false;
    let contact_bound = contact_idx.is_some() && prev[0][0] > 0.0 && contact_w > 0.0;
    let prior_mask = prev[1][0] as u32 & 4095;

    for j in 0..n_pages {
        let [clip, style_id, action_id, tags] = lib.tags[j];
        let count = lib.format[j][0];
        if fallback.is_none() && clip == lib.fallback as f32 {
            fallback = Some(j);
        }
        if style > 0.0 && style != style_id {
            out.rejected[0][0] += count;
            continue;
        }
        if action > 0.0 && action != action_id {
            out.rejected[0][1] += count;
            continue;
        }
        if (tags as u32) & must != must {
            out.rejected[0][2] += count;
            continue;
        }
        let continuing = continue_clip && clip == prev[0][0];
        let from_start = first_frame && !continuing && (tags as u32) & 4096 == 0;
        if (continuing && incumbent.map(|c| c.0) != Some(j))
            || (from_start && lib.format[j][1] != 0.0)
        {
            out.rejected[1][2] += count;
            continue;
        }
        let [lo, hi, first, last] = lib.span[j];
        let segment = req[5][2];
        if segment > 0.0 && (segment < first || segment > last) {
            out.rejected[0][3] += count;
            continue;
        }
        let delta = if req[2][3] > 0.0 {
            (lo - dist).max(dist - hi).max(0.0)
        } else {
            0.0
        };
        allowed = true;
        let [x, z, a, b] = lib.centroid[j];
        let unavoidable = if contact_bound && clip != prev[0][0] {
            let lost = prior_mask & !(tags as u32);
            let common = contact_idx.and_then(|c| c.common.get(j).copied()).unwrap_or(0);
            let gained = common & !prior_mask;
            contact_w * (lost | gained).count_ones() as f32
        } else {
            0.0
        };
        let coarse = unavoidable
            + sq(delta) * distance_w * norm[2]
            + velocity_w * norm[1] * (sq(x - vx) + sq(z - vz))
            + heading_w * norm[3] * (sq(a - dir[0]) + sq(b - dir[1]));
        let mut k = length;
        while k > 0 && coarse < finals[k - 1].1 {
            k -= 1;
        }
        if k < want {
            for i in ((k + 1)..(length + 1).min(want)).rev() {
                finals[i] = finals[i - 1];
            }
            finals[k] = (j, coarse);
            length = (length + 1).min(want);
        }
    }

    if let Some((j, _)) = incumbent {
        let [_, s, a, t] = lib.tags[j];
        if (style <= 0.0 || style == s)
            && (action <= 0.0 || action == a)
            && (t as u32) & must == must
            && !finals[..length].iter().any(|v| v.0 == j)
        {
            finals[length] = (j, 0.0);
            length += 1;
        }
    }

    for &(j, _) in &finals[..length] {
        let fmt = lib.format[j];
        let clip = lib.tags[j][0] as u32;
        let continuing = continue_clip && clip as f32 == prev[0][0];
        let from_start = first_frame && !continuing && (lib.tags[j][3] as u32) & 4096 == 0;
        for local in 0..(fmt[0] as usize) {
            if (continuing && Some((j, local)) != incumbent)
                || (from_start && (local != 0 || fmt[1] != 0.0))
            {
                out.rejected[1][2] += 1.0;
                continue;
            }
            let Some(s) = page_sample(lib, pages, j, local) else {
                return false;
            };
            let index = local + fmt[1] as usize;
            let [seconds, period, mask, distance] = s[0];
            if seconds < 0.0
                || period < 0.04
                || seconds > period + 0.001
                || mask < 0.0
                || mask > 16_777_215.0
            {
                return false;
            }
            if (mask as u32) & must != must {
                out.rejected[0][2] += 1.0;
                continue;
            }
            if req[5][2] > 0.0 && req[5][2] != s[3][2] {
                out.rejected[0][3] += 1.0;
                continue;
            }
            let speed = (sq(vx - s[1][0]) + sq(vz - s[1][1])) * norm[1] * velocity_w;
            let heading = (sq(dir[0] - s[1][2]) + sq(dir[1] - s[1][3])) * norm[3] * heading_w;
            let path = (len_sq(sub(req[1], s[2]))
                + sq(req[2][0] - s[3][0])
                + sq(req[2][1] - s[3][1]))
                * norm[2]
                * (path_w / 3.0);
            let metric = if req[2][3] > 0.0 {
                distance_w * norm[2] * sq(distance - dist)
            } else {
                0.0
            };
            let mut continuity = 0.0;
            let mut switching = 0.0;
            let mut landmark = 0.0;
            let mut velocity = 0.0;
            if prev[0][0] > 0.0 {
                if Some((j, local)) != incumbent {
                    continuity =
                        contact_w * ((mask as u32 ^ prev[1][0] as u32).count_ones() as f32);
                    switching = switch_w * if clip as f32 == prev[0][0] { 0.42 } else { 1.0 };
                }
                if full && (pose_w > 0.0 || derivative_w > 0.0) {
                    for i in 0..points {
                        landmark += len_sq(sub(xyz(s[i + 4]), xyz(history[i])));
                        velocity += len_sq(sub(
                            vel(&s[4..], i, vel_base),
                            vel(&history, i, vel_base),
                        ));
                    }
                    landmark *= norm[0] * pose_w / points as f32;
                    velocity *= norm[1] * derivative_w / points as f32;
                }
            }
            let costs = [
                [landmark, speed, path, heading],
                [continuity, switching, velocity, metric],
            ];
            let score = costs[0]
                .iter()
                .chain(costs[1].iter())
                .sum::<f32>()
                .min(1e11);
            out.insert(
                Candidate {
                    clip,
                    page: j,
                    index,
                    local,
                    score,
                    costs,
                },
                &s,
            );
        }
    }

    out.rejected[1][0] = length as f32;
    out.rejected[1][1] = n_pages as f32;
    if out.top[0].clip == 0 {
        out.reason = if allowed { 2 } else { 1 };
        let Some(first) = fallback else {
            return false;
        };
        let (j, local) = incumbent
            .filter(|(k, _)| lib.tags[*k][0] == lib.fallback as f32)
            .unwrap_or((first, 0));
        let Some(s) = page_sample(lib, pages, j, local) else {
            return false;
        };
        out.data = s;
        out.top[0] = Candidate {
            clip: lib.fallback,
            page: j,
            local,
            index: lib.format[j][1] as usize + local,
            ..Default::default()
        };
    }
    true
}

fn inertialize(
    actor_id: &str,
    points: usize,
    mover_source_tick: u32,
    req: &MoverState,
    state: &MoverState,
    sample: &Sample,
    changed: bool,
    initial: bool,
    det: &mut MotionDetailsComponent,
    adaptations: &BTreeMap<String, AdaptationComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    rigs: &BTreeMap<String, RigComponent>,
) {
    let vel_base = vel_block_offset(points);
    let hist_len = history_len(points);
    if det.history.len() < hist_len {
        det.history.resize(hist_len, [0.0; 4]);
    }
    if det.offsets.len() < vel_base * 2 {
        det.offsets.resize(vel_base * 2, [0.0; 4]);
    }
    if changed && !initial {
        support_pose(
            actor_id,
            points,
            mover_source_tick,
            &mut det.history,
            adaptations,
            postures,
            rigs,
        );
    }
    let mut pose = vec![[0.0; 4]; vel_base];
    let span = req[4][2].clamp(0.016, 2.0);
    let u = state[3][3] / world::HZ as f32 / span;
    for i in 0..points {
        let goal = xyz(sample[i + 4]);
        let velocity = vel(&sample[4..], i, vel_base);
        if changed && !initial {
            det.offsets[i] = row(sub(xyz(det.history[i]), goal), 0.0);
            det.offsets[i + vel_base] = row(sub(vel(&det.history, i, vel_base), velocity), 0.0);
        }
        if req[4][3] > 0.0 || initial || req[4][2] <= 0.0 {
            det.offsets[i] = [0.0; 4];
            det.offsets[i + vel_base] = [0.0; 4];
        }
        let (d, v) = damped(xyz(det.offsets[i]), xyz(det.offsets[i + vel_base]), u, span);
        let speed = add(velocity, v);
        pose[i] = row(add(goal, d), length(d));
        det.history[i] = row(xyz(pose[i]), speed[1]);
        det.history[vel_base + i / 2][2 * (i % 2)] = speed[0];
        det.history[vel_base + i / 2][2 * (i % 2) + 1] = speed[2];
    }
    det.pose = pose;
}

#[allow(clippy::too_many_arguments)]
fn evaluate_mover(
    actor_id: &str,
    mover: &MoverComponent,
    tick: u32,
    query: bool,
    libraries: &BTreeMap<String, LibraryComponent>,
    contact_indices: &BTreeMap<String, ContactIndexComponent>,
    pages: &BTreeMap<String, MotionPageComponent>,
    details: Option<&MotionDetailsComponent>,
    adaptations: &BTreeMap<String, AdaptationComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    rigs: &BTreeMap<String, RigComponent>,
) -> Option<(MoverState, Choice, bool, bool, usize, MoverState)> {
    let lib_id = mover.library.as_deref()?;
    let lib = libraries.get(lib_id)?;
    let ci = contact_indices.get(lib_id);
    if !validate_library(lib, ci) {
        return None;
    }
    let mut req = mover.input;
    let mut old = mover.state;
    if req[2][2] <= 0.0 {
        req[1] = [
            req[0][0] * 0.2,
            req[0][1] * 0.2,
            req[0][0] * 0.4,
            req[0][1] * 0.4,
        ];
        req[2][0] = req[0][0] * 0.7;
        req[2][1] = req[0][1] * 0.7;
    }
    let n_pages = lib.count as usize;
    if old[0][0] != 0.0 {
        let page = (old[3][2] as usize).wrapping_sub(1);
        if page >= n_pages || lib.tags[page][0] != old[0][0] || old[0][3] <= 0.04 {
            old = MoverState::default();
        } else if !query {
            let next = old[0][2] + old[2][3] / world::HZ as f32;
            old[0][2] = if (lib.tags[page][3] as u32) & 4096 != 0 && next >= old[0][3] {
                next - old[0][3]
            } else {
                next.min(old[0][3])
            };
        }
    }
    let incumbent = ongoing(lib, &old);
    let cadence = (req[4][1] as u32).clamp(1, 120);
    let actor_key = fnv1a_32(actor_id);
    let due = query
        || incumbent.is_none()
        || req[0] != old[4]
        || req[3] != old[5]
        || req[3][2] > 0.0
        || req[2][3] > 0.0
        || req[5][2] > 0.0
        || tick.wrapping_add(hash_u32(actor_key)) % cadence == 0;

    let mut out = Choice::default();
    let mut state = old;
    let mut changed = false;
    if due {
        if !search_library(
            actor_id,
            mover,
            lib,
            ci,
            pages,
            &req,
            &old,
            details,
            adaptations,
            postures,
            rigs,
            &mut out,
        ) {
            return None;
        }
        let c = out.top[0];
        changed = Some((c.page, c.local)) != incumbent;
        state[0] = [
            c.clip as f32,
            c.index as f32,
            if changed { out.data[0][0] } else { old[0][2] },
            out.data[0][1],
        ];
        state[1] = [
            out.data[0][2],
            (tick & 0x00ff_ffff) as f32,
            out.reason as f32,
            old[1][3] + if changed { 1.0 } else { 0.0 },
        ];
        state[3] = [
            c.score.min(16_777_215.0),
            out.examined as f32,
            (c.page + 1) as f32,
            if changed { 0.0 } else { old[3][3] + 1.0 },
        ];
        state[4] = req[0];
        state[5] = req[3];
    } else if let Some((j, i)) = incumbent {
        out.data = page_sample(lib, pages, j, i)?;
        state[0][1] = lib.format[j][1] + i as f32;
        state[1][0] = out.data[0][2];
        state[3][1] = 0.0;
        state[3][2] = (j + 1) as f32;
        state[3][3] = (state[3][3] + 1.0).min(16_777_215.0);
    }

    state[2][0] = out.data[1][0];
    state[2][1] = out.data[1][1];
    state[2][2] = out.data[3][3];
    let desired = hypot_f32(req[0][0], req[0][1]);
    let speed = hypot_f32(state[2][0], state[2][1]);
    let ratio = if speed > 0.18 { desired / speed } else { 1.0 };
    let yaw = signed_angle_2d(
        [out.data[1][2], out.data[1][3]],
        normalized([req[0][2], req[0][3]], [0.0, 1.0]),
    );
    let slope = hypot_f32(req[5][0], req[5][1]);
    let rate = sqrt_f32(ratio).clamp(0.8, 1.25);
    out.correction = [
        [ratio, yaw, slope, ratio],
        [
            (ratio / rate).clamp(0.8, 1.19),
            yaw.clamp(-0.52, 0.52),
            slope.min(0.48),
            rate,
        ],
    ];
    state[2][3] = rate;
    Some((state, out, due, changed, lib.points as usize, req))
}

/// Update all `Mover`, `MotionDetails`, and `Follower` entities during `PrePhysics`.
#[allow(clippy::too_many_arguments)]
pub fn update(
    tick: u32,
    libraries: &BTreeMap<String, LibraryComponent>,
    contact_indices: &BTreeMap<String, ContactIndexComponent>,
    pages: &BTreeMap<String, MotionPageComponent>,
    movers: &mut BTreeMap<String, MoverComponent>,
    details: &mut BTreeMap<String, MotionDetailsComponent>,
    followers: &mut BTreeMap<String, FollowerComponent>,
    adaptations: &BTreeMap<String, AdaptationComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    rigs: &BTreeMap<String, RigComponent>,
) -> Result<()> {
    let ids: Vec<String> = movers.keys().cloned().collect();
    for id in ids {
        let mover_snapshot = movers[&id].clone();
        let initial = mover_snapshot.state[0][0] == 0.0;
        let det_ref = details.get(&id);
        let Some((state, out, due, changed, points, req)) = evaluate_mover(
            &id,
            &mover_snapshot,
            tick,
            false,
            libraries,
            contact_indices,
            pages,
            det_ref,
            adaptations,
            postures,
            rigs,
        ) else {
            return Err(format!("Mover {id}: invalid Library or MotionPage"));
        };
        if let Some(m) = movers.get_mut(&id) {
            m.state = state;
            m.source_tick = tick;
        }
        if let Some(det) = details.get_mut(&id) {
            if due {
                det.costs = out.top[0].costs;
                det.alternatives = out.alternatives();
                det.rejected = out.rejected;
                det.correction = out.correction;
                det.source_tick = tick;
            } else {
                det.correction = out.correction;
            }
            inertialize(
                &id,
                points,
                mover_snapshot.source_tick,
                &req,
                &state,
                &out.data,
                changed,
                initial,
                det,
                adaptations,
                postures,
                rigs,
            );
        }
    }

    for (id, flw) in followers.iter_mut() {
        let Some(leader_id) = flw.leader.as_deref().filter(|s| !s.is_empty()) else {
            return Err(format!("Follower {id}: missing leader"));
        };
        if leader_id == id {
            return Err(format!("Follower {id}: cannot follow self"));
        }
        let Some(leader) = movers.get(leader_id) else {
            return Err(format!("Follower {id}: unknown leader Mover {leader_id}"));
        };
        let Some(lib_id) = leader.library.as_deref() else {
            return Err(format!("Follower {id}: leader {leader_id} missing library"));
        };
        let Some(lib) = libraries.get(lib_id) else {
            return Err(format!("Follower {id}: unknown Library {lib_id}"));
        };
        let source = leader.state;
        let mut stage = source;
        let Some((j, _)) = ongoing(lib, &source) else {
            return Err(format!("Follower {id}: leader {leader_id} has no active clip"));
        };
        let mut mask = source[1][0] as u32;
        if flw.phase > 0.0 && (lib.tags[j][3] as u32) & 4096 != 0 {
            stage[0][2] = (source[0][2] + source[0][3] * flw.phase) % source[0][3];
            let Some((page, i)) = ongoing(lib, &stage) else {
                return Err(format!("Follower {id}: invalid phase offset"));
            };
            let Some(sample) = page_sample(lib, pages, page, i) else {
                return Err(format!("Follower {id}: missing MotionPage sample"));
            };
            mask = sample[0][2] as u32;
            stage[0][1] = lib.format[page][1] + i as f32;
        }
        flw.clock = stage[0];
        flw.support = mask;
        flw.source_tick = tick;
    }
    Ok(())
}

/// Evaluate bounded motion `Warp` targets during `PostPhysics`.
pub fn warp(
    tick: u32,
    warps: &mut BTreeMap<String, WarpComponent>,
    movers: &BTreeMap<String, MoverComponent>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<()> {
    for (id, w) in warps.iter_mut() {
        let Some(root) = actor_pose(id, physics, poses) else {
            return Err(format!("Warp {id}: missing actor pose"));
        };
        let frame = match w.target.as_deref().filter(|s| !s.is_empty()) {
            None => ActorPose::IDENTITY,
            Some(owner) => actor_pose(owner, physics, poses)
                .ok_or_else(|| format!("Warp {id}: missing target pose {owner}"))?,
        };
        let goal = frame.world_point(w.point);
        let look = rot(frame.rotation.to_array(), [w.heading[0], 0.0, w.heading[1]]);
        let [first, last, travel, blend] = w.window;
        let [max_v, max_yaw, max_rate, tol] = w.bounds;
        let root_t = root.translation.to_array();
        let delta = if w.age == 0 {
            [0.0; 3]
        } else {
            sub(root_t, w.origin)
        };
        let mismatch = length(sub(delta, w.requested));
        let blocked = w.age > 0 && length(w.requested) > tol && mismatch > tol;
        let enabled = last > first && tick >= first as u32 && tick < last as u32;
        let frames = (last - tick as f32).max(1.0);
        let to_goal = sub(goal, root_t);
        let old = movers.get(id).map(|m| m.state).unwrap_or_default();
        let natural = rot(root.rotation.to_array(), [old[2][0], 0.0, old[2][1]]);
        let ideal = scale(to_goal, world::HZ as f32 / frames);
        let steer = limited(sub(ideal, natural), max_v);
        let blend = saturate(blend);
        let forward = rot(root.rotation.to_array(), FORWARD);
        let yaw = signed_angle_2d(
            normalized([forward[0], forward[2]], [0.0, 1.0]),
            normalized([look[0], look[2]], [0.0, 1.0]),
        );
        let rotation = (yaw / frames).clamp(-max_yaw / world::HZ as f32, max_yaw / world::HZ as f32);
        let heading = normalized(
            [
                forward[0] + rotation * forward[2],
                forward[2] - rotation * forward[0],
            ],
            [0.0, 1.0],
        );
        let rate = if travel > 0.0 {
            length(ideal) / travel
        } else {
            1.0
        };
        let step = if enabled {
            scale(add(natural, scale(steer, blend)), 1.0 / world::HZ as f32)
        } else {
            [0.0; 3]
        };
        let age = if enabled {
            w.age.saturating_add(1)
        } else {
            0
        };
        let miss = tick == last as u32 && w.age > 0 && length(to_goal) > tol;
        w.origin = root_t;
        w.desired = ideal;
        w.accepted = delta;
        w.requested = step;
        w.facing = heading;
        w.adjustments = [yaw, rotation, rate, rate.clamp(0.0, max_rate)];
        w.age = age;
        w.active = enabled;
        w.blocked = miss || blocked;
        w.remaining = length(to_goal);
    }
    Ok(())
}

/// Handle `intent` Psychoscript command.
pub fn handle_intent(args: &Value, movers: &mut BTreeMap<String, MoverComponent>) -> Result<Value> {
    let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
    let input: [V4; 6] = match args.get("input") {
        Some(v) => world::parse_json_value(v)
            .map_err(|e| format!("character-animation.intent.input: {e}"))?,
        None => [[0.0; 4]; 6],
    };
    if !input
        .iter()
        .flatten()
        .all(|x| x.is_finite() && x.abs() <= 10_000.0)
    {
        return Err("character-animation.intent.input out of [-10000, 10000]".into());
    }
    if let Some(m) = movers.get_mut(actor)
        && m.library.as_deref().is_some_and(|s| !s.is_empty())
    {
        m.input = input;
        Ok(json!({"accepted": true, "code": 0}))
    } else {
        Ok(json!({"accepted": false, "code": 1}))
    }
}

/// Handle `match` Psychoscript query.
#[allow(clippy::too_many_arguments)]
pub fn query_match(
    args: &Value,
    tick: u32,
    libraries: &BTreeMap<String, LibraryComponent>,
    contact_indices: &BTreeMap<String, ContactIndexComponent>,
    pages: &BTreeMap<String, MotionPageComponent>,
    movers: &BTreeMap<String, MoverComponent>,
    details: &BTreeMap<String, MotionDetailsComponent>,
    adaptations: &BTreeMap<String, AdaptationComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    rigs: &BTreeMap<String, RigComponent>,
) -> Value {
    let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
    if let Some(mover) = movers.get(actor)
        && let Some((state, out, _, _, _, _)) = evaluate_mover(
            actor,
            mover,
            tick,
            true,
            libraries,
            contact_indices,
            pages,
            details.get(actor),
            adaptations,
            postures,
            rigs,
        )
    {
        return json!({
            "found": true,
            "state": state,
            "costs": out.top[0].costs,
            "alternatives": out.alternatives(),
            "rejected": out.rejected,
            "correction": out.correction,
            "sourceTick": tick,
        });
    }
    json!({
        "found": false,
        "state": ([[0.0f32; 4]; 6]),
        "costs": ([[0.0f32; 4]; 2]),
        "alternatives": ([[0.0f32; 4]; 3]),
        "rejected": ([[0.0f32; 4]; 2]),
        "correction": ([[0.0f32; 4]; 2]),
        "sourceTick": 0,
    })
}

/// Handle batch `clocks` Psychoscript query for an unbounded number of actors.
pub fn query_clocks(
    args: &Value,
    movers: &BTreeMap<String, MoverComponent>,
    followers: &BTreeMap<String, FollowerComponent>,
) -> Value {
    let actors: Vec<Option<String>> = args
        .get("actors")
        .and_then(|v| world::parse_json_value(v).ok())
        .unwrap_or_default();
    let mut clocks = vec![[0.0f32; 4]; actors.len()];
    let mut info = vec![[0.0f32; 4]; actors.len()];
    let mut bound = vec![false; actors.len()];
    let mut bound_count = 0usize;
    let mut flags = 0u32;
    let mut stamp = u32::MAX;
    for (i, id_opt) in actors.iter().enumerate() {
        let Some(id) = id_opt.as_deref().filter(|s| !s.is_empty()) else {
            continue;
        };
        if let Some(m) = movers.get(id) {
            stamp = stamp.min(m.source_tick);
            clocks[i] = m.state[0];
            info[i] = [m.state[1][0], m.state[3][1], m.state[2][3], m.state[3][3]];
            bound[i] = true;
            bound_count += 1;
            if i < 32 {
                flags |= 1u32 << i;
            }
        } else if let Some(f) = followers.get(id) {
            stamp = stamp.min(f.source_tick);
            clocks[i] = f.clock;
            let source = f
                .leader
                .as_deref()
                .and_then(|l| movers.get(l))
                .map(|m| m.state)
                .unwrap_or_default();
            info[i] = [f.support as f32, 0.0, source[2][3], source[3][3]];
            bound[i] = true;
            bound_count += 1;
            if i < 32 {
                flags |= 1u32 << i;
            }
        }
    }
    json!({
        "tick": if bound_count == 0 { 0 } else { stamp },
        "clock": clocks,
        "meta": info,
        "bound": bound,
        "boundCount": bound_count,
        "bindings": flags,
    })
}
