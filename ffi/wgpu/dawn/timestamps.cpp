#include "device.hpp"
using namespace pe;
namespace {
constexpr U kFrameSamples = 0xffffff01u;
constexpr U kStageSamples = 0xffffff04u;
constexpr U kStageIntervals = 0xffffff05u;
constexpr U kPairs = 144;
constexpr U kInFlight = 16;
constexpr Q kMaxValidPassNs = 10'000'000'000ULL;
template <typename T> void append(Bytes &data, T value) {
    auto bytes = reinterpret_cast<const uint8_t *>(&value);
    data.insert(data.end(), bytes, bytes + sizeof(T));
}
} // namespace

extern "C" PE_WGPU_EXPORT U pe_wgpu_context_measure_gpu(Q id, U on) {
    auto c = find(id);
    if (!c || !(c->info.features & 1))
        return 0;
    std::lock_guard guard(c->lock);
    c->detailed = on != 0;
    return 1;
}

extern "C" PE_WGPU_EXPORT U pe_wgpu_context_serialize_passes(Q id, U on) {
    auto c = find(id);
    if (!c || !(c->info.features & 1))
        return 0;
    std::lock_guard guard(c->lock);
    c->serializePasses = on != 0;
    return 1;
}
DRIVER(profile_state, U *frame) {
    JOB;
    if (j.recording || !(c.info.features & 1))
        return 0;
    *frame = c.nextFrame;
    return c.detailed ? 2 : 1;
}

// Reserve the first pair for the whole command stream, including copies
// and work without a pass label. Sparse measurements use only pass pairs.
static bool ensureClock(Context &c) {
    if (!c.clock) {
        QuerySetDescriptor q{};
        q.count = 2 * (kPairs + 1);
        q.type = QueryType::Timestamp;
        c.clock = c.device.CreateQuerySet(&q);
    }
    return bool(c.clock);
}

// Standalone encoder timestamps are not part of standard WebGPU. Use
// a single no-op group at either boundary, like the Rust frame marker.
// A pass without any dispatch can be omitted entirely by a backend.
static bool markBoundary(Job &j, bool first) {
    auto &c = j.c;
    if (!c.boundary) {
        ShaderSourceWGSL source{};
        source.code = "@compute @workgroup_size(1) fn mark() {}";
        ShaderModuleDescriptor shader{};
        shader.nextInChain = &source;
        ComputePipelineDescriptor program{};
        program.label = "GPU timing boundary";
        program.compute.module = c.device.CreateShaderModule(&shader);
        program.compute.entryPoint = "mark";
        c.boundary = c.device.CreateComputePipeline(&program);
        if (!c.boundary)
            return false;
    }
    PassTimestampWrites writes{};
    writes.querySet = c.clock;
    if (first)
        writes.beginningOfPassWriteIndex = 0;
    else
        writes.endOfPassWriteIndex = 1;
    ComputePassDescriptor desc{};
    desc.timestampWrites = &writes;
    auto pass = j.encoder.BeginComputePass(&desc);
    pass.SetPipeline(c.boundary);
    pass.DispatchWorkgroups(1);
    pass.End();
    return true;
}

static bool ensureSerializeBarrier(Context &c) {
    if (c.serializeBarrierPipe && c.serializeBarrierBuf && c.serializeBarrierGroup)
        return true;
    if (!c.serializeBarrierBuf) {
        BufferDescriptor bd{};
        bd.label = "GPU pass serialize barrier";
        bd.size = 16;
        bd.usage = BufferUsage::Storage;
        c.serializeBarrierBuf = c.device.CreateBuffer(&bd);
        if (!c.serializeBarrierBuf)
            return false;
    }
    if (!c.serializeBarrierPipe) {
        ShaderSourceWGSL source{};
        source.code = "@group(0) @binding(0) var<storage, read_write> sync: array<u32, 4>;\n"
                      "@compute @workgroup_size(1) fn barrier() { sync[0] = sync[0] + 1u; }";
        ShaderModuleDescriptor shader{};
        shader.nextInChain = &source;
        ComputePipelineDescriptor program{};
        program.label = "GPU pass serialize barrier";
        program.compute.module = c.device.CreateShaderModule(&shader);
        program.compute.entryPoint = "barrier";
        c.serializeBarrierPipe = c.device.CreateComputePipeline(&program);
        if (!c.serializeBarrierPipe)
            return false;
    }
    if (!c.serializeBarrierGroup) {
        BindGroupEntry entry{};
        entry.binding = 0;
        entry.buffer = c.serializeBarrierBuf;
        entry.offset = 0;
        entry.size = 16;
        BindGroupDescriptor bg{};
        bg.label = "GPU pass serialize barrier";
        bg.layout = c.serializeBarrierPipe.GetBindGroupLayout(0);
        bg.entryCount = 1;
        bg.entries = &entry;
        c.serializeBarrierGroup = c.device.CreateBindGroup(&bg);
        if (!c.serializeBarrierGroup)
            return false;
    }
    return true;
}

