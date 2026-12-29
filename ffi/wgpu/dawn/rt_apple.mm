#include "device.hpp"
#include <dawn/native/MetalBackend.h>
#import <Metal/Metal.h>
#include <algorithm>
#include <cmath>
#include <cstring>

namespace pe::platform {

namespace {

constexpr U kTreeAllowUpdate = 1u;
constexpr U kTreeFastTrace = 4u;
constexpr U kTreeFastBuild = 8u;
constexpr U kTreeLowMemory = 16u;

// Real Apple Silicon Metal Hardware Ray-Query Compute Kernel using
// metal::raytracing::intersector<triangle_data, instancing> against a live
// MTLAccelerationStructure TLAS (with per-instance UserID / custom_data).
static const char *kMslHwrtTraceKernel = R"(
#include <metal_stdlib>
using namespace metal;
using namespace metal::raytracing;

struct RtRayInput {
    float ox, oy, oz, tmin;
    float dx, dy, dz, tmax;
    uint mask;
    uint flags;
    uint pad0, pad1;
};

struct RtRayHit {
    float t;
    float u;
    float v;
    uint hit;
    uint instanceIndex;
    uint instanceCustom;
    uint primitiveIndex;
    uint geometryIndex;
    uint frontFacing;
    uint backend;
    uint pad0, pad1;
};

struct TraceParams {
    uint rayCount;
    uint pad0, pad1, pad2;
};

kernel void pe_hwrt_trace_rays(
    constant TraceParams &params [[buffer(0)]],
    device const RtRayInput *rays [[buffer(1)]],
    device RtRayHit *hits [[buffer(2)]],
    instance_acceleration_structure tlas [[buffer(3)]],
    uint tid [[thread_position_in_grid]])
{
    if (tid >= params.rayCount) {
        return;
    }

    RtRayInput inRay = rays[tid];
    ray r;
    r.origin = float3(inRay.ox, inRay.oy, inRay.oz);
    r.direction = float3(inRay.dx, inRay.dy, inRay.dz);
    r.min_distance = inRay.tmin;
    r.max_distance = inRay.tmax;

    intersector<triangle_data, instancing> inter;
    inter.assume_geometry_type(geometry_type::triangle);
    inter.force_opacity(forced_opacity::opaque);
    if ((inRay.flags & 1u) != 0u) {
        inter.accept_any_intersection(true);
    }
    if ((inRay.flags & 2u) != 0u) {
        inter.set_triangle_cull_mode(triangle_cull_mode::back);
    } else {
        inter.set_triangle_cull_mode(triangle_cull_mode::none);
    }

    auto res = inter.intersect(r, tlas, inRay.mask);

    RtRayHit out;
    out.backend = 1u;
    out.pad0 = 0u;
    out.pad1 = 0u;
    if (res.type == intersection_type::triangle) {
        out.hit = 1u;
        out.t = res.distance;
        out.u = res.triangle_barycentric_coord.x;
        out.v = res.triangle_barycentric_coord.y;
        out.instanceIndex = res.instance_id;
        out.instanceCustom = res.user_instance_id;
        out.primitiveIndex = res.primitive_id;
        out.geometryIndex = res.geometry_id;
        out.frontFacing = res.triangle_front_facing ? 1u : 0u;
    } else {
        out.hit = 0u;
        out.t = inRay.tmax;
        out.u = 0.0f;
        out.v = 0.0f;
        out.instanceIndex = 0xffffffffu;
        out.instanceCustom = 0u;
        out.primitiveIndex = 0xffffffffu;
        out.geometryIndex = 0xffffffffu;
        out.frontFacing = 0u;
    }
    hits[tid] = out;
}
)";

struct MetalRtContext {
    id<MTLDevice> device = nil;
    id<MTLCommandQueue> queue = nil;
    id<MTLComputePipelineState> tracePipeline = nil;
    bool supportsRaytracing = false;
    std::string initError;
};

struct MetalBlasState {
    id<MTLAccelerationStructure> accel = nil;
    id<MTLBuffer> buildScratch = nil;
    id<MTLBuffer> refitScratch = nil;
    NSMutableArray<id<MTLBuffer>> *vertexBuffers = nil;
    NSMutableArray<id> *indexBuffers = nil; // id<MTLBuffer> or NSNull
    std::vector<U> partTriCounts;
    bool allowUpdate = false;
    Q gpuResourceId = 0;
};

struct MetalTlasState {
    id<MTLAccelerationStructure> accel = nil;
    id<MTLBuffer> instanceBuffer = nil;
    id<MTLBuffer> buildScratch = nil;
    id<MTLBuffer> refitScratch = nil;
    NSArray<id<MTLAccelerationStructure>> *referencedBlas = nil;
    std::vector<U> referencedBlasIds;
    std::vector<Q> referencedBlasHandles;
    U builtInstanceCount = 0;
    bool allowUpdate = false;
    bool empty = true;
    Q gpuResourceId = 0;
    id<MTLBuffer> rayBuf = nil;
    id<MTLBuffer> hitBuf = nil;
};

std::shared_ptr<MetalRtContext> getOrInitMetalRtContext(Context &c) {
    if (c.nativeRt)
        return std::static_pointer_cast<MetalRtContext>(c.nativeRt);

    auto ctx = std::make_shared<MetalRtContext>();
    if (!c.device) {
        c.nativeRt = ctx;
        return ctx;
    }
    id<MTLDevice> mtlDev = dawn::native::metal::GetMTLDevice(c.device.Get());
    if (!mtlDev || !mtlDev.supportsRaytracing) {
        c.nativeRt = ctx;
        return ctx;
    }
    ctx->device = mtlDev;
    ctx->queue = [mtlDev newCommandQueue];
    if (!ctx->queue) {
        ctx->initError = "Metal HWRT failed to create MTLCommandQueue";
        c.nativeRt = ctx;
        return ctx;
    }

    NSError *nsErr = nil;
    NSString *src = [NSString stringWithUTF8String:kMslHwrtTraceKernel];
    id<MTLLibrary> lib = [mtlDev newLibraryWithSource:src options:nil error:&nsErr];
    if (!lib) {
        ctx->initError = nsErr ? std::string(nsErr.localizedDescription.UTF8String)
                               : "Metal HWRT shader library compilation failed";
        c.nativeRt = ctx;
        return ctx;
    }
    id<MTLFunction> fn = [lib newFunctionWithName:@"pe_hwrt_trace_rays"];
    if (!fn) {
        ctx->initError = "Metal HWRT pe_hwrt_trace_rays function missing";
        c.nativeRt = ctx;
        return ctx;
    }
    ctx->tracePipeline = [mtlDev newComputePipelineStateWithFunction:fn error:&nsErr];
    if (!ctx->tracePipeline) {
        ctx->initError = nsErr ? std::string(nsErr.localizedDescription.UTF8String)
                               : "Metal HWRT compute pipeline creation failed";
        c.nativeRt = ctx;
        return ctx;
    }

    ctx->supportsRaytracing = true;
    c.nativeRt = ctx;
    return ctx;
}

MTLAccelerationStructureUsage mapUsageFlags(U flags) {
    MTLAccelerationStructureUsage u = MTLAccelerationStructureUsageNone;
    if (flags & kTreeAllowUpdate)
        u |= MTLAccelerationStructureUsageRefit;
    if (flags & kTreeFastBuild)
        u |= MTLAccelerationStructureUsagePreferFastBuild;
    if (@available(macOS 26.0, *)) {
        if (flags & kTreeFastTrace)
            u |= MTLAccelerationStructureUsagePreferFastIntersection;
        if (flags & kTreeLowMemory)
            u |= MTLAccelerationStructureUsageMinimizeMemory;
    }
    return u;
}

MTLAttributeFormat mapVertexAttrFormat(U fmtCode) {
    // ATTR_FLOAT32X3=16, ATTR_FLOAT32X4=17 -> Float3 (position xyz at stride),
    // ATTR_FLOAT16X4=13 -> Half3, ATTR_FLOAT32X2=15 -> Float2.
    if (fmtCode == 13u)
        return MTLAttributeFormatHalf3;
    if (fmtCode == 15u)
        return MTLAttributeFormatFloat2;
    return MTLAttributeFormatFloat3;
}

Q accelHandle(id<MTLAccelerationStructure> accel) {
    if (!accel)
        return 0;
    Q rid = static_cast<Q>(accel.gpuResourceID._impl);
    if (rid != 0)
        return rid;
    return static_cast<Q>(reinterpret_cast<uintptr_t>((__bridge void *)accel));
}

} // namespace

