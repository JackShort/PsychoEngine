//! What stands around each pixel and takes light from it. Pixels look in
//! different directions and share what they find with their neighbours.
use super::{
    light::TURNS,
    paint::{Hit, Painter},
    raster::{EMPTY, INSIDE},
};
use glam::Vec3;
use rayon::prelude::*;

/// What the surroundings leave of the light at a pixel.
#[derive(Clone, Copy, Default)]
pub struct Around {
    /// Of the dome's diffuse light.
    pub share: f32,
    /// Of the key light.
    pub key: f32,
    /// Of the mirrored room.
    pub escape: f32,
    /// Fine shade from nearby creases alone.
    pub crease: f32,
}

impl Around {
    fn plus(self, o: Self) -> Self {
        Self {
            share: self.share + o.share,
            key: self.key + o.key,
            escape: self.escape + o.escape,
            crease: self.crease + o.crease,
        }
    }
    fn scale(self, k: f32) -> Self {
        Self { share: self.share * k, key: self.key * k, escape: self.escape * k, crease: self.crease * k }
    }
}

impl Painter<'_> {
    /// The averaged surroundings of this pixel, or of a neighbour that shows
    /// the same face, for a face that only clips the pixel.
    pub fn nearby(&self, id: u32, g: Vec3, x: usize, y: usize) -> Option<Around> {
        let [w, h] = self.tile.size;
        let scene = self.tile.scene;
        let part = |id: u32| scene.tags[(id & !INSIDE) as usize].part;
        let near = [[0i32, 0], [-1, 0], [1, 0], [0, -1], [0, 1], [-1, -1], [1, -1], [-1, 1], [1, 1]];
        near.into_iter().find_map(|[dx, dy]| {
            let (x, y) = (x.wrapping_add_signed(dx as isize), y.wrapping_add_signed(dy as isize));
            let other = *self.ids.get(y.wrapping_mul(w).wrapping_add(x)).filter(|_| x < w && y < h)?;
            let same = if id == EMPTY || other == EMPTY {
                id == other
            } else {
                id == other || (part(id) == part(other) && scene.face(other & !INSIDE).dot(g) > 0.9)
            };
            same.then(|| self.around[y * w + x])
        })
    }
    pub fn look_around(&self, hit: &Hit, turn: Option<usize>) -> Around {
        let open = self.dome.open(hit.p + hit.g * self.dome.grain(), turn);
        let r = hit.n * (2. * hit.n.dot(hit.view)) - hit.view;
        Around {
            share: self.dome.ambient(&open, hit.n, self.studio.up),
            key: self.studio.key_share(hit.p + hit.g * self.studio.grain() * 1.2, hit.n, turn),
            escape: self.dome.escape(&open, r),
            crease: 1.,
        }
    }

    pub fn floor_around(&self, p: Vec3, turn: Option<usize>) -> Around {
        Around {
            share: self.dome.ambient(&self.dome.open(p, turn), Vec3::Y, Vec3::Y),
            key: self.studio.key_share(p, Vec3::Y, turn),
            escape: 1.,
            crease: 1.,
        }
    }

    /// Everything `nearby` gives, for all pixels.
    pub fn surroundings(&self, depth: &[f32]) -> Vec<Around> {
        let [w, h] = self.tile.size;
        let ids = self.ids;
        let scene = self.tile.scene;
        let camera = self.tile.camera;
        let reach_px = (w.min(h) as f32 * 0.035).clamp(4., 40.);
        let places: Vec<Vec3> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                if ids[i] == EMPTY {
                    return Vec3::NAN;
                }
                let (from, along) = camera.ray((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
                let d = f64::from(depth[i]);
                (from + along * if camera.perspective { d / -along.dot(camera.back) } else { d }).as_vec3()
            })
            .collect();
        let compass: Vec<[f32; 2]> = (0..128)
            .map(|i| libm::sincosf(i as f32 / 128. * std::f32::consts::TAU))
            .map(|(sin, cos)| [cos, sin])
            .collect();
        let raw: Vec<Around> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % w, i / w);
                // Any four by four pixels hold each turn once, and every share of
                // the dome's axes twice.
                let turn = (x % 2 + y % 2 * 2 + x / 2 % 2 * 4 + y / 2 % 2 * 8) % TURNS;
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                if ids[i] == EMPTY {
                    return self.floor(px, py).map_or(Around::default(), |p| {
                        let reach = reach_px / camera.scale_at(camera.depth(p.as_dvec3())) as f32;
                        let crease = crease(&compass, &places, w, [x, y], p, Vec3::Y, turn, reach_px, reach);
                        Around { crease, ..self.floor_around(p, Some(turn)) }
                    });
                }
                let hit = self.tile.hit(ids[i], px, py);
                let reach = reach_px / camera.scale_at(f64::from(depth[i])) as f32;
                let crease = crease(&compass, &places, w, [x, y], places[i], hit.g, turn, reach_px, reach);
                Around { crease, ..self.look_around(&hit, Some(turn)) }
            })
            .collect();
        // Average the turns away, but not across a step or a corner. Four pixels
        // have no middle one, so the second pass leans the other way.
        let face = |&id: &u32| if id == EMPTY { Vec3::Y } else { scene.face(id & !INSIDE) };
        let faces: Vec<Vec3> = ids.par_iter().map(face).collect();
        let blur = |from: &[Around], before: usize, after: usize| -> Vec<Around> {
            let one = |i: usize| {
                let (x, y, id) = (i % w, i / w, ids[i]);
                let near = if id == EMPTY { 0. } else { reach_px * 0.5 / camera.scale_at(f64::from(depth[i])) as f32 };
                let (mut sum, mut weight) = (Around::default(), 0.);
                for qy in y.saturating_sub(before)..(y + after + 1).min(h) {
                    for qx in x.saturating_sub(before)..(x + after + 1).min(w) {
                        let j = qy * w + qx;
                        let same = ids[j] == id
                            || (id != EMPTY
                                && ids[j] != EMPTY
                                && (depth[j] - depth[i]).abs() < near
                                && faces[j].dot(faces[i]) > 0.8);
                        if same {
                            sum = sum.plus(from[j]);
                            weight += 1.;
                        }
                    }
                }
                sum.scale(1. / weight)
            };
            (0..w * h).into_par_iter().map(one).collect()
        };
        let even = blur(&blur(&raw, 2, 1), 1, 2);
        // Each light still leaves a faint shadow of its own, which looks like
        // dirt on a flat face. Smooth further along the face, but only among
        // pixels lit much alike, so the edges of real shadows stay (after
        // Tomasi and Manduchi, "Bilateral filtering", 1998). Creases are clean.
        let stride = (w.min(h) / 170).max(1) as isize;
        let smooth = |from: &[Around], dx: isize, dy: isize| -> Vec<Around> {
            let one = |i: usize| {
                let (x, y, id, own) = (i % w, i / w, ids[i], from[i]);
                let near = if id == EMPTY { 0. } else { reach_px * 0.1 / camera.scale_at(f64::from(depth[i])) as f32 };
                let (mut sum, mut weight) = (own, 1.);
                for k in [-3, -2, -1, 1, 2, 3] {
                    let (qx, qy) = (x.wrapping_add_signed(dx * k), y.wrapping_add_signed(dy * k));
                    if qx >= w || qy >= h {
                        continue;
                    }
                    let j = qy * w + qx;
                    let same = if id == EMPTY || ids[j] == EMPTY {
                        ids[j] == id
                    } else {
                        faces[j].dot(faces[i]) > 0.95 && (places[j] - places[i]).dot(faces[i]).abs() < near
                    };
                    if same {
                        let alike = |a: f32, b: f32, most: f32| (1. - ((a - b) / most).powi(2)).max(0.);
                        let o = from[j];
                        let k = alike(o.key, own.key, 1.3)
                            * alike(o.share, own.share, 0.6)
                            * alike(o.escape, own.escape, 1.0);
                        sum = sum.plus(o.scale(k));
                        weight += k;
                    }
                }
                Around { crease: own.crease, ..sum.scale(1. / weight) }
            };
            (0..w * h).into_par_iter().map(one).collect()
        };
        let mut out = even;
        for _ in 0..2 {
            out = smooth(&smooth(&out, stride, 0), 0, stride);
        }
        // The strides leave a comb of their own width, so average over one.
        let width = stride as usize;
        if width > 1 { blur(&out, (width - 1) / 2, width / 2) } else { out }
    }
}

