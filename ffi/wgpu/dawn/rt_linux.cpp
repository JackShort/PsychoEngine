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
    // Runtime compute & VK_KHR_ray_query dispatch entry points
    PFN_vkCreateShaderModule pCreateShaderModule = nullptr;
    PFN_vkDestroyShaderModule pDestroyShaderModule = nullptr;
    PFN_vkCreateDescriptorSetLayout pCreateDescSetLayout = nullptr;
    PFN_vkDestroyDescriptorSetLayout pDestroyDescSetLayout = nullptr;
    PFN_vkCreatePipelineLayout pCreatePipeLayout = nullptr;
    PFN_vkDestroyPipelineLayout pDestroyPipeLayout = nullptr;
    PFN_vkCreateComputePipelines pCreateComputePipelines = nullptr;
    PFN_vkDestroyPipeline pDestroyPipeline = nullptr;
    PFN_vkCreateDescriptorPool pCreateDescPool = nullptr;
    PFN_vkDestroyDescriptorPool pDestroyDescPool = nullptr;
    PFN_vkAllocateDescriptorSets pAllocDescSets = nullptr;
    PFN_vkUpdateDescriptorSets pUpdateDescSets = nullptr;
    PFN_vkCmdBindPipeline pCmdBindPipeline = nullptr;
    PFN_vkCmdBindDescriptorSets pCmdBindDescSets = nullptr;
    PFN_vkCmdPushConstants pCmdPushConstants = nullptr;
    PFN_vkCmdDispatch pCmdDispatch = nullptr;

    VkInstance instance = VK_NULL_HANDLE;
    VkPhysicalDevice physDev = VK_NULL_HANDLE;
    VkDevice device = VK_NULL_HANDLE;
    VkQueue queue = VK_NULL_HANDLE;
    VkCommandPool cmdPool = VK_NULL_HANDLE;
    VkCommandBuffer cmdBuf = VK_NULL_HANDLE;
    VkPhysicalDeviceMemoryProperties memProps{};
    uint32_t queueFamily = 0;
    bool supported = false;
    bool rayQueryReady = false;
    bool rayQueryTried = false;
    VkShaderModule rqShader = VK_NULL_HANDLE;
    VkDescriptorSetLayout rqDsl = VK_NULL_HANDLE;
    VkPipelineLayout rqPipeLayout = VK_NULL_HANDLE;
    VkPipeline rqPipe = VK_NULL_HANDLE;
    VkDescriptorPool rqDescPool = VK_NULL_HANDLE;
    VkDescriptorSet rqDescSet = VK_NULL_HANDLE;
    VkRtBuffer rqRayBuf;
    VkRtBuffer rqHitBuf;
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
            destroyBuffer(rqRayBuf);
            destroyBuffer(rqHitBuf);
            if (rqDescPool != VK_NULL_HANDLE && pDestroyDescPool)
                pDestroyDescPool(device, rqDescPool, nullptr);
            if (rqPipe != VK_NULL_HANDLE && pDestroyPipeline)
                pDestroyPipeline(device, rqPipe, nullptr);
            if (rqPipeLayout != VK_NULL_HANDLE && pDestroyPipeLayout)
                pDestroyPipeLayout(device, rqPipeLayout, nullptr);
            if (rqDsl != VK_NULL_HANDLE && pDestroyDescSetLayout)
                pDestroyDescSetLayout(device, rqDsl, nullptr);
            if (rqShader != VK_NULL_HANDLE && pDestroyShaderModule)
                pDestroyShaderModule(device, rqShader, nullptr);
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
    LOAD_DEV(pCreateShaderModule, vkCreateShaderModule);
    LOAD_DEV(pDestroyShaderModule, vkDestroyShaderModule);
    LOAD_DEV(pCreateDescSetLayout, vkCreateDescriptorSetLayout);
    LOAD_DEV(pDestroyDescSetLayout, vkDestroyDescriptorSetLayout);
    LOAD_DEV(pCreatePipeLayout, vkCreatePipelineLayout);
    LOAD_DEV(pDestroyPipeLayout, vkDestroyPipelineLayout);
    LOAD_DEV(pCreateComputePipelines, vkCreateComputePipelines);
    LOAD_DEV(pDestroyPipeline, vkDestroyPipeline);
    LOAD_DEV(pCreateDescPool, vkCreateDescriptorPool);
    LOAD_DEV(pDestroyDescPool, vkDestroyDescriptorPool);
    LOAD_DEV(pAllocDescSets, vkAllocateDescriptorSets);
    LOAD_DEV(pUpdateDescSets, vkUpdateDescriptorSets);
    LOAD_DEV(pCmdBindPipeline, vkCmdBindPipeline);
    LOAD_DEV(pCmdBindDescSets, vkCmdBindDescriptorSets);
    LOAD_DEV(pCmdPushConstants, vkCmdPushConstants);
    LOAD_DEV(pCmdDispatch, vkCmdDispatch);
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

