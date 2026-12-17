//! Lightweight gaze for full rosters. A stable placement owns one joint.
//! Authoring chooses the forward frame, optional moving target and marker.
use crate::{geometry::*, *};
const LAYER: u32 = key("Attention");
const CAP: usize = 256;
fn read<T: psy::Words>(id: u32, k: &str) -> T {
    component(id, LAYER, k)
}
fn emit<T: psy::Words>(id: u32, k: &str, v: T) {
    write(id, LAYER, k, &v)
}
const MEMBER: u32 = key("AttentionMember");
const STYLE: u32 = key("AttentionStyle");

// A shared style carries immutable mesh and response settings. Timings,
// filters, ownership and any captured points still belong to one actor.
// The host already checkpoints the whole Store and rolls it back on failure.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct State {
    id: u32,
    sample: u32,
    source: u32,
    captured: u32,
    history_tick: u32,
    requested: [f32; 2],
    motion: V4,
    history: [f32; 2],
    incoming: V3,
    prior: V3,
    solved: V3,
}
impl State {
    fn read_control(id: u32, fresh: bool) -> Self {
        Self {
            id,
            sample: read(id, "sampleTick"),
            source: if fresh { read(id, "sourceTick") } else { 0 },
            motion: read(id, "motion"),
            requested: read(id, "requested"),
            ..Default::default()
        }
    }
    fn read_all(id: u32) -> Self {
        Self {
            captured: read(id, "observedTick"),
            history_tick: read(id, "historyTick"),
            incoming: read(id, "incoming"),
            prior: read(id, "prior"),
            solved: read(id, "solved"),
            history: read(id, "history"),
            ..Self::read_control(id, true)
        }
    }
    fn commit(&self, tick: u32, watch: bool, fresh: bool) {
        let id = self.id;
        if fresh {
            emit(id, "historyTick", self.history_tick);
            emit(id, "history", self.history);
        }
        if self.sample == tick {
            emit(id, "sampleTick", self.sample);
            emit(id, "requested", self.requested);
        }
        emit(id, "motion", self.motion);
        emit(id, "sourceTick", self.source);
        if watch {
            emit(id, "incoming", self.incoming)
        }
    }
}

#[repr(C)]
pub struct Roster {
    // One-based references with at most 1/2 load. The component owns the
    // membership. Re-entries reuse the same deterministic filter history.
    table: [u32; CAP * 2],
    count: u32,
    rows: [State; CAP],
}
impl Roster {
    fn locate(&self, id: u32) -> usize {
        let mut index = id.wrapping_mul(0x9e3779b9).wrapping_shr(23) as usize;
        while self.table[index] != 0 {
            let row = (self.table[index] - 1) as usize;
            if self.rows[row].id == id {
                break;
            }
            index = (index + 1) & (CAP * 2 - 1);
        }
        index
    }
    fn find(&self, id: u32) -> State {
        let slot = self.table[self.locate(id)];
        if slot == 0 {
            State::default()
        } else {
            self.rows[(slot - 1) as usize]
        }
    }
    fn enter(&mut self, id: u32) -> Option<&mut State> {
        let index = self.locate(id);
        if self.table[index] == 0 {
            if self.count as usize >= CAP {
                return None;
            }
            self.rows[self.count as usize] = State {
                id,
                ..Default::default()
            };
            self.count += 1;
            self.table[index] = self.count;
        }
        Some(&mut self.rows[(self.table[index] - 1) as usize])
    }
    pub fn inspect(&self, id: u32) {
        let mut style = 0u32;
        let shared = id != 0 && get(id, MEMBER, key("style"), &mut style);
        let layer = if shared { MEMBER } else { LAYER };
        let cadence = component::<u32>(id, layer, "cadence");
        let filter = if shared {
            self.find(id)
        } else {
            State::read_all(id)
        };
        output("found", (cadence > 0) as u32);
        output("shared", shared as u32);
        output("style", style);
        output("cadence", cadence);
        output("capture", component::<u32>(id, layer, "capture"));
        output("sampleTick", filter.sample);
        output("sourceTick", filter.source);
        output("observedTick", filter.captured);
        output("historyTick", filter.history_tick);
        output("motion", filter.motion);
        output("requested", filter.requested);
        output("history", filter.history);
        output("incoming", filter.incoming);
        output("solved", filter.solved);
        output("prior", filter.prior);
    }
}

#[derive(Clone, Copy)]
struct Input {
    entity: u32,
    kind: u32,
}
impl Input {
    fn field<T: psy::Words>(&self, k: &str) -> T {
        component(self.entity, self.kind, k)
    }
}

