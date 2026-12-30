#include "device.hpp"
#include <cmath>
#include <limits>
using namespace pe;

namespace {

constexpr U kTreeAllowUpdate = 1u;
constexpr U kBlasMagic = 0x53414c42u; // 'BLAS'
constexpr U kTlasMagic = 0x53414c54u; // 'TLAS'
constexpr U kTlasBvhMagic = 0x54425648u; // 'TBVH' (embedded GPU-traversable TLAS+BLAS BVH2 payload)
constexpr Q kTlasPayloadCapBytes = 16u * 1024u * 1024u;

// High flag bits embedded in bvh[1] and tlas[1] (preserving low bits 0..15 for TREE_* flags).
constexpr U kFlagHwrtActive = 1u << 16;
constexpr U kFlagHwrtBackendShift = 20u;
constexpr U kRayFlagAnyHit = 1u;
constexpr U kRayFlagCullBack = 2u;
constexpr U kRayFlagForcePortable = 4u;

// Maximum triangles persisted into GPU bvhBuffer BVH2/tri mirror (keeps huge meshes compact while
// native Metal/DXR/Vulkan holds 100% of triangles on GPU).
constexpr U kMaxStructuredBvhTris = 262144u;

// Copy-only compute helper when a vertex/index buffer has Storage usage without CopySrc.
static const char *kCopyWordsWgsl = R"(
struct CopyParams { first_word: u32, word_count: u32, pad0: u32, pad1: u32 };
@group(0) @binding(0) var<uniform> p: CopyParams;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;
@compute @workgroup_size(64)
fn copy_words(@builtin(global_invocation_id) gid: vec3u) {
    if (gid.x < p.word_count) {
        dst[gid.x] = src[p.first_word + gid.x];
    }
}
)";

// Fallback compute shaders used only when recording deferred worker command lists (`j.recording == true`).
static const char *kBlasAabbWgsl = R"(
struct BlasParams {
    first_vertex: u32,
    vertex_count: u32,
    stride_words: u32,
    part_index: u32,
    build_count: u32,
    refit_count: u32,
    reset_global: u32,
    opaque: u32,
};
@group(0) @binding(0) var<uniform> params: BlasParams;
@group(0) @binding(1) var<storage, read> verts: array<u32>;
@group(0) @binding(2) var<storage, read_write> bvh: array<u32>;

var<workgroup> smin: array<vec3f, 64>;
var<workgroup> smax: array<vec3f, 64>;

@compute @workgroup_size(64)
fn compute_aabb(@builtin(local_invocation_id) lid: vec3u) {
    let tid = lid.x;
    var lo = vec3f(1e30, 1e30, 1e30);
    var hi = vec3f(-1e30, -1e30, -1e30);
    var i = tid;
    while (i < params.vertex_count) {
        let base = (params.first_vertex + i) * params.stride_words;
        let x = bitcast<f32>(verts[base + 0u]);
        let y = bitcast<f32>(verts[base + 1u]);
        let z = bitcast<f32>(verts[base + 2u]);
        let p = vec3f(x, y, z);
        lo = min(lo, p);
        hi = max(hi, p);
        i = i + 64u;
    }
    smin[tid] = lo;
    smax[tid] = hi;
    workgroupBarrier();

    var step = 32u;
    while (step > 0u) {
        if (tid < step) {
            smin[tid] = min(smin[tid], smin[tid + step]);
            smax[tid] = max(smax[tid], smax[tid + step]);
        }
        workgroupBarrier();
        step = step >> 1u;
    }

    if (tid == 0u) {
        let pmin = select(vec3f(0.0), smin[0], params.vertex_count > 0u);
        let pmax = select(vec3f(0.0), smax[0], params.vertex_count > 0u);
        let off = 16u + params.part_index * 8u;
        bvh[off + 0u] = bitcast<u32>(pmin.x);
        bvh[off + 1u] = bitcast<u32>(pmin.y);
        bvh[off + 2u] = bitcast<u32>(pmin.z);
        bvh[off + 3u] = params.vertex_count;
        bvh[off + 4u] = bitcast<u32>(pmax.x);
        bvh[off + 5u] = bitcast<u32>(pmax.y);
        bvh[off + 6u] = bitcast<u32>(pmax.z);
        bvh[off + 7u] = params.opaque;

        bvh[3u] = params.build_count;
        bvh[4u] = params.refit_count;
        if (params.reset_global != 0u) {
            bvh[8u]  = bitcast<u32>(pmin.x);
            bvh[9u]  = bitcast<u32>(pmin.y);
            bvh[10u] = bitcast<u32>(pmin.z);
            bvh[12u] = bitcast<u32>(pmax.x);
            bvh[13u] = bitcast<u32>(pmax.y);
            bvh[14u] = bitcast<u32>(pmax.z);
        } else {
            let cur_min = vec3f(bitcast<f32>(bvh[8u]), bitcast<f32>(bvh[9u]), bitcast<f32>(bvh[10u]));
            let cur_max = vec3f(bitcast<f32>(bvh[12u]), bitcast<f32>(bvh[13u]), bitcast<f32>(bvh[14u]));
            let gmin = min(cur_min, pmin);
            let gmax = max(cur_max, pmax);
            bvh[8u]  = bitcast<u32>(gmin.x);
            bvh[9u]  = bitcast<u32>(gmin.y);
            bvh[10u] = bitcast<u32>(gmin.z);
            bvh[12u] = bitcast<u32>(gmax.x);
            bvh[13u] = bitcast<u32>(gmax.y);
            bvh[14u] = bitcast<u32>(gmax.z);
        }
    }
}
)";

static const char *kTlasFoldWgsl = R"(
struct FoldParams {
    blas_id: u32,
    active_instances: u32,
    reset_world: u32,
    pad: u32,
};
@group(0) @binding(0) var<uniform> params: FoldParams;
@group(0) @binding(1) var<storage, read> blas_bvh: array<u32>;
@group(0) @binding(2) var<storage, read_write> tlas_buf: array<u32>;

@compute @workgroup_size(1)
fn fold_tlas() {
    let bmin = vec3f(bitcast<f32>(blas_bvh[8u]), bitcast<f32>(blas_bvh[9u]), bitcast<f32>(blas_bvh[10u]));
    let bmax = vec3f(bitcast<f32>(blas_bvh[12u]), bitcast<f32>(blas_bvh[13u]), bitcast<f32>(blas_bvh[14u]));
    var wmin = select(
        vec3f(bitcast<f32>(tlas_buf[8u]), bitcast<f32>(tlas_buf[9u]), bitcast<f32>(tlas_buf[10u])),
        vec3f(1e30, 1e30, 1e30),
        params.reset_world != 0u
    );
    var wmax = select(
        vec3f(bitcast<f32>(tlas_buf[12u]), bitcast<f32>(tlas_buf[13u]), bitcast<f32>(tlas_buf[14u])),
        vec3f(-1e30, -1e30, -1e30),
        params.reset_world != 0u
    );
    for (var i = 0u; i < params.active_instances; i = i + 1u) {
        let base = 16u + i * 16u;
        let inst_blas = tlas_buf[base + 12u];
        if (inst_blas != params.blas_id) { continue; }
        let r0 = vec4f(bitcast<f32>(tlas_buf[base + 0u]), bitcast<f32>(tlas_buf[base + 1u]),
                       bitcast<f32>(tlas_buf[base + 2u]), bitcast<f32>(tlas_buf[base + 3u]));
        let r1 = vec4f(bitcast<f32>(tlas_buf[base + 4u]), bitcast<f32>(tlas_buf[base + 5u]),
                       bitcast<f32>(tlas_buf[base + 6u]), bitcast<f32>(tlas_buf[base + 7u]));
        let r2 = vec4f(bitcast<f32>(tlas_buf[base + 8u]), bitcast<f32>(tlas_buf[base + 9u]),
                       bitcast<f32>(tlas_buf[base + 10u]), bitcast<f32>(tlas_buf[base + 11u]));
        for (var c = 0u; c < 8u; c = c + 1u) {
            let p = vec4f(
                select(bmin.x, bmax.x, (c & 1u) != 0u),
                select(bmin.y, bmax.y, (c & 2u) != 0u),
                select(bmin.z, bmax.z, (c & 4u) != 0u),
                1.0
            );
            let wp = vec3f(dot(r0, p), dot(r1, p), dot(r2, p));
            wmin = min(wmin, wp);
            wmax = max(wmax, wp);
        }
    }
    tlas_buf[8u]  = bitcast<u32>(wmin.x);
    tlas_buf[9u]  = bitcast<u32>(wmin.y);
    tlas_buf[10u] = bitcast<u32>(wmin.z);
    tlas_buf[12u] = bitcast<u32>(wmax.x);
    tlas_buf[13u] = bitcast<u32>(wmax.y);
    tlas_buf[14u] = bitcast<u32>(wmax.z);
}
)";

