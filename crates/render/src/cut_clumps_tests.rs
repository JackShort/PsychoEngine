//! Of a level only the clumps in sight are drawn, and none in sight is missing.
use super::super::tables::tests::{gpu, read};
use super::*;
use art::refinement::{Apex, Node};
use art::{Vec4, vec3, vec4};

const LEVEL: u32 = 2;
const ROOT: u32 = 1;
/// Where the level's words start, and the vertex group of its first run.
const AT: usize = 1000;
const SIDE: usize = 6;

/// Vertices of small triangles, `n` to a cell of a grid of cells that lies across
/// the view, and a joint for each cell.
fn field(n: usize, joints: impl Fn(usize) -> u16) -> (Vec<ModelVertex>, Vec<u32>) {
    let mut vertices = vec![];
    for cell in 0..SIDE * SIDE {
        let (x, y) = ((cell % SIDE) as f32 / SIDE as f32 * 2. - 1., (cell / SIDE) as f32 / SIDE as f32 * 2. - 1.);
        for t in 0..n {
            for (dx, dy) in [(0.02, 0.02), (0.3, 0.02), (0.02, 0.3)] {
                let mut v = ModelVertex::new(vec3(x + dx * (t + 1) as f32 / n as f32, y + dy, 0.), Vec3::Z, Default::default());
                (v.joints[0], v.weights) = (joints(cell), [255, 0, 0, 0]);
                vertices.push(v);
            }
        }
    }
    let indices = (0..vertices.len() as u32).collect();
    (vertices, indices)
}

#[test]
fn a_level_comes_apart_where_another_joint_begins() {
    // Three cells of 100 triangles to a joint.
    let (vertices, indices) = field(100, |cell| (cell / 3) as u16);
    let c = clumps(&vertices, &indices, true, 0);
    assert_eq!(c.len(), 12 * 3);
    let mut next = 0;
    for (k, c) in c.iter().enumerate() {
        assert_eq!((c.first(), c.count(), c.joint()), (next, [128, 128, 44][k % 3], (k / 3) as u32));
        for &i in &indices[c.first() * 3..(c.first() + c.count()) * 3] {
            let p = Vec3::from(vertices[i as usize].pos);
            assert!((p - Vec3::from(c.mid)).abs().cmple(Vec3::from(c.half) + 1e-6).all());
        }
        next += c.count();
    }
    // Without joints only the count matters.
    let c = clumps(&vertices, &indices, false, 0);
    assert_eq!((c.len(), c[0].joint()), (3600usize.div_ceil(128), RIGID));
    // Several joints on one triangle bend it.
    let (mut vertices, indices) = field(100, |_| 0);
    vertices[4].joints[0] = 1;
    vertices[700].weights = [200, 55, 0, 0];
    let c = clumps(&vertices, &indices, true, 0);
    assert_eq!(c.iter().filter(|c| c.joint() == LOOSE).map(|c| (c.first(), c.count())).collect::<Vec<_>>(), [(1, 1), (233, 1)]);
    // One joint after another is not worth it.
    let (vertices, indices) = field(1, |cell| cell as u16);
    assert!(clumps(&vertices, &indices, true, 0).is_empty());
}