fn spin(a: f32, axis: V3) -> V4 {
    // Half angle stays within ±0.75 rad. Normalize after polynomial evaluation.
    let x = 0.5 * a;
    let s = x * x;
    row(
        scale(axis, x * (1. - s * (1. / 6. - s / 120.))),
        1. - s * (0.5 - s * (1. / 24. - s / 720.)),
    )
}
fn pursue(
    id: u32,
    seed: u32,
    tick: u32,
    core: &psy::JointRead,
    mesh: [u32; 8],
    pins: [u32; 4],
    gain: f32,
    fresh: bool,
    watch: bool,
    history: &schedule::History,
    config: Input,
    state: &mut State,
    period: u32,
) -> i32 {
    if core.tick != tick || core.flags & psy::JOINT_FIXED != 0 {
        return 71;
    }
    let [part, asset, node, tip] = pins;
    let elapsed = state.sample;
    let basis = config.field::<V4>("basis");
    let mut requested = state.requested;
    let mut motion = state.motion;
    // Reconstruct only the angular filter when a slot resumes. Share the
    // ordinary current-direction fallback with moving targets. Grounded
    // observers can optionally recover prior bearing from ranked root poses.
    let steps = if fresh {
        tick.saturating_sub(state.source).clamp(1, 60)
    } else {
        1
    };
    let mut bearing = None;
    if fresh || elapsed == 0 || tick.wrapping_add(id) % period == 0 {
        let target = config.field::<u32>("target");
        let point = config.field::<V3>("point");
        let objective = if target == 0 {
            point
        } else {
            let Some(owner) = psy::pose(target) else {
                return 72;
            };
            world(&owner, point)
        };
        let origin = [core.current[12], core.current[13], core.current[14]];
        let face = qmul(bindings::quat(&core.current), basis);
        let direction = rot(qinv(face), sub(objective, origin));
        let [x, y, z] = direction;
        let r = root(x * x + z * z);
        let mut yaw = matcher::angle([0., 1.], [x, z]);
        // Retain the prior turn side through a small rear-facing deadband.
        if z < 0. && x.abs() < r * 0.14 && yaw * requested[0] < 0. {
            yaw = -yaw;
        }
        requested = [yaw, matcher::angle([0., 1.], [y, r])];
        if fresh {
            if target == 0 && yaw.abs() < core::f32::consts::FRAC_PI_2 {
                bearing = history.bearing(id, tick, point);
            }
            let (span, delta) = bearing.unwrap_or((0, 0.));
            state.history_tick = tick;
            state.history = [span as f32, delta];
        }
        state.sample = tick;
        state.requested = requested;
    }
    let [yaw, pitch] = config.field::<[f32; 2]>("limits");
    let [frequency, speed] = config.field::<[f32; 2]>("response");
    let strength = config.field::<f32>("noise");
    let h = frequency / 60.;
    let damping = 1. / (1. + h * (1. + h * (0.5 + h / 6.)));
    for skipped in (0..steps).rev() {
        let glance = hash(seed ^ id ^ hash(tick.saturating_sub(skipped) / 31));
        let mut velocity = [0.; 2];
        let mut goal = [0.; 2];
        let mut direction = requested;
        if skipped > 0 {
            if let Some((span, delta)) = bearing {
                let phase = tick.saturating_sub(skipped).wrapping_add(id) % period;
                let age = (skipped + phase).min(span);
                direction[0] += delta * (age as f32 / span as f32);
            }
        }
        for k in 0..2 {
            let offset = ((glance >> (k * 16)) & 65535) as f32 / 32767.5 - 1.;
            let limit = [yaw, pitch][k];
            goal[k] = (direction[k] + offset * strength).clamp(-limit, limit);
            let delta = goal[k] - motion[k];
            // Implicit decay of a critically damped spring, in radians/second.
            velocity[k] = (motion[2 + k] * (1. - h) + frequency * h * delta) * damping;
        }
        let max_scale = speed / root(len_sq(velocity)).max(0.000001);
        for k in 0..2 {
            let limit = [yaw, pitch][k];
            let next = (motion[k] + velocity[k] * max_scale.min(1.) / 60.).clamp(-limit, limit);
            motion[2 + k] = (next - motion[k]) * 60.;
            motion[k] = next;
        }
    }
    let seek = qmul(spin(motion[0], UP), spin(-motion[1], [1., 0., 0.]));
    let applied = qmul(core.rotation, qmul(qmul(basis, seek), qinv(basis)));
    let weight = config.field::<f32>("weight") * gain;
    if weight > 0. {
        psy::joint_write(
            id,
            part,
            asset,
            node,
            &psy::JointWrite {
                version: psy::JOINT_VERSION,
                stage: psy::AFTER_IK,
                mesh_id: mesh,
                rotation: normalized(applied, IDENTITY),
                weights: [0., weight, 0.],
                ..Default::default()
            },
        );
    }
    state.motion = motion;
    state.source = tick;
    if watch {
        let point = match psy::joint_read(id, part, asset, tip, mesh, psy::JOINT_CORE) {
            Ok(r) => r,
            Err(status) => return 60 + status as i32,
        };
        state.incoming = [point.current[12], point.current[13], point.current[14]];
    }
    0
}

