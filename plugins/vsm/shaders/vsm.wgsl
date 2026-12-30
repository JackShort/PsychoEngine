// Unified Virtual Shadow Maps (VSM) — 16k x 16k Virtual Clipmaps + 128 x 128 Physical Page Pool
//
// Compute passes:
//   1. `vsm_mark_pages`        — Reverse-Z screen depth -> clipmap level & local view page marking
//                                with WGSL subgroup ballot / 2-level workgroup tile coalescing.
//   2. `vsm_hpb_build_0_to_4`  — SPD-style toroidal page-table -> HPB mips 0..4 (128 -> 8).
//   3. `vsm_hpb_build_4_to_7`  — SPD-style HPB mips 4..7 (8 -> 1) OR-reduction tail.
//   4. `vsm_cull_casters`      — O(1) 2x2 quad HPB caster culling (0 false culls).
//   5. `vsm_eval_shadow_samples` — Seamless cross-page VSM PCF/PCSS evaluator for verification & deferred passes.

const VSM_VIRTUAL_RES: u32 = 16384u;
const VSM_PAGE_SIZE: u32 = 128u;
const VSM_PAGE_SIZE_SHIFT: u32 = 7u;
const VSM_PAGE_TABLE_RES: u32 = 128u;
const VSM_PAGE_TABLE_MASK: u32 = 127u;
const VSM_PAGES_PER_VIEW: u32 = 16384u;
const VSM_HPB_WORDS_PER_VIEW: u32 = 21845u;
const VSM_INVALID_KEY: u32 = 0xffffffffu;

const VSM_FLAG_ALLOCATED: u32     = 0x00010000u;
const VSM_FLAG_MAPPED: u32        = 0x00020000u;
const VSM_FLAG_REQUESTED: u32     = 0x00040000u;
const VSM_FLAG_STATIC_DIRTY: u32  = 0x00080000u;
const VSM_FLAG_DYNAMIC_DIRTY: u32 = 0x00100000u;
const VSM_FLAG_STATIC_CACHED: u32 = 0x00200000u;
const VSM_HPB_RENDER_STATIC: u32  = 0x00400000u;
const VSM_HPB_RENDER_DYNAMIC: u32 = 0x00800000u;

const VSM_TAU: f32 = 6.28318531;

struct VsmParams {
    screen_dims: vec4u,
    pool_dims: vec4u,
    camera_clip: vec4f,
    sun_dir: vec4f,
}

struct VsmCamera {
    inv_clip: mat4x4f,
    eye_pos: vec4f,
    screen_inv: vec4f,
}

struct VsmClipmapLevel {
    view_proj: mat4x4f,
    origin_pages: vec4i,
    metrics: vec4f,
}

struct VsmLocalView {
    view_proj: mat4x4f,
    pos_radius: vec4f,
    params: vec4f,
}

struct VsmCaster {
    center_kind: vec4f,
    half_id: vec4f,
}

@group(0) @binding(0) var<uniform> vsm_params: VsmParams;
@group(0) @binding(1) var<uniform> vsm_camera: VsmCamera;
@group(0) @binding(2) var<storage, read> vsm_clipmaps: array<VsmClipmapLevel>;
@group(0) @binding(3) var<storage, read> vsm_locals: array<VsmLocalView>;
@group(0) @binding(4) var<storage, read_write> vsm_page_table: array<atomic<u32>>;
@group(0) @binding(5) var<storage, read_write> vsm_hpb: array<u32>;
@group(0) @binding(6) var vsm_depth_map: texture_depth_2d;
@group(0) @binding(7) var vsm_phys_pool: texture_depth_2d_array;
@group(0) @binding(8) var vsm_shadow_cmp: sampler_comparison;
@group(0) @binding(9) var<storage, read> vsm_casters: array<VsmCaster>;
@group(0) @binding(10) var<storage, read_write> vsm_cull_masks: array<u32>;
@group(0) @binding(11) var<storage, read_write> vsm_eval_out: array<f32>;

fn vsm_toroidal_coord(world_page: i32) -> u32 {
    return bitcast<u32>(world_page) & VSM_PAGE_TABLE_MASK;
}

fn vsm_clipmap_table_base(lvl: VsmClipmapLevel) -> u32 {
    return bitcast<u32>(lvl.metrics.w);
}

fn vsm_local_table_base(lv: VsmLocalView) -> u32 {
    return bitcast<u32>(lv.params.w);
}

