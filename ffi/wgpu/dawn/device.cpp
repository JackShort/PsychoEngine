#include "device.hpp"
#include <dawn/native/DawnNative.h>
#include <cstdlib>
#include <fstream>
#include <shared_mutex>
#include <thread>
#if defined(_WIN32)
#include <process.h>
#else
#include <unistd.h>
#endif
using namespace pe;

namespace {

uint64_t currentProcessId() {
#if defined(_WIN32)
    return static_cast<uint64_t>(_getpid());
#else
    return static_cast<uint64_t>(::getpid());
#endif
}

std::string envValue(const char *name) {
#if defined(_WIN32)
    char *raw = nullptr;
    size_t len = 0;
    if (_dupenv_s(&raw, &len, name) != 0 || !raw)
        return {};
    std::string out(raw);
    std::free(raw);
    return out;
#else
    const char *raw = std::getenv(name);
    return raw ? std::string(raw) : std::string();
#endif
}

// Self-contained SHA-256 for collision-free Dawn pipeline cache filenames.
std::string sha256Hex(std::span<const std::byte> data) {
    static constexpr uint32_t k[64] = {
        0x428a2f98u, 0x71374491u, 0xb5c0fbcfu, 0xe9b5dba5u, 0x3956c25bu, 0x59f111f1u, 0x923f82a4u,
        0xab1c5ed5u, 0xd807aa98u, 0x12835b01u, 0x243185beu, 0x550c7dc3u, 0x72be5d74u, 0x80deb1feu,
        0x9bdc06a7u, 0xc19bf174u, 0xe49b69c1u, 0xefbe4786u, 0x0fc19dc6u, 0x240ca1ccu, 0x2de92c6fu,
        0x4a7484aau, 0x5cb0a9dcu, 0x76f988dau, 0x983e5152u, 0xa831c66du, 0xb00327c8u, 0xbf597fc7u,
        0xc6e00bf3u, 0xd5a79147u, 0x06ca6351u, 0x14292967u, 0x27b70a85u, 0x2e1b2138u, 0x4d2c6dfcu,
        0x53380d13u, 0x650a7354u, 0x766a0abbu, 0x81c2c92eu, 0x92722c85u, 0xa2bfe8a1u, 0xa81a664bu,
        0xc24b8b70u, 0xc76c51a3u, 0xd192e819u, 0xd6990624u, 0xf40e3585u, 0x106aa070u, 0x19a4c116u,
        0x1e376c08u, 0x2748774cu, 0x34b0bcb5u, 0x391c0cb3u, 0x4ed8aa4au, 0x5b9cca4fu, 0x682e6ff3u,
        0x748f82eeu, 0x78a5636fu, 0x84c87814u, 0x8cc70208u, 0x90befffau, 0xa4506cebu, 0xbef9a3f7u,
        0xc67178f2u};
    uint32_t h[8] = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au,
                     0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};
    auto rotr = [](uint32_t x, uint32_t n) -> uint32_t { return (x >> n) | (x << (32u - n)); };
    auto process = [&](const uint8_t block[64]) {
        uint32_t w[64];
        for (int i = 0; i < 16; ++i) {
            w[i] = (uint32_t(block[i * 4]) << 24) | (uint32_t(block[i * 4 + 1]) << 16) |
                   (uint32_t(block[i * 4 + 2]) << 8) | uint32_t(block[i * 4 + 3]);
        }
        for (int i = 16; i < 64; ++i) {
            uint32_t s0 = rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ (w[i - 15] >> 3);
            uint32_t s1 = rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16] + s0 + w[i - 7] + s1;
        }
        uint32_t a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7];
        for (int i = 0; i < 64; ++i) {
            uint32_t S1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
            uint32_t ch = (e & f) ^ ((~e) & g);
            uint32_t t1 = hh + S1 + ch + k[i] + w[i];
            uint32_t S0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
            uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
            uint32_t t2 = S0 + maj;
            hh = g;
            g = f;
            f = e;
            e = d + t1;
            d = c;
            c = b;
            b = a;
            a = t1 + t2;
        }
        h[0] += a;
        h[1] += b;
        h[2] += c;
        h[3] += d;
        h[4] += e;
        h[5] += f;
        h[6] += g;
        h[7] += hh;
    };

    const auto *src = reinterpret_cast<const uint8_t *>(data.data());
    size_t len = data.size();
    size_t pos = 0;
    while (len - pos >= 64) {
        process(src + pos);
        pos += 64;
    }
    uint8_t tail[128]{};
    size_t rem = len - pos;
    if (rem)
        std::memcpy(tail, src + pos, rem);
    tail[rem] = 0x80u;
    size_t totalBlocks = (rem + 9 <= 64) ? 1 : 2;
    uint64_t bitLen = uint64_t(len) * 8u;
    size_t endOff = totalBlocks * 64 - 8;
    for (int i = 0; i < 8; ++i)
        tail[endOff + i] = uint8_t((bitLen >> (56 - i * 8)) & 0xffu);
    process(tail);
    if (totalBlocks == 2)
        process(tail + 64);

    static constexpr char hex[] = "0123456789abcdef";
    std::string out(64, '0');
    for (int i = 0; i < 8; ++i) {
        for (int j = 0; j < 8; ++j)
            out[i * 8 + j] = hex[(h[i] >> (28 - j * 4)) & 0xfu];
    }
    return out;
}