inline U f32Bits(float f) {
    U bits = 0u;
    std::memcpy(&bits, &f, sizeof(U));
    return bits;
}

inline float f16ToF32(uint16_t h) {
    const U sign = U(h >> 15) << 31;
    const U exp = (h >> 10) & 0x1fu;
    const U frac = h & 0x3ffu;
    U bits = 0;
    if (exp == 0u) {
        if (frac == 0u) {
            bits = sign;
        } else {
            float v = std::ldexp(float(frac), -24);
            return sign ? -v : v;
        }
    } else if (exp == 31u) {
        bits = sign | 0x7f800000u | (frac << 13);
    } else {
        bits = sign | ((exp + 112u) << 23) | (frac << 13);
    }
    float out = 0.0f;
    std::memcpy(&out, &bits, sizeof(float));
    return out;
}

inline void decodeVertexPos(const uint8_t *base, U fmtCode, float out[3]) {
    if (fmtCode == 13u) {
        uint16_t h[3]{};
        std::memcpy(h, base, 6u);
        out[0] = f16ToF32(h[0]);
        out[1] = f16ToF32(h[1]);
        out[2] = f16ToF32(h[2]);
    } else if (fmtCode == 15u) {
        std::memcpy(out, base, 8u);
        out[2] = 0.0f;
    } else {
        std::memcpy(out, base, 12u);
    }
}

bool ensureCopyPipeline(Context &c) {
    if (!c.rtCopyBufPipe) {
        ShaderSourceWGSL src{};
        src.code = kCopyWordsWgsl;
        ShaderModuleDescriptor smd{};
        smd.nextInChain = &src;
        smd.label = "pe_rt_copy_words";
        auto sm = c.device.CreateShaderModule(&smd);
        ComputePipelineDescriptor cpd{};
        cpd.label = "pe_rt_copy_words";
        cpd.compute.module = sm;
        cpd.compute.entryPoint = "copy_words";
        c.rtCopyBufPipe = c.device.CreateComputePipeline(&cpd);
        if (!c.rtCopyBufPipe)
            return false;
    }
    return true;
}

bool ensureFallbackPipelines(Context &c) {
    if (!c.rtBlasAabbPipe) {
        ShaderSourceWGSL src{};
        src.code = kBlasAabbWgsl;
        ShaderModuleDescriptor smd{};
        smd.nextInChain = &src;
        smd.label = "pe_rt_blas_aabb";
        auto sm = c.device.CreateShaderModule(&smd);
        ComputePipelineDescriptor cpd{};
        cpd.label = "pe_rt_blas_aabb";
        cpd.compute.module = sm;
        cpd.compute.entryPoint = "compute_aabb";
        c.rtBlasAabbPipe = c.device.CreateComputePipeline(&cpd);
        if (!c.rtBlasAabbPipe)
            return false;
    }
    if (!c.rtTlasFoldPipe) {
        ShaderSourceWGSL src{};
        src.code = kTlasFoldWgsl;
        ShaderModuleDescriptor smd{};
        smd.nextInChain = &src;
        smd.label = "pe_rt_tlas_fold";
        auto sm = c.device.CreateShaderModule(&smd);
        ComputePipelineDescriptor cpd{};
        cpd.label = "pe_rt_tlas_fold";
        cpd.compute.module = sm;
        cpd.compute.entryPoint = "fold_tlas";
        c.rtTlasFoldPipe = c.device.CreateComputePipeline(&cpd);
        if (!c.rtTlasFoldPipe)
            return false;
    }
    return true;
}

U vertexFormatMinBytes(U fmtCode) {
    // ATTR_FLOAT32X3 = 16 -> 12 bytes, ATTR_FLOAT32X4 = 17 -> 16 bytes, ATTR_FLOAT16X4 = 13 -> 8 bytes
    if (fmtCode == 16u)
        return 12u;
    if (fmtCode == 17u)
        return 16u;
    if (fmtCode == 13u)
        return 8u;
    if (fmtCode == 15u)
        return 8u;
    return 12u;
}

// ---------------------------------------------------------------------------
// Real Triangle BVH2 Builder & Exact Möller–Trumbore Ray-Triangle Intersector
// ---------------------------------------------------------------------------
void computeTriBounds(const RtTriangle &t, float lo[3], float hi[3]) {
    for (int a = 0; a < 3; ++a) {
        lo[a] = std::min({t.v0[a], t.v1[a], t.v2[a]});
        hi[a] = std::max({t.v0[a], t.v1[a], t.v2[a]});
    }
}

void buildBvh2Recursive(std::vector<RtBvhNode> &nodes, std::vector<RtTriangle> &tris, U nodeIdx, U first,
                        U count, U depth) {
    float lo[3] = {1e30f, 1e30f, 1e30f};
    float hi[3] = {-1e30f, -1e30f, -1e30f};
    float clo[3] = {1e30f, 1e30f, 1e30f};
    float chi[3] = {-1e30f, -1e30f, -1e30f};
    for (U i = 0; i < count; ++i) {
        float tlo[3], thi[3];
        computeTriBounds(tris[first + i], tlo, thi);
        for (int a = 0; a < 3; ++a) {
            lo[a] = std::min(lo[a], tlo[a]);
            hi[a] = std::max(hi[a], thi[a]);
            const float c = 0.5f * (tlo[a] + thi[a]);
            clo[a] = std::min(clo[a], c);
            chi[a] = std::max(chi[a], c);
        }
    }
    auto &node = nodes[nodeIdx];
    node.minX = lo[0];
    node.minY = lo[1];
    node.minZ = lo[2];
    node.maxX = hi[0];
    node.maxY = hi[1];
    node.maxZ = hi[2];

    if (count <= 4u || depth >= 32u) {
        node.leftFirst = first;
        node.triCount = count;
        return;
    }

    int axis = 0;
    float ext = chi[0] - clo[0];
    if (chi[1] - clo[1] > ext) {
        axis = 1;
        ext = chi[1] - clo[1];
    }
    if (chi[2] - clo[2] > ext) {
        axis = 2;
        ext = chi[2] - clo[2];
    }
    if (ext < 1e-7f) {
        node.leftFirst = first;
        node.triCount = count;
        return;
    }

    const float split = 0.5f * (clo[axis] + chi[axis]);
    auto midIt = std::partition(tris.begin() + ptrdiff_t(first), tris.begin() + ptrdiff_t(first + count),
                                [axis, split](const RtTriangle &t) {
                                    const float c = (t.v0[axis] + t.v1[axis] + t.v2[axis]) * (1.0f / 3.0f);
                                    return c < split;
                                });
    U leftCount = U(midIt - (tris.begin() + ptrdiff_t(first)));
    if (leftCount == 0u || leftCount == count)
        leftCount = count / 2u;

    const U leftIdx = U(nodes.size());
    nodes.emplace_back();
    nodes.emplace_back();
    nodes[nodeIdx].leftFirst = leftIdx;
    nodes[nodeIdx].triCount = 0u;
    buildBvh2Recursive(nodes, tris, leftIdx, first, leftCount, depth + 1u);
    buildBvh2Recursive(nodes, tris, leftIdx + 1u, first + leftCount, count - leftCount, depth + 1u);
}

void buildTriangleBvh2(BlasResource &blas) {
    blas.bvhNodes.clear();
    if (blas.triangles.empty()) {
        RtBvhNode empty{};
        empty.minX = blas.aabbMin[0];
        empty.minY = blas.aabbMin[1];
        empty.minZ = blas.aabbMin[2];
        empty.maxX = blas.aabbMax[0];
        empty.maxY = blas.aabbMax[1];
        empty.maxZ = blas.aabbMax[2];
        blas.bvhNodes.push_back(empty);
        return;
    }
    blas.bvhNodes.reserve(blas.triangles.size() * 2u);
    blas.bvhNodes.emplace_back();
    buildBvh2Recursive(blas.bvhNodes, blas.triangles, 0u, 0u, U(blas.triangles.size()), 0u);
}

