//! Native geometric room/portal/barrier acoustics, multi-ray obstruction probing,
//! Doppler velocity tracking, acoustic zone evaluation, and Atmosphere/Water
//! environmental ambient coupling.
//!
//! Uses `glam` (`scalar-math` + `libm`) and direct `world::Physics::query` rays.

use crate::schema::{
    AcousticZoneConfig, AcousticsConfig, BarrierMaterial, DopplerConfig, EnvironmentCouplingConfig,
    MAX_QUEUE_PER_EMITTER, PortalConfig, RoomConfig, SoundscapeConfig,
};
use crate::score::{CommandBus, TICK_SAMPLES};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use world::physics::{PhysicsQuery, QueryFilter};
use world::plugin::services::{AtmosphereField, WaterField};
use world::{Physics, Result, Stage, Terrain, Water};

pub type Routes = BTreeMap<String, BTreeMap<String, Vec<Vec<String>>>>;

pub const MAX_ROUTE_HOPS: usize = 8;
pub const MAX_ROUTES_PER_PAIR: usize = 3;

#[derive(Clone, Copy, Debug)]
pub struct PortalEdge<'a> {
    pub id: &'a str,
    pub from: &'a str,
    pub to: &'a str,
    pub at: [f32; 3],
    pub open: bool,
    pub loss_db: f32,
}

#[derive(Clone, Debug)]
struct RouteCandidate<'a> {
    cost_micros: u64,
    hops: usize,
    path: Vec<&'a str>,
    room: &'a str,
    last_at: Option<[f32; 3]>,
    visited: Vec<&'a str>,
}

impl Eq for RouteCandidate<'_> {}

impl PartialEq for RouteCandidate<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cost_micros == other.cost_micros
            && self.hops == other.hops
            && self.path == other.path
            && self.room == other.room
    }
}

impl Ord for RouteCandidate<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.cost_micros
            .cmp(&other.cost_micros)
            .then_with(|| self.hops.cmp(&other.hops))
            .then_with(|| self.path.cmp(&other.path))
            .then_with(|| self.room.cmp(other.room))
    }
}

impl PartialOrd for RouteCandidate<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn quantize_route_cost(cost: f64) -> u64 {
    if !cost.is_finite() {
        return 1_000_000_000_000;
    }
    (cost.clamp(0.5, 1_000_000.0) * 1_000_000.0).round() as u64
}

/// Rank cycle-safe candidate portal paths (up to `MAX_ROUTE_HOPS` = 8 hops) by
/// acoustic attenuation and geometric length, retaining the top `MAX_ROUTES_PER_PAIR`
/// (3) lowest-attenuation paths per room pair without erroring on loop/atrium topologies.
pub fn compile_routes_from_edges<'a>(
    room_ids: impl IntoIterator<Item = &'a str>,
    edges: &[PortalEdge<'a>],
) -> Routes {
    let mut adj: BTreeMap<&'a str, Vec<(&'a str, &'a str, [f32; 3], f64)>> = BTreeMap::new();
    for edge in edges {
        let loss = if edge.loss_db.is_finite() {
            f64::from(edge.loss_db.max(0.0))
        } else {
            0.0
        };
        let closed_penalty = if edge.open { 0.0 } else { 24.0 };
        let base_cost = loss + closed_penalty + 0.5;
        adj.entry(edge.from)
            .or_default()
            .push((edge.id, edge.to, edge.at, base_cost));
        adj.entry(edge.to)
            .or_default()
            .push((edge.id, edge.from, edge.at, base_cost));
    }
    for list in adj.values_mut() {
        list.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(b.1)));
    }

    let mut routes = Routes::new();
    for src in room_ids {
        let mut heap: BinaryHeap<Reverse<RouteCandidate<'a>>> = BinaryHeap::new();
        heap.push(Reverse(RouteCandidate {
            cost_micros: 0,
            hops: 0,
            path: Vec::new(),
            room: src,
            last_at: None,
            visited: vec![src],
        }));

        while let Some(Reverse(cur)) = heap.pop() {
            if cur.room != src {
                let list = routes
                    .entry(src.to_owned())
                    .or_default()
                    .entry(cur.room.to_owned())
                    .or_default();
                if list.len() >= MAX_ROUTES_PER_PAIR {
                    continue;
                }
                list.push(cur.path.iter().map(|s| (*s).to_owned()).collect());
            }

            if cur.hops >= MAX_ROUTE_HOPS {
                continue;
            }

            if let Some(neighbors) = adj.get(cur.room) {
                for &(portal_id, next_room, next_at, base_cost) in neighbors {
                    if cur.visited.contains(&next_room) {
                        continue;
                    }
                    if next_room != src
                        && routes
                            .get(src)
                            .and_then(|m| m.get(next_room))
                            .is_some_and(|v| v.len() >= MAX_ROUTES_PER_PAIR)
                    {
                        continue;
                    }
                    let leg_dist = cur.last_at.map_or(0.0, |prev| {
                        let d = Vec3::from(next_at).distance(Vec3::from(prev));
                        if d.is_finite() { f64::from(d) } else { 0.0 }
                    });
                    let step_micros = quantize_route_cost(base_cost + leg_dist);
                    let mut next_path = Vec::with_capacity(cur.hops + 1);
                    next_path.extend_from_slice(&cur.path);
                    next_path.push(portal_id);
                    let mut next_visited = Vec::with_capacity(cur.visited.len() + 1);
                    next_visited.extend_from_slice(&cur.visited);
                    next_visited.push(next_room);
                    heap.push(Reverse(RouteCandidate {
                        cost_micros: cur.cost_micros.saturating_add(step_micros),
                        hops: cur.hops + 1,
                        path: next_path,
                        room: next_room,
                        last_at: Some(next_at),
                        visited: next_visited,
                    }));
                }
            }
        }
    }

    routes
}

