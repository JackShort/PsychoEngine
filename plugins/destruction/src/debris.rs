//! Cosmetic GPU debris packet publisher, cue/retire commands, landing forecast,
//! and per-source fragment policy lookup.
//!
//! Only compact 128-byte source packets (`DebrisPacket = [[f32; 4]; 8]`) cross into
//! WebGPU presentation; individual chips never allocate physics bodies or save rows.

use crate::damage::{self, sqrt_f32};
use crate::events::{self, Event};
use crate::pages::Cursor;
use crate::requests::{self, arg_bool, arg_f32, arg_u32, arg_vec3};
use crate::schema::FragmentPolicyComponent;
use crate::sim::CollectionRuntime;
use crate::wreck::{Kind as WreckKind, Wrecks};
use crate::{
    ABSENT, DEFAULT_DEBRIS_PACKETS, ID, MALFORMED, MAX_BONDS, MAX_DEBRIS_PACKETS, MAX_PARTS,
    NO_MATCH, RANGE, Reply, STALE,
};
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::plugin::services::AtmosphereField;

/// 128-byte impact packet (`8 * vec4f`) consumed by `fragmentPose.wgsl`,
/// `fragmentShade.wgsl`, and `fragmentDraw.wgsl`.
pub type DebrisPacket = [[f32; 4]; 8];

pub const EXPIRED: u32 = 1;
pub const CLEANED: u32 = 2;
pub const NO_SOURCE: u32 = 3;
pub const REDUCED: u32 = 4;

fn emits(kind: u32) -> bool {
    matches!(
        kind,
        events::BREAK | events::DETACH | events::LAND | events::BURST | events::ENTER
    )
}

/// Chip lanes of one packet, one bit each in the shaders.
const LANES: usize = 32;

fn policy_check(policy: Option<&FragmentPolicyComponent>) -> Result<(), u32> {
    let Some(p) = policy.filter(|p| p.length > 0) else {
        return Ok(());
    };
    let len = p.length as usize;
    if len > MAX_PARTS + MAX_BONDS || p.keys.len() < len || p.styles.len() < len || p.counts.len() < len {
        return Err(RANGE);
    }
    if p.keys[0] == 0 || p.keys[..len].windows(2).any(|w| w[0] >= w[1]) {
        return Err(MALFORMED);
    }
    Ok(())
}

/// Style and count of one part or bond in a table that `policy_check` has passed.
fn policy_find(policy: Option<&FragmentPolicyComponent>, source_key: u32) -> Option<(u32, u32)> {
    let p = policy.filter(|p| p.length > 0)?;
    let i = p.keys[..p.length as usize].binary_search(&source_key).ok()?;
    Some((p.styles[i], p.counts[i]))
}

pub fn command(rt: &mut CollectionRuntime, method: &str, args: &Value, tick: u32) -> Reply {
    let Some(ref mut debris) = rt.debris else {
        return Reply::fail(ABSENT);
    };
    if debris.revision == 0 {
        return Reply::fail(ABSENT);
    }
    if debris.revision != arg_u32(args, "revision") {
        return Reply::fail(STALE);
    }
    let n = arg_u32(args, "request");
    let old = debris.last_request;
    if n == 0 || n < old {
        return Reply::fail(ID);
    }
    let payload = requests::signature(method, args);
    let mid = requests::method_id(method);
    if n == old {
        if debris.last_payload.as_slice() != payload.as_slice() || debris.last_method != mid {
            return Reply::fail(ID);
        }
        return Reply::ok(debris.last_affected, debris.last_tick);
    }
    let answer = if method == "cue" {
        cue(rt, args, tick)
    } else {
        retire(rt, args, tick)
    };
    if answer.code == 0
        && let Some(ref mut d) = rt.debris
    {
        d.last_payload = payload;
        d.last_method = mid;
        d.last_request = n;
        d.last_tick = answer.tick;
        d.last_affected = answer.count;
    }
    answer
}

