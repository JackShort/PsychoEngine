#include "device.hpp"
#include <dawn/native/MetalBackend.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurface.h>
#import <Metal/Metal.h>
#import <VideoToolbox/VideoToolbox.h>
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <dlfcn.h>
#include <memory>
#include <mutex>
#include <string>

namespace pe::video_platform {

struct NativeDecoderInfo {
    U width = 0;
    U height = 0;
    U fpsNum = 60;
    U fpsDen = 1;
    Q durationNs = 0;
    U backend = 0; // 2=AppleVideoToolbox
    bool hwAccelerated = false;
    bool zeroCopyCapable = false;
};

struct NativeFrameResult {
    Q ptsNs = 0;
    U width = 0;
    U height = 0;
    bool eof = false;
    bool zeroCopyUsed = false;
    bool uploaded = false;
};

class NativeDecoder {
  public:
    virtual ~NativeDecoder() = default;
    virtual const NativeDecoderInfo &info() const = 0;
    virtual int seekTime(Q ptsNs) = 0;
    virtual int decodeFrame(Context &c, const Texture &targetTex, Q targetPtsNs,
                            NativeFrameResult &out) = 0;
};

namespace {

using namespace pe;

constexpr U kBackendAppleVideoToolbox = 2u;
constexpr Q kPtsMatchEpsilonNs = 1500000ull; // 1.5 ms rational rounding tolerance

// Dynamic Apple media framework loader so libpe_wgpu.a links with ZERO extra framework
// link flags in ffi/wgpu/package.blood while executing 100% real Apple Silicon VideoToolbox,
// AVFoundation, CoreMedia, CoreVideo, and IOSurface zero-copy Dawn Metal paths.
struct AppleMediaApi {
    bool ready = false;
    void *hAVF = nullptr;
    void *hCM = nullptr;
    void *hCV = nullptr;
    void *hVT = nullptr;

    Class clsAVURLAsset = nil;
    Class clsAVAssetReader = nil;
    Class clsAVAssetReaderTrackOutput = nil;
    Class clsAVAssetWriter = nil;
    Class clsAVAssetWriterInput = nil;
    Class clsAVAssetWriterInputPixelBufferAdaptor = nil;

    NSString *__unsafe_unretained mediaTypeVideo = nil;
    NSString *__unsafe_unretained fileTypeMp4 = nil;
    NSString *__unsafe_unretained videoCodecKey = nil;
    NSString *__unsafe_unretained videoCodecH264 = nil;
    NSString *__unsafe_unretained videoWidthKey = nil;
    NSString *__unsafe_unretained videoHeightKey = nil;
    NSString *__unsafe_unretained preferPreciseKey = nil;

    CFStringRef cvPixelFormatKey = nullptr;
    CFStringRef cvIOSurfacePropsKey = nullptr;
    CFStringRef cvMetalCompatKey = nullptr;
    CFStringRef cvWidthKey = nullptr;
    CFStringRef cvHeightKey = nullptr;

    CMTime (*pCMTimeMake)(int64_t, int32_t) = nullptr;
    Float64 (*pCMTimeGetSeconds)(CMTime) = nullptr;
    CMTimeRange (*pCMTimeRangeMake)(CMTime, CMTime) = nullptr;
    CVImageBufferRef (*pCMSampleBufferGetImageBuffer)(CMSampleBufferRef) = nullptr;
    CMTime (*pCMSampleBufferGetPresentationTimeStamp)(CMSampleBufferRef) = nullptr;
    const CMTime *pCMTimeZero = nullptr;
    const CMTime *pCMTimePosInf = nullptr;

    IOSurfaceRef (*pCVPixelBufferGetIOSurface)(CVPixelBufferRef) = nullptr;
    size_t (*pCVPixelBufferGetWidth)(CVPixelBufferRef) = nullptr;
    size_t (*pCVPixelBufferGetHeight)(CVPixelBufferRef) = nullptr;
    CVReturn (*pCVPixelBufferCreate)(CFAllocatorRef, size_t, size_t, OSType, CFDictionaryRef,
                                     CVPixelBufferRef *) = nullptr;
    CVReturn (*pCVPixelBufferLockBaseAddress)(CVPixelBufferRef, CVPixelBufferLockFlags) = nullptr;
    CVReturn (*pCVPixelBufferUnlockBaseAddress)(CVPixelBufferRef, CVPixelBufferLockFlags) = nullptr;
    void *(*pCVPixelBufferGetBaseAddress)(CVPixelBufferRef) = nullptr;
    size_t (*pCVPixelBufferGetBytesPerRow)(CVPixelBufferRef) = nullptr;

    Boolean (*pVTIsHardwareDecodeSupported)(CMVideoCodecType) = nullptr;

    template <typename T> static T loadSym(void *handle, const char *name) {
        return handle ? reinterpret_cast<T>(dlsym(handle, name)) : nullptr;
    }

    static NSString *loadNSStringConst(void *handle, const char *name, NSString *fallback) {
        auto *ptr = loadSym<NSString *__unsafe_unretained *>(handle, name);
        return (ptr && *ptr) ? *ptr : fallback;
    }

