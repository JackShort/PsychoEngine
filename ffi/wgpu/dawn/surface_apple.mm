#include "device.hpp"
#include <dawn/native/MetalBackend.h>
#import <IOSurface/IOSurface.h>
#import <Metal/Metal.h>
#import <MetalFX/MetalFX.h>
#include <QuartzCore/CAMetalLayer.h>
#include <cmath>
#include <cstdlib>

namespace pe::platform {

void withAutoreleasePool(void (*fn)(void *), void *ctx) {
    @autoreleasepool {
        fn(ctx);
    }
}

std::vector<BackendType> preferredBackends(U mask, U software, std::string &error) {
    if (mask && !(mask & 2)) {
        error = "Apple Silicon needs the Metal backend";
        return {};
    }
    if (software) {
        error = "No software Metal adapter";
        return {};
    }
    return {BackendType::Metal};
}

Surface createSurface(const Instance &instance, U kind, Q handleA, Q, std::string &error) {
    @autoreleasepool {
        if (kind != 1 || !handleA) {
            error = "Expected a CAMetalLayer";
            return nullptr;
        }
        SurfaceSourceMetalLayer source{};
        source.layer = reinterpret_cast<void *>(uintptr_t(handleA));
        SurfaceDescriptor d{};
        d.nextInChain = &source;
        auto surface = instance.CreateSurface(&d);
        if (!surface)
            error = "Metal surface creation failed";
        return surface;
    }
}

std::vector<std::string> runtimeSearchPaths(const uint8_t *, size_t) {
    return {};
}

bool prepareD3D12Compiler(U, const uint8_t *, size_t) {
    return true;
}

U cardKind(wgpu::AdapterType type, const Adapter &) {
    switch (type) {
    case wgpu::AdapterType::DiscreteGPU:
        return 1;
    case wgpu::AdapterType::IntegratedGPU:
        return 2; // Apple Silicon unified memory
    case wgpu::AdapterType::CPU:
        return 4;
    default:
        return 2;
    }
}

int queryCardMemory(const Context &, CardMemory *out) {
    @autoreleasepool {
        auto gpu = MTLCreateSystemDefaultDevice();
        if (!gpu)
            return -2;
        Q total = gpu.recommendedMaxWorkingSetSize;
        *out = {total, total, gpu.currentAllocatedSize, gpu.hasUnifiedMemory ? 2u : 1u, 4, 1, 1, 1, 0};
        return 0;
    }
}

int dx12RemovedReason(const Context &, U *) {
    return -2;
}

int dx12RemoveDevice(const Context &) {
    return -2;
}

std::filesystem::path cacheDirectory() {
    const char *home = std::getenv("HOME");
    if (!home || !*home)
        return {};
    return std::filesystem::path(home) / "Library" / "Caches" / "PsychoEngine" / "dawn-cache";
}

bool atomicRename(const std::filesystem::path &from, const std::filesystem::path &to) {
    std::error_code ec;
    std::filesystem::rename(from, to, ec);
    return !ec;
}

// ---------------------------------------------------------------------------
// Native Apple Silicon MetalFX (MTLFXSpatialScaler + MTLFXTemporalScaler)
// Zero-copy GPU-resident IOSurface bridge via Dawn SharedTextureMemoryIOSurface
// synchronized with hardware MTLSharedEvent fences.
// ---------------------------------------------------------------------------
namespace {

struct MetalQueueHolder {
    id<MTLCommandQueue> queue = nil;
};

id<MTLCommandQueue> getMetalUpscalerQueue(Context &c, id<MTLDevice> mtlDev) {
    if (!c.metalUpscalerQueue) {
        auto holder = std::make_shared<MetalQueueHolder>();
        holder->queue = [mtlDev newCommandQueue];
        c.metalUpscalerQueue = std::move(holder);
    }
    return std::static_pointer_cast<MetalQueueHolder>(c.metalUpscalerQueue)->queue;
}

bool mapIOSurfaceFormat(TextureFormat fmt, MTLPixelFormat &mtlFmt, uint32_t &fourcc, uint32_t &bpp) {
    switch (fmt) {
    case TextureFormat::BGRA8Unorm:
        mtlFmt = MTLPixelFormatBGRA8Unorm;
        fourcc = 0x42475241u; // 'BGRA'
        bpp = 4;
        return true;
    case TextureFormat::BGRA8UnormSrgb:
        mtlFmt = MTLPixelFormatBGRA8Unorm_sRGB;
        fourcc = 0x42475241u;
        bpp = 4;
        return true;
    case TextureFormat::RGBA8Unorm:
        mtlFmt = MTLPixelFormatRGBA8Unorm;
        fourcc = 0x52474241u; // 'RGBA'
        bpp = 4;
        return true;
    case TextureFormat::RGBA8UnormSrgb:
        mtlFmt = MTLPixelFormatRGBA8Unorm_sRGB;
        fourcc = 0x52474241u;
        bpp = 4;
        return true;
    case TextureFormat::RGBA16Float:
        mtlFmt = MTLPixelFormatRGBA16Float;
        fourcc = 0x52476841u; // 'RGhA'
        bpp = 8;
        return true;
    case TextureFormat::RGB10A2Unorm:
        mtlFmt = MTLPixelFormatRGB10A2Unorm;
        fourcc = 0x6c313072u; // 'l10r'
        bpp = 4;
        return true;
    case TextureFormat::RG16Float:
        mtlFmt = MTLPixelFormatRG16Float;
        fourcc = 0x32433068u; // '2C0h'
        bpp = 4;
        return true;
    case TextureFormat::R16Float:
        mtlFmt = MTLPixelFormatR16Float;
        fourcc = 0x4c303068u; // 'L00h'
        bpp = 2;
        return true;
    case TextureFormat::RG8Unorm:
        mtlFmt = MTLPixelFormatRG8Unorm;
        fourcc = 0x32433038u; // '2C08'
        bpp = 2;
        return true;
    case TextureFormat::R8Unorm:
        mtlFmt = MTLPixelFormatR8Unorm;
        fourcc = 0x4c303038u; // 'L008'
        bpp = 1;
        return true;
    default:
        return false;
    }
}

struct IOSurfaceBridge {
    IOSurfaceRef surface = nullptr;
    SharedTextureMemory stm;
    Texture dawnTex;
    TextureView dawnView;
    id<MTLTexture> mtlShared = nil;
    id<MTLTexture> mtlPrivate = nil;
    U width = 0, height = 0;