fn cue(rt: &mut CollectionRuntime, args: &Value, tick: u32) -> Reply {
    let material = arg_u32(args, "material");
    let Some(ref debris) = rt.debris else {
        return Reply::fail(ABSENT);
    };
    if material == 0 || !debris.materials.contains(&material) {
        return Reply::fail(NO_MATCH);
    }
    let water = arg_bool(args, "water");
    events::push_regular(
        &mut rt.history,
        tick,
        Event {
            kind: if water { events::ENTER } else { events::BURST },
            material,
            point: arg_vec3(args, "point"),
            part: arg_u32(args, "part"),
            cause: arg_u32(args, "cause"),
            ..Default::default()
        },
    );
    Reply::ok(1, tick)
}

fn retire(rt: &mut CollectionRuntime, args: &Value, tick: u32) -> Reply {
    let material = arg_u32(args, "material");
    let p = Vec3::from(arg_vec3(args, "point"));
    let extent = arg_vec3(args, "extent");
    let shape = arg_u32(args, "shape");
    let through = arg_u32(args, "through");
    let head = rt.history.sequence;
    if through > head || shape > 2 {
        return Reply::fail(RANGE);
    }
    if let Err(code) = damage::distance(shape, [0.0; 3], extent) {
        return Reply::fail(code);
    }
    let Some(ref mut debris) = rt.debris else {
        return Reply::fail(ABSENT);
    };
    let log = Cursor::new(&rt.id, &rt.history, &rt.contact_tail);
    let mut count = 0u32;
    for offset in 0..log.rows {
        let Some((seq, i)) = log.latest_regular(offset) else {
            break;
        };
        if (through != 0 && seq > through) || !emits(rt.history.kind[i]) {
            continue;
        }
        if debris.generation[i] == seq && matches!(debris.reason[i], EXPIRED | CLEANED | NO_SOURCE)
        {
            continue;
        }
        if material != 0 && rt.history.material[i] != material {
            continue;
        }
        let diff = (Vec3::from(rt.history.point[i]) - p).to_array();
        if damage::distance(shape, diff, extent).is_ok_and(|x| x <= 1.0) {
            if debris.generation[i] != seq
                || debris.admitted[i] != 0
                || debris.reason[i] != CLEANED
            {
                debris.generation[i] = seq;
                debris.admitted[i] = 0;
                debris.reason[i] = CLEANED;
                debris.last_change[i] = tick;
            }
            count += 1;
        }
    }
    if count == 0 {
        return Reply::fail(NO_MATCH);
    }
    Reply::ok(count, tick)
}

fn make_packet(
    target_id: &str,
    source: u32,
    stamp: u32,
    point: [f32; 3],
    appearance: [f32; 4],
    finish: [f32; 4],
    launch: [f32; 4],
    physics: [f32; 4],
    control: [f32; 4],
    floor: f32,
    requested: u32,
    cap: u32,
    cues: u32,
    drift: [f32; 3],
    water_entry: bool,
    lease: f32,
) -> DebrisPacket {
    let salt = events::event_id(target_id, source);
    let z = if drift[1] == 0.0 { -8192.0 } else { drift[2] };
    let mut packet = [
        [point[0], point[1], point[2], (stamp & 65_535) as f32],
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
        finish,
    ];
    if water_entry {
        packet[1] = [0.62, 0.82, 0.88, 3.0];
        packet[2] = [0.0, 2.05, 0.0, 1.65];
        packet[3] = [physics[0].min(0.033), 7.0, 9.81, 0.0];
        packet[4] = [5.0, 0.02, lease, 1.0];
        packet[5][0] = point[1];
        packet[6][0] = -1.0;
        packet[7] = [0.12, 0.0, 0.73, 0.03];
    }
    packet
}

