// World-Space Spatial-Hash Radiance Cache (AMD GI-1.0, Boisse et al. 2023).
// 100% WebGPU-portable: 32-bit atomic<u32> fixed-point Q10 RGB + count accumulation,
// zero 64-bit atomics, 16-way set-associative open-addressed buckets, camera-distance
// power-of-two adaptive LOD, normal-quantized thin-wall isolation, adaptive temporal
// EMA with fast dynamic-light convergence, and deterministic TTL + per-bucket LRU eviction.

const RC_BUCKET_WAYS: u32 = 16u;
const RC_MAX_LOD: u32 = 10u;
const RC_FIXED_SCALE: f32 = 1024.0;
const RC_MAX_RADIANCE: f32 = 64.0;
const RC_MAX_ACCUM_SAMPLES: u32 = 32768u;
const RC_FLAG_ENABLED: u32 = 1u;
const RC_FLAG_FAST_DYNAMIC: u32 = 2u;
const RC_FLAG_TRACK_STATS: u32 = 4u;

struct RadianceCell {
    key_lo: atomic<u32>,
    key_hi: atomic<u32>,
    accum_r: atomic<u32>,
    accum_g: atomic<u32>,
    accum_b: atomic<u32>,
    accum_n: atomic<u32>,
    rad_rg: u32,
    rad_bh: u32,
    last_frame: atomic<u32>,
    cell_info: atomic<u32>,
}

struct RadianceCacheBuf {
    table_mask: u32,
    min_cell_bits: u32,
    lod_scale_bits: u32,
    ema_alpha_bits: u32,
    frame: u32,
    evict_frames: u32,
    flags: u32,
    stat_active: atomic<u32>,
    stat_evicted: atomic<u32>,
    stat_hits: atomic<u32>,
    stat_misses: atomic<u32>,
    stat_inserts: atomic<u32>,
    cells: array<RadianceCell>,
}

@group(0) @binding(56) var<storage, read_write> rc_buf: RadianceCacheBuf;

struct RcKey {
    bucket_hash: u32,
    key_lo: u32,
    key_hi: u32,
    normal_id: u32,
    lod: u32,
}

struct RcQuery {
    rgb: vec3f,
    history: f32,
    valid: bool,
    slot: u32,
}

struct RcBatchOp {
    pos_x: f32,
    pos_y: f32,
    pos_z: f32,
    cam_x: f32,
    norm_x: f32,
    norm_y: f32,
    norm_z: f32,
    cam_y: f32,
    rad_r: f32,
    rad_g: f32,
    rad_b: f32,
    cam_z: f32,
}

@group(1) @binding(0) var<storage, read> rc_ops: array<RcBatchOp>;
@group(1) @binding(1) var<storage, read_write> rc_out: array<vec4f>;

fn rc_mix32(v_in: u32) -> u32 {
    var x = v_in;
    x = x ^ (x >> 16u);
    x = x * 0x7feb352du;
    x = x ^ (x >> 15u);
    x = x * 0x846ca68bu;
    x = x ^ (x >> 16u);
    return x;
}

// 50-bin octahedral normal quantization (7x7 grid on [0..48] plus dedicated -Z cap 49).
// Cardinal axes sit dead-center in their bins with >10 deg margin and antipodal normals
// (+N vs -N) are strictly disjoint, eliminating thin-wall light leakage even at 2 cm.
fn rc_quantize_normal(n_in: vec3f) -> u32 {
    let len2 = dot(n_in, n_in);
    if (len2 < 1e-12) {
        return 49u;
    }
    let n = n_in * inverseSqrt(len2);
    if (n.z < -0.96) {
        return 49u;
    }
    let inv_l1 = 1.0 / max(abs(n.x) + abs(n.y) + abs(n.z), 1e-12);
    var p = n.xy * inv_l1;
    if (n.z < 0.0) {
        let sx = select(-1.0, 1.0, p.x >= 0.0);
        let sy = select(-1.0, 1.0, p.y >= 0.0);
        p = vec2f((1.0 - abs(p.y)) * sx, (1.0 - abs(p.x)) * sy);
    }
    let q = clamp(vec2i(round(p * 3.0)) + vec2i(3, 3), vec2i(0, 0), vec2i(6, 6));
    return u32((q.y * 7) + q.x);
}

