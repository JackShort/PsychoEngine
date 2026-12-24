//! Canonical little-endian binary serialization for `engine::State`.
//! Every float normalizes `-0.0` to `+0.0` so snapshots are bit-identical
//! across ARM64, x86_64, and wasm32 with zero `unsafe` memory casts.

use super::*;

#[inline]
fn canon_f32(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&canon_f32(v).to_bits().to_le_bytes());
}

fn push_f32s<const N: usize>(out: &mut Vec<u8>, arr: &[f32; N]) {
    for &v in arr {
        push_f32(out, v);
    }
}

fn push_u32s<const N: usize>(out: &mut Vec<u8>, arr: &[u32; N]) {
    for &v in arr {
        push_u32(out, v);
    }
}

fn read_u32(bytes: &[u8], off: &mut usize) -> Result<u32, String> {
    let slice = bytes
        .get(*off..*off + 4)
        .ok_or_else(|| "truncated VFX snapshot (u32)".to_string())?;
    *off += 4;
    Ok(u32::from_le_bytes(slice.try_into().unwrap()))
}

fn read_f32(bytes: &[u8], off: &mut usize) -> Result<f32, String> {
    let bits = read_u32(bytes, off)?;
    Ok(canon_f32(f32::from_bits(bits)))
}

fn read_f32s<const N: usize>(bytes: &[u8], off: &mut usize) -> Result<[f32; N], String> {
    let mut out = [0.0f32; N];
    for v in &mut out {
        *v = read_f32(bytes, off)?;
    }
    Ok(out)
}

fn read_u32s<const N: usize>(bytes: &[u8], off: &mut usize) -> Result<[u32; N], String> {
    let mut out = [0u32; N];
    for v in &mut out {
        *v = read_u32(bytes, off)?;
    }
    Ok(out)
}

fn push_anchor(out: &mut Vec<u8>, a: &Anchor) {
    push_f32s(out, &a.position);
    for axis in &a.axes {
        push_f32s(out, axis);
    }
}

fn read_anchor(bytes: &[u8], off: &mut usize) -> Result<Anchor, String> {
    Ok(Anchor {
        position: read_f32s(bytes, off)?,
        axes: [
            read_f32s(bytes, off)?,
            read_f32s(bytes, off)?,
            read_f32s(bytes, off)?,
        ],
    })
}

fn push_socket(out: &mut Vec<u8>, s: &Socket) {
    push_u32(out, s.part);
    push_u32(out, s.asset);
    push_u32(out, s.node);
    push_u32s(out, &s.mesh_id);
}

fn read_socket(bytes: &[u8], off: &mut usize) -> Result<Socket, String> {
    Ok(Socket {
        part: read_u32(bytes, off)?,
        asset: read_u32(bytes, off)?,
        node: read_u32(bytes, off)?,
        mesh_id: read_u32s(bytes, off)?,
    })
}

fn push_surface(out: &mut Vec<u8>, s: &Surface) {
    push_u32(out, s.tick);
    push_u32(out, s.wet);
    push_f32s(out, &s.point);
    push_f32s(out, &s.normal);
    push_f32s(out, &s.velocity);
}

fn read_surface(bytes: &[u8], off: &mut usize) -> Result<Surface, String> {
    Ok(Surface {
        tick: read_u32(bytes, off)?,
        wet: read_u32(bytes, off)?,
        point: read_f32s(bytes, off)?,
        normal: read_f32s(bytes, off)?,
        velocity: read_f32s(bytes, off)?,
    })
}

fn push_skin(out: &mut Vec<u8>, s: &Skin) {
    push_u32s(out, &s.nodes);
    push_f32s(out, &s.weights);
    for m in &s.inverse_bind {
        push_f32s(out, m);
    }
}

