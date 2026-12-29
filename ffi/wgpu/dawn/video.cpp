#include "device.hpp"
#include <algorithm>
#include <atomic>
#include <cstring>
#include <fstream>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

namespace pe::video_platform {

struct NativeDecoderInfo {
    U width = 0;
    U height = 0;
    U fpsNum = 60;
    U fpsDen = 1;
    Q durationNs = 0;
    U backend = 0; // 1=PEV0, 2=AppleVideoToolbox, 3=WindowsMF, 4=LinuxGStreamer
    bool hwAccelerated = false;
    bool zeroCopyCapable = false;
};

struct NativeFrameResult {
    Q ptsNs = 0;
    U width = 0;
    U height = 0;
    bool eof = false;
    bool zeroCopyUsed = false;
    bool uploaded = false;
};

class NativeDecoder {
  public:
    virtual ~NativeDecoder() = default;
    virtual const NativeDecoderInfo &info() const = 0;
    virtual int seekTime(Q ptsNs) = 0;
    virtual int decodeFrame(Context &c, const Texture &targetTex, Q targetPtsNs,
                            NativeFrameResult &out) = 0;
};

std::unique_ptr<NativeDecoder> openFile(Context &c, const std::string &path, U flags,
                                        std::string &error);
std::unique_ptr<NativeDecoder> openMemory(Context &c, const uint8_t *data, size_t len, U flags,
                                          std::string &error);
int writeTestMp4(const std::string &path, U width, U height, U frameCount, U fps,
                 std::string &error);

} // namespace pe::video_platform

namespace {

using namespace pe;

constexpr U kVideoFlagLoop = 1u;
constexpr U kVideoFlagHwActive = 2u;
constexpr U kVideoFlagZeroCopy = 4u;
constexpr U kVideoFlagEof = 8u;

constexpr U kBackendPev0 = 1u;

constexpr U kPev0Magic = 0x30564550u; // "PEV0" little-endian
constexpr U kPev0MaxDim = 4096u;
constexpr U kPev0MaxFrames = 65536u;

struct PeWgpuVideoInfo {
    U width;
    U height;
    U fpsNum;
    U fpsDen;
    Q durationNs;
    Q currentPtsNs;
    U backend;        // 1=PEV0, 2=AppleVideoToolbox, 3=WindowsMF, 4=LinuxGStreamer
    U flags;          // bit0=loop, bit1=hw_active, bit2=zero_copy, bit3=eof
    U framesDecoded;
    U zeroCopyFrames;
    U targetTexId;
    U pixelFormat;    // 4=RGBA8Unorm, 6=BGRA8Unorm, etc.
    Q reserved;
};
static_assert(sizeof(PeWgpuVideoInfo) == 64);

inline U readLe32(const uint8_t *p) {
    return U(p[0]) | (U(p[1]) << 8u) | (U(p[2]) << 16u) | (U(p[3]) << 24u);
}

inline Q readLe64(const uint8_t *p) {
    return Q(readLe32(p)) | (Q(readLe32(p + 4)) << 32u);
}

U formatCodeOf(TextureFormat fmt) {
    switch (fmt) {
    case TextureFormat::RGBA8Unorm:
        return 4u;
    case TextureFormat::RGBA8UnormSrgb:
        return 5u;
    case TextureFormat::BGRA8Unorm:
        return 6u;
    case TextureFormat::BGRA8UnormSrgb:
        return 7u;
    case TextureFormat::RGBA16Float:
        return 8u;
    default:
        return 0u;
    }
}

// ---------------------------------------------------------------------------
// PEV0: Zero-dependency deterministic uncompressed / solid / RLE test container
// Format:
//   Header (24 B):
//     [0..4]   "PEV0"
//     [4..8]   width (u32)
//     [8..12]  height (u32)
//     [12..16] fps_num (u32)
//     [16..20] fps_den (u32)
//     [20..24] frame_count (u32)
//   Per frame:
//     [0]      encoding (0=raw RGBA8, 1=solid RGBA8 [4B], 2=RLE RGBA8 [u32 runs, (u32 count, rgba[4])*])
//     [1..9]   pts_ns (u64)
//     [9..13]  payload_bytes (u32)
//     [13..]   payload
// ---------------------------------------------------------------------------
class Pev0Decoder final : public pe::video_platform::NativeDecoder {
    struct FrameSlice {
        uint8_t encoding = 0;
        Q ptsNs = 0;
        size_t offset = 0;
        U payloadBytes = 0;
    };

