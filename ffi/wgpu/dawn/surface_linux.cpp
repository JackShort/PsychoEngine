#include "device.hpp"
#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>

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

// ---------------------------------------------------------------------------
// Zero-header Vulkan VK_EXT_hdr_metadata runtime ABI (`vkGetDeviceProcAddr`)
// ---------------------------------------------------------------------------
constexpr uint32_t kVkStructureTypeHdrMetadataExt = 1000105000u;

struct PeVkXYColorEXT {
    float x;
    float y;
};

struct PeVkHdrMetadataEXT {
    uint32_t sType;
    const void *pNext;
    PeVkXYColorEXT displayPrimaryRed;
    PeVkXYColorEXT displayPrimaryGreen;
    PeVkXYColorEXT displayPrimaryBlue;
    PeVkXYColorEXT whitePoint;
    float maxLuminance;
    float minLuminance;
    float maxContentLightLevel;
    float maxFrameAverageLightLevel;
};

using FnVkGetDeviceProcAddr = void *(*)(void *device, const char *pName);
using FnVkSetHdrMetadataEXT = void (*)(void *device, uint32_t swapchainCount, const uint64_t *pSwapchains,
                                       const PeVkHdrMetadataEXT *pMetadata);

struct LinuxVulkanHdrApi {
    void *libVulkan = nullptr;
    FnVkGetDeviceProcAddr pGetDeviceProcAddr = nullptr;

    static const LinuxVulkanHdrApi &get() {
        static LinuxVulkanHdrApi api;
        static std::once_flag once;
        std::call_once(once, []() {
            api.libVulkan = ::dlopen("libvulkan.so.1", RTLD_LAZY | RTLD_LOCAL);
            if (!api.libVulkan)
                api.libVulkan = ::dlopen("libvulkan.so", RTLD_LAZY | RTLD_LOCAL);
            if (api.libVulkan) {
                api.pGetDeviceProcAddr = reinterpret_cast<FnVkGetDeviceProcAddr>(
                    ::dlsym(api.libVulkan, "vkGetDeviceProcAddr"));
            }
        });
        return api;
    }

    bool applyMetadata(void *vkDevice, uint64_t vkSwapchain, float minNits, float maxNits, float maxCll,
                       float maxFall) const {
        if (!pGetDeviceProcAddr || !vkDevice || !vkSwapchain)
            return false;
        auto pSetHdrMetadata = reinterpret_cast<FnVkSetHdrMetadataEXT>(
            pGetDeviceProcAddr(vkDevice, "vkSetHdrMetadataEXT"));
        if (!pSetHdrMetadata)
            return false;
        PeVkHdrMetadataEXT meta{};
        meta.sType = kVkStructureTypeHdrMetadataExt;
        meta.pNext = nullptr;
        // ITU-R BT.2020 primaries & CIE D65 white point
        meta.displayPrimaryRed = {0.708f, 0.292f};
        meta.displayPrimaryGreen = {0.170f, 0.797f};
        meta.displayPrimaryBlue = {0.131f, 0.046f};
        meta.whitePoint = {0.3127f, 0.3290f};
        meta.maxLuminance = maxNits;
        meta.minLuminance = minNits;
        meta.maxContentLightLevel = maxCll;
        meta.maxFrameAverageLightLevel = maxFall;
        pSetHdrMetadata(vkDevice, 1u, &vkSwapchain, &meta);
        return true;
    }
};

// ---------------------------------------------------------------------------
// Zero-header Wayland `wp_color_management_surface_v1` dynamic runtime hook
// (`dlopen("libwayland-client.so.0")`, zero link-time dependency)
// ---------------------------------------------------------------------------
struct WlMessage {
    const char *name;
    const char *signature;
    const struct WlInterface **types;
};

struct WlInterface {
    const char *name;
    int version;
    int methodCount;
    const WlMessage *methods;
    int eventCount;
    const WlMessage *events;
};

struct WlRegistryListener {
    void (*global)(void *data, void *registry, uint32_t name, const char *interface, uint32_t version);
    void (*globalRemove)(void *data, void *registry, uint32_t name);
};