// Emits a spec-compliant SPIR-V 1.4 (`SPV_KHR_ray_query`) compute kernel (`local_size_x = 64`)
// binding set 0: binding 0 = accelerationStructureKHR, binding 1 = readonly u32[] (RtRayInput, 12 words/ray),
// binding 2 = writeonly u32[] (RtRayHit, 12 words/ray), push constant = uint32 rayCount.
std::vector<uint32_t> buildRayQuerySpirv() {
    std::vector<uint32_t> w;
    w.reserve(512);
    auto emit = [&](uint16_t op, std::initializer_list<uint32_t> args) {
        w.push_back((uint32_t(args.size() + 1) << 16u) | uint32_t(op));
        for (uint32_t a : args)
            w.push_back(a);
    };
    auto emitStr = [&](uint16_t op, std::initializer_list<uint32_t> prefix, const char *s,
                       std::initializer_list<uint32_t> suffix = {}) {
        const size_t len = std::strlen(s) + 1u;
        const size_t strWords = (len + 3u) / 4u;
        w.push_back((uint32_t(1u + prefix.size() + strWords + suffix.size()) << 16u) | uint32_t(op));
        for (uint32_t a : prefix)
            w.push_back(a);
        for (size_t i = 0; i < strWords; ++i) {
            uint32_t word = 0u;
            for (size_t b = 0; b < 4u; ++b) {
                const size_t idx = i * 4u + b;
                if (idx < len)
                    word |= uint32_t(static_cast<unsigned char>(s[idx])) << (b * 8u);
            }
            w.push_back(word);
        }
        for (uint32_t a : suffix)
            w.push_back(a);
    };

    // Fixed SSA IDs (dynamic temporaries start at ID_TMP_START; header bound patched to nextTmp)
    enum Id : uint32_t {
        ID_VOID = 1, ID_FN_VOID, ID_BOOL, ID_U32, ID_F32, ID_VEC2F, ID_VEC3F, ID_VEC3U,
        ID_AS, ID_RQ, ID_RTA_U32, ID_BUF_IN, ID_BUF_OUT, ID_PC_STRUCT,
        ID_PTR_IN_VEC3U, ID_PTR_IN_U32, ID_PTR_UC_AS, ID_PTR_SB_IN, ID_PTR_SB_OUT, ID_PTR_SB_U32,
        ID_PTR_PC_STRUCT, ID_PTR_PC_U32, ID_PTR_FN_RQ,
        ID_C0, ID_C1, ID_C2, ID_C3, ID_C4, ID_C5, ID_C6, ID_C7, ID_C8, ID_C9, ID_C10, ID_C11, ID_C12,
        ID_C16, ID_C255, ID_CMAX,
        ID_V_GID, ID_V_TLAS, ID_V_IN, ID_V_OUT, ID_V_PC,
        ID_MAIN, ID_LBL_ENTRY, ID_VAR_RQ,
        ID_P_GIDX, ID_GIDX, ID_P_CNT, ID_CNT, ID_OOB,
        ID_LBL_BODY, ID_BASE,
        ID_L0, ID_L1, ID_L2, ID_L3, ID_L4, ID_L5, ID_L6, ID_L7, ID_L8, ID_L9,
        ID_W0, ID_W1, ID_W2, ID_W3, ID_W4, ID_W5, ID_W6, ID_W7, ID_W8, ID_W9,
        ID_F0, ID_F1, ID_F2, ID_F3, ID_F4, ID_F5, ID_F6, ID_F7,
        ID_ORIG, ID_DIR,
        ID_ANY_AND, ID_ANY_NZ, ID_ANY_BIT, ID_RF1,
        ID_CULL_AND, ID_CULL_NZ, ID_CULL_BIT, ID_RFLAGS,
        ID_MASK, ID_AS_VAL,
        ID_LBL_LOOP_HDR, ID_LBL_LOOP_COND, ID_PROCEED, ID_LBL_LOOP_CONT, ID_LBL_AFTER_LOOP,
        ID_ITYPE, ID_IS_TRI,
        ID_LBL_HIT, ID_HIT_T, ID_HIT_TB, ID_HIT_BARY, ID_HIT_U, ID_HIT_V, ID_HIT_UB, ID_HIT_VB,
        ID_HIT_INST, ID_HIT_CUSTOM, ID_HIT_PRIM, ID_HIT_GEOM, ID_HIT_FRONT_B, ID_HIT_FRONT_U,
        ID_LBL_DONE, ID_LBL_RET,
        ID_TMP_START = 120,
    };

    uint32_t nextTmp = ID_TMP_START;
    auto allocId = [&]() -> uint32_t { return nextTmp++; };

    // Reserve SPIR-V 1.4 header (patch bound at end)
    w.push_back(0x07230203u); // Magic
    w.push_back(0x00010400u); // SPIR-V 1.4
    w.push_back(0u);          // Generator
    w.push_back(0u);          // Bound (patched below)
    w.push_back(0u);          // Schema

    // Capabilities & extension
    emit(17, {1});    // OpCapability Shader
    emit(17, {4472}); // OpCapability RayQueryKHR
    emitStr(10, {}, "SPV_KHR_ray_query"); // OpExtension
    emit(14, {0, 1}); // OpMemoryModel Logical GLSL450
    emitStr(15, {5, ID_MAIN}, "main", {ID_V_GID, ID_V_TLAS, ID_V_IN, ID_V_OUT, ID_V_PC}); // OpEntryPoint GLCompute
    emit(16, {ID_MAIN, 17, 64, 1, 1}); // OpExecutionMode LocalSize 64 1 1

    // Decorations
    emit(71, {ID_V_GID, 11, 28});          // BuiltIn GlobalInvocationId
    emit(71, {ID_V_TLAS, 34, 0});          // DescriptorSet 0
    emit(71, {ID_V_TLAS, 33, 0});          // Binding 0
    emit(71, {ID_RTA_U32, 6, 4});          // ArrayStride 4
    emit(71, {ID_BUF_IN, 2});              // Block
    emit(72, {ID_BUF_IN, 0, 35, 0});       // MemberDecorate Offset 0
    emit(72, {ID_BUF_IN, 0, 24});          // MemberDecorate NonWritable
    emit(71, {ID_V_IN, 34, 0});            // DescriptorSet 0
    emit(71, {ID_V_IN, 33, 1});            // Binding 1
    emit(71, {ID_BUF_OUT, 2});             // Block
    emit(72, {ID_BUF_OUT, 0, 35, 0});      // MemberDecorate Offset 0
    emit(71, {ID_V_OUT, 34, 0});           // DescriptorSet 0
    emit(71, {ID_V_OUT, 33, 2});           // Binding 2
    emit(71, {ID_PC_STRUCT, 2});           // Block
    emit(72, {ID_PC_STRUCT, 0, 35, 0});    // MemberDecorate Offset 0

    // Types
    emit(19, {ID_VOID});
    emit(33, {ID_FN_VOID, ID_VOID});
    emit(20, {ID_BOOL});
    emit(21, {ID_U32, 32, 0});
    emit(22, {ID_F32, 32});
    emit(23, {ID_VEC2F, ID_F32, 2});
    emit(23, {ID_VEC3F, ID_F32, 3});
    emit(23, {ID_VEC3U, ID_U32, 3});
    emit(5341, {ID_AS});   // OpTypeAccelerationStructureKHR
    emit(4472, {ID_RQ});   // OpTypeRayQueryKHR
    emit(29, {ID_RTA_U32, ID_U32});
    emit(30, {ID_BUF_IN, ID_RTA_U32});
    emit(30, {ID_BUF_OUT, ID_RTA_U32});
    emit(30, {ID_PC_STRUCT, ID_U32});

    emit(32, {ID_PTR_IN_VEC3U, 1, ID_VEC3U});      // Input
    emit(32, {ID_PTR_IN_U32, 1, ID_U32});          // Input
    emit(32, {ID_PTR_UC_AS, 0, ID_AS});            // UniformConstant
    emit(32, {ID_PTR_SB_IN, 12, ID_BUF_IN});       // StorageBuffer
    emit(32, {ID_PTR_SB_OUT, 12, ID_BUF_OUT});     // StorageBuffer
    emit(32, {ID_PTR_SB_U32, 12, ID_U32});         // StorageBuffer
    emit(32, {ID_PTR_PC_STRUCT, 9, ID_PC_STRUCT}); // PushConstant
    emit(32, {ID_PTR_PC_U32, 9, ID_U32});          // PushConstant
    emit(32, {ID_PTR_FN_RQ, 7, ID_RQ});            // Function

    // Constants
    const uint32_t cIds[] = {ID_C0, ID_C1, ID_C2, ID_C3, ID_C4, ID_C5, ID_C6, ID_C7, ID_C8, ID_C9, ID_C10, ID_C11, ID_C12};
    for (uint32_t v = 0; v <= 12; ++v)
        emit(43, {ID_U32, cIds[v], v});
    emit(43, {ID_U32, ID_C16, 16u});
    emit(43, {ID_U32, ID_C255, 0xffu});
    emit(43, {ID_U32, ID_CMAX, 0xffffffffu});

    // Global variables
    emit(59, {ID_PTR_IN_VEC3U, ID_V_GID, 1});
    emit(59, {ID_PTR_UC_AS, ID_V_TLAS, 0});
    emit(59, {ID_PTR_SB_IN, ID_V_IN, 12});
    emit(59, {ID_PTR_SB_OUT, ID_V_OUT, 12});
    emit(59, {ID_PTR_PC_STRUCT, ID_V_PC, 9});

    // Function main()
    emit(54, {ID_VOID, ID_MAIN, 0, ID_FN_VOID});
    emit(248, {ID_LBL_ENTRY});
    emit(59, {ID_PTR_FN_RQ, ID_VAR_RQ, 7}); // Function-scope rayQueryKHR

    emit(65, {ID_PTR_IN_U32, ID_P_GIDX, ID_V_GID, ID_C0});
    emit(61, {ID_U32, ID_GIDX, ID_P_GIDX});
    emit(65, {ID_PTR_PC_U32, ID_P_CNT, ID_V_PC, ID_C0});
    emit(61, {ID_U32, ID_CNT, ID_P_CNT});
    emit(174, {ID_BOOL, ID_OOB, ID_GIDX, ID_CNT}); // OpUGreaterThanEqual
    emit(247, {ID_LBL_RET, 0});                    // OpSelectionMerge
    emit(250, {ID_OOB, ID_LBL_RET, ID_LBL_BODY});  // OpBranchConditional

    emit(248, {ID_LBL_BODY});
    emit(132, {ID_U32, ID_BASE, ID_GIDX, ID_C12}); // base = idx * 12

    // Load 10 input words from inBuf[base + k]
    const uint32_t lIds[10] = {ID_L0, ID_L1, ID_L2, ID_L3, ID_L4, ID_L5, ID_L6, ID_L7, ID_L8, ID_L9};
    const uint32_t wIds[10] = {ID_W0, ID_W1, ID_W2, ID_W3, ID_W4, ID_W5, ID_W6, ID_W7, ID_W8, ID_W9};
    for (uint32_t k = 0; k < 10; ++k) {
        uint32_t idxId = (k == 0) ? ID_BASE : allocId();
        if (k > 0)
            emit(128, {ID_U32, idxId, ID_BASE, cIds[k]}); // OpIAdd
        emit(65, {ID_PTR_SB_U32, lIds[k], ID_V_IN, ID_C0, idxId});
        emit(61, {ID_U32, wIds[k], lIds[k]});
    }
    const uint32_t fIds[8] = {ID_F0, ID_F1, ID_F2, ID_F3, ID_F4, ID_F5, ID_F6, ID_F7};
    for (uint32_t k = 0; k < 8; ++k)
        emit(124, {ID_F32, fIds[k], wIds[k]}); // OpBitcast u32 -> f32
    emit(80, {ID_VEC3F, ID_ORIG, ID_F0, ID_F1, ID_F2});
    emit(80, {ID_VEC3F, ID_DIR, ID_F4, ID_F5, ID_F6});

    // Ray flags: OpaqueKHR (1) | (anyHit ? TerminateOnFirstHitKHR (4) : 0) | (cullBack ? CullBackFacingTrianglesKHR (16) : 0)
    emit(199, {ID_U32, ID_ANY_AND, ID_W9, ID_C1});
    emit(171, {ID_BOOL, ID_ANY_NZ, ID_ANY_AND, ID_C0}); // OpINotEqual
    emit(169, {ID_U32, ID_ANY_BIT, ID_ANY_NZ, ID_C4, ID_C0});
    emit(197, {ID_U32, ID_RF1, ID_C1, ID_ANY_BIT}); // OpBitwiseOr
    emit(199, {ID_U32, ID_CULL_AND, ID_W9, ID_C2});
    emit(171, {ID_BOOL, ID_CULL_NZ, ID_CULL_AND, ID_C0});
    emit(169, {ID_U32, ID_CULL_BIT, ID_CULL_NZ, ID_C16, ID_C0});
    emit(197, {ID_U32, ID_RFLAGS, ID_RF1, ID_CULL_BIT});
    emit(199, {ID_U32, ID_MASK, ID_W8, ID_C255});

    emit(61, {ID_AS, ID_AS_VAL, ID_V_TLAS});
    emit(4473, {ID_VAR_RQ, ID_AS_VAL, ID_RFLAGS, ID_MASK, ID_ORIG, ID_F3, ID_DIR, ID_F7}); // OpRayQueryInitializeKHR
    emit(249, {ID_LBL_LOOP_HDR});

    emit(248, {ID_LBL_LOOP_HDR});
    emit(246, {ID_LBL_AFTER_LOOP, ID_LBL_LOOP_CONT, 0}); // OpLoopMerge
    emit(249, {ID_LBL_LOOP_COND});

    emit(248, {ID_LBL_LOOP_COND});
    emit(4477, {ID_BOOL, ID_PROCEED, ID_VAR_RQ}); // OpRayQueryProceedKHR
    emit(250, {ID_PROCEED, ID_LBL_LOOP_CONT, ID_LBL_AFTER_LOOP});

    emit(248, {ID_LBL_LOOP_CONT});
    emit(249, {ID_LBL_LOOP_HDR});

    auto storeOut = [&](uint32_t k, uint32_t valId) {
        uint32_t idxId = (k == 0) ? ID_BASE : allocId();
        if (k > 0)
            emit(128, {ID_U32, idxId, ID_BASE, cIds[k]});
        uint32_t ptrId = allocId();
        emit(65, {ID_PTR_SB_U32, ptrId, ID_V_OUT, ID_C0, idxId});
        emit(62, {ptrId, valId}); // OpStore
    };

    emit(248, {ID_LBL_AFTER_LOOP});
    // Default miss record (`backend = 3` = Vulkan KHR)
    storeOut(0, ID_W7);    // t = tmax
    storeOut(1, ID_C0);    // u = 0
    storeOut(2, ID_C0);    // v = 0
    storeOut(3, ID_C0);    // hit = 0
    storeOut(4, ID_CMAX);  // instanceIndex = 0xffffffff
    storeOut(5, ID_C0);    // instanceCustom = 0
    storeOut(6, ID_CMAX);  // primitiveIndex = 0xffffffff
    storeOut(7, ID_CMAX);  // geometryIndex = 0xffffffff
    storeOut(8, ID_C0);    // frontFacing = 0
    storeOut(9, ID_C3);    // backend = 3 (Vulkan KHR)
    storeOut(10, ID_C0);
    storeOut(11, ID_C0);

    emit(4479, {ID_U32, ID_ITYPE, ID_VAR_RQ, ID_C1}); // OpRayQueryGetIntersectionTypeKHR (committed = 1)
    emit(170, {ID_BOOL, ID_IS_TRI, ID_ITYPE, ID_C1}); // RayQueryCommittedIntersectionTriangleKHR == 1
    emit(247, {ID_LBL_DONE, 0});
    emit(250, {ID_IS_TRI, ID_LBL_HIT, ID_LBL_DONE});

    emit(248, {ID_LBL_HIT});
    emit(6018, {ID_F32, ID_HIT_T, ID_VAR_RQ, ID_C1});          // OpRayQueryGetIntersectionTKHR
    emit(124, {ID_U32, ID_HIT_TB, ID_HIT_T});
    emit(6024, {ID_VEC2F, ID_HIT_BARY, ID_VAR_RQ, ID_C1});     // OpRayQueryGetIntersectionBarycentricsKHR
    emit(81, {ID_F32, ID_HIT_U, ID_HIT_BARY, 0});              // OpCompositeExtract 0
    emit(81, {ID_F32, ID_HIT_V, ID_HIT_BARY, 1});              // OpCompositeExtract 1
    emit(124, {ID_U32, ID_HIT_UB, ID_HIT_U});
    emit(124, {ID_U32, ID_HIT_VB, ID_HIT_V});
    emit(6020, {ID_U32, ID_HIT_INST, ID_VAR_RQ, ID_C1});       // OpRayQueryGetIntersectionInstanceIdKHR
    emit(6019, {ID_U32, ID_HIT_CUSTOM, ID_VAR_RQ, ID_C1});     // OpRayQueryGetIntersectionInstanceCustomIndexKHR
    emit(6023, {ID_U32, ID_HIT_PRIM, ID_VAR_RQ, ID_C1});       // OpRayQueryGetIntersectionPrimitiveIndexKHR
    emit(6022, {ID_U32, ID_HIT_GEOM, ID_VAR_RQ, ID_C1});       // OpRayQueryGetIntersectionGeometryIndexKHR
    emit(6025, {ID_BOOL, ID_HIT_FRONT_B, ID_VAR_RQ, ID_C1});   // OpRayQueryGetIntersectionFrontFaceKHR
    emit(169, {ID_U32, ID_HIT_FRONT_U, ID_HIT_FRONT_B, ID_C1, ID_C0});

    storeOut(0, ID_HIT_TB);
    storeOut(1, ID_HIT_UB);
    storeOut(2, ID_HIT_VB);
    storeOut(3, ID_C1);
    storeOut(4, ID_HIT_INST);
    storeOut(5, ID_HIT_CUSTOM);
    storeOut(6, ID_HIT_PRIM);
    storeOut(7, ID_HIT_GEOM);
    storeOut(8, ID_HIT_FRONT_U);
    emit(249, {ID_LBL_DONE});

    emit(248, {ID_LBL_DONE});
    emit(249, {ID_LBL_RET});

    emit(248, {ID_LBL_RET});
    emit(253, {}); // OpReturn
    emit(56, {});  // OpFunctionEnd

    w[3] = nextTmp; // Patch SPIR-V ID bound
    return w;
}

