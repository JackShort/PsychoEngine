#include "device.hpp"
#include <dawn/native/MetalBackend.h>
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <IOSurface/IOSurface.h>
#import <Metal/Metal.h>
#import <MetalFX/MetalFX.h>
#import <QuartzCore/CAEDRMetadata.h>
#import <QuartzCore/CAMetalLayer.h>
#include <algorithm>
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

namespace {

// Canonical cross-platform CS_* color-space enum (shared 1:1 with ffi/wgpu/raw.blood):
//   0 = CS_SRGB                 (SDR sRGB Rec.709)
//   1 = CS_DISPLAY_P3           (Extended Display-P3 EDR)
//   2 = CS_EXTENDED_SRGB_LINEAR (Extended Linear sRGB / scRGB EDR)
//   3 = CS_HDR10_PQ_REC2020     (HDR10 Rec.2020 PQ ST.2084)
//   4 = CS_HLG_REC2020          (ITU-R BT.2100 HLG Rec.2020)
constexpr U kCsSrgb = 0u;
constexpr U kCsDisplayP3 = 1u;
constexpr U kCsExtendedSrgbLinear = 2u;
constexpr U kCsHdr10PqRec2020 = 3u;
constexpr U kCsHlgRec2020 = 4u;

struct AppleSurfaceState {
    void *layerPtr = nullptr; // non-owning CAMetalLayer* owned by the host window
    U space = kCsSrgb;
    float minNits = 0.001f;
    float maxNits = 1000.0f;
    float maxCll = 1000.0f;
    float maxFall = 400.0f;
    float paperWhiteNits = 203.0f;
};

std::mutex &appleSurfaceRegistryLock() {
    static std::mutex m;
    return m;
}

std::unordered_map<WGPUSurface, AppleSurfaceState> &appleSurfaceRegistry() {
    static std::unordered_map<WGPUSurface, AppleSurfaceState> map;
    return map;
}

void writeBE16(uint8_t *dst, uint16_t v) {
    dst[0] = static_cast<uint8_t>((v >> 8u) & 0xffu);
    dst[1] = static_cast<uint8_t>(v & 0xffu);
}

void writeBE32(uint8_t *dst, uint32_t v) {
    dst[0] = static_cast<uint8_t>((v >> 24u) & 0xffu);
    dst[1] = static_cast<uint8_t>((v >> 16u) & 0xffu);
    dst[2] = static_cast<uint8_t>((v >> 8u) & 0xffu);
    dst[3] = static_cast<uint8_t>(v & 0xffu);
}

// ISO/IEC 23008-2 D.2.28 Mastering Display Colour Volume SEI message (24 bytes big-endian).
// Primaries are ordered G, B, R in 0.00002 chromaticity units (xy * 50000);
// mastering luminances are in 0.0001 cd/m^2 units (nits * 10000).
NSData *buildAppleHdr10DisplayInfo(U space, float minNits, float maxNits) {
    uint8_t mdcv[24]{};
    if (space == kCsDisplayP3) {
        // Display-P3 D65 primaries (G, B, R)
        writeBE16(mdcv + 0, 13250u);  // Gx = 0.265
        writeBE16(mdcv + 2, 34500u);  // Gy = 0.690
        writeBE16(mdcv + 4, 7500u);   // Bx = 0.150
        writeBE16(mdcv + 6, 3000u);   // By = 0.060
        writeBE16(mdcv + 8, 34000u);  // Rx = 0.680
        writeBE16(mdcv + 10, 16000u); // Ry = 0.320
    } else if (space == kCsExtendedSrgbLinear) {
        // ITU-R BT.709 / sRGB D65 primaries (G, B, R)
        writeBE16(mdcv + 0, 15000u);  // Gx = 0.300
        writeBE16(mdcv + 2, 30000u);  // Gy = 0.600
        writeBE16(mdcv + 4, 7500u);   // Bx = 0.150
        writeBE16(mdcv + 6, 3000u);   // By = 0.060
        writeBE16(mdcv + 8, 32000u);  // Rx = 0.640
        writeBE16(mdcv + 10, 16500u); // Ry = 0.330
    } else {
        // ITU-R BT.2020 D65 primaries (G, B, R)
        writeBE16(mdcv + 0, 8500u);   // Gx = 0.170
        writeBE16(mdcv + 2, 39850u);  // Gy = 0.797
        writeBE16(mdcv + 4, 6550u);   // Bx = 0.131
        writeBE16(mdcv + 6, 2300u);   // By = 0.046
        writeBE16(mdcv + 8, 35400u);  // Rx = 0.708
        writeBE16(mdcv + 10, 14600u); // Ry = 0.292
    }
    // CIE D65 white point (0.3127, 0.3290)
    writeBE16(mdcv + 12, 15635u);
    writeBE16(mdcv + 14, 16450u);
    const float clampedMax = std::clamp(std::isfinite(maxNits) ? maxNits : 1000.0f, 100.0f, 10000.0f);
    const float clampedMin = std::clamp(std::isfinite(minNits) ? minNits : 0.001f, 0.0001f, 5.0f);
    writeBE32(mdcv + 16, static_cast<uint32_t>(std::lround(double(clampedMax) * 10000.0)));
    writeBE32(mdcv + 20, static_cast<uint32_t>(std::lround(double(clampedMin) * 10000.0)));
    return [NSData dataWithBytes:mdcv length:sizeof(mdcv)];
}

// ISO/IEC 23008-2 D.2.35 Content Light Level Information SEI message (4 bytes big-endian).
NSData *buildAppleHdr10ContentInfo(float maxCll, float maxFall) {
    uint8_t clli[4]{};
    const float clampedCll = std::clamp(std::isfinite(maxCll) ? maxCll : 1000.0f, 100.0f, 10000.0f);
    const float clampedFall = std::clamp(std::isfinite(maxFall) ? maxFall : 400.0f, 50.0f, clampedCll);
    writeBE16(clli + 0, static_cast<uint16_t>(std::lround(clampedCll)));
    writeBE16(clli + 2, static_cast<uint16_t>(std::lround(clampedFall)));
    return [NSData dataWithBytes:clli length:sizeof(clli)];
}

NSScreen *resolveScreenForLayer(CAMetalLayer *layer) {
    if (layer && [NSThread isMainThread]) {
        id delegate = layer.delegate;
        if (delegate && [delegate isKindOfClass:[NSView class]]) {
            NSView *view = static_cast<NSView *>(delegate);
            if (view.window && view.window.screen)
                return view.window.screen;
        }
    }
    NSScreen *mainScreen = [NSScreen mainScreen];
    if (mainScreen)
        return mainScreen;
    NSArray<NSScreen *> *screens = [NSScreen screens];
    return screens.count > 0 ? screens.firstObject : nil;
}

void applyAppleLayerHdrState(CAMetalLayer *layer, const AppleSurfaceState &st, U requestedFmt) {
    if (!layer)
        return;
    if (st.space == kCsSrgb) {
        // CS_SRGB (0): SDR sRGB
        CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (cs) {
            layer.colorspace = cs;
            CGColorSpaceRelease(cs);
        }
        layer.wantsExtendedDynamicRangeContent = NO;
        layer.EDRMetadata = nil;
        return;
    }

    if (st.space == kCsDisplayP3 || st.space == kCsExtendedSrgbLinear) {
        // CS_DISPLAY_P3 (1): Extended Display-P3 EDR
        // CS_EXTENDED_SRGB_LINEAR (2): Extended Linear sRGB / scRGB EDR
        CFStringRef csName = (st.space == kCsDisplayP3) ? kCGColorSpaceExtendedDisplayP3
                                                        : kCGColorSpaceExtendedLinearSRGB;
        CGColorSpaceRef cs = CGColorSpaceCreateWithName(csName);
        if (cs) {
            layer.colorspace = cs;
            CGColorSpaceRelease(cs);
        }
        layer.wantsExtendedDynamicRangeContent = YES;
        // Honour 10-bit XR if explicitly requested without a Dawn RGBA16Float override,
        // otherwise keep MTLPixelFormatRGBA16Float for linear extended-range FP16 output.
        if (requestedFmt == 26u && layer.pixelFormat != MTLPixelFormatRGBA16Float) {
            layer.pixelFormat = MTLPixelFormatBGRA10_XR;
        } else if (layer.pixelFormat != MTLPixelFormatRGBA16Float &&
                   layer.pixelFormat != MTLPixelFormatBGRA10_XR) {
            layer.pixelFormat = MTLPixelFormatRGBA16Float;
        }
        if ([CAEDRMetadata isAvailable]) {
            NSData *mdcv = buildAppleHdr10DisplayInfo(st.space, st.minNits, st.maxNits);
            NSData *clli = buildAppleHdr10ContentInfo(st.maxCll, st.maxFall);
            const float scale =
                (std::isfinite(st.paperWhiteNits) && st.paperWhiteNits >= 80.0f) ? st.paperWhiteNits : 100.0f;
            layer.EDRMetadata = [CAEDRMetadata HDR10MetadataWithDisplayInfo:mdcv
                                                                contentInfo:clli
                                                         opticalOutputScale:scale];
        } else {
            layer.EDRMetadata = nil;
        }
        return;
    }

    if (st.space == kCsHlgRec2020) {
        // CS_HLG_REC2020 (4): ITU-R BT.2100 HLG Rec.2020
        CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceITUR_2100_HLG);
        if (cs) {
            layer.colorspace = cs;
            CGColorSpaceRelease(cs);
        }
        layer.wantsExtendedDynamicRangeContent = YES;
        if (requestedFmt == 8u) {
            layer.pixelFormat = MTLPixelFormatRGBA16Float;
        } else if (layer.pixelFormat != MTLPixelFormatRGB10A2Unorm &&
                   layer.pixelFormat != MTLPixelFormatRGBA16Float) {
            layer.pixelFormat = MTLPixelFormatRGB10A2Unorm;
        }
        if ([CAEDRMetadata isAvailable]) {
            layer.EDRMetadata = [CAEDRMetadata HLGMetadata];
        } else {
            layer.EDRMetadata = nil;
        }
        return;
    }