fn rc_compute_lod(p: vec3f, cam: vec3f, min_cell: f32, lod_scale: f32) -> u32 {
    let d = length(p - cam);
    let safe_min = max(min_cell, 1e-4);
    let raw = max(safe_min, d * max(lod_scale, 0.0));
    let ratio = max(1.0, raw / safe_min);
    let lv = u32(max(0.0, ceil(log2(ratio))));
    return min(lv, RC_MAX_LOD);
}

fn rc_cell_size(min_cell: f32, lod: u32) -> f32 {
    return max(min_cell, 1e-4) * exp2(f32(min(lod, RC_MAX_LOD)));
}

fn rc_make_key(p: vec3f, n: vec3f, cam: vec3f, min_cell: f32, lod_scale: f32) -> RcKey {
    let lod = rc_compute_lod(p, cam, min_cell, lod_scale);
    let sz = rc_cell_size(min_cell, lod);
    let c = vec3i(floor(p / sz));
    let nid = rc_quantize_normal(n);
    let ux = bitcast<u32>(c.x);
    let uy = bitcast<u32>(c.y);
    let uz = bitcast<u32>(c.z);
    let nl = (nid & 63u) | ((lod & 15u) << 6u);
    let s0 = rc_mix32(ux ^ 0x9e3779b9u);
    let s1 = rc_mix32(uy ^ 0x85ebca6bu);
    let s2 = rc_mix32(uz ^ 0xc2b2ae35u);
    let s3 = rc_mix32(nl ^ 0x27d4eb2fu);
    let b_hash = rc_mix32(((s0 * 0x9e3779b1u) ^ (s1 * 0x85ebca77u)) ^ ((s2 * 0xc2b2ae3du) ^ s3));
    let raw_lo = rc_mix32(((ux * 0x27d4eb2du) ^ (uy * 0x165667b1u)) ^ ((uz * 0x9e3779b9u) ^ (s3 * 0x85ebca6bu)));
    let key_lo = select(raw_lo, 0xa5a55a5au, raw_lo == 0u);
    let raw_hi = rc_mix32((((uz * 0x85ebca6bu) ^ (ux * 0xc2b2ae35u)) ^ ((uy * 0x27d4eb2fu) ^ (nl * 0x165667b1u))) ^ 0x517cc1b7u);
    let key_hi = select(raw_hi, 0x5a5aa5a5u, raw_hi == 0u);
    return RcKey(b_hash, key_lo, key_hi, nid, lod);
}

fn rc_sanitize_rgb(rad: vec3f) -> vec3f {
    let r = select(0.0, clamp(rad.x, 0.0, RC_MAX_RADIANCE), (rad.x >= 0.0) && (rad.x <= 1e6));
    let g = select(0.0, clamp(rad.y, 0.0, RC_MAX_RADIANCE), (rad.y >= 0.0) && (rad.y <= 1e6));
    let b = select(0.0, clamp(rad.z, 0.0, RC_MAX_RADIANCE), (rad.z >= 0.0) && (rad.z <= 1e6));
    return vec3f(r, g, b);
}

fn rc_query(p: vec3f, n: vec3f, cam: vec3f) -> RcQuery {
    if (((rc_buf.flags & RC_FLAG_ENABLED) == 0u) || (rc_buf.table_mask == 0u)) {
        return RcQuery(vec3f(0.0), 0.0, false, 0u);
    }
    let min_cell = bitcast<f32>(rc_buf.min_cell_bits);
    let lod_scale = bitcast<f32>(rc_buf.lod_scale_bits);
    let key = rc_make_key(p, n, cam, min_cell, lod_scale);
    let bucket_base = (key.bucket_hash & rc_buf.table_mask) * RC_BUCKET_WAYS;
    let frame_now = max(rc_buf.frame, 1u);
    for (var w: u32 = 0u; w < RC_BUCKET_WAYS; w = w + 1u) {
        let slot = bucket_base + w;
        let lo = atomicLoad(&rc_buf.cells[slot].key_lo);
        if (lo == key.key_lo) {
            let hi = atomicLoad(&rc_buf.cells[slot].key_hi);
            if (hi == key.key_hi) {
                atomicMax(&rc_buf.cells[slot].last_frame, frame_now);
                let rg = unpack2x16float(rc_buf.cells[slot].rad_rg);
                let bh = unpack2x16float(rc_buf.cells[slot].rad_bh);
                if (bh.y > 0.0) {
                    if ((rc_buf.flags & RC_FLAG_TRACK_STATS) != 0u) {
                        atomicAdd(&rc_buf.stat_hits, 1u);
                    }
                    return RcQuery(max(vec3f(rg.x, rg.y, bh.x), vec3f(0.0)), bh.y, true, slot);
                }
                let an = atomicLoad(&rc_buf.cells[slot].accum_n);
                if (an > 0u) {
                    let inv = 1.0 / (f32(an) * RC_FIXED_SCALE);
                    let fresh = vec3f(
                        f32(atomicLoad(&rc_buf.cells[slot].accum_r)),
                        f32(atomicLoad(&rc_buf.cells[slot].accum_g)),
                        f32(atomicLoad(&rc_buf.cells[slot].accum_b)),
                    ) * inv;
                    if ((rc_buf.flags & RC_FLAG_TRACK_STATS) != 0u) {
                        atomicAdd(&rc_buf.stat_hits, 1u);
                    }
                    return RcQuery(clamp(fresh, vec3f(0.0), vec3f(RC_MAX_RADIANCE)), 0.5, true, slot);
                }
            }
        }
    }
    if ((rc_buf.flags & RC_FLAG_TRACK_STATS) != 0u) {
        atomicAdd(&rc_buf.stat_misses, 1u);
    }
    return RcQuery(vec3f(0.0), 0.0, false, 0u);
}

