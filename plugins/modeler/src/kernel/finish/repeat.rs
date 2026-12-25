//! Large surfaces that repeat a fine image of their own.
//!
//! One image for a whole house gives each brick a few texels. A model that
//! large therefore keeps only its small pieces in the shared image. Every wide
//! face of a patterned material shows a square of its pattern again and again
//! instead, as sharp as on a small prop. Dirt and the differences between
//! boards do not repeat: they tint the corners of the triangles, which
//! multiply the image in every glTF viewer and in the engine. Faces are split
//! where dirt needs more corners.
//!
//! The image is the same pattern in space, cut by a plane, with every wave
//! stretched so that it meets itself at the rim (see `noise::Spot`). Bricks
//! start at the same corner as in the shared image, so courses run on from a
//! wide wall into its narrow reveals.
use super::{
    decal::Outline,
    form::{Form, Piece, Sky},
    image::{Image, Raw},
    noise::{Spot, cloud, random},
    surface::{Family, Recipe, Site},
};
use crate::kernel::{
    check::PIECES,
    model::{Model, Part, Target},
    shade::{facets, mates},
    solid::{Solid, SurfaceKind},
    unwrap::Chart,
};
use glam::{DVec2, DVec3, Mat3, Vec2, Vec3};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

/// A model whose texels would cover more than this repeats its large surfaces.
const COARSE: f64 = 0.010;
/// A face at least this wide and this long repeats an image.
const LEAST: [f64; 2] = [0.08, 0.25];
/// Sides longer than this are split where dirt bends along them, and sides
/// longer than `LONG` in any case, because dirt may hide between their ends.
const SPLIT: f64 = 0.35;
const LONG: f64 = 1.8;
/// A share of dirt that shows.
const NOTICE: f32 = 0.08;
const ROUNDS: usize = 7;
/// Room above the image's colour, so that a tint can also lighten.
const HEAD: f32 = 1.15;

/// One image that repeats, for one material.
#[derive(Clone, Debug)]
pub struct Tile {
    pub material: u32,
    /// For faces that look up or down, where the material lies differently.
    pub level: bool,
    /// Metres that the image covers.
    pub size: [f32; 2],
    /// Multiplies the image. Materials that differ only in colour share one.
    pub color: Vec3,
    pub image: Arc<Image>,
}
/// The faces of one part that repeat an image.
#[derive(Clone, Debug, Default)]
pub struct Coat {
    /// For each triangle, one more than its place in the list of tiles, or
    /// zero for the shared image.
    pub of: Vec<u16>,
    /// A linear tint for the corners of each triangle.
    pub tint: Vec<[[u8; 3]; 3]>,
}

/// Whether a model with this much textured surface, in square metres, would
/// come out too coarse. Its quality does not matter, so that every build of a
/// model has the same materials.
pub fn coarse(area: f64) -> bool {
    (area / 0.5).sqrt() / 1024. > COARSE
}