fn collect_mut(
    rt: &mut CollectionRuntime,
    tick: u32,
    allowed: usize,
    out: &mut Vec<DebrisPacket>,
    atmosphere_field: Option<&dyn AtmosphereField>,
    couple_atmosphere: bool,
) -> Result<usize, u32> {
    let Some(ref mut debris) = rt.debris else {
        return Ok(0);
    };
    if debris.revision == 0 {
        return Ok(0);
    }
    let physics = debris.physics;
    let control = debris.cleanup;
    if physics[0] <= 0.0
        || physics[2] <= 0.0
        || !(0.0..=1.0).contains(&physics[3])
        || control[0] < 0.0
        || control[1] < 0.0
        || control[2] <= 0.0
        || control[2] > 60.0
    {
        return Err(RANGE);
    }
    // Validate FragmentPolicy if present.
    policy_check(rt.fragment_policy.as_ref())?;

    let head = rt.history.sequence;
    if head == 0 {
        return Ok(0);
    }
    let log = Cursor::new(&rt.id, &rt.history, &rt.contact_tail);
    let wind = debris.wind;
    let wind_vector = if debris.air_tick != 0 && debris.air_tick.checked_add(1) == Some(tick) {
        [debris.air[0] * wind, 1.0, debris.air[2] * wind]
    } else if couple_atmosphere
        && let Some(atmo) = atmosphere_field
    {
        let origin = Vec3::from(rt.collection.rest);
        let sample = atmo.sample(origin, tick as f32 / world::HZ as f32);
        [sample.wind.x * wind, 1.0, sample.wind.z * wind]
    } else {
        [wind, 0.0, 0.0]
    };

    let water = debris.splash;
    let mut budget = debris.capacity;
    let launch = debris.launch;
    let floor = debris.floor;
    let cues = debris.cues;
    let mut live = 0u32;
    let (mut assigned, mut dropped, mut expired, mut cleaned, mut evicted) =
        (0u32, 0u32, 0u32, 0u32, 0u32);
    let mut written = 0usize;

    for offset in 0..log.rows {
        let Some((source, i)) = log.latest_regular(offset) else {
            break;
        };
        let stamp = rt.history.tick[i];
        let kind = rt.history.kind[i];
        if stamp > tick || !emits(kind) {
            continue;
        }
        let previous = debris.generation[i] == source;
        if !previous {
            debris.drift[i] = wind_vector;
        }
        let water_entry = water && kind == events::ENTER;
        if previous && debris.reason[i] == CLEANED {
            cleaned += 1;
            continue;
        }
        let lease = if water_entry {
            control[2].min(0.55)
        } else {
            control[2]
        };
        if (tick - stamp) as f32 > lease * 60.0 + 1.0
            || (previous && debris.reason[i] == EXPIRED)
        {
            if !previous || debris.admitted[i] != 0 || debris.reason[i] != EXPIRED {
                debris.generation[i] = source;
                debris.admitted[i] = 0;
                debris.reason[i] = EXPIRED;
                debris.last_change[i] = tick;
            }
            expired += 1;
            continue;
        }
        let mat = rt.history.material[i];
        let Some(index) = debris.materials.iter().position(|&c| c == mat && c != 0) else {
            continue;
        };
        let mut appearance = debris.styles[index];
        let mut requested = debris.counts[index];
        let rule_key = if rt.history.bond[i] != 0 {
            rt.history.bond[i]
        } else {
            rt.history.part[i]
        };
        if let Some((style, n)) = policy_find(rt.fragment_policy.as_ref(), rule_key) {
            appearance[3] = style as f32;
            requested = n;
        }
        if requested == 0 {
            continue;
        }
        if written == allowed || (previous && debris.reason[i] == NO_SOURCE) {
            if !previous || debris.admitted[i] != 0 || debris.reason[i] != NO_SOURCE {
                debris.generation[i] = source;
                debris.admitted[i] = 0;
                debris.reason[i] = NO_SOURCE;
                debris.last_change[i] = tick;
            }
            evicted += 1;
            dropped += requested;
            continue;
        }
        let upper = if previous { debris.admitted[i] } else { 32 };
        let cap = requested.min(upper).min(budget).min(32);
        let reason = if cap < requested { REDUCED } else { 0 };
        if !previous || debris.admitted[i] != cap || debris.reason[i] != reason {
            debris.generation[i] = source;
            debris.admitted[i] = cap;
            debris.reason[i] = reason;
            debris.last_change[i] = tick;
        }
        budget -= cap;
        live += u32::from(cap > 0);
        assigned += cap;
        dropped += requested - cap;

        let packet = make_packet(
            &rt.id,
            source,
            stamp,
            rt.history.point[i],
            appearance,
            debris.finish[index],
            launch,
            physics,
            control,
            floor,
            requested,
            cap,
            cues,
            debris.drift[i],
            water_entry,
            lease,
        );
        out.push(packet);
        written += 1;
    }

    debris.sources = live;
    debris.allocated = assigned;
    debris.dropped = dropped;
    debris.expired = expired;
    debris.cleaned = cleaned;
    debris.evicted = evicted;
    debris.through = log.seq;
    debris.regular = log.regular;
    debris.lost = log.lost;
    debris.extra_from = log.begin;
    debris.extra_to = log.end;

    Ok(written)
}

