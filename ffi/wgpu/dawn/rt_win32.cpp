#include "device.hpp"
#include <windows.h>
#include <d3d12.h>
#include <wrl/client.h>
#include <dawn/native/D3D12Backend.h>
#include <algorithm>
#include <cstring>

namespace pe::platform {

using Microsoft::WRL::ComPtr;

namespace {

constexpr U kTreeAllowUpdate = 1u;
constexpr U kTreeFastTrace = 4u;
constexpr U kTreeFastBuild = 8u;
constexpr U kTreeLowMemory = 16u;

struct D3D12RtContext {
    ComPtr<ID3D12Device5> device5;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12CommandAllocator> allocator;
    ComPtr<ID3D12GraphicsCommandList4> cmdList;
    ComPtr<ID3D12Fence> fence;
    HANDLE fenceEvent = nullptr;
    UINT64 fenceValue = 0;
    bool supported = false;
    std::string initError;

    ~D3D12RtContext() {
        if (fenceEvent) {
            CloseHandle(fenceEvent);
            fenceEvent = nullptr;
        }
    }

    bool executeAndWait(std::string &error) {
        if (FAILED(cmdList->Close())) {
            error = "D3D12 DXR command list Close failed";
            return false;
        }
        ID3D12CommandList *lists[] = {cmdList.Get()};
        queue->ExecuteCommandLists(1, lists);
        const UINT64 target = ++fenceValue;
        if (FAILED(queue->Signal(fence.Get(), target))) {
            error = "D3D12 DXR queue Signal failed";
            return false;
        }
        if (fence->GetCompletedValue() < target) {
            if (FAILED(fence->SetEventOnCompletion(target, fenceEvent))) {
                error = "D3D12 DXR fence SetEventOnCompletion failed";
                return false;
            }
            WaitForSingleObject(fenceEvent, INFINITE);
        }
        return true;
    }