    // CS_HDR10_PQ_REC2020 (3): HDR10 Rec.2020 PQ ST.2084
    CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceITUR_2100_PQ);
    if (cs) {
        layer.colorspace = cs;
        CGColorSpaceRelease(cs);
    }
    layer.wantsExtendedDynamicRangeContent = YES;
    if (requestedFmt == 8u) {
        layer.pixelFormat = MTLPixelFormatRGBA16Float;
    } else if (layer.pixelFormat != MTLPixelFormatRGB10A2Unorm &&
               layer.pixelFormat != MTLPixelFormatRGBA16Float) {
        layer.pixelFormat = MTLPixelFormatRGB10A2Unorm;
    }
    if ([CAEDRMetadata isAvailable]) {
        NSData *mdcv = buildAppleHdr10DisplayInfo(kCsHdr10PqRec2020, st.minNits, st.maxNits);
        NSData *clli = buildAppleHdr10ContentInfo(st.maxCll, st.maxFall);
        // ST.2084 PQ normalized [0..1] encodes 0..10,000 cd/m^2 optical output.
        layer.EDRMetadata = [CAEDRMetadata HDR10MetadataWithDisplayInfo:mdcv
                                                            contentInfo:clli
                                                     opticalOutputScale:10000.0f];
    } else {
        layer.EDRMetadata = nil;
    }
}

} // namespace