    ~IOSurfaceBridge() {
        dawnView = nullptr;
        dawnTex = nullptr;
        stm = nullptr;
        mtlShared = nil;
        mtlPrivate = nil;
        if (surface) {
            CFRelease(surface);
            surface = nullptr;
        }
    }
};

bool initBridge(Context &c, id<MTLDevice> mtlDev, IOSurfaceBridge &b, U w, U h, TextureFormat dawnFmt,
                MTLPixelFormat sharedMtlFmt, MTLPixelFormat privMtlFmt, uint32_t fourcc, uint32_t bpp,
                TextureUsage dawnUsage, MTLTextureUsage privUsage, bool needPrivate) {
    @autoreleasepool {
        NSDictionary *props = @{
            (id)kIOSurfaceWidth : @(w),
            (id)kIOSurfaceHeight : @(h),
            (id)kIOSurfaceBytesPerElement : @(bpp),
            (id)kIOSurfacePixelFormat : @(fourcc),
        };
        b.surface = IOSurfaceCreate((__bridge CFDictionaryRef)props);
        if (!b.surface)
            return false;

        SharedTextureMemoryIOSurfaceDescriptor ioDesc{};
        ioDesc.ioSurface = b.surface;
        ioDesc.allowStorageBinding = (dawnUsage & TextureUsage::StorageBinding) != TextureUsage::None;
        SharedTextureMemoryDescriptor stmDesc{};
        stmDesc.nextInChain = &ioDesc;
        b.stm = c.device.ImportSharedTextureMemory(&stmDesc);
        if (!b.stm)
            return false;

        TextureDescriptor td{};
        td.size = {w, h, 1};
        td.format = dawnFmt;
        td.usage = dawnUsage;
        b.dawnTex = b.stm.CreateTexture(&td);
        if (!b.dawnTex)
            return false;
        if ((dawnUsage & TextureUsage::StorageBinding) != TextureUsage::None)
            b.dawnView = b.dawnTex.CreateView();

        MTLTextureDescriptor *sd = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:sharedMtlFmt
                                                                                      width:w
                                                                                     height:h
                                                                                  mipmapped:NO];
        sd.storageMode = MTLStorageModeShared;
        sd.usage = MTLTextureUsageShaderRead | MTLTextureUsageRenderTarget;
        b.mtlShared = [mtlDev newTextureWithDescriptor:sd iosurface:b.surface plane:0];
        if (!b.mtlShared)
            return false;

        if (needPrivate) {
            MTLTextureDescriptor *pd = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:privMtlFmt
                                                                                          width:w
                                                                                         height:h
                                                                                      mipmapped:NO];
            pd.storageMode = MTLStorageModePrivate;
            pd.usage = privUsage;
            b.mtlPrivate = [mtlDev newTextureWithDescriptor:pd];
            if (!b.mtlPrivate)
                return false;
        }
        b.width = w;
        b.height = h;
        return true;
    }
}