fn rc_accumulate_slot(slot: u32, rad_clean: vec3f, frame_now: u32) {
    let cur_n = atomicLoad(&rc_buf.cells[slot].accum_n);
    if (cur_n < RC_MAX_ACCUM_SAMPLES) {
        atomicAdd(&rc_buf.cells[slot].accum_r, u32(round(rad_clean.x * RC_FIXED_SCALE)));
        atomicAdd(&rc_buf.cells[slot].accum_g, u32(round(rad_clean.y * RC_FIXED_SCALE)));
        atomicAdd(&rc_buf.cells[slot].accum_b, u32(round(rad_clean.z * RC_FIXED_SCALE)));
        atomicAdd(&rc_buf.cells[slot].accum_n, 1u);
    }
    atomicMax(&rc_buf.cells[slot].last_frame, frame_now);
}

fn rc_accumulate(p: vec3f, n: vec3f, cam: vec3f, rad: vec3f) -> bool {
    if (((rc_buf.flags & RC_FLAG_ENABLED) == 0u) || (rc_buf.table_mask == 0u)) {
        return false;
    }
    let clean = rc_sanitize_rgb(rad);
    let min_cell = bitcast<f32>(rc_buf.min_cell_bits);
    let lod_scale = bitcast<f32>(rc_buf.lod_scale_bits);
    let key = rc_make_key(p, n, cam, min_cell, lod_scale);
    let bucket_base = (key.bucket_hash & rc_buf.table_mask) * RC_BUCKET_WAYS;
    let frame_now = max(rc_buf.frame, 1u);
    var first_empty: u32 = RC_BUCKET_WAYS;
    for (var w: u32 = 0u; w < RC_BUCKET_WAYS; w = w + 1u) {
        let slot = bucket_base + w;
        let lo = atomicLoad(&rc_buf.cells[slot].key_lo);
        if (lo == key.key_lo) {
            let hi = atomicLoad(&rc_buf.cells[slot].key_hi);
            if (hi == key.key_hi) {
                rc_accumulate_slot(slot, clean, frame_now);
                return true;
            }
            if (hi == 0u) {
                let claim_hi = atomicCompareExchangeWeak(&rc_buf.cells[slot].key_hi, 0u, key.key_hi);
                if (claim_hi.exchanged || (claim_hi.old_value == key.key_hi)) {
                    rc_accumulate_slot(slot, clean, frame_now);
                    return true;
                }
            }
        } else if ((lo == 0u) && (first_empty == RC_BUCKET_WAYS)) {
            first_empty = w;
        }
    }
    for (var w: u32 = first_empty; w < RC_BUCKET_WAYS; w = w + 1u) {
        let slot = bucket_base + w;
        let claim = atomicCompareExchangeWeak(&rc_buf.cells[slot].key_lo, 0u, key.key_lo);
        if (claim.exchanged) {
            atomicStore(&rc_buf.cells[slot].key_hi, key.key_hi);
            atomicStore(&rc_buf.cells[slot].cell_info, (key.lod & 15u) | ((key.normal_id & 63u) << 4u));
            if ((rc_buf.flags & RC_FLAG_TRACK_STATS) != 0u) {
                atomicAdd(&rc_buf.stat_inserts, 1u);
            }
            rc_accumulate_slot(slot, clean, frame_now);
            return true;
        }
        if (claim.old_value == key.key_lo) {
            let claim_hi = atomicCompareExchangeWeak(&rc_buf.cells[slot].key_hi, 0u, key.key_hi);
            if (claim_hi.exchanged || (claim_hi.old_value == key.key_hi)) {
                rc_accumulate_slot(slot, clean, frame_now);
                return true;
            }
        }
    }
    return false;
}

