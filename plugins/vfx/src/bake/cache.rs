//! Particle rows use the public GPU packing exactly, followed by the previous
//! center and rotation in each record. A view never advances these snapshots.
use super::*;

pub(super) fn state(system: &System, args: &Value) -> Check<Box<sim::State>> {
    let seed = uint(args, "seed", 0, 0, u32::MAX)?;
    let position = xyz(args, "position", [0.; 3])?;
    let plan = &system.plan;
    let mut state = Box::new(sim::State::EMPTY);
    let handle = state.start(plan, system.member(args)?.0, 1, seed, position, 0).handle;
    if handle == 0 {
        return Err("effect rejected cache start".into());
    }
    if let Some(values) = args.get("params") {
        for (name, v) in obj(values, "params")? {
            let (key,value) = sheet::control(system,name,v)?;
            if state.set(plan, handle, key, value).status != sim::ACCEPTED {
                return Err(format!("params.{name}: effect rejected {}", brief(v)));
            }
        }
    }
    Ok(state)
}

fn packed(
    bytes: &mut Vec<u8>,
    rows: &[[u32; 16]],
    extra: &[[u32; 4]],
    lo: &mut Vec3,
    hi: &mut Vec3,
) {
    for (row, prior) in rows.iter().zip(extra) {
        for axis in 0..3 {
            let current = f32::from_bits(row[axis]);
            let previous = f32::from_bits(prior[axis]);
            lo[axis] = lo[axis].min(current).min(previous);
            hi[axis] = hi[axis].max(current).max(previous);
        }
        for &word in row.iter().chain(prior) {
            bytes.extend_from_slice(&word.to_le_bytes())
        }
    }
}

pub(super) fn world(
    args: &Value,
    source: &Value,
    s: &System,
    mut state: Box<sim::State>,
    products: &mut Vec<Product>,
) -> Check<Value> {
    let def = json!({});
    let options = args.get("cache").unwrap_or(&def);
    fields(options, "startStep count tickOffset")?;
    let first = uint(options, "startStep", 1, 1, 3600)?;
    let offset = uint(options, "tickOffset", 0, 0, 5_184_000)?;
    let stopped = args
        .get("seconds")
        .map(|_| seconds(args, "seconds"))
        .transpose()?;
    let available = stopped.unwrap_or(first + 59).saturating_sub(first - 1);
    if stopped.is_some_and(|duration| duration > 3600) || available == 0 {
        return Err("cache needs a nonempty range within 60 seconds".into());
    }
    let count = uint(options, "count", available.min(60), 1, 360)?;
    let last = first + count - 1;
    if last > stopped.unwrap_or(3600) {
        return Err("cache extends beyond its requested duration".into());
    }
    let next = stopped.filter(|end| *end > last).map(|end| {
        json!({
            "startStep":last+1,"count":count.min(end-last),"tickOffset":offset
        })
    });
    let mut bytes = Vec::new();
    let slot_cap = s.plan.total_slots().max(SLOTS as u32) as usize;
    let mut particles = vec![[0; 16]; slot_cap];
    let mut prior = vec![[0; 4]; slot_cap];
    let mut rows = Vec::new();
    let mut env = sim::Empty;
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for step in 1..=last {
        let tick = step + offset;
        state.step(&s.plan, tick, &mut env);
        if state.fault != 0 {
            return Err(format!("tick {tick}: simulation fault {}", state.fault));
        }
        if step < first {
            continue;
        }
        let active = state.pack(&s.plan, &mut particles, &mut prior);
        let start = bytes.len();
        let length = active * 80;
        if start + length > 64 * 1024 * 1024 {
            return Err(format!(
                "cache exceeds 64 MiB at step {step}. Shorten cache.count or page with cache.startStep"
            ));
        }
        packed(
            &mut bytes,
            &particles[..active],
            &prior[..active],
            &mut lo,
            &mut hi,
        );
        rows.push(json!({"tick":tick,"offset":start,"length":length,"count":active}));
    }
    let mut emitters = vec![];
    for (i, id) in s.names.iter().enumerate() {
        let q = state.stats(i);
        if q.missing_attachments
            | q.surface_misses
            | q.field_misses
            | q.invalid_particles
            | q.custom_errors
            != 0
        {
            return Err(format!(
                "{id}: required scene signals or particle evaluation unavailable. Bake the live take instead"
            ));
        }
        emitters.push(json!({"id":id,"admitted":q.admitted,"dropped":q.dropped,
            "queueDropped":q.queue_dropped,"children":q.child_births,"live":q.live}));
    }
    if bytes.is_empty() {
        return Err("no live rows in the requested interval".into());
    }
    let meta = json!({"format":"vfx.world/1","source":source,"backend":"fixedTickReference",
        "cameraDependent":false,"stride":80,"tickRate":60,"startStep":first,"tickOffset":offset,
        "bounds":{"space":"world","extent":"particle centers including previous","min":lo,"max":hi},
        "durationSeconds":count as f64/60.,"rows":rows,"bytes":bytes.len(),"next":next,
        "requestedSteps":stopped.unwrap_or(last),"count":count,
        "sha256":sha(&bytes),"emitters":emitters,"provider":"empty"});
    products.push(Product::new("cache", RAW, bytes));
    Ok(meta)
}
