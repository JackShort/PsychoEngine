#include "device.hpp"
#include <algorithm>
#include <cstring>

#if defined(__has_include)
#if __has_include(<vulkan/vulkan.h>) && __has_include(<dlfcn.h>)
#define PE_HAS_VULKAN_RT_HEADERS 1
#include <dlfcn.h>
#include <vulkan/vulkan.h>
#endif
#endif

namespace pe::platform {

#if defined(PE_HAS_VULKAN_RT_HEADERS) && defined(VK_KHR_ACCELERATION_STRUCTURE_EXTENSION_NAME) &&          \
    defined(VK_KHR_RAY_QUERY_EXTENSION_NAME)

namespace {

constexpr U kTreeAllowUpdate = 1u;
constexpr U kTreeFastTrace = 4u;
constexpr U kTreeFastBuild = 8u;
constexpr U kTreeLowMemory = 16u;

struct VkRtBuffer {
    VkBuffer buffer = VK_NULL_HANDLE;
    VkDeviceMemory memory = VK_NULL_HANDLE;
    VkDeviceSize size = 0;
    VkDeviceAddress address = 0;
};

struct VkRtContext {
    void *libVulkan = nullptr;
    PFN_vkGetInstanceProcAddr pGetInstanceProcAddr = nullptr;
    PFN_vkCreateInstance pCreateInstance = nullptr;
    PFN_vkDestroyInstance pDestroyInstance = nullptr;
    PFN_vkEnumeratePhysicalDevices pEnumPhysicalDevices = nullptr;
    PFN_vkGetPhysicalDeviceProperties pGetPhysProps = nullptr;
    PFN_vkGetPhysicalDeviceFeatures2 pGetPhysFeatures2 = nullptr;
    PFN_vkGetPhysicalDeviceMemoryProperties pGetMemProps = nullptr;
    PFN_vkGetPhysicalDeviceQueueFamilyProperties pGetQueueProps = nullptr;
    PFN_vkEnumerateDeviceExtensionProperties pEnumDevExts = nullptr;
    PFN_vkCreateDevice pCreateDevice = nullptr;
    PFN_vkDestroyDevice pDestroyDevice = nullptr;
    PFN_vkGetDeviceProcAddr pGetDeviceProcAddr = nullptr;
    PFN_vkGetDeviceQueue pGetDeviceQueue = nullptr;
    PFN_vkCreateCommandPool pCreateCmdPool = nullptr;
    PFN_vkDestroyCommandPool pDestroyCmdPool = nullptr;
    PFN_vkAllocateCommandBuffers pAllocCmdBufs = nullptr;
    PFN_vkFreeCommandBuffers pFreeCmdBufs = nullptr;
    PFN_vkBeginCommandBuffer pBeginCmdBuf = nullptr;
    PFN_vkEndCommandBuffer pEndCmdBuf = nullptr;
    PFN_vkResetCommandBuffer pResetCmdBuf = nullptr;
    PFN_vkQueueSubmit pQueueSubmit = nullptr;
    PFN_vkQueueWaitIdle pQueueWaitIdle = nullptr;
    PFN_vkCreateBuffer pCreateBuffer = nullptr;
    PFN_vkDestroyBuffer pDestroyBuffer = nullptr;
    PFN_vkGetBufferMemoryRequirements pGetBufMemReq = nullptr;
    PFN_vkAllocateMemory pAllocMemory = nullptr;
    PFN_vkFreeMemory pFreeMemory = nullptr;
    PFN_vkBindBufferMemory pBindBufMem = nullptr;
    PFN_vkMapMemory pMapMemory = nullptr;
    PFN_vkUnmapMemory pUnmapMemory = nullptr;
    PFN_vkGetBufferDeviceAddress pGetBufAddr = nullptr;
    PFN_vkCmdPipelineBarrier pCmdBarrier = nullptr;
    PFN_vkCreateAccelerationStructureKHR pCreateAS = nullptr;
    PFN_vkDestroyAccelerationStructureKHR pDestroyAS = nullptr;
    PFN_vkGetAccelerationStructureBuildSizesKHR pGetASBuildSizes = nullptr;
    PFN_vkCmdBuildAccelerationStructuresKHR pCmdBuildAS = nullptr;
    PFN_vkGetAccelerationStructureDeviceAddressKHR pGetASAddr = nullptr;

    VkInstance instance = VK_NULL_HANDLE;
    VkPhysicalDevice physDev = VK_NULL_HANDLE;
    VkDevice device = VK_NULL_HANDLE;
    VkQueue queue = VK_NULL_HANDLE;
    VkCommandPool cmdPool = VK_NULL_HANDLE;
    VkCommandBuffer cmdBuf = VK_NULL_HANDLE;
    VkPhysicalDeviceMemoryProperties memProps{};
    uint32_t queueFamily = 0;
    bool supported = false;
    std::string initError;

    void destroyBuffer(VkRtBuffer &b) {
        if (!device)
            return;
        if (b.buffer != VK_NULL_HANDLE && pDestroyBuffer)
            pDestroyBuffer(device, b.buffer, nullptr);
        if (b.memory != VK_NULL_HANDLE && pFreeMemory)
            pFreeMemory(device, b.memory, nullptr);
        b = {};
    }