/// How far a pattern goes before it repeats, in metres at life size, for the
/// materials that have one. Whole bricks, tiles and boards fit in it.
fn turn(family: Family) -> Option<Vec2> {
    use Family::*;
    Some(match family {
        Plain | Glass | Paint | Plastic | Skin | Bone => return None,
        Brick => Vec2::new(1.8, 1.8),
        Rooftile => Vec2::new(1.65, 1.8),
        Wood | Oak | Walnut => Vec2::new(3.04, BOARD * 4.),
        Fabric => Vec2::splat(0.4704),
        Leather | Carbon => Vec2::splat(0.768),
        Concrete | Stone | Plaster | Foliage => Vec2::splat(1.8),
        _ => Vec2::splat(1.2),
    })
}
const BOARD: f32 = 0.19;
fn wood(f: Family) -> bool {
    matches!(f, Family::Wood | Family::Oak | Family::Walnut)
}
/// Patterns that follow each piece and not the whole model.
fn grained(f: Family) -> bool {
    !matches!(f, Family::Brick | Family::Rooftile | Family::Concrete | Family::Stone | Family::Plaster | Family::Foliage | Family::Rust | Family::Ceramic | Family::Rubber | Family::Leather)
}
/// Patterns that only shade the material's own colour, so that one image does
/// for every colour. The rest of the open wear would show other colours.
fn shades(r: &Recipe) -> bool {
    use Family::*;
    matches!(r.family, Wood | Oak | Walnut | Ceramic | Plaster | Concrete | Fabric | Leather) && r.wear <= 0.35
}
/// What to paint for a material, and the colour that turns it into the
/// material's own.
pub fn undyed(recipe: &Recipe) -> (Recipe, Vec3) {
    let mut r = recipe.clone();
    // Dirt lies on the corners, not in the image.
    if !shades(&r) {
        return (r, Vec3::ONE);
    }
    let pale = Vec3::splat(r.look.color.max_element().max(0.6));
    let color = r.look.color / pale;
    r.look.color = pale;
    (r, color)
}
/// Whether faces that look up or down show another side of the material.
fn laid(f: Family) -> bool {
    f == Family::Brick
}

/// Whether wide faces of this material would repeat an image, but may not:
/// one image can not hold what only one place shows.
pub fn held(model: &Model, recipes: &[Recipe], i: usize) -> bool {
    turn(recipes[i].family).is_some() && (!recipes[i].layers.is_empty() || model.materials[i].anisotropy.is_some())
}
/// Which materials of a large model are held back, and what to do about it.
pub fn held_back(model: &Model, recipes: &[Recipe], masks: bool) -> Option<String> {
    let used: BTreeSet<u32> = model.parts.iter().flat_map(|p| (0..p.solid.triangles.len()).filter_map(|t| paint(p, t))).collect();
    let held = |i: usize| if masks { turn(recipes[i].family).is_some() } else { held(model, recipes, i) };
    let names: Vec<String> = used.iter().map(|&m| m as usize).filter(|&i| i < recipes.len() && held(i)).map(|i| format!("\"{}\"", model.materials[i].name)).collect();
    if names.is_empty() {
        return None;
    }
    let names = names.join(", ");
    Some(if masks {
        format!("Exported masks need every face in one image, so wide faces of {names} do not repeat a sharp one of their own. Leave finish({{ masks }}) out, or make those faces a model of their own.")
    } else {
        format!("Layers and anisotropy need a place in the shared image, so wide faces of {names} do not repeat a sharp one of their own. Give those faces a material without them, where dirt still gathers, and keep the layers for smaller parts.")
    })
}
/// Which materials may repeat an image: the ones that cover most, as long as a
/// jointed model keeps few enough pieces to be placed.
pub fn chosen(model: &Model, recipes: &[Recipe]) -> Vec<bool> {
    let bodies = model.bodies();
    let lead = |i: usize| bodies.iter().position(|b| *b == bodies[i]) == Some(i);
    // The same count as the check for too many pieces.
    let apart = model.skeleton.is_some() || model.clips.iter().flat_map(|c| &c.tracks).any(|t| matches!(t.target, Target::Part(i) if !lead(i)));
    let mut used: BTreeSet<(usize, Option<u32>)> = BTreeSet::new();
    let mut area = vec![0f64; recipes.len()];
    for (i, p) in model.parts.iter().enumerate() {
        let body = if apart { i } else { bodies[i] };
        for t in 0..p.solid.triangles.len() {
            let m = paint(p, t);
            used.insert((body, m));
            if let Some(a) = m.and_then(|m| area.get_mut(m as usize)) {
                *a += p.solid.cross(t).length();
            }
        }
    }
    let mut order: Vec<usize> = (0..recipes.len()).filter(|&i| area[i] > 0. && turn(recipes[i].family).is_some() && !held(model, recipes, i)).collect();
    order.sort_by(|&a, &b| area[b].total_cmp(&area[a]).then(a.cmp(&b)));
    let jointed = bodies.iter().any(|b| *b > 0);
    let mut room = if jointed { PIECES } else { PIECES * 4 }.saturating_sub(used.len());
    let mut out = vec![false; recipes.len()];
    for i in order {
        let on = used.iter().filter(|u| u.1 == Some(i as u32)).count();
        let more = on * if laid(recipes[i].family) { 2 } else { 1 };
        if more <= room {
            room -= more;
            out[i] = true;
        }
    }
    out
}