    static CFStringRef loadCFStringConst(void *handle, const char *name) {
        auto *ptr = loadSym<CFStringRef *>(handle, name);
        return ptr ? *ptr : nullptr;
    }

    static const AppleMediaApi &get() {
        static AppleMediaApi api;
        static std::once_flag once;
        std::call_once(once, []() {
            api.hCM = dlopen("/System/Library/Frameworks/CoreMedia.framework/CoreMedia",
                             RTLD_LAZY | RTLD_LOCAL);
            api.hCV = dlopen("/System/Library/Frameworks/CoreVideo.framework/CoreVideo",
                             RTLD_LAZY | RTLD_LOCAL);
            api.hVT = dlopen("/System/Library/Frameworks/VideoToolbox.framework/VideoToolbox",
                             RTLD_LAZY | RTLD_LOCAL);
            api.hAVF = dlopen("/System/Library/Frameworks/AVFoundation.framework/AVFoundation",
                              RTLD_LAZY | RTLD_LOCAL);
            if (!api.hCM || !api.hCV || !api.hAVF)
                return;

            api.clsAVURLAsset = NSClassFromString(@"AVURLAsset");
            api.clsAVAssetReader = NSClassFromString(@"AVAssetReader");
            api.clsAVAssetReaderTrackOutput = NSClassFromString(@"AVAssetReaderTrackOutput");
            api.clsAVAssetWriter = NSClassFromString(@"AVAssetWriter");
            api.clsAVAssetWriterInput = NSClassFromString(@"AVAssetWriterInput");
            api.clsAVAssetWriterInputPixelBufferAdaptor =
                NSClassFromString(@"AVAssetWriterInputPixelBufferAdaptor");

            api.mediaTypeVideo = loadNSStringConst(api.hAVF, "AVMediaTypeVideo", @"vide");
            api.fileTypeMp4 = loadNSStringConst(api.hAVF, "AVFileTypeMPEG4", @"public.mpeg-4");
            api.videoCodecKey = loadNSStringConst(api.hAVF, "AVVideoCodecKey", @"AVVideoCodecKey");
            api.videoCodecH264 = loadNSStringConst(api.hAVF, "AVVideoCodecTypeH264", @"avc1");
            api.videoWidthKey = loadNSStringConst(api.hAVF, "AVVideoWidthKey", @"AVVideoWidthKey");
            api.videoHeightKey =
                loadNSStringConst(api.hAVF, "AVVideoHeightKey", @"AVVideoHeightKey");
            api.preferPreciseKey = loadNSStringConst(
                api.hAVF, "AVURLAssetPreferPreciseDurationAndTimingKey",
                @"AVURLAssetPreferPreciseDurationAndTimingKey");

            api.cvPixelFormatKey = loadCFStringConst(api.hCV, "kCVPixelBufferPixelFormatTypeKey");
            api.cvIOSurfacePropsKey =
                loadCFStringConst(api.hCV, "kCVPixelBufferIOSurfacePropertiesKey");
            api.cvMetalCompatKey =
                loadCFStringConst(api.hCV, "kCVPixelBufferMetalCompatibilityKey");
            api.cvWidthKey = loadCFStringConst(api.hCV, "kCVPixelBufferWidthKey");
            api.cvHeightKey = loadCFStringConst(api.hCV, "kCVPixelBufferHeightKey");

            api.pCMTimeMake = loadSym<decltype(api.pCMTimeMake)>(api.hCM, "CMTimeMake");
            api.pCMTimeGetSeconds =
                loadSym<decltype(api.pCMTimeGetSeconds)>(api.hCM, "CMTimeGetSeconds");
            api.pCMTimeRangeMake =
                loadSym<decltype(api.pCMTimeRangeMake)>(api.hCM, "CMTimeRangeMake");
            api.pCMSampleBufferGetImageBuffer =
                loadSym<decltype(api.pCMSampleBufferGetImageBuffer)>(
                    api.hCM, "CMSampleBufferGetImageBuffer");
            api.pCMSampleBufferGetPresentationTimeStamp =
                loadSym<decltype(api.pCMSampleBufferGetPresentationTimeStamp)>(
                    api.hCM, "CMSampleBufferGetPresentationTimeStamp");
            api.pCMTimeZero = loadSym<const CMTime *>(api.hCM, "kCMTimeZero");
            api.pCMTimePosInf = loadSym<const CMTime *>(api.hCM, "kCMTimePositiveInfinity");

            api.pCVPixelBufferGetIOSurface = loadSym<decltype(api.pCVPixelBufferGetIOSurface)>(
                api.hCV, "CVPixelBufferGetIOSurface");
            api.pCVPixelBufferGetWidth =
                loadSym<decltype(api.pCVPixelBufferGetWidth)>(api.hCV, "CVPixelBufferGetWidth");
            api.pCVPixelBufferGetHeight =
                loadSym<decltype(api.pCVPixelBufferGetHeight)>(api.hCV, "CVPixelBufferGetHeight");
            api.pCVPixelBufferCreate =
                loadSym<decltype(api.pCVPixelBufferCreate)>(api.hCV, "CVPixelBufferCreate");
            api.pCVPixelBufferLockBaseAddress =
                loadSym<decltype(api.pCVPixelBufferLockBaseAddress)>(
                    api.hCV, "CVPixelBufferLockBaseAddress");
            api.pCVPixelBufferUnlockBaseAddress =
                loadSym<decltype(api.pCVPixelBufferUnlockBaseAddress)>(
                    api.hCV, "CVPixelBufferUnlockBaseAddress");
            api.pCVPixelBufferGetBaseAddress = loadSym<decltype(api.pCVPixelBufferGetBaseAddress)>(
                api.hCV, "CVPixelBufferGetBaseAddress");
            api.pCVPixelBufferGetBytesPerRow = loadSym<decltype(api.pCVPixelBufferGetBytesPerRow)>(
                api.hCV, "CVPixelBufferGetBytesPerRow");

            api.pVTIsHardwareDecodeSupported =
                loadSym<decltype(api.pVTIsHardwareDecodeSupported)>(api.hVT,
                                                                    "VTIsHardwareDecodeSupported");

            api.ready = api.clsAVURLAsset && api.clsAVAssetReader &&
                        api.clsAVAssetReaderTrackOutput && api.pCMTimeMake &&
                        api.pCMTimeGetSeconds && api.pCMTimeRangeMake &&
                        api.pCMSampleBufferGetImageBuffer &&
                        api.pCMSampleBufferGetPresentationTimeStamp && api.pCMTimeZero &&
                        api.pCMTimePosInf && api.pCVPixelBufferGetIOSurface &&
                        api.pCVPixelBufferGetWidth && api.pCVPixelBufferGetHeight &&
                        api.cvPixelFormatKey && api.cvIOSurfacePropsKey;
        });
        return api;
    }
};

static const char *kIosurfaceBlitWgsl = R"(
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};
@vertex fn vs_blit(@builtin(vertex_index) vi: u32) -> VsOut {
    var pts = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    let p = pts[vi];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@fragment fn fs_blit(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(src_tex, src_samp, in.uv, 0.0);
}
)";

struct GpuBlitHelper {
    ShaderModule shader;
    Sampler sampler;
    RenderPipeline pipeline;
    TextureFormat pipelineFmt = TextureFormat::Undefined;
    Texture scratchTex;
    TextureView scratchView;
    TextureFormat scratchFmt = TextureFormat::Undefined;
    U scratchW = 0;
    U scratchH = 0;