struct WpImageDescriptionListener {
    void (*failed)(void *data, void *imgDesc, uint32_t cause, const char *msg);
    void (*ready)(void *data, void *imgDesc, uint32_t identity);
};

// Wayland `color-management-v1` named transfer function & primary enums
// (wayland-protocols staging/color-management/color-management-v1.xml):
//   transfer_function: bt1886=1, gamma22=2, gamma28=3, st240=4, ext_linear=5,
//                      log_100=6, log_316=7, xvycc=8, srgb=9, ext_srgb=10,
//                      st2084_pq=11, st428=12, hlg=13
//   primaries:         srgb=1, pal_m=2, pal=3, ntsc=4, generic_film=5, bt2020=6,
//                      cie1931_xyz=7, dci_p3=8, display_p3=9, adobe_rgb=10
constexpr uint32_t kWpTfExtLinear = 5u;
constexpr uint32_t kWpTfSrgb = 9u;
constexpr uint32_t kWpTfSt2084Pq = 11u;
constexpr uint32_t kWpTfHlg = 13u;
constexpr uint32_t kWpPrimariesSrgb = 1u;
constexpr uint32_t kWpPrimariesBt2020 = 6u;
constexpr uint32_t kWpPrimariesDisplayP3 = 9u;
constexpr uint32_t kWpRenderIntentPerceptual = 0u;
constexpr uint32_t kWlMarshalFlagDestroy = 1u << 0u;

extern const WlInterface kWpColorManagerV1Interface;
extern const WlInterface kWpColorMgmtSurfaceV1Interface;
extern const WlInterface kWpImageDescCreatorParamsV1Interface;
extern const WlInterface kWpImageDescV1Interface;
extern const WlInterface kWlRegistryInterface;

const WlInterface *kNullTypes[8] = {nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr};
const WlInterface *kRegistryBindTypes[4] = {nullptr, nullptr, nullptr, nullptr};
const WlInterface *kColorMgrGetSurfaceTypes[2] = {&kWpColorMgmtSurfaceV1Interface, nullptr};
const WlInterface *kColorMgrParamCreatorTypes[1] = {&kWpImageDescCreatorParamsV1Interface};
const WlInterface *kCreatorCreateTypes[1] = {&kWpImageDescV1Interface};
const WlInterface *kSurfaceSetDescTypes[2] = {&kWpImageDescV1Interface, nullptr};

const WlMessage kWlRegistryRequests[1] = {
    {"bind", "usun", kRegistryBindTypes},
};
const WlMessage kWlRegistryEvents[2] = {
    {"global", "usu", kNullTypes},
    {"global_remove", "u", kNullTypes},
};
const WlInterface kWlRegistryInterface = {
    "wl_registry", 1, 1, kWlRegistryRequests, 2, kWlRegistryEvents,
};

const WlMessage kWpImageDescRequests[2] = {
    {"destroy", "", kNullTypes},
    {"get_information", "n", kNullTypes},
};
const WlMessage kWpImageDescEvents[2] = {
    {"failed", "us", kNullTypes},
    {"ready", "u", kNullTypes},
};
const WlInterface kWpImageDescV1Interface = {
    "wp_image_description_v1", 1, 2, kWpImageDescRequests, 2, kWpImageDescEvents,
};

const WlMessage kWpCreatorParamsRequests[10] = {
    {"create", "n", kCreatorCreateTypes},
    {"set_tf_named", "u", kNullTypes},
    {"set_tf_power", "u", kNullTypes},
    {"set_primaries_named", "u", kNullTypes},
    {"set_primaries", "iiiiiiii", kNullTypes},
    {"set_luminances", "uuu", kNullTypes},
    {"set_mastering_display_primaries", "iiiiiiii", kNullTypes},
    {"set_mastering_luminance", "uu", kNullTypes},
    {"set_max_cll", "u", kNullTypes},
    {"set_max_fall", "u", kNullTypes},
};
const WlInterface kWpImageDescCreatorParamsV1Interface = {
    "wp_image_description_creator_params_v1", 1, 10, kWpCreatorParamsRequests, 0, nullptr,
};

