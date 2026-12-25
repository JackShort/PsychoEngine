//! Maps that make a cheap mesh look like a detailed one.
//!
//! `sheet` finds the place on the cheap mesh that every texel shows. `cage`
//! says how far out a ray starts there and how far in it looks. The ray meets
//! the detailed surface, and `maps` keeps what the texel must know about it.
//!
//! Rays run against the smooth normal of the cheap mesh, the mean around each
//! point whatever its edges, so there is no gap between two faces where
//! nothing is seen. The normal map is written in the frame that the player
//! reads it in: normals and tangents in steps of 1/127, joined across the
//! triangle and made square at each pixel.
mod cage;
mod maps;
mod sheet;
mod unfold;
mod vertex;
#[cfg(test)]
mod tests;

pub use maps::{Look, Map, Picture};
pub use unfold::{frames, unfold};

use crate::kernel::{
    fault::{Fault, Result},
    finish::ray::Scene,
    mesh::Mesh,
};
use glam::{Vec2, Vec3};
use std::collections::BTreeMap;

/// What a detailed mesh shows at a place of a triangle, seen over so many
/// metres.
pub type Paint<'a> = dyn Fn(usize, [f32; 2], f32) -> Look + Sync + 'a;
/// Whether a material of the cheap mesh, named first, may show one of the
/// detailed mesh.
pub type Kin<'a> = dyn Fn(u32, u32) -> bool + Sync + 'a;
/// A detailed mesh, in the space of the cheap one.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub mesh: &'a Mesh,
    pub paint: Option<&'a Paint<'a>>,
    /// Without it every material may show every other.
    pub kin: Option<&'a Kin<'a>>,
}
#[derive(Clone, Debug)]
pub struct Ask {
    /// Texels along each side, a power of two.
    pub size: usize,
    pub maps: Vec<Map>,
    /// The UV set of the cheap mesh. The first one when there is no name.
    pub uv: Option<String>,
    /// Only triangles with these materials. All when empty.
    pub slots: Vec<u32>,
    /// How far outside the cheap surface rays start, in metres. Without a
    /// number each place gets what the gap there needs.
    pub extrude: Option<f32>,
    /// Surfaces that lie over one another within this distance are one, of
    /// which the outermost shows, such as tiles over boards.
    pub layers: f32,
    /// How far inside it they still look.
    pub reach: Option<f32>,
    /// Samples along each side of a texel.
    pub fine: usize,
    /// Rays for each texel that look for open sky.
    pub rays: u32,
    /// Nothing further than this shades a place.
    pub far: Option<f32>,
    /// The same for the cavity map, which is about fine detail.
    pub near: Option<f32>,
}
impl Default for Ask {
    fn default() -> Self {
        Self { size: 1024, maps: vec![Map::Normal], uv: None, slots: vec![], extrude: None, layers: 0., reach: None, fine: 2, rays: 64, far: None, near: None }
    }
}
/// How the rays fared. Shares are of the texels that show a triangle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Share of the image that triangles cover.
    pub filled: f32,
    /// Rays that met nothing. The nearest place of the surface stands in.
    pub missed: f32,
    /// How far that nearest place was at most, in metres.
    pub away: f32,
    /// Rays that only met the inner side of a surface.
    pub back: f32,
    /// Normals that lean too far from the cheap surface for a normal map.
    pub steep: f32,
    /// Texels that show two places of the cheap mesh.
    pub shared: f32,
    /// Share of the detailed surface that lies outside the cage.
    pub beyond: f32,
    /// Share of the triangles whose UVs leave the image.
    pub outside: f32,
    /// The furthest that rays start outside and look inside, in metres.
    pub extrude: f32,
    pub reach: f32,
    /// Metres along the side of a texel, on average.
    pub texel: f32,
    /// Metres of hard edges without a seam in the UVs.
    pub unsplit: f32,
    /// Where most rays went wrong, the worst first.
    pub worst: Vec<Spot>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub at: Vec3,
    /// The way the cheap surface faces there.
    pub out: Vec3,
    /// Share of the rays of this triangle that met nothing or an inner side.
    pub share: f32,
}
pub struct Baked {
    pub maps: BTreeMap<Map, Picture>,
    pub report: Report,
}
/// Numbers for the vertices of a mesh, as many as the map has channels. None
/// for a vertex that no wanted triangle has.
pub struct Corners {
    pub maps: BTreeMap<Map, Vec<Option<[f32; 4]>>>,
    pub report: Report,
}
/// How a layout uses the image, all as shares.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub filled: f32,
    /// Texels that show two places.
    pub shared: f32,
    /// Triangles that leave the image.
    pub outside: f32,
}