bool invertAffine3x4(const float m[12], float inv[12]) {
    const float a00 = m[0], a01 = m[1], a02 = m[2], tx = m[3];
    const float a10 = m[4], a11 = m[5], a12 = m[6], ty = m[7];
    const float a20 = m[8], a21 = m[9], a22 = m[10], tz = m[11];

    const float c00 = a11 * a22 - a12 * a21;
    const float c01 = -(a10 * a22 - a12 * a20);
    const float c02 = a10 * a21 - a11 * a20;
    const float det = a00 * c00 + a01 * c01 + a02 * c02;
    if (std::fabs(det) < 1e-18f)
        return false;
    const float id = 1.0f / det;

    inv[0] = c00 * id;
    inv[1] = -(a01 * a22 - a02 * a21) * id;
    inv[2] = (a01 * a12 - a02 * a11) * id;

    inv[4] = c01 * id;
    inv[5] = (a00 * a22 - a02 * a20) * id;
    inv[6] = -(a00 * a12 - a02 * a10) * id;

    inv[8] = c02 * id;
    inv[9] = -(a00 * a21 - a01 * a20) * id;
    inv[10] = (a00 * a11 - a01 * a10) * id;

    inv[3] = -(inv[0] * tx + inv[1] * ty + inv[2] * tz);
    inv[7] = -(inv[4] * tx + inv[5] * ty + inv[6] * tz);
    inv[11] = -(inv[8] * tx + inv[9] * ty + inv[10] * tz);
    return true;
}

inline bool slabIntersect(const RtBvhNode &n, const float o[3], const float invD[3], float tmin, float tmax,
                          float &outNear) {
    float t0x = (n.minX - o[0]) * invD[0];
    float t1x = (n.maxX - o[0]) * invD[0];
    float lo = std::min(t0x, t1x);
    float hi = std::max(t0x, t1x);

    float t0y = (n.minY - o[1]) * invD[1];
    float t1y = (n.maxY - o[1]) * invD[1];
    lo = std::max(lo, std::min(t0y, t1y));
    hi = std::min(hi, std::max(t0y, t1y));

    float t0z = (n.minZ - o[2]) * invD[2];
    float t1z = (n.maxZ - o[2]) * invD[2];
    lo = std::max(lo, std::min(t0z, t1z));
    hi = std::min(hi, std::max(t0z, t1z));

    const float nearT = std::max(lo, tmin);
    const float farT = std::min(hi, tmax);
    outNear = nearT;
    return nearT <= farT * 1.0000004f;
}

inline bool mollerTrumbore(const RtTriangle &tri, const float o[3], const float d[3], float tmin, float bestT,
                           bool cullBack, float &outT, float &outU, float &outV, bool &outFront) {
    const float e1[3] = {tri.v1[0] - tri.v0[0], tri.v1[1] - tri.v0[1], tri.v1[2] - tri.v0[2]};
    const float e2[3] = {tri.v2[0] - tri.v0[0], tri.v2[1] - tri.v0[1], tri.v2[2] - tri.v0[2]};
    const float pvec[3] = {d[1] * e2[2] - d[2] * e2[1], d[2] * e2[0] - d[0] * e2[2],
                           d[0] * e2[1] - d[1] * e2[0]};
    const float det = e1[0] * pvec[0] + e1[1] * pvec[1] + e1[2] * pvec[2];
    if (std::fabs(det) < 1e-20f)
        return false;
    const bool front = det > 0.0f;
    if (cullBack && !front)
        return false;
    const float invDet = 1.0f / det;
    const float tvec[3] = {o[0] - tri.v0[0], o[1] - tri.v0[1], o[2] - tri.v0[2]};
    const float u = (tvec[0] * pvec[0] + tvec[1] * pvec[1] + tvec[2] * pvec[2]) * invDet;
    if (u < 0.0f || u > 1.0f)
        return false;
    const float qvec[3] = {tvec[1] * e1[2] - tvec[2] * e1[1], tvec[2] * e1[0] - tvec[0] * e1[2],
                           tvec[0] * e1[1] - tvec[1] * e1[0]};
    const float v = (d[0] * qvec[0] + d[1] * qvec[1] + d[2] * qvec[2]) * invDet;
    if (v < 0.0f || (u + v) > 1.0f)
        return false;
    const float t = (e2[0] * qvec[0] + e2[1] * qvec[1] + e2[2] * qvec[2]) * invDet;
    if (t < tmin || t >= bestT)
        return false;
    outT = t;
    outU = u;
    outV = v;
    outFront = front;
    return true;
}

void tracePortableBvh2(Context &c, const TlasResource &tlas, const RtRayInput *rays, RtRayHit *hits,
                       U rayCount) {
    for (U ri = 0; ri < rayCount; ++ri) {
        const auto &ray = rays[ri];
        RtRayHit best{};
        best.t = ray.tmax;
        best.hit = 0u;
        best.instanceIndex = 0xffffffffu;
        best.primitiveIndex = 0xffffffffu;
        best.geometryIndex = 0xffffffffu;
        best.backend = 0u; // Portable Triangle BVH2

        const bool anyHit = (ray.flags & kRayFlagAnyHit) != 0u;
        const bool cullBack = (ray.flags & kRayFlagCullBack) != 0u;

        for (U instIdx = 0; instIdx < tlas.activeInstances; ++instIdx) {
            const auto &slot = tlas.slots[instIdx];
            if (!slot.valid || (slot.mask & ray.mask) == 0u)
                continue;
            auto *bp = c.getRef<std::shared_ptr<BlasResource>>(slot.blasId);
            if (!bp || !*bp || (*bp)->bvhNodes.empty() || (*bp)->triangles.empty())
                continue;
            const auto &blas = **bp;

            float invM[12];
            if (!invertAffine3x4(slot.rows, invM))
                continue;
            const float lo[3] = {
                invM[0] * ray.ox + invM[1] * ray.oy + invM[2] * ray.oz + invM[3],
                invM[4] * ray.ox + invM[5] * ray.oy + invM[6] * ray.oz + invM[7],
                invM[8] * ray.ox + invM[9] * ray.oy + invM[10] * ray.oz + invM[11],
            };
            const float ld[3] = {
                invM[0] * ray.dx + invM[1] * ray.dy + invM[2] * ray.dz,
                invM[4] * ray.dx + invM[5] * ray.dy + invM[6] * ray.dz,
                invM[8] * ray.dx + invM[9] * ray.dy + invM[10] * ray.dz,
            };
            const float invLd[3] = {
                std::fabs(ld[0]) > 1e-20f ? (1.0f / ld[0]) : 1e20f,
                std::fabs(ld[1]) > 1e-20f ? (1.0f / ld[1]) : 1e20f,
                std::fabs(ld[2]) > 1e-20f ? (1.0f / ld[2]) : 1e20f,
            };

            U stack[64];
            U top = 0u;
            float rootNear = 0.0f;
            if (!slabIntersect(blas.bvhNodes[0], lo, invLd, ray.tmin, best.t, rootNear))
                continue;
            stack[top++] = 0u;

            bool stopRay = false;
            while (top > 0u && !stopRay) {
                const RtBvhNode &node = blas.bvhNodes[stack[--top]];
                if (node.triCount > 0u) {
                    for (U k = 0; k < node.triCount; ++k) {
                        const RtTriangle &tri = blas.triangles[node.leftFirst + k];
                        float ht = 0.f, hu = 0.f, hv = 0.f;
                        bool front = true;
                        if (mollerTrumbore(tri, lo, ld, ray.tmin, best.t, cullBack, ht, hu, hv, front)) {
                            best.t = ht;
                            best.u = hu;
                            best.v = hv;
                            best.hit = 1u;
                            best.instanceIndex = instIdx;
                            best.instanceCustom = slot.custom;
                            best.primitiveIndex = tri.primitiveIndex;
                            best.geometryIndex = tri.partIndex;
                            best.frontFacing = front ? 1u : 0u;
                            if (anyHit) {
                                stopRay = true;
                                break;
                            }
                        }
                    }
                } else {
                    const U left = node.leftFirst;
                    const U right = left + 1u;
                    float nearL = 0.f, nearR = 0.f;
                    const bool hitL = slabIntersect(blas.bvhNodes[left], lo, invLd, ray.tmin, best.t, nearL);
                    const bool hitR = slabIntersect(blas.bvhNodes[right], lo, invLd, ray.tmin, best.t, nearR);
                    if (hitL && hitR) {
                        if (nearL < nearR) {
                            if (top + 2u <= 64u) {
                                stack[top++] = right;
                                stack[top++] = left;
                            }
                        } else {
                            if (top + 2u <= 64u) {
                                stack[top++] = left;
                                stack[top++] = right;
                            }
                        }
                    } else if (hitL && top < 64u) {
                        stack[top++] = left;
                    } else if (hitR && top < 64u) {
                        stack[top++] = right;
                    }
                }
            }
            if (stopRay)
                break;
        }
        hits[ri] = best;
    }
}

// Helper: copy live GPU vertex & index ranges into host memory strictly after any prior passes in `j`.
struct ReadbackSlice {
    Q vStagingOff = 0;
    Q vBytes = 0;
    Q iStagingOff = 0;
    Q iBytes = 0;
};

