#include "device.hpp"
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>

#if defined(_WIN32)
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <wrl/client.h>
#include <dawn/native/D3D12Backend.h>
#define PE_VENDOR_HAS_D3D12 1
#else
#include <dlfcn.h>
#if defined(__linux__) && defined(__has_include)
#if __has_include(<vulkan/vulkan.h>) && __has_include(<dawn/native/VulkanBackend.h>)
#include <unistd.h>
#include <vulkan/vulkan.h>
#include <dawn/native/VulkanBackend.h>
#define PE_VENDOR_HAS_VULKAN 1
#endif
#endif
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

// NVIDIA NGX feature & result constants (zero SDK header dependency)
[[maybe_unused]] constexpr uint32_t kNgxFeatureSuperSampling = 1u;
[[maybe_unused]] constexpr uint32_t kNgxResultSuccess = 1u;
[[maybe_unused]] constexpr uint32_t kNgxFlagIsHdr = 1u << 0u;
[[maybe_unused]] constexpr uint32_t kNgxFlagMvLowRes = 1u << 1u;
[[maybe_unused]] constexpr uint32_t kNgxFlagDepthInverted = 1u << 3u;
[[maybe_unused]] constexpr uint32_t kNgxFlagDoSharpening = 1u << 4u;

// Intel XeSS 2 quality & init flag constants (zero SDK header dependency)
[[maybe_unused]] constexpr int32_t kXessResultSuccess = 0;
[[maybe_unused]] constexpr uint32_t kXessQualityBalanced = 102u;
[[maybe_unused]] constexpr uint32_t kXessQualityQuality = 103u;
[[maybe_unused]] constexpr uint32_t kXessQualityPerformance = 101u;
[[maybe_unused]] constexpr uint32_t kXessQualityUltraPerformance = 100u;
[[maybe_unused]] constexpr uint32_t kXessQualityUltraQuality = 104u;
[[maybe_unused]] constexpr uint32_t kXessQualityAA = 106u;
[[maybe_unused]] constexpr uint32_t kXessInitFlagInvertedDepth = 1u << 1u;
[[maybe_unused]] constexpr uint32_t kXessInitFlagEnableAutoExposure = 1u << 3u;
[[maybe_unused]] constexpr uint32_t kXessInitFlagUseLdrInputs = 1u << 4u;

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
using FnNgxAllocParams = uint32_t (*)(void **outParams);
using FnNgxDestroyParams = uint32_t (*)(void *params);
using FnNgxParamSetUi = void (*)(void *params, const char *name, uint32_t val);
using FnNgxParamSetI = void (*)(void *params, const char *name, int32_t val);
using FnNgxParamSetF = void (*)(void *params, const char *name, float val);
using FnNgxParamSetPtr = void (*)(void *params, const char *name, void *val);

// AMD FidelityFX SDK 1.1+ / FSR 3.1
using FnFfxCreateContext = uint32_t (*)(void **context, void *desc, const void *memCb);
using FnFfxDispatch = uint32_t (*)(void **context, const void *desc);
using FnFfxDestroyContext = uint32_t (*)(void **context, const void *memCb);
using FnFfxQuery = uint32_t (*)(void **context, void *desc);

// Intel XeSS 2
struct Xess2d {
    uint32_t x = 0u;
    uint32_t y = 0u;
};

struct XessD3D12InitParams {
    Xess2d outputResolution{};
    uint32_t qualitySetting = kXessQualityQuality;
    uint32_t initFlags = 0u;
    uint32_t creationNodeMask = 1u;
    uint32_t visibleNodeMask = 1u;
    void *pTempBufferHeap = nullptr;
    uint64_t bufferHeapOffset = 0u;
    void *pTempTextureHeap = nullptr;
    uint64_t textureHeapOffset = 0u;
    void *pPipelineLibrary = nullptr;
};

struct XessD3D12ExecuteParams {
    void *pColorTexture = nullptr;
    void *pVelocityTexture = nullptr;
    void *pDepthTexture = nullptr;
    void *pExposureScaleTexture = nullptr;
    void *pResponsivePixelMaskTexture = nullptr;
    void *pOutputTexture = nullptr;
    float jitterOffsetX = 0.0f;
    float jitterOffsetY = 0.0f;
    float exposureScale = 1.0f;
    uint32_t resetHistory = 0u;
    uint32_t inputWidth = 0u;
    uint32_t inputHeight = 0u;
    Xess2d inputColorBase{};
    Xess2d inputMotionVectorBase{};
    Xess2d inputDepthBase{};
    Xess2d inputResponsiveMaskBase{};
    Xess2d reservedMask{};
    Xess2d outputColorBase{};
};