RtCapabilities queryHardwareRt(Context &c) {
    @autoreleasepool {
        auto rt = getOrInitMetalRtContext(c);
        RtCapabilities caps{};
        if (rt && rt->supportsRaytracing) {
            caps.supported = 1u;
            caps.backend = 1u; // Metal HWRT
            caps.maxInstances = 1048576u;
            caps.supportsRefit = 1u;
        }
        return caps;
    }
}

bool buildNativeBlas(Context &c, BlasResource &blas, const std::vector<RtPartData> &parts, bool refit,
                     std::string &error) {
    @autoreleasepool {
        auto rt = getOrInitMetalRtContext(c);
        if (!rt || !rt->supportsRaytracing) {
            error = rt && !rt->initError.empty() ? rt->initError : "Metal raytracing unavailable";
            return false;
        }

        auto state = std::static_pointer_cast<MetalBlasState>(blas.nativeRt);
        if (!state) {
            state = std::make_shared<MetalBlasState>();
            state->vertexBuffers = [NSMutableArray array];
            state->indexBuffers = [NSMutableArray array];
            state->allowUpdate = (blas.flags & kTreeAllowUpdate) != 0u;
            blas.nativeRt = state;
        }

        const size_t nParts = parts.size();
        NSMutableArray<MTLAccelerationStructureGeometryDescriptor *> *geoms =
            [NSMutableArray arrayWithCapacity:nParts];
        std::vector<U> triCounts(nParts, 0u);
        bool anyGeometry = false;

        while (state->vertexBuffers.count < nParts)
            [state->vertexBuffers addObject:[rt->device newBufferWithLength:256 options:MTLResourceStorageModeShared]];
        while (state->indexBuffers.count < nParts)
            [state->indexBuffers addObject:[NSNull null]];

        for (size_t i = 0; i < nParts; ++i) {
            const auto &p = parts[i];
            const U triCount = p.indices ? (p.indexCount / 3u) : (p.vertexCount / 3u);
            triCounts[i] = triCount;
            if (triCount == 0u || !p.vertexBytes || p.vertexByteSize == 0u)
                continue;
            anyGeometry = true;

            // Upload/update vertex buffer in place when capacity is sufficient so refit reuses storage.
            const NSUInteger vbNeed = std::max<NSUInteger>(p.vertexByteSize, 16u);
            id<MTLBuffer> vb = state->vertexBuffers[i];
            if (!vb || vb.length < vbNeed) {
                vb = [rt->device newBufferWithLength:vbNeed options:MTLResourceStorageModeShared];
                if (!vb) {
                    error = "Metal HWRT BLAS vertex buffer allocation failed";
                    return false;
                }
                state->vertexBuffers[i] = vb;
            }
            std::memcpy(vb.contents, p.vertexBytes, p.vertexByteSize);

            id<MTLBuffer> ib = nil;
            if (p.indices && p.indexCount >= 3u) {
                const NSUInteger ibBytes = NSUInteger(p.indexCount) * sizeof(uint32_t);
                id existing = state->indexBuffers[i];
                if ([existing conformsToProtocol:@protocol(MTLBuffer)])
                    ib = (id<MTLBuffer>)existing;
                if (!ib || ib.length < ibBytes) {
                    ib = [rt->device newBufferWithLength:ibBytes options:MTLResourceStorageModeShared];
                    if (!ib) {
                        error = "Metal HWRT BLAS index buffer allocation failed";
                        return false;
                    }
                    state->indexBuffers[i] = ib;
                }
                std::memcpy(ib.contents, p.indices, ibBytes);
            } else {
                state->indexBuffers[i] = [NSNull null];
            }

            MTLAccelerationStructureTriangleGeometryDescriptor *geom =
                [MTLAccelerationStructureTriangleGeometryDescriptor descriptor];
            geom.vertexBuffer = vb;
            geom.vertexBufferOffset = 0;
            geom.vertexStride = p.vertexStride;
            geom.vertexFormat = mapVertexAttrFormat(p.vertexFormat);
            geom.triangleCount = triCount;
            if (ib) {
                geom.indexBuffer = ib;
                geom.indexBufferOffset = 0;
                geom.indexType = MTLIndexTypeUInt32;
            }
            geom.opaque = p.opaque ? YES : NO;
            geom.intersectionFunctionTableOffset = 0;
            [geoms addObject:geom];
        }

        if (!anyGeometry) {
            // Degenerate 0-triangle BLAS: keep valid state without dispatching an empty build.
            blas.hwrtActive = true;
            blas.hwrtBackend = 1u;
            blas.nativeHandle = state->gpuResourceId;
            return true;
        }

        MTLPrimitiveAccelerationStructureDescriptor *desc =
            [MTLPrimitiveAccelerationStructureDescriptor descriptor];
        desc.geometryDescriptors = geoms;
        desc.usage = mapUsageFlags(blas.flags);

        MTLAccelerationStructureSizes sizes = [rt->device accelerationStructureSizesWithDescriptor:desc];
        const NSUInteger accelSize = std::max<NSUInteger>(sizes.accelerationStructureSize, 256u);
        const NSUInteger buildScratchSize = std::max<NSUInteger>(sizes.buildScratchBufferSize, 256u);
        const NSUInteger refitScratchSize = std::max<NSUInteger>(sizes.refitScratchBufferSize, 256u);

        const bool canRefit = refit && state->accel != nil && state->allowUpdate &&
                              state->partTriCounts == triCounts && state->accel.size >= accelSize;

        if (!canRefit) {
            if (!state->accel || state->accel.size < accelSize) {
                state->accel = [rt->device newAccelerationStructureWithSize:accelSize];
                if (!state->accel) {
                    error = "Metal HWRT newAccelerationStructureWithSize (BLAS) failed";
                    return false;
                }
            }
            if (!state->buildScratch || state->buildScratch.length < buildScratchSize) {
                state->buildScratch =
                    [rt->device newBufferWithLength:buildScratchSize options:MTLResourceStorageModePrivate];
                if (!state->buildScratch) {
                    error = "Metal HWRT BLAS build scratch buffer allocation failed";
                    return false;
                }
            }
        } else {
            if (!state->refitScratch || state->refitScratch.length < refitScratchSize) {
                state->refitScratch =
                    [rt->device newBufferWithLength:refitScratchSize options:MTLResourceStorageModePrivate];
                if (!state->refitScratch) {
                    error = "Metal HWRT BLAS refit scratch buffer allocation failed";
                    return false;
                }
            }
        }

        dawn::native::metal::WaitForCommandsToBeScheduled(c.device.Get());
        id<MTLCommandBuffer> mcb = [rt->queue commandBuffer];
        if (!mcb) {
            error = "Metal HWRT BLAS commandBuffer allocation failed";
            return false;
        }
        id<MTLAccelerationStructureCommandEncoder> enc = [mcb accelerationStructureCommandEncoder];
        if (!enc) {
            error = "Metal HWRT accelerationStructureCommandEncoder creation failed";
            return false;
        }
        if (canRefit) {
            [enc refitAccelerationStructure:state->accel
                                 descriptor:desc
                                destination:state->accel
                              scratchBuffer:state->refitScratch
                        scratchBufferOffset:0];
        } else {
            [enc buildAccelerationStructure:state->accel
                                 descriptor:desc
                              scratchBuffer:state->buildScratch
                        scratchBufferOffset:0];
        }
        [enc endEncoding];
        [mcb commit];
        [mcb waitUntilCompleted];
        if (mcb.status != MTLCommandBufferStatusCompleted) {
            error = mcb.error ? std::string(mcb.error.localizedDescription.UTF8String)
                              : "Metal HWRT BLAS command buffer failed";
            return false;
        }

        state->partTriCounts = std::move(triCounts);
        state->gpuResourceId = accelHandle(state->accel);
        blas.hwrtActive = true;
        blas.hwrtBackend = 1u;
        blas.nativeHandle = state->gpuResourceId;
        return true;
    }
}

