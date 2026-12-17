//! The renderer uploads a single bounded storage block per view.
//! Slots 0–3 header, 4–123 patches, 124–187 harmonics, 188–223 dry boxes,
//! 224–255 wake emitters. All offsets are in 16-byte vectors.
use super::*;

const PATCH: usize = 4;
const WAVE: usize = PATCH + MAX_TILES * 5;
const DRY: usize = WAVE + MAX_WAVES * 2;
const WAKE: usize = DRY + MAX_DRY * 3;
pub const GPU_WORDS: usize = WAKE + MAX_WAKES * 2;
pub const GPU_BYTES: u64 = (GPU_WORDS as u64) * 16;
pub const WGSL: &str = include_str!("surface.wgsl");
const _: () = assert!(GPU_WORDS == 256);

/// Pack the same precomputed coefficients used for displacement, plus
/// view-dependent depth and purely visual wakes. Legacy water uses its
/// original path whenever hydro_enabled() is false.
pub fn pack(
    terrain: &Terrain,
    water_y: f32,
    physics: Option<&Physics>,
    seconds: f32,
    eye: [f32; 3],
) -> [[f32; 4]; GPU_WORDS] {
    let mut output = [[0.; 4]; GPU_WORDS];
    if terrain.hydrology.is_none() {
        return output;
    }
    let field = Field::new(terrain, water_y, physics).with_wakes(physics, seconds);
    let depth = field.sample(eye, seconds).map_or(0., |v| v.depth);
    output[0] = [
        field.patches.len().min(MAX_TILES) as f32,
        field.waves.len().min(MAX_WAVES) as f32,
        field.dry.len().min(MAX_DRY) as f32,
        field.wakes.len().min(MAX_WAKES) as f32,
    ];
    output[1] = [1., depth, 0., 0.];
    for (i, t) in field.patches.iter().take(MAX_TILES).enumerate() {
        let k = PATCH + i * 5;
        output[k] = [
            t.kind as u8 as f32,
            t.first as f32,
            t.count as f32,
            // Low five bits select a body. Upper bits mark river ends.
            (t.body | (usize::from(t.ends) << 5)) as f32,
        ];
        output[k + 1] = [t.a.x, t.a.y, t.d.x, t.d.y];
        output[k + 2] = [t.h, t.rise, t.aux.x, t.aux.y];
        output[k + 3] = t.velocity.extend(t.amplitude).to_array();
        output[k + 4] = [t.lo.x, t.lo.y, t.hi.x, t.hi.y];
    }
    for (i, w) in field.waves.iter().take(MAX_WAVES).enumerate() {
        output[WAVE + i * 2] = [w.k.x, w.k.y, w.amplitude, w.omega];
        output[WAVE + i * 2 + 1] = [w.phase, 0., 0., 0.];
    }
    for (i, d) in field.dry.iter().take(MAX_DRY).enumerate() {
        output[DRY + i * 3] = d.center.extend(0.).to_array();
        output[DRY + i * 3 + 1] = d.half.extend(0.).to_array();
        output[DRY + i * 3 + 2] = d.inverse.to_array();
    }
    for (i, w) in field.wakes.iter().take(MAX_WAKES).enumerate() {
        output[WAKE + i * 2] = [w.center.x, w.center.y, w.dir.x, w.dir.y];
        output[WAKE + i * 2 + 1] = [w.radius, w.length, w.strength, w.body as f32];
    }
    output
}