fn vsm_hpb_mip_offset(mip: u32) -> u32 {
    if mip == 0u { return 0u; }
    if mip == 1u { return 16384u; }
    if mip == 2u { return 20480u; }
    if mip == 3u { return 21504u; }
    if mip == 4u { return 21760u; }
    if mip == 5u { return 21824u; }
    if mip == 6u { return 21840u; }
    return 21844u;
}

fn vsm_select_clipmap_level(world_pos: vec3f) -> u32 {
    let level_count = vsm_params.screen_dims.z;
    if level_count <= 1u { return 0u; }
    let view_dist = length(world_pos - vsm_camera.eye_pos.xyz);
    let focal = max(vsm_camera.screen_inv.z, 1.0);
    let pixel_world = view_dist / focal;
    let base_texel = max(vsm_camera.eye_pos.w, 1e-6);
    let ratio = max(pixel_world / base_texel, 1.0);
    let raw_lvl = ceil(log2(ratio) + vsm_params.camera_clip.w);
    let chosen = u32(clamp(raw_lvl, 0.0, f32(level_count - 1u)));
    var lvl_idx = chosen;
    for (var step_i = 0u; step_i < 10u; step_i = step_i + 1u) {
        if lvl_idx >= level_count { break; }
        let proj = vsm_clipmaps[lvl_idx].view_proj * vec4f(world_pos, 1.0);
        let in_xy = (abs(proj.x) <= 0.999) && (abs(proj.y) <= 0.999);
        let in_z = (proj.z >= 0.0) && (proj.z <= 1.0);
        if in_xy && in_z { return lvl_idx; }
        lvl_idx = lvl_idx + 1u;
    }
    return level_count - 1u;
}

fn vsm_sun_page_key_for_world(world_pos: vec3f) -> u32 {
    let level_count = vsm_params.screen_dims.z;
    if level_count == 0u { return VSM_INVALID_KEY; }
    let lvl_idx = vsm_select_clipmap_level(world_pos);
    let lvl = vsm_clipmaps[lvl_idx];
    let proj = lvl.view_proj * vec4f(world_pos, 1.0);
    let uv = (proj.xy * vec2f(0.5, -0.5)) + vec2f(0.5);
    if any(uv < vec2f(0.0)) || any(uv >= vec2f(1.0)) || (proj.z < 0.0) || (proj.z > 1.0) {
        return VSM_INVALID_KEY;
    }
    let vpage = clamp(vec2u(floor(uv * f32(VSM_PAGE_TABLE_RES))), vec2u(0u), vec2u(VSM_PAGE_TABLE_MASK));
    let tx = vsm_toroidal_coord(i32(vpage.x) + lvl.origin_pages.x);
    let ty = vsm_toroidal_coord(i32(vpage.y) + lvl.origin_pages.y);
    return vsm_clipmap_table_base(lvl) + (ty << VSM_PAGE_SIZE_SHIFT) + tx;
}

var<workgroup> vsm_wg_keys: array<u32, 64>;
/*OE_VSM_SG_COALESCE*/
fn vsm_coalesce_mark(lane: u32, key: u32) {
    vsm_wg_keys[lane] = key;
    workgroupBarrier();
    let tile_id = lane >> 3u;
    let tile_base = tile_id << 3u;
    let in_tile = lane & 7u;
    var keep = key != VSM_INVALID_KEY;
    if keep {
        for (var j = 0u; j < in_tile; j = j + 1u) {
            if vsm_wg_keys[tile_base + j] == key {
                keep = false;
                break;
            }
        }
    }
    vsm_wg_keys[lane] = select(VSM_INVALID_KEY, key, keep);
    workgroupBarrier();
    if keep {
        for (var j = 0u; j < tile_base; j = j + 1u) {
            if vsm_wg_keys[j] == key {
                keep = false;
                break;
            }
        }
    }
    if keep {
        atomicOr(&vsm_page_table[key], VSM_FLAG_REQUESTED);
    }
}
/*OE_VSM_SG_COALESCE_END*/

