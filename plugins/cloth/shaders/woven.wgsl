// Opaque woven PBR draw shader for procedural 7x8 split-leaf cloth panels.
// Independent bicubic interpolation domains meet at the breakable center seam.
// Linked with `lighting.wgsl` + core @group(0) via `render::link_shader(..., true)`.

@group(1) @binding(0) var<uniform> cloth: ClothUniform;
@group(1) @binding(1) var<storage, read> fabric: array<vec4f>;

struct FabricVertex {
    @builtin(position) clip: vec4f,
    @location(0) pos: vec3f,
    @location(1) before: vec3f,
    @location(2) normal: vec3f,
    @location(3) tangent: vec3f,
    @location(4) uv: vec2f,
    @location(5) @interpolate(flat) base: u32,
    @location(6) gap: f32,
}

struct Strand {
    pos: vec3f,
    along: vec3f,
    before: vec3f,
}

fn cubic(a: vec3f, b: vec3f, c: vec3f, d: vec3f, t: f32) -> vec3f {
    let v = 2.0 * a - 5.0 * b + 4.0 * c - d;
    let w = 3.0 * (b - c) + d - a;
    return b + 0.5 * t * (c - a + t * (v + t * w));
}

fn slope4(a: vec3f, b: vec3f, c: vec3f, d: vec3f, t: f32) -> vec3f {
    return 0.5 * (c - a + t * (2.0 * (2.0 * a - 5.0 * b + 4.0 * c - d) + 3.0 * t * (3.0 * (b - c) + d - a)));
}

fn sample_row(origin: u32, row: i32, col: u32, t: f32) -> Strand {
    let b = origin + 16u * u32(clamp(row, 0, 6));
    let i = b + 2u * (max(col, 1u) - 1u);
    let j = b + 2u * col;
    let k = j + 2u;
    let l = b + 2u * min(3u, col + 2u);
    let a0 = fabric[i].xyz;
    let a1 = fabric[j].xyz;
    let a2 = fabric[k].xyz;
    let a3 = fabric[l].xyz;
    return Strand(
        cubic(a0, a1, a2, a3, t),
        slope4(a0, a1, a2, a3, t),
        cubic(fabric[i + 1u].xyz, fabric[j + 1u].xyz, fabric[k + 1u].xyz, fabric[l + 1u].xyz, t),
    );
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) slot: u32) -> FabricVertex {
    let base = slot * 116u;
    if (slot >= cloth.ids.x || fabric[base].x < 0.5) {
        return FabricVertex(
            vec4f(2.0, 2.0, 2.0, 1.0),
            vec3f(0.0), vec3f(0.0), vec3f(0.0), vec3f(0.0), vec2f(0.0), base, 0.0,
        );
    }
    let settings = fabric[base];
    let cell = i / 6u;
    let leaf = cell / 648u;
    let corner = array<vec2u, 6>(
        vec2u(0u, 0u), vec2u(0u, 1u), vec2u(1u, 0u),
        vec2u(1u, 0u), vec2u(0u, 1u), vec2u(1u, 1u),
    )[i % 6u];
    let grid = vec2u(cell % 18u, (cell / 18u) % 36u) + corner;
    let uv = vec2f(grid + vec2u(18u * leaf, 0u)) / 36.0;
    let q = vec2f(grid) / 6.0;
    let ix = min(grid.x / 6u, 2u);
    let iy = min(grid.y / 6u, 5u);
    let tx = q.x - f32(ix);
    let ty = q.y - f32(iy);
    let offset = base + 4u + leaf * 8u;
    let a = sample_row(offset, i32(iy) - 1, ix, tx);
    let b = sample_row(offset, i32(iy), ix, tx);
    let c = sample_row(offset, i32(iy) + 1, ix, tx);
    let d = sample_row(offset, i32(iy) + 2, ix, tx);
    let p = cubic(a.pos, b.pos, c.pos, d.pos, ty);
    let prior = cubic(a.before, b.before, c.before, d.before, ty);
    let du = cubic(a.along, b.along, c.along, d.along, ty);
    let dv = slope4(a.pos, b.pos, c.pos, d.pos, ty);
    let n = cloth_unit(cross(dv, du));
    let bits = u32(settings.z) >> iy;
    let seam = mix(f32(bits & 1u), f32((bits >> 1u) & 1u), ty);
    return FabricVertex(
        f.clip * vec4f(p, 1.0),
        p,
        prior,
        n,
        cloth_unit(du),
        uv,
        base,
        seam,
    );
}

