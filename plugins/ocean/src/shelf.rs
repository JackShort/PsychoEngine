//! Deterministic contact approximation to the GPU coastal shoaling pass.
//! Evaluates 8-step optical-path shoaling and parabolic rock caps directly
//! against `world::Terrain` without GPU readback.

use crate::waves::{self, Modes, Row, Sample, bearing, sqrt_f32};
use world::Terrain;

#[inline]
pub fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far from the middle of the detailed water its ground is looked up: 64 m on the grid, the
/// 14 m that a wave came over, and the 3 m that the actor in its middle may be ahead.
pub const SIGHT: f32 = 82.0;

/// The middles of the detailed water past the first, and how much each one counts.
fn more(sea: &[Row]) -> &[Row] {
    let [_, _, count, from] = sea[7];
    &sea[from as usize..][..count as usize]
}

/// How much of the detailed water reaches a point: all of it up to 57.5 m from a middle, along
/// the farther axis, and none past 63.75 m. As in coast_grids.wgsl.
#[inline]
pub fn share(sea: &[Row], x: f32, z: f32) -> f32 {
    let open = |at: &Row| {
        smooth(57.5, 63.75, (x - at[0] + 0.25).abs().max((z - at[1] + 0.25).abs()))
    };
    1.0 - more(sea).iter().fold(open(&sea[7]), |all, at| all * (1.0 - at[2] * (1.0 - open(at))))
}

/// Whether a hull here leaves a wake.
pub fn covers(sea: &[Row], x: f32, z: f32) -> bool {
    let near = |at: &Row| (x - at[0]).abs().max((z - at[1]).abs()) <= 64.0;
    near(&sea[7]) || more(sea).iter().any(|at| at[2] > 0.0 && near(at))
}

fn terrain_bed(terrain: &Terrain, level: f32, x: f32, z: f32) -> f32 {
    terrain.ground(x, z).unwrap_or(level - 10_000.0)
}

fn floor(packet: &[Row], terrain: &Terrain, p: [f32; 2]) -> f32 {
    let level = packet[0][0];
    let mut y = terrain_bed(terrain, level, p[0], p[1]);
    let rock_count = packet[5][2] as usize;
    let rock_off = if packet.len() > 6 {
        packet[6][2] as usize
    } else {
        30
    };
    let end = rock_off.saturating_add(rock_count).min(packet.len());
    for rock in &packet[rock_off..end] {
        let dx = p[0] - rock[0];
        let dz = p[1] - rock[1];
        let radius = rock[2].max(0.12);
        let rr = (dx * dx + dz * dz) / (radius * radius);
        if rr < 1.42 * 1.42 {
            let cap = rock[3] - (rock[3] - level).max(0.12) * rr;
            y = y.max(cap + (y - cap) * smooth(1.0, 1.42, sqrt_f32(rr)));
        }
    }
    y
}

pub fn contact(sea: &[Row], basis: &Modes, terrain: &Terrain, x: f32, z: f32) -> (Sample, f32, bool) {
    let level = sea[0][0];
    let shelf = sea[4][1] as u32 & 256 != 0;
    let taper = if shelf { share(sea, x, z) } else { 0.0 };
    let bottom = if taper > 0.0 {
        floor(sea, terrain, [x, z])
    } else {
        terrain_bed(terrain, level, x, z)
    };
    let depth = level - bottom;
    if taper == 0.0 || depth >= 5.0 {
        let sample = waves::sample(basis, x, z);
        return (sample, bottom, sample.0 > bottom);
    }

    // Match the eight-step optical path in coast_force.wgsl.
    let d =
        |i: usize| 0.015 * sea[0][2] * sea[1][i] + sea[2][2] * sea[2][i] + sea[3][2] * sea[3][i];
    let [u, v, _] = bearing(d(0), d(1));
    let mut shift = 0.0;
    if depth > -0.5 {
        for i in 0..8 {
            let s = (i as f32 + 0.5) * 1.75;
            let upwave = [x - u * s, z - v * s];
            let depth_i = level - floor(sea, terrain, upwave);
            let c = sqrt_f32((depth_i * 0.2).clamp(0.105, 1.0));
            shift += 1.75 * (1.0 / c - 1.0) * smooth(-0.05, 0.48, depth_i);
        }
        shift *= taper * (1.0 - smooth(3.6, 5.0, depth));
    }
    let (h, n, mut v3) = waves::sample(basis, x + u * shift, z + v * shift);
    let gain = 1.0 / sqrt_f32(sqrt_f32((depth * 0.2).clamp(0.105, 1.0)));
    let incident = (h - level) * gain;
    let limit = 0.43 * depth.max(0.1) + 0.045;
    let mix = taper * (1.0 - smooth(4.2, 5.0, depth));
    let open = if shift == 0.0 {
        h
    } else if mix < 1.0 {
        waves::height(basis, x, z)
    } else {
        level
    };
    let mut height = open * (1.0 - mix) + mix * (level + incident.clamp(-1.12 * limit, limit));
    let g = 1.0 + mix * (gain - 1.0);
    let ax = n[0] * g;
    let az = n[2] * g;
    let inv = 1.0 / sqrt_f32(ax * ax + az * az + n[1] * n[1]).max(1e-6);
    let normal = [ax * inv, n[1] * inv, az * inv];
    v3[1] *= g;
    for axis in [0usize, 2] {
        let flow = sea[1][2 + axis / 2];
        v3[axis] = flow + (v3[axis] - flow) * g;
    }
    if depth < -0.5 {
        height = height.min(bottom);
    }
    ((height, normal, v3), bottom, height > bottom)
}

/// `contact` for a point of known height. Below a landscape with holes the open
/// sea goes on under land that is more than a beach, where surface_draw.wgsl
/// draws it as well.
pub fn contact_at(sea: &[Row], basis: &Modes, terrain: &Terrain, p: [f32; 3]) -> (Sample, f32, bool) {
    let found = contact(sea, basis, terrain, p[0], p[2]);
    let level = sea[0][0];
    if found.2 || level - found.1 >= -0.5 || !terrain.under(p.into(), 0.0) {
        return found;
    }
    let mut sample = waves::sample(basis, p[0], p[2]);
    sample.0 = sample.0.min(found.1 - 0.06);
    (sample, level - 10_000.0, true)
}
