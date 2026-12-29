#include "device.hpp"
#include <cmath>
#include <limits>
using namespace pe;

namespace {

constexpr U kTreeAllowUpdate = 1u;
constexpr U kBlasMagic = 0x53414c42u; // 'BLAS'
constexpr U kTlasMagic = 0x53414c54u; // 'TLAS'

// Structured BLAS GPU buffer layout (words = u32):
//   [0]  magic ('BLAS')
//   [1]  flags
//   [2]  part_count
//   [3]  build_count
//   [4]  refit_count
//   [5]  total_vertices
//   [6]  total_indices
//   [7]  reserved
//   [8..10]  aabb_min.xyz (f32 bits)
//   [11]     0
//   [12..14] aabb_max.xyz (f32 bits)
//   [15]     0
//   [16 + p*8 ..]: per-part AABB (min.xyz, verts, max.xyz, opaque)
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

// Transforms a BLAS's live GPU AABB through all matching instances in TLAS and folds
// the 8 transformed corners into the TLAS header world-space AABB (words 8..14).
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

bool ensureRtPipelines(Context &c) {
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

    // Validate all vertex and index buffer ranges before recording any GPU pass.
    std::vector<Buffer> vbufs;
    vbufs.reserve(parts.size());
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
        if (bp.indicesBuf != 0) {
            auto ib = c.get<Buffer>(bp.indicesBuf);
            if (!ib)
                return 1;
            const Q iEnd = (Q(bp.firstIndex) + Q(desc.indices)) * 4u;
            if (iEnd > ib.GetSize())
                return j.fail("BLAS index range exceeds index buffer size");
        } else if (desc.indices != 0) {
            return j.fail("BLAS part declared indices but no index buffer was bound");
        }
        vbufs.push_back(std::move(vb));
    }

    if (refit)
        ++blas.refitCount;
    else
        ++blas.buildCount;
    blas.built = true;

    if (!ensureRtPipelines(c))
        return j.fail("could not compile RT structured BVH compute pipelines");

    auto &enc = j.commands();
    for (size_t i = 0; i < parts.size(); ++i) {
        const auto &desc = blas.parts[i];
        const auto &bp = parts[i];
        if ((vbufs[i].GetUsage() & BufferUsage::Storage) == BufferUsage::None)
            continue;

        U pwords[8] = {
            bp.firstVertex, desc.vertices,  bp.stride / 4u, U(i),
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

        ComputePassDescriptor cpd{};
        cpd.label = refit ? "rt_refit_blas" : "rt_build_blas";
        auto pass = enc.BeginComputePass(&cpd);
        pass.SetPipeline(c.rtBlasAabbPipe);
        pass.SetBindGroup(0, bg);
        pass.DispatchWorkgroups(1, 1, 1);
        pass.End();
    }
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
    std::vector<U> packed(16u + Q(used) * 16u, 0u);
    if (refit)
        ++tlas.refitCount;
    else
        ++tlas.buildCount;
    tlas.activeInstances = used;
    tlas.built = true;

    packed[0] = kTlasMagic;
    packed[1] = tlas.flags;
    packed[2] = tlas.maxInstances;
    packed[3] = used;
    packed[4] = tlas.buildCount;
    packed[5] = tlas.refitCount;

    for (U i = 0; i < used; ++i) {
        const auto &slot = tlas.slots[i];
        if (!slot.valid)
            return j.fail("TLAS instance slot was not placed before build/refit");
        auto *bp = c.getRef<std::shared_ptr<BlasResource>>(slot.blasId);
        if (!bp || !*bp || !(*bp)->built)
            return j.fail("TLAS instance references an unbuilt or missing BLAS");
        const size_t base = 16u + size_t(i) * 16u;
        for (size_t k = 0; k < 12u; ++k) {
            U bits = 0;
            std::memcpy(&bits, &slot.rows[k], sizeof(U));
            packed[base + k] = bits;
        }
        packed[base + 12u] = slot.blasId;
        packed[base + 13u] = slot.custom;
        packed[base + 14u] = slot.mask;
        packed[base + 15u] = (*bp)->buildCount + (*bp)->refitCount;

        if (uniqueBlasIds.size() < 64u &&
            std::find(uniqueBlasIds.begin(), uniqueBlasIds.end(), slot.blasId) == uniqueBlasIds.end()) {
            uniqueBlasIds.push_back(slot.blasId);
            uniqueBlas.push_back(*bp);
        }
    }

    // Upload header + instance table via staging CopyBufferToBuffer so writes execute strictly
    // in command-encoder order after preceding BLAS builds/refits!
    const Q uploadBytes = Q(packed.size()) * 4u;
    BufferDescriptor stageD{};
    stageD.size = uploadBytes;
    stageD.usage = BufferUsage::CopySrc | BufferUsage::CopyDst;
    auto stage = c.device.CreateBuffer(&stageD);
    c.queue.WriteBuffer(stage, 0, packed.data(), uploadBytes);
    auto &enc = j.commands();
    enc.CopyBufferToBuffer(stage, 0, tlas.tlasBuffer, 0, uploadBytes);

    if (!uniqueBlas.empty() && ensureRtPipelines(c)) {
        for (size_t uIdx = 0; uIdx < uniqueBlas.size(); ++uIdx) {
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

            ComputePassDescriptor cpd{};
            cpd.label = refit ? "rt_refit_tlas" : "rt_build_tlas";
            auto pass = enc.BeginComputePass(&cpd);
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
    for (const auto &p : blas->parts) {
        totalVerts += p.vertices;
        totalIndices += p.indices;
    }
    const Q bufSize = 64u + Q(blas->parts.size()) * 32u;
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

    const Q bufSize = 64u + Q(maxInstances) * 64u;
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
