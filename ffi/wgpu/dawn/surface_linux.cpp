#include "device.hpp"
#include <algorithm>
#include <cmath>
#include <cstdlib>

namespace pe::platform {

namespace {

// Canonical cross-platform CS_* color-space enum (shared 1:1 with ffi/wgpu/raw.blood):
//   0 = CS_SRGB                 (SDR sRGB Rec.709)
//   1 = CS_DISPLAY_P3           (Extended Display-P3)
//   2 = CS_EXTENDED_SRGB_LINEAR (Extended Linear sRGB / scRGB)
//   3 = CS_HDR10_PQ_REC2020     (HDR10 Rec.2020 PQ ST.2084)
//   4 = CS_HLG_REC2020          (ITU-R BT.2100 HLG Rec.2020)
constexpr U kCsSrgb = 0u;
constexpr U kCsDisplayP3 = 1u;
constexpr U kCsExtendedSrgbLinear = 2u;
constexpr U kCsHdr10PqRec2020 = 3u;
constexpr U kCsHlgRec2020 = 4u;

struct LinuxSurfaceState {
    U space = kCsSrgb;
    float minNits = 0.001f;
    float maxNits = 1000.0f;
    float maxCll = 1000.0f;
    float maxFall = 400.0f;
    float paperWhiteNits = 203.0f;
};

std::mutex &linuxSurfaceRegistryLock() {
    static std::mutex m;
    return m;
}

std::unordered_map<WGPUSurface, LinuxSurfaceState> &linuxSurfaceRegistry() {
    static std::unordered_map<WGPUSurface, LinuxSurfaceState> map;
    return map;
}

} // namespace

void withAutoreleasePool(void (*fn)(void *), void *ctx) {
    fn(ctx);
}

std::vector<BackendType> preferredBackends(U mask, U, std::string &error) {
    const U effective = mask ? mask : 7u;
    if (!(effective & 1u)) {
        error = "Linux requires the Vulkan backend";
        return {};
    }
    return {BackendType::Vulkan};
}

Surface createSurface(const Instance &instance, U kind, Q handleA, Q handleB, std::string &error) {
    if (kind == 3) {
        if (!handleA || !handleB) {
            error = "Expected Wayland surface and display handles";
            return nullptr;
        }
        SurfaceSourceWaylandSurface source{};
        source.surface = reinterpret_cast<void *>(uintptr_t(handleA));
        source.display = reinterpret_cast<void *>(uintptr_t(handleB));
        SurfaceDescriptor d{};
        d.nextInChain = &source;
        auto surface = instance.CreateSurface(&d);
        if (!surface)
            error = "Wayland surface creation failed";
        return surface;
    }
    if (kind == 4) {
        if (!handleA || !handleB) {
            error = "Expected X11 window and display handles";
            return nullptr;
        }
        SurfaceSourceXlibWindow source{};
        source.window = handleA;
        source.display = reinterpret_cast<void *>(uintptr_t(handleB));
        SurfaceDescriptor d{};
        d.nextInChain = &source;
        auto surface = instance.CreateSurface(&d);
        if (!surface)
            error = "X11 surface creation failed";
        return surface;
    }
    error = "Expected a Wayland or X11 window surface";
    return nullptr;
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
        return 3;
    case wgpu::AdapterType::CPU:
        return 4;
    default:
        return 0;
    }
}

int queryCardMemory(const Context &c, CardMemory *out) {
    if (!c.adapter || !c.adapter.HasFeature(FeatureName::AdapterPropertiesMemoryHeaps))
        return -2;
    AdapterPropertiesMemoryHeaps heaps{};
    AdapterInfo info{};
    info.nextInChain = &heaps;
    if (c.adapter.GetInfo(&info) != Status::Success || !heaps.heapCount || !heaps.heapInfo)
        return -2;
    Q largest = 0;
    for (size_t i = 0; i < heaps.heapCount; ++i) {
        if ((heaps.heapInfo[i].properties & HeapProperty::DeviceLocal) == HeapProperty::DeviceLocal)
            largest = std::max<Q>(largest, heaps.heapInfo[i].size);
    }
    if (!largest)
        return -2;
    *out = {largest, 0u, 0u, c.info.kind, 2u /* MEM_SRC_VK_HEAPS */, 1u, 0u, 0u, 0u};
    return 0;
}

int dx12RemovedReason(const Context &, U *) {
    return -2;
}

int dx12RemoveDevice(const Context &) {
    return -2;
}

int querySurfaceHdr(const Context &c, SurfaceHdr *out) {
    if (!out)
        return -1;
    *out = {};
    bool supportsRgba16f = false;
    bool supportsRgb10a2 = false;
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
    } else {
        out->present = 1u;
        supportsRgba16f = true;
        supportsRgb10a2 = true;
    }
    if (supportsRgba16f)
        out->extended |= 1u | 2u;
    if (supportsRgb10a2 || supportsRgba16f)
        out->extended |= 4u | 8u;
    out->coarse = (supportsRgb10a2 || supportsRgba16f) ? 1u : 0u;
    out->white = 203.0f;
    out->peak = 100.0f;
    out->headroom = 1.0f;
    out->potential = 1.0f;
    out->current = 1.0f;
    return 0;
}

int configureSurface(Context &c, const SurfaceCfg &cfg, std::string &error) {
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
        Lock g(linuxSurfaceRegistryLock());
        linuxSurfaceRegistry()[c.surface.Get()].space = cfg.space;
    }

    c.format = selected;
    return c.configured ? 0 : c.fail("unable to configure screen");
}

int applyHdr10Metadata(const Context &c, float minNits, float maxNits, float maxCll, float maxFall,
                       float paperWhiteNits) {
    if (!c.surface)
        return 0;
    Lock g(linuxSurfaceRegistryLock());
    auto &st = linuxSurfaceRegistry()[c.surface.Get()];
    st.minNits = std::clamp(std::isfinite(minNits) ? minNits : 0.001f, 0.0001f, 5.0f);
    st.maxNits = std::clamp(std::isfinite(maxNits) ? maxNits : 1000.0f, 100.0f, 10000.0f);
    st.maxCll = std::clamp(std::isfinite(maxCll) ? maxCll : st.maxNits, 100.0f, 10000.0f);
    st.maxFall = std::clamp(std::isfinite(maxFall) ? maxFall : 400.0f, 50.0f, st.maxCll);
    st.paperWhiteNits = std::clamp(std::isfinite(paperWhiteNits) ? paperWhiteNits : 203.0f, 80.0f, 400.0f);
    return 0;
}

std::filesystem::path cacheDirectory() {
    if (const char *xdg = std::getenv("XDG_CACHE_HOME"); xdg && *xdg)
        return std::filesystem::path(xdg) / "PsychoEngine" / "dawn-cache";
    if (const char *home = std::getenv("HOME"); home && *home)
        return std::filesystem::path(home) / ".cache" / "PsychoEngine" / "dawn-cache";
    return {};
}

bool atomicRename(const std::filesystem::path &from, const std::filesystem::path &to) {
    std::error_code ec;
    std::filesystem::rename(from, to, ec);
    return !ec;
}

U queryUpscalerFeatures(const Context &) {
    return 0;
}

bool createNativeUpscaler(Context &, UpscalerResource &, std::string &) {
    return false;
}

int dispatchNativeUpscaler(Job &, UpscalerResource &, const Texture &, const Texture &, const Texture &,
                           const Texture &, const Texture &, float, float, bool, float) {
    return -1;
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