fn paint(part: &Part, t: usize) -> Option<u32> {
    part.solid.surfaces[part.solid.owner[t] as usize].material.or(part.material)
}

/// Which charts of a part repeat an image. Bones bend a surface, and signs
/// need an image that does not repeat, so those keep the shared one.
pub fn loose(part: &Part, form: &Form, recipes: &[Recipe], chosen: &[bool], decals: &[Outline], weight: f64, chart: &Chart) -> bool {
    let solid = &part.solid;
    let size = chart.outline.iter().flatten().fold(DVec2::ZERO, |m, &p| m.max(p)) / weight;
    if size.min_element() < LEAST[0] || size.max_element() < LEAST[1] {
        return false;
    }
    let (mut real, mut off, mut end) = (0., 0., 0.);
    for (&t, uv) in chart.triangles.iter().zip(&chart.uv) {
        let t = t as usize;
        let Some(r) = paint(part, t).filter(|&m| chosen.get(m as usize) == Some(&true)).map(|m| &recipes[m as usize]) else { return false };
        let area = solid.cross(t).length() * 0.5;
        let flat = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]) * 0.5 / (weight * weight);
        real += area;
        off += (flat - area).abs();
        // A board's end shows rings, which no other face has. What is wider
        // than any board is no end.
        let n = form.pieces[form.of[t] as usize].turn * solid.normal(t).as_vec3();
        end += if wood(r.family) && n.x.abs() > 0.6 && size.max_element() < 0.5 { area } else { 0. };
    }
    off < real * 0.15
        && end < real * 0.3
        && !chart.triangles.iter().any(|&t| {
            let (n, c) = (solid.normal(t as usize).as_vec3(), solid.corners(t as usize).map(|p| p.as_vec3()));
            decals.iter().any(|d| d.touches(c, n))
        })
}

/// Where a point of a face lies in its material's pattern: along and up, in
/// metres.
fn place(r: &Recipe, piece: &Piece, p: Vec3, n: Vec3) -> Vec2 {
    if grained(r.family) {
        let (p, n) = (piece.turn * (p - piece.center), piece.turn * n);
        let along = if n.x.abs() < 0.7 { Vec3::X } else { Vec3::Y };
        let along = (along - n * along.dot(n)).normalize_or(Vec3::X);
        return Vec2::new(p.dot(along), p.dot(n.cross(along)));
    }
    let steep = (1. - n.y * n.y).max(0.).sqrt();
    if steep < 0.2 {
        return Vec2::new(p.x, if n.y > 0. { -p.z } else { p.z });
    }
    // Courses stay level, and up a slope they follow its own length.
    Vec2::new(p.dot(Vec3::Y.cross(n) / steep), p.y / steep)
}