    bool resetCmdList(std::string &error) {
        if (FAILED(allocator->Reset())) {
            error = "D3D12 DXR CommandAllocator Reset failed";
            return false;
        }
        if (FAILED(cmdList->Reset(allocator.Get(), nullptr))) {
            error = "D3D12 DXR GraphicsCommandList4 Reset failed";
            return false;
        }
        return true;
    }
};

struct D3D12BlasState {
    ComPtr<ID3D12Resource> resultBuf;
    ComPtr<ID3D12Resource> scratchBuf;
    std::vector<ComPtr<ID3D12Resource>> vertexBufs;
    std::vector<ComPtr<ID3D12Resource>> indexBufs;
    std::vector<U> partTriCounts;
    UINT64 resultSize = 0;
    UINT64 scratchSize = 0;
    bool allowUpdate = false;
    Q gpuVA = 0;
};

struct D3D12TlasState {
    ComPtr<ID3D12Resource> resultBuf;
    ComPtr<ID3D12Resource> scratchBuf;
    ComPtr<ID3D12Resource> instanceBuf;
    UINT64 resultSize = 0;
    UINT64 scratchSize = 0;
    UINT64 instanceCapBytes = 0;
    std::vector<U> referencedBlasIds;
    std::vector<Q> referencedBlasVAs;
    U builtInstanceCount = 0;
    bool allowUpdate = false;
    bool empty = true;
    Q gpuVA = 0;
};

ComPtr<ID3D12Resource> createD3D12Buffer(ID3D12Device5 *dev, UINT64 sizeBytes, D3D12_HEAP_TYPE heapType,
                                         D3D12_RESOURCE_FLAGS flags, D3D12_RESOURCE_STATES initState) {
    D3D12_HEAP_PROPERTIES hp{};
    hp.Type = heapType;
    hp.CPUPageProperty = D3D12_CPU_PAGE_PROPERTY_UNKNOWN;
    hp.MemoryPoolPreference = D3D12_MEMORY_POOL_UNKNOWN;
    hp.CreationNodeMask = 1;
    hp.VisibleNodeMask = 1;

    D3D12_RESOURCE_DESC rd{};
    rd.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    rd.Alignment = 0;
    rd.Width = (std::max<UINT64>(sizeBytes, 256ull) + 255ull) & ~255ull;
    rd.Height = 1;
    rd.DepthOrArraySize = 1;
    rd.MipLevels = 1;
    rd.Format = DXGI_FORMAT_UNKNOWN;
    rd.SampleDesc.Count = 1;
    rd.SampleDesc.Quality = 0;
    rd.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    rd.Flags = flags;

    ComPtr<ID3D12Resource> res;
    if (FAILED(dev->CreateCommittedResource(&hp, D3D12_HEAP_FLAG_NONE, &rd, initState, nullptr,
                                            IID_PPV_ARGS(&res)))) {
        return nullptr;
    }
    return res;
}

bool uploadToBuffer(ID3D12Resource *buf, const void *src, size_t bytes) {
    void *mapped = nullptr;
    D3D12_RANGE readRange{0, 0};
    if (FAILED(buf->Map(0, &readRange, &mapped)) || !mapped)
        return false;
    std::memcpy(mapped, src, bytes);
    buf->Unmap(0, nullptr);
    return true;
}

D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS mapDxrBuildFlags(U flags, bool performUpdate) {
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS out =
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE;
    if (flags & kTreeAllowUpdate)
        out |= D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE;
    if (flags & kTreeFastTrace)
        out |= D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE;
    if (flags & kTreeFastBuild)
        out |= D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD;
    if (flags & kTreeLowMemory)
        out |= D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_MINIMIZE_MEMORY;
    if (performUpdate)
        out |= D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE;
    return out;
}

DXGI_FORMAT mapDxrVertexFormat(U fmtCode) {
    if (fmtCode == 13u)
        return DXGI_FORMAT_R16G16B16A16_FLOAT;
    if (fmtCode == 15u)
        return DXGI_FORMAT_R32G32_FLOAT;
    return DXGI_FORMAT_R32G32B32_FLOAT;
}

std::shared_ptr<D3D12RtContext> getOrInitD3D12RtContext(Context &c) {
    if (c.nativeRt)
        return std::static_pointer_cast<D3D12RtContext>(c.nativeRt);

    auto ctx = std::make_shared<D3D12RtContext>();
    if (c.info.backend != 4u || !c.device) {
        c.nativeRt = ctx;
        return ctx;
    }

    auto baseDev = dawn::native::d3d12::GetD3D12Device(c.device.Get());
    if (!baseDev) {
        ctx->initError = "D3D12 device unavailable from Dawn";
        c.nativeRt = ctx;
        return ctx;
    }
    if (FAILED(baseDev.As(&ctx->device5)) || !ctx->device5) {
        ctx->initError = "ID3D12Device5 unsupported";
        c.nativeRt = ctx;
        return ctx;
    }
    D3D12_FEATURE_DATA_D3D12_OPTIONS5 opts5{};
    if (FAILED(ctx->device5->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS5, &opts5, sizeof(opts5))) ||
        opts5.RaytracingTier < D3D12_RAYTRACING_TIER_1_1) {
        ctx->initError = "D3D12_RAYTRACING_TIER_1_1 not supported by adapter";
        c.nativeRt = ctx;
        return ctx;
    }