@compute @workgroup_size(8, 8, 1)
fn vsm_mark_pages(
    @builtin(global_invocation_id) gid: vec3u,
    @builtin(local_invocation_index) lane: u32/*OE_VSM_SG_PARAMS*/
) {
    let dims = vsm_params.screen_dims.xy;
    var sun_key = VSM_INVALID_KEY;
    var valid_px = false;
    var world_pos = vec3f(0.0);
    if (gid.x < dims.x) && (gid.y < dims.y) {
        let z_rev = textureLoad(vsm_depth_map, vec2i(gid.xy), 0);
        if z_rev > 0.0 {
            let uv = (vec2f(gid.xy) + vec2f(0.5)) * vsm_camera.screen_inv.xy;
            let ndc = vec2f((uv.x * 2.0) - 1.0, 1.0 - (uv.y * 2.0));
            let world_h = vsm_camera.inv_clip * vec4f(ndc, z_rev, 1.0);
            if abs(world_h.w) > 1e-7 {
                world_pos = world_h.xyz / world_h.w;
                valid_px = true;
                sun_key = vsm_sun_page_key_for_world(world_pos);
            }
        }
    }
    vsm_coalesce_mark(lane, sun_key/*OE_VSM_SG_ARGS*/);

    let local_count = vsm_params.screen_dims.w;
    for (var li = 0u; li < local_count; li = li + 1u) {
        var local_key = VSM_INVALID_KEY;
        if valid_px {
            let lv = vsm_locals[li];
            let delta = world_pos - lv.pos_radius.xyz;
            let rad = lv.pos_radius.w;
            if dot(delta, delta) <= (rad * rad) {
                let lclip = lv.view_proj * vec4f(world_pos, 1.0);
                if (lclip.w > 1e-6) && (lclip.z >= 0.0) && (lclip.z <= lclip.w) {
                    let lndc = lclip.xy / lclip.w;
                    if all(abs(lndc) <= vec2f(1.0)) {
                        let luv = (lndc * vec2f(0.5, -0.5)) + vec2f(0.5);
                        let lpage = clamp(vec2u(floor(luv * f32(VSM_PAGE_TABLE_RES))), vec2u(0u), vec2u(VSM_PAGE_TABLE_MASK));
                        local_key = vsm_local_table_base(lv) + (lpage.y << VSM_PAGE_SIZE_SHIFT) + lpage.x;
                    }
                }
            }
        }
        vsm_coalesce_mark(lane, local_key/*OE_VSM_SG_ARGS*/);
    }
}

fn vsm_entry_to_hpb_flags(entry: u32) -> u32 {
    let req = (entry & VSM_FLAG_REQUESTED) != 0u;
    let stat_dirty = ((entry & VSM_FLAG_STATIC_DIRTY) != 0u) || ((entry & VSM_FLAG_STATIC_CACHED) == 0u);
    let dyn_dirty = ((entry & VSM_FLAG_DYNAMIC_DIRTY) != 0u) || ((entry & VSM_FLAG_MAPPED) == 0u) || stat_dirty;
    let base_bits = entry & 0x003f0000u;
    return base_bits
        | select(0u, VSM_HPB_RENDER_STATIC, req && stat_dirty)
        | select(0u, VSM_HPB_RENDER_DYNAMIC, req && dyn_dirty);
}

var<workgroup> vsm_hpb_lds: array<u32, 64>;