    bool ensurePipeline(Context &c, TextureFormat dstFmt) {
        if (!shader) {
            ShaderSourceWGSL wgsl{};
            wgsl.code = kIosurfaceBlitWgsl;
            ShaderModuleDescriptor smd{};
            smd.nextInChain = &wgsl;
            smd.label = "pe_video_iosurface_blit";
            shader = c.device.CreateShaderModule(&smd);
            if (!shader)
                return false;
        }
        if (!sampler) {
            SamplerDescriptor sd{};
            sd.addressModeU = AddressMode::ClampToEdge;
            sd.addressModeV = AddressMode::ClampToEdge;
            sd.magFilter = FilterMode::Linear;
            sd.minFilter = FilterMode::Linear;
            sampler = c.device.CreateSampler(&sd);
            if (!sampler)
                return false;
        }
        if (!pipeline || pipelineFmt != dstFmt) {
            ColorTargetState colorTarget{};
            colorTarget.format = dstFmt;
            colorTarget.writeMask = ColorWriteMask::All;
            FragmentState fs{};
            fs.module = shader;
            fs.entryPoint = "fs_blit";
            fs.targetCount = 1;
            fs.targets = &colorTarget;
            RenderPipelineDescriptor rpd{};
            rpd.label = "pe_video_iosurface_blit_pipe";
            rpd.vertex.module = shader;
            rpd.vertex.entryPoint = "vs_blit";
            rpd.fragment = &fs;
            rpd.primitive.topology = PrimitiveTopology::TriangleList;
            pipeline = c.device.CreateRenderPipeline(&rpd);
            pipelineFmt = dstFmt;
        }
        return bool(pipeline);
    }

    bool ensureScratch(Context &c, TextureFormat fmt, U w, U h) {
        if (scratchTex && scratchFmt == fmt && scratchW == w && scratchH == h)
            return true;
        TextureDescriptor td{};
        td.label = "pe_video_iosurface_scratch";
        td.size = {w, h, 1};
        td.format = fmt;
        td.usage = TextureUsage::RenderAttachment | TextureUsage::CopySrc;
        scratchTex = c.device.CreateTexture(&td);
        if (!scratchTex)
            return false;
        scratchView = scratchTex.CreateView();
        scratchFmt = fmt;
        scratchW = w;
        scratchH = h;
        return bool(scratchView);
    }
};

class AppleVideoToolboxDecoder final : public NativeDecoder {
    const AppleMediaApi &api_;
    NativeDecoderInfo info_{};
    AVURLAsset *asset_ = nil;
    AVAssetTrack *videoTrack_ = nil;
    AVAssetReader *reader_ = nil;
    AVAssetReaderTrackOutput *output_ = nil;
    CMSampleBufferRef currentSample_ = nullptr;
    CMSampleBufferRef nextSample_ = nullptr;
    Q currentPtsNs_ = 0;
    bool hasCurrent_ = false;
    bool readerEof_ = false;
    bool dirtyUpload_ = true;
    std::string ownedTempPath_;
    GpuBlitHelper blit_;

