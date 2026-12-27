//! Paged local shadow views. Every mapped light face that the camera can see
//! asks for a square tile of one depth atlas, sized by the light's projected
//! size on screen. A tile keeps its depth while the face's projection and
//! static casters stay the same. Casters that move draw over a cached copy
//! of the static depth, so a walking figure does not redraw the room around
//! it. A face without a tile, or with a stale one, falls back to proxy
//! visibility: a stale image never leaves a dark patch behind a moved caster.
//! Depth that only the wind has outdated is still used, for a few frames,
//! while the faces it touches take turns to be drawn.
use art::{scene::{Radiance, SHAPE_RECT}, *};
use serde_json::{Value, json};
use world::illumination::Shadow;
use crate::lighting::clusters::MAX_LAMPS;
use crate::tier::Tier;
use std::collections::BTreeSet;

/// Faces mirrored into the fixed layers of the public plugin ABI.
pub const LEGACY: usize = 12;
/// Timestamp pairs: static depth, composition and the plugin copy.
pub const UPDATES: usize = 3;
/// Views the shader can read in one frame: every face of every lamp. The first
/// `UNIFORM_VIEWS` live in the fast-path uniform `LampBook`, the others in `clusters`.
pub const VIEWS: usize = MAX_LAMPS * 6;
/// Lamps whose face directory lives in the fast-path uniform `LampBook`.
pub const UNIFORM_LAMPS: usize = 256;
/// Views stored in the fast-path uniform `LampBook` (44,032 B total, keeping
/// WebGPU's 64 KiB uniform limit and 49,152 B headroom intact).
pub const UNIFORM_VIEWS: usize = 512;
/// Face rows stored in the fast-path uniform `LampBook` (192 × 16 B = 3,072 B).
pub const UNIFORM_FACE_ROWS: usize = UNIFORM_LAMPS * 6 / 8;
/// Total face rows across all `MAX_LAMPS` lamps, two 16-bit view numbers per word.
pub const FACE_ROWS: usize = MAX_LAMPS * 6 / 8;
/// Overflow face words in `clusters` for lamps `UNIFORM_LAMPS..MAX_LAMPS`.
pub const EXTRA_FACE_WORDS: usize = (MAX_LAMPS - UNIFORM_LAMPS) * 6 / 2;
/// `u32` words per packed `View` (80 B = 20 words).
pub const VIEW_WORDS: usize = std::mem::size_of::<View>() / 4;
/// Overflow views in `clusters` for view indices `UNIFORM_VIEWS..VIEWS`.
pub const EXTRA_VIEWS: usize = VIEWS - UNIFORM_VIEWS;
pub const EXTRA_VIEW_WORDS: usize = EXTRA_VIEWS * VIEW_WORDS;
/// Total `u32` words appended to `clusters` for the lamps and views past the uniform's.
pub const OVERFLOW_WORDS: usize = EXTRA_FACE_WORDS + EXTRA_VIEW_WORDS;
/// How far a position rounds, at most, when the frame of a streamed world
/// moves, in metres.
const CARRIED: f32 = 2e-3;
/// Frames in a row that the view must need at most half of the atlas
/// before it shrinks. Growing waits for no more than the next frame.
pub const SHRINK_FRAMES: u32 = 120;
/// Frames after which a face that shows older depth goes before all others that
/// wait for the same reason, however small it is on screen.
pub const LATE: u64 = 8;
/// How far moving casters get on screen, in pixels, before their shadow follows.
const STEP: f32 = 0.5;

/// Atlas and update limits of one graphics profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Budget {
    /// Largest atlas edge in texels.
    pub edge: u32,
    pub largest: u32,
    pub smallest: u32,
    /// Tile edge a face at the middle of its range wants.
    pub preferred: u32,
    /// Texels across a face per pixel of the light's projected radius.
    pub detail: f32,
    /// Faces whose static casters may be drawn in one frame.
    pub statics: usize,
    /// The same for faces that have nothing to show yet. Until then every pixel
    /// that their lamp reaches walks the proxy hierarchy, which costs more.
    pub empty: usize,
    /// Faces that may restore their static depth and draw moving casters over
    /// it in one frame.
    pub composed: usize,
    /// Edge and layers of the copy that plugins read.
    pub legacy: (u32, usize),
}
/// A tile that keeps its depth across a resize, at its old and new place.
pub type Move = (Tile, Tile);
impl Budget {
    pub fn new(tier: Tier) -> Self {
        match tier {
            Tier::Standard => Self { edge: 4096, largest: 1024, smallest: 64, preferred: 512, detail: 1., statics: 4, empty: 4, composed: 24, legacy: (256, 12) },
            Tier::Compact => Self { edge: 2048, largest: 512, smallest: 64, preferred: 256, detail: 0.6, statics: 2, empty: 2, composed: 8, legacy: (128, 6) },
            Tier::Mobile => Self { edge: 1024, largest: 256, smallest: 32, preferred: 128, detail: 0.4, statics: 1, empty: 1, composed: 4, legacy: (128, 6) },
            Tier::High => Self { edge: 8192, largest: 2048, smallest: 64, preferred: 1024, detail: 1.5, statics: 8, empty: 32, composed: 48, legacy: (256, 12) },
            Tier::Ultra => Self { edge: 8192, largest: 2048, smallest: 64, preferred: 1024, detail: 2.0, statics: 12, empty: 48, composed: 64, legacy: (256, 12) },
        }
    }
    pub fn with_edge(tier: Tier, max_edge: u32) -> Self {
        let mut b = Self::new(tier);
        let edge = max_edge.next_power_of_two().clamp(b.smallest, 16_384);
        b.edge = edge;
        b.largest = b.largest.min(edge);
        b.preferred = b.preferred.min(b.largest);
        b
    }
    pub fn levels(&self) -> usize {
        (self.largest / self.smallest).trailing_zeros() as usize + 1
    }
    /// Atlas edge for `faces` tiles wanting `texels` in all: the smallest
    /// power of two they fill to at most three quarters, at least one
    /// largest tile and at most the profile's edge. A lone face may fill
    /// all of it, so a single spot is not given four times its tile.
    pub fn atlas(&self, texels: u64, faces: usize) -> u32 {
        let side = ((texels as f64 * fill(faces)).sqrt().ceil() as u32).max(1);
        side.next_power_of_two().clamp(self.largest, self.edge)
    }
}
/// The atlas area per wished texel: a quarter is left over for hysteresis
/// and fragmentation, which one face alone does not have.
fn fill(faces: usize) -> f64 {
    if faces == 1 {
        1.
    } else {
        4. / 3.
    }
}

#[derive(Clone, Copy)]
pub struct Caster {
    pub center: Vec3,
    /// Half the size of its box. A ball around a wide ship would reach every
    /// lamp that it passes high above.
    pub half: Vec3,
    /// Everything that makes older depth of it wrong.
    pub stamp: u64,
    /// The wind that bends it, which leaves older depth only a little
    /// behind. Zero for one that holds still.
    pub sway: u64,
    /// Whether it draws clusters, whose detail follows the camera.
    pub cut: bool,
    /// How far any of it got since the last frame, at most, in metres. Only
    /// moving casters are asked for it.
    pub step: f32,
}
/// Which cut a face draws its clustered casters from.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Detail {
    /// Moves on with what the cut depends on. See `Pace` in cut_casters.rs.
    pub turn: u64,
    /// Nothing that it depends on changed since the last frame.
    pub rests: bool,
}
/// The view that a face's clustered casters were cut for.
#[derive(Clone, Copy, Debug)]
struct Look {
    turn: u64,
    /// The frame it was drawn in.
    drawn: u64,
    eye: Vec3,
    forward: Vec3,
    focal: f32,
}
impl Look {
    /// Frames after which a face takes up a new cut whatever the camera did,
    /// as when its pages arrive.
    const LONG: u64 = 60;
    /// Whether the cut has changed enough since for the shadow to show it.
    /// `gap` is the distance from the camera to what the lamp reaches.
    fn outdated(&self, now: &Look, rests: bool, gap: f32) -> bool {
        if self.turn == now.turn {
            return false;
        }
        let zoom = self.focal / now.focal;
        rests
            || now.drawn >= self.drawn + Self::LONG
            || self.eye.distance(now.eye) > 0.2 * (gap + 1.)
            || self.forward.dot(now.forward) < 0.97
            || !(0.8..1.25).contains(&zoom)
    }
}
/// What a static draw must match to be reused.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Key {
    pub lamp: usize,
    pub face: u32,
    pub clip: Mat4,
    pub group: u64,
    pub sway: u64,
}
impl Key {
    /// Whether depth drawn for this key can stand in for `now` until its turn:
    /// the lamp is where it was, and only casters around it have changed.
    fn serves(&self, now: &Key) -> bool {
        Key { sway: now.sway, group: now.group, ..*self } == *now
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub level: u8,
    pub x: u32,
    pub y: u32,
    pub size: u32,
}
#[derive(Clone, Copy)]
pub struct Entry {
    pub key: Key,
    pub axis: Vec3,
    pub range: f32,
    pub half: f32,
    pub near: f32,
    pub importance: f32,
    /// Pixels that a metre may take on screen where the lamp reaches.
    scale: f32,
    pub want: u8,
    pub tile: Option<Tile>,
    pub age: u32,
    /// The shader reads this face's tile this frame.
    pub valid: bool,
    /// Stamp of the moving casters that overlap the face this frame, or zero.
    pub actors: u64,
    /// Static depth held by the cache tile.
    drawn: Option<Key>,
    /// Static depth under the atlas tile, and the stamp of the moving casters
    /// that are drawn over it.
    shown: Option<Key>,
    shown_actors: u64,
    /// How far moving casters got on screen since they were last drawn, in
    /// pixels, and the generation of that.
    drift: f32,
    composed: u64,
    /// Generation in which the depth it shows last matched its casters' sway.
    exact: u64,
    seen: u64,
    /// Clustered casters reach into the face this frame.
    cut: bool,
    /// What the static depth was drawn for.
    look: Look,
    pub state: State,
    /// Where the lamp stands, and whether the frame moved since it was drawn.
    origin: Vec3,
    carried: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Proxy,
    Cached,
    /// Its depth is as old as the last turn it had. Its casters have changed
    /// or moved since.
    Held,
    Updated,
    Composed,
}
impl Entry {
    /// What the static depth in `tile` must match this frame.
    fn wanted(&self, tile: Tile) -> Key {
        Key { group: self.key.group ^ ((tile.x as u64) << 32 | tile.y as u64), ..self.key }
    }
    /// The static depth this face can show without a new draw: under its
    /// tile, or in the cache for one that moving casters are drawn over. With
    /// `hold` it may be behind its casters.
    fn kept(&self, now: &Key, cache: bool, hold: bool) -> Option<Key> {
        let fits = |k: &Key| k == now || (hold && k.serves(now));
        let bare = !cache || (self.actors, self.shown_actors) == (0, 0);
        self.shown.filter(|k| bare && fits(k)).or(self.drawn.filter(|k| cache && fits(k)))
    }
    /// Whether its tile has a picture that can stay until its turn. It is of
    /// this lamp, and what has changed since are casters.
    fn shows(&self, now: &Key, hold: bool) -> bool {
        hold && self.shown.is_some_and(|k| k.serves(now))
    }
}
/// One face to draw this frame. `slot` names its pose uniform.
#[derive(Clone, Copy, Debug)]
pub struct Draw {
    pub slot: usize,
    pub tile: Tile,
    pub clip: Mat4,
    pub axis: Vec3,
    pub volume: Volume,
}
/// The space one lamp face draws, to leave out the casters outside it.
#[derive(Clone, Copy, Debug)]
pub struct Volume {
    planes: [Vec4; 6],
    origin: Vec3,
    /// Distance from the lamp to the far corners.
    far: f32,
}
impl Volume {
    pub fn new(clip: &Mat4, origin: Vec3, range: f32, half: f32) -> Self {
        Self { planes: planes(clip), origin, far: range * (1. + 2. * half.tan().powi(2)).sqrt() }
    }
    /// Whether a box may touch it. `half` is half the box's size.
    pub fn touches(&self, center: Vec3, half: Vec3) -> bool {
        // Most casters are far away, which the first test tells alone.
        apart(center - self.origin, half) <= self.far.powi(2)
            && self.planes.iter().all(|p| p.truncate().dot(center) + p.w >= -p.truncate().abs().dot(half))
    }
}
/// The view of the camera that decides which faces matter.
#[derive(Clone, Copy)]
pub struct Camera {
    pub eye: Vec3,
    pub forward: Vec3,
    pub clip: Mat4,
    /// Focal length in pixels.
    pub focal: f32,
}
/// One tile's view: `LampEntry` in sources.wgsl, which unpacks the tile
/// word into the atlas rectangle. Tiles and the atlas edge are powers of
/// two and every origin a multiple of 16 texels, so the shader rebuilds
/// the rectangle exactly as `rect` computes it.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct View {
    pub clip: Mat4,
    /// Origin in 16-texel steps in bits 0 to 23, then the base-two
    /// logarithms of the atlas edge and of the tile edge.
    pub tile: u32,
    pub near: f32,
    pub far: f32,
    /// Tangent of the half angle.
    pub tan: f32,
}
impl View {
    pub fn new(clip: Mat4, tile: &Tile, edge: u32, near: f32, far: f32, half: f32) -> Self {
        assert!(edge.is_power_of_two() && tile.size.is_power_of_two() && edge < 1 << 16);
        assert!(tile.x % 16 == 0 && tile.y % 16 == 0 && tile.x < edge && tile.y < edge);
        let word = tile.x >> 4 | (tile.y >> 4) << 12 | edge.trailing_zeros() << 24 | tile.size.trailing_zeros() << 28;
        Self { clip, tile: word, near, far, tan: half.tan() }
    }
    /// Atlas UV origin and size.
    #[cfg(test)]
    pub fn rect(&self) -> Vec4 {
        let size = (1u32 << (self.tile >> 28)) as f32;
        let at = |shift: u32| ((self.tile >> shift & 0xfff) << 4) as f32;
        vec4(at(0), at(12), size, size) / (1u32 << (self.tile >> 24 & 15)) as f32
    }
    /// Tile texels, near and far planes, tangent of the half angle.
    #[cfg(test)]
    pub fn lens(&self) -> Vec4 {
        vec4((1u32 << (self.tile >> 28)) as f32, self.near, self.far, self.tan)
    }
}
/// The shader's fast-path uniform directory of views (lamps `0..UNIFORM_LAMPS`,
/// views `0..UNIFORM_VIEWS`). Matches `LampBook` in sources.wgsl (44,032 B).
/// Lamps `>= UNIFORM_LAMPS` and views `>= UNIFORM_VIEWS` overflow into
/// `clusters` (`@binding(29)`), indexed via `Frame.shadow_book`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Book {
    pub faces: [[u32; 4]; UNIFORM_FACE_ROWS],
    pub views: [View; UNIFORM_VIEWS],
}
pub const BOOK_BYTES: usize = std::mem::size_of::<Book>();
/// Tables the lamp shaders read, written once: `LampTables` in sources.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Tables {
    /// The area highlight table (area.wgsl).
    pub lobes: [[u32; 4]; LOBE_CELLS],
    /// Intensity of each photometric profile layer over a uniform source of
    /// the same flux, 4π over its solid angle; one for a projected layer.
    pub gains: [[f32; 4]; world::light_profile::MAX_PROFILES / 4],
}
pub const TABLE_BYTES: usize = std::mem::size_of::<Tables>();
mod lobe {
    include!("area_lobe_table.rs");
}
pub const LOBE_CELLS: usize = lobe::SIZE * lobe::SIZE;
/// The area highlight table as area.wgsl unpacks it: half floats, in pairs
/// m00 m20, m02 m22, reflectance and its Schlick part, and the clamped
/// reflectance.
pub fn lobe_cells() -> [[u32; 4]; LOBE_CELLS] {
    let pair = |a: f32, b: f32| half::f16::from_f32(a).to_bits() as u32 | (half::f16::from_f32(b).to_bits() as u32) << 16;
    std::array::from_fn(|i| {
        let c = lobe::CELLS[i];
        [pair(c[0], c[1]), pair(c[2], c[3]), pair(c[4], c[5]), pair(c[6], 0.)]
    })
}
/// Bytes of the uniform book that a frame with `views` views must upload.
pub fn book_bytes(views: usize) -> usize {
    UNIFORM_FACE_ROWS * 16 + views.min(UNIFORM_VIEWS) * std::mem::size_of::<View>()
}