// Persistent Dawn pipeline blob cache (ER-188): in-memory map + atomic disk files.
// Thread-safe for concurrent Dawn WorkerTaskPool shader/pipeline compilation.
class BlobCache final : public dawn::platform::CachingInterface {
    static constexpr uint32_t kMagic = 0x43444550u; // "PEDC"
    static constexpr uint32_t kVersion = 1u;
    static constexpr size_t kMaxBlobBytes = 32u * 1024u * 1024u;
    static constexpr size_t kMaxMemEntries = 4096u;
    static constexpr size_t kMaxMemBytes = 128u * 1024u * 1024u;

    std::filesystem::path dir_;
    bool diskEnabled_ = false;
    std::once_flag dirOnce_;
    bool dirReady_ = false;
    std::shared_mutex memLock_;
    std::unordered_map<std::string, Bytes> mem_;
    size_t memBytes_ = 0;
    std::atomic<Q> tempSeq_{1};

    void ensureDir() {
        std::call_once(dirOnce_, [this]() {
            if (dir_.empty())
                return;
            std::error_code ec;
            std::filesystem::create_directories(dir_, ec);
            dirReady_ = !ec && std::filesystem::is_directory(dir_, ec);
        });
    }

    static std::string keyString(std::span<const std::byte> key) {
        return std::string(reinterpret_cast<const char *>(key.data()), key.size());
    }

    bool readDisk(std::span<const std::byte> key, Bytes &outVal) {
        if (!diskEnabled_)
            return false;
        ensureDir();
        if (!dirReady_)
            return false;
        const auto path = dir_ / (sha256Hex(key) + ".bin");
        std::ifstream in(path, std::ios::binary);
        if (!in)
            return false;
        uint32_t header[4]{};
        in.read(reinterpret_cast<char *>(header), sizeof(header));
        if (!in || header[0] != kMagic || header[1] != kVersion)
            return false;
        if (header[2] != key.size() || header[3] == 0 || header[3] > kMaxBlobBytes)
            return false;
        Bytes storedKey(header[2]);
        in.read(reinterpret_cast<char *>(storedKey.data()), std::streamsize(storedKey.size()));
        if (!in || std::memcmp(storedKey.data(), key.data(), key.size()) != 0)
            return false;
        outVal.resize(header[3]);
        in.read(reinterpret_cast<char *>(outVal.data()), std::streamsize(outVal.size()));
        if (!in) {
            outVal.clear();
            return false;
        }
        return true;
    }