struct XessVkImageViewInfo {
    uint64_t imageView = 0u;
    uint64_t image = 0u;
    uint32_t subresourceAspectMask = 1u;
    uint32_t baseMipLevel = 0u;
    uint32_t levelCount = 1u;
    uint32_t baseArrayLayer = 0u;
    uint32_t layerCount = 1u;
    uint32_t format = 0u;
    uint32_t width = 0u;
    uint32_t height = 0u;
};

struct XessVkInitParams {
    Xess2d outputResolution{};
    uint32_t qualitySetting = kXessQualityQuality;
    uint32_t initFlags = 0u;
    uint32_t creationNodeMask = 1u;
    uint32_t visibleNodeMask = 1u;
    uint64_t tempBufferHeap = 0u;
    uint64_t bufferHeapOffset = 0u;
    uint64_t tempTextureHeap = 0u;
    uint64_t textureHeapOffset = 0u;
    uint64_t pipelineCache = 0u;
};

struct XessVkExecuteParams {
    XessVkImageViewInfo colorTexture{};
    XessVkImageViewInfo velocityTexture{};
    XessVkImageViewInfo depthTexture{};
    XessVkImageViewInfo exposureScaleTexture{};
    XessVkImageViewInfo responsivePixelMaskTexture{};
    XessVkImageViewInfo outputTexture{};
    float jitterOffsetX = 0.0f;
    float jitterOffsetY = 0.0f;
    float exposureScale = 1.0f;
    uint32_t resetHistory = 0u;
    uint32_t inputWidth = 0u;
    uint32_t inputHeight = 0u;
    Xess2d inputColorBase{};
    Xess2d inputMotionVectorBase{};
    Xess2d inputDepthBase{};
    Xess2d inputResponsiveMaskBase{};
    Xess2d reservedMask{};
    Xess2d outputColorBase{};
};

using FnXessD3D12CreateContext = int32_t (*)(void *d3d12Device, void **outContext);
using FnXessD3D12Init = int32_t (*)(void *context, const XessD3D12InitParams *initParams);
using FnXessD3D12Execute = int32_t (*)(void *context, void *cmdList, const XessD3D12ExecuteParams *execParams);
using FnXessVkCreateContext = int32_t (*)(void *vkInstance, void *vkPhysDev, void *vkDev, void **outContext);
using FnXessVkInit = int32_t (*)(void *context, const XessVkInitParams *initParams);
using FnXessVkExecute = int32_t (*)(void *context, void *vkCmdBuf, const XessVkExecuteParams *execParams);
using FnXessSetScale = int32_t (*)(void *context, float x, float y);
using FnXessDestroyContext = int32_t (*)(void *context);

struct Dlss4Library {
    DynLibHandle dlssLib = nullptr;
    DynLibHandle dlssgLib = nullptr;
    FnNgxCreateFeature d3d12Create = nullptr;
    FnNgxEvaluateFeature d3d12Evaluate = nullptr;
    FnNgxReleaseFeature d3d12Release = nullptr;
    FnNgxGetCaps d3d12Caps = nullptr;
    FnNgxAllocParams d3d12AllocParams = nullptr;
    FnNgxDestroyParams d3d12DestroyParams = nullptr;
    FnNgxCreateFeature vkCreate = nullptr;
    FnNgxEvaluateFeature vkEvaluate = nullptr;
    FnNgxReleaseFeature vkRelease = nullptr;
    FnNgxGetCaps vkCaps = nullptr;
    FnNgxAllocParams vkAllocParams = nullptr;
    FnNgxDestroyParams vkDestroyParams = nullptr;
    FnNgxParamSetUi paramSetUi = nullptr;
    FnNgxParamSetI paramSetI = nullptr;
    FnNgxParamSetF paramSetF = nullptr;
    FnNgxParamSetPtr paramSetD3d12Res = nullptr;
    FnNgxParamSetPtr paramSetPtr = nullptr;
    bool hasDlssg = false;

