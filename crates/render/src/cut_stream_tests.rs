//! A placement whose roots and finer levels come as pages. It draws what is
//! there, asks for what is not, and what it draws is never out of place.
use super::tests::{gpu, read};
use super::*;
use art::refinement::{Apex, Node};
use art::{vec3, vec4};

const LEAVES: u32 = 32;
const ROOT: u32 = 33;
const FINE: u32 = 34;
const PAGES: usize = 35;
const LEVELS: usize = 2;
const SOURCE: usize = 4096;

/// One root over four leaves, a finer level in a page and the last one in the
/// foundation.
fn group() -> Group {
    group_from(300, 0.01)
}
/// The same with `count` indices in its root, which is `error` off.
fn group_from(count: u32, error: f32) -> Group {
    let whole = Node { min: [-1.; 3], max: [1.; 3], ..Default::default() };
    let root = Node { geometry: [ROOT, 0, count], children: [1, 4], error, ..whole };
    let leaves = (0..4).map(|i| Node { geometry: [LEAVES, i * 150, 150], ..whole });
    let apex = vec![Apex { page: FINE, first: 0, count: 240, error: 0.02, closed: 0 }, Apex { page: 0, first: 6, count: 30, error: 0.4, closed: 0 }];
    Group { nodes: std::iter::once(root).chain(leaves).collect(), roots: 1, pixels: 1., apex, ..Default::default() }
}
/// A page's words at `at`: the vertex group of each run of triangles, last
/// first, then a word for every triangle.
fn page(d: &mut [u32], at: usize, triangles: u32, group: u32) -> u32 {
    let runs = triangles.div_ceil(256) as usize;
    for (k, word) in d[at..at + runs].iter_mut().rev().enumerate() {
        *word = group + k as u32;
    }
    for t in 0..triangles as usize {
        let c = (t as u32 * 3) % 768;
        d[at + runs + t] = c | (c + 1) << 10 | (c + 2) << 20;
    }
    (at + runs) as u32
}