struct Rig {
    d: Device,
    q: Queue,
    cuts: Cuts,
    source: Buffer,
    vertices: Vec<ModelVertex>,
    indices: Vec<u32>,
    /// A placement each, by where it stands.
    places: Vec<Mat4>,
    joints: Option<Vec<Mat4>>,
    closed: u32,
}
struct Seen {
    /// Per placement the triangles of the first draw and of the late one.
    drawn: Vec<[Vec<u32>; 2]>,
    modes: Vec<u32>,
    feedback: Vec<u32>,
}
impl Rig {
    fn new(places: Vec<Mat4>, joints: Option<Vec<Mat4>>) -> Option<Self> {
        Self::of(places, joints, LEVEL, 0)
    }
    /// The same with the level in this page and `closed` for its triangles.
    fn of(places: Vec<Mat4>, joints: Option<Vec<Mat4>>, page: u32, closed: u32) -> Option<Self> {
        let (d, q) = gpu()?;
        let (vertices, indices) = field(64, |cell| cell as u16);
        let count = indices.len() as u32;
        let whole = Node { min: [-1., -1., 0.], max: [1.4, 1.4, 0.], ..Default::default() };
        let root = Node { geometry: [ROOT, 0, count], error: 9., ..whole };
        // Behind the words of the page lie the plain indices of the foundation.
        let runs = (count as usize / 3).div_ceil(256);
        let plain = AT + count as usize / 3;
        let first = if page == 0 { plain as u32 } else { 0 };
        let apex = vec![Apex { page, first, count, error: 1e-6, closed }, Apex { page: 0, first: 6, count: 30, error: 50., closed: 0 }];
        let bones = if joints.is_some() { vec![(0..(SIDE * SIDE) as u16).map(|j| art::refinement::Bone(j, whole.min, whole.max)).collect()] } else { vec![] };
        let group = Group { nodes: vec![root], roots: 1, pixels: 1., apex, bones, ..Default::default() };
        let mut jobs = Jobs::default();
        places.iter().for_each(|_| {
            jobs.add(0, 0);
        });
        let mut cuts = Cuts::new(&d, &[group], &jobs, &[], false, 1 << 20, true).unwrap().unwrap();
        let mut words = (0..(plain as u32 + count)).collect::<Vec<_>>();
        // The corner tells which triangle it is of.
        (0..runs).for_each(|k| words[AT - 1 - k] = k as u32);
        (0..count / 3).for_each(|t| words[AT + t as usize] = (t % 256) * 3 | ((t % 256) * 3 + 1) << 10 | ((t % 256) * 3 + 2) << 20);
        (0..count).for_each(|i| words[plain + i as usize] = (i / 768) << 10 | i % 768);
        let source = upload(&d, "source", B::STORAGE, &words);
        if page == 0 {
            let mut all = vec![0; plain];
            all.extend(&indices);
            cuts.found_clumps(&d, &q, &vertices, &all);
        } else {
            cuts.tell_clumps(&d, &q, page, &vertices, &indices);
            cuts.install(&q, page, AT as u32, count / 3);
        }
        cuts.install(&q, ROOT, 0, count / 3);
        // The room for clumps comes with the first frame.
        cuts.keep_first(&d, &q, true);
        Some(Self { d, q, cuts, source, vertices, indices, places, joints, closed })
    }
    fn tiles(&self, n: u32, depth: &dyn Fn(f32, f32) -> f32) -> w::TextureView {
        let t = self.d.create_texture(&w::TextureDescriptor {
            label: Some("depth in front"),
            size: w::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::R32Float,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let texels = (0..n * n).map(|i| depth(((i % n) as f32 + 0.5) / n as f32, ((i / n) as f32 + 0.5) / n as f32)).collect::<Vec<_>>();
        self.q.write_texture(t.as_image_copy(), bytemuck::cast_slice(&texels), w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 4), rows_per_image: None }, t.size());
        t.create_view(&Default::default())
    }
    fn clip() -> Mat4 {
        Mat4::perspective_infinite_reverse_rh(90f32.to_radians(), 1., 0.07)
    }
    /// Draw a frame. `before` and `now` are the depth of the last frame and of the
    /// first draws of this one, by where on the screen.
    fn look(&mut self, cut: bool, before: &dyn Fn(f32, f32) -> f32, now: &dyn Fn(f32, f32) -> f32) -> Seen {
        let mut jobs = Jobs::default();
        let skinned = self.joints.is_some();
        for (k, m) in self.places.iter().enumerate() {
            jobs.add(0, 0);
            let style = Style { master: 1, deferred: true, ..Default::default() };
            jobs.submit_cluster(k, k, *m, style, u32::from(skinned), false, false);
        }
        // As the picture before this one.
        self.cuts.by_clumps(true);
        self.cuts.prepare(&self.q, &jobs, -1., false, 1.);
        self.cuts.keep_first(&self.d, &self.q, true);
        let mut frame = crate::lighting::Frame {
            clip: Self::clip(),
            previous: Self::clip(),
            screen: vec4(2048., 2048., 0., 0.),
            lens: vec4(1000., 0., 0., 0.),
            ..Default::default()
        };
        frame.settings[1] = u32::from(cut);
        let uniform = upload(&self.d, "frame", B::UNIFORM, &[frame]);
        let joints = self.joints.as_ref().map(|j| upload(&self.d, "joints", B::STORAGE, &j.iter().flat_map(|m| [*m, *m]).collect::<Vec<_>>()));
        self.cuts.unbind();
        self.cuts.by_clumps(true);
        for (second, depth) in [(false, before), (true, now)] {
            let (near, wide) = (self.tiles(256, depth), self.tiles(32, depth));
            self.cuts.unbind();
            let mut e = self.d.create_command_encoder(&Default::default());
            self.cuts.unpack(&self.d, &mut e, &self.source);
            self.cuts.clear(&mut e, second);
            let mut pass = e.begin_compute_pass(&Default::default());
            self.cuts.encode(&self.d, &mut pass, &uniform, (&near, &wide), &self.source, joints.as_ref(), second, 0);
            drop(pass);
            self.q.submit([e.finish()]);
        }
        let commands = read::<[u32; 5]>(&self.d, &self.q, &self.cuts.commands);
        let compacted = read::<u32>(&self.d, &self.q, &self.cuts.compacted);
        let n = self.places.len();
        let of = |c: [u32; 5]| {
            let own = &compacted[c[2] as usize..][..c[0] as usize];
            own.chunks_exact(3)
                .map(|t| {
                    let first = (t[0] >> 10) * 256 + (t[0] & 1023) / 3;
                    assert_eq!([t[1], t[2]], [t[0] + 1, t[0] + 2]);
                    first
                })
                .collect::<Vec<_>>()
        };
        Seen {
            drawn: (0..n).map(|k| [of(commands[k]), of(commands[n + k])]).collect(),
            modes: read::<[u32; 8]>(&self.d, &self.q, &self.cuts.grants).iter().map(|g| g[3]).collect(),
            feedback: read(&self.d, &self.q, &self.cuts.feedback),
        }
    }
    /// The triangles of the clumps for which `ask` holds, given the place of each
    /// corner of their boxes on the screen, across and down, and its depth.
    fn wanted(&self, place: usize, ask: impl Fn(&[Vec3]) -> bool) -> Vec<u32> {
        let mut out = vec![];
        for c in clumps(&self.vertices, &self.indices, self.joints.is_some(), self.closed) {
            let m = self.places[place] * self.joints.as_ref().map_or(Mat4::IDENTITY, |j| j[c.joint() as usize]);
            if self.joints.as_ref().is_some_and(|j| j[c.joint() as usize].x_axis == Vec4::ZERO) {
                continue;
            }
            let corners = (0..8)
                .map(|k| {
                    let side = Vec3::from_array([1, 2, 4].map(|b| if k & b == 0 { -1. } else { 1. }));
                    let p = Self::clip() * m * (Vec3::from(c.mid) + side * Vec3::from(c.half)).extend(1.);
                    vec3(p.x / p.w * 0.5 + 0.5, 0.5 - p.y / p.w * 0.5, p.z / p.w)
                })
                .collect::<Vec<_>>();
            if ask(&corners) {
                out.extend(c.first() as u32..(c.first() + c.count()) as u32);
            }
        }
        out
    }
}
/// Compare, and tell runs of numbers when they differ.
#[track_caller]
fn same(a: &[u32], b: &[u32]) {
    let runs = |v: &[u32]| {
        let mut out: Vec<[u32; 2]> = vec![];
        for &t in v {
            match out.last_mut().filter(|r| r[1] == t) {
                Some(r) => r[1] += 1,
                None => out.push([t, t + 1]),
            }
        }
        out
    };
    assert_eq!(runs(a), runs(b));
}
fn away(x: f32, z: f32) -> Mat4 {
    Mat4::from_translation(vec3(x, 0., -z))
}
const NOTHING: &dyn Fn(f32, f32) -> f32 = &|_, _| 0.;