    pe::video_platform::NativeDecoderInfo info_{};
    Bytes blob_;
    std::vector<FrameSlice> frames_;
    Bytes rgbaScratch_;
    Bytes uploadScratch_;
    size_t lastUploadedIndex_ = SIZE_MAX;

    static Q computeDefaultPts(size_t index, U fpsNum, U fpsDen) {
        if (!fpsNum)
            return 0;
        const Q num = Q(index) * 1000000000ull;
        return (num / Q(fpsNum)) * Q(fpsDen) + ((num % Q(fpsNum)) * Q(fpsDen)) / Q(fpsNum);
    }

    bool decodeIntoRgba(size_t idx) {
        if (idx >= frames_.size())
            return false;
        const FrameSlice &f = frames_[idx];
        const size_t pixelCount = size_t(info_.width) * size_t(info_.height);
        const size_t expectedBytes = pixelCount * 4u;
        rgbaScratch_.resize(expectedBytes);
        const uint8_t *src = blob_.data() + f.offset;

        if (f.encoding == 0u) {
            if (f.payloadBytes < expectedBytes)
                return false;
            std::memcpy(rgbaScratch_.data(), src, expectedBytes);
            return true;
        }
        if (f.encoding == 1u) {
            if (f.payloadBytes < 4u)
                return false;
            const uint8_t r = src[0], g = src[1], b = src[2], a = src[3];
            uint8_t *dst = rgbaScratch_.data();
            for (size_t i = 0; i < pixelCount; ++i) {
                dst[i * 4u + 0u] = r;
                dst[i * 4u + 1u] = g;
                dst[i * 4u + 2u] = b;
                dst[i * 4u + 3u] = a;
            }
            return true;
        }
        if (f.encoding == 2u) {
            if (f.payloadBytes < 4u)
                return false;
            const U runCount = readLe32(src);
            if (4u + size_t(runCount) * 8u > size_t(f.payloadBytes))
                return false;
            size_t outPx = 0;
            uint8_t *dst = rgbaScratch_.data();
            for (U r = 0; r < runCount && outPx < pixelCount; ++r) {
                const uint8_t *rec = src + 4u + size_t(r) * 8u;
                const U cnt = readLe32(rec);
                const uint8_t cr = rec[4], cg = rec[5], cb = rec[6], ca = rec[7];
                const size_t take = std::min<size_t>(cnt, pixelCount - outPx);
                for (size_t k = 0; k < take; ++k) {
                    const size_t off = (outPx + k) * 4u;
                    dst[off + 0u] = cr;
                    dst[off + 1u] = cg;
                    dst[off + 2u] = cb;
                    dst[off + 3u] = ca;
                }
                outPx += take;
            }
            while (outPx < pixelCount) {
                const size_t off = outPx * 4u;
                dst[off + 0u] = 0;
                dst[off + 1u] = 0;
                dst[off + 2u] = 0;
                dst[off + 3u] = 255;
                ++outPx;
            }
            return true;
        }
        return false;
    }

  public:
    static bool hasMagic(const uint8_t *data, size_t len) {
        return data && len >= 24u && readLe32(data) == kPev0Magic;
    }

