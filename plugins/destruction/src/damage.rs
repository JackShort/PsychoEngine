//! Separation requests and bounded, predictable material response.
use super::*;
use graph::{Poses, take};

pub fn connection(id: u32) {
    let g = Graph::load(id);
    let which = g.index(number(key("bond")));
    let i = which.unwrap_or(0);
    bit(key("available"), which.is_some());
    let failed = Flags::load(id, key("failed"));
    let goal = Flags::load(id, key("goal"));
    bit(key("failed"), which.is_some() && failed.has(i));
    bit(
        key("pending"),
        which.is_some() && failed.has(i) != goal.has(i),
    );
    for k in [
        key("input"),
        key("weight"),
        key("retained"),
        key("threshold"),
    ] {
        let data: [f32; B] = rows(id, LINKS, k);
        result(k, if which.is_some() { data[i] } else { 0. });
    }
    for k in [key("cause"), key("at"), key("material"), key("edge")] {
        let data: [u32; B] = rows(id, LINKS, k);
        result(k, if which.is_some() { data[i] } else { 0 });
    }
    let positions: [V; B] = rows(id, LINKS, key("centre"));
    result(
        key("point"),
        if which.is_some() {
            positions[i]
        } else {
            [0.; 3]
        },
    );
}

pub struct Selection {
    pub bits: Flags,
    pub weights: [f32; B],
}
impl Selection {
    pub fn new() -> Self {
        Self {
            bits: Flags::default(),
            weights: [0.; B],
        }
    }
    pub fn mark(&mut self, i: usize, w: f32) {
        if w > 0. {
            self.bits.mark(i, true);
            self.weights[i] = w;
        }
    }
}

pub fn sqrt(x: f32) -> f32 {
    if x <= 0. {
        return 0.;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc00000);
    for _ in 0..4 {
        y = 0.5 * (y + x / y)
    }
    y
}
// Sphere, box half extents, an oriented slab half-axis or squared radial
// falloff. Bounds are inclusive for constant-weight fields.
pub fn distance(shape: u32, d: V, extent: V) -> Result<f32, u32> {
    Ok(match shape {
        0 => 0.,
        1 if extent[0] > 0. => sqrt(dot(d, d)) / extent[0],
        2 if extent.iter().all(|v| *v > 0.) => (d[0] / extent[0])
            .abs()
            .max((d[1] / extent[1]).abs())
            .max((d[2] / extent[2]).abs()),
        3 if dot(extent, extent) > 1.0e-12 => dot(d, extent).abs() / dot(extent, extent),
        4 if extent[0] > 0. => dot(d, d) / (extent[0] * extent[0]),
        _ => return Err(RANGE),
    })
}
fn select(g: &Graph) -> Result<Selection, u32> {
    let material = number(key("material"));
    let group = number(key("group"));
    let bond = number(key("bond"));
    let shape = number(key("shape"));
    let p: V = arg(key("point"));
    let ext: V = arg(key("extent"));
    let falloff: f32 = arg(key("falloff"));
    let world = number(key("world")) != 0;
    if group & !g.bits != 0 {
        return Err(RANGE);
    }
    let poses = if world {
        Some(Poses::read(g, g.owners()))
    } else {
        None
    };
    let locations: [V; B] = rows(g.id, LINKS, key("centre"));
    let materials: [u32; B] = rows(g.id, LINKS, key("material"));
    let mut selected = Selection::new();
    let failed = Flags::load(g.id, key("goal"));
    for i in 0..g.b {
        if failed.has(i)
            || (material != 0 && material != materials[i])
            || (group != 0 && group & g.edge[i] == 0)
            || (bond != 0 && g.bonds[i] != bond)
        {
            continue;
        }
        let member = g.edge[i].trailing_zeros() as usize;
        if member >= N {
            return Err(MALFORMED);
        }
        let point = poses
            .as_ref()
            .map(|view| view.world(member, locations[i]))
            .unwrap_or(locations[i]);
        let r = distance(shape, sub(point, p), ext)?;
        if r <= 1. {
            selected.mark(i, 1. - r * falloff)
        }
    }
    if selected.bits.count() == 0 {
        return Err(NO_MATCH);
    }
    Ok(selected)
}
pub fn preview(id: u32) {
    let (picked, code) = match select(&Graph::load(id)) {
        Ok(selection) => (selection, 0),
        Err(code) => (Selection::new(), code),
    };
    result(key("affected"), picked.bits.0);
    result(key("weights"), picked.weights);
    result(key("selected"), picked.bits.count());
    result(key("code"), code);
}