    uint32_t findMemoryType(uint32_t typeBits, VkMemoryPropertyFlags required) const {
        for (uint32_t i = 0; i < memProps.memoryTypeCount; ++i) {
            if ((typeBits & (1u << i)) && (memProps.memoryTypes[i].propertyFlags & required) == required)
                return i;
        }
        return UINT32_MAX;
    }

    bool createBuffer(VkDeviceSize size, VkBufferUsageFlags usage, VkMemoryPropertyFlags memFlags,
                      VkRtBuffer &out) {
        destroyBuffer(out);
        VkBufferCreateInfo bci{};
        bci.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        bci.size = std::max<VkDeviceSize>(size, 256u);
        bci.usage = usage | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT;
        bci.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        if (pCreateBuffer(device, &bci, nullptr, &out.buffer) != VK_SUCCESS)
            return false;

        VkMemoryRequirements req{};
        pGetBufMemReq(device, out.buffer, &req);
        uint32_t memIdx = findMemoryType(req.memoryTypeBits, memFlags);
        if (memIdx == UINT32_MAX) {
            destroyBuffer(out);
            return false;
        }

        VkMemoryAllocateFlagsInfo afi{};
        afi.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO;
        afi.flags = VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT;
        VkMemoryAllocateInfo mai{};
        mai.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
        mai.pNext = &afi;
        mai.allocationSize = req.size;
        mai.memoryTypeIndex = memIdx;
        if (pAllocMemory(device, &mai, nullptr, &out.memory) != VK_SUCCESS) {
            destroyBuffer(out);
            return false;
        }
        if (pBindBufMem(device, out.buffer, out.memory, 0) != VK_SUCCESS) {
            destroyBuffer(out);
            return false;
        }
        VkBufferDeviceAddressInfo dai{};
        dai.sType = VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO;
        dai.buffer = out.buffer;
        out.address = pGetBufAddr(device, &dai);
        out.size = bci.size;
        return out.address != 0;
    }

    bool uploadBuffer(VkRtBuffer &buf, const void *data, size_t bytes) {
        void *mapped = nullptr;
        if (pMapMemory(device, buf.memory, 0, bytes, 0, &mapped) != VK_SUCCESS || !mapped)
            return false;
        std::memcpy(mapped, data, bytes);
        pUnmapMemory(device, buf.memory);
        return true;
    }

    ~VkRtContext() {
        if (device != VK_NULL_HANDLE) {
            if (pQueueWaitIdle && queue != VK_NULL_HANDLE)
                pQueueWaitIdle(queue);
            if (cmdBuf != VK_NULL_HANDLE && cmdPool != VK_NULL_HANDLE && pFreeCmdBufs)
                pFreeCmdBufs(device, cmdPool, 1, &cmdBuf);
            if (cmdPool != VK_NULL_HANDLE && pDestroyCmdPool)
                pDestroyCmdPool(device, cmdPool, nullptr);
            if (pDestroyDevice)
                pDestroyDevice(device, nullptr);
        }
        if (instance != VK_NULL_HANDLE && pDestroyInstance)
            pDestroyInstance(instance, nullptr);
        if (libVulkan)
            dlclose(libVulkan);
    }
};

struct VkBlasState {
    std::shared_ptr<VkRtContext> ctx;
    VkAccelerationStructureKHR accel = VK_NULL_HANDLE;
    VkRtBuffer accelBuf;
    VkRtBuffer scratchBuf;
    std::vector<VkRtBuffer> vertexBufs;
    std::vector<VkRtBuffer> indexBufs;
    std::vector<U> partTriCounts;
    VkDeviceAddress deviceAddr = 0;
    bool allowUpdate = false;

    ~VkBlasState() {
        if (!ctx || ctx->device == VK_NULL_HANDLE)
            return;
        if (accel != VK_NULL_HANDLE && ctx->pDestroyAS)
            ctx->pDestroyAS(ctx->device, accel, nullptr);
        ctx->destroyBuffer(accelBuf);
        ctx->destroyBuffer(scratchBuf);
        for (auto &b : vertexBufs)
            ctx->destroyBuffer(b);
        for (auto &b : indexBufs)
            ctx->destroyBuffer(b);
    }
};

struct VkTlasState {
    std::shared_ptr<VkRtContext> ctx;
    VkAccelerationStructureKHR accel = VK_NULL_HANDLE;
    VkRtBuffer accelBuf;
    VkRtBuffer scratchBuf;
    VkRtBuffer instanceBuf;
    std::vector<U> referencedBlasIds;
    std::vector<Q> referencedBlasAddrs;
    U builtInstanceCount = 0;
    VkDeviceAddress deviceAddr = 0;
    bool allowUpdate = false;
    bool empty = true;

