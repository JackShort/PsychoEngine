//! Terrain heights and surface shares that probe rays meet, around the player.
//!
//! One metre between samples within 64 metres, and five metres within 320,
//! which is what the wide probe grid and its rays reach. The wide samples are
//! taken a few rows a frame, so walking never costs a long frame.
use art::{Vec3, vec2};
use world::plugin::services::{TerrainWaterRef, WaterField};

const N: usize = 129;
const CELLS: usize = N * N;
pub(super) const WIDE_STEP: f32 = 5.;
/// Rows of the wide samples taken in one frame.
const ROWS: usize = 8;

/// Taken from the height of a sample whose cell of ground is missing. The
/// probes add it back (`floor_sample` in probes.wgsl), so heights beside a
/// hole stay true and no slope appears in front of the walls below it.
const OPEN_GROUND: f32 = 65536.;

pub(super) struct Part {
    pub offset: usize,
    pub values: Vec<f32>,
}
/// Samples of one square: heights, and with authored surfaces the share of
/// each at every sample.
#[derive(Default)]
struct Square {
    heights: Vec<f32>,
    shares: Vec<f32>,
}
/// Origins of both sample squares. The buffer holds the near and the wide
/// heights, then the near and wide shares.
pub(super) struct Relief {
    pub near: [f32; 2],
    pub wide: [f32; 2],
    next: Option<([f32; 2], Square)>,
}
/// What the samples are taken from.
#[derive(Clone, Copy)]
pub(super) struct Ground<'a> {
    pub terrain: &'a world::Terrain,
    pub water_y: f32,
    pub water: Option<&'a dyn WaterField>,
}
impl Ground<'_> {
    fn rows(&self, origin: [f32; 2], step: f32, rows: std::ops::Range<usize>, out: &mut Square) {
        let t = self.terrain;
        let half = (N / 2) as f32;
        let at = |i: usize, j: usize| vec2(origin[0] + (i as f32 - half) * step, origin[1] + (j as f32 - half) * step);
        let fallback = TerrainWaterRef { terrain: t, water_y: self.water_y };
        let water = self.water.unwrap_or(&fallback);
        for j in rows {
            for i in 0..N {
                let p = at(i, j);
                let (x, z) = (p.x, p.y);
                let y = if t.form == world::Landform::Void { -1000. } else { t.height(x, z) };
                // A sample also says whether the cell that starts at it lies in a hole.
                let open = t.hole(x + 0.5 * step, z + 0.5 * step);
                out.heights.push(if open { y - OPEN_GROUND } else { y });
                if t.surfaces.is_none() {
                    continue;
                }
                let q = |n: f32| (n.clamp(0., 1.) * 31.).round() as u32;
                let pack = |w: [f32; 4]| (q(w[0]) | (q(w[1]) << 5) | (q(w[2]) << 10) | (q(w[3]) << 15)) as f32;
                // Region weights share the height index. Updating a material
                // only replaces its mean albedo in the frame uniform.
                let road = t.road(x, z);
                let trail = 1. - world::terrain::smooth(0.05, 1.08, road * 0.79);
                let sand = water.sand_fraction(x, z, y, world::terrain::noise(x * 0.09, z * 0.09));
                let cliff = 1. - world::terrain::smooth(0.54, 0.92, t.normal(x, z).y);
                let patch = world::terrain::smooth(0.18, 0.83, world::terrain::noise(x * 0.073, z * 0.073));
                out.shares.push(pack([trail, sand, cliff, patch]));
            }
        }
    }
}
/// The buffer's parts that a finished square fills. `wide` is 0 or 1.
fn parts(square: Square, wide: usize) -> impl Iterator<Item = Part> {
    [square.heights, square.shares]
        .into_iter()
        .enumerate()
        .filter(|(_, values)| !values.is_empty())
        .map(move |(kind, values)| Part { offset: (2 * kind + wide) * CELLS, values })
}
impl Relief {
    /// Both squares around the origin, and the whole buffer's content.
    pub fn new(ground: Ground) -> (Self, Vec<f32>) {
        let (mut near, mut wide) = (Square::default(), Square::default());
        ground.rows([0.; 2], 1., 0..N, &mut near);
        ground.rows([0.; 2], WIDE_STEP, 0..N, &mut wide);
        let mut all = vec![];
        for part in parts(near, 0).chain(parts(wide, 1)) {
            all.resize(all.len().max(part.offset + CELLS), 0.);
            all[part.offset..part.offset + CELLS].copy_from_slice(&part.values);
        }
        (Self { near: [0.; 2], wide: [0.; 2], next: None }, all)
    }
    /// Move the squares after `focus` and answer with what to upload. `now`
    /// takes all rows at once, for a film or the first frame.
    pub fn follow(&mut self, focus: Vec3, ground: Ground, now: bool) -> Vec<Part> {
        let mut out = vec![];
        let away = |o: [f32; 2]| (focus.x - o[0]).abs().max((focus.z - o[1]).abs());
        let snap = |by: f32| [(focus.x / by).round() * by, (focus.z / by).round() * by];
        if away(self.near) >= 32. {
            self.near = snap(16.);
            let mut square = Square::default();
            ground.rows(self.near, 1., 0..N, &mut square);
            out.extend(parts(square, 0));
        }
        // A jump leaves the old square of no use.
        let jumped = away(self.wide) > 160.;
        if self.next.as_ref().is_some_and(|(o, _)| away(*o) > 80.) {
            self.next = None;
        }
        if self.next.is_none() && away(self.wide) >= 40. {
            self.next = Some((snap(20.), Square::default()));
        }
        if let Some((origin, square)) = &mut self.next {
            let from = square.heights.len() / N;
            let to = if now || jumped { N } else { (from + ROWS).min(N) };
            ground.rows(*origin, WIDE_STEP, from..to, square);
            if to == N {
                self.wide = *origin;
                out.extend(parts(std::mem::take(square), 1));
                self.next = None;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ground(terrain: &world::Terrain) -> Ground<'_> {
        Ground { terrain, water_y: 0., water: None }
    }
    #[test]
    fn samples_record_terrain_heights_and_surface_shares() {
        let hills: world::Terrain = serde_json::from_value(serde_json::json!({
            "form": "hills", "elevation": 30, "relief": 8, "wavelength": 60
        }))
        .unwrap();
        let (_, bare) = Relief::new(ground(&hills));
        assert_eq!(bare.len(), 2 * CELLS);
        for (i, &y) in bare.iter().take(CELLS).enumerate() {
            let (x, z) = ((i % N) as f32 - 64., (i / N) as f32 - 64.);
            assert!((y - hills.height(x, z)).abs() < 1e-4, "{x} {z}: {y}");
        }
        let mut painted = hills;
        painted.surfaces = Some(
            serde_json::from_value(serde_json::json!({
                "ground": {"material": "grass", "meters": 4.0}
            }))
            .unwrap(),
        );
        let (_, with_shares) = Relief::new(ground(&painted));
        assert_eq!(with_shares.len(), 4 * CELLS);
        assert_eq!(&with_shares[..2 * CELLS], &bare[..]);
    }
    #[test]
    fn a_walk_moves_the_wide_square_over_several_frames_and_a_jump_at_once() {
        let t = world::Terrain::default();
        let (mut r, all) = Relief::new(ground(&t));
        assert_eq!(all.len(), if t.surfaces.is_some() { 4 * CELLS } else { 2 * CELLS });
        assert_eq!(all[CELLS + 64 * N + 64], t.height(0., 0.));
        assert_eq!(all[CELLS + 64 * N + 65], t.height(WIDE_STEP, 0.));
        let mut frames = 0;
        let p = Vec3::new(41., 0., 3.);
        while r.wide == [0.; 2] {
            for part in r.follow(p, ground(&t), false) {
                if part.offset == CELLS {
                    assert_eq!(part.values[64 * N + 64], t.height(40., 0.));
                }
            }
            frames += 1;
        }
        assert_eq!((frames, r.wide), (N.div_ceil(ROWS), [40., 0.]));
        assert!(r.follow(p, ground(&t), false).is_empty());
        let parts = r.follow(Vec3::new(900., 0., 0.), ground(&t), false);
        assert_eq!(parts.iter().map(|p| p.offset).collect::<Vec<_>>()[..2], [0, CELLS]);
        assert_eq!((r.near, r.wide), ([896., 0.], [900., 0.]));
    }
}