fn read_skin(bytes: &[u8], off: &mut usize) -> Result<Skin, String> {
    let nodes = read_u32s(bytes, off)?;
    let weights = read_f32s(bytes, off)?;
    let mut inverse_bind = [[0.0f32; 16]; 4];
    for m in &mut inverse_bind {
        *m = read_f32s(bytes, off)?;
    }
    Ok(Skin {
        nodes,
        weights,
        inverse_bind,
    })
}

fn push_quality(out: &mut Vec<u8>, q: &Quality) {
    push_u32(out, q.configured);
    push_u32(out, q.tier);
    push_f32(out, q.multiplier);
    push_f32(out, q.score);
    push_u32(out, q.denied);
    push_u32(out, q.changes);
}

fn read_quality(bytes: &[u8], off: &mut usize) -> Result<Quality, String> {
    Ok(Quality {
        configured: read_u32(bytes, off)?,
        tier: read_u32(bytes, off)?,
        multiplier: read_f32(bytes, off)?,
        score: read_f32(bytes, off)?,
        denied: read_u32(bytes, off)?,
        changes: read_u32(bytes, off)?,
    })
}

fn push_receipt(out: &mut Vec<u8>, r: &Receipt) {
    push_u32(out, r.id);
    push_u32(out, r.handle);
    push_u32(out, r.kind);
    push_u32(out, r.status);
    push_u32(out, r.emitter);
    push_u32(out, r.requested);
    push_u32(out, r.admitted);
    push_u32(out, r.dropped);
    push_u32(out, r.applied_tick);
    push_u32(out, r.offset);
}

fn read_receipt(bytes: &[u8], off: &mut usize) -> Result<Receipt, String> {
    Ok(Receipt {
        id: read_u32(bytes, off)?,
        handle: read_u32(bytes, off)?,
        kind: read_u32(bytes, off)?,
        status: read_u32(bytes, off)?,
        emitter: read_u32(bytes, off)?,
        requested: read_u32(bytes, off)?,
        admitted: read_u32(bytes, off)?,
        dropped: read_u32(bytes, off)?,
        applied_tick: read_u32(bytes, off)?,
        offset: read_u32(bytes, off)?,
    })
}

fn push_schedule(out: &mut Vec<u8>, s: &Schedule) {
    push_f32(out, s.rate);
    push_f32(out, s.distance);
    push_u32(out, s.ordinal);
    push_u32(out, s.burst);
    push_u32(out, s.trail_break);
    push_f32(out, s.quality_credit);
}

fn read_schedule(bytes: &[u8], off: &mut usize) -> Result<Schedule, String> {
    Ok(Schedule {
        rate: read_f32(bytes, off)?,
        distance: read_f32(bytes, off)?,
        ordinal: read_u32(bytes, off)?,
        burst: read_u32(bytes, off)?,
        trail_break: read_u32(bytes, off)?,
        quality_credit: read_f32(bytes, off)?,
    })
}

fn push_instance(out: &mut Vec<u8>, i: &Instance) {
    push_u32(out, i.handle);
    push_u32(out, i.effect);
    push_u32(out, i.request);
    push_u32(out, i.seed);
    push_u32(out, i.owner);
    push_u32(out, i.phase);
    push_u32(out, i.paused);
    push_u32(out, i.ticks);
    push_u32(out, i.live);
    push_u32(out, i.pending);
    push_anchor(out, &i.previous);
    push_anchor(out, &i.current);
    push_f32s(out, &i.offset);
    push_f32(out, i.speed);
    push_f32(out, i.distance);
    push_u32(out, i.attachment_status);
    push_socket(out, &i.socket);
    push_surface(out, &i.surface);
    push_u32(out, i.attachment_tick);
    push_skin(out, &i.skin);
    push_quality(out, &i.quality);
    for p in &i.params {
        push_f32s(out, p);
    }
    for t in &i.targets {
        push_f32s(out, t);
    }
    push_u32(out, i.fade_total);
    push_u32(out, i.fade_left);
    push_u32(out, i.reset);
    push_u32(out, i.has_surface);
    for sched in &i.schedule {
        push_schedule(out, sched);
    }
}