/// Emit deterministic GPU cosmetic debris packets from `Wrecks` break events.
fn append_wreck_packets(
    wrecks: &Wrecks,
    tick: u32,
    cap: usize,
    max_fragments: u32,
    default_wind: f32,
    atmosphere_field: Option<&dyn AtmosphereField>,
    couple_atmosphere: bool,
    out: &mut Vec<DebrisPacket>,
) {
    if out.len() >= cap || max_fragments == 0 {
        return;
    }
    let mut remaining_chips = max_fragments;
    let (now, held) = wrecks.debris_time(tick);
    for (row, _def, matter) in wrecks.debris_events() {
        if out.len() >= cap || remaining_chips == 0 {
            break;
        }
        if row.tick > now || matches!(row.kind, WreckKind::Collapse) {
            continue;
        }
        let lifetime = if row.water { 0.55f32 } else { 3.4f32 };
        let age = now - row.tick;
        if age as f32 > lifetime * 60.0 + 1.0 {
            continue;
        }
        let base_count = u32::from(matter.count).max(1);
        let scale = match row.kind {
            WreckKind::Crumble => 1.5,
            WreckKind::Land => 1.0,
            WreckKind::Loose => 0.75,
            WreckKind::Hit => 0.5,
            WreckKind::Collapse => 0.0,
        };
        let requested = ((base_count as f32 * scale).round() as u32).clamp(1, 32);
        let admitted = requested.min(remaining_chips).min(32);
        if admitted == 0 {
            continue;
        }
        remaining_chips = remaining_chips.saturating_sub(admitted);

        let rgb = if row.color != [0.0; 3] { row.color } else { matter.color };
        let appearance = [rgb[0], rgb[1], rgb[2], f32::from(matter.style)];
        let dir = Vec3::from_array(row.dir);
        let boost = row.speed.clamp(0.5, 16.0) * 0.35;
        let launch = [
            dir.x * boost,
            (dir.y * boost).max(1.8) + 0.6,
            dir.z * boost,
            (1.6 + row.size.clamp(0.1, 3.0) * 0.9 + row.speed * 0.12).min(12.0),
        ];
        let chip_radius = (0.045 + row.size.clamp(0.1, 4.0) * 0.025).clamp(0.035, 0.18);
        let physics = [chip_radius, 9.5 + matter.brittleness * 6.0, 9.81, matter.restitution.clamp(0.05, 0.65)];
        let cleanup = [4.6, 0.4, lifetime, 1.0];
        let drift = if couple_atmosphere
            && let Some(atmo) = atmosphere_field
        {
            let sample = atmo.sample(Vec3::from_array(row.point), row.tick as f32 / world::HZ as f32);
            [sample.wind.x * default_wind, 1.0, sample.wind.z * default_wind]
        } else {
            [default_wind, 0.0, 0.0]
        };
        let mut packet = make_packet(
            &row.target,
            row.sequence,
            tick - age,
            row.point,
            appearance,
            matter.finish,
            launch,
            physics,
            cleanup,
            row.floor,
            requested,
            admitted,
            2,
            drift,
            row.water,
            lifetime,
        );
        if held {
            // A normal stamp occupies 16 bits. Above it fragmentPose reads a
            // fixed age, independent of both player tick and subframe alpha.
            packet[0][3] = 65_536. + age as f32;
        }
        out.push(packet);
    }
}