static bool emitSerializeBarrier(Job &j) {
    auto &c = j.c;
    if (j.render || j.compute)
        return false;
    if (!ensureSerializeBarrier(c))
        return false;
    ComputePassDescriptor desc{};
    desc.label = "GPU pass serialize barrier";
    auto pass = j.commands().BeginComputePass(&desc);
    if (!pass)
        return false;
    pass.SetPipeline(c.serializeBarrierPipe);
    pass.SetBindGroup(0, c.serializeBarrierGroup);
    pass.DispatchWorkgroups(1);
    pass.End();
    return true;
}

void Job::beginTimes() {
    if ((c.info.features & 1) && c.signals->pendingTimes < kInFlight && ensureClock(c)) {
        bounded = markBoundary(*this, true);
    }
}

// Venom chooses which passes to sample. This binding only associates the
// supplied tags with WebGPU timestamp writes and reads back their values.
DRIVER(profile, U part, U flags, U group, U stage, U sample, const uint8_t *label, size_t len) {
    JOB;
    if (j.recording || !(c.info.features & 1))
        return 0;
    if (flags & 2)
        j.frame = true;
    if (!sample)
        return 0;
    if (c.signals->pendingTimes >= kInFlight)
        return 0;
    if (flags & 16) {
        if (j.endMarker != UINT32_MAX) {
            j.stamp.querySet = c.clock;
            j.stamp.endOfPassWriteIndex = std::exchange(j.endMarker, UINT32_MAX);
        }
        return 0;
    }
    if (j.markers.size() >= kPairs)
        return 0;
    if (!ensureClock(c))
        return j.fail("could not allocate timestamp queries");
    if (c.serializePasses && !j.render && !j.compute && j.endMarker == UINT32_MAX) {
        j.serialized = true;
        if (!emitSerializeBarrier(j))
            return j.fail("could not emit pass serialization barrier");
        // On Apple Metal / TBDR & async-compute GPUs, independent encoders in
        // a single command buffer can overlap on hardware unless the prior pass
        // has retired on the queue. Flush and drain the preceding encoder before
        // opening the next timestamped pass for exact isolated per-pass timing.
        if (!j.markers.empty()) {
            const Q seq = j.send();
            if (seq)
                c.check(seq, 5000);
        }
    }
    j.stamp.querySet = c.clock;
    j.stamp.beginningOfPassWriteIndex = U(2 * (j.markers.size() + 1));
    U last = j.stamp.beginningOfPassWriteIndex + 1;
    if (flags & 8)
        j.endMarker = last;
    else
        j.stamp.endOfPassWriteIndex = last;
    j.markers.push_back({part, flags, group, stage, std::string(reinterpret_cast<const char *>(label), len)});
    return 0;
}

Buffer Job::resolveTimes() {
    endMarker = UINT32_MAX;
    if (!std::exchange(frame, false)) {
        markers.clear();
        serialized = false;
        return nullptr;
    }
    ++c.nextFrame;
    if (!encoder || markers.empty()) {
        markers.clear();
        serialized = false;
        return nullptr;
    }
    if (serialized && !render && !compute)
        emitSerializeBarrier(*this);
    if (bounded)
        bounded = markBoundary(*this, false);
    const auto pairs = markers.size() + size_t(bounded);
    const Q copySize = Q(pairs) * 16u;
    const Q poolSize = Q(kPairs + 1u) * 16u;
    if (!c.clockResult) {
        BufferDescriptor desc{};
        desc.usage = BufferUsage::QueryResolve | BufferUsage::CopySrc;
        desc.size = poolSize;
        c.clockResult = c.device.CreateBuffer(&desc);
        if (!c.clockResult) {
            markers.clear();
            return nullptr;
        }
    }
    Buffer staging;
    {
        Lock guard(c.signals->lock);
        if (!c.signals->clockStagingPool.empty()) {
            staging = std::move(c.signals->clockStagingPool.back());
            c.signals->clockStagingPool.pop_back();
        }
    }
    if (!staging) {
        BufferDescriptor desc{};
        desc.usage = BufferUsage::CopyDst | BufferUsage::MapRead;
        desc.size = poolSize;
        staging = c.device.CreateBuffer(&desc);
        if (!staging) {
            markers.clear();
            return nullptr;
        }
    }
    encoder.ResolveQuerySet(c.clock, bounded ? 0 : 2, U(pairs * 2), c.clockResult, 0);
    encoder.CopyBufferToBuffer(c.clockResult, 0, staging, 0, copySize);
    return staging;
}