const WlMessage kWpColorMgmtSurfaceRequests[3] = {
    {"destroy", "", kNullTypes},
    {"set_image_description", "ou", kSurfaceSetDescTypes},
    {"unset_image_description", "", kNullTypes},
};
const WlInterface kWpColorMgmtSurfaceV1Interface = {
    "wp_color_management_surface_v1", 1, 3, kWpColorMgmtSurfaceRequests, 0, nullptr,
};

const WlMessage kWpColorManagerRequests[7] = {
    {"destroy", "", kNullTypes},
    {"get_output", "no", kNullTypes},
    {"get_surface", "no", kColorMgrGetSurfaceTypes},
    {"get_surface_feedback", "no", kNullTypes},
    {"create_icc_creator", "n", kNullTypes},
    {"create_parametric_creator", "n", kColorMgrParamCreatorTypes},
    {"create_windows_scrgb", "n", kCreatorCreateTypes},
};
const WlMessage kWpColorManagerEvents[5] = {
    {"supported_intent", "u", kNullTypes},
    {"supported_feature", "u", kNullTypes},
    {"supported_tf_named", "u", kNullTypes},
    {"supported_primaries_named", "u", kNullTypes},
    {"done", "", kNullTypes},
};
const WlInterface kWpColorManagerV1Interface = {
    "wp_color_manager_v1", 1, 7, kWpColorManagerRequests, 5, kWpColorManagerEvents,
};

using FnWlProxyMarshalFlags = void *(*)(void *proxy, uint32_t opcode, const WlInterface *interface,
                                        uint32_t version, uint32_t flags, ...);
using FnWlProxyGetVersion = uint32_t (*)(void *proxy);
using FnWlProxyAddListener = int (*)(void *proxy, void (**impl)(void), void *data);
using FnWlProxyDestroy = void (*)(void *proxy);
using FnWlDisplayRoundtrip = int (*)(void *display);
using FnWlDisplayFlush = int (*)(void *display);

struct LinuxWaylandColorApi {
    void *libWayland = nullptr;
    FnWlProxyMarshalFlags pMarshalFlags = nullptr;
    FnWlProxyGetVersion pGetVersion = nullptr;
    FnWlProxyAddListener pAddListener = nullptr;
    FnWlProxyDestroy pProxyDestroy = nullptr;
    FnWlDisplayRoundtrip pRoundtrip = nullptr;
    FnWlDisplayFlush pFlush = nullptr;

    bool ready() const {
        return pMarshalFlags && pGetVersion && pAddListener && pProxyDestroy && pRoundtrip;
    }

    static const LinuxWaylandColorApi &get() {
        static LinuxWaylandColorApi api;
        static std::once_flag once;
        std::call_once(once, []() {
            api.libWayland = ::dlopen("libwayland-client.so.0", RTLD_LAZY | RTLD_LOCAL);
            if (!api.libWayland)
                return;
            api.pMarshalFlags = reinterpret_cast<FnWlProxyMarshalFlags>(
                ::dlsym(api.libWayland, "wl_proxy_marshal_flags"));
            api.pGetVersion = reinterpret_cast<FnWlProxyGetVersion>(
                ::dlsym(api.libWayland, "wl_proxy_get_version"));
            api.pAddListener = reinterpret_cast<FnWlProxyAddListener>(
                ::dlsym(api.libWayland, "wl_proxy_add_listener"));
            api.pProxyDestroy = reinterpret_cast<FnWlProxyDestroy>(
                ::dlsym(api.libWayland, "wl_proxy_destroy"));
            api.pRoundtrip = reinterpret_cast<FnWlDisplayRoundtrip>(
                ::dlsym(api.libWayland, "wl_display_roundtrip"));
            api.pFlush = reinterpret_cast<FnWlDisplayFlush>(
                ::dlsym(api.libWayland, "wl_display_flush"));
        });
        return api;
    }

    struct BindState {
        const LinuxWaylandColorApi *api = nullptr;
        void *colorManager = nullptr;
    };

    static void onRegistryGlobal(void *data, void *registry, uint32_t name, const char *iface, uint32_t ver) {
        auto *st = static_cast<BindState *>(data);
        if (!st || st->colorManager || !iface)
            return;
        if (std::strcmp(iface, "wp_color_manager_v1") == 0) {
            const uint32_t bindVer = std::min<uint32_t>(ver, 1u);
            st->colorManager = st->api->pMarshalFlags(
                registry, 0u /* WL_REGISTRY_BIND */, &kWpColorManagerV1Interface, bindVer, 0u, name,
                kWpColorManagerV1Interface.name, bindVer, nullptr);
        }
    }