fn read_instance(bytes: &[u8], off: &mut usize) -> Result<Instance, String> {
    let mut inst = Instance {
        handle: read_u32(bytes, off)?,
        effect: read_u32(bytes, off)?,
        request: read_u32(bytes, off)?,
        seed: read_u32(bytes, off)?,
        owner: read_u32(bytes, off)?,
        phase: read_u32(bytes, off)?,
        paused: read_u32(bytes, off)?,
        ticks: read_u32(bytes, off)?,
        live: read_u32(bytes, off)?,
        pending: read_u32(bytes, off)?,
        previous: read_anchor(bytes, off)?,
        current: read_anchor(bytes, off)?,
        offset: read_f32s(bytes, off)?,
        speed: read_f32(bytes, off)?,
        distance: read_f32(bytes, off)?,
        attachment_status: read_u32(bytes, off)?,
        socket: read_socket(bytes, off)?,
        surface: read_surface(bytes, off)?,
        attachment_tick: read_u32(bytes, off)?,
        skin: read_skin(bytes, off)?,
        quality: read_quality(bytes, off)?,
        params: [[0.0; 4]; 16],
        targets: [[0.0; 4]; 16],
        fade_total: 0,
        fade_left: 0,
        reset: 0,
        has_surface: 0,
        schedule: [Schedule::default(); EMITTERS],
    };
    for p in &mut inst.params {
        *p = read_f32s(bytes, off)?;
    }
    for t in &mut inst.targets {
        *t = read_f32s(bytes, off)?;
    }
    inst.fade_total = read_u32(bytes, off)?;
    inst.fade_left = read_u32(bytes, off)?;
    inst.reset = read_u32(bytes, off)?;
    inst.has_surface = read_u32(bytes, off)?;
    for s in &mut inst.schedule {
        *s = read_schedule(bytes, off)?;
    }
    Ok(inst)
}

fn push_stats(out: &mut Vec<u8>, s: &Stats) {
    push_u32(out, s.requested);
    push_u32(out, s.admitted);
    push_u32(out, s.dropped);
    push_u32(out, s.queue_dropped);
    push_u32(out, s.deaths);
    push_u32(out, s.contacts);
    push_u32(out, s.first_contacts);
    push_u32(out, s.child_births);
    push_u32(out, s.live);
    push_u32(out, s.peak);
    push_f32s(out, &s.bounds_min);
    push_f32s(out, &s.bounds_max);
    push_f32(out, s.min_life);
    push_f32(out, s.max_life);
    push_f32(out, s.opacity);
    push_f32(out, s.rise);
    push_f32(out, s.spread);
    push_f32(out, s.min_width);
    push_f32(out, s.max_width);
    push_u32(out, s.recycled);
    push_u32(out, s.queued);
    push_u32(out, s.delivered);
    push_u32(out, s.birth_limited);
    push_u32(out, s.quality_dropped);
    push_u32(out, s.missing_attachments);
    push_u32(out, s.surface_misses);
    push_u32(out, s.field_misses);
    push_u32(out, s.custom_errors);
    push_u32(out, s.invalid_particles);
    push_u32(out, s.zero_opacity);
    push_u32(out, s.last_event_tick);
    push_u32(out, s.last_delivery_tick);
    push_u32(out, s.last_parent);
    push_f32s(out, &s.last_contact);
    push_f32s(out, &s.last_normal);
    push_f32s(out, &s.last_child);
    push_u32(out, s.last_contact_tick);
    push_u32(out, s.last_child_tick);
}

