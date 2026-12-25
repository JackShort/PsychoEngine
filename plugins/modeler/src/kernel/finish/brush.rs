//! Which way a brushed surface was brushed.
//!
//! The engine stretches a highlight along a direction measured in the image,
//! and every chart lies in the image at its own angle. One angle for a whole
//! material would therefore turn from chart to chart. This writes an image of
//! directions instead. On each texel it holds the grain of the piece, laid
//! onto the surface: the way the recipe names, else along the piece's longest
//! side.
//!
//! All materials of a model share their images, and the engine keeps one
//! direction and strength for each place in them. So the strength is in the
//! image too, and is zero where nothing is brushed.
use super::{EMPTY, Ground, image};
use crate::kernel::model::Model;
use glam::{Vec2, Vec3};
use rayon::prelude::*;

/// Where the grain points nearly straight out of the surface, as on the end of
/// a rod, the surface is brushed along the wider way across instead. A round
/// surface changes over between these, and is not brushed in between.
const TURN: [f32; 3] = [0.90, 0.95, 0.985];

/// The direction of brushing on a surface that faces `n`, in part space, and
/// how clear it is. `grain` and `across` are axes of the piece.
fn way(grain: Vec3, across: Vec3, n: Vec3) -> (Vec3, f32) {
    let out = grain.dot(n).abs();
    let (along, clear) = if out < TURN[1] {
        (grain, (TURN[1] - out) / (TURN[1] - TURN[0]))
    } else {
        (across, (out - TURN[1]) / (TURN[2] - TURN[1]))
    };
    ((along - n * along.dot(n)).normalize_or_zero(), clear.clamp(0., 1.))
}

impl Ground {
    /// The image of directions, or nothing when no material is brushed. Red
    /// and green hold the direction to the right and up in the image, blue the
    /// strength. `metal` tells how much metal a texel shows: what covers brushed
    /// metal, such as dirt or paint, is not brushed.
    pub(super) fn brush(&self, model: &Model, metal: &(dyn Fn(usize) -> f32 + Sync)) -> Option<Vec<u8>> {
        // Strength, the turn from the grain, and the metal of the bare surface.
        let brushed: Vec<Option<(f32, Vec2, f32)>> = model
            .materials
            .iter()
            .map(|m| {
                let a = m.anisotropy.as_ref().filter(|_| m.family().brushed())?;
                let (sin, cos) = libm::sincosf(a.rotation.unwrap_or(0.) as f32);
                let bare = crate::kernel::preview::material::Look::of(m).metal;
                Some((a.strength.unwrap_or(1.) as f32, Vec2::new(cos, sin), bare)).filter(|b| b.0 > 0.)
            })
            .collect();
        let t = &self.texels;
        let paint = |f: usize| {
            let f = &t.faces[f];
            let part = &model.parts[f.part as usize];
            part.solid.surfaces[part.solid.owner[f.triangle as usize] as usize].material.or(part.material)
        };
        let of: Vec<_> = (0..t.faces.len()).map(|f| paint(f).and_then(|m| *brushed.get(m as usize)?)).collect();
        if of.iter().all(Option::is_none) {
            return None;
        }
        let byte = |x: f32| (x.clamp(0., 1.) * 255.).round() as u8;
        const NONE: [u8; 4] = [255, 128, 0, 255];
        let mut out: Vec<[u8; 4]> = (0..t.face.len())
            .into_par_iter()
            .map(|i| {
                let Some((strength, turn, bare)) = of.get(t.face[i] as usize).copied().flatten() else { return NONE };
                let f = &t.faces[t.face[i] as usize];
                let Some(form) = &self.forms[f.part as usize] else { return NONE };
                let axes = form.pieces[form.of[f.triangle as usize] as usize].turn.transpose();
                let (d, clear) = way(axes.x_axis, axes.y_axis, f.smooth(t.at[i]));
                let flat = Vec2::new(f.right.normalize_or_zero().dot(d), f.up.normalize_or_zero().dot(d)).normalize_or(Vec2::X);
                let flat = turn.rotate(flat);
                let shown = if bare > 0.5 { (metal(i) / bare).min(1.) } else { 1. };
                [byte(flat.x * 0.5 + 0.5), byte(flat.y * 0.5 + 0.5), byte(strength * clear * shown), 255]
            })
            .collect();
        image::spread(t.size, &mut out, &|i| t.face[i] != EMPTY);
        Some(out.into_iter().flat_map(|[r, g, b, _]| [r, g, b]).collect())
    }
}

#[cfg(test)]
mod tests {
    use crate::kernel::finish::tests::{built, place};
    use crate::kernel::{glb, model::Model};
    use glam::Vec3;
    use serde_json::Value;

    /// The direction the engine stretches along at a point, worked out as it
    /// does, from how the image lies on the triangle there. Also the strength.
    fn read(m: &Model, part: usize, p: [f64; 3]) -> (Vec3, f32) {
        let f = m.finish.as_ref().unwrap();
        let (size, image) = (f.size() as usize, f.brush.as_ref().unwrap());
        let (at, right, up) = place(m, part, p);
        let [x, y] = at.map(|x| ((x * size as f32) as usize).min(size - 1));
        let i = (y * size + x) * 3;
        let c = [0, 1, 2].map(|k| f32::from(image[i + k]) / 255.);
        ((right.as_vec3() * (c[0] * 2. - 1.) + up.as_vec3() * (c[1] * 2. - 1.)).normalize(), c[2])
    }
    fn json(m: &Model) -> Value {
        let glb = glb::write(m).unwrap();
        let n = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        serde_json::from_slice(&glb[20..20 + n]).unwrap()
    }
    const STEEL: &str = "const m = material(\"m\", \"steel\", { wear: 0, dirt: 0, anisotropy: { strength: 0.8 } })\n";