    void writeDisk(std::span<const std::byte> key, std::span<const std::byte> src) {
        if (!diskEnabled_)
            return;
        ensureDir();
        if (!dirReady_)
            return;
        const auto digest = sha256Hex(key);
        const auto finalPath = dir_ / (digest + ".bin");
        const uint64_t expectedSize = 16u + key.size() + src.size();
        std::error_code ec;
        if (std::filesystem::exists(finalPath, ec) && !ec &&
            std::filesystem::file_size(finalPath, ec) == expectedSize && !ec)
            return;
        const Q seq = tempSeq_.fetch_add(1, std::memory_order_relaxed);
        const auto tmpPath =
            dir_ / (digest + "." + std::to_string(currentProcessId()) + "." + std::to_string(seq) + ".tmp");
        {
            std::ofstream out(tmpPath, std::ios::binary | std::ios::trunc);
            if (!out)
                return;
            uint32_t header[4] = {kMagic, kVersion, uint32_t(key.size()), uint32_t(src.size())};
            out.write(reinterpret_cast<const char *>(header), sizeof(header));
            out.write(reinterpret_cast<const char *>(key.data()), std::streamsize(key.size()));
            out.write(reinterpret_cast<const char *>(src.data()), std::streamsize(src.size()));
            out.flush();
            if (!out) {
                out.close();
                std::filesystem::remove(tmpPath, ec);
                return;
            }
        }
        if (!platform::atomicRename(tmpPath, finalPath))
            std::filesystem::remove(tmpPath, ec);
    }

    void insertMem(const std::string &k, Bytes val) {
        std::unique_lock g(memLock_);
        if (mem_.find(k) != mem_.end())
            return;
        if (mem_.size() >= kMaxMemEntries || memBytes_ + val.size() > kMaxMemBytes)
            return;
        memBytes_ += val.size();
        mem_.emplace(k, std::move(val));
    }

  public:
    explicit BlobCache(std::filesystem::path dir) : dir_(std::move(dir)), diskEnabled_(!dir_.empty()) {}

    size_t FindKey(std::span<const std::byte> key) override {
        if (key.empty() || key.size() > kMaxBlobBytes)
            return 0;
        const std::string k = keyString(key);
        {
            std::shared_lock g(memLock_);
            auto it = mem_.find(k);
            if (it != mem_.end())
                return it->second.size();
        }
        Bytes val;
        if (!readDisk(key, val))
            return 0;
        const size_t sz = val.size();
        insertMem(k, std::move(val));
        return sz;
    }

    size_t LoadData(std::span<const std::byte> key, std::span<std::byte> dest) override {
        if (key.empty() || dest.empty() || key.size() > kMaxBlobBytes)
            return 0;
        const std::string k = keyString(key);
        {
            std::shared_lock g(memLock_);
            auto it = mem_.find(k);
            if (it != mem_.end()) {
                if (dest.size() < it->second.size())
                    return 0;
                std::memcpy(dest.data(), it->second.data(), it->second.size());
                return it->second.size();
            }
        }
        Bytes val;
        if (!readDisk(key, val))
            return 0;
        const size_t sz = val.size();
        if (dest.size() < sz) {
            insertMem(k, std::move(val));
            return 0;
        }
        std::memcpy(dest.data(), val.data(), sz);
        insertMem(k, std::move(val));
        return sz;
    }

    void StoreData(std::span<const std::byte> key, std::span<const std::byte> src) override {
        if (key.empty() || src.empty() || key.size() > kMaxBlobBytes || src.size() > kMaxBlobBytes)
            return;
        const std::string k = keyString(key);
        Bytes copy(src.size());
        std::memcpy(copy.data(), src.data(), src.size());
        insertMem(k, std::move(copy));
        writeDisk(key, src);
    }
};

struct PlayerPlatform final : dawn::platform::Platform {
    PlayerPlatform(U count, std::filesystem::path cacheDir, bool enableCache)
        : workers(count), cache(enableCache ? std::make_unique<BlobCache>(std::move(cacheDir)) : nullptr) {}

    dawn::platform::CachingInterface *GetCachingInterface() override { return cache.get(); }

    std::unique_ptr<dawn::platform::WorkerTaskPool> CreateWorkerTaskPool() override {
        if (workers > 0)
            return dawn::platform::WorkerTaskPool::CreateDawnDefault(workers);
        return dawn::platform::Platform::CreateWorkerTaskPool();
    }