/// The part's coat, with the corners of its repeating triangles in `uvs`.
/// `wanted` collects the images that are needed.
pub fn lay(part: &Part, form: &Form, recipes: &[Recipe], charts: &[Chart], loose: &[bool], uvs: &mut [[[f32; 2]; 3]], wanted: &mut Vec<(u32, bool)>) -> Vec<u16> {
    let solid = &part.solid;
    let mut of = vec![0u16; solid.triangles.len()];
    let (facet, _) = facets(solid, &mates(solid));
    for (chart, _) in charts.iter().zip(loose).filter(|(_, l)| **l) {
        // One chart may hold flush faces of several materials and pieces.
        let mut groups: BTreeMap<(u32, u32, u32), Vec<usize>> = BTreeMap::new();
        for (k, &t) in chart.triangles.iter().enumerate() {
            let Some(m) = paint(part, t as usize) else { continue };
            let piece = if grained(recipes[m as usize].family) { form.of[t as usize] } else { 0 };
            // Beams joined into one frame are each still a beam, and a flat
            // face belongs to one of them.
            let on = solid.owner[t as usize];
            let own = match solid.surfaces[on as usize].kind {
                _ if !wood(recipes[m as usize].family) => 0,
                SurfaceKind::Flat => facet[t as usize] + 1 + solid.surfaces.len() as u32,
                _ => on + 1,
            };
            groups.entry((m, piece, own)).or_default().push(k);
        }
        for ((m, _, own), list) in groups {
            group(part, form, &recipes[m as usize], [m, own], chart, &list, uvs, &mut of, wanted);
        }
    }
    of
}

/// Which way the grain of a face runs: along its longer side when it clearly
/// has one, else along the grain of its piece, which `spin` stands for.
fn along<'a>(spin: DVec2, faces: impl Iterator<Item = &'a [DVec2; 3]> + Clone) -> DVec2 {
    // The middles of its sides stand for a triangle's second moments exactly.
    let points = || faces.clone().flat_map(|c| {
        let area = (c[1] - c[0]).perp_dot(c[2] - c[0]).abs();
        [(c[0] + c[1]) * 0.5, (c[1] + c[2]) * 0.5, (c[2] + c[0]) * 0.5].map(|p| (p, area))
    });
    let (sum, total) = points().fold((DVec2::ZERO, 0.), |(s, t), (p, a)| (s + p * a, t + a));
    let middle = sum / total.max(1e-30);
    let [xx, xy, yy] = points().fold([0.; 3], |[xx, xy, yy], (p, a)| {
        let q = p - middle;
        [xx + q.x * q.x * a, xy + q.x * q.y * a, yy + q.y * q.y * a]
    });
    let (half, turn) = ((xx + yy) * 0.5, DVec2::new((xx - yy) * 0.5, xy));
    let (long, short) = (half + turn.length(), (half - turn.length()).max(1e-30));
    // Half as long again as wide.
    if long < short * 2.25 {
        return spin;
    }
    let (s, c) = libm::sincos(0.5 * libm::atan2(turn.y, turn.x));
    let way = DVec2::new(c, -s);
    let way = if way.dot(spin) < 0. { -way } else { way };
    // Straight beams follow the axes of the piece exactly.
    [spin, spin.perp(), -spin.perp()].into_iter().find(|x| x.dot(way) > 0.98).unwrap_or(way)
}