bool buildNativeTlas(Context &c, TlasResource &tlas, U used,
                     const std::vector<std::shared_ptr<BlasResource>> &uniqueBlas,
                     const std::vector<U> &slotBlasIdx, bool refit, std::string &error) {
    @autoreleasepool {
        auto rt = getOrInitMetalRtContext(c);
        if (!rt || !rt->supportsRaytracing) {
            error = rt && !rt->initError.empty() ? rt->initError : "Metal raytracing unavailable";
            return false;
        }

        auto state = std::static_pointer_cast<MetalTlasState>(tlas.nativeRt);
        if (!state) {
            state = std::make_shared<MetalTlasState>();
            state->allowUpdate = (tlas.flags & kTreeAllowUpdate) != 0u;
            tlas.nativeRt = state;
        }

        if (used == 0u) {
            state->empty = true;
            state->builtInstanceCount = 0u;
            state->referencedBlas = @[];
            state->referencedBlasIds.clear();
            state->referencedBlasHandles.clear();
            tlas.hwrtActive = true;
            tlas.hwrtBackend = 1u;
            tlas.nativeHandle = state->gpuResourceId;
            return true;
        }

        NSMutableArray<id<MTLAccelerationStructure>> *blasArray =
            [NSMutableArray arrayWithCapacity:uniqueBlas.size()];
        std::vector<U> blasIds;
        std::vector<Q> blasHandles;
        blasIds.reserve(uniqueBlas.size());
        blasHandles.reserve(uniqueBlas.size());
        for (const auto &b : uniqueBlas) {
            auto bs = std::static_pointer_cast<MetalBlasState>(b->nativeRt);
            if (!bs || !bs->accel) {
                error = "Metal HWRT TLAS references a BLAS without a built MTLAccelerationStructure";
                return false;
            }
            [blasArray addObject:bs->accel];
            blasIds.push_back(b->id);
            blasHandles.push_back(bs->gpuResourceId);
        }

        const NSUInteger instStride = sizeof(MTLAccelerationStructureUserIDInstanceDescriptor);
        const NSUInteger instBytes = NSUInteger(used) * instStride;
        if (!state->instanceBuffer || state->instanceBuffer.length < instBytes) {
            const NSUInteger allocBytes = std::max<NSUInteger>(instBytes, NSUInteger(tlas.maxInstances) * instStride);
            state->instanceBuffer = [rt->device newBufferWithLength:allocBytes options:MTLResourceStorageModeShared];
            if (!state->instanceBuffer) {
                error = "Metal HWRT TLAS instance descriptor buffer allocation failed";
                return false;
            }
        }

        auto *dst = static_cast<MTLAccelerationStructureUserIDInstanceDescriptor *>(state->instanceBuffer.contents);
        for (U i = 0; i < used; ++i) {
            const auto &slot = tlas.slots[i];
            auto &out = dst[i];
            // Convert 3x4 row-major transform (rows[0..11]) to Metal column-major MTLPackedFloat4x3.
            out.transformationMatrix.columns[0] = MTLPackedFloat3Make(slot.rows[0], slot.rows[4], slot.rows[8]);
            out.transformationMatrix.columns[1] = MTLPackedFloat3Make(slot.rows[1], slot.rows[5], slot.rows[9]);
            out.transformationMatrix.columns[2] = MTLPackedFloat3Make(slot.rows[2], slot.rows[6], slot.rows[10]);
            out.transformationMatrix.columns[3] = MTLPackedFloat3Make(slot.rows[3], slot.rows[7], slot.rows[11]);
            // In Metal ray tracing, default winding defines front-facing as dot(d, cross(e1, e2)) < 0
            // (right-handed CCW triangle facing the incoming ray, matching WebGPU / Moller-Trumbore).
            out.options = MTLAccelerationStructureInstanceOptionNone;
            out.mask = slot.mask;
            out.intersectionFunctionTableOffset = 0u;
            out.accelerationStructureIndex = slotBlasIdx[i];
            out.userID = slot.custom;
        }

        MTLInstanceAccelerationStructureDescriptor *desc =
            [MTLInstanceAccelerationStructureDescriptor descriptor];
        desc.instanceDescriptorType = MTLAccelerationStructureInstanceDescriptorTypeUserID;
        desc.instanceDescriptorBuffer = state->instanceBuffer;
        desc.instanceDescriptorBufferOffset = 0;
        desc.instanceDescriptorStride = instStride;
        desc.instanceCount = used;
        desc.instancedAccelerationStructures = blasArray;
        desc.usage = mapUsageFlags(tlas.flags);

        MTLAccelerationStructureSizes sizes = [rt->device accelerationStructureSizesWithDescriptor:desc];
        const NSUInteger accelSize = std::max<NSUInteger>(sizes.accelerationStructureSize, 256u);
        const NSUInteger buildScratchSize = std::max<NSUInteger>(sizes.buildScratchBufferSize, 256u);
        const NSUInteger refitScratchSize = std::max<NSUInteger>(sizes.refitScratchBufferSize, 256u);

        const bool sameBlasTopology =
            (blasIds == state->referencedBlasIds) && (blasHandles == state->referencedBlasHandles);
        const bool canRefit = refit && !state->empty && state->accel != nil && state->allowUpdate &&
                              used == state->builtInstanceCount && sameBlasTopology &&
                              state->accel.size >= accelSize;

        if (!canRefit) {
            if (!state->accel || state->accel.size < accelSize) {
                state->accel = [rt->device newAccelerationStructureWithSize:accelSize];
                if (!state->accel) {
                    error = "Metal HWRT newAccelerationStructureWithSize (TLAS) failed";
                    return false;
                }
            }
            if (!state->buildScratch || state->buildScratch.length < buildScratchSize) {
                state->buildScratch =
                    [rt->device newBufferWithLength:buildScratchSize options:MTLResourceStorageModePrivate];
                if (!state->buildScratch) {
                    error = "Metal HWRT TLAS build scratch buffer allocation failed";
                    return false;
                }
            }
        } else {
            if (!state->refitScratch || state->refitScratch.length < refitScratchSize) {
                state->refitScratch =
                    [rt->device newBufferWithLength:refitScratchSize options:MTLResourceStorageModePrivate];
                if (!state->refitScratch) {
                    error = "Metal HWRT TLAS refit scratch buffer allocation failed";
                    return false;
                }
            }
        }

        dawn::native::metal::WaitForCommandsToBeScheduled(c.device.Get());
        id<MTLCommandBuffer> mcb = [rt->queue commandBuffer];
        if (!mcb) {
            error = "Metal HWRT TLAS commandBuffer allocation failed";
            return false;
        }
        id<MTLAccelerationStructureCommandEncoder> enc = [mcb accelerationStructureCommandEncoder];
        if (!enc) {
            error = "Metal HWRT TLAS accelerationStructureCommandEncoder creation failed";
            return false;
        }
        if (canRefit) {
            [enc refitAccelerationStructure:state->accel
                                 descriptor:desc
                                destination:state->accel
                              scratchBuffer:state->refitScratch
                        scratchBufferOffset:0];
        } else {
            [enc buildAccelerationStructure:state->accel
                                 descriptor:desc
                              scratchBuffer:state->buildScratch
                        scratchBufferOffset:0];
        }
        [enc endEncoding];
        [mcb commit];
        [mcb waitUntilCompleted];
        if (mcb.status != MTLCommandBufferStatusCompleted) {
            error = mcb.error ? std::string(mcb.error.localizedDescription.UTF8String)
                              : "Metal HWRT TLAS command buffer failed";
            return false;
        }

        state->referencedBlas = [blasArray copy];
        state->referencedBlasIds = std::move(blasIds);
        state->referencedBlasHandles = std::move(blasHandles);
        state->builtInstanceCount = used;
        state->empty = false;
        state->gpuResourceId = accelHandle(state->accel);
        tlas.hwrtActive = true;
        tlas.hwrtBackend = 1u;
        tlas.nativeHandle = state->gpuResourceId;
        return true;
    }
}