Surface createSurface(const Instance &instance, U kind, Q handleA, Q, std::string &error) {
    @autoreleasepool {
        if (kind != 1 || !handleA) {
            error = "Expected a CAMetalLayer";
            return nullptr;
        }
        void *layerPtr = reinterpret_cast<void *>(uintptr_t(handleA));
        SurfaceSourceMetalLayer source{};
        source.layer = layerPtr;
        SurfaceDescriptor d{};
        d.nextInChain = &source;
        auto surface = instance.CreateSurface(&d);
        if (!surface) {
            error = "Metal surface creation failed";
            return nullptr;
        }
        Lock g(appleSurfaceRegistryLock());
        AppleSurfaceState st{};
        st.layerPtr = layerPtr;
        appleSurfaceRegistry()[surface.Get()] = st;
        return surface;
    }
}

int querySurfaceHdr(const Context &c, SurfaceHdr *out) {
    @autoreleasepool {
        if (!out)
            return -1;
        *out = {};
        bool supportsRgba16f = false;
        bool supportsRgb10a2 = false;
        CAMetalLayer *layer = nil;
        if (c.surface) {
            SurfaceCapabilities caps{};
            if (c.surface.GetCapabilities(c.adapter, &caps) != Status::Success)
                return -2;
            for (size_t i = 0; i < caps.presentModeCount; ++i) {
                auto m = caps.presentModes[i];
                out->present |= m == PresentMode::Fifo        ? 1u
                                : m == PresentMode::Immediate ? 2u
                                : m == PresentMode::Mailbox   ? 4u
                                                              : 8u;
            }
            for (size_t i = 0; i < caps.formatCount; ++i) {
                if (caps.formats[i] == TextureFormat::RGBA16Float)
                    supportsRgba16f = true;
                if (caps.formats[i] == TextureFormat::RGB10A2Unorm)
                    supportsRgb10a2 = true;
            }
            Lock g(appleSurfaceRegistryLock());
            auto it = appleSurfaceRegistry().find(c.surface.Get());
            if (it != appleSurfaceRegistry().end() && it->second.layerPtr)
                layer = (__bridge CAMetalLayer *)it->second.layerPtr;
        } else {
            out->present = 1u;
            supportsRgba16f = true;
            supportsRgb10a2 = true;
        }

        // Bit 0: CS_DISPLAY_P3 (1); Bit 1: CS_EXTENDED_SRGB_LINEAR (2);
        // Bit 2: CS_HDR10_PQ_REC2020 (3); Bit 3: CS_HLG_REC2020 (4).
        if (supportsRgba16f)
            out->extended |= 1u | 2u;
        if ((supportsRgb10a2 || supportsRgba16f) && [CAEDRMetadata isAvailable])
            out->extended |= 4u | 8u;

        NSScreen *screen = resolveScreenForLayer(layer);
        if (!screen) {
            out->coarse = 0u;
            return 0;
        }

        const double curEdr = std::max(1.0, double(screen.maximumExtendedDynamicRangeColorComponentValue));
        const double potEdr = std::max(1.0, double(screen.maximumPotentialExtendedDynamicRangeColorComponentValue));
        const double refEdr = std::max(0.0, double(screen.maximumReferenceExtendedDynamicRangeColorComponentValue));
        const bool isHdr = (potEdr > 1.001) || (curEdr > 1.001) || (refEdr > 1.001);

        out->coarse = isHdr ? 2u : 1u;
        out->potential = static_cast<float>(potEdr);
        out->current = static_cast<float>(curEdr);

        // On Apple XDR Reference Modes (refEdr > 0), EDR 1.0 maps to 100 cd/m^2 diffuse white
        // (e.g., 10.0 = 1000 nits sustained, 16.0 = 1600 nits peak). On standard EDR displays,
        // ITU-R BT.2408 paper white is 203 cd/m^2 unless potential headroom already implies 100-nit reference.
        const float paperWhite = (!isHdr) ? 100.0f : (refEdr > 0.0 || potEdr >= 10.0) ? 100.0f : 203.0f;
        const double effectiveHeadroom =
            (curEdr > 1.001) ? curEdr : (refEdr > 1.001 ? refEdr : std::max(potEdr, 1.0));
        const double peakFactor = std::max({potEdr, curEdr, refEdr, 1.0});

        out->white = paperWhite;
        out->headroom = static_cast<float>(std::clamp(effectiveHeadroom, 1.0, 64.0));
        out->peak = static_cast<float>(std::clamp(double(paperWhite) * peakFactor, double(paperWhite), 10000.0));
        return 0;
    }
}