/// Lay the triangles `list` of a chart on the pattern of their material.
#[allow(clippy::too_many_arguments)]
fn group(part: &Part, form: &Form, r: &Recipe, [m, own]: [u32; 2], chart: &Chart, list: &[usize], uvs: &mut [[[f32; 2]; 3]], of: &mut [u16], wanted: &mut Vec<(u32, bool)>) {
    let Some(turn) = turn(r.family) else { return };
    let solid = &part.solid;
    let piece = &form.pieces[form.of[chart.triangles[list[0]] as usize] as usize];
    let faces = || list.iter().map(|&k| (chart.triangles[k] as usize, &chart.uv[k]));
    // Turn and shift the flat chart onto the pattern. On a flat face this is
    // exact, and a bent one follows it on average.
    let (mut spin, mut from, mut to) = (DVec2::ZERO, DVec2::ZERO, DVec2::ZERO);
    let (mut total, mut flat, mut up) = (0f64, 0f64, 0f64);
    for (t, uv) in faces() {
        let n = solid.normal(t).as_vec3();
        let at = solid.corners(t).map(|p| place(r, piece, p.as_vec3(), n).as_dvec2());
        let area = solid.cross(t).length() * 0.5;
        for k in 0..3 {
            let (a, b) = (uv[(k + 1) % 3] - uv[k], at[(k + 1) % 3] - at[k]);
            spin += DVec2::new(a.dot(b), a.perp_dot(b));
        }
        from += (uv[0] + uv[1] + uv[2]) / 3. * area;
        to += (at[0] + at[1] + at[2]) / 3. * area;
        total += area;
        flat += (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]) * 0.5;
        up += f64::from(n.y.abs()) * area;
    }
    let mut spin = spin.normalize_or(DVec2::X);
    let (mut from, mut to) = (from / total.max(1e-30), to / total.max(1e-30));
    if grained(r.family) {
        // No two pieces are cut from the same place.
        let shift = |k: u32| random(piece.seed ^ own.wrapping_mul(0x9e37_79b9), k);
        to.x += f64::from(shift(61) * turn.x * r.scale);
        to.y += if wood(r.family) {
            let of = |k: usize| &chart.uv[list[k]];
            if !piece.told {
                spin = along(spin, (0..list.len()).map(of));
            }
            // Narrow pieces lie in the middle of one board.
            let side = |p: DVec2| spin.dot(DVec2::new(p.y, p.x));
            let (lo, hi) = (0..list.len()).flat_map(of).fold((f64::MAX, f64::MIN), |(lo, hi), &p| (lo.min(side(p)), hi.max(side(p))));
            let board = f64::from(BOARD * r.scale);
            if (hi - lo) * (total / flat.max(1e-30)).sqrt() < board * 1.3 {
                from += DVec2::new(spin.y, spin.x) * ((lo + hi) * 0.5 - side(from));
                to.y = 0.;
            }
            board * (f64::from((shift(62) * 4.).floor()) + 0.5)
        } else {
            f64::from(shift(62) * turn.y * r.scale)
        };
    }
    let spin = spin * (total / flat.max(1e-30)).sqrt();
    let key = (m, laid(r.family) && up > total * 0.7);
    let k = wanted.iter().position(|x| *x == key).unwrap_or_else(|| {
        wanted.push(key);
        wanted.len() - 1
    });
    let size = (turn * r.scale).as_dvec2();
    let spot = |p: DVec2| {
        let q = p - from;
        (DVec2::new(spin.dot(DVec2::new(q.x, -q.y)), spin.dot(DVec2::new(q.y, q.x))) + to) / size
    };
    // Whole turns change nothing, and small numbers are more exact.
    let home = spot(from).floor();
    for (t, uv) in faces() {
        uvs[t] = uv.map(|p| {
            let at = spot(p) - home;
            [at.x as f32, -at.y as f32]
        });
        of[t] = k as u16 + 1;
    }
}

/// Metres that the image of a material covers.
pub fn span(recipe: &Recipe) -> [f32; 2] {
    (turn(recipe.family).unwrap_or(Vec2::ONE) * recipe.scale).to_array()
}

