//! Only the source observations cross into presentation. The game never
//! allocates physical slots, collisions or save records for individual chips.
use super::*;
const EFFECT: u32 = key("Debris");
const CAP: usize = 64;
// Keep tiny journals in small stack buffers. The full ring remains valid
// for arbitrarily many wraps. The host verifies slices in whole elements.
const SMALL: usize = 16;
fn column<T: Element, const L: usize>(id: u32, component: u32, k: u32, n: usize) -> [T; L] {
    if L == H && n == H {
        return rows(id, component, k);
    }
    let mut dst = [T::default(); L];
    read_part(id, component, k, 0, &mut dst[..n]);
    dst
}
const CHANNEL: u32 = key("impacts");
type Packet = [Q; 8];

const EXPIRED: u32 = 1;
const CLEANED: u32 = 2;
const NO_SOURCE: u32 = 3;
const REDUCED: u32 = 4;

pub fn command(id: u32, method: u32, tick: u32) -> Reply {
    let revision = read(id, EFFECT, key("revision"));
    if revision == 0 {
        return Reply::fail(ABSENT);
    }
    if revision != number(key("revision")) {
        return Reply::fail(STALE);
    }
    let n = number(key("request"));
    let old = read(id, EFFECT, key("lastRequest"));
    if n == 0 || n < old {
        return Reply::fail(ID);
    }
    let payload = requests::signature(method);
    if n == old {
        if payload != rows(id, EFFECT, key("lastPayload"))
            || read(id, EFFECT, key("lastMethod")) != method
        {
            return Reply::fail(ID);
        }
        return Reply::ok(
            read(id, EFFECT, key("lastAffected")),
            read(id, EFFECT, key("lastTick")),
        );
    }
    if !psy::get(id, HISTORY, key("sequence"), &mut 0u32) {
        return Reply::fail(MISSING);
    }
    let answer = if method == key("cue") {
        cue(id, tick)
    } else {
        retire(id, tick)
    };
    if answer.code == 0 {
        put(id, EFFECT, key("lastPayload"), &payload);
        put_u(id, EFFECT, key("lastMethod"), method);
        put_u(id, EFFECT, key("lastRequest"), n);
        put_u(id, EFFECT, key("lastTick"), answer.tick);
        put_u(id, EFFECT, key("lastAffected"), answer.count);
    }
    answer
}

#[inline(never)]
fn cue(id: u32, tick: u32) -> Reply {
    let material = number(key("material"));
    let choices: [u32; 16] = rows(id, EFFECT, key("materials"));
    if material == 0 || !choices.contains(&material) {
        return Reply::fail(NO_MATCH);
    }
    let mut log = History::new(id, tick);
    let water = number(key("water")) != 0;
    log.push(events::Event {
        kind: if water { events::ENTER } else { events::BURST },
        material,
        point: arg(key("point")),
        part: number(key("part")),
        cause: number(key("cause")),
        ..Default::default()
    });
    log.save();
    Reply::ok(1, tick)
}

// An unchanged journal cannot generate new packets once every retained
// emitter has permanently expired or been retired. Count *all* emitting
// slots, including a stale prefix after contact overflow. That upper bound
// can only force the full scan. Never elide active, reduced or zero-budget
// sources; their lifetime and admission counters must continue to advance.
fn exhausted(id: u32, head: u32) -> bool {
    if head != read(id, EFFECT, key("through")) || read(id, EFFECT, key("sources")) != 0 {
        return false;
    }
    let retired = read(id, EFFECT, key("cleaned"));
    let expired = read(id, EFFECT, key("expired"));
    let slots = (read(id, EFFECT, key("regular")) as usize).min(H);
    let kinds: [u32; H] = prefix(id, HISTORY, key("kind"), slots);
    let count = kinds[..slots].iter().filter(|k| emits(**k)).count();
    expired.checked_add(retired) == Some(count as u32)
}

#[inline(never)]
fn collect(id: u32, tick: u32, dst: &mut [Packet]) -> Result<usize, u32> {
    let physics: Q = scalar(id, EFFECT, key("physics"));
    let control: Q = scalar(id, EFFECT, key("cleanup"));
    if physics[0] <= 0.
        || physics[2] <= 0.
        || !(0.0..=1.0).contains(&physics[3])
        || control[0] < 0.
        || control[1] < 0.
        || control[2] <= 0.
        || control[2] > 60.
    {
        return Err(RANGE);
    }
    let policy = Policy::load(id)?;
    let head = read(id, HISTORY, key("sequence"));
    if head == 0 || exhausted(id, head) {
        return Ok(0);
    }
    let log = pages::Cursor::at_head(id, head);
    if log.regular <= SMALL as u32 {
        packetize::<SMALL>(id, tick, dst, physics, control, policy.as_ref(), log)
    } else {
        packetize::<H>(id, tick, dst, physics, control, policy.as_ref(), log)
    }
}

