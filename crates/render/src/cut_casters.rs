//! The cut that the sun's cascades and the shadows of lamps draw. It is made
//! on the frames that redraw one of them, before the camera's own cut, and
//! shares its tables and its commands: the shadow passes are done with those
//! by the time the camera's cut replaces them. Where the camera sees a surface
//! the two cuts choose
//! alike, so no surface stands in the shadow of a coarser copy of itself.
//! The rest may be coarser, and gives way first when the page pool or the room
//! for the cut is full: nothing here ever costs the camera's own cut any detail.
use super::*;
use crate::shadows::Detail;

/// A clustered placement in reach of a shadow map.
pub(crate) struct Cast {
    pub job: usize,
    /// Whether a map is drawn from it this frame. The others keep the depth
    /// they have, and with it the pages they were drawn from.
    pub drawn: bool,
    pub matrix: Mat4,
    pub wind: bool,
}

/// How many times the camera's pixel limit a caster's surface may be off where
/// the camera does not see it. Only its shadow shows there. The casters' own
/// valve widens it.
const UNSEEN: f32 = 4.;
/// Of the camera's page requests all lie above it, of the casters' none.
const BEHIND: u32 = 1 << 29;
/// Whether a page request, by its priority, is the camera's own.
pub(crate) fn for_camera(priority: u32) -> bool {
    priority >= BEHIND
}