struct Rig {
    d: Device,
    q: Queue,
    cuts: Cuts,
    jobs: Jobs,
    source: Buffer,
}
struct Look {
    mode: u32,
    /// Where the drawn indices start, behind those that stand unpacked.
    first: u32,
    drawn: Vec<u32>,
    feedback: Vec<u32>,
}
impl Look {
    fn asked(&self, page: u32) -> u32 {
        self.feedback[FIELDS + page as usize]
    }
    fn held(&self, page: u32) -> bool {
        self.feedback[FIELDS + PAGES + LEVELS + page as usize] != 0
    }
}
impl Rig {
    fn new() -> Option<Self> {
        Self::of(group())
    }
    fn of(group: Group) -> Option<Self> {
        let (d, q) = gpu()?;
        let mut jobs = Jobs::default();
        let index = jobs.add(0, 0);
        jobs.submit(index, 0, Mat4::IDENTITY);
        let cuts = Cuts::new(&d, &[group], &jobs, &[], false, 6000, false).unwrap().unwrap();
        let mut words = (0..SOURCE as u32).collect::<Vec<_>>();
        page(&mut words, 1000, 200, 7);
        page(&mut words, 2000, 100, 8);
        page(&mut words, 3000, 80, 9);
        let source = upload(&d, "source", B::STORAGE, &words);
        Some(Self { d, q, cuts, jobs, source })
    }
    fn load(&mut self, id: u32) {
        let (at, n) = [(1001, 200), (2001, 100), (3001, 80)][(id - LEAVES) as usize];
        self.cuts.install(&self.q, id, at, n);
    }
    /// The picture is 1000 pixels wide for a metre at a metre away.
    fn look(&mut self, away: f32, again: bool) -> Look {
        self.look_at([0., away], again)
    }
    /// The same with the model this far to the side and away.
    fn look_at(&mut self, [side, away]: [f32; 2], again: bool) -> Look {
        self.jobs.reset();
        self.jobs.submit(0, 0, Mat4::from_translation(vec3(side, 0., -away)));
        self.cuts.prepare(&self.q, &self.jobs, -1., false, 1.);
        let frame = crate::lighting::Frame {
            clip: Mat4::perspective_infinite_reverse_rh(90f32.to_radians(), 1., 0.07),
            screen: vec4(2000., 2000., 0., 0.),
            lens: vec4(1000., 0., 0., 0.),
            ..Default::default()
        };
        let uniform = upload(&self.d, "frame", B::UNIFORM, &[frame]);
        let tiles = |n: u32| {
            let t = self.d.create_texture(&w::TextureDescriptor {
                label: Some("nothing in front"),
                size: w::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: w::TextureFormat::R32Float,
                usage: w::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            t.create_view(&Default::default())
        };
        let (near, wide) = (tiles(250), tiles(32));
        self.cuts.unbind();
        for second in [false, true].into_iter().filter(|s| again || !s) {
            let mut e = self.d.create_command_encoder(&Default::default());
            self.cuts.unpack(&self.d, &mut e, &self.source);
            self.cuts.clear(&mut e, second);
            let mut pass = e.begin_compute_pass(&Default::default());
            self.cuts.encode(&self.d, &mut pass, &uniform, (&near, &wide), &self.source, None, second, 0);
            drop(pass);
            self.q.submit([e.finish()]);
        }
        let (indices, commands) = self.cuts.latest();
        let count = read::<[u32; 5]>(&self.d, &self.q, commands)[0];
        let compacted = read::<u32>(&self.d, &self.q, indices);
        let mode = read::<[u32; 8]>(&self.d, &self.q, &self.cuts.grants)[0][3];
        Look { mode, first: count[2], drawn: compacted[count[2] as usize..][..count[0] as usize].to_vec(), feedback: read(&self.d, &self.q, &self.cuts.feedback) }
    }
}
/// What `page` drew: the corners of `n` triangles in the group.
fn corners(group: u32, n: u32) -> Vec<u32> {
    (0..n * 3).map(|k| group << 10 | k % 768).collect()
}
const MISSING: u32 = 0x8000_0000;

#[test]
fn what_is_there_stands_in_for_what_is_still_to_come() {
    let Some(mut r) = Rig::new() else { return };
    for again in [false, true] {
        for p in [LEAVES, ROOT, FINE] {
            r.cuts.evict(&r.q, p);
        }
        // Near by, all of it is missing. The last level is always there.
        let l = r.look(4., again);
        assert_eq!(l.drawn, (6..36).collect::<Vec<_>>());
        assert!(l.asked(ROOT) >= MISSING, "the roots come first");
        assert_eq!((l.asked(FINE), l.feedback[7]), (SPARE, 0));
        // The finer level is closer to what is wanted.
        r.load(FINE);
        let l = r.look(4., again);
        assert_eq!(l.drawn, corners(9, 80));
        assert!(l.asked(ROOT) >= MISSING && l.held(FINE) && l.feedback[7] == 0);
        // With its root there, and then the leaves, the cut is drawn.
        r.load(ROOT);
        let l = r.look(4., again);
        assert_eq!(l.drawn, corners(8, 100));
        assert!(l.held(ROOT) && !l.held(FINE) && l.asked(LEAVES) >= MISSING);
        r.load(LEAVES);
        let l = r.look(4., again);
        assert_eq!(l.drawn, corners(7, 200));
        // The leaves need no root. It is the first to go if room is short.
        assert!(l.held(LEAVES) && !l.held(ROOT) && l.feedback[7] == 0);
        r.cuts.evict(&r.q, ROOT);
        let l = r.look(4., again);
        assert_eq!(l.drawn, corners(7, 200));
        assert_eq!(l.asked(ROOT), SPARE, "handy, if there is room");
    }
}

#[test]
fn a_level_that_is_not_there_leaves_the_finer_picture_as_it_is() {
    let Some(mut r) = Rig::new() else { return };
    r.load(ROOT);
    r.load(LEAVES);
    // Far enough for the finer level, which is on its way: the cut stays.
    let l = r.look(30., true);
    assert_eq!((&l.drawn, l.mode & (APEX | SHED)), (&corners(8, 100), 0));
    assert!((SPARE + 1..MISSING).contains(&l.asked(FINE)), "nothing is missing in the picture");
    assert!(l.held(ROOT));
    r.load(FINE);
    let l = r.look(30., true);
    assert_eq!((&l.drawn, l.mode & APEX), (&corners(9, 80), APEX));
    assert!(l.held(FINE) && !l.held(ROOT) && !l.held(LEAVES));
    // Shortly before the roots are due they are held, or asked for.
    let l = r.look(24., true);
    assert_eq!((&l.drawn, l.held(ROOT)), (&corners(9, 80), true));
    r.cuts.evict(&r.q, ROOT);
    let l = r.look(24., true);
    assert_eq!(l.drawn, corners(9, 80));
    assert!((SPARE + 1..MISSING).contains(&l.asked(ROOT)));
    // Out of sight nothing is due, and what would be handy is asked for.
    let l = r.look(-30., true);
    assert_eq!((l.drawn.len(), l.asked(ROOT)), (0, SPARE));
}

#[test]
fn a_level_that_is_exact_enough_shows_while_the_cut_waits_for_pages() {
    // The root is far coarser than the finer level, and smaller.
    let Some(mut r) = Rig::of(group_from(150, 0.1)) else { return };
    // In the middle of the picture, where the level is clear before the walk, and across its
    // edge, where a cut may be smaller.
    for (again, at) in [(false, [0., 30.]), (true, [0., 30.]), (false, [45., 45.]), (true, [45., 45.])] {
        for p in [LEAVES, ROOT, FINE] {
            r.cuts.evict(&r.q, p);
        }
        r.load(ROOT);
        let l = r.look_at(at, again);
        assert_eq!(l.drawn, corners(8, 50));
        assert!(l.asked(LEAVES) >= MISSING);
        r.load(FINE);
        let l = r.look_at(at, again);
        assert_eq!(l.drawn, corners(9, 80));
        assert!(l.held(FINE) && !l.held(ROOT) && l.feedback[7] == 0);
        // Whether the cut is smaller shows once the leaves are there. Nothing
        // has to leave for that.
        assert_eq!(l.asked(LEAVES), if at[0] == 0. { 0 } else { SPARE });
        r.load(LEAVES);
        let l = r.look_at(at, again);
        assert_eq!(l.drawn, corners(9, 80));
        assert!(l.held(FINE) && !l.held(LEAVES));
        // From close by the level is too coarse as well.
        r.cuts.evict(&r.q, LEAVES);
        let l = r.look(4., again);
        assert_eq!(l.drawn, corners(8, 50));
        assert!(l.asked(LEAVES) >= MISSING);
    }
}

/// The ranges that the path tracer takes of the placement: page, first index
/// and count, as `Rig::load` put them.
fn traced(r: &Rig, away: f32) -> Vec<[u32; 3]> {
    use crate::render::path_tracer::scene;
    let eye = scene::Eye { at: art::Vec3::ZERO, px: 1000., near: 0.05, coarser: 1., limit: None };
    let mut out = vec![];
    scene::cut(&r.cuts, &[group()], 0, Mat4::from_translation(vec3(0., 0., -away)), eye, |first, count, page| {
        // The shader counts words from where `Rig::load` put the first triangle.
        let id = match page {
            0 => 0,
            _ => LEAVES + [1001, 2001, 3001].iter().position(|&at| at == page - 1).unwrap() as u32,
        };
        out.push([id, first, count]);
    });
    out
}
#[test]
fn a_traced_model_whose_roots_are_not_there_shows_its_finest_level_that_is() {
    let Some(mut r) = Rig::new() else { return };
    assert_eq!(traced(&r, 30.), [[0, 6, 30]]);
    r.load(FINE);
    assert_eq!(traced(&r, 30.), [[FINE, 0, 240]]);
    // Close by the leaves are due, and they need no root.
    assert_eq!(traced(&r, 4.), [[FINE, 0, 240]]);
    r.load(LEAVES);
    assert_eq!(traced(&r, 4.), [0, 1, 2, 3].map(|i| [LEAVES, i * 150, 150]));
    assert_eq!(traced(&r, 30.), [[FINE, 0, 240]]);
    r.load(ROOT);
    assert_eq!(traced(&r, 30.), [[ROOT, 0, 300]]);
}

/// A level that is drawn again and again stands unpacked before long, for as long
/// as its page stays where it is. Nothing of it shows in the picture.
#[test]
fn a_level_stands_unpacked_while_its_page_stays() {
    let Some(mut r) = Rig::new() else { return };
    [LEAVES, ROOT, FINE].into_iter().for_each(|p| r.load(p));
    // Far enough for the finer level, and farther still for the last.
    let (fine, last) = (30., 1000.);
    let front = r.cuts.kept.room as u32;
    assert_eq!(front, 320);
    let mut frame = 0;
    // What the card says once a frame is over, as `schedule` reads it back.
    let mut tell = |r: &Rig, look: &Look| {
        frame += 1;
        let marks = &look.feedback[FIELDS + PAGES + LEVELS..];
        let mut told = r.cuts.readback.lock().unwrap();
        told.frame = frame;
        told.needed.resize(marks.len(), 0);
        told.needed.iter_mut().zip(marks).filter(|(_, m)| **m != 0).for_each(|(n, _)| *n = frame);
    };
    let stands = |l: &Look| l.mode & KEPT != 0 && l.first < front;
    for (away, wanted) in [(fine, corners(9, 80)), (last, (6..36).collect())] {
        let first = r.look(away, false);
        assert!(!stands(&first) && first.first >= front && first.drawn == wanted, "{:?}", first.mode);
        tell(&r, &first);
        for again in [false, true] {
            let next = r.look(away, again);
            assert!(stands(&next) && next.drawn == wanted, "{:?}", next.mode);
            // Its page is still asked for, as the vertices lie there.
            assert_eq!(next.held(FINE), away == fine);
            tell(&r, &next);
        }
    }
    assert_eq!(r.cuts.kept.held(), (2, 270));
    // The indices of a second run lie elsewhere, and so do its levels.
    r.cuts.keep_first(&r.d, &r.q, true);
    let apart = r.look(fine, true);
    assert!(stands(&apart) && apart.drawn == corners(9, 80));
    r.cuts.keep_first(&r.d, &r.q, false);
    // The page goes and comes back elsewhere.
    r.cuts.evict(&r.q, FINE);
    assert_eq!(r.cuts.kept.held(), (1, 30));
    let mut words = (0..SOURCE as u32).collect::<Vec<_>>();
    page(&mut words, 2500, 80, 11);
    r.source = upload(&r.d, "source", B::STORAGE, &words);
    r.cuts.install(&r.q, FINE, 2501, 80);
    // It is unpacked anew before anything draws it.
    let moved = r.look(fine, true);
    assert!(stands(&moved) && moved.drawn == corners(11, 80));
}
/// The levels that nobody has drawn for the longest time make room for others.
#[test]
fn what_nobody_draws_makes_room() {
    let Some((d, q)) = gpu() else { return };
    let level = |count, k: u32| Apex { page: 0, first: k * 100, count, error: 0.1 * (k + 1) as f32, closed: 0 };
    let groups = [Group { apex: vec![level(90, 0), level(60, 1), level(30, 2)], ..group() }];
    let module = shader(&d, "levels", include_str!("shaders/refinement.wgsl"), false);
    let mut k = super::kept::Kept::new(&d, &module, &groups, &BTreeSet::from([0]), PAGES, 128);
    let addresses = empty(&d, "addresses", B::STORAGE | B::COPY_DST | B::COPY_SRC, (PAGES + k.len()) * 8);
    assert_eq!((k.room, k.len(), k.entry(0)), (128, 3, PAGES as u32));
    let source = upload(&d, "source", B::STORAGE, &(0..400u32).collect::<Vec<_>>());
    let out = tables::output(&d, 128);
    let turn = |k: &mut super::kept::Kept, marks: [u64; 3], seen: u64| {
        let needed = [vec![0; PAGES], marks.to_vec()].concat();
        k.follow(&q, &addresses, &[[0, 1]; PAGES], &needed, seen);
        let mut e = d.create_command_encoder(&Default::default());
        k.unpack(&d, &mut e, &source, &[&out]);
        q.submit([e.finish()]);
        let (at, words) = (read::<[u32; 2]>(&d, &q, &addresses), read::<u32>(&d, &q, &out));
        [90, 60, 30].iter().enumerate().map(|(i, &n)| {
            let [first, there] = at[PAGES + i];
            if there == 1 {
                assert_eq!(words[first as usize..][..n], (0..n as u32).map(|j| i as u32 * 100 + j).collect::<Vec<_>>());
            }
            there == 1
        }).collect::<Vec<_>>()
    };
    // The first two do not fit together. The small one goes beside either.
    assert_eq!(turn(&mut k, [1, 1, 0], 1), [true, false, false]);
    assert_eq!(turn(&mut k, [1, 50, 50], 50), [true, false, true]);
    assert_eq!(turn(&mut k, [1, 100, 100], 100), [false, true, true]);
    // Nothing else wants the room, so it stays.
    assert_eq!(turn(&mut k, [1, 100, 100], 1000), [false, true, true]);
    assert_eq!(turn(&mut k, [1000, 1000, 100], 1000), [false, true, false]);
}