@compute @workgroup_size(8, 8, 1)
fn vsm_hpb_build_0_to_4(
    @builtin(workgroup_id) wgid: vec3u,
    @builtin(local_invocation_id) lid: vec3u
) {
    let lvl_idx = wgid.z;
    if lvl_idx >= vsm_params.screen_dims.z { return; }
    let lvl = vsm_clipmaps[lvl_idx];
    let pt_base = vsm_clipmap_table_base(lvl);
    let hpb_base = lvl_idx * VSM_HPB_WORDS_PER_VIEW;

    let base_vx = (wgid.x << 4u) + (lid.x << 1u);
    let base_vy = (wgid.y << 4u) + (lid.y << 1u);

    var m1 = 0u;
    for (var dy = 0u; dy < 2u; dy = dy + 1u) {
        for (var dx = 0u; dx < 2u; dx = dx + 1u) {
            let vx = base_vx + dx;
            let vy = base_vy + dy;
            let tx = vsm_toroidal_coord(i32(vx) + lvl.origin_pages.x);
            let ty = vsm_toroidal_coord(i32(vy) + lvl.origin_pages.y);
            let entry = atomicLoad(&vsm_page_table[pt_base + (ty << VSM_PAGE_SIZE_SHIFT) + tx]);
            let fl = vsm_entry_to_hpb_flags(entry);
            vsm_hpb[hpb_base + (vy << 7u) + vx] = fl;
            m1 = m1 | fl;
        }
    }

    let m1_x = (wgid.x << 3u) + lid.x;
    let m1_y = (wgid.y << 3u) + lid.y;
    vsm_hpb[hpb_base + 16384u + (m1_y << 6u) + m1_x] = m1;
    let slot = (lid.y << 3u) + lid.x;
    vsm_hpb_lds[slot] = m1;
    workgroupBarrier();

    if (lid.x < 4u) && (lid.y < 4u) {
        let s0 = (lid.y << 4u) + (lid.x << 1u);
        let m2 = vsm_hpb_lds[s0] | vsm_hpb_lds[s0 + 1u] | vsm_hpb_lds[s0 + 8u] | vsm_hpb_lds[s0 + 9u];
        let m2_x = (wgid.x << 2u) + lid.x;
        let m2_y = (wgid.y << 2u) + lid.y;
        vsm_hpb[hpb_base + 20480u + (m2_y << 5u) + m2_x] = m2;
        vsm_hpb_lds[slot] = m2;
    }
    workgroupBarrier();

    if (lid.x < 2u) && (lid.y < 2u) {
        let s0 = (lid.y << 4u) + (lid.x << 1u);
        let m3 = vsm_hpb_lds[s0] | vsm_hpb_lds[s0 + 1u] | vsm_hpb_lds[s0 + 8u] | vsm_hpb_lds[s0 + 9u];
        let m3_x = (wgid.x << 1u) + lid.x;
        let m3_y = (wgid.y << 1u) + lid.y;
        vsm_hpb[hpb_base + 21504u + (m3_y << 4u) + m3_x] = m3;
        vsm_hpb_lds[slot] = m3;
    }
    workgroupBarrier();

    if (lid.x == 0u) && (lid.y == 0u) {
        let m4 = vsm_hpb_lds[0u] | vsm_hpb_lds[1u] | vsm_hpb_lds[8u] | vsm_hpb_lds[9u];
        vsm_hpb[hpb_base + 21760u + (wgid.y << 3u) + wgid.x] = m4;
    }
}

@compute @workgroup_size(8, 8, 1)
fn vsm_hpb_build_4_to_7(
    @builtin(workgroup_id) wgid: vec3u,
    @builtin(local_invocation_id) lid: vec3u
) {
    let lvl_idx = wgid.z;
    if lvl_idx >= vsm_params.screen_dims.z { return; }
    let hpb_base = lvl_idx * VSM_HPB_WORDS_PER_VIEW;
    let slot = (lid.y << 3u) + lid.x;
    vsm_hpb_lds[slot] = vsm_hpb[hpb_base + 21760u + slot];
    workgroupBarrier();

    if (lid.x < 4u) && (lid.y < 4u) {
        let s0 = (lid.y << 4u) + (lid.x << 1u);
        let m5 = vsm_hpb_lds[s0] | vsm_hpb_lds[s0 + 1u] | vsm_hpb_lds[s0 + 8u] | vsm_hpb_lds[s0 + 9u];
        vsm_hpb[hpb_base + 21824u + (lid.y << 2u) + lid.x] = m5;
        vsm_hpb_lds[slot] = m5;
    }
    workgroupBarrier();

    if (lid.x < 2u) && (lid.y < 2u) {
        let s0 = (lid.y << 4u) + (lid.x << 1u);
        let m6 = vsm_hpb_lds[s0] | vsm_hpb_lds[s0 + 1u] | vsm_hpb_lds[s0 + 8u] | vsm_hpb_lds[s0 + 9u];
        vsm_hpb[hpb_base + 21840u + (lid.y << 1u) + lid.x] = m6;
        vsm_hpb_lds[slot] = m6;
    }
    workgroupBarrier();

    if (lid.x == 0u) && (lid.y == 0u) {
        let m7 = vsm_hpb_lds[0u] | vsm_hpb_lds[1u] | vsm_hpb_lds[8u] | vsm_hpb_lds[9u];
        vsm_hpb[hpb_base + 21844u] = m7;
    }
}