// Packs IEEE-754 f32 depth from Dawn `texture_depth_2d` or `texture_2d<f32>` bit-for-bit into
// an RGBA8Unorm IOSurface (4 bytes per texel = exact little-endian f32 bits).
static const char *kDawnDepthPackWgslDepth = R"(
@group(0) @binding(0) var src_depth: texture_depth_2d;
@group(0) @binding(1) var dst_packed: texture_storage_2d<rgba8unorm, write>;
@compute @workgroup_size(8, 8) fn pack_depth(@builtin(global_invocation_id) id: vec3u) {
    let dim = textureDimensions(dst_packed);
    if (id.x >= dim.x || id.y >= dim.y) { return; }
    let d = textureLoad(src_depth, vec2i(id.xy), 0);
    let b = bitcast<u32>(d);
    let c = vec4f(
        f32(b & 255u) / 255.0,
        f32((b >> 8u) & 255u) / 255.0,
        f32((b >> 16u) & 255u) / 255.0,
        f32((b >> 24u) & 255u) / 255.0
    );
    textureStore(dst_packed, vec2i(id.xy), c);
}
)";

static const char *kDawnDepthPackWgslFloat = R"(
@group(0) @binding(0) var src_depth: texture_2d<f32>;
@group(0) @binding(1) var dst_packed: texture_storage_2d<rgba8unorm, write>;
@compute @workgroup_size(8, 8) fn pack_depth(@builtin(global_invocation_id) id: vec3u) {
    let dim = textureDimensions(dst_packed);
    if (id.x >= dim.x || id.y >= dim.y) { return; }
    let d = textureLoad(src_depth, vec2i(id.xy), 0).x;
    let b = bitcast<u32>(d);
    let c = vec4f(
        f32(b & 255u) / 255.0,
        f32((b >> 8u) & 255u) / 255.0,
        f32((b >> 16u) & 255u) / 255.0,
        f32((b >> 24u) & 255u) / 255.0
    );
    textureStore(dst_packed, vec2i(id.xy), c);
}
)";

static const char *kMslUnpackDepthR32f = R"(
#include <metal_stdlib>
using namespace metal;
kernel void unpack_rgba8_to_r32f(
    texture2d<float, access::read> src [[texture(0)]],
    texture2d<float, access::write> dst [[texture(1)]],
    uint2 gid [[thread_position_in_grid]]) {
    if (gid.x >= dst.get_width() || gid.y >= dst.get_height()) return;
    float4 c = src.read(gid);
    uint b0 = uint(rint(clamp(c.x, 0.0f, 1.0f) * 255.0f));
    uint b1 = uint(rint(clamp(c.y, 0.0f, 1.0f) * 255.0f));
    uint b2 = uint(rint(clamp(c.z, 0.0f, 1.0f) * 255.0f));
    uint b3 = uint(rint(clamp(c.w, 0.0f, 1.0f) * 255.0f));
    uint bits = b0 | (b1 << 8u) | (b2 << 16u) | (b3 << 24u);
    dst.write(float4(as_type<float>(bits), 0.0f, 0.0f, 1.0f), gid);
}
)";

struct MetalFxState {
    bool temporal = false;
    bool depthNeedsPack = false;
    bool depthIsDepthTexture = false;
    bool hasMotion = false;
    id<MTLFXSpatialScaler> spatial = nil;
    id<MTLFXTemporalScaler> temporalScaler = nil;
    id<MTLComputePipelineState> unpackR32fPipe = nil;
    ComputePipeline dawnDepthPackPipe;
    IOSurfaceBridge colorIn;
    IOSurfaceBridge colorOut;
    IOSurfaceBridge depthIn;
    IOSurfaceBridge motionIn;
};

