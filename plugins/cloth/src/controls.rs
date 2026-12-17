// Agent-facing bounded commands. Resolve every referenced ID and range first,
// then make a change on the committed instance's next simulation snapshot.
use crate::{
    AIRFLOW, CUT, FLOW, INSPECT, MESH, PLUCK, RESET, VERTEX, argument, flow, indexed::*, key,
    math::*, psy, records::Data, report_metrics,
};

const DISTANCE: u32 = key("setDistance");
const REPRESENTATION: u32 = key("representation");
const ACTIVATE: u32 = key("activate");
const ATTACH: u32 = key("attach");
const RELEASE: u32 = key("release");
const CONSTRAINT: u32 = key("setConstraint");
const MATERIAL: u32 = key("setMaterial");
const SUBMIT: u32 = key("submit");
const ATTACHMENT: u32 = key("attachment");
const NODES: u32 = key("nodes");
const CONTACTS: u32 = key("contacts");
const EVENTS: u32 = key("events");
const STITCH: u32 = key("stitch");
const BUDGET: u32 = key("budget");

pub fn indexed_only(token: u32) -> bool {
    matches!(
        token,
        ATTACH
            | DISTANCE
            | REPRESENTATION
            | ACTIVATE
            | RELEASE
            | CONSTRAINT
            | MATERIAL
            | SUBMIT
            | ATTACHMENT
            | NODES
            | CONTACTS
            | EVENTS
            | STITCH
            | BUDGET
    )
}
macro_rules! out {
    ($($field:literal:$value:expr),+$(,)?)=>{$(psy::result(key($field),&$value);)+}
}
fn u(name: &str) -> u32 {
    argument(key(name))
}
fn scalar(name: &str) -> f32 {
    argument(key(name))
}