/// Quadtree buddy allocation of square tiles. Each level halves the edge.
pub struct Tiles {
    largest: u32,
    free: Vec<BTreeSet<(u32, u32)>>,
}
impl Tiles {
    pub fn new(edge: u32, largest: u32, levels: usize) -> Self {
        let mut free = vec![BTreeSet::new(); levels];
        for y in (0..edge).step_by(largest as usize) {
            for x in (0..edge).step_by(largest as usize) {
                free[0].insert((y, x));
            }
        }
        Self { largest, free }
    }
    fn size(&self, level: usize) -> u32 {
        self.largest >> level
    }
    /// The first free tile of `level`, splitting the smallest larger block.
    pub fn take(&mut self, level: usize) -> Option<Tile> {
        let mut k = (0..=level).rev().find(|&k| !self.free[k].is_empty())?;
        let (y, x) = self.free[k].pop_first()?;
        while k < level {
            k += 1;
            let s = self.size(k);
            self.free[k].extend([(y, x + s), (y + s, x), (y + s, x + s)]);
        }
        Some(Tile { level: level as u8, x, y, size: self.size(level) })
    }
    /// Return a tile, merging it with free siblings into their parent.
    pub fn give(&mut self, tile: Tile) {
        let (mut level, mut x, mut y) = (tile.level as usize, tile.x, tile.y);
        while level > 0 {
            let s = self.size(level);
            let (px, py) = (x / (2 * s) * (2 * s), y / (2 * s) * (2 * s));
            let others = [(py, px), (py, px + s), (py + s, px), (py + s, px + s)]
                .into_iter()
                .filter(|&b| b != (y, x))
                .collect::<Vec<_>>();
            if !others.iter().all(|b| self.free[level].contains(b)) {
                break;
            }
            for b in others {
                self.free[level].remove(&b);
            }
            (level, x, y) = (level - 1, px, py);
        }
        self.free[level].insert((y, x));
    }
    pub fn free_texels(&self) -> u64 {
        self.free.iter().enumerate().map(|(k, f)| f.len() as u64 * (self.size(k) as u64).pow(2)).sum()
    }
}

pub struct Plan {
    pub ids: Vec<(String, Shadow)>,
    pub budget: Budget,
    pub edge: u32,
    /// Mapped faces the project can request at most.
    pub faces: usize,
    tiles: Tiles,
    /// Every face with state: this frame's requests first, by importance,
    /// then parked faces that keep their tile until the space is needed.
    pub entries: Vec<Entry>,
    /// Static depth draws, then compositions, of this frame.
    pub updates: Vec<Draw>,
    pub compositions: Vec<Draw>,
    /// Draw slots in use this frame.
    pub slots_used: usize,
    /// Whether static depth is cached apart from the atlas.
    pub cache: bool,
    /// 0 proxy, 1 map and 2 unshadowed, per lamp.
    pub modes: [u8; MAX_LAMPS],
    pub book: Box<Book>,
    /// Overflow face directory for lamps `UNIFORM_LAMPS..MAX_LAMPS` (two 16-bit view IDs per u32).
    pub extra_faces: Vec<u32>,
    /// Overflow shadow views for indices `UNIFORM_VIEWS..VIEWS`.
    pub extra_views: Vec<View>,
    /// True when any lamp `>= UNIFORM_LAMPS` received a mapped face this frame.
    pub overflow_faces_used: bool,
    pub views: usize,
    pub requested: usize,
    /// Assigned tiles that still use a proxy while waiting for depth.
    pub waiting_for_depth: usize,
    pub hits: usize,
    /// Faces that show depth from before their casters swayed on.
    pub held: usize,
    /// Whether they may. A film shows no depth but that of its own draws.
    hold: bool,
    pub generation: u64,
    /// Plugin copy: the face in each layer and the layers to copy this frame.
    pub legacy: Vec<Option<(usize, u32)>>,
    pub exports: Vec<(usize, Tile, Mat4)>,
    pub legacy_matrices: [Mat4; LEGACY],
    pub legacy_slots: [[u8; 6]; MAX_LAMPS],
    /// Lamps and faces skipped for lying outside the view.
    pub culled: usize,
    pub evicted: usize,
    /// Texels this frame's requests want before pressure shrinks them,
    /// and the atlas edge that holds them.
    pub demand: u64,
    pub wanted: u32,
    /// Edge a shrink would take: room for the tiles requested faces hold.
    /// A tile one level larger than its wish halves as it moves.
    pub shrink: u32,
    /// Frames in a row the wanted edge has been at most half the atlas.
    small: u32,
    /// Edge the next frame's atlas takes, when it changes.
    pub resize: Option<u32>,
    pub resizes: u32,
    /// The atlas grew this frame: tiles that pressure shrank may grow.
    regrow: bool,
    /// Whether the edge stays, whatever the view asks for.
    fixed: bool,
    /// The cut that this frame's draws take. The caller sets it.
    pub detail: Detail,
    look: Look,
    /// The static casters of this frame by where they stand.
    nearby: crate::nearby::Spheres,
    /// Faces drawn again this frame for other detail alone, and the last
    /// frame that did so.
    pub refreshed: usize,
    refreshed_at: u64,
    /// Faces whose turn to be drawn is still to come. Wind draws all of them
    /// again and again, and then it counts none.
    pub waiting: usize,
    /// Per-frame active local light shadow mode tallies: [proxy, map, none].
    pub mode_counts: [usize; 3],
    pub total_lamps: usize,
    pub active_lamps: usize,
    pub inactive_lamps: usize,
    pub maps_enabled: bool,
}
/// Bits of a stamp all over the number, so that a sum of some tells them from
/// any others.
fn spread(stamp: u64) -> u64 {
    let v = (stamp ^ 0x9e37_79b9_7f4a_7c15).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    (v ^ v >> 29).wrapping_mul(0x94d0_49bb_1331_11eb) ^ v >> 32
}
fn face_axis(k: u32) -> Vec3 {
    [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z][k as usize]
}
// A box can touch a 90-degree cube face only if one of its corners lies on the
// inner side of each of the four planes. That is conservative at edges shared
// by two or three faces.
#[cfg(test)]
fn touches_face(q: Vec3, half: Vec3, face: usize) -> bool {
    let i = face / 2;
    let along = if face % 2 == 0 { q[i] } else { -q[i] } + half[i];
    along >= 0. && [(i + 1) % 3, (i + 2) % 3].iter().all(|&k| along + half[k] >= q[k].abs())
}
/// Test all six sides together. Keep the same additions as the individual
/// plane tests so a box tangent to a seam belongs to both faces.
fn cube_faces(q: Vec3, half: Vec3) -> u32 {
    let a = q.abs();
    let x = |d: f32| d >= 0. && d + half.y >= a.y && d + half.z >= a.z;
    let y = |d: f32| d >= 0. && d + half.z >= a.z && d + half.x >= a.x;
    let z = |d: f32| d >= 0. && d + half.x >= a.x && d + half.y >= a.y;
    let pair = |positive, negative| u32::from(positive) | u32::from(negative) << 1;
    pair(x(q.x + half.x), x(-q.x + half.x))
        | pair(y(q.y + half.y), y(-q.y + half.y)) << 2
        | pair(z(q.z + half.z), z(-q.z + half.z)) << 4
}
/// The square of the distance from the origin to a box.
pub fn apart(center: Vec3, half: Vec3) -> f32 {
    (center.abs() - half).max(Vec3::ZERO).length_squared()
}
/// Whether a cube face of a one-sided rectangle with this normal can see
/// anything in front of it: the most frontal corner of its pyramid.
fn faces_front(axis: Vec3, normal: Vec3) -> bool {
    let (u, v) = (axis.any_orthonormal_vector(), axis.cross(axis.any_orthonormal_vector()));
    axis.dot(normal) + u.dot(normal).abs() + v.dot(normal).abs() > 0.
}
fn near_plane(range: f32) -> f32 {
    (range * 0.0007).clamp(0.012, 0.055)
}
fn projection(origin: Vec3, axis: Vec3, half: f32, range: f32) -> Mat4 {
    let up = if axis.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
    Mat4::perspective_rh(2. * half, 1., near_plane(range), range) * Mat4::look_to_rh(origin, axis, up)
}
/// The inward planes of the frustum of a WebGPU clip matrix.
fn planes(clip: &Mat4) -> [Vec4; 6] {
    let r = |i: usize| clip.row(i);
    [r(3) + r(0), r(3) - r(0), r(3) + r(1), r(3) - r(1), r(2), r(3) - r(2)].map(|p| p / p.truncate().length().max(1e-12))
}
fn inside(planes: &[Vec4; 6], center: Vec3, radius: f32) -> bool {
    planes.iter().all(|p| p.truncate().dot(center) + p.w >= -radius)
}
/// The camera and light alone determine which faces contribute to atlas
/// size. Even with maps off we need this much for the next draw and reports.
struct Footprint {
    origin: Vec3,
    range: f32,
    spot: bool,
    seen: [Option<(Vec3, f32)>; 6],
    visible: u32,
    culled: usize,
}
impl Footprint {
    fn of(light: &Radiance, frustum: &[Vec4; 6]) -> Self {
        let mut culled = 0;
        let pos = Vec4::from_array(light.pos_radius);
        let range = pos.w;
        let origin = pos.truncate();
        let spot = light.cone[0] > 0.;
        let rect = light.shape_kind() == SHAPE_RECT;
        let normal = Vec3::from_slice(&light.direction[..3]);
        let mut seen = [None; 6];
        let mut visible = 0u32;
        for face in 0..if spot { 1 } else { 6 } {
            let (axis, half) = if spot {
                let axis = Vec4::from_array(light.direction);
                (axis.truncate().normalize_or_zero(), axis.w.clamp(0., 1.).acos().clamp(0.001, 1.557))
            } else {
                (face_axis(face), std::f32::consts::FRAC_PI_4)
            };
            if axis.length_squared() < 0.5 || range <= 0.055 || (rect && !faces_front(axis, normal)) {
                continue;
            }
            let reach = range * (1.25 - half.max(0.9553).cos()).sqrt().max(0.5);
            if !inside(frustum, origin + axis * 0.5 * range, reach) {
                culled += 1;
                continue;
            }
            seen[face as usize] = Some((axis, half));
            visible |= 1 << face;
        }
        Self { origin, range, spot, seen, visible, culled }
    }
    fn level(budget: Budget, focal: f32, range: f32, distance: f32) -> u8 {
        // Texels a face needs to match the screen's detail near the light.
        let pixels = focal * range / distance.max(0.5 * range);
        let texels = (budget.detail * pixels).max(1.);
        ((budget.largest as f32 / texels).log2().round().max(0.) as usize).min(budget.levels() - 1) as u8
    }
}
/// Where in a list the entry of each lamp's face stands.
#[derive(Default)]
struct Faces(Vec<u32>);
impl Faces {
    fn slot(lamp: usize, face: u32) -> usize {
        lamp * 6 + face as usize
    }
    fn get(&self, lamp: usize, face: u32) -> Option<usize> {
        self.0.get(Self::slot(lamp, face)).filter(|&&i| i != u32::MAX).map(|&i| i as usize)
    }
    fn keep(&mut self, key: &Key, at: usize) {
        let slot = Self::slot(key.lamp, key.face);
        if self.0.len() <= slot {
            self.0.resize(slot + 1, u32::MAX);
        }
        self.0[slot] = at as u32;
    }
    fn forget(&mut self, key: &Key) {
        if let Some(i) = self.0.get_mut(Self::slot(key.lamp, key.face)) {
            *i = u32::MAX;
        }
    }
}
/// One face that the camera can see, before allocation.
struct Request {
    key: Key,
    origin: Vec3,
    axis: Vec3,
    range: f32,
    half: f32,
    importance: f32,
    scale: f32,
    want: u8,
    actors: u64,
    step: f32,
    cut: bool,
}