struct Record {
    cause: [u32; B],
    input: [f32; B],
    weight: [f32; B],
    retained: [f32; B],
    at: [u32; B],
    threshold: [f32; B],
}
impl Record {
    fn read(id: u32) -> Self {
        Self {
            cause: rows(id, LINKS, key("cause")),
            input: rows(id, LINKS, key("input")),
            weight: rows(id, LINKS, key("weight")),
            retained: rows(id, LINKS, key("retained")),
            at: rows(id, LINKS, key("at")),
            threshold: rows(id, LINKS, key("threshold")),
        }
    }
    fn save(&self, id: u32) {
        put(id, LINKS, key("cause"), &self.cause);
        put(id, LINKS, key("input"), &self.input);
        put(id, LINKS, key("weight"), &self.weight);
        put(id, LINKS, key("retained"), &self.retained);
        put(id, LINKS, key("at"), &self.at);
        put(id, LINKS, key("threshold"), &self.threshold);
    }
}
/// Modes are accumulated damage, single impact, threshold weakening and break.
/// All edits are staged. A missing pool slot discards the entire field update.
pub fn pulse(
    g: &Graph,
    selection: &Selection,
    amount: f32,
    mode: u32,
    cause: u32,
    tick: u32,
) -> Reply {
    accumulate(g, selection, amount, None, mode, cause, tick)
}
pub fn accumulate(
    g: &Graph,
    selection: &Selection,
    uniform: f32,
    loads: Option<&[f32; B]>,
    mode: u32,
    cause: u32,
    tick: u32,
) -> Reply {
    let id = g.id;
    let mut goal = Flags::load(id, key("goal"));
    let previous = goal;
    let mut record = Record::read(id);
    let retention: [f32; B] = rows(id, LINKS, key("retention"));
    let brittle: [f32; B] = rows(id, LINKS, key("brittle"));
    let mut count = 0;
    for i in 0..g.b {
        if !selection.bits.has(i) || goal.has(i) {
            continue;
        }
        let w = selection.weights[i];
        record.at[i] = tick;
        let amount = loads.map_or(uniform, |all| all[i]);
        record.input[i] = amount;
        record.weight[i] = w;
        record.cause[i] = cause;
        let applied = amount * w;
        let threshold = record.threshold[i];
        let broken = match mode {
            0 => {
                let damage = (record.retained[i] * retention[i] + applied).min(1.0e8);
                record.retained[i] = damage;
                damage >= threshold
            }
            1 => applied * (0.5 + 0.5 * brittle[i]) >= threshold,
            2 => {
                record.threshold[i] = (threshold - applied).max(0.00001);
                applied >= threshold || record.retained[i] >= record.threshold[i]
            }
            3 => true,
            4 => {
                record.retained[i] = (record.retained[i] - applied).max(0.);
                false
            }
            _ => return Reply::fail(RANGE),
        };
        if broken {
            goal.mark(i, true)
        }
        count += 1;
    }
    if count == 0 {
        return Reply::fail(NO_MATCH);
    }
    if previous != goal {
        if let Err(code) = g.preflight(goal, read(id, STATE, key("goalPins")), false) {
            return Reply::fail(code);
        }
        goal.save(id, key("goal"));
    }
    record.save(id);
    Reply::ok(count, tick + u32::from(goal != previous))
}
fn field(g: &Graph, tick: u32) -> Reply {
    let id = g.id;
    let pick = match select(g) {
        Ok(s) => s,
        Err(code) => return Reply::fail(code),
    };
    let amount: f32 = arg(key("amount"));
    let mode = number(key("mode"));
    let cause = number(key("cause"));
    let delay = number(key("delay"));
    let duration = number(key("duration")).max(1);
    if duration == 1 && delay == 0 {
        return pulse(g, &pick, amount, mode, cause, tick);
    }
    timeline::enqueue(id, tick, &pick, amount, mode, cause, delay, duration)
}

