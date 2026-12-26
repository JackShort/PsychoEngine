//! Terrain heights and surface shares that probe rays meet, around the player.
//!
//! One metre between samples within 64 metres, and five metres within 320,
//! which is what the wide probe grid and its rays reach. The wide samples are
//! taken a few rows a frame, so walking never costs a long frame. A streamed
//! world has no terrain of its own: there the samples come from its cells.
use art::{Vec3, vec2, vec3};
use std::collections::BTreeSet;
use std::sync::Arc;
use world::levels::cells::Cell;
use world::levels::stream::{World, far, topmost};
use world::plugin::services::{TerrainWaterRef, WaterField};
use world::terrain::smooth;

const N: usize = 129;
const CELLS: usize = N * N;
pub(super) const WORDS: usize = 4 * CELLS;
pub(super) const WIDE_STEP: f32 = 5.;
/// Rows of a square that are taken in one frame.
const ROWS: usize = 8;

/// Taken from the height of a sample whose cell of ground is missing. The
/// rays add it back (`floor_sample` in trace.wgsl), so heights beside a
/// hole stay true and no slope appears in front of the walls below it.
const OPEN_GROUND: f32 = 65536.;
/// Where the samples begin in the light list, in words. Match `FLOOR_WORDS` in
/// trace.wgsl.
pub(super) const FIRST: usize = super::clusters::WORDS + crate::decals::WORDS + crate::shadows::OVERFLOW_WORDS;

