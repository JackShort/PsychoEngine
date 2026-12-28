#include "device.hpp"
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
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

} // namespace pe::platform