    ~VkTlasState() {
        if (!ctx || ctx->device == VK_NULL_HANDLE)
            return;
        if (accel != VK_NULL_HANDLE && ctx->pDestroyAS)
            ctx->pDestroyAS(ctx->device, accel, nullptr);
        ctx->destroyBuffer(accelBuf);
        ctx->destroyBuffer(scratchBuf);
        ctx->destroyBuffer(instanceBuf);
    }
};

VkBuildAccelerationStructureFlagsKHR mapVkBuildFlags(U flags) {
    VkBuildAccelerationStructureFlagsKHR out = 0;
    if (flags & kTreeAllowUpdate)
        out |= VK_BUILD_ACCELERATION_STRUCTURE_ALLOW_UPDATE_BIT_KHR;
    if (flags & kTreeFastTrace)
        out |= VK_BUILD_ACCELERATION_STRUCTURE_PREFER_FAST_TRACE_BIT_KHR;
    if (flags & kTreeFastBuild)
        out |= VK_BUILD_ACCELERATION_STRUCTURE_PREFER_FAST_BUILD_BIT_KHR;
    if (flags & kTreeLowMemory)
        out |= VK_BUILD_ACCELERATION_STRUCTURE_LOW_MEMORY_BIT_KHR;
    return out;
}

std::shared_ptr<VkRtContext> getOrInitVkRtContext(Context &c) {
    if (c.nativeRt)
        return std::static_pointer_cast<VkRtContext>(c.nativeRt);

    auto ctx = std::make_shared<VkRtContext>();
    if (c.info.backend != 1u || !c.device) {
        c.nativeRt = ctx;
        return ctx;
    }

    ctx->libVulkan = dlopen("libvulkan.so.1", RTLD_LAZY | RTLD_LOCAL);
    if (!ctx->libVulkan)
        ctx->libVulkan = dlopen("libvulkan.so", RTLD_LAZY | RTLD_LOCAL);
    if (!ctx->libVulkan) {
        ctx->initError = "libvulkan.so.1 not available";
        c.nativeRt = ctx;
        return ctx;
    }

    ctx->pGetInstanceProcAddr =
        reinterpret_cast<PFN_vkGetInstanceProcAddr>(dlsym(ctx->libVulkan, "vkGetInstanceProcAddr"));
    if (!ctx->pGetInstanceProcAddr) {
        c.nativeRt = ctx;
        return ctx;
    }
    ctx->pCreateInstance =
        reinterpret_cast<PFN_vkCreateInstance>(ctx->pGetInstanceProcAddr(VK_NULL_HANDLE, "vkCreateInstance"));
    if (!ctx->pCreateInstance) {
        c.nativeRt = ctx;
        return ctx;
    }

    VkApplicationInfo app{};
    app.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    app.pApplicationName = "PsychoEngine";
    app.apiVersion = VK_API_VERSION_1_2;
    VkInstanceCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    ici.pApplicationInfo = &app;
    if (ctx->pCreateInstance(&ici, nullptr, &ctx->instance) != VK_SUCCESS) {
        ctx->initError = "Vulkan RT instance creation failed";
        c.nativeRt = ctx;
        return ctx;
    }

#define LOAD_INST(field, name)                                                                             \
    ctx->field = reinterpret_cast<PFN_##name>(ctx->pGetInstanceProcAddr(ctx->instance, #name))
    LOAD_INST(pDestroyInstance, vkDestroyInstance);
    LOAD_INST(pEnumPhysicalDevices, vkEnumeratePhysicalDevices);
    LOAD_INST(pGetPhysProps, vkGetPhysicalDeviceProperties);
    LOAD_INST(pGetPhysFeatures2, vkGetPhysicalDeviceFeatures2);
    LOAD_INST(pGetMemProps, vkGetPhysicalDeviceMemoryProperties);
    LOAD_INST(pGetQueueProps, vkGetPhysicalDeviceQueueFamilyProperties);
    LOAD_INST(pEnumDevExts, vkEnumerateDeviceExtensionProperties);
    LOAD_INST(pCreateDevice, vkCreateDevice);
    LOAD_INST(pGetDeviceProcAddr, vkGetDeviceProcAddr);
#undef LOAD_INST

    if (!ctx->pEnumPhysicalDevices || !ctx->pGetPhysFeatures2 || !ctx->pEnumDevExts || !ctx->pCreateDevice ||
        !ctx->pGetDeviceProcAddr) {
        c.nativeRt = ctx;
        return ctx;
    }

    uint32_t devCount = 0;
    ctx->pEnumPhysicalDevices(ctx->instance, &devCount, nullptr);
    if (!devCount) {
        c.nativeRt = ctx;
        return ctx;
    }
    std::vector<VkPhysicalDevice> physDevs(devCount);
    ctx->pEnumPhysicalDevices(ctx->instance, &devCount, physDevs.data());

    for (VkPhysicalDevice pd : physDevs) {
        VkPhysicalDeviceProperties props{};
        ctx->pGetPhysProps(pd, &props);
        if (props.vendorID == c.info.vendor && props.deviceID == c.info.device) {
            ctx->physDev = pd;
            break;
        }
    }
    if (ctx->physDev == VK_NULL_HANDLE)
        ctx->physDev = physDevs[0];

    uint32_t extCount = 0;
    ctx->pEnumDevExts(ctx->physDev, nullptr, &extCount, nullptr);
    std::vector<VkExtensionProperties> exts(extCount);
    ctx->pEnumDevExts(ctx->physDev, nullptr, &extCount, exts.data());
    auto hasExt = [&](const char *name) {
        for (const auto &e : exts)
            if (std::strcmp(e.extensionName, name) == 0)
                return true;
        return false;
    };
    if (!hasExt(VK_KHR_ACCELERATION_STRUCTURE_EXTENSION_NAME) ||
        !hasExt(VK_KHR_RAY_QUERY_EXTENSION_NAME) ||
        !hasExt(VK_KHR_DEFERRED_HOST_OPERATIONS_EXTENSION_NAME)) {
        ctx->initError = "Vulkan KHR ray tracing extensions unsupported by adapter";
        c.nativeRt = ctx;
        return ctx;
    }

    VkPhysicalDeviceRayQueryFeaturesKHR rqFeat{};
    rqFeat.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_RAY_QUERY_FEATURES_KHR;
    VkPhysicalDeviceAccelerationStructureFeaturesKHR asFeat{};
    asFeat.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ACCELERATION_STRUCTURE_FEATURES_KHR;
    asFeat.pNext = &rqFeat;
    VkPhysicalDeviceBufferDeviceAddressFeatures bdaFeat{};
    bdaFeat.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_BUFFER_DEVICE_ADDRESS_FEATURES;
    bdaFeat.pNext = &asFeat;
    VkPhysicalDeviceFeatures2 f2{};
    f2.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2;
    f2.pNext = &bdaFeat;
    ctx->pGetPhysFeatures2(ctx->physDev, &f2);
    if (!asFeat.accelerationStructure || !rqFeat.rayQuery || !bdaFeat.bufferDeviceAddress) {
        ctx->initError = "Vulkan KHR accelerationStructure / rayQuery features disabled";
        c.nativeRt = ctx;
        return ctx;
    }

    uint32_t qCount = 0;
    ctx->pGetQueueProps(ctx->physDev, &qCount, nullptr);
    std::vector<VkQueueFamilyProperties> qProps(qCount);
    ctx->pGetQueueProps(ctx->physDev, &qCount, qProps.data());
    uint32_t qIdx = UINT32_MAX;
    for (uint32_t i = 0; i < qCount; ++i) {
        if (qProps[i].queueFlags & VK_QUEUE_COMPUTE_BIT) {
            qIdx = i;
            break;
        }
    }
    if (qIdx == UINT32_MAX) {
        c.nativeRt = ctx;
        return ctx;
    }
    ctx->queueFamily = qIdx;

    const float prio = 1.0f;
    VkDeviceQueueCreateInfo qci{};
    qci.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
    qci.queueFamilyIndex = qIdx;
    qci.queueCount = 1;
    qci.pQueuePriorities = &prio;

    const char *reqExts[] = {
        VK_KHR_ACCELERATION_STRUCTURE_EXTENSION_NAME,
        VK_KHR_RAY_QUERY_EXTENSION_NAME,
        VK_KHR_DEFERRED_HOST_OPERATIONS_EXTENSION_NAME,
    };
    VkPhysicalDeviceRayQueryFeaturesKHR enRq{};
    enRq.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_RAY_QUERY_FEATURES_KHR;
    enRq.rayQuery = VK_TRUE;
    VkPhysicalDeviceAccelerationStructureFeaturesKHR enAs{};
    enAs.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ACCELERATION_STRUCTURE_FEATURES_KHR;
    enAs.accelerationStructure = VK_TRUE;
    enAs.pNext = &enRq;
    VkPhysicalDeviceBufferDeviceAddressFeatures enBda{};
    enBda.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_BUFFER_DEVICE_ADDRESS_FEATURES;
    enBda.bufferDeviceAddress = VK_TRUE;
    enBda.pNext = &enAs;

    VkDeviceCreateInfo dci{};
    dci.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
    dci.pNext = &enBda;
    dci.queueCreateInfoCount = 1;
    dci.pQueueCreateInfos = &qci;
    dci.enabledExtensionCount = 3;
    dci.ppEnabledExtensionNames = reqExts;
    if (ctx->pCreateDevice(ctx->physDev, &dci, nullptr, &ctx->device) != VK_SUCCESS) {
        ctx->initError = "Vulkan KHR RT logical device creation failed";
        c.nativeRt = ctx;
        return ctx;
    }

#define LOAD_DEV(field, name)                                                                              \
    ctx->field = reinterpret_cast<PFN_##name>(ctx->pGetDeviceProcAddr(ctx->device, #name))
    LOAD_DEV(pDestroyDevice, vkDestroyDevice);
    LOAD_DEV(pGetDeviceQueue, vkGetDeviceQueue);
    LOAD_DEV(pCreateCmdPool, vkCreateCommandPool);
    LOAD_DEV(pDestroyCmdPool, vkDestroyCommandPool);
    LOAD_DEV(pAllocCmdBufs, vkAllocateCommandBuffers);
    LOAD_DEV(pFreeCmdBufs, vkFreeCommandBuffers);
    LOAD_DEV(pBeginCmdBuf, vkBeginCommandBuffer);
    LOAD_DEV(pEndCmdBuf, vkEndCommandBuffer);
    LOAD_DEV(pResetCmdBuf, vkResetCommandBuffer);
    LOAD_DEV(pQueueSubmit, vkQueueSubmit);
    LOAD_DEV(pQueueWaitIdle, vkQueueWaitIdle);
    LOAD_DEV(pCreateBuffer, vkCreateBuffer);
    LOAD_DEV(pDestroyBuffer, vkDestroyBuffer);
    LOAD_DEV(pGetBufMemReq, vkGetBufferMemoryRequirements);
    LOAD_DEV(pAllocMemory, vkAllocateMemory);
    LOAD_DEV(pFreeMemory, vkFreeMemory);
    LOAD_DEV(pBindBufMem, vkBindBufferMemory);
    LOAD_DEV(pMapMemory, vkMapMemory);
    LOAD_DEV(pUnmapMemory, vkUnmapMemory);
    LOAD_DEV(pGetBufAddr, vkGetBufferDeviceAddress);
    LOAD_DEV(pCmdBarrier, vkCmdPipelineBarrier);
    LOAD_DEV(pCreateAS, vkCreateAccelerationStructureKHR);
    LOAD_DEV(pDestroyAS, vkDestroyAccelerationStructureKHR);
    LOAD_DEV(pGetASBuildSizes, vkGetAccelerationStructureBuildSizesKHR);
    LOAD_DEV(pCmdBuildAS, vkCmdBuildAccelerationStructuresKHR);
    LOAD_DEV(pGetASAddr, vkGetAccelerationStructureDeviceAddressKHR);
#undef LOAD_DEV

    if (!ctx->pCreateAS || !ctx->pCmdBuildAS || !ctx->pGetASBuildSizes || !ctx->pGetASAddr ||
        !ctx->pGetBufAddr) {
        ctx->initError = "Vulkan KHR RT device entry points incomplete";
        c.nativeRt = ctx;
        return ctx;
    }

    ctx->pGetMemProps(ctx->physDev, &ctx->memProps);
    ctx->pGetDeviceQueue(ctx->device, qIdx, 0, &ctx->queue);

    VkCommandPoolCreateInfo pci{};
    pci.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
    pci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    pci.queueFamilyIndex = qIdx;
    if (ctx->pCreateCmdPool(ctx->device, &pci, nullptr, &ctx->cmdPool) != VK_SUCCESS) {
        c.nativeRt = ctx;
        return ctx;
    }
    VkCommandBufferAllocateInfo cbai{};
    cbai.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
    cbai.commandPool = ctx->cmdPool;
    cbai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    cbai.commandBufferCount = 1;
    if (ctx->pAllocCmdBufs(ctx->device, &cbai, &ctx->cmdBuf) != VK_SUCCESS) {
        c.nativeRt = ctx;
        return ctx;
    }

    ctx->supported = true;
    c.nativeRt = ctx;
    return ctx;
}

} // namespace

RtCapabilities queryHardwareRt(Context &c) {
    auto rt = getOrInitVkRtContext(c);
    RtCapabilities caps{};
    if (rt && rt->supported) {
        caps.supported = 1u;
        caps.backend = 3u; // Vulkan KHR
        caps.maxInstances = 1048576u;
        caps.supportsRefit = 1u;
    }
    return caps;
}

bool buildNativeBlas(Context &c, BlasResource &blas, const std::vector<RtPartData> &parts, bool refit,
                     std::string &error) {
    auto rt = getOrInitVkRtContext(c);
    if (!rt || !rt->supported) {
        error = rt && !rt->initError.empty() ? rt->initError : "Vulkan KHR RT unavailable";
        return false;
    }

    auto state = std::static_pointer_cast<VkBlasState>(blas.nativeRt);
    if (!state) {
        state = std::make_shared<VkBlasState>();
        state->ctx = rt;
        state->allowUpdate = (blas.flags & kTreeAllowUpdate) != 0u;
        blas.nativeRt = state;
    }

    const size_t nParts = parts.size();
    state->vertexBufs.resize(nParts);
    state->indexBufs.resize(nParts);
    std::vector<U> triCounts(nParts, 0u);
    std::vector<VkAccelerationStructureGeometryKHR> geoms;
    std::vector<uint32_t> maxPrims;
    std::vector<VkAccelerationStructureBuildRangeInfoKHR> ranges;

    const VkBufferUsageFlags inputUsage = VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR;
    const VkMemoryPropertyFlags hostMem =
        VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;

    for (size_t i = 0; i < nParts; ++i) {
        const auto &p = parts[i];
        const U triCount = p.indices ? (p.indexCount / 3u) : (p.vertexCount / 3u);
        triCounts[i] = triCount;
        if (triCount == 0u || !p.vertexBytes || p.vertexByteSize == 0u)
            continue;

        if (state->vertexBufs[i].size < p.vertexByteSize) {
            if (!rt->createBuffer(p.vertexByteSize, inputUsage, hostMem, state->vertexBufs[i])) {
                error = "Vulkan KHR BLAS vertex buffer allocation failed";
                return false;
            }
        }
        if (!rt->uploadBuffer(state->vertexBufs[i], p.vertexBytes, p.vertexByteSize))
            return false;

        VkAccelerationStructureGeometryKHR g{};
        g.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_KHR;
        g.geometryType = VK_GEOMETRY_TYPE_TRIANGLES_KHR;
        g.flags = p.opaque ? VK_GEOMETRY_OPAQUE_BIT_KHR : 0u;
        g.geometry.triangles.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_TRIANGLES_DATA_KHR;
        g.geometry.triangles.vertexFormat =
            (p.vertexFormat == 13u) ? VK_FORMAT_R16G16B16A16_SFLOAT : VK_FORMAT_R32G32B32_SFLOAT;
        g.geometry.triangles.vertexData.deviceAddress = state->vertexBufs[i].address;
        g.geometry.triangles.vertexStride = p.vertexStride;
        g.geometry.triangles.maxVertex = p.vertexCount > 0 ? (p.vertexCount - 1u) : 0u;

        if (p.indices && p.indexCount >= 3u) {
            const size_t ibBytes = size_t(p.indexCount) * sizeof(uint32_t);
            if (state->indexBufs[i].size < ibBytes) {
                if (!rt->createBuffer(ibBytes, inputUsage, hostMem, state->indexBufs[i])) {
                    error = "Vulkan KHR BLAS index buffer allocation failed";
                    return false;
                }
            }
            if (!rt->uploadBuffer(state->indexBufs[i], p.indices, ibBytes))
                return false;
            g.geometry.triangles.indexType = VK_INDEX_TYPE_UINT32;
            g.geometry.triangles.indexData.deviceAddress = state->indexBufs[i].address;
        } else {
            g.geometry.triangles.indexType = VK_INDEX_TYPE_NONE_KHR;
        }

        geoms.push_back(g);
        maxPrims.push_back(triCount);
        VkAccelerationStructureBuildRangeInfoKHR rng{};
        rng.primitiveCount = triCount;
        ranges.push_back(rng);
    }

    if (geoms.empty()) {
        blas.hwrtActive = true;
        blas.hwrtBackend = 3u;
        blas.nativeHandle = state->deviceAddr;
        return true;
    }

    const bool canRefit =
        refit && state->accel != VK_NULL_HANDLE && state->allowUpdate && state->partTriCounts == triCounts;

    VkAccelerationStructureBuildGeometryInfoKHR bgi{};
    bgi.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_GEOMETRY_INFO_KHR;
    bgi.type = VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR;
    bgi.flags = mapVkBuildFlags(blas.flags);
    bgi.mode = canRefit ? VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR
                        : VK_BUILD_ACCELERATION_STRUCTURE_MODE_BUILD_KHR;
    bgi.geometryCount = static_cast<uint32_t>(geoms.size());
    bgi.pGeometries = geoms.data();

    VkAccelerationStructureBuildSizesInfoKHR sizes{};
    sizes.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_SIZES_INFO_KHR;
    rt->pGetASBuildSizes(rt->device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &bgi, maxPrims.data(),
                         &sizes);

    if (!canRefit || state->accelBuf.size < sizes.accelerationStructureSize) {
        if (state->accel != VK_NULL_HANDLE) {
            rt->pDestroyAS(rt->device, state->accel, nullptr);
            state->accel = VK_NULL_HANDLE;
        }
        if (!rt->createBuffer(sizes.accelerationStructureSize,
                              VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_STORAGE_BIT_KHR,
                              VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, state->accelBuf)) {
            error = "Vulkan KHR BLAS storage allocation failed";
            return false;
        }
        VkAccelerationStructureCreateInfoKHR asci{};
        asci.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_CREATE_INFO_KHR;
        asci.buffer = state->accelBuf.buffer;
        asci.size = sizes.accelerationStructureSize;
        asci.type = VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR;
        if (rt->pCreateAS(rt->device, &asci, nullptr, &state->accel) != VK_SUCCESS) {
            error = "vkCreateAccelerationStructureKHR (BLAS) failed";
            return false;
        }
        bgi.mode = VK_BUILD_ACCELERATION_STRUCTURE_MODE_BUILD_KHR;
    }

    const VkDeviceSize scratchNeed =
        (bgi.mode == VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR) ? sizes.updateScratchSize : sizes.buildScratchSize;
    if (state->scratchBuf.size < scratchNeed) {
        if (!rt->createBuffer(scratchNeed, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
                              VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, state->scratchBuf)) {
            error = "Vulkan KHR BLAS scratch allocation failed";
            return false;
        }
    }

    bgi.srcAccelerationStructure =
        (bgi.mode == VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR) ? state->accel : VK_NULL_HANDLE;
    bgi.dstAccelerationStructure = state->accel;
    bgi.scratchData.deviceAddress = state->scratchBuf.address;

    rt->pResetCmdBuf(rt->cmdBuf, 0);
    VkCommandBufferBeginInfo bi{};
    bi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    rt->pBeginCmdBuf(rt->cmdBuf, &bi);
    const VkAccelerationStructureBuildRangeInfoKHR *pRanges = ranges.data();
    rt->pCmdBuildAS(rt->cmdBuf, 1, &bgi, &pRanges);
    rt->pEndCmdBuf(rt->cmdBuf);

    VkSubmitInfo si{};
    si.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    si.commandBufferCount = 1;
    si.pCommandBuffers = &rt->cmdBuf;
    if (rt->pQueueSubmit(rt->queue, 1, &si, VK_NULL_HANDLE) != VK_SUCCESS ||
        rt->pQueueWaitIdle(rt->queue) != VK_SUCCESS) {
        error = "Vulkan KHR BLAS build submit failed";
        return false;
    }

    VkAccelerationStructureDeviceAddressInfoKHR adai{};
    adai.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_DEVICE_ADDRESS_INFO_KHR;
    adai.accelerationStructure = state->accel;
    state->deviceAddr = rt->pGetASAddr(rt->device, &adai);
    state->partTriCounts = std::move(triCounts);
    blas.hwrtActive = true;
    blas.hwrtBackend = 3u;
    blas.nativeHandle = static_cast<Q>(state->deviceAddr);
    return true;
}

bool buildNativeTlas(Context &c, TlasResource &tlas, U used,
                     const std::vector<std::shared_ptr<BlasResource>> &uniqueBlas,
                     const std::vector<U> &slotBlasIdx, bool refit, std::string &error) {
    auto rt = getOrInitVkRtContext(c);
    if (!rt || !rt->supported) {
        error = rt && !rt->initError.empty() ? rt->initError : "Vulkan KHR RT unavailable";
        return false;
    }

    auto state = std::static_pointer_cast<VkTlasState>(tlas.nativeRt);
    if (!state) {
        state = std::make_shared<VkTlasState>();
        state->ctx = rt;
        state->allowUpdate = (tlas.flags & kTreeAllowUpdate) != 0u;
        tlas.nativeRt = state;
    }

    if (used == 0u) {
        state->empty = true;
        state->builtInstanceCount = 0u;
        state->referencedBlasIds.clear();
        state->referencedBlasAddrs.clear();
        tlas.hwrtActive = true;
        tlas.hwrtBackend = 3u;
        tlas.nativeHandle = static_cast<Q>(state->deviceAddr);
        return true;
    }

    std::vector<U> blasIds;
    std::vector<Q> blasAddrs;
    blasIds.reserve(uniqueBlas.size());
    blasAddrs.reserve(uniqueBlas.size());
    for (const auto &b : uniqueBlas) {
        auto bs = std::static_pointer_cast<VkBlasState>(b->nativeRt);
        if (!bs || bs->accel == VK_NULL_HANDLE) {
            error = "Vulkan KHR TLAS references an unbuilt BLAS";
            return false;
        }
        blasIds.push_back(b->id);
        blasAddrs.push_back(static_cast<Q>(bs->deviceAddr));
    }

    const VkDeviceSize instBytes = VkDeviceSize(used) * sizeof(VkAccelerationStructureInstanceKHR);
    const VkMemoryPropertyFlags hostMem =
        VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
    if (state->instanceBuf.size < instBytes) {
        if (!rt->createBuffer(instBytes,
                              VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR, hostMem,
                              state->instanceBuf)) {
            error = "Vulkan KHR TLAS instance buffer allocation failed";
            return false;
        }
    }

    std::vector<VkAccelerationStructureInstanceKHR> insts(used);
    for (U i = 0; i < used; ++i) {
        const auto &slot = tlas.slots[i];
        auto &o = insts[i];
        std::memset(&o, 0, sizeof(o));
        for (int r = 0; r < 3; ++r)
            for (int col = 0; col < 4; ++col)
                o.transform.matrix[r][col] = slot.rows[r * 4 + col];
        o.instanceCustomIndex = slot.custom & 0x00ffffffu;
        o.mask = slot.mask & 0xffu;
        o.instanceShaderBindingTableRecordOffset = 0u;
        o.flags = VK_GEOMETRY_INSTANCE_TRIANGLE_FRONT_COUNTERCLOCKWISE_BIT_KHR;
        o.accelerationStructureReference = blasAddrs[slotBlasIdx[i]];
    }
    if (!rt->uploadBuffer(state->instanceBuf, insts.data(), size_t(instBytes)))
        return false;

    VkAccelerationStructureGeometryKHR g{};
    g.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_KHR;
    g.geometryType = VK_GEOMETRY_TYPE_INSTANCES_KHR;
    g.geometry.instances.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_INSTANCES_DATA_KHR;
    g.geometry.instances.arrayOfPointers = VK_FALSE;
    g.geometry.instances.data.deviceAddress = state->instanceBuf.address;

    const bool sameTopo = (blasIds == state->referencedBlasIds) && (blasAddrs == state->referencedBlasAddrs);
    const bool canRefit = refit && !state->empty && state->accel != VK_NULL_HANDLE && state->allowUpdate &&
                          used == state->builtInstanceCount && sameTopo;

    VkAccelerationStructureBuildGeometryInfoKHR bgi{};
    bgi.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_GEOMETRY_INFO_KHR;
    bgi.type = VK_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL_KHR;
    bgi.flags = mapVkBuildFlags(tlas.flags);
    bgi.mode = canRefit ? VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR
                        : VK_BUILD_ACCELERATION_STRUCTURE_MODE_BUILD_KHR;
    bgi.geometryCount = 1;
    bgi.pGeometries = &g;

    VkAccelerationStructureBuildSizesInfoKHR sizes{};
    sizes.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_SIZES_INFO_KHR;
    rt->pGetASBuildSizes(rt->device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &bgi, &used, &sizes);

    if (!canRefit || state->accelBuf.size < sizes.accelerationStructureSize) {
        if (state->accel != VK_NULL_HANDLE) {
            rt->pDestroyAS(rt->device, state->accel, nullptr);
            state->accel = VK_NULL_HANDLE;
        }
        if (!rt->createBuffer(sizes.accelerationStructureSize,
                              VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_STORAGE_BIT_KHR,
                              VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, state->accelBuf)) {
            error = "Vulkan KHR TLAS storage allocation failed";
            return false;
        }
        VkAccelerationStructureCreateInfoKHR asci{};
        asci.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_CREATE_INFO_KHR;
        asci.buffer = state->accelBuf.buffer;
        asci.size = sizes.accelerationStructureSize;
        asci.type = VK_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL_KHR;
        if (rt->pCreateAS(rt->device, &asci, nullptr, &state->accel) != VK_SUCCESS) {
            error = "vkCreateAccelerationStructureKHR (TLAS) failed";
            return false;
        }
        bgi.mode = VK_BUILD_ACCELERATION_STRUCTURE_MODE_BUILD_KHR;
    }

    const VkDeviceSize scratchNeed =
        (bgi.mode == VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR) ? sizes.updateScratchSize : sizes.buildScratchSize;
    if (state->scratchBuf.size < scratchNeed) {
        if (!rt->createBuffer(scratchNeed, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
                              VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, state->scratchBuf)) {
            error = "Vulkan KHR TLAS scratch allocation failed";
            return false;
        }
    }

    bgi.srcAccelerationStructure =
        (bgi.mode == VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR) ? state->accel : VK_NULL_HANDLE;
    bgi.dstAccelerationStructure = state->accel;
    bgi.scratchData.deviceAddress = state->scratchBuf.address;

    VkAccelerationStructureBuildRangeInfoKHR rng{};
    rng.primitiveCount = used;
    const VkAccelerationStructureBuildRangeInfoKHR *pRng = &rng;

    rt->pResetCmdBuf(rt->cmdBuf, 0);
    VkCommandBufferBeginInfo bi{};
    bi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    rt->pBeginCmdBuf(rt->cmdBuf, &bi);
    rt->pCmdBuildAS(rt->cmdBuf, 1, &bgi, &pRng);
    rt->pEndCmdBuf(rt->cmdBuf);

    VkSubmitInfo si{};
    si.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    si.commandBufferCount = 1;
    si.pCommandBuffers = &rt->cmdBuf;
    if (rt->pQueueSubmit(rt->queue, 1, &si, VK_NULL_HANDLE) != VK_SUCCESS ||
        rt->pQueueWaitIdle(rt->queue) != VK_SUCCESS) {
        error = "Vulkan KHR TLAS build submit failed";
        return false;
    }

    VkAccelerationStructureDeviceAddressInfoKHR adai{};
    adai.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_DEVICE_ADDRESS_INFO_KHR;
    adai.accelerationStructure = state->accel;
    state->deviceAddr = rt->pGetASAddr(rt->device, &adai);
    state->referencedBlasIds = std::move(blasIds);
    state->referencedBlasAddrs = std::move(blasAddrs);
    state->builtInstanceCount = used;
    state->empty = false;
    tlas.hwrtActive = true;
    tlas.hwrtBackend = 3u;
    tlas.nativeHandle = static_cast<Q>(state->deviceAddr);
    return true;
}

bool traceHardwareRays(Context &, const TlasResource &, const RtRayInput *, RtRayHit *, U, std::string &) {
    // Vulkan KHR BLAS/TLAS acceleration structures are built & refit natively via VK_KHR_acceleration_structure.
    // Host-side ray trace queries delegate to rt.cpp's exact Triangle BVH2 Möller-Trumbore fallback.
    return false;
}

#else

RtCapabilities queryHardwareRt(Context &) {
    return {};
}

bool buildNativeBlas(Context &, BlasResource &, const std::vector<RtPartData> &, bool, std::string &error) {
    error = "Vulkan KHR acceleration structure headers unavailable at build time";
    return false;
}

bool buildNativeTlas(Context &, TlasResource &, U, const std::vector<std::shared_ptr<BlasResource>> &,
                     const std::vector<U> &, bool, std::string &error) {
    error = "Vulkan KHR acceleration structure headers unavailable at build time";
    return false;
}

bool traceHardwareRays(Context &, const TlasResource &, const RtRayInput *, RtRayHit *, U, std::string &) {
    return false;
}

#endif

} // namespace pe::platform