    void clearSamples() {
        if (currentSample_) {
            CFRelease(currentSample_);
            currentSample_ = nullptr;
        }
        if (nextSample_) {
            CFRelease(nextSample_);
            nextSample_ = nullptr;
        }
        hasCurrent_ = false;
        dirtyUpload_ = true;
    }

    void resetReaderInternal() {
        clearSamples();
        if (reader_) {
            [reader_ cancelReading];
            reader_ = nil;
        }
        output_ = nil;
        readerEof_ = false;
    }

    Q samplePtsNs(CMSampleBufferRef sb) const {
        if (!sb)
            return 0;
        const CMTime t = api_.pCMSampleBufferGetPresentationTimeStamp(sb);
        const double sec = api_.pCMTimeGetSeconds(t);
        if (!std::isfinite(sec) || sec <= 0.0)
            return 0;
        return static_cast<Q>(std::llround(sec * 1e9));
    }

    bool startReaderAt(Q startPtsNs, std::string &error) {
        @autoreleasepool {
            resetReaderInternal();
            if (!asset_ || !videoTrack_) {
                error = "AVFoundation asset or video track unavailable";
                return false;
            }
            NSError *nsErr = nil;
            AVAssetReader *r = [[api_.clsAVAssetReader alloc] initWithAsset:asset_ error:&nsErr];
            if (!r) {
                error = nsErr ? std::string(nsErr.localizedDescription.UTF8String)
                              : "AVAssetReader init failed";
                return false;
            }
            if (startPtsNs > 0) {
                const CMTime startT = api_.pCMTimeMake(static_cast<int64_t>(startPtsNs), 1000000000);
                r.timeRange = api_.pCMTimeRangeMake(startT, *api_.pCMTimePosInf);
            }
            NSMutableDictionary *settings = [NSMutableDictionary dictionary];
            settings[(__bridge id)api_.cvPixelFormatKey] = @(kCVPixelFormatType_32BGRA);
            settings[(__bridge id)api_.cvIOSurfacePropsKey] = @{};
            if (api_.cvMetalCompatKey)
                settings[(__bridge id)api_.cvMetalCompatKey] = @YES;

            AVAssetReaderTrackOutput *out =
                [[api_.clsAVAssetReaderTrackOutput alloc] initWithTrack:videoTrack_
                                                         outputSettings:settings];
            if (!out) {
                error = "AVAssetReaderTrackOutput init failed";
                return false;
            }
            out.alwaysCopiesSampleData = NO;
            if (![r canAddOutput:out]) {
                error = "AVAssetReader cannot attach video track output";
                return false;
            }
            [r addOutput:out];
            if (![r startReading]) {
                error = r.error ? std::string(r.error.localizedDescription.UTF8String)
                                : "AVAssetReader startReading failed";
                return false;
            }
            reader_ = r;
            output_ = out;
            readerEof_ = false;
            return true;
        }
    }

    CMSampleBufferRef pullNextSample() {
        @autoreleasepool {
            if (!output_ || readerEof_)
                return nullptr;
            CMSampleBufferRef sb = [output_ copyNextSampleBuffer];
            if (!sb) {
                readerEof_ = true;
                return nullptr;
            }
            return sb;
        }
    }