/// Test each actual restoration slot. Ignore members being put back together,
/// never an unrelated body, even one belonging to another collection.
pub fn clearance(g: &Graph, group: u32) -> Result<(), u32> {
    shifted(g, group, [0.; 3])
}
pub fn shifted(g: &Graph, group: u32, shift: V) -> Result<(), u32> {
    if !g.valid(group) || g.free {
        return Err(RANGE);
    }
    let id = g.id;
    let parent = read(id, COLLECTION, key("support"));
    if parent != 0 && !psy::body(parent).is_some_and(|x| x.flags & psy::ENABLED != 0) {
        return Err(MISSING);
    }
    let centres: [V; N] = rows(id, COLLECTION, key("local"));
    let half: [V; N] = rows(id, COLLECTION, key("radius"));
    let owners = g.owners();
    let (p, q) = graph::transform(id);
    let p = plus(p, shift);
    let mask = read(id, COLLECTION, key("mask"));
    let layer = read(id, COLLECTION, key("layer"));
    let mut hits = [psy::Hit::default(); 64];
    let mut selection = group;
    while selection != 0 {
        let i = take(&mut selection);
        if half[i].iter().any(|v| *v < 0.001) {
            return Err(RANGE);
        }
        let query = psy::Query {
            kind: psy::OVERLAP,
            shape: psy::BOX,
            dimensions: half[i].map(|x| (x - 0.0005).max(0.001)),
            position: plus(p, rotate(q, centres[i])),
            rotation: q,
            layer,
            mask,
            ignore: 0,
            flags: 0,
            displacement: [0.; 3],
        };
        let n = psy::cast(&query, &mut hits);
        if n >= hits.len() {
            return Err(BLOCKED);
        }
        for hit in &hits[..n] {
            if hit.penetration <= 0.0001 {
                continue;
            }
            let own = (0..g.n)
                .any(|j| g.hold[j] == hit.id || (owners[j] == hit.id && ((group >> j) & 1) != 0));
            if !own {
                return Err(BLOCKED);
            }
        }
    }
    Ok(())
}