/// Enumerate cycle-safe simple portal paths between rooms (up to 8 hops),
/// ranking by acoustic attenuation and path length and retaining the top 3
/// lowest-attenuation routes per room pair.
pub fn compile_routes(
    rooms: &BTreeMap<String, RoomConfig>,
    portals: &BTreeMap<String, PortalConfig>,
) -> Result<Routes> {
    let edges: Vec<PortalEdge<'_>> = portals
        .iter()
        .map(|(key, link)| PortalEdge {
            id: key.as_str(),
            from: link.from.as_str(),
            to: link.to.as_str(),
            at: link.at,
            open: link.open,
            loss_db: link.loss_db,
        })
        .collect();
    Ok(compile_routes_from_edges(
        rooms.keys().map(String::as_str),
        &edges,
    ))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompiledRoom {
    pub tight: f32,
    pub wide: f32,
    pub ir: Vec<f32>,
}

/// Precompute room algorithmic/convolution reverb send vectors and ordered IR preset list.
pub fn compile_rooms(
    rooms: &BTreeMap<String, RoomConfig>,
) -> (BTreeMap<String, CompiledRoom>, Vec<String>, bool) {
    let mut ir_set = BTreeSet::new();
    let mut has_algo = false;
    for r in rooms.values() {
        if let Some(ir) = &r.ir {
            ir_set.insert(ir.clone());
        } else {
            has_algo = true;
        }
    }
    let ir_presets: Vec<String> = ir_set.into_iter().collect();
    let mut out = BTreeMap::new();
    for (key, room) in rooms {
        let (tight, wide) = if room.ir.is_some() {
            (0.0, 0.0)
        } else {
            let size = room.size.unwrap_or(0.5);
            let (a, b) = libm::sincosf(size * std::f32::consts::FRAC_PI_2);
            (room.send * b.max(0.0), room.send * a.max(0.0))
        };
        let ir = ir_presets
            .iter()
            .map(|p| {
                if room.ir.as_deref() == Some(p.as_str()) {
                    room.send
                } else {
                    0.0
                }
            })
            .collect();
        out.insert(key.clone(), CompiledRoom { tight, wide, ir });
    }
    (out, ir_presets, has_algo)
}

/// Listener spatial state for acoustic probes, panning, zones, and Doppler.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenerState {
    pub entity: Option<String>,
    pub room: String,
    pub at: [f32; 3],
    pub right: [f32; 3],
    pub offset: [f32; 3],
    pub body: Option<String>,
    pub cut: bool,
}

