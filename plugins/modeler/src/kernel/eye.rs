//! Eyes. The engine's `eye` family wants a texture centred on the iris and
//! laid flat across the direction the eye looks in, which no shared atlas has.
//! So every ball painted with that family gets a layout of its own, and its
//! material a small picture: the white in the material's `color`, an iris in
//! `iris` and a black pupil, `pupil` of the iris wide.
//!
//! An eye looks to the front of the model, or straight out of the head when it
//! sits on the side of it. The material's `gaze` says otherwise: `"front"`,
//! `"out"` or a point that all of its eyes look at.
use crate::kernel::{
    doc::Material,
    fault::{Fault, Result},
    glb::{Dressing, Maps},
    model::{Model, Part},
    preview::material::{Look, encode, hex},
    shading::Family,
};
use glam::{DVec2, DVec3, Vec3};
use serde_json::Value;
use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

/// Width of the texture in ball radii. The engine's usual iris then is half as
/// wide as the ball, as in people.
const ACROSS: f64 = 3.;
/// The engine's usual radius of the iris in the texture.
const IRIS: f64 = 0.16;
/// Radius of the pupil as a share of the iris, unless the material's `pupil`
/// says otherwise. An owl in the dusk has 0.7, a person in the sun 0.25.
const PUPIL: f64 = 0.38;
/// Texels along a side.
const EDGE: usize = 512;
/// Smoothness of a wet eye when the recipe gives no roughness.
pub const ROUGHNESS: f64 = 0.2;
/// An eye whose surface faces further from the front than this, as a cosine,
/// looks to its own side.
const ASIDE: f64 = 0.7;
/// How much of the way a surface turns must follow from where it is, as the
/// square of a correlation. A ball has 1, a lens four times as wide as it is
/// thick 0.88, a box with corners rounded by half 0.75.
const ROUND: f64 = 0.8;

/// The colours of an eye, linear.
#[derive(Clone, Copy, Debug)]
pub struct Paint {
    white: Vec3,
    iris: Vec3,
    radius: f64,
    pupil: f64,
    pub roughness: f32,
}
impl Paint {
    pub fn of(m: &Material) -> Self {
        let set = |key: &str| m.settings.get(key).and_then(|v| v.as_str()).and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok());
        Self {
            white: set("color").map_or(hex(0xe9e4dc), |_| Look::of(m).color),
            iris: set("iris").map_or(hex(0x6b4a2f), hex),
            radius: m.shading.as_ref().and_then(|s| s.iris).unwrap_or(IRIS),
            pupil: m.settings.get("pupil").and_then(Value::as_f64).unwrap_or(PUPIL).clamp(0.05, 0.95),
            roughness: m.settings.get("roughness").and_then(Value::as_f64).unwrap_or(ROUGHNESS) as f32,
        }
    }
    /// What the picture shows at a place.
    pub fn at(&self, uv: [f64; 2]) -> Vec3 {
        let d = DVec2::from(uv) - 0.5;
        let (r, turn) = (d.length() / self.radius, libm::atan2(d.y, d.x));
        // One texel wide, so that no edge is jagged.
        let soft = 0.75 / (EDGE as f64 * self.radius);
        let within = |edge: f64| ((edge - r) / (2. * soft) + 0.5).clamp(0., 1.) as f32;
        // Fibres run from the pupil outwards, paler near it.
        let wave = |n: f64, phase: f64| libm::sin(turn * n + phase + 1.7 * libm::sin(r * 5. + n));
        let fibre = 0.5 * wave(23., 0.4) + 0.3 * wave(41., 2.1) + 0.2 * wave(67., 4.4);
        let ring = ((r - self.pupil) / (1. - self.pupil)).clamp(0., 1.);
        let light = 1.25 - 0.45 * ring + 0.22 * fibre;
        let iris = (self.iris * light as f32).clamp(Vec3::ZERO, Vec3::ONE).lerp(Vec3::splat(0.004), within(self.pupil));
        self.white.lerp(iris, within(1.))
    }
}
pub fn is_eye(m: &Material) -> bool {
    m.family() == Family::Eye
}