pub(super) struct Part {
    pub offset: usize,
    pub values: Vec<f32>,
}
/// Samples of one square: heights, and the shares of the surfaces at every
/// sample, of which ground without layers only has the path. Cells of a
/// streamed world put their colour there.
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
    /// The near and the wide square on their way.
    next: [Option<([f32; 2], Square)>; 2],
    /// Origin and layer of the streamed ground in the squares.
    shown: Option<(Cell, i32)>,
}
/// What the samples are taken from.
#[derive(Clone, Copy)]
pub(super) struct Ground<'a> {
    pub terrain: &'a world::Terrain,
    pub water_y: f32,
    pub water: Option<&'a dyn WaterField>,
    pub cells: Option<&'a Cells>,
}
impl Ground<'_> {
    fn rows(&self, origin: [f32; 2], step: f32, rows: std::ops::Range<usize>, out: &mut Square) {
        if let Some(cells) = self.cells {
            return cells.rows(origin, step, rows, out);
        }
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
                let q = |n: f32| (n.clamp(0., 1.) * 31.).round() as u32;
                let pack = |w: [f32; 4]| (q(w[0]) | (q(w[1]) << 5) | (q(w[2]) << 10) | (q(w[3]) << 15)) as f32;
                // Region weights share the height index. Updating a material
                // only replaces its mean albedo in the frame uniform.
                let road = t.road(x, z);
                let trail = 1. - world::terrain::smooth(0.05, 1.08, road * 0.79);
                if t.surfaces.is_none() {
                    out.shares.push(pack([trail, 0., 0., 0.]));
                    continue;
                }
                let sand = water.sand_fraction(x, z, y, world::terrain::noise(x * 0.09, z * 0.09));
                let cliff = 1. - world::terrain::smooth(0.54, 0.92, t.normal(x, z).y);
                let patch = world::terrain::smooth(0.18, 0.83, world::terrain::noise(x * 0.073, z * 0.073));
                out.shares.push(pack([trail, sand, cliff, patch]));
            }
        }
    }
}
/// The ground of a streamed world as it is drawn for an eye at one place.
pub(crate) struct Cells {
    world: Arc<World>,
    origin: Cell,
    layer: i32,
}
impl Cells {
    pub fn of(run: &world::Run, eye: Vec3) -> Option<Self> {
        let world = run.stream_region()?.world.clone();
        let origin = run.active_level()?.stream.as_ref()?.origin;
        let layer = world.layer_under(origin, eye.to_array());
        Some(Self { world, origin, layer })
    }
    pub fn height(&self, x: f32, z: f32) -> f32 {
        self.reader(BTreeSet::new()).height(x, z).0
    }
    fn reader(&self, pages: BTreeSet<([i32; 2], i32)>) -> Reader<'_> {
        Reader { cells: self, pages, column: None, quad: ([0; 2], self.layer), corners: [None; 4] }
    }
    fn rows(&self, origin: [f32; 2], step: f32, rows: std::ops::Range<usize>, out: &mut Square) {
        let half = (N / 2) as f32;
        let size = self.world.size() as f32;
        // The world ends where no page draws its ground.
        let cell = |k: usize, v: f32| self.origin[k].saturating_add((v / size).round() as i32);
        let middle = [cell(0, origin[0]), self.layer, cell(2, origin[1])];
        let mut reader = self.reader(self.world.shown_pages(middle, (half * step / size) as i32 + 1, self.layer));
        let sea_level = self.origin[1] as f32 * size;
        for j in rows {
            for i in 0..N {
                let (x, z) = (origin[0] + (i as f32 - half) * step, origin[1] + (j as f32 - half) * step);
                let (y, open) = reader.height(x, z);
                let k = out.heights.len();
                let slope = |any: bool, back: usize| if any { (y - closed(out.heights[k - back])) / step } else { 0. };
                let up = vec3(slope(i > 0, 1), 1., slope(j > 0, N)).length_recip();
                let c = drawn(art::linear(reader.tint(x, z)), y + sea_level, up);
                // Square roots spread eight bits evenly. The probes square them.
                let [r, g, b] = c.to_array().map(|v| (v.clamp(0., 1.).sqrt() * 255.).round() as u32);
                out.heights.push(if open { y - OPEN_GROUND } else { y });
                out.shares.push((r | g << 8 | b << 16) as f32);
            }
        }
    }
}
/// The height of a sample, also where its cell of ground is missing.
fn closed(y: f32) -> f32 {
    if y < -0.5 * OPEN_GROUND { y + OPEN_GROUND } else { y }
}
/// The mean colour that `shade` in far_field.wgsl gives the ground: earth in
/// low places and rock on steep slopes, without the noise.
fn drawn(turf: Vec3, y: f32, up: f32) -> Vec3 {
    let c = turf * vec3(0.98, 1.01, 0.9);
    let c = c.lerp(vec3(0.195, 0.1525, 0.0985), 0.65 * (1. - smooth(-1.15, -0.1, y)));
    c.lerp(vec3(0.215, 0.1975, 0.175), smooth(0.14, 0.4, 1. - up))
}
/// Reads streamed ground in rows. Samples closer together than the ground's
/// own lattice share its points.
struct Reader<'a> {
    cells: &'a Cells,
    pages: BTreeSet<([i32; 2], i32)>,
    column: Option<([i32; 2], (i32, bool))>,
    quad: ([i64; 2], i32),
    corners: [Option<f32>; 4],
}
impl Reader<'_> {
    /// The lattice point at or before a place, and the way on from there.
    fn point(&self, x: f32, z: f32) -> [(i64, f32); 2] {
        let w = &self.cells.world;
        let n = i64::from(w.tiles.segments);
        [(x, self.cells.origin[0]), (z, self.cells.origin[2])].map(|(v, origin)| {
            let q = f64::from(v) * n as f64 / f64::from(w.size());
            (i64::from(origin) * n + q.floor() as i64, (q - q.floor()) as f32)
        })
    }
    /// The layer whose ground shows at a lattice point, and whether none does.
    fn layer(&mut self, at: [i64; 2]) -> (i32, bool) {
        let (w, layer) = (&self.cells.world, self.cells.layer);
        let n = i64::from(w.tiles.segments);
        let c = at.map(|g| (g + n / 2).div_euclid(n) as i32);
        if let Some((column, found)) = self.column
            && column == c
        {
            return found;
        }
        let page = far::page_of([c[0], 0, c[1]]).0;
        let edge = || topmost(self.pages.range((page, i32::MIN)..=(page, i32::MAX)).map(|p| p.1), layer);
        let found = w.shown(c[0], c[1], layer).or_else(edge).map_or((layer, true), |l| (l, false));
        self.column = Some((c, found));
        found
    }
    /// The height in the frame, and whether no ground shows there.
    fn height(&mut self, x: f32, z: f32) -> (f32, bool) {
        let [(i, u), (j, v)] = self.point(x, z);
        let (layer, open) = self.layer([i, j]);
        if self.quad != ([i, j], layer) {
            let [_, b, _, d] = self.corners;
            let next = self.quad == ([i - 1, j], layer);
            self.corners = if next { [b, None, d, None] } else { [None; 4] };
            self.quad = ([i, j], layer);
        }
        let w = &self.cells.world;
        let corners = &mut self.corners;
        let mut at = |k: usize| *corners[k].get_or_insert_with(|| f32::from(w.lattice(i + (k & 1) as i64, j + (k >> 1) as i64, layer)) * 0.01);
        // The triangles that are drawn and stood on.
        let y = if u == 0. && v == 0. {
            at(0)
        } else if u >= v {
            at(0) * (1. - u) + at(1) * (u - v) + at(3) * v
        } else {
            at(0) * (1. - v) + at(2) * (v - u) + at(3) * u
        };
        let lift = (i64::from(layer) - i64::from(self.cells.origin[1])) * i64::from(w.size());
        (y + lift as f32, open)
    }
    fn tint(&mut self, x: f32, z: f32) -> u32 {
        let at = self.point(x, z).map(|(g, way)| g + i64::from(way >= 0.5));
        let layer = self.layer(at).0;
        far::tint(&self.cells.world, at, layer)
    }
}
/// The buffer's parts that a finished square fills. `wide` is 0 or 1.
fn parts(square: Square, wide: usize) -> impl Iterator<Item = Part> {
    [square.heights, square.shares]
        .into_iter()
        .enumerate()
        .map(move |(kind, values)| Part { offset: (2 * kind + wide) * CELLS, values })
}
impl Relief {
    /// Both squares around the origin, and the whole buffer's content.
    pub fn new(ground: Ground) -> (Self, Vec<f32>) {
        let (mut near, mut wide) = (Square::default(), Square::default());
        ground.rows([0.; 2], 1., 0..N, &mut near);
        ground.rows([0.; 2], WIDE_STEP, 0..N, &mut wide);
        let mut all = vec![0.; 4 * CELLS];
        for part in parts(near, 0).chain(parts(wide, 1)) {
            all[part.offset..part.offset + CELLS].copy_from_slice(&part.values);
        }
        (Self { near: [0.; 2], wide: [0.; 2], next: [None, None], shown: None }, all)
    }
    /// Move the squares along with the origin of a streamed world. Answers
    /// whether it now shows the ground of another layer.
    pub fn settle(&mut self, cells: Option<&Cells>) -> bool {
        let now = cells.map(|c| (c.origin, c.layer));
        let before = std::mem::replace(&mut self.shown, now);
        if before == now {
            return false;
        }
        if let (Some((from, old)), Some(c)) = (before, cells)
            && (old, from[1]) == (c.layer, c.origin[1])
        {
            let by = [0, 2].map(|k| ((i64::from(from[k]) - i64::from(c.origin[k])) * i64::from(c.world.size())) as f32);
            let next = self.next.iter_mut().flatten().map(|(o, _)| o);
            for o in [&mut self.near, &mut self.wide].into_iter().chain(next) {
                *o = [o[0] + by[0], o[1] + by[1]];
            }
            return false;
        }
        self.forget();
        before.is_some()
    }
    /// The squares lie nowhere, so that both are taken anew.
    pub fn forget(&mut self) {
        (self.near, self.wide) = ([f32::INFINITY; 2], [f32::INFINITY; 2]);
        self.next = [None, None];
    }
    /// Move the squares after `focus` and answer with what to upload. `now`
    /// takes all rows at once, for a film or the first frame.
    pub fn follow(&mut self, focus: Vec3, ground: Ground, now: bool) -> Vec<Part> {
        let mut out = vec![];
        let away = |o: [f32; 2]| (focus.x - o[0]).abs().max((focus.z - o[1]).abs());
        let snap = |by: f32| [(focus.x / by).round() * by, (focus.z / by).round() * by];
        // Points of a streamed world's lattice cost more than terrain, so its
        // near rows are spread as well.
        let once = now || ground.cells.is_none();
        for (k, square, step, grid, start, once) in
            [(0, &mut self.near, 1., 16., 32., once), (1, &mut self.wide, WIDE_STEP, 20., 40., now)]
        {
            let next = &mut self.next[k];
            // A jump leaves the old square of no use.
            let jumped = away(*square) > 4. * start;
            if next.as_ref().is_some_and(|(o, _)| away(*o) > 2. * start) {
                *next = None;
            }
            if next.is_none() && away(*square) >= start {
                *next = Some((snap(grid), Square::default()));
            }
            if let Some((origin, rows)) = next {
                let from = rows.heights.len() / N;
                let to = if once || jumped { N } else { (from + ROWS).min(N) };
                ground.rows(*origin, step, from..to, rows);
                if to == N {
                    *square = *origin;
                    out.extend(parts(std::mem::take(rows), k));
                    *next = None;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ground(terrain: &world::Terrain) -> Ground<'_> {
        Ground { terrain, water_y: 0., water: None, cells: None }
    }
    #[test]
    fn samples_record_terrain_heights_and_surface_shares() {
        let hills: world::Terrain = serde_json::from_value(serde_json::json!({
            "form": "hills", "elevation": 30, "relief": 8, "wavelength": 60,
            "paths": [{"points": [[-30, 0], [30, 0]], "width": 6}]
        }))
        .unwrap();
        let (_, bare) = Relief::new(ground(&hills));
        // The path runs from west to east through the middle.
        let path = |x: usize, z: usize| bare[2 * CELLS + z * N + x];
        assert_eq!([path(64, 64), path(64, 70), path(10, 64)], [31., 0., 0.]);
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
        assert_eq!(&with_shares[..2 * CELLS], &bare[..2 * CELLS]);
        assert!(with_shares[2 * CELLS..].iter().zip(&bare[2 * CELLS..]).all(|(a, b)| *a as u32 & 31 == *b as u32));
    }
    #[test]
    fn the_shaders_find_the_ground_behind_the_light_list() {
        let shader = include_str!("../shaders/trace.wgsl");
        for line in [format!("const FLOOR_WORDS:u32={FIRST}u;"), format!("const FLOOR_CELLS:u32={CELLS}u;")] {
            assert!(shader.contains(&line), "{line}");
        }
    }
    #[test]
    fn a_walk_moves_the_wide_square_over_several_frames_and_a_jump_at_once() {
        let t = world::Terrain::default();
        let (mut r, all) = Relief::new(ground(&t));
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
        assert_eq!(parts.iter().map(|p| p.offset / CELLS).collect::<Vec<_>>(), [0, 2, 1, 3]);
        assert_eq!((r.near, r.wide), ([896., 0.], [900., 0.]));
    }
    /// A streamed world of 32 m cells with ridges, from two cells west and
    /// north of the first one to three east and south of it.
    fn cells(segments: u32, layers: i32) -> Cells {
        let mut p = world::fixtures::example();
        p.game.terrain = Some(serde_json::from_value(serde_json::json!({
            "form": "flat", "water": "dry", "elevation": 2, "turf": "#406020", "beach": "#d0c090"
        })).unwrap());
        p.game.play = Some(serde_json::from_value(serde_json::json!({"levels": {
            "version": 1, "initial": "start", "scenes": {"start": {}}, "shared": ["camera", "hero"], "references": ["hero"],
            "cells": {"size": 32, "origins": {"start": [0, 0, 0]}, "focus": "hero",
                "terrain": {"segments": segments, "seed": 9, "relief": 2, "ridges": 6},
                "stream": {"extent": {"min": [-40, 0, -2], "max": [40, layers - 1, 3]}, "assign": true}}
        }})).unwrap());
        p.scene.entities = serde_json::from_value(serde_json::json!([
            {"id": "camera", "name": "Camera", "components": {"Transform": {}, "Camera": {"target": [0, 0, 0], "fov": 50}}},
            {"id": "hero", "name": "Hero", "components": {"Transform": {}, "Driver": {}}}
        ])).unwrap();
        let world = Arc::new(World::new(Arc::new(p)).unwrap());
        Cells { world, origin: [0; 3], layer: 0 }
    }
    fn streamed<'a>(terrain: &'a world::Terrain, cells: &'a Cells) -> Ground<'a> {
        Ground { cells: Some(cells), ..ground(terrain) }
    }
    #[test]
    fn streamed_ground_gives_its_heights_and_colours_wherever_the_origin_is() {
        let shell = world::Terrain { form: world::Landform::Void, ..Default::default() };
        let paints = [0x406020, 0xd0c090].map(art::linear);
        let mut found = [0; 2];
        for segments in [8, 32, 128] {
            let mut c = cells(segments, 1);
            for origin in [[0, 0, 0], [3, 0, 1]] {
                c.origin = origin;
                let truth = c.world.ground(origin, 9.min(4096 / segments)).unwrap();
                let mut near = Square::default();
                streamed(&shell, &c).rows([16., -16.], 1., 0..N, &mut near);
                for (k, (&y, &packed)) in near.heights.iter().zip(&near.shares).enumerate() {
                    let (x, z) = ((k % N) as f32 - 48., (k / N) as f32 - 80.);
                    assert!((closed(y) - truth.height(x, z)).abs() < 2e-3, "{segments} {origin:?} {x} {z}: {y}");
                    assert_eq!(c.height(x, z), closed(y));
                    // The page that holds the last cells goes on past them.
                    let row = (z + 16.).div_euclid(32.) as i32 + origin[2];
                    assert_eq!(y < -1000., !(-16..16).contains(&row), "{z}");
                    let root = Vec3::from_array([0, 8, 16].map(|s| (packed as u32 >> s & 255) as f32 / 255.));
                    let near = |c: &Vec3| (root * root).distance(drawn(*c, 1., 1.)) < 0.01;
                    if closed(y) > 0. && let Some(paint) = paints.iter().position(near) {
                        found[paint] += 1;
                    }
                }
            }
        }
        // The rest lies low or is steep.
        assert!(found[0] > 2 * CELLS && found[1] > 100, "{found:?}");
    }
    #[test]
    fn the_mean_colour_of_streamed_ground_follows_its_shader() {
        let shader = include_str!("../shaders/far_field.wgsl");
        for line in [
            "mix(vec3f(0.88, 0.94, 0.84), vec3f(1.08, 1.08, 0.96), fbm)",
            "smoothstep(-0.10, -1.15, wy",
            "max(low_mask * 0.65,",
            "mix(vec3f(0.15, 0.115, 0.072), vec3f(0.24, 0.19, 0.125), n_fine)",
            "smoothstep(0.14, 0.40, slope",
            "mix(vec3f(0.17, 0.165, 0.155), vec3f(0.26, 0.23, 0.195),",
        ] {
            assert!(shader.contains(line), "`drawn` has the mean of another {line}");
        }
    }
    #[test]
    fn squares_of_streamed_ground_stay_in_the_world_when_its_origin_moves() {
        let shell = world::Terrain { form: world::Landform::Void, ..Default::default() };
        let mut c = cells(8, 2);
        let (mut r, mut all) = Relief::new(ground(&shell));
        assert_eq!(all.len(), 4 * CELLS);
        let (mut near, mut wide) = (0, 0);
        for frame in 0..900 {
            // Seventy metres a second, and the origin follows every three cells.
            let x = frame as f32 * 70. / 60.;
            c.origin[0] = (x / 96.).round() as i32 * 3;
            let focus = Vec3::new(x - c.origin[0] as f32 * 32., 0., 5.);
            assert!(!r.settle(Some(&c)));
            let taken = |r: &Relief| r.next.iter().flatten().map(|(_, s)| s.heights.len()).sum::<usize>();
            let before = taken(&r);
            let parts = r.follow(focus, streamed(&shell, &c), false);
            assert!(taken(&r) <= before + 2 * ROWS * N);
            for part in parts {
                near += usize::from(part.offset == 0);
                wide += usize::from(part.offset == CELLS);
                all[part.offset..part.offset + CELLS].copy_from_slice(&part.values);
            }
            let away = |o: [f32; 2]| (o[0] - focus.x).abs();
            assert!(away(r.near) < 64. && away(r.wide) < 80., "{frame}: {:?} {:?}", r.near, r.wide);
            for (at, o, step) in [(0, r.near, 1.), (CELLS, r.wide, WIDE_STEP)] {
                for k in (frame % 97..CELLS).step_by(331) {
                    let x = o[0] + ((k % N) as f32 - 64.) * step;
                    let z = o[1] + ((k / N) as f32 - 64.) * step;
                    assert!((closed(all[at + k]) - c.height(x, z)).abs() < 2e-3, "{frame}: {x} {z}");
                }
            }
        }
        assert!(near > 20 && wide > 20, "{near} {wide}");
        // Under another layer everything is taken at once.
        c.layer = 1;
        assert!(r.settle(Some(&c)) && !r.settle(Some(&c)));
        let parts = r.follow(Vec3::ZERO, streamed(&shell, &c), false);
        assert_eq!(parts.iter().map(|p| p.offset / CELLS).collect::<Vec<_>>(), [0, 2, 1, 3]);
        assert!((closed(parts[0].values[64 * N + 64]) - c.height(0., 0.)).abs() < 1e-3 && c.height(0., 0.) > 20.);
    }
}