    bool uploadPixelBuffer(Context &c, const Texture &targetTex, CVPixelBufferRef pb,
                           bool &outZeroCopy) {
        outZeroCopy = false;
        if (!pb || !targetTex)
            return false;

        const U surfW = static_cast<U>(api_.pCVPixelBufferGetWidth(pb));
        const U surfH = static_cast<U>(api_.pCVPixelBufferGetHeight(pb));
        if (!surfW || !surfH)
            return false;

        const TextureFormat dstFmt = targetTex.GetFormat();
        const U dstW = targetTex.GetWidth();
        const U dstH = targetTex.GetHeight();

        // Primary path: ZERO-COPY IOSurfaceRef -> Dawn Metal SharedTextureMemoryIOSurface!
        IOSurfaceRef ioSurf = api_.pCVPixelBufferGetIOSurface(pb);
        if (ioSurf && c.hasSharedIOSurface && c.device) {
            SharedTextureMemoryIOSurfaceDescriptor ioDesc{};
            ioDesc.ioSurface = ioSurf;
            SharedTextureMemoryDescriptor stmDesc{};
            stmDesc.nextInChain = &ioDesc;
            SharedTextureMemory stm = c.device.ImportSharedTextureMemory(&stmDesc);
            if (stm) {
                const bool exactDirectCopy =
                    (dstFmt == TextureFormat::BGRA8Unorm) && (surfW <= dstW) && (surfH <= dstH) &&
                    ((targetTex.GetUsage() & TextureUsage::CopyDst) != TextureUsage::None);

                TextureDescriptor td{};
                td.label = "pe_video_iosurface_frame";
                td.size = {surfW, surfH, 1};
                td.format = TextureFormat::BGRA8Unorm;
                td.usage = exactDirectCopy ? (TextureUsage::CopySrc | TextureUsage::TextureBinding)
                                           : TextureUsage::TextureBinding;
                Texture srcTex = stm.CreateTexture(&td);
                if (srcTex) {
                    SharedTextureMemoryBeginAccessDescriptor beginDesc{};
                    beginDesc.initialized = true;
                    if (stm.BeginAccess(srcTex, &beginDesc) == Status::Success) {
                        bool ok = false;
                        CommandEncoder enc = c.device.CreateCommandEncoder();
                        if (enc) {
                            if (exactDirectCopy) {
                                TexelCopyTextureInfo s{}, d{};
                                s.texture = srcTex;
                                d.texture = targetTex;
                                Extent3D ext{surfW, surfH, 1};
                                enc.CopyTextureToTexture(&s, &d, &ext);
                                ok = true;
                            } else if (blit_.ensurePipeline(c, dstFmt)) {
                                const bool directRender =
                                    (targetTex.GetUsage() & TextureUsage::RenderAttachment) !=
                                    TextureUsage::None;
                                TextureView renderView;
                                if (directRender) {
                                    renderView = targetTex.CreateView();
                                } else if (blit_.ensureScratch(c, dstFmt, dstW, dstH)) {
                                    renderView = blit_.scratchView;
                                }
                                if (renderView) {
                                    TextureView srcView = srcTex.CreateView();
                                    BindGroupEntry entries[2]{};
                                    entries[0].binding = 0;
                                    entries[0].textureView = srcView;
                                    entries[1].binding = 1;
                                    entries[1].sampler = blit_.sampler;
                                    BindGroupDescriptor bgd{};
                                    bgd.layout = blit_.pipeline.GetBindGroupLayout(0);
                                    bgd.entryCount = 2;
                                    bgd.entries = entries;
                                    BindGroup bg = c.device.CreateBindGroup(&bgd);
                                    if (bg) {
                                        RenderPassColorAttachment colorAtt{};
                                        colorAtt.view = renderView;
                                        colorAtt.loadOp = LoadOp::Clear;
                                        colorAtt.storeOp = StoreOp::Store;
                                        colorAtt.clearValue = {0.0, 0.0, 0.0, 1.0};
                                        RenderPassDescriptor rpd{};
                                        rpd.colorAttachmentCount = 1;
                                        rpd.colorAttachments = &colorAtt;
                                        auto pass = enc.BeginRenderPass(&rpd);
                                        pass.SetPipeline(blit_.pipeline);
                                        pass.SetBindGroup(0, bg);
                                        pass.Draw(3, 1, 0, 0);
                                        pass.End();
                                        if (!directRender) {
                                            TexelCopyTextureInfo s{}, d{};
                                            s.texture = blit_.scratchTex;
                                            d.texture = targetTex;
                                            Extent3D ext{dstW, dstH, 1};
                                            enc.CopyTextureToTexture(&s, &d, &ext);
                                        }
                                        ok = true;
                                    }
                                }
                            }
                            if (ok) {
                                CommandBuffer cb = enc.Finish();
                                c.queue.Submit(1, &cb);
                            }
                        }
                        SharedTextureMemoryEndAccessState endState{};
                        stm.EndAccess(srcTex, &endState);
                        if (ok) {
                            dawn::native::metal::WaitForCommandsToBeScheduled(c.device.Get());
                            outZeroCopy = true;
                            return true;
                        }
                    }
                }
            }
        }

        // Safe fallback if IOSurface import unavailable: lock CVPixelBuffer and upload directly.
        if (!api_.pCVPixelBufferLockBaseAddress || !api_.pCVPixelBufferUnlockBaseAddress ||
            !api_.pCVPixelBufferGetBaseAddress || !api_.pCVPixelBufferGetBytesPerRow)
            return false;
        if (api_.pCVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess)
            return false;
        const auto *base = static_cast<const uint8_t *>(api_.pCVPixelBufferGetBaseAddress(pb));
        const size_t stride = api_.pCVPixelBufferGetBytesPerRow(pb);
        const U copyW = std::min(surfW, dstW);
        const U copyH = std::min(surfH, dstH);
        bool ok = false;
        if (base && stride >= size_t(copyW) * 4u) {
            if (dstFmt == TextureFormat::BGRA8Unorm || dstFmt == TextureFormat::BGRA8UnormSrgb) {
                TexelCopyTextureInfo dst{};
                dst.texture = targetTex;
                TexelCopyBufferLayout layout{};
                layout.bytesPerRow = static_cast<U>(stride);
                layout.rowsPerImage = copyH;
                Extent3D ext{copyW, copyH, 1};
                c.queue.WriteTexture(&dst, base, stride * size_t(copyH), &layout, &ext);
                ok = true;
            } else if (dstFmt == TextureFormat::RGBA8Unorm ||
                       dstFmt == TextureFormat::RGBA8UnormSrgb) {
                Bytes rgba(size_t(copyW) * size_t(copyH) * 4u);
                for (U y = 0; y < copyH; ++y) {
                    const uint8_t *row = base + size_t(y) * stride;
                    uint8_t *outRow = rgba.data() + size_t(y) * size_t(copyW) * 4u;
                    for (U x = 0; x < copyW; ++x) {
                        outRow[x * 4u + 0u] = row[x * 4u + 2u];
                        outRow[x * 4u + 1u] = row[x * 4u + 1u];
                        outRow[x * 4u + 2u] = row[x * 4u + 0u];
                        outRow[x * 4u + 3u] = row[x * 4u + 3u];
                    }
                }
                TexelCopyTextureInfo dst{};
                dst.texture = targetTex;
                TexelCopyBufferLayout layout{};
                layout.bytesPerRow = copyW * 4u;
                layout.rowsPerImage = copyH;
                Extent3D ext{copyW, copyH, 1};
                c.queue.WriteTexture(&dst, rgba.data(), rgba.size(), &layout, &ext);
                ok = true;
            }
        }
        api_.pCVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
        return ok;
    }