    static void onRegistryGlobalRemove(void *, void *, uint32_t) {}

    bool bindColorSurface(void *wlDisplay, void *wlSurface, void **outManager, void **outColorSurface) const {
        if (!ready() || !wlDisplay || !wlSurface || !outManager || !outColorSurface)
            return false;
        // wl_display::get_registry is opcode 1 on wl_display.
        void *registry = pMarshalFlags(wlDisplay, 1u, &kWlRegistryInterface, pGetVersion(wlDisplay), 0u, nullptr);
        if (!registry)
            return false;
        BindState bs{this, nullptr};
        static const WlRegistryListener kListener{&onRegistryGlobal, &onRegistryGlobalRemove};
        pAddListener(registry, reinterpret_cast<void (**)(void)>(const_cast<WlRegistryListener *>(&kListener)), &bs);
        pRoundtrip(wlDisplay);
        pProxyDestroy(registry);
        if (!bs.colorManager)
            return false;
        void *colorSurf = pMarshalFlags(bs.colorManager, 2u /* get_surface */, &kWpColorMgmtSurfaceV1Interface,
                                        pGetVersion(bs.colorManager), 0u, nullptr, wlSurface);
        if (!colorSurf) {
            pMarshalFlags(bs.colorManager, 0u /* destroy */, nullptr, pGetVersion(bs.colorManager),
                          kWlMarshalFlagDestroy);
            return false;
        }
        *outManager = bs.colorManager;
        *outColorSurface = colorSurf;
        return true;
    }

    struct ImageDescState {
        bool ready = false;
        bool failed = false;
    };

    static void onImageDescFailed(void *data, void *, uint32_t, const char *) {
        if (auto *st = static_cast<ImageDescState *>(data))
            st->failed = true;
    }

    static void onImageDescReady(void *data, void *, uint32_t) {
        if (auto *st = static_cast<ImageDescState *>(data))
            st->ready = true;
    }

