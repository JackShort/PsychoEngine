//! Two meshes side by side from the same places, and between them a map of how
//! far one is from the other.
use super::{
    At, Close, Lens, Picture, Shot,
    camera::Camera,
    canvas::{DARK, Ink, WHITE},
    grid,
    material::Look,
    overlay::{self, Callout},
    paint::{self, Face, Hit, Style, Tile},
    raster::INSIDE,
    real::Plan,
    scene::{Scene, Stock, Tuft},
    studio::{self, Stage},
};
use crate::kernel::{
    coat,
    compare::{Ground, Worst},
    fault::{Fault, Result},
    glb,
    mesh::{Mesh, Set},
    model::Model,
};
use glam::{DVec3, Vec2, Vec3};
use rayon::prelude::*;
use std::sync::Arc;

/// What a place of a mesh looks like: the number of its material, where it
/// lies in the first set of UVs, and its vertex colour with opacity, all
/// linear.
pub type Skin = Arc<dyn Fn(u32, Vec2, [f32; 4]) -> Look + Send + Sync>;

/// How the scene finds the look of a mesh.
pub struct Wear {
    /// Each piece where it stands.
    meshes: Vec<Mesh>,
    /// For each part, the triangle of its piece that each of its own is.
    triangles: Vec<Vec<u32>>,
    skin: Skin,
    /// For each material of a coat, the picture on its pieces.
    drawn: Vec<Option<Arc<coat::Picture>>>,
    /// Nothing is bent, so the mesh's own normals are right.
    still: bool,
}
impl Wear {
    /// The piece, its triangle, and the shares of that one's corners.
    fn root(&self, scene: &Scene, triangle: usize, weights: Vec3) -> (&Mesh, usize, Vec3) {
        let part = scene.tags[triangle].part as usize;
        let (own, ends) = &scene.roots[triangle];
        let shares = ends[0] * weights.x + ends[1] * weights.y + ends[2] * weights.z;
        (&self.meshes[part], self.triangles[part][*own as usize] as usize, shares)
    }
    pub fn look(&self, scene: &Scene, triangle: usize, inside: bool, hit: &mut Hit) -> Look {
        let (mesh, t, w) = self.root(scene, triangle, hit.weights);
        let tri = mesh.triangles[t].map(|v| v as usize);
        if self.still && !mesh.normals.is_empty() {
            let n = mesh.normals[tri[0]] * w.x + mesh.normals[tri[1]] * w.y + mesh.normals[tri[2]] * w.z;
            let n = if inside { -n } else { n }.normalize_or(hit.n);
            // It must not tip past the horizon.
            let facing = n.dot(hit.view);
            hit.n = if facing < 0.02 { (n + hit.view * (0.02 - facing)).normalize_or(hit.n) } else { n };
        }
        let uv = mesh.uvs.first().map_or(Vec2::ZERO, |s| s.at[tri[0]] * w.x + s.at[tri[1]] * w.y + s.at[tri[2]] * w.z);
        let tint = if mesh.colors.is_empty() { [1.; 4] } else { std::array::from_fn(|k| mesh.colors[tri[0]][k] * w.x + mesh.colors[tri[1]][k] * w.y + mesh.colors[tri[2]][k] * w.z) };
        (self.skin)(mesh.material(t), uv, tint)
    }
    /// What a triangle of the scene shows if it belongs to a coat.
    pub fn tuft(&self, part: usize, triangle: usize, ends: [Vec3; 3]) -> Option<Tuft> {
        let (mesh, t) = (&self.meshes[part], self.triangles[part][triangle] as usize);
        let picture = self.drawn.get(mesh.material(t) as usize)?.clone()?;
        let (tri, uvs) = (mesh.triangles[t].map(|v| v as usize), &mesh.uvs.first()?.at);
        let shown = |tint| (self.skin)(mesh.material(t), Vec2::splat(0.5), tint);
        let look = shown([1.; 4]);
        // The skin knows how its mesh writes colours down.
        let color = |v: usize| mesh.colors.get(v).map_or(Vec3::ONE, |c| shown(*c).color / look.color.max(Vec3::splat(1e-6)));
        Some(Tuft {
            picture: Some(picture),
            uv: ends.map(|w| uvs[tri[0]] * w.x + uvs[tri[1]] * w.y + uvs[tri[2]] * w.z),
            tint: ends.map(|w| color(tri[0]) * w.x + color(tri[1]) * w.y + color(tri[2]) * w.z),
            roughness: look.roughness,
            metal: look.metal,
        })
    }
    /// Where a place is while nothing is bent or moved.
    fn rest(&self, scene: &Scene, triangle: usize, weights: Vec3) -> DVec3 {
        let (mesh, t, w) = self.root(scene, triangle, weights);
        let [a, b, c] = mesh.corners(t);
        a * f64::from(w.x) + b * f64::from(w.y) + c * f64::from(w.z)
    }
}