bool readLiveBlasGeometry(Job &j, const BlasResource &blas, const std::vector<Job::BlasPartBuild> &parts,
                          const std::vector<Buffer> &vbufs, const std::vector<Buffer> &ibufs,
                          Bytes &outRaw, std::vector<ReadbackSlice> &outSlices) {
    auto &c = j.c;
    outSlices.resize(parts.size());
    Q totalBytes = 0;
    for (size_t i = 0; i < parts.size(); ++i) {
        const auto &desc = blas.parts[i];
        const auto &bp = parts[i];
        outSlices[i].vStagingOff = totalBytes;
        outSlices[i].vBytes = Q(desc.vertices) * Q(bp.stride);
        totalBytes += (outSlices[i].vBytes + 3u) & ~Q(3u);
        if (ibufs[i] && desc.indices > 0u) {
            outSlices[i].iStagingOff = totalBytes;
            outSlices[i].iBytes = Q(desc.indices) * 4u;
            totalBytes += outSlices[i].iBytes;
        }
    }
    if (totalBytes == 0u) {
        outRaw.clear();
        return true;
    }

    BufferDescriptor sd{};
    sd.label = "pe_rt_geom_readback";
    sd.size = totalBytes;
    sd.usage = BufferUsage::CopyDst | BufferUsage::MapRead;
    auto staging = c.device.CreateBuffer(&sd);
    if (!staging)
        return false;

    auto &enc = j.commands();
    auto copyFromBuf = [&](const Buffer &src, Q byteOff, Q byteLen, Q dstOff) -> bool {
        if (byteLen == 0u)
            return true;
        if ((src.GetUsage() & BufferUsage::CopySrc) != BufferUsage::None) {
            enc.CopyBufferToBuffer(src, byteOff, staging, dstOff, byteLen);
            return true;
        }
        if ((src.GetUsage() & BufferUsage::Storage) != BufferUsage::None && ensureCopyPipeline(c)) {
            BufferDescriptor td{};
            td.size = byteLen;
            td.usage = BufferUsage::Storage | BufferUsage::CopySrc;
            auto tmp = c.device.CreateBuffer(&td);
            U cw[4] = {U(byteOff / 4u), U(byteLen / 4u), 0u, 0u};
            BufferDescriptor ubd{};
            ubd.size = sizeof(cw);
            ubd.usage = BufferUsage::Uniform | BufferUsage::CopyDst;
            auto ubuf = c.device.CreateBuffer(&ubd);
            c.queue.WriteBuffer(ubuf, 0, cw, sizeof(cw));

            BindGroupEntry e[3]{};
            e[0].binding = 0;
            e[0].buffer = ubuf;
            e[0].size = sizeof(cw);
            e[1].binding = 1;
            e[1].buffer = src;
            e[1].size = WGPU_WHOLE_SIZE;
            e[2].binding = 2;
            e[2].buffer = tmp;
            e[2].size = WGPU_WHOLE_SIZE;
            BindGroupDescriptor bgd{};
            bgd.layout = c.rtCopyBufPipe.GetBindGroupLayout(0);
            bgd.entryCount = 3;
            bgd.entries = e;
            auto bg = c.device.CreateBindGroup(&bgd);
            auto pass = enc.BeginComputePass();
            pass.SetPipeline(c.rtCopyBufPipe);
            pass.SetBindGroup(0, bg);
            pass.DispatchWorkgroups((cw[1] + 63u) / 64u, 1u, 1u);
            pass.End();
            enc.CopyBufferToBuffer(tmp, 0, staging, dstOff, byteLen);
            return true;
        }
        return false;
    };

    for (size_t i = 0; i < parts.size(); ++i) {
        const auto &bp = parts[i];
        const Q vOff = Q(bp.firstVertex) * Q(bp.stride);
        if (!copyFromBuf(vbufs[i], vOff, outSlices[i].vBytes, outSlices[i].vStagingOff))
            return false;
        if (ibufs[i] && outSlices[i].iBytes > 0u) {
            const Q iOff = Q(bp.firstIndex) * 4u;
            if (!copyFromBuf(ibufs[i], iOff, outSlices[i].iBytes, outSlices[i].iStagingOff))
                return false;
        }
    }

    // Flush all prior passes (including GPU skinning compute shaders) + staging copies now!
    j.finish();
    if (!j.batch.empty()) {
        c.queue.Submit(j.batch.size(), j.batch.data());
        j.batch.clear();
    }

    bool ok = false;
    auto f = staging.MapAsync(MapMode::Read, 0, totalBytes, CallbackMode::WaitAnyOnly,
                              [&](MapAsyncStatus st, StringView) { ok = (st == MapAsyncStatus::Success); });
    c.waitFuture(f);
    if (!ok)
        return false;
    const auto *mapped = static_cast<const uint8_t *>(staging.GetConstMappedRange(0, totalBytes));
    if (!mapped) {
        staging.Unmap();
        return false;
    }
    outRaw.assign(mapped, mapped + totalBytes);
    staging.Unmap();
    return true;
}