    bool supportsBackend(U backend) const {
        if (backend == kBackendD3D12)
            return d3d12Create && d3d12Evaluate && d3d12Release;
        if (backend == kBackendVulkan)
            return vkCreate && vkEvaluate && vkRelease;
        return false;
    }

    bool canBindParams(U backend) const {
        if (!paramSetUi || !paramSetI || !paramSetF)
            return false;
        if (backend == kBackendD3D12)
            return d3d12AllocParams && d3d12DestroyParams && (paramSetD3d12Res || paramSetPtr);
        if (backend == kBackendVulkan)
            return vkAllocParams && vkDestroyParams && paramSetPtr;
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
    FnXessD3D12Init d3d12Init = nullptr;
    FnXessD3D12Execute d3d12Execute = nullptr;
    FnXessVkCreateContext vkCreate = nullptr;
    FnXessVkInit vkInit = nullptr;
    FnXessVkExecute vkExecute = nullptr;
    FnXessSetScale setJitterScale = nullptr;
    FnXessSetScale setVelocityScale = nullptr;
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
        reg.dlss.d3d12AllocParams =
            bindFn<FnNgxAllocParams>(reg.dlss.dlssLib, "NVSDK_NGX_D3D12_AllocateParameters");
        reg.dlss.d3d12DestroyParams =
            bindFn<FnNgxDestroyParams>(reg.dlss.dlssLib, "NVSDK_NGX_D3D12_DestroyParameters");
        reg.dlss.vkCreate = bindFn<FnNgxCreateFeature>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_CreateFeature");
        reg.dlss.vkEvaluate = bindFn<FnNgxEvaluateFeature>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_EvaluateFeature");
        reg.dlss.vkRelease = bindFn<FnNgxReleaseFeature>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_ReleaseFeature");
        reg.dlss.vkCaps = bindFn<FnNgxGetCaps>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_GetCapabilityParameters");
        reg.dlss.vkAllocParams =
            bindFn<FnNgxAllocParams>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_AllocateParameters");
        reg.dlss.vkDestroyParams =
            bindFn<FnNgxDestroyParams>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_DestroyParameters");
        reg.dlss.paramSetUi = bindFn<FnNgxParamSetUi>(reg.dlss.dlssLib, "NVSDK_NGX_Parameter_SetUI");
        reg.dlss.paramSetI = bindFn<FnNgxParamSetI>(reg.dlss.dlssLib, "NVSDK_NGX_Parameter_SetI");
        reg.dlss.paramSetF = bindFn<FnNgxParamSetF>(reg.dlss.dlssLib, "NVSDK_NGX_Parameter_SetF");
        reg.dlss.paramSetD3d12Res =
            bindFn<FnNgxParamSetPtr>(reg.dlss.dlssLib, "NVSDK_NGX_Parameter_SetD3d12Resource");
        reg.dlss.paramSetPtr =
            bindFn<FnNgxParamSetPtr>(reg.dlss.dlssLib, "NVSDK_NGX_Parameter_SetVoidPointer");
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
        reg.xess.d3d12Init = bindFn<FnXessD3D12Init>(reg.xess.lib, "xessD3D12Init");
        reg.xess.d3d12Execute = bindFn<FnXessD3D12Execute>(reg.xess.lib, "xessD3D12Execute");
        reg.xess.vkCreate = bindFn<FnXessVkCreateContext>(reg.xess.lib, "xessVKCreateContext");
        reg.xess.vkInit = bindFn<FnXessVkInit>(reg.xess.lib, "xessVKInit");
        reg.xess.vkExecute = bindFn<FnXessVkExecute>(reg.xess.lib, "xessVKExecute");
        reg.xess.setJitterScale = bindFn<FnXessSetScale>(reg.xess.lib, "xessSetJitterScale");
        reg.xess.setVelocityScale = bindFn<FnXessSetScale>(reg.xess.lib, "xessSetVelocityScale");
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
        reg.dlss.vkAllocParams =
            bindFn<FnNgxAllocParams>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_AllocateParameters");
        reg.dlss.vkDestroyParams =
            bindFn<FnNgxDestroyParams>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_DestroyParameters");
        reg.dlss.paramSetUi = bindFn<FnNgxParamSetUi>(reg.dlss.dlssLib, "NVSDK_NGX_Parameter_SetUI");
        reg.dlss.paramSetI = bindFn<FnNgxParamSetI>(reg.dlss.dlssLib, "NVSDK_NGX_Parameter_SetI");
        reg.dlss.paramSetF = bindFn<FnNgxParamSetF>(reg.dlss.dlssLib, "NVSDK_NGX_Parameter_SetF");
        reg.dlss.paramSetPtr =
            bindFn<FnNgxParamSetPtr>(reg.dlss.dlssLib, "NVSDK_NGX_Parameter_SetVoidPointer");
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
        reg.xess.d3d12Init = bindFn<FnXessD3D12Init>(reg.xess.lib, "xessD3D12Init");
        reg.xess.d3d12Execute = bindFn<FnXessD3D12Execute>(reg.xess.lib, "xessD3D12Execute");
        reg.xess.vkCreate = bindFn<FnXessVkCreateContext>(reg.xess.lib, "xessVKCreateContext");
        reg.xess.vkInit = bindFn<FnXessVkInit>(reg.xess.lib, "xessVKInit");
        reg.xess.vkExecute = bindFn<FnXessVkExecute>(reg.xess.lib, "xessVKExecute");
        reg.xess.setJitterScale = bindFn<FnXessSetScale>(reg.xess.lib, "xessSetJitterScale");
        reg.xess.setVelocityScale = bindFn<FnXessSetScale>(reg.xess.lib, "xessSetVelocityScale");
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

[[maybe_unused]] uint32_t xessQualityForScale(U inW, U outW) {
    const float ratio = inW ? float(outW) / float(inW) : 1.0f;
    if (ratio >= 2.75f)
        return kXessQualityUltraPerformance;
    if (ratio >= 1.85f)
        return kXessQualityPerformance;
    if (ratio >= 1.60f)
        return kXessQualityBalanced;
    if (ratio >= 1.40f)
        return kXessQualityQuality;
    if (ratio >= 1.15f)
        return kXessQualityUltraQuality;
    return kXessQualityAA;
}

[[maybe_unused]] uint32_t dlssQualityForScale(U inW, U outW) {
    const float ratio = inW ? float(outW) / float(inW) : 1.0f;
    if (ratio >= 2.75f)
        return 3u; // UltraPerformance
    if (ratio >= 1.85f)
        return 0u; // MaxPerf
    if (ratio >= 1.60f)
        return 1u; // Balanced
    if (ratio >= 1.40f)
        return 2u; // MaxQuality
    if (ratio >= 1.15f)
        return 4u; // UltraQuality
    return 5u;     // DLAA
}

#if defined(PE_VENDOR_HAS_D3D12)
using Microsoft::WRL::ComPtr;

DXGI_FORMAT dxgiFormatFor(TextureFormat fmt) {
    switch (fmt) {
    case TextureFormat::RGBA16Float:
        return DXGI_FORMAT_R16G16B16A16_FLOAT;
    case TextureFormat::RG16Float:
        return DXGI_FORMAT_R16G16_FLOAT;
    case TextureFormat::R32Float:
    case TextureFormat::Depth32Float:
        return DXGI_FORMAT_R32_FLOAT;
    case TextureFormat::RGBA8Unorm:
    case TextureFormat::RGBA8UnormSrgb:
        return DXGI_FORMAT_R8G8B8A8_UNORM;
    case TextureFormat::BGRA8Unorm:
    case TextureFormat::BGRA8UnormSrgb:
        return DXGI_FORMAT_B8G8R8A8_UNORM;
    case TextureFormat::RGB10A2Unorm:
        return DXGI_FORMAT_R10G10B10A2_UNORM;
    default:
        return DXGI_FORMAT_UNKNOWN;
    }
}

struct D3D12SharedTexBridge {
    ComPtr<ID3D12Resource> d3dRes;
    HANDLE sharedHandle = nullptr;
    SharedTextureMemory stm;
    Texture dawnTex;
    U width = 0u, height = 0u;

    ~D3D12SharedTexBridge() {
        dawnTex = nullptr;
        stm = nullptr;
        d3dRes.Reset();
        if (sharedHandle) {
            CloseHandle(sharedHandle);
            sharedHandle = nullptr;
        }
    }

    bool init(const Context &c, ID3D12Device *dev, U w, U h, TextureFormat dawnFmt, TextureUsage dawnUsage,
              D3D12_RESOURCE_FLAGS d3dFlags) {
        const DXGI_FORMAT dxgiFmt = dxgiFormatFor(dawnFmt);
        if (!dev || dxgiFmt == DXGI_FORMAT_UNKNOWN || !w || !h)
            return false;
        D3D12_HEAP_PROPERTIES heapProps{};
        heapProps.Type = D3D12_HEAP_TYPE_DEFAULT;
        D3D12_RESOURCE_DESC desc{};
        desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        desc.Width = w;
        desc.Height = h;
        desc.DepthOrArraySize = 1;
        desc.MipLevels = 1;
        desc.Format = dxgiFmt;
        desc.SampleDesc.Count = 1;
        desc.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
        desc.Flags = d3dFlags | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS;
        if (FAILED(dev->CreateCommittedResource(&heapProps, D3D12_HEAP_FLAG_SHARED, &desc,
                                                D3D12_RESOURCE_STATE_COMMON, nullptr, IID_PPV_ARGS(&d3dRes))))
            return false;
        if (FAILED(dev->CreateSharedHandle(d3dRes.Get(), nullptr, GENERIC_ALL, nullptr, &sharedHandle)))
            return false;
        SharedTextureMemoryDXGISharedHandleDescriptor dxgiDesc{};
        dxgiDesc.handle = sharedHandle;
        dxgiDesc.useKeyedMutex = false;
        SharedTextureMemoryDescriptor stmDesc{};
        stmDesc.nextInChain = &dxgiDesc;
        stm = c.device.ImportSharedTextureMemory(&stmDesc);
        if (!stm)
            return false;
        TextureDescriptor td{};
        td.size = {w, h, 1};
        td.format = dawnFmt;
        td.usage = dawnUsage;
        dawnTex = stm.CreateTexture(&td);
        if (!dawnTex)
            return false;
        width = w;
        height = h;
        return true;
    }
};

struct D3D12VendorBridge {
    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12CommandAllocator> alloc;
    ComPtr<ID3D12GraphicsCommandList> cmdList;
    ComPtr<ID3D12Fence> fence;
    HANDLE fenceEvent = nullptr;
    UINT64 fenceValue = 0u;
    D3D12SharedTexBridge colorIn;
    D3D12SharedTexBridge depthIn;
    D3D12SharedTexBridge motionIn;
    D3D12SharedTexBridge colorOut;

    ~D3D12VendorBridge() {
        if (fenceEvent) {
            CloseHandle(fenceEvent);
            fenceEvent = nullptr;
        }
    }

    bool init(const Context &c, const UpscalerResource &u) {
        device = dawn::native::d3d12::GetD3D12Device(c.device.Get());
        if (!device)
            return false;
        D3D12_COMMAND_QUEUE_DESC qd{};
        qd.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
        if (FAILED(device->CreateCommandQueue(&qd, IID_PPV_ARGS(&queue))))
            return false;
        if (FAILED(device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&alloc))))
            return false;
        if (FAILED(device->CreateCommandList(0u, D3D12_COMMAND_LIST_TYPE_DIRECT, alloc.Get(), nullptr,
                                             IID_PPV_ARGS(&cmdList))))
            return false;
        if (FAILED(cmdList->Close()))
            return false;
        if (FAILED(device->CreateFence(0u, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence))))
            return false;
        fenceEvent = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        if (!fenceEvent)
            return false;