/// Where an eye looks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Gaze {
    /// To the front, or aside from the side of a head.
    #[default]
    Auto,
    Front,
    Out,
    /// At a point in part space.
    At(DVec3),
}
fn gaze(m: &Material, origin: DVec3) -> Gaze {
    match m.settings.get("gaze") {
        Some(Value::String(s)) if s == "front" => Gaze::Front,
        Some(Value::String(s)) if s == "out" => Gaze::Out,
        Some(v) => serde_json::from_value(v.clone()).map_or(Gaze::Auto, |p: [f64; 3]| Gaze::At(DVec3::from(p) - origin)),
        None => Gaze::Auto,
    }
}

/// One ball that is painted as an eye.
pub struct Ball {
    /// Its triangles and their places in the picture.
    pub places: Vec<(usize, [[f32; 2]; 3])>,
    pub area: f64,
    pub middle: DVec3,
    /// Whether it is round enough to carry a picture of an eye.
    pub round: bool,
    /// How much of the iris is there to see.
    pub shown: f64,
}

/// The balls of a part among the triangles for which `eye` tells, by their
/// surface, where they look.
pub fn balls(part: &Part, eye: &dyn Fn(usize) -> Option<Gaze>) -> Vec<Ball> {
    let solid = &part.solid;
    let ways: Vec<Option<Gaze>> = (0..solid.surfaces.len()).map(eye).collect();
    let way = |t: usize| ways[solid.owner[t] as usize];
    let picked: Vec<usize> = (0..solid.triangles.len()).filter(|&t| way(t).is_some()).collect();
    // Each ball on its own.
    let mut root: BTreeMap<u32, u32> = picked.iter().flat_map(|&t| solid.triangles[t]).map(|i| (i, i)).collect();
    fn find(root: &mut BTreeMap<u32, u32>, i: u32) -> u32 {
        let up = root[&i];
        if up == i {
            return i;
        }
        let top = find(root, up);
        root.insert(i, top);
        top
    }
    for &t in &picked {
        let [a, b, c] = solid.triangles[t];
        for x in [b, c] {
            let (p, q) = (find(&mut root, a), find(&mut root, x));
            root.insert(p.max(q), p.min(q));
        }
    }
    let mut balls: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for &t in &picked {
        balls.entry(find(&mut root, solid.triangles[t][0])).or_default().push(t);
    }
    balls.values().map(|list| ball(part, list, way(list[0]).unwrap_or_default())).collect()
}