int executeBlasBuildOrRefit(Job &j, U blasId, const std::vector<Job::BlasPartBuild> &parts, bool refit) {
    auto &c = j.c;
    auto *blasPtr = c.getRef<std::shared_ptr<BlasResource>>(blasId);
    if (!blasPtr || !*blasPtr)
        return 1;
    auto &blas = **blasPtr;

    if (refit) {
        if (!blas.built)
            return j.fail("OP_REFIT_BLAS requires the BLAS to be built before refitting");
        if (!(blas.flags & kTreeAllowUpdate))
            return j.fail("OP_REFIT_BLAS requires TREE_ALLOW_UPDATE flag on create_blas");
    }
    if (parts.size() != blas.parts.size())
        return j.fail("BLAS build/refit part count does not match create_blas");

    // Validate all vertex and index buffer ranges before recording any GPU work.
    std::vector<Buffer> vbufs;
    std::vector<Buffer> ibufs;
    vbufs.reserve(parts.size());
    ibufs.reserve(parts.size());
    for (size_t i = 0; i < parts.size(); ++i) {
        const auto &desc = blas.parts[i];
        const auto &bp = parts[i];
        auto vb = c.get<Buffer>(bp.verticesBuf);
        if (!vb)
            return 1;
        const U minStride = vertexFormatMinBytes(desc.vertexFormat);
        if (bp.stride < minStride || (bp.stride & 3u) != 0u)
            return j.fail("BLAS vertex stride is smaller than vertex format or unaligned");
        const Q vEnd = (Q(bp.firstVertex) + Q(desc.vertices)) * Q(bp.stride);
        if (vEnd > vb.GetSize())
            return j.fail("BLAS vertex range exceeds vertex buffer size");
        Buffer ib(nullptr);
        if (bp.indicesBuf != 0) {
            ib = c.get<Buffer>(bp.indicesBuf);
            if (!ib)
                return 1;
            const Q iEnd = (Q(bp.firstIndex) + Q(desc.indices)) * 4u;
            if (iEnd > ib.GetSize())
                return j.fail("BLAS index range exceeds index buffer size");
        } else if (desc.indices != 0) {
            return j.fail("BLAS part declared indices but no index buffer was bound");
        }
        vbufs.push_back(std::move(vb));
        ibufs.push_back(std::move(ib));
    }

    if (refit)
        ++blas.refitCount;
    else
        ++blas.buildCount;
    blas.built = true;

    // Deferred worker command-list recording cannot synchronously map GPU buffers;
    // keep the GPU compute AABB pass for recorded worker lists.
    if (j.recording) {
        if (!ensureFallbackPipelines(c))
            return j.fail("could not compile RT structured BVH compute pipelines");
        auto &enc = j.commands();
        for (size_t i = 0; i < parts.size(); ++i) {
            const auto &desc = blas.parts[i];
            const auto &bp = parts[i];
            if ((vbufs[i].GetUsage() & BufferUsage::Storage) == BufferUsage::None)
                continue;
            U pwords[8] = {
                bp.firstVertex,  desc.vertices,   bp.stride / 4u,   U(i),
                blas.buildCount, blas.refitCount, i == 0 ? 1u : 0u, desc.opaque,
            };
            BufferDescriptor ubd{};
            ubd.size = sizeof(pwords);
            ubd.usage = BufferUsage::Uniform | BufferUsage::CopyDst;
            auto ubuf = c.device.CreateBuffer(&ubd);
            c.queue.WriteBuffer(ubuf, 0, pwords, sizeof(pwords));

            BindGroupEntry entries[3]{};
            entries[0].binding = 0;
            entries[0].buffer = ubuf;
            entries[0].size = sizeof(pwords);
            entries[1].binding = 1;
            entries[1].buffer = vbufs[i];
            entries[1].size = WGPU_WHOLE_SIZE;
            entries[2].binding = 2;
            entries[2].buffer = blas.bvhBuffer;
            entries[2].size = WGPU_WHOLE_SIZE;
            BindGroupDescriptor bgd{};
            bgd.layout = c.rtBlasAabbPipe.GetBindGroupLayout(0);
            bgd.entryCount = 3;
            bgd.entries = entries;
            auto bg = c.device.CreateBindGroup(&bgd);
            auto pass = enc.BeginComputePass();
            pass.SetPipeline(c.rtBlasAabbPipe);
            pass.SetBindGroup(0, bg);
            pass.DispatchWorkgroups(1, 1, 1);
            pass.End();
        }
        return 0;
    }

    // 1. Read exact live GPU vertex & index buffers (after any preceding skinning compute pass!).
    Bytes rawGeom;
    std::vector<ReadbackSlice> slices;
    if (!readLiveBlasGeometry(j, blas, parts, vbufs, ibufs, rawGeom, slices))
        return j.fail("BLAS live geometry readback failed");

    // 2. Extract real triangles, compute exact per-part & global AABBs, and assemble native RtPartData.
    blas.triangles.clear();
    std::vector<RtPartData> nativeParts(parts.size());
    std::vector<float> partMin(parts.size() * 3u, 0.0f);
    std::vector<float> partMax(parts.size() * 3u, 0.0f);

    float gmin[3] = {1e30f, 1e30f, 1e30f};
    float gmax[3] = {-1e30f, -1e30f, -1e30f};
    bool hasAnyVertex = false;
    U totalVerts = 0u, totalIndices = 0u;

    for (size_t i = 0; i < parts.size(); ++i) {
        const auto &desc = blas.parts[i];
        const auto &bp = parts[i];
        totalVerts += desc.vertices;
        totalIndices += desc.indices;

        const uint8_t *vBase =
            slices[i].vBytes > 0u ? (rawGeom.data() + slices[i].vStagingOff) : nullptr;
        const uint32_t *iBase =
            slices[i].iBytes > 0u
                ? reinterpret_cast<const uint32_t *>(rawGeom.data() + slices[i].iStagingOff)
                : nullptr;

        nativeParts[i] = {vBase,         size_t(slices[i].vBytes), desc.vertexFormat, bp.stride,
                          desc.vertices, iBase,                    desc.indices,      desc.opaque};

        float pmin[3] = {1e30f, 1e30f, 1e30f};
        float pmax[3] = {-1e30f, -1e30f, -1e30f};
        if (vBase && desc.vertices > 0u) {
            hasAnyVertex = true;
            for (U v = 0; v < desc.vertices; ++v) {
                float pos[3];
                decodeVertexPos(vBase + size_t(v) * size_t(bp.stride), desc.vertexFormat, pos);
                for (int a = 0; a < 3; ++a) {
                    pmin[a] = std::min(pmin[a], pos[a]);
                    pmax[a] = std::max(pmax[a], pos[a]);
                    gmin[a] = std::min(gmin[a], pos[a]);
                    gmax[a] = std::max(gmax[a], pos[a]);
                }
            }
            for (int a = 0; a < 3; ++a) {
                partMin[i * 3u + a] = pmin[a];
                partMax[i * 3u + a] = pmax[a];
            }

            if (iBase && desc.indices >= 3u) {
                const U triCount = desc.indices / 3u;
                for (U t = 0; t < triCount; ++t) {
                    const U i0 = iBase[t * 3u + 0u];
                    const U i1 = iBase[t * 3u + 1u];
                    const U i2 = iBase[t * 3u + 2u];
                    if (i0 >= desc.vertices || i1 >= desc.vertices || i2 >= desc.vertices)
                        continue;
                    RtTriangle tri{};
                    decodeVertexPos(vBase + size_t(i0) * size_t(bp.stride), desc.vertexFormat, tri.v0);
                    decodeVertexPos(vBase + size_t(i1) * size_t(bp.stride), desc.vertexFormat, tri.v1);
                    decodeVertexPos(vBase + size_t(i2) * size_t(bp.stride), desc.vertexFormat, tri.v2);
                    tri.partIndex = U(i);
                    tri.primitiveIndex = t;
                    tri.opaque = desc.opaque;
                    blas.triangles.push_back(tri);
                }
            } else if (desc.vertices >= 3u) {
                const U triCount = desc.vertices / 3u;
                for (U t = 0; t < triCount; ++t) {
                    RtTriangle tri{};
                    decodeVertexPos(vBase + size_t(t * 3u + 0u) * size_t(bp.stride), desc.vertexFormat,
                                    tri.v0);
                    decodeVertexPos(vBase + size_t(t * 3u + 1u) * size_t(bp.stride), desc.vertexFormat,
                                    tri.v1);
                    decodeVertexPos(vBase + size_t(t * 3u + 2u) * size_t(bp.stride), desc.vertexFormat,
                                    tri.v2);
                    tri.partIndex = U(i);
                    tri.primitiveIndex = t;
                    tri.opaque = desc.opaque;
                    blas.triangles.push_back(tri);
                }
            }
        }
    }

    if (!hasAnyVertex) {
        gmin[0] = gmin[1] = gmin[2] = 0.0f;
        gmax[0] = gmax[1] = gmax[2] = 0.0f;
    }
    for (int a = 0; a < 3; ++a) {
        blas.aabbMin[a] = gmin[a];
        blas.aabbMax[a] = gmax[a];
    }
    blas.triangleCount = U(blas.triangles.size());

    // 3. Build real portable Triangle BVH2 (used for fallback tracing & WGSL GPU BVH readback).
    buildTriangleBvh2(blas);

    // 4. Build or in-place refit REAL Hardware Acceleration Structure (Metal / DXR 1.1 / Vulkan KHR)!
    std::string hwrtErr;
    if (!platform::buildNativeBlas(c, blas, nativeParts, refit, hwrtErr)) {
        blas.hwrtActive = false;
        blas.hwrtBackend = 0u;
        blas.nativeHandle = 0u;
    }

    // 5. Upload structured BLAS buffer (16-word header + per-part AABBs + real BVH2 nodes + triangles).
    const Q capWords = blas.bvhBuffer.GetSize() / 4u;
    const Q baseWords = 16u + Q(parts.size()) * 8u;
    const Q nodeWords = Q(blas.bvhNodes.size()) * 8u;
    const Q triWords = Q(blas.triangles.size()) * 12u;
    const bool includeBvh = (baseWords + nodeWords + triWords <= capWords);
    const Q writeWords = includeBvh ? (baseWords + nodeWords + triWords) : std::min(baseWords, capWords);

    std::vector<U> packed(size_t(writeWords), 0u);
    packed[0] = kBlasMagic;
    packed[1] = blas.flags | (blas.hwrtActive ? kFlagHwrtActive : 0u) |
                ((blas.hwrtBackend & 0xfu) << kFlagHwrtBackendShift);
    packed[2] = U(parts.size());
    packed[3] = blas.buildCount;
    packed[4] = blas.refitCount;
    packed[5] = totalVerts;
    packed[6] = totalIndices;
    packed[7] = blas.triangleCount;
    packed[8] = f32Bits(blas.aabbMin[0]);
    packed[9] = f32Bits(blas.aabbMin[1]);
    packed[10] = f32Bits(blas.aabbMin[2]);
    packed[11] = includeBvh ? U(blas.bvhNodes.size()) : 0u;
    packed[12] = f32Bits(blas.aabbMax[0]);
    packed[13] = f32Bits(blas.aabbMax[1]);
    packed[14] = f32Bits(blas.aabbMax[2]);
    packed[15] = U(blas.nativeHandle & 0xffffffffull);

    for (size_t i = 0; i < parts.size(); ++i) {
        const size_t off = 16u + i * 8u;
        if (off + 8u > packed.size())
            break;
        packed[off + 0u] = f32Bits(partMin[i * 3u + 0u]);
        packed[off + 1u] = f32Bits(partMin[i * 3u + 1u]);
        packed[off + 2u] = f32Bits(partMin[i * 3u + 2u]);
        packed[off + 3u] = blas.parts[i].vertices;
        packed[off + 4u] = f32Bits(partMax[i * 3u + 0u]);
        packed[off + 5u] = f32Bits(partMax[i * 3u + 1u]);
        packed[off + 6u] = f32Bits(partMax[i * 3u + 2u]);
        packed[off + 7u] = blas.parts[i].opaque;
    }

    if (includeBvh) {
        size_t cur = size_t(baseWords);
        for (const auto &n : blas.bvhNodes) {
            packed[cur + 0u] = f32Bits(n.minX);
            packed[cur + 1u] = f32Bits(n.minY);
            packed[cur + 2u] = f32Bits(n.minZ);
            packed[cur + 3u] = n.leftFirst;
            packed[cur + 4u] = f32Bits(n.maxX);
            packed[cur + 5u] = f32Bits(n.maxY);
            packed[cur + 6u] = f32Bits(n.maxZ);
            packed[cur + 7u] = n.triCount;
            cur += 8u;
        }
        for (const auto &t : blas.triangles) {
            packed[cur + 0u] = f32Bits(t.v0[0]);
            packed[cur + 1u] = f32Bits(t.v0[1]);
            packed[cur + 2u] = f32Bits(t.v0[2]);
            packed[cur + 3u] = t.partIndex;
            packed[cur + 4u] = f32Bits(t.v1[0] - t.v0[0]);
            packed[cur + 5u] = f32Bits(t.v1[1] - t.v0[1]);
            packed[cur + 6u] = f32Bits(t.v1[2] - t.v0[2]);
            packed[cur + 7u] = t.primitiveIndex;
            packed[cur + 8u] = f32Bits(t.v2[0] - t.v0[0]);
            packed[cur + 9u] = f32Bits(t.v2[1] - t.v0[1]);
            packed[cur + 10u] = f32Bits(t.v2[2] - t.v0[2]);
            packed[cur + 11u] = t.opaque;
            cur += 12u;
        }
    }

    const Q uploadBytes = Q(packed.size()) * 4u;
    BufferDescriptor stageD{};
    stageD.size = uploadBytes;
    stageD.usage = BufferUsage::CopySrc | BufferUsage::CopyDst;
    auto stage = c.device.CreateBuffer(&stageD);
    c.queue.WriteBuffer(stage, 0, packed.data(), uploadBytes);
    j.commands().CopyBufferToBuffer(stage, 0, blas.bvhBuffer, 0, uploadBytes);
    return 0;
}

