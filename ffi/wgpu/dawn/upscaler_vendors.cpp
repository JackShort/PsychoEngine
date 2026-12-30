#include "device.hpp"
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>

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
#if __has_include(<vulkan/vulkan.h>)
#include <unistd.h>
#include <vulkan/vulkan.h>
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
[[maybe_unused]] constexpr uint64_t kNgxAppId = 0x50454E47494E45ull; // "PENGINE"
[[maybe_unused]] constexpr uint32_t kNgxSdkVersionApi = 0x00000015u;
[[maybe_unused]] constexpr uint32_t kNgxFeatureSuperSampling = 1u;
[[maybe_unused]] constexpr uint32_t kNgxResultSuccess = 1u;
[[maybe_unused]] constexpr uint32_t kNgxFlagIsHdr = 1u << 0u;
[[maybe_unused]] constexpr uint32_t kNgxFlagMvLowRes = 1u << 1u;
[[maybe_unused]] constexpr uint32_t kNgxFlagDepthInverted = 1u << 3u;
[[maybe_unused]] constexpr uint32_t kNgxFlagDoSharpening = 1u << 4u;

// AMD FidelityFX SDK 1.1+ / FSR 3.1 C ABI constants (zero SDK header dependency)
[[maybe_unused]] constexpr uint32_t kFfxOk = 0u;
[[maybe_unused]] constexpr uint64_t kFfxApiDescTypeBackendDx12 = 0x00000002ull;
[[maybe_unused]] constexpr uint64_t kFfxApiDescTypeBackendVk = 0x00000004ull;
[[maybe_unused]] constexpr uint64_t kFfxApiDescTypeCreateUpscale = 0x00010000ull;
[[maybe_unused]] constexpr uint64_t kFfxApiDescTypeDispatchUpscale = 0x00010001ull;
[[maybe_unused]] constexpr uint32_t kFfxUpscaleEnableHighDynamicRange = 1u << 0u;
[[maybe_unused]] constexpr uint32_t kFfxUpscaleEnableDepthInverted = 1u << 2u;
[[maybe_unused]] constexpr uint32_t kFfxUpscaleEnableAutoExposure = 1u << 4u;
[[maybe_unused]] constexpr uint32_t kFfxResStateComputeRead = 1u << 1u;
[[maybe_unused]] constexpr uint32_t kFfxResStateUnorderedAccess = 1u << 0u;
[[maybe_unused]] constexpr uint32_t kFfxResTypeTexture2d = 1u;
[[maybe_unused]] constexpr uint32_t kFfxSurfaceFormatR16G16B16A16Float = 2u;
[[maybe_unused]] constexpr uint32_t kFfxSurfaceFormatR16G16Float = 6u;
[[maybe_unused]] constexpr uint32_t kFfxSurfaceFormatR32Float = 8u;
[[maybe_unused]] constexpr uint32_t kFfxSurfaceFormatR8G8B8A8Unorm = 11u;
[[maybe_unused]] constexpr uint32_t kFfxSurfaceFormatB8G8R8A8Unorm = 12u;
[[maybe_unused]] constexpr uint32_t kFfxSurfaceFormatR10G10B10A2Unorm = 14u;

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
using FnNgxD3D12Init = uint32_t (*)(uint64_t appId, const wchar_t *appDataPath, void *device,
                                    const void *featureInfo, uint32_t sdkVersion);
using FnNgxD3D12Shutdown1 = uint32_t (*)(void *device);
using FnNgxShutdown0 = uint32_t (*)();
using FnNgxVkInit = uint32_t (*)(uint64_t appId, const wchar_t *appDataPath, void *vkInstance,
                                 void *vkPhysDev, void *vkDevice, void *vkGetInstProcAddr,
                                 void *vkGetDevProcAddr, const void *featureInfo, uint32_t sdkVersion);
using FnNgxVkShutdown1 = uint32_t (*)(void *vkDevice);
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

// Zero-header NVIDIA NGX Vulkan image resource descriptor (`NVSDK_NGX_Resource_VK`).
struct NgxVkImageInfo {
    uint64_t imageView = 0u;
    uint64_t image = 0u;
    uint32_t aspectMask = 1u;
    uint32_t baseMipLevel = 0u;
    uint32_t levelCount = 1u;
    uint32_t baseArrayLayer = 0u;
    uint32_t layerCount = 1u;
    uint32_t format = 0u;
    uint32_t width = 0u;
    uint32_t height = 0u;
};

struct NgxVkResource {
    NgxVkImageInfo imageViewInfo{};
    uint32_t type = 0u; // NVSDK_NGX_RESOURCE_VK_TYPE_VK_IMAGEVIEW = 0
    uint32_t readWrite = 0u;
};

// AMD FidelityFX SDK 1.1+ / FSR 3.1 C ABI structs & entry points
struct FfxApiHeader {
    uint64_t type = 0u;
    FfxApiHeader *pNext = nullptr;
};

struct FfxApiDimensions2D {
    uint32_t width = 0u;
    uint32_t height = 0u;
};

struct FfxApiFloatCoords2D {
    float x = 0.0f;
    float y = 0.0f;
};

struct FfxApiResourceDescription {
    uint32_t type = kFfxResTypeTexture2d;
    uint32_t format = 0u;
    uint32_t width = 0u;
    uint32_t height = 0u;
    uint32_t depth = 1u;
    uint32_t mipCount = 1u;
    uint32_t flags = 0u;
    uint32_t usage = 0u;
};

struct FfxApiResource {
    void *resource = nullptr;
    FfxApiResourceDescription description{};
    uint32_t state = kFfxResStateComputeRead;
};

struct FfxApiCreateContextDescUpscale {
    FfxApiHeader header{kFfxApiDescTypeCreateUpscale, nullptr};
    uint32_t flags = 0u;
    FfxApiDimensions2D maxRenderSize{};
    FfxApiDimensions2D maxUpscaleSize{};
    void *fpMessage = nullptr;
};

struct FfxApiCreateBackendDx12Desc {
    FfxApiHeader header{kFfxApiDescTypeBackendDx12, nullptr};
    void *device = nullptr;
};

struct FfxApiCreateBackendVkDesc {
    FfxApiHeader header{kFfxApiDescTypeBackendVk, nullptr};
    void *vkDevice = nullptr;
    void *vkPhysicalDevice = nullptr;
    void *vkDeviceProcAddr = nullptr;
};

struct FfxApiDispatchDescUpscale {
    FfxApiHeader header{kFfxApiDescTypeDispatchUpscale, nullptr};
    void *commandList = nullptr;
    FfxApiResource color{};
    FfxApiResource depth{};
    FfxApiResource motionVectors{};
    FfxApiResource exposure{};
    FfxApiResource reactive{};
    FfxApiResource transparencyAndComposition{};
    FfxApiResource output{};
    FfxApiFloatCoords2D jitterOffset{};
    FfxApiFloatCoords2D motionVectorScale{1.0f, 1.0f};
    FfxApiDimensions2D renderSize{};
    FfxApiDimensions2D upscaleSize{};
    bool enableSharpening = true;
    float sharpness = 0.5f;
    float frameTimeDelta = 16.6667f;
    float preExposure = 1.0f;
    bool reset = false;
    float cameraNear = 1000.0f;
    float cameraFar = 0.1f;
    float cameraFovAngleVertical = 1.0471976f;
    float viewSpaceToMetersFactor = 1.0f;
    uint32_t flags = 0u;
};