#[inline(never)]
fn packetize<const L: usize>(
    id: u32,
    tick: u32,
    dst: &mut [Packet],
    physics: Q,
    control: Q,
    policy: Option<&Policy>,
    log: pages::Cursor,
) -> Result<usize, u32> {
    let mut written = 0;
    let n = (log.regular as usize).min(H);
    let ticks: [u32; L] = column(id, HISTORY, key("tick"), n);
    let kinds: [u32; L] = column(id, HISTORY, key("kind"), n);
    let points: [V; L] = column(id, HISTORY, key("point"), n);
    let materials: [u32; L] = column(id, HISTORY, key("material"), n);
    let rule_n = if policy.is_some() { n } else { 0 };
    let parts: [u32; L] = column(id, HISTORY, key("part"), rule_n);
    let bonds: [u32; L] = column(id, HISTORY, key("bond"), rule_n);
    let palette: [u32; 16] = rows(id, EFFECT, key("materials"));
    let styles: [Q; 16] = rows(id, EFFECT, key("styles"));
    let finish: [Q; 16] = rows(id, EFFECT, key("finish"));
    let counts: [u32; 16] = rows(id, EFFECT, key("counts"));
    let launch: Q = scalar(id, EFFECT, key("launch"));
    let floor: f32 = scalar(id, EFFECT, key("floor"));
    let wind: f32 = scalar(id, EFFECT, key("wind"));
    let cues = read(id, EFFECT, key("cues"));
    let stamp = read(id, EFFECT, key("airTick"));
    let air: V = scalar(id, EFFECT, key("air"));
    let wind_vector = if stamp != 0 && stamp.checked_add(1) == Some(tick) {
        [air[0] * wind, 1., air[2] * wind]
    } else {
        [wind, 0., 0.]
    };
    let water = read(id, EFFECT, key("splash")) != 0;
    let mut budget = read(id, EFFECT, key("capacity"));
    let mut w = Window::<L>::read(id, log.regular);
    let mut live = 0;
    let (mut assigned, mut dropped, mut expired, mut cleaned, mut evicted) =
        (0u32, 0u32, 0u32, 0u32, 0u32);
    for seq in 0..H as u32 {
        let Some((source, i)) = log.latest_regular(seq) else {
            break;
        };
        let stamp = ticks[i];
        if stamp > tick || !emits(kinds[i]) {
            continue;
        }

        let previous = w.seq[i] == source;
        if !previous {
            w.drift[i] = wind_vector;
        }
        let water_entry = water && kinds[i] == events::ENTER;
        if previous && w.reason[i] == CLEANED {
            cleaned += 1;
            continue;
        }
        let lease = if water_entry {
            control[2].min(0.55)
        } else {
            control[2]
        };
        if (tick - stamp) as f32 > lease * 60. + 1. || previous && w.reason[i] == EXPIRED {
            w.update(i, source, 0, EXPIRED, tick);
            expired += 1;
            continue;
        }
        let Some(index) = palette.iter().position(|c| *c == materials[i]) else {
            continue;
        };
        let mut appearance = styles[index];
        let mut requested = counts[index];
        if let Some((style, n)) =
            policy.and_then(|p| p.select(if bonds[i] != 0 { bonds[i] } else { parts[i] }))
        {
            appearance[3] = style as f32;
            requested = n;
        }
        if requested == 0 {
            continue;
        }
        if written == dst.len() || previous && w.reason[i] == NO_SOURCE {
            w.update(i, source, 0, NO_SOURCE, tick);
            evicted += 1;
            dropped += requested;
            continue;
        }
        // Never resurrect chips shed for a fresher source. Screen-space and
        // profile culling affect presentation only and use the same lane IDs.
        let upper = if previous { w.admitted[i] } else { 32 };
        let cap = requested.min(upper).min(budget).min(32);
        w.update(
            i,
            source,
            cap,
            if cap < requested { REDUCED } else { 0 },
            tick,
        );
        budget -= cap;
        live += u32::from(cap > 0);
        assigned += cap;
        dropped += requested - cap;
        let p = points[i];
        let salt = events::event_id(id, source);
        let drift = w.drift[i];
        // Acceleration is bounded by 4,000 m/s². The reserved value
        // requests the legacy scene wind multiplier on the render side.
        let z = if drift[1] == 0. { -8192. } else { drift[2] };
        let mut packet = [
            [p[0], p[1], p[2], (stamp & 65535) as f32],
            appearance,
            launch,
            physics,
            control,
            [
                floor,
                (salt & 0x00ff_ffff) as f32,
                requested as f32,
                cap as f32,
            ],
            [cues as f32, drift[0], z, (salt >> 24) as f32],
            finish[index],
        ];
        if water_entry {
            // A short-lived droplet cloud, with no attributed ground impacts.
            // Negative quota tag removes a droplet immediately on re-entry.
            packet[1] = [0.62, 0.82, 0.88, 3.];
            packet[2] = [0., 2.05, 0., 1.65];
            packet[3] = [physics[0].min(0.033), 7., 9.81, 0.];
            packet[4] = [5., 0.02, lease, 1.];
            packet[5][0] = p[1];
            packet[6][0] = -1.;
            packet[7] = [0.12, 0., 0.73, 0.03];
        }
        dst[written] = packet;
        written += 1;
    }
    w.save();
    for (k, value) in [
        (key("sources"), live),
        (key("allocated"), assigned),
        (key("dropped"), dropped),
        (key("expired"), expired),
        (key("cleaned"), cleaned),
        (key("evicted"), evicted),
        (key("through"), log.seq),
        (key("regular"), log.regular),
        (key("lost"), log.lost),
        (key("extraFrom"), log.begin),
        (key("extraTo"), log.end),
    ] {
        if read(id, EFFECT, k) != value {
            put_u(id, EFFECT, k, value);
        }
    }
    Ok(written)
}
#[inline(never)]
pub fn publish(tick: u32) -> Result<(), u32> {
    let mut ids = [0; MAX + 1];
    let count = psy::members(EFFECT, 0, &mut ids);
    if count > MAX {
        return Err(LIMIT);
    }
    if count == 0 {
        return Ok(());
    }
    let mut data = [[[0.; 4]; 8]; CAP];
    let mut written = 0;
    for (k, &id) in ids[..count].iter().enumerate() {
        // Equal guaranteed shares. Unused earlier slots flow to later emitters.
        let allowed = (CAP - written) / (count - k);
        written += collect(id, tick, &mut data[written..written + allowed])?;
    }
    psy::publish(CHANNEL, &data[..written]);
    Ok(())
}
struct Window<const L: usize> {
    id: u32,
    slots: usize,
    seq: [u32; L],
    admitted: [u32; L],
    reason: [u32; L],
    last: [u32; L],
    drift: [V; L],
    dirty: bool,
}
impl<const L: usize> Window<L> {
    fn read(id: u32, regular: u32) -> Self {
        let slots = (regular as usize).min(H);
        Self {
            id,
            slots,
            seq: column(id, EFFECT, key("generation"), slots),
            admitted: column(id, EFFECT, key("admitted"), slots),
            reason: column(id, EFFECT, key("reason"), slots),
            last: column(id, EFFECT, key("lastChange"), slots),
            drift: column(id, EFFECT, key("drift"), slots),
            dirty: false,
        }
    }
    fn update(&mut self, i: usize, seq: u32, cap: u32, reason: u32, tick: u32) {
        if self.seq[i] == seq && self.admitted[i] == cap && self.reason[i] == reason {
            return;
        }
        self.seq[i] = seq;
        self.admitted[i] = cap;
        self.reason[i] = reason;
        self.last[i] = tick;
        self.dirty = true;
    }
    fn save(&mut self) {
        if self.dirty {
            // The SDK writes entire fields. Reload exactly the previously
            // ignored suffix before committing, including nonzero padding.
            let n = self.slots;
            let id = self.id;
            save_column(id, key("generation"), n, &mut self.seq);
            save_column(id, key("admitted"), n, &mut self.admitted);
            save_column(id, key("reason"), n, &mut self.reason);
            save_column(id, key("lastChange"), n, &mut self.last);
            save_column(id, key("drift"), n, &mut self.drift);
        }
    }
}
#[inline(never)]
fn save_column<T: Element, const L: usize>(id: u32, k: u32, n: usize, src: &mut [T; L]) {
    if L == H {
        read_part(id, EFFECT, k, n, &mut src[n..]);
        put(id, EFFECT, k, src);
    } else {
        let mut dst = [T::default(); H];
        dst[..n].copy_from_slice(&src[..n]);
        read_part(id, EFFECT, k, n, &mut dst[n..]);
        put(id, EFFECT, k, &dst);
    }
}
fn emits(kind: u32) -> bool {
    matches!(
        kind,
        events::BREAK | events::DETACH | events::LAND | events::BURST | events::ENTER
    )
}