fn rc_clear_cell(slot: u32) {
    atomicStore(&rc_buf.cells[slot].key_lo, 0u);
    atomicStore(&rc_buf.cells[slot].key_hi, 0u);
    atomicStore(&rc_buf.cells[slot].accum_r, 0u);
    atomicStore(&rc_buf.cells[slot].accum_g, 0u);
    atomicStore(&rc_buf.cells[slot].accum_b, 0u);
    atomicStore(&rc_buf.cells[slot].accum_n, 0u);
    rc_buf.cells[slot].rad_rg = 0u;
    rc_buf.cells[slot].rad_bh = 0u;
    atomicStore(&rc_buf.cells[slot].last_frame, 0u);
    atomicStore(&rc_buf.cells[slot].cell_info, 0u);
}

var<workgroup> rc_wg_occ: array<u32, 64>;
var<workgroup> rc_wg_lf: array<u32, 64>;
var<workgroup> rc_wg_key: array<u32, 64>;

@compute @workgroup_size(64)
fn rc_clear(@builtin(global_invocation_id) gid: vec3u) {
    let total = (rc_buf.table_mask + 1u) * RC_BUCKET_WAYS;
    if (gid.x == 0u) {
        atomicStore(&rc_buf.stat_active, 0u);
        atomicStore(&rc_buf.stat_evicted, 0u);
        atomicStore(&rc_buf.stat_hits, 0u);
        atomicStore(&rc_buf.stat_misses, 0u);
        atomicStore(&rc_buf.stat_inserts, 0u);
    }
    if (gid.x < total) {
        rc_clear_cell(gid.x);
    }
}

