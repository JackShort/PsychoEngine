// Stable instance storage, bounded loading and commit of v1 indexed assets.
use crate::{Config, FABRIC, Metrics, flow, key, math::*, psy, records::*, surface};

pub const LIVE: usize = 4;
pub const VERTS: usize = 96;
pub const MINI: u32 = key("MiniSurface");
pub const SURFACE: u32 = key("Surface");
pub const STRIDE: usize = 1376;
pub type Packet = [[u32; 4]; STRIDE];

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Attachment {
    pub id: u32,
    pub attached: u32,
    pub automatic: u32,
    pub body: u32,
    pub mode: u32,
    pub space: u32,
    pub relocated: u32,
    pub point: V,
    pub strength: f32,
    pub distance: f32,
    pub compliance: f32,
    pub reaction: V,
    pub torque: V,
    pub application: V,
    pub error: f32,
    pub count: u32,
    pub submitted: u32,
    pub queued: u32,
    pub scale: f32,
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Stitch {
    pub id: u32,
    pub segment: u32,
    pub at: u32,
    pub cause: u32,
    pub over: u32,
    pub duration: u32,
    pub tension: f32,
    pub gap: f32,
    pub a: u32,
    pub b: u32,
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Measured {
    pub contacts: u32,
    pub checks: u32,
    pub self_hits: u32,
    pub sweeps: u32,
    pub residual: f32,
    pub exhausted: u32,
    pub clipped: u32,
    pub mass: f32,
    pub pin_error: f32,
    pub samples: u32,
    pub teleported: u32,
    pub work: u32,
    pub panels: u32,
    pub limiting: u32,
    pub rejections: u32,
    pub first_rejected: u32,
    pub initial_tests: u32,
    pub initial_overlaps: u32,
    pub initial_depth: f32,
    pub coupled_hits: u32,
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Edit {
    pub region: u32,
    pub property: u32,
    pub value: f32,
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Tracked {
    pub id: u32,
    pub center: V,
    pub rotation: Quat,
}
#[repr(C)]
pub struct Sheet {
    pub owner: u32,
    pub tick: u32,
    pub topology: u32,
    pub binding: u32,
    pub active: u32,
    pub authority: u32,
    pub quality: u32,
    pub substeps: u32,
    pub iterations: u32,
    pub n: u32,
    pub triangles: u32,
    pub constraints: u32,
    pub rv: u32,
    pub rf: u32,
    pub limit: u32,
    pub seams: u32,
    pub mounts: u32,
    pub broken: u32,
    pub events: u32,
    pub restart: u32,
    pub origin: V,
    pub rebase: V,
    pub x: [V; VERTS],
    pub v: [V; VERTS],
    pub target: [V; VERTS],
    pub pinned: [u32; VERTS],
    pub strain: [f32; VERTS],
    pub masses: [f32; VERTS],
    pub depth: [f32; VERTS],
    pub bind: [Attachment; 16],
    pub weld: [Stitch; 64],
    pub history: [u32; 64],
    pub previous: [Tracked; 3],
    pub edits: [Edit; 16],
    pub m: Metrics,
    pub flow: flow::Flow,
    pub stats: Measured,
}

// The GPU mirrors positions, previous positions and normals relative to
// explicit origins. Render bindings and topology travel with the sample,
// so an arbitrary seek needs no external warm-up or cache reconstruction.
static mut CHANNEL: [Packet; LIVE] = [[[0; 4]; STRIDE]; LIVE];
static mut SCATTER: [[[u32; 4]; 129]; LIVE] = [[[0; 4]; 129]; LIVE];
static mut TIMELINE: [[[u32; 4]; 70]; LIVE] = [[[0; 4]; 70]; LIVE];
static mut INPUT: Data = unsafe { core::mem::zeroed() };

impl Data {
    fn read(&mut self, id: u32, resolving: bool) -> Result<(), i32> {
        // Clearing all public descriptors keeps the unsent tails outside a
        // small asset zero even if the preceding row was a large mesh.
        unsafe {
            core::ptr::write_bytes(self, 0, 1);
        }
        self.level = crate::levels::select(id, resolving)?;
        if self.level == 2 {
            if !(self.surface.read(id, key("LowerSurface"))
                && self.textile.read(id, key("LowerTextile"), &self.surface)
                && self.render.read(id, key("LowerRender")))
            {
                return Err(83);
            }
            self.anchors.read(id, key("LowerAnchors"), &self.surface);
            self.stitches.read(id, key("LowerStitches"));
            psy::get(id, SURFACE, key("active"), &mut self.surface.active);
            psy::get(id, SURFACE, key("rebase"), &mut self.surface.rebase);
        } else if self.surface.load(id) {
            if !(self.textile.load(id, &self.surface) && self.render.load(id)) {
                return Err(41);
            }
            self.anchors.load(id, &self.surface);
            self.stitches.load(id);
        } else {
            if !(self.surface.trim(id)
                && self.textile.trim(id, &self.surface)
                && self.render.trim(id))
            {
                return Err(41);
            }
            self.small = 1;
            self.anchors.trim(id, &self.surface);
            self.stitches.trim(id);
        }
        self.scatter.load(id);
        self.playback.load(id);
        crate::levels::validate(id, self)
    }

    fn validate(&self) -> Result<(), i32> {
        let s = &self.surface;
        let n = s.vertices as usize;
        let a = &self.anchors;
        let t = &self.textile;
        if s.version != 1 || s.topology == 0 || s.binding == 0 {
            return Err(42);
        }
        if s.faces[..3 * s.triangles as usize]
            .iter()
            .chain(&s.links[..2 * s.edges as usize])
            .chain(&s.hinges[..4 * s.bends as usize])
            .chain(&self.stitches.pairs[..2 * self.stitches.count as usize])
            .any(|&x| x >= s.vertices)
        {
            return Err(43);
        }
        for i in 0..n {
            let [density, r, mu, damping] = t.fabric[i];
            if !(0.01..=20.).contains(&density)
                || !(0.0001..=0.25).contains(&r)
                || !(0.0..=1.).contains(&mu)
                || !(0.0..=50.).contains(&damping)
                || !(1e-10..=1e6).contains(&t.mass[i])
                || V::from(s.rest[i]).sq() > 1e8
            {
                return Err(44);
            }
            if a.slots[i] > a.count
                || !(0.0..=1.).contains(&a.weight[i])
                || V::from(a.local[i]).sq() > 1e12
                || V::from(a.normal[i]).sq() > 1e8
            {
                return Err(45);
            }
        }
        for k in 0..a.count as usize {
            if a.spaces[k] > 3
                || (a.spaces[k] > 1
                    && (a.parts[k] == 0
                        || a.assets[k] == 0
                        || a.mesh_words[8 * k..8 * k + 8].iter().all(|&v| v == 0)))
            {
                return Err(46);
            }
            if a.ids[k] == 0
                || a.ids[..k].contains(&a.ids[k])
                || a.modes[k] > 4
                || !(0.0..=25.).contains(&a.params[k][0])
                || a.params[k][1] < 0.
                || a.params[k][2] < 0.
            {
                return Err(45);
            }
            if s.authority == 0 && a.auto[k] != 0 {
                return Err(47);
            }
        }
        for k in 0..self.stitches.count as usize {
            let q = &self.stitches;
            if q.seam[k] == 0
                || q.segment[k] > 63
                || q.duration[k] == 0
                || q.load[k] < 0.
                || !(0.0..=25.).contains(&q.compliance[k])
                || q.pairs[k * 2] == q.pairs[k * 2 + 1]
            {
                return Err(48);
            }
        }
        let r = &self.render;
        for j in 0..r.vertices as usize {
            let [tri, b, c, d] = if j < 256 {
                r.map_a[j]
            } else {
                r.map_b[j - 256]
            };
            if !crate::levels::valid_triangle(self, tri)
                || (tri as u32) as f32 != tri
                || b.abs() > 32.
                || c.abs() > 32.
                || d.abs() > 1000.
            {
                return Err(49);
            }
        }
        for &abc in &r.faces[..r.triangles as usize] {
            if abc & 1023 >= r.vertices || abc >> 10 & 1023 >= r.vertices || abc >> 20 >= r.vertices
            {
                return Err(49);
            }
        }
        Ok(())
    }
}

impl Sheet {
    pub fn find<'a>(state: &'a mut [Self; LIVE], id: u32, ids: &[u32]) -> Option<&'a mut Self> {
        if !ids.contains(&id) {
            return None;
        }
        let i = state
            .iter()
            .position(|s| s.owner == id)
            .or_else(|| state.iter().position(|s| !ids.contains(&s.owner)))?;
        let p = &mut state[i];
        if p.owner != id {
            // Every field is a 32-bit scalar or an array of such scalars.
            unsafe {
                core::ptr::write_bytes(p, 0, 1);
            }
            p.owner = id;
        }
        Some(p)
    }
    pub fn init(&mut self, d: &Data) -> Result<(), i32> {
        let s = &d.surface;
        let a = &d.anchors;
        let z = &d.stitches;
        // A project may patch a record between frames. Revalidate all active
        // tails before indexing arrays, even if a caller retained the hashes.
        d.validate()?;
        if self.topology == s.topology && self.binding == s.binding && self.topology != 0 {
            if self.n != s.vertices
                || self.triangles != s.triangles
                || self.rv != d.render.vertices
                || self.rf != d.render.triangles
                || self.seams != z.count
                || self.mounts != a.count
                || self.authority != s.authority
            {
                return Err(42);
            }
            return Ok(());
        }
        // A command may cut a prepared stitch or release a mount before
        // the first integration. Carry that input across a tick-one switch.
        let transfer = self.topology != 0 && d.level != 0;
        if transfer {
            crate::levels::store(self);
        }
        let owner = self.owner;
        let flow = core::mem::take(&mut self.flow);
        unsafe {
            core::ptr::write_bytes(self, 0, 1);
        }
        self.owner = owner;
        self.flow = flow;
        self.n = s.vertices;
        self.triangles = s.triangles;
        self.rv = d.render.vertices;
        self.rf = d.render.triangles;
        self.topology = s.topology;
        self.binding = s.binding;
        self.authority = s.authority;
        self.limit = s.contact_budget;
        self.seams = z.count;
        self.mounts = a.count;
        self.constraints = s.edges
            + s.bends
            + z.count
            + a.slots[..self.n as usize]
                .iter()
                .filter(|&&v| v != 0)
                .count() as u32;
        for k in 0..self.mounts as usize {
            self.bind[k] = Attachment {
                id: a.ids[k],
                mode: a.modes[k],
                space: a.spaces[k],
                body: if a.targets[k] == 0 {
                    owner
                } else {
                    a.targets[k]
                },
                attached: 1,
                strength: 1.,
                compliance: a.params[k][0],
                distance: a.params[k][1],
                automatic: a.auto[k],
                ..Default::default()
            };
        }
        for k in 0..self.seams as usize {
            self.weld[k] = Stitch {
                id: z.seam[k],
                segment: z.segment[k],
                duration: z.duration[k],
                a: z.pairs[k * 2],
                b: z.pairs[k * 2 + 1],
                ..Default::default()
            };
        }
        if transfer {
            crate::levels::restore(self, d)?;
        }
        Ok(())
    }
    pub fn tear(&mut self, k: usize, tick: u32, cause: u32) {
        let s = &mut self.weld[k];
        if s.cause != 0 {
            return;
        }
        s.at = tick;
        s.cause = cause;
        self.history[self.events as usize] = k as u32;
        self.events += 1;
        self.broken |= 1 << k.min(31);
    }
    fn packet(&self, c: &Config, d: &Data, out: &mut Packet, normal: &[V; VERTS], prior: V) {
        let s = &d.surface;
        let r = &d.render;
        out[0] = [
            self.tick as f32,
            c.kind as f32,
            if d.playback.enabled != 0 {
                d.playback.events as f32
            } else {
                self.events as f32
            },
            c.motif as f32,
        ]
        .map(f32::to_bits);
        out[1] = c.tint.packed(c.width).map(f32::to_bits);
        out[2] = c.trim.packed(c.height).map(f32::to_bits);
        out[3] = self.m.wind.packed(self.m.pascals).map(f32::to_bits);
        out[4] = [self.owner, self.topology, self.binding, 1];
        out[5] = [self.n, self.triangles, self.rv, self.rf];
        out[6] = self.origin.packed(s.overlay as f32).map(f32::to_bits);
        let discontinuity = self.stats.teleported != 0
            || self.weld[..self.seams as usize]
                .iter()
                .any(|e| e.at == self.tick);
        let sample = if discontinuity {
            -1.
        } else {
            self.quality as f32
        };
        out[7] = prior.packed(sample).map(f32::to_bits);
        for i in 0..self.n as usize {
            out[8 + i] = self.x[i].packed(self.pinned[i] as f32).map(f32::to_bits);
            out[104 + i][3] = self.depth[i].to_bits();
            out[200 + i] = normal[i].packed(self.strain[i]).map(f32::to_bits);
        }
        // All source fields are immutable POD arrays in host word order.
        fn copy<T: psy::Words>(dst: &mut [[u32; 4]], src: &T) {
            assert!(core::mem::size_of_val(dst) == core::mem::size_of::<T>());
            unsafe {
                core::ptr::copy_nonoverlapping(
                    (src as *const T).cast::<u8>(),
                    dst.as_mut_ptr().cast::<u8>(),
                    core::mem::size_of::<T>(),
                );
            }
        }
        copy(&mut out[296..416], &s.faces);
        copy(&mut out[416..672], &r.uv);
        copy(&mut out[672..928], &r.map_a);
        copy(&mut out[928..1184], &r.map_b);
        copy(&mut out[1184..], &r.faces);
    }
}

// Control invocations have the same input snapshot as hooks. This permits an
// attachment release before the first tick while still validating its ID.
pub fn with_input<R>(
    id: u32,
    resolving: bool,
    f: impl FnOnce(&mut Data) -> Result<R, i32>,
) -> Result<R, i32> {
    // The ABI never re-enters the guest. INPUT is cleared on each invocation.
    let data = unsafe { &mut *(&raw mut INPUT) };
    data.read(id, resolving)?;
    f(data)
}

pub fn step(
    state: &mut [Sheet; LIVE],
    ids: &[u32],
    legacy: usize,
    f: psy::Frame,
) -> Result<(), i32> {
    let packets = unsafe { &mut *(&raw mut CHANNEL) };
    let trace = unsafe { &mut *(&raw mut TIMELINE) };
    let scatter = unsafe { &mut *(&raw mut SCATTER) };
    for slot in scatter.iter_mut() {
        slot[0] = [0; 4];
    }
    let mut emblems = [[0u32; 36]; LIVE];
    let mut curves = crate::curves::Curves::begin();
    let mut quality = crate::levels::Trace::new();
    let mut motion = crate::distance::Samples::begin();
    // The ordinary model supplies the beauty pass for bound surfaces.
    // Diagnostic overlays and unbound faces still need a plugin draw.
    let mut ranges = [0u32; LIVE * 24];
    let mut submitted = 0usize;
    let mut printed = 0;
    let mut slots = 0usize;
    let mut used = 0usize;
    let mut vertices = legacy as u32 * 56;
    let mut checks = 0u32;
    let mut work = legacy as u32 * 750_000;
    for &id in ids {
        let p = Sheet::find(state, id, ids).ok_or(31)?;
        with_input(id, true, |d| {
            let prev = if p.tick == 0 { 0 } else { p.topology };
            p.init(d)?;
            quality.commit(p, d, f.tick, prev)?;
            if d.surface.active == 0 {
                p.active = 0;
                p.restart = 1;
                p.m = Metrics::default();
                p.stats = Measured::default();
            } else {
                p.active = 1;
                p.stats = Measured::default();
                p.stats.panels = (ids.len() + legacy) as u32;
                let mut c = Config::read(id, false);
                p.flow.deliver(&mut c, &p.m, f.tick);
                let pose = psy::pose(id).ok_or(32)?;
                let guarded = crate::distance::prepare(p, d, &c, &pose, &f)?;
                let s = &d.surface;
                p.quality = if s.authority == 0 { s.quality } else { 0 };
                p.substeps = if d.distant != 0 || (p.quality > 0 && d.level != 2) {
                    1
                } else {
                    s.substeps
                };
                p.iterations = if d.distant != 0 || (p.quality > 0 && d.level != 2) {
                    1
                } else {
                    s.iterations
                };
                p.limit = s.contact_budget;
                let passes = p.substeps * p.iterations;

                let obstacles =
                    c.collide_owner + u32::from(c.supports[0] != 0) + u32::from(c.supports[1] != 0);
                // Reserve the extra projection and facet tail above the
                // original 128-contact maximum before stepping this owner.
                p.stats.work = 68_000
                    + p.limit.saturating_sub(128) * 3200
                    + p.n * 4800
                    + s.triangles * 1950
                    + passes * (s.edges * 520 + s.bends * 770 + p.seams * 500)
                    + p.substeps
                        * (p.n
                            * (1300
                                + obstacles * (640 + s.continuous * 1400)
                                + s.scene_contact * 850)
                            + s.continuous * obstacles * (p.n * 170 + s.triangles * 1380)
                            + s.self_contact * s.vertices * s.triangles * 780);
                vertices += p.n;
                work += p.stats.work;
                checks += s.scene_contact * s.vertices * p.substeps;
                if vertices > 196 {
                    return Err(51);
                }
                if work > 3_850_000 {
                    return Err(52);
                }
                if checks > 128 {
                    return Err(53);
                }
                let mut normal = [ZERO; VERTS];
                let prior = if d.playback.enabled != 0 {
                    restore(p, d, f, &mut packets[used], &mut normal)?
                } else {
                    surface::advance(p, &c, d, f, pose, &mut packets[used], &mut normal)?
                };
                motion.finish(p, d, guarded);
                p.packet(&c, d, &mut packets[used], &normal, prior);
                crate::levels::presentation(p, d, prev, &mut packets[used], &normal)?;
                timeline(p, d, &mut trace[used]);
                let mut rows = [0u32; 32];
                if psy::get(id, key("Emblem"), key("rows"), &mut rows) {
                    emblems[used][..4].copy_from_slice(&[f.tick, p.owner, p.topology, 1]);
                    emblems[used][4..].copy_from_slice(&rows);
                    printed = used + 1;
                }
                if d.scatter.count > 0 {
                    let slot = d.scatter.slot as usize;
                    if scatter[slot][0][0] != 0 {
                        return Err(58);
                    }
                    scatter[slot][0] = [d.scatter.count, used as u32, p.owner, p.tick];
                    for k in 0..d.scatter.count as usize {
                        let idx = d.scatter.map[k];
                        if idx != u32::MAX && idx >= p.rv {
                            return Err(59);
                        }
                        scatter[slot][1 + k / 4][k % 4] = idx;
                    }
                    slots = slots.max(slot + 1);
                }
                if d.scatter.count == 0 || s.overlay != 0 {
                    let faces = if matches!(s.overlay, 2 | 5) {
                        p.triangles
                    } else {
                        p.rf
                    };
                    for group in 0..faces.div_ceil(32) {
                        ranges[submitted] = ((used as u32) << 8) | group;
                        submitted += 1;
                    }
                }
                curves.panel(used, p, d)?;
                used += 1;
            }
            if p.authority == 0 {
                // Cosmetic deformation can be observed via the renderer
                // but cannot become an authoritative gameplay signal.
                continue_cosmetic(id);
                return Ok(());
            }
            psy::set(id, FABRIC, key("air"), &p.m.air.xyz());
            psy::set(id, FABRIC, key("reaction"), &p.m.reaction.xyz());
            psy::set(id, FABRIC, key("strain"), &p.m.strain);
            psy::set(id, FABRIC, key("contacts"), &p.m.contacts);
            psy::set(id, FABRIC, key("torn"), &p.broken);
            psy::set(id, FABRIC, key("opening"), &p.m.opening);
            Ok(())
        })?;
    }
    psy::publish(key("drawRanges"), &ranges[..submitted]);
    psy::publish(key("deformation"), &packets[..used]);
    psy::publish(key("scatterMap"), &scatter[..slots]);
    psy::publish(key("emblems"), &emblems[..printed]);
    crate::rig::publish();
    quality.publish();
    motion.publish();
    curves.publish();
    psy::publish(key("timeline"), &trace[..used]);
    Ok(())
}

fn continue_cosmetic(id: u32) {
    for field in [key("air"), key("reaction"), key("strain")] {
        psy::set(id, FABRIC, field, &ZERO.xyz());
    }
    for field in [key("contacts"), key("torn"), key("opening")] {
        psy::set(id, FABRIC, field, &0u32);
    }
}

// Public per-instance event history for seekable, lossless recording.
// Read this and deformation at the same committed tick. It is deliberately
// independent of the private solver state layout.
// Identity includes the revised square root and projected wind arithmetic.
pub const SOLVER: u32 = 102;
fn timeline(p: &Sheet, d: &Data, words: &mut [[u32; 4]; 70]) {
    let sample = if d.playback.enabled != 0 {
        d.playback.sample_tick
    } else {
        p.tick
    };
    words[0] = [1, p.owner, p.tick, p.events];
    words[1] = [
        p.topology,
        p.binding,
        p.flow.source_tick,
        p.flow.received_tick,
    ];
    words[2] = p.m.wind.packed(p.flow.active as f32).map(f32::to_bits);
    words[3] = p.flow.mean.packed(p.m.clipped as f32).map(f32::to_bits);
    words[4] = p.flow.gust.packed(p.flow.response as f32).map(f32::to_bits);
    words[5] = [SOLVER, p.authority, sample, d.playback.enabled];
    if d.playback.enabled != 0 && d.level == 0 {
        return;
    }
    for j in 0..p.events as usize {
        let e = p.weld[p.history[j] as usize];
        words[6 + j] = [e.id, e.segment, e.cause, e.at];
    }
}

fn restore(
    p: &mut Sheet,
    d: &Data,
    f: psy::Frame,
    out: &mut Packet,
    normals: &mut [V; VERTS],
) -> Result<V, i32> {
    let b = &d.playback;
    let s = &d.surface;
    if p.authority != 0 || b.solver != SOLVER || b.topology != p.topology || b.binding != p.binding
    {
        return Err(57);
    }
    p.m = Metrics::default();
    p.quality = 2;
    p.substeps = 0;
    p.iterations = 0;
    p.origin = V::from(b.origin);
    p.stats.teleported = b.discontinuity;
    p.m.wind = V::from(b.wind);
    p.m.pascals = b.pressure;
    p.strain.fill(0.);
    p.depth.fill(0.);
    p.tick = f.tick;
    p.restart = 1;
    let prior = if b.discontinuity != 0 {
        p.origin
    } else {
        V::from(b.previous_origin)
    };
    for i in 0..p.n as usize {
        p.x[i] = V::from(b.current[i]);
        let old = if b.discontinuity != 0 {
            p.x[i]
        } else {
            V::from(b.previous[i])
        };
        p.v[i] = (p.origin - prior + p.x[i] - old) * (1. / f.dt);
        p.pinned[i] = b.pinned[i];
        out[104 + i] = old.packed(0.).map(f32::to_bits);
    }
    for i in 0..s.triangles as usize {
        let a = s.faces[3 * i] as usize;
        let b = s.faces[3 * i + 1] as usize;
        let c = s.faces[3 * i + 2] as usize;
        let n = (p.x[b] - p.x[a]).cross(p.x[c] - p.x[a]);
        normals[a] += n;
        normals[b] += n;
        normals[c] += n;
    }
    for n in &mut normals[..p.n as usize] {
        *n = *n * (1. / n.len().max(1e-8));
    }
    Ok(prior)
}