/// One of the two.
pub struct Figure {
    /// Stands on its pictures.
    pub name: String,
    pub model: Model,
    stock: Stock,
    whole: Mesh,
    meshes: Vec<Mesh>,
    triangles: Vec<Vec<u32>>,
    skin: Skin,
    drawn: Vec<Option<Arc<coat::Picture>>>,
}
impl Figure {
    pub fn new(name: impl Into<String>, set: &Set, skin: Skin) -> Self {
        let (model, triangles) = set.figure();
        let meshes = set.pieces.iter().map(|p| p.mesh.moved(&p.place)).collect();
        Self { name: name.into(), stock: Stock::of(&model), whole: set.whole(), model, meshes, triangles, skin, drawn: set.materials.iter().map(|m| glb::drawn(m)).collect() }
    }
    fn stage(&self, shot: &Shot) -> Result<Stage> {
        let bent = studio::moved(&self.model, shot)?;
        let wear = Some(Arc::new(Wear { meshes: self.meshes.clone(), triangles: self.triangles.clone(), skin: self.skin.clone(), drawn: self.drawn.clone(), still: bent.is_none() }));
        let mut stage = match &bent {
            Some(bent) => Stage::new(bent, &Stock::of(bent), shot, wear)?,
            None => Stage::new(&self.model, &self.stock, shot, wear)?,
        };
        // What light picks up from a surface without looking at its textures.
        for (m, look) in stage.subject.scene.looks.iter_mut().enumerate().take(self.model.materials.len()) {
            *look = (self.skin)(m as u32, Vec2::splat(0.5), [1.; 4]);
        }
        Ok(stage)
    }
}

/// How the map of distances is coloured.
#[derive(Clone, Copy, Debug)]
pub struct Heat {
    /// Metres at the dark end. What is further away looks the same.
    pub top: f64,
    /// A place to point at.
    pub worst: Option<DVec3>,
}
impl Heat {
    /// Ends at a round number just above the distance.
    pub fn up_to(metres: f64, worst: Option<DVec3>) -> Self {
        let x = metres.max(1e-6);
        let ten = libm::pow(10., libm::floor(libm::log10(x)));
        Self { top: [1., 2., 5., 10.].into_iter().map(|k| k * ten).find(|t| *t >= x * 0.999).unwrap_or(ten * 10.), worst }
    }
}
/// From nothing to the top, always darker, so it reads without colour too.
const RAMP: [[f32; 3]; 6] = [[226., 229., 232.], [250., 222., 92.], [243., 146., 45.], [209., 69., 63.], [122., 28., 104.], [32., 12., 60.]];
/// The inside of a cut model, which has no distance.
const CUT: [u8; 3] = [150; 3];
fn ramp(share: f32) -> [f32; 3] {
    let at = share.clamp(0., 1.) * (RAMP.len() - 1) as f32;
    let k = (at as usize).min(RAMP.len() - 2);
    std::array::from_fn(|c| RAMP[k][c] + (RAMP[k + 1][c] - RAMP[k][c]) * (at - k as f32))
}