fn query(p: &Sheet, token: u32) {
    let available = p.active != 0 && p.tick != 0 && p.authority != 0;
    if matches!(
        token,
        ATTACHMENT | NODES | CONTACTS | EVENTS | STITCH | BUDGET
    ) {
        out!("tick":p.tick,"instance":p.owner,"authority":p.authority,
             "ready":u32::from(available || (token==BUDGET && p.tick!=0)));
    }
    match token {
        REPRESENTATION => crate::distance::query(p),
        INSPECT => {
            if available {
                report_metrics(&p.m, p.tick, p.broken);
            } else {
                report_metrics(&Default::default(), 0, 0);
            }
        }
        FLOW if available => flow::report(&p.flow, &p.m, p.tick),
        FLOW => flow::report(&Default::default(), &Default::default(), 0),
        MESH | NODES => {
            let mut pos = [ZERO.xyz(); VERTS];
            let mut vel = pos;
            let mut pins = [0u32; VERTS];
            if available {
                for i in 0..p.n as usize {
                    pos[i] = (p.origin + p.x[i]).xyz();
                    vel[i] = p.v[i].xyz();
                    pins[i] = p.pinned[i];
                }
            }
            if token == NODES {
                out!("count":p.n,"positions":pos,"velocities":vel,"pinned":pins,
                     "strain":if available {p.strain} else {[0.;VERTS]},
                     "mass":if available {p.masses} else {[0.;VERTS]});
            } else {
                let mut x = [[0.; 3]; 56];
                let mut v = x;
                let mut b = [0u32; 56];
                if p.n <= 56 {
                    x.copy_from_slice(&pos[..56]);
                    v.copy_from_slice(&vel[..56]);
                    b.copy_from_slice(&pins[..56]);
                }
                out!("ready":u32::from(available&&p.n<=56),"tick":p.tick,"torn":if available{p.broken}else{0},
                     "positions":x,"velocities":v,"pinned":b);
            }
        }
        VERTEX => {
            let index = u("index");
            let i = index as usize;
            let found = available && index < p.n;
            let split = p.weld[..p.seams as usize]
                .iter()
                .any(|s| s.cause != 0 && (s.a == index || s.b == index));
            out!("ready":u32::from(found),"position":if found{(p.origin+p.x[i]).xyz()}else{ZERO.xyz()},
                 "velocity":if found{p.v[i].xyz()}else{ZERO.xyz()},"pinned":u32::from(found&&p.pinned[i]!=0),
                 "split":u32::from(found&&split));
        }
        ATTACHMENT => {
            let target = u("attachment");
            let a = p.bind[..p.mounts as usize]
                .iter()
                .find(|a| available && a.id == target)
                .copied()
                .unwrap_or_default();
            out!("available":u32::from(a.id!=0),"attached":a.attached,"automatic":a.automatic,
                 "submitted":a.submitted,"id":a.id,"entity":a.body,"pinned":a.count,"point":a.application.xyz(),
                 "reaction":a.reaction.xyz(),"torque":a.torque.xyz(),"error":a.error,"strength":a.strength,
                 "distance":a.distance,"compliance":a.compliance);
        }
        CONTACTS => {
            let s = if available {
                p.stats
            } else {
                Measured::default()
            };
            out!("hits":s.contacts,"checks":s.checks,"residual":s.residual,
                "projection":if available{p.m.depth}else{0.},"exhausted":s.exhausted,"selfHits":s.self_hits,
                "contactLimit":if available{p.limit}else{0u32},
                "remaining":if available{p.limit.saturating_sub(s.contacts)}else{0u32},
                "requested":s.contacts+s.exhausted,"rejections":s.rejections,
                "firstRejected":s.first_rejected,
                "initialTests":s.initial_tests,
                "initialOverlaps":s.initial_overlaps,"initialDepth":s.initial_depth,
                "coupledHits":s.coupled_hits,
                "swept":s.sweeps,"depth":if available{p.depth}else{[0.;VERTS]});
        }
        STITCH => {
            let seam = u("seam");
            let segment = u("segment");
            let s = p.weld[..p.seams as usize]
                .iter()
                .find(|s| available && s.id == seam && s.segment == segment)
                .copied()
                .unwrap_or_default();
            let damage = if s.cause != 0 {
                1.
            } else {
                s.over as f32 / s.duration.max(1) as f32
            };
            out!("available":u32::from(s.id!=0),"opened":u32::from(s.cause!=0),"tension":s.tension,
                 "damage":damage,"gap":s.gap,"openedTick":s.at,"cause":s.cause);
        }
        EVENTS => {
            let mut times = [0u32; 16];
            let mut causes = times;
            let mut seams = times;
            let mut segments = times;
            let offset = u("offset");
            let count = if available { p.events } else { 0 };
            let n = count.saturating_sub(offset).min(16);
            for j in 0..n as usize {
                let s = p.weld[p.history[offset as usize + j] as usize];
                times[j] = s.at;
                causes[j] = s.cause;
                seams[j] = s.id;
                segments[j] = s.segment;
            }
            out!("count":count,"returned":n,"timestamps":times,"causes":causes,
                "seams":seams,"segments":segments);
        }
        BUDGET => {
            let s = p.stats;
            out!("version":1u32,"topology":p.topology,"binding":p.binding,
                "quality":p.quality,"vertices":p.n,"triangles":p.triangles,"constraints":p.constraints,
                "renderVertices":p.rv,"renderFaces":p.rf,"substeps":p.substeps,"iterations":p.iterations,
                "active":p.active,"bytes":if p.active!=0{(STRIDE*16) as u32}else{0u32},
                "mass":s.mass,"contactLimit":p.limit,"limitation":s.limiting,
                "requested":if s.exhausted!=0{s.contacts+1}else{0u32},
                "capacity":if s.exhausted!=0{p.limit}else{0u32},"work":s.work,"panels":s.panels,"samples":s.samples,"origin":p.origin.xyz(),
                "limited":u32::from(s.clipped|p.m.clipped!=0),"teleported":s.teleported,
                "tearCount":if available{p.events}else{0},"anchorError":if available{s.pin_error}else{0.});
        }
        _ => {}
    }
}