@compute @workgroup_size(64)
fn rc_resolve_and_evict(
    @builtin(global_invocation_id) gid: vec3u,
    @builtin(local_invocation_index) local_idx: u32,
) {
    let total = (rc_buf.table_mask + 1u) * RC_BUCKET_WAYS;
    let slot = gid.x;
    let frame_now = max(rc_buf.frame, 1u);
    let max_age = max(rc_buf.evict_frames, 1u);
    let base_alpha = clamp(bitcast<f32>(rc_buf.ema_alpha_bits), 0.05, 1.0);
    let fast_dyn = (rc_buf.flags & RC_FLAG_FAST_DYNAMIC) != 0u;
    var occ: u32 = 0u;
    var lf_val: u32 = 0xffffffffu;
    var key_val: u32 = 0xffffffffu;

    if (slot < total) {
        let lo = atomicLoad(&rc_buf.cells[slot].key_lo);
        if (lo != 0u) {
            let n_samples = atomicLoad(&rc_buf.cells[slot].accum_n);
            if (n_samples > 0u) {
                let inv = 1.0 / (f32(n_samples) * RC_FIXED_SCALE);
                let fresh = clamp(
                    vec3f(
                        f32(atomicLoad(&rc_buf.cells[slot].accum_r)),
                        f32(atomicLoad(&rc_buf.cells[slot].accum_g)),
                        f32(atomicLoad(&rc_buf.cells[slot].accum_b)),
                    ) * inv,
                    vec3f(0.0),
                    vec3f(RC_MAX_RADIANCE),
                );
                let prev_rg = unpack2x16float(rc_buf.cells[slot].rad_rg);
                let prev_bh = unpack2x16float(rc_buf.cells[slot].rad_bh);
                let prev = max(vec3f(prev_rg.x, prev_rg.y, prev_bh.x), vec3f(0.0));
                let prev_h = max(prev_bh.y, 0.0);
                let next_h = min(prev_h + 1.0, 64.0);
                var alpha = max(base_alpha, 1.0 / next_h);
                if (fast_dyn && (prev_h > 0.5)) {
                    let l_prev = dot(prev, vec3f(0.2126, 0.7152, 0.0722));
                    let l_fresh = dot(fresh, vec3f(0.2126, 0.7152, 0.0722));
                    let rel_luma = abs(l_fresh - l_prev) / max(max(l_prev, l_fresh), 0.05);
                    let rel_chroma = length(fresh - prev) / max(max(length(prev), length(fresh)), 0.05);
                    let change = max(rel_luma, rel_chroma);
                    if (change > 0.05) {
                        let boost = 0.45 + (0.40 * smoothstep(0.05, 0.55, change));
                        alpha = max(alpha, clamp(boost, base_alpha, 0.85));
                    }
                }
                let blended = select(fresh, mix(prev, fresh, alpha), prev_h > 0.5);
                rc_buf.cells[slot].rad_rg = pack2x16float(blended.xy);
                rc_buf.cells[slot].rad_bh = pack2x16float(vec2f(blended.z, next_h));
                atomicStore(&rc_buf.cells[slot].accum_r, 0u);
                atomicStore(&rc_buf.cells[slot].accum_g, 0u);
                atomicStore(&rc_buf.cells[slot].accum_b, 0u);
                atomicStore(&rc_buf.cells[slot].accum_n, 0u);
                atomicMax(&rc_buf.cells[slot].last_frame, frame_now);
            }
            let lf = atomicLoad(&rc_buf.cells[slot].last_frame);
            let age = select(0u, frame_now - lf, frame_now >= lf);
            if (age > max_age) {
                rc_clear_cell(slot);
                atomicAdd(&rc_buf.stat_evicted, 1u);
            } else {
                occ = 1u;
                lf_val = lf;
                key_val = lo;
            }
        }
    }

    rc_wg_occ[local_idx] = occ;
    rc_wg_lf[local_idx] = lf_val;
    rc_wg_key[local_idx] = key_val;
    workgroupBarrier();

    if (((local_idx & 15u) == 0u) && (slot < total)) {
        var occ_sum: u32 = 0u;
        var lru_way: u32 = RC_BUCKET_WAYS;
        var lru_frame: u32 = 0xffffffffu;
        var lru_key: u32 = 0xffffffffu;
        for (var w: u32 = 0u; w < RC_BUCKET_WAYS; w = w + 1u) {
            let lane = local_idx + w;
            let o = rc_wg_occ[lane];
            occ_sum = occ_sum + o;
            if (o != 0u) {
                let lf_w = rc_wg_lf[lane];
                let k_w = rc_wg_key[lane];
                if ((lf_w < lru_frame) || ((lf_w == lru_frame) && (k_w < lru_key))) {
                    lru_frame = lf_w;
                    lru_key = k_w;
                    lru_way = w;
                }
            }
        }
        if ((occ_sum >= 15u) && (lru_way < RC_BUCKET_WAYS)) {
            rc_clear_cell(slot + lru_way);
            occ_sum = occ_sum - 1u;
            atomicAdd(&rc_buf.stat_evicted, 1u);
        }
        if (occ_sum > 0u) {
            atomicAdd(&rc_buf.stat_active, occ_sum);
        }
    }
}

@compute @workgroup_size(64)
fn rc_batch_inject(@builtin(global_invocation_id) gid: vec3u) {
    if (gid.x >= arrayLength(&rc_ops)) {
        return;
    }
    let op = rc_ops[gid.x];
    let ok = rc_accumulate(
        vec3f(op.pos_x, op.pos_y, op.pos_z),
        vec3f(op.norm_x, op.norm_y, op.norm_z),
        vec3f(op.cam_x, op.cam_y, op.cam_z),
        vec3f(op.rad_r, op.rad_g, op.rad_b),
    );
    rc_out[gid.x] = vec4f(select(0.0, 1.0, ok), 0.0, 0.0, 0.0);
}

@compute @workgroup_size(64)
fn rc_batch_query(@builtin(global_invocation_id) gid: vec3u) {
    if (gid.x >= arrayLength(&rc_ops)) {
        return;
    }
    let op = rc_ops[gid.x];
    let q = rc_query(
        vec3f(op.pos_x, op.pos_y, op.pos_z),
        vec3f(op.norm_x, op.norm_y, op.norm_z),
        vec3f(op.cam_x, op.cam_y, op.cam_z),
    );
    rc_out[gid.x] = vec4f(q.rgb, select(0.0, max(q.history, 0.25), q.valid));
}