impl Default for ListenerState {
    fn default() -> Self {
        Self {
            entity: None,
            room: String::new(),
            at: [0.0, 1.6, 0.0],
            right: [1.0, 0.0, 0.0],
            offset: [0.0, 1.6, 0.0],
            body: None,
            cut: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateItem {
    pub on: bool,
    pub sent: u64,
    pub sample: u64,
    pub adjustment: u64,
    pub natural: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeFacts {
    pub hits: Vec<String>,
    pub queries: u32,
    pub hit_limit: bool,
    pub direct_metres: f32,
    pub metres: f32,
    pub obstruction: f32,
    pub path: Vec<String>,
    pub delay_samples: u64,
    pub controls: BTreeMap<String, f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DopplerState {
    pub tick: u32,
    pub at: [f32; 3],
    pub ear: [f32; 3],
    pub ratio: f64,
    pub limited: bool,
    pub deferred: bool,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_away_mps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listener_toward_mps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unclamped: Option<f64>,
}

impl Default for DopplerState {
    fn default() -> Self {
        Self {
            tick: 0,
            at: [0.0; 3],
            ear: [0.0; 3],
            ratio: 1.0,
            limited: false,
            deferred: false,
            reason: "initial".into(),
            source_away_mps: None,
            listener_toward_mps: None,
            unclamped: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmitterRuntime {
    pub id: String,
    pub voice: String,
    pub entity: Option<String>,
    pub body: Option<String>,
    pub room: String,
    pub at: [f32; 3],
    pub bus: String,
    pub initial_enabled: bool,
    pub enabled: bool,
    pub playing: bool,
    pub pulse: Option<u64>,
    pub radius: f32,
    pub range: f32,
    pub reference: f32,
    pub gain: f32,
    pub doppler_cfg: Option<DopplerConfig>,
    pub next_probe: u32,
    pub end_sample: Option<u64>,
    pub queue: Vec<GateItem>,
    pub last: Option<GateItem>,
    pub total: u32,
    pub active_start_id: Option<u64>,
    pub controls: BTreeMap<String, f32>,
    pub facts: Option<ProbeFacts>,
    pub doppler: Option<DopplerState>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmitterStepRequest {
    pub at: Option<[f32; 3]>,
    pub room: Option<String>,
    pub enabled: Option<bool>,
    pub trigger: Option<bool>,
    pub offset_samples: Option<u32>,
    pub cut: Option<bool>,
}

fn inverse_distance(range: f32, reference: f32, meters: f32) -> f32 {
    let r = range.max(0.001);
    let k = (1.0 - (meters * meters) / (r * r)).max(0.0);
    k * k * reference / reference.max(meters)
}

fn make_ray(
    start: Vec3,
    end: Vec3,
    mask: u32,
    terrain: bool,
    ignore: Option<&str>,
) -> Option<PhysicsQuery> {
    let delta = end - start;
    let d = delta.length();
    if d < 0.001 {
        return None;
    }
    let dir = delta / d;
    Some(PhysicsQuery::Ray {
        origin: start.to_array(),
        direction: dir.to_array(),
        distance: d,
        filter: QueryFilter {
            layer: u32::MAX,
            mask,
            ignore: ignore.map(str::to_owned),
            sensors: false,
            terrain,
            limit: 8,
            hit_regions: false,
            subtick: None,
        },
    })
}

fn eval_material(
    hits: &[world::physics::Hit],
    barriers: &BTreeMap<String, BarrierMaterial>,
    unknown: BarrierMaterial,
    listener_body: Option<&str>,
    facts: &mut ProbeFacts,
) -> (f32, f32, u32) {
    let mut gain = 1.0f32;
    let mut cutoff = 20_000.0f32;
    let mut count = 0u32;
    if hits.len() == 8 {
        facts.hit_limit = true;
    }
    for h in hits {
        if listener_body.is_some_and(|lb| lb == h.id) {
            continue;
        }
        let mat = barriers.get(&h.id).copied().unwrap_or(unknown);
        gain *= mat.linear_gain();
        cutoff = cutoff.min(mat.cutoff_hz);
        count += 1;
        if facts.hits.len() < 12 && !facts.hits.iter().any(|x| x == &h.id) {
            facts.hits.push(h.id.clone());
        }
    }
    (gain, cutoff, count)
}

pub struct ProbeContext<'a> {
    pub acoustics: &'a AcousticsConfig,
    pub barriers: &'a BTreeMap<String, BarrierMaterial>,
    pub portals: &'a BTreeMap<String, PortalConfig>,
    pub portal_open: &'a BTreeMap<String, bool>,
    pub routes: &'a Routes,
    pub rooms: &'a BTreeMap<String, CompiledRoom>,
    pub ir_count: usize,
    pub physics: &'a Physics,
    pub terrain: &'a Terrain,
}

/// Trace a 1-, 3-, or 5-ray fan from listener to emitter, evaluate barrier
/// attenuation, compare against open multi-hop portal routes, and compute
/// pan, tone, room reverb sends, and propagation delay.
pub fn probe_emitter(
    ctx: &ProbeContext<'_>,
    emitter_at: [f32; 3],
    emitter_room: &str,
    emitter_body: Option<&str>,
    radius: f32,
    range: f32,
    reference: f32,
    emitter_gain: f32,
    listener: &ListenerState,
) -> ProbeFacts {
    let ear = Vec3::from(listener.at);
    let pos = Vec3::from(emitter_at);
    let delta = pos - ear;
    let distance = delta.length();
    let mut facts = ProbeFacts {
        direct_metres: distance,
        metres: distance,
        ..Default::default()
    };

    let mut targets = Vec::with_capacity(5);
    targets.push(pos);
    if ctx.acoustics.rays > 1 && radius > 0.0 && distance > 0.001 {
        let v = delta / distance;
        let side = if v.y.abs() > 0.9999 {
            Vec3::X
        } else {
            Vec3::new(-v.z, 0.0, v.x).normalize_or_zero()
        };
        let r = (distance * 0.45).min(radius);
        targets.push(pos + side * r);
        targets.push(pos - side * r);
        if ctx.acoustics.rays == 5 {
            let up = Vec3::new(
                v.y * side.z,
                v.z * side.x - v.x * side.z,
                -v.y * side.x,
            );
            targets.push(pos + up * r);
            targets.push(pos - up * r);
        }
    }

    let rays: Vec<PhysicsQuery> = targets
        .into_iter()
        .filter_map(|t| {
            make_ray(
                ear,
                t,
                ctx.acoustics.mask,
                ctx.acoustics.terrain,
                emitter_body,
            )
        })
        .collect();

    let mut power = 0.0f32;
    let mut treble = 0.0f32;
    let mut blocked = 0u32;
    let row_count = if rays.is_empty() {
        1usize
    } else {
        facts.queries = rays.len() as u32;
        rays.len()
    };

    if rays.is_empty() {
        power = 1.0;
        treble = 20_000.0 * 20_000.0;
    } else {
        for q in &rays {
            let hits = ctx.physics.query(ctx.terrain, q).unwrap_or_default();
            let (g, c, cnt) = eval_material(
                &hits,
                ctx.barriers,
                ctx.acoustics.unknown,
                listener.body.as_deref(),
                &mut facts,
            );
            let w = g * g;
            if cnt > 0 {
                blocked += 1;
            }
            power += w;
            treble += w * c * c;
        }
    }

    facts.obstruction = blocked as f32 / row_count as f32;
    let mut meters = distance;
    let mut pan_point = pos;
    let mut gain = libm::sqrtf(power / row_count as f32) * inverse_distance(range, reference, distance);
    let mut cutoff = if power > 0.0 {
        libm::sqrtf(treble / power)
    } else {
        80.0
    };
    let mut chosen_path: Vec<String> = Vec::new();

    // Test open portal routes when direct path is obstructed across rooms.
    if blocked > 0 && !listener.room.is_empty() && listener.room != emitter_room
        && let Some(paths) = ctx
            .routes
            .get(&listener.room)
            .and_then(|m| m.get(emitter_room))
    {
        for labels in paths {
            if !labels
                .iter()
                .all(|k| ctx.portal_open.get(k).copied().unwrap_or(false))
            {
                continue;
            }
            let mut start = ear;
            let mut length = 0.0f32;
            let mut through = 1.0f32;
            let mut tone = 20_000.0f32;
            let mut segments = Vec::new();
            for key in labels {
                let Some(p) = ctx.portals.get(key) else {
                    through = 0.0;
                    break;
                };
                let p_at = Vec3::from(p.at);
                length += (p_at - start).length();
                through *= crate::dsp::gain(-p.loss_db);
                tone = tone.min(p.cutoff_hz);
                if let Some(q) = make_ray(
                    start,
                    p_at,
                    ctx.acoustics.mask,
                    ctx.acoustics.terrain,
                    emitter_body,
                ) {
                    segments.push(q);
                }
                start = p_at;
            }
            if let Some(q) = make_ray(
                start,
                pos,
                ctx.acoustics.mask,
                ctx.acoustics.terrain,
                emitter_body,
            ) {
                segments.push(q);
            }
            length += (pos - start).length();
            through *= inverse_distance(range, reference, length);
            if through <= gain {
                continue;
            }
            facts.queries += segments.len() as u32;
            for q in &segments {
                let hits = ctx.physics.query(ctx.terrain, q).unwrap_or_default();
                let (g, c, _) = eval_material(
                    &hits,
                    ctx.barriers,
                    ctx.acoustics.unknown,
                    listener.body.as_deref(),
                    &mut facts,
                );
                through *= g;
                tone = tone.min(c);
            }
            if through > gain {
                gain = through;
                cutoff = tone;
                meters = length;
                if let Some(first_p) = labels.first().and_then(|k| ctx.portals.get(k)) {
                    pan_point = Vec3::from(first_p.at);
                }
                chosen_path = labels.clone();
            }
        }
    }

    let pan_axis = pan_point - ear;
    let right = Vec3::from(listener.right).normalize_or_zero();
    let pan = pan_axis.dot(right) / pan_axis.length().max(0.00001);
    let zone = ctx.rooms.get(&listener.room);
    let tight = zone.map_or(0.0, |z| z.tight);
    let wide = zone.map_or(0.0, |z| z.wide);

    facts.path = chosen_path;
    facts.metres = meters;
    facts.delay_samples =
        (f64::from(meters) * 48_000.0 / f64::from(ctx.acoustics.speed_mps)).round().max(0.0) as u64;

    let mut controls = BTreeMap::new();
    controls.insert(
        "amp".into(),
        (gain * emitter_gain * 10_000.0).round() / 10_000.0,
    );
    controls.insert(
        "pan".into(),
        ((pan * 10_000.0).round() / 10_000.0).clamp(-1.0, 1.0),
    );
    controls.insert("tone".into(), cutoff.round().clamp(80.0, 20_000.0));
    controls.insert("tight".into(), (tight * 100_000.0).round() / 100_000.0);
    controls.insert("wide".into(), (wide * 100_000.0).round() / 100_000.0);
    if ctx.ir_count > 0 {
        for k in 0..ctx.ir_count {
            let v = zone.and_then(|z| z.ir.get(k).copied()).unwrap_or(0.0);
            controls.insert(format!("ir_{k}"), (v * 100_000.0).round() / 100_000.0);
        }
    }
    facts.controls = controls;
    facts
}

/// Update Doppler pitch state from consecutive 60 Hz positions along the active
/// direct or portal-bent propagation legs (matching `runtime.psy::motion`).
pub fn update_doppler(
    tick: u32,
    emitter: &mut EmitterRuntime,
    listener: &ListenerState,
    portals: &BTreeMap<String, PortalConfig>,
    speed_mps: f32,
    cut: bool,
    audible: bool,
) {
    let Some(cfg) = emitter.doppler_cfg else {
        return;
    };
    let prev = emitter.doppler.clone();
    let at = emitter.at;
    let ear = listener.at;
    let path = emitter
        .facts
        .as_ref()
        .map(|f| f.path.as_slice())
        .unwrap_or(&[]);

    let mut d = DopplerState {
        tick,
        at,
        ear,
        ratio: 1.0,
        limited: false,
        deferred: false,
        reason: "initial".into(),
        source_away_mps: None,
        listener_toward_mps: None,
        unclamped: None,
    };

    if !audible {
        d.reason = "inactive".into();
        emitter.doppler = Some(d);
        return;
    }
    if cut {
        d.reason = "cut".into();
    } else if let Some(prev) = prev {
        let a = Vec3::from(at) - Vec3::from(prev.at);
        let b = Vec3::from(ear) - Vec3::from(prev.ear);
        let last_wp = path
            .last()
            .and_then(|k| portals.get(k))
            .map(|p| Vec3::from(p.at))
            .unwrap_or_else(|| Vec3::from(ear));
        let first_wp = path
            .first()
            .and_then(|k| portals.get(k))
            .map(|p| Vec3::from(p.at))
            .unwrap_or_else(|| Vec3::from(at));
        let from = Vec3::from(at) - last_wp;
        let to = first_wp - Vec3::from(ear);

        if 60.0 * a.length().max(b.length()) >= 0.95 * speed_mps {
            d.reason = "speed".into();
        } else if from.length().min(to.length()) < 0.001 {
            d.reason = "coincident".into();
        } else {
            let from_u = from.normalize_or_zero();
            let to_u = to.normalize_or_zero();
            let src_away = 60.0 * f64::from(a.dot(from_u));
            let lst_toward = 60.0 * f64::from(b.dot(to_u));
            let c = f64::from(speed_mps);
            let unclamped = (c + lst_toward) / (c + src_away);
            let (lo, hi) = cfg.bounds();
            let ratio = ((unclamped * 1e6).round() / 1e6).clamp(lo, hi);
            d.source_away_mps = Some(src_away);
            d.listener_toward_mps = Some(lst_toward);
            d.unclamped = Some(unclamped);
            d.ratio = ratio;
            d.limited = unclamped < lo || unclamped > hi;
            d.reason = if path.is_empty() {
                "direct".into()
            } else {
                "portal".into()
            };
        }
    }

    emitter.doppler = Some(d);
}

pub fn queue_gate(emitter: &mut EmitterRuntime, on: bool, sent: u64, transit: u64) -> Result<()> {
    if emitter.queue.len() >= MAX_QUEUE_PER_EMITTER {
        return Err("too many source gate changes in flight".into());
    }
    let raw = sent.saturating_add(transit);
    let previous = emitter
        .queue
        .last()
        .map(|g| g.sample)
        .or_else(|| emitter.last.as_ref().map(|g| g.sample));
    let due = match previous {
        None => raw,
        Some(prev) => raw.max((prev / TICK_SAMPLES + 1) * TICK_SAMPLES),
    };
    emitter.queue.push(GateItem {
        on,
        sent,
        sample: due,
        adjustment: due.saturating_sub(raw),
        natural: false,
    });
    Ok(())
}

/// Step one emitter on tick `tick` (`now = tick * 800`), running acoustic probes,
/// emitting smoothed parameter changes, advancing gate arrivals & pulse releases,
/// and updating Doppler state.
#[allow(clippy::too_many_arguments)]
pub fn step_emitter(
    ctx: &ProbeContext<'_>,
    tick: u32,
    now: u64,
    emitter: &mut EmitterRuntime,
    request: &EmitterStepRequest,
    listener: &ListenerState,
    mut changed: bool,
    has_algo: bool,
    bus: &mut CommandBus,
) -> Result<u32> {
    if emitter.pulse.is_some() {
        if request.enabled.is_some() {
            return Err("a pulse uses trigger in place of enabled".into());
        }
    } else if request.trigger.is_some() {
        return Err("only pulse sources accept trigger".into());
    }
    let fire = request.trigger == Some(true);
    let offset = request.offset_samples.unwrap_or(0);
    if offset >= world::audio::TICK {
        return Err("offsetSamples outside 0..=799".into());
    }
    let on = emitter.pulse.is_none()
        && request.enabled.unwrap_or(if emitter.facts.is_some() {
            emitter.enabled
        } else {
            emitter.initial_enabled
        });

    if let Some(room) = &request.room {
        if !ctx.rooms.is_empty() && !ctx.rooms.contains_key(room) {
            return Err(format!("unknown emitter room {room}"));
        }
        if *room != emitter.room {
            changed = true;
            emitter.room = room.clone();
        }
    }
    if let Some(at) = request.at {
        emitter.at = at;
    }
    let cut = request.cut.unwrap_or(false) || listener.cut;
    if emitter.doppler_cfg.is_some() && cut {
        changed = true;
    }

    let monitor = on || emitter.playing || !emitter.queue.is_empty();
    let mut queries = 0u32;

    if emitter.facts.is_none()
        || changed
        || fire
        || on != emitter.enabled
        || (monitor && tick >= emitter.next_probe)
    {
        let facts = probe_emitter(
            ctx,
            emitter.at,
            &emitter.room,
            emitter.body.as_deref(),
            emitter.radius,
            emitter.range,
            emitter.reference,
            emitter.gain,
            listener,
        );
        queries = facts.queries;
        emitter.next_probe = tick.saturating_add(ctx.acoustics.every_ticks);
        if fire || emitter.enabled != on {
            queue_gate(emitter, fire || on, now + u64::from(offset), facts.delay_samples)?;
        }
        emitter.enabled = on;

        if monitor || !emitter.queue.is_empty() {
            let mut param_names: Vec<String> = if !has_algo && ctx.ir_count > 0 {
                vec!["tone".into(), "amp".into(), "pan".into()]
            } else {
                vec![
                    "tone".into(),
                    "amp".into(),
                    "pan".into(),
                    "tight".into(),
                    "wide".into(),
                ]
            };
            for k in 0..ctx.ir_count {
                param_names.push(format!("ir_{k}"));
            }
            for name in param_names {
                if let Some(&val) = facts.controls.get(&name) {
                    let prev = emitter.controls.get(&name).copied();
                    if prev.is_none_or(|p| (p - val).abs() > 1e-7) {
                        bus.emit_param(format!("{}_{name}", emitter.voice), val, 0);
                        emitter.controls.insert(name, val);
                    }
                }
            }
        }
        emitter.facts = Some(facts);
    }

    if emitter.doppler_cfg.is_some() {
        update_doppler(
            tick,
            emitter,
            listener,
            ctx.portals,
            ctx.acoustics.speed_mps,
            cut,
            monitor || !emitter.queue.is_empty(),
        );
    }

    let finish_before = |em: &mut EmitterRuntime, end: u64, bus: &mut CommandBus| -> Result<()> {
        if let Some(release) = em.end_sample
            && release < end
        {
            if release < now {
                return Err("late sample release".into());
            }
            bus.emit_stop(em.voice.clone(), (release - now) as u32);
            em.last = Some(GateItem {
                on: false,
                sent: now,
                sample: release,
                adjustment: 0,
                natural: true,
            });
            em.playing = false;
            em.active_start_id = None;
            em.total = em.total.saturating_add(1);
            em.end_sample = None;
        }
        Ok(())
    };

    if emitter
        .queue
        .first()
        .is_some_and(|item| item.sample < now + TICK_SAMPLES)
    {
        let item = emitter.queue.remove(0);
        if item.sample < now {
            return Err("late gate arrival".into());
        }
        finish_before(emitter, item.sample, bus)?;
        if let Some(pulse_len) = emitter.pulse {
            emitter.end_sample = Some(item.sample.saturating_add(pulse_len));
        }
        let item_offset = (item.sample - now) as u32;
        if item.on {
            let sid = bus.emit_sound(
                emitter.voice.clone(),
                emitter.voice.clone(),
                emitter.bus.clone(),
                2,
                item_offset,
                Some(emitter.at),
                Some(emitter.gain),
                None,
            );
            emitter.active_start_id = Some(sid);
        } else {
            bus.emit_stop(emitter.voice.clone(), item_offset);
            emitter.active_start_id = None;
        }
        emitter.playing = item.on;
        emitter.last = Some(item);
        emitter.total = emitter.total.saturating_add(1);
    }
    finish_before(emitter, now + TICK_SAMPLES, bus)?;
    Ok(queries)
}

/// Apply deferred-safe Doppler rate parameter updates after priority commands.
pub fn apply_doppler_commands(emitters: &mut BTreeMap<String, EmitterRuntime>, bus: &mut CommandBus) {
    for em in emitters.values_mut() {
        if em.doppler_cfg.is_none() {
            continue;
        }
        let Some(d) = em.doppler.as_mut() else {
            continue;
        };
        d.deferred = false;
        let current_rate = em.controls.get("rate").copied().unwrap_or(1.0);
        let ratio = d.ratio as f32;
        if d.reason == "inactive" || (ratio - current_rate).abs() <= 1e-7 {
            continue;
        }
        if bus.remaining() == 0 {
            d.deferred = true;
            continue;
        }
        bus.emit_param(format!("{}_rate", em.voice), ratio, 0);
        em.controls.insert("rate".into(), ratio);
    }
}

// ============================================================================
// Spatial Acoustic Zones (Equal-Power Blending)
// ============================================================================

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoneEvaluation {
    pub active_zone: Option<String>,
    pub active_soundscape: Option<String>,
    pub peak_send: f32,
    pub lowpass_hz: Option<f32>,
    pub sends: BTreeMap<String, f32>,
}

fn zone_amount(center: [f32; 3], half_extents: [f32; 3], fade: f32, send: f32, point: Vec3) -> f32 {
    let outside = (point - Vec3::from(center)).abs() - Vec3::from(half_extents);
    let dist = outside.max(Vec3::ZERO).length();
    if dist == 0.0 {
        send
    } else if dist >= fade {
        0.0
    } else {
        send * (1.0 - dist / fade)
    }
}

/// Evaluate equal-power L2-normalized reverb sends across all spatial zones.
pub fn evaluate_zones(zones: &[AcousticZoneConfig], point: [f32; 3]) -> ZoneEvaluation {
    let p = Vec3::from(point);
    let mut raw_u: Vec<(&AcousticZoneConfig, f32, f32)> = Vec::with_capacity(zones.len());
    let mut norm_sq = 0.0f32;
    let mut peak_send = 0.0f32;
    let mut best_zone: Option<(&AcousticZoneConfig, f32)> = None;
    let mut lowpass: Option<f32> = None;

    for z in zones {
        let raw = zone_amount(z.center, z.half_extents, z.fade, z.send, p);
        peak_send = peak_send.max(raw);
        let u = if z.send > 0.0 {
            raw / z.send
        } else {
            let outside = (p - Vec3::from(z.center)).abs() - Vec3::from(z.half_extents);
            let dist = outside.max(Vec3::ZERO).length();
            if dist == 0.0 {
                1.0
            } else if dist < z.fade && z.fade > 0.0 {
                1.0 - dist / z.fade
            } else {
                0.0
            }
        };
        if u > 0.0 {
            norm_sq += u * u;
            if let Some(lp) = z.lowpass_hz {
                let eff = 20_000.0 + (lp - 20_000.0) * u;
                lowpass = Some(lowpass.map_or(eff, |prev| prev.min(eff)));
            }
            let replace = match best_zone {
                None => true,
                Some((prev, prev_u)) => {
                    z.priority > prev.priority
                        || (z.priority == prev.priority && (u > prev_u || (u == prev_u && z.id < prev.id)))
                }
            };
            if replace {
                best_zone = Some((z, u));
            }
        }
        raw_u.push((z, raw, u));
    }

    let scale = if norm_sq > 1.0 {
        1.0 / libm::sqrtf(norm_sq)
    } else {
        1.0
    };
    let mut sends = BTreeMap::new();
    for (z, _, u) in raw_u {
        if u > 0.0 && z.send > 0.0 {
            sends.insert(z.id.clone(), u * scale * z.send);
        }
    }

    ZoneEvaluation {
        active_zone: best_zone.map(|(z, _)| z.id.clone()),
        active_soundscape: best_zone.and_then(|(z, _)| z.soundscape.clone()),
        peak_send,
        lowpass_hz: lowpass,
        sends,
    }
}

/// Resolve an automatic room ID from spatially bounded rooms or zones at `point`.
pub fn detect_room_at(
    rooms: &BTreeMap<String, RoomConfig>,
    zones: &[AcousticZoneConfig],
    point: [f32; 3],
) -> Option<String> {
    let p = Vec3::from(point);
    for (id, r) in rooms {
        if let (Some(c), Some(h)) = (r.center, r.half_extents) {
            let outside = (p - Vec3::from(c)).abs() - Vec3::from(h);
            if outside.max(Vec3::ZERO).length() == 0.0 {
                return Some(id.clone());
            }
        }
    }
    evaluate_zones(zones, point).active_zone
}

// ============================================================================
// AtmosphereField + WaterField Environmental Coupling
// ============================================================================

/// Live environmental acoustics reading sampled from `AtmosphereField` & `WaterField`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentAudio {
    pub wind_speed: f32,
    pub wind_norm: f32,
    pub rain: f32,
    pub snow: f32,
    pub wetness: f32,
    pub fog: f32,
    pub submerged: bool,
    pub submersion_depth: f32,
    pub water_proximity: f32,
    pub water_speed: f32,
    pub water_foam: f32,
    pub waterfall_proximity: f32,
    pub underwater_cutoff_hz: f32,
    pub underwater_gain: f32,
    pub soundscape_gains: BTreeMap<String, f32>,
}

/// Sample `AtmosphereField` and `WaterField` (falling back to `stage.weather` /
/// `stage.terrain` when sibling plugins are absent) and compute ambient soundscape gains.
pub fn evaluate_environment(
    cfg: &EnvironmentCouplingConfig,
    soundscapes: &[SoundscapeConfig],
    active_zone: Option<&str>,
    listener_at: [f32; 3],
    seconds: f32,
    stage: &Stage,
    atmosphere: Option<&dyn AtmosphereField>,
    water: Option<&dyn WaterField>,
) -> EnvironmentAudio {
    let mut env = EnvironmentAudio {
        underwater_cutoff_hz: 20_000.0,
        underwater_gain: 1.0,
        ..Default::default()
    };
    if !cfg.enabled {
        return env;
    }

    let p = Vec3::from(listener_at);

    // 1. Atmosphere / weather coupling.
    if let Some(atmo) = atmosphere {
        let s = atmo.sample(p, seconds);
        env.wind_speed = s.wind.length();
        env.rain = s.rain.clamp(0.0, 1.0);
        env.snow = s.snow.clamp(0.0, 1.0);
        env.wetness = s.wetness.clamp(0.0, 1.0);
        env.fog = s.fog.clamp(0.0, 1.0);
    } else {
        let w = &stage.weather;
        let mut sum = 0.0f32;
        let mut drift = Vec3::ZERO;
        for v in &stage.atmosphere.volumes {
            let d = v.sample(p, seconds, w.wind);
            sum += d;
            drift += Vec3::from(v.velocity) * d;
        }
        if sum > 0.0 {
            drift /= sum;
        }
        env.wind_speed = (w.wind * 5.0 + drift.length()).max(0.0);
        env.rain = w.rain.clamp(0.0, 1.0);
        env.snow = w.snow.clamp(0.0, 1.0);
        env.wetness = env.rain;
        env.fog = w.fog.clamp(0.0, 1.0);
    }
    env.wind_norm = (env.wind_speed / cfg.wind_reference_mps.max(1.0)).clamp(0.0, 1.0);

    // 2. Water / ocean / waterfall / underwater coupling.
    let water_sample = if let Some(wf) = water {
        wf.sample(p, seconds)
    } else if stage.terrain.water != Water::Dry && stage.terrain.water_at(p.x, p.z) {
        Some(world::plugin::services::WaterSurfaceSample {
            height: stage.water_y,
            normal: Vec3::Y,
            velocity: Vec3::ZERO,
            foam: 0.0,
            wake: 0.0,
            edge: 1.0e6,
            density: 1.0,
            drag: 2.5,
            is_waterfall: false,
            kind: if stage.terrain.water == Water::Sea { 1 } else { 3 },
        })
    } else {
        None
    };

    if let Some(ws) = water_sample {
        let dy = ws.height - p.y;
        if dy > 0.0 && !ws.is_waterfall {
            env.submerged = true;
            env.submersion_depth = dy;
            env.water_proximity = 1.0;
            env.underwater_cutoff_hz = cfg.underwater_cutoff_hz;
            env.underwater_gain = cfg.underwater_gain;
        } else {
            let dist = dy.abs();
            env.water_proximity = (1.0 - dist / cfg.water_search_radius).clamp(0.0, 1.0);
        }
        env.water_speed = ws.velocity.length();
        env.water_foam = ws.foam.clamp(0.0, 1.0);
        if ws.is_waterfall {
            env.waterfall_proximity = (1.0 - (ws.height - p.y).abs() / cfg.water_search_radius)
                .clamp(0.0, 1.0);
        }
    } else if let Some(wf) = water {
        // Check shoreline bank proximity when standing on nearby land.
        let bank = wf.bank(p.x, p.z);
        if bank.is_finite() && bank < cfg.water_search_radius {
            env.water_proximity = (1.0 - bank.max(0.0) / cfg.water_search_radius).clamp(0.0, 1.0);
        }
        if let Some(fall) = wf.waterfall(p, None, None) {
            let dist = (fall.height - p.y).abs();
            env.waterfall_proximity = (1.0 - dist / cfg.water_search_radius).clamp(0.0, 1.0);
        }
    }

    // 3. Evaluate ambient soundscape gains.
    for sc in soundscapes {
        if let Some(req_zone) = &sc.zone
            && active_zone != Some(req_zone.as_str())
        {
            env.soundscape_gains.insert(sc.id.clone(), 0.0);
            continue;
        }
        let wind_t = ((env.wind_speed - sc.min_wind_mps)
            / (sc.max_wind_mps - sc.min_wind_mps).max(0.1))
        .clamp(0.0, 1.0);
        let water_energy = env.water_proximity * (0.4 + 0.6 * (env.water_foam + (env.water_speed * 0.25).min(1.0)).min(1.0));
        let mut g = sc.base_gain
            + sc.wind_gain * wind_t
            + sc.rain_gain * env.rain
            + sc.snow_gain * env.snow
            + sc.water_gain * water_energy
            + sc.waterfall_gain * env.waterfall_proximity
            + sc.underwater_gain * if env.submerged { 1.0 } else { 0.0 };
        if env.submerged && sc.underwater_gain == 0.0 {
            g *= cfg.underwater_gain;
        }
        env.soundscape_gains.insert(sc.id.clone(), g.clamp(0.0, 2.0));
    }

    env
}