fn mutate(p: &mut Sheet, token: u32, d: &Data) -> u32 {
    match token {
        DISTANCE if p.authority == 0 && d.level != 0 => psy::set(
            p.owner,
            key("QualityRange"),
            key("distance"),
            &scalar("distance"),
        ),
        DISTANCE => return 0,
        ACTIVATE => psy::set(
            p.owner,
            if d.small != 0 { MINI } else { SURFACE },
            key("active"),
            &u("active"),
        ),
        AIRFLOW => p.flow.set(),
        CUT => {
            let seam = u("seam");
            let first = u("first");
            let last = u("last");
            if first > last || seam == 0 {
                return 0;
            }
            let mut matches = 0u64;
            for s in &p.weld[..p.seams as usize] {
                if s.id == seam && (first..=last).contains(&s.segment) {
                    matches |= 1u64 << s.segment;
                }
            }
            if matches.count_ones() != last - first + 1 {
                return 0;
            }
            let tick = psy::frame().tick;
            for k in 0..p.seams as usize {
                let s = p.weld[k];
                if s.id == seam && (first..=last).contains(&s.segment) {
                    p.tear(k, tick, 1);
                }
            }
        }
        RESET => {
            if u("preserve") == 0 {
                p.broken = 0;
                p.events = 0;
                p.history.fill(0);
                for s in &mut p.weld {
                    s.at = 0;
                    s.cause = 0;
                    s.tension = 0.;
                    s.over = 0;
                    s.gap = 0.;
                }
            }
            p.restart = 1;
            for a in &mut p.bind {
                a.queued = 0;
            }
        }
        PLUCK => {
            if p.tick == 0 || p.active == 0 {
                return 0;
            }
            let point = V::from(argument(key("point"))) - p.origin;
            let dv = V::from(argument(key("delta")));
            let r = scalar("radius");
            let mut n = 0;
            for i in 0..p.n as usize {
                let s = 1. - (p.x[i] - point).sq() / (r * r);
                if s > 0. && p.pinned[i] == 0 {
                    p.v[i] = (p.v[i] + dv * (s * s)).limit(48.);
                    n += 1;
                }
            }
            return n;
        }
        MATERIAL => {
            let region = u("region");
            let property = u("property");
            let value = scalar("value");
            let (low, high) = match property {
                1 => (0.01, 20.),
                2 => (0.0001, 0.25),
                3 => (0., 1.),
                4 => (0., 50.),
                5..=8 => (0., 25.),
                9 => (0., 360.),
                _ => return 0,
            };
            if !(low..=high).contains(&value) {
                return 0;
            }
            if !crate::surface::material_target(d, region, property) {
                return 0;
            }
            let Some(slot) = p
                .edits
                .iter_mut()
                .find(|e| e.property == 0 || e.property == property && e.region == region)
            else {
                return 0;
            };
            *slot = Edit {
                region,
                property,
                value,
            };
        }
        _ => {
            let id = u("attachment");
            let Some(a) = p.bind[..p.mounts as usize].iter_mut().find(|a| a.id == id) else {
                return 0;
            };
            match token {
                ATTACH => {
                    let body = u("entity");
                    let body = if body == 0 { p.owner } else { body };
                    let space = u("space");
                    let Some(k) = d.anchors.ids[..p.mounts as usize]
                        .iter()
                        .position(|&v| v == id)
                    else {
                        return 0;
                    };
                    if space >= 2 && crate::rig::sample(&d.anchors, k, body, space).is_err() {
                        return 0;
                    }
                    if psy::pose(body).is_none()
                        || a.automatic != 0 && !crate::surface::authorized(p.owner, body)
                    {
                        return 0;
                    }
                    for i in 0..p.n as usize {
                        let slot = d.anchors.slots[i] as usize;
                        if slot != 0 && d.anchors.ids[slot - 1] == id {
                            p.target[i] = p.x[i];
                        }
                    }
                    a.attached = 1;
                    a.relocated = 1;
                    a.mode = u("mode");
                    a.space = space;
                    a.point = V::from(argument(key("point")));
                    a.body = body;
                }
                RELEASE => {
                    a.attached = 0;
                    a.queued = 0;
                }
                CONSTRAINT => {
                    a.strength = scalar("strength");
                    a.distance = scalar("distance");
                    a.compliance = scalar("compliance");
                }
                SUBMIT => {
                    if p.authority == 0
                        || a.automatic != 0
                        || a.queued != 0
                        || a.submitted != 0
                        || a.attached == 0
                        || p.tick == 0
                        || u("tick") != p.tick
                        || !crate::surface::authorized(p.owner, a.body)
                    {
                        return 0;
                    }
                    a.queued = 1;
                    a.scale = scalar("scale");
                }
                _ => return 0,
            }
        }
    }
    1
}

pub fn call(state: &mut [Sheet; LIVE], target: u32, token: u32, ids: &[u32]) -> i32 {
    let slot = Sheet::find(state, target, ids);
    if matches!(
        token,
        INSPECT
            | FLOW
            | MESH
            | VERTEX
            | ATTACHMENT
            | NODES
            | STITCH
            | EVENTS
            | CONTACTS
            | BUDGET
            | REPRESENTATION
    ) {
        if let Some(p) = slot {
            query(p, token);
        } else {
            let blank = unsafe { core::mem::zeroed::<Sheet>() };
            query(&blank, token);
        }
        return 0;
    }
    let mut changed = 0;
    if let Some(p) = slot {
        let result = with_input(target, false, |d| {
            p.init(d)?;
            Ok(mutate(p, token, d))
        });
        match result {
            Ok(t) => changed = t,
            Err(code) => return code,
        }
    }
    out!("accepted":u32::from(changed>0));
    if indexed_only(token) && token != DISTANCE {
        out!("changed":changed,"recook":0u32);
    }
    0
}