void waitEndAccessFences(id<MTLCommandBuffer> mcb, const SharedTextureMemoryEndAccessState &state) {
    for (size_t i = 0; i < state.fenceCount; ++i) {
        SharedFenceMTLSharedEventExportInfo mtlInfo{};
        SharedFenceExportInfo info{};
        info.nextInChain = &mtlInfo;
        state.fences[i].ExportInfo(&info);
        if (info.type == SharedFenceType::MTLSharedEvent && mtlInfo.sharedEvent) {
            id<MTLSharedEvent> ev = (__bridge id<MTLSharedEvent>)mtlInfo.sharedEvent;
            [mcb encodeWaitForEvent:ev value:state.signaledValues[i]];
        }
    }
}

} // namespace

U queryUpscalerFeatures(const Context &c) {
    @autoreleasepool {
        if (!c.device || !c.hasSharedIOSurface)
            return 0;
        id<MTLDevice> mtlDev = dawn::native::metal::GetMTLDevice(c.device.Get());
        if (!mtlDev)
            return 0;
        U bits = 0;
        if ([MTLFXSpatialScalerDescriptor supportsDevice:mtlDev])
            bits |= 1024u; // FEAT_UPSCALE_SPATIAL
        if ([MTLFXTemporalScalerDescriptor supportsDevice:mtlDev])
            bits |= 2048u; // FEAT_UPSCALE_TEMPORAL
        return bits;
    }
}

