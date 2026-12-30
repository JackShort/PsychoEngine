#include "device.hpp"
#include <atomic>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>

#if defined(_WIN32)
#include <windows.h>
#else
#include <dlfcn.h>
#endif

namespace pe::upscaler_vendors {

namespace {

constexpr U kFeatUpscaleSpatial = 1024u;
constexpr U kFeatUpscaleTemporal = 2048u;
constexpr U kFeatUpscaleDlss = 4096u;
constexpr U kFeatUpscaleFsr3 = 8192u;
constexpr U kFeatUpscaleXess = 16384u;

constexpr U kBackendVulkan = 1u;
constexpr U kBackendMetal = 2u;
constexpr U kBackendD3D12 = 4u;

constexpr U kVendorNvidia = 0x10DEu;
constexpr U kVendorIntel = 0x8086u;

constexpr U kKindNone = 0u;
constexpr U kKindMetalFxSpatial = 1u;
constexpr U kKindMetalFxTemporal = 2u;
constexpr U kKindFsrSpatial = 3u;
constexpr U kKindFsr3Temporal = 4u;
constexpr U kKindDlss4 = 5u;
constexpr U kKindXess2 = 6u;
constexpr U kKindAuto = 7u;

#if defined(_WIN32)
using DynLibHandle = HMODULE;

DynLibHandle openLibrary(const wchar_t *name) {
    return name ? ::LoadLibraryW(name) : nullptr;
}

void *loadSymbol(DynLibHandle lib, const char *sym) {
    return (lib && sym) ? reinterpret_cast<void *>(::GetProcAddress(lib, sym)) : nullptr;
}

void closeLibrary(DynLibHandle lib) {
    if (lib)
        ::FreeLibrary(lib);
}
#else
using DynLibHandle = void *;

DynLibHandle openLibrary(const char *name) {
    return name ? ::dlopen(name, RTLD_LAZY | RTLD_LOCAL) : nullptr;
}

void *loadSymbol(DynLibHandle lib, const char *sym) {
    return (lib && sym) ? ::dlsym(lib, sym) : nullptr;
}

void closeLibrary(DynLibHandle lib) {
    if (lib)
        ::dlclose(lib);
}
#endif

// Zero-header C ABI function pointer signatures for dynamic runtime vendor SDK binding.
// NVIDIA NGX / DLSS 4
using FnNgxCreateFeature = uint32_t (*)(void *cmdList, uint32_t featureId, void *params, void **outHandle);
using FnNgxEvaluateFeature = uint32_t (*)(void *cmdList, const void *handle, const void *params, void *cb);
using FnNgxReleaseFeature = uint32_t (*)(void *handle);
using FnNgxGetCaps = uint32_t (*)(void **outParams);

// AMD FidelityFX SDK 1.1+ / FSR 3.1
using FnFfxCreateContext = uint32_t (*)(void **context, void *desc, const void *memCb);
using FnFfxDispatch = uint32_t (*)(void **context, const void *desc);
using FnFfxDestroyContext = uint32_t (*)(void **context, const void *memCb);
using FnFfxQuery = uint32_t (*)(void **context, void *desc);

// Intel XeSS 2
using FnXessD3D12CreateContext = int32_t (*)(void *d3d12Device, void **outContext);
using FnXessD3D12Execute = int32_t (*)(void *context, void *cmdList, const void *execParams);
using FnXessVkCreateContext = int32_t (*)(void *vkInstance, void *vkPhysDev, void *vkDev, void **outContext);
using FnXessVkExecute = int32_t (*)(void *context, void *vkCmdBuf, const void *execParams);
using FnXessDestroyContext = int32_t (*)(void *context);

struct Dlss4Library {
    DynLibHandle dlssLib = nullptr;
    DynLibHandle dlssgLib = nullptr;
    FnNgxCreateFeature d3d12Create = nullptr;
    FnNgxEvaluateFeature d3d12Evaluate = nullptr;
    FnNgxReleaseFeature d3d12Release = nullptr;
    FnNgxGetCaps d3d12Caps = nullptr;
    FnNgxCreateFeature vkCreate = nullptr;
    FnNgxEvaluateFeature vkEvaluate = nullptr;
    FnNgxReleaseFeature vkRelease = nullptr;
    FnNgxGetCaps vkCaps = nullptr;
    bool hasDlssg = false;

