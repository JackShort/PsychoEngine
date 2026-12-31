#pragma once
#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#define PE_WGPU_EXPORT
#else
#define PE_WGPU_EXPORT __attribute__((visibility("default")))
#endif

#include <webgpu/webgpu_cpp.h>
#include <dawn/platform/DawnPlatform.h>
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <cstring>
#include <deque>
#include <filesystem>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <variant>
#include <vector>

// All machine addresses stay in the WebGPU binding. Venom holds opaque ticket IDs.
namespace pe {
using namespace wgpu;
using U = uint32_t;
using Q = uint64_t;
using Bytes = std::vector<uint8_t>;
using Lock = std::lock_guard<std::mutex>;
inline StringView text(const uint8_t *p, size_t len) {
    return {reinterpret_cast<char const *>(p ? p : reinterpret_cast<uint8_t const *>("")), len};
}
inline std::string string(StringView v) {
    return v.data ? std::string(std::string_view(v)) : std::string();
}
struct CardMemory {
    Q total, budget, used;
    U kind, source, hasTotal, hasBudget, hasUsed, pad;
};
struct Capabilities {
    Q maxBuffer, maxStorage, maxUniform;
    U texture, storage, sampled, workgroups, tlas, layers;
};
struct CardInfo {
    U backend, kind, vendor, device, features, nameLength;
    char name[96];
};
struct SurfaceCfg {
    U width, height, format, usage, present, alpha, space, latency;
};
struct SurfaceHdr {
    U present, extended, coarse;
    float potential, current, peak, white, headroom;
};
struct RowCopy {
    U row, tight, rows, count;
};
struct Response {
    bool ok;
    Bytes data;
};
// How far this process has got: a count that rises with every piece of work that went to the card or
// came back from it, and the kind of work it is at (`WorkStage` in progress.blood). Nothing here takes
// a lock, so the thread that reports progress never waits for the one that draws.
inline std::atomic<Q> workDone{0};
inline std::atomic<U> workStage{0};
inline void advance() {
    workDone.fetch_add(1, std::memory_order_relaxed);
}
struct Signals {
    std::mutex lock;
    std::atomic<bool> lost{false};
    std::atomic<U> pendingTimes{0}, validation{0}, interrupted{0};
    std::atomic<Q> sent{0}, done{0};
    std::unordered_map<U, Response> answers;
    std::vector<Buffer> clockStagingPool;
    std::string error;
    void clear() {
        Lock g(lock);
        error.clear();
        validation = 0;
    }
    void fail(std::string msg) {
        Lock g(lock);
        if (error.empty())
            error = std::move(msg);
        ++validation;
    }
    void finish(Q submission) {
        advance();
        Q v = done.load();
        while (v < submission && !done.compare_exchange_weak(v, submission)) {
        }
    }
};
// Dawn retains the descriptor dependencies inside Create*PipelineAsync.
// A callback writes only its ticket, never a device table or a Venom address.
struct PipelineTicket {
    U id;
    std::string label;
    Future future;
    RenderPipeline render;
    ComputePipeline compute;
    std::string error;
    bool complete = false;
    // The stream that asked for it does not wait for it, see `compile_later`.
    bool later = false;
    PipelineTicket(U id, std::string label) : id(id), label(std::move(label)) {}
};
using Ticket = std::shared_ptr<PipelineTicket>;

struct UpscalerResource {
    U id = 0;
    U requestedKind = 0;
    U activeProvider = 0; // 1=MetalFxSpatial, 2=MetalFxTemporal, 3=FsrCompute
    U inW = 0, inH = 0, outW = 0, outH = 0;
    U colorFmt = 0, depthFmt = 255, motionFmt = 255, mode = 0;
    Q lastGpuNs = 0;
    U dispatches = 0;
    std::shared_ptr<void> nativeState;
    Texture midTex;
    TextureView midView;
    Buffer paramBuf;
};

struct BlasPartDesc {
    U vertexFormat = 0;
    U vertices = 0;
    U indices = 0;
    U opaque = 1;
};

struct RtTriangle {
    float v0[3]{};
    float v1[3]{};
    float v2[3]{};
    U partIndex = 0;
    U primitiveIndex = 0;
    U opaque = 1;
};

struct RtBvhNode {
    float minX = 0.f, minY = 0.f, minZ = 0.f;
    U leftFirst = 0;
    float maxX = 0.f, maxY = 0.f, maxZ = 0.f;
    U triCount = 0;
};

struct RtPartData {
    const uint8_t *vertexBytes = nullptr;
    size_t vertexByteSize = 0;
    U vertexFormat = 16u;
    U vertexStride = 12u;
    U vertexCount = 0;
    const uint32_t *indices = nullptr;
    U indexCount = 0;
    U opaque = 1u;
};

struct RtRayInput {
    float ox, oy, oz, tmin;
    float dx, dy, dz, tmax;
    U mask;
    U flags;
    U pad0, pad1;
};
static_assert(sizeof(RtRayInput) == 48);

struct RtRayHit {
    float t;
    float u;
    float v;
    U hit;
    U instanceIndex;
    U instanceCustom;
    U primitiveIndex;
    U geometryIndex;
    U frontFacing;
    U backend;
    U pad0, pad1;
};
static_assert(sizeof(RtRayHit) == 48);

struct BlasResource {
    U id = 0;
    U flags = 0;
    std::vector<BlasPartDesc> parts;
    Buffer bvhBuffer;
    U buildCount = 0;
    U refitCount = 0;
    bool built = false;
    std::shared_ptr<void> nativeRt;
    Q nativeHandle = 0;
    U hwrtBackend = 0;
    U triangleCount = 0;
    bool hwrtActive = false;
    float aabbMin[3]{0.f, 0.f, 0.f};
    float aabbMax[3]{0.f, 0.f, 0.f};
    std::vector<RtTriangle> triangles;
    std::vector<RtBvhNode> bvhNodes;
};

struct TlasSlot {
    U blasId = 0;
    U custom = 0;
    U mask = 0xffu;
    float rows[12]{};
    bool valid = false;
};

struct TlasResource {
    U id = 0;
    U flags = 0;
    U maxInstances = 0;
    U activeInstances = 0;
    U buildCount = 0;
    U refitCount = 0;
    bool built = false;
    std::vector<TlasSlot> slots;
    Buffer tlasBuffer;
    std::shared_ptr<void> nativeRt;
    Q nativeHandle = 0;
    U hwrtBackend = 0;
    U totalTriangles = 0;
    bool hwrtActive = false;
    float aabbMin[3]{0.f, 0.f, 0.f};
    float aabbMax[3]{0.f, 0.f, 0.f};
};

using Resource = std::variant<std::monostate, Buffer, Texture, TextureView, Sampler, ShaderModule,
                              BindGroupLayout, PipelineLayout, BindGroup, RenderPipeline, ComputePipeline,
                              QuerySet, Ticket, std::shared_ptr<UpscalerResource>,
                              std::shared_ptr<BlasResource>, std::shared_ptr<TlasResource>>;
struct Handoff {
    Q lateAcquire = 0, submit = 0, present = 0, scene = 0, submitted = 0;
    U offscreen = 0, late = 0;
};
static_assert(sizeof(Handoff) == 48);
inline Q nanos(std::chrono::steady_clock::time_point start) {
    return static_cast<Q>(
        std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - start)
            .count());
}
struct Context {
    Handoff handoff{};
    int windowStatus = 0;
    bool pending = false;
    std::recursive_mutex lock;
    std::shared_ptr<Signals> signals = std::make_shared<Signals>();
    // The Dawn descriptor borrows the platform (and its CachingInterface).
    // Keep it alive through Instance and Device teardown.
    std::unique_ptr<dawn::platform::Platform> platform;
    Instance instance;
    Adapter adapter;
    Device device;
    Queue queue;
    Surface surface;
    TextureFormat format = TextureFormat::BGRA8Unorm;
    Texture image;
    TextureView window;
    Limits limits{};
    CardInfo info{};
    static constexpr U kFastTableLimit = 65536u;
    std::vector<Resource> fastTable;
    std::unordered_map<U, Resource> overflowTable;
    std::mutex shaderCacheLock;
    std::unordered_map<std::string, ShaderModule> shaderCache;
    std::unordered_map<Q, CommandBuffer> lists;
    // Pipelines that no stream has needed yet. They compile on the worker threads while pictures go on.
    std::vector<Ticket> later;
    // The submissions that the card has not finished yet, the oldest first.
    std::deque<std::pair<Q, Future>> works;
    QuerySet clock;
    Buffer clockResult;
    ComputePipeline boundary;
    Buffer serializeBarrierBuf;
    BindGroup serializeBarrierGroup;
    ComputePipeline serializeBarrierPipe;
    bool hasSharedIOSurface = false;
    bool hasSizedBindingArray = false;
    std::shared_ptr<void> metalUpscalerQueue;
    ComputePipeline upscaleEasuPipe;
    ComputePipeline upscaleRcasPipe;
    RenderPipeline upscalePresentPipe;
    TextureFormat upscalePresentFmt = TextureFormat::Undefined;
    Sampler upscaleLinearSampler;
    ComputePipeline rtBlasAabbPipe;
    ComputePipeline rtTlasFoldPipe;
    ComputePipeline rtCopyBufPipe;
    std::shared_ptr<void> nativeRt;
    U nextFrame = 0;
    bool detailed = false;
    bool serializePasses = false;
    Q nextList = 1;
    bool configured = false, deferPresent = false, capture = false;
    U width = 0, height = 0;
    int configure(const SurfaceCfg &);
    int acquire();
    bool check(Q submission, U milliseconds);
    WaitStatus waitFuture(Future f) const;
    void rest(const Future *next, std::chrono::nanoseconds most) const;
    void clearShaderCache() {
        Lock g(shaderCacheLock);
        shaderCache.clear();
    }
    Resource *findSlot(U id) {
        if (id < kFastTableLimit) {
            if (id < fastTable.size() && !std::holds_alternative<std::monostate>(fastTable[id]))
                return &fastTable[id];
            return nullptr;
        }
        auto i = overflowTable.find(id);
        return i != overflowTable.end() ? &i->second : nullptr;
    }
    const Resource *findSlot(U id) const {
        if (id < kFastTableLimit) {
            if (id < fastTable.size() && !std::holds_alternative<std::monostate>(fastTable[id]))
                return &fastTable[id];
            return nullptr;
        }
        auto i = overflowTable.find(id);
        return i != overflowTable.end() ? &i->second : nullptr;
    }
    void storeSlot(U id, Resource &&res) {
        if (id < kFastTableLimit) {
            if (id >= fastTable.size())
                fastTable.resize(size_t(id) + 1u);
            fastTable[id] = std::move(res);
            return;
        }
        overflowTable.insert_or_assign(id, std::move(res));
    }
    void eraseSlot(U id) {
        if (id < kFastTableLimit) {
            if (id < fastTable.size())
                fastTable[id] = std::monostate{};
            return;
        }
        overflowTable.erase(id);
    }
    void clearTable() {
        fastTable.clear();
        overflowTable.clear();
    }
    template <typename T> const T *getRef(U id) {
        if (auto *slot = findSlot(id))
            if (auto *p = std::get_if<T>(slot))
                return p;
        signals->fail("WebGPU resource " + std::to_string(id) + " is absent or has the wrong type");
        return nullptr;
    }
    template <typename T> T get(U id) {
        auto *p = getRef<T>(id);
        return p ? *p : T(nullptr);
    }
    bool valid(U id) const { return findSlot(id) != nullptr; }
    int fail(std::string message) {
        signals->fail(std::move(message));
        return 1;
    }
};
struct PipelineBuilder {
    std::string label, vertexName, fragmentName;
    std::vector<std::pair<std::string, double>> constants[2];
    std::vector<std::vector<VertexAttribute>> attributes;
    std::vector<VertexBufferLayout> vertexBuffers;
    std::vector<ColorTargetState> targets;
    std::vector<BlendState> blends;
    std::vector<bool> useBlend;
    DepthStencilState depth;
    bool useDepth = false;
};
struct Read {
    U request;
    Buffer src;
    Q offset, size;
    bool later;
};
struct Job {
    std::shared_ptr<Context> context;
    std::unique_lock<std::recursive_mutex> lock;
    Context &c;
    struct Marker {
        U part, flags, group, stage;
        std::string label;
    };
    std::vector<Marker> markers;
    PassTimestampWrites stamp{};
    bool frame = false;
    bool bounded = false;
    bool serialized = false;
    void beginTimes();
    U endMarker = UINT32_MAX;
    Buffer resolveTimes();
    void mapTimes(const Buffer &staging);
    bool recording;
    bool flushed = false;
    CommandEncoder encoder;
    RenderPassEncoder render;
    ComputePassEncoder compute;
    PipelineBuilder pipeline;
    std::vector<Ticket> pending;
    // `awaited` counts the pipelines that this stream had to have: those that it asked for itself, and
    // those for later that were not ready when it used them.
    U renderReady = 0, computeReady = 0, awaited = 0;
    bool ready(const Ticket &item) const;
    void waitFor(const Ticket &item);
    void waitAll();
    U settleLater();
    std::vector<BindGroupLayoutEntry> layout;
    std::vector<BindGroupEntry> group;
    std::vector<RenderPassColorAttachment> colors;
    RenderPassDepthStencilAttachment depth;
    std::vector<Read> reads;
    std::vector<CommandBuffer> batch;
    struct BlasPartBuild {
        U verticesBuf = 0;
        U firstVertex = 0;
        U stride = 0;
        U indicesBuf = 0;
        U firstIndex = 0;
    };
    struct BlasBuildItem {
        U blasId = 0;
        std::vector<BlasPartBuild> parts;
    };
    std::vector<BlasPartDesc> blasParts;
    std::vector<BlasPartBuild> blasBuildParts;
    std::vector<BlasBuildItem> treeBuilds;
    std::vector<TlasSlot> tlasPlacements;
    Job(std::shared_ptr<Context> owner, bool record)
        : context(std::move(owner)), lock(context->lock), c(*context), recording(record) {
        c.signals->clear();
    }
    CommandEncoder &commands() {
        if (!encoder) {
            encoder = c.device.CreateCommandEncoder();
            // A deferred window acquisition submits the scene and clears
            // the batch. Keep its opening timestamp through the display pass.
            if (encoder && !recording && batch.empty() && c.detailed && !bounded)
                beginTimes();
        }
        return encoder;
    }
    int fail(const char *s) { return c.fail(s); }
    int end();
    void finish();
    Q send();
    int submit(bool present, U *completed, U *displayed);
    TextureView target(U id);
    template <typename T> int store(U id, T object) {
        if (!object)
            return fail("WebGPU creation failed");
        c.storeSlot(id, std::move(object));
        return 0;
    }
};