bool traceHardwareRays(Context &c, const TlasResource &tlas, const RtRayInput *rays, RtRayHit *hits,
                       U rayCount, std::string &error) {
    @autoreleasepool {
        if (rayCount == 0u)
            return true;
        auto rt = getOrInitMetalRtContext(c);
        auto state = std::static_pointer_cast<MetalTlasState>(tlas.nativeRt);
        if (!rt || !rt->supportsRaytracing || !rt->tracePipeline || !state) {
            error = "Metal HWRT pipeline or TLAS state unavailable";
            return false;
        }
        if (state->empty || !state->accel) {
            for (U i = 0; i < rayCount; ++i) {
                hits[i] = {};
                hits[i].t = rays[i].tmax;
                hits[i].instanceIndex = 0xffffffffu;
                hits[i].primitiveIndex = 0xffffffffu;
                hits[i].geometryIndex = 0xffffffffu;
                hits[i].backend = 1u;
            }
            return true;
        }

        const NSUInteger rayBytes = NSUInteger(rayCount) * sizeof(RtRayInput);
        const NSUInteger hitBytes = NSUInteger(rayCount) * sizeof(RtRayHit);
        if (!state->rayBuf || state->rayBuf.length < rayBytes) {
            state->rayBuf = [rt->device newBufferWithLength:rayBytes options:MTLResourceStorageModeShared];
            if (!state->rayBuf) {
                error = "Metal HWRT ray input buffer allocation failed";
                return false;
            }
        }
        if (!state->hitBuf || state->hitBuf.length < hitBytes) {
            state->hitBuf = [rt->device newBufferWithLength:hitBytes options:MTLResourceStorageModeShared];
            if (!state->hitBuf) {
                error = "Metal HWRT ray hit output buffer allocation failed";
                return false;
            }
        }
        std::memcpy(state->rayBuf.contents, rays, rayBytes);

        struct TraceParams {
            U rayCount, pad0, pad1, pad2;
        } params{rayCount, 0u, 0u, 0u};

        id<MTLCommandBuffer> mcb = [rt->queue commandBuffer];
        if (!mcb) {
            error = "Metal HWRT trace commandBuffer allocation failed";
            return false;
        }
        id<MTLComputeCommandEncoder> ce = [mcb computeCommandEncoder];
        if (!ce) {
            error = "Metal HWRT computeCommandEncoder creation failed";
            return false;
        }
        [ce setComputePipelineState:rt->tracePipeline];
        [ce setBytes:&params length:sizeof(params) atIndex:0];
        [ce setBuffer:state->rayBuf offset:0 atIndex:1];
        [ce setBuffer:state->hitBuf offset:0 atIndex:2];
        [ce setAccelerationStructure:state->accel atBufferIndex:3];

        // Declare every BLAS referenced by the TLAS resident for Metal Validation & GPU paging.
        if (state->referencedBlas && state->referencedBlas.count > 0) {
            std::vector<id<MTLResource>> res(state->referencedBlas.count);
            for (NSUInteger i = 0; i < state->referencedBlas.count; ++i)
                res[i] = state->referencedBlas[i];
            [ce useResources:res.data() count:res.size() usage:MTLResourceUsageRead];
        }

        const NSUInteger tgWidth = std::min<NSUInteger>(64u, rt->tracePipeline.maxTotalThreadsPerThreadgroup);
        [ce dispatchThreads:MTLSizeMake(rayCount, 1, 1)
            threadsPerThreadgroup:MTLSizeMake(std::max<NSUInteger>(1u, tgWidth), 1, 1)];
        [ce endEncoding];
        [mcb commit];
        [mcb waitUntilCompleted];
        if (mcb.status != MTLCommandBufferStatusCompleted) {
            error = mcb.error ? std::string(mcb.error.localizedDescription.UTF8String)
                              : "Metal HWRT trace command buffer failed";
            return false;
        }

        std::memcpy(hits, state->hitBuf.contents, hitBytes);
        return true;
    }
}

} // namespace pe::platform