fn ball(part: &Part, list: &[usize], gaze: Gaze) -> Ball {
    let faces: Vec<([DVec3; 3], DVec3)> = list
        .iter()
        .map(|&t| {
            let c = part.solid.corners(t);
            (c, (c[1] - c[0]).cross(c[2] - c[0]) * 0.5)
        })
        .collect();
    let area: f64 = faces.iter().map(|f| f.1.length()).sum::<f64>().max(1e-30);
    // A whole ball faces everywhere. One set into a head faces out of it.
    let open = faces.iter().map(|f| f.1).sum::<DVec3>() / area;
    let front = DVec3::NEG_Z;
    let middle = faces.iter().map(|(c, n)| (c[0] + c[1] + c[2]) / 3. * n.length()).sum::<DVec3>() / area;
    let out = if open.length() < 0.15 { front } else { open.normalize() };
    let axis = match gaze {
        Gaze::Auto if out.dot(front) > ASIDE => front,
        Gaze::Front => front,
        Gaze::At(p) => (p - middle).normalize_or(front),
        Gaze::Auto | Gaze::Out => out,
    };
    let up = DVec3::Y.reject_from_normalized(axis).try_normalize().unwrap_or(DVec3::Z.reject_from_normalized(axis).normalize_or(DVec3::X));
    let right = up.cross(axis);
    // Seen along the axis, a point lies at c + r n for a ball of radius r whose
    // normal there is n. That finds the middle even when lids hide most of it.
    let fit = |way: DVec3| {
        let rows = || {
            faces.iter().filter(|f| f.1.dot(axis) > 0.).map(|(c, n)| {
                // As large as it looks from the front, where flat sides vanish.
                ((c[0] + c[1] + c[2]).dot(way) / 3., n.dot(way) / n.length().max(1e-30), n.dot(axis))
            })
        };
        let total = rows().map(|r| r.2).sum::<f64>().max(1e-30);
        let (x, n) = (rows().map(|r| r.0 * r.2).sum::<f64>() / total, rows().map(|r| r.1 * r.2).sum::<f64>() / total);
        let spread = rows().map(|r| (r.1 - n).powi(2) * r.2).sum::<f64>() / total;
        let along = rows().map(|r| (r.1 - n) * (r.0 - x) * r.2).sum::<f64>() / total;
        let slope = if spread > 1e-4 { (along / spread).max(0.) } else { 0. };
        let middle = x - slope * n;
        let reach = faces.iter().flat_map(|f| f.0).map(|p| (p.dot(way) - middle).abs()).fold(0., f64::max);
        // Where the ball shows its side, its width is plain to see.
        let side = rows().any(|r| r.1.abs() > 0.9);
        // How well a straight line tells the normal from the place.
        let wide = rows().map(|r| (r.0 - x).powi(2) * r.2).sum::<f64>() / total;
        let straight = if spread > 1e-4 && along > 0. { along * along / (spread * wide).max(1e-30) } else { 0. };
        (middle, if side || slope <= 0. { reach } else { slope.max(reach) }.max(1e-9), straight)
    };
    let ((cx, rx, tx), (cy, ry, ty)) = (fit(right), fit(up));
    let round = tx.min(ty) >= ROUND;
    let flat = |p: DVec3| DVec2::new((p.dot(right) - cx) / rx, (p.dot(up) - cy) / ry);
    let place = |d: DVec2| [(0.5 + d.x / ACROSS) as f32, (0.5 - d.y / ACROSS) as f32];
    let places: Vec<_> = list
        .iter()
        .zip(&faces)
        .map(|(&t, (c, n))| {
            if round && n.dot(axis) > 0. {
                return (t, c.map(|p| place(flat(p))));
            }
            // The back would show the iris again. It gets a spot of plain white.
            let out = flat((c[0] + c[1] + c[2]) / 3.).try_normalize().unwrap_or(DVec2::X);
            (t, c.map(|p| place(out * 1.35 + flat(p).clamp_length_max(2.) * 0.03)))
        })
        .collect();
    // The share of the inner iris, by area, that some triangle covers.
    let inner = IRIS * 0.7;
    let within = |uv: &[[f32; 2]; 3]| uv.iter().all(|c| (DVec2::from(c.map(f64::from)) - 0.5).length() < inner);
    let size = |uv: &[[f32; 2]; 3]| {
        let [a, b, c] = uv.map(|c| DVec2::from(c.map(f64::from)));
        (b - a).perp_dot(c - a).abs() * 0.5
    };
    let crosses = |uv: &[[f32; 2]; 3]| {
        let [a, b, c] = uv.map(|c| DVec2::from(c.map(f64::from)) - 0.5);
        let turns = [a.perp_dot(b), b.perp_dot(c), c.perp_dot(a)];
        turns.iter().all(|x| *x >= 0.) || turns.iter().all(|x| *x <= 0.)
    };
    let shown = if places.iter().any(|p| crosses(&p.1)) { 1. } else { places.iter().filter(|p| within(&p.1)).map(|p| size(&p.1)).sum::<f64>() / (std::f64::consts::PI * inner * inner) };
    Ball { places, area, middle, round, shown }
}