fn read_stats(bytes: &[u8], off: &mut usize) -> Result<Stats, String> {
    Ok(Stats {
        requested: read_u32(bytes, off)?,
        admitted: read_u32(bytes, off)?,
        dropped: read_u32(bytes, off)?,
        queue_dropped: read_u32(bytes, off)?,
        deaths: read_u32(bytes, off)?,
        contacts: read_u32(bytes, off)?,
        first_contacts: read_u32(bytes, off)?,
        child_births: read_u32(bytes, off)?,
        live: read_u32(bytes, off)?,
        peak: read_u32(bytes, off)?,
        bounds_min: read_f32s(bytes, off)?,
        bounds_max: read_f32s(bytes, off)?,
        min_life: read_f32(bytes, off)?,
        max_life: read_f32(bytes, off)?,
        opacity: read_f32(bytes, off)?,
        rise: read_f32(bytes, off)?,
        spread: read_f32(bytes, off)?,
        min_width: read_f32(bytes, off)?,
        max_width: read_f32(bytes, off)?,
        recycled: read_u32(bytes, off)?,
        queued: read_u32(bytes, off)?,
        delivered: read_u32(bytes, off)?,
        birth_limited: read_u32(bytes, off)?,
        quality_dropped: read_u32(bytes, off)?,
        missing_attachments: read_u32(bytes, off)?,
        surface_misses: read_u32(bytes, off)?,
        field_misses: read_u32(bytes, off)?,
        custom_errors: read_u32(bytes, off)?,
        invalid_particles: read_u32(bytes, off)?,
        zero_opacity: read_u32(bytes, off)?,
        last_event_tick: read_u32(bytes, off)?,
        last_delivery_tick: read_u32(bytes, off)?,
        last_parent: read_u32(bytes, off)?,
        last_contact: read_f32s(bytes, off)?,
        last_normal: read_f32s(bytes, off)?,
        last_child: read_f32s(bytes, off)?,
        last_contact_tick: read_u32(bytes, off)?,
        last_child_tick: read_u32(bytes, off)?,
    })
}

fn push_pending(out: &mut Vec<u8>, p: &Pending) {
    push_u32(out, p.handle);
    push_u32(out, p.target);
    push_u32(out, p.count);
    push_u32(out, p.tick);
    push_u32(out, p.parent);
    push_u32(out, p.parent_emitter);
    push_u32(out, p.event);
    push_u32(out, p.ordinal);
    push_f32s(out, &p.point);
    push_f32s(out, &p.normal);
    push_f32s(out, &p.velocity);
    push_f32s(out, &p.tint);
    push_f32s(out, &p.attrs);
    push_f32(out, p.inherit);
    push_u32(out, p.flags);
}

fn read_pending(bytes: &[u8], off: &mut usize) -> Result<Pending, String> {
    Ok(Pending {
        handle: read_u32(bytes, off)?,
        target: read_u32(bytes, off)?,
        count: read_u32(bytes, off)?,
        tick: read_u32(bytes, off)?,
        parent: read_u32(bytes, off)?,
        parent_emitter: read_u32(bytes, off)?,
        event: read_u32(bytes, off)?,
        ordinal: read_u32(bytes, off)?,
        point: read_f32s(bytes, off)?,
        normal: read_f32s(bytes, off)?,
        velocity: read_f32s(bytes, off)?,
        tint: read_f32s(bytes, off)?,
        attrs: read_f32s(bytes, off)?,
        inherit: read_f32(bytes, off)?,
        flags: read_u32(bytes, off)?,
    })
}

fn push_particle(out: &mut Vec<u8>, p: &Particle) {
    push_f32s(out, &p.body.position);
    push_f32s(out, &p.body.previous);
    push_f32s(out, &p.body.velocity);
    push_f32(out, p.body.age);
    push_f32(out, p.body.life);
    push_f32(out, p.body.size);
    push_f32(out, p.body.rotation);
    push_f32s(out, &p.body.tint);
    push_f32s(out, &p.body.attrs);
    push_f32s(out, &p.origin);
    push_f32s(out, &p.tint);
    push_f32(out, p.width);
    push_f32(out, p.stretch);
    push_u32(out, p.handle);
    push_u32(out, p.flags);
    push_u32(out, p.light_status);
    push_u32(out, p.ticks);
    push_u32(out, p.born);
    push_u32(out, p.ordinal);
    push_u32(out, p.id);
    push_u32(out, p.parent);
    push_u32(out, p.parent_emitter);
}

