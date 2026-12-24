// Shared addressing for the detailed grids. A pool of 8x8x8 bricks holds dynamic
// detailed regions (1..=64). Compact uses a quarter of the bricks. Buffers are stored
// brick by brick, textures as Z slices tiled across a 512-wide atlas.
struct Grid { r: u32, kind: u32, n: vec3u, base: u32, d: vec3f, columns: u32, row: u32, open: u32 }
struct Site { ok: bool, g: Grid, c: vec3u }
fn spare() -> u32 { return select(0u, 1u, (fu.ids.w & 6u) == 4u); }
fn detailFlowBase(r: u32) -> u32 { return r * max(848u, fu.extra.x); }
fn detailSlots() -> u32 { return max(1u, fu.extra.y); }
fn detailTileOrigin(r: u32, dims: vec2u) -> vec2u {
    let rows_per_col = max(1u, dims.y / 288u);
    return vec2u((r / rows_per_col) * 512u, (r % rows_per_col) * 288u);
}
fn gridOf(r: u32) -> Grid {
    let b = 80u * r;
    let head = spec[b];
    let shape = spec[b + 4u + spare()];
    let n = max(vec3u(shape.xyz), vec3u(8u));
    let share = max(1u, u32(spec[b + 1u].w));
    let atlas_h = select(640u, u32(spec[b + 79u].z), spec[b + 79u].z > 0.0);
    return Grid(
        r,
        u32(head.y),
        n,
        u32(shape.w),
        spec[b + 3u].xyz / vec3f(n),
        512u / n.x,
        r * (atlas_h / share),
        u32(spec[b + 16u].x),
    );
}
fn bricksIn(g: Grid) -> u32 { let k = g.n / 8u; return k.x * k.y * k.z; }
fn siteOf(brick: u32, inside: vec3u) -> Site {
    var out: Site;
    let n_slots = detailSlots();
    var found = false;
    var g = gridOf(0u);
    for (var r = 0u; r < n_slots; r++) {
        let cand = gridOf(r);
        if (cand.kind != 0u && brick >= cand.base && brick < cand.base + bricksIn(cand)) {
            g = cand;
            found = true;
            break;
        }
    }
    out.g = g;
    if (!found) { return out; }
    let j = brick - g.base;
    let k = g.n / 8u;
    out.c = 8u * vec3u(j % k.x, (j / k.x) % k.y, j / (k.x * k.y)) + inside;
    out.ok = true;
    return out;
}
fn cellIndex(g: Grid, c: vec3u) -> u32 {
    let k = c / 8u;
    let l = c % 8u;
    let m = g.n / 8u;
    return 512u * (g.base + k.x + m.x * (k.y + m.y * k.z)) + l.x + 8u * (l.y + 8u * l.z);
}
fn texelOf(g: Grid, c: vec3u) -> vec2u {
    return c.xy + vec2u((c.z % g.columns) * g.n.x, g.row + (c.z / g.columns) * g.n.y);
}
fn holds(g: Grid, c: vec3i) -> bool { return all(c >= vec3i(0)) && all(c < vec3i(g.n)); }