#[test]
fn only_what_the_view_holds_is_drawn() {
    // One in the middle, one that the edge cuts in two, one outside.
    let Some(mut r) = Rig::new(vec![away(0., 4.), away(4., 4.), away(40., 4.)], None) else { return };
    let seen = r.look(false, NOTHING, NOTHING);
    let inside = |c: &[Vec3]| c.iter().any(|p| p.x < 1.0001);
    same(&seen.drawn[0][0], &r.wanted(0, |_| true));
    let half = r.wanted(1, inside);
    assert!(half.len() > 64 && half.len() < 64 * SIDE * SIDE - 64);
    same(&seen.drawn[1][0], &half);
    assert!(seen.drawn.iter().all(|d| d[1].is_empty()));
    assert!(seen.drawn[2].iter().all(Vec::is_empty));
    assert!(seen.modes[0] & APEX != 0 && seen.modes[0] & 0x100000 != 0);
    let all = (seen.drawn[0][0].len() + seen.drawn[1][0].len()) as u32 * 3;
    assert_eq!((seen.feedback[CLUMPED], seen.feedback[CLUMPED + 1], seen.feedback[7]), (all, all, 0));
    // The shared output has nothing of them.
    assert_eq!(seen.feedback[ASKED], 0);
}

#[test]
fn what_stood_behind_the_last_depth_comes_late_or_not_at_all() {
    let Some(mut r) = Rig::new(vec![away(0., 4.), away(1.5, 5.)], None) else { return };
    // Something near stands left of a line down the screen.
    let wall = |until: f32| move |x: f32, _: f32| if x < until { 0.07 / 2. } else { 0. };
    let (before, now) = (wall(0.55), wall(0.45));
    let mut some = false;
    for cut in [false, true] {
        let seen = r.look(cut, &before, &now);
        for (k, drawn) in seen.drawn.iter().enumerate() {
            let all = r.wanted(k, |c| c.iter().any(|p| p.x < 1.));
            // Tiles are 1/256 wide, and a box touches more of them than it covers.
            let clear = |until: f32| r.wanted(k, |c| c.iter().any(|p| p.x > until - 0.002));
            let surely_hidden = |until: f32| r.wanted(k, |c| c.iter().all(|p| p.x < until - 0.02));
            let [first, late] = drawn;
            if cut {
                same(first, &all);
                assert!(late.is_empty(), "after a cut the last depth says nothing");
                continue;
            }
            same(&first.iter().copied().filter(|t| surely_hidden(0.55).contains(t)).collect::<Vec<_>>(), &[]);
            assert!(clear(0.55).iter().all(|t| first.contains(t)));
            // Every one in sight now is drawn once, in order.
            assert!(clear(0.45).iter().all(|t| first.contains(t) != late.contains(t)));
            assert!(surely_hidden(0.45).iter().all(|t| !late.contains(t)));
            assert!(first.is_sorted() && late.is_sorted());
            some |= !late.is_empty();
        }
        let sum = |k: usize| seen.drawn.iter().map(|d| d[k].len() as u32 * 3).sum::<u32>();
        assert_eq!(seen.feedback[CLUMPED + 1], sum(0) + sum(1));
    }
    assert!(some, "something came late");
}

