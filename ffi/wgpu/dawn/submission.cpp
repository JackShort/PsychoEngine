#include "device.hpp"
#include <thread>
using namespace pe;
thread_local std::unique_ptr<Job> pe::current;
thread_local Q pe::ticket = 0;
namespace {
std::atomic<Q> allocate{1};
bool pull(Context &c, const Read &read) {
    auto signals = c.signals;
    auto done = std::make_shared<std::atomic<bool>>(false);
    {
        Lock guard(signals->lock);
        signals->answers.erase(read.request);
    }
    const auto mapped = read.src.MapAsync(
        MapMode::Read, read.offset, read.size, CallbackMode::AllowProcessEvents,
        [read, signals, done](MapAsyncStatus status, StringView msg) {
            Response response{};
            if (status == MapAsyncStatus::Success) {
                auto p =
                    static_cast<uint8_t const *>(read.src.GetConstMappedRange(read.offset, read.size));
                if (p) {
                    response.data.assign(p, p + read.size);
                    response.ok = true;
                }
                read.src.Unmap();
            } else
                signals->fail("buffer readback: " + string(msg));
            Lock guard(signals->lock);
            signals->answers.insert_or_assign(read.request, std::move(response));
            *done = true;
        });
    if (read.later)
        return true;
    auto limit = std::chrono::steady_clock::now() + 60s;
    for (;;) {
        const auto now = std::chrono::steady_clock::now();
        if (*done || signals->lost || now >= limit)
            break;
        c.instance.ProcessEvents();
        if (!*done)
            c.rest(&mapped, limit - now);
    }
    Lock guard(signals->lock);
    auto it = signals->answers.find(read.request);
    return it != signals->answers.end() && it->second.ok;
}
U pixelBytes(TextureFormat f) {
    using T = TextureFormat;
    switch (f) {
    case T::RGBA32Float:
    case T::RGBA32Uint:
    case T::RGBA32Sint:
        return 16;
    case T::RGBA16Float:
    case T::RGBA16Uint:
    case T::RGBA16Sint:
    case T::RG32Float:
    case T::RG32Uint:
        return 8;
    case T::R16Float:
    case T::R16Uint:
    case T::RG8Unorm:
    case T::RG8Uint:
    case T::RG8Snorm:
        return 2;
    case T::R8Unorm:
    case T::R8Uint:
    case T::R8Snorm:
        return 1;
    default:
        return 4;
    }
}
int pixels(Context &c, uint8_t *out, Q cap) {
    auto w = c.width, h = c.height;
    Q row = Q(w) * pixelBytes(c.format), padded = (row + 255) & ~Q(255);
    if (!c.image || !w || !h)
        return -1;
    if (!out || cap < row * h)
        return -3;
    U stripe = U(std::min<Q>(h, c.limits.maxBufferSize / padded));
    if (!stripe)
        return -2;
    BufferDescriptor d{};
    d.label = "Screen readback";
    d.size = padded * stripe;
    d.usage = BufferUsage::CopyDst | BufferUsage::MapRead;
    auto buffer = c.device.CreateBuffer(&d);
    if (!buffer)
        return -4;
    for (U y = 0; y < h; y += stripe) {
        auto rows = std::min(stripe, h - y);
        auto encoder = c.device.CreateCommandEncoder();
        TexelCopyTextureInfo src{};
        src.texture = c.image;
        src.origin = {0, y, 0};
        TexelCopyBufferInfo dst{};
        dst.buffer = buffer;
        dst.layout.bytesPerRow = U(padded);
        dst.layout.rowsPerImage = rows;
        Extent3D extent{w, rows, 1};
        encoder.CopyTextureToBuffer(&src, &dst, &extent);
        auto commands = encoder.Finish();
        if (!commands)
            return -5;
        c.queue.Submit(1, &commands);
        bool ok = false;
        auto f = buffer.MapAsync(
            MapMode::Read, 0, padded * rows, CallbackMode::WaitAnyOnly,
            [&](MapAsyncStatus status, StringView) { ok = status == MapAsyncStatus::Success; });
        c.waitFuture(f);
        if (!ok)
            return -6;
        auto data = static_cast<const uint8_t *>(buffer.GetConstMappedRange(0, padded * rows));
        if (!data)
            return -6;
        for (U i = 0; i < rows; i++)
            std::memcpy(out + row * (y + i), data + padded * i, row);
        buffer.Unmap();
    }
    return 0;
}
} // namespace
void Job::finish() {
    if (render || compute) {
        fail("unterminated pass");
        end();
    }
    if (encoder) {
        batch.push_back(encoder.Finish());
        encoder = nullptr;
    }
}
Q Job::send() {
    finish();
    if (batch.empty())
        return 0;
    auto signals = c.signals;
    auto start = std::chrono::steady_clock::now();
    c.queue.Submit(batch.size(), batch.data());
    c.handoff.submit += nanos(start);
    advance();
    batch.clear();
    Q seq = ++signals->sent;
    c.handoff.submitted = seq;
    while (!c.works.empty() && c.works.front().first <= signals->done)
        c.works.pop_front();
    const auto work = c.queue.OnSubmittedWorkDone(
        CallbackMode::AllowProcessEvents, [signals, seq](QueueWorkDoneStatus status, StringView msg) {
            if (status != QueueWorkDoneStatus::Success)
                signals->fail("queue completion: " + string(msg));
            signals->finish(seq);
        });
    c.works.emplace_back(seq, work);
    return seq;
}
extern "C" PE_WGPU_EXPORT int pe_wgpu_dawn_pending_window(Q handle) {
    JOB;
    if (j.render || j.compute)
        return -1;
    return c.pending ? 1 : 0;
}
extern "C" PE_WGPU_EXPORT int pe_wgpu_dawn_submit_scene(Q handle) {
    JOB;
    auto submitted = j.send();
    c.handoff.scene = c.handoff.submitted;
    return submitted ? 1 : 0;
}
extern "C" PE_WGPU_EXPORT int pe_wgpu_dawn_acquire(Q handle) {
    JOB;
    auto start = std::chrono::steady_clock::now();
    c.pending = false;
    c.handoff.late = 1;
    c.windowStatus = c.acquire();
    c.handoff.lateAcquire = nanos(start);
    return c.windowStatus;
}
extern "C" PE_WGPU_EXPORT int pe_wgpu_dawn_drop_timestamps(Q handle) {
    JOB;
    j.frame = false;
    j.bounded = false;
    j.markers.clear();
    j.endMarker = UINT32_MAX;
    j.stamp = {};
    return 0;
}
int Job::submit(bool present, U *completed, U *displayed) {
    auto stamps = resolveTimes();
    auto submitted = send();
    auto signals = c.signals;
    if (submitted && stamps)
        mapTimes(stamps);
    bounded = false;
    for (auto &read : reads) {
        if (!pull(c, read))
            fail("map request failed");
        else if (!read.later)
            ++*completed;
    }
    reads.clear();
    if (present && !std::exchange(c.deferPresent, false) && c.surface && c.window) {
        if (std::exchange(c.capture, false)) {
            Response response{false, Bytes(Q(c.width) * c.height * pixelBytes(c.format))};
            response.ok = pixels(c, response.data.data(), response.data.size()) == 0;
            if (c.format == TextureFormat::BGRA8Unorm || c.format == TextureFormat::BGRA8UnormSrgb)
                for (size_t i = 0; i + 3 < response.data.size(); i += 4)
                    std::swap(response.data[i], response.data[i + 2]);
            Lock guard(signals->lock);
            signals->answers.insert_or_assign(0xffffff03u, std::move(response));
        }
        auto start = std::chrono::steady_clock::now();
        auto shown = c.surface.Present();
        c.handoff.present += nanos(start);
        if (shown != Status::Success)
            c.windowStatus = 3;
        c.window = nullptr;
        c.image = nullptr;
        if (shown == Status::Success)
            ++*displayed;
    }
    c.instance.ProcessEvents();
    flushed = true;
    return submitted ? 1 : 0;
}
extern "C" PE_WGPU_EXPORT Q pe_wgpu_dawn_begin(Q id, U recording) {
    auto c = find(id);
    if (current || !c || c->signals->lost)
        return 0;
    current = std::make_unique<Job>(std::move(c), recording != 0);
    ticket = allocate.fetch_add(1);
    advance();
    return ticket;
}
extern "C" PE_WGPU_EXPORT Q pe_wgpu_dawn_finish(Q token, U valid, U *errors) {
    auto j = active(token);
    if (!j)
        return 0;
    auto &c = j->c;
    Q result = 0;
    if (valid && j->recording) {
        j->finish();
        if (j->batch.size() == 1) {
            result = c.nextList++;
            c.lists.emplace(result, std::move(j->batch.front()));
        }
    }
    // Invalid streams can unwind before Venom's normal batch completion.
    const bool hadPending = !j->pending.empty();
    j->waitAll();
    if (!valid)
        j->fail("invalid WebGPU command stream");
    if (!j->flushed || !valid || hadPending)
        c.instance.ProcessEvents();
    *errors = c.signals->validation;
    current.reset();
    ticket = 0;
    return result;
}
DRIVER(read, U request, U id, U offset, U size, U later) {
    JOB;
    auto b = c.get<Buffer>(id);
    if (!b)
        return 1;
    if (Q(offset) + size > b.GetSize())
        return j.fail("out-of-bounds mapping");
    j.reads.push_back({request, std::move(b), offset, size, later != 0});
    return 0;
}
DRIVER(append, Q list) {
    JOB;
    j.finish();
    auto node = c.lists.extract(list);
    if (node.empty())
        return j.fail("unknown command list");
    j.batch.push_back(std::move(node.mapped()));
    return 0;
}
DRIVER(submit, U present, U *completed, U *displayed) {
    JOB;
    return j.submit(present != 0, completed, displayed);
}
extern "C" PE_WGPU_EXPORT int64_t pe_wgpu_take_readback(Q id, U request, uint8_t *out, size_t cap) {
    auto c = find(id);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    c->instance.ProcessEvents();
    auto &s = *c->signals;
    Lock answer(s.lock);
    auto i = s.answers.find(request);
    if (i == s.answers.end())
        return -3;
    if (!i->second.ok) {
        s.answers.erase(i);
        return -4;
    }
    auto size = i->second.data.size();
    if (!out || !cap)
        return static_cast<int64_t>(size);
    if (cap < size)
        return -2;
    std::memcpy(out, i->second.data.data(), size);
    s.answers.erase(i);
    return static_cast<int64_t>(size);
}
extern "C" PE_WGPU_EXPORT int pe_wgpu_read_headless_pixels(Q id, uint8_t *out, size_t cap, U *width,
                                                          U *height) {
    auto c = find(id);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    *width = c->width;
    *height = c->height;
    return pixels(*c, out, cap);
}