    bool applyColorDescription(void *wlDisplay, void *colorManager, void *colorSurface, U space,
                               float minNits, float maxNits, float maxCll, float maxFall,
                               float paperWhiteNits) const {
        if (!ready() || !colorManager || !colorSurface)
            return false;
        const uint32_t surfVer = pGetVersion(colorSurface);
        if (space == kCsSrgb) {
            pMarshalFlags(colorSurface, 2u /* unset_image_description */, nullptr, surfVer, 0u);
            if (wlDisplay && pFlush)
                pFlush(wlDisplay);
            return true;
        }
        if (!wlDisplay)
            return false;
        void *creator = pMarshalFlags(colorManager, 5u /* create_parametric_creator */,
                                      &kWpImageDescCreatorParamsV1Interface, pGetVersion(colorManager), 0u, nullptr);
        if (!creator)
            return false;
        const uint32_t creatorVer = pGetVersion(creator);
        const uint32_t primaries = (space == kCsHdr10PqRec2020 || space == kCsHlgRec2020) ? kWpPrimariesBt2020
                                   : (space == kCsDisplayP3)                               ? kWpPrimariesDisplayP3
                                                                                           : kWpPrimariesSrgb;
        const uint32_t tf = (space == kCsHdr10PqRec2020)       ? kWpTfSt2084Pq
                            : (space == kCsHlgRec2020)         ? kWpTfHlg
                            : (space == kCsExtendedSrgbLinear) ? kWpTfExtLinear
                                                               : kWpTfSrgb;
        pMarshalFlags(creator, 3u /* set_primaries_named */, nullptr, creatorVer, 0u, primaries);
        pMarshalFlags(creator, 1u /* set_tf_named */, nullptr, creatorVer, 0u, tf);

        const uint32_t minLum10k = static_cast<uint32_t>(std::max(1l, std::lround(double(minNits) * 10000.0)));
        const uint32_t maxLum = static_cast<uint32_t>(std::max(100l, std::lround(double(maxNits))));
        const uint32_t refLum = static_cast<uint32_t>(std::max(80l, std::lround(double(paperWhiteNits))));
        const uint32_t cll = static_cast<uint32_t>(std::max(100l, std::lround(double(maxCll))));
        const uint32_t fall = static_cast<uint32_t>(std::max(50l, std::lround(double(maxFall))));
        pMarshalFlags(creator, 5u /* set_luminances */, nullptr, creatorVer, 0u, minLum10k, maxLum, refLum);
        if (space == kCsHdr10PqRec2020 || space == kCsHlgRec2020) {
            // BT.2020 primaries & D65 white point in 1/1,000,000 units per color-management-v1 spec.
            pMarshalFlags(creator, 6u /* set_mastering_display_primaries */, nullptr, creatorVer, 0u,
                          708000, 292000, 170000, 797000, 131000, 46000, 312700, 329000);
            pMarshalFlags(creator, 7u /* set_mastering_luminance */, nullptr, creatorVer, 0u, minLum10k, maxLum);
            pMarshalFlags(creator, 8u /* set_max_cll */, nullptr, creatorVer, 0u, cll);
            pMarshalFlags(creator, 9u /* set_max_fall */, nullptr, creatorVer, 0u, fall);
        }
        // opcode 0 (`create`) consumes & destroys the creator object and returns wp_image_description_v1.
        void *imgDesc = pMarshalFlags(creator, 0u, &kWpImageDescV1Interface, creatorVer, kWlMarshalFlagDestroy, nullptr);
        if (!imgDesc)
            return false;
        ImageDescState descState{};
        static const WpImageDescriptionListener kImageDescListener{&onImageDescFailed, &onImageDescReady};
        const int listenErr = pAddListener(
            imgDesc,
            reinterpret_cast<void (**)(void)>(const_cast<WpImageDescriptionListener *>(&kImageDescListener)),
            &descState);
        if (listenErr != 0 || pRoundtrip(wlDisplay) < 0 || descState.failed || !descState.ready) {
            pMarshalFlags(imgDesc, 0u /* destroy */, nullptr, pGetVersion(imgDesc), kWlMarshalFlagDestroy);
            if (pFlush)
                pFlush(wlDisplay);
            return false;
        }
        pMarshalFlags(colorSurface, 1u /* set_image_description */, nullptr, surfVer, 0u, imgDesc,
                      kWpRenderIntentPerceptual);
        pMarshalFlags(imgDesc, 0u /* destroy */, nullptr, pGetVersion(imgDesc), kWlMarshalFlagDestroy);
        if (pFlush)
            pFlush(wlDisplay);
        return true;
    }
};

struct LinuxSurfaceState {
    U windowKind = 0u; // 3 = Wayland, 4 = X11
    void *wlSurface = nullptr;
    void *wlDisplay = nullptr;
    void *wpColorManager = nullptr;
    void *wpColorSurface = nullptr;
    bool wpOwned = false;
    Q x11Window = 0u;
    void *x11Display = nullptr;
    void *vkDevice = nullptr;
    uint64_t vkSwapchain = 0u;
    U space = kCsSrgb;
    float minNits = 0.001f;
    float maxNits = 1000.0f;
    float maxCll = 1000.0f;
    float maxFall = 400.0f;
    float paperWhiteNits = 203.0f;
    bool vkHdrApplied = false;
    bool waylandHdrApplied = false;
};

std::mutex &linuxSurfaceRegistryLock() {
    static std::mutex m;
    return m;
}

std::unordered_map<WGPUSurface, LinuxSurfaceState> &linuxSurfaceRegistry() {
    static std::unordered_map<WGPUSurface, LinuxSurfaceState> map;
    return map;
}