fn vsm_hpb_query_rect(lvl_idx: u32, lo: vec2u, hi: vec2u) -> u32 {
    let span = max(hi.x - lo.x, hi.y - lo.y);
    var mip = 0u;
    if span > 1u {
        mip = 32u - countLeadingZeros(span - 1u);
        let prev = mip - 1u;
        if (((hi.x >> prev) - (lo.x >> prev)) <= 1u) && (((hi.y >> prev) - (lo.y >> prev)) <= 1u) {
            mip = prev;
        }
    }
    if (((hi.x >> mip) - (lo.x >> mip)) > 1u) || (((hi.y >> mip) - (lo.y >> mip)) > 1u) {
        mip = mip + 1u;
    }
    mip = min(mip, 7u);
    let side_shift = 7u - mip;
    let hpb_base = (lvl_idx * VSM_HPB_WORDS_PER_VIEW) + vsm_hpb_mip_offset(mip);
    let q_lo = lo >> vec2u(mip);
    let q_hi = hi >> vec2u(mip);
    let a = vsm_hpb[hpb_base + (q_lo.y << side_shift) + q_lo.x];
    let b = vsm_hpb[hpb_base + (q_lo.y << side_shift) + q_hi.x];
    let c = vsm_hpb[hpb_base + (q_hi.y << side_shift) + q_lo.x];
    let d = vsm_hpb[hpb_base + (q_hi.y << side_shift) + q_hi.x];
    return a | b | c | d;
}

@compute @workgroup_size(64, 1, 1)
fn vsm_cull_casters(@builtin(global_invocation_id) gid: vec3u) {
    let idx = gid.x;
    if idx >= arrayLength(&vsm_casters) { return; }
    let caster = vsm_casters[idx];
    let center = caster.center_kind.xyz;
    let half_ext = caster.half_id.xyz;
    let is_dynamic = caster.center_kind.w > 0.5;
    let want_mask = select(VSM_HPB_RENDER_STATIC, VSM_HPB_RENDER_DYNAMIC, is_dynamic);
    let level_count = vsm_params.screen_dims.z;
    var active_levels = 0u;
    for (var l = 0u; l < level_count; l = l + 1u) {
        let m = vsm_clipmaps[l].view_proj;
        let p = (m * vec4f(center, 1.0)).xyz;
        let dx = (abs(m[0].x) * half_ext.x) + (abs(m[1].x) * half_ext.y) + (abs(m[2].x) * half_ext.z);
        let dy = (abs(m[0].y) * half_ext.x) + (abs(m[1].y) * half_ext.y) + (abs(m[2].y) * half_ext.z);
        let dz = (abs(m[0].z) * half_ext.x) + (abs(m[1].z) * half_ext.y) + (abs(m[2].z) * half_ext.z);
        if ((p.x + dx) < -1.0) || ((p.x - dx) > 1.0) || ((p.y + dy) < -1.0) || ((p.y - dy) > 1.0) || ((p.z + dz) < 0.0) || ((p.z - dz) > 1.0) {
            continue;
        }
        let uv_lo = clamp(vec2f(((p.x - dx) * 0.5) + 0.5, (-(p.y + dy) * 0.5) + 0.5), vec2f(0.0), vec2f(0.999999));
        let uv_hi = clamp(vec2f(((p.x + dx) * 0.5) + 0.5, (-(p.y - dy) * 0.5) + 0.5), vec2f(0.0), vec2f(0.999999));
        let lo = clamp(vec2u(floor(uv_lo * f32(VSM_PAGE_TABLE_RES))), vec2u(0u), vec2u(VSM_PAGE_TABLE_MASK));
        let hi = clamp(vec2u(floor(uv_hi * f32(VSM_PAGE_TABLE_RES))), vec2u(0u), vec2u(VSM_PAGE_TABLE_MASK));
        if (vsm_hpb_query_rect(l, lo, hi) & want_mask) != 0u {
            active_levels = active_levels | (1u << l);
        }
    }
    vsm_cull_masks[idx] = active_levels;
}

// ---------------------------------------------------------------------------
// Seamless Cross-Page Physical Pool Sampling & PCF / PCSS Filtering
// ---------------------------------------------------------------------------

fn vsm_lookup_page_entry(lvl_idx: u32, vpage: vec2u) -> u32 {
    let lvl = vsm_clipmaps[lvl_idx];
    let tx = vsm_toroidal_coord(i32(vpage.x) + lvl.origin_pages.x);
    let ty = vsm_toroidal_coord(i32(vpage.y) + lvl.origin_pages.y);
    return atomicLoad(&vsm_page_table[vsm_clipmap_table_base(lvl) + (ty << VSM_PAGE_SIZE_SHIFT) + tx]);
}