    const U workers;
    std::unique_ptr<BlobCache> cache;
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

U backendBit(BackendType type) {
    switch (type) {
    case BackendType::Vulkan:
        return 1;
    case BackendType::Metal:
        return 2;
    case BackendType::D3D12:
        return 4;
    default:
        return 0;
    }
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

struct CreateArgs {
    U backends;
    U flags;
    U dx12Compiler;
    const uint8_t *dxcPath;
    size_t dxcLen;
    U kind;
    Q handleA;
    Q handleB;
    U software;
    U wanted;
    Q result = 0;
};

void createContextBody(void *raw) {
    auto &a = *static_cast<CreateArgs *>(raw);
    std::string err;
    auto order = platform::preferredBackends(a.backends, a.software, err);
    if (order.empty()) {
        a.result = refuse(err.empty() ? "No supported WebGPU backend requested" : std::move(err));
        return;
    }

    auto c = std::make_shared<Context>();
    // Preserve 574244d9e: the compiled desktop player supplies the physical-core-bounded
    // worker count in bits 16..23, while ER-188 attaches the persistent pipeline blob cache.
    const U workers = (a.flags >> 16) & 255u;
    const bool cacheDisabled = envValue("PSYCHOENGINE_DAWN_CACHE_DISABLE") == "1";
    std::filesystem::path cacheDir;
    if (!cacheDisabled) {
        const auto overrideDir = envValue("PSYCHOENGINE_DAWN_CACHE_DIR");
        cacheDir = !overrideDir.empty() ? std::filesystem::path(overrideDir) : platform::cacheDirectory();
    }
    c->platform = std::make_unique<PlayerPlatform>(workers, std::move(cacheDir), !cacheDisabled);

    // Preload dxil.dll + dxcompiler.dll before CreateInstance/RequestAdapter so Dawn's
    // D3D12 adapter initialization sees a working DXC + validator even when the DLLs live
    // outside the executable directory (e.g. Windows SDK or PSYCHOENGINE_DXC_DIR).
    const bool mayUseD3D12 = std::find(order.begin(), order.end(), BackendType::D3D12) != order.end();
    const bool dxcReady = !mayUseD3D12 || platform::prepareD3D12Compiler(a.dx12Compiler, a.dxcPath, a.dxcLen);

    static constexpr InstanceFeatureName kInstanceFeatures[] = {
        InstanceFeatureName::TimedWaitAny,
    };
    static constexpr const char *kInstanceEnabledToggles[] = {
        "allow_unsafe_apis",
    };
    DawnTogglesDescriptor instToggles{};
    instToggles.enabledToggleCount = std::size(kInstanceEnabledToggles);
    instToggles.enabledToggles = kInstanceEnabledToggles;
    auto searchStorage = platform::runtimeSearchPaths(a.dxcPath, a.dxcLen);
    std::vector<std::string_view> searchViews;
    searchViews.reserve(searchStorage.size());
    for (const auto &s : searchStorage)
        searchViews.emplace_back(s);
    dawn::native::DawnInstanceDescriptor native;
    native.nextInChain = &instToggles;
    native.platform = c->platform.get();
    native.additionalRuntimeSearchPaths = searchViews;
    InstanceDescriptor instance{};
    instance.nextInChain = &native;
    instance.requiredFeatureCount = std::size(kInstanceFeatures);
    instance.requiredFeatures = kInstanceFeatures;
    c->instance = CreateInstance(&instance);
    if (!c->instance) {
        a.result = refuse("WebGPU instance creation failed");
        return;
    }
    {
        SupportedWGSLLanguageFeatures wgslFeats{};
        c->instance.GetWGSLLanguageFeatures(&wgslFeats);
        for (size_t i = 0; i < wgslFeats.featureCount; ++i) {
            if (wgslFeats.features[i] == WGSLLanguageFeatureName::SizedBindingArray) {
                c->hasSizedBindingArray = true;
                break;
            }
        }
    }

    if (a.kind) {
        std::string surfaceErr;
        c->surface = platform::createSurface(c->instance, a.kind, a.handleA, a.handleB, surfaceErr);
        if (!c->surface) {
            a.result = refuse(surfaceErr.empty() ? "WebGPU surface creation failed" : std::move(surfaceErr));
            return;
        }
    }

    std::string failure;
    for (BackendType backend : order) {
        RequestAdapterOptions options{};
        options.powerPreference = a.software ? PowerPreference::LowPower : PowerPreference::HighPerformance;
        options.forceFallbackAdapter = a.software != 0;
        options.backendType = backend;
        options.compatibleSurface = c->surface;
        std::string attemptFailure;
        auto request = c->instance.RequestAdapter(
            &options, CallbackMode::WaitAnyOnly,
            [&](RequestAdapterStatus status, Adapter adapter, StringView msg) {
                if (status == RequestAdapterStatus::Success)
                    c->adapter = std::move(adapter);
                else
                    attemptFailure = string(msg);
            });
        c->waitFuture(request);
        if (c->adapter)
            break;
        if (!attemptFailure.empty())
            failure = std::move(attemptFailure);
    }
    if (!c->adapter) {
        a.result = refuse("WebGPU adapter unavailable: " + failure);
        return;
    }

    AdapterInfo info{};
    c->adapter.GetInfo(&info);
    if (c->adapter.GetLimits(&c->limits) != Status::Success) {
        a.result = refuse("WebGPU limits unavailable");
        return;
    }
    std::string name = string(info.device);
    if (name.empty())
        name = string(info.description);
    if (name.empty())
        name = "WebGPU Adapter";
    c->info = {backendBit(info.backendType),
               platform::cardKind(info.adapterType, c->adapter),
               info.vendorID,
               info.deviceID,
               0,
               U(std::min<size_t>(96, name.size())),
               {}};
    std::memcpy(c->info.name, name.data(), c->info.nameLength);

    const bool isD3D12 = info.backendType == BackendType::D3D12;
    bool useDxc = !isD3D12 || dxcReady;

    auto openDevice = [&](bool allowDxc) -> bool {
        c->info.features = 0;
        std::vector<FeatureName> features;
        auto add = [&](FeatureName f, U bit = 0) {
            if ((!bit || (a.wanted & bit)) && c->adapter.HasFeature(f)) {
                features.push_back(f);
                c->info.features |= bit;
            }
        };
        using F = FeatureName;
        add(F::TimestampQuery, 1);
        if (allowDxc)
            add(F::ShaderF16, 2);
        add(F::TextureCompressionBC, 4);
        add(F::TextureCompressionASTC, 8);
        add(F::TextureCompressionETC2, 16);
        if (allowDxc)
            add(F::PrimitiveIndex, 64);
        if (allowDxc && c->adapter.HasFeature(F::Subgroups)) {
            features.push_back(F::Subgroups);
            c->info.features |= 128u;
        }
        if (c->adapter.HasFeature(F::MultiDrawIndirect)) {
            features.push_back(F::MultiDrawIndirect);
            c->info.features |= 256u;
        }
        if (c->hasSizedBindingArray && c->limits.maxSampledTexturesPerShaderStage > 16u) {
            c->info.features |= 512u; // FEAT_BINDLESS_TEXTURES
        }
        c->hasSharedIOSurface = false;
        if (c->adapter.HasFeature(F::SharedTextureMemoryIOSurface)) {
            features.push_back(F::SharedTextureMemoryIOSurface);
            c->hasSharedIOSurface = true;
            if (c->adapter.HasFeature(F::SharedFenceMTLSharedEvent))
                features.push_back(F::SharedFenceMTLSharedEvent);
        }
        add(F::DepthClipControl);
        add(F::Float32Filterable);
        add(F::Float32Blendable);
        add(F::IndirectFirstInstance);
        add(F::Depth32FloatStencil8);
        add(F::RG11B10UfloatRenderable);
        add(F::BGRA8UnormStorage);

        // A page must not time things finely, so Dawn rounds times to steps of 0.066 ms. A small pass then
        // often takes no time at all. A game on the desktop has nothing to hide from itself.
        static constexpr const char *kDisabled[] = {"timestamp_quantization", "use_dxc"};
        static constexpr const char *kEnableUnsafe[] = {"allow_unsafe_apis"};
        DawnTogglesDescriptor toggles{};
        toggles.enabledToggleCount = std::size(kEnableUnsafe);
        toggles.enabledToggles = kEnableUnsafe;
        toggles.disabledToggleCount = isD3D12 && !allowDxc ? 2 : 1;
        toggles.disabledToggles = kDisabled;

        DeviceDescriptor d{};
        d.nextInChain = &toggles;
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
                    signals->fail("WebGPU device lost: " + string(msg));
                }
            });
        failure.clear();
        auto device = c->adapter.RequestDevice(
            &d, CallbackMode::WaitAnyOnly, [&](RequestDeviceStatus status, Device dev, StringView msg) {
                if (status == RequestDeviceStatus::Success)
                    c->device = std::move(dev);
                else
                    failure = string(msg);
            });
        c->waitFuture(device);
        return bool(c->device);
    };

    if (!openDevice(useDxc) && isD3D12 && useDxc)
        openDevice(false);
    if (!c->device) {
        a.result = refuse("WebGPU device refused: " + failure);
        return;
    }
    c->queue = c->device.GetQueue();
    const U upscalerFeats = platform::queryUpscalerFeatures(*c);
    c->info.features |= upscalerFeats ? upscalerFeats : 1024u; // portable Lanczos+RCAS spatial fallback
    c->info.features |= upscaler_vendors::queryVendorFeatures(*c);
    auto id = nextId.fetch_add(1);
    Lock g(registry);
    devices.emplace(id, std::move(c));
    a.result = id;
}

} // namespace