bool createNativeUpscaler(Context &c, UpscalerResource &u, std::string &error) {
    @autoreleasepool {
        if (!c.device || !c.hasSharedIOSurface)
            return false;
        id<MTLDevice> mtlDev = dawn::native::metal::GetMTLDevice(c.device.Get());
        if (!mtlDev)
            return false;

        const bool wantTemporal = (u.requestedKind == 2u);
        if (wantTemporal && ![MTLFXTemporalScalerDescriptor supportsDevice:mtlDev])
            return false;
        if (!wantTemporal && ![MTLFXSpatialScalerDescriptor supportsDevice:mtlDev])
            return false;

        TextureFormat colorDawnFmt = pe::format(u.colorFmt, c.format);
        // MetalFX color processing works on non-sRGB linear/perceptual storage views;
        // normalize sRGB formats cleanly to their linear storage equivalents for IOSurface bridging.
        if (colorDawnFmt == TextureFormat::BGRA8UnormSrgb)
            colorDawnFmt = TextureFormat::BGRA8Unorm;
        else if (colorDawnFmt == TextureFormat::RGBA8UnormSrgb)
            colorDawnFmt = TextureFormat::RGBA8Unorm;

        MTLPixelFormat colorMtlFmt = MTLPixelFormatInvalid;
        uint32_t colorFourcc = 0, colorBpp = 0;
        if (!mapIOSurfaceFormat(colorDawnFmt, colorMtlFmt, colorFourcc, colorBpp))
            return false;

        auto st = std::make_shared<MetalFxState>();
        st->temporal = wantTemporal;

        if (!wantTemporal) {
            MTLFXSpatialScalerDescriptor *desc = [[MTLFXSpatialScalerDescriptor alloc] init];
            desc.inputWidth = u.inW;
            desc.inputHeight = u.inH;
            desc.outputWidth = u.outW;
            desc.outputHeight = u.outH;
            desc.colorTextureFormat = colorMtlFmt;
            desc.outputTextureFormat = colorMtlFmt;
            desc.colorProcessingMode =
                u.mode == 1u   ? MTLFXSpatialScalerColorProcessingModeLinear
                : u.mode == 2u ? MTLFXSpatialScalerColorProcessingModeHDR
                               : MTLFXSpatialScalerColorProcessingModePerceptual;
            st->spatial = [desc newSpatialScalerWithDevice:mtlDev];
            if (!st->spatial) {
                error = "MTLFXSpatialScaler creation returned nil";
                return false;
            }
            const MTLTextureUsage inUsage = st->spatial.colorTextureUsage | MTLTextureUsageShaderRead;
            const MTLTextureUsage outUsage =
                st->spatial.outputTextureUsage | MTLTextureUsageShaderRead | MTLTextureUsageRenderTarget;
            if (!initBridge(c, mtlDev, st->colorIn, u.inW, u.inH, colorDawnFmt, colorMtlFmt, colorMtlFmt,
                            colorFourcc, colorBpp, TextureUsage::CopyDst | TextureUsage::TextureBinding,
                            inUsage, true))
                return false;
            if (!initBridge(c, mtlDev, st->colorOut, u.outW, u.outH, colorDawnFmt, colorMtlFmt, colorMtlFmt,
                            colorFourcc, colorBpp, TextureUsage::CopySrc | TextureUsage::TextureBinding,
                            outUsage, true))
                return false;
            u.activeProvider = 1u; // MetalFxSpatial
            u.nativeState = std::move(st);
            return true;
        }

        // Temporal MetalFX scaler (MTLFXTemporalScaler)
        TextureFormat depthDawnFmt =
            u.depthFmt == 255u ? TextureFormat::Depth32Float : pe::format(u.depthFmt, TextureFormat::Depth32Float);
        TextureFormat motionDawnFmt =
            u.motionFmt == 255u ? TextureFormat::RG16Float : pe::format(u.motionFmt, TextureFormat::RG16Float);

        MTLPixelFormat depthMtlFmt = MTLPixelFormatR32Float;
        bool depthNeedsPack = true;
        bool depthIsDepth = (depthDawnFmt == TextureFormat::Depth32Float);
        uint32_t depthFourcc = 0x52474241u, depthBpp = 4; // 'RGBA' packed IEEE-754 float
        TextureFormat depthBridgeFmt = TextureFormat::RGBA8Unorm;
        MTLPixelFormat depthSharedMtlFmt = MTLPixelFormatRGBA8Unorm;
        if (depthDawnFmt == TextureFormat::R16Float) {
            depthMtlFmt = MTLPixelFormatR16Float;
            depthSharedMtlFmt = MTLPixelFormatR16Float;
            depthBridgeFmt = TextureFormat::R16Float;
            depthFourcc = 0x4c303068u;
            depthBpp = 2;
            depthNeedsPack = false;
            depthIsDepth = false;
        }

        MTLPixelFormat motionMtlFmt = MTLPixelFormatInvalid;
        uint32_t motionFourcc = 0, motionBpp = 0;
        if (!mapIOSurfaceFormat(motionDawnFmt, motionMtlFmt, motionFourcc, motionBpp))
            return false;

        MTLFXTemporalScalerDescriptor *td = [[MTLFXTemporalScalerDescriptor alloc] init];
        td.inputWidth = u.inW;
        td.inputHeight = u.inH;
        td.outputWidth = u.outW;
        td.outputHeight = u.outH;
        td.colorTextureFormat = colorMtlFmt;
        td.depthTextureFormat = depthMtlFmt;
        td.motionTextureFormat = motionMtlFmt;
        td.outputTextureFormat = colorMtlFmt;
        td.autoExposureEnabled = YES;
        st->temporalScaler = [td newTemporalScalerWithDevice:mtlDev];
        if (!st->temporalScaler) {
            error = "MTLFXTemporalScaler creation returned nil";
            return false;
        }

        st->depthNeedsPack = depthNeedsPack;
        st->depthIsDepthTexture = depthIsDepth;
        st->hasMotion = true;

        const MTLTextureUsage colInU = st->temporalScaler.colorTextureUsage | MTLTextureUsageShaderRead;
        const MTLTextureUsage colOutU = st->temporalScaler.outputTextureUsage | MTLTextureUsageShaderRead |
                                        MTLTextureUsageShaderWrite | MTLTextureUsageRenderTarget;
        const MTLTextureUsage depU =
            st->temporalScaler.depthTextureUsage | MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite;
        const MTLTextureUsage motU = st->temporalScaler.motionTextureUsage | MTLTextureUsageShaderRead;

        if (!initBridge(c, mtlDev, st->colorIn, u.inW, u.inH, colorDawnFmt, colorMtlFmt, colorMtlFmt,
                        colorFourcc, colorBpp, TextureUsage::CopyDst | TextureUsage::TextureBinding, colInU,
                        true))
            return false;
        if (!initBridge(c, mtlDev, st->colorOut, u.outW, u.outH, colorDawnFmt, colorMtlFmt, colorMtlFmt,
                        colorFourcc, colorBpp, TextureUsage::CopySrc | TextureUsage::TextureBinding, colOutU,
                        true))
            return false;
        if (!initBridge(c, mtlDev, st->depthIn, u.inW, u.inH, depthBridgeFmt, depthSharedMtlFmt, depthMtlFmt,
                        depthFourcc, depthBpp,
                        depthNeedsPack ? (TextureUsage::StorageBinding | TextureUsage::TextureBinding)
                                       : (TextureUsage::CopyDst | TextureUsage::TextureBinding),
                        depU, true))
            return false;
        if (!initBridge(c, mtlDev, st->motionIn, u.inW, u.inH, motionDawnFmt, motionMtlFmt, motionMtlFmt,
                        motionFourcc, motionBpp, TextureUsage::CopyDst | TextureUsage::TextureBinding, motU,
                        true))
            return false;

        if (depthNeedsPack) {
            ShaderSourceWGSL wgsl{};
            wgsl.code = depthIsDepth ? kDawnDepthPackWgslDepth : kDawnDepthPackWgslFloat;
            ShaderModuleDescriptor smd{};
            smd.nextInChain = &wgsl;
            smd.label = "MetalFX depth packer";
            auto sm = c.device.CreateShaderModule(&smd);
            ComputePipelineDescriptor cpd{};
            cpd.compute.module = sm;
            cpd.compute.entryPoint = "pack_depth";
            st->dawnDepthPackPipe = c.device.CreateComputePipeline(&cpd);
            if (!st->dawnDepthPackPipe)
                return false;

            NSError *nsErr = nil;
            NSString *mslSrc = [NSString stringWithUTF8String:kMslUnpackDepthR32f];
            id<MTLLibrary> lib = [mtlDev newLibraryWithSource:mslSrc options:nil error:&nsErr];
            id<MTLFunction> fn = lib ? [lib newFunctionWithName:@"unpack_rgba8_to_r32f"] : nil;
            st->unpackR32fPipe = fn ? [mtlDev newComputePipelineStateWithFunction:fn error:&nsErr] : nil;
            if (!st->unpackR32fPipe)
                return false;
        }

        u.activeProvider = 2u; // MetalFxTemporal
        u.nativeState = std::move(st);
        return true;
    }
}

