// Explicit cosmetic quality tiers share one owner, render mesh and scatter.
// All authoritative sheets and assets without a range keep their old path.
use crate::{
    indexed::{LIVE, Packet, SURFACE, Sheet, VERTS},
    key,
    math::V,
    psy,
    records::Data,
};

const RECORD: u32 = key("QualityRange");
static mut SAVED: core::mem::MaybeUninit<Sheet> = core::mem::MaybeUninit::uninit();

pub fn select(id: u32, resolving: bool) -> Result<u32, i32> {
    let mut distance = 0f32;
    if !psy::get(id, RECORD, key("distance"), &mut distance) {
        return Ok(0);
    }
    let (mut near, mut far, mut selected) = (0f32, 0f32, 0u32);
    if !psy::get(id, RECORD, key("near"), &mut near)
        || !psy::get(id, RECORD, key("far"), &mut far)
        || !psy::get(id, RECORD, key("selected"), &mut selected)
        || near >= far
    {
        return Err(83);
    }
    // The last distance update wins, without transfer between commands.
    if !resolving {
        return Ok(1 + selected);
    }
    Ok(1 + u32::from(if selected == 0 {
        distance >= far
    } else {
        distance > near
    }))
}

pub fn validate(id: u32, d: &mut Data) -> Result<(), i32> {
    if d.level == 0 {
        return Ok(());
    }
    let (mut upper, mut lower) = (0u32, 0u32);
    let (mut count, mut upper_count, mut lower_count) = (0u32, 0u32, 0u32);
    let (mut a, mut b) = (0u32, 0u32);
    let high_curves = psy::get(id, key("EdgeCurves"), key("vertices"), &mut a);
    let low_curves = psy::get(id, key("LowerEdgeCurves"), key("vertices"), &mut b);
    psy::get(id, RECORD, key("reconstruct"), &mut count);
    if count > 0 {
        if !high_curves
            || !low_curves
            || a != b
            || a != d.render.vertices
            || !psy::get(id, SURFACE, key("vertices"), &mut upper_count)
            || !psy::get(id, key("LowerSurface"), key("vertices"), &mut lower_count)
            || count != upper_count
            || lower_count >= count
        {
            return Err(90);
        }
        if d.level == 2 {
            d.display = count;
        }
    } else if high_curves || low_curves {
        return Err(90);
    }
    if !psy::get(id, SURFACE, key("authority"), &mut upper)
        || !psy::get(id, key("LowerSurface"), key("authority"), &mut lower)
        || upper != 0
        || lower != 0
        || d.surface.authority != 0
        || d.small != 0
        || (d.playback.enabled != 0 && !crate::distance::enabled(id))
    {
        return Err(84);
    }
    let mut identity = [0u32; 4];
    let k = 2 * (d.level - 1) as usize;
    if !psy::get(id, RECORD, key("identity"), &mut identity)
        || identity[k] != d.surface.topology
        || identity[k + 1] != d.surface.binding
        || identity[0] == identity[2]
        || d.surface.quality != d.level - 1
    {
        return Err(85);
    }
    Ok(())
}

