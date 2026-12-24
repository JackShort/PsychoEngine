// Shared addressing for the detailed grids. A pool of 8x8x8 bricks holds one
// or two regions. Compact uses a quarter of the bricks. Buffers are stored
// brick by brick, textures as Z slices tiled across a 512-wide atlas.
struct Grid { r: u32, kind: u32, n: vec3u, base: u32, d: vec3f, columns: u32, row: u32, open: u32 }
struct Site { ok: bool, g: Grid, c: vec3u }
fn spare() -> u32 { return select(0u, 1u, (fu.ids.w & 6u) == 4u); }
fn gridOf(r: u32) -> Grid {
    let b = 80u * r;
    let head = spec[b];
    let shape = spec[b + 4u + spare()];
    let n = max(vec3u(shape.xyz), vec3u(8u));
    let half = u32(max(1.0, spec[b + 1u].w)) - 1u;
    let atlas_h = select(640u, u32(spec[b + 79u].z), spec[b + 79u].z > 0.0);
    return Grid(
        r,
        u32(head.y),
        n,
        u32(shape.w),
        spec[b + 3u].xyz / vec3f(n),
        512u / n.x,
        r * half * (atlas_h / 2u),
        u32(spec[b + 16u].x),
    );
}
fn bricksIn(g: Grid) -> u32 { let k = g.n / 8u; return k.x * k.y * k.z; }
fn siteOf(brick: u32, inside: vec3u) -> Site {
    var out: Site;
    let a = gridOf(0u);
    let b = gridOf(1u);
    var g = a;
    if (a.kind == 0u || brick < a.base || brick >= a.base + bricksIn(a)) { g = b; }
    out.g = g;
    if (g.kind == 0u || brick < g.base || brick >= g.base + bricksIn(g)) { return out; }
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