  public:
    AppleVideoToolboxDecoder(const AppleMediaApi &api, std::string ownedTempPath)
        : api_(api), ownedTempPath_(std::move(ownedTempPath)) {}

    ~AppleVideoToolboxDecoder() override {
        @autoreleasepool {
            resetReaderInternal();
            videoTrack_ = nil;
            asset_ = nil;
            if (!ownedTempPath_.empty()) {
                NSString *nsPath = [NSString stringWithUTF8String:ownedTempPath_.c_str()];
                [[NSFileManager defaultManager] removeItemAtPath:nsPath error:nil];
            }
        }
    }

    bool initFromPath(Context &c, const std::string &path, std::string &error) {
        @autoreleasepool {
            NSString *nsPath = [NSString stringWithUTF8String:path.c_str()];
            if (!nsPath || ![[NSFileManager defaultManager] fileExistsAtPath:nsPath]) {
                error = "video file does not exist: " + path;
                return false;
            }
            NSURL *url = [NSURL fileURLWithPath:nsPath];
            NSDictionary *opts = @{api_.preferPreciseKey : @YES};
            asset_ = [[api_.clsAVURLAsset alloc] initWithURL:url options:opts];
            if (!asset_) {
                error = "AVURLAsset creation failed";
                return false;
            }
            // Synchronous metadata query (deprecated in macOS 13+ SDK headers, still supported and
            // avoids async runloop deadlocks on headless worker threads).
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
            NSArray<AVAssetTrack *> *tracks = [asset_ tracksWithMediaType:api_.mediaTypeVideo];
#pragma clang diagnostic pop
            if (!tracks || tracks.count == 0) {
                error = "AVURLAsset contains no video tracks";
                return false;
            }
            videoTrack_ = tracks.firstObject;

            const CGSize nat = videoTrack_.naturalSize;
            const CGAffineTransform tx = videoTrack_.preferredTransform;
            const CGSize oriented = CGSizeApplyAffineTransform(nat, tx);
            const U w = static_cast<U>(std::max(1.0, std::abs(double(oriented.width))));
            const U h = static_cast<U>(std::max(1.0, std::abs(double(oriented.height))));
            const float nomFps = videoTrack_.nominalFrameRate;
            const U fpsNum = (std::isfinite(nomFps) && nomFps > 0.5f)
                                 ? static_cast<U>(std::lround(double(nomFps) * 1000.0))
                                 : 60000u;
            const U fpsDen = 1000u;
            const double durSec = api_.pCMTimeGetSeconds(asset_.duration);
            const Q durNs = (std::isfinite(durSec) && durSec > 0.0)
                                ? static_cast<Q>(std::llround(durSec * 1e9))
                                : 0ull;

            bool hwH264 = true;
            if (api_.pVTIsHardwareDecodeSupported) {
                hwH264 = api_.pVTIsHardwareDecodeSupported(kCMVideoCodecType_H264) ||
                         api_.pVTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC);
            }

            info_.width = w;
            info_.height = h;
            info_.fpsNum = (fpsNum % 1000u == 0u) ? (fpsNum / 1000u) : fpsNum;
            info_.fpsDen = (fpsNum % 1000u == 0u) ? 1u : fpsDen;
            info_.durationNs = durNs;
            info_.backend = kBackendAppleVideoToolbox;
            info_.hwAccelerated = hwH264;
            info_.zeroCopyCapable = c.hasSharedIOSurface;

            return startReaderAt(0, error);
        }
    }

    const NativeDecoderInfo &info() const override { return info_; }

    int seekTime(Q ptsNs) override {
        std::string err;
        return startReaderAt(ptsNs, err) ? 0 : -3;
    }