#[inline(never)]
fn retire(id: u32, tick: u32) -> Reply {
    let material = number(key("material"));
    let p: V = arg(key("point"));
    let extent: V = arg(key("extent"));
    let shape = number(key("shape"));
    let through = number(key("through"));
    let head = read(id, HISTORY, key("sequence"));
    if through > head {
        return Reply::fail(RANGE);
    }
    if let Err(code) = damage::distance(shape, [0.; 3], extent) {
        return Reply::fail(code);
    }
    let log = pages::Cursor::at_head(id, head);
    let slots = (log.regular as usize).min(H);
    let kinds: [u32; H] = column(id, HISTORY, key("kind"), slots);
    let points: [V; H] = column(id, HISTORY, key("point"), slots);
    let materials: [u32; H] = column(
        id,
        HISTORY,
        key("material"),
        if material != 0 { slots } else { 0 },
    );
    let mut w = Window::<H>::read(id, log.regular);
    let mut count = 0;
    for offset in 0..H as u32 {
        let Some((seq, i)) = log.latest_regular(offset) else {
            break;
        };
        if through != 0 && seq > through || !emits(kinds[i]) {
            continue;
        }
        if w.seq[i] == seq && matches!(w.reason[i], EXPIRED | CLEANED | NO_SOURCE) {
            continue;
        }
        if material != 0 && materials[i] != material {
            continue;
        }
        if damage::distance(shape, sub(points[i], p), extent).is_ok_and(|x| x <= 1.) {
            w.update(i, seq, 0, CLEANED, tick);
            count += 1;
        }
    }
    if count == 0 {
        return Reply::fail(NO_MATCH);
    }
    w.save();
    Reply::ok(count, tick)
}