fn shifted(camera: &Camera, by: DVec3) -> Camera {
    Camera { eye: camera.eye + by, ..camera.clone() }
}
/// What a camera that counts from the scene's center sees of a stage.
fn bare<'a>(stage: &'a Stage, camera: &'a Camera, size: [u32; 2]) -> Tile<'a> {
    let solid = stage.subject.solid.clone();
    Tile { scene: &stage.subject.scene, camera, size: size.map(|x| x as usize), style: Style::Studio, wire: false, names: &[], solid }
}
/// How far what either shows in a pixel is from the other, whichever is more.
/// `camera` counts from the model's origin.
fn heat(stages: [&Stage; 2], grounds: &[Ground; 2], camera: &Camera, size: [u32; 2], heat: &Heat, label: &str) -> Picture {
    let [w, h] = size.map(|x| x as usize);
    let seen = [0, 1].map(|k| {
        let (stage, own) = (stages[k], shifted(camera, -stages[k].subject.scene.center));
        let scene = &stage.subject.scene;
        let tile = bare(stage, &own, size);
        let faces = paint::faces(&tile);
        let one = |(i, &face): (usize, &Face)| {
            let (Face::Of(id, [dx, dy]), Some(wear)) = (face, scene.wear.as_deref()) else { return None };
            let hit = tile.hit(id, (i % w) as f64 + dx, (i / w) as f64 + dy);
            let rest = wear.rest(scene, (id & !INSIDE) as usize, hit.weights);
            Some((grounds[1 - k].nearest(rest).map_or(0., |f| f.distance), hit.g.dot(hit.view).abs()))
        };
        let far = faces.par_iter().enumerate().map(one).collect::<Vec<_>>();
        (faces, far)
    });
    let mut out = Picture::blank(size[0], size[1], WHITE);
    for (i, pixel) in out.rgba.chunks_exact_mut(4).enumerate() {
        let far = seen.iter().filter_map(|s| s.1[i]).map(|s| s.0).fold(f64::NEG_INFINITY, f64::max);
        if seen.iter().any(|s| s.0[i] == Face::Cut) {
            pixel[..3].copy_from_slice(&CUT);
        } else if let Some((_, facing)) = seen[0].1[i].or(seen[1].1[i]) {
            let shade = 0.78 + 0.22 * facing;
            let color = ramp((far / heat.top) as f32);
            (0..3).for_each(|c| pixel[c] = (color[c] * shade).round() as u8);
        }
    }
    let s = overlay::letters(size);
    if let Some(p) = heat.worst {
        let q = camera.project(p);
        let at = [q.x as f32, q.y as f32];
        if at[0] > 0. && at[1] > 0. && at[0] < w as f32 && at[1] < h as f32 {
            let one = Callout { number: 1, at, ink: DARK, ring: true, hidden: false };
            overlay::callouts(&mut out, &[one], &[[0, 0, w as i32 * 3 / 4, 14 * s], [0, h as i32 - 20 * s, w as i32, 20 * s]]);
        }
    }
    out.plate(0, 0, s, label);
    bar(&mut out, s, heat.top);
    out
}
/// The colours and what they stand for, along the lower edge.
fn bar(out: &mut Picture, s: i32, top: f64) {
    let (w, h) = (out.width as i32, out.height as i32);
    let (x, y, long) = (6 * s, h - 9 * s, w / 3);
    out.fill([x - 1, y - 1, long + 2, 5 * s + 2], DARK, 1.);
    for i in 0..long {
        let ink: Ink = ramp(i as f32 / (long - 1).max(1) as f32).map(|c| c.round() as u8);
        out.fill([x + i, y, 1, 5 * s], ink, 1.);
    }
    out.text(x + long + 4 * s, y - 2 * s, s, &format!("0 to {}+", overlay::metres(top)), DARK);
}

fn check(figures: [&Figure; 2], shots: &[Shot], tile: [u32; 2]) -> Result<()> {
    for figure in figures {
        studio::admit(&figure.model, shots, tile).map_err(|f| if f.code == "unknown_part" { Box::new(Fault { message: format!("In `{}`: {}", figure.name, f.message), ..*f }) } else { f })?;
    }
    Ok(())
}
fn label(shot: &Shot, name: &str) -> String {
    if shot.label.is_empty() { format!("{}: {name}", shot.lens.name()) } else { format!("{}: {name}", shot.label) }
}

/// A row for each shot: the first, the second, and the map.
pub fn pair(figures: [&Figure; 2], shots: &[Shot], tile: [u32; 2], map: &Heat) -> Result<Picture> {
    check(figures, shots, tile)?;
    let grounds = figures.map(|f| Ground::new(&f.whole));
    let rows: Vec<Result<Vec<Picture>>> = shots
        .par_iter()
        .map(|shot| {
            let mut stages = [figures[0].stage(shot)?, figures[1].stage(shot)?];
            studio::settle(&mut stages);
            let mut row = vec![];
            for (stage, figure) in stages.iter().zip(figures) {
                let shot = Shot { label: label(shot, &figure.name), ..shot.clone() };
                row.push(stage.take(&figure.model, &shot, tile, &[], (Style::Studio, &[])).picture);
            }
            let camera = shifted(&stages[0].subject.camera(shot, tile), stages[0].subject.scene.center);
            row.push(heat([&stages[0], &stages[1]], &grounds, &camera, tile, map, "distance"));
            Ok(row)
        })
        .collect();
    let tiles: Vec<Picture> = rows.into_iter().collect::<Result<Vec<_>>>()?.into_iter().flatten().collect();
    Ok(grid(&tiles, 3))
}