pub fn store(old: &Sheet) {
    // One guest invocation at a time. This is scratch outside persistent
    // state and is consumed synchronously by restore before the next owner.
    unsafe {
        core::ptr::copy_nonoverlapping(old, (&raw mut SAVED).cast::<Sheet>(), 1);
    }
}
fn project(old: &Sheet, ids: u32, [b, c, h]: [f32; 3]) -> Result<(V, V, Option<usize>), i32> {
    if ids >> 24 != 0 {
        return Err(86);
    }
    let [i, k, l] = [ids & 255, (ids >> 8) & 255, (ids >> 16) & 255].map(|x| x as usize);
    let a = 1. - b - c;
    if i.max(k).max(l) >= old.n as usize
        || a.abs() > 2.
        || b.abs() > 2.
        || c.abs() > 2.
        || h.abs() > 0.1
    {
        return Err(86);
    }
    // Vertices retained by the simplifier are exact copies. In particular
    // no value can blend two sides of a seam or move a retained mount.
    if i == k && k == l {
        if b != 0. || c != 0. || h != 0. {
            return Err(86);
        }
        return Ok((old.x[i], old.v[i], Some(i)));
    }
    if i == k || k == l || l == i {
        return Err(86);
    }
    let mix = |v: &[V; VERTS]| v[i] * a + v[k] * b + v[l] * c;
    let (mut x, mut v) = (mix(&old.x), mix(&old.v));
    if h != 0. && old.tick != 0 {
        // Differentiate the offset normal to preserve angular transport.
        let (u, w) = (old.x[k] - old.x[i], old.x[l] - old.x[i]);
        let n = u.cross(w);
        let length = n.len();
        if length <= 1e-8 {
            return Err(87);
        }
        let unit = n * (1. / length);
        let dn = (old.v[k] - old.v[i]).cross(w) + u.cross(old.v[l] - old.v[i]);
        x += unit * h;
        v += (dn - unit * unit.dot(dn)) * (h / length);
    }
    if x.sq() > 1e10 || v.sq() > 1e8 {
        return Err(87);
    }
    Ok((x, v, None))
}
#[inline(never)]
pub fn restore(p: &mut Sheet, d: &Data) -> Result<(), i32> {
    let old = unsafe { &*(&raw const SAVED).cast::<Sheet>() };
    let reducing = d.level == 2;
    let from = if reducing { 0 } else { 2 };
    let mut identity = [0u32; 4];
    if !psy::get(p.owner, RECORD, key("identity"), &mut identity)
        || old.owner != p.owner
        || old.authority != 0
        || old.topology != identity[from]
        || old.binding != identity[from + 1]
        || old.mounts != p.mounts
        || old.seams != p.seams
        || old.rv != p.rv
        || old.rf != p.rf
        || old.n == p.n
        || (old.n > p.n) != reducing
    {
        return Err(85);
    }
    let mut indices = [0u32; VERTS];
    let mut weights = [[0f32; 3]; VERTS];
    if !psy::get(
        p.owner,
        RECORD,
        key(if reducing { "outward" } else { "inward" }),
        &mut indices,
    ) || !psy::get(
        p.owner,
        RECORD,
        key(if reducing { "toLower" } else { "toUpper" }),
        &mut weights,
    ) {
        return Err(86);
    }
    for j in 0..p.n as usize {
        let (x, v, source) = project(old, indices[j], weights[j])?;
        p.x[j] = x;
        p.v[j] = v;
        if let Some(i) = source {
            p.target[j] = old.target[i];
            p.pinned[j] = old.pinned[i];
        } else {
            if reducing || d.anchors.slots[j] != 0 {
                return Err(88);
            }
            p.target[j] = x;
        }
    }
    // Edit masks must exist at both levels. An incompatible named edit
    // is a failed transition and the host rolls back the entire tick.
    for edit in &old.edits {
        if edit.property != 0 && !crate::surface::material_target(d, edit.region, edit.property) {
            return Err(89);
        }
    }
    for i in 0..p.mounts as usize {
        if p.bind[i].id != old.bind[i].id {
            return Err(88);
        }
        p.bind[i] = old.bind[i];
    }
    for i in 0..p.seams as usize {
        let (seam, prev) = (p.weld[i], old.weld[i]);
        if seam.id != prev.id || seam.segment != prev.segment || seam.duration != prev.duration {
            return Err(88);
        }
        let exact = |dest: u32, src: u32| indices[dest as usize] == src * 0x010101;
        if !exact(seam.a, prev.a) || !exact(seam.b, prev.b) {
            return Err(88);
        }
        p.weld[i] = crate::indexed::Stitch {
            a: seam.a,
            b: seam.b,
            ..prev
        };
    }
    p.events = old.events;
    p.history = old.history;
    p.broken = old.broken;
    p.previous = old.previous;
    // Filtered airflow uses last tick's wind even on a mesh change.
    p.m = old.m;
    p.edits = old.edits;
    p.origin = old.origin;
    p.rebase = old.rebase;
    p.active = old.active;
    p.tick = old.tick;
    p.restart = old.restart;
    Ok(())
}
// A development channel, never an authoritative method result. Position
// and velocity at the chosen material point are sampled before integration.
pub struct Trace {
    rows: [[[u32; 4]; 4]; LIVE],
    errors: [[[u32; 4]; 3]; LIVE],
    count: usize,
}
impl Trace {
    pub fn new() -> Self {
        Self {
            rows: [[[0; 4]; 4]; LIVE],
            errors: [[[0; 4]; 3]; LIVE],
            count: 0,
        }
    }
    pub fn commit(&mut self, p: &Sheet, d: &Data, tick: u32, prev: u32) -> Result<(), i32> {
        if d.level == 0 {
            return Ok(());
        }
        self.errors[self.count][0] = [tick, p.owner, prev, p.topology];
        if prev != 0 && prev != p.topology {
            self.measure(p, d)?;
        }
        let mut marker = [0u32; 2];
        let level = d.level - 1;
        if !psy::get(p.owner, RECORD, key("marker"), &mut marker) || marker[level as usize] >= p.n {
            return Err(86);
        }
        psy::set(p.owner, RECORD, key("selected"), &level);
        let j = marker[level as usize] as usize;
        let mut pins = 0u32;
        for (i, item) in p.bind[..p.mounts as usize].iter().enumerate() {
            pins |= item.attached << i
        }
        let mut fingerprint = 0u32;
        let mut edits = 0u32;
        for item in &p.edits {
            if item.property == 0 {
                continue;
            }
            edits += 1;
            for k in [item.region, item.property, item.value.to_bits()] {
                fingerprint = (fingerprint ^ k).wrapping_mul(16777619);
            }
        }
        let mut opening = 0u32;
        for i in 0..p.events as usize {
            let event = p.weld[p.history[i] as usize];
            for k in [event.id, event.segment, event.at, event.cause] {
                opening = (opening ^ k).wrapping_mul(16777619);
            }
        }
        let row = &mut self.rows[self.count];
        row[0] = [tick, p.owner, p.topology, p.binding];
        row[1] = [
            p.n,
            level,
            pins,
            edits | (p.events << 8) | (p.pinned[j] << 16),
        ];
        row[2] = p.x[j].packed(0.).map(f32::to_bits);
        row[2][3] = fingerprint;
        row[3] = p.v[j].packed(0.).map(f32::to_bits);
        row[3][3] = opening;
        self.count += 1;
        Ok(())
    }
    #[inline(never)]
    fn measure(&mut self, p: &Sheet, d: &Data) -> Result<(), i32> {
        // Project the transferred state back onto the old mesh, before
        // integration, to isolate transfer error from the next wind step.
        let old = unsafe { &*(&raw const SAVED).cast::<Sheet>() };
        let reducing = d.level == 2;
        let mut indices = [0u32; VERTS];
        let mut weights = [[0f32; 3]; VERTS];
        if !psy::get(
            p.owner,
            RECORD,
            key(if reducing { "inward" } else { "outward" }),
            &mut indices,
        ) || !psy::get(
            p.owner,
            RECORD,
            key(if reducing { "toUpper" } else { "toLower" }),
            &mut weights,
        ) {
            return Err(86);
        }
        let mut sum = [0f32; 2];
        let mut peak = [0f32; 2];
        let mut worst = [0u32; 2];
        let mut kept = 0u32;
        for i in 0..old.n as usize {
            let (x, v, direct) = project(p, indices[i], weights[i])?;
            let error = [(x - old.x[i]).sq(), (v - old.v[i]).sq()];
            if direct.is_some() {
                if error != [0., 0.] {
                    return Err(86);
                }
                kept += 1;
            }
            for k in 0..2 {
                sum[k] += error[k];
                if error[k] > peak[k] {
                    peak[k] = error[k];
                    worst[k] = i as u32
                }
            }
        }
        let row = &mut self.errors[self.count];
        row[1] = [old.n, kept, worst[0], worst[1]];
        row[2] = [
            peak[0],
            peak[1],
            sum[0] / (old.n as f32),
            sum[1] / (old.n as f32),
        ]
        .map(|x| crate::math::root(x).to_bits());
        Ok(())
    }