fn vsm_load_virtual_texel_depth(lvl_idx: u32, itexel: vec2i) -> vec2f {
    let clamped = clamp(itexel, vec2i(0), vec2i(i32(VSM_VIRTUAL_RES) - 1));
    let ucoord = vec2u(clamped);
    let vpage = ucoord >> vec2u(VSM_PAGE_SIZE_SHIFT);
    let entry = vsm_lookup_page_entry(lvl_idx, vpage);
    if (entry & VSM_FLAG_MAPPED) == 0u {
        return vec2f(1.0, 0.0);
    }
    let phys_page = vec2u(entry & 63u, (entry >> 6u) & 63u);
    let local_px = ucoord & vec2u(VSM_PAGE_SIZE - 1u);
    let pool_px = (phys_page << vec2u(VSM_PAGE_SIZE_SHIFT)) + local_px;
    let z = textureLoad(vsm_phys_pool, vec2i(pool_px), 0, 0);
    return vec2f(z, 1.0);
}

// Compares a single continuous virtual texel coordinate `vtex` in [0, 16384) against `ref_z`.
// Uses 1 fast hardware comparison inside [0.5, 127.5] and exact 4-corner cross-page bilinear
// interpolation across the 1-texel page boundary (x = 127.5 -> 128.5) so there are ZERO page seams.
fn vsm_compare_virtual_texel(lvl_idx: u32, vtex: vec2f, ref_z: f32) -> vec2f {
    let clamped = clamp(vtex, vec2f(0.5), vec2f(f32(VSM_VIRTUAL_RES) - 0.5));
    let vpage = vec2u(floor(clamped)) >> vec2u(VSM_PAGE_SIZE_SHIFT);
    let in_page = clamped - vec2f(vpage << vec2u(VSM_PAGE_SIZE_SHIFT));
    let interior = all(in_page >= vec2f(0.5)) && all(in_page <= vec2f(f32(VSM_PAGE_SIZE) - 0.5));
    if interior {
        let entry = vsm_lookup_page_entry(lvl_idx, vpage);
        if (entry & VSM_FLAG_MAPPED) == 0u {
            return vec2f(1.0, 0.0);
        }
        let phys_page = vec2u(entry & 63u, (entry >> 6u) & 63u);
        let pool_texel = vec2f(phys_page << vec2u(VSM_PAGE_SIZE_SHIFT)) + in_page;
        let pool_size = vec2f(vsm_params.pool_dims.xy * vsm_params.pool_dims.z);
        let pool_uv = pool_texel / max(pool_size, vec2f(1.0));
        let lit = textureSampleCompareLevel(vsm_phys_pool, vsm_shadow_cmp, pool_uv, 0, ref_z);
        return vec2f(lit, 1.0);
    }

    let shifted = clamped - vec2f(0.5);
    let t0 = vec2i(floor(shifted));
    let fr = shifted - vec2f(t0);
    let s00 = vsm_load_virtual_texel_depth(lvl_idx, t0);
    let s10 = vsm_load_virtual_texel_depth(lvl_idx, t0 + vec2i(1, 0));
    let s01 = vsm_load_virtual_texel_depth(lvl_idx, t0 + vec2i(0, 1));
    let s11 = vsm_load_virtual_texel_depth(lvl_idx, t0 + vec2i(1, 1));
    let w00 = (1.0 - fr.x) * (1.0 - fr.y) * s00.y;
    let w10 = fr.x * (1.0 - fr.y) * s10.y;
    let w01 = (1.0 - fr.x) * fr.y * s01.y;
    let w11 = fr.x * fr.y * s11.y;
    let wsum = w00 + w10 + w01 + w11;
    if wsum <= 1e-6 {
        return vec2f(1.0, 0.0);
    }
    let c00 = select(0.0, 1.0, ref_z <= s00.x);
    let c10 = select(0.0, 1.0, ref_z <= s10.x);
    let c01 = select(0.0, 1.0, ref_z <= s01.x);
    let c11 = select(0.0, 1.0, ref_z <= s11.x);
    let lit = ((c00 * w00) + (c10 * w10) + (c01 * w01) + (c11 * w11)) / wsum;
    return vec2f(lit, 1.0);
}