/// All detailed meshes as one list of triangles.
struct High<'a> {
    list: &'a [Source<'a>],
    /// The number of the first triangle of each.
    first: Vec<u32>,
    scene: Scene,
}
impl<'a> High<'a> {
    fn new(list: &'a [Source<'a>]) -> Self {
        let mut first = vec![];
        let mut all = vec![];
        for s in list {
            first.push(all.len() as u32);
            all.extend(s.mesh.triangles.iter().map(|t| t.map(|i| s.mesh.positions[i as usize])));
        }
        Self { list, first, scene: Scene::new(&all) }
    }
    fn own(&self, triangle: u32) -> (&Source<'a>, usize) {
        let k = self.first.partition_point(|&f| f <= triangle) - 1;
        (&self.list[k], (triangle - self.first[k]) as usize)
    }
    /// Whether a cheap material may show this triangle.
    fn kin(&self, material: u32, triangle: u32) -> bool {
        let (s, t) = self.own(triangle);
        s.kin.is_none_or(|kin| kin(material, s.mesh.material(t)))
    }
}

/// The numbers a graphics card has after it reads a direction of four bytes.
fn stored(v: Vec3) -> Vec3 {
    (v * 127.).round() / 127.
}
/// The cheap mesh with the UVs and frames that the picture is for.
fn target(low: &Mesh, name: Option<&str>) -> Result<Mesh> {
    let names = || low.uvs.iter().map(|u| u.name.as_str()).collect::<Vec<_>>().join(", ");
    let at = match name {
        _ if low.uvs.is_empty() => None,
        None => Some(0),
        Some(n) => Some(low.uvs.iter().position(|u| u.name == n).ok_or_else(|| Fault::new("bake_uvs", format!("The mesh has no UV set `{n}`. It has {}.", names())).fix("name one of these, or leave `uv` out for the first"))?),
    };
    let Some(at) = at else {
        return Err(Fault::new("bake_uvs", "The cheap mesh has no UVs, so its texels have no place.").fix("give it UVs first, or let the baker unwrap it"));
    };
    let mut out = low.clone();
    out.uvs.swap(0, at);
    out.uvs.truncate(1);
    if out.normals.is_empty() {
        return Err(Fault::new("bake_normals", "The cheap mesh has no normals.").fix("make them first, from an angle or a list of hard edges"));
    }
    if at != 0 || out.tangents.is_empty() {
        out.make_tangents()?;
    }
    out.normals.iter_mut().for_each(|n| *n = stored(*n));
    out.tangents.iter_mut().for_each(|t| *t = stored(t.truncate()).extend(t.w));
    Ok(out)
}
/// Unit axes at a place of a triangle, as the player makes them: the normal,
/// along +U, and up the image.
fn frame(mesh: &Mesh, triangle: usize, at: [f32; 2]) -> [Vec3; 3] {
    let tri = mesh.triangles[triangle].map(|i| i as usize);
    let w = [1. - at[0] - at[1], at[0], at[1]];
    let n: Vec3 = (0..3).map(|k| mesh.normals[tri[k]] * w[k]).sum();
    let n = n.normalize_or(Vec3::Y);
    let t: glam::Vec4 = if mesh.tangents.is_empty() { glam::Vec4::ZERO } else { (0..3).map(|k| mesh.tangents[tri[k]] * w[k]).sum() };
    let along = t.truncate() - n * n.dot(t.truncate());
    if t.w.abs() > 0.5 && along.length_squared() > 1e-12 {
        let along = along.normalize();
        return [n, along, n.cross(along) * t.w.signum()];
    }
    // The player then goes by how the UVs run over the triangle.
    let p = tri.map(|i| mesh.positions[i]);
    let uv = mesh.uvs.first().map_or([Vec2::ZERO; 3], |u| tri.map(|i| u.at[i]));
    let (e1, e2, d1, d2) = (p[1] - p[0], p[2] - p[0], uv[1] - uv[0], uv[2] - uv[0]);
    let r = d1.perp_dot(d2);
    let along = (e1 * d2.y - e2 * d1.y) * if r < 0. { -1. } else { 1. };
    let along = (along - n * n.dot(along)).try_normalize().unwrap_or_else(|| n.any_orthonormal_vector());
    let up = (e1 * d2.x - e2 * d1.x) * if r < 0. { -1. } else { 1. };
    [n, along, n.cross(along) * if n.cross(along).dot(up) < 0. { -1. } else { 1. }]
}