/// Fine shade that the dome's maps are too coarse for: how far nearby pixels
/// rise above this pixel's face (after Bavoil and Sainz, "Image-space
/// horizon-based ambient occlusion", 2008).
/// `around` holds the ways to look for every turn, `reach` the radius in metres.
#[allow(clippy::too_many_arguments)]
fn crease(
    around: &[[f32; 2]],
    places: &[Vec3],
    w: usize,
    [x, y]: [usize; 2],
    p: Vec3,
    n: Vec3,
    turn: usize,
    reach_px: f32,
    reach: f32,
) -> f32 {
    const WAYS: usize = 8;
    const STEPS: usize = 4;
    let h = places.len() / w;
    let mut sum = 0.;
    for k in 0..WAYS {
        let [dx, dy] = around[k * TURNS + turn];
        let mut horizon = 0f32;
        for s in 0..STEPS {
            let r = reach_px * (s as f32 + 0.6) / STEPS as f32;
            let (qx, qy) = (x as f32 + 0.5 + dx * r, y as f32 + 0.5 + dy * r);
            if !(qx >= 0. && qy >= 0. && qx < w as f32 && qy < h as f32) {
                break;
            }
            let to = places[qy as usize * w + qx as usize] - p;
            let far = to.length();
            // Also false over the background, which has no place.
            if far > 0. && far < reach * 2. {
                horizon = horizon.max((to.dot(n) / far - 0.12) * (1. - far / (reach * 2.)));
            }
        }
        sum += horizon;
    }
    (1. - 1.5 * sum / WAYS as f32).clamp(0.15, 1.)
}
