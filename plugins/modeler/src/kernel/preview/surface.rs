//! What a surface sends to the viewer from one point: its material there, and
//! how that answers the studio's light.
use super::{
    around::Around,
    material::{Look, encode},
    paint::{Hit, Painter, Tile},
    raster::INSIDE,
    texture,
};
use glam::Vec3;

/// Strength of the dome and of the key light on a white surface.
pub const DOME: f32 = 0.42;
pub const KEY: f32 = 0.78;
/// Colour and exposure of the lamps and of what surrounds the model, fitted to
/// balls of known colours in the sun of a new project. The sky there is
/// nearly white.
const SUN: Vec3 = Vec3::new(1.16, 1.06, 0.83);
const SKY: Vec3 = Vec3::new(1.02, 1.04, 0.94);

/// Light from one point, by the way it left the surface. Clear materials let
/// the body fade but keep their shine and glow.
pub struct Light {
    pub body: Vec3,
    pub shine: Vec3,
    pub glow: Vec3,
}

impl Tile<'_> {
    /// The material where a line of sight meets a triangle, with the normal
    /// turned by its texture, and how open the texture says it lies. Every
    /// picture reads materials here and nowhere else.
    pub fn material(&self, id: u32, hit: &mut Hit) -> (Look, f32) {
        let (camera, scene, t) = (self.camera, self.scene, (id & !INSIDE) as usize);
        let pixel = 1. / camera.scale_at(camera.depth(hit.p.as_dvec3())) as f32;
        if let Some(tuft) = scene.tufts.get(&t) {
            let mix = |v: [Vec3; 3]| v[0] * hit.weights.x + v[1] * hit.weights.y + v[2] * hit.weights.z;
            let uv = tuft.uv[0] * hit.weights.x + tuft.uv[1] * hit.weights.y + tuft.uv[2] * hit.weights.z;
            let light = tuft.picture.as_ref().map_or(1., |p| p.at(uv.to_array())[0]);
            return (Look { color: in_game(mix(tuft.tint) * light), roughness: tuft.roughness, metal: tuft.metal, ..Look::clay() }, 1.);
        }
        if let Some(wear) = &scene.wear {
            return (wear.look(scene, t, id & INSIDE != 0, hit), 1.);
        }
        let baked = scene.finish.as_ref().and_then(|f| texture::look(f, scene, t, hit, pixel));
        let (mut look, open) = baked.unwrap_or_else(|| (*scene.look(t), 1.));
        if let (Some(uv), Some(Some(paint))) = (scene.eyes.get(&t), scene.paints.get(scene.tags[t].look as usize)) {
            let at = uv[0] * hit.weights.x + uv[1] * hit.weights.y + uv[2] * hit.weights.z;
            (look.color, look.roughness) = (paint.at(at.to_array().map(f64::from)), paint.roughness);
        }
        look.color = in_game(look.color);
        (look, open)
    }
}
impl Painter<'_> {
    pub fn shade(&self, look: &Look, hit: &Hit, around: Around) -> Light {
        let (studio, p) = (self.studio, hit.p + hit.g * self.studio.grain() * 1.2);
        let Around { share, key, escape, crease } = around;
        let dome = self.dome.brightness(hit.n, studio.up);
        let share = share * crease;
        // Cast shadows on open faces stay pale, so the form inside them can still
        // be read. Deep and narrow places get none of that and go dark.
        let open = ((share - 0.25) / 0.45).clamp(0., 1.);
        let pale = 0.35 * open * open * (3. - 2. * open);
        let key = pale + (1. - pale) * key;
        let bounce = (1. - share) * 0.16;
        let light = SKY * DOME * dome * (look.color * bounce + share)
            + SUN
                * (KEY * studio.key(hit.n) * key * (0.6 + 0.4 * crease)
                    + 0.22 * studio.rim(p, hit.n)
                    + 0.10 * studio.fill(hit.n) * share);
        // Environment reflection with Karis' fit for the split sum (2014).
        let facing = hit.n.dot(hit.view).max(0.);
        let r = hit.n * (2. * facing) - hit.view;
        let rough = look.roughness.max(0.05);
        let f0 = Vec3::splat(0.04).lerp(look.color, look.metal);
        let (rx, ry, rz, rw) = (1. - rough, 0.0425 - 0.0275 * rough, 1.04 - 0.572 * rough, 0.022 * rough - 0.04);
        let a = (rx * rx).min(libm::exp2f(-9.28 * facing)) * rx + ry;
        let (scale, bias) = (-1.04 * a + rz, 1.04 * a + rw);
        let escape = escape * (0.5 + 0.5 * crease);
        let mirror = studio.mirror(hit.p, r, rough) * escape + (1. - escape) * 0.10;
        let shine = (f0 * scale + bias.max(0.)) * mirror;
        Light { body: look.color * (1. - look.metal) * light, shine: shine * SKY, glow: look.glow }
    }
}

/// A surface colour as the renderer reads it. Textures hold sRGB, and its
/// shaders square what they hold, so middle tones come out a little brighter.
fn in_game(c: Vec3) -> Vec3 {
    let held = Vec3::from_array(c.to_array().map(encode));
    held * held
}

/// Light as the player's screen shows it: the default `film` curve and grade
/// of `world::grading`, before the sRGB encoding. The curve works on each
/// channel alone, so orange turns yellower, red purer and dark wood warmer.
/// A preview without it would lead an agent to the wrong colours.
pub fn tone(c: Vec3) -> Vec3 {
    let raw = c.max(Vec3::ZERO) * 0.87;
    let film = (raw * (2.51 * raw + 0.03)) / (raw * (2.43 * raw + 0.59) + 0.14);
    let film = film.min(Vec3::ONE);
    let grey = Vec3::splat(film.dot(Vec3::new(0.2126, 0.7152, 0.0722)));
    (grey.lerp(film, 1.018) * Vec3::new(1.014, 1.006, 0.987) + Vec3::new(0.002, 0.004, 0.009)).max(Vec3::ZERO)
}