    int decodeFrame(Context &c, const Texture &targetTex, Q targetPtsNs,
                    NativeFrameResult &out) override {
        @autoreleasepool {
            // Backward seek or uninitialized reader -> reposition AVAssetReader deterministically.
            if (!reader_ || (hasCurrent_ && targetPtsNs + kPtsMatchEpsilonNs < currentPtsNs_)) {
                std::string err;
                if (!startReaderAt(targetPtsNs, err))
                    return -3;
            }
            if (!hasCurrent_) {
                CMSampleBufferRef first = pullNextSample();
                if (!first) {
                    // Fallback to start=0 if seeking past final keyframe yielded empty range.
                    std::string err;
                    if (!startReaderAt(0, err))
                        return -3;
                    first = pullNextSample();
                    if (!first)
                        return -3;
                }
                currentSample_ = first;
                currentPtsNs_ = samplePtsNs(first);
                hasCurrent_ = true;
                dirtyUpload_ = true;
            }

            // Advance with 1-frame lookahead until nextSample PTS exceeds targetPtsNs.
            while (true) {
                if (!nextSample_ && !readerEof_)
                    nextSample_ = pullNextSample();
                if (!nextSample_)
                    break;
                const Q nextPts = samplePtsNs(nextSample_);
                if (nextPts <= targetPtsNs + kPtsMatchEpsilonNs) {
                    CFRelease(currentSample_);
                    currentSample_ = nextSample_;
                    nextSample_ = nullptr;
                    currentPtsNs_ = nextPts;
                    dirtyUpload_ = true;
                } else {
                    break;
                }
            }

            out.ptsNs = currentPtsNs_;
            out.width = info_.width;
            out.height = info_.height;
            out.eof = readerEof_ && (!nextSample_) &&
                      (info_.durationNs == 0 || targetPtsNs + kPtsMatchEpsilonNs >= info_.durationNs);
            out.zeroCopyUsed = false;
            out.uploaded = false;

            if (!dirtyUpload_)
                return 0;

            CVImageBufferRef imgBuf = api_.pCMSampleBufferGetImageBuffer(currentSample_);
            if (!imgBuf)
                return -3;
            bool zc = false;
            if (!uploadPixelBuffer(c, targetTex, imgBuf, zc))
                return -4;

            dirtyUpload_ = false;
            out.zeroCopyUsed = zc;
            out.uploaded = true;
            return 0;
        }
    }
};

} // namespace

std::unique_ptr<NativeDecoder> openFile(Context &c, const std::string &path, U,
                                        std::string &error) {
    const auto &api = AppleMediaApi::get();
    if (!api.ready) {
        error = "Apple AVFoundation/CoreMedia/CoreVideo frameworks unavailable";
        return nullptr;
    }
    auto dec = std::make_unique<AppleVideoToolboxDecoder>(api, std::string());
    if (!dec->initFromPath(c, path, error))
        return nullptr;
    return dec;
}

std::unique_ptr<NativeDecoder> openMemory(Context &c, const uint8_t *data, size_t len, U flags,
                                          std::string &error) {
    @autoreleasepool {
        if (!data || !len) {
            error = "empty video buffer";
            return nullptr;
        }
        const auto &api = AppleMediaApi::get();
        if (!api.ready) {
            error = "Apple AVFoundation frameworks unavailable";
            return nullptr;
        }
        static std::atomic<Q> seq{1};
        NSString *tmpDir = NSTemporaryDirectory();
        NSString *fileName = [NSString
            stringWithFormat:@"pe-video-mem-%llu.mp4",
                             static_cast<unsigned long long>(seq.fetch_add(1u))];
        NSString *fullPath = [tmpDir stringByAppendingPathComponent:fileName];
        NSData *nsData = [NSData dataWithBytes:data length:len];
        if (![nsData writeToFile:fullPath atomically:YES]) {
            error = "failed to stage in-memory video clip";
            return nullptr;
        }
        const std::string stagedPath(fullPath.UTF8String);
        auto dec = std::make_unique<AppleVideoToolboxDecoder>(api, stagedPath);
        (void)flags;
        if (!dec->initFromPath(c, stagedPath, error))
            return nullptr;
        return dec;
    }
}