pub(super) struct Casters {
    status: Buffer,
    pub(super) grants: Buffer,
    placements: Buffer,
    /// Laid out as the camera's. It stays as the last cut left it, since the
    /// cascades drawn then are still in use.
    pub(super) feedback: Buffer,
    /// Their own, so that the shadows can be drawn after the camera's cut.
    pub(super) commands: Buffer,
    /// The camera's output twice, for what it sees and for what only shadows
    /// show, and a floor for every placement beside it.
    pub(super) compacted: Buffer,
    /// Indices of levels in front of it. See cut_kept.rs.
    front: usize,
    pub(super) valve: Valve,
    /// The frame of the last cut.
    pub(super) made: u64,
    upload: Vec<Placement>,
    pub(super) walk: walk::Walk,
    pub(super) sieve: walk::Sieve,
    bindings: RefCell<Option<([BindGroup; 8], Option<Poses>)>>,
    /// Whether this frame draws a cascade from the cut.
    due: bool,
    /// Frames since anything clustered cast into a cascade.
    idle: u32,
}
impl Casters {
    /// Indices that the output should hold.
    fn wants(c: &Cuts) -> usize {
        (2 * c.cap + c.sizing.floors).min(c.sizing.whole).min(Self::most(c)).max(c.cap)
    }
    /// What fits into one binding.
    fn most(c: &Cuts) -> usize {
        c.limits.1 as usize / 4 - c.kept.room
    }
    fn new(d: &Device, c: &Cuts) -> Self {
        let kept = B::STORAGE | B::COPY_DST | B::COPY_SRC;
        let like = |label, b: &Buffer, usage| empty(d, label, usage, b.size() as usize);
        Self {
            status: like("caster cut decisions", &c.status, kept),
            grants: like("caster output grants", &c.grants, kept),
            placements: like("caster transforms", &c.placements, B::STORAGE | B::COPY_DST),
            feedback: like("caster demand", &c.feedback, kept),
            commands: like("caster indexed indirect", &c.commands, B::STORAGE | B::INDIRECT | B::COPY_SRC),
            // More than that, since cells of a large world come and go, and houses break.
            compacted: empty(d, "caster cluster indices", B::STORAGE | B::INDEX | B::COPY_SRC | B::COPY_DST, (c.kept.room + rows::roomy(Self::wants(c), 1 << 16, Self::most(c))) * 4),
            front: c.kept.room,
            valve: Valve::default(),
            made: 0,
            upload: vec![],
            walk: Default::default(),
            sieve: walk::Sieve::new(d, c.kept.room),
            bindings: RefCell::new(None),
            due: false,
            idle: 0,
        }
    }
    /// Indices that a cut may draw.
    fn room(&self, cap: usize, floors: usize) -> usize {
        (2 * cap + floors).min(self.compacted.size() as usize / 4 - self.front)
    }
    /// What all casters in reach want of that room, by the last cut read back.
    pub(super) fn fills(&self, read: &[u32], cap: usize, sizing: &Sizing) -> f32 {
        let room = self.room(cap, sizing.floors);
        // Room for every whole cut cannot fill, however small it is.
        if read.len() < FIELDS || room >= sizing.whole { 0. } else { read[ASKED] as f32 / (room as f32).max(1.) }
    }
    fn fits(&self, c: &Cuts) -> bool {
        self.status.size() == c.status.size() && self.placements.size() == c.placements.size() && self.commands.size() == c.commands.size() && self.feedback.size() == c.feedback.size() && self.front == c.kept.room && self.compacted.size() as usize / 4 - self.front >= Self::wants(c)
    }
    pub(super) fn bytes(&self) -> usize {
        [&self.status, &self.grants, &self.placements, &self.feedback, &self.commands, &self.compacted].map(|b| b.size() as usize).iter().sum::<usize>() + walk::Sieve::BYTES
    }
    pub(super) fn unbind(&mut self) {
        *self.bindings.get_mut() = None;
    }
    fn build_bindings(
        &self,
        cuts: &Cuts,
        d: &Device,
        uniform: &Buffer,
        indices: &Buffer,
        joints: Option<&Buffer>,
    ) -> ([BindGroup; 8], Option<Poses>) {
        let p = &cuts.pipelines;
        let front = self.front * 4;
        let poses = cuts
            .skinned_gpu
            .as_ref()
            .zip(joints)
            .map(|(s, joints)| s.bind(d, joints, [&cuts.nodes, &self.status, &cuts.floors]));
        let groups = [
            group(d, &p.foresee, &[buf(0, uniform), buf(2, &self.placements), buf(3, &cuts.addresses), buf(11, &cuts.floors), buf(12, &self.grants)]),
            self.sieve.bind(d, &p.sift, uniform, [&cuts.nodes, &cuts.blocks, &self.placements, &self.status, &self.grants, &cuts.floors]),
            group(d, &p.casters, &[buf(0, uniform), buf(1, &cuts.nodes), buf(2, &self.placements), buf(3, &cuts.addresses), buf(4, &self.status), buf(12, &self.grants), buf(14, &cuts.status)]),
            group(d, &p.judge, &[buf(1, &cuts.nodes), buf(4, &self.status)]),
            group(d, &p.rank, &[buf(0, uniform), buf(1, &cuts.nodes), buf(2, &self.placements), buf(3, &cuts.addresses), buf(4, &self.status), buf(9, &self.feedback), buf(11, &cuts.floors), buf(12, &self.grants)]),
            group(d, &p.allocate, &[buf(2, &self.placements), behind(7, &self.compacted, front), buf(8, &self.commands), buf(9, &self.feedback), buf(11, &cuts.floors), buf(12, &self.grants), buf(18, self.sieve.copies())]),
            group(d, &p.levels, &[buf(6, indices), behind(7, &self.compacted, front), buf(12, &self.grants)]),
            group(
                d,
                &p.compact,
                &[
                    buf(1, &cuts.nodes),
                    buf(3, &cuts.addresses),
                    buf(4, &self.status),
                    buf(6, indices),
                    behind(7, &self.compacted, front),
                    buf(9, &self.feedback),
                    buf(12, &self.grants),
                    buf(13, &cuts.sw_queue),
                ],
            ),
        ];
        (groups, poses)
    }
}

/// What the camera's cut depends on.
#[derive(Clone, Copy, Default)]
struct Look {
    camera: Mat4,
    /// The scales of both valves and the pages there are.
    detail: [u32; 3],
}
impl Look {
    /// A camera at rest is still off by a few last digits from frame to frame,
    /// as it is blended between two ticks that agree.
    fn same(&self, other: &Self) -> bool {
        self.detail == other.detail && (0..4).all(|k| {
            let (a, b) = (self.camera.col(k), other.camera.col(k));
            (a - b).abs().max_element() <= 4e-6 * a.abs().max_element()
        })
    }
}
/// When the kept cascades are drawn anew because the camera chose other
/// detail.
#[derive(Default)]
pub(super) struct Pace {
    /// That of the last frame.
    last: Look,
    /// And when the cascades were last told to follow it.
    drawn: Look,
    at: u64,
    turn: u64,
}
impl Pace {
    /// Frames between two turns while the choice keeps changing.
    const WAIT: u64 = 8;
    /// The turn that the shadows should be drawn at. It moves on once the
    /// picture rests, and now and then before that.
    fn next(&mut self, look: Look, frame: u64) -> Detail {
        let rests = std::mem::replace(&mut self.last, look).same(&look);
        if !look.same(&self.drawn) && (rests || frame >= self.at + Self::WAIT) {
            (self.drawn, self.at) = (look, frame);
            self.turn += 1;
        }
        Detail { turn: self.turn, rests }
    }
}