int executeTlasBuildOrRefit(Job &j, U tlasId, U used, bool refit) {
    auto &c = j.c;
    auto *tlasPtr = c.getRef<std::shared_ptr<TlasResource>>(tlasId);
    if (!tlasPtr || !*tlasPtr)
        return 1;
    auto &tlas = **tlasPtr;

    if (refit) {
        if (!tlas.built)
            return j.fail("OP_REFIT_TLAS requires the TLAS to be built before refitting");
        if (!(tlas.flags & kTreeAllowUpdate))
            return j.fail("OP_REFIT_TLAS requires TREE_ALLOW_UPDATE flag on create_tlas");
    }
    if (used > tlas.maxInstances)
        return j.fail("TLAS used instance count exceeds max_instances");

    std::vector<U> uniqueBlasIds;
    std::vector<std::shared_ptr<BlasResource>> uniqueBlas;
    std::unordered_map<U, U> blasIdToIndex;
    std::vector<U> slotBlasIdx(used, 0u);

    float wmin[3] = {1e30f, 1e30f, 1e30f};
    float wmax[3] = {-1e30f, -1e30f, -1e30f};
    bool hasWorldBounds = false;
    U totalTriangles = 0u;
    bool allBlasHwrt = true;

    for (U i = 0; i < used; ++i) {
        const auto &slot = tlas.slots[i];
        if (!slot.valid)
            return j.fail("TLAS instance slot was not placed before build/refit");
        auto *bp = c.getRef<std::shared_ptr<BlasResource>>(slot.blasId);
        if (!bp || !*bp || !(*bp)->built)
            return j.fail("TLAS instance references an unbuilt or missing BLAS");
        const auto &blas = **bp;
        if (!blas.hwrtActive)
            allBlasHwrt = false;
        totalTriangles += blas.triangleCount;

        auto it = blasIdToIndex.find(slot.blasId);
        if (it == blasIdToIndex.end()) {
            const U idx = U(uniqueBlas.size());
            blasIdToIndex.emplace(slot.blasId, idx);
            uniqueBlasIds.push_back(slot.blasId);
            uniqueBlas.push_back(*bp);
            slotBlasIdx[i] = idx;
        } else {
            slotBlasIdx[i] = it->second;
        }

        // Transform all 8 live BLAS AABB corners into world space.
        hasWorldBounds = true;
        for (U corner = 0; corner < 8u; ++corner) {
            const float px = (corner & 1u) ? blas.aabbMax[0] : blas.aabbMin[0];
            const float py = (corner & 2u) ? blas.aabbMax[1] : blas.aabbMin[1];
            const float pz = (corner & 4u) ? blas.aabbMax[2] : blas.aabbMin[2];
            const float wx = slot.rows[0] * px + slot.rows[1] * py + slot.rows[2] * pz + slot.rows[3];
            const float wy = slot.rows[4] * px + slot.rows[5] * py + slot.rows[6] * pz + slot.rows[7];
            const float wz = slot.rows[8] * px + slot.rows[9] * py + slot.rows[10] * pz + slot.rows[11];
            wmin[0] = std::min(wmin[0], wx);
            wmin[1] = std::min(wmin[1], wy);
            wmin[2] = std::min(wmin[2], wz);
            wmax[0] = std::max(wmax[0], wx);
            wmax[1] = std::max(wmax[1], wy);
            wmax[2] = std::max(wmax[2], wz);
        }
    }

    if (!hasWorldBounds) {
        wmin[0] = wmin[1] = wmin[2] = 0.0f;
        wmax[0] = wmax[1] = wmax[2] = 0.0f;
    }

    if (refit)
        ++tlas.refitCount;
    else
        ++tlas.buildCount;
    tlas.activeInstances = used;
    tlas.totalTriangles = totalTriangles;
    tlas.built = true;
    for (int a = 0; a < 3; ++a) {
        tlas.aabbMin[a] = wmin[a];
        tlas.aabbMax[a] = wmax[a];
    }

    // Build or in-place refit REAL Hardware Acceleration Structure TLAS (Metal / DXR 1.1 / Vulkan KHR)!
    if (!j.recording && (used == 0u || allBlasHwrt)) {
        std::string hwrtErr;
        if (!platform::buildNativeTlas(c, tlas, used, uniqueBlas, slotBlasIdx, refit, hwrtErr)) {
            tlas.hwrtActive = false;
            tlas.hwrtBackend = 0u;
            tlas.nativeHandle = 0u;
        }
    } else if (j.recording) {
        tlas.hwrtActive = false;
        tlas.hwrtBackend = 0u;
    }

    std::vector<U> packed(16u + Q(used) * 16u, 0u);
    packed[0] = kTlasMagic;
    packed[1] = tlas.flags | (tlas.hwrtActive ? kFlagHwrtActive : 0u) |
                ((tlas.hwrtBackend & 0xfu) << kFlagHwrtBackendShift);
    packed[2] = tlas.maxInstances;
    packed[3] = used;
    packed[4] = tlas.buildCount;
    packed[5] = tlas.refitCount;
    packed[6] = tlas.totalTriangles;
    packed[7] = U(tlas.nativeHandle & 0xffffffffull);
    packed[8] = f32Bits(wmin[0]);
    packed[9] = f32Bits(wmin[1]);
    packed[10] = f32Bits(wmin[2]);
    packed[11] = U(tlas.nativeHandle >> 32u);
    packed[12] = f32Bits(wmax[0]);
    packed[13] = f32Bits(wmax[1]);
    packed[14] = f32Bits(wmax[2]);
    packed[15] = tlas.hwrtBackend;

    for (U i = 0; i < used; ++i) {
        const auto &slot = tlas.slots[i];
        auto *bp = c.getRef<std::shared_ptr<BlasResource>>(slot.blasId);
        const size_t base = 16u + size_t(i) * 16u;
        for (size_t k = 0; k < 12u; ++k)
            packed[base + k] = f32Bits(slot.rows[k]);
        packed[base + 12u] = slot.blasId;
        packed[base + 13u] = slot.custom;
        packed[base + 14u] = slot.mask;
        packed[base + 15u] = (*bp)->buildCount + (*bp)->refitCount;
    }

    // Append embedded GPU-traversable TLAS+BLAS BVH2 payload (`kTlasBvhMagic`) right after the
    // `16 + used*16` table so live compute shaders binding `RES_TLAS` (MegaLights, ReSTIR GI/PT,
    // RtTranslucency) traverse the live HWRT TLAS + refit skinned BLAS geometry directly on GPU!
    const Q capWords = tlas.tlasBuffer.GetSize() / 4u;
    const Q payloadOff = packed.size();
    const Q instAccelOff = payloadOff + 16u;
    const Q blasDataStart = instAccelOff + Q(used) * 16u;
    if (!j.recording && blasDataStart <= capWords) {
        packed.resize(size_t(blasDataStart), 0u);
        std::vector<U> blasNodeOff(uniqueBlas.size(), 0u);
        std::vector<U> blasNodeCnt(uniqueBlas.size(), 0u);
        std::vector<U> blasTriOff(uniqueBlas.size(), 0u);
        std::vector<U> blasTriCnt(uniqueBlas.size(), 0u);

        for (size_t uIdx = 0; uIdx < uniqueBlas.size(); ++uIdx) {
            const auto &b = *uniqueBlas[uIdx];
            if (b.bvhNodes.empty() || b.triangles.empty())
                continue;
            const Q needWords = Q(b.bvhNodes.size()) * 8u + Q(b.triangles.size()) * 12u;
            if (Q(packed.size()) + needWords > capWords)
                continue;
            const U nOff = U(packed.size());
            const U tOff = nOff + U(b.bvhNodes.size()) * 8u;
            blasNodeOff[uIdx] = nOff;
            blasNodeCnt[uIdx] = U(b.bvhNodes.size());
            blasTriOff[uIdx] = tOff;
            blasTriCnt[uIdx] = U(b.triangles.size());

            packed.resize(size_t(Q(packed.size()) + needWords), 0u);
            size_t cur = nOff;
            for (const auto &n : b.bvhNodes) {
                packed[cur + 0u] = f32Bits(n.minX);
                packed[cur + 1u] = f32Bits(n.minY);
                packed[cur + 2u] = f32Bits(n.minZ);
                packed[cur + 3u] = n.leftFirst;
                packed[cur + 4u] = f32Bits(n.maxX);
                packed[cur + 5u] = f32Bits(n.maxY);
                packed[cur + 6u] = f32Bits(n.maxZ);
                packed[cur + 7u] = n.triCount;
                cur += 8u;
            }
            for (const auto &t : b.triangles) {
                packed[cur + 0u] = f32Bits(t.v0[0]);
                packed[cur + 1u] = f32Bits(t.v0[1]);
                packed[cur + 2u] = f32Bits(t.v0[2]);
                packed[cur + 3u] = t.partIndex;
                packed[cur + 4u] = f32Bits(t.v1[0] - t.v0[0]);
                packed[cur + 5u] = f32Bits(t.v1[1] - t.v0[1]);
                packed[cur + 6u] = f32Bits(t.v1[2] - t.v0[2]);
                packed[cur + 7u] = t.primitiveIndex;
                packed[cur + 8u] = f32Bits(t.v2[0] - t.v0[0]);
                packed[cur + 9u] = f32Bits(t.v2[1] - t.v0[1]);
                packed[cur + 10u] = f32Bits(t.v2[2] - t.v0[2]);
                packed[cur + 11u] = t.opaque;
                cur += 12u;
            }
        }

        // Write payload header and per-instance inverse transforms + BLAS BVH2 table offsets.
        packed[size_t(payloadOff + 0u)] = kTlasBvhMagic;
        packed[size_t(payloadOff + 1u)] = used;
        packed[size_t(payloadOff + 2u)] = U(instAccelOff);
        packed[size_t(payloadOff + 3u)] = U(packed.size());
        packed[size_t(payloadOff + 4u)] = tlas.hwrtActive ? 1u : 0u;
        packed[size_t(payloadOff + 5u)] = tlas.hwrtBackend;
        packed[size_t(payloadOff + 6u)] = tlas.totalTriangles;
        packed[size_t(payloadOff + 7u)] = U(uniqueBlas.size());

        for (U i = 0; i < used; ++i) {
            const auto &slot = tlas.slots[i];
            const size_t ibase = size_t(instAccelOff) + size_t(i) * 16u;
            float invM[12]{};
            const bool invOk = invertAffine3x4(slot.rows, invM);
            for (size_t k = 0; k < 12u; ++k)
                packed[ibase + k] = f32Bits(invM[k]);
            const U uIdx = slotBlasIdx[i];
            packed[ibase + 12u] = invOk ? blasNodeOff[uIdx] : 0u;
            packed[ibase + 13u] = invOk ? blasNodeCnt[uIdx] : 0u;
            packed[ibase + 14u] = invOk ? blasTriOff[uIdx] : 0u;
            packed[ibase + 15u] = invOk ? blasTriCnt[uIdx] : 0u;
        }
    }

    const Q uploadBytes = std::min<Q>(Q(packed.size()) * 4u, tlas.tlasBuffer.GetSize());
    BufferDescriptor stageD{};
    stageD.size = uploadBytes;
    stageD.usage = BufferUsage::CopySrc | BufferUsage::CopyDst;
    auto stage = c.device.CreateBuffer(&stageD);
    c.queue.WriteBuffer(stage, 0, packed.data(), uploadBytes);
    auto &enc = j.commands();
    enc.CopyBufferToBuffer(stage, 0, tlas.tlasBuffer, 0, uploadBytes);

    // If recording deferred worker command lists, still fold GPU BLAS AABBs via compute pass.
    if (j.recording && !uniqueBlas.empty() && ensureFallbackPipelines(c)) {
        const size_t foldLim = std::min<size_t>(uniqueBlas.size(), 64u);
        for (size_t uIdx = 0; uIdx < foldLim; ++uIdx) {
            U fwords[4] = {uniqueBlasIds[uIdx], used, uIdx == 0 ? 1u : 0u, 0u};
            BufferDescriptor ubd{};
            ubd.size = sizeof(fwords);
            ubd.usage = BufferUsage::Uniform | BufferUsage::CopyDst;
            auto ubuf = c.device.CreateBuffer(&ubd);
            c.queue.WriteBuffer(ubuf, 0, fwords, sizeof(fwords));

            BindGroupEntry entries[3]{};
            entries[0].binding = 0;
            entries[0].buffer = ubuf;
            entries[0].size = sizeof(fwords);
            entries[1].binding = 1;
            entries[1].buffer = uniqueBlas[uIdx]->bvhBuffer;
            entries[1].size = WGPU_WHOLE_SIZE;
            entries[2].binding = 2;
            entries[2].buffer = tlas.tlasBuffer;
            entries[2].size = WGPU_WHOLE_SIZE;
            BindGroupDescriptor bgd{};
            bgd.layout = c.rtTlasFoldPipe.GetBindGroupLayout(0);
            bgd.entryCount = 3;
            bgd.entries = entries;
            auto bg = c.device.CreateBindGroup(&bgd);
            auto pass = enc.BeginComputePass();
            pass.SetPipeline(c.rtTlasFoldPipe);
            pass.SetBindGroup(0, bg);
            pass.DispatchWorkgroups(1, 1, 1);
            pass.End();
        }
    }
    return 0;
}

} // namespace