#[test]
fn clumps_move_with_their_joints_and_go_with_them() {
    let mut joints = vec![Mat4::IDENTITY; SIDE * SIDE];
    // One fell out of view, one is gone, one stands beside the others.
    joints[3] = Mat4::from_translation(vec3(0., -90., 0.));
    joints[8] = Mat4::from_scale(Vec3::ZERO);
    joints[20] = Mat4::from_translation(vec3(-3., 0., 1.));
    let Some(mut r) = Rig::new(vec![away(0., 5.)], Some(joints)) else { return };
    let seen = r.look(false, NOTHING, NOTHING);
    let wanted = r.wanted(0, |c| c.iter().any(|p| p.y < 1.));
    assert_eq!(wanted.len(), 64 * (SIDE * SIDE - 2));
    same(&seen.drawn[0][0], &wanted);
    assert!(seen.drawn[0][1].is_empty());
}

#[test]
fn what_finds_no_room_draws_its_floor() {
    let places = (0..40).map(|k| away(k as f32 * 0.01, 4. + k as f32 * 0.1)).collect::<Vec<_>>();
    let Some(mut r) = Rig::new(places, None) else { return };
    r.look(false, NOTHING, NOTHING);
    let whole = (64 * SIDE * SIDE * 3) as u32;
    // Room for three and a half of them in all.
    let c = r.cuts.clumps.as_mut().unwrap();
    let rows = r.cuts.elements.len();
    assert!(c.whole());
    let share = [r.cuts.kept.room + r.cuts.output, r.cuts.output, whole as usize * 5 / 2, whole as usize * 7 / 2].map(|n| n as u32);
    r.q.write_buffer(&c.lines, ((rows + 2) * 16) as u64, bytemuck::cast_slice(&share));
    let seen = r.look(false, NOTHING, NOTHING);
    let all = (0..whole / 3).collect::<Vec<_>>();
    let floor = (2..12).collect::<Vec<_>>();
    for (k, drawn) in seen.drawn.iter().enumerate() {
        same(&drawn[0], if k < 2 { &all } else { &floor });
        assert!(drawn[1].is_empty());
    }
    assert_eq!(seen.feedback[CLUMPED], whole * 40, "so that the next frames ask for less");
    assert_eq!(seen.feedback[7], 0);
}

