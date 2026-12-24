//! The cut that the sun's cascades draw. It is made on the frames that redraw
//! a cascade, before the camera's own cut, and shares its tables and its
//! commands: the shadow passes are done with those by the time the camera's
//! cut replaces them. Where the camera sees a surface the two cuts choose
//! alike, so no surface stands in the shadow of a coarser copy of itself.
//! The rest may be coarser, and gives way first when the page pool is full:
//! nothing here ever costs the camera's own cut any detail.
use super::*;

/// A clustered placement that casts into a cascade drawn this frame.
pub(crate) struct Cast {
    pub job: usize,
    /// Its row in the frame's instances.
    pub instance: u32,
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
    grants: Buffer,
    placements: Buffer,
    /// Laid out as the camera's. It stays as the last cut left it, since the
    /// cascades drawn then are still in use.
    pub(super) feedback: Buffer,
    /// The camera's output and a floor for every placement beside it, so that
    /// what the camera sees is whole whatever else casts.
    compacted: Buffer,
    pub(super) valve: Valve,
    /// The frame of the last cut.
    pub(super) made: u64,
    upload: Vec<Placement>,
    bindings: RefCell<Option<[BindGroup; 4]>>,
    /// Whether this frame draws a cascade from the cut.
    due: bool,
    /// Frames since anything clustered cast into a cascade.
    idle: u32,
}
impl Casters {
    /// Indices that the output should hold.
    fn wants(c: &Cuts) -> usize {
        (c.output + c.sizing.floors).min(c.limits.1 as usize / 4).max(c.output)
    }
    fn new(d: &Device, c: &Cuts) -> Self {
        let kept = B::STORAGE | B::COPY_DST | B::COPY_SRC;
        let like = |label, b: &Buffer, usage| empty(d, label, usage, b.size() as usize);
        Self {
            status: like("caster cut decisions", &c.status, kept),
            grants: like("caster output grants", &c.grants, kept),
            placements: like("caster transforms", &c.placements, B::STORAGE | B::COPY_DST),
            feedback: like("caster demand", &c.feedback, kept),
            // A little more, since cells of a large world come and go.
            compacted: empty(d, "caster cluster indices", B::STORAGE | B::INDEX | B::COPY_SRC, Self::wants(c).next_multiple_of(1 << 16) * 4),
            valve: Valve::default(),
            made: 0,
            upload: vec![],
            bindings: RefCell::new(None),
            due: false,
            idle: 0,
        }
    }
    fn fits(&self, c: &Cuts) -> bool {
        self.status.size() == c.status.size() && self.placements.size() == c.placements.size() && self.feedback.size() == c.feedback.size() && self.compacted.size() as usize / 4 >= Self::wants(c)
    }
    pub(super) fn bytes(&self) -> usize {
        [&self.status, &self.grants, &self.placements, &self.feedback, &self.compacted].map(|b| b.size() as usize).iter().sum()
    }
    pub(super) fn unbind(&mut self) {
        *self.bindings.get_mut() = None;
    }
}

/// When the kept cascades are drawn anew because the camera chose other
/// detail.
#[derive(Default)]
pub(super) struct Pace {
    /// What the camera's cut depended on last frame.
    last: u64,
    /// And when the cascades were last told to follow it.
    drawn: u64,
    at: u64,
    turn: u64,
}
impl Pace {
    /// Frames between two turns while the choice keeps changing.
    const WAIT: u64 = 8;
    /// The number of the turn that the cascades should be drawn at. It moves
    /// on once the picture rests, and now and then before that.
    fn next(&mut self, look: u64, frame: u64) -> u64 {
        let rests = std::mem::replace(&mut self.last, look) == look;
        if look != self.drawn && (rests || frame >= self.at + Self::WAIT) {
            (self.drawn, self.at) = (look, frame);
            self.turn += 1;
        }
        self.turn
    }
}