using FnFfxCreateContext = uint32_t (*)(void **context, FfxApiHeader *desc, const void *memCb);
using FnFfxDispatch = uint32_t (*)(void **context, const FfxApiHeader *desc);
using FnFfxDestroyContext = uint32_t (*)(void **context, const void *memCb);
using FnFfxQuery = uint32_t (*)(void **context, FfxApiHeader *desc);
// Direct FSR 3.x C ABI hooks (`ffxFsr3ContextCreate` / `ffxFsr3ContextDispatchUpscale` / `ffxFsr3ContextDestroy`)
using FnFfxFsr3ContextCreate = uint32_t (*)(void *context, const void *desc);
using FnFfxFsr3ContextDispatchUpscale = uint32_t (*)(void *context, const void *desc);
using FnFfxFsr3ContextDestroy = uint32_t (*)(void *context);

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
    FnNgxD3D12Init d3d12Init = nullptr;
    FnNgxD3D12Shutdown1 d3d12Shutdown1 = nullptr;
    FnNgxShutdown0 d3d12Shutdown = nullptr;
    FnNgxCreateFeature d3d12Create = nullptr;
    FnNgxEvaluateFeature d3d12Evaluate = nullptr;
    FnNgxReleaseFeature d3d12Release = nullptr;
    FnNgxGetCaps d3d12Caps = nullptr;
    FnNgxAllocParams d3d12AllocParams = nullptr;
    FnNgxDestroyParams d3d12DestroyParams = nullptr;
    FnNgxVkInit vkInit = nullptr;
    FnNgxVkShutdown1 vkShutdown1 = nullptr;
    FnNgxShutdown0 vkShutdown = nullptr;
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
            return d3d12Init && d3d12Create && d3d12Evaluate && d3d12Release;
        if (backend == kBackendVulkan)
            return vkInit && vkCreate && vkEvaluate && vkRelease;
        return false;
    }

    bool canBindParams(U backend) const {
        if (!paramSetUi || !paramSetI || !paramSetF)
            return false;
        if (backend == kBackendD3D12)
            return d3d12Init && d3d12AllocParams && d3d12DestroyParams && (paramSetD3d12Res || paramSetPtr);
        if (backend == kBackendVulkan)
            return vkInit && vkAllocParams && vkDestroyParams && paramSetPtr;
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
    FnFfxFsr3ContextCreate dx12Fsr3Create = nullptr;
    FnFfxFsr3ContextDispatchUpscale dx12Fsr3Dispatch = nullptr;
    FnFfxFsr3ContextDestroy dx12Fsr3Destroy = nullptr;
    FnFfxCreateContext vkCreate = nullptr;
    FnFfxDispatch vkDispatch = nullptr;
    FnFfxDestroyContext vkDestroy = nullptr;
    FnFfxQuery vkQuery = nullptr;
    FnFfxFsr3ContextCreate vkFsr3Create = nullptr;
    FnFfxFsr3ContextDispatchUpscale vkFsr3Dispatch = nullptr;
    FnFfxFsr3ContextDestroy vkFsr3Destroy = nullptr;

    bool supportsBackend(U backend) const {
        if (backend == kBackendD3D12)
            return (dx12Create && dx12Dispatch && dx12Destroy) ||
                   (dx12Fsr3Create && dx12Fsr3Dispatch && dx12Fsr3Destroy);
        if (backend == kBackendVulkan)
            return (vkCreate && vkDispatch && vkDestroy) ||
                   (vkFsr3Create && vkFsr3Dispatch && vkFsr3Destroy);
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
            return d3d12Create && d3d12Init && d3d12Execute;
        if (backend == kBackendVulkan)
            return vkCreate && vkInit && vkExecute;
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
        reg.dlss.d3d12Init =
            bindFn<FnNgxD3D12Init>(reg.dlss.dlssLib, "NVSDK_NGX_D3D12_Init", "NVSDK_NGX_D3D12_Init_Ext");
        reg.dlss.d3d12Shutdown1 =
            bindFn<FnNgxD3D12Shutdown1>(reg.dlss.dlssLib, "NVSDK_NGX_D3D12_Shutdown1");
        reg.dlss.d3d12Shutdown =
            bindFn<FnNgxShutdown0>(reg.dlss.dlssLib, "NVSDK_NGX_D3D12_Shutdown");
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
        reg.dlss.vkInit =
            bindFn<FnNgxVkInit>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_Init", "NVSDK_NGX_VULKAN_Init_Ext");
        reg.dlss.vkShutdown1 =
            bindFn<FnNgxVkShutdown1>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_Shutdown1");
        reg.dlss.vkShutdown =
            bindFn<FnNgxShutdown0>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_Shutdown");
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
    if (!reg.fsr3.dx12Lib)
        reg.fsr3.dx12Lib = openLibrary(L"ffx_fsr3_x64.dll");
    if (reg.fsr3.dx12Lib) {
        reg.fsr3.dx12Create = bindFn<FnFfxCreateContext>(reg.fsr3.dx12Lib, "ffxCreateContext");
        reg.fsr3.dx12Dispatch = bindFn<FnFfxDispatch>(reg.fsr3.dx12Lib, "ffxDispatch");
        reg.fsr3.dx12Destroy = bindFn<FnFfxDestroyContext>(reg.fsr3.dx12Lib, "ffxDestroyContext");
        reg.fsr3.dx12Query = bindFn<FnFfxQuery>(reg.fsr3.dx12Lib, "ffxQuery");
        reg.fsr3.dx12Fsr3Create = bindFn<FnFfxFsr3ContextCreate>(reg.fsr3.dx12Lib, "ffxFsr3ContextCreate");
        reg.fsr3.dx12Fsr3Dispatch =
            bindFn<FnFfxFsr3ContextDispatchUpscale>(reg.fsr3.dx12Lib, "ffxFsr3ContextDispatchUpscale");
        reg.fsr3.dx12Fsr3Destroy = bindFn<FnFfxFsr3ContextDestroy>(reg.fsr3.dx12Lib, "ffxFsr3ContextDestroy");
    }
    reg.fsr3.vkLib = openLibrary(L"amd_fidelityfx_vk.dll");
    if (reg.fsr3.vkLib) {
        reg.fsr3.vkCreate = bindFn<FnFfxCreateContext>(reg.fsr3.vkLib, "ffxCreateContext");
        reg.fsr3.vkDispatch = bindFn<FnFfxDispatch>(reg.fsr3.vkLib, "ffxDispatch");
        reg.fsr3.vkDestroy = bindFn<FnFfxDestroyContext>(reg.fsr3.vkLib, "ffxDestroyContext");
        reg.fsr3.vkQuery = bindFn<FnFfxQuery>(reg.fsr3.vkLib, "ffxQuery");
        reg.fsr3.vkFsr3Create = bindFn<FnFfxFsr3ContextCreate>(reg.fsr3.vkLib, "ffxFsr3ContextCreate");
        reg.fsr3.vkFsr3Dispatch =
            bindFn<FnFfxFsr3ContextDispatchUpscale>(reg.fsr3.vkLib, "ffxFsr3ContextDispatchUpscale");
        reg.fsr3.vkFsr3Destroy = bindFn<FnFfxFsr3ContextDestroy>(reg.fsr3.vkLib, "ffxFsr3ContextDestroy");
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
        reg.dlss.vkInit =
            bindFn<FnNgxVkInit>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_Init", "NVSDK_NGX_VULKAN_Init_Ext");
        reg.dlss.vkShutdown1 =
            bindFn<FnNgxVkShutdown1>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_Shutdown1");
        reg.dlss.vkShutdown =
            bindFn<FnNgxShutdown0>(reg.dlss.dlssLib, "NVSDK_NGX_VULKAN_Shutdown");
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
    if (!reg.fsr3.vkLib)
        reg.fsr3.vkLib = openLibrary("libffx_fsr3.so");
    if (reg.fsr3.vkLib) {
        reg.fsr3.vkCreate = bindFn<FnFfxCreateContext>(reg.fsr3.vkLib, "ffxCreateContext");
        reg.fsr3.vkDispatch = bindFn<FnFfxDispatch>(reg.fsr3.vkLib, "ffxDispatch");
        reg.fsr3.vkDestroy = bindFn<FnFfxDestroyContext>(reg.fsr3.vkLib, "ffxDestroyContext");
        reg.fsr3.vkQuery = bindFn<FnFfxQuery>(reg.fsr3.vkLib, "ffxQuery");
        reg.fsr3.vkFsr3Create = bindFn<FnFfxFsr3ContextCreate>(reg.fsr3.vkLib, "ffxFsr3ContextCreate");
        reg.fsr3.vkFsr3Dispatch =
            bindFn<FnFfxFsr3ContextDispatchUpscale>(reg.fsr3.vkLib, "ffxFsr3ContextDispatchUpscale");
        reg.fsr3.vkFsr3Destroy = bindFn<FnFfxFsr3ContextDestroy>(reg.fsr3.vkLib, "ffxFsr3ContextDestroy");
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

[[maybe_unused]] uint32_t ffxFormatFor(TextureFormat fmt) {
    switch (fmt) {
    case TextureFormat::RGBA16Float:
        return kFfxSurfaceFormatR16G16B16A16Float;
    case TextureFormat::RG16Float:
        return kFfxSurfaceFormatR16G16Float;
    case TextureFormat::R32Float:
    case TextureFormat::Depth32Float:
        return kFfxSurfaceFormatR32Float;
    case TextureFormat::RGBA8Unorm:
    case TextureFormat::RGBA8UnormSrgb:
        return kFfxSurfaceFormatR8G8B8A8Unorm;
    case TextureFormat::BGRA8Unorm:
    case TextureFormat::BGRA8UnormSrgb:
        return kFfxSurfaceFormatB8G8R8A8Unorm;
    case TextureFormat::RGB10A2Unorm:
        return kFfxSurfaceFormatR10G10B10A2Unorm;
    default:
        return 0u;
    }
}

// Blocking Dawn queue completion wait (replaces racy single ProcessEvents() call).
[[maybe_unused]] bool waitDawnQueueIdle(const Context &c) {
    if (!c.instance || !c.queue)
        return false;
    bool completedOk = false;
    Future f = c.queue.OnSubmittedWorkDone(
        CallbackMode::WaitAnyOnly,
        [&completedOk](QueueWorkDoneStatus status, StringView) {
            completedOk = (status == QueueWorkDoneStatus::Success);
        });
    return c.waitFuture(f) == WaitStatus::Success && completedOk;
}

// Fullscreen WGSL pass copying TextureFormat::Depth32Float (texture_depth_2d) into an R32Float
// render attachment so both D3D12 and Vulkan vendor SDKs receive exact Reverse-Z depth values
// without violating Dawn's same-format CopyTextureToTexture rule or D3D12's simultaneous-access rule.
[[maybe_unused]] static const char *kDepthToR32fWgsl = R"(
@group(0) @binding(0) var src_depth: texture_depth_2d;
@vertex fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4f {
    let uv = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4f(uv * 2.0 - vec2f(1.0), 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let dim = vec2i(textureDimensions(src_depth, 0));
    let xy = clamp(vec2i(pos.xy), vec2i(0), max(dim - vec2i(1), vec2i(0)));
    let d = textureLoad(src_depth, xy, 0);
    return vec4f(d, 0.0, 0.0, 1.0);
}
)";

[[maybe_unused]] RenderPipeline createDepthToR32fPipeline(const Context &c) {
    ShaderSourceWGSL src{};
    src.code = kDepthToR32fWgsl;
    ShaderModuleDescriptor smd{};
    smd.nextInChain = &src;
    smd.label = "pe_vendor_depth_to_r32f";
    auto sm = c.device.CreateShaderModule(&smd);
    if (!sm)
        return nullptr;
    ColorTargetState target{};
    target.format = TextureFormat::R32Float;
    target.writeMask = ColorWriteMask::All;
    FragmentState fs{};
    fs.module = sm;
    fs.entryPoint = "fs";
    fs.targetCount = 1u;
    fs.targets = &target;
    RenderPipelineDescriptor rpd{};
    rpd.label = "pe_vendor_depth_to_r32f";
    rpd.vertex.module = sm;
    rpd.vertex.entryPoint = "vs";
    rpd.primitive.topology = PrimitiveTopology::TriangleList;
    rpd.fragment = &fs;
    return c.device.CreateRenderPipeline(&rpd);
}

[[maybe_unused]] bool encodeDepthCopyToR32f(const Context &c, CommandEncoder &enc, const RenderPipeline &pipe,
                                            const Texture &srcDepth, const Texture &dstR32f, U w, U h) {
    const TextureFormat fmt = srcDepth.GetFormat();
    if (fmt == TextureFormat::R32Float) {
        Extent3D ext{w, h, 1u};
        TexelCopyTextureInfo s{}, d{};
        s.texture = srcDepth;
        d.texture = dstR32f;
        enc.CopyTextureToTexture(&s, &d, &ext);
        return true;
    }
    if (fmt == TextureFormat::Depth32Float && pipe) {
        TextureViewDescriptor dvd{};
        dvd.aspect = TextureAspect::DepthOnly;
        auto srcView = srcDepth.CreateView(&dvd);
        auto dstView = dstR32f.CreateView();
        if (!srcView || !dstView)
            return false;
        BindGroupEntry entry{};
        entry.binding = 0u;
        entry.textureView = srcView;
        BindGroupDescriptor bgd{};
        bgd.layout = pipe.GetBindGroupLayout(0u);
        bgd.entryCount = 1u;
        bgd.entries = &entry;
        auto bg = c.device.CreateBindGroup(&bgd);
        if (!bg)
            return false;
        RenderPassColorAttachment ca{};
        ca.view = dstView;
        ca.loadOp = LoadOp::Clear;
        ca.storeOp = StoreOp::Store;
        RenderPassDescriptor rpd{};
        rpd.label = "pe_vendor_depth_blit";
        rpd.colorAttachmentCount = 1u;
        rpd.colorAttachments = &ca;
        auto pass = enc.BeginRenderPass(&rpd);
        pass.SetPipeline(pipe);
        pass.SetBindGroup(0u, bg);
        pass.Draw(3u, 1u, 0u, 0u);
        pass.End();
        return true;
    }
    return false;
}

// Per-device refcounted NGX lifetime tracking so multiple sessions share one Init and the last
// teardown cleanly invokes NVSDK_NGX_*_Shutdown1.
struct NgxDeviceLifetime {
    std::mutex lock;
    std::unordered_map<void *, uint32_t> d3d12Refs;
    std::unordered_map<void *, uint32_t> vkRefs;

    static NgxDeviceLifetime &get() {
        static NgxDeviceLifetime inst;
        return inst;
    }

    bool acquireD3D12(const Dlss4Library &dlss, void *device) {
        if (!dlss.d3d12Init || !device)
            return false;
        std::lock_guard g(lock);
        auto &cnt = d3d12Refs[device];
        if (cnt == 0u) {
            if (dlss.d3d12Init(kNgxAppId, L".", device, nullptr, kNgxSdkVersionApi) != kNgxResultSuccess)
                return false;
        }
        ++cnt;
        return true;
    }

    void releaseD3D12(const Dlss4Library &dlss, void *device) {
        if (!device)
            return;
        std::lock_guard g(lock);
        auto it = d3d12Refs.find(device);
        if (it == d3d12Refs.end())
            return;
        if (it->second > 1u) {
            --it->second;
            return;
        }
        d3d12Refs.erase(it);
        if (dlss.d3d12Shutdown1)
            (void)dlss.d3d12Shutdown1(device);
        else if (dlss.d3d12Shutdown)
            (void)dlss.d3d12Shutdown();
    }

    bool acquireVulkan(const Dlss4Library &dlss, void *vkInstance, void *vkPhysDev, void *vkDevice,
                       void *vkGetInstProcAddr, void *vkGetDevProcAddr) {
        if (!dlss.vkInit || !vkInstance || !vkPhysDev || !vkDevice)
            return false;
        std::lock_guard g(lock);
        auto &cnt = vkRefs[vkDevice];
        if (cnt == 0u) {
            if (dlss.vkInit(kNgxAppId, L".", vkInstance, vkPhysDev, vkDevice, vkGetInstProcAddr,
                            vkGetDevProcAddr, nullptr, kNgxSdkVersionApi) != kNgxResultSuccess)
                return false;
        }
        ++cnt;
        return true;
    }

    void releaseVulkan(const Dlss4Library &dlss, void *vkDevice) {
        if (!vkDevice)
            return;
        std::lock_guard g(lock);
        auto it = vkRefs.find(vkDevice);
        if (it == vkRefs.end())
            return;
        if (it->second > 1u) {
            --it->second;
            return;
        }
        vkRefs.erase(it);
        if (dlss.vkShutdown1)
            (void)dlss.vkShutdown1(vkDevice);
        else if (dlss.vkShutdown)
            (void)dlss.vkShutdown();
    }
};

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
    TextureFormat format = TextureFormat::Undefined;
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
        format = dawnFmt;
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
    RenderPipeline depthBlitPipe;
    D3D12SharedTexBridge colorIn;
    D3D12SharedTexBridge depthIn;
    D3D12SharedTexBridge motionIn;
    D3D12SharedTexBridge colorOut;

    ~D3D12VendorBridge() {
        (void)waitFence();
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
        depthBlitPipe = createDepthToR32fPipeline(c);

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
                          TextureUsage::CopyDst | TextureUsage::RenderAttachment | TextureUsage::TextureBinding,
                          D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET))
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

    bool waitFence() {
        if (!fence || !fenceEvent || fenceValue == 0u)
            return true;
        if (fence->GetCompletedValue() >= fenceValue)
            return true;
        if (FAILED(fence->SetEventOnCompletion(fenceValue, fenceEvent)))
            return false;
        return WaitForSingleObject(fenceEvent, 10000u) == WAIT_OBJECT_0;
    }

    bool waitExportedEndAccessFences(const SharedTextureMemoryEndAccessState &state) {
        if (!device || !queue || !state.fenceCount || !state.fences || !state.signaledValues)
            return true;
        for (size_t i = 0; i < state.fenceCount; ++i) {
            SharedFenceDXGISharedHandleExportInfo dxgiInfo{};
            SharedFenceExportInfo expInfo{};
            expInfo.nextInChain = &dxgiInfo;
            state.fences[i].ExportInfo(&expInfo);
            if (!dxgiInfo.handle)
                continue;
            ComPtr<ID3D12Fence> extFence;
            if (SUCCEEDED(device->OpenSharedHandle(dxgiInfo.handle, IID_PPV_ARGS(&extFence))) && extFence) {
                if (FAILED(queue->Wait(extFence.Get(), state.signaledValues[i])))
                    return false;
            }
        }
        return true;
    }

    bool resetCmdList() {
        if (!waitFence())
            return false;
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
            if (WaitForSingleObject(fenceEvent, 10000u) != WAIT_OBJECT_0)
                return false;
        }
        return true;
    }
};
#endif

#if defined(PE_VENDOR_HAS_VULKAN)
VkFormat vkFormatFor(TextureFormat fmt) {
    switch (fmt) {
    case TextureFormat::RGBA16Float:
        return VK_FORMAT_R16G16B16A16_SFLOAT;
    case TextureFormat::RG16Float:
        return VK_FORMAT_R16G16_SFLOAT;
    case TextureFormat::R32Float:
    case TextureFormat::Depth32Float:
        return VK_FORMAT_R32_SFLOAT;
    case TextureFormat::RGBA8Unorm:
    case TextureFormat::RGBA8UnormSrgb:
        return VK_FORMAT_R8G8B8A8_UNORM;
    case TextureFormat::BGRA8Unorm:
    case TextureFormat::BGRA8UnormSrgb:
        return VK_FORMAT_B8G8R8A8_UNORM;
    case TextureFormat::RGB10A2Unorm:
        return VK_FORMAT_A2B10G10R10_UNORM_PACK32;
    default:
        return VK_FORMAT_UNDEFINED;
    }
}

struct VkVendorApi {
    void *lib = nullptr;
    PFN_vkGetInstanceProcAddr pGetInstProc = nullptr;
    PFN_vkCreateInstance pCreateInst = nullptr;
    PFN_vkDestroyInstance pDestroyInst = nullptr;
    PFN_vkEnumeratePhysicalDevices pEnumPhys = nullptr;
    PFN_vkGetPhysicalDeviceProperties pGetPhysProps = nullptr;
    PFN_vkGetPhysicalDeviceMemoryProperties pGetMemProps = nullptr;
    PFN_vkGetPhysicalDeviceQueueFamilyProperties pGetQueueProps = nullptr;
    PFN_vkEnumerateDeviceExtensionProperties pEnumDevExts = nullptr;
    PFN_vkCreateDevice pCreateDev = nullptr;
    PFN_vkDestroyDevice pDestroyDev = nullptr;
    PFN_vkGetDeviceProcAddr pGetDevProc = nullptr;
    PFN_vkGetDeviceQueue pGetQueue = nullptr;
    PFN_vkCreateCommandPool pCreateCmdPool = nullptr;
    PFN_vkDestroyCommandPool pDestroyCmdPool = nullptr;
    PFN_vkAllocateCommandBuffers pAllocCmdBufs = nullptr;
    PFN_vkFreeCommandBuffers pFreeCmdBufs = nullptr;
    PFN_vkResetCommandBuffer pResetCmdBuf = nullptr;
    PFN_vkBeginCommandBuffer pBeginCmdBuf = nullptr;
    PFN_vkEndCommandBuffer pEndCmdBuf = nullptr;
    PFN_vkCreateFence pCreateFence = nullptr;
    PFN_vkDestroyFence pDestroyFence = nullptr;
    PFN_vkResetFences pResetFences = nullptr;
    PFN_vkWaitForFences pWaitForFences = nullptr;
    PFN_vkQueueSubmit pQueueSubmit = nullptr;
    PFN_vkQueueWaitIdle pQueueWaitIdle = nullptr;
    PFN_vkCreateImage pCreateImage = nullptr;
    PFN_vkDestroyImage pDestroyImage = nullptr;
    PFN_vkGetImageMemoryRequirements pGetImgMemReq = nullptr;
    PFN_vkAllocateMemory pAllocMem = nullptr;
    PFN_vkFreeMemory pFreeMem = nullptr;
    PFN_vkBindImageMemory pBindImgMem = nullptr;
    PFN_vkCreateImageView pCreateImgView = nullptr;
    PFN_vkDestroyImageView pDestroyImgView = nullptr;
    PFN_vkCmdPipelineBarrier pCmdBarrier = nullptr;
    PFN_vkGetMemoryFdKHR pGetMemFd = nullptr;
};

struct VkSharedTexBridge {
    VkImage image = VK_NULL_HANDLE;
    VkDeviceMemory memory = VK_NULL_HANDLE;
    VkImageView view = VK_NULL_HANDLE;
    VkFormat vkFmt = VK_FORMAT_UNDEFINED;
    VkImageLayout layout = VK_IMAGE_LAYOUT_UNDEFINED;
    int exportedFd = -1;
    SharedTextureMemory stm;
    Texture dawnTex;
    TextureFormat format = TextureFormat::Undefined;
    U width = 0u, height = 0u;

    void release(const VkVendorApi &api, VkDevice dev) {
        dawnTex = nullptr;
        stm = nullptr;
        if (exportedFd >= 0) {
            ::close(exportedFd);
            exportedFd = -1;
        }
        if (dev != VK_NULL_HANDLE) {
            if (view != VK_NULL_HANDLE && api.pDestroyImgView)
                api.pDestroyImgView(dev, view, nullptr);
            if (image != VK_NULL_HANDLE && api.pDestroyImage)
                api.pDestroyImage(dev, image, nullptr);
            if (memory != VK_NULL_HANDLE && api.pFreeMem)
                api.pFreeMem(dev, memory, nullptr);
        }
        view = VK_NULL_HANDLE;
        image = VK_NULL_HANDLE;
        memory = VK_NULL_HANDLE;
    }

    bool init(const Context &c, const VkVendorApi &api, VkDevice dev,
              const VkPhysicalDeviceMemoryProperties &memProps, U w, U h, TextureFormat dawnFmt,
              TextureUsage dawnUsage, VkImageUsageFlags vkUsage) {
        vkFmt = vkFormatFor(dawnFmt);
        if (vkFmt == VK_FORMAT_UNDEFINED || !w || !h || !api.pGetMemFd)
            return false;

        VkExternalMemoryImageCreateInfo extImg{};
        extImg.sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO;
        extImg.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;

        VkImageCreateInfo ici{};
        ici.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
        ici.pNext = &extImg;
        ici.imageType = VK_IMAGE_TYPE_2D;
        ici.format = vkFmt;
        ici.extent = {w, h, 1u};
        ici.mipLevels = 1u;
        ici.arrayLayers = 1u;
        ici.samples = VK_SAMPLE_COUNT_1_BIT;
        ici.tiling = VK_IMAGE_TILING_OPTIMAL;
        ici.usage = vkUsage;
        ici.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        ici.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        if (api.pCreateImage(dev, &ici, nullptr, &image) != VK_SUCCESS)
            return false;

        VkMemoryRequirements req{};
        api.pGetImgMemReq(dev, image, &req);
        uint32_t memIdx = UINT32_MAX;
        for (uint32_t i = 0; i < memProps.memoryTypeCount; ++i) {
            if ((req.memoryTypeBits & (1u << i)) &&
                (memProps.memoryTypes[i].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) {
                memIdx = i;
                break;
            }
        }
        if (memIdx == UINT32_MAX) {
            release(api, dev);
            return false;
        }

        VkExportMemoryAllocateInfo exportInfo{};
        exportInfo.sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO;
        exportInfo.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;

        VkMemoryDedicatedAllocateInfo dedInfo{};
        dedInfo.sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO;
        dedInfo.pNext = &exportInfo;
        dedInfo.image = image;

        VkMemoryAllocateInfo mai{};
        mai.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
        mai.pNext = &dedInfo;
        mai.allocationSize = req.size;
        mai.memoryTypeIndex = memIdx;
        if (api.pAllocMem(dev, &mai, nullptr, &memory) != VK_SUCCESS) {
            release(api, dev);
            return false;
        }
        if (api.pBindImgMem(dev, image, memory, 0u) != VK_SUCCESS) {
            release(api, dev);
            return false;
        }

        VkImageViewCreateInfo ivci{};
        ivci.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        ivci.image = image;
        ivci.viewType = VK_IMAGE_VIEW_TYPE_2D;
        ivci.format = vkFmt;
        ivci.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0u, 1u, 0u, 1u};
        if (api.pCreateImgView(dev, &ivci, nullptr, &view) != VK_SUCCESS) {
            release(api, dev);
            return false;
        }

        VkMemoryGetFdInfoKHR fdInfo{};
        fdInfo.sType = VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR;
        fdInfo.memory = memory;
        fdInfo.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT;
        if (api.pGetMemFd(dev, &fdInfo, &exportedFd) != VK_SUCCESS || exportedFd < 0) {
            release(api, dev);
            return false;
        }

        SharedTextureMemoryOpaqueFDDescriptor opaqueDesc{};
        opaqueDesc.vkImageCreateInfo = &ici;
        opaqueDesc.memoryFD = exportedFd;
        opaqueDesc.memoryTypeIndex = memIdx;
        opaqueDesc.allocationSize = req.size;
        opaqueDesc.dedicatedAllocation = true;
        SharedTextureMemoryDescriptor stmDesc{};
        stmDesc.nextInChain = &opaqueDesc;
        stm = c.device.ImportSharedTextureMemory(&stmDesc);
        if (!stm) {
            release(api, dev);
            return false;
        }

        TextureDescriptor td{};
        td.size = {w, h, 1u};
        td.format = dawnFmt;
        td.usage = dawnUsage;
        dawnTex = stm.CreateTexture(&td);
        if (!dawnTex) {
            release(api, dev);
            return false;
        }

        format = dawnFmt;
        width = w;
        height = h;
        layout = VK_IMAGE_LAYOUT_UNDEFINED;
        return true;
    }

    NgxVkResource toNgxResource(bool rw) const {
        NgxVkResource r{};
        r.imageViewInfo.imageView = reinterpret_cast<uint64_t>(view);
        r.imageViewInfo.image = reinterpret_cast<uint64_t>(image);
        r.imageViewInfo.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
        r.imageViewInfo.baseMipLevel = 0u;
        r.imageViewInfo.levelCount = 1u;
        r.imageViewInfo.baseArrayLayer = 0u;
        r.imageViewInfo.layerCount = 1u;
        r.imageViewInfo.format = static_cast<uint32_t>(vkFmt);
        r.imageViewInfo.width = width;
        r.imageViewInfo.height = height;
        r.type = 0u;
        r.readWrite = rw ? 1u : 0u;
        return r;
    }

    XessVkImageViewInfo toXessView() const {
        XessVkImageViewInfo v{};
        v.imageView = reinterpret_cast<uint64_t>(view);
        v.image = reinterpret_cast<uint64_t>(image);
        v.subresourceAspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
        v.baseMipLevel = 0u;
        v.levelCount = 1u;
        v.baseArrayLayer = 0u;
        v.layerCount = 1u;
        v.format = static_cast<uint32_t>(vkFmt);
        v.width = width;
        v.height = height;
        return v;
    }
};

struct VulkanVendorBridge {
    VkVendorApi api{};
    VkInstance instance = VK_NULL_HANDLE;
    VkPhysicalDevice physDev = VK_NULL_HANDLE;
    VkDevice device = VK_NULL_HANDLE;
    VkQueue queue = VK_NULL_HANDLE;
    VkCommandPool cmdPool = VK_NULL_HANDLE;
    VkCommandBuffer cmdBuf = VK_NULL_HANDLE;
    VkFence fence = VK_NULL_HANDLE;
    VkPhysicalDeviceMemoryProperties memProps{};
    RenderPipeline depthBlitPipe;
    VkSharedTexBridge colorIn;
    VkSharedTexBridge depthIn;
    VkSharedTexBridge motionIn;
    VkSharedTexBridge colorOut;

    ~VulkanVendorBridge() {
        if (device != VK_NULL_HANDLE && api.pQueueWaitIdle && queue != VK_NULL_HANDLE)
            api.pQueueWaitIdle(queue);
        colorIn.release(api, device);
        depthIn.release(api, device);
        motionIn.release(api, device);
        colorOut.release(api, device);
        if (device != VK_NULL_HANDLE) {
            if (fence != VK_NULL_HANDLE && api.pDestroyFence)
                api.pDestroyFence(device, fence, nullptr);
            if (cmdBuf != VK_NULL_HANDLE && cmdPool != VK_NULL_HANDLE && api.pFreeCmdBufs)
                api.pFreeCmdBufs(device, cmdPool, 1u, &cmdBuf);
            if (cmdPool != VK_NULL_HANDLE && api.pDestroyCmdPool)
                api.pDestroyCmdPool(device, cmdPool, nullptr);
            if (api.pDestroyDev)
                api.pDestroyDev(device, nullptr);
        }
        if (instance != VK_NULL_HANDLE && api.pDestroyInst)
            api.pDestroyInst(instance, nullptr);
        if (api.lib)
            closeLibrary(api.lib);
    }

    bool init(const Context &c, const UpscalerResource &u) {
        api.lib = openLibrary("libvulkan.so.1");
        if (!api.lib)
            api.lib = openLibrary("libvulkan.so");
        if (!api.lib)
            return false;
        api.pGetInstProc = reinterpret_cast<PFN_vkGetInstanceProcAddr>(loadSymbol(api.lib, "vkGetInstanceProcAddr"));
        if (!api.pGetInstProc)
            return false;
        api.pCreateInst = reinterpret_cast<PFN_vkCreateInstance>(api.pGetInstProc(VK_NULL_HANDLE, "vkCreateInstance"));
        if (!api.pCreateInst)
            return false;

        VkApplicationInfo app{};
        app.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
        app.pApplicationName = "PsychoEngine";
        app.apiVersion = VK_API_VERSION_1_2;
        VkInstanceCreateInfo ici{};
        ici.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
        ici.pApplicationInfo = &app;
        if (api.pCreateInst(&ici, nullptr, &instance) != VK_SUCCESS)
            return false;

#define PE_VK_LOAD_INST(field, name)                                                                       \
    api.field = reinterpret_cast<PFN_##name>(api.pGetInstProc(instance, #name))
        PE_VK_LOAD_INST(pDestroyInst, vkDestroyInstance);
        PE_VK_LOAD_INST(pEnumPhys, vkEnumeratePhysicalDevices);
        PE_VK_LOAD_INST(pGetPhysProps, vkGetPhysicalDeviceProperties);
        PE_VK_LOAD_INST(pGetMemProps, vkGetPhysicalDeviceMemoryProperties);
        PE_VK_LOAD_INST(pGetQueueProps, vkGetPhysicalDeviceQueueFamilyProperties);
        PE_VK_LOAD_INST(pEnumDevExts, vkEnumerateDeviceExtensionProperties);
        PE_VK_LOAD_INST(pCreateDev, vkCreateDevice);
        PE_VK_LOAD_INST(pGetDevProc, vkGetDeviceProcAddr);
#undef PE_VK_LOAD_INST

        if (!api.pEnumPhys || !api.pGetPhysProps || !api.pGetMemProps || !api.pGetQueueProps ||
            !api.pEnumDevExts || !api.pCreateDev || !api.pGetDevProc)
            return false;

        uint32_t devCount = 0u;
        api.pEnumPhys(instance, &devCount, nullptr);
        if (!devCount)
            return false;
        std::vector<VkPhysicalDevice> physDevs(devCount);
        api.pEnumPhys(instance, &devCount, physDevs.data());
        for (VkPhysicalDevice pd : physDevs) {
            VkPhysicalDeviceProperties props{};
            api.pGetPhysProps(pd, &props);
            if (props.vendorID == c.info.vendor && props.deviceID == c.info.device) {
                physDev = pd;
                break;
            }
        }
        if (physDev == VK_NULL_HANDLE)
            physDev = physDevs[0];

        uint32_t extCount = 0u;
        api.pEnumDevExts(physDev, nullptr, &extCount, nullptr);
        std::vector<VkExtensionProperties> exts(extCount);
        api.pEnumDevExts(physDev, nullptr, &extCount, exts.data());
        auto hasExt = [&](const char *name) {
            for (const auto &e : exts)
                if (std::strcmp(e.extensionName, name) == 0)
                    return true;
            return false;
        };
        if (!hasExt(VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME))
            return false;

        uint32_t qCount = 0u;
        api.pGetQueueProps(physDev, &qCount, nullptr);
        std::vector<VkQueueFamilyProperties> qProps(qCount);
        api.pGetQueueProps(physDev, &qCount, qProps.data());
        uint32_t qIdx = UINT32_MAX;
        for (uint32_t i = 0; i < qCount; ++i) {
            if ((qProps[i].queueFlags & (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)) ==
                (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)) {
                qIdx = i;
                break;
            }
        }
        if (qIdx == UINT32_MAX) {
            for (uint32_t i = 0; i < qCount; ++i) {
                if (qProps[i].queueFlags & VK_QUEUE_COMPUTE_BIT) {
                    qIdx = i;
                    break;
                }
            }
        }
        if (qIdx == UINT32_MAX)
            return false;

        const float prio = 1.0f;
        VkDeviceQueueCreateInfo qci{};
        qci.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
        qci.queueFamilyIndex = qIdx;
        qci.queueCount = 1u;
        qci.pQueuePriorities = &prio;

        std::vector<const char *> reqExts;
        reqExts.push_back(VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME);
        if (hasExt(VK_KHR_DEDICATED_ALLOCATION_EXTENSION_NAME))
            reqExts.push_back(VK_KHR_DEDICATED_ALLOCATION_EXTENSION_NAME);

        VkDeviceCreateInfo dci{};
        dci.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
        dci.queueCreateInfoCount = 1u;
        dci.pQueueCreateInfos = &qci;
        dci.enabledExtensionCount = static_cast<uint32_t>(reqExts.size());
        dci.ppEnabledExtensionNames = reqExts.data();
        if (api.pCreateDev(physDev, &dci, nullptr, &device) != VK_SUCCESS)
            return false;

#define PE_VK_LOAD_DEV(field, name)                                                                        \
    api.field = reinterpret_cast<PFN_##name>(api.pGetDevProc(device, #name))
        PE_VK_LOAD_DEV(pDestroyDev, vkDestroyDevice);
        PE_VK_LOAD_DEV(pGetQueue, vkGetDeviceQueue);
        PE_VK_LOAD_DEV(pCreateCmdPool, vkCreateCommandPool);
        PE_VK_LOAD_DEV(pDestroyCmdPool, vkDestroyCommandPool);
        PE_VK_LOAD_DEV(pAllocCmdBufs, vkAllocateCommandBuffers);
        PE_VK_LOAD_DEV(pFreeCmdBufs, vkFreeCommandBuffers);
        PE_VK_LOAD_DEV(pResetCmdBuf, vkResetCommandBuffer);
        PE_VK_LOAD_DEV(pBeginCmdBuf, vkBeginCommandBuffer);
        PE_VK_LOAD_DEV(pEndCmdBuf, vkEndCommandBuffer);
        PE_VK_LOAD_DEV(pCreateFence, vkCreateFence);
        PE_VK_LOAD_DEV(pDestroyFence, vkDestroyFence);
        PE_VK_LOAD_DEV(pResetFences, vkResetFences);
        PE_VK_LOAD_DEV(pWaitForFences, vkWaitForFences);
        PE_VK_LOAD_DEV(pQueueSubmit, vkQueueSubmit);
        PE_VK_LOAD_DEV(pQueueWaitIdle, vkQueueWaitIdle);
        PE_VK_LOAD_DEV(pCreateImage, vkCreateImage);
        PE_VK_LOAD_DEV(pDestroyImage, vkDestroyImage);
        PE_VK_LOAD_DEV(pGetImgMemReq, vkGetImageMemoryRequirements);
        PE_VK_LOAD_DEV(pAllocMem, vkAllocateMemory);
        PE_VK_LOAD_DEV(pFreeMem, vkFreeMemory);
        PE_VK_LOAD_DEV(pBindImgMem, vkBindImageMemory);
        PE_VK_LOAD_DEV(pCreateImgView, vkCreateImageView);
        PE_VK_LOAD_DEV(pDestroyImgView, vkDestroyImageView);
        PE_VK_LOAD_DEV(pCmdBarrier, vkCmdPipelineBarrier);
        PE_VK_LOAD_DEV(pGetMemFd, vkGetMemoryFdKHR);
#undef PE_VK_LOAD_DEV

        if (!api.pGetQueue || !api.pCreateCmdPool || !api.pAllocCmdBufs || !api.pBeginCmdBuf ||
            !api.pEndCmdBuf || !api.pCreateFence || !api.pWaitForFences || !api.pQueueSubmit ||
            !api.pCreateImage || !api.pGetImgMemReq || !api.pAllocMem || !api.pBindImgMem ||
            !api.pCreateImgView || !api.pCmdBarrier || !api.pGetMemFd)
            return false;

        api.pGetMemProps(physDev, &memProps);
        api.pGetQueue(device, qIdx, 0u, &queue);

        VkCommandPoolCreateInfo pci{};
        pci.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
        pci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
        pci.queueFamilyIndex = qIdx;
        if (api.pCreateCmdPool(device, &pci, nullptr, &cmdPool) != VK_SUCCESS)
            return false;

        VkCommandBufferAllocateInfo cbai{};
        cbai.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
        cbai.commandPool = cmdPool;
        cbai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        cbai.commandBufferCount = 1u;
        if (api.pAllocCmdBufs(device, &cbai, &cmdBuf) != VK_SUCCESS)
            return false;

        VkFenceCreateInfo fci{};
        fci.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO;
        if (api.pCreateFence(device, &fci, nullptr, &fence) != VK_SUCCESS)
            return false;

        depthBlitPipe = createDepthToR32fPipeline(c);

        TextureFormat colorFmt = pe::format(u.colorFmt, c.format);
        if (colorFmt == TextureFormat::RGBA8UnormSrgb)
            colorFmt = TextureFormat::RGBA8Unorm;
        else if (colorFmt == TextureFormat::BGRA8UnormSrgb)
            colorFmt = TextureFormat::BGRA8Unorm;
        TextureFormat motionFmt =
            u.motionFmt != 255u ? pe::format(u.motionFmt, TextureFormat::RG16Float) : TextureFormat::RG16Float;

        const VkImageUsageFlags inUsage =
            VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_STORAGE_BIT;
        const VkImageUsageFlags depthUsage = inUsage | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
        const VkImageUsageFlags outUsage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT |
                                           VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;

        if (!colorIn.init(c, api, device, memProps, u.inW, u.inH, colorFmt,
                          TextureUsage::CopyDst | TextureUsage::TextureBinding, inUsage))
            return false;
        if (!depthIn.init(c, api, device, memProps, u.inW, u.inH, TextureFormat::R32Float,
                          TextureUsage::CopyDst | TextureUsage::RenderAttachment | TextureUsage::TextureBinding,
                          depthUsage))
            return false;
        if (!motionIn.init(c, api, device, memProps, u.inW, u.inH, motionFmt,
                           TextureUsage::CopyDst | TextureUsage::TextureBinding, inUsage))
            return false;
        if (!colorOut.init(c, api, device, memProps, u.outW, u.outH, colorFmt,
                           TextureUsage::CopySrc | TextureUsage::TextureBinding, outUsage))
            return false;
        return true;
    }

    bool beginCmd() {
        if (api.pResetCmdBuf(cmdBuf, 0u) != VK_SUCCESS)
            return false;
        VkCommandBufferBeginInfo bi{};
        bi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
        bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
        return api.pBeginCmdBuf(cmdBuf, &bi) == VK_SUCCESS;
    }

    void transition(VkSharedTexBridge &tex, VkImageLayout newLayout) {
        if (tex.layout == newLayout)
            return;
        VkImageMemoryBarrier bar{};
        bar.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
        bar.srcAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
        bar.dstAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
        bar.oldLayout = tex.layout;
        bar.newLayout = newLayout;
        bar.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        bar.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        bar.image = tex.image;
        bar.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0u, 1u, 0u, 1u};
        api.pCmdBarrier(cmdBuf, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0u,
                        0u, nullptr, 0u, nullptr, 1u, &bar);
        tex.layout = newLayout;
    }

    bool submitAndWait() {
        if (api.pEndCmdBuf(cmdBuf) != VK_SUCCESS)
            return false;
        if (api.pResetFences(device, 1u, &fence) != VK_SUCCESS)
            return false;
        VkSubmitInfo si{};
        si.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
        si.commandBufferCount = 1u;
        si.pCommandBuffers = &cmdBuf;
        if (api.pQueueSubmit(queue, 1u, &si, fence) != VK_SUCCESS)
            return false;
        return api.pWaitForFences(device, 1u, &fence, VK_TRUE, 10000000000ull) == VK_SUCCESS;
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
    void *ngxDevice = nullptr;
    bool ngxInitialized = false;
    bool active = false;
#if defined(PE_VENDOR_HAS_D3D12)
    std::unique_ptr<D3D12VendorBridge> d3d12;
#endif
#if defined(PE_VENDOR_HAS_VULKAN)
    std::unique_ptr<VulkanVendorBridge> vk;
#endif

    ~VendorSession() {
        const auto &reg = registry();
#if defined(PE_VENDOR_HAS_D3D12)
        if (d3d12)
            (void)d3d12->waitFence();
#endif
#if defined(PE_VENDOR_HAS_VULKAN)
        if (vk && vk->device != VK_NULL_HANDLE && vk->api.pQueueWaitIdle && vk->queue != VK_NULL_HANDLE)
            vk->api.pQueueWaitIdle(vk->queue);
#endif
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
        if (ngxInitialized && ngxDevice) {
            if (backend == kBackendD3D12)
                NgxDeviceLifetime::get().releaseD3D12(reg.dlss, ngxDevice);
            else if (backend == kBackendVulkan)
                NgxDeviceLifetime::get().releaseVulkan(reg.dlss, ngxDevice);
            ngxInitialized = false;
            ngxDevice = nullptr;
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
        ((provider == kKindDlss4 && isDlss4Available(c)) ||
         (provider == kKindXess2 && isXess2Available(c)) ||
         (provider == kKindFsr3Temporal && isFsr3NativeAvailable(c)))) {
        auto bridge = std::make_unique<D3D12VendorBridge>();
        if (bridge->init(c, u)) {
            if (provider == kKindDlss4 && reg.dlss.canBindParams(kBackendD3D12)) {
                if (NgxDeviceLifetime::get().acquireD3D12(reg.dlss, bridge->device.Get())) {
                    session->ngxDevice = bridge->device.Get();
                    session->ngxInitialized = true;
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
                            if (reg.dlss.d3d12Create(bridge->cmdList.Get(), kNgxFeatureSuperSampling, params,
                                                     &handle) == kNgxResultSuccess &&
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
                    // Destructor cleanly invokes NVSDK_NGX_D3D12_Shutdown1 via ngxInitialized.
                    return nullptr;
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
            } else if (provider == kKindFsr3Temporal && reg.fsr3.dx12Create && reg.fsr3.dx12Dispatch &&
                       reg.fsr3.dx12Destroy) {
                FfxApiCreateBackendDx12Desc backendDesc{};
                backendDesc.device = bridge->device.Get();
                FfxApiCreateContextDescUpscale upDesc{};
                upDesc.header.pNext = &backendDesc.header;
                upDesc.flags = kFfxUpscaleEnableDepthInverted | kFfxUpscaleEnableAutoExposure;
                if (u.mode == 2u)
                    upDesc.flags |= kFfxUpscaleEnableHighDynamicRange;
                upDesc.maxRenderSize = {u.inW, u.inH};
                upDesc.maxUpscaleSize = {u.outW, u.outH};
                void *ctx = nullptr;
                if (reg.fsr3.dx12Create(&ctx, &upDesc.header, nullptr) == kFfxOk && ctx) {
                    session->sdkHandle = ctx;
                    session->d3d12 = std::move(bridge);
                    session->active = true;
                    return session;
                }
            }
        }
    }
#endif

#if defined(PE_VENDOR_HAS_VULKAN)
    if (c.info.backend == kBackendVulkan &&
        ((provider == kKindDlss4 && isDlss4Available(c)) ||
         (provider == kKindXess2 && isXess2Available(c)) ||
         (provider == kKindFsr3Temporal && isFsr3NativeAvailable(c)))) {
        auto bridge = std::make_unique<VulkanVendorBridge>();
        if (bridge->init(c, u)) {
            if (provider == kKindDlss4 && reg.dlss.canBindParams(kBackendVulkan)) {
                if (NgxDeviceLifetime::get().acquireVulkan(
                        reg.dlss, reinterpret_cast<void *>(bridge->instance),
                        reinterpret_cast<void *>(bridge->physDev), reinterpret_cast<void *>(bridge->device),
                        reinterpret_cast<void *>(bridge->api.pGetInstProc),
                        reinterpret_cast<void *>(bridge->api.pGetDevProc))) {
                    session->ngxDevice = reinterpret_cast<void *>(bridge->device);
                    session->ngxInitialized = true;
                    void *params = nullptr;
                    if (reg.dlss.vkAllocParams(&params) == kNgxResultSuccess && params) {
                        reg.dlss.paramSetUi(params, "Width", u.inW);
                        reg.dlss.paramSetUi(params, "Height", u.inH);
                        reg.dlss.paramSetUi(params, "OutWidth", u.outW);
                        reg.dlss.paramSetUi(params, "OutHeight", u.outH);
                        reg.dlss.paramSetUi(params, "PerfQualityValue", dlssQualityForScale(u.inW, u.outW));
                        uint32_t flags = kNgxFlagMvLowRes | kNgxFlagDepthInverted | kNgxFlagDoSharpening;
                        if (u.mode == 2u)
                            flags |= kNgxFlagIsHdr;
                        reg.dlss.paramSetI(params, "DLSS.Feature.Create.Flags", static_cast<int32_t>(flags));
                        if (bridge->beginCmd()) {
                            void *handle = nullptr;
                            if (reg.dlss.vkCreate(reinterpret_cast<void *>(bridge->cmdBuf),
                                                  kNgxFeatureSuperSampling, params,
                                                  &handle) == kNgxResultSuccess &&
                                handle && bridge->submitAndWait()) {
                                session->ngxParams = params;
                                session->sdkHandle = handle;
                                session->vk = std::move(bridge);
                                session->active = true;
                                return session;
                            }
                        }
                        reg.dlss.vkDestroyParams(params);
                    }
                    return nullptr;
                }
            } else if (provider == kKindXess2 && reg.xess.vkCreate && reg.xess.vkInit) {
                void *ctx = nullptr;
                if (reg.xess.vkCreate(reinterpret_cast<void *>(bridge->instance),
                                      reinterpret_cast<void *>(bridge->physDev),
                                      reinterpret_cast<void *>(bridge->device),
                                      &ctx) == kXessResultSuccess &&
                    ctx) {
                    XessVkInitParams ip{};
                    ip.outputResolution = {u.outW, u.outH};
                    ip.qualitySetting = xessQualityForScale(u.inW, u.outW);
                    ip.initFlags = kXessInitFlagInvertedDepth | kXessInitFlagEnableAutoExposure;
                    if (u.mode == 0u)
                        ip.initFlags |= kXessInitFlagUseLdrInputs;
                    if (reg.xess.vkInit(ctx, &ip) == kXessResultSuccess) {
                        if (reg.xess.setJitterScale)
                            (void)reg.xess.setJitterScale(ctx, 1.0f, 1.0f);
                        if (reg.xess.setVelocityScale)
                            (void)reg.xess.setVelocityScale(ctx, 1.0f, 1.0f);
                        session->sdkHandle = ctx;
                        session->vk = std::move(bridge);
                        session->active = true;
                        return session;
                    }
                    reg.xess.destroy(ctx);
                }
            } else if (provider == kKindFsr3Temporal && reg.fsr3.vkCreate && reg.fsr3.vkDispatch &&
                       reg.fsr3.vkDestroy) {
                FfxApiCreateBackendVkDesc backendDesc{};
                backendDesc.vkDevice = reinterpret_cast<void *>(bridge->device);
                backendDesc.vkPhysicalDevice = reinterpret_cast<void *>(bridge->physDev);
                backendDesc.vkDeviceProcAddr = reinterpret_cast<void *>(bridge->api.pGetDevProc);
                FfxApiCreateContextDescUpscale upDesc{};
                upDesc.header.pNext = &backendDesc.header;
                upDesc.flags = kFfxUpscaleEnableDepthInverted | kFfxUpscaleEnableAutoExposure;
                if (u.mode == 2u)
                    upDesc.flags |= kFfxUpscaleEnableHighDynamicRange;
                upDesc.maxRenderSize = {u.inW, u.inH};
                upDesc.maxUpscaleSize = {u.outW, u.outH};
                void *ctx = nullptr;
                if (reg.fsr3.vkCreate(&ctx, &upDesc.header, nullptr) == kFfxOk && ctx) {
                    session->sdkHandle = ctx;
                    session->vk = std::move(bridge);
                    session->active = true;
                    return session;
                }
            }
        }
    }
#endif

    // Native DLL/SO or interop bridge unavailable: return nullptr so upscaler.cpp seamlessly runs
    // the portable GPU FSR 3.1 Temporal compute pipeline without overhead.
    (void)reg;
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

        // Ensure any prior D3D12 command list on br.queue has completed before Dawn accesses shared buffers.
        if (!br.waitFence())
            return false;

        // 1. Copy Dawn inputs into DXGI-shared D3D12 textures cleanly.
        SharedTextureMemoryBeginAccessDescriptor beginWrite{};
        beginWrite.initialized = false;
        if (br.colorIn.stm.BeginAccess(br.colorIn.dawnTex, &beginWrite) != Status::Success)
            return false;
        const bool copyMotion = bool(motionTex) && motionTex.GetWidth() == u.inW && motionTex.GetHeight() == u.inH;
        const TextureFormat depthFmt = depthTex ? depthTex.GetFormat() : TextureFormat::Undefined;
        const bool copyDepth = bool(depthTex) && depthTex.GetWidth() == u.inW && depthTex.GetHeight() == u.inH &&
                               (depthFmt == TextureFormat::Depth32Float || depthFmt == TextureFormat::R32Float);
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

        bool copyOk = true;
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
                copyOk = encodeDepthCopyToR32f(c, encIn, br.depthBlitPipe, depthTex, br.depthIn.dawnTex, u.inW, u.inH);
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
        if (!copyOk)
            return false;

        // Wait on exported D3D12 fences AND Dawn queue GPU completion so D3D12 vendor SDK reads coherent pixels.
        if (!br.waitExportedEndAccessFences(endColor))
            return false;
        if (copyMotion && !br.waitExportedEndAccessFences(endMotion))
            return false;
        if (copyDepth && !br.waitExportedEndAccessFences(endDepth))
            return false;
        if (!waitDawnQueueIdle(c))
            return false;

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
        } else if (session->provider == kKindFsr3Temporal && reg.fsr3.dx12Dispatch) {
            auto makeRes = [](ID3D12Resource *res, TextureFormat fmt, U w, U h, uint32_t state) {
                FfxApiResource r{};
                r.resource = res;
                r.description.type = kFfxResTypeTexture2d;
                r.description.format = ffxFormatFor(fmt);
                r.description.width = w;
                r.description.height = h;
                r.state = state;
                return r;
            };
            FfxApiDispatchDescUpscale dd{};
            dd.commandList = br.cmdList.Get();
            dd.color = makeRes(br.colorIn.d3dRes.Get(), br.colorIn.format, u.inW, u.inH, kFfxResStateComputeRead);
            dd.depth = makeRes(br.depthIn.d3dRes.Get(), br.depthIn.format, u.inW, u.inH, kFfxResStateComputeRead);
            dd.motionVectors =
                makeRes(br.motionIn.d3dRes.Get(), br.motionIn.format, u.inW, u.inH, kFfxResStateComputeRead);
            dd.output =
                makeRes(br.colorOut.d3dRes.Get(), br.colorOut.format, u.outW, u.outH, kFfxResStateUnorderedAccess);
            dd.jitterOffset = {jitterX, jitterY};
            dd.motionVectorScale = {1.0f, 1.0f};
            dd.renderSize = {u.inW, u.inH};
            dd.upscaleSize = {u.outW, u.outH};
            dd.enableSharpening = sharpness > 0.0f;
            dd.sharpness = std::clamp(sharpness, 0.0f, 1.0f);
            dd.reset = reset;
            dispatched = (reg.fsr3.dx12Dispatch(&session->sdkHandle, &dd.header) == kFfxOk);
        }

        if (!dispatched || !br.executeAndWait())
            return false;

        // 2. Copy upscaled D3D12 shared texture back into Dawn outputTex cleanly & wait for completion.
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
        if (!br.waitExportedEndAccessFences(endOut) || !waitDawnQueueIdle(c))
            return false;

        u.lastGpuNs = std::max<Q>(1u, nanos(t0));
        ++u.dispatches;
        return true;
    }
#endif

#if defined(PE_VENDOR_HAS_VULKAN)
    if (session->backend == kBackendVulkan && session->vk) {
        const auto t0 = std::chrono::steady_clock::now();
        auto &c = *j.context;
        auto &br = *session->vk;
        const auto &reg = registry();

        if (j.encoder) {
            auto pre = j.encoder.Finish();
            c.queue.Submit(1u, &pre);
            j.encoder = c.device.CreateCommandEncoder();
        }

        auto beginVkAccess = [](VkSharedTexBridge &tex, bool initialized) -> bool {
            SharedTextureMemoryVkImageLayoutBeginState vkState{};
            vkState.oldLayout = static_cast<int32_t>(tex.layout);
            vkState.newLayout = static_cast<int32_t>(tex.layout);
            SharedTextureMemoryBeginAccessDescriptor desc{};
            desc.nextInChain = &vkState;
            desc.initialized = initialized;
            return tex.stm.BeginAccess(tex.dawnTex, &desc) == Status::Success;
        };
        auto endVkAccess = [](VkSharedTexBridge &tex) {
            SharedTextureMemoryVkImageLayoutEndState vkEnd{};
            SharedTextureMemoryEndAccessState endState{};
            endState.nextInChain = &vkEnd;
            tex.stm.EndAccess(tex.dawnTex, &endState);
            tex.layout = static_cast<VkImageLayout>(vkEnd.newLayout);
        };

        if (!beginVkAccess(br.colorIn, false))
            return false;
        const bool copyMotion = bool(motionTex) && motionTex.GetWidth() == u.inW && motionTex.GetHeight() == u.inH;
        const TextureFormat depthFmt = depthTex ? depthTex.GetFormat() : TextureFormat::Undefined;
        const bool copyDepth = bool(depthTex) && depthTex.GetWidth() == u.inW && depthTex.GetHeight() == u.inH &&
                               (depthFmt == TextureFormat::Depth32Float || depthFmt == TextureFormat::R32Float);
        if (copyMotion && !beginVkAccess(br.motionIn, false)) {
            endVkAccess(br.colorIn);
            return false;
        }
        if (copyDepth && !beginVkAccess(br.depthIn, false)) {
            endVkAccess(br.colorIn);
            if (copyMotion)
                endVkAccess(br.motionIn);
            return false;
        }

        bool copyOk = true;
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
                copyOk = encodeDepthCopyToR32f(c, encIn, br.depthBlitPipe, depthTex, br.depthIn.dawnTex, u.inW, u.inH);
            }
            auto cbIn = encIn.Finish();
            c.queue.Submit(1u, &cbIn);
        }

        endVkAccess(br.colorIn);
        if (copyMotion)
            endVkAccess(br.motionIn);
        if (copyDepth)
            endVkAccess(br.depthIn);
        if (!copyOk || !waitDawnQueueIdle(c))
            return false;

        if (!br.beginCmd())
            return false;

        br.transition(br.colorIn, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
        br.transition(br.depthIn, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
        br.transition(br.motionIn, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
        br.transition(br.colorOut, VK_IMAGE_LAYOUT_GENERAL);

        bool dispatched = false;
        if (session->provider == kKindDlss4 && session->ngxParams && reg.dlss.vkEvaluate) {
            NgxVkResource rColor = br.colorIn.toNgxResource(false);
            NgxVkResource rDepth = br.depthIn.toNgxResource(false);
            NgxVkResource rMotion = br.motionIn.toNgxResource(false);
            NgxVkResource rOutput = br.colorOut.toNgxResource(true);
            reg.dlss.paramSetPtr(session->ngxParams, "Color", &rColor);
            reg.dlss.paramSetPtr(session->ngxParams, "Depth", &rDepth);
            reg.dlss.paramSetPtr(session->ngxParams, "MotionVectors", &rMotion);
            reg.dlss.paramSetPtr(session->ngxParams, "Output", &rOutput);
            reg.dlss.paramSetF(session->ngxParams, "Jitter.Offset.X", jitterX);
            reg.dlss.paramSetF(session->ngxParams, "Jitter.Offset.Y", jitterY);
            reg.dlss.paramSetF(session->ngxParams, "Sharpness", std::clamp(sharpness, 0.0f, 1.0f));
            reg.dlss.paramSetI(session->ngxParams, "Reset", reset ? 1 : 0);
            reg.dlss.paramSetUi(session->ngxParams, "Render.Subrect.Dimensions.Width", u.inW);
            reg.dlss.paramSetUi(session->ngxParams, "Render.Subrect.Dimensions.Height", u.inH);
            dispatched = (reg.dlss.vkEvaluate(reinterpret_cast<void *>(br.cmdBuf), session->sdkHandle,
                                              session->ngxParams, nullptr) == kNgxResultSuccess);
        } else if (session->provider == kKindXess2 && reg.xess.vkExecute) {
            XessVkExecuteParams ep{};
            ep.colorTexture = br.colorIn.toXessView();
            ep.velocityTexture = br.motionIn.toXessView();
            ep.depthTexture = br.depthIn.toXessView();
            ep.outputTexture = br.colorOut.toXessView();
            ep.jitterOffsetX = jitterX;
            ep.jitterOffsetY = jitterY;
            ep.exposureScale = 1.0f;
            ep.resetHistory = reset ? 1u : 0u;
            ep.inputWidth = u.inW;
            ep.inputHeight = u.inH;
            dispatched = (reg.xess.vkExecute(session->sdkHandle, reinterpret_cast<void *>(br.cmdBuf), &ep) ==
                          kXessResultSuccess);
        } else if (session->provider == kKindFsr3Temporal && reg.fsr3.vkDispatch) {
            auto makeVkRes = [](VkSharedTexBridge &tex, uint32_t state) {
                FfxApiResource r{};
                r.resource = reinterpret_cast<void *>(tex.image);
                r.description.type = kFfxResTypeTexture2d;
                r.description.format = ffxFormatFor(tex.format);
                r.description.width = tex.width;
                r.description.height = tex.height;
                r.state = state;
                return r;
            };
            FfxApiDispatchDescUpscale dd{};
            dd.commandList = reinterpret_cast<void *>(br.cmdBuf);
            dd.color = makeVkRes(br.colorIn, kFfxResStateComputeRead);
            dd.depth = makeVkRes(br.depthIn, kFfxResStateComputeRead);
            dd.motionVectors = makeVkRes(br.motionIn, kFfxResStateComputeRead);
            dd.output = makeVkRes(br.colorOut, kFfxResStateUnorderedAccess);
            dd.jitterOffset = {jitterX, jitterY};
            dd.motionVectorScale = {1.0f, 1.0f};
            dd.renderSize = {u.inW, u.inH};
            dd.upscaleSize = {u.outW, u.outH};
            dd.enableSharpening = sharpness > 0.0f;
            dd.sharpness = std::clamp(sharpness, 0.0f, 1.0f);
            dd.reset = reset;
            dispatched = (reg.fsr3.vkDispatch(&session->sdkHandle, &dd.header) == kFfxOk);
        }

        if (!dispatched || !br.submitAndWait())
            return false;

        if (!beginVkAccess(br.colorOut, true))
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
        endVkAccess(br.colorOut);
        if (!waitDawnQueueIdle(c))
            return false;

        u.lastGpuNs = std::max<Q>(1u, nanos(t0));
        ++u.dispatches;
        return true;
    }
#endif

#if !defined(PE_VENDOR_HAS_D3D12) && !defined(PE_VENDOR_HAS_VULKAN)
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

    // When native DLL/SO or interop bridge handles are absent (e.g. macOS or Linux without vendor SOs),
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