impl Cuts {
    /// Which cut the casters should be drawn from. `look` stands for the
    /// camera without its jitter.
    pub fn turn(&mut self, camera: Mat4) -> Detail {
        let unseen = self.casters.as_ref().map_or(1., |c| c.valve.scale);
        self.pace.next(Look { camera, detail: [self.scale().to_bits(), unseen.to_bits(), self.version as u32] }, self.frame)
    }
    /// Hand over all that is in reach of a shadow map, after `prepare`.
    pub fn cast(&mut self, d: &Device, q: &Queue, casts: &[Cast]) {
        let due = casts.iter().any(|c| c.drawn);
        if !due && self.casters.is_none() {
            return;
        }
        if self.casters.as_ref().is_none_or(|c| !c.fits(self)) {
            let valve = self.casters.take().map(|c| c.valve).unwrap_or_default();
            let made = Casters { valve, ..Casters::new(d, self) };
            self.kept.carry(d, q, &self.compacted, &made.compacted);
            self.casters = Some(made);
            self.bytes = self.weigh();
        }
        let places = self.places();
        let c = self.casters.as_mut().unwrap();
        c.idle = if casts.is_empty() { c.idle.saturating_add(1) } else { 0 };
        c.due = due;
        if !c.due {
            return;
        }
        c.made = self.frame;
        let room = c.room(self.cap, self.sizing.floors) as u32;
        // Sixteenths, above the flags. See `loose` in the shader.
        let flags = 1 | 16 | ((UNSEEN * c.valve.scale * 16.) as u32) << 8;
        let scale = self.valve.scale.to_bits();
        c.upload.clear();
        c.upload.extend(self.elements.iter().map(|e| Placement {
            row: [[0.; 4]; 3],
            control: [room, 0, 0, self.pixels.to_bits()],
            span: [e.nodes[0], e.nodes[1], e.capacity, scale],
        }));
        for cast in casts {
            let Some(p) = c.upload.get_mut(cast.job) else { continue };
            let t = cast.matrix.transpose();
            p.row = [t.x_axis, t.y_axis, t.z_axis].map(|v| v.to_array());
            p.control[1] = flags | u32::from(self.prototype || cast.wind) << 1 | u32::from(!cast.drawn) << 5;
            p.control[2] = stretch(cast.matrix).to_bits();
        }
        q.write_buffer(&c.placements, 0, bytemuck::cast_slice(&c.upload));
        c.walk.plan(c.upload.iter().zip(&self.elements).map(|(p, e)| ([p.span[0], p.span[1]], p.control[1] != 0, e.posed())), places);
        c.walk.write(q, &c.status, places);
    }
    /// Preallocate shadow-caster cut buffers and cached bind groups ahead of the
    /// first shadow-casting frame so `encode_casters` does zero lazy GPU setup.
    /// (All 12 `refinement.wgsl` compute pipelines, including `assess_casters`,
    /// are already compiled eagerly in `Cuts::new`.)
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn prewarm_casters(&mut self, d: &Device, q: &Queue, uniform: &Buffer, indices: &Buffer, joints: Option<&Buffer>) {
        if self.casters.as_ref().is_none_or(|c| !c.fits(self)) {
            let valve = self.casters.take().map(|c| c.valve).unwrap_or_default();
            let made = Casters { valve, ..Casters::new(d, self) };
            self.kept.carry(d, q, &self.compacted, &made.compacted);
            self.casters = Some(made);
            self.bytes = self.weigh();
        }
        if let Some(c) = &self.casters {
            let mut cached = c.bindings.borrow_mut();
            cached.get_or_insert_with(|| c.build_bindings(self, d, uniform, indices, joints));
        }
    }
    pub fn has_casters(&self) -> bool {
        self.casters.is_some()
    }
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn has_caster_bindings(&self) -> bool {
        self.casters.as_ref().is_some_and(|c| c.bindings.borrow().is_some())
    }
    /// Whether this frame draws a cascade from the cut.
    pub fn casts(&self) -> bool {
        self.casters.as_ref().is_some_and(|c| c.due)
    }
    /// Make the cut. The passes that draw it follow.
    pub fn encode_casters(&self, d: &Device, e: &mut w::CommandEncoder, uniform: &Buffer, indices: &Buffer, joints: Option<&Buffer>, time: Option<w::ComputePassTimestampWrites<'_>>) {
        self.unpack(d, e, indices);
        let Some(c) = &self.casters else { return };
        if !c.due {
            // The slowest cascade waits a few frames for its turn. After that
            // no cascade holds a shadow of these, and their pages may go.
            if c.idle > 8 {
                e.clear_buffer(&c.feedback, 0, None);
            }
            return;
        }
        let p = &self.pipelines;
        let mut cached = c.bindings.borrow_mut();
        let ([foresee, sift, assess, judge, rank, allocate, levels, compact], poses) =
            cached.get_or_insert_with(|| c.build_bindings(self, d, uniform, indices, joints));
        e.clear_buffer(&c.feedback, 0, None);
        c.sieve.clear(e, &c.status, self.places());
        let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor { label: Some("cut casters"), timestamp_writes: time });
        let poses = self.skinned_gpu.as_ref().zip(poses.as_ref());
        if let Some((s, poses)) = poses {
            s.pose_roots(&mut pass, poses, c.walk.posed(), self.elements.len());
        }
        let nodes = Ok(c.sieve.groups());
        for (program, bindings, groups) in [
            (&p.foresee, &*foresee, Err((self.foresight(), 1))),
            (&p.sift, sift, Err(c.walk.groups())),
            (&p.casters, assess, nodes),
            (&p.judge, judge, nodes),
            (&p.rank, rank, Err((self.elements.len() as u32, 1))),
            (&p.allocate, allocate, Err((1, 1))),
            (&p.levels, levels, Ok(c.sieve.copies())),
            (&p.compact, compact, nodes),
        ] {
            if let Some((s, poses)) = poses.filter(|_| std::ptr::eq(program, &p.casters)) {
                s.pose_walked(&mut pass, poses, c.sieve.groups());
            }
            pass.set_pipeline(program);
            pass.set_bind_group(0, bindings, &[]);
            match groups {
                Err((x, y)) => pass.dispatch_workgroups(x, y, 1),
                Ok(told) => pass.dispatch_workgroups_indirect(told, 0),
            }
        }
    }
    /// Draw casters of the cut, each a job and its row in `ids`.
    pub fn draw_casters(&self, p: &mut w::RenderPass<'_>, ids: &Buffer, casters: impl Iterator<Item = (usize, u32)>) {
        let Some(c) = &self.casters else { return };
        p.set_index_buffer(c.compacted.slice(..), w::IndexFormat::Uint32);
        for (job, instance) in casters {
            let at = u64::from(instance) * 4;
            p.set_vertex_buffer(0, ids.slice(at..at + 4));
            p.draw_indexed_indirect(&c.commands, (job * COMMAND) as u64);
        }
    }
    /// Triangles of the last cut that has been read back.
    pub fn caster_triangles(&self) -> usize {
        self.readback.lock().unwrap().casters.get(10).map_or(0, |&n| n as usize / 3)
    }
    pub(super) fn casters_report(&self) -> Value {
        let s = self.readback.lock().unwrap();
        let v = &s.casters;
        let Some(c) = self.casters.as_ref().filter(|_| v.len() == FIELDS) else { return Value::Null };
        json!({"turn":self.pace.turn,"drawn":c.due,"unseenScale":UNSEEN*c.valve.scale,"crowd":self.crowd[1],"triangles":v[10]/3,"substitutions":v[2],"invalidRanges":v[7],
            "projectedError":f32::from_bits(v[8]),"missingError":f32::from_bits(v[9]),"apexDraws":v[16],"shedDraws":v[17],
            "demand":v[18],"bufferBytes":c.bytes()})
    }
}
/// Add the pages that only the casters miss to the camera's own requests.
/// They come after every page that the camera misses.
pub(super) fn ask(camera: &mut [u32], casters: &[u32], pages: usize) {
    for (own, &other) in camera.iter_mut().zip(casters).skip(FIELDS).take(pages) {
        if *own <= SPARE && other > SPARE {
            *own = ((other & 0x7fff_ffff) >> 2).max(SPARE + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_output_stays_inside_the_limit_of_the_device() {
        assert_eq!(rows::roomy(70_000, 1 << 16, 1 << 20), 6 << 14);
        // A browser grants what the scene asks for, which is no round number.
        let most = 540_063_232 / 4;
        assert_eq!(rows::roomy(most, 1 << 16, most), most);
        assert_eq!(rows::roomy(most - 1, 1 << 16, most), most);
    }
    #[test]
    fn cascades_follow_the_camera_once_it_rests_and_seldom_before() {
        let mut p = Pace::default();
        // Every frame looks elsewhere.
        let at = |x: f32| Look { camera: Mat4::from_translation(Vec3::new(x, 700., 0.)), ..Default::default() };
        let turns = (1..=32u64).map(|frame| p.next(at(frame as f32 * 7.), frame).turn).collect::<Vec<_>>();
        assert_eq!(turns.last(), Some(&4), "{turns:?}");
        assert!(turns.windows(2).all(|t| t[1] - t[0] <= 1));
        // It stops: one more turn, with the final choice, and no other.
        // The last digit of its place wavers.
        let still = (33..=60u64).map(|frame| p.next(at(if frame % 3 == 0 { 500. } else { 500.00006 }), frame)).collect::<Vec<_>>();
        assert_eq!((still[0], still[1]), (Detail { turn: 4, rests: false }, Detail { turn: 5, rests: true }), "{still:?}");
        assert!(still[1..].iter().all(|t| *t == still[1]));
        // Creeping on is no rest for long.
        let creeping = (61..=400u64).map(|frame| p.next(at(500. + (frame - 60) as f32 * 1e-3), frame).turn).max();
        assert!(creeping > Some(8), "{creeping:?}");
    }
    #[test]
    fn missing_pages_of_casters_wait_behind_the_cameras() {
        let pages = 3;
        let mut camera = vec![0u32; FIELDS + 2 * pages];
        let mut casters = camera.clone();
        (camera[18], casters[18]) = (50, 90);
        camera[FIELDS] = 0.01f32.to_bits();
        casters[FIELDS] = 0x8000_0000 | 1e6f32.to_bits();
        casters[FIELDS + 1] = 0x8000_0000 | 1e6f32.to_bits();
        casters[FIELDS + pages + 2] = 1;
        ask(&mut camera, &casters, pages);
        // The camera's own request stands, and no page of a caster outranks it.
        assert_eq!(camera[FIELDS], 0.01f32.to_bits());
        assert!(for_camera(camera[FIELDS]) && !for_camera(camera[FIELDS + 1]) && camera[FIELDS + 1] > 0);
        assert!(!for_camera(u32::MAX >> 1 >> 2));
        // Nothing else of the camera's reading changes.
        assert_eq!((camera[18], &camera[FIELDS + 2..]), (50, &[0; 4][..]));
    }
    #[test]
    fn casters_that_crowd_the_pool_leave_the_cameras_limit_alone() {
        let (mut camera, mut casters) = (Valve::default(), Valve::default());
        for frame in 1..200 {
            // The casters bring pages in proportion to their detail.
            let own = 0.6;
            let all = own + 0.9 / casters.scale;
            camera.follow(0.5, own, frame, frame);
            casters.follow(0., all, frame, frame);
        }
        assert_eq!(camera.scale, 1.);
        assert!((2.2..3.).contains(&casters.scale), "{}", casters.scale);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn prewarm_casters_populates_buffers_and_bindings_idempotently() {
        let Some((d, q)) = crate::test_card::device() else { return };
        let group = art::refinement::Group {
            slot: 0,
            piece: 0,
            roots: 1,
            pixels: 1.,
            nodes: vec![art::refinement::Node {
                min: [-1.; 3],
                max: [1.; 3],
                error: 1.,
                geometry: [1, 0, 3],
                children: [0, 0],
            }],
            ..Default::default()
        };
        let mut jobs = Jobs::default();
        jobs.add(0, 1);
        let mut cuts = Cuts::new(&d, &[group], &jobs, &[], true, 1024, true)
            .unwrap()
            .unwrap();
        let uniform = empty(&d, "test uniform", B::UNIFORM | B::COPY_DST, std::mem::size_of::<crate::lighting::Frame>());
        let indices = empty(&d, "test indices", B::STORAGE | B::COPY_DST, 64);

        assert!(!cuts.has_casters());
        assert!(!cuts.has_caster_bindings());

        cuts.prewarm_casters(&d, &q, &uniform, &indices, None);
        assert!(cuts.has_casters());
        assert!(cuts.has_caster_bindings());
        let bytes_first = cuts.bytes;

        // Second prewarm is a no-op and preserves allocated buffers & cached bindings.
        cuts.prewarm_casters(&d, &q, &uniform, &indices, None);
        assert!(cuts.has_casters());
        assert!(cuts.has_caster_bindings());
        assert_eq!(cuts.bytes, bytes_first);
    }
}