fn vsm_sample_sun_pcf(lvl_idx: u32, vtex: vec2f, ref_z: f32, radius_texels: f32, spin_rad: f32) -> f32 {
    let cs = cos(spin_rad);
    let sn = sin(spin_rad);
    let o0 = vec2f((0.3827 * cs) - (-0.9239 * sn), (0.3827 * sn) + (-0.9239 * cs)) * radius_texels;
    let o1 = vec2f((0.9239 * cs) - (0.3827 * sn), (0.9239 * sn) + (0.3827 * cs)) * radius_texels;
    let t0 = vsm_compare_virtual_texel(lvl_idx, vtex + o0, ref_z);
    let t1 = vsm_compare_virtual_texel(lvl_idx, vtex - o0, ref_z);
    let t2 = vsm_compare_virtual_texel(lvl_idx, vtex + o1, ref_z);
    let t3 = vsm_compare_virtual_texel(lvl_idx, vtex - o1, ref_z);
    let wsum = t0.y + t1.y + t2.y + t3.y;
    if wsum <= 1e-6 { return 1.0; }
    return ((t0.x * t0.y) + (t1.x * t1.y) + (t2.x * t2.y) + (t3.x * t3.y)) / wsum;
}

fn vsm_sample_sun_pcss(lvl_idx: u32, vtex: vec2f, ref_z: f32, spin_rad: f32) -> f32 {
    let lvl = vsm_clipmaps[lvl_idx];
    let texel_m = max(lvl.metrics.y, 1e-5);
    let span_m = max(lvl.metrics.z, 1.0);
    let search_texels = clamp(0.45 / texel_m, 1.5, 16.0);
    let bias_z = ((0.5 * texel_m) + 0.02) / span_m;
    var blocker_sum = 0.0;
    var blocker_cnt = 0.0;
    let g_angle = 2.39996323;
    for (var k = 0u; k < 8u; k = k + 1u) {
        let r = sqrt((f32(k) + 0.5) * 0.125) * search_texels;
        let ang = spin_rad + (f32(k) * g_angle);
        let tap = vtex + (vec2f(cos(ang), sin(ang)) * r);
        let d = vsm_load_virtual_texel_depth(lvl_idx, vec2i(floor(tap)));
        if (d.y > 0.5) && (d.x < (ref_z - bias_z)) {
            blocker_sum = blocker_sum + d.x;
            blocker_cnt = blocker_cnt + 1.0;
        }
    }
    if blocker_cnt == 0.0 {
        return vsm_sample_sun_pcf(lvl_idx, vtex, ref_z, 1.15, spin_rad);
    }
    if blocker_cnt >= 8.0 {
        return 0.0;
    }
    let gap_m = max(0.0, ref_z - (blocker_sum / blocker_cnt)) * span_m;
    let penumbra_m = clamp(gap_m * max(vsm_camera.screen_inv.w, 0.035), 1.15 * texel_m, 0.45);
    let disk_texels = clamp(penumbra_m / texel_m, 1.15, search_texels);
    var lit_sum = 0.0;
    var lit_w = 0.0;
    for (var k = 0u; k < 12u; k = k + 1u) {
        let r = sqrt((f32(k) + 0.5) / 12.0) * disk_texels;
        let ang = spin_rad + (f32(k) * g_angle);
        let tap = vtex + (vec2f(cos(ang), sin(ang)) * r);
        let s = vsm_compare_virtual_texel(lvl_idx, tap, ref_z);
        lit_sum = lit_sum + (s.x * s.y);
        lit_w = lit_w + s.y;
    }
    if lit_w <= 1e-6 { return 1.0; }
    return lit_sum / lit_w;
}

// Compute verification entry point: evaluates seamless VSM PCF at virtual texels stored in
// `vsm_casters[i]` (`center_kind = (vtex_x, vtex_y, ref_z, radius_texels)`, `half_id.x = level_f32`).
@compute @workgroup_size(64, 1, 1)
fn vsm_eval_shadow_samples(@builtin(global_invocation_id) gid: vec3u) {
    let idx = gid.x;
    if idx >= arrayLength(&vsm_casters) { return; }
    let q = vsm_casters[idx];
    let lvl_idx = min(u32(max(q.half_id.x, 0.0)), max(vsm_params.screen_dims.z, 1u) - 1u);
    let radius = q.center_kind.w;
    if radius <= 0.0 {
        let s = vsm_compare_virtual_texel(lvl_idx, q.center_kind.xy, q.center_kind.z);
        vsm_eval_out[idx] = s.x;
    } else {
        vsm_eval_out[idx] = vsm_sample_sun_pcf(lvl_idx, q.center_kind.xy, q.center_kind.z, radius, q.half_id.y);
    }
}