/// Paint the image of one material. `size` is texels along a side.
pub fn paint_tile(level: bool, recipe: &Recipe, size: usize) -> Image {
    let mut r = recipe.clone();
    let life = turn(r.family).unwrap_or(Vec2::ONE);
    r.fit(life.max_element() * r.scale / size as f32);
    let whole = life * recipe.scale;
    let step = whole / size as f32;
    let axes = if level { [Vec3::X, Vec3::NEG_Z, Vec3::Y] } else { [Vec3::X, Vec3::Y, Vec3::Z] };
    let piece = Piece { turn: Mat3::IDENTITY, center: Vec3::ZERO, size: Vec3::new(whole.x, whole.y, 0.03), round: false, seed: recipe.seed, told: false };
    let mut raw = vec![Raw::default(); size * size];
    raw.par_chunks_mut(size).enumerate().for_each(|(y, row)| {
        for (x, out) in row.iter_mut().enumerate() {
            let at = Vec2::new(x as f32 + 0.5, (size - 1 - y) as f32 + 0.5) * step;
            let q = Spot { at: axes[0] * at.x + axes[1] * at.y, turn: (axes[0] * whole.x + axes[1] * whole.y).abs() };
            let p = if wood(r.family) { Spot { at: q.at - Vec3::Y * whole.y * 0.5, ..q } } else { q };
            let site = Site {
                p,
                q,
                n: axes[2],
                m: axes[2],
                piece: &piece,
                texel: (step.x * step.y).sqrt(),
                near: &[],
                round: 0.,
                rub: 0.,
                edge: 0.,
                crease: 0.,
                reach: 0.01,
                sky: 1.,
                ground: f32::INFINITY,
            };
            let (f, _) = r.film(&site, &[], &[]);
            *out = Raw { color: f.color * HEAD, rough: f.rough, metal: f.metal, height: f.height, sky: 1., glow: Vec3::ZERO };
        }
    });
    let n = size;
    let normals: Vec<Vec3> = (0..n * n)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % n, i / n);
            let high = |x: usize, y: usize| raw[y % n * n + x % n].height;
            let right = (high(x + 1, y) - high(x + n - 1, y)) / (2. * step.x);
            let up = (high(x, y + n - 1) - high(x, y + 1)) / (2. * step.y);
            Vec3::new(-right.clamp(-1.5, 1.5), -up.clamp(-1.5, 1.5), 1.).normalize()
        })
        .collect();
    Image::new(n, &raw, &normals, &|_| true)
}

/// Where dirt lies on the wide faces of one part.
pub struct Dirt<'a> {
    pub sky: &'a Sky,
    pub part: usize,
    /// Its place in the model.
    pub origin: Vec3,
    /// The height of the model's lowest point, unless the part turns.
    pub floor: Option<f32>,
    pub recipes: &'a [Recipe],
    /// The material of a surface.
    pub paint: &'a dyn Fn(u32) -> Option<u32>,
}
impl Dirt<'_> {
    fn recipe(&self, surface: u32) -> Option<&Recipe> {
        self.recipes.get((self.paint)(surface)? as usize).filter(|r| r.dirt > 0.)
    }
    /// How much of each point dirt hides, 0 to 1.
    fn at(&self, list: &[(Vec3, Vec3, u32)]) -> Vec<f32> {
        const RAYS: u32 = 32;
        let points: Vec<(Vec3, Vec3)> = list.iter().map(|s| (s.0 + self.origin, s.1)).collect();
        let open = self.sky.open(self.part, &points, RAYS);
        let one = |(&(p, n, s), open): (&(Vec3, Vec3, u32), f32)| {
            let ground = self.floor.map_or(1e6, |f| p.y + self.origin.y - f);
            self.recipe(s).map_or(0., |r| r.gathers(p / r.scale, n, open, ground))
        };
        list.iter().zip(open).map(one).collect()
    }
}
/// The triangles of a part whose wide faces repeat an image.
#[derive(Clone, Debug, Default)]
pub struct Mesh {
    /// Some when faces were split.
    pub solid: Option<Arc<Solid>>,
    pub uvs: Vec<[[f32; 2]; 3]>,
    pub of: Vec<u16>,
    /// The number of each triangle's piece.
    pub seeds: Vec<u32>,
    /// How much dirt lies at each corner.
    pub dirt: Vec<[f32; 3]>,
}