    static std::unique_ptr<Pev0Decoder> parse(const uint8_t *data, size_t len, std::string &error) {
        if (!hasMagic(data, len)) {
            error = "not a PEV0 container";
            return nullptr;
        }
        const U w = readLe32(data + 4);
        const U h = readLe32(data + 8);
        const U fpsNum = readLe32(data + 12);
        const U fpsDen = readLe32(data + 16);
        const U frameCount = readLe32(data + 20);
        if (!w || !h || w > kPev0MaxDim || h > kPev0MaxDim || !fpsNum || !fpsDen || !frameCount ||
            frameCount > kPev0MaxFrames) {
            error = "invalid PEV0 header dimensions or frame rate";
            return nullptr;
        }

        auto dec = std::make_unique<Pev0Decoder>();
        dec->blob_.assign(data, data + len);
        dec->frames_.reserve(frameCount);

        size_t pos = 24u;
        for (U i = 0; i < frameCount; ++i) {
            if (pos + 13u > len) {
                error = "truncated PEV0 frame header";
                return nullptr;
            }
            FrameSlice fs{};
            fs.encoding = data[pos];
            fs.ptsNs = readLe64(data + pos + 1u);
            fs.payloadBytes = readLe32(data + pos + 9u);
            pos += 13u;
            if (pos + size_t(fs.payloadBytes) > len) {
                error = "truncated PEV0 frame payload";
                return nullptr;
            }
            fs.offset = pos;
            pos += size_t(fs.payloadBytes);
            if (i > 0 && fs.ptsNs == 0)
                fs.ptsNs = computeDefaultPts(i, fpsNum, fpsDen);
            dec->frames_.push_back(fs);
        }

        dec->info_.width = w;
        dec->info_.height = h;
        dec->info_.fpsNum = fpsNum;
        dec->info_.fpsDen = fpsDen;
        const Q frameDur = computeDefaultPts(1, fpsNum, fpsDen);
        dec->info_.durationNs = dec->frames_.back().ptsNs + frameDur;
        dec->info_.backend = kBackendPev0;
        dec->info_.hwAccelerated = false;
        dec->info_.zeroCopyCapable = false;
        return dec;
    }

    const pe::video_platform::NativeDecoderInfo &info() const override { return info_; }

    int seekTime(Q) override {
        lastUploadedIndex_ = SIZE_MAX;
        return 0;
    }