    D3D12_COMMAND_QUEUE_DESC qd{};
    qd.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
    qd.Priority = D3D12_COMMAND_QUEUE_PRIORITY_NORMAL;
    qd.Flags = D3D12_COMMAND_QUEUE_FLAG_NONE;
    if (FAILED(ctx->device5->CreateCommandQueue(&qd, IID_PPV_ARGS(&ctx->queue)))) {
        ctx->initError = "D3D12 DXR command queue creation failed";
        c.nativeRt = ctx;
        return ctx;
    }
    if (FAILED(ctx->device5->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT,
                                                    IID_PPV_ARGS(&ctx->allocator)))) {
        ctx->initError = "D3D12 DXR command allocator creation failed";
        c.nativeRt = ctx;
        return ctx;
    }
    if (FAILED(ctx->device5->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, ctx->allocator.Get(),
                                               nullptr, IID_PPV_ARGS(&ctx->cmdList)))) {
        ctx->initError = "D3D12 DXR GraphicsCommandList4 creation failed";
        c.nativeRt = ctx;
        return ctx;
    }
    ctx->cmdList->Close();

    if (FAILED(ctx->device5->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&ctx->fence)))) {
        ctx->initError = "D3D12 DXR fence creation failed";
        c.nativeRt = ctx;
        return ctx;
    }
    ctx->fenceEvent = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    if (!ctx->fenceEvent) {
        ctx->initError = "D3D12 DXR fence event creation failed";
        c.nativeRt = ctx;
        return ctx;
    }

    ctx->supported = true;
    c.nativeRt = ctx;
    return ctx;
}

} // namespace

RtCapabilities queryHardwareRt(Context &c) {
    auto rt = getOrInitD3D12RtContext(c);
    RtCapabilities caps{};
    if (rt && rt->supported) {
        caps.supported = 1u;
        caps.backend = 2u; // D3D12 DXR 1.1
        caps.maxInstances = 1048576u;
        caps.supportsRefit = 1u;
    }
    return caps;
}