/// Publish up to `max_packets` (`<= MAX_DEBRIS_PACKETS`) GPU debris packets across all debris-enabled
/// collections and breakable models.
#[allow(clippy::too_many_arguments)]
pub fn publish(
    collections: &mut BTreeMap<String, CollectionRuntime>,
    wrecks: &Wrecks,
    tick: u32,
    max_packets: usize,
    max_fragments: u32,
    default_wind: f32,
    atmosphere_field: Option<&dyn AtmosphereField>,
    couple_atmosphere: bool,
) -> Result<Vec<DebrisPacket>, u32> {
    let cap = max_packets.min(MAX_DEBRIS_PACKETS);
    let active_ids: Vec<String> = collections
        .iter()
        .filter(|(_, rt)| rt.has_debris())
        .map(|(id, _)| id.clone())
        .collect();
    if cap == 0 {
        return Ok(Vec::new());
    }
    let count = active_ids.len();
    let mut packets = Vec::with_capacity(cap.min(DEFAULT_DEBRIS_PACKETS));
    for (k, id) in active_ids.iter().enumerate() {
        let remaining = cap.saturating_sub(packets.len());
        if remaining == 0 {
            break;
        }
        let allowed = (remaining / (count - k)).max(1).min(remaining);
        if let Some(rt) = collections.get_mut(id) {
            let _ = collect_mut(
                rt,
                tick,
                allowed,
                &mut packets,
                atmosphere_field,
                couple_atmosphere,
            )?;
        }
    }
    append_wreck_packets(
        wrecks,
        tick,
        cap,
        max_fragments,
        default_wind,
        atmosphere_field,
        couple_atmosphere,
        &mut packets,
    );
    Ok(packets)
}

/// Pure read-only rebuild of derived GPU `debris_packets` after binary snapshot restore.
pub fn rebuild_packets(
    collections: &BTreeMap<String, CollectionRuntime>,
    wrecks: &Wrecks,
    tick: u32,
    max_packets: usize,
    max_fragments: u32,
    default_wind: f32,
) -> Vec<DebrisPacket> {
    let cap = max_packets.min(MAX_DEBRIS_PACKETS);
    if cap == 0 {
        return Vec::new();
    }
    let active: Vec<&CollectionRuntime> = collections
        .values()
        .filter(|rt| rt.has_debris())
        .collect();
    let count = active.len();
    let mut packets = Vec::with_capacity(cap.min(DEFAULT_DEBRIS_PACKETS));
    for (k, rt) in active.iter().enumerate() {
        let remaining = cap.saturating_sub(packets.len());
        if remaining == 0 {
            break;
        }
        let allowed = (remaining / (count - k)).max(1).min(remaining);
        let Some(ref debris) = rt.debris else {
            continue;
        };
        if rt.history.sequence == 0 {
            continue;
        }
        let log = Cursor::new(&rt.id, &rt.history, &rt.contact_tail);
        let ruled = policy_check(rt.fragment_policy.as_ref()).is_ok();
        let mut written = 0usize;
        for offset in 0..log.rows {
            if written >= allowed {
                break;
            }
            let Some((source, i)) = log.latest_regular(offset) else {
                break;
            };
            if i >= rt.history.kind.len() || i >= debris.generation.len() {
                continue;
            }
            let stamp = rt.history.tick[i];
            let kind = rt.history.kind[i];
            if stamp > tick || !emits(kind) {
                continue;
            }
            if debris.generation[i] != source
                || matches!(debris.reason[i], EXPIRED | CLEANED | NO_SOURCE)
            {
                continue;
            }
            let mat = rt.history.material[i];
            let Some(index) = debris.materials.iter().position(|&c| c == mat && c != 0) else {
                continue;
            };
            let mut appearance = debris.styles[index];
            let mut requested = debris.counts[index];
            let rule_key = if rt.history.bond[i] != 0 {
                rt.history.bond[i]
            } else {
                rt.history.part[i]
            };
            if ruled && let Some((style, n)) = policy_find(rt.fragment_policy.as_ref(), rule_key) {
                appearance[3] = style as f32;
                requested = n;
            }
            if requested == 0 {
                continue;
            }
            let water_entry = debris.splash && kind == events::ENTER;
            let lease = if water_entry {
                debris.cleanup[2].min(0.55)
            } else {
                debris.cleanup[2]
            };
            packets.push(make_packet(
                &rt.id,
                source,
                stamp,
                rt.history.point[i],
                appearance,
                debris.finish[index],
                debris.launch,
                debris.physics,
                debris.cleanup,
                debris.floor,
                requested,
                debris.admitted[i],
                debris.cues,
                debris.drift[i],
                water_entry,
                lease,
            ));
            written += 1;
        }
    }
    append_wreck_packets(
        wrecks,
        tick,
        cap,
        max_fragments,
        default_wind,
        None,
        false,
        &mut packets,
    );
    packets
}

