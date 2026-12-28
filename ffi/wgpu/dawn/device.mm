#include "device.hpp"
#include <dawn/native/DawnNative.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#include <thread>
using namespace pe;

namespace {
struct PlayerPlatform final : dawn::platform::Platform {
    explicit PlayerPlatform(U count) : workers(count) {}
    std::unique_ptr<dawn::platform::WorkerTaskPool> CreateWorkerTaskPool() override {
        return dawn::platform::WorkerTaskPool::CreateDawnDefault(workers);
    }
    const U workers;
};

std::unordered_map<Q, std::shared_ptr<Context>> devices;
std::atomic<Q> nextId{1};
std::mutex registry;
std::string refusal;
std::atomic<bool> listening{false};
std::atomic<U> interrupted{0};
Q refuse(std::string reason) {
    Lock g(registry);
    refusal = std::move(reason);
    return 0;
}
struct Extra {
    U space, hint, latency, pad;
};
struct TlasInstance {
    Q handle;
    float transform[12];
    U payload, mask;
};
struct DxilStats {
    Q entries[5];
};
} // namespace

std::shared_ptr<Context> pe::find(Q id) {
    Lock g(registry);
    auto i = devices.find(id);
    return i == devices.end() ? nullptr : i->second;
}
bool Context::check(Q target, U millis) {
    if (!target || target > signals->sent)
        target = signals->sent;
    auto end = std::chrono::steady_clock::now() + std::chrono::milliseconds(millis);
    for (;;) {
        instance.ProcessEvents();
        if (signals->lost)
            return false;
        if (signals->done >= target)
            return true;
        if (std::chrono::steady_clock::now() >= end)
            return false;
        std::this_thread::sleep_for(100us);
    }
}
int Context::configure(const SurfaceCfg &config) {
    std::lock_guard guard(lock);
    if (!config.width || !config.height || config.width > limits.maxTextureDimension2D ||
        config.height > limits.maxTextureDimension2D)
        return fail("surface dimensions exceed Metal capabilities");
    auto selected = pe::format(config.format, format);
    if (selected == TextureFormat::Undefined)
        return fail("unsupported surface format");
    width = config.width;
    height = config.height;
    image = nullptr;
    window = nullptr;
    auto usage = TextureUsage(config.usage) | TextureUsage::RenderAttachment;
    if (!surface) {
        TextureDescriptor d{};
        d.label = "Headless screen";
        d.format = selected;
        d.size = {width, height, 1};
        d.usage = usage | TextureUsage::CopySrc | TextureUsage::TextureBinding;
        image = device.CreateTexture(&d);
        if (image)
            window = image.CreateView();
        configured = bool(window);
    } else {
        SurfaceCapabilities caps{};
        if (surface.GetCapabilities(adapter, &caps) != Status::Success)
            return fail("Metal layer capabilities unavailable");
        if (std::find(caps.formats, caps.formats + caps.formatCount, selected) ==
            caps.formats + caps.formatCount)
            selected = caps.formats[0];
        SurfaceConfiguration cfg{};
        cfg.width = width;
        cfg.height = height;
        cfg.device = device;
        cfg.format = selected;
        cfg.usage = usage | (caps.usages & TextureUsage::CopySrc);
        auto mode = config.present == 1   ? PresentMode::Immediate
                    : config.present == 2 ? PresentMode::Mailbox
                                          : PresentMode::Fifo;
        if (std::find(caps.presentModes, caps.presentModes + caps.presentModeCount, mode) !=
            caps.presentModes + caps.presentModeCount)
            cfg.presentMode = mode;
        cfg.alphaMode = CompositeAlphaMode::Auto;
        surface.Configure(&cfg);
        configured = true;
    }
    format = selected;
    return configured ? 0 : fail("unable to configure screen");
}
int Context::acquire() {
    std::lock_guard guard(lock);
    if (window)
        return 0;
    if (!configured || !surface)
        return 2;
    SurfaceTexture frame{};
    surface.GetCurrentTexture(&frame);
    switch (frame.status) {
    case SurfaceGetCurrentTextureStatus::SuccessOptimal:
    case SurfaceGetCurrentTextureStatus::SuccessSuboptimal:
        image = std::move(frame.texture);
        window = image.CreateView();
        return window ? 0 : 3;
    case SurfaceGetCurrentTextureStatus::Timeout:
        return 1;
    case SurfaceGetCurrentTextureStatus::Outdated:
        return 2;
    default:
        return 3;
    }
}