/// Refuse what is painted as an eye and cannot show one.
pub fn check(model: &Model) -> Result<()> {
    if !model.materials.iter().any(is_eye) {
        return Ok(());
    }
    let world = model.world(&BTreeMap::new());
    for (i, part) in model.parts.iter().enumerate() {
        let look = |s: usize| sight(model, part, world[i].translation, s).map(|x| x.1);
        let found = balls(part, &look);
        // Chips of a ball that lids cut off stay white.
        let most = found.iter().map(|b| b.area).fold(0., f64::max);
        for b in found.iter().filter(|b| b.area > most * 0.25) {
            let at = (b.middle + world[i].translation).to_array().map(|x| (x * 1000.).round() / 1000. + 0.);
            let spoken = format!("[{}, {}, {}]", at[0], at[1], at[2]);
            let fault = if !b.round {
                Fault::new("eye_not_round", format!("The eye near {spoken} is not one ball. The family \"eye\" bends light as a ball does, and draws the iris in the middle of it."))
                    .fix("Give each eye one `sphere(0.012).at([0.032, 1.6, -0.09]).paint(eye)` or an `ellipsoid` that is not flat, apart from the other eye. For a flat, square or drawn eye use plain materials: a disc for the white and a smaller dark one on it, with roughness 0.2.")
            } else if b.shown < 0.05 {
                Fault::new("eye_hidden", format!("The eye near {spoken} shows no iris: other shapes cover the side it looks to."))
                    .fix("Move the ball out until a third of it shows, or cut a wider opening. `gaze: \"out\"` in its material makes it look straight out of the head, and `gaze: [x, y, z]` at a point. For a closed eye paint the ball with the skin.")
            } else {
                continue;
            };
            return Err(fault.part(&part.name));
        }
    }
    Ok(())
}
/// Let one bone carry the whole of each eye. Skin shares its bones along a
/// neck, and an eye that shares them too turns into an egg when the head bends.
pub fn hold(model: &mut Model) {
    let Some(mut bones) = model.skeleton.take() else { return };
    if model.materials.iter().any(is_eye) {
        let world = model.world(&BTreeMap::new());
        for (&i, weights) in &mut bones.weights {
            let part = &model.parts[i];
            let found = balls(part, &|s| sight(model, part, world[i].translation, s).map(|x| x.1));
            let mut digest = blake3::Hasher::new_derive_key("modeler eyes on bones");
            digest.update(part.digest.as_bytes());
            let mut changed = false;
            for b in &found {
                let mut points: Vec<u32> = b.places.iter().flat_map(|p| part.solid.triangles[p.0]).collect();
                points.sort_unstable();
                points.dedup();
                let mut sums: BTreeMap<u16, f64> = BTreeMap::new();
                for (bone, share) in points.iter().flat_map(|&p| weights[p as usize]) {
                    *sums.entry(bone).or_default() += f64::from(share);
                }
                let Some((&bone, _)) = sums.iter().max_by(|a, b| a.1.total_cmp(b.1)) else { continue };
                for &p in &points {
                    weights[p as usize] = [(bone, 1.), (0, 0.), (0, 0.), (0, 0.)];
                }
                digest.update(&bone.to_le_bytes()).update(&(points.len() as u64).to_le_bytes());
                changed = true;
            }
            if changed {
                model.parts[i].digest = digest.finalize().to_hex().to_string();
            }
        }
    }
    model.skeleton = Some(bones);
}
/// The eye material of a surface, and where it looks.
fn sight(model: &Model, part: &Part, origin: DVec3, surface: usize) -> Option<(u32, Gaze)> {
    let m = part.solid.surfaces[surface].material.or(part.material)?;
    let found = model.materials.get(m as usize).filter(|m| is_eye(m))?;
    Some((m, gaze(found, origin)))
}

/// Give every eye its picture and layout, next to what the model already wears.
pub fn dress<'a>(model: &Model, dressing: &'a Dressing) -> Cow<'a, Dressing> {
    let mut out = Cow::Borrowed(dressing);
    let mut drawn: BTreeMap<u32, usize> = BTreeMap::new();
    for (&i, places) in &*places(model) {
        let out = out.to_mut();
        let part = &model.parts[i];
        let uvs = out.uvs.entry(i).or_insert_with(|| vec![[[0.; 2]; 3]; part.solid.triangles.len()]);
        for (t, corners) in part.solid.triangles.iter().enumerate() {
            let Some(&uv) = places.get(corners) else { continue };
            let Some(m) = part.solid.surfaces[part.solid.owner[t] as usize].material.or(part.material) else { continue };
            uvs[t] = uv;
            let color = *drawn.entry(m).or_insert_with(|| {
                out.textures.push(picture(&model.materials[m as usize]));
                out.textures.len() - 1
            });
            out.maps.insert(m, Maps { color: Some(color), ..Maps::default() });
        }
    }
    out
}