    #[test]
    fn every_face_of_a_box_is_brushed_along_it() {
        let m = built(&format!("{STEEL}part(\"a\", box(0.6, 0.2, 0.1), {{ material: m }})"));
        for p in [[0.1, 0., -0.05], [-0.1, 0.02, 0.05], [0.1, 0.1, 0.], [0.1, -0.1, 0.]] {
            let (d, s) = read(&m, 0, p);
            assert!(d.x.abs() > 0.99 && (s - 0.8).abs() < 0.02, "{p:?} {d} {s}");
        }
        // The ends cannot follow it, so they go the wider way across.
        for x in [-0.3, 0.3] {
            let (d, s) = read(&m, 0, [x, 0.02, 0.01]);
            assert!(d.y.abs() > 0.99 && s > 0.75, "{d} {s}");
        }
    }
    #[test]
    fn a_grain_and_a_rotation_turn_it() {
        let m = built(&format!("{STEEL}part(\"a\", box(0.6, 0.2, 0.1).paint(m, {{ grain: \"y\" }}))"));
        for p in [[0.1, 0., -0.05], [-0.1, 0.02, 0.05], [0.3, 0., 0.]] {
            assert!(read(&m, 0, p).0.y.abs() > 0.99, "{p:?}");
        }
        // An eighth of a turn to the left, seen from outside.
        let turned = STEEL.replace("0.8 }", "0.8, rotation: 0.7853981 }");
        let m = built(&format!("{turned}part(\"a\", box(0.6, 0.2, 0.1), {{ material: m }})"));
        for (p, n) in [([0.1, 0., -0.05], Vec3::NEG_Z), ([0.1, 0.1, 0.], Vec3::Y), ([0.1, 0., 0.05], Vec3::Z)] {
            let (d, want) = (read(&m, 0, p).0, (Vec3::X + n.cross(Vec3::X)).normalize());
            assert!(d.dot(want).abs() > 0.99, "{p:?} {d} {want}");
        }
    }
    #[test]
    fn a_cylinder_is_brushed_along_its_axis_all_round() {
        let m = built(&format!("{STEEL}part(\"a\", cylinder(0.05, 0.4), {{ material: m }})"));
        for i in 0..24 {
            let (s, c) = (f64::from(i) * 0.26 + 0.05).sin_cos();
            let (d, k) = read(&m, 0, [0.0498 * s, 0.03 * c, 0.0498 * c]);
            assert!(d.y.abs() > 0.99 && k > 0.75, "{i}: {d} {k}");
        }
        let (a, b) = (read(&m, 0, [0.02, 0.2, 0.01]).0, read(&m, 0, [-0.02, 0.2, -0.02]).0);
        assert!(a.dot(b).abs() > 0.99 && a.y.abs() < 0.01, "one way across the end");
    }
    #[test]
    fn what_is_not_bare_metal_is_not_brushed() {
        let two = "const coat = material(\"coat\", \"paint\", { wear: 0, dirt: 0 })\npart(\"a\", box(0.4, 0.2, 0.2), { material: m })\npart(\"b\", box(0.4, 0.2, 0.2).move([0, 1, 0]), { material: coat })";
        let m = built(&format!("{STEEL}{two}"));
        assert!(read(&m, 0, [0., 0., -0.1]).1 > 0.75 && read(&m, 1, [0., 1., -0.1]).1 < 0.01);
        // Both read one image, because they share all others.
        let v = json(&m);
        let ext = |i: usize| v["materials"][i]["extensions"]["KHR_materials_anisotropy"].clone();
        assert_eq!(ext(0), ext(1));
        assert_eq!(ext(0)["anisotropyStrength"], 1);
        assert!(ext(0)["anisotropyTexture"]["index"].is_u64());
        // A layer of paint hides the brushing.
        let layered = STEEL.replace("wear: 0,", "wear: 0, layers: [{ name: \"coat\", preset: \"paint\", on: { height: { below: 0.2, width: 0.02 } } }],");
        let m = built(&format!("{layered}part(\"a\", box(0.4, 0.4, 0.4).on([0, 0, 0]), {{ material: m }})"));
        let (low, high) = (read(&m, 0, [0., 0.1, -0.2]).1, read(&m, 0, [0., 0.3, -0.2]).1);
        assert!(low < 0.05 && high > 0.75, "{low} {high}");
    }
    #[test]
    fn nothing_is_written_without_a_brushed_material() {
        let m = built("part(\"a\", box(0.4, 0.2, 0.2), { material: material(\"m\", \"steel\") })");
        assert!(m.finish.as_ref().unwrap().brush.is_none());
        let v = json(&m);
        assert_eq!(v["textures"].as_array().unwrap().len(), 3);
        assert!(v["materials"][0]["extensions"].is_null());
    }
}