    pub fn publish(self) {
        psy::publish(key("qualityError"), &self.errors[..self.count]);
        psy::publish(key("qualityTrace"), &self.rows[..self.count]);
    }
}

// Version 1 maps name a physical triangle. In a reconstructed presentation
// version 2 uses a triangle expressed in base 96, with 0..255 reserved for
// old face IDs. The integer is exactly representable in an f32 lane.
#[inline(always)]
pub fn valid_triangle(d: &Data, tri: f32) -> bool {
    if d.display == 0 {
        return tri >= 0. && tri < d.surface.triangles as f32;
    }
    let raw = tri as u32;
    if !(256..256 + 96 * 96 * 96).contains(&raw) {
        return false;
    }
    let word = raw - 256;
    let (a, b, c) = (word % 96, (word / 96) % 96, word / (96 * 96));
    a.max(b).max(c) < d.display && a != b && b != c && c != a
}

fn old_point(out: &Packet, i: usize) -> V {
    let row = out[104 + i];
    V::from([row[0], row[1], row[2]].map(f32::from_bits))
}

// Fill the unused tail of the deformation packet with render-only points.
// Interactions, structural overlays and reported counts use the physical
// prefix. No extra physical points, engine imports or GPU buffers are needed.
#[inline(never)]
pub fn presentation(
    p: &Sheet,
    d: &Data,
    prior_topology: u32,
    out: &mut Packet,
    normal: &[V; VERTS],
) -> Result<(), i32> {
    if d.display == 0 {
        return Ok(());
    }
    if p.n >= d.display || d.display > VERTS as u32 {
        return Err(90);
    }
    let mut up = [0u32; VERTS];
    let mut down = [0u32; VERTS];
    let mut weights = [[0f32; 3]; VERTS];
    if !psy::get(p.owner, RECORD, key("inward"), &mut up)
        || !psy::get(p.owner, RECORD, key("outward"), &mut down)
        || !psy::get(p.owner, RECORD, key("toUpper"), &mut weights)
    {
        return Err(86);
    }
    let transferred = prior_topology != 0 && prior_topology != p.topology;
    let before = if transferred {
        // init stored the high-tier input synchronously before this owner
        // changed mesh. Preserve the original material points for motion.
        let previous = unsafe { &*(&raw const SAVED).cast::<Sheet>() };
        if previous.owner != p.owner
            || previous.n != d.display
            || previous.topology != prior_topology
        {
            return Err(90);
        }
        Some(previous)
    } else {
        None
    };
    let reset = f32::from_bits(out[7][3]) < 0.;
    let mut next = p.n as usize;
    for k in 0..d.display as usize {
        let packed = up[k];
        let (now, _, source) = project(p, packed, weights[k])?;
        if let Some(low) = source {
            if down[low] != (k as u32) * 0x010101 {
                return Err(86);
            }
            continue;
        }
        if next >= d.display as usize {
            return Err(90);
        }
        let [i, j, l] =
            [packed & 255, (packed >> 8) & 255, (packed >> 16) & 255].map(|v| v as usize);
        let [b, c, h] = weights[k];
        let a = 1. - b - c;
        let prior = if reset {
            now
        } else if let Some(old) = before {
            old.x[k]
        } else {
            let (u, v, w) = (old_point(out, i), old_point(out, j), old_point(out, l));
            let n = (v - u).cross(w - u);
            u * a + v * b + w * c + (n * (1. / n.len().max(1e-8))) * h
        };
        let mut n = normal[i] * a + normal[j] * b + normal[l] * c;
        if n.sq() < 1e-10 {
            n = (p.x[j] - p.x[i]).cross(p.x[l] - p.x[i]);
        }
        n = n * (1. / n.len().max(1e-8));
        let depth = (p.depth[i] * a + p.depth[j] * b + p.depth[l] * c).max(0.);
        let strain = (p.strain[i] * a + p.strain[j] * b + p.strain[l] * c).max(0.);
        out[8 + next] = now.packed(0.).map(f32::to_bits);
        out[104 + next] = prior.packed(depth).map(f32::to_bits);
        out[200 + next] = n.packed(strain).map(f32::to_bits);
        next += 1;
    }
    if next != d.display as usize {
        return Err(90);
    }
    out[4][3] = 2 | (d.display << 8);
    Ok(())
}