int configureSurface(Context &c, const SurfaceCfg &cfg, std::string &error) {
    @autoreleasepool {
        std::lock_guard guard(c.lock);
        if (!cfg.width || !cfg.height || cfg.width > c.limits.maxTextureDimension2D ||
            cfg.height > c.limits.maxTextureDimension2D) {
            error = "surface dimensions exceed GPU capabilities";
            return c.fail(error);
        }

        TextureFormat requested = pe::format(cfg.format, c.format);
        if ((cfg.space == kCsDisplayP3 || cfg.space == kCsExtendedSrgbLinear) &&
            requested != TextureFormat::RGBA16Float)
            requested = TextureFormat::RGBA16Float;
        else if ((cfg.space == kCsHdr10PqRec2020 || cfg.space == kCsHlgRec2020) &&
                 requested != TextureFormat::RGB10A2Unorm && requested != TextureFormat::RGBA16Float)
            requested = TextureFormat::RGB10A2Unorm;
        if (requested == TextureFormat::Undefined) {
            error = "unsupported surface format";
            return c.fail(error);
        }

        c.width = cfg.width;
        c.height = cfg.height;
        c.image = nullptr;
        c.window = nullptr;
        auto usage = TextureUsage(cfg.usage) | TextureUsage::RenderAttachment;
        TextureFormat selected = requested;

        if (!c.surface) {
            TextureDescriptor d{};
            d.label = "Headless screen";
            d.format = selected;
            d.size = {c.width, c.height, 1};
            d.usage = usage | TextureUsage::CopySrc | TextureUsage::TextureBinding;
            c.image = c.device.CreateTexture(&d);
            if (c.image)
                c.window = c.image.CreateView();
            c.configured = bool(c.window);
        } else {
            SurfaceCapabilities caps{};
            if (c.surface.GetCapabilities(c.adapter, &caps) != Status::Success || !caps.formatCount) {
                error = "surface capabilities unavailable";
                return c.fail(error);
            }
            auto hasFmt = [&](TextureFormat fmt) {
                return std::find(caps.formats, caps.formats + caps.formatCount, fmt) !=
                       caps.formats + caps.formatCount;
            };
            if (!hasFmt(selected)) {
                if ((cfg.space == kCsHdr10PqRec2020 || cfg.space == kCsHlgRec2020) &&
                    hasFmt(TextureFormat::RGBA16Float))
                    selected = TextureFormat::RGBA16Float;
                else if ((cfg.space == kCsDisplayP3 || cfg.space == kCsExtendedSrgbLinear) &&
                         hasFmt(TextureFormat::RGBA16Float))
                    selected = TextureFormat::RGBA16Float;
                else
                    selected = caps.formats[0];
            }

            SurfaceConfiguration sc{};
            sc.width = c.width;
            sc.height = c.height;
            sc.device = c.device;
            sc.format = selected;
            sc.usage = usage | (caps.usages & TextureUsage::CopySrc);
            auto mode = cfg.present == 1u   ? PresentMode::Immediate
                        : cfg.present == 2u ? PresentMode::Mailbox
                        : cfg.present == 3u ? PresentMode::FifoRelaxed
                                            : PresentMode::Fifo;
            if (std::find(caps.presentModes, caps.presentModes + caps.presentModeCount, mode) !=
                caps.presentModes + caps.presentModeCount)
                sc.presentMode = mode;
            auto alpha = cfg.alpha == 1u   ? CompositeAlphaMode::Opaque
                         : cfg.alpha == 2u ? CompositeAlphaMode::Premultiplied
                                           : CompositeAlphaMode::Auto;
            if (alpha != CompositeAlphaMode::Auto &&
                std::find(caps.alphaModes, caps.alphaModes + caps.alphaModeCount, alpha) !=
                    caps.alphaModes + caps.alphaModeCount)
                sc.alphaMode = alpha;
            else
                sc.alphaMode = CompositeAlphaMode::Auto;
            c.surface.Configure(&sc);
            c.configured = true;

            // Apply native CAMetalLayer CGColorSpace, EDR toggle, and CAEDRMetadata AFTER
            // Dawn's surface.Configure() so Metal honors HDR10 PQ / Extended Linear Display-P3.
            AppleSurfaceState st{};
            CAMetalLayer *layer = nil;
            {
                Lock g(appleSurfaceRegistryLock());
                auto &entry = appleSurfaceRegistry()[c.surface.Get()];
                entry.space = cfg.space;
                st = entry;
                if (entry.layerPtr)
                    layer = (__bridge CAMetalLayer *)entry.layerPtr;
            }
            if (layer)
                applyAppleLayerHdrState(layer, st, cfg.format);
        }

        c.format = selected;
        return c.configured ? 0 : c.fail("unable to configure screen");
    }
}