fn reconfigure(g: &Graph, tick: u32, method: u32) -> Reply {
    let id = g.id;
    let mut goal = Flags::load(id, key("goal"));
    let mut pins = read(id, STATE, key("goalPins"));
    let before = goal;
    let original = pins;
    let mut mask = 0;
    let mut cause = 0;
    let mut restore = false;
    if method == key("detach") {
        let group = number(key("group"));
        let bond = number(key("bond"));
        if (group == 0) == (bond == 0) || group & !g.bits != 0 {
            return Reply::fail(RANGE);
        }
        cause = number(key("cause"));
        if bond != 0 {
            let Some(i) = g.index(bond) else {
                return Reply::fail(NO_MATCH);
            };
            goal.mark(i, true);
        } else {
            pins &= !group;
            for i in 0..g.b {
                if (g.edge[i] & group).count_ones() == 1 {
                    goal.mark(i, true)
                }
            }
        }
    } else if method == key("anchor") {
        let group = number(key("group"));
        if !g.valid(group) || g.free {
            return Reply::fail(RANGE);
        }
        if number(key("release")) == 1 {
            pins &= !group
        } else {
            let supported = read(id, STATE, key("supported"));
            if group & supported != group {
                return Reply::fail(CONFLICT);
            }
            pins |= group
        }
    } else if method == key("connect") {
        let Some(i) = g.index(number(key("bond"))) else {
            return Reply::fail(NO_MATCH);
        };
        if g.edge[i] & read(id, STATE, key("supported")) != g.edge[i] {
            return Reply::fail(CONFLICT);
        }
        goal.mark(i, false);
    } else if method == key("restore") {
        mask = number(key("group"));
        if mask == 0 {
            mask = g.bits
        }
        if !g.valid(mask) || g.free {
            return Reply::fail(RANGE);
        }
        if read(id, STATE, key("effective")) != 0
            || goal != Flags::load(id, key("failed"))
            || pins != read(id, STATE, key("pins"))
            || read(id, STATE, key("impulsePart")) != 0
        {
            return Reply::fail(BUSY);
        }
        let kept = g.bits & !mask;
        let outside = kept & !read(id, STATE, key("supported"));
        for i in 0..g.b {
            if g.edge[i] & mask != 0 {
                if g.edge[i] & outside != 0 {
                    return Reply::fail(CONFLICT);
                }
                goal.mark(i, false);
            }
        }
        pins = (pins & !mask) | (mask & read(id, COLLECTION, key("original")));
        if let Err(code) = clearance(g, mask) {
            return Reply::fail(code);
        }
        restore = true;
    } else {
        return Reply::fail(RANGE);
    }
    let mut count = goal.changed(before).count() + (pins ^ original).count_ones();
    if restore {
        count = mask.count_ones()
    }
    if count == 0 {
        return Reply::fail(NO_MATCH);
    }
    if let Err(code) = g.preflight(goal, pins, restore) {
        return Reply::fail(code);
    }
    if restore {
        // Delay every irreversible change until the slot switch is accepted.
        // A third-party mover may enter between command and handoff.
        if !g
            .solve(goal, pins)
            .is_ok_and(|next| next.supported & mask == mask)
        {
            return Reply::fail(CONFLICT);
        }
        goal.save(id, key("goal"));
        put_u(id, STATE, key("goalPins"), pins);
        put_u(id, STATE, key("restoring"), mask);
        return Reply::ok(count, tick + 1);
    }
    let mut record = Record::read(id);
    let base: [f32; B] = rows(id, LINKS, key("original"));
    for i in 0..g.b {
        if before.has(i) != goal.has(i) {
            record.at[i] = tick;
            record.input[i] = 0.;
            record.weight[i] = 1.;
            record.cause[i] = cause;
            if !goal.has(i) {
                record.retained[i] = 0.;
                record.threshold[i] = base[i];
            }
        }
    }
    record.save(id);
    goal.save(id, key("goal"));
    if pins != original {
        let mut reasons: [u32; N] = rows(id, STATE, key("pinCause"));
        for i in 0..g.n {
            if (pins ^ original) & (1 << i) != 0 {
                reasons[i] = cause
            }
        }
        put(id, STATE, key("pinCause"), &reasons);
    }
    put_u(id, STATE, key("goalPins"), pins);
    Reply::ok(count, tick + 1)
}

pub fn command(id: u32, method: u32, tick: u32) -> Reply {
    if read(id, STATE, key("restoring")) != 0 {
        return Reply::fail(BUSY);
    }
    if method == key("cancel") {
        return timeline::cancel(id, tick);
    }
    if method == key("impulse") {
        let group = number(key("group"));
        if group.count_ones() != 1 || group & !graph::low(read(id, COLLECTION, key("count"))) != 0 {
            return Reply::fail(RANGE);
        }
        if read(id, STATE, key("impulsePart")) != 0 {
            return Reply::fail(BUSY);
        }
        let future = read(id, STATE, key("effective")) == tick;
        let support = if future {
            key("nextSupported")
        } else {
            key("supported")
        };
        if group & read(id, STATE, support) != 0 {
            return Reply::fail(AUTHORITY);
        }
        put_u(id, STATE, key("impulsePart"), group);
        put(id, STATE, key("impulsePoint"), &arg::<V>(key("point")));
        put(id, STATE, key("impulse"), &arg::<V>(key("vector")));
        return Reply::ok(1, tick);
    }
    let g = Graph::load(id);
    if method == key("apply") {
        field(&g, tick)
    } else {
        reconfigure(&g, tick, method)
    }
}

/// Run after the gameplay adapter has staged actual slot poses. A mismatched
/// actor or a new overlap at this boundary rolls the whole tick back.
pub fn finish_restore(g: &Graph, group: u32, tick: u32) -> Result<(), u32> {
    clearance(g, group)?;
    let id = g.id;
    let mut record = Record::read(id);
    let base: [f32; B] = rows(id, LINKS, key("original"));
    for i in 0..g.b {
        if g.edge[i] & group == 0 {
            continue;
        }
        record.at[i] = tick;
        record.input[i] = 0.;
        record.weight[i] = 1.;
        record.cause[i] = 0;
        record.retained[i] = 0.;
        record.threshold[i] = base[i];
    }
    record.save(id);
    timeline::restore(g, group, tick);
    Ok(())
}
