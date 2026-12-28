#include "device.hpp"
using namespace pe;
namespace {
constexpr U kFrameSamples = 0xffffff01u;
constexpr U kStageSamples = 0xffffff04u;
constexpr U kPairs = 144;
constexpr U kInFlight = 16;
template <typename T> void append(Bytes &data, T value) {
    auto bytes = reinterpret_cast<const uint8_t *>(&value);
    data.insert(data.end(), bytes, bytes + sizeof(T));
}
} // namespace

extern "C" U pe_wgpu_context_measure_gpu(Q id, U on) {
    auto c = find(id);
    if (!c || !(c->info.features & 1))
        return 0;
    std::lock_guard guard(c->lock);
    c->detailed = on != 0;
    return 1;
}
DRIVER(profile_state, U *frame) {
    JOB;
    if (j.recording || !(c.info.features & 1))
        return 0;
    *frame = c.nextFrame;
    return c.detailed ? 2 : 1;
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
    if (!c.clock) {
        QuerySetDescriptor q{};
        q.count = 2 * kPairs;
        q.type = QueryType::Timestamp;
        c.clock = c.device.CreateQuerySet(&q);
        if (!c.clock)
            return j.fail("could not allocate timestamp queries");
    }
    j.stamp.querySet = c.clock;
    j.stamp.beginningOfPassWriteIndex = 2 * j.markers.size();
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
        return nullptr;
    }
    ++c.nextFrame;
    if (!encoder || markers.empty()) {
        markers.clear();
        return nullptr;
    }
    BufferDescriptor desc{};
    desc.usage = BufferUsage::QueryResolve | BufferUsage::CopySrc;
    desc.size = markers.size() * 16;
    auto result = c.device.CreateBuffer(&desc);
    desc.usage = BufferUsage::CopyDst | BufferUsage::MapRead;
    auto staging = c.device.CreateBuffer(&desc);
    encoder.ResolveQuerySet(c.clock, 0, markers.size() * 2, result, 0);
    encoder.CopyBufferToBuffer(result, 0, staging, 0, desc.size);
    return staging;
}

void Job::mapTimes(const Buffer &data) {
    auto signals = c.signals;
    auto samples = std::move(markers);
    markers.clear();
    auto bytes = samples.size() * 16;
    ++signals->pendingTimes;
    data.MapAsync(MapMode::Read, 0, bytes, CallbackMode::AllowProcessEvents,
                  [data, signals, frameNo = c.nextFrame, samples = std::move(samples),
                   bytes](MapAsyncStatus status, StringView) {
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
                          append(out, frameNo);
                          // Pass writes delimit timed passes, not the entire encoder.
                          append(out, U(0));
                          append(out, U(samples.size()));
                          append(out, U(0));
                          for (size_t i = 0; i < samples.size(); i++) {
                              const auto &tag = samples[i];
                              auto start = ticks[2 * i], end = ticks[2 * i + 1];
                              append(out, tag.part);
                              append(out, tag.flags);
                              append(out, start);
                              append(out, end);
                              append(out, U(tag.label.size()));
                              out.insert(out.end(), tag.label.begin(), tag.label.end());
                              if ((tag.flags & 4) && tag.stage < 64 && end > start) {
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
                      }
                      data.Unmap();
                  });
}