void pushRuntimeHdrMetadataLocked(LinuxSurfaceState &st) {
    // 1. Dynamic Vulkan VK_EXT_hdr_metadata (`vkGetDeviceProcAddr(dev, "vkSetHdrMetadataEXT")`)
    if (st.vkDevice && st.vkSwapchain && (st.space == kCsHdr10PqRec2020 || st.space == kCsHlgRec2020 ||
                                          st.space == kCsExtendedSrgbLinear)) {
        st.vkHdrApplied = LinuxVulkanHdrApi::get().applyMetadata(st.vkDevice, st.vkSwapchain, st.minNits,
                                                                 st.maxNits, st.maxCll, st.maxFall);
    } else {
        st.vkHdrApplied = false;
    }

    // 2. Dynamic Wayland `wp_color_management_surface_v1` protocol hook
    if (st.windowKind == 3u && st.wlDisplay && st.wlSurface) {
        const auto &wl = LinuxWaylandColorApi::get();
        if (!st.wpColorSurface && wl.ready()) {
            if (wl.bindColorSurface(st.wlDisplay, st.wlSurface, &st.wpColorManager, &st.wpColorSurface))
                st.wpOwned = true;
        }
        if (st.wpColorManager && st.wpColorSurface) {
            st.waylandHdrApplied = wl.applyColorDescription(st.wlDisplay, st.wpColorManager, st.wpColorSurface,
                                                            st.space, st.minNits, st.maxNits, st.maxCll,
                                                            st.maxFall, st.paperWhiteNits);
        }
    }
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
        if (!surface) {
            error = "Wayland surface creation failed";
            return nullptr;
        }
        Lock g(linuxSurfaceRegistryLock());
        auto &st = linuxSurfaceRegistry()[surface.Get()];
        st.windowKind = 3u;
        st.wlSurface = source.surface;
        st.wlDisplay = source.display;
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
        if (!surface) {
            error = "X11 surface creation failed";
            return nullptr;
        }
        Lock g(linuxSurfaceRegistryLock());
        auto &st = linuxSurfaceRegistry()[surface.Get()];
        st.windowKind = 4u;
        st.x11Window = handleA;
        st.x11Display = source.display;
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
    if (c.surface) {
        Lock g(linuxSurfaceRegistryLock());
        auto it = linuxSurfaceRegistry().find(c.surface.Get());
        if (it != linuxSurfaceRegistry().end()) {
            const auto &st = it->second;
            out->white = st.paperWhiteNits;
            if (st.space == kCsHdr10PqRec2020 || st.space == kCsHlgRec2020 ||
                st.space == kCsExtendedSrgbLinear || st.vkHdrApplied || st.waylandHdrApplied) {
                out->peak = st.maxNits;
                const float ratio = std::max(1.0f, st.maxNits / std::max(st.paperWhiteNits, 80.0f));
                out->headroom = ratio;
                out->potential = ratio;
                out->current = ratio;
            }
        }
    }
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
        auto &st = linuxSurfaceRegistry()[c.surface.Get()];
        st.space = cfg.space;
        pushRuntimeHdrMetadataLocked(st);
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
    pushRuntimeHdrMetadataLocked(st);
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

PE_WGPU_EXPORT int pe_wgpu_linux_attach_vk_swapchain(pe::Q id, pe::Q vkDeviceHandle, pe::Q vkSwapchainHandle) {
    auto c = pe::find(id);
    if (!c || !c->surface)
        return -1;
    pe::Lock g(pe::platform::linuxSurfaceRegistryLock());
    auto &st = pe::platform::linuxSurfaceRegistry()[c->surface.Get()];
    st.vkDevice = reinterpret_cast<void *>(uintptr_t(vkDeviceHandle));
    st.vkSwapchain = static_cast<uint64_t>(vkSwapchainHandle);
    pe::platform::pushRuntimeHdrMetadataLocked(st);
    return 0;
}

PE_WGPU_EXPORT int pe_wgpu_linux_attach_wayland_color_surface(pe::Q id, pe::Q wpColorManagerHandle,
                                                              pe::Q wpColorSurfaceHandle) {
    auto c = pe::find(id);
    if (!c || !c->surface)
        return -1;
    pe::Lock g(pe::platform::linuxSurfaceRegistryLock());
    auto &st = pe::platform::linuxSurfaceRegistry()[c->surface.Get()];
    st.wpColorManager = reinterpret_cast<void *>(uintptr_t(wpColorManagerHandle));
    st.wpColorSurface = reinterpret_cast<void *>(uintptr_t(wpColorSurfaceHandle));
    st.wpOwned = false;
    pe::platform::pushRuntimeHdrMetadataLocked(st);
    return 0;
}

} // extern "C"