int dispatchNativeUpscaler(Job &j, UpscalerResource &u, const Texture &colorTex, const Texture &depthTex,
                           const Texture &motionTex, const Texture &, const Texture &outputTex, float jitterX,
                           float jitterY, bool reset, float) {
    @autoreleasepool {
        auto st = std::static_pointer_cast<MetalFxState>(u.nativeState);
        if (!st)
            return -1;
        auto &c = j.c;
        id<MTLDevice> mtlDev = dawn::native::metal::GetMTLDevice(c.device.Get());
        id<MTLCommandQueue> mtlQ = mtlDev ? getMetalUpscalerQueue(c, mtlDev) : nil;
        if (!mtlDev || !mtlQ)
            return j.fail("MetalFX device queue unavailable");

        // 1. Flush pending Dawn commands and copy inputs into IOSurface bridges.
        j.finish();
        SharedTextureMemoryBeginAccessDescriptor beginWrite{};
        beginWrite.initialized = false;
        if (st->colorIn.stm.BeginAccess(st->colorIn.dawnTex, &beginWrite) != Status::Success)
            return j.fail("MetalFX colorIn BeginAccess failed");
        bool depthBegan = false;
        bool motionBegan = false;
        if (st->temporal) {
            if (st->depthIn.stm.BeginAccess(st->depthIn.dawnTex, &beginWrite) != Status::Success) {
                SharedTextureMemoryEndAccessState tmp{};
                st->colorIn.stm.EndAccess(st->colorIn.dawnTex, &tmp);
                return j.fail("MetalFX depthIn BeginAccess failed");
            }
            depthBegan = true;
            if (st->motionIn.stm.BeginAccess(st->motionIn.dawnTex, &beginWrite) != Status::Success) {
                SharedTextureMemoryEndAccessState tmp{};
                st->depthIn.stm.EndAccess(st->depthIn.dawnTex, &tmp);
                st->colorIn.stm.EndAccess(st->colorIn.dawnTex, &tmp);
                return j.fail("MetalFX motionIn BeginAccess failed");
            }
            motionBegan = true;
        }

        auto enc = c.device.CreateCommandEncoder();
        Extent3D inExt{u.inW, u.inH, 1};
        {
            TexelCopyTextureInfo s{}, d{};
            s.texture = colorTex;
            d.texture = st->colorIn.dawnTex;
            enc.CopyTextureToTexture(&s, &d, &inExt);
        }
        if (st->temporal) {
            if (depthTex) {
                if (st->depthNeedsPack) {
                    auto dv = depthTex.CreateView();
                    BindGroupEntry entries[2]{};
                    entries[0].binding = 0;
                    entries[0].textureView = dv;
                    entries[1].binding = 1;
                    entries[1].textureView = st->depthIn.dawnView;
                    BindGroupDescriptor bgd{};
                    bgd.layout = st->dawnDepthPackPipe.GetBindGroupLayout(0);
                    bgd.entryCount = 2;
                    bgd.entries = entries;
                    auto bg = c.device.CreateBindGroup(&bgd);
                    auto pass = enc.BeginComputePass();
                    pass.SetPipeline(st->dawnDepthPackPipe);
                    pass.SetBindGroup(0, bg);
                    pass.DispatchWorkgroups((u.inW + 7u) / 8u, (u.inH + 7u) / 8u, 1u);
                    pass.End();
                } else {
                    TexelCopyTextureInfo s{}, d{};
                    s.texture = depthTex;
                    d.texture = st->depthIn.dawnTex;
                    enc.CopyTextureToTexture(&s, &d, &inExt);
                }
            }
            if (motionTex) {
                TexelCopyTextureInfo s{}, d{};
                s.texture = motionTex;
                d.texture = st->motionIn.dawnTex;
                enc.CopyTextureToTexture(&s, &d, &inExt);
            }
        }
        j.batch.push_back(enc.Finish());
        c.queue.Submit(j.batch.size(), j.batch.data());
        j.batch.clear();

        SharedTextureMemoryEndAccessState endColorIn{}, endDepthIn{}, endMotionIn{};
        st->colorIn.stm.EndAccess(st->colorIn.dawnTex, &endColorIn);
        if (depthBegan)
            st->depthIn.stm.EndAccess(st->depthIn.dawnTex, &endDepthIn);
        if (motionBegan)
            st->motionIn.stm.EndAccess(st->motionIn.dawnTex, &endMotionIn);

        dawn::native::metal::WaitForCommandsToBeScheduled(c.device.Get());

        // 2. Encode REAL Apple Silicon MetalFX Spatial/Temporal scaling on Metal queue.
        id<MTLCommandBuffer> mcb = [mtlQ commandBuffer];
        if (!mcb)
            return j.fail("MetalFX command buffer allocation failed");
        waitEndAccessFences(mcb, endColorIn);
        if (depthBegan)
            waitEndAccessFences(mcb, endDepthIn);
        if (motionBegan)
            waitEndAccessFences(mcb, endMotionIn);

        {
            id<MTLBlitCommandEncoder> blit = [mcb blitCommandEncoder];
            [blit copyFromTexture:st->colorIn.mtlShared
                      sourceSlice:0
                      sourceLevel:0
                     sourceOrigin:MTLOriginMake(0, 0, 0)
                       sourceSize:MTLSizeMake(u.inW, u.inH, 1)
                        toTexture:st->colorIn.mtlPrivate
                 destinationSlice:0
                 destinationLevel:0
                destinationOrigin:MTLOriginMake(0, 0, 0)];
            if (st->temporal) {
                if (!st->depthNeedsPack) {
                    [blit copyFromTexture:st->depthIn.mtlShared
                              sourceSlice:0
                              sourceLevel:0
                             sourceOrigin:MTLOriginMake(0, 0, 0)
                               sourceSize:MTLSizeMake(u.inW, u.inH, 1)
                                toTexture:st->depthIn.mtlPrivate
                         destinationSlice:0
                         destinationLevel:0
                        destinationOrigin:MTLOriginMake(0, 0, 0)];
                }
                [blit copyFromTexture:st->motionIn.mtlShared
                          sourceSlice:0
                          sourceLevel:0
                         sourceOrigin:MTLOriginMake(0, 0, 0)
                           sourceSize:MTLSizeMake(u.inW, u.inH, 1)
                            toTexture:st->motionIn.mtlPrivate
                     destinationSlice:0
                     destinationLevel:0
                    destinationOrigin:MTLOriginMake(0, 0, 0)];
            }
            [blit endEncoding];
        }

        if (st->temporal && st->depthNeedsPack) {
            id<MTLComputeCommandEncoder> ce = [mcb computeCommandEncoder];
            [ce setComputePipelineState:st->unpackR32fPipe];
            [ce setTexture:st->depthIn.mtlShared atIndex:0];
            [ce setTexture:st->depthIn.mtlPrivate atIndex:1];
            MTLSize tg = MTLSizeMake(8, 8, 1);
            MTLSize grid = MTLSizeMake((u.inW + 7u) / 8u, (u.inH + 7u) / 8u, 1);
            [ce dispatchThreadgroups:grid threadsPerThreadgroup:tg];
            [ce endEncoding];
        }

        if (!st->temporal) {
            st->spatial.colorTexture = st->colorIn.mtlPrivate;
            st->spatial.outputTexture = st->colorOut.mtlPrivate;
            st->spatial.inputContentWidth = u.inW;
            st->spatial.inputContentHeight = u.inH;
            [st->spatial encodeToCommandBuffer:mcb];
        } else {
            st->temporalScaler.colorTexture = st->colorIn.mtlPrivate;
            st->temporalScaler.depthTexture = st->depthIn.mtlPrivate;
            st->temporalScaler.motionTexture = st->motionIn.mtlPrivate;
            st->temporalScaler.outputTexture = st->colorOut.mtlPrivate;
            st->temporalScaler.inputContentWidth = u.inW;
            st->temporalScaler.inputContentHeight = u.inH;
            st->temporalScaler.depthReversed = YES;
            st->temporalScaler.motionVectorScaleX = 1.0f;
            st->temporalScaler.motionVectorScaleY = 1.0f;
            st->temporalScaler.jitterOffsetX = jitterX;
            st->temporalScaler.jitterOffsetY = jitterY;
            st->temporalScaler.reset = reset ? YES : NO;
            [st->temporalScaler encodeToCommandBuffer:mcb];
        }

        {
            id<MTLBlitCommandEncoder> blit = [mcb blitCommandEncoder];
            [blit copyFromTexture:st->colorOut.mtlPrivate
                      sourceSlice:0
                      sourceLevel:0
                     sourceOrigin:MTLOriginMake(0, 0, 0)
                       sourceSize:MTLSizeMake(u.outW, u.outH, 1)
                        toTexture:st->colorOut.mtlShared
                 destinationSlice:0
                 destinationLevel:0
                destinationOrigin:MTLOriginMake(0, 0, 0)];
            [blit endEncoding];
        }

        [mcb commit];
        [mcb waitUntilCompleted];
        if (mcb.status != MTLCommandBufferStatusCompleted)
            return j.fail("MetalFX command buffer execution failed");

        const double gpuSec = mcb.GPUEndTime - mcb.GPUStartTime;
        u.lastGpuNs = gpuSec > 0.0 ? static_cast<Q>(gpuSec * 1e9) : 1u;
        ++u.dispatches;

        // 3. Copy upscaled IOSurface back into Dawn output texture cleanly.
        SharedTextureMemoryBeginAccessDescriptor beginRead{};
        beginRead.initialized = true;
        if (st->colorOut.stm.BeginAccess(st->colorOut.dawnTex, &beginRead) != Status::Success)
            return j.fail("MetalFX colorOut BeginAccess failed");
        auto encOut = c.device.CreateCommandEncoder();
        Extent3D outExt{u.outW, u.outH, 1};
        TexelCopyTextureInfo sOut{}, dOut{};
        sOut.texture = st->colorOut.dawnTex;
        dOut.texture = outputTex;
        encOut.CopyTextureToTexture(&sOut, &dOut, &outExt);
        auto cbOut = encOut.Finish();
        c.queue.Submit(1, &cbOut);
        SharedTextureMemoryEndAccessState endOut{};
        st->colorOut.stm.EndAccess(st->colorOut.dawnTex, &endOut);
        return 0;
    }
}

} // namespace pe::platform