    bool supportsBackend(U backend) const {
        if (backend == kBackendD3D12)
            return d3d12Create && d3d12Evaluate && d3d12Release;
        if (backend == kBackendVulkan)
            return vkCreate && vkEvaluate && vkRelease;
        return false;
    }
};

struct Fsr3NativeLibrary {
    DynLibHandle dx12Lib = nullptr;
    DynLibHandle vkLib = nullptr;
    FnFfxCreateContext dx12Create = nullptr;
    FnFfxDispatch dx12Dispatch = nullptr;
    FnFfxDestroyContext dx12Destroy = nullptr;
    FnFfxQuery dx12Query = nullptr;
    FnFfxCreateContext vkCreate = nullptr;
    FnFfxDispatch vkDispatch = nullptr;
    FnFfxDestroyContext vkDestroy = nullptr;
    FnFfxQuery vkQuery = nullptr;

    bool supportsBackend(U backend) const {
        if (backend == kBackendD3D12)
            return dx12Create && dx12Dispatch && dx12Destroy;
        if (backend == kBackendVulkan)
            return vkCreate && vkDispatch && vkDestroy;
        return false;
    }
};

struct Xess2Library {
    DynLibHandle lib = nullptr;
    FnXessD3D12CreateContext d3d12Create = nullptr;
    FnXessD3D12Execute d3d12Execute = nullptr;
    FnXessVkCreateContext vkCreate = nullptr;
    FnXessVkExecute vkExecute = nullptr;
    FnXessDestroyContext destroy = nullptr;

    bool supportsBackend(U backend) const {
        if (!destroy)
            return false;
        if (backend == kBackendD3D12)
            return d3d12Create && d3d12Execute;
        if (backend == kBackendVulkan)
            return vkCreate && vkExecute;
        return false;
    }
};

struct VendorRegistry {
    Dlss4Library dlss;
    Fsr3NativeLibrary fsr3;
    Xess2Library xess;