void Job::mapTimes(const Buffer &data) {
    auto signals = c.signals;
    auto samples = std::move(markers);
    markers.clear();
    const bool frameSerialized = std::exchange(serialized, false);
    auto bytes = (samples.size() + size_t(bounded)) * 16;
    ++signals->pendingTimes;
    data.MapAsync(MapMode::Read, 0, bytes, CallbackMode::AllowProcessEvents,
                  [data, signals, frameNo = c.nextFrame, whole = bounded, frameSerialized,
                   samples = std::move(samples), bytes](MapAsyncStatus status, StringView) {
                      --signals->pendingTimes;
                      if (status != MapAsyncStatus::Success)
                          return;
                      auto ticks = static_cast<const Q *>(data.GetConstMappedRange(0, bytes));
                      if (ticks) {
                          Lock guard(signals->lock);
                          auto &rows = signals->answers[kFrameSamples];
                          rows.ok = true;
                          auto &out = rows.data;
                          if (out.size() > 1024 * 1024)
                              out.clear();
                          const bool boundaryValid = whole && ticks[0] != 0 && ticks[1] > ticks[0] &&
                                                     (ticks[1] - ticks[0]) <= kMaxValidPassNs;
                          const Q rawFrameStart = boundaryValid ? ticks[0] : 0u;
                          const Q rawFrameEnd = boundaryValid ? ticks[1] : 0u;
                          const Q *passTicks = whole ? (ticks + 2) : ticks;
                          // Compute the true [frameStart, frameEnd] envelope across the boundary
                          // markers AND all valid pass intervals BEFORE emitting kFrameSamples
                          // (0xffffff01). On Apple Metal / async-compute GPUs, the closing
                          // markBoundary compute pass can retire ahead of a long graphics/compute
                          // pass; using the full pass union guarantees whole_ms >= max_pass_ms.
                          Q frameStart = boundaryValid ? rawFrameStart : UINT64_MAX;
                          Q frameEnd = boundaryValid ? rawFrameEnd : 0u;
                          U validIntervals = 0;
                          for (size_t i = 0; i < samples.size(); i++) {
                              const Q start = passTicks[2 * i];
                              const Q end = passTicks[2 * i + 1];
                              if (start > 0 && end >= start && (end - start) <= kMaxValidPassNs) {
                                  if (start < frameStart)
                                      frameStart = start;
                                  if (end > frameEnd)
                                      frameEnd = end;
                                  ++validIntervals;
                              }
                          }
                          // A sparse sample of a few passes never stands for the whole frame.
                          const bool valid = whole && (boundaryValid || validIntervals > 0) &&
                                             frameStart != UINT64_MAX && frameEnd >= frameStart;
                          append(out, frameNo);
                          append(out, U(valid));
                          append(out, U(samples.size()));
                          append(out, U(valid ? 16 : 0));
                          if (valid) {
                              append(out, frameStart);
                              append(out, frameEnd);
                          }
                          ticks = passTicks;
                          for (size_t i = 0; i < samples.size(); i++) {
                              const auto &tag = samples[i];
                              auto start = ticks[2 * i], end = ticks[2 * i + 1];
                              append(out, tag.part);
                              append(out, tag.flags);
                              append(out, start);
                              append(out, end);
                              append(out, U(tag.label.size()));
                              out.insert(out.end(), tag.label.begin(), tag.label.end());
                              if ((tag.flags & 4) && tag.stage < 64 && start > 0 && end >= start) {
                                  auto &screen = signals->answers[kStageSamples];
                                  screen.ok = true;
                                  if (screen.data.size() >= 64 * 16)
                                      screen.data.erase(screen.data.begin(), screen.data.begin() + 16);
                                  append(screen.data, tag.group);
                                  append(screen.data, tag.stage);
                                  append(screen.data, frameNo);
                                  append(screen.data, float(double(end - start) * 1e-6));
                              }
                          }
                          if (validIntervals > 0 && frameStart != UINT64_MAX && frameEnd >= frameStart) {
                              auto &intervals = signals->answers[kStageIntervals];
                              intervals.ok = true;
                              auto &ivOut = intervals.data;
                              if (ivOut.size() > 1024 * 1024)
                                  ivOut.clear();
                              const U hdrFlags = (valid ? 1u : 0u) | (frameSerialized ? 2u : 0u);
                              append(ivOut, frameNo);
                              append(ivOut, hdrFlags);
                              append(ivOut, validIntervals);
                              append(ivOut, U(0));
                              append(ivOut, frameStart);
                              append(ivOut, frameEnd);
                              for (size_t i = 0; i < samples.size(); i++) {
                                  const auto &tag = samples[i];
                                  const Q start = ticks[2 * i];
                                  const Q end = ticks[2 * i + 1];
                                  if (start == 0 || end < start || (end - start) > kMaxValidPassNs)
                                      continue;
                                  const Q relStart = start - frameStart;
                                  const Q relEnd = end - frameStart;
                                  const Q duration = end - start;
                                  append(ivOut, tag.part);
                                  append(ivOut, tag.flags);
                                  append(ivOut, tag.group);
                                  append(ivOut, tag.stage);
                                  append(ivOut, relStart);
                                  append(ivOut, relEnd);
                                  append(ivOut, duration);
                                  append(ivOut, U(tag.label.size()));
                                  ivOut.insert(ivOut.end(), tag.label.begin(), tag.label.end());
                              }
                          }
                      }
                      data.Unmap();
                      if (!signals->lost) {
                          Lock guard(signals->lock);
                          if (signals->clockStagingPool.size() < kInFlight)
                              signals->clockStagingPool.push_back(data);
                      }
                  });
}