pub fn bursts(rt: Option<&CollectionRuntime>) -> Value {
    if let Some(rt) = rt
        && let Some(ref d) = rt.debris
        && d.revision != 0
    {
        let head = rt.history.sequence;
        json!({
            "available": true,
            "sequence": head,
            "oldest": if head == 0 { 0 } else { rt.history.lost + 1 },
            "sources": d.sources,
            "allocated": d.allocated,
            "dropped": d.dropped,
            "expired": d.expired,
            "cleaned": d.cleaned,
            "evicted": d.evicted,
            "through": d.through,
        })
    } else {
        json!({
            "available": false,
            "sequence": 0,
            "oldest": 0,
            "sources": 0,
            "allocated": 0,
            "dropped": 0,
            "expired": 0,
            "cleaned": 0,
            "evicted": 0,
            "through": 0,
        })
    }
}

pub fn emission(rt: Option<&CollectionRuntime>, args: &Value) -> Value {
    let material = arg_u32(args, "material");
    let bond = arg_u32(args, "bond");
    let source = if bond != 0 {
        bond
    } else {
        arg_u32(args, "part")
    };
    let mut tint = [0.0f32; 4];
    let mut finish = [0.0f32; 4];
    let mut count = 0u32;
    let mut ready = false;
    let mut special = false;

    if let Some(rt) = rt
        && let Some(ref d) = rt.debris
        && d.revision != 0
        && let Some(i) = d.materials.iter().position(|&k| k != 0 && k == material)
        && policy_check(rt.fragment_policy.as_ref()).is_ok()
    {
        let rule = policy_find(rt.fragment_policy.as_ref(), source);
        tint = d.styles.get(i).copied().unwrap_or([0.0; 4]);
        finish = d.finish.get(i).copied().unwrap_or([0.0; 4]);
        count = d.counts.get(i).copied().unwrap_or(0);
        ready = true;
        if let Some((style, n)) = rule {
            special = true;
            tint[3] = style as f32;
            count = n;
        }
    }

    json!({
        "available": ready,
        "source": source,
        "specific": special,
        "count": count,
        "style": tint[3] as u32,
        "color": [tint[0], tint[1], tint[2]],
        "finish": finish,
    })
}