    int decodeFrame(Context &c, const Texture &targetTex, Q targetPtsNs,
                    pe::video_platform::NativeFrameResult &out) override {
        if (frames_.empty() || !targetTex)
            return -2;
        // Binary search for the latest frame with ptsNs <= targetPtsNs (deterministic tick sync).
        size_t chosen = 0;
        size_t lo = 0;
        size_t hi = frames_.size();
        while (lo + 1u < hi) {
            const size_t mid = lo + (hi - lo) / 2u;
            if (frames_[mid].ptsNs <= targetPtsNs)
                lo = mid;
            else
                hi = mid;
        }
        chosen = lo;

        const bool atEnd = (targetPtsNs >= info_.durationNs) ||
                           (chosen + 1u == frames_.size() && targetPtsNs >= frames_.back().ptsNs);
        out.ptsNs = frames_[chosen].ptsNs;
        out.width = info_.width;
        out.height = info_.height;
        out.eof = atEnd;
        out.zeroCopyUsed = false;

        if (chosen == lastUploadedIndex_) {
            out.uploaded = false;
            return 0;
        }
        if (!decodeIntoRgba(chosen))
            return -3;

        const TextureFormat dstFmt = targetTex.GetFormat();
        const bool isBgra =
            (dstFmt == TextureFormat::BGRA8Unorm || dstFmt == TextureFormat::BGRA8UnormSrgb);
        const bool isRgba =
            (dstFmt == TextureFormat::RGBA8Unorm || dstFmt == TextureFormat::RGBA8UnormSrgb);
        if (!isBgra && !isRgba)
            return -4;

        const U copyW = std::min(info_.width, targetTex.GetWidth());
        const U copyH = std::min(info_.height, targetTex.GetHeight());
        const uint8_t *uploadPtr = rgbaScratch_.data();
        const U srcRowBytes = info_.width * 4u;

        if (isBgra) {
            uploadScratch_.resize(rgbaScratch_.size());
            const size_t px = size_t(info_.width) * size_t(info_.height);
            for (size_t i = 0; i < px; ++i) {
                uploadScratch_[i * 4u + 0u] = rgbaScratch_[i * 4u + 2u];
                uploadScratch_[i * 4u + 1u] = rgbaScratch_[i * 4u + 1u];
                uploadScratch_[i * 4u + 2u] = rgbaScratch_[i * 4u + 0u];
                uploadScratch_[i * 4u + 3u] = rgbaScratch_[i * 4u + 3u];
            }
            uploadPtr = uploadScratch_.data();
        }

        TexelCopyTextureInfo dst{};
        dst.texture = targetTex;
        dst.mipLevel = 0;
        dst.origin = {0, 0, 0};
        dst.aspect = TextureAspect::All;

        TexelCopyBufferLayout layout{};
        layout.offset = 0;
        layout.bytesPerRow = srcRowBytes;
        layout.rowsPerImage = info_.height;

        Extent3D ext{copyW, copyH, 1};
        c.queue.WriteTexture(&dst, uploadPtr, size_t(srcRowBytes) * size_t(copyH), &layout, &ext);
        lastUploadedIndex_ = chosen;
        out.uploaded = true;
        return 0;
    }
};

struct VideoHandle {
    Q id = 0;
    Q ctxId = 0;
    U targetTexId = 0;
    U flags = 0;
    Q currentPtsNs = 0;
    U framesDecoded = 0;
    U zeroCopyFrames = 0;
    bool eof = false;
    std::mutex lock;
    std::unique_ptr<pe::video_platform::NativeDecoder> decoder;
};

std::mutex &videoTableLock() {
    static std::mutex m;
    return m;
}

std::unordered_map<Q, std::shared_ptr<VideoHandle>> &videoTable() {
    static std::unordered_map<Q, std::shared_ptr<VideoHandle>> t;
    return t;
}

std::atomic<Q> &nextVideoId() {
    static std::atomic<Q> id{1};
    return id;
}

std::shared_ptr<VideoHandle> findVideo(Q videoId) {
    Lock g(videoTableLock());
    auto it = videoTable().find(videoId);
    return it != videoTable().end() ? it->second : nullptr;
}

Q registerVideo(Q ctxId, U targetTexId, U flags,
                std::unique_ptr<pe::video_platform::NativeDecoder> decoder) {
    auto vh = std::make_shared<VideoHandle>();
    vh->id = nextVideoId().fetch_add(1u, std::memory_order_relaxed);
    vh->ctxId = ctxId;
    vh->targetTexId = targetTexId;
    vh->flags = flags & kVideoFlagLoop;
    vh->decoder = std::move(decoder);
    Lock g(videoTableLock());
    videoTable().emplace(vh->id, vh);
    return vh->id;
}

bool readFileBytes(const std::string &path, Bytes &out, size_t maxBytes) {
    std::ifstream in(path, std::ios::binary | std::ios::ate);
    if (!in)
        return false;
    const auto sz = in.tellg();
    if (sz <= 0 || size_t(sz) > maxBytes)
        return false;
    out.resize(size_t(sz));
    in.seekg(0, std::ios::beg);
    in.read(reinterpret_cast<char *>(out.data()), sz);
    return bool(in);
}

bool fileStartsWithPev0(const std::string &path) {
    std::ifstream in(path, std::ios::binary);
    if (!in)
        return false;
    uint8_t magic[4]{};
    in.read(reinterpret_cast<char *>(magic), 4);
    return bool(in) && readLe32(magic) == kPev0Magic;
}

} // namespace

