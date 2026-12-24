//! What stands around a lamp of a cell that is not live. No shadow map shows
//! it and the scene holds no boxes of it, so each of these lamps carries a
//! small table: how far its light goes in every direction, and how much of it
//! gets past what stands there. A window or a door lets light out that way.
use glam::{Mat4, Vec3};

/// Directions along each edge of a table. Matches `lamp_reach` in sources.wgsl.
const SIDE: usize = 16;
/// Rays along each edge of a direction.
const RAYS: usize = 2;
/// Words of a table, two directions in each.
pub(crate) const WORDS: usize = SIDE * SIDE / 2;
/// Tables that the light list has room for.
pub(crate) const MOST: usize = 512;
/// Marks a lamp with a table in `Frame::shadow_slots`, over the number of the
/// table and beside its shadow mode.
pub(crate) const FLAG: u32 = 8 << 24;
/// Something smaller than the first that comes closer to a lamp than the
/// second, in metres, is what holds it.
const HOLDER: [f32; 2] = [1., 0.3];
/// What ends less than this many metres above the ground stands on it, and
/// goes on that many below. See `Wall::rooted`.
const ROOT: [f32; 2] = [0.5, 4.];

pub(crate) type Table = [u32; WORDS];

/// A box that lets no light through, wherever it is turned.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Wall {
    /// From its own axes into metres of the cell, and back.
    place: Mat4,
    into: Mat4,
    lo: Vec3,
    hi: Vec3,
    middle: Vec3,
    radius: f32,
    /// Its longest way through, without what `rooted` adds.
    size: f32,
    /// The height of its lower end, if it goes on below the ground.
    foot: Option<f32>,
}
impl Wall {
    pub(crate) fn new(place: Mat4, lo: Vec3, hi: Vec3) -> Option<Self> {
        let into = place.inverse();
        let middle = place.transform_point3((lo + hi) * 0.5);
        let corner = |k: usize| place.transform_point3(Vec3::from_array(std::array::from_fn(|i| if k >> i & 1 == 0 { lo[i] } else { hi[i] })));
        let radius = (0..8).map(|k| corner(k).distance(middle)).fold(0., f32::max);
        (into.is_finite() && radius.is_finite() && radius > 0.).then_some(Self { place, into, lo, hi, middle, radius, size: radius * 2., foot: None })
    }
    /// The same one going on below the `ground` if it stands on it. A table has
    /// few directions, and the ones just below a foot would let light out all
    /// around a house.
    pub(crate) fn rooted(self, ground: impl Fn(f32, f32) -> f32) -> Self {
        let axes = [Vec3::X, Vec3::Y, Vec3::Z].map(|a| self.place.transform_vector3(a));
        let Some(k) = (0..3).find(|&k| axes[k].y.abs() > 0.95 * axes[k].length()) else { return self };
        let foot = self.middle.y - axes[k].y.abs() * (self.hi[k] - self.lo[k]) * 0.5;
        if foot - ground(self.middle.x, self.middle.z) > ROOT[0] {
            return self;
        }
        let (mut lo, mut hi) = (self.lo, self.hi);
        let more = ROOT[1] / axes[k].length();
        if axes[k].y > 0. { lo[k] -= more } else { hi[k] += more }
        Self::new(self.place, lo, hi).map_or(self, |w| Self { size: self.size, foot: Some(foot), ..w })
    }
    /// How far a ray of length 1 goes until it meets this from outside.
    pub(crate) fn meets(&self, at: Vec3, d: Vec3) -> Option<f32> {
        let (start, turned) = (self.into.transform_point3(at), self.into.transform_vector3(d));
        let inv = Vec3::select(turned.abs().cmplt(Vec3::splat(1e-9)), Vec3::splat(1e9), turned.recip());
        let (a, b) = ((self.lo - start) * inv, (self.hi - start) * inv);
        let (near, end) = (a.min(b).max_element(), a.max(b).min_element());
        (near > 0. && end >= near).then_some(near)
    }
    /// How far light goes along a direction until it meets this. Below the
    /// foot that is how far the foot itself is, the last thing in front of it.
    fn stops(&self, at: Vec3, d: Vec3) -> Option<f32> {
        let near = self.meets(at, d)?;
        let met = at + d * near;
        Some(self.foot.filter(|&y| met.y < y).map_or(near, |y| met.with_y(y).distance(at).min(near)))
    }
    /// Whether it can stand in the way of a lamp there.
    fn blocks(&self, at: Vec3, reach: f32) -> bool {
        if self.middle.distance(at) - self.radius >= reach {
            return false;
        }
        let own = self.into.transform_point3(at);
        let nearest = own.clamp(self.lo, self.hi);
        // A lamp inside a box shows that the box is hollow.
        nearest != own && (self.size > HOLDER[0] || self.place.transform_point3(nearest).distance(at) > HOLDER[1])
    }
}

/// The direction in the middle of a ray's part of the table.
fn direction(x: usize, y: usize) -> Vec3 {
    let at = |v: usize| (v as f32 + 0.5) / (SIDE * RAYS) as f32 * 2. - 1.;
    let (x, z) = (at(x), at(y));
    let up = 1. - x.abs() - z.abs();
    let fold = (-up).max(0.);
    Vec3::new(x - fold.copysign(x), up, z - fold.copysign(z)).normalize()
}

/// The table of a lamp, or `None` when nothing stands within its reach.
pub(crate) fn table(at: Vec3, reach: f32, walls: &[Wall]) -> Option<Box<Table>> {
    const N: usize = SIDE * RAYS;
    let rays: Vec<Vec3> = (0..N * N).map(|i| direction(i % N, i / N)).collect();
    let mut met = vec![reach; N * N];
    for wall in walls.iter().filter(|w| w.blocks(at, reach)) {
        let to = wall.middle - at;
        let far = to.length();
        // Cosine of the angle under which it is seen.
        let edge = if far > wall.radius { (1. - (wall.radius / far).powi(2)).sqrt() * far } else { f32::MIN };
        for (met, &d) in met.iter_mut().zip(&rays) {
            if d.dot(to) >= edge && let Some(near) = wall.stops(at, d) {
                *met = met.min(near);
            }
        }
    }
    if met.iter().all(|&t| t >= reach) {
        return None;
    }
    let mut out = Box::new([0u32; WORDS]);
    for i in 0..SIDE * SIDE {
        let rays = (0..RAYS * RAYS).map(|k| met[(i / SIDE * RAYS + k / RAYS) * N + i % SIDE * RAYS + k % RAYS]);
        let first = rays.clone().fold(reach, f32::min);
        let open = rays.filter(|&t| t >= reach).count() as f32 / (RAYS * RAYS) as f32;
        let packed = (first / reach * 255.) as u32 | ((open * 255.) as u32) << 8;
        out[i / 2] |= packed << (16 * (i % 2));
    }
    Some(out)
}