bool buildNativeBlas(Context &c, BlasResource &blas, const std::vector<RtPartData> &parts, bool refit,
                     std::string &error) {
    auto rt = getOrInitD3D12RtContext(c);
    if (!rt || !rt->supported) {
        error = rt && !rt->initError.empty() ? rt->initError : "D3D12 DXR 1.1 unavailable";
        return false;
    }

    auto state = std::static_pointer_cast<D3D12BlasState>(blas.nativeRt);
    if (!state) {
        state = std::make_shared<D3D12BlasState>();
        state->allowUpdate = (blas.flags & kTreeAllowUpdate) != 0u;
        blas.nativeRt = state;
    }

    const size_t nParts = parts.size();
    state->vertexBufs.resize(nParts);
    state->indexBufs.resize(nParts);
    std::vector<U> triCounts(nParts, 0u);
    std::vector<D3D12_RAYTRACING_GEOMETRY_DESC> geoms;
    geoms.reserve(nParts);

    for (size_t i = 0; i < nParts; ++i) {
        const auto &p = parts[i];
        const U triCount = p.indices ? (p.indexCount / 3u) : (p.vertexCount / 3u);
        triCounts[i] = triCount;
        if (triCount == 0u || !p.vertexBytes || p.vertexByteSize == 0u)
            continue;

        if (!state->vertexBufs[i] || state->vertexBufs[i]->GetDesc().Width < p.vertexByteSize) {
            state->vertexBufs[i] = createD3D12Buffer(rt->device5.Get(), p.vertexByteSize,
                                                     D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE,
                                                     D3D12_RESOURCE_STATE_GENERIC_READ);
            if (!state->vertexBufs[i]) {
                error = "D3D12 DXR BLAS vertex upload buffer allocation failed";
                return false;
            }
        }
        if (!uploadToBuffer(state->vertexBufs[i].Get(), p.vertexBytes, p.vertexByteSize)) {
            error = "D3D12 DXR BLAS vertex upload failed";
            return false;
        }

        D3D12_RAYTRACING_GEOMETRY_DESC gd{};
        gd.Type = D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES;
        gd.Flags = p.opaque ? D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE : D3D12_RAYTRACING_GEOMETRY_FLAG_NONE;
        gd.Triangles.VertexFormat = mapDxrVertexFormat(p.vertexFormat);
        gd.Triangles.VertexCount = p.vertexCount;
        gd.Triangles.VertexBuffer.StartAddress = state->vertexBufs[i]->GetGPUVirtualAddress();
        gd.Triangles.VertexBuffer.StrideInBytes = p.vertexStride;

        if (p.indices && p.indexCount >= 3u) {
            const size_t ibBytes = size_t(p.indexCount) * sizeof(uint32_t);
            if (!state->indexBufs[i] || state->indexBufs[i]->GetDesc().Width < ibBytes) {
                state->indexBufs[i] = createD3D12Buffer(rt->device5.Get(), ibBytes, D3D12_HEAP_TYPE_UPLOAD,
                                                        D3D12_RESOURCE_FLAG_NONE,
                                                        D3D12_RESOURCE_STATE_GENERIC_READ);
                if (!state->indexBufs[i]) {
                    error = "D3D12 DXR BLAS index upload buffer allocation failed";
                    return false;
                }
            }
            if (!uploadToBuffer(state->indexBufs[i].Get(), p.indices, ibBytes)) {
                error = "D3D12 DXR BLAS index upload failed";
                return false;
            }
            gd.Triangles.IndexFormat = DXGI_FORMAT_R32_UINT;
            gd.Triangles.IndexCount = p.indexCount;
            gd.Triangles.IndexBuffer = state->indexBufs[i]->GetGPUVirtualAddress();
        } else {
            gd.Triangles.IndexFormat = DXGI_FORMAT_UNKNOWN;
            gd.Triangles.IndexCount = 0;
            gd.Triangles.IndexBuffer = 0;
        }
        geoms.push_back(gd);
    }

    if (geoms.empty()) {
        blas.hwrtActive = true;
        blas.hwrtBackend = 2u;
        blas.nativeHandle = state->gpuVA;
        return true;
    }

    const bool wantRefit = refit && state->resultBuf && state->allowUpdate && state->partTriCounts == triCounts;

    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS inputs{};
    inputs.Type = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL;
    inputs.DescsLayout = D3D12_ELEMENTS_LAYOUT_ARRAY;
    inputs.NumDescs = static_cast<UINT>(geoms.size());
    inputs.pGeometryDescs = geoms.data();
    inputs.Flags = mapDxrBuildFlags(blas.flags, wantRefit);

    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO prebuild{};
    rt->device5->GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &prebuild);

    const bool canRefit = wantRefit && state->resultSize >= prebuild.ResultDataMaxSizeInBytes;
    if (!canRefit && wantRefit) {
        inputs.Flags = mapDxrBuildFlags(blas.flags, false);
        rt->device5->GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &prebuild);
    }

    const UINT64 needResult = std::max<UINT64>(prebuild.ResultDataMaxSizeInBytes, 256ull);
    const UINT64 needScratch = std::max<UINT64>(
        canRefit ? prebuild.UpdateScratchDataSizeInBytes : prebuild.ScratchDataSizeInBytes, 256ull);

    if (!state->resultBuf || state->resultSize < needResult) {
        state->resultBuf = createD3D12Buffer(rt->device5.Get(), needResult, D3D12_HEAP_TYPE_DEFAULT,
                                             D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                                             D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE);
        if (!state->resultBuf) {
            error = "D3D12 DXR BLAS result buffer allocation failed";
            return false;
        }
        state->resultSize = needResult;
    }
    if (!state->scratchBuf || state->scratchSize < needScratch) {
        state->scratchBuf = createD3D12Buffer(rt->device5.Get(), needScratch, D3D12_HEAP_TYPE_DEFAULT,
                                              D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                                              D3D12_RESOURCE_STATE_COMMON);
        if (!state->scratchBuf) {
            error = "D3D12 DXR BLAS scratch buffer allocation failed";
            return false;
        }
        state->scratchSize = needScratch;
    }

    if (!rt->resetCmdList(error))
        return false;

    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC buildDesc{};
    buildDesc.DestAccelerationStructureData = state->resultBuf->GetGPUVirtualAddress();
    buildDesc.Inputs = inputs;
    buildDesc.SourceAccelerationStructureData = canRefit ? state->resultBuf->GetGPUVirtualAddress() : 0ull;
    buildDesc.ScratchAccelerationStructureData = state->scratchBuf->GetGPUVirtualAddress();
    rt->cmdList->BuildRaytracingAccelerationStructure(&buildDesc, 0, nullptr);

    D3D12_RESOURCE_BARRIER uav{};
    uav.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
    uav.UAV.pResource = state->resultBuf.Get();
    rt->cmdList->ResourceBarrier(1, &uav);

    if (!rt->executeAndWait(error))
        return false;

    state->partTriCounts = std::move(triCounts);
    state->gpuVA = static_cast<Q>(state->resultBuf->GetGPUVirtualAddress());
    blas.hwrtActive = true;
    blas.hwrtBackend = 2u;
    blas.nativeHandle = state->gpuVA;
    return true;
}