fn read_particle(bytes: &[u8], off: &mut usize) -> Result<Particle, String> {
    Ok(Particle {
        body: ir::Particle {
            position: read_f32s(bytes, off)?,
            previous: read_f32s(bytes, off)?,
            velocity: read_f32s(bytes, off)?,
            age: read_f32(bytes, off)?,
            life: read_f32(bytes, off)?,
            size: read_f32(bytes, off)?,
            rotation: read_f32(bytes, off)?,
            tint: read_f32s(bytes, off)?,
            attrs: read_f32s(bytes, off)?,
        },
        origin: read_f32s(bytes, off)?,
        tint: read_f32s(bytes, off)?,
        width: read_f32(bytes, off)?,
        stretch: read_f32(bytes, off)?,
        handle: read_u32(bytes, off)?,
        flags: read_u32(bytes, off)?,
        light_status: read_u32(bytes, off)?,
        ticks: read_u32(bytes, off)?,
        born: read_u32(bytes, off)?,
        ordinal: read_u32(bytes, off)?,
        id: read_u32(bytes, off)?,
        parent: read_u32(bytes, off)?,
        parent_emitter: read_u32(bytes, off)?,
    })
}

impl State {
    /// Allocate an empty `State` on the heap.
    pub fn boxed_empty() -> Box<Self> {
        Box::new(Self::EMPTY)
    }

    pub fn clone_boxed(&self) -> Box<Self> {
        Box::new(self.clone())
    }

    pub fn active_instances(&self) -> impl Iterator<Item = &Instance> {
        self.instances.iter().filter(|i| i.active())
    }

    /// Encode only live/non-default pools cleanly with compact length prefixes,
    /// deterministic LE byte order, and `-0.0` normalization.
    pub fn encode_canonical(&self, plan: &Plan, out: &mut Vec<u8>) {
        push_u32(out, self.tick);
        push_u32(out, self.fault);
        push_u32(out, self.started);
        push_u32(out, self.generation);
        push_u32(out, self.serial);
        push_u32(out, self.budget);
        push_u32(out, self.lookup_budget);
        push_u32(out, self.next_receipt);

        // Receipt ring length + non-empty receipts indexed sparsely
        push_u32(out, self.receipts.len() as u32);
        let receipt_count = self.receipts.iter().filter(|r| r.status != 0 || r.id != 0).count() as u32;
        push_u32(out, receipt_count);
        for (idx, r) in self.receipts.iter().enumerate() {
            if r.status != 0 || r.id != 0 {
                push_u32(out, idx as u32);
                push_receipt(out, r);
            }
        }

        // Active instances indexed sparsely
        let inst_count = self.instances.iter().filter(|i| i.active()).count() as u32;
        push_u32(out, inst_count);
        for (idx, inst) in self.instances.iter().enumerate() {
            if inst.active() {
                push_u32(out, idx as u32);
                push_instance(out, inst);
            }
        }

        // Emitters stats, heads, and scene_casts
        let ec = (plan.emitter_count as usize).min(EMITTERS);
        push_u32(out, ec as u32);
        for ei in 0..ec {
            push_stats(out, &self.emitters[ei]);
            push_u32(out, self.heads[ei]);
            push_u32s(out, &self.scene_casts[ei]);
        }

        // Active event queue side + live pending items
        let side = (self.side & 1) as usize;
        let qcount = self.pending[side].len();
        push_u32(out, side as u32);
        push_u32(out, qcount as u32);
        for item in &self.pending[side] {
            push_pending(out, item);
        }

        // Live particles per emitter ring
        for ei in 0..ec {
            let e = &plan.emitters[ei];
            let live = self.emitters[ei].live.min(e.capacity);
            push_u32(out, live);
            for j in 0..live {
                let s = slot(e, self.heads[ei], j);
                push_particle(out, &self.particles[s]);
            }
        }
        // Only a world whose origin has moved has these.
        if self.frame != [0.; 3] {
            push_f32s(out, &self.frame);
        }
    }