namespace platform {
void withAutoreleasePool(void (*fn)(void *), void *ctx);
std::vector<BackendType> preferredBackends(U mask, U software, std::string &error);
Surface createSurface(const Instance &instance, U kind, Q handleA, Q handleB, std::string &error);
std::vector<std::string> runtimeSearchPaths(const uint8_t *dxcPath, size_t dxcLen);
bool prepareD3D12Compiler(U dx12Compiler, const uint8_t *dxcPath, size_t dxcLen);
U cardKind(wgpu::AdapterType type, const Adapter &adapter);
int queryCardMemory(const Context &c, CardMemory *out);
int dx12RemovedReason(const Context &c, U *outHr);
int dx12RemoveDevice(const Context &c);
int querySurfaceHdr(const Context &c, SurfaceHdr *out);
int configureSurface(Context &c, const SurfaceCfg &cfg, std::string &error);
std::filesystem::path cacheDirectory();
bool atomicRename(const std::filesystem::path &from, const std::filesystem::path &to);
U queryUpscalerFeatures(const Context &c);
bool createNativeUpscaler(Context &c, UpscalerResource &u, std::string &error);
int dispatchNativeUpscaler(Job &j, UpscalerResource &u, const Texture &colorTex, const Texture &depthTex,
                           const Texture &motionTex, const Texture &exposureTex, const Texture &outputTex,
                           float jitterX, float jitterY, bool reset, float sharpness);
struct RtCapabilities {
    U supported = 0;
    U backend = 0; // 1=Metal HWRT, 2=D3D12 DXR 1.1, 3=Vulkan KHR
    U maxInstances = 0;
    U supportsRefit = 0;
};
RtCapabilities queryHardwareRt(Context &c);
bool buildNativeBlas(Context &c, BlasResource &blas, const std::vector<RtPartData> &parts, bool refit,
                     std::string &error);
bool buildNativeTlas(Context &c, TlasResource &tlas, U used,
                     const std::vector<std::shared_ptr<BlasResource>> &uniqueBlas,
                     const std::vector<U> &slotBlasIdx, bool refit, std::string &error);
bool traceHardwareRays(Context &c, const TlasResource &tlas, const RtRayInput *rays, RtRayHit *hits,
                       U rayCount, std::string &error);
} // namespace platform
namespace upscaler_vendors {
U queryVendorFeatures(const Context &c);
} // namespace upscaler_vendors

std::shared_ptr<Context> find(Q id);
extern thread_local std::unique_ptr<Job> current;
extern thread_local Q ticket;
inline Job *active(Q id) {
    return ticket == id ? current.get() : nullptr;
}
TextureFormat format(U, TextureFormat);
TextureAspect aspect(U);
TextureViewDimension dimension(U);
VertexFormat vertexFormat(U);
CompareFunction compare(U);
using namespace std::chrono_literals;
} // namespace pe
#define DRIVER(name, ...) extern "C" PE_WGPU_EXPORT int pe_wgpu_dawn_##name(pe::Q handle, __VA_ARGS__)
#define JOB                                                                                                \
    auto *job = pe::active(handle);                                                                        \
    if (!job)                                                                                              \
        return -1;                                                                                         \
    auto &j = *job;                                                                                        \
    [[maybe_unused]] auto &c = j.c