impl Plan {
    /// Frames between two rounds of new detail while the camera moves. The
    /// faces of one round share a cut.
    const ROUND: u64 = 4;
    /// `ids` lists every Light entity, each mapped one with six faces.
    #[cfg(test)]
    pub fn new(ids: Vec<(String, Shadow)>, tier: Tier) -> Self {
        let faces = 6 * ids.iter().filter(|v| v.1 == Shadow::Map).count();
        Self::with_faces(ids, tier, faces)
    }
    /// `faces` counts the mapped faces the project can request at most,
    /// which sizes the atlas and the plugin layers.
    #[cfg(test)]
    pub fn with_faces(ids: Vec<(String, Shadow)>, tier: Tier, faces: usize) -> Self {
        Self::with_budget(ids, Budget::new(tier), faces)
    }
    pub fn with_budget(ids: Vec<(String, Shadow)>, budget: Budget, faces: usize) -> Self {
        // Start at one largest tile and grow with what the view asks for.
        let edge = if faces == 0 { 1 } else { budget.atlas(0, 0) };
        let legacy = faces.min(budget.legacy.1);
        Self {
            ids,
            budget,
            edge,
            faces,
            tiles: Tiles::new(edge, budget.largest.min(edge), budget.levels()),
            entries: vec![],
            updates: vec![],
            compositions: vec![],
            slots_used: 0,
            cache: false,
            modes: [0; MAX_LAMPS],
            book: bytemuck::zeroed_box(),
            extra_faces: vec![0; EXTRA_FACE_WORDS],
            extra_views: vec![View::default(); EXTRA_VIEWS],
            overflow_faces_used: false,
            views: 0,
            requested: 0,
            waiting_for_depth: 0,
            hits: 0,
            held: 0,
            hold: true,
            generation: 0,
            legacy: vec![None; legacy],
            exports: vec![],
            legacy_matrices: [Mat4::IDENTITY; LEGACY],
            legacy_slots: [[0; 6]; MAX_LAMPS],
            culled: 0,
            evicted: 0,
            demand: 0,
            wanted: edge,
            shrink: edge,
            small: 0,
            resize: None,
            resizes: 0,
            regrow: false,
            fixed: false,
            detail: Detail::default(),
            nearby: Default::default(),
            look: Look { turn: 0, drawn: 0, eye: Vec3::ZERO, forward: Vec3::ZERO, focal: 1. },
            refreshed: 0,
            refreshed_at: 0,
            waiting: 0,
            mode_counts: [0; 3],
            total_lamps: 0,
            active_lamps: 0,
            inactive_lamps: 0,
            maps_enabled: true,
        }
    }
    /// Name the lamps behind the first `shared`, which come and go with the
    /// cells of a streamed world.
    pub fn follow<'a>(&mut self, shared: usize, cells: impl Iterator<Item = (&'a str, Shadow)>) {
        let mut n = shared;
        for (id, mode) in cells {
            match self.ids.get_mut(n) {
                Some(row) if row.0 == id && row.1 == mode => {}
                Some(row) => *row = (id.into(), mode),
                None => self.ids.push((id.into(), mode)),
            }
            n += 1;
        }
        self.ids.truncate(n);
    }
    /// The frame of a streamed world has moved, with every lamp and caster.
    /// The depth of a lamp that moved along with it is still right.
    pub fn shift(&mut self, by: Vec3) {
        for e in &mut self.entries {
            e.origin += by;
            e.look.eye += by;
            e.carried = true;
        }
    }
    /// Draw slots that one frame may need. A face that is drawn takes one: its
    /// static view, or with a static cache its composition.
    pub fn slots(&self) -> usize {
        if self.faces == 0 { 0 } else { self.budget.empty.max(self.budget.composed) }
    }
    /// A film takes the time to draw every face that has changed, so none of
    /// them falls back to the coarse trace. It has the largest atlas its
    /// lamps can fill from the start, so no picture tells how far earlier
    /// ones made it grow.
    pub fn film(&mut self) {
        let all = self.faces.min(VIEWS);
        if all > 0 {
            self.resize = Some(self.budget.atlas(all as u64 * (self.budget.largest as u64).pow(2), all));
        }
        self.fixed = true;
        self.budget.statics = self.budget.statics.max(all);
        self.budget.empty = self.budget.empty.max(all);
        self.budget.composed = self.budget.composed.max(all);
    }
    /// Forget every depth image. Tiles return to the allocator.
    pub fn clear(&mut self) {
        for e in self.entries.drain(..) {
            if let Some(t) = e.tile {
                self.tiles.give(t);
            }
        }
        self.updates.clear();
        self.compositions.clear();
        self.legacy.iter_mut().for_each(|l| *l = None);
    }
    /// 1-based view slot stored for `(lamp, face)` across uniform and overflow directories.
    pub fn face_view(&self, lamp: usize, face: usize) -> u16 {
        if lamp < UNIFORM_LAMPS {
            let index = lamp * 6 + face;
            ((self.book.faces[index / 8][index / 2 % 4] >> (16 * (index % 2))) & 0xffff) as u16
        } else if lamp < MAX_LAMPS {
            let rel = (lamp - UNIFORM_LAMPS) * 6 + face;
            ((self.extra_faces[rel / 2] >> (16 * (rel % 2))) & 0xffff) as u16
        } else {
            0
        }
    }
    /// View entry for 0-based `index` across uniform and overflow directories.
    pub fn view_at(&self, index: usize) -> View {
        if index < UNIFORM_VIEWS {
            self.book.views[index]
        } else {
            self.extra_views[index - UNIFORM_VIEWS]
        }
    }
    fn reset_frame(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.modes = [0; MAX_LAMPS];
        self.book.faces = [[0; 4]; UNIFORM_FACE_ROWS];
        if self.overflow_faces_used {
            self.extra_faces.fill(0);
            self.overflow_faces_used = false;
        }
        self.legacy_slots = [[0; 6]; MAX_LAMPS];
        self.views = 0;
        self.requested = 0;
        self.waiting_for_depth = 0;
        self.hits = 0;
        self.held = 0;
        self.culled = 0;
        self.evicted = 0;
        self.slots_used = 0;
        self.refreshed = 0;
        self.waiting = 0;
        self.updates.clear();
        self.compositions.clear();
        self.exports.clear();
        self.mode_counts = [0; 3];
        self.total_lamps = 0;
        self.active_lamps = 0;
        self.inactive_lamps = 0;
    }
    /// Plan one frame. `wind` sways the casters of every face, as it moves
    /// terrain cards. `hold` lets faces show depth that sway has outdated.
    /// `maps` false keeps every tile but has the shader use proxies, for
    /// measurement. `plugins` asks for the plugin copy.
    #[allow(clippy::too_many_arguments)]
    pub fn plan(
        &mut self,
        lamps: &[Radiance],
        camera: &Camera,
        casters: &[Caster],
        actors: &[Caster],
        wind: bool,
        hold: bool,
        overrides: bool,
        skip: bool,
        maps: bool,
        plugins: bool,
    ) {
        self.reset_frame();
        self.hold = hold;
        self.maps_enabled = maps;
        self.total_lamps = lamps.len().min(MAX_LAMPS);
        for (k, light) in lamps.iter().take(MAX_LAMPS).enumerate() {
            if light.color_watts[3] <= 0. {
                self.inactive_lamps += 1;
                continue;
            }
            self.active_lamps += 1;
            let configured = if overrides {
                Shadow::Proxy
            } else {
                self.ids.get(k).map_or(Shadow::Proxy, |(_, m)| *m)
            };
            match configured {
                Shadow::None => self.mode_counts[2] += 1,
                Shadow::Map if maps && !skip => self.mode_counts[1] += 1,
                _ => self.mode_counts[0] += 1,
            }
        }
        if overrides || skip {
            self.clear();
            return;
        }
        self.look = Look { turn: self.detail.turn, drawn: self.generation, eye: camera.eye, forward: camera.forward, focal: camera.focal };
        // The same face directory serves priority, atlas sizing and tile
        // allocation. Parked faces still own tiles but get no priority bonus.
        let mut held = Faces::default();
        for (i, e) in self.entries.iter().enumerate().rev() {
            held.keep(&e.key, i);
        }
        let active = self.active(lamps);
        if maps {
            let mut requests = self.requests(&active, camera, casters, actors, wind, &held);
            requests.sort_by(|l, r| r.importance.total_cmp(&l.importance));
            self.size_for(requests.iter().map(|r| (r.key.lamp, r.key.face, r.want)), &held);
            self.requested = requests.len();
            self.allocate(requests, held);
            self.schedule();
            if wind {
                self.waiting = 0;
            }
        } else {
            self.measure(&active, camera, &held);
            // No requests disturbed the order, newest faces first. Keep
            // their depths so that switching maps back on can use them.
            Self::park(&mut self.entries);
        }
        self.regrow = false;
        if plugins {
            self.export();
        }
    }
    /// Ask for a larger atlas as soon as the wishes outgrow this one, and
    /// a smaller one once the tiles requested faces hold have fitted in it
    /// for a while.
    fn size_for(&mut self, requests: impl Iterator<Item = (usize, u32, u8)>, held: &Faces) {
        let largest = self.budget.largest as u64;
        let area = |level: u8| (largest >> level).pow(2);
        let (mut count, mut demand, mut kept) = (0, 0, 0);
        for (lamp, face, want) in requests.take(VIEWS) {
            let tile = held.get(lamp, face).and_then(|i| self.entries[i].tile);
            demand += area(want);
            kept += area(tile.map_or(want, |t| (t.level + 1).min(want)));
            count += 1;
        }
        if self.faces == 0 {
            return;
        }
        self.demand = demand;
        self.wanted = self.budget.atlas(demand, count);
        self.shrink = self.budget.atlas(demand.max(kept), count);
        if self.fixed {
            return;
        }
        if self.wanted > self.edge {
            (self.resize, self.small) = (Some(self.wanted), 0);
        } else if self.shrink < self.edge {
            self.small += 1;
            if self.small >= SHRINK_FRAMES {
                (self.resize, self.small) = (Some(self.shrink), 0);
            }
        } else {
            (self.resize, self.small) = (None, 0);
        }
    }
    /// Take up the edge the last frame asked for. Every tile that fits
    /// moves to a place in the new atlas, requested faces first, and keeps
    /// its depth: the caller copies each move on the GPU. When the requested
    /// tiles outgrow a smaller atlas, those one level larger than their wish
    /// halve, the least important first. Faces that still do not fit lose
    /// their tile. None when the edge stays.
    pub fn apply_resize(&mut self) -> Option<Vec<Move>> {
        let edge = self.resize.take().filter(|&e| e != self.edge)?;
        let mut tiles = Tiles::new(edge, self.budget.largest.min(edge), self.budget.levels());
        let mut moves = vec![];
        let at = |t: Tile| (t.x as u64) << 32 | t.y as u64;
        let largest = self.budget.largest.min(edge) as u64;
        let area = |level: u8| (largest >> level).pow(2);
        let mut level = self.entries.iter().map(|e| e.tile.map(|t| t.level)).collect::<Vec<_>>();
        let requested = self.entries.iter().take_while(|e| e.seen == self.generation).count();
        let mut total: u64 = level[..requested].iter().flatten().map(|&l| area(l)).sum();
        for i in (0..requested).rev() {
            if total <= (edge as u64).pow(2) {
                break;
            }
            if let Some(l) = level[i].filter(|&l| l < self.entries[i].want) {
                total -= area(l) - area(l + 1);
                level[i] = Some(l + 1);
            }
        }
        // Requested faces first, each group largest tiles first: placed in
        // that order, square tiles of halving sizes pack a quadtree fully.
        let mut order = (0..self.entries.len()).collect::<Vec<_>>();
        order.sort_by_key(|&i| (i >= requested, level[i]));
        for i in order {
            let e = &mut self.entries[i];
            let (Some(old), Some(fit)) = (e.tile, level[i]) else { continue };
            let new = (moves.len() < VIEWS).then(|| tiles.take(fit as usize)).flatten();
            match new {
                Some(new) => {
                    // Reuse keys name the tile's place: follow it.
                    for k in [&mut e.drawn, &mut e.shown].into_iter().flatten() {
                        k.group ^= at(old) ^ at(new);
                    }
                    e.tile = Some(new);
                    moves.push((old, new));
                }
                None => {
                    (e.tile, e.drawn, e.shown, e.valid) = (None, None, None, false);
                }
            }
        }
        self.regrow = edge > self.edge;
        (self.edge, self.tiles) = (edge, tiles);
        self.resizes += 1;
        Some(moves)
    }
    /// What the lamps that draw shadow maps reach.
    pub fn reaches<'a>(&'a self, lamps: &'a [Radiance]) -> impl Iterator<Item = (Vec3, f32)> + 'a {
        let mapped = self.ids.iter().zip(lamps).take(MAX_LAMPS).filter(|((_, mode), light)| *mode == Shadow::Map && light.color_watts[3] > 0.);
        mapped.map(|(_, light)| (Vec3::from_slice(&light.pos_radius[..3]), light.pos_radius[3]))
    }
    fn active<'a>(&mut self, lamps: &'a [Radiance]) -> Vec<(usize, &'a Radiance)> {
        let mut active = Vec::with_capacity(self.ids.len().min(lamps.len()).min(MAX_LAMPS));
        for (k, ((_, mode), light)) in self.ids.iter().zip(lamps).take(MAX_LAMPS).enumerate() {
            match mode {
                Shadow::None => self.modes[k] = 2,
                Shadow::Map if light.color_watts[3] > 0. => {
                    self.modes[k] = 1;
                    active.push((k, light));
                }
                _ => {}
            }
        }
        active
    }
    /// All possible faces fit in VIEWS, so measuring the atlas needs neither
    /// priority sorting nor caster data, projections or draw scheduling.
    fn measure(&mut self, active: &[(usize, &Radiance)], camera: &Camera, held: &Faces) {
        let mut culled = 0;
        let budget = self.budget;
        let frustum = planes(&camera.clip);
        let wishes = active.iter().flat_map(|&(k, light)| {
            let lamp = Footprint::of(light, &frustum);
            culled += lamp.culled;
            let want = if lamp.visible == 0 { 0 } else {
                Footprint::level(budget, camera.focal, lamp.range, lamp.origin.distance(camera.eye))
            };
            (0..6).filter_map(move |face| (lamp.visible & (1 << face) != 0).then_some((k, face, want)))
        });
        self.size_for(wishes, held);
        self.culled += culled;
    }
    fn requests(&mut self, active: &[(usize, &Radiance)], camera: &Camera, casters: &[Caster], actors: &[Caster], wind: bool, held: &Faces) -> Vec<Request> {
        if active.is_empty() {
            return vec![];
        }
        self.nearby.fill(casters.iter().map(|c| (c.center, c.half.length() + 0.001)));
        let frustum = planes(&camera.clip);
        let ask = |_: usize, &(k, light): &(usize, &Radiance)| self.lamp_requests(k, light, camera, &frustum, casters, actors, wind, held);
        let mut out = Vec::with_capacity(self.entries.len());
        let mut culled = 0;
        let mut collect = |(faces, skipped): ([Option<Request>; 6], usize)| {
            culled += skipped;
            for face in faces.into_iter().flatten() {
                out.push(face);
            }
        };
        // With one worker do not stage six full requests per lamp in a
        // second buffer. Either way they come in the same lamp and face order.
        if world::parallel::configured_threads() == 1 || active.len() < 16 {
            for (i, lamp) in active.iter().enumerate() {
                collect(ask(i, lamp));
            }
        } else {
            world::parallel::par_map_indexed(active, 16, ask).into_iter().for_each(collect);
        }
        self.culled += culled;
        out
    }
    /// What one lamp asks for, per face, and how many of its faces the camera cannot see.
    #[allow(clippy::too_many_arguments)]
    fn lamp_requests(&self, k: usize, light: &Radiance, camera: &Camera, frustum: &[Vec4; 6], casters: &[Caster], actors: &[Caster], wind: bool, held: &Faces) -> ([Option<Request>; 6], usize) {
        let mut out = [const { None }; 6];
        let Footprint { origin, range, spot, seen, visible, culled } = Footprint::of(light, frustum);
        if visible == 0 {
            return (out, culled);
        }
        let delta = origin - camera.eye;
        let distance = delta.length();
        let power = (1. + light.color_watts[3]).ln();
        let coverage = (range / (distance + range * 0.25)).min(2.);
        let importance = power * coverage * coverage * (1.2 + delta.normalize_or_zero().dot(camera.forward));
        let want = Footprint::level(self.budget, camera.focal, range, distance);
        // From inside its range a shadow can lie right before the eye.
        let scale = camera.focal / distance.max(range);
        let cone = seen[0].filter(|_| spot).map(|(axis, half)| Volume::new(&projection(origin, axis, half, range), origin, range, half));
        let faces = |c: &Caster| {
            let (delta, half) = (c.center - origin, c.half + Vec3::splat(0.001));
            if apart(delta, half) <= range * range {
                match &cone {
                    Some(cone) => u32::from(cone.touches(c.center, half)),
                    None => cube_faces(delta, half) & visible,
                }
            } else {
                0
            }
        };
        // Sums, as the casters come in no particular order.
        let mut stamps = [0u64; 6];
        let mut sways = [if wind { self.generation } else { 0 }; 6];
        let mut cut = [false; 6];
        self.nearby.touching(origin, range).for_each(|i| {
            let c = &casters[i as usize];
            let mut mask = faces(c);
            let (stamp, sway) = (spread(c.stamp), spread(c.sway));
            while mask != 0 {
                let face = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                stamps[face] = stamps[face].wrapping_add(stamp);
                sways[face] = sways[face].wrapping_add(sway);
                cut[face] |= c.cut;
            }
        });
        let mut moving = [0u64; 6];
        let mut steps = [0f32; 6];
        for c in actors {
            let mut mask = faces(c);
            while mask != 0 {
                let face = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                moving[face] = (moving[face].wrapping_mul(1099511628211) ^ c.stamp ^ c.sway).max(1);
                steps[face] = steps[face].max(c.step);
                cut[face] |= c.cut;
            }
        }
        let face_direction = (camera.forward * (distance + range * 0.5) - delta).normalize_or_zero();
        for face in 0..6 {
            let Some((axis, half)) = seen[face as usize] else { continue };
            let key = Key { lamp: k, face, clip: projection(origin, axis, half, range), group: stamps[face as usize], sway: sways[face as usize] };
            let prev = held.get(key.lamp, key.face).map(|i| &self.entries[i]).filter(|e| e.seen + 1 == self.generation);
            let starved = prev.is_some_and(|e| !e.valid);
            let score = importance
                * (1.3 + axis.dot(face_direction))
                * if starved { 1.18 } else if prev.is_some() { 1.1 } else { 1. };
            out[face as usize] = Some(Request { key, origin, axis, range, half, importance: score, scale, want, actors: moving[face as usize], step: steps[face as usize], cut: cut[face as usize] });
        }
        (out, culled)
    }
    fn park(old: &mut Vec<Entry>) {
        old.retain(|e| e.tile.is_some());
        for e in old {
            (e.valid, e.state, e.actors) = (false, State::Proxy, 0);
        }
    }
    /// Carry state over to this frame's requests and find each a tile.
    fn allocate(&mut self, mut requests: Vec<Request>, mut held: Faces) {
        self.fit(&mut requests);
        let mut old = std::mem::take(&mut self.entries);
        let mut next = Vec::with_capacity(requests.len());
        // Requests whose tile is too small and found no larger one free.
        let mut grow = vec![];
        for r in requests {
            let found = held.get(r.key.lamp, r.key.face).map(|i| {
                held.forget(&r.key);
                let e = old.swap_remove(i);
                if let Some(moved) = old.get(i) {
                    held.keep(&moved.key, i);
                }
                e
            });
            let mut e = found.unwrap_or(Entry {
                key: r.key,
                axis: r.axis,
                range: r.range,
                half: r.half,
                near: 0.,
                importance: 0.,
                scale: 0.,
                want: r.want,
                tile: None,
                age: 0,
                valid: false,
                actors: 0,
                drawn: None,
                shown: None,
                shown_actors: 0,
                drift: 0.,
                composed: 0,
                exact: 0,
                seen: 0,
                cut: false,
                look: self.look,
                state: State::Proxy,
                origin: r.origin,
                carried: false,
            });
            if std::mem::take(&mut e.carried)
                && e.origin.distance(r.origin) < CARRIED
                && (e.axis, e.range, e.half) == (r.axis, r.range, r.half)
            {
                let old = e.key.clip;
                for k in [&mut e.drawn, &mut e.shown].into_iter().flatten().filter(|k| k.clip == old) {
                    k.clip = r.key.clip;
                }
            }
            e.origin = r.origin;
            // Hysteresis: a tile within one level of the wish stays. A tile
            // two levels too large shrinks. One two levels too small, which
            // a full atlas handed out, grows into free space or that of
            // parked faces, and one level too small grows too when the
            // atlas just grew.
            if let Some(t) = e.tile {
                if t.level + 1 < r.want {
                    self.tiles.give(t);
                    e.tile = None;
                } else if t.level > r.want + 1 || (self.regrow && t.level > r.want) {
                    if let Some(larger) = self.tiles.take(r.want as usize) {
                        self.tiles.give(t);
                        e.tile = Some(larger);
                        (e.drawn, e.shown) = (None, None);
                    } else if t.level > r.want + 1 {
                        grow.push(next.len());
                    }
                }
            }
            if e.tile.is_none() {
                (e.drawn, e.shown) = (None, None);
            }
            (e.key, e.axis, e.range, e.half, e.near) = (r.key, r.axis, r.range, r.half, near_plane(r.range));
            (e.importance, e.scale, e.want, e.actors, e.cut, e.seen) = (r.importance, r.scale, r.want, r.actors, r.cut, self.generation);
            e.drift += r.step * r.scale;
            next.push(e);
        }
        // Parked faces keep their depth, the least recently seen first out.
        old.sort_by_key(|e| std::cmp::Reverse(e.seen));
        for i in grow {
            let e: &mut Entry = &mut next[i];
            loop {
                if let Some(larger) = self.tiles.take(e.want as usize) {
                    self.tiles.give(e.tile.replace(larger).unwrap());
                    (e.drawn, e.shown) = (None, None);
                    break;
                }
                let Some(parked) = old.pop() else {
                    // Its own tile may stand where the larger one goes, as
                    // when a lone face wishes for the whole atlas.
                    let small = e.tile.take().unwrap();
                    self.tiles.give(small);
                    let tile = self.tiles.take(e.want as usize);
                    if tile.is_some() {
                        (e.drawn, e.shown) = (None, None);
                    }
                    e.tile = tile.or_else(|| self.tiles.take(small.level as usize));
                    break;
                };
                if let Some(t) = parked.tile {
                    self.tiles.give(t);
                    self.evicted += 1;
                }
            }
        }
        for i in 0..next.len() {
            if next[i].tile.is_some() {
                continue;
            }
            let levels = next[i].want as usize..self.budget.levels();
            loop {
                if let Some(t) = levels.clone().find_map(|level| self.tiles.take(level)) {
                    next[i].tile = Some(t);
                    break;
                }
                // Free the space of a parked face, then of the least important request.
                if let Some(e) = old.pop() {
                    if let Some(t) = e.tile {
                        self.tiles.give(t);
                        self.evicted += 1;
                    }
                    continue;
                }
                let Some(j) = (i + 1..next.len()).rev().find(|&j| next[j].tile.is_some()) else { break };
                self.tiles.give(next[j].tile.take().unwrap());
                (next[j].drawn, next[j].shown) = (None, None);
                self.evicted += 1;
            }
        }
        Self::park(&mut old);
        next.extend(old);
        self.entries = next;
    }
    /// Under pressure, halve the largest wishes first, the least important
    /// of them first, until the wishes fill at most three quarters of the
    /// atlas, or all of it for a lone face, as `Budget::atlas` sizes it.
    fn fit(&self, requests: &mut [Request]) {
        let largest = self.budget.largest.min(self.edge);
        let area = |level: u8| ((largest >> level) as u64).pow(2);
        let last = self.budget.levels() as u8 - 1;
        let n = requests.len().min(VIEWS);
        let limit = ((self.edge as u64).pow(2) as f64 / fill(n)) as u64;
        let mut total: u64 = requests[..n].iter().map(|r| area(r.want)).sum();
        while total > limit {
            let Some(level) = requests[..n].iter().map(|r| r.want).filter(|&w| w < last).min() else { break };
            for r in requests[..n].iter_mut().rev().filter(|r| r.want == level) {
                total -= area(level) - area(level + 1);
                r.want += 1;
                if total <= limit {
                    break;
                }
            }
        }
    }
    /// The faces whose turn it is to draw their still casters among those that
    /// show older depth, and whether they wait for other detail alone. They get
    /// the static draws left over by faces that have nothing to show, so no
    /// change around a lamp ever costs it its shadow.
    ///
    /// A shadow steps farther the longer it waits and the closer it is, and the
    /// face that may take the largest step on screen goes first, faces around
    /// which a caster has changed before those where casters only sway. The
    /// importance says nothing of that: it favours the faces that light what the
    /// camera looks at, and all faces of a lamp step alike. Faces whose clustered
    /// casters have other detail by now follow, those with the oldest depth
    /// first. Of all that casters did not change, one that has waited for long
    /// goes ahead.
    ///
    /// Also says how many draws are left for faces with nothing to show, and
    /// how many faces are left that wait for a change or for detail.
    fn turns(&self, requested: usize) -> (Vec<(usize, bool)>, usize, usize) {
        // The faces of one round share a cut.
        let round = self.detail.rests || self.generation >= self.refreshed_at + Self::ROUND;
        let (mut empty, mut due) = (0, vec![]);
        for (i, e) in self.entries[..requested].iter().enumerate().filter(|(_, e)| e.tile.is_some()).take(VIEWS) {
            let now = e.wanted(e.tile.unwrap());
            let gap = || (e.origin.distance(self.look.eye) - e.range).max(0.);
            let kept = e.kept(&now, self.cache, self.hold);
            let wait = self.generation - e.exact;
            let rank = |changed: bool| (i, false, changed, (wait >= LATE).then_some(wait), wait as f32 * e.scale);
            match kept {
                None if e.shows(&now, self.hold) => due.push(rank(true)),
                None => empty += 1,
                Some(k) if k != now => due.push(rank(k.group != now.group)),
                Some(_) if round && e.cut && e.look.outdated(&self.look, self.detail.rests, gap()) => {
                    let wait = self.generation - e.look.drawn;
                    due.push((i, true, false, (wait >= Look::LONG).then_some(wait), 0.));
                }
                _ => {}
            }
        }
        let drawn = |i: usize| self.entries[i].look.drawn;
        due.sort_by(|a, b| b.2.cmp(&a.2).then(b.3.cmp(&a.3)).then(b.4.total_cmp(&a.4)).then(drawn(a.0).cmp(&drawn(b.0))));
        let later = due.split_off(self.budget.statics.saturating_sub(empty).min(due.len()));
        let empty = empty.min(self.budget.empty - due.len());
        (due.into_iter().map(|d| (d.0, d.1)).collect(), empty, later.iter().filter(|d| d.1 || d.2).count())
    }
    /// The faces that draw their moving casters over the depth they have. First
    /// those that can show nothing meanwhile, then those whose casters got
    /// farthest on screen since. A lamp nearby follows in every frame, and one
    /// far away, whose shadow is small, takes a new picture every few frames.
    /// What casters changed without a move, such as one of them being gone,
    /// weighs more the longer it waits.
    ///
    /// `drawn` faces draw everything in this frame. Also says how many are left.
    fn movers(&self, requested: usize, drawn: usize, turns: &[(usize, bool)]) -> (Vec<usize>, usize) {
        if !self.cache {
            return (vec![], 0);
        }
        let mut due = vec![];
        for (i, e) in self.entries[..requested].iter().enumerate().filter(|(_, e)| e.tile.is_some()).take(VIEWS) {
            let now = e.wanted(e.tile.unwrap());
            let Some(kept) = e.kept(&now, true, self.hold) else { continue };
            if (e.actors == e.shown_actors && e.shown == Some(kept)) || turns.iter().any(|t| t.0 == i) {
                continue;
            }
            let shows = e.shows(&now, self.hold);
            let wait = (self.generation - e.composed) as f32 / LATE as f32;
            let step = e.drift.max(STEP * wait);
            if !shows || e.shown != Some(kept) || e.actors == 0 || step >= STEP {
                due.push((i, !shows, step));
            }
        }
        due.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.total_cmp(&a.2)));
        let later = due.split_off(self.budget.composed.saturating_sub(drawn).min(due.len()));
        (due.into_iter().map(|d| d.0).collect(), later.len())
    }
    /// Choose this frame's draws within the budget and fill the book.
    fn schedule(&mut self) {
        let requested = self.entries.iter().take_while(|e| e.seen == self.generation);
        let count = requested.count();
        self.cache |= self.entries[..count].iter().any(|e| e.actors != 0 && e.tile.is_some());
        let (turns, empty, later) = self.turns(count);
        let (movers, behind) = self.movers(count, empty + turns.len(), &turns);
        self.waiting = later + behind;
        let mut room = empty;
        let (mut turn, mut moves) = (vec![None; count], vec![false; count]);
        for &(i, detail) in &turns {
            turn[i] = Some(detail);
        }
        for i in movers {
            moves[i] = true;
        }
        let mut slot = 0;
        for i in 0..count {
            let e = &mut self.entries[i];
            e.valid = false;
            e.state = State::Proxy;
            let Some(tile) = e.tile else { continue };
            if self.views >= VIEWS {
                continue;
            }
            let now = e.wanted(tile);
            let kept = e.kept(&now, self.cache, self.hold);
            let shows = e.shows(&now, self.hold);
            let first = kept.is_none() && !shows && room > 0;
            room -= first as usize;
            let fresh = turn[i].is_some() || first;
            let compose = self.cache && (fresh || moves[i]);
            // It goes on with what its tile shows.
            let behind = !fresh && (kept.is_none() || (self.cache && !compose && (e.actors != e.shown_actors || e.shown != kept)));
            if behind && !shows {
                self.waiting_for_depth += 1;
                self.waiting += 1;
                continue;
            }
            let depth = if fresh {
                Some(now)
            } else if behind {
                e.shown
            } else {
                kept
            };
            if turn[i] == Some(true) {
                self.refreshed += 1;
                self.refreshed_at = self.generation;
            }
            if fresh || compose {
                let draw = Draw { slot, tile, clip: e.key.clip, axis: e.axis, volume: Volume::new(&e.key.clip, e.origin, e.range, e.half) };
                if fresh {
                    self.updates.push(draw);
                    e.look = self.look;
                    if self.cache {
                        e.drawn = depth;
                    }
                }
                if compose {
                    self.compositions.push(draw);
                    e.shown_actors = e.actors;
                    (e.drift, e.composed) = (0., self.generation);
                }
                e.shown = depth;
                slot += 1;
                e.age = 0;
            } else {
                e.age = e.age.saturating_add(1);
            }
            let late = behind || depth != Some(now);
            e.state = if fresh {
                State::Updated
            } else if compose {
                State::Composed
            } else if late {
                State::Held
            } else {
                State::Cached
            };
            if depth == Some(now) {
                e.exact = self.generation;
            }
            self.hits += (e.state == State::Cached) as usize;
            self.held += late as usize;
            e.valid = true;
            let v = self.views;
            if e.key.lamp < UNIFORM_LAMPS {
                let index = e.key.lamp * 6 + e.key.face as usize;
                self.book.faces[index / 8][index / 2 % 4] |= (v as u32 + 1) << (16 * (index % 2));
            } else {
                let rel = (e.key.lamp - UNIFORM_LAMPS) * 6 + e.key.face as usize;
                self.extra_faces[rel / 2] |= (v as u32 + 1) << (16 * (rel % 2));
                self.overflow_faces_used = true;
            }
            let view = View::new(e.key.clip, &tile, self.edge, e.near, e.range, e.half);
            if v < UNIFORM_VIEWS {
                self.book.views[v] = view;
            } else {
                self.extra_views[v - UNIFORM_VIEWS] = view;
            }
            self.views += 1;
        }
        self.slots_used = slot;
    }
    /// Mirror the most important valid faces of the first 64 lamps into
    /// the plugin layers. A layer keeps its face while that face is valid.
    fn export(&mut self) {
        let valid = |e: &Entry| e.valid && e.key.lamp < crate::lighting::clusters::TILE_LAMPS;
        for layer in 0..self.legacy.len() {
            let keep = self.legacy[layer].and_then(|(lamp, face)| {
                self.entries.iter().find(|e| valid(e) && e.key.lamp == lamp && e.key.face == face)
            });
            if keep.is_none() {
                self.legacy[layer] = None;
            }
        }
        let mut fresh = vec![false; self.legacy.len()];
        for e in self.entries.iter().filter(|e| valid(e)) {
            if self.legacy.iter().flatten().any(|&(l, f)| l == e.key.lamp && f == e.key.face) {
                continue;
            }
            let Some(layer) = self.legacy.iter().position(Option::is_none) else { break };
            self.legacy[layer] = Some((e.key.lamp, e.key.face));
            fresh[layer] = true;
        }
        for (layer, held) in self.legacy.iter().enumerate() {
            let Some((lamp, face)) = *held else { continue };
            let e = self.entries.iter().find(|e| e.valid && e.key.lamp == lamp && e.key.face == face).unwrap();
            self.legacy_matrices[layer] = e.key.clip;
            self.legacy_slots[lamp][face as usize] = layer as u8 + 1;
            if fresh[layer] || !matches!(e.state, State::Cached | State::Held) {
                self.exports.push((layer, e.tile.unwrap(), e.key.clip));
            }
        }
    }
    pub fn shadow_modes_report(&self, proxy_uses_mesh_tracing: bool) -> Value {
        json!({
            "total": self.total_lamps,
            "active": self.active_lamps,
            "inactive": self.inactive_lamps,
            "proxy": self.mode_counts[0],
            "map": self.mode_counts[1],
            "none": self.mode_counts[2],
            "mappedViews": self.views,
            "fallbackFaces": self.requested.saturating_sub(self.views),
            "mapsEnabled": self.maps_enabled,
            "proxyUsesMeshTracing": proxy_uses_mesh_tracing,
        })
    }
    /// All requested faces using a proxy, including tiles waiting for depth.
    pub fn fallback(&self) -> usize {
        self.requested - self.views
    }
    pub fn report(&self) -> Value {
        let assigned = self.entries.iter().filter(|e| e.tile.is_some()).map(|e| {
            let t = e.tile.unwrap();
            json!({"source":self.ids.get(e.key.lamp).map(|v|&v.0),"index":e.key.lamp,"face":e.key.face,
                "tile":[t.x,t.y,t.size],"texels":t.size,"wantedTexels":self.budget.largest>>e.want,
                "direction":e.axis.to_array(),"metresPerTexelAtOneMetre":2.*e.half.tan()/t.size as f32,
                "range":e.range,"importance":e.importance,"ageFrames":e.age,"swayFrames":if e.valid{self.generation-e.exact}else{0},"actors":e.actors!=0,
                "clusters":e.cut,"cutTurn":e.look.turn,
                "state":match e.state{State::Proxy if e.seen!=self.generation=>"parked",State::Proxy=>"proxy",State::Cached=>"cached",State::Held=>"held",State::Updated=>"updated",State::Composed=>"composed"}})
        }).collect::<Vec<_>>();
        let parked = self.entries.iter().filter(|e| e.seen != self.generation).count();
        let free = self.tiles.free_texels();
        json!({"atlas":self.edge,"wantedAtlas":self.wanted,"wantedTexels":self.demand,"resizes":self.resizes,
            "shrinkAtlas":self.shrink,"pendingAtlas":self.resize,"shrinkFrames":SHRINK_FRAMES,
            "largestTile":self.budget.largest,"smallestTile":self.budget.smallest,
            "capacity":VIEWS,"updateBudget":self.budget.statics,"emptyBudget":self.budget.empty,"compositionBudget":self.budget.composed,
            "requests":self.requested,"views":self.views,"cached":self.hits,"held":self.held,"updated":self.updates.len(),
            "refreshed":self.refreshed,"cutTurn":self.detail.turn,"waiting":self.waiting,
            "composed":self.compositions.len(),"fallback":self.fallback(),"waitingForDepth":self.waiting_for_depth,"parked":parked,
            "culled":self.culled,"evicted":self.evicted,"staticCache":self.cache,
            "freeTexels":free,"usedTexels":(self.edge as u64).pow(2)-free,
            "pluginLayers":self.legacy.iter().flatten().count(),
            "shadowModes":self.shadow_modes_report(false),
            "assignments":assigned,"depthFormat":"Depth32Float",
            "bias":"world normal and source offsets proportional to texel width"})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lamp(x: f32) -> Radiance {
        Radiance { pos_radius: [x, 1., 0., 3.], color_watts: [1., 1., 1., 20.], ..Default::default() }
    }
    /// Eye at +Z looking along -Z, wide enough to see every face near the origin.
    fn camera() -> Camera {
        let eye = vec3(0., 1., 12.);
        let clip = Mat4::perspective_rh(1.4, 1., 0.1, 300.) * Mat4::look_to_rh(eye, Vec3::NEG_Z, Vec3::Y);
        Camera { eye, forward: Vec3::NEG_Z, clip, focal: 400. }
    }
    fn plan(ids: &[(&str, Shadow)], tier: Tier) -> Plan {
        Plan::new(ids.iter().map(|(a, b)| (a.to_string(), *b)).collect(), tier)
    }
    #[test]
    fn distinguish_tiles_waiting_for_depth_from_faces_without_a_tile() {
        for edge in [2048, 64] {
            let mut budget = Budget::with_edge(Tier::Compact, edge);
            budget.statics = 1;
            budget.empty = 1;
            let mut p = Plan::with_budget(vec![("lamp".into(), Shadow::Map)], budget, 6);
            let lights = [lamp(0.)];
            run(&mut p, &lights, &[], &[]);
            let report = p.report();
            let queued = report["assignments"].as_array().unwrap().iter().filter(|a| a["state"] == "proxy").count();
            assert_eq!(report["waitingForDepth"], queued);
            assert_eq!(p.fallback(), p.requested - p.views);
            if edge == 2048 {
                assert!(queued > 0);
                assert_eq!(p.fallback(), queued);
            } else {
                assert!(p.fallback() > queued);
            }
            for _ in 0..8 {
                run(&mut p, &lights, &[], &[]);
            }
            assert_eq!(p.waiting_for_depth, 0);
        }
    }

    /// A moving camera over streets of shadowed lamps. Include the cost
    /// of gathering, sorting, allocating and updating the atlas directory.
    #[test]
    #[ignore = "timing comparison"]
    fn city_lamp_planning() {
        for maps in [true, false] {
            time_city_plans(maps);
        }
    }
    fn time_city_plans(maps: bool) {
        use std::{hash::{Hash, Hasher}, time::Instant};
        let at = |i: usize| vec3((i % 25) as f32 * 60. - 720., 8., (i / 25) as f32 * 60. - 720.);
        let lights: Vec<_> = (0..632).map(|i| Radiance {
            pos_radius: at(i).extend([27., 27., 27., 14., 22., 30.][i % 6]).to_array(),
            ..lamp(0.)
        }).collect();
        let mut p = Plan::new((0..lights.len()).map(|i| (i.to_string(), Shadow::Map)).collect(), Tier::Compact);
        let mut casters: Vec<_> = (0..6000).map(|i| Caster {
            center: at(i % lights.len()) + vec3((i * 23 % 31) as f32 - 15., -4., (i * 7 % 37) as f32 - 18.),
            half: vec3(2., 4., 3.),
            stamp: i as u64,
            sway: 0,
            cut: false,
            step: 0.,
        }).collect();
        let mut actors = casters[200..320].to_vec();
        let mut elapsed = std::time::Duration::ZERO;
        let mut result = std::collections::hash_map::DefaultHasher::new();
        world::parallel::with_threads(1, || {
            for frame in 0..60 {
                let eye = vec3(frame as f32 * 8. - 240., 420., 330.);
                let forward = vec3(0., -0.8, -0.6);
                let clip = Mat4::perspective_rh(0.9, 1.6, 0.1, 4000.) * Mat4::look_to_rh(eye, forward, Vec3::Y);
                let camera = Camera { eye, forward, clip, focal: 980. };
                casters[1000 + frame].stamp += frame as u64;
                actors.iter_mut().for_each(|c| { c.center.x += 0.1; c.stamp += 1; c.step = 0.1; });
                let start = Instant::now();
                p.apply_resize();
                p.plan(&lights, &camera, &casters, &actors, false, true, false, false, maps, false);
                elapsed += start.elapsed();
                if !maps {
                    (p.demand, p.wanted, p.shrink, p.resize, p.edge, p.resizes).hash(&mut result);
                }
                (p.requested, p.views, p.hits, p.held, p.waiting, p.culled, p.evicted).hash(&mut result);
                for e in &p.entries {
                    (e.key.lamp, e.key.face, e.key.group, e.key.sway, e.actors, e.valid, e.want, e.state as u8).hash(&mut result);
                    e.tile.map(|t| (t.x, t.y, t.size)).hash(&mut result);
                }
                for view in (0..p.views).map(|i| p.view_at(i)) {
                    result.write(bytemuck::bytes_of(&view));
                }
            }
        });
        eprintln!("60 lamp plans (maps {maps}) in {elapsed:?}, result {:016x}", result.finish());
    }
    /// One frame: take up the edge the last frame asked for, as the
    /// renderer does before it records, then plan.
    fn run(p: &mut Plan, lights: &[Radiance], casters: &[Caster], actors: &[Caster]) {
        look(p, lights, casters, actors, &camera());
    }
    fn look(p: &mut Plan, lights: &[Radiance], casters: &[Caster], actors: &[Caster], view: &Camera) -> Option<Vec<Move>> {
        let moves = p.apply_resize();
        p.plan(lights, view, casters, actors, false, true, false, false, true, true);
        check(p, lights);
        moves
    }
    /// Tiles never overlap, the book points at valid faces only and every
    /// view projects its own axis to the tile centre.
    fn check(p: &Plan, lights: &[Radiance]) {
        let tiles = p.entries.iter().filter_map(|e| e.tile).collect::<Vec<_>>();
        for (i, a) in tiles.iter().enumerate() {
            assert!(a.x + a.size <= p.edge && a.y + a.size <= p.edge);
            for b in &tiles[i + 1..] {
                assert!(a.x + a.size <= b.x || b.x + b.size <= a.x || a.y + a.size <= b.y || b.y + b.size <= a.y, "{a:?} {b:?}");
            }
        }
        let used: u64 = tiles.iter().map(|t| (t.size as u64).pow(2)).sum();
        assert_eq!(used + p.tiles.free_texels(), (p.edge as u64).pow(2));
        let mut views = 0;
        for e in &p.entries {
            let v = p.face_view(e.key.lamp, e.key.face as usize);
            assert_eq!(v != 0, e.valid);
            if !e.valid {
                continue;
            }
            views += 1;
            let view = p.view_at(v as usize - 1);
            let t = e.tile.unwrap();
            let rect = vec4(t.x as f32, t.y as f32, t.size as f32, t.size as f32) / p.edge as f32;
            assert_eq!(view.rect().to_array().map(f32::to_bits), rect.to_array().map(f32::to_bits));
            assert_eq!(view.lens(), vec4(t.size as f32, e.near, e.range, e.half.tan()));
            let origin = Vec4::from_array(lights[e.key.lamp].pos_radius).truncate();
            let projected = view.clip.project_point3(origin + e.axis);
            assert!(projected.truncate().length() < 1e-5 && (0.0..1.).contains(&projected.z));
        }
        assert_eq!(views, p.views);
    }
    #[test]
    fn direct_and_parallel_requests_keep_the_same_face_history() {
        let make = || Plan::new((0..40).map(|i| (i.to_string(), if i % 4 == 0 { Shadow::None } else { Shadow::Map })).collect(), Tier::Compact);
        let (mut serial, mut parallel) = (make(), make());
        let mut lights: Vec<_> = (0..40).map(|i| lamp((i % 5) as f32)).collect();
        for frame in 0..4 {
            for (i, lamp) in lights.iter_mut().enumerate() {
                lamp.color_watts[3] = if frame == 1 || (frame == 2 && i % 3 == 0) { 0. } else { 20. };
            }
            lights[1].pos_radius[0] += 0.5;
            for (workers, plan) in [(1, &mut serial), (4, &mut parallel)] {
                world::parallel::with_threads(workers, || run(plan, &lights, &[], &[]));
            }
            assert_eq!(serial.modes, parallel.modes);
            assert_eq!(serial.entries.len(), parallel.entries.len());
            for (a, b) in serial.entries.iter().zip(&parallel.entries) {
                assert_eq!((a.key, a.tile, a.state, a.importance), (b.key, b.tile, b.state, b.importance));
            }
        }
    }
    #[test]
    fn cube_mask_matches_the_individual_face_planes_including_seams() {
        let check = |q: Vec3, half: Vec3| {
            let mut mask = 0;
            for face in 0..6 {
                if touches_face(q, half, face) {
                    mask |= 1 << face;
                }
            }
            assert_eq!(cube_faces(q, half), mask, "{q:?} {half:?}");
        };
        for x in -6..=6 {
            for y in -6..=6 {
                for z in -6..=6 {
                    let q = vec3(x as f32, y as f32, z as f32);
                    for half in [Vec3::ZERO, Vec3::ONE, vec3(3., 2., 1.), vec3(0.1, 0.2, 0.3)] {
                        check(q, half);
                    }
                }
            }
        }
    }
    #[test]
    fn tiles_split_and_merge_back_to_whole_roots() {
        let b = Budget::new(Tier::Standard);
        // A lone largest tile fills its own edge; several fill three quarters.
        let (one, full) = (1024 * 1024, 2048 * 2048 * 3 / 4);
        assert_eq!((b.atlas(0, 0), b.atlas(one, 1), b.atlas(one, 2), b.atlas(full, 9), b.atlas(full + 1, 9)), (1024, 1024, 2048, 2048, 4096));
        assert_eq!((b.atlas(u64::MAX >> 8, 9), Budget::new(Tier::Mobile).atlas(u64::MAX >> 8, 9)), (4096, 1024));
        let mut t = Tiles::new(2048, 1024, 5);
        let small = (0..20).map(|_| t.take(4).unwrap()).collect::<Vec<_>>();
        let big = t.take(0).unwrap();
        assert_eq!((small[0].size, big.size), (64, 1024));
        assert_eq!(t.free_texels(), 4 * 1024 * 1024 - 20 * 64 * 64 - 1024 * 1024);
        for s in small {
            t.give(s);
        }
        t.give(big);
        assert_eq!(t.free[0].len(), 4);
        assert!(t.free[1..].iter().all(BTreeSet::is_empty));
        assert!(t.take(0).is_some() && t.take(0).is_some() && t.take(0).is_some() && t.take(0).is_some());
        assert!(t.take(4).is_none());
    }
    #[test]
    fn depth_survives_a_change_of_the_frame_but_not_a_lamp_that_moved_or_another_in_its_row() {
        let mut p = plan(&[("sign", Shadow::Map)], Tier::Standard);
        p.follow(1, [("a", Shadow::Map), ("b", Shadow::Map)].into_iter());
        let mut lights = [lamp(0.), lamp(2.1), lamp(-2.3)];
        let mut view = camera();
        for _ in 0..12 {
            run(&mut p, &lights, &[], &[]);
        }
        let all = p.requested;
        assert!(all > 8 && p.hits == all, "{} of {all}", p.hits);
        let mut shift = |p: &mut Plan, lights: &mut [Radiance]| {
            let by = vec3(-64., 0., 32.);
            for l in lights.iter_mut() {
                for i in 0..3 {
                    l.pos_radius[i] += by[i];
                }
            }
            view.eye += by;
            view.clip *= Mat4::from_translation(-by);
            p.shift(by);
            view
        };
        let v = shift(&mut p, &mut lights);
        look(&mut p, &lights, &[], &[], &v);
        assert_eq!((p.requested, p.hits), (all, all));
        // One that also moved by itself is drawn again.
        let v = shift(&mut p, &mut lights);
        lights[1].pos_radius[0] += 0.1;
        look(&mut p, &lights, &[], &[], &v);
        assert!(p.hits < all && p.entries.iter().filter(|e| e.valid && e.key.lamp != 1).all(|e| e.state == State::Cached));
        // Another cell's lamp takes the row of the last one.
        for _ in 0..12 {
            look(&mut p, &lights, &[], &[], &v);
        }
        p.follow(1, [("a", Shadow::Map), ("c", Shadow::Map)].into_iter());
        assert_eq!(p.ids.len(), 3);
        lights[2].pos_radius[0] += 1.;
        look(&mut p, &lights, &[], &[], &v);
        assert!(p.entries.iter().filter(|e| e.valid && e.key.lamp == 2).all(|e| e.state == State::Updated));
        p.follow(1, [].into_iter());
        assert_eq!(p.ids.len(), 1);
        // Their tiles stay for a while, and the report still counts them.
        assert_eq!(p.report()["assignments"].as_array().unwrap().iter().filter(|t| t["source"].is_null()).count(), p.entries.iter().filter(|e| e.tile.is_some() && e.key.lamp > 0).count());
    }
    #[test]
    fn retain_depth_for_color_changes_and_discard_moving_casters() {
        let mut p = plan(&[("entry", Shadow::Map)], Tier::Standard);
        let mut lights = [lamp(0.)];
        let mut objects = [Caster { center: Vec3::Y, half: Vec3::splat(0.5), stamp: 3, sway: 0, cut: false, step: 1. }];
        run(&mut p, &lights, &objects, &[]);
        // Faces looking at the camera's side of the room come first.
        assert_eq!((p.updates.len(), p.hits, p.requested), (4, 0, 6));
        // A film draws all of them at once, also when a plant sways beside the lamp.
        let mut film = plan(&[("entry", Shadow::Map)], Tier::Standard);
        film.film();
        assert!(film.slots() >= 6);
        for sway in 0..3 {
            let plant = [Caster { center: Vec3::Y, half: Vec3::splat(0.5), stamp: 10, sway, cut: false, step: 1. }];
            run(&mut film, &lights, &plant, &[]);
            assert_eq!((film.updates.len(), film.views), (6, 6));
            // Its atlas has its size from the first picture on.
            assert_eq!((film.edge, film.resizes), (4096, 1));
        }
        run(&mut p, &lights, &objects, &[]);
        assert_eq!((p.updates.len(), p.hits), (2, 4));
        lights[0].color_watts = [1., 0., 0., 1.];
        run(&mut p, &lights, &objects, &[]);
        assert_eq!((p.updates.len(), p.hits), (0, 6));
        objects[0].stamp = 4;
        run(&mut p, &lights, &objects, &[]);
        assert_eq!((p.updates.len(), p.hits), (4, 0));
        lights[0].pos_radius[0] = 0.05;
        run(&mut p, &lights, &objects, &[]);
        assert_eq!(p.hits, 0);
    }
    /// A turn of the cut that the clusters are drawn from redraws the faces
    /// that hold some, a few at a time, and takes none of them away.
    #[test]
    fn new_detail_waits_for_draws_that_nothing_else_needs() {
        let mut p = plan(&[("a", Shadow::Map), ("b", Shadow::Map)], Tier::Standard);
        let mut lights = [lamp(-1.), lamp(1.)];
        // Clusters around the first lamp, whole pieces around the other.
        let casters = [(-1., true), (1., false)].map(|(x, cut)| Caster { center: vec3(x, 1., 0.), half: Vec3::splat(0.5), stamp: 3, sway: 0, cut, step: 1. });
        let mut view = camera();
        for _ in 0..4 {
            look(&mut p, &lights, &casters, &[], &view);
        }
        let all = p.requested;
        let cut = p.entries.iter().filter(|e| e.cut).count();
        assert!(all == 12 && (6..12).contains(&cut) && p.hits == all, "{cut} of {all}");
        // The camera creeps: the last detail still fits.
        for turn in 1..4 {
            p.detail = Detail { turn, rests: false };
            view.eye.x += 0.1;
            look(&mut p, &lights, &casters, &[], &view);
            assert_eq!((p.hits, p.refreshed), (all, 0));
        }
        // It went far: some faces at a time, with frames in between.
        view.eye.x += 4.;
        p.detail.turn = 4;
        let mut drawn = vec![];
        for _ in 0..9 {
            look(&mut p, &lights, &casters, &[], &view);
            assert!(p.views == all && p.hits + p.refreshed == all && p.updates.len() == p.refreshed);
            drawn.push(p.refreshed);
        }
        assert_eq!((drawn[0], &drawn[1..4], drawn[4], drawn.iter().sum::<usize>()), (4, &[0; 3][..], 4.min(cut - 4), cut), "{drawn:?}");
        assert!(p.entries.iter().all(|e| e.cut == (e.look.turn == 4)));
        // It rests: the exact detail, as soon as draws are free. A lamp that
        // moved comes first.
        p.detail = Detail { turn: 5, rests: true };
        lights[1].pos_radius[0] += 0.05;
        look(&mut p, &lights, &casters, &[], &view);
        assert_eq!((p.updates.len(), p.refreshed), (4, 0));
        for _ in 0..8 {
            look(&mut p, &lights, &casters, &[], &view);
        }
        assert_eq!((p.views, p.hits), (all, all));
        assert!(p.entries.iter().filter(|e| e.cut).all(|e| e.look.turn == 5));
        // With actors about, the static depth under them is what gets redrawn.
        let actor = [Caster { center: vec3(-1., 1., 1.2), half: Vec3::splat(0.4), stamp: 0, sway: 0, cut: false, step: 1. }];
        for _ in 0..4 {
            look(&mut p, &lights, &casters, &actor, &view);
        }
        p.detail.turn = 6;
        let mut again = 0;
        for _ in 0..8 {
            look(&mut p, &lights, &casters, &actor, &view);
            assert_eq!(p.views, all);
            again += p.refreshed;
        }
        assert_eq!((again, p.updates.len()), (cut, 0));
        // Wind around the other lamp takes every draw. New detail still gets
        // its turn before long, and no face loses its shadow.
        lights[1].pos_radius[0] = 9.;
        let mut casters = [casters[0], Caster { center: vec3(9., 1., 0.), half: Vec3::splat(2.), stamp: 3, sway: 0, cut: false, step: 1. }];
        view.eye.x = 4.;
        for _ in 0..12 {
            look(&mut p, &lights, &casters, &[], &view);
        }
        let (all, turn) = (p.requested, 7);
        assert_eq!((p.views, p.hits), (all, all));
        p.detail = Detail { turn, rests: false };
        view.eye.x += 0.1;
        let mut last = 0;
        for i in 1..120 {
            casters[1].sway = i;
            look(&mut p, &lights, &casters, &[], &view);
            assert!(p.views == all && p.updates.len() <= p.budget.statics, "{} of {all}", p.views);
            if p.refreshed > 0 {
                last = i;
            }
        }
        assert!(p.entries.iter().filter(|e| e.seen == p.generation && e.cut).all(|e| e.look.turn == turn));
        // Sixty frames after they were last drawn, shortly before the wind.
        assert!((40..80).contains(&last), "{last}");
    }
    #[test]
    fn coverage_sizes_tiles_and_far_lights_take_small_ones() {
        let mut p = plan(&[("near", Shadow::Map), ("far", Shadow::Map), ("behind", Shadow::Map)], Tier::Standard);
        let mut near = lamp(0.);
        near.pos_radius = [0., 1., 9., 6.];
        let mut far = lamp(0.);
        far.pos_radius = [0., 1., -120., 3.];
        let mut behind = lamp(0.);
        behind.pos_radius = [0., 1., 40., 3.];
        for _ in 0..4 {
            run(&mut p, &[near, far, behind], &[], &[]);
        }
        let size = |lamp: usize| p.entries.iter().filter(|e| e.key.lamp == lamp).filter_map(|e| e.tile).map(|t| t.size).max().unwrap();
        // Every face of the near light wants the largest tile, so the atlas
        // grew from one largest tile to hold six.
        assert_eq!((p.edge, size(0), p.resizes), (4096, 1024, 1));
        assert!(size(1) <= 64, "{}", size(1));
        let near = p.entries.iter().filter(|e| e.key.lamp == 0 && e.valid).map(|e| e.tile.unwrap().size).collect::<Vec<_>>();
        assert!(near.iter().all(|&s| s >= 512) && near.len() == p.entries.iter().filter(|e| e.key.lamp == 0).count(), "{near:?}");
        // A light behind the camera requests nothing.
        assert_eq!(p.culled, 6);
        assert!(p.entries.iter().all(|e| e.key.lamp != 2));
    }
    #[test]
    fn many_lights_exceed_the_old_twelve_views() {
        let n = 40;
        let ids = (0..n).map(|i| (format!("l{i}"), Shadow::Map)).collect::<Vec<_>>();
        let mut p = Plan::new(ids, Tier::Standard);
        assert_eq!(p.edge, 1024);
        let lights = (0..n).map(|i| {
            let mut l = lamp(0.);
            l.pos_radius = [(i % 8) as f32 * 4. - 14., 1., -(i / 8) as f32 * 4. - 4., 2.5];
            l
        }).collect::<Vec<_>>();
        for _ in 0..80 {
            run(&mut p, &lights, &[], &[]);
        }
        assert!(p.views > 150, "{} of {}", p.views, p.requested);
        assert_eq!(p.views, p.requested);
        assert_eq!(p.updates.len(), 0);
        assert_eq!(p.edge, p.wanted);
        let compact = Plan::new((0..n).map(|i| (format!("l{i}"), Shadow::Map)).collect(), Tier::Compact);
        assert_eq!((compact.edge, compact.budget.largest), (512, 512));
    }
    #[test]
    fn atlas_grows_with_the_view_and_shrinks_after_a_while() {
        let n = 12;
        let ids = (0..n).map(|i| (format!("l{i}"), Shadow::Map)).collect::<Vec<_>>();
        let mut p = Plan::new(ids, Tier::Standard);
        let lights = (0..n).map(|i| {
            let mut l = lamp(0.);
            l.pos_radius = [(i % 4) as f32 * 3. - 4.5, 1., 4. - (i / 4) as f32 * 3., 6.];
            l
        }).collect::<Vec<_>>();
        // The first frame plans in one largest tile and asks for more.
        assert!(look(&mut p, &lights, &[], &[], &camera()).is_none());
        let wanted = p.wanted;
        assert!(wanted > 1024 && p.resize == Some(wanted), "{wanted}");
        assert!(look(&mut p, &lights, &[], &[], &camera()).is_some());
        assert_eq!((p.edge, p.resizes), (wanted, 1));
        for _ in 0..40 {
            run(&mut p, &lights, &[], &[]);
        }
        assert_eq!((p.views, p.hits), (p.requested, p.requested));
        let held = p.entries.iter().filter(|e| e.tile.is_some()).count();
        // Seen from far away the same lights want small tiles. The atlas
        // keeps its edge until the view has asked for half of it for
        // SHRINK_FRAMES frames in a row, then moves every tile it can.
        let far = {
            let eye = vec3(0., 1., 60.);
            Camera { eye, forward: Vec3::NEG_Z, clip: Mat4::perspective_rh(0.5, 1., 0.1, 300.) * Mat4::look_to_rh(eye, Vec3::NEG_Z, Vec3::Y), focal: 400. }
        };
        // Faces two levels too large take small tiles on the first far
        // frame; from then the held tiles fit and the count runs.
        let mut frames = 0;
        while p.resize.is_none() && frames < SHRINK_FRAMES + 4 {
            assert!(look(&mut p, &lights, &[], &[], &far).is_none());
            assert_eq!(p.edge, wanted);
            frames += 1;
        }
        assert!((SHRINK_FRAMES..=SHRINK_FRAMES + 2).contains(&frames), "{frames}");
        assert!(p.wanted <= wanted / 2);
        let small = p.resize.unwrap();
        assert!(small == p.shrink && small >= p.wanted && small < wanted);
        // The resize carries depth: moved faces stay cached rather than redraw.
        let moves = look(&mut p, &lights, &[], &[], &far).unwrap();
        assert_eq!((p.edge, p.resizes), (small, 2));
        assert!(!moves.is_empty() && moves.iter().all(|(a, b)| a.size == b.size || a.size == 2 * b.size));
        // Tiles one level larger than their wish halved: it shrank to the wish.
        assert_eq!(small, p.wanted);
        let moved = moves.len();
        assert!(moved <= held);
        let kept = p.entries.iter().filter(|e| e.valid && e.state == State::Cached).count();
        assert!(kept > 0, "{moved} moved, none kept");
        // Close again: it grows on the next frame, and tiles that pressure
        // shrank in the small atlas take their wanted size.
        assert!(look(&mut p, &lights, &[], &[], &camera()).is_none());
        assert_eq!(p.resize, Some(wanted));
        look(&mut p, &lights, &[], &[], &camera()).unwrap();
        for _ in 0..40 {
            run(&mut p, &lights, &[], &[]);
        }
        assert!(p.entries.iter().filter(|e| e.valid).all(|e| e.tile.unwrap().level <= e.want + 1));
        assert_eq!(p.views, p.requested);
    }
    #[test]
    fn actors_compose_over_cached_static_depth() {
        let mut p = plan(&[("bulb", Shadow::Map)], Tier::Standard);
        let lights = [lamp(0.)];
        let walls = [Caster { center: vec3(1., 1., 0.), half: Vec3::splat(0.2), stamp: 12, sway: 0, cut: false, step: 1. }];
        let mut actor = [Caster { center: vec3(0., 1., 1.2), half: Vec3::splat(0.4), stamp: 0, sway: 0, cut: false, step: 1. }];
        for _ in 0..3 {
            run(&mut p, &lights, &walls, &[]);
        }
        assert!(!p.cache && p.hits == 6);
        // The actor reaches the +Z face and its neighbours. Only those draw
        // the static layer again, once, into the new cache.
        run(&mut p, &lights, &walls, &actor);
        assert!(p.cache);
        let touched = p.entries.iter().filter(|e| e.actors != 0).count();
        assert!((1..6).contains(&touched));
        assert_eq!(p.compositions.len(), touched);
        let statics = p.updates.len();
        assert!(statics <= touched);
        for step in 1..7 {
            actor[0].center.x += 0.01;
            actor[0].stamp = step;
            run(&mut p, &lights, &walls, &actor);
        }
        // Moving actors now cost compositions alone.
        assert_eq!((p.updates.len(), p.compositions.len(), p.hits), (0, touched, 6 - touched));
        assert!(p.entries.iter().filter(|e| e.actors != 0).all(|e| e.state == State::Composed && e.valid));
        // One that rests costs nothing.
        run(&mut p, &lights, &walls, &actor);
        assert_eq!((p.updates.len(), p.compositions.len(), p.hits), (0, 0, 6));
        // When the actor leaves, one more composition erases it.
        run(&mut p, &lights, &walls, &[]);
        assert_eq!((p.updates.len(), p.compositions.len()), (0, touched));
        run(&mut p, &lights, &walls, &[]);
        assert_eq!((p.compositions.len(), p.hits), (0, 6));
    }
    /// Three lamps in one bed of plants, the last of them far away.
    fn bed() -> (Plan, [Radiance; 3], [Caster; 1]) {
        let p = plan(&[("a", Shadow::Map), ("b", Shadow::Map), ("far", Shadow::Map)], Tier::Standard);
        let mut far = lamp(0.);
        far.pos_radius[2] = -30.;
        (p, [lamp(-2.), lamp(2.), far], [Caster { center: vec3(0., 0., -15.), half: Vec3::splat(24.), stamp: 5, sway: 0, cut: false, step: 1. }])
    }
    #[test]
    fn swaying_casters_keep_every_face_and_all_take_turns() {
        let (mut p, lights, mut plants) = bed();
        for _ in 0..12 {
            run(&mut p, &lights, &plants, &[]);
        }
        let all = p.requested;
        assert!(all > 12 && p.hits == all, "{} of {all}", p.hits);
        let mut drawn = std::collections::HashMap::new();
        let mut longest = 0;
        for frame in 1..=240 {
            plants[0].sway = frame;
            run(&mut p, &lights, &plants, &[]);
            assert_eq!((p.views, p.updates.len(), p.held), (all, 4, all - 4));
            for e in &p.entries {
                assert_eq!(e.state, if e.exact == p.generation { State::Updated } else { State::Held });
                longest = longest.max(p.generation - e.exact);
                *drawn.entry(e.key.lamp).or_insert(0) += (e.state == State::Updated) as u32;
            }
            // Held depth did not change, so plugins need no new copy of it.
            assert!(p.exports.len() <= 4);
        }
        // Those far away wait longer, but not forever.
        assert!(longest <= LATE + all.div_ceil(4) as u64, "{longest}");
        assert!(drawn[&2] > 0 && drawn[&0] > drawn[&2] * 3 / 2, "{drawn:?}");
        // In still air everything catches up and rests.
        for _ in 0..all.div_ceil(4) {
            run(&mut p, &lights, &plants, &[]);
        }
        run(&mut p, &lights, &plants, &[]);
        assert_eq!((p.hits, p.held, p.updates.len()), (all, 0, 0));
        // So does the wind of terrain cards, which reaches every face.
        for _ in 0..20 {
            p.plan(&lights, &camera(), &[plants[0]], &[], true, true, false, false, true, false);
            assert_eq!((p.views, p.updates.len()), (all, 4));
        }
    }
    #[test]
    fn a_changed_caster_keeps_its_shadow_until_its_turn() {
        let (mut p, lights, plants) = bed();
        let mut casters = [plants[0], Caster { center: vec3(-2., 0., 0.), half: Vec3::splat(1.), stamp: 1, sway: 0, cut: false, step: 0. }];
        for frame in 1..20 {
            casters[0].sway = frame;
            run(&mut p, &lights, &casters, &[]);
        }
        let all = p.requested;
        assert_eq!(p.views, all);
        // The post under the first lamp changes in every frame and takes every
        // draw. The lamp's faces take turns, and none goes without a shadow.
        // The plants of the other lamps stand still meanwhile.
        let mut longest = 0;
        for frame in 20..60 {
            casters[0].sway = frame;
            casters[1].stamp = frame;
            run(&mut p, &lights, &casters, &[]);
            assert_eq!((p.views, p.updates.len()), (all, 4));
            for e in p.entries.iter().filter(|e| e.key.lamp == 0) {
                if touches_face(casters[1].center - e.origin, Vec3::splat(1.001), e.key.face as usize) {
                    longest = longest.max(p.generation - e.exact);
                }
            }
        }
        assert!((1..=2).contains(&longest), "{longest}");
        // Once it rests, all have what it is now.
        for _ in 0..all {
            run(&mut p, &lights, &casters, &[]);
        }
        assert_eq!((p.hits, p.held), (all, 0));
        // A lamp that moves has nothing old to show.
        let mut moved = lights;
        moved[0].pos_radius[0] -= 1.;
        run(&mut p, &moved, &casters, &[]);
        assert_eq!(p.updates.len(), 4);
        assert!(p.views < all && p.entries.iter().all(|e| e.valid || e.key.lamp == 0));
    }
    /// Twelve lamps in two rows, near and far, with one moving caster at each.
    fn street() -> (Plan, Vec<Radiance>, Vec<Caster>) {
        let names: Vec<_> = (0..12).map(|i| format!("lamp-{i}")).collect();
        let p = plan(&names.iter().map(|n| (n.as_str(), Shadow::Map)).collect::<Vec<_>>(), Tier::Standard);
        let at = |i: usize| vec3((i % 6) as f32 * 3. - 7.5, 0., if i < 6 { -4. } else { -90. });
        let lights = (0..12).map(|i| {
            let mut l = lamp(at(i).x);
            l.pos_radius[2] = at(i).z;
            l
        });
        let casters = (0..12).map(|i| Caster { center: at(i) + vec3(0., 1., 1.2), half: Vec3::splat(0.4), stamp: 1, sway: 0, cut: false, step: 0.02 });
        (p, lights.collect(), casters.collect())
    }
    #[test]
    fn lamps_take_turns_at_moving_casters_and_none_goes_dark() {
        let (mut p, lights, mut actors) = street();
        p.budget.composed = 8;
        for _ in 0..40 {
            run(&mut p, &lights, &[], &[]);
        }
        let all = p.requested;
        assert!(p.views == all && all > 40, "{} of {all}", p.views);
        let mut drawn = [0; 2];
        let mut longest = 0;
        for frame in 1..=240 {
            actors.iter_mut().for_each(|a| a.stamp = frame);
            run(&mut p, &lights, &[], &actors);
            assert!(p.views == all && p.compositions.len() <= 8, "{} of {all}", p.views);
            if frame > 40 {
                for e in p.entries.iter().filter(|e| e.actors != 0) {
                    longest = longest.max(p.generation - e.composed);
                    drawn[(e.key.lamp >= 6) as usize] += (e.composed == p.generation) as u32;
                }
            }
        }
        // Those nearby follow more often, those far away before long.
        assert!(drawn[1] > 0 && drawn[0] > drawn[1] * 2, "{drawn:?}");
        assert!(longest < 40, "{longest}");
        // What got nowhere to be seen needs no new picture in every frame.
        p.budget.composed = 200;
        actors.iter_mut().for_each(|a| a.step = 1e-5);
        let mut some = 0;
        for frame in 241..=280 {
            actors.iter_mut().for_each(|a| a.stamp = frame);
            run(&mut p, &lights, &[], &actors);
            some += p.compositions.len();
        }
        let touched = p.entries.iter().filter(|e| e.actors != 0).count();
        assert!((3 * touched..=7 * touched).contains(&some), "{some} for {touched}");
        // When all rest, the last ones catch up and then nothing is drawn.
        for _ in 0..=LATE {
            run(&mut p, &lights, &[], &actors);
        }
        assert_eq!((p.hits, p.held, p.compositions.len()), (all, 0, 0));
        // Gone, they leave no shadow behind.
        run(&mut p, &lights, &[], &[]);
        assert!(p.entries.iter().all(|e| e.valid && e.shown_actors == 0));
    }
    #[test]
    fn actors_compose_over_held_depth() {
        let (mut p, lights, mut plants) = bed();
        let mut actor = [Caster { center: vec3(-2., 1., 1.2), half: Vec3::splat(0.4), stamp: 0, sway: 0, cut: false, step: 1. }];
        for frame in 1..20 {
            (plants[0].sway, actor[0].stamp) = (frame, frame);
            run(&mut p, &lights, &plants, &actor);
        }
        let all = p.requested;
        let mut over = 0;
        for frame in 20..60 {
            (plants[0].sway, actor[0].stamp) = (frame, frame);
            run(&mut p, &lights, &plants, &actor);
            assert_eq!((p.views, p.updates.len()), (all, 4));
            for e in &p.entries {
                assert_eq!(e.shown.map(|k| k.sway), e.drawn.map(|k| k.sway));
                assert_eq!(e.shown_actors, e.actors);
                assert!(e.actors == 0 || matches!(e.state, State::Updated | State::Composed));
                over += (e.state == State::Composed && e.shown.unwrap().sway != e.key.sway) as usize;
            }
        }
        assert!(over > 0);
        // It leaves, and one composition over the same old depth erases it.
        run(&mut p, &lights, &plants, &[]);
        assert!(p.entries.iter().all(|e| e.valid && e.shown_actors == 0));
    }
    #[test]
    fn films_hold_no_depth_and_a_moved_frame_or_atlas_keeps_it() {
        let (mut p, lights, mut plants) = bed();
        for frame in 1..20 {
            plants[0].sway = frame;
            run(&mut p, &lights, &plants, &[]);
        }
        let all = p.requested;
        // The frame moves, then the atlas: held depth moves along with both.
        plants[0].sway = 20;
        p.shift(Vec3::ZERO);
        p.resize = Some(p.edge * 2);
        assert!(look(&mut p, &lights, &plants, &[], &camera()).is_some());
        assert!(p.views == all && p.held > 0, "{} of {all}, {} held", p.views, p.held);
        // An exposure of a film shows its own four draws and nothing older.
        for frame in 21..30 {
            plants[0].sway = frame;
            p.plan(&lights, &camera(), &plants, &[], false, false, false, false, true, false);
            assert_eq!((p.views, p.updates.len(), p.held), (4, 4, 0));
        }
    }
    #[test]
    fn compact_prioritizes_visible_lights_and_never_shows_stale_faces() {
        let mut p = plan(&[("a", Shadow::Map), ("b", Shadow::Map), ("c", Shadow::None)], Tier::Compact);
        let mut lights = [lamp(22.), lamp(0.), lamp(0.)];
        let mut objects = [Caster { center: vec3(22., 0., 0.), half: Vec3::splat(1.), stamp: 1, sway: 0, cut: false, step: 1. }];
        for _ in 0..6 {
            run(&mut p, &lights, &objects, &[])
        }
        assert_eq!(p.modes[2], 2);
        assert_eq!(p.views, p.requested);
        objects[0].center = Vec3::Y;
        run(&mut p, &lights, &objects, &[]);
        assert!(p.updates.len() <= 2);
        assert!(p.entries.iter().filter(|e| !e.valid).all(|e| e.state == State::Proxy));
        lights[1].color_watts[3] = 0.;
        run(&mut p, &lights, &objects, &[]);
        assert!(p.entries.iter().filter(|e| e.valid).all(|e| e.key.lamp == 0));
        assert_eq!(p.modes[1], 0);
    }
    #[test]
    fn spot_uses_one_face_and_mask_override_bypasses_maps() {
        let mut p = plan(&[("a", Shadow::Map)], Tier::Compact);
        let mut l = lamp(0.);
        l.direction = [0., -1., 0., 0.7];
        l.cone[0] = 0.92;
        run(&mut p, &[l], &[], &[]);
        assert_eq!(p.requested, 1);
        run(&mut p, &[l], &[], &[]);
        assert_eq!(p.hits, 1);
        p.plan(&[l], &camera(), &[], &[], false, true, true, false, true, false);
        assert!(p.entries.is_empty() && p.views == 0);
        run(&mut p, &[l], &[], &[]);
        assert_eq!(p.updates.len(), 1);
        // Switching maps off keeps the tile parked, and on again it is cached.
        run(&mut p, &[l], &[], &[]);
        p.plan(&[l], &camera(), &[], &[], false, true, false, false, false, false);
        assert_eq!((p.views, p.entries.len()), (0, 1));
        run(&mut p, &[l], &[], &[]);
        assert_eq!((p.hits, p.updates.len()), (1, 0));
    }
    #[test]
    fn a_lone_spot_fills_an_atlas_of_its_own_tile() {
        let mut p = plan(&[("a", Shadow::Map)], Tier::Standard);
        let mut l = lamp(0.);
        l.pos_radius[3] = 8.;
        l.direction = [0., 0., -1., 0.7];
        l.cone[0] = 0.92;
        let at = |z: f32| {
            let eye = vec3(0., 1., z);
            Camera { eye, forward: Vec3::NEG_Z, clip: Mat4::perspective_rh(1.4, 1., 0.1, 300.) * Mat4::look_to_rh(eye, Vec3::NEG_Z, Vec3::Y), focal: 400. }
        };
        // Seen from afar it takes a small tile, which then stands where
        // the whole-atlas tile goes once the camera comes close.
        for _ in 0..3 {
            look(&mut p, &[l], &[], &[], &at(60.));
        }
        assert!(p.entries[0].tile.unwrap().size <= 128);
        for _ in 0..3 {
            look(&mut p, &[l], &[], &[], &at(2.));
        }
        let tile = p.entries[0].tile.unwrap();
        assert_eq!((p.requested, p.edge, p.wanted, tile.size, p.resizes), (1, 1024, 1024, 1024, 0));
    }
    #[test]
    fn rectangles_skip_faces_behind_them_and_plugins_get_stable_layers() {
        let mut p = plan(&[("panel", Shadow::Map)], Tier::Standard);
        let mut l = lamp(0.);
        l.direction = [0., -1., 0., 0.5];
        l.cone = [0., 0., 8. * SHAPE_RECT as f32, 0.25];
        run(&mut p, &[l], &[], &[]);
        assert!(p.entries.iter().all(|e| e.key.face != 2));
        for _ in 0..3 {
            run(&mut p, &[l], &[], &[]);
        }
        let layers = p.legacy.clone();
        assert_eq!(layers.iter().flatten().count(), 5);
        assert!(p.exports.is_empty());
        run(&mut p, &[l], &[], &[]);
        assert_eq!(p.legacy, layers);
        let (lamp, face) = layers[0].unwrap();
        assert_eq!(p.legacy_slots[lamp][face as usize], 1);
    }
    #[test]
    fn maps_off_measures_the_same_atlas_and_parks_the_previous_depth() {
        let ids = [("point", Shadow::Map), ("panel", Shadow::Map), ("spot", Shadow::Map), ("far", Shadow::Map), ("none", Shadow::None)];
        let mut lights = [lamp(0.), lamp(1.), lamp(-1.), lamp(500.), lamp(2.)];
        lights[1].direction = [0., -1., 0., 0.5];
        lights[1].cone = [0., 0., 8. * SHAPE_RECT as f32, 0.25];
        lights[2].direction = [0., -1., 0., 0.7];
        lights[2].cone[0] = 0.92;
        let (mut full, mut off) = (plan(&ids, Tier::Standard), plan(&ids, Tier::Standard));
        for p in [&mut full, &mut off] {
            for _ in 0..6 {
                run(p, &lights, &[], &[]);
            }
            assert!(p.views > 0 && p.legacy.iter().any(Option::is_some));
        }
        let tiles = |p: &Plan| p.entries.iter().filter_map(|e| Some((e.key.lamp, e.key.face, e.tile?))).collect::<Vec<_>>();
        let parked = tiles(&off);
        let far = Camera { focal: 24., ..camera() };
        let caster = Caster { center: Vec3::ZERO, half: Vec3::ONE, stamp: 12, sway: 1, step: 0., cut: true };
        for (p, maps) in [(&mut full, true), (&mut off, false)] {
            p.plan(&lights, &far, &[caster], &[caster], false, true, false, false, maps, true);
        }
        let need = |p: &Plan| (p.demand, p.wanted, p.shrink, p.resize, p.small, p.culled);
        assert_eq!(need(&off), need(&full));
        assert!(off.demand > 0 && off.culled > 0);
        assert_eq!(off.modes, full.modes);
        assert_eq!(off.nearby.touching(Vec3::ZERO, 10.).count(), 0);
        assert_eq!(tiles(&off), parked);
        assert!(off.entries.iter().all(|e| !e.valid && e.actors == 0));
        assert_eq!((off.requested, off.views, off.waiting), (0, 0, 0));
        assert!(off.legacy.iter().all(Option::is_none) && off.exports.is_empty());
        assert!(off.updates.is_empty() && off.compositions.is_empty());
        check(&off, &lights);
        run(&mut off, &lights, &[], &[]);
        assert_eq!(off.hits, parked.len());
        assert!(off.updates.is_empty() && !off.exports.is_empty());
    }
    #[test]
    fn shadow_modes_report_counts_proxy_map_none_and_inactive_lamps() {
        let mut p = plan(
            &[("mapped", Shadow::Map), ("proxied", Shadow::Proxy), ("unshadowed", Shadow::None), ("off", Shadow::Map)],
            Tier::Standard,
        );
        let mut off = lamp(4.);
        off.color_watts[3] = 0.;
        let lights = [lamp(0.), lamp(1.), lamp(2.), off, lamp(3.)];
        run(&mut p, &lights, &[], &[]);
        let modes = p.shadow_modes_report(true);
        assert_eq!(modes["total"], 5);
        assert_eq!(modes["active"], 4);
        assert_eq!(modes["inactive"], 1);
        assert_eq!(modes["map"], 1);
        assert_eq!(modes["proxy"], 2);
        assert_eq!(modes["none"], 1);
        assert_eq!(modes["mapsEnabled"], true);
        assert_eq!(modes["proxyUsesMeshTracing"], true);
        // Turning local shadow maps off counts the mapped lamp as falling back to proxy.
        p.plan(&lights, &camera(), &[], &[], false, true, false, false, false, false);
        let fallback = p.shadow_modes_report(false);
        assert_eq!(fallback["map"], 0);
        assert_eq!(fallback["proxy"], 3);
        assert_eq!(fallback["mapsEnabled"], false);
        assert_eq!(fallback["proxyUsesMeshTracing"], false);
    }
    #[test]
    fn supports_every_face_of_1024_lamps_across_uniform_and_overflow_book() {
        assert_eq!((MAX_LAMPS, VIEWS, BOOK_BYTES, TABLE_BYTES), (1024, 6144, 44_032, 10_240));
        assert_eq!(VIEW_WORDS, 20);
        // 1024 mapped spotlights (1 face each) + 200 mapped point lights -> > 1000 visible faces,
        // exercising both lamp indices >= 256 (up to 1023) and view indices >= 512.
        let ids: Vec<_> = (0..MAX_LAMPS).map(|i| (format!("l{i}"), Shadow::Map)).collect();
        let budget = Budget {
            edge: 8192,
            largest: 128,
            smallest: 64,
            preferred: 64,
            detail: 0.25,
            statics: VIEWS,
            empty: VIEWS,
            composed: 0,
            legacy: (256, 12),
        };
        let mut p = Plan::with_budget(ids, budget, 6 * MAX_LAMPS);
        let lights: Vec<Radiance> = (0..MAX_LAMPS)
            .map(|i| {
                let mut l = lamp(0.);
                let col = (i % 32) as f32 - 15.5;
                let row = if i < 512 { (i / 32) as f32 * 1.5 + 20. } else { (31 - i / 32) as f32 * 1.5 + 20. };
                let y = if i < 512 { 1. } else { 2. };
                l.pos_radius = [col, y, -row, 4.];
                l
            })
            .collect();
        // Frame 0 plans and asks to grow atlas; frame 1 resizes and fills every view.
        look(&mut p, &lights, &[], &[], &camera());
        look(&mut p, &lights, &[], &[], &camera());
        assert!(p.views > 2048 && p.views == p.requested, "{} of {} faces have a view", p.views, p.requested);
        assert!(p.overflow_faces_used, "lamps >= 256 must populate extra_faces");
        assert!(p.entries.iter().any(|e| e.valid && e.key.lamp < UNIFORM_LAMPS));
        assert!(p.entries.iter().any(|e| e.valid && e.key.lamp == MAX_LAMPS - 1));
        // Verify exact 20-word layout of extra_views matches sources.wgsl::lamp_entry_at.
        let raw_words: &[u32] = bytemuck::cast_slice(&p.extra_views);
        let last = p.views - UNIFORM_VIEWS - 1;
        let (sample, base) = (p.extra_views[last], last * VIEW_WORDS);
        let cols = sample.clip.to_cols_array();
        for k in 0..16 {
            assert_eq!(f32::from_bits(raw_words[base + k]), cols[k]);
        }
        assert_eq!(raw_words[base + 16], sample.tile);
        assert_eq!(f32::from_bits(raw_words[base + 17]), sample.near);
        assert_eq!(f32::from_bits(raw_words[base + 18]), sample.far);
        assert_eq!(f32::from_bits(raw_words[base + 19]), sample.tan);
    }
}