/// Same 24 high bits as `chip_random` in `shaders/fragmentPose.wgsl`.
pub fn chip_random(seed: u32, offset: u32) -> f32 {
    let mut bits = seed.wrapping_add(offset).wrapping_add(0x9e37_79b9);
    bits = (bits ^ (bits >> 16)).wrapping_mul(0x85eb_ca6b);
    bits = (bits ^ (bits >> 13)).wrapping_mul(0xc2b2_ae35);
    ((bits ^ (bits >> 16)) >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// Predict the first floor crossing for each attributed cosmetic lane (48 kHz offsets).
pub fn landings(rt: Option<&CollectionRuntime>, args: &Value) -> Value {
    let seq = arg_u32(args, "sequence");
    let wind = arg_f32(args, "wind");
    let Some(rt) = rt else {
        return empty_landings();
    };
    let Some(ref d) = rt.debris else {
        return empty_landings();
    };
    let witness = Cursor::new(&rt.id, &rt.history, &rt.contact_tail).emitter(seq);
    let (stamp, source, i, event) = witness.unwrap_or_default();
    let gen_i = d.generation.get(i).copied().unwrap_or(0);
    let ok = witness.is_some() && gen_i == seq;
    let cap = if ok {
        d.admitted.get(i).copied().unwrap_or(0).min(32)
    } else {
        0
    };
    let splash = ok && event.kind == events::ENTER && d.splash;
    let drift = if ok {
        d.drift.get(i).copied().unwrap_or([0.0; 3])
    } else {
        [0.0; 3]
    };
    let [gain, measured, z] = drift;
    let x = if measured == 0.0 { wind * gain } else { gain };

    let mut points = [[0.0f32; 3]; LANES];
    let mut times = [0u32; LANES];
    let mut lanes = 0u32;
    let cues = if splash { 0 } else { d.cues };
    let launch = d.launch;
    let physics = d.physics;
    let control = d.cleanup;
    let floor = d.floor;

    for lane in 0..cap.min(cues) {
        let seed = source.wrapping_add(lane * 1447);
        let size = physics[0] * (0.54 + 0.65 * chip_random(seed, 5));
        let life = control[2] * (0.77 + 0.23 * chip_random(seed, 26));
        let jitter = Vec3::new(
            chip_random(seed, 11) * 2.0 - 1.0,
            chip_random(seed, 7) * 2.0 - 1.0,
            chip_random(seed, 2) * 2.0 - 1.0,
        );
        let v = Vec3::new(launch[0], launch[1], launch[2]) + jitter * launch[3];
        let y = floor + 0.34 * size;
        let ground = (event.point[1] - y).max(0.0);
        let g = physics[2].max(0.01);
        let speed = sqrt_f32((v.y * v.y + 2.0 * g * ground).max(0.00001));
        let t = ((speed + v.y) / g).max(0.0);
        if t >= life {
            continue;
        }
        lanes |= 1u32 << lane;
        points[lane as usize] = [
            event.point[0] + v.x * t + 0.5 * x * t * t,
            y,
            event.point[2] + v.z * t + 0.5 * z * t * t,
        ];
        times[lane as usize] = (t * 48_000.0 + 0.5) as u32;
    }

    json!({
        "available": ok,
        "cosmetic": true,
        "source": source,
        "tick": stamp,
        "part": event.part,
        "material": event.material,
        "cause": event.cause,
        "admitted": cap,
        "reason": if ok { d.reason.get(i).copied().unwrap_or(0) } else { 0 },
        "lastChange": if ok { d.last_change.get(i).copied().unwrap_or(0) } else { 0 },
        "drift": [x, 0.0, z],
        "splash": splash,
        "count": lanes.count_ones(),
        "lanes": lanes,
        "offsetSamples": times.to_vec(),
        "points": points.to_vec(),
    })
}

fn empty_landings() -> Value {
    json!({
        "available": false,
        "cosmetic": true,
        "source": 0,
        "tick": 0,
        "part": 0,
        "material": 0,
        "cause": 0,
        "admitted": 0,
        "reason": 0,
        "lastChange": 0,
        "drift": [0.0, 0.0, 0.0],
        "splash": false,
        "count": 0,
        "lanes": 0,
        "offsetSamples": vec![0u32; LANES],
        "points": vec![[0.0f32; 3]; LANES],
    })
}