impl Cuts {
    /// Which cut the sun's casters should be drawn from. `look` stands for the
    /// camera without its jitter.
    pub fn turn(&mut self, look: impl std::hash::Hash) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        look.hash(&mut h);
        let unseen = self.casters.as_ref().map_or(1., |c| c.valve.scale);
        (self.scale().to_bits(), unseen.to_bits(), self.version).hash(&mut h);
        self.pace.next(h.finish(), self.frame)
    }
    /// Hand over what the cascades of this frame draw, after `prepare`.
    /// `casting` tells whether anything clustered is in reach of one at all.
    pub fn cast(&mut self, d: &Device, q: &Queue, casts: &[Cast], casting: bool) {
        if casts.is_empty() && self.casters.is_none() {
            return;
        }
        if self.casters.as_ref().is_none_or(|c| !c.fits(self)) {
            let valve = self.casters.take().map(|c| c.valve).unwrap_or_default();
            self.casters = Some(Casters { valve, ..Casters::new(d, self) });
            self.bytes = self.weigh();
        }
        let c = self.casters.as_mut().unwrap();
        c.idle = if casting { 0 } else { c.idle.saturating_add(1) };
        c.due = !casts.is_empty();
        if !c.due {
            return;
        }
        c.made = self.frame;
        let room = (self.cap + self.sizing.floors).min(c.compacted.size() as usize / 4) as u32;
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
            p.control[1] = flags | u32::from(self.prototype || cast.wind) << 1;
            p.control[2] = stretch(cast.matrix).to_bits();
        }
        q.write_buffer(&c.placements, 0, bytemuck::cast_slice(&c.upload));
    }
    pub fn has_casters(&self) -> bool {
        self.casters.is_some()
    }
    /// Whether this frame draws a cascade from the cut.
    pub fn casts(&self) -> bool {
        self.casters.as_ref().is_some_and(|c| c.due)
    }
    /// Make the cut. The passes that draw it follow.
    pub fn encode_casters(&self, d: &Device, e: &mut w::CommandEncoder, uniform: &Buffer, indices: &Buffer, time: Option<w::ComputePassTimestampWrites<'_>>) {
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
        let [assess, rank, allocate, compact] = cached.get_or_insert_with(|| {
            [
                group(d, &p.casters, &[buf(0, uniform), buf(1, &self.nodes), buf(2, &c.placements), buf(3, &self.addresses), buf(4, &c.status), buf(14, &self.status)]),
                group(d, &p.rank, &[buf(0, uniform), buf(1, &self.nodes), buf(2, &c.placements), buf(4, &c.status), buf(11, &self.floors), buf(12, &c.grants)]),
                group(d, &p.allocate, &[buf(2, &c.placements), buf(7, &c.compacted), buf(8, &self.commands), buf(9, &c.feedback), buf(11, &self.floors), buf(12, &c.grants)]),
                group(
                    d,
                    &p.compact,
                    &[
                        buf(1, &self.nodes),
                        buf(3, &self.addresses),
                        buf(4, &c.status),
                        buf(6, indices),
                        buf(7, &c.compacted),
                        buf(9, &c.feedback),
                        buf(12, &c.grants),
                        buf(13, &self.sw_queue),
                    ],
                ),
            ]
        });
        e.clear_buffer(&c.feedback, 0, None);
        let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor { label: Some("cut casters"), timestamp_writes: time });
        let groups = (self.nodes_end as u32).div_ceil(64);
        let nodes = (groups.min(65535), groups.div_ceil(65535));
        for (program, bindings, (x, y)) in [
            (&p.casters, assess, nodes),
            (&p.rank, rank, (self.elements.len() as u32, 1)),
            (&p.allocate, allocate, (1, 1)),
            (&p.compact, compact, nodes),
        ] {
            pass.set_pipeline(program);
            pass.set_bind_group(0, &*bindings, &[]);
            pass.dispatch_workgroups(x, y, 1);
        }
    }
    /// Draw casters of the cut, each a job and its row in `ids`.
    pub fn draw_casters(&self, p: &mut w::RenderPass<'_>, ids: &Buffer, casters: impl Iterator<Item = (usize, u32)>) {
        let Some(c) = &self.casters else { return };
        p.set_index_buffer(c.compacted.slice(..), w::IndexFormat::Uint32);
        for (job, instance) in casters {
            let at = u64::from(instance) * 4;
            p.set_vertex_buffer(0, ids.slice(at..at + 4));
            p.draw_indexed_indirect(&self.commands, (job * COMMAND) as u64);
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
        if *own == 0 && other != 0 {
            *own = ((other & 0x7fff_ffff) >> 2).max(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascades_follow_the_camera_once_it_rests_and_seldom_before() {
        let mut p = Pace::default();
        // Every frame looks elsewhere.
        let turns = (1..=32u64).map(|frame| p.next(frame * 7, frame)).collect::<Vec<_>>();
        assert_eq!(turns.last(), Some(&4), "{turns:?}");
        assert!(turns.windows(2).all(|t| t[1] - t[0] <= 1));
        // It stops: one more turn, with the final choice, and no other.
        let still = (33..=60u64).map(|frame| p.next(500, frame)).collect::<Vec<_>>();
        assert_eq!((still[0], still[1]), (4, 5), "{still:?}");
        assert!(still[1..].iter().all(|&t| t == 5));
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
}