/// Split triangles that repeat an image where dirt changes along their sides,
/// on both faces of a side, so that no gap opens. The new triangles inherit
/// their place in the images.
pub fn split(solid: &Solid, uvs: Vec<[[f32; 2]; 3]>, of: Vec<u16>, seeds: Vec<u32>, dirt: &Dirt) -> Mesh {
    let mut s = solid.clone();
    let mut out = Mesh { uvs, of, seeds, ..Mesh::default() };
    // Points of one surface share what lies there.
    let mut known: HashMap<(u32, u32), f32> = HashMap::new();
    // Sides whose middle said nothing new.
    let mut dull: HashSet<[u32; 2]> = HashSet::new();
    for round in 0.. {
        let dirty = |t: usize| out.of[t] > 0 && dirt.recipe(s.owner[t]).is_some();
        // The middles of long sides, numbered after the points.
        let mut middle: HashMap<[u32; 2], u32> = HashMap::new();
        let mut sides: Vec<[u32; 2]> = vec![];
        type Ask = ((u32, u32), (Vec3, Vec3, u32));
        let mut ask: Vec<Ask> = vec![];
        let mut asked: HashSet<(u32, u32)> = HashSet::new();
        for t in (0..s.triangles.len()).filter(|t| dirty(*t)) {
            let (c, corners, n, on) = (s.triangles[t], s.corners(t), s.normal(t).as_vec3(), s.owner[t]);
            // Just inside the face, so that its neighbours do not hide it.
            let centre = (corners[0] + corners[1] + corners[2]) / 3.;
            let mut want = |i: u32, p: DVec3| {
                if !known.contains_key(&(i, on)) && asked.insert((i, on)) {
                    ask.push(((i, on), (p.lerp(centre, 0.04).as_vec3(), n, on)));
                }
            };
            for k in 0..3 {
                want(c[k], corners[k]);
                let (a, b) = (c[k].min(c[(k + 1) % 3]), c[k].max(c[(k + 1) % 3]));
                if round < ROUNDS && !dull.contains(&[a, b]) && corners[k].distance(corners[(k + 1) % 3]) > SPLIT {
                    let i = *middle.entry([a, b]).or_insert_with(|| {
                        sides.push([a, b]);
                        (s.points.len() + sides.len() - 1) as u32
                    });
                    want(i, (corners[k] + corners[(k + 1) % 3]) * 0.5);
                }
            }
        }
        let found = dirt.at(&ask.iter().map(|a| a.1).collect::<Vec<_>>());
        known.extend(ask.iter().zip(found).map(|(a, x)| (a.0, x)));
        // Keep the middles that say something their ends do not.
        let mut keep = vec![false; sides.len()];
        for t in (0..s.triangles.len()).filter(|t| dirty(*t)) {
            let (c, on) = (s.triangles[t], s.owner[t]);
            for k in 0..3 {
                let (a, b) = (c[k].min(c[(k + 1) % 3]), c[k].max(c[(k + 1) % 3]));
                let Some(&i) = middle.get(&[a, b]) else { continue };
                let of = |i: u32| known.get(&(i, on)).copied().unwrap_or(0.);
                let bends = (of(i) - (of(a) + of(b)) * 0.5).abs() > NOTICE;
                keep[i as usize - s.points.len()] |= bends || s.points[a as usize].distance(s.points[b as usize]) > LONG;
            }
        }
        dull.extend(sides.iter().zip(&keep).filter(|(_, k)| !**k).map(|(s, _)| *s));
        // Number the ones that stay, and move what is known of them.
        let first = s.points.len() as u32;
        let mut number = vec![None; sides.len()];
        for (i, side) in sides.iter().enumerate().filter(|(i, _)| keep[*i]) {
            number[i] = Some(s.points.len() as u32);
            let [a, b] = side.map(|x| s.points[x as usize]);
            s.points.push((a + b) * 0.5);
        }
        known = known.into_iter().filter_map(|((i, on), x)| Some(((if i < first { i } else { number[(i - first) as usize]? }, on), x))).collect();
        middle.retain(|_, i| number[(*i - first) as usize].is_some_and(|n| {
            *i = n;
            true
        }));
        if middle.is_empty() {
            break;
        }
        let mut next = Solid { points: std::mem::take(&mut s.points), triangles: vec![], owner: vec![], surfaces: std::mem::take(&mut s.surfaces) };
        let (mut uvs, mut of, mut seeds) = (vec![], vec![], vec![]);
        for (t, &c) in s.triangles.iter().enumerate() {
            // Corners 0 to 2, then the middles of the sides after them.
            let mid = [0, 1, 2].map(|k: usize| {
                let (a, b) = (c[k], c[(k + 1) % 3]);
                middle.get(&[a.min(b), a.max(b)]).copied()
            });
            let at = |k: usize| if k < 3 { c[k] } else { mid[k - 3].unwrap_or(0) };
            let uv = |k: usize| {
                let u = out.uvs[t];
                if k < 3 { u[k] } else { [0, 1].map(|x| (u[k - 3][x] + u[(k - 2) % 3][x]) * 0.5) }
            };
            let cut: Vec<usize> = (0..3).filter(|&k| mid[k].is_some()).collect();
            let list: Vec<[usize; 3]> = match cut[..] {
                [] => vec![[0, 1, 2]],
                [k] => vec![[k, k + 3, (k + 2) % 3], [k + 3, (k + 1) % 3, (k + 2) % 3]],
                [_, _] => {
                    // The corner between the two cut sides comes off, and the
                    // shorter diagonal cuts the rest.
                    let whole = (0..3).find(|k| mid[*k].is_none()).unwrap_or(0);
                    let (a, b, tip) = (whole, (whole + 1) % 3, (whole + 2) % 3);
                    let (right, left) = (b + 3, tip + 3);
                    let far = |x: usize, y: usize| next.points[at(x) as usize].distance_squared(next.points[at(y) as usize]);
                    let rest = if far(a, right) <= far(b, left) { [[a, b, right], [a, right, left]] } else { [[a, b, left], [b, right, left]] };
                    vec![[left, right, tip], rest[0], rest[1]]
                }
                _ => vec![[0, 3, 5], [3, 1, 4], [5, 4, 2], [3, 4, 5]],
            };
            for t3 in list {
                next.triangles.push(t3.map(at));
                next.owner.push(s.owner[t]);
                uvs.push(t3.map(uv));
                of.push(out.of[t]);
                seeds.push(out.seeds[t]);
            }
        }
        (s, out.uvs, out.of, out.seeds) = (next, uvs, of, seeds);
    }
    let of = |i: u32, on: u32| known.get(&(i, on)).copied().unwrap_or(0.);
    out.dirt = s.triangles.iter().zip(&s.owner).map(|(c, &on)| c.map(|i| of(i, on))).collect();
    out.solid = (s.triangles.len() != solid.triangles.len()).then(|| Arc::new(s));
    out
}

/// Tint the corners of repeating triangles: dirt where it gathers, and a tone
/// for each piece and for each stretch of a wide face.
pub fn coat(solid: &Solid, mesh: &Mesh, recipes: &[Recipe], tiles: &[Tile]) -> Coat {
    let tint = (0..mesh.of.len()).into_par_iter().map(|t| {
        let Some(k) = (mesh.of[t] as usize).checked_sub(1) else { return [[255; 3]; 3] };
        let (tile, r) = (&tiles[k], &recipes[tiles[k].material as usize]);
        let own = if wood(r.family) { 1. + (random(mesh.seeds[t], 5) - 0.5) * 0.2 } else { 1. };
        let corners = solid.corners(t);
        [0, 1, 2].map(|c| {
            let tone = 1. + 0.05 * cloud(corners[c].as_vec3(), 2.7, 2, 0.5, r.seed + 71, 0.);
            let color = Vec3::ONE.lerp(r.soiled(tile.image.mean() * tile.color / HEAD), mesh.dirt[t][c]) * tone * own / HEAD;
            color.to_array().map(|x| (x.clamp(0., 1.) * 255.).round() as u8)
        })
    });
    Coat { of: mesh.of.clone(), tint: tint.collect() }
}