/// The area highlight table against quadrature of the lobe it was fitted
/// to, through the same lookup, clipping and edge sums as area.wgsl.
#[cfg(test)]
mod lobe_tests {
    use super::*;
    use glam::{DMat3, DVec3};
    const PI: f64 = std::f64::consts::PI;
    fn sat(x: f64) -> f64 {
        x.clamp(0., 1.)
    }
    /// `specular()` of main.wgsl.
    fn lobe(n: DVec3, v: DVec3, l: DVec3, rough: f64, f0: f64) -> f64 {
        let h = (v + l) / (v + l).length_squared().max(1e-6).sqrt();
        let (nh, nv, nl) = (sat(n.dot(h)), sat(n.dot(v)), sat(n.dot(l)));
        let a = (rough * rough).max(0.034);
        let distribution = a * a / (PI * (nh * nh * (a * a - 1.) + 1.).powi(2)).max(1e-4);
        let k = (rough + 1.).powi(2) * 0.125;
        let geom = 0.25 / ((nv * (1. - k) + k) * (nl * (1. - k) + k)).max(0.001);
        let fresnel = f0 + (1. - f0) * (1. - sat(v.dot(h))).powi(5);
        (fresnel * distribution * geom * nl).min(4.)
    }
    fn unpack(x: u32) -> [f64; 2] {
        [half::f16::from_bits(x as u16).to_f64(), half::f16::from_bits((x >> 16) as u16).to_f64()]
    }
    /// The inverse matrix, reflectance, its Schlick part and the clamped
    /// reflectance, as area_lobe reads them.
    fn table(rough: f64, nv: f64) -> (DMat3, f64, f64, f64) {
        let cells = lobe_cells();
        let size = lobe::SIZE;
        let at = [sat(rough) * (size - 1) as f64, (1. - sat(nv)).sqrt() * (size - 1) as f64];
        let i = [(at[0] as usize).min(size - 2), (at[1] as usize).min(size - 2)];
        let t = [at[0] - i[0] as f64, at[1] - i[1] as f64];
        let (mut m, mut e) = ([0.; 4], [0.; 3]);
        for k in 0..4 {
            let o = [k & 1, k >> 1];
            let w = (if o[0] == 1 { t[0] } else { 1. - t[0] }) * (if o[1] == 1 { t[1] } else { 1. - t[1] });
            let c = cells[(i[1] + o[1]) * size + i[0] + o[0]];
            let (a, b) = (unpack(c[0]), unpack(c[1]));
            for (j, v) in [a[0], a[1], b[0], b[1]].into_iter().enumerate() {
                m[j] += w * v;
            }
            let (r, k) = (unpack(c[2]), unpack(c[3]));
            e = [e[0] + w * r[0], e[1] + w * r[1], e[2] + w * k[0]];
        }
        (DMat3::from_cols(DVec3::new(m[0], 0., m[1]), DVec3::Y, DVec3::new(m[2], 0., m[3])), e[0], e[1], e[2])
    }
    fn poly(corners: [DVec3; 4], n: DVec3) -> DVec3 {
        let mut w = vec![];
        for i in 0..4 {
            let (e, g) = (corners[i], corners[(i + 1) % 4]);
            let (de, dg) = (e.dot(n), g.dot(n));
            if de >= 0. {
                w.push(e);
            }
            if (de >= 0.) != (dg >= 0.) {
                w.push(e + (g - e) * (de / (de - dg)));
            }
        }
        let edge = |a: DVec3, b: DVec3| {
            let c = a.cross(b);
            let s = c.length();
            if s > 1e-12 { c * (s.atan2(a.dot(b)) / s) } else { DVec3::ZERO }
        };
        (0..w.len()).map(|i| edge(w[i], w[(i + 1) % w.len()])).sum::<DVec3>() * 0.5
    }
    /// The lobe over a panel from the table, as area_gloss finds it before
    /// it divides by the diffuse light.
    fn transformed(corners: [DVec3; 4], n: DVec3, v: DVec3, rough: f64, f0: f64) -> f64 {
        let mut t1 = v - n * n.dot(v);
        if t1.length_squared() < 1e-8 {
            t1 = n.cross(if n.x.abs() > 0.9 { DVec3::Z } else { DVec3::X });
        }
        let t1 = t1.normalize();
        let t2 = n.cross(t1);
        let (inv, reflectance, schlick, clamped) = table(rough, n.dot(v));
        let local = corners.map(|c| inv * DVec3::new(c.dot(t1), c.dot(t2), c.dot(n)));
        let vector = poly(local, DVec3::Z);
        let share = vector.z.abs() / PI;
        let toward = (inv.inverse() * vector * vector.z.signum()).normalize();
        let view = DVec3::new(v.dot(t1), 0., v.dot(n));
        let weight = (1. - sat(view.dot((view + toward).normalize()))).powi(5);
        let weight = weight + (schlick / reflectance - weight) * sat(share);
        ((f0 + (1. - f0) * weight) * reflectance).min(clamped) * share
    }
    /// The lobe over a panel facing the receiver, sampled on a grid.
    fn quadrature(centre: DVec3, x: DVec3, y: DVec3, n: DVec3, v: DVec3, rough: f64, f0: f64) -> f64 {
        let (steps, normal) = (600, x.cross(y).normalize());
        let mut sum = 0.;
        for j in 0..steps {
            for i in 0..steps {
                let q = centre + x * (2. * (i as f64 + 0.5) / steps as f64 - 1.) + y * (2. * (j as f64 + 0.5) / steps as f64 - 1.);
                let (d2, l) = (q.length_squared(), q.normalize());
                sum += lobe(n, v, l, rough, f0) * l.dot(normal).abs() / d2;
            }
        }
        sum * 4. * x.length() * y.length() / (steps * steps) as f64
    }
    #[test]
    fn rectangle_highlights_match_quadrature_of_the_lobe() {
        let n = DVec3::Z;
        let mut worst: f64 = 0.;
        for (rough, f0) in [0.3, 0.5, 0.8].into_iter().flat_map(|r| [(r, 1.), (r, 0.04)]) {
            for degrees in [0., 35., 60.] {
                let theta = f64::to_radians(degrees);
                let v = DVec3::new(theta.sin(), 0., theta.cos());
                let r = DVec3::new(-v.x, 0., v.z);
                // Panels 2 m away about the mirror direction and beside it,
                // facing the receiver.
                for (offset, half) in [(0., [0.4, 0.2]), (0.35, [0.3, 0.6]), (-0.5, [0.8, 0.8])] {
                    let centre = (r + DVec3::new(0., offset, 0.)).normalize() * 2.;
                    let x = centre.cross(DVec3::Y).normalize() * half[0];
                    let y = centre.cross(x).normalize() * half[1];
                    let corners = [centre + x + y, centre - x + y, centre - x - y, centre + x - y];
                    let fitted = transformed(corners, n, v, rough, f0);
                    let exact = quadrature(centre, x, y, n, v, rough, f0);
                    let error = (fitted / exact - 1.).abs();
                    worst = worst.max(error);
                    // A transformed cosine follows GGX's shape to within
                    // about a tenth: 6 to 13 percent low at roughness 0.3.
                    // A transformed cosine follows the lobe's shape to within
                    // about a tenth, 15 percent at 60 degrees on a rough
                    // surface. A metal's peak at roughness 0.3 is clamped
                    // flat, which the cosine does not follow: within a quarter.
                    let limit = if f0 == 1. && rough < 0.4 { 0.25 } else { 0.16 };
                    assert!(error < limit, "roughness {rough}, f0 {f0} at {degrees} degrees, offset {offset}: {fitted} against {exact}");
                }
            }
        }
        eprintln!("largest error {worst:.3}");
    }
    #[test]
    fn a_source_wider_than_the_lobe_returns_its_reflectance() {
        // A panel that fills the upper hemisphere's useful part, against
        // quadrature over the hemisphere: there the Schlick part of the
        // table, the lobe's mean, sets the Fresnel factor.
        let n = DVec3::Z;
        let corners = [DVec3::new(40., 40., 1.), DVec3::new(-40., 40., 1.), DVec3::new(-40., -40., 1.), DVec3::new(40., -40., 1.)];
        for (rough, f0) in [(0.3, 0.04), (0.6, 0.04), (1., 0.04), (0.6, 1.)] {
            for degrees in [0., 45., 70.] {
                let theta = f64::to_radians(degrees);
                let v = DVec3::new(theta.sin(), 0., theta.cos());
                let steps = 1200;
                let mut exact = 0.;
                for j in 0..steps {
                    for i in 0..steps {
                        let polar = (j as f64 + 0.5) / steps as f64 * PI / 2.;
                        let azimuth = (i as f64 + 0.5) / steps as f64 * 2. * PI;
                        let l = DVec3::new(polar.sin() * azimuth.cos(), polar.sin() * azimuth.sin(), polar.cos());
                        if 40. * l.z >= l.x.abs().max(l.y.abs()) {
                            exact += lobe(n, v, l, rough, f0) * polar.sin();
                        }
                    }
                }
                exact *= PI * PI / (steps * steps) as f64;
                let fitted = transformed(corners, n, v, rough, f0);
                assert!((fitted / exact - 1.).abs() < 0.1, "roughness {rough}, f0 {f0} at {degrees}: {fitted} against {exact}");
            }
        }
    }
    #[test]
    fn the_table_is_whole() {
        for c in lobe::CELLS {
            assert!(c.iter().all(|v| v.is_finite()));
            // Reflectance near or below one, of which the Schlick part is a
            // share, and the clamp only takes away.
            assert!(c[4] > 0. && c[4] < 1.3 && c[5] >= 0. && c[5] <= c[4] && c[6] <= c[4] * 1.001, "{c:?}");
        }
        assert_eq!(BOOK_BYTES % 16, 0);
        assert_eq!(TABLE_BYTES % 16, 0);
        // A quarter of each uniform binding stays free for what comes next.
        assert!(BOOK_BYTES < 65536 * 3 / 4, "{BOOK_BYTES}");
        assert!(TABLE_BYTES < 65536 * 3 / 4, "{TABLE_BYTES}");
    }
}