DRIVER(blas_part, U vertexFormat, U vertices, U indices, U opaque) {
    JOB;
    j.blasParts.push_back({vertexFormat, vertices, indices, opaque});
    return 0;
}

DRIVER(create_blas, U id, U flags) {
    JOB;
    auto parts = std::exchange(j.blasParts, {});
    if (parts.empty())
        return j.fail("create_blas requires at least one geometry part");

    auto blas = std::make_shared<BlasResource>();
    blas->id = id;
    blas->flags = flags;
    blas->parts = std::move(parts);

    U totalVerts = 0, totalIndices = 0;
    Q maxTris = 0;
    for (const auto &p : blas->parts) {
        totalVerts += p.vertices;
        totalIndices += p.indices;
        maxTris += p.indices ? Q(p.indices / 3u) : Q(p.vertices / 3u);
    }
    const Q bvhTris = std::min<Q>(maxTris, kMaxStructuredBvhTris);
    const Q maxNodes = bvhTris > 0u ? (bvhTris * 2u) : 1u;
    const Q bufWords = 16u + Q(blas->parts.size()) * 8u + maxNodes * 8u + bvhTris * 12u;
    const Q bufSize = bufWords * 4u;

    BufferDescriptor bd{};
    bd.label = "pe_rt_blas_bvh";
    bd.size = bufSize;
    bd.usage = BufferUsage::Storage | BufferUsage::CopySrc | BufferUsage::CopyDst;
    blas->bvhBuffer = c.device.CreateBuffer(&bd);
    if (!blas->bvhBuffer)
        return j.fail("could not allocate BLAS structured BVH buffer");

    U hdr[16]{};
    hdr[0] = kBlasMagic;
    hdr[1] = flags;
    hdr[2] = U(blas->parts.size());
    hdr[5] = totalVerts;
    hdr[6] = totalIndices;
    c.queue.WriteBuffer(blas->bvhBuffer, 0, hdr, sizeof(hdr));
    c.storeSlot(id, std::move(blas));
    return 0;
}