int writeTestMp4(const std::string &path, U width, U height, U frameCount, U fps,
                 std::string &error) {
    @autoreleasepool {
        const auto &api = AppleMediaApi::get();
        if (!api.ready || !api.clsAVAssetWriter || !api.clsAVAssetWriterInput ||
            !api.clsAVAssetWriterInputPixelBufferAdaptor || !api.pCVPixelBufferCreate ||
            !api.pCVPixelBufferLockBaseAddress || !api.pCVPixelBufferUnlockBaseAddress ||
            !api.pCVPixelBufferGetBaseAddress || !api.pCVPixelBufferGetBytesPerRow) {
            error = "AVAssetWriter API unavailable";
            return -2;
        }
        const U w = std::max<U>(16u, (width + 1u) & ~1u);
        const U h = std::max<U>(16u, (height + 1u) & ~1u);
        NSString *nsPath = [NSString stringWithUTF8String:path.c_str()];
        [[NSFileManager defaultManager] removeItemAtPath:nsPath error:nil];
        NSURL *url = [NSURL fileURLWithPath:nsPath];

        NSError *nsErr = nil;
        AVAssetWriter *writer = [[api.clsAVAssetWriter alloc] initWithURL:url
                                                                 fileType:api.fileTypeMp4
                                                                    error:&nsErr];
        if (!writer) {
            error = nsErr ? std::string(nsErr.localizedDescription.UTF8String)
                          : "AVAssetWriter init failed";
            return -3;
        }
        NSDictionary *videoSettings = @{
            api.videoCodecKey : api.videoCodecH264,
            api.videoWidthKey : @(w),
            api.videoHeightKey : @(h),
        };
        AVAssetWriterInput *input =
            [[api.clsAVAssetWriterInput alloc] initWithMediaType:api.mediaTypeVideo
                                                  outputSettings:videoSettings];
        input.expectsMediaDataInRealTime = NO;

        NSMutableDictionary *pbAttrs = [NSMutableDictionary dictionary];
        pbAttrs[(__bridge id)api.cvPixelFormatKey] = @(kCVPixelFormatType_32BGRA);
        if (api.cvWidthKey)
            pbAttrs[(__bridge id)api.cvWidthKey] = @(w);
        if (api.cvHeightKey)
            pbAttrs[(__bridge id)api.cvHeightKey] = @(h);
        pbAttrs[(__bridge id)api.cvIOSurfacePropsKey] = @{};

        AVAssetWriterInputPixelBufferAdaptor *adaptor =
            [[api.clsAVAssetWriterInputPixelBufferAdaptor alloc]
                initWithAssetWriterInput:input
             sourcePixelBufferAttributes:pbAttrs];

        if (![writer canAddInput:input]) {
            error = "AVAssetWriter cannot add H.264 input";
            return -3;
        }
        [writer addInput:input];
        if (![writer startWriting]) {
            error = "AVAssetWriter startWriting failed";
            return -3;
        }
        [writer startSessionAtSourceTime:*api.pCMTimeZero];

        // Distinct saturated BGRA colors per frame so H.264 4:2:0 decode verification is unambiguous.
        static constexpr uint8_t kPalette[6][4] = {
            {20, 20, 240, 255},   // Frame 0: Red    (B=20,  G=20,  R=240)
            {20, 240, 20, 255},   // Frame 1: Green  (B=20,  G=240, R=20)
            {240, 20, 20, 255},   // Frame 2: Blue   (B=240, G=20,  R=20)
            {20, 240, 240, 255},  // Frame 3: Yellow (B=20,  G=240, R=240)
            {240, 240, 20, 255},  // Frame 4: Cyan   (B=240, G=240, R=20)
            {240, 20, 240, 255},  // Frame 5: Magenta(B=240, G=20,  R=240)
        };

        for (U fi = 0; fi < frameCount; ++fi) {
            int waits = 0;
            while (!input.readyForMoreMediaData && waits < 2000) {
                [NSThread sleepForTimeInterval:0.001];
                ++waits;
            }
            if (!input.readyForMoreMediaData) {
                [writer cancelWriting];
                error = "AVAssetWriterInput timed out waiting for readiness";
                return -4;
            }
            CVPixelBufferRef pb = nullptr;
            if (api.pCVPixelBufferCreate(kCFAllocatorDefault, w, h, kCVPixelFormatType_32BGRA,
                                         (__bridge CFDictionaryRef)pbAttrs, &pb) !=
                    kCVReturnSuccess ||
                !pb) {
                [writer cancelWriting];
                error = "CVPixelBufferCreate failed";
                return -4;
            }
            api.pCVPixelBufferLockBaseAddress(pb, 0);
            auto *base = static_cast<uint8_t *>(api.pCVPixelBufferGetBaseAddress(pb));
            const size_t stride = api.pCVPixelBufferGetBytesPerRow(pb);
            const uint8_t *bgra = kPalette[fi % 6u];
            for (U y = 0; y < h; ++y) {
                uint8_t *row = base + size_t(y) * stride;
                for (U x = 0; x < w; ++x) {
                    row[x * 4u + 0u] = bgra[0];
                    row[x * 4u + 1u] = bgra[1];
                    row[x * 4u + 2u] = bgra[2];
                    row[x * 4u + 3u] = bgra[3];
                }
            }
            api.pCVPixelBufferUnlockBaseAddress(pb, 0);

            const CMTime pts = api.pCMTimeMake(static_cast<int64_t>(fi), static_cast<int32_t>(fps));
            const BOOL ok = [adaptor appendPixelBuffer:pb withPresentationTime:pts];
            CFRelease(pb);
            if (!ok) {
                [writer cancelWriting];
                error = "AVAssetWriter appendPixelBuffer failed";
                return -4;
            }
        }

        [input markAsFinished];
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [writer finishWritingWithCompletionHandler:^{
            dispatch_semaphore_signal(sem);
        }];
        dispatch_semaphore_wait(sem, DISPATCH_TIME_FOREVER);
        if (writer.status != AVAssetWriterStatusCompleted) {
            error = writer.error ? std::string(writer.error.localizedDescription.UTF8String)
                                 : "AVAssetWriter did not complete";
            return -5;
        }
        return 0;
    }
}

} // namespace pe::video_platform
