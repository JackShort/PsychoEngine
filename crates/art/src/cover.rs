//! Procedural understory from named alpha atlas surfaces. Each species and
//! landscape tile uses an independent stream. Compact shares the same candidate
//! prefix with Standard, including the same absolute position, atlas and size.
use super::{
    landscape::{blade_side, noise, spray},
    *,
};
use crate::scene::{FIXED, GRASS_ONLY, Geometry};
pub(crate) fn populate(
    t: &world::Terrain,
    env: &world::Environment,
    water: &dyn world::plugin::services::WaterField,
    compact: bool,
    g: &mut Geometry,
    i: i32,
    j: i32,
    looks: &world::ground::Surfaces,
) {
    for species in 0..looks.cover.len() {
        let place = world::mix(((i + 8) * 16 + j + 8) as u32);
        let mesh = species_tile(t, env, compact, [i, j], looks, species, place, water);
        if !mesh.verts.is_empty() {
            g.add(&mesh, 1002, 0, GRASS_ONLY | FIXED, 0);
        }
    }
}
/// Plants a species tries in one 16 m tile. Slopes, paths and noise thin them.
pub fn candidates(c: &world::ground::Cover, env: &world::Environment, compact: bool) -> usize {
    (256. * c.density * env.vegetation * if compact { 0.56 } else { 1. }).round() as usize
}
/// The plants of one 16 m tile anywhere on a landscape: two crossed cards of
/// four corners each. The tile's place alone decides them.
pub fn patch(p: &world::Project, water: &dyn world::plugin::services::WaterField, compact: bool, [i, j]: [i32; 2]) -> Mesh {
    let (t, env) = (p.game.terrain(), &p.game.environment);
    let mut mesh = Mesh::default();
    if let Some(looks) = &t.surfaces {
        let place = world::mix(world::mix(i as u32) ^ (j as u32).rotate_left(16));
        for species in 0..looks.cover.len() {
            mesh.join(&species_tile(t, env, compact, [i, j], looks, species, place, water));
        }
    }
    mesh
}
#[allow(clippy::too_many_arguments)]
fn species_tile(
    t: &world::Terrain,
    env: &world::Environment,
    compact: bool,
    [i, j]: [i32; 2],
    looks: &world::ground::Surfaces,
    species: usize,
    place: u32,
    water: &dyn world::plugin::services::WaterField,
) -> Mesh {
    let c = &looks.cover[species];
    let seed = world::mix(t.seed ^ world::mix(c.seed) ^ place);
    let corner = vec2(i as f32, j as f32) * 16.;
    let painted = t.landscape.as_ref().map(|l| {
        let own = c.layer.as_ref().and_then(|id| l.layers.iter().position(|v| v.id == *id));
        (l, own, l.brushwork(corner, corner + 16.))
    });
    // Few of a large landscape's paths come near one tile.
    let trails = painted.as_ref().map(|_| t.trails_near(corner, corner + 16., c.path_clearance * 1.2));
    let road = |x: f32, z: f32| match &trails {
        Some(near) => world::terrain::road_distance(vec2(x, z), near),
        None => t.road(x, z),
    };
    let mut d = Dice::new(seed);
    let mut mesh = Mesh::default();
    mesh.tag = 1002;
    let rgb = to_rgb(&c.tint);
    let max_angle = c.max_slope.to_radians().cos();
    let n = candidates(c, env, compact);
    for _ in 0..n {
        let x = (i as f32 + d.unit()) * 16.;
        let z = (j as f32 + d.unit()) * 16.;
        let pos = t.position(x, z);
        if !(c.min_elevation..=c.max_elevation).contains(&pos.y)
            || water.bank(x, z) < -0.01
            || road(x, z) < c.path_clearance * d.f(0.8, 1.17)
        {
            continue;
        }
        let normal = t.normal(x, z);
        if normal.y < max_angle {
            continue;
        }
        let mask = noise(x * 0.19 + c.seed as f32 % 37., z * 0.19) * 0.62
            + noise(x * 0.7, z * 0.7) * 0.22
            + 0.18;
        if d.unit() > mask {
            continue;
        }
        if let Some((l, own, paint)) = &painted {
            // The share of this ground that the species may use.
            let w = paint.weights(vec2(x, z));
            let share = own.map_or_else(|| 1. - w.iter().sum::<f32>(), |k| w[k]);
            if d.unit() > share || !l.inside(x, z) || t.hole(x, z) {
                continue;
            }
        }
        let p = pos - normal * 0.016;
        let height = d.f(c.height[0], c.height[1]) * (0.7 + 0.47 * mask);
        let wind = d.f(-0.18, 0.18);
        let yaw = TAU * d.unit();
        let surface = mat(rgb, 29 + species as u8).shade(d.f(0.76, 1.12));
        for k in 0..2 {
            let angle = yaw + k as f32 * FRAC_PI_2;
            let (s, v) = angle.sin_cos();
            let side = vec3(v, 0., s);
            let front = vec3(s, 0., -v);
            let left = blade_side(side * height * c.width * 0.5, normal);
            let tip = p + (normal + front * wind) * height;
            let uv = d.choose(&c.rects);
            spray(
                &mut mesh,
                p,
                tip,
                left,
                normal * 0.88 + front * 0.3,
                uv,
                surface,
            );
        }
    }
    mesh
}