#[test]
fn a_level_of_the_foundation_draws_its_plain_indices() {
    let Some(mut r) = Rig::of(vec![away(0., 4.), away(4., 4.), away(40., 4.)], None, 0, 0) else { return };
    let seen = r.look(false, NOTHING, NOTHING);
    same(&seen.drawn[0][0], &r.wanted(0, |_| true));
    let half = r.wanted(1, |c| c.iter().any(|p| p.x < 1.0001));
    assert!(half.len() > 64 && half.len() < 64 * SIDE * SIDE - 64);
    same(&seen.drawn[1][0], &half);
    assert!(seen.drawn[2].iter().all(Vec::is_empty));
    assert!(seen.modes[0] & 0x100000 != 0);
}

#[test]
fn what_turns_a_back_that_never_shows_is_left_out() {
    let turned = |degrees: f32| away(0., 6.) * Mat4::from_rotation_y(degrees.to_radians());
    let flip = |m: Mat4| m * Mat4::from_scale(vec3(1.5, 0.5, -1.));
    let places = vec![turned(0.), turned(180.), turned(60.), turned(120.), flip(turned(0.)), flip(turned(180.)), flip(turned(60.)), flip(turned(120.))];
    let shown = [true, false, true, false, false, true, false, true];
    let joints = vec![Mat4::from_rotation_z(1.) * Mat4::from_scale(vec3(0.5, 0.7, 2.)); SIDE * SIDE];
    for joints in [None, Some(joints)] {
        for page in [0, LEVEL] {
            // Its first half is closed.
            let half = (64 * SIDE * SIDE / 2) as u32;
            let Some(mut r) = Rig::of(places.clone(), joints.clone(), page, half * 3) else { return };
            let seen = r.look(false, NOTHING, NOTHING);
            for (k, drawn) in seen.drawn.iter().enumerate() {
                let all = r.wanted(k, |_| true);
                let wanted = all.iter().copied().filter(|t| shown[k] || *t >= half).collect::<Vec<_>>();
                same(&drawn[0], &wanted);
                assert!(drawn[1].is_empty());
            }
        }
    }
}