pub fn update(capture: bool, history: &mut schedule::History, roster: &mut Roster) -> i32 {
    const PLAN: u32 = key("AttentionPlan");
    let mut plans = [0; 2];
    let count = psy::members(PLAN, 0, &mut plans);
    if count > 1 {
        return 74;
    }
    // Preserve dynamically toggled recording and avoid a second full
    // selection pass when the animation stage had no observation requests.
    let previous = if count == 1 {
        component::<u32>(plans[0], PLAN, "watchers")
    } else {
        0
    };
    if count == 1 && capture && previous == 0 {
        return 0;
    }
    let shared = count == 1 && get(plans[0], MEMBER, key("style"), &mut 0u32);
    let layer = if shared { MEMBER } else { LAYER };
    // Never silently discard an existing per-actor layer. The owner must
    // identify one scheduling mode for the whole population.
    if !capture && psy::members(if shared { LAYER } else { MEMBER }, 0, &mut [0u32; 1]) != 0 {
        return 79;
    }
    let mut ids = [0; CAP + 1];
    let n = if count == 0 {
        psy::members(LAYER, 0, &mut ids)
    } else {
        0
    };
    if count == 0 && n == 0 {
        return 0;
    }
    if n > CAP {
        return 70;
    }
    let tick = psy::frame().tick;
    let seed = if capture { 0 } else { psy::seed() };
    let selected = if count == 1 {
        match schedule::select(plans[0], PLAN, tick, layer, capture, history) {
            Ok(window) => Some(window),
            Err(code) => return code,
        }
    } else {
        None
    };
    let mut watchers = 0u32;
    let mut apply = |id: u32, gain: f32, fresh: bool| -> i32 {
        let watch = component::<u32>(id, layer, "capture") != 0;
        if capture && !watch {
            return 0;
        }
        let config = if shared {
            let style = component::<u32>(id, MEMBER, "style");
            if style == 0 {
                return 81;
            }
            Input {
                entity: style,
                kind: STYLE,
            }
        } else {
            Input {
                entity: id,
                kind: LAYER,
            }
        };
        let mut pins = [0u32; 4];
        if !get(config.entity, config.kind, key("placement"), &mut pins) {
            return if shared { 81 } else { 0 };
        }
        let [part, asset, node, tip] = pins;
        let mesh = config.field::<[u32; 8]>("mesh");
        if capture {
            let point = match psy::joint_read(id, part, asset, tip, mesh, psy::JOINT_SOLVED) {
                Ok(r) => r,
                Err(status) => return 60 + status as i32,
            };
            if point.tick != tick {
                return 73;
            }
            let solved = [point.current[12], point.current[13], point.current[14]];
            let prior = [point.previous[12], point.previous[13], point.previous[14]];
            if shared {
                let Some(state) = roster.enter(id) else {
                    return 80;
                };
                state.solved = solved;
                state.prior = prior;
                state.captured = point.tick;
            } else {
                emit(id, "solved", solved);
                emit(id, "prior", prior);
                emit(id, "observedTick", point.tick);
            }
        } else {
            let core = match psy::joint_read(id, part, asset, node, mesh, psy::JOINT_CORE) {
                Ok(r) => r,
                Err(status) => return 60 + status as i32,
            };
            watchers += watch as u32;
            let mut temporary;
            let state = if shared {
                let Some(state) = roster.enter(id) else {
                    return 80;
                };
                state
            } else {
                temporary = State::read_control(id, fresh);
                &mut temporary
            };
            let period = component::<u32>(id, layer, "cadence");
            if period == 0 {
                return 81;
            }
            let code = pursue(
                id, seed, tick, &core, mesh, pins, gain, fresh, watch, history, config, state,
                period,
            );
            if !shared && code == 0 {
                state.commit(tick, watch, fresh);
            }
            if code != 0 {
                return code;
            }
        }
        0
    };
    if let Some(window) = selected {
        let code = window.visit(tick, apply);
        if code == 0 && !capture && previous != watchers {
            write(plans[0], PLAN, "watchers", &watchers);
        }
        code
    } else {
        for &id in &ids[..n] {
            let code = apply(id, 1., false);
            if code != 0 {
                return code;
            }
        }
        0
    }
}