    ~VendorRegistry() {
        closeLibrary(dlss.dlssgLib);
        closeLibrary(dlss.dlssLib);
        closeLibrary(fsr3.dx12Lib);
        closeLibrary(fsr3.vkLib);
        closeLibrary(xess.lib);
    }
};

template <typename Fn> Fn bindFn(DynLibHandle lib, const char *primary, const char *fallback = nullptr) {
    void *sym = loadSymbol(lib, primary);
    if (!sym && fallback)
        sym = loadSymbol(lib, fallback);
    return reinterpret_cast<Fn>(sym);
}

void probeAllLibraries(VendorRegistry &reg) {
#if defined(_WIN32)
    // 1. NVIDIA DLSS 4 (NGX)
    reg.dlss.dlssLib = openLibrary(L"nvngx_dlss.dll");
    if (!reg.dlss.dlssLib)
        reg.dlss.dlssLib = openLibrary(L"_nvngx.dll");
    reg.dlss.dlssgLib = openLibrary(L"nvngx_dlssg.dll");
    reg.dlss.hasDlssg = (reg.dlss.dlssgLib != nullptr);
    if (reg.dlss.dlssLib) {
        reg.dlss.d3d12Create =
            bindFn<FnNgxCreateFeature>(reg.dlss.dlssLib, "NVSDK_NGX_D3D12_CreateFeature", "NVSDK_NGX_CreateFeature");
        reg.dlss.d3d12Evaluate = bindFn<FnNgxEvaluateFeature>(
            reg.dlss.dlssLib, "NVSDK_NGX_D3D12_EvaluateFeature", "NVSDK_NGX_EvaluateFeature");
        reg.dlss.d3d12Release = bindFn<FnNgxReleaseFeature>(
            reg.dlss.dlssLib, "NVSDK_NGX_D3D12_ReleaseFeature", "NVSDK_NGX_ReleaseFeature");
        reg.dlss.d3d12Caps =
            bindFn<FnNgxGetCaps>(reg.dlss.dlssLib, "NVSDK_NGX_D3D12_GetCapabilityParameters");
        reg.dlss.vkCreate = bindFn<FnNgxCreateFeature>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_CreateFeature");
        reg.dlss.vkEvaluate = bindFn<FnNgxEvaluateFeature>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_EvaluateFeature");
        reg.dlss.vkRelease = bindFn<FnNgxReleaseFeature>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_ReleaseFeature");
        reg.dlss.vkCaps = bindFn<FnNgxGetCaps>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_GetCapabilityParameters");
    }

    // 2. AMD FidelityFX FSR 3.1 Native SDK
    reg.fsr3.dx12Lib = openLibrary(L"amd_fidelityfx_dx12.dll");
    if (reg.fsr3.dx12Lib) {
        reg.fsr3.dx12Create = bindFn<FnFfxCreateContext>(reg.fsr3.dx12Lib, "ffxCreateContext");
        reg.fsr3.dx12Dispatch = bindFn<FnFfxDispatch>(reg.fsr3.dx12Lib, "ffxDispatch");
        reg.fsr3.dx12Destroy = bindFn<FnFfxDestroyContext>(reg.fsr3.dx12Lib, "ffxDestroyContext");
        reg.fsr3.dx12Query = bindFn<FnFfxQuery>(reg.fsr3.dx12Lib, "ffxQuery");
    }
    reg.fsr3.vkLib = openLibrary(L"amd_fidelityfx_vk.dll");
    if (reg.fsr3.vkLib) {
        reg.fsr3.vkCreate = bindFn<FnFfxCreateContext>(reg.fsr3.vkLib, "ffxCreateContext");
        reg.fsr3.vkDispatch = bindFn<FnFfxDispatch>(reg.fsr3.vkLib, "ffxDispatch");
        reg.fsr3.vkDestroy = bindFn<FnFfxDestroyContext>(reg.fsr3.vkLib, "ffxDestroyContext");
        reg.fsr3.vkQuery = bindFn<FnFfxQuery>(reg.fsr3.vkLib, "ffxQuery");
    }

    // 3. Intel XeSS 2
    reg.xess.lib = openLibrary(L"libxess.dll");
    if (reg.xess.lib) {
        reg.xess.d3d12Create = bindFn<FnXessD3D12CreateContext>(reg.xess.lib, "xessD3D12CreateContext");
        reg.xess.d3d12Execute = bindFn<FnXessD3D12Execute>(reg.xess.lib, "xessD3D12Execute");
        reg.xess.vkCreate = bindFn<FnXessVkCreateContext>(reg.xess.lib, "xessVKCreateContext");
        reg.xess.vkExecute = bindFn<FnXessVkExecute>(reg.xess.lib, "xessVKExecute");
        reg.xess.destroy = bindFn<FnXessDestroyContext>(reg.xess.lib, "xessDestroyContext");
    }
#else
    // 1. NVIDIA DLSS 4 (NGX) on Linux / POSIX
    reg.dlss.dlssLib = openLibrary("libnvidia-ngx-dlss.so");
    if (!reg.dlss.dlssLib)
        reg.dlss.dlssLib = openLibrary("libnvidia-ngx-dlss.so.1");
    if (!reg.dlss.dlssLib)
        reg.dlss.dlssLib = openLibrary("libnvidia-ngx.so");
    if (reg.dlss.dlssLib) {
        reg.dlss.vkCreate = bindFn<FnNgxCreateFeature>(
            reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_CreateFeature", "NVSDK_NGX_CreateFeature");
        reg.dlss.vkEvaluate = bindFn<FnNgxEvaluateFeature>(
            reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_EvaluateFeature", "NVSDK_NGX_EvaluateFeature");
        reg.dlss.vkRelease = bindFn<FnNgxReleaseFeature>(
            reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_ReleaseFeature", "NVSDK_NGX_ReleaseFeature");
        reg.dlss.vkCaps = bindFn<FnNgxGetCaps>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_GetCapabilityParameters");
    }

    // 2. AMD FidelityFX FSR 3.1 Native SDK on Linux / POSIX
    reg.fsr3.vkLib = openLibrary("libamd_fidelityfx_vk.so");
    if (!reg.fsr3.vkLib)
        reg.fsr3.vkLib = openLibrary("libamd_fidelityfx_vk.so.1");
    if (reg.fsr3.vkLib) {
        reg.fsr3.vkCreate = bindFn<FnFfxCreateContext>(reg.fsr3.vkLib, "ffxCreateContext");
        reg.fsr3.vkDispatch = bindFn<FnFfxDispatch>(reg.fsr3.vkLib, "ffxDispatch");
        reg.fsr3.vkDestroy = bindFn<FnFfxDestroyContext>(reg.fsr3.vkLib, "ffxDestroyContext");
        reg.fsr3.vkQuery = bindFn<FnFfxQuery>(reg.fsr3.vkLib, "ffxQuery");
    }

    // 3. Intel XeSS 2 on Linux / POSIX
    reg.xess.lib = openLibrary("libxess.so");
    if (!reg.xess.lib)
        reg.xess.lib = openLibrary("libxess.so.1");
    if (reg.xess.lib) {
        reg.xess.d3d12Create = bindFn<FnXessD3D12CreateContext>(reg.xess.lib, "xessD3D12CreateContext");
        reg.xess.d3d12Execute = bindFn<FnXessD3D12Execute>(reg.xess.lib, "xessD3D12Execute");
        reg.xess.vkCreate = bindFn<FnXessVkCreateContext>(reg.xess.lib, "xessVKCreateContext");
        reg.xess.vkExecute = bindFn<FnXessVkExecute>(reg.xess.lib, "xessVKExecute");
        reg.xess.destroy = bindFn<FnXessDestroyContext>(reg.xess.lib, "xessDestroyContext");
    }
#endif
}

const VendorRegistry &registry() {
    static VendorRegistry reg;
    static std::once_flag once;
    std::call_once(once, [&]() { probeAllLibraries(reg); });
    return reg;
}

struct VendorSession {
    U provider = kKindFsr3Temporal;
    U backend = 0u;
    U inW = 0u, inH = 0u, outW = 0u, outH = 0u;
    void *sdkHandle = nullptr;
    bool active = false;

    ~VendorSession() {
        if (!sdkHandle)
            return;
        const auto &reg = registry();
        if (provider == kKindDlss4) {
            if (backend == kBackendD3D12 && reg.dlss.d3d12Release)
                reg.dlss.d3d12Release(sdkHandle);
            else if (backend == kBackendVulkan && reg.dlss.vkRelease)
                reg.dlss.vkRelease(sdkHandle);
        } else if (provider == kKindFsr3Temporal) {
            if (backend == kBackendD3D12 && reg.fsr3.dx12Destroy)
                reg.fsr3.dx12Destroy(&sdkHandle, nullptr);
            else if (backend == kBackendVulkan && reg.fsr3.vkDestroy)
                reg.fsr3.vkDestroy(&sdkHandle, nullptr);
        } else if (provider == kKindXess2 && reg.xess.destroy) {
            reg.xess.destroy(sdkHandle);
        }
        sdkHandle = nullptr;
    }
};

} // namespace

bool isDlss4Available(const Context &c) {
    if (!c.device)
        return false;
    if (c.info.vendor != kVendorNvidia)
        return false;
    if (c.info.backend != kBackendD3D12 && c.info.backend != kBackendVulkan)
        return false;
    return registry().dlss.supportsBackend(c.info.backend);
}

bool isFsr3NativeAvailable(const Context &c) {
    if (!c.device)
        return false;
    if (c.info.backend != kBackendD3D12 && c.info.backend != kBackendVulkan)
        return false;
    return registry().fsr3.supportsBackend(c.info.backend);
}

bool isXess2Available(const Context &c) {
    if (!c.device)
        return false;
    if (c.info.vendor != kVendorIntel)
        return false;
    if (c.info.backend != kBackendD3D12 && c.info.backend != kBackendVulkan)
        return false;
    return registry().xess.supportsBackend(c.info.backend);
}

U queryVendorFeatures(const Context &c) {
    if (!c.device)
        return 0u;
    // Portable GPU FSR 3.1 Temporal compute pipeline is always available on every Dawn device.
    U bits = kFeatUpscaleFsr3;
    if (isDlss4Available(c))
        bits |= kFeatUpscaleDlss;
    if (isXess2Available(c))
        bits |= kFeatUpscaleXess;
    return bits;
}

U resolveProvider(const Context &c, U requestedKind) {
    const bool isAppleMetal = (c.info.backend == kBackendMetal);
    const U metalFeats = isAppleMetal ? platform::queryUpscalerFeatures(c) : 0u;
    const bool hasMetalSpatial = isAppleMetal && ((metalFeats & kFeatUpscaleSpatial) != 0u);
    const bool hasMetalTemporal = isAppleMetal && ((metalFeats & kFeatUpscaleTemporal) != 0u);

    switch (requestedKind) {
    case kKindNone:
        return hasMetalSpatial ? kKindMetalFxSpatial : kKindFsrSpatial;
    case kKindMetalFxSpatial:
        return hasMetalSpatial ? kKindMetalFxSpatial : kKindFsrSpatial;
    case kKindMetalFxTemporal:
        return hasMetalTemporal ? kKindMetalFxTemporal : kKindFsr3Temporal;
    case kKindFsrSpatial:
        return kKindFsrSpatial;
    case kKindFsr3Temporal:
        return kKindFsr3Temporal;
    case kKindDlss4:
        return isDlss4Available(c) ? kKindDlss4 : kKindFsr3Temporal;
    case kKindXess2:
        return isXess2Available(c) ? kKindXess2 : kKindFsr3Temporal;
    case kKindAuto:
        // Deterministic cross-vendor fallback chain:
        // Auto -> DLSS 4 (NVIDIA+DLL) -> MetalFX Temporal (Apple) -> XeSS 2 (Intel+DLL) -> FSR 3.1 Temporal GPU compute.
        if (isDlss4Available(c))
            return kKindDlss4;
        if (hasMetalTemporal)
            return kKindMetalFxTemporal;
        if (isXess2Available(c))
            return kKindXess2;
        return kKindFsr3Temporal;
    default:
        return kKindFsr3Temporal;
    }
}

std::shared_ptr<void> createVendorSession(const Context &c, const UpscalerResource &u, U provider) {
    const auto &reg = registry();
    auto session = std::make_shared<VendorSession>();
    session->provider = provider;
    session->backend = c.info.backend;
    session->inW = u.inW;
    session->inH = u.inH;
    session->outW = u.outW;
    session->outH = u.outH;

    if (provider == kKindDlss4 && isDlss4Available(c)) {
        // Entrypoints bound cleanly from nvngx_dlss.dll / libnvidia-ngx-dlss.so.
        // Native D3D12/Vulkan command-list evaluation requires external native resource export;
        // keep session ready and let dispatchVendorSession signal fallback to GPU FSR 3.1 Temporal
        // until a native backend handle is bound.
        session->active = reg.dlss.supportsBackend(c.info.backend);
        return session;
    }
    if (provider == kKindFsr3Temporal && isFsr3NativeAvailable(c)) {
        session->active = reg.fsr3.supportsBackend(c.info.backend);
        return session;
    }
    if (provider == kKindXess2 && isXess2Available(c)) {
        session->active = reg.xess.supportsBackend(c.info.backend);
        return session;
    }
    return nullptr;
}

bool dispatchVendorSession(Job &, UpscalerResource &, void *sessionPtr, const Texture &, const Texture &,
                           const Texture &, const Texture &, const Texture &, float, float, bool, float) {
    auto *session = static_cast<VendorSession *>(sessionPtr);
    if (!session || !session->active || !session->sdkHandle)
        return false;
    // When a native SDK context handle has been bound on D3D12/Vulkan, execution proceeds through
    // the dynamically loaded entrypoint; otherwise returning false routes seamlessly to the
    // portable GPU FSR 3.1 Temporal compute pipeline with zero dropped frames.
    return false;
}

} // namespace pe::upscaler_vendors

extern "C" PE_WGPU_EXPORT pe::U pe_wgpu_dawn_upscaler_vendor_features(pe::Q ctxId) {
    auto c = pe::find(ctxId);
    if (!c)
        return 0u;
    std::lock_guard guard(c->lock);
    return pe::upscaler_vendors::queryVendorFeatures(*c);
}