bool ensureVkRayQueryPipeline(VkRtContext &rt, std::string &error) {
    if (rt.rayQueryReady)
        return true;
    if (rt.rayQueryTried)
        return false;
    rt.rayQueryTried = true;

    if (!rt.pCreateShaderModule || !rt.pCreateDescSetLayout || !rt.pCreatePipeLayout ||
        !rt.pCreateComputePipelines || !rt.pCreateDescPool || !rt.pAllocDescSets ||
        !rt.pUpdateDescSets || !rt.pCmdBindPipeline || !rt.pCmdBindDescSets ||
        !rt.pCmdPushConstants || !rt.pCmdDispatch) {
        error = "Vulkan KHR rayQuery compute dispatch entry points unavailable";
        return false;
    }

    auto spirv = buildRayQuerySpirv();
    VkShaderModuleCreateInfo smci{};
    smci.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    smci.codeSize = spirv.size() * sizeof(uint32_t);
    smci.pCode = spirv.data();
    if (rt.pCreateShaderModule(rt.device, &smci, nullptr, &rt.rqShader) != VK_SUCCESS) {
        error = "vkCreateShaderModule (VK_KHR_ray_query) failed";
        return false;
    }

    VkDescriptorSetLayoutBinding bindings[3]{};
    bindings[0].binding = 0;
    bindings[0].descriptorType = VK_DESCRIPTOR_TYPE_ACCELERATION_STRUCTURE_KHR;
    bindings[0].descriptorCount = 1;
    bindings[0].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    bindings[1].binding = 1;
    bindings[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    bindings[1].descriptorCount = 1;
    bindings[1].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    bindings[2].binding = 2;
    bindings[2].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    bindings[2].descriptorCount = 1;
    bindings[2].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;

    VkDescriptorSetLayoutCreateInfo dslci{};
    dslci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO;
    dslci.bindingCount = 3;
    dslci.pBindings = bindings;
    if (rt.pCreateDescSetLayout(rt.device, &dslci, nullptr, &rt.rqDsl) != VK_SUCCESS) {
        error = "vkCreateDescriptorSetLayout (VK_KHR_ray_query) failed";
        return false;
    }

    VkPushConstantRange pcr{};
    pcr.stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    pcr.offset = 0;
    pcr.size = sizeof(uint32_t);

    VkPipelineLayoutCreateInfo plci{};
    plci.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    plci.setLayoutCount = 1;
    plci.pSetLayouts = &rt.rqDsl;
    plci.pushConstantRangeCount = 1;
    plci.pPushConstantRanges = &pcr;
    if (rt.pCreatePipeLayout(rt.device, &plci, nullptr, &rt.rqPipeLayout) != VK_SUCCESS) {
        error = "vkCreatePipelineLayout (VK_KHR_ray_query) failed";
        return false;
    }

    VkComputePipelineCreateInfo cpci{};
    cpci.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
    cpci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    cpci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
    cpci.stage.module = rt.rqShader;
    cpci.stage.pName = "main";
    cpci.layout = rt.rqPipeLayout;
    if (rt.pCreateComputePipelines(rt.device, VK_NULL_HANDLE, 1, &cpci, nullptr, &rt.rqPipe) != VK_SUCCESS) {
        error = "vkCreateComputePipelines (VK_KHR_ray_query) failed";
        return false;
    }

    VkDescriptorPoolSize poolSizes[2]{};
    poolSizes[0].type = VK_DESCRIPTOR_TYPE_ACCELERATION_STRUCTURE_KHR;
    poolSizes[0].descriptorCount = 1;
    poolSizes[1].type = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    poolSizes[1].descriptorCount = 2;

    VkDescriptorPoolCreateInfo dpci{};
    dpci.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO;
    dpci.maxSets = 1;
    dpci.poolSizeCount = 2;
    dpci.pPoolSizes = poolSizes;
    if (rt.pCreateDescPool(rt.device, &dpci, nullptr, &rt.rqDescPool) != VK_SUCCESS) {
        error = "vkCreateDescriptorPool (VK_KHR_ray_query) failed";
        return false;
    }

    VkDescriptorSetAllocateInfo dsai{};
    dsai.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO;
    dsai.descriptorPool = rt.rqDescPool;
    dsai.descriptorSetCount = 1;
    dsai.pSetLayouts = &rt.rqDsl;
    if (rt.pAllocDescSets(rt.device, &dsai, &rt.rqDescSet) != VK_SUCCESS) {
        error = "vkAllocateDescriptorSets (VK_KHR_ray_query) failed";
        return false;
    }

    rt.rayQueryReady = true;
    return true;
}

bool traceHardwareRays(Context &c, const TlasResource &tlas, const RtRayInput *rays, RtRayHit *hits,
                       U rayCount, std::string &error) {
    if (rayCount == 0u || !rays || !hits)
        return true;
    auto rt = getOrInitVkRtContext(c);
    if (!rt || !rt->supported) {
        error = "Vulkan KHR RT context unavailable";
        return false;
    }
    auto state = std::static_pointer_cast<VkTlasState>(tlas.nativeRt);
    if (!state || state->empty || state->accel == VK_NULL_HANDLE) {
        for (U i = 0; i < rayCount; ++i) {
            RtRayHit miss{};
            miss.t = rays[i].tmax;
            miss.instanceIndex = 0xffffffffu;
            miss.primitiveIndex = 0xffffffffu;
            miss.geometryIndex = 0xffffffffu;
            miss.backend = 3u;
            hits[i] = miss;
        }
        return true;
    }

    if (!ensureVkRayQueryPipeline(*rt, error))
        return false;

    const VkDeviceSize inBytes = VkDeviceSize(rayCount) * sizeof(RtRayInput);
    const VkDeviceSize outBytes = VkDeviceSize(rayCount) * sizeof(RtRayHit);
    const VkMemoryPropertyFlags hostMem =
        VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
    if (rt->rqRayBuf.size < inBytes) {
        if (!rt->createBuffer(inBytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, hostMem, rt->rqRayBuf)) {
            error = "Vulkan KHR rayQuery input buffer allocation failed";
            return false;
        }
    }
    if (rt->rqHitBuf.size < outBytes) {
        if (!rt->createBuffer(outBytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, hostMem, rt->rqHitBuf)) {
            error = "Vulkan KHR rayQuery output buffer allocation failed";
            return false;
        }
    }
    if (!rt->uploadBuffer(rt->rqRayBuf, rays, size_t(inBytes))) {
        error = "Vulkan KHR rayQuery input upload failed";
        return false;
    }

    VkWriteDescriptorSetAccelerationStructureKHR asWrite{};
    asWrite.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET_ACCELERATION_STRUCTURE_KHR;
    asWrite.accelerationStructureCount = 1;
    asWrite.pAccelerationStructures = &state->accel;

    VkDescriptorBufferInfo inInfo{rt->rqRayBuf.buffer, 0, inBytes};
    VkDescriptorBufferInfo outInfo{rt->rqHitBuf.buffer, 0, outBytes};

    VkWriteDescriptorSet writes[3]{};
    writes[0].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
    writes[0].pNext = &asWrite;
    writes[0].dstSet = rt->rqDescSet;
    writes[0].dstBinding = 0;
    writes[0].descriptorCount = 1;
    writes[0].descriptorType = VK_DESCRIPTOR_TYPE_ACCELERATION_STRUCTURE_KHR;
    writes[1].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
    writes[1].dstSet = rt->rqDescSet;
    writes[1].dstBinding = 1;
    writes[1].descriptorCount = 1;
    writes[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    writes[1].pBufferInfo = &inInfo;
    writes[2].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
    writes[2].dstSet = rt->rqDescSet;
    writes[2].dstBinding = 2;
    writes[2].descriptorCount = 1;
    writes[2].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
    writes[2].pBufferInfo = &outInfo;
    rt->pUpdateDescSets(rt->device, 3, writes, 0, nullptr);

    rt->pResetCmdBuf(rt->cmdBuf, 0);
    VkCommandBufferBeginInfo bi{};
    bi.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    rt->pBeginCmdBuf(rt->cmdBuf, &bi);
    rt->pCmdBindPipeline(rt->cmdBuf, VK_PIPELINE_BIND_POINT_COMPUTE, rt->rqPipe);
    rt->pCmdBindDescSets(rt->cmdBuf, VK_PIPELINE_BIND_POINT_COMPUTE, rt->rqPipeLayout, 0, 1, &rt->rqDescSet,
                         0, nullptr);
    const uint32_t rc = rayCount;
    rt->pCmdPushConstants(rt->cmdBuf, rt->rqPipeLayout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(rc), &rc);
    rt->pCmdDispatch(rt->cmdBuf, (rayCount + 63u) / 64u, 1u, 1u);
    if (rt->pCmdBarrier) {
        VkMemoryBarrier mb{};
        mb.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER;
        mb.srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
        mb.dstAccessMask = VK_ACCESS_HOST_READ_BIT;
        rt->pCmdBarrier(rt->cmdBuf, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 1,
                        &mb, 0, nullptr, 0, nullptr);
    }
    rt->pEndCmdBuf(rt->cmdBuf);

    VkSubmitInfo si{};
    si.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    si.commandBufferCount = 1;
    si.pCommandBuffers = &rt->cmdBuf;
    if (rt->pQueueSubmit(rt->queue, 1, &si, VK_NULL_HANDLE) != VK_SUCCESS ||
        rt->pQueueWaitIdle(rt->queue) != VK_SUCCESS) {
        error = "Vulkan KHR rayQuery dispatch submit failed";
        return false;
    }

    void *mapped = nullptr;
    if (rt->pMapMemory(rt->device, rt->rqHitBuf.memory, 0, outBytes, 0, &mapped) != VK_SUCCESS || !mapped) {
        error = "Vulkan KHR rayQuery output map failed";
        return false;
    }
    std::memcpy(hits, mapped, size_t(outBytes));
    rt->pUnmapMemory(rt->device, rt->rqHitBuf.memory);
    return true;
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