std::shared_ptr<Context> pe::find(Q id) {
    Lock g(registry);
    auto i = devices.find(id);
    return i == devices.end() ? nullptr : i->second;
}

WaitStatus Context::waitFuture(Future f) const {
    return instance.WaitAny(f, UINT64_MAX);
}

// Lets the card work for a moment before the next look. Windows rounds a short sleep up to its
// clock tick, by default 15.6 ms, which is longer than most pictures take. There the thread sleeps
// until the card reports. It wakes now and then all the same, to notice a device that was lost.
void Context::rest([[maybe_unused]] const Future *next,
                   [[maybe_unused]] std::chrono::nanoseconds most) const {
#if defined(_WIN32)
    if (next) {
        instance.WaitAny(*next, uint64_t(std::clamp<int64_t>(most.count(), 0, 100'000'000)));
        return;
    }
#endif
    std::this_thread::sleep_for(100us);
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
        const auto now = std::chrono::steady_clock::now();
        if (now >= end)
            return false;
        const Future *next = nullptr;
        for (const auto &[seq, work] : works)
            if (seq == target)
                next = &work;
        rest(next, end - now);
    }
}

int Context::configure(const SurfaceCfg &config) {
    std::lock_guard guard(lock);
    if (!config.width || !config.height || config.width > limits.maxTextureDimension2D ||
        config.height > limits.maxTextureDimension2D)
        return fail("surface dimensions exceed GPU capabilities");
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
        if (surface.GetCapabilities(adapter, &caps) != Status::Success || !caps.formatCount)
            return fail("surface capabilities unavailable");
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
                    : config.present == 3 ? PresentMode::FifoRelaxed
                                          : PresentMode::Fifo;
        if (std::find(caps.presentModes, caps.presentModes + caps.presentModeCount, mode) !=
            caps.presentModes + caps.presentModeCount)
            cfg.presentMode = mode;
        auto alpha = config.alpha == 1   ? CompositeAlphaMode::Opaque
                     : config.alpha == 2 ? CompositeAlphaMode::Premultiplied
                                         : CompositeAlphaMode::Auto;
        if (alpha != CompositeAlphaMode::Auto &&
            std::find(caps.alphaModes, caps.alphaModes + caps.alphaModeCount, alpha) !=
                caps.alphaModes + caps.alphaModeCount)
            cfg.alphaMode = alpha;
        else
            cfg.alphaMode = CompositeAlphaMode::Auto;
        surface.Configure(&cfg);
        configured = true;
        std::string hdrErr;
        platform::configureSurface(*this, config, hdrErr);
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
PE_WGPU_EXPORT U pe_wgpu_has_native_backend() {
    return 1;
}
PE_WGPU_EXPORT U pe_wgpu_has_ext_backend() {
    return 1;
}
PE_WGPU_EXPORT void pe_wgpu_layout_report(U *out) {
#define PAIR(T) U(sizeof(T)), U(alignof(T))
    const U layout[] = {PAIR(CardMemory), PAIR(Capabilities), PAIR(CardInfo), PAIR(SurfaceCfg),
                        PAIR(DxilStats),  PAIR(RowCopy),      PAIR(Extra),    PAIR(TlasInstance)};
#undef PAIR
    std::memcpy(out, layout, sizeof layout);
}
PE_WGPU_EXPORT void pe_wgpu_dxil_global_stats(DxilStats *out) {
    *out = {};
}
PE_WGPU_EXPORT void pe_wgpu_dxil_thread_stats(DxilStats *out) {
    *out = {};
}
PE_WGPU_EXPORT U pe_wgpu_dxil_is_available() {
    return 0;
}
PE_WGPU_EXPORT Q pe_wgpu_context_create(U backends, U flags, U dx12Compiler, const uint8_t *dxcPath,
                                        size_t dxcLen, U kind, Q handleA, Q handleB, U software, U wanted, U) {
    CreateArgs args{backends, flags, dx12Compiler, dxcPath, dxcLen, kind, handleA, handleB, software, wanted, 0};
    platform::withAutoreleasePool(&createContextBody, &args);
    return args.result;
}
PE_WGPU_EXPORT void pe_wgpu_context_destroy(Q id) {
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
    c->later.clear();
    c->clearTable();
    c->clearShaderCache();
    c->boundary = nullptr;
    c->serializeBarrierGroup = nullptr;
    c->serializeBarrierPipe = nullptr;
    c->serializeBarrierBuf = nullptr;
    c->upscaleEasuPipe = nullptr;
    c->upscaleRcasPipe = nullptr;
    c->upscalePresentPipe = nullptr;
    c->upscaleLinearSampler = nullptr;
    c->rtBlasAabbPipe = nullptr;
    c->rtTlasFoldPipe = nullptr;
    c->nativeRt.reset();
    c->metalUpscalerQueue.reset();
    c->clockResult = nullptr;
    c->clock = nullptr;
    {
        Lock g(c->signals->lock);
        c->signals->clockStagingPool.clear();
    }
    c->device.Destroy();
    c->instance.ProcessEvents();
}
PE_WGPU_EXPORT int pe_wgpu_context_adapter_info(Q id, CardInfo *out) {
    auto c = find(id);
    if (!c)
        return -1;
    *out = c->info;
    // The high byte carries the granted color attachment budget. Match raw.blood.
    out->features |= std::min<U>(c->limits.maxColorAttachmentBytesPerSample, 255u) << 24;
    return 0;
}
PE_WGPU_EXPORT int pe_wgpu_context_limits(Q id, Capabilities *out) {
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
            65536u,
            a.maxTextureArrayLayers};
    return 0;
}
PE_WGPU_EXPORT U pe_wgpu_context_max_bindless_textures(Q id) {
    auto c = find(id);
    if (!c)
        return 0;
    return c->limits.maxSampledTexturesPerShaderStage;
}
PE_WGPU_EXPORT int pe_wgpu_context_card_memory(Q id, CardMemory *out) {
    auto c = find(id);
    if (!c || !out)
        return -1;
    return platform::queryCardMemory(*c, out);
}
PE_WGPU_EXPORT U pe_wgpu_context_is_device_lost(Q id) {
    auto c = find(id);
    return !c || c->signals->lost;
}
PE_WGPU_EXPORT Q pe_wgpu_context_last_error(Q id, uint8_t *out, size_t cap) {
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
PE_WGPU_EXPORT int pe_wgpu_context_surface_info(Q id, U, SurfaceHdr *out) {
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
    const U savedPresent = out->present;
    SurfaceHdr nativeHdr{};
    if (platform::querySurfaceHdr(*c, &nativeHdr) == 0) {
        *out = nativeHdr;
        out->present |= savedPresent;
    }
    return 0;
}
PE_WGPU_EXPORT int pe_wgpu_context_configure_surface(Q id, const SurfaceCfg *cfg) {
    auto c = find(id);
    if (!c || !cfg)
        return -1;
    return c->configure(*cfg) ? -2 : 0;
}
PE_WGPU_EXPORT int pe_wgpu_context_begin_window(Q id, U deferred, U) {
    auto c = find(id);
    if (!c)
        return 3;
    std::lock_guard guard(c->lock);
    c->handoff = {};
    c->windowStatus = 0;
    c->pending = deferred && c->surface && !c->window;
    return c->pending ? 0 : c->acquire();
}
PE_WGPU_EXPORT int pe_wgpu_context_handoff(Q id, Handoff *out) {
    auto c = find(id);
    if (!c)
        return 3;
    std::lock_guard guard(c->lock);
    *out = std::exchange(c->handoff, {});
    c->pending = false;
    return std::exchange(c->windowStatus, 0);
}
PE_WGPU_EXPORT int pe_wgpu_context_window_image(Q id) {
    auto c = find(id);
    return c ? c->acquire() : 3;
}
PE_WGPU_EXPORT int pe_wgpu_context_poll_timeout(Q id, Q submit, U millis) {
    auto c = find(id);
    if (!c)
        return 2;
    std::lock_guard guard(c->lock);
    return c->check(submit, millis) ? 0 : c->signals->lost ? 2 : 1;
}
PE_WGPU_EXPORT int pe_wgpu_context_submissions(Q id, Q *out) {
    auto c = find(id);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    c->instance.ProcessEvents();
    out[0] = c->signals->sent;
    out[1] = c->signals->lost ? out[0] : c->signals->done.load();
    return 0;
}
PE_WGPU_EXPORT int pe_wgpu_context_dx12_removed_reason(Q id, U *outHr) {
    auto c = find(id);
    if (!c)
        return -1;
    if (!outHr)
        return -2;
    std::lock_guard guard(c->lock);
    return platform::dx12RemovedReason(*c, outHr);
}
PE_WGPU_EXPORT int pe_wgpu_context_dx12_remove_device(Q id) {
    auto c = find(id);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    return platform::dx12RemoveDevice(*c);
}
PE_WGPU_EXPORT void pe_wgpu_dawn_defer_present(Q id, U deferred) {
    if (auto c = find(id)) {
        std::lock_guard guard(c->lock);
        c->deferPresent = deferred != 0;
    }
}
PE_WGPU_EXPORT void pe_wgpu_dawn_capture(Q id) {
    if (auto c = find(id)) {
        std::lock_guard guard(c->lock);
        c->capture = true;
    }
}
PE_WGPU_EXPORT int pe_wgpu_compile_wgsl(Q id, const uint8_t *name, size_t nl, const uint8_t *code, size_t cl) {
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
PE_WGPU_EXPORT void pe_wgpu_clear_resources(Q id) {
    if (auto c = find(id)) {
        std::lock_guard guard(c->lock);
        c->check(0, 30000);
        c->lists.clear();
        c->later.clear();
        c->clearTable();
        c->nextFrame = 0;
        Lock g(c->signals->lock);
        c->signals->answers.clear();
    }
}
PE_WGPU_EXPORT Q pe_wgpu_work_done(U *stage) {
    *stage = workStage.load(std::memory_order_relaxed);
    return workDone.load(std::memory_order_relaxed);
}
PE_WGPU_EXPORT void pe_wgpu_work_note(U stage) {
    workStage.store(stage, std::memory_order_relaxed);
    advance();
}
PE_WGPU_EXPORT void pe_wgpu_broken_off_listen() {
    listening = true;
}
PE_WGPU_EXPORT U pe_wgpu_broken_off_is_listening() {
    return listening;
}
PE_WGPU_EXPORT U pe_wgpu_broken_off_total() {
    return interrupted;
}
PE_WGPU_EXPORT U pe_wgpu_broken_off_context_count(Q id) {
    auto c = find(id);
    return c ? c->signals->interrupted.load() : 0;
}
PE_WGPU_EXPORT void pe_wgpu_broken_off_inject_for_test(Q id, U count) {
    // Preview retries observe the process counter even when device
    // creation was interrupted before there was a context to retain.
    if (auto c = find(id))
        c->signals->interrupted += count;
    interrupted += count;
}
}