pub fn bursts(id: u32) {
    let head = read(id, HISTORY, key("sequence"));
    bit(key("available"), read(id, EFFECT, key("revision")) != 0);
    result(key("sequence"), head);
    result(
        key("oldest"),
        if head == 0 {
            0
        } else {
            read(id, HISTORY, key("lost")) + 1
        },
    );
    for k in [
        key("sources"),
        key("allocated"),
        key("dropped"),
        key("expired"),
        key("cleaned"),
        key("evicted"),
        key("through"),
    ] {
        result(k, read(id, EFFECT, k));
    }
}
/// Same 24 high bits as the WebGPU chip random stream.
fn random(seed: u32, offset: u32) -> f32 {
    let mut bits = seed.wrapping_add(offset).wrapping_add(0x9e3779b9);
    bits = (bits ^ (bits >> 16)).wrapping_mul(0x85ebca6b);
    bits = (bits ^ (bits >> 13)).wrapping_mul(0xc2b2ae35);
    ((bits ^ (bits >> 16)) >> 8) as f32 * (1. / 16777216.)
}

/// Predict the first floor crossing for each attributed lane. Never a physics
/// contact. The harness or script supplies wind for optional horizontal drift.
/// A timeline sample is indexed from the source tick at 48 kHz.
#[inline(never)]
pub fn landings(id: u32) {
    let seq = number(key("sequence"));
    let wind: f32 = arg(key("wind"));
    let witness = pages::Cursor::new(id).emitter(seq);
    let (stamp, source, i, event) = witness.unwrap_or_default();
    let lane = |field| -> u32 {
        let mut value = 0;
        read_part(id, EFFECT, field, i, core::slice::from_mut(&mut value));
        value
    };
    let ok = witness.is_some() && lane(key("generation")) == seq;
    let launch: Q = scalar(id, EFFECT, key("launch"));
    let physics: Q = scalar(id, EFFECT, key("physics"));
    let control: Q = scalar(id, EFFECT, key("cleanup"));
    let floor: f32 = scalar(id, EFFECT, key("floor"));
    let cap = if ok { lane(key("admitted")).min(32) } else { 0 };
    let splash = ok && event.kind == events::ENTER && read(id, EFFECT, key("splash")) != 0;
    let mut drift = [0f32; 3];
    if ok {
        read_part(
            id,
            EFFECT,
            key("drift"),
            i,
            core::slice::from_mut(&mut drift),
        );
    }
    let [gain, measured, z] = drift;
    let x = if measured == 0. { wind * gain } else { gain };
    result(key("drift"), [x, 0., z]);
    bit(key("splash"), splash);
    let mut points = [[0.; 3]; N];
    let mut times = [0u32; N];
    let mut lanes = 0u32;
    let cues = if splash {
        0
    } else {
        read(id, EFFECT, key("cues"))
    };
    for lane in 0..cap.min(cues) {
        let seed = source.wrapping_add(lane * 1447);
        let size = physics[0] * (0.54 + 0.65 * random(seed, 5));
        let life = control[2] * (0.77 + 0.23 * random(seed, 26));
        let jitter = [11, 7, 2].map(|k| random(seed, k) * 2. - 1.);
        let v = plus([launch[0], launch[1], launch[2]], sign(jitter, launch[3]));
        let y = floor + 0.34 * size;
        let ground = (event.point[1] - y).max(0.);
        let g = physics[2].max(0.01);
        let speed = damage::sqrt((v[1] * v[1] + 2. * g * ground).max(0.00001));
        let t = ((speed + v[1]) / g).max(0.);
        if t >= life {
            continue;
        }
        lanes |= 1 << lane;
        points[lane as usize] = [
            event.point[0] + v[0] * t + 0.5 * x * t * t,
            y,
            event.point[2] + v[2] * t + 0.5 * z * t * t,
        ];
        times[lane as usize] = (t * 48000. + 0.5) as u32;
    }
    bit(key("available"), ok);
    bit(key("cosmetic"), true);
    result(key("source"), source);
    result(key("tick"), stamp);
    result(key("part"), event.part);
    result(key("material"), event.material);
    result(key("cause"), event.cause);
    result(key("admitted"), cap);
    result(key("reason"), if ok { lane(key("reason")) } else { 0 });
    result(
        key("lastChange"),
        if ok { lane(key("lastChange")) } else { 0 },
    );
    result(key("count"), lanes.count_ones());
    result(key("lanes"), lanes);
    result(key("offsetSamples"), times);
    result(key("points"), points);
}
// The material ID is a gameplay filter. Retain it when only one joint
// requests a different cosmetic response. Empty policy has no charge for
// table transfers and still supports old projects without this component.
const POLICY: u32 = key("FragmentPolicy");
const RULES: usize = N + B;
struct Policy {
    len: usize,
    keys: [u32; RULES],
    styles: [u32; RULES],
    counts: [u32; RULES],
}
impl Policy {
    fn load(id: u32) -> Result<Option<Self>, u32> {
        let len = read(id, POLICY, key("length")) as usize;
        if len == 0 {
            return Ok(None);
        };
        if len > RULES {
            return Err(RANGE);
        }
        let keys: [u32; RULES] = prefix(id, POLICY, key("keys"), len);
        if keys[0] == 0 || keys[..len].windows(2).any(|k| k[0] >= k[1]) {
            return Err(MALFORMED);
        }
        Ok(Some(Self {
            len,
            keys,
            styles: prefix(id, POLICY, key("styles"), len),
            counts: prefix(id, POLICY, key("counts"), len),
        }))
    }
    fn select(&self, id: u32) -> Option<(u32, u32)> {
        let i = self.keys[..self.len].binary_search(&id).ok()?;
        Some((self.styles[i], self.counts[i]))
    }
}

pub fn emission(id: u32) {
    let material = number(key("material"));
    let bond = number(key("bond"));
    let source = if bond != 0 { bond } else { number(key("part")) };
    let policy = Policy::load(id);
    let palette: [u32; 16] = rows(id, EFFECT, key("materials"));
    let mut tint = [0.; 4];
    let mut finish = [0.; 4];
    let mut count = 0;
    let mut ready = false;
    let mut special = false;
    if let (Some(i), Ok(table)) = (
        palette.iter().position(|&k| k != 0 && k == material),
        policy,
    ) {
        tint = rows::<Q, 16>(id, EFFECT, key("styles"))[i];
        finish = rows::<Q, 16>(id, EFFECT, key("finish"))[i];
        count = rows::<u32, 16>(id, EFFECT, key("counts"))[i];
        ready = true;
        if let Some((style, n)) = table.as_ref().and_then(|p| p.select(source)) {
            special = true;
            tint[3] = style as f32;
            count = n;
        }
    }
    result(key("source"), source);
    bit(key("available"), ready);
    bit(key("specific"), special);
    result(key("style"), tint[3] as u32);
    result(key("count"), count);
    result(key("finish"), finish);
    result(key("color"), [tint[0], tint[1], tint[2]]);
}