fn check(sources: &[Source], ask: &Ask) -> Result<()> {
    if sources.iter().all(|s| s.mesh.is_empty()) {
        return Err(Fault::new("bake_source", "The detailed side has no triangles.").fix("name a model with a surface"));
    }
    for (name, x) in [("extrude", ask.extrude), ("reach", ask.reach), ("far", ask.far), ("near", ask.near)] {
        if x.is_some_and(|x| !x.is_finite() || x < 0.) {
            return Err(Fault::new("bake_distance", format!("`{name}` must be a distance in metres, zero or more.")).fix(format!("{{ {name}: 0.02 }}")));
        }
    }
    Ok(())
}
fn taken<'a>(low: &'a Mesh, slots: &'a [u32]) -> Result<impl Fn(usize) -> bool + Sync + 'a> {
    let taken = move |t: usize| slots.is_empty() || slots.contains(&low.material(t));
    if !(0..low.triangles.len()).any(&taken) {
        return Err(Fault::new("bake_target", "No triangle of the cheap mesh has the materials you asked for.").fix("leave the materials out to bake all of them"));
    }
    Ok(taken)
}
/// How the texture coordinates of some materials would use an image.
pub fn room(mesh: &Mesh, uv: Option<&str>, slots: &[u32], size: usize) -> Result<Room> {
    let mesh = target(mesh, uv)?;
    let sheet = sheet::Sheet::new(&mesh, size, 2, &taken(&mesh, slots)?);
    let (mut on, mut shared) = (0, 0);
    for t in (0..sheet.tiles()).map(|k| sheet.tile(k)) {
        on += t.on.iter().filter(|o| **o).count();
        shared += t.shared;
    }
    Ok(Room { filled: on as f32 / (size * size) as f32, shared: shared as f32 / on.max(1) as f32, outside: sheet.outside })
}
/// Numbers for the vertices instead of an image, chosen so that what lies
/// between them comes nearest to the detailed surface.
pub fn vertices(low: &Mesh, sources: &[Source], ask: &Ask) -> Result<Corners> {
    check(sources, ask)?;
    let mut low = low.clone();
    if low.normals.is_empty() {
        return Err(Fault::new("bake_normals", "The cheap mesh has no normals.").fix("make them first, from an angle or a list of hard edges"));
    }
    low.normals.iter_mut().for_each(|n| *n = stored(*n));
    let taken = taken(&low, &ask.slots)?;
    let high = High::new(sources);
    let cage = cage::Cage::new(&low, &high, ask);
    Ok(maps::corners(&low, &high, &cage, ask, &taken))
}

/// Make the maps of one image. The answer depends on nothing but the input,
/// whatever the number of threads.
pub fn bake(low: &Mesh, sources: &[Source], ask: &Ask) -> Result<Baked> {
    if !ask.size.is_power_of_two() || !(16..=8192).contains(&ask.size) {
        return Err(Fault::new("bake_size", format!("An image of {} texels along a side cannot be made.", ask.size)).fix("64, 128, 256, 512, 1024, 2048 or 4096"));
    }
    check(sources, ask)?;
    let low = target(low, ask.uv.as_deref())?;
    let taken = taken(&low, &ask.slots)?;
    let high = High::new(sources);
    let cage = cage::Cage::new(&low, &high, ask);
    let sheet = sheet::Sheet::new(&low, ask.size, ask.fine.clamp(1, 8), &taken);
    maps::make(&low, &high, &cage, &sheet, ask)
}
