#include "device.hpp"
#include <cstdlib>

namespace pe::platform {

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

int querySurfaceHdr(const Context &, SurfaceHdr *out) {
    if (!out)
        return -1;
    *out = {};
    return -2;
}

int configureSurface(Context &, const SurfaceCfg &, std::string &) {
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

PE_WGPU_EXPORT int pe_wgpu_surface_set_hdr10_metadata(pe::Q id, float, float, float, float, float) {
    auto c = pe::find(id);
    return c ? 0 : -1;
}

} // extern "C"