int applyHdr10Metadata(const Context &c, float minNits, float maxNits, float maxCll, float maxFall,
                       float paperWhiteNits) {
    @autoreleasepool {
        if (!c.surface)
            return -2;
        AppleSurfaceState st{};
        CAMetalLayer *layer = nil;
        {
            Lock g(appleSurfaceRegistryLock());
            auto it = appleSurfaceRegistry().find(c.surface.Get());
            if (it == appleSurfaceRegistry().end() || !it->second.layerPtr)
                return -2;
            it->second.minNits = std::clamp(std::isfinite(minNits) ? minNits : 0.001f, 0.0001f, 5.0f);
            it->second.maxNits = std::clamp(std::isfinite(maxNits) ? maxNits : 1000.0f, 100.0f, 10000.0f);
            it->second.maxCll = std::clamp(std::isfinite(maxCll) ? maxCll : it->second.maxNits, 100.0f, 10000.0f);
            it->second.maxFall =
                std::clamp(std::isfinite(maxFall) ? maxFall : 400.0f, 50.0f, it->second.maxCll);
            it->second.paperWhiteNits =
                std::clamp(std::isfinite(paperWhiteNits) ? paperWhiteNits : 203.0f, 80.0f, 400.0f);
            st = it->second;
            layer = (__bridge CAMetalLayer *)it->second.layerPtr;
        }
        applyAppleLayerHdrState(layer, st, c.format == TextureFormat::RGBA16Float ? 8u : 26u);
        return 0;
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

extern "C" {

PE_WGPU_EXPORT int pe_wgpu_surface_configure_hdr(pe::Q id, const pe::SurfaceCfg *cfg) {
    auto c = pe::find(id);
    if (!c || !cfg)
        return -1;
    std::string err;
    return pe::platform::configureSurface(*c, *cfg, err) ? -2 : 0;
}

PE_WGPU_EXPORT int pe_wgpu_surface_query_hdr(pe::Q id, pe::SurfaceHdr *out) {
    auto c = pe::find(id);
    if (!c || !out)
        return -1;
    return pe::platform::querySurfaceHdr(*c, out);
}

PE_WGPU_EXPORT int pe_wgpu_surface_set_hdr10_metadata(pe::Q id, float minNits, float maxNits, float maxCll,
                                                      float maxFall, float paperWhiteNits) {
    auto c = pe::find(id);
    if (!c)
        return -1;
    return pe::platform::applyHdr10Metadata(*c, minNits, maxNits, maxCll, maxFall, paperWhiteNits);
}

} // extern "C"