DRIVER(create_tlas, U id, U flags, U maxInstances) {
    JOB;
    if (maxInstances == 0 || maxInstances > 1048576u)
        return j.fail("create_tlas max_instances out of range");

    auto tlas = std::make_shared<TlasResource>();
    tlas->id = id;
    tlas->flags = flags;
    tlas->maxInstances = maxInstances;
    tlas->slots.resize(maxInstances);

    const Q baseSize = 64u + Q(maxInstances) * 64u;
    const Q extraBytes = (maxInstances <= 4096u)
                             ? std::min<Q>(std::max<Q>(Q(maxInstances) * 32768u, 256u * 1024u), kTlasPayloadCapBytes)
                             : 0u;
    const Q bufSize = baseSize + extraBytes;
    BufferDescriptor bd{};
    bd.label = "pe_rt_tlas_bvh";
    bd.size = bufSize;
    bd.usage = BufferUsage::Storage | BufferUsage::CopySrc | BufferUsage::CopyDst;
    tlas->tlasBuffer = c.device.CreateBuffer(&bd);
    if (!tlas->tlasBuffer)
        return j.fail("could not allocate TLAS structured BVH buffer");

    U hdr[16]{};
    hdr[0] = kTlasMagic;
    hdr[1] = flags;
    hdr[2] = maxInstances;
    c.queue.WriteBuffer(tlas->tlasBuffer, 0, hdr, sizeof(hdr));
    c.storeSlot(id, std::move(tlas));
    return 0;
}

DRIVER(blas_build_part, U verticesBuf, U firstVertex, U stride, U indicesBuf, U firstIndex) {
    JOB;
    j.blasBuildParts.push_back({verticesBuf, firstVertex, stride, indicesBuf, firstIndex});
    return 0;
}

DRIVER(build_blas, U blasId, U refit) {
    JOB;
    auto parts = std::exchange(j.blasBuildParts, {});
    if (j.render || j.compute)
        return j.fail("BLAS build/refit must run outside render/compute passes");
    return executeBlasBuildOrRefit(j, blasId, parts, refit != 0);
}

DRIVER(tree_push_model, U blasId) {
    JOB;
    auto parts = std::exchange(j.blasBuildParts, {});
    j.treeBuilds.push_back({blasId, std::move(parts)});
    return 0;
}

DRIVER(place_instance, U blasId, U custom, U mask, const U *rowsBits, size_t count) {
    JOB;
    if (!rowsBits || count != 12u)
        return j.fail("place_instance requires 12 transform words");
    TlasSlot slot{};
    slot.blasId = blasId;
    slot.custom = custom;
    slot.mask = mask;
    slot.valid = true;
    for (size_t k = 0; k < 12u; ++k)
        std::memcpy(&slot.rows[k], &rowsBits[k], sizeof(float));
    j.tlasPlacements.push_back(slot);
    return 0;
}

DRIVER(place_in_tree, U tlasId, U first) {
    JOB;
    auto placed = std::exchange(j.tlasPlacements, {});
    auto *tlasPtr = c.getRef<std::shared_ptr<TlasResource>>(tlasId);
    if (!tlasPtr || !*tlasPtr)
        return 1;
    auto &tlas = **tlasPtr;
    if (Q(first) + placed.size() > tlas.maxInstances)
        return j.fail("OP_PLACE_IN_TREE exceeds TLAS max_instances");
    for (size_t i = 0; i < placed.size(); ++i) {
        if (!c.getRef<std::shared_ptr<BlasResource>>(placed[i].blasId))
            return 1;
        tlas.slots[first + i] = placed[i];
    }
    return 0;
}

DRIVER(build_tlas, U tlasId, U used, U refit) {
    JOB;
    if (j.render || j.compute)
        return j.fail("TLAS build/refit must run outside render/compute passes");
    return executeTlasBuildOrRefit(j, tlasId, used, refit != 0);
}

DRIVER(build_trees, U tlasId, U used) {
    JOB;
    auto models = std::exchange(j.treeBuilds, {});
    if (j.render || j.compute)
        return j.fail("OP_BUILD_TREES must run outside render/compute passes");
    for (const auto &m : models) {
        if (executeBlasBuildOrRefit(j, m.blasId, m.parts, false) != 0)
            return 1;
    }
    if (tlasId != 0)
        return executeTlasBuildOrRefit(j, tlasId, used, false);
    return 0;
}

extern "C" PE_WGPU_EXPORT int pe_wgpu_dawn_rt_stats(Q ctxId, U resId, U *outKind, U *outBuilds, U *outRefits,
                                                    U *outItems) {
    auto c = find(ctxId);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    auto *slot = c->findSlot(resId);
    if (!slot)
        return -2;
    if (auto *b = std::get_if<std::shared_ptr<BlasResource>>(slot); b && *b) {
        if (outKind)
            *outKind = 12u; // RES_BLAS
        if (outBuilds)
            *outBuilds = (*b)->buildCount;
        if (outRefits)
            *outRefits = (*b)->refitCount;
        if (outItems)
            *outItems = U((*b)->parts.size());
        return 0;
    }
    if (auto *t = std::get_if<std::shared_ptr<TlasResource>>(slot); t && *t) {
        if (outKind)
            *outKind = 13u; // RES_TLAS
        if (outBuilds)
            *outBuilds = (*t)->buildCount;
        if (outRefits)
            *outRefits = (*t)->refitCount;
        if (outItems)
            *outItems = (*t)->activeInstances;
        return 0;
    }
    return -2;
}

extern "C" PE_WGPU_EXPORT int pe_wgpu_rt_caps(Q ctxId, U *outSupported, U *outBackend, U *outMaxInstances,
                                              U *outSupportsRefit) {
    auto c = find(ctxId);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    const auto caps = platform::queryHardwareRt(*c);
    if (outSupported)
        *outSupported = caps.supported;
    if (outBackend)
        *outBackend = caps.backend;
    if (outMaxInstances)
        *outMaxInstances = caps.maxInstances;
    if (outSupportsRefit)
        *outSupportsRefit = caps.supportsRefit;
    return 0;
}

extern "C" PE_WGPU_EXPORT int pe_wgpu_rt_info(Q ctxId, U resId, U *outHwrtActive, U *outBackend,
                                              U *outTriangles, Q *outNativeHandle) {
    auto c = find(ctxId);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    auto *slot = c->findSlot(resId);
    if (!slot)
        return -2;
    if (auto *b = std::get_if<std::shared_ptr<BlasResource>>(slot); b && *b) {
        if (outHwrtActive)
            *outHwrtActive = (*b)->hwrtActive ? 1u : 0u;
        if (outBackend)
            *outBackend = (*b)->hwrtBackend;
        if (outTriangles)
            *outTriangles = (*b)->triangleCount;
        if (outNativeHandle)
            *outNativeHandle = (*b)->nativeHandle;
        return 0;
    }
    if (auto *t = std::get_if<std::shared_ptr<TlasResource>>(slot); t && *t) {
        if (outHwrtActive)
            *outHwrtActive = (*t)->hwrtActive ? 1u : 0u;
        if (outBackend)
            *outBackend = (*t)->hwrtBackend;
        if (outTriangles)
            *outTriangles = (*t)->totalTriangles;
        if (outNativeHandle)
            *outNativeHandle = (*t)->nativeHandle;
        return 0;
    }
    return -2;
}

extern "C" PE_WGPU_EXPORT int pe_wgpu_rt_trace_rays(Q ctxId, U tlasId, const RtRayInput *rays, size_t rayCount,
                                                    RtRayHit *hits, size_t hitCap) {
    auto c = find(ctxId);
    if (!c)
        return -1;
    if (rayCount == 0u)
        return 0;
    if (!rays || !hits || hitCap < rayCount)
        return -3;
    const U count = U(std::min<size_t>(rayCount, size_t(UINT32_MAX)));
    std::lock_guard guard(c->lock);
    auto *slot = c->findSlot(tlasId);
    if (!slot)
        return -2;
    auto *tp = std::get_if<std::shared_ptr<TlasResource>>(slot);
    if (!tp || !*tp || !(*tp)->built)
        return -2;
    const auto &tlas = **tp;

    bool forcePortable = false;
    for (U i = 0; i < count; ++i) {
        if ((rays[i].flags & kRayFlagForcePortable) != 0u) {
            forcePortable = true;
            break;
        }
    }

    if (!forcePortable && tlas.hwrtActive && tlas.nativeRt) {
        std::string err;
        if (platform::traceHardwareRays(*c, tlas, rays, hits, count, err))
            return 0;
    }

    tracePortableBvh2(*c, tlas, rays, hits, count);
    return 0;
}