    pub fn decode_canonical(plan: &Plan, bytes: &[u8], off: &mut usize) -> Result<Box<Self>, String> {
        let mut s = Box::new(Self::EMPTY);
        s.ensure_slots(plan.total_slots() as usize);
        s.tick = read_u32(bytes, off)?;
        s.fault = read_u32(bytes, off)?;
        s.started = read_u32(bytes, off)?;
        s.generation = read_u32(bytes, off)?;
        s.serial = read_u32(bytes, off)?;
        s.budget = read_u32(bytes, off)?;
        s.lookup_budget = read_u32(bytes, off)?;
        s.next_receipt = read_u32(bytes, off)?;

        let receipt_len = read_u32(bytes, off)? as usize;
        if receipt_len > MAX_REQUESTS {
            return Err("VFX snapshot receipt_len exceeds MAX_REQUESTS".into());
        }
        if s.next_receipt as usize > receipt_len.max(REQUESTS) {
            return Err("VFX snapshot next_receipt out of range".into());
        }
        s.receipts.resize(receipt_len, Receipt::default());
        let receipt_count = read_u32(bytes, off)? as usize;
        if receipt_count > receipt_len {
            return Err("VFX snapshot receipt_count exceeds receipt_len".into());
        }
        for _ in 0..receipt_count {
            let idx = read_u32(bytes, off)? as usize;
            if idx >= receipt_len {
                return Err("VFX snapshot receipt index out of range".into());
            }
            s.receipts[idx] = read_receipt(bytes, off)?;
        }

        let inst_count = read_u32(bytes, off)? as usize;
        if inst_count > INSTANCES {
            return Err("VFX snapshot instance count exceeds INSTANCES".into());
        }
        for _ in 0..inst_count {
            let idx = read_u32(bytes, off)? as usize;
            if idx >= INSTANCES {
                return Err("VFX snapshot instance index out of range".into());
            }
            if idx >= s.instances.len() {
                s.instances.resize(idx + 1, Instance::default());
            }
            s.instances[idx] = read_instance(bytes, off)?;
        }

        let ec = read_u32(bytes, off)? as usize;
        if ec != (plan.emitter_count as usize).min(EMITTERS) {
            return Err("VFX snapshot emitter count mismatch with active plan".into());
        }
        for ei in 0..ec {
            s.emitters[ei] = read_stats(bytes, off)?;
            s.heads[ei] = read_u32(bytes, off)?;
            s.scene_casts[ei] = read_u32s(bytes, off)?;
        }

        let side = read_u32(bytes, off)? as usize;
        let qcount = read_u32(bytes, off)? as usize;
        if side > 1 || qcount > MAX_EVENT_GROUPS {
            return Err("VFX snapshot event queue header out of range".into());
        }
        s.side = side as u32;
        s.count = qcount as u32;
        s.pending[side].reserve(qcount.min(1024));
        for _ in 0..qcount {
            s.pending[side].push(read_pending(bytes, off)?);
        }

        for ei in 0..ec {
            let e = &plan.emitters[ei];
            let live = read_u32(bytes, off)?;
            if live > e.capacity || live != s.emitters[ei].live {
                return Err("VFX snapshot particle live count mismatch".into());
            }
            if e.capacity > 0 && s.heads[ei] >= e.capacity {
                return Err("VFX snapshot emitter ring head out of range".into());
            }
            for j in 0..live {
                let idx = slot(e, s.heads[ei], j);
                s.particles[idx] = read_particle(bytes, off)?;
            }
        }
        if *off < bytes.len() {
            s.frame = read_f32s(bytes, off)?;
        }

        Ok(s)
    }
}