/// For parts with eyes, the place in the picture of every triangle of an eye,
/// found by its corners. Cutting other faces up leaves those as they are.
pub type Places = BTreeMap<usize, BTreeMap<[u32; 3], [[f32; 2]; 3]>>;

/// Where the eyes of a model look, or looked before it was bent.
pub fn places(model: &Model) -> Arc<Places> {
    if let Some(known) = &model.eyes {
        return known.clone();
    }
    let mut out = Places::new();
    if model.materials.iter().any(is_eye) {
        let world = model.world(&BTreeMap::new());
        for (i, part) in model.parts.iter().enumerate() {
            let found = balls(part, &|s| sight(model, part, world[i].translation, s).map(|x| x.1));
            if !found.is_empty() {
                let corners = |t: usize| part.solid.triangles[t];
                out.insert(i, found.iter().flat_map(|b| &b.places).map(|&(t, uv)| (corners(t), uv)).collect());
            }
        }
    }
    Arc::new(out)
}

fn picture(m: &Material) -> Vec<u8> {
    let paint = Paint::of(m);
    let at = |x: usize| (x as f64 + 0.5) / EDGE as f64;
    let texel = |i: usize| paint.at([at(i % EDGE), at(i / EDGE)]).to_array().map(|x| (encode(x) * 255.).round() as u8);
    let bytes: Vec<u8> = (0..EDGE * EDGE).flat_map(texel).collect();
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, EDGE as u32, EDGE as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    // Writing to memory cannot fail.
    if let Ok(mut w) = e.write_header() {
        let _ = w.write_image_data(&bytes);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn model(text: &str) -> Model {
        let doc = crate::kernel::recipe::run(text, &Default::default()).unwrap();
        crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0
    }
    /// The points of a part's eyes whose texture shows the iris, and the
    /// normals there.
    fn irises(m: &Model, part: usize) -> Vec<(DVec3, DVec3)> {
        let p = &m.parts[part];
        let found = balls(p, &|s| sight(m, p, p.origin, s).map(|x| x.1));
        let mut out = vec![];
        for (t, uv) in found.into_iter().flat_map(|b| b.places) {
            assert!(uv.iter().flatten().all(|x| (0. ..=1.).contains(x)), "{uv:?}");
            for (k, uv) in uv.into_iter().enumerate() {
                if (DVec2::from(uv.map(f64::from)) - 0.5).length() < IRIS {
                    out.push((p.solid.corners(t)[k] + p.origin, p.solid.normal(t)));
                }
            }
        }
        out
    }
    const EYE: &str = "const eye = material(\"eye\", { iris: \"#4a7a9c\", shading: { family: \"eye\" } })\n";

    #[test]
    fn a_ball_shows_one_iris_half_as_wide_in_front() {
        let m = model(&format!("{EYE}part(\"a\", sphere(0.012, {{ segments: 48 }}).at([0.03, 1.6, -0.1]).mirror(\"x\"), {{ material: eye }})"));
        for side in [-1., 1.] {
            let one: Vec<_> = irises(&m, 0).into_iter().filter(|x| x.0.x * side > 0.).collect();
            assert!(one.len() > 20, "{}", one.len());
            assert!(one.iter().all(|x| x.1.z < 0.), "only in front");
            let off = |p: DVec3| p.truncate().distance(DVec2::new(0.03 * side, 1.6)) / 0.012;
            let far = one.iter().map(|x| off(x.0)).fold(0., f64::max);
            assert!((0.38..0.49).contains(&far), "{far}");
        }
    }
    /// How far from the middle of the picture it stays dark.
    #[test]
    fn the_pupil_is_as_wide_as_the_material_says() {
        let wide = |more: &str| {
            let m = model(&format!("part(\"a\", sphere(0.012), {{ material: material(\"eye\", {{ iris: \"#d9a520\", {more}shading: {{ family: \"eye\" }} }}) }})"));
            let paint = Paint::of(m.materials.iter().find(|m| is_eye(m)).unwrap());
            (0..200).map(|i| f64::from(i) / 200.).take_while(|r| paint.at([0.5 + r * IRIS, 0.5]).max_element() < 0.05).last().unwrap()
        };
        for (more, expected) in [("", PUPIL), ("pupil: 0.7, ", 0.7), ("pupil: 0.1, ", 0.1)] {
            assert!((wide(more) - expected).abs() < 0.02, "{more}: {}", wide(more));
        }
    }
    #[test]
    fn lids_do_not_move_the_iris_and_eyes_on_the_side_look_aside() {
        let set = |x: f64, z: f64, lids: &str| {
            model(&format!("{EYE}part(\"a\", sphere(0.1).at([0, 0, 0]).add(sphere(0.02, {{ segments: 48 }}).at([{x}, 0, {z}]).paint(eye){lids}))"))
        };
        // Half the ball is inside the head, and more above it.
        for lids in ["", ", box(0.06, 0.03, 0.06).at([0, 0.022, -0.1])"] {
            let all = irises(&set(0., -0.095, lids), 0);
            let middle = all.iter().filter(|x| x.0.y < 0.).map(|x| x.0.truncate().length()).fold(0., f64::max);
            assert!(!all.is_empty() && (0.007..0.0103).contains(&middle), "{lids}: {middle}");
        }
        let all = irises(&set(0.095, 0., ""), 0);
        assert!(!all.is_empty() && all.iter().all(|x| x.1.x > 0.7), "it looks to the right");
    }
    #[test]
    fn a_material_says_where_its_eyes_look() {
        let toward = |gaze: &str| {
            let eye = EYE.replace("{ iris", &format!("{{ gaze: {gaze}, iris"));
            let m = model(&format!("{eye}part(\"a\", sphere(0.1).add(sphere(0.02).at([-0.07, 0, -0.07]).mirror(\"x\").paint(eye)))"));
            let all: Vec<_> = irises(&m, 0).into_iter().filter(|x| x.0.x > 0.).collect();
            all.iter().map(|x| x.1).sum::<DVec3>().normalize()
        };
        assert!(toward("\"front\"").dot(DVec3::NEG_Z) > 0.95);
        assert!(toward("\"out\"").dot(DVec3::new(1., 0., -1.).normalize()) > 0.95);
        assert!(toward("[0, 0.5, -0.5]").dot(DVec3::new(-0.1, 0.7, -0.6).normalize()) > 0.8);
    }
    #[test]
    fn a_shape_that_cannot_be_an_eye_is_refused() {
        let build = |shape: &str| {
            let doc = crate::kernel::recipe::run(&format!("{EYE}part(\"head\", {shape})"), &Default::default());
            doc.and_then(|d| crate::kernel::eval::evaluate(&d, &mut Default::default())).map_or_else(|e| e.code, |_| "fine".into())
        };
        let round = "sphere(0.02, { segments: 32 }).at([0, 0, -0.09]).paint(eye)";
        let mut wrong = vec![];
        for (shape, code) in [
            ("box(0.03, 0.03, 0.01).paint(eye)", "eye_not_round"),
            ("box(0.03, 0.03, 0.03, { round: 0.004 }).paint(eye)", "eye_not_round"),
            ("cylinder(0.02, 0.01, { axis: \"z\" }).paint(eye)", "eye_not_round"),
            ("cylinder(0.02, 0.1).paint(eye)", "eye_not_round"),
            ("sphere(0.02).add(sphere(0.02).at([0.034, 0, 0])).paint(eye)", "eye_not_round"),
            ("sphere(0.02).at([0.021, 0, 0]).mirror(\"x\").paint(eye)", "fine"),
            ("ellipsoid(0.03, 0.036, 0.009).paint(eye)", "fine"),
            ("sphere(0.02).paint(material(\"b\", \"bone\", { shading: { family: \"eye\" } }))", "unknown_option"),
            (&format!("sphere(0.1).add({round})"), "fine"),
            (&format!("sphere(0.1).add({round}, cylinder(0.0165, 0.06, {{ axis: \"z\" }}).at([0, 0, -0.1]))"), "eye_hidden"),
        ] {
            let got = build(shape);
            if got != code {
                wrong.push(format!("{shape}: {got}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
    #[test]
    fn one_bone_carries_each_eye() {
        let m = model(&format!("{EYE}part(\"a\", blend([sphere(0.1), limb([[0, -0.3, 0], [0, 0, 0]], [0.06, 0.05])], 0.04).add(ellipsoid(0.05, 0.05, 0.05).at([0.04, -0.02, -0.085]).mirror(\"x\").paint(eye)))\n\
            rig([{{ name: \"neck\", head: [0, -0.3, 0], tail: [0, -0.07, 0] }}, {{ name: \"head\", parent: \"neck\", tail: [0, 0.1, 0] }}])"));
        let (p, w) = (&m.parts[0], &m.skeleton.as_ref().unwrap().weights[&0]);
        let mut points = 0;
        for t in 0..p.solid.triangles.len() {
            if sight(&m, p, p.origin, p.solid.owner[t] as usize).is_some() {
                points += 1;
                assert!(p.solid.triangles[t].iter().all(|&i| w[i as usize][0] == (1, 1.)));
            }
        }
        assert!(points > 100 && w.iter().any(|w| w[0].1 < 0.9), "the skin still shares its bones");
    }
    #[test]
    fn eyes_turn_with_the_head() {
        let m = model(&format!("{EYE}part(\"a\", ellipsoid(0.2, 0.3, 0.2).add(ellipsoid(0.05, 0.05, 0.05).at([0.04, 0, -0.085]).mirror(\"x\").paint(eye)))\n\
            rig([{{ name: \"head\", head: [0, -0.14, 0], tail: [0, 0.1, 0] }}])"));
        let turns = [("head".to_owned(), crate::kernel::organic::skin::turn([0., 90., 0.]))].into();
        let bent = crate::kernel::organic::skin::pose(&m, &turns);
        assert_eq!(*places(&m), *places(&bent));
        // A look at the front of the turned head: it looks to the left now.
        let iris = |m: &Model| {
            let (p, places) = (&m.parts[0], places(m));
            let near = |uv: &[[f32; 2]; 3]| uv.iter().all(|c| (DVec2::from(c.map(f64::from)) - 0.5).length() < IRIS);
            let all = (0..p.solid.triangles.len()).filter(|t| places[&0].get(&p.solid.triangles[*t]).is_some_and(near));
            all.map(|t| p.solid.normal(t)).sum::<DVec3>().normalize()
        };
        assert!(iris(&m).z < -0.95 && iris(&bent).x < -0.95, "{} {}", iris(&m), iris(&bent));
    }
    #[test]
    fn the_file_holds_an_eye_with_a_picture_of_its_own() {
        let m = model(&format!("{EYE}const oak = material(\"oak\")\npart(\"a\", [sphere(0.1).at([0, 1, 0]).paint(eye), box(1, 0.5, 1).at([0, 0.25, 0]).paint(oak)])"));
        let bytes = crate::kernel::glb::write(&m).unwrap();
        assert_eq!(bytes, crate::kernel::glb::write(&m).unwrap());
        let (doc, _, images) = (gltf::Gltf::from_slice(&bytes).unwrap(), (), dress(&m, &Dressing::default()).textures.clone());
        let eye = doc.materials().find(|m| m.name() == Some("eye")).unwrap();
        let pbr = eye.pbr_metallic_roughness();
        assert!(pbr.base_color_texture().is_some() && (pbr.roughness_factor() - ROUGHNESS as f32).abs() < 1e-6);
        assert!(doc.materials().find(|m| m.name() == Some("oak")).unwrap().pbr_metallic_roughness().base_color_texture().is_none());
        assert_eq!(images.len(), 1);
        let of = |x: f64| Paint::of(&m.materials[0]).at([0.5 + x, 0.5]);
        assert!(of(0.).max_element() < 0.02, "a black pupil");
        assert!(of(0.12).z > of(0.12).x * 1.5, "a blue iris");
        assert!(of(0.3).min_element() > 0.7, "a white around it");
    }
}