extern "C" {

PE_WGPU_EXPORT pe::Q pe_wgpu_video_open(pe::Q ctxId, const uint8_t *pathUtf8, size_t pathLen,
                                        pe::U targetTexId, pe::U flags) {
    auto c = pe::find(ctxId);
    if (!c || !pathUtf8 || !pathLen || !targetTexId)
        return 0;
    const std::string path(reinterpret_cast<const char *>(pathUtf8), pathLen);
    std::string err;
    std::unique_ptr<pe::video_platform::NativeDecoder> dec;

    if (fileStartsWithPev0(path)) {
        Bytes bytes;
        if (!readFileBytes(path, bytes, 256u * 1024u * 1024u)) {
            c->signals->fail("video_open: failed to read PEV0 clip");
            return 0;
        }
        dec = Pev0Decoder::parse(bytes.data(), bytes.size(), err);
    } else {
        std::lock_guard guard(c->lock);
        dec = pe::video_platform::openFile(*c, path, flags, err);
    }
    if (!dec) {
        c->signals->fail(err.empty() ? "video_open: unsupported or missing video source" : err);
        return 0;
    }
    return registerVideo(ctxId, targetTexId, flags, std::move(dec));
}

PE_WGPU_EXPORT pe::Q pe_wgpu_video_open_mem(pe::Q ctxId, const uint8_t *dataPtr, size_t dataLen,
                                            pe::U targetTexId, pe::U flags) {
    auto c = pe::find(ctxId);
    if (!c || !dataPtr || !dataLen || !targetTexId)
        return 0;
    std::string err;
    std::unique_ptr<pe::video_platform::NativeDecoder> dec;

    if (Pev0Decoder::hasMagic(dataPtr, dataLen)) {
        dec = Pev0Decoder::parse(dataPtr, dataLen, err);
    } else {
        std::lock_guard guard(c->lock);
        dec = pe::video_platform::openMemory(*c, dataPtr, dataLen, flags, err);
    }
    if (!dec) {
        c->signals->fail(err.empty() ? "video_open_mem: failed to open video buffer" : err);
        return 0;
    }
    return registerVideo(ctxId, targetTexId, flags, std::move(dec));
}

PE_WGPU_EXPORT int pe_wgpu_video_seek_time(pe::Q videoId, pe::Q ptsNs) {
    auto vh = findVideo(videoId);
    if (!vh || !vh->decoder)
        return -1;
    Lock g(vh->lock);
    const int rc = vh->decoder->seekTime(ptsNs);
    if (rc == 0) {
        vh->currentPtsNs = ptsNs;
        vh->eof = false;
    }
    return rc;
}

PE_WGPU_EXPORT int pe_wgpu_video_decode_frame(pe::Q videoId, pe::Q targetPtsNs, pe::Q *outPtsNs,
                                              pe::U *outWidth, pe::U *outHeight, pe::U *outEof) {
    auto vh = findVideo(videoId);
    if (!vh || !vh->decoder)
        return -1;
    auto c = pe::find(vh->ctxId);
    if (!c)
        return -2;

    Lock vg(vh->lock);
    std::lock_guard cg(c->lock);
    const Texture *texPtr = nullptr;
    if (const auto *slot = c->findSlot(vh->targetTexId))
        texPtr = std::get_if<Texture>(slot);
    if (!texPtr || !(*texPtr)) {
        c->signals->fail("video_decode_frame: target texture is missing or released");
        return -2;
    }

    Q effectivePts = targetPtsNs;
    const auto &dinfo = vh->decoder->info();
    if ((vh->flags & kVideoFlagLoop) != 0u && dinfo.durationNs > 0) {
        effectivePts = targetPtsNs % dinfo.durationNs;
    }

    pe::video_platform::NativeFrameResult res{};
    const int rc = vh->decoder->decodeFrame(*c, *texPtr, effectivePts, res);
    if (rc != 0)
        return rc;

    vh->currentPtsNs = res.ptsNs;
    vh->eof = res.eof && ((vh->flags & kVideoFlagLoop) == 0u);
    if (res.uploaded) {
        ++vh->framesDecoded;
        if (res.zeroCopyUsed)
            ++vh->zeroCopyFrames;
    }
    if (outPtsNs)
        *outPtsNs = res.ptsNs;
    if (outWidth)
        *outWidth = res.width;
    if (outHeight)
        *outHeight = res.height;
    if (outEof)
        *outEof = vh->eof ? 1u : 0u;
    return 0;
}

PE_WGPU_EXPORT int pe_wgpu_video_decode_tick(pe::Q videoId, pe::U tick, pe::U tickRateHz,
                                             pe::Q *outPtsNs, pe::U *outWidth, pe::U *outHeight,
                                             pe::U *outEof) {
    const Q rate = tickRateHz ? Q(tickRateHz) : 60ull;
    const Q ptsNs = (Q(tick) * 1000000000ull) / rate;
    return pe_wgpu_video_decode_frame(videoId, ptsNs, outPtsNs, outWidth, outHeight, outEof);
}

PE_WGPU_EXPORT int pe_wgpu_video_info(pe::Q videoId, PeWgpuVideoInfo *outInfo) {
    if (!outInfo)
        return -1;
    auto vh = findVideo(videoId);
    if (!vh || !vh->decoder)
        return -1;
    Lock vg(vh->lock);
    const auto &dinfo = vh->decoder->info();
    U pixelFmt = 0;
    if (auto c = pe::find(vh->ctxId)) {
        std::lock_guard cg(c->lock);
        if (const auto *slot = c->findSlot(vh->targetTexId)) {
            if (const auto *texPtr = std::get_if<Texture>(slot); texPtr && *texPtr)
                pixelFmt = formatCodeOf(texPtr->GetFormat());
        }
    }
    U f = vh->flags & kVideoFlagLoop;
    if (dinfo.hwAccelerated)
        f |= kVideoFlagHwActive;
    if (dinfo.zeroCopyCapable)
        f |= kVideoFlagZeroCopy;
    if (vh->eof)
        f |= kVideoFlagEof;

    *outInfo = {};
    outInfo->width = dinfo.width;
    outInfo->height = dinfo.height;
    outInfo->fpsNum = dinfo.fpsNum;
    outInfo->fpsDen = dinfo.fpsDen;
    outInfo->durationNs = dinfo.durationNs;
    outInfo->currentPtsNs = vh->currentPtsNs;
    outInfo->backend = dinfo.backend;
    outInfo->flags = f;
    outInfo->framesDecoded = vh->framesDecoded;
    outInfo->zeroCopyFrames = vh->zeroCopyFrames;
    outInfo->targetTexId = vh->targetTexId;
    outInfo->pixelFormat = pixelFmt;
    outInfo->reserved = 0;
    return 0;
}

PE_WGPU_EXPORT int pe_wgpu_video_close(pe::Q videoId) {
    std::shared_ptr<VideoHandle> vh;
    {
        Lock g(videoTableLock());
        auto it = videoTable().find(videoId);
        if (it == videoTable().end())
            return -1;
        vh = std::move(it->second);
        videoTable().erase(it);
    }
    if (vh) {
        Lock vg(vh->lock);
        vh->decoder.reset();
    }
    return 0;
}

PE_WGPU_EXPORT int pe_wgpu_video_write_test_mp4(const uint8_t *pathUtf8, size_t pathLen, pe::U width,
                                                pe::U height, pe::U frameCount, pe::U fps) {
    if (!pathUtf8 || !pathLen || !width || !height || !frameCount || !fps)
        return -1;
    const std::string path(reinterpret_cast<const char *>(pathUtf8), pathLen);
    std::string err;
    return pe::video_platform::writeTestMp4(path, width, height, frameCount, fps, err);
}

} // extern "C"