/// The same with pictures that another renderer took through the cameras of
/// `plan`, which was made for the first of the two.
pub fn real_pair(figures: [&Figure; 2], shots: &[Shot], plan: &Plan, tiles: [Vec<Picture>; 2], map: &Heat) -> Result<Picture> {
    if plan.eyes.len() != shots.len() || tiles.iter().any(|t| t.len() != shots.len()) {
        return Err(Fault::new("wrong_pictures", "The renderer returned other pictures than it was asked for."));
    }
    check(figures, shots, plan.tile)?;
    let grounds = figures.map(|f| Ground::new(&f.whole));
    let mut out = vec![];
    let [first, second] = tiles;
    for (((shot, eye), a), b) in shots.iter().zip(&plan.eyes).zip(first).zip(second) {
        let camera = shifted(&eye.camera, eye.center);
        let stages = [figures[0].stage(shot)?, figures[1].stage(shot)?];
        for (mut picture, figure) in [a, b].into_iter().zip(figures) {
            overlay::scale_bar(&mut picture, &eye.camera, eye.depth(), true);
            picture.plate(0, 0, overlay::letters(plan.tile), &label(shot, &figure.name));
            out.push(picture);
        }
        out.push(heat([&stages[0], &stages[1]], &grounds, &camera, plan.tile, map, "distance"));
    }
    Ok(grid(&out, 3))
}

/// A close view of the worst place, wide enough to see what is around it, from
/// a side where nothing stands in front.
pub fn worst_place([high, low]: [&Figure; 2], worst: &Worst) -> Shot {
    let owner = if worst.what == "added" { low } else { high };
    let ground = Ground::new(&owner.whole);
    let (middle, size) = owner.whole.bounds().map_or((DVec3::ZERO, 1.), |b| (b.center(), b.size().length()));
    let far = worst.at.distance(worst.nearest);
    // The outside, where the surface faces, a little from above.
    let faces = ground.nearest(worst.at).map_or(DVec3::ZERO, |f| f.spot.normal(&owner.whole));
    let wish = (worst.at - middle).normalize_or_zero() + faces + DVec3::Y * 0.3;
    let wish = wish.normalize_or(DVec3::NEG_Z);
    const WAYS: usize = 400;
    // Spread evenly over a sphere.
    let spiral = (0..WAYS).map(|k| {
        let y = 1. - (2 * k + 1) as f64 / WAYS as f64;
        let (s, c) = (k as f64 * 2.399963229728653).sin_cos();
        DVec3::new(c, 0., s) * (1. - y * y).sqrt() + DVec3::Y * y
    });
    let ways: Vec<(DVec3, f64)> = std::iter::once(wish).chain(spiral).map(|w| (w, ground.free(worst.at, w, size * 1e-4))).collect();
    let most = ways.iter().map(|w| w.1).fold(0., f64::max);
    let way = ways.iter().filter(|w| w.1 >= most).map(|w| w.0).fold(None, |best: Option<DVec3>, w| if best.is_none_or(|b| w.dot(wish) > b.dot(wish)) { Some(w) } else { best }).unwrap_or(wish);
    let lens = Lens::Orbit { azimuth: way.x.atan2(-way.z).to_degrees(), elevation: way.y.clamp(-1., 1.).asin().to_degrees() };
    Shot { lens, close: Some(Close { at: At::Point(worst.at.to_array()), size: Some((far * 8.).clamp(size * 0.08, size * 0.35)) }), label: "worst place".into(), ..Shot::default() }
}