        TextureFormat colorFmt = pe::format(u.colorFmt, c.format);
        if (colorFmt == TextureFormat::RGBA8UnormSrgb)
            colorFmt = TextureFormat::RGBA8Unorm;
        else if (colorFmt == TextureFormat::BGRA8UnormSrgb)
            colorFmt = TextureFormat::BGRA8Unorm;
        TextureFormat motionFmt =
            u.motionFmt != 255u ? pe::format(u.motionFmt, TextureFormat::RG16Float) : TextureFormat::RG16Float;

        if (!colorIn.init(c, device.Get(), u.inW, u.inH, colorFmt,
                          TextureUsage::CopyDst | TextureUsage::TextureBinding, D3D12_RESOURCE_FLAG_NONE))
            return false;
        if (!depthIn.init(c, device.Get(), u.inW, u.inH, TextureFormat::R32Float,
                          TextureUsage::CopyDst | TextureUsage::TextureBinding, D3D12_RESOURCE_FLAG_NONE))
            return false;
        if (!motionIn.init(c, device.Get(), u.inW, u.inH, motionFmt,
                           TextureUsage::CopyDst | TextureUsage::TextureBinding, D3D12_RESOURCE_FLAG_NONE))
            return false;
        if (!colorOut.init(c, device.Get(), u.outW, u.outH, colorFmt,
                           TextureUsage::CopySrc | TextureUsage::TextureBinding,
                           D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET))
            return false;
        return true;
    }

    bool resetCmdList() {
        if (FAILED(alloc->Reset()))
            return false;
        return SUCCEEDED(cmdList->Reset(alloc.Get(), nullptr));
    }

    bool executeAndWait() {
        if (FAILED(cmdList->Close()))
            return false;
        ID3D12CommandList *lists[] = {cmdList.Get()};
        queue->ExecuteCommandLists(1u, lists);
        const UINT64 target = ++fenceValue;
        if (FAILED(queue->Signal(fence.Get(), target)))
            return false;
        if (fence->GetCompletedValue() < target) {
            if (FAILED(fence->SetEventOnCompletion(target, fenceEvent)))
                return false;
            WaitForSingleObject(fenceEvent, 10000u);
        }
        return true;
    }
};
#endif

