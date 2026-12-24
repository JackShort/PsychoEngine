//! Things seen through: clear materials, and the parts out of focus.
use super::{
    around::Around,
    material::Look,
    paint::{Painter, Tile},
    raster::{EMPTY, Role, SAMPLES, Seen, offset, peel},
    surface::tone,
};
use glam::Vec3;

/// More panes than this behind each other look like the last one.
const DEEPEST: usize = 8;

/// The clear faces in front of everything solid, nearest first, found one
/// depth at a time (after Everitt, "Interactive order-independent
/// transparency", 2001).
pub fn layers(tile: &Tile, solid: &Seen) -> Vec<Seen> {
    if !tile.scene.looks.iter().any(Look::clear) {
        return vec![];
    }
    let role = |part: u32, clear| if clear && tile.solid[part as usize] { Role::Show } else { Role::Skip };
    let mut out: Vec<Seen> = vec![];
    while out.len() < DEEPEST {
        let next = peel(tile.scene, tile.camera, tile.size, &role, solid, out.last());
        if next.ids.iter().all(|&id| id == EMPTY) {
            break;
        }
        out.push(next);
    }
    out
}

/// Add light without passing white.
fn screen(under: Vec3, light: Vec3) -> Vec3 {
    under + light * (Vec3::ONE - under).max(Vec3::ZERO)
}

impl Painter<'_> {
    /// Lay the clear layers over a pixel from the back to the front.
    pub fn clear(&self, color: Vec3, x: usize, y: usize, capped: &[bool; SAMPLES]) -> Vec3 {
        let at = (y * self.seen.width + x) * SAMPLES;
        let mut out = color;
        for layer in self.clear.iter().rev() {
            let ids = &layer.ids[at..at + SAMPLES];
            let under = out;
            for s in 0..SAMPLES {
                let id = ids[s];
                if id == EMPTY || ids[..s].contains(&id) {
                    continue;
                }
                // One look for all the samples that see this face.
                let (mut middle, mut count, mut shown) = ([0f64; 2], 0f64, 0f32);
                for k in (s..SAMPLES).filter(|&k| ids[k] == id) {
                    let o = offset(k);
                    middle = [middle[0] + o[0], middle[1] + o[1]];
                    count += 1.;
                    shown += if capped[k] { 0. } else { 1. };
                }
                let mut hit = self.tile.hit(id, x as f64 + middle[0] / count, y as f64 + middle[1] / count);
                let look = self.tile.material(id, &mut hit).0;
                let light = self.shade(&look, &hit, Around { share: 1., key: 1., escape: 1., crease: 1. });
                // A pane seen at a slant is thicker.
                let edge = 1. - hit.n.dot(hit.view).max(0.);
                let film = look.opacity + (1. - look.opacity) * 0.5 * edge * edge;
                // A strong glow outshines what lies behind it.
                let veil = 1. - 0.8 * light.glow.max_element().clamp(0., 1.);
                let through = under.lerp(tone(light.body), film) * veil;
                out += (screen(through, tone(light.shine + light.glow) - tone(Vec3::ZERO)) - under)
                    * (shown / SAMPLES as f32);
            }
        }
        out
    }

    /// Lay the parts out of focus over a pixel as pale glass.
    pub fn ghosts(&self, color: Vec3, x: usize, y: usize, capped: &[bool; SAMPLES]) -> Vec3 {
        let Some(ghosts) = &self.ghosts else { return color };
        let at = (y * ghosts.width + x) * SAMPLES;
        let mut out = Vec3::ZERO;
        for (s, &capped) in capped.iter().enumerate() {
            let (id, key) = (ghosts.ids[at + s], ghosts.keys[at + s]);
            if id == EMPTY || capped {
                out += color;
                continue;
            }
            let o = offset(s);
            let hit = self.tile.hit(id, x as f64 + o[0], y as f64 + o[1]);
            let edge = 1. - hit.n.dot(hit.view).max(0.);
            let film = 0.10 + 0.45 * edge * edge;
            let behind = self.seen.keys[at + s];
            let strength = if behind == f32::INFINITY {
                film
            } else if key < behind {
                film * 0.3
            } else {
                0.
            };
            out += color.lerp(self.inks.glass, strength);
        }
        out / SAMPLES as f32
    }
}
