//! Coarse shared pages plus a bounded exact finalist pass. Persisted rows retain
//! both phase and selection intent when searches are decimated at distance.
use crate::{geometry::*, *};
const LIB: u32 = key("Library");
const PAGE: u32 = key("MotionPage");
const MOVER: u32 = key("Mover");
const DETAIL: u32 = key("MotionDetails");
const LIMIT: usize = 128;
type Sample = [V4; 16];
type State = [V4; 6];
fn read<T: psy::Words>(id: u32, k: &str) -> T {
    component(id, MOVER, k)
}
fn details<T: psy::Words>(id: u32, k: &str) -> T {
    component(id, DETAIL, k)
}
fn detail<T: psy::Words>(id: u32, k: &str, v: &T) {
    write(id, DETAIL, k, v)
}
// MotionDetails stores authored landmarks. A planted character may have moved
// quite far from that pose on the previous tick. Score transitions against
// the last solved, full-weight supports, in the same local metre frame.
fn support_pose(id: u32, history: &mut [V4; 12]) {
    const ADAPT: u32 = key("Adaptation");
    const POSE: u32 = key("Posture");
    let owned: u32 = component(id, ADAPT, "owned");
    if owned == 0 || component::<u32>(id, ADAPT, "applyContacts") == 0 {
        return;
    }
    let tick: u32 = read(id, "sourceTick");
    if tick == 0
        || tick != component::<u32>(id, POSE, "solvedTick")
        || tick != component::<u32>(id, ADAPT, "sourceTick")
    {
        return;
    }
    let rig: u32 = component(id, POSE, "rig");
    let chains: [V4; 12] = component(rig, key("Rig"), "chains");
    let targets: [V4; 12] = component(id, POSE, "targets");
    let positions: [V4; 48] = component(id, POSE, "achieved");
    let points: [u32; 12] = component(id, ADAPT, "landmarks");
    let offsets: [V4; 12] = component(id, ADAPT, "shift");
    for i in 0..12 {
        let point = points[i] as usize;
        let joint = chains[i][2] as usize;
        if owned & (1 << i) != 0
            && chains[i][3] == 1.
            && targets[i][3] >= 0.999
            && (1..=8).contains(&point)
            && joint < positions.len()
        {
            let position = sub(xyz(positions[joint]), xyz(offsets[i]));
            let old = &mut history[point - 1];
            *old = row(position, old[3]);
        }
    }
}
fn hypot(x: f32, y: f32) -> f32 {
    root(x * x + y * y)
}
fn cross2(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[1] * b[0] - a[0] * b[1]
}
pub fn angle(a: [f32; 2], b: [f32; 2]) -> f32 {
    // Bounded signed radians via an atan approximation on [0,1].
    let x = a[0] * b[0] + a[1] * b[1];
    let y = cross2(a, b);
    let t = x.abs().min(y.abs()) / x.abs().max(y.abs()).max(0.000001);
    let mut d = t * (0.785398 + 0.273 * (1. - t));
    if y.abs() > x.abs() {
        d = 1.570796 - d
    }
    if x < 0. {
        d = 3.141593 - d
    }
    if y < 0. { -d } else { d }
}
fn vel(s: &[V4], i: usize) -> V3 {
    let k = i % 2 * 2;
    [s[8 + i / 2][k], s[i][3], s[8 + i / 2][k + 1]]
}
fn damped(dp: V3, dv: V3, u: f32, duration: f32) -> (V3, V3) {
    let t = saturate(u);
    let y = 1. - t;
    let d = add(
        scale(dp, y * y * (1. + 2. * t)),
        scale(dv, t * y * y * duration),
    );
    let v = add(
        scale(dp, -6. * t * y / duration),
        scale(dv, y * (1. - 3. * t)),
    );
    (d, v)
}
#[derive(Default, Copy, Clone)]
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
            j -= 1
        }
        if j == 4 {
            return;
        }
        for i in ((j + 1)..4).rev() {
            self.top[i] = self.top[i - 1]
        }
        self.top[j] = c;
        if j == 0 {
            self.data = *sample
        }
    }
    fn emit(&self, id: u32, tick: u32, query: bool) {
        let alternatives = [self.top[1].pair(), self.top[2].pair(), self.top[3].pair()];
        macro_rules! push {
            ($k:literal,$v:expr) => {
                if query {
                    output($k, $v)
                } else {
                    detail(id, $k, &$v)
                }
            };
        }
        push!("costs", self.top[0].costs);
        push!("alternatives", alternatives);
        push!("rejected", self.rejected);
        push!("correction", self.correction);
        push!("sourceTick", tick);
    }
}
struct Directory {
    id: u32,
    n: usize,
    points: usize,
    fallback: u32,
    norm: V4,
    pages: [u32; LIMIT],
    tags: [V4; LIMIT],
    format: [V4; LIMIT],
    centroid: [V4; LIMIT],
    span: [V4; LIMIT],
    common: [u32; LIMIT],
    contact_index: bool,
    loaded: u32,
    single: bool,
    first: usize,
    end: usize,
    rows: [Sample; 16],
}
impl Directory {
    fn fetch(&mut self, id: u32) -> bool {
        if id == 0 {
            return false;
        }
        if self.id == id {
            return true;
        }
        let n = component::<u32>(id, LIB, "count") as usize;
        self.points = component::<u32>(id, LIB, "points") as usize;
        if n == 0 || n > LIMIT || self.points == 0 || self.points > 8 {
            return false;
        }
        // A short clip may use only a few of the 128 allocated slots.
        // The contact index remains optional and covers exactly the same prefix.
        let vectors = |name: &str, dst: &mut [V4]| {
            psy::get_range(id, LIB, key(name), psy::RANGE_VEC4, 0, &mut dst[..n])
        };
        if !psy::get_range(
            id,
            LIB,
            key("pages"),
            psy::RANGE_ENTITY,
            0,
            &mut self.pages[..n],
        ) || !vectors("tags", &mut self.tags)
            || !vectors("format", &mut self.format)
            || !vectors("centroid", &mut self.centroid)
            || !vectors("span", &mut self.span)
        {
            return false;
        }
        self.n = n;
        self.contact_index = psy::get_range(
            id,
            key("ContactIndex"),
            key("common"),
            psy::RANGE_U32,
            0,
            &mut self.common[..n],
        );
        self.norm = component(id, LIB, "normalization");
        self.fallback = component(id, LIB, "fallback");
        for i in 0..self.n {
            let f = self.format[i];
            if self.pages[i] == 0
                || (self.contact_index && self.common[i] & !(self.tags[i][3] as u32) != 0)
                || self.tags[i][0] < 1.
                || f[0] < 1.
                || f[0] > 16.
                || f[1] < 0.
                || !(0.01..=120.).contains(&f[2])
                || f[3] < f[0] + f[1]
            {
                return false;
            }
        }
        self.id = id;
        true
    }
    fn page(&mut self, j: usize, sample: Option<usize>) -> bool {
        let size = self.format[j][0] as usize;
        // Shared pages stay cached for other performers and phase-offset
        // followers, even if this performer only needs one frame.
        let (first, end) = match sample {
            Some(i) if self.single && i < size => (i, i + 1),
            Some(i) if i >= size => return false,
            _ => (0, size),
        };
        if self.loaded == self.pages[j] && first >= self.first && end <= self.end {
            return true;
        }
        let ok = if end - first == 16 {
            get(self.pages[j], PAGE, key("samples"), &mut self.rows)
        } else {
            psy::get_range(
                self.pages[j],
                PAGE,
                key("samples"),
                psy::RANGE_VEC4,
                16 * first,
                self.rows[first..end].as_flattened_mut(),
            )
        };
        if !ok {
            return false;
        }
        self.loaded = self.pages[j];
        self.first = first;
        self.end = end;
        true
    }
    fn ongoing(&self, prev: &State) -> Option<(usize, usize)> {
        let clip = prev[0][0];
        let k = (prev[3][2] as usize).wrapping_sub(1);
        if clip == 0. || k >= self.n || self.tags[k][0] != clip {
            return None;
        }
        let f = self.format[k];
        let index = ((prev[0][2] * f[2] + 0.5) as usize).min(f[3] as usize - 1);
        let j = k.checked_sub(f[1] as usize / 16)? + index / 16;
        if j >= self.n || self.tags[j][0] != clip || index % 16 >= self.format[j][0] as usize {
            return None;
        }
        Some((j, index % 16))
    }
    fn search(&mut self, id: u32, req: &State, prev: &State, full: bool, out: &mut Choice) -> bool {
        let mut weights: [V4; 2] = read(id, "weight");
        if weights == [[0.; 4]; 2] {
            weights = [[1., 0.9, 1., 0.7], [1.2, 0.27, 0.45, 2.]]
        }
        let [pose_w, velocity_w, path_w, heading_w] = weights[0];
        let [contact_w, switch_w, derivative_w, distance_w] = weights[1];
        let [vx, vz, dx, dz] = req[0];
        let dir = normalized([dx, dz], [0., 1.]);
        let [style, action, hold, dist] = req[3];
        let must = hold as u32;
        let history: [V4; 12] = if full {
            let mut prior = details(id, "history");
            if prev[0][0] > 0. && (req[0] != prev[4] || req[3] != prev[5]) {
                support_pose(id, &mut prior);
            }
            prior
        } else {
            [[0.; 4]; 12]
        };
        let incumbent = self.ongoing(prev);
        // Continuity is local to a clip. Steering, analogue speed and forecast
        // paths can change every tick. None should keep seeking the same clip
        // back to the previous footfall. Competing clips may still take over.
        // A distance, segment or mandatory contact explicitly requests a phase.
        let playback = req[5][3] as u32;
        let free_phase = req[2][3] > 0. || req[5][2] > 0. || must != 0;
        let continue_clip = incumbent.is_some() && !free_phase && playback != 2;
        let first_frame = playback == 1 && !free_phase;
        let want = (req[4][0] as usize).clamp(1, 4);
        let mut finals = [(0usize, f32::MAX); 5];
        let mut length = 0;
        let mut fallback = None;
        let n = self.norm.map(|v| 1. / (v * v));
        let mut allowed = false;
        // For a switch, all contacts absent across a page must lift. Contacts
        // present at every sample must engage. The union of these differences
        // bounds the exact contact term from below. Never penalize advancement
        // down the current clip, even at an authored support change.
        let contact_bound = self.contact_index && prev[0][0] > 0. && contact_w > 0.;
        let prior_mask = prev[1][0] as u32 & 4095;
        for j in 0..self.n {
            let [clip, style_id, action_id, tags] = self.tags[j];
            let count = self.format[j][0];
            if fallback.is_none() && clip == self.fallback as f32 {
                fallback = Some(j)
            }
            if style > 0. && style != style_id {
                out.rejected[0][0] += count;
                continue;
            }
            if action > 0. && action != action_id {
                out.rejected[0][1] += count;
                continue;
            }
            if tags as u32 & must != must {
                out.rejected[0][2] += count;
                continue;
            }
            let continuing = continue_clip && clip == prev[0][0];
            let from_start = first_frame && !continuing && tags as u32 & 4096 == 0;
            if (continuing && incumbent.map(|c| c.0) != Some(j))
                || (from_start && self.format[j][1] != 0.)
            {
                out.rejected[1][2] += count;
                continue;
            }
            let [lo, hi, first, last] = self.span[j];
            let segment = req[5][2];
            if segment > 0. && (segment < first || segment > last) {
                out.rejected[0][3] += count;
                continue;
            }
            let delta = if req[2][3] > 0. {
                (lo - dist).max(dist - hi).max(0.)
            } else {
                0.
            };
            allowed = true;
            let [x, z, a, b] = self.centroid[j];
            let unavoidable = if contact_bound && clip != prev[0][0] {
                let lost = prior_mask & !(tags as u32);
                let gained = self.common[j] & !prior_mask;
                contact_w * (lost | gained).count_ones() as f32
            } else {
                0.
            };
            let coarse = unavoidable
                + sq(delta) * distance_w * n[2]
                + velocity_w * n[1] * (sq(x - vx) + sq(z - vz))
                + heading_w * n[3] * (sq(a - dir[0]) + sq(b - dir[1]));
            let mut k = length;
            while k > 0 && coarse < finals[k - 1].1 {
                k -= 1
            }
            if k < want {
                for i in ((k + 1)..(length + 1).min(want)).rev() {
                    finals[i] = finals[i - 1]
                }
                finals[k] = (j, coarse);
                length = (length + 1).min(want);
            }
        }
        if let Some((j, _)) = incumbent {
            let [_, s, a, t] = self.tags[j];
            if (style <= 0. || style == s)
                && (action <= 0. || action == a)
                && t as u32 & must == must
                && !finals[..length].iter().any(|v| v.0 == j)
            {
                finals[length] = (j, 0.);
                length += 1
            }
        }
        for &(j, _) in &finals[..length] {
            let fmt = self.format[j];
            let clip = self.tags[j][0] as u32;
            let continuing = continue_clip && clip as f32 == prev[0][0];
            let from_start = first_frame && !continuing && self.tags[j][3] as u32 & 4096 == 0;
            let one = if continuing {
                incumbent.map(|(_, i)| i)
            } else if from_start {
                Some(0)
            } else {
                None
            };
            if !self.page(j, one) {
                return false;
            }
            for local in 0..fmt[0] as usize {
                if (continuing && Some((j, local)) != incumbent)
                    || (from_start && (local != 0 || fmt[1] != 0.))
                {
                    out.rejected[1][2] += 1.;
                    continue;
                }
                let s = &self.rows[local];
                let index = local + fmt[1] as usize;
                let [seconds, period, mask, distance] = s[0];
                if seconds < 0.
                    || period < 0.04
                    || seconds > period + 0.001
                    || mask < 0.
                    || mask > 4095.
                {
                    return false;
                }
                if mask as u32 & must != must {
                    out.rejected[0][2] += 1.;
                    continue;
                }
                if req[5][2] > 0. && req[5][2] != s[3][2] {
                    out.rejected[0][3] += 1.;
                    continue;
                }
                let speed = (sq(vx - s[1][0]) + sq(vz - s[1][1])) * n[1] * velocity_w;
                let heading = (sq(dir[0] - s[1][2]) + sq(dir[1] - s[1][3])) * n[3] * heading_w;
                let path =
                    (len_sq(sub(req[1], s[2])) + sq(req[2][0] - s[3][0]) + sq(req[2][1] - s[3][1]))
                        * n[2]
                        * (path_w / 3.);
                let metric = if req[2][3] > 0. {
                    distance_w * n[2] * sq(distance - dist)
                } else {
                    0.
                };
                let mut continuity = 0.;
                let mut switching = 0.;
                let mut landmark = 0.;
                let mut velocity = 0.;
                if prev[0][0] > 0. {
                    // The next frame of the current clip can lift or plant a foot.
                    // Charging a contact mismatch for this authored edge
                    // made repeated searches select the previous frame indefinitely.
                    // Explicit mandatory contacts have already filtered every sample.
                    if Some((j, local)) != incumbent {
                        continuity =
                            contact_w * ((mask as u32 ^ prev[1][0] as u32).count_ones() as f32);
                        switching = switch_w * if clip as f32 == prev[0][0] { 0.42 } else { 1. };
                    }
                    if full && (pose_w > 0. || derivative_w > 0.) {
                        for i in 0..self.points {
                            landmark += len_sq(sub(xyz(s[i + 4]), xyz(history[i])));
                            velocity += len_sq(sub(vel(&s[4..], i), vel(&history, i)));
                        }
                        landmark *= n[0] * pose_w / self.points as f32;
                        velocity *= n[1] * derivative_w / self.points as f32;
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
                    s,
                );
            }
        }
        out.rejected[1][0] = length as f32;
        out.rejected[1][1] = self.n as f32;
        if out.top[0].clip == 0 {
            out.reason = if allowed { 2 } else { 1 };
            let Some(first) = fallback else { return false };
            // A persistent missing style still has a live default animation.
            let (j, local) = incumbent
                .filter(|(k, _)| self.tags[*k][0] == self.fallback as f32)
                .unwrap_or((first, 0));
            if !self.page(j, Some(local)) {
                return false;
            }
            out.data = self.rows[local];
            out.top[0] = Candidate {
                clip: self.fallback,
                page: j,
                local,
                index: self.format[j][1] as usize + local,
                ..Default::default()
            };
        }
        true
    }

    fn update(&mut self, id: u32, tick: u32, query: bool) -> bool {
        let library = read::<u32>(id, "library");
        if !self.fetch(library) {
            return false;
        }
        let mut req: State = read(id, "input");
        let mut old: State = read(id, "state");
        if req[2][2] <= 0. {
            req[1] = [
                req[0][0] * 0.2,
                req[0][1] * 0.2,
                req[0][0] * 0.4,
                req[0][1] * 0.4,
            ];
            req[2][0] = req[0][0] * 0.7;
            req[2][1] = req[0][1] * 0.7;
        }
        let mut identity = 0u32;
        let full = get(id, DETAIL, key("identity"), &mut identity);
        if old[0][0] != 0. {
            let page = (old[3][2] as usize).wrapping_sub(1);
            if page >= self.n || self.tags[page][0] != old[0][0] || old[0][3] <= 0.04 {
                old = State::default()
            } else if !query {
                let next = old[0][2] + old[2][3] / 60.;
                old[0][2] = if self.tags[page][3] as u32 & 4096 != 0 && next >= old[0][3] {
                    next - old[0][3]
                } else {
                    next.min(old[0][3])
                };
            }
        }
        let incumbent = self.ongoing(&old);
        let cadence = (req[4][1] as u32).clamp(1, 120);
        let due = query
            || incumbent.is_none()
            || req[0] != old[4]
            || req[3] != old[5]
            // An explicit contact or distance constraint must remain legal
            // between otherwise decimated searches.
            || req[3][2] > 0.
            || req[2][3] > 0.
            || req[5][2] > 0.
            || tick.wrapping_add(hash(id)) % cadence == 0;
        let mut out = Choice::default();
        let mut state = old;
        let mut changed = false;
        if due {
            if !self.search(id, &req, &old, full, &mut out) {
                return false;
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
                (tick & 0xffffff) as f32,
                out.reason as f32,
                old[1][3] + if changed { 1. } else { 0. },
            ];
            state[3] = [
                c.score.min(16777215.),
                out.examined as f32,
                (c.page + 1) as f32,
                if changed { 0. } else { old[3][3] + 1. },
            ];
            state[4] = req[0];
            state[5] = req[3];
        } else if let Some((j, i)) = incumbent {
            if !self.page(j, Some(i)) {
                return false;
            }
            out.data = self.rows[i];
            state[0][1] = self.format[j][1] + i as f32;
            state[1][0] = out.data[0][2];
            state[3][1] = 0.;
            state[3][2] = (j + 1) as f32;
            state[3][3] = (state[3][3] + 1.).min(16777215.);
        }
        // Rate and correction follow the current sample even on skipped searches.
        state[2][0] = out.data[1][0];
        state[2][1] = out.data[1][1];
        state[2][2] = out.data[3][3];
        let desired = hypot(req[0][0], req[0][1]);
        let speed = hypot(state[2][0], state[2][1]);
        let ratio = if speed > 0.18 { desired / speed } else { 1. };
        let yaw = angle(
            [out.data[1][2], out.data[1][3]],
            normalized([req[0][2], req[0][3]], [0., 1.]),
        );
        let slope = hypot(req[5][0], req[5][1]);
        let rate = root(ratio).clamp(0.8, 1.25);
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
        if query {
            output("found", 1u32);
            output("state", state);
            out.emit(id, tick, true);
        } else {
            write(id, MOVER, "state", &state);
            if full {
                if due {
                    out.emit(id, tick, false)
                } else {
                    detail(id, "correction", &out.correction)
                }
                inertialize(
                    id,
                    self.points,
                    &req,
                    &state,
                    &out.data,
                    changed,
                    old[0][0] == 0.,
                );
            }
            write(id, MOVER, "sourceTick", &tick);
        }
        true
    }
}
fn inertialize(
    id: u32,
    n: usize,
    req: &State,
    state: &State,
    sample: &Sample,
    changed: bool,
    initial: bool,
) {
    let mut history: [V4; 12] = details(id, "history");
    let mut offsets: Sample = details(id, "offsets");
    if changed && !initial {
        support_pose(id, &mut history);
    }
    let mut pose = [[0.; 4]; 8];
    let span = req[4][2].clamp(0.016, 2.);
    let u = state[3][3] / 60. / span;
    for i in 0..n {
        let goal = xyz(sample[i + 4]);
        let velocity = vel(&sample[4..], i);
        if changed && !initial {
            offsets[i] = row(sub(xyz(history[i]), goal), 0.);
            offsets[i + 8] = row(sub(vel(&history, i), velocity), 0.);
        }
        if req[4][3] > 0. || initial || req[4][2] <= 0. {
            offsets[i] = [0.; 4];
            offsets[i + 8] = [0.; 4];
        }
        let (d, v) = damped(xyz(offsets[i]), xyz(offsets[i + 8]), u, span);
        let speed = add(velocity, v);
        pose[i] = row(add(goal, d), length(d));
        history[i] = row(xyz(pose[i]), speed[1]);
        history[8 + i / 2][2 * (i % 2)] = speed[0];
        history[8 + i / 2][2 * (i % 2) + 1] = speed[2];
    }
    detail(id, "pose", &pose);
    detail(id, "history", &history);
    if changed || initial {
        detail(id, "offsets", &offsets)
    }
}
pub fn command(token: u32) -> bool {
    if token == key("intent") {
        let id = param("actor");
        let req: State = param("input");
        let ready = read::<u32>(id, "library") != 0;
        if ready {
            write(id, MOVER, "input", &req)
        }
        output("accepted", ready as u32);
        output("code", (!ready) as u32);
        return true;
    }
    if token != key("match") {
        return false;
    }
    let mut directory: Directory = unsafe { core::mem::zeroed() };
    directory.single = true;
    if !directory.update(param("actor"), psy::frame().tick, true) {
        output("found", 0u32);
        output("state", State::default());
        Choice::default().emit(0, 0, true)
    }
    true
}
pub fn update() -> i32 {
    let mut ids = [0; 257];
    let n = psy::members(MOVER, 0, &mut ids);
    if n == 0 {
        return 0;
    }
    if n > 256 {
        return 14;
    }
    let mut directory: Directory = unsafe { core::mem::zeroed() };
    let mut followers = [0u32; 257];
    let follow_count = psy::members(key("Follower"), 0, &mut followers);
    directory.single = n == 1 && follow_count == 0;
    let tick = psy::frame().tick;
    for &id in &ids[..n] {
        if !directory.update(id, tick, false) {
            return 15;
        }
    }
    if follow_count > 256 {
        return 16;
    }
    follow(&mut directory, tick, &followers[..follow_count])
}

// Lower-cost avatars share a selected trajectory. Their authoritative clocks
// and support masks are evaluated every tick, regardless of presentation LOD.
fn follow(dir: &mut Directory, tick: u32, ids: &[u32]) -> i32 {
    const FOLLOW: u32 = key("Follower");
    let mut previous = 0;
    let mut source = State::default();
    for &id in ids {
        let leader = component::<u32>(id, FOLLOW, "leader");
        if leader == 0 || leader == id {
            return 17;
        }
        if previous != leader {
            if !dir.fetch(read(leader, "library")) {
                return 17;
            }
            previous = leader;
            source = read(leader, "state");
        }
        let mut stage = source;
        let Some((j, _)) = dir.ongoing(&source) else {
            return 17;
        };
        let mut mask = source[1][0] as u32;
        let offset = component::<f32>(id, FOLLOW, "phase");
        if offset > 0. && dir.tags[j][3] as u32 & 4096 != 0 {
            stage[0][2] = (source[0][2] + source[0][3] * offset) % source[0][3];
            let Some((page, i)) = dir.ongoing(&stage) else {
                return 17;
            };
            if !dir.page(page, None) {
                return 17;
            }
            mask = dir.rows[i][0][2] as u32;
            stage[0][1] = dir.format[page][1] + i as f32;
        }
        write(id, FOLLOW, "clock", &stage[0]);
        write(id, FOLLOW, "support", &mask);
        write(id, FOLLOW, "sourceTick", &tick);
    }
    0
}

pub fn warp() -> i32 {
    const WARP: u32 = key("Warp");
    let mut ids = [0; ACTORS + 1];
    let count = psy::members(WARP, 0, &mut ids);
    if count > ACTORS {
        return 18;
    }
    let tick = psy::frame().tick;
    for &id in &ids[..count] {
        let Some(root) = psy::pose(id) else { return 19 };
        let owner = component::<u32>(id, WARP, "target");
        let frame = if owner == 0 {
            identity()
        } else if let Some(p) = psy::pose(owner) {
            p
        } else {
            return 19;
        };
        let goal = world(&frame, component(id, WARP, "point"));
        let facing = component::<[f32; 2]>(id, WARP, "heading");
        let look = rot(frame.rotation, [facing[0], 0., facing[1]]);
        let [first, last, travel, blend] = component::<V4>(id, WARP, "window");
        let [max_v, max_yaw, max_rate, tol] = component::<V4>(id, WARP, "bounds");
        let previous = component::<u32>(id, WARP, "age");
        let origin = component::<V3>(id, WARP, "origin");
        let requested = component::<V3>(id, WARP, "requested");
        let delta = if previous == 0 {
            [0.; 3]
        } else {
            sub(root.translation, origin)
        };
        let mismatch = length(sub(delta, requested));
        let blocked = previous > 0 && length(requested) > tol && mismatch > tol;
        let enabled = last > first && tick >= first as u32 && tick < last as u32;
        let frames = (last - tick as f32).max(1.);
        let to_goal = sub(goal, root.translation);
        let old = read::<State>(id, "state");
        let natural = rot(root.rotation, [old[2][0], 0., old[2][1]]);
        let ideal = scale(to_goal, 60. / frames);
        let steer = limited(sub(ideal, natural), max_v);
        let blend = saturate(blend);
        let forward = rot(root.rotation, FORWARD);
        let yaw = angle(
            normalized([forward[0], forward[2]], [0., 1.]),
            normalized([look[0], look[2]], [0., 1.]),
        );
        let rotation = (yaw / frames).clamp(-max_yaw / 60., max_yaw / 60.);
        let heading = normalized(
            [
                forward[0] + rotation * forward[2],
                forward[2] - rotation * forward[0],
            ],
            [0., 1.],
        );
        let rate = if travel > 0. {
            length(ideal) / travel
        } else {
            1.
        };
        let step = if enabled {
            scale(add(natural, scale(steer, blend)), 1. / 60.)
        } else {
            [0.; 3]
        };
        let age = if enabled {
            previous.saturating_add(1)
        } else {
            0
        };
        let miss = tick == last as u32 && previous > 0 && length(to_goal) > tol;
        write(id, WARP, "origin", &root.translation);
        write(id, WARP, "desired", &ideal);
        write(id, WARP, "accepted", &delta);
        write(id, WARP, "requested", &step);
        write(id, WARP, "facing", &heading);
        write(
            id,
            WARP,
            "adjustments",
            &[yaw, rotation, rate, rate.clamp(0., max_rate)],
        );
        write(id, WARP, "age", &age);
        write(id, WARP, "active", &(enabled as u32));
        write(id, WARP, "blocked", &((miss || blocked) as u32));
        write(id, WARP, "remaining", &length(to_goal));
    }
    0
}

// A single read yields up to 32 independently clocked actors. A gameplay
// script can consume all 240 placements in eight calls under the SDK budget.
pub fn batch(k: u32) -> bool {
    if k != key("clocks") {
        return false;
    }
    let actors = param::<[u32; 32]>("actors");
    let mut clocks = [[0.; 4]; 32];
    let mut info = clocks;
    let mut flags = 0u32;
    let mut stamp = u32::MAX;
    for (i, id) in actors.into_iter().enumerate() {
        if id == 0 {
            continue;
        }
        let mut stage = State::default();
        if get(id, MOVER, key("state"), &mut stage) {
            stamp = stamp.min(read(id, "sourceTick"));
            clocks[i] = stage[0];
            info[i] = [stage[1][0], stage[3][1], stage[2][3], stage[3][3]];
        } else if get(id, key("Follower"), key("clock"), &mut clocks[i]) {
            stamp = stamp.min(component(id, key("Follower"), "sourceTick"));
            let group: u32 = component(id, key("Follower"), "leader");
            let source: State = read(group, "state");
            info[i] = [
                component::<u32>(id, key("Follower"), "support") as f32,
                0.,
                source[2][3],
                source[3][3],
            ];
        } else {
            continue;
        }
        flags |= 1 << i;
    }
    output("tick", if flags == 0 { 0 } else { stamp });
    output("clock", clocks);
    output("meta", info);
    output("bindings", flags);
    true
}