bool buildNativeTlas(Context &c, TlasResource &tlas, U used,
                     const std::vector<std::shared_ptr<BlasResource>> &uniqueBlas,
                     const std::vector<U> &slotBlasIdx, bool refit, std::string &error) {
    auto rt = getOrInitD3D12RtContext(c);
    if (!rt || !rt->supported) {
        error = rt && !rt->initError.empty() ? rt->initError : "D3D12 DXR 1.1 unavailable";
        return false;
    }

    auto state = std::static_pointer_cast<D3D12TlasState>(tlas.nativeRt);
    if (!state) {
        state = std::make_shared<D3D12TlasState>();
        state->allowUpdate = (tlas.flags & kTreeAllowUpdate) != 0u;
        tlas.nativeRt = state;
    }

    if (used == 0u) {
        state->empty = true;
        state->builtInstanceCount = 0u;
        state->referencedBlasIds.clear();
        state->referencedBlasVAs.clear();
        tlas.hwrtActive = true;
        tlas.hwrtBackend = 2u;
        tlas.nativeHandle = state->gpuVA;
        return true;
    }

    std::vector<U> blasIds;
    std::vector<Q> blasVAs;
    blasIds.reserve(uniqueBlas.size());
    blasVAs.reserve(uniqueBlas.size());
    for (const auto &b : uniqueBlas) {
        auto bs = std::static_pointer_cast<D3D12BlasState>(b->nativeRt);
        if (!bs || !bs->resultBuf) {
            error = "D3D12 DXR TLAS references a BLAS without a built acceleration structure";
            return false;
        }
        blasIds.push_back(b->id);
        blasVAs.push_back(bs->gpuVA);
    }

    const UINT64 instBytes = UINT64(used) * sizeof(D3D12_RAYTRACING_INSTANCE_DESC);
    if (!state->instanceBuf || state->instanceCapBytes < instBytes) {
        const UINT64 allocBytes =
            std::max<UINT64>(instBytes, UINT64(tlas.maxInstances) * sizeof(D3D12_RAYTRACING_INSTANCE_DESC));
        state->instanceBuf = createD3D12Buffer(rt->device5.Get(), allocBytes, D3D12_HEAP_TYPE_UPLOAD,
                                               D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        if (!state->instanceBuf) {
            error = "D3D12 DXR TLAS instance upload buffer allocation failed";
            return false;
        }
        state->instanceCapBytes = allocBytes;
    }

    std::vector<D3D12_RAYTRACING_INSTANCE_DESC> descs(used);
    for (U i = 0; i < used; ++i) {
        const auto &slot = tlas.slots[i];
        auto &d = descs[i];
        std::memset(&d, 0, sizeof(d));
        for (int r = 0; r < 3; ++r) {
            for (int col = 0; col < 4; ++col)
                d.Transform[r][col] = slot.rows[r * 4 + col];
        }
        d.InstanceID = slot.custom & 0x00ffffffu;
        d.InstanceMask = slot.mask & 0xffu;
        d.InstanceContributionToHitGroupIndex = 0u;
        d.Flags = D3D12_RAYTRACING_INSTANCE_FLAG_TRIANGLE_FRONT_COUNTERCLOCKWISE;
        d.AccelerationStructure = blasVAs[slotBlasIdx[i]];
    }
    if (!uploadToBuffer(state->instanceBuf.Get(), descs.data(), size_t(instBytes))) {
        error = "D3D12 DXR TLAS instance upload failed";
        return false;
    }

    const bool sameTopology =
        (blasIds == state->referencedBlasIds) && (blasVAs == state->referencedBlasVAs);
    const bool wantRefit = refit && !state->empty && state->resultBuf && state->allowUpdate &&
                           used == state->builtInstanceCount && sameTopology;

    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS inputs{};
    inputs.Type = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL;
    inputs.DescsLayout = D3D12_ELEMENTS_LAYOUT_ARRAY;
    inputs.NumDescs = used;
    inputs.InstanceDescs = state->instanceBuf->GetGPUVirtualAddress();
    inputs.Flags = mapDxrBuildFlags(tlas.flags, wantRefit);

    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO prebuild{};
    rt->device5->GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &prebuild);

    const bool canRefit = wantRefit && state->resultSize >= prebuild.ResultDataMaxSizeInBytes;
    if (!canRefit && wantRefit) {
        inputs.Flags = mapDxrBuildFlags(tlas.flags, false);
        rt->device5->GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &prebuild);
    }

    const UINT64 needResult = std::max<UINT64>(prebuild.ResultDataMaxSizeInBytes, 256ull);
    const UINT64 needScratch = std::max<UINT64>(
        canRefit ? prebuild.UpdateScratchDataSizeInBytes : prebuild.ScratchDataSizeInBytes, 256ull);

    if (!state->resultBuf || state->resultSize < needResult) {
        state->resultBuf = createD3D12Buffer(rt->device5.Get(), needResult, D3D12_HEAP_TYPE_DEFAULT,
                                             D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                                             D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE);
        if (!state->resultBuf) {
            error = "D3D12 DXR TLAS result buffer allocation failed";
            return false;
        }
        state->resultSize = needResult;
    }
    if (!state->scratchBuf || state->scratchSize < needScratch) {
        state->scratchBuf = createD3D12Buffer(rt->device5.Get(), needScratch, D3D12_HEAP_TYPE_DEFAULT,
                                              D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                                              D3D12_RESOURCE_STATE_COMMON);
        if (!state->scratchBuf) {
            error = "D3D12 DXR TLAS scratch buffer allocation failed";
            return false;
        }
        state->scratchSize = needScratch;
    }

    if (!rt->resetCmdList(error))
        return false;

    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC buildDesc{};
    buildDesc.DestAccelerationStructureData = state->resultBuf->GetGPUVirtualAddress();
    buildDesc.Inputs = inputs;
    buildDesc.SourceAccelerationStructureData = canRefit ? state->resultBuf->GetGPUVirtualAddress() : 0ull;
    buildDesc.ScratchAccelerationStructureData = state->scratchBuf->GetGPUVirtualAddress();
    rt->cmdList->BuildRaytracingAccelerationStructure(&buildDesc, 0, nullptr);

    D3D12_RESOURCE_BARRIER uav{};
    uav.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
    uav.UAV.pResource = state->resultBuf.Get();
    rt->cmdList->ResourceBarrier(1, &uav);

    if (!rt->executeAndWait(error))
        return false;

    state->referencedBlasIds = std::move(blasIds);
    state->referencedBlasVAs = std::move(blasVAs);
    state->builtInstanceCount = used;
    state->empty = false;
    state->gpuVA = static_cast<Q>(state->resultBuf->GetGPUVirtualAddress());
    tlas.hwrtActive = true;
    tlas.hwrtBackend = 2u;
    tlas.nativeHandle = state->gpuVA;
    return true;
}

bool traceHardwareRays(Context &, const TlasResource &, const RtRayInput *, RtRayHit *, U, std::string &) {
    // D3D12 DXR 1.1 BLAS/TLAS acceleration structures are built & refit natively on ID3D12Device5.
    // Host-side ray trace queries delegate to rt.cpp's exact Triangle BVH2 Möller-Trumbore fallback
    // so zero external DXIL shader compiler runtime is required for pe_wgpu_rt_trace_rays.
    return false;
}

} // namespace pe::platform
