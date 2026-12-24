// Where the detailed water is. Its grids of 256 x 256 cells lie below each other in the same
// textures, and each covers 128 m around its middle. The first one is around `sea[7].xy`. The
// `sea[7].z` others, from `sea[7].w` on, are for hulls and actors too far from it.
// Linked after common.wgsl into the shaders that bind `sea`. As in shelf.rs.

// The middle of a grid, and how much the grid counts.
fn coastGrid(k: u32) -> vec3f {
    if (k == 0u) { return vec3f(sea[7].xy, 1.0); }
    return sea[u32(sea[7].w) + k - 1u].xyz;
}

// Where a cell of the textures is in the world.
fn coastCell(cell: vec2u) -> vec2f {
    return vec2f(vec2u(cell.x, cell.y % 256u)) * 0.5 - 64.0 + coastGrid(cell.y / 256u).xy;
}

// How much of the open sea the grids past the first leave.
fn coastRest(p: vec2f) -> f32 {
    var open = 1.0;
    for (var k = 1u; k <= u32(sea[7].z); k++) {
        let grid = coastGrid(k);
        open *= 1.0 - grid.z * coastFade(p - grid.xy);
    }
    return open;
}

// How much of the open sea is left at a place: 0 within 57.5 m of a middle, 1 past 63.75 m.
fn coastOpen(p: vec2f) -> f32 {
    let r = abs(p - sea[7].xy + 0.25);
    return smoothstep(57.5, 63.75, max(r.x, r.y)) * coastRest(p);
}

// The grid that counts most at a place: where the place is on it, and which one it is.
fn coastAt(p: vec2f) -> vec3f {
    var at = vec3f(p - sea[7].xy, 0.0);
    if (sea[7].z == 0.0) { return at; }
    var most = coastFade(at.xy);
    for (var k = 1u; k <= u32(sea[7].z); k++) {
        let grid = coastGrid(k);
        let share = grid.z * coastFade(p - grid.xy);
        if (share > most) {
            most = share;
            at = vec3f(p - grid.xy, f32(k));
        }
    }
    return at;
}

fn coastTap(source: texture_2d<f32>, sam: sampler, at: vec3f) -> vec4f {
    return textureSampleLevel(source, sam, coastRow(source, coastUV(at.xy), u32(at.z)), 0.0);
}

// The first grid lies over the others, so that where two meet there is no seam.
fn coastalSample(coast: texture_2d<f32>, sam: sampler, p: vec2f) -> vec4f {
    return coastalBeside(coast, sam, p, vec2f(0.0));
}

// A short way `by` from a place. It is added on the grid, where numbers are small.
fn coastalBeside(coast: texture_2d<f32>, sam: sampler, p: vec2f, by: vec2f) -> vec4f {
    let first = p - sea[7].xy + by;
    var total = coastFade(first) * coastTap(coast, sam, vec3f(first, 0.0));
    var open = 1.0 - coastFade(first);
    for (var k = 1u; k <= u32(sea[7].z); k++) {
        let grid = coastGrid(k);
        let near = p - grid.xy + by;
        let share = open * grid.z * coastFade(near);
        if (share > 0.0) {
            total += share * coastTap(coast, sam, vec3f(near, f32(k)));
            open -= share;
        }
    }
    return total;
}

// The depth in `w` is that of the water. A grid that opens or closes must not make it shallow.
fn interactionSample(wake: texture_2d<f32>, sam: sampler, p: vec2f) -> vec4f {
    var local = coastalSample(wake, sam, p);
    if (sea[7].z > 0.0 && coastRest(p) < 1.0) { local.w /= 1.0 - coastOpen(p); }
    return local;
}

fn washCurrentSample(flow: texture_2d<f32>, sam: sampler, p: vec2f, exposed: f32) -> vec2f {
    let s = coastTap(flow, sam, coastAt(p));
    return select(vec2f(0.0), s.yz, s.w < -0.9999) * exposed * (1.0 - coastOpen(p));
}