extern "C" {
U pe_wgpu_has_native_backend() {
    return 1;
}
U pe_wgpu_has_ext_backend() {
    return 1;
}
void pe_wgpu_layout_report(U *out) {
#define PAIR(T) U(sizeof(T)), U(alignof(T))
    const U layout[] = {PAIR(CardMemory), PAIR(Capabilities), PAIR(CardInfo), PAIR(SurfaceCfg),
                        PAIR(DxilStats),  PAIR(RowCopy),      PAIR(Extra),    PAIR(TlasInstance)};
#undef PAIR
    std::memcpy(out, layout, sizeof layout);
}
void pe_wgpu_dxil_global_stats(DxilStats *out) {
    *out = {};
}
void pe_wgpu_dxil_thread_stats(DxilStats *out) {
    *out = {};
}
U pe_wgpu_dxil_is_available() {
    return 0;
}
Q pe_wgpu_context_create(U backends, U flags, U, const uint8_t *, size_t, U kind, Q layer, Q, U software,
                         U wanted, U) {
    @autoreleasepool {
        if (!(backends & 2) && backends)
            return refuse("Apple Silicon needs the Metal backend");
        if (software)
            return refuse("No software Metal adapter");
        auto c = std::make_shared<Context>();
        // The compiled desktop player supplies the worker count in bits 16..23.
        InstanceDescriptor instance{};
        dawn::native::DawnInstanceDescriptor native;
        if (const U workers = (flags >> 16) & 255u) {
            c->platform = std::make_unique<PlayerPlatform>(workers);
            native.platform = c->platform.get();
            instance.nextInChain = &native;
        }
        c->instance = CreateInstance(&instance);
        if (!c->instance)
            return refuse("WebGPU instance creation failed");
        if (kind) {
            if (kind != 1 || !layer)
                return refuse("Expected a CAMetalLayer");
            SurfaceSourceMetalLayer source{};
            source.layer = reinterpret_cast<void *>(layer);
            SurfaceDescriptor d{};
            d.nextInChain = &source;
            c->surface = c->instance.CreateSurface(&d);
            if (!c->surface)
                return refuse("Metal surface creation failed");
        }
        RequestAdapterOptions options{};
        options.powerPreference = PowerPreference::HighPerformance;
        options.backendType = BackendType::Metal;
        options.compatibleSurface = c->surface;
        std::string failure;
        auto request =
            c->instance.RequestAdapter(&options, CallbackMode::WaitAnyOnly,
                                       [&](RequestAdapterStatus status, Adapter adapter, StringView msg) {
                                           if (status == RequestAdapterStatus::Success)
                                               c->adapter = std::move(adapter);
                                           else
                                               failure = string(msg);
                                       });
        while (c->instance.WaitAny(request, 0) == WaitStatus::TimedOut)
            std::this_thread::yield();
        if (!c->adapter)
            return refuse("Metal adapter unavailable: " + failure);
        AdapterInfo info{};
        c->adapter.GetInfo(&info);
        if (c->adapter.GetLimits(&c->limits) != Status::Success)
            return refuse("Metal limits unavailable");
        std::string name = string(info.device);
        c->info = {2, 2, info.vendorID, info.deviceID, 0, U(std::min<size_t>(96, name.size())), {}};
        std::memcpy(c->info.name, name.data(), c->info.nameLength);
        std::vector<FeatureName> features;
        auto add = [&](FeatureName f, U bit = 0) {
            if ((!bit || (wanted & bit)) && c->adapter.HasFeature(f)) {
                features.push_back(f);
                c->info.features |= bit;
            }
        };
        using F = FeatureName;
        add(F::TimestampQuery, 1);
        add(F::ShaderF16, 2);
        add(F::TextureCompressionBC, 4);
        add(F::TextureCompressionASTC, 8);
        add(F::TextureCompressionETC2, 16);
        add(F::PrimitiveIndex, 64);
        add(F::DepthClipControl);
        add(F::Float32Filterable);
        add(F::Float32Blendable);
        add(F::IndirectFirstInstance);
        add(F::Depth32FloatStencil8);
        add(F::RG11B10UfloatRenderable);
        add(F::BGRA8UnormStorage);
        DeviceDescriptor d{};
        d.requiredFeatureCount = features.size();
        d.requiredFeatures = features.data();
        d.requiredLimits = &c->limits;
        d.SetUncapturedErrorCallback(
            [](const Device &, ErrorType type, StringView msg, Signals *s) {
                s->fail(string(msg));
                if (type == ErrorType::Internal && listening) {
                    ++s->interrupted;
                    ++interrupted;
                }
            },
            c->signals.get());
        d.SetDeviceLostCallback(
            CallbackMode::AllowSpontaneous,
            [signals = c->signals](const Device &, DeviceLostReason reason, StringView msg) {
                if (reason != DeviceLostReason::Destroyed) {
                    signals->lost = true;
                    signals->fail("Metal device lost: " + string(msg));
                }
            });
        auto device = c->adapter.RequestDevice(&d, CallbackMode::WaitAnyOnly,
                                               [&](RequestDeviceStatus status, Device dev, StringView msg) {
                                                   if (status == RequestDeviceStatus::Success)
                                                       c->device = std::move(dev);
                                                   else
                                                       failure = string(msg);
                                               });
        while (c->instance.WaitAny(device, 0) == WaitStatus::TimedOut)
            std::this_thread::yield();
        if (!c->device)
            return refuse("Metal device refused: " + failure);
        c->queue = c->device.GetQueue();
        auto id = nextId.fetch_add(1);
        Lock g(registry);
        devices.emplace(id, std::move(c));
        return id;
    }
}
void pe_wgpu_context_destroy(Q id) {
    auto c = find(id);
    if (!c)
        return;
    {
        Lock g(registry);
        devices.erase(id);
    }
    std::lock_guard guard(c->lock);
    c->check(0, 30000);
    c->window = nullptr;
    c->image = nullptr;
    if (c->configured && c->surface)
        c->surface.Unconfigure();
    c->lists.clear();
    c->table.clear();
    c->device.Destroy();
    c->instance.ProcessEvents();
}
int pe_wgpu_context_adapter_info(Q id, CardInfo *out) {
    auto c = find(id);
    if (!c)
        return -1;
    *out = c->info;
    // The high byte carries the granted color attachment budget. Match raw.blood.
    out->features |= std::min<U>(c->limits.maxColorAttachmentBytesPerSample, 255u) << 24;
    return 0;
}
int pe_wgpu_context_limits(Q id, Capabilities *out) {
    auto c = find(id);
    if (!c)
        return -1;
    const auto &a = c->limits;
    *out = {a.maxBufferSize,
            a.maxStorageBufferBindingSize,
            a.maxUniformBufferBindingSize,
            a.maxTextureDimension2D,
            a.maxStorageBuffersPerShaderStage,
            a.maxSampledTexturesPerShaderStage,
            a.maxComputeWorkgroupsPerDimension,
            0,
            a.maxTextureArrayLayers};
    return 0;
}
int pe_wgpu_context_card_memory(Q id, CardMemory *out) {
    if (!find(id))
        return -1;
    auto gpu = MTLCreateSystemDefaultDevice();
    if (!gpu)
        return -2;
    Q total = gpu.recommendedMaxWorkingSetSize;
    *out = {total, total, gpu.currentAllocatedSize, gpu.hasUnifiedMemory ? 2u : 1u, 4, 1, 1, 1, 0};
    return 0;
}
U pe_wgpu_context_is_device_lost(Q id) {
    auto c = find(id);
    return !c || c->signals->lost;
}
Q pe_wgpu_context_last_error(Q id, uint8_t *out, size_t cap) {
    std::string msg;
    if (auto c = find(id)) {
        Lock g(c->signals->lock);
        msg = c->signals->error;
    } else {
        Lock g(registry);
        msg = refusal;
    }
    if (!cap)
        return msg.size();
    auto n = std::min(cap, msg.size());
    while (n < msg.size() && n > 0 && (uint8_t(msg[n]) & 0xc0) == 0x80)
        --n;
    std::memcpy(out, msg.data(), n);
    return n;
}
int pe_wgpu_context_surface_info(Q id, U, SurfaceHdr *out) {
    auto c = find(id);
    if (!c)
        return -1;
    if (!c->surface)
        return -2;
    SurfaceCapabilities caps{};
    if (c->surface.GetCapabilities(c->adapter, &caps) != Status::Success)
        return -2;
    *out = {};
    for (size_t i = 0; i < caps.presentModeCount; i++) {
        auto m = caps.presentModes[i];
        out->present |= m == PresentMode::Fifo        ? 1
                        : m == PresentMode::Immediate ? 2
                        : m == PresentMode::Mailbox   ? 4
                                                      : 8;
    }
    return 0;
}
int pe_wgpu_context_configure_surface(Q id, const SurfaceCfg *cfg) {
    auto c = find(id);
    if (!c || !cfg)
        return -1;
    return c->configure(*cfg) ? -2 : 0;
}
int pe_wgpu_context_begin_window(Q id, U deferred, U) {
    auto c = find(id);
    if (!c)
        return 3;
    std::lock_guard guard(c->lock);
    c->handoff = {};
    c->windowStatus = 0;
    c->pending = deferred && c->surface && !c->window;
    return c->pending ? 0 : c->acquire();
}
int pe_wgpu_context_handoff(Q id, Handoff *out) {
    auto c = find(id);
    if (!c)
        return 3;
    std::lock_guard guard(c->lock);
    *out = std::exchange(c->handoff, {});
    c->pending = false;
    return std::exchange(c->windowStatus, 0);
}
int pe_wgpu_context_window_image(Q id) {
    auto c = find(id);
    return c ? c->acquire() : 3;
}
int pe_wgpu_context_poll_timeout(Q id, Q submit, U millis) {
    auto c = find(id);
    if (!c)
        return 2;
    std::lock_guard guard(c->lock);
    return c->check(submit, millis) ? 0 : c->signals->lost ? 2 : 1;
}
int pe_wgpu_context_submissions(Q id, Q *out) {
    auto c = find(id);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    c->instance.ProcessEvents();
    out[0] = c->signals->sent;
    out[1] = c->signals->lost ? out[0] : c->signals->done.load();
    return 0;
}
int pe_wgpu_context_dx12_removed_reason(Q id, U *) {
    return find(id) ? -2 : -1;
}
int pe_wgpu_context_dx12_remove_device(Q id) {
    return find(id) ? -2 : -1;
}
void pe_wgpu_dawn_defer_present(Q id, U deferred) {
    if (auto c = find(id)) {
        std::lock_guard guard(c->lock);
        c->deferPresent = deferred != 0;
    }
}
void pe_wgpu_dawn_capture(Q id) {
    if (auto c = find(id)) {
        std::lock_guard guard(c->lock);
        c->capture = true;
    }
}
int pe_wgpu_compile_wgsl(Q id, const uint8_t *name, size_t nl, const uint8_t *code, size_t cl) {
    auto c = find(id);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    c->signals->clear();
    if (!cl)
        return -1;
    ShaderSourceWGSL wgsl{};
    wgsl.code = text(code, cl);
    ShaderModuleDescriptor d{};
    d.label = text(name, nl);
    d.nextInChain = &wgsl;
    auto m = c->device.CreateShaderModule(&d);
    c->instance.ProcessEvents();
    return m && !c->signals->validation ? 0 : -2;
}
void pe_wgpu_clear_resources(Q id) {
    if (auto c = find(id)) {
        std::lock_guard guard(c->lock);
        c->check(0, 30000);
        c->lists.clear();
        c->table.clear();
        c->nextFrame = 0;
        Lock g(c->signals->lock);
        c->signals->answers.clear();
    }
}
void pe_wgpu_broken_off_listen() {
    listening = true;
}
U pe_wgpu_broken_off_is_listening() {
    return listening;
}
U pe_wgpu_broken_off_total() {
    return interrupted;
}
U pe_wgpu_broken_off_context_count(Q id) {
    auto c = find(id);
    return c ? c->signals->interrupted.load() : 0;
}
void pe_wgpu_broken_off_inject_for_test(Q id, U count) {
    // Preview retries observe the process counter even when device
    // creation was interrupted before there was a context to retain.
    if (auto c = find(id))
        c->signals->interrupted += count;
    interrupted += count;
}
}