#[test]
fn a_run_has_a_way_that_it_faces_and_small_ones_go_together() {
    // A box of 200 triangles to a side, then ten to a side.
    let mut vertices = vec![];
    let mut sides = vec![];
    for n in [200, 10] {
        for side in 0..6 {
            sides.push((vertices.len() / 3, n));
            let axis = side / 2;
            let mut out = Vec3::ZERO;
            out[axis] = if side % 2 == 0 { 1. } else { -1. };
            let mut u = Vec3::ZERO;
            u[(axis + 1) % 3] = 1.;
            let v = out.cross(u);
            for t in 0..n {
                let at = out * 3. + v * (t as f32 / n as f32);
                for p in [at, at + u, at + v * 0.01] {
                    vertices.push(ModelVertex::new(p, out, Default::default()));
                }
            }
        }
    }
    let indices = (0..vertices.len() as u32).collect::<Vec<_>>();
    let c = clumps(&vertices, &indices, false, indices.len() as u32);
    let of = |side: usize| [(200 * side, 128), (200 * side + 128, 72)];
    let small = [(1200, 30), (1230, 30)];
    assert_eq!(c.iter().map(|c| (c.first(), c.count())).collect::<Vec<_>>(), (0..6).flat_map(of).chain(small).collect::<Vec<_>>());
    for (k, c) in c.iter().take(12).enumerate() {
        let way = c.moves >> 16 & 255;
        let way = vec3((way % 3) as f32 - 1., (way / 3 % 3) as f32 - 1., (way / 9) as f32 - 1.);
        assert_eq!(way[k / 4], if k / 2 % 2 == 0 { 1. } else { -1. });
        assert_eq!((way.length(), c.moves >> 24), (1., 0));
    }
    // Two sides that face away from each other face no way.
    assert!(c[12..].iter().all(|c| c.moves >> 16 & 255 == ANY));
    // Nor does what may show its back.
    let c = clumps(&vertices, &indices, false, 0);
    assert!(c.iter().all(|c| c.moves >> 16 & 255 == ANY));
}

#[test]
fn no_view_that_shows_a_front_leaves_the_run_out() {
    // Triangles that lean up to 50 degrees away from each other.
    let mut vertices = vec![];
    for t in 0..100 {
        let (a, b) = (t as f32 * 0.7, t as f32 / 100. * 0.43);
        let n = Mat4::from_rotation_x(0.6) * Mat4::from_rotation_y(0.4) * vec4(a.cos() * b.sin(), a.sin() * b.sin(), b.cos(), 0.);
        let n = Vec3::from(n.truncate());
        let u = n.any_orthonormal_vector();
        let at = vec3((t % 10) as f32, (t / 10) as f32, 0.3 * (t % 7) as f32);
        for p in [at, at + u * 0.5, at + n.cross(u) * 0.5] {
            vertices.push(ModelVertex::new(p, n, Default::default()));
        }
    }
    let way = cone(vertices.chunks_exact(3).map(|t| [0, 1, 2].map(|k| Vec3::from(t[k].pos))));
    assert_ne!(way >> 16 & 255, ANY);
    let corners = vertices.iter().map(|v| Vec3::from(v.pos)).collect::<Vec<_>>();
    let (lo, hi) = corners.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |b, p| (b.0.min(*p), b.1.max(*p)));
    let (mid, half) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
    let k = way >> 16 & 255;
    let axis = vec3((k % 3) as f32 - 1., (k / 3 % 3) as f32 - 1., (k / 9) as f32 - 1.).normalize();
    let sine = (way >> 24) as f32 / 255.;
    let mut left_out = 0;
    for i in 0..4000 {
        // Points all over a sphere.
        let (y, turn) = (1. - (i as f32 + 0.5) / 2000., i as f32 * 2.399_963);
        let r = (1. - y * y).sqrt();
        let eye = mid + vec3(r * turn.cos(), y, r * turn.sin()) * [12., 40., 900.][i % 3];
        // As `turned_away` in clumps.wgsl.
        let away = mid - eye;
        let along = away.dot(axis);
        let deep = along - axis.abs().dot(half);
        if deep * (1. - sine * sine).sqrt() > sine * ((away - axis * along).length() + half.length()) {
            left_out += 1;
            for t in vertices.chunks_exact(3) {
                let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(t[k].pos));
                assert!((b - a).cross(c - a).dot(eye - a) <= 1e-4);
            }
        }
    }
    assert!(left_out > 300, "{left_out}");
}