struct VendorSession {
    U provider = kKindFsr3Temporal;
    U backend = 0u;
    U inW = 0u, inH = 0u, outW = 0u, outH = 0u;
    U mode = 0u;
    void *sdkHandle = nullptr;
    void *ngxParams = nullptr;
    bool active = false;
#if defined(PE_VENDOR_HAS_D3D12)
    std::unique_ptr<D3D12VendorBridge> d3d12;
#endif

    ~VendorSession() {
        const auto &reg = registry();
        if (sdkHandle) {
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
        if (ngxParams) {
            if (backend == kBackendD3D12 && reg.dlss.d3d12DestroyParams)
                reg.dlss.d3d12DestroyParams(ngxParams);
            else if (backend == kBackendVulkan && reg.dlss.vkDestroyParams)
                reg.dlss.vkDestroyParams(ngxParams);
            ngxParams = nullptr;
        }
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
    session->mode = u.mode;

#if defined(PE_VENDOR_HAS_D3D12)
    if (c.info.backend == kBackendD3D12 &&
        ((provider == kKindDlss4 && isDlss4Available(c)) || (provider == kKindXess2 && isXess2Available(c)))) {
        auto bridge = std::make_unique<D3D12VendorBridge>();
        if (bridge->init(c, u)) {
            if (provider == kKindDlss4 && reg.dlss.canBindParams(kBackendD3D12)) {
                void *params = nullptr;
                if (reg.dlss.d3d12AllocParams(&params) == kNgxResultSuccess && params) {
                    reg.dlss.paramSetUi(params, "Width", u.inW);
                    reg.dlss.paramSetUi(params, "Height", u.inH);
                    reg.dlss.paramSetUi(params, "OutWidth", u.outW);
                    reg.dlss.paramSetUi(params, "OutHeight", u.outH);
                    reg.dlss.paramSetUi(params, "PerfQualityValue", dlssQualityForScale(u.inW, u.outW));
                    uint32_t flags = kNgxFlagMvLowRes | kNgxFlagDepthInverted | kNgxFlagDoSharpening;
                    if (u.mode == 2u)
                        flags |= kNgxFlagIsHdr;
                    reg.dlss.paramSetI(params, "DLSS.Feature.Create.Flags", static_cast<int32_t>(flags));
                    if (bridge->resetCmdList()) {
                        void *handle = nullptr;
                        if (reg.dlss.d3d12Create(bridge->cmdList.Get(), kNgxFeatureSuperSampling, params, &handle) ==
                                kNgxResultSuccess &&
                            handle && bridge->executeAndWait()) {
                            session->ngxParams = params;
                            session->sdkHandle = handle;
                            session->d3d12 = std::move(bridge);
                            session->active = true;
                            return session;
                        }
                    }
                    reg.dlss.d3d12DestroyParams(params);
                }
            } else if (provider == kKindXess2 && reg.xess.d3d12Create && reg.xess.d3d12Init) {
                void *ctx = nullptr;
                if (reg.xess.d3d12Create(bridge->device.Get(), &ctx) == kXessResultSuccess && ctx) {
                    XessD3D12InitParams ip{};
                    ip.outputResolution = {u.outW, u.outH};
                    ip.qualitySetting = xessQualityForScale(u.inW, u.outW);
                    ip.initFlags = kXessInitFlagInvertedDepth | kXessInitFlagEnableAutoExposure;
                    if (u.mode == 0u)
                        ip.initFlags |= kXessInitFlagUseLdrInputs;
                    if (reg.xess.d3d12Init(ctx, &ip) == kXessResultSuccess) {
                        if (reg.xess.setJitterScale)
                            (void)reg.xess.setJitterScale(ctx, 1.0f, 1.0f);
                        if (reg.xess.setVelocityScale)
                            (void)reg.xess.setVelocityScale(ctx, 1.0f, 1.0f);
                        session->sdkHandle = ctx;
                        session->d3d12 = std::move(bridge);
                        session->active = true;
                        return session;
                    }
                    reg.xess.destroy(ctx);
                }
            }
        }
    }
#endif

    if (provider == kKindDlss4 && isDlss4Available(c)) {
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

bool dispatchVendorSession(Job &j, UpscalerResource &u, void *sessionPtr, const Texture &colorTex,
                           const Texture &depthTex, const Texture &motionTex, const Texture &,
                           const Texture &outputTex, float jitterX, float jitterY, bool reset,
                           float sharpness) {
    auto *session = static_cast<VendorSession *>(sessionPtr);
    if (!session || !session->active || !session->sdkHandle)
        return false;

#if defined(PE_VENDOR_HAS_D3D12)
    if (session->backend == kBackendD3D12 && session->d3d12) {
        const auto t0 = std::chrono::steady_clock::now();
        auto &c = *j.context;
        auto &br = *session->d3d12;
        const auto &reg = registry();

        // Flush any pending Dawn encoder passes so source textures are fully rendered before bridging.
        if (j.encoder) {
            auto pre = j.encoder.Finish();
            c.queue.Submit(1u, &pre);
            j.encoder = c.device.CreateCommandEncoder();
        }

        // 1. Copy Dawn inputs into DXGI-shared D3D12 textures cleanly.
        SharedTextureMemoryBeginAccessDescriptor beginWrite{};
        beginWrite.initialized = false;
        if (br.colorIn.stm.BeginAccess(br.colorIn.dawnTex, &beginWrite) != Status::Success)
            return false;
        const bool copyMotion = bool(motionTex) && motionTex.GetWidth() == u.inW && motionTex.GetHeight() == u.inH;
        const bool copyDepth = bool(depthTex) && depthTex.GetWidth() == u.inW && depthTex.GetHeight() == u.inH &&
                               depthTex.GetFormat() == TextureFormat::R32Float;
        if (copyMotion && br.motionIn.stm.BeginAccess(br.motionIn.dawnTex, &beginWrite) != Status::Success) {
            SharedTextureMemoryEndAccessState endC{};
            br.colorIn.stm.EndAccess(br.colorIn.dawnTex, &endC);
            return false;
        }
        if (copyDepth && br.depthIn.stm.BeginAccess(br.depthIn.dawnTex, &beginWrite) != Status::Success) {
            SharedTextureMemoryEndAccessState endC{};
            br.colorIn.stm.EndAccess(br.colorIn.dawnTex, &endC);
            if (copyMotion)
                br.motionIn.stm.EndAccess(br.motionIn.dawnTex, &endC);
            return false;
        }

        {
            auto encIn = c.device.CreateCommandEncoder();
            Extent3D inExt{u.inW, u.inH, 1u};
            TexelCopyTextureInfo src{}, dst{};
            src.texture = colorTex;
            dst.texture = br.colorIn.dawnTex;
            encIn.CopyTextureToTexture(&src, &dst, &inExt);
            if (copyMotion) {
                src.texture = motionTex;
                dst.texture = br.motionIn.dawnTex;
                encIn.CopyTextureToTexture(&src, &dst, &inExt);
            }
            if (copyDepth) {
                src.texture = depthTex;
                dst.texture = br.depthIn.dawnTex;
                encIn.CopyTextureToTexture(&src, &dst, &inExt);
            }
            auto cbIn = encIn.Finish();
            c.queue.Submit(1u, &cbIn);
        }

        SharedTextureMemoryEndAccessState endColor{}, endMotion{}, endDepth{};
        br.colorIn.stm.EndAccess(br.colorIn.dawnTex, &endColor);
        if (copyMotion)
            br.motionIn.stm.EndAccess(br.motionIn.dawnTex, &endMotion);
        if (copyDepth)
            br.depthIn.stm.EndAccess(br.depthIn.dawnTex, &endDepth);

        // Wait on Dawn queue completion so D3D12 vendor SDK reads coherent pixels.
        if (c.instance) {
            c.queue.OnSubmittedWorkDone(CallbackMode::AllowProcessEvents, [](QueueWorkDoneStatus, StringView) {});
            c.instance.ProcessEvents();
        }

        if (!br.resetCmdList())
            return false;

        bool dispatched = false;
        if (session->provider == kKindDlss4 && session->ngxParams && reg.dlss.d3d12Evaluate) {
            auto setRes = reg.dlss.paramSetD3d12Res ? reg.dlss.paramSetD3d12Res : reg.dlss.paramSetPtr;
            setRes(session->ngxParams, "Color", br.colorIn.d3dRes.Get());
            setRes(session->ngxParams, "Output", br.colorOut.d3dRes.Get());
            setRes(session->ngxParams, "Depth", br.depthIn.d3dRes.Get());
            setRes(session->ngxParams, "MotionVectors", br.motionIn.d3dRes.Get());
            reg.dlss.paramSetF(session->ngxParams, "Jitter.Offset.X", jitterX);
            reg.dlss.paramSetF(session->ngxParams, "Jitter.Offset.Y", jitterY);
            reg.dlss.paramSetF(session->ngxParams, "Sharpness", std::clamp(sharpness, 0.0f, 1.0f));
            reg.dlss.paramSetI(session->ngxParams, "Reset", reset ? 1 : 0);
            reg.dlss.paramSetUi(session->ngxParams, "Render.Subrect.Dimensions.Width", u.inW);
            reg.dlss.paramSetUi(session->ngxParams, "Render.Subrect.Dimensions.Height", u.inH);
            dispatched = (reg.dlss.d3d12Evaluate(br.cmdList.Get(), session->sdkHandle, session->ngxParams, nullptr) ==
                          kNgxResultSuccess);
        } else if (session->provider == kKindXess2 && reg.xess.d3d12Execute) {
            XessD3D12ExecuteParams ep{};
            ep.pColorTexture = br.colorIn.d3dRes.Get();
            ep.pVelocityTexture = br.motionIn.d3dRes.Get();
            ep.pDepthTexture = br.depthIn.d3dRes.Get();
            ep.pOutputTexture = br.colorOut.d3dRes.Get();
            ep.jitterOffsetX = jitterX;
            ep.jitterOffsetY = jitterY;
            ep.exposureScale = 1.0f;
            ep.resetHistory = reset ? 1u : 0u;
            ep.inputWidth = u.inW;
            ep.inputHeight = u.inH;
            dispatched = (reg.xess.d3d12Execute(session->sdkHandle, br.cmdList.Get(), &ep) == kXessResultSuccess);
        }

        if (!dispatched || !br.executeAndWait())
            return false;

        // 2. Copy upscaled D3D12 shared texture back into Dawn outputTex cleanly.
        SharedTextureMemoryBeginAccessDescriptor beginRead{};
        beginRead.initialized = true;
        if (br.colorOut.stm.BeginAccess(br.colorOut.dawnTex, &beginRead) != Status::Success)
            return false;
        {
            auto encOut = c.device.CreateCommandEncoder();
            Extent3D outExt{u.outW, u.outH, 1u};
            TexelCopyTextureInfo sOut{}, dOut{};
            sOut.texture = br.colorOut.dawnTex;
            dOut.texture = outputTex;
            encOut.CopyTextureToTexture(&sOut, &dOut, &outExt);
            auto cbOut = encOut.Finish();
            c.queue.Submit(1u, &cbOut);
        }
        SharedTextureMemoryEndAccessState endOut{};
        br.colorOut.stm.EndAccess(br.colorOut.dawnTex, &endOut);

        u.lastGpuNs = std::max<Q>(1u, nanos(t0));
        ++u.dispatches;
        return true;
    }
#else
    (void)j;
    (void)u;
    (void)colorTex;
    (void)depthTex;
    (void)motionTex;
    (void)outputTex;
    (void)jitterX;
    (void)jitterY;
    (void)reset;
    (void)sharpness;
#endif

    // When native DLL/command-list handles are absent (e.g. macOS or Linux without vendor SOs),
    // return false so upscaler.cpp seamlessly executes the portable GPU FSR 3.1 Temporal pipeline.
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