fn stripe(distance: f32, width: f32, aa: f32) -> f32 {
    return 1.0 - smoothstep(width - aa, width + aa, abs(distance));
}

fn ripple_yarn(c: f32, foot: f32) -> f32 {
    return sin(6.283185 * c) * (1.0 - smoothstep(0.12, 0.72, foot));
}

@fragment
fn fs_main(i: FabricVertex) -> ClothSurfaceOut {
    let cfg = fabric[i.base];
    let base = fabric[i.base + 1u];
    let trim = fabric[i.base + 2u];
    let kind = u32(cfg.y);
    let motif = u32(cfg.w);
    let uv = i.uv;
    let size = vec2f(base.w, trim.w);
    let st = uv * size;
    let footprint = fwidth(st);
    let aa = clamp(max(footprint.x, footprint.y), 0.00035, 0.025);
    let edges = min(st, size - st);
    let edge = min(edges.x, edges.y);
    let center = abs(st.x - size.x * 0.5);
    let hem = clamp(0.035 * min(size.x, size.y), 0.008, 0.085);
    let rows = abs(fract(uv.x * 6.0 + 0.5) - 0.5) * size.x / 6.0;
    let bias = select(st.y, st.x, edges.y < edges.x);
    let rim = stripe(edge, hem, aa);
    let piping = stripe(edge - 1.42 * hem, 0.115 * hem, aa);
    let seam = stripe(center, 0.012, aa);
    let ribs = stripe(rows, 0.004, aa);
    let stitch = stripe(abs(edge - 0.51 * hem) - 0.17 * hem, 0.0019, aa);
    let dash = 0.57 + 0.43 * ripple_yarn(bias * 62.0, aa * 62.0);
    let thread_x = ripple_yarn(st.x * 121.0, footprint.x * 121.0);
    let thread_y = ripple_yarn(st.y * 96.0, footprint.y * 96.0);
    var cloth_col = base.rgb;
    let facing = trim.rgb;
    if (motif == 2u) {
        let panel = sin(6.283185 * (uv.x * 3.0 - 0.26));
        let band = stripe(uv.y - 0.804, 0.031, aa / size.y) + 0.65 * stripe(uv.y - 0.864, 0.009, aa / size.y);
        let reinforced = 1.0 - smoothstep(0.13, 0.138, length(min(uv, 1.0 - uv)));
        cloth_col *= 1.0 + 0.038 * panel - 0.22 * ribs;
        cloth_col = mix(cloth_col, facing, clamp(0.91 * band + 0.45 * reinforced, 0.0, 1.0));
        let g = (uv - vec2f(0.5, 0.414)) * size;
        let scale = min(size.x, size.y);
        let r = length(g);
        let ring = stripe(r - 0.198 * scale, 0.004 * scale, aa);
        let outer = stripe(r - 0.215 * scale, 0.0015 * scale, aa);
        let loc = abs(g);
        let diag = abs(vec2f(g.x + g.y, g.x - g.y) * 0.707107);
        let primary = max(loc.x, loc.y) + 4.6 * min(loc.x, loc.y);
        let secondary = max(diag.x, diag.y) + 4.6 * min(diag.x, diag.y);
        let compass = 1.0 - smoothstep(0.256 * scale - aa, 0.256 * scale + aa, min(primary, secondary * 1.5));
        let split = select(0.58, 0.96, (g.x * g.y > 0.0) == (loc.x > loc.y));
        cloth_col = mix(cloth_col, facing, max(max(ring, 0.7 * outer), compass * split));
    }
    if (motif == 1u) {
        let diamonds = abs(fract(bias / (2.1 * hem)) - 0.5) * 2.0 + abs(edge / hem - 2.4);
        cloth_col = mix(cloth_col, facing, 0.74 * stripe(diamonds - 0.6, 0.11, aa / hem));
        let zig = st.x * 54.0 + 0.46 * abs(fract(st.y * 19.0) - 0.5);
        cloth_col *= 1.0 + 0.058 * ripple_yarn(zig, aa * 54.0);
    }
    if (motif >= 3u) {
        let rel = (uv - vec2f(0.5, 0.48)) * vec2f(1.0, 1.13);
        let radius = length(rel);
        let diamond = abs(rel.x) + abs(rel.y);
        let line = max(abs(rel.x), abs(rel.y));
        let spire = min(diamond, 2.9 * min(abs(rel.x), abs(rel.y)) + 0.65 * radius);
        let icon = array<f32, 4>(radius, diamond, line, spire)[min(motif - 3u, 3u)];
        let edge_aa = aa / size.x;
        let badge = 1.0 - smoothstep(0.208 - edge_aa, 0.208 + edge_aa, icon);
        let outline = stripe(icon - 0.244, 0.010, edge_aa);
        let inset = stripe(icon - 0.133, 0.008, edge_aa);
        cloth_col = mix(cloth_col, facing, max(outline, badge * (1.0 - inset)));
    }
    cloth_col = mix(cloth_col, facing, max(0.82 * rim, piping));
    cloth_col *= 1.0 - 0.28 * seam + 0.045 * (thread_x + thread_y);
    cloth_col = mix(cloth_col, vec3f(0.81, 0.70, 0.45), 0.68 * stitch * dash);
    let fringe = stripe(center, 0.010 + 0.004 * sin(st.y * 230.0), aa) * i.gap;
    cloth_col = mix(cloth_col, mix(base.rgb, vec3f(0.73, 0.57, 0.31), 0.46), fringe);

    let v = cloth_unit(f.eye.xyz - i.pos);
    let l = f.sun.xyz;
    let face = select(-1.0, 1.0, dot(v, i.normal) > 0.0);
    let n0 = cloth_unit(i.normal * face);
    let tension = clamp(fabric[i.base + 3u].w * 0.026, 0.0, 1.0);
    let fold_phase = uv.x * 37.699 + 1.15 * sin(uv.y * 4.7 + 13.0 * uv.x) + 0.8 * sin(uv.y * 6.1 + uv.x);
    let bias_fold = sin(uv.x * 82.0 + uv.y * 8.6 + 1.1 * sin(11.0 * uv.x + uv.y * 3.0));
    let bound = max(0.0, 1.0 - uv.y);
    let strength = select(0.055, 0.29, kind == 1u) * (0.70 + 0.4 * bound) * (1.0 - 0.42 * tension);
    let detail = strength * (sin(fold_phase) + 0.28 * bias_fold);
    cloth_col *= 1.0 - strength * 0.41 * (0.5 + 0.5 * cos(fold_phase));
    let n = cloth_unit(n0 + i.tangent * (detail + 0.068 * thread_x) + cross(n0, i.tangent) * (0.068 * thread_y));
    let front = max(0.0, dot(n, l));
    let back = max(0.0, -dot(n, l));
    let transmittance = select(0.14, 0.5, kind == 2u);
    let ambient = cloth_ambient(n);
    let visibility = cloth_sun(i.pos, n0, i.clip.xy);
    let sunlight = f.direct.xyz * visibility * (0.31831 * (front + transmittance * back));
    let local_irrad = cloth_local(i.pos, n0);
    let rim_light = pow(clamp(1.0 - dot(n, v), 0.0, 1.0), 3.0);
    let sheen = vec3f(1.0, 0.89, 0.72) * (0.11 * rim_light + 0.055 * visibility * pow(max(0.0, dot(n, cloth_unit(l + v))), 16.0));
    let rgb = cloth_col * (ambient + sunlight + local_irrad) + sheen;
    return cloth_surface(rgb, i.pos, i.before, 0.29 + 0.37 * fringe);
}