/// Which pixels of a plan's picture show one of the two.
pub fn covered(figures: [&Figure; 2], shot: &Shot, plan: &Plan, index: usize) -> Result<Vec<bool>> {
    let eye = &plan.eyes[index];
    let mut out = vec![false; plan.tile[0] as usize * plan.tile[1] as usize];
    for figure in figures {
        let stage = figure.stage(shot)?;
        let camera = shifted(&eye.camera, eye.center - stage.subject.scene.center);
        let faces = paint::faces(&bare(&stage, &camera, plan.tile));
        out.iter_mut().zip(faces).for_each(|(o, face)| *o |= face != Face::Nothing);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::{mesh::{Piece, Raw, tests::cube}};
    use serde_json::json;

    /// A block of one metre, longer in x by `more`, red in the half with
    /// the smaller x and blue in the other.
    fn figure(name: &str, more: f64) -> Figure {
        let mut raw = cube();
        let long = |p: usize| raw["positions"][p * 3] == json!(1);
        let list: Vec<f64> = (0..8).flat_map(|p| [if long(p) { 1. + more } else { 0. }, raw["positions"][p * 3 + 1].as_f64().unwrap(), raw["positions"][p * 3 + 2].as_f64().unwrap()]).collect();
        let uvs: Vec<f64> = (0..8).flat_map(|p| [if long(p) { 1. } else { 0. }, 0.5]).collect();
        (raw["positions"], raw["uvs"]) = (json!(list), json!(uvs));
        let mesh = Raw::read(&raw).unwrap().mesh;
        let set = Set { materials: vec!["m".into()], pieces: vec![Piece { name: "block".into(), place: Default::default(), mesh }], joints: vec![] };
        let look = |uv: Vec2| Look { color: if uv.x < 0.5 { Vec3::new(0.8, 0.02, 0.02) } else { Vec3::new(0.02, 0.02, 0.8) }, metal: 0., roughness: 0.8, glow: Vec3::ZERO, opacity: 1. };
        Figure::new(name, &set, Arc::new(move |_, uv, _| look(uv)))
    }
    fn at(p: &Picture, x: usize, y: usize) -> [i32; 3] {
        let i = (y * p.width as usize + x) * 4;
        [0, 1, 2].map(|k| i32::from(p.rgba[i + k]))
    }
    const TILE: usize = 160;
    fn sheet(more: f64, shots: &[Shot], top: f64) -> Picture {
        let p = pair([&figure("one", 0.), &figure("two", more)], shots, [TILE as u32; 2], &Heat { top, worst: None }).unwrap();
        if let Ok(folder) = std::env::var("LOOK") {
            std::fs::write(format!("{folder}/pair.png"), p.png().unwrap()).unwrap();
        }
        p
    }

    #[test]
    fn the_map_is_pale_where_both_agree_and_dark_where_one_ends_earlier() {
        let shots = [Lens::Front, Lens::Right, Lens::Left].map(|lens| Shot { lens, ..Shot::default() });
        let p = sheet(0.2, &shots, 0.2);
        assert_eq!((p.width as usize, p.height as usize), (3 * TILE + 4, 3 * TILE + 4));
        let heat = |row: usize, x: usize| at(&p, 2 * (TILE + 2) + x, row * (TILE + 2) + TILE / 2);
        let light = |c: [i32; 3]| c.iter().sum::<i32>();
        // From the front, along the middle: the shared part and what one adds.
        let line: Vec<i32> = (0..TILE).map(|x| light(heat(0, x))).filter(|l| *l < 750).collect();
        let pale = line.iter().filter(|l| **l > 640).count();
        assert!((pale as f64 / line.len() as f64 - 1. / 1.2).abs() < 0.05, "{pale} of {}", line.len());
        assert!(line.iter().min().unwrap() < &230, "the end is a fifth of a metre off");
        // The end that moved is dark all over, the other pale.
        let (one, other) = (light(heat(1, TILE / 2)), light(heat(2, TILE / 2)));
        assert!(one.min(other) < 200 && one.max(other) > 640, "{one} {other}");
    }

    /// A lid of needles that all end at the rim, on a slightly smaller one.
    #[test]
    fn needles_do_not_speckle_the_map() {
        let fan = |sides: usize, r: f64| {
            let rim = (0..sides).map(|k| (k as f64 / sides as f64 * std::f64::consts::TAU).sin_cos()).flat_map(|(s, c)| [c * r, 0., s * r]);
            let triangles: Vec<[usize; 3]> = (1..sides - 1).map(|k| [0, k + 1, k]).collect();
            let mesh = Raw::read(&json!({"positions":rim.collect::<Vec<_>>(),"triangles":triangles})).unwrap().mesh;
            let set = Set { materials: vec!["m".into()], pieces: vec![Piece { name: "lid".into(), place: Default::default(), mesh }], joints: vec![] };
            Figure::new("lid", &set, Arc::new(|_, _, _| Look::clay()))
        };
        let shot = Shot { lens: Lens::Orbit { azimuth: 20., elevation: 25. }, ..Shot::default() };
        let p = pair([&fan(600, 1.), &fan(600, 0.9)], &[shot], [TILE as u32; 2], &Heat { top: 0.1, worst: None }).unwrap();
        let map = |x: usize, y: usize| at(&p, 2 * (TILE + 2) + x, y);
        let light = |c: [i32; 3]| c.iter().sum::<i32>();
        // Around the middle everything lies on the smaller one.
        for y in TILE / 2 - 10..TILE / 2 + 10 {
            for x in TILE / 2 - 30..TILE / 2 + 30 {
                assert!(light(map(x, y)) > 480, "{x} {y} {:?}", map(x, y));
            }
        }
    }

    #[test]
    fn a_mesh_shows_what_its_own_coordinates_say_even_when_it_is_cut() {
        let cut = Some(([0., 0.63, 0.], [0., 1., 0.]));
        for section in [None, cut] {
            let p = sheet(0., &[Shot { lens: Lens::Front, section, ..Shot::default() }], 1.);
            let line: Vec<[i32; 3]> = (0..TILE).map(|x| at(&p, x, TILE / 2)).collect();
            let [red, blue] = [0, 2].map(|k| line.iter().filter(|c| c[k] > 2 * c[2 - k]).count());
            assert!(red > 40 && red.abs_diff(blue) < 3, "{red} {blue}");
        }
    }

    #[test]
    fn the_close_view_stands_where_the_place_can_be_seen() {
        // The bottom of a pit, on the side of the block that is away from the
        // middle: only from above can one look in.
        let mut set = Set { materials: vec!["m".into()], pieces: vec![], joints: vec![] };
        let part = |size: DVec3, at: DVec3| {
            let mut mesh = Raw::read(&cube()).unwrap().mesh;
            mesh.positions.iter_mut().for_each(|p| *p = (p.as_dvec3() * size + at).as_vec3());
            Piece { name: "wall".into(), place: Default::default(), mesh }
        };
        set.pieces.push(part(DVec3::new(1., 0.1, 1.), DVec3::ZERO));
        for (size, at) in [([0.1, 2., 1.], [0., 0.1, 0.]), ([0.1, 2., 1.], [0.9, 0.1, 0.]), ([0.8, 2., 0.1], [0.1, 0.1, 0.]), ([0.8, 2., 0.1], [0.1, 0.1, 0.9])] {
            set.pieces.push(part(size.into(), at.into()));
        }
        let pit = Figure::new("pit", &set, Arc::new(|_, _, _| Look::clay()));
        let at = DVec3::new(0.8, 0.1, 0.5);
        let shot = worst_place([&pit, &pit], &Worst { at, nearest: at - DVec3::Y * 0.05, part: "wall".into(), what: "missing" });
        let Lens::Orbit { elevation, .. } = shot.lens else { panic!("{:?}", shot.lens) };
        assert!(elevation > 70., "{elevation}");
        // Nothing in the way: from where the surface faces.
        let block = figure("block", 0.);
        let at = DVec3::new(0.5, 0.5, 0.);
        let shot = worst_place([&block, &block], &Worst { at, nearest: at + DVec3::Z * 0.05, part: "block".into(), what: "missing" });
        let Lens::Orbit { azimuth, elevation } = shot.lens else { panic!("{:?}", shot.lens) };
        assert!(azimuth.abs() < 1. && (0. ..20.).contains(&elevation), "{azimuth} {elevation}");
    }

    #[test]
    fn a_cut_face_is_no_distance() {
        let section = Some(([0., 0.5, 0.], [0., 1., 0.]));
        let p = sheet(0., &[Shot { lens: Lens::Top, section, ..Shot::default() }], 1.);
        assert_eq!(at(&p, 2 * (TILE + 2) + TILE / 2, TILE / 2), CUT.map(i32::from));
    }

    #[test]
    fn the_scale_ends_at_a_round_number() {
        for (metres, top) in [(0.0031, 0.005), (0.005, 0.005), (0.0051, 0.01), (1.3, 2.)] {
            assert!((Heat::up_to(metres, None).top - top).abs() < 1e-9);
        }
    }
}
