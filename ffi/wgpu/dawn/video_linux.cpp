#include "device.hpp"
#include <algorithm>
#include <atomic>
#include <cerrno>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <fstream>
#include <memory>
#include <mutex>
#include <string>
#include <unistd.h>

namespace pe::video_platform {

struct NativeDecoderInfo {
    U width = 0;
    U height = 0;
    U fpsNum = 60;
    U fpsDen = 1;
    Q durationNs = 0;
    U backend = 0; // 4=LinuxFFmpeg/VAAPI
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

namespace {

using namespace pe;

constexpr U kBackendLinuxFfmpeg = 4u;
constexpr Q kPtsMatchEpsilonNs = 1500000ull;

// Stable FFmpeg C ABI constants (zero compile-time FFmpeg headers required).
constexpr int kAvMediaTypeVideo = 0;
constexpr int kAvPixFmtRgba = 26;
constexpr int kAvPixFmtBgra = 28;
constexpr int kAvPixFmtVaapi = 44;
constexpr int kAvHwDeviceTypeVaapi = 3;
constexpr int kSwsBilinear = 2;
constexpr int kAvSeekFlagBackward = 1;
constexpr int64_t kAvNoPtsValue = INT64_C(0x8000000000000000);
constexpr int64_t kAvTimeBase = 1000000;
constexpr int kAvErrorEagain = -EAGAIN;

struct AvRational {
    int num = 0;
    int den = 1;
};

// Leading ABI-stable fields shared identically across FFmpeg 6/7/8 (libavformat 60..63, libavutil 58..61).
struct AvStreamLead {
    const void *avClass;
    int index;
    int id;
    void *codecpar;
    void *privData;
    AvRational timeBase;
    int64_t startTime;
    int64_t duration;
    int64_t nbFrames;
    int disposition;
    int discard;
    AvRational sampleAspectRatio;
    void *metadata;
    AvRational avgFrameRate;
};

struct AvFormatContextLead {
    const void *avClass;
    const void *iformat;
    const void *oformat;
    void *privData;
    void *pb;
    int ctxFlags;
    unsigned int nbStreams;
    AvStreamLead **streams;
};

struct AvPacketLead {
    void *buf;
    int64_t pts;
    int64_t dts;
    uint8_t *data;
    int size;
    int streamIndex;
};

struct AvFrameLead {
    uint8_t *data[8];
    int linesize[8];
    uint8_t **extendedData;
    int width;
    int height;
    int nbSamples;
    int format;
    // Offset 120..135 holds pict_type + sample_aspect_ratio (+ optional key_frame in lavu 59);
    // `int64_t pts` is aligned at exact byte offset 136 across lavu 58/59/60/61.
};

struct AvOptionLead {
    const char *name;
    const char *help;
    int offset;
};

inline int64_t readAvFramePts(const void *frame) {
    int64_t pts = kAvNoPtsValue;
    if (frame)
        std::memcpy(&pts, static_cast<const uint8_t *>(frame) + 136u, sizeof(pts));
    return pts;
}

inline Q rescaleToNs(int64_t ts, AvRational tb) {
    if (ts == kAvNoPtsValue || ts <= 0 || tb.num <= 0 || tb.den <= 0)
        return 0ull;
    const double sec = (double(ts) * double(tb.num)) / double(tb.den);
    return sec > 0.0 ? static_cast<Q>(sec * 1e9) : 0ull;
}

inline int64_t rescaleFromNs(Q ns, AvRational tb) {
    if (tb.num <= 0 || tb.den <= 0)
        return 0;
    const double sec = double(ns) * 1e-9;
    return static_cast<int64_t>((sec * double(tb.den)) / double(tb.num));
}

void *openFirstSo(std::initializer_list<const char *> names) {
    for (const char *n : names) {
        if (void *h = ::dlopen(n, RTLD_LAZY | RTLD_LOCAL))
            return h;
    }
    return nullptr;
}

struct LinuxFfmpegApi {
    void *hAvFormat = nullptr;
    void *hAvCodec = nullptr;
    void *hAvUtil = nullptr;
    void *hSwScale = nullptr;
    bool hasVaapi = false;
    bool ready = false;
    unsigned avFormatMajor = 0u;
    unsigned avCodecMajor = 0u;
    unsigned avUtilMajor = 0u;

    unsigned (*avformat_version)() = nullptr;
    int (*avformat_open_input)(void **ps, const char *url, const void *fmt, void **options) = nullptr;
    void (*avformat_close_input)(void **s) = nullptr;
    int (*avformat_find_stream_info)(void *ic, void **options) = nullptr;
    int (*av_find_best_stream)(void *ic, int type, int wanted, int related, const void **decoderRet,
                               int flags) = nullptr;
    int (*av_read_frame)(void *s, void *pkt) = nullptr;
    int (*av_seek_frame)(void *s, int streamIndex, int64_t timestamp, int flags) = nullptr;
    AvRational (*av_guess_frame_rate)(void *ctx, void *stream, void *frame) = nullptr;

    unsigned (*avcodec_version)() = nullptr;
    void *(*avcodec_alloc_context3)(const void *codec) = nullptr;
    void (*avcodec_free_context)(void **avctx) = nullptr;
    int (*avcodec_parameters_to_context)(void *codec, const void *par) = nullptr;
    int (*avcodec_open2)(void *avctx, const void *codec, void **options) = nullptr;
    int (*avcodec_send_packet)(void *avctx, const void *avpkt) = nullptr;
    int (*avcodec_receive_frame)(void *avctx, void *frame) = nullptr;
    void (*avcodec_flush_buffers)(void *avctx) = nullptr;
    void *(*av_packet_alloc)() = nullptr;
    void (*av_packet_free)(void **pkt) = nullptr;
    void (*av_packet_unref)(void *pkt) = nullptr;

    unsigned (*avutil_version)() = nullptr;
    void *(*av_frame_alloc)() = nullptr;
    void (*av_frame_free)(void **frame) = nullptr;
    void (*av_frame_unref)(void *frame) = nullptr;
    int (*av_hwdevice_ctx_create)(void **deviceCtx, int type, const char *device, void *opts, int flags) = nullptr;
    int (*av_hwframe_transfer_data)(void *dst, const void *src, int flags) = nullptr;
    void *(*av_buffer_ref)(void *buf) = nullptr;
    void (*av_buffer_unref)(void **buf) = nullptr;
    const AvOptionLead *(*av_opt_find)(void *obj, const char *name, const char *unit, int optFlags,
                                       int searchFlags) = nullptr;

    void *(*sws_getContext)(int srcW, int srcH, int srcFmt, int dstW, int dstH, int dstFmt, int flags,
                            void *srcFilter, void *dstFilter, const double *param) = nullptr;
    int (*sws_scale)(void *c, const uint8_t *const srcSlice[], const int srcStride[], int srcSliceY,
                     int srcSliceH, uint8_t *const dst[], const int dstStride[]) = nullptr;
    void (*sws_freeContext)(void *swsContext) = nullptr;

    template <typename Fn> static Fn sym(void *lib, const char *name) {
        return lib ? reinterpret_cast<Fn>(::dlsym(lib, name)) : nullptr;
    }

    static const LinuxFfmpegApi &get() {
        static LinuxFfmpegApi api;
        static std::once_flag once;
        std::call_once(once, []() {
            void *va = ::dlopen("libva.so.2", RTLD_LAZY | RTLD_LOCAL);
            if (va) {
                api.hasVaapi = (::dlsym(va, "vaInitialize") != nullptr);
                ::dlclose(va);
            }

            api.hAvFormat =
                openFirstSo({"libavformat.so.61", "libavformat.so.60", "libavformat.so.62", "libavformat.so"});
            api.hAvCodec =
                openFirstSo({"libavcodec.so.61", "libavcodec.so.60", "libavcodec.so.62", "libavcodec.so"});
            api.hAvUtil = openFirstSo({"libavutil.so.59", "libavutil.so.58", "libavutil.so.60", "libavutil.so"});
            api.hSwScale = openFirstSo({"libswscale.so.8", "libswscale.so.7", "libswscale.so.9", "libswscale.so"});
            if (!api.hAvFormat || !api.hAvCodec || !api.hAvUtil || !api.hSwScale)
                return;

            api.avformat_version = sym<decltype(api.avformat_version)>(api.hAvFormat, "avformat_version");
            api.avformat_open_input =
                sym<decltype(api.avformat_open_input)>(api.hAvFormat, "avformat_open_input");
            api.avformat_close_input =
                sym<decltype(api.avformat_close_input)>(api.hAvFormat, "avformat_close_input");
            api.avformat_find_stream_info =
                sym<decltype(api.avformat_find_stream_info)>(api.hAvFormat, "avformat_find_stream_info");
            api.av_find_best_stream =
                sym<decltype(api.av_find_best_stream)>(api.hAvFormat, "av_find_best_stream");
            api.av_read_frame = sym<decltype(api.av_read_frame)>(api.hAvFormat, "av_read_frame");
            api.av_seek_frame = sym<decltype(api.av_seek_frame)>(api.hAvFormat, "av_seek_frame");
            api.av_guess_frame_rate =
                sym<decltype(api.av_guess_frame_rate)>(api.hAvFormat, "av_guess_frame_rate");

            api.avcodec_version = sym<decltype(api.avcodec_version)>(api.hAvCodec, "avcodec_version");
            api.avcodec_alloc_context3 =
                sym<decltype(api.avcodec_alloc_context3)>(api.hAvCodec, "avcodec_alloc_context3");
            api.avcodec_free_context =
                sym<decltype(api.avcodec_free_context)>(api.hAvCodec, "avcodec_free_context");
            api.avcodec_parameters_to_context =
                sym<decltype(api.avcodec_parameters_to_context)>(api.hAvCodec, "avcodec_parameters_to_context");
            api.avcodec_open2 = sym<decltype(api.avcodec_open2)>(api.hAvCodec, "avcodec_open2");
            api.avcodec_send_packet = sym<decltype(api.avcodec_send_packet)>(api.hAvCodec, "avcodec_send_packet");
            api.avcodec_receive_frame =
                sym<decltype(api.avcodec_receive_frame)>(api.hAvCodec, "avcodec_receive_frame");
            api.avcodec_flush_buffers =
                sym<decltype(api.avcodec_flush_buffers)>(api.hAvCodec, "avcodec_flush_buffers");
            api.av_packet_alloc = sym<decltype(api.av_packet_alloc)>(api.hAvCodec, "av_packet_alloc");
            api.av_packet_free = sym<decltype(api.av_packet_free)>(api.hAvCodec, "av_packet_free");
            api.av_packet_unref = sym<decltype(api.av_packet_unref)>(api.hAvCodec, "av_packet_unref");

            api.avutil_version = sym<decltype(api.avutil_version)>(api.hAvUtil, "avutil_version");
            api.av_frame_alloc = sym<decltype(api.av_frame_alloc)>(api.hAvUtil, "av_frame_alloc");
            api.av_frame_free = sym<decltype(api.av_frame_free)>(api.hAvUtil, "av_frame_free");
            api.av_frame_unref = sym<decltype(api.av_frame_unref)>(api.hAvUtil, "av_frame_unref");
            api.av_hwdevice_ctx_create =
                sym<decltype(api.av_hwdevice_ctx_create)>(api.hAvUtil, "av_hwdevice_ctx_create");
            api.av_hwframe_transfer_data =
                sym<decltype(api.av_hwframe_transfer_data)>(api.hAvUtil, "av_hwframe_transfer_data");
            api.av_buffer_ref = sym<decltype(api.av_buffer_ref)>(api.hAvUtil, "av_buffer_ref");
            api.av_buffer_unref = sym<decltype(api.av_buffer_unref)>(api.hAvUtil, "av_buffer_unref");
            api.av_opt_find = sym<decltype(api.av_opt_find)>(api.hAvUtil, "av_opt_find");

            api.sws_getContext = sym<decltype(api.sws_getContext)>(api.hSwScale, "sws_getContext");
            api.sws_scale = sym<decltype(api.sws_scale)>(api.hSwScale, "sws_scale");
            api.sws_freeContext = sym<decltype(api.sws_freeContext)>(api.hSwScale, "sws_freeContext");

            if (!api.avformat_version || !api.avcodec_version || !api.avutil_version)
                return;
            api.avFormatMajor = api.avformat_version() >> 16u;
            api.avCodecMajor = api.avcodec_version() >> 16u;
            api.avUtilMajor = api.avutil_version() >> 16u;
            if (api.avFormatMajor < 60u || api.avFormatMajor > 63u || api.avCodecMajor < 60u ||
                api.avCodecMajor > 63u || api.avUtilMajor < 58u || api.avUtilMajor > 61u)
                return;

            api.ready = api.avformat_open_input && api.avformat_close_input && api.avformat_find_stream_info &&
                        api.av_find_best_stream && api.av_read_frame && api.av_seek_frame &&
                        api.avcodec_alloc_context3 && api.avcodec_free_context &&
                        api.avcodec_parameters_to_context && api.avcodec_open2 && api.avcodec_send_packet &&
                        api.avcodec_receive_frame && api.avcodec_flush_buffers && api.av_packet_alloc &&
                        api.av_packet_free && api.av_packet_unref && api.av_frame_alloc && api.av_frame_free &&
                        api.av_frame_unref && api.sws_getContext && api.sws_scale && api.sws_freeContext;
        });
        return api;
    }
};

class LinuxFfmpegDecoder final : public NativeDecoder {
    const LinuxFfmpegApi &api_;
    NativeDecoderInfo info_{};
    void *fmtCtx_ = nullptr;
    void *codecCtx_ = nullptr;
    void *hwDeviceCtx_ = nullptr;
    void *packet_ = nullptr;
    void *frame_ = nullptr;
    void *swFrame_ = nullptr;
    void *swsCtx_ = nullptr;
    int swsSrcW_ = 0;
    int swsSrcH_ = 0;
    int swsSrcFmt_ = -1;
    int swsDstFmt_ = -1;
    int videoStreamIdx_ = -1;
    AvRational timeBase_{1, 1000000};
    Bytes rgbaBuf_;
    Q currentPtsNs_ = 0u;
    bool hasCurrent_ = false;
    bool eof_ = false;
    bool dirtyUpload_ = true;
    std::string ownedTempFile_;

    bool tryAttachVaapi(void *codecCtx) {
        if (!api_.hasVaapi || !api_.av_hwdevice_ctx_create || !api_.av_hwframe_transfer_data ||
            !api_.av_buffer_ref || !api_.av_buffer_unref || !api_.av_opt_find)
            return false;
        const AvOptionLead *opt = api_.av_opt_find(codecCtx, "hwaccel_flags", nullptr, 0, 0);
        if (!opt || opt->offset < 256 || (size_t(opt->offset) % sizeof(void *)) != 0u)
            return false;
        void **hwDevSlot = reinterpret_cast<void **>(static_cast<uint8_t *>(codecCtx) +
                                                     size_t(opt->offset) - sizeof(void *));
        if (*hwDevSlot != nullptr)
            return false;
        if (api_.av_hwdevice_ctx_create(&hwDeviceCtx_, kAvHwDeviceTypeVaapi, nullptr, nullptr, 0) != 0 ||
            !hwDeviceCtx_)
            return false;
        *hwDevSlot = api_.av_buffer_ref(hwDeviceCtx_);
        if (!*hwDevSlot) {
            api_.av_buffer_unref(&hwDeviceCtx_);
            return false;
        }
        return true;
    }

    bool decodeNextFrame(int dstAvPixFmt, Q &outPtsNs) {
        if (!fmtCtx_ || !codecCtx_ || eof_)
            return false;
        while (true) {
            const int rcv = api_.avcodec_receive_frame(codecCtx_, frame_);
            if (rcv == 0) {
                auto *fLead = static_cast<AvFrameLead *>(frame_);
                AvFrameLead *src = fLead;
                if (fLead->format == kAvPixFmtVaapi && api_.av_hwframe_transfer_data && swFrame_) {
                    api_.av_frame_unref(swFrame_);
                    if (api_.av_hwframe_transfer_data(swFrame_, frame_, 0) != 0)
                        return false;
                    src = static_cast<AvFrameLead *>(swFrame_);
                }
                if (src->width <= 0 || src->height <= 0 || src->format < 0)
                    return false;
                if (info_.width == 0u || info_.height == 0u) {
                    info_.width = static_cast<U>(src->width);
                    info_.height = static_cast<U>(src->height);
                }
                if (!swsCtx_ || swsSrcW_ != src->width || swsSrcH_ != src->height || swsSrcFmt_ != src->format ||
                    swsDstFmt_ != dstAvPixFmt) {
                    if (swsCtx_)
                        api_.sws_freeContext(swsCtx_);
                    swsCtx_ = api_.sws_getContext(src->width, src->height, src->format, int(info_.width),
                                                  int(info_.height), dstAvPixFmt, kSwsBilinear, nullptr, nullptr,
                                                  nullptr);
                    if (!swsCtx_)
                        return false;
                    swsSrcW_ = src->width;
                    swsSrcH_ = src->height;
                    swsSrcFmt_ = src->format;
                    swsDstFmt_ = dstAvPixFmt;
                }
                const size_t rowBytes = size_t(info_.width) * 4u;
                rgbaBuf_.resize(rowBytes * size_t(info_.height));
                uint8_t *dstPlanes[4] = {rgbaBuf_.data(), nullptr, nullptr, nullptr};
                int dstStrides[4] = {int(rowBytes), 0, 0, 0};
                api_.sws_scale(swsCtx_, src->data, src->linesize, 0, src->height, dstPlanes, dstStrides);

                const int64_t rawPts = readAvFramePts(frame_);
                outPtsNs = (rawPts != kAvNoPtsValue) ? rescaleToNs(rawPts, timeBase_) : currentPtsNs_;
                api_.av_frame_unref(frame_);
                if (swFrame_)
                    api_.av_frame_unref(swFrame_);
                return true;
            }
            if (rcv != kAvErrorEagain) {
                eof_ = true;
                return false;
            }

            // Feed packets until the decoder produces a frame or reaches EOF.
            bool fed = false;
            while (api_.av_read_frame(fmtCtx_, packet_) >= 0) {
                auto *pkt = static_cast<AvPacketLead *>(packet_);
                const bool match = (pkt->streamIndex == videoStreamIdx_);
                if (match) {
                    const int s = api_.avcodec_send_packet(codecCtx_, packet_);
                    api_.av_packet_unref(packet_);
                    if (s >= 0 || s == kAvErrorEagain) {
                        fed = true;
                        break;
                    }
                    return false;
                }
                api_.av_packet_unref(packet_);
            }
            if (!fed) {
                // Flush remaining buffered frames at EOF.
                (void)api_.avcodec_send_packet(codecCtx_, nullptr);
                const int drain = api_.avcodec_receive_frame(codecCtx_, frame_);
                if (drain != 0) {
                    eof_ = true;
                    return false;
                }
                // Re-enter loop body on drained frame: process immediately.
                auto *fLead = static_cast<AvFrameLead *>(frame_);
                AvFrameLead *src = fLead;
                if (fLead->format == kAvPixFmtVaapi && api_.av_hwframe_transfer_data && swFrame_) {
                    api_.av_frame_unref(swFrame_);
                    if (api_.av_hwframe_transfer_data(swFrame_, frame_, 0) != 0)
                        return false;
                    src = static_cast<AvFrameLead *>(swFrame_);
                }
                if (src->width <= 0 || src->height <= 0 || src->format < 0)
                    return false;
                if (info_.width == 0u || info_.height == 0u) {
                    info_.width = static_cast<U>(src->width);
                    info_.height = static_cast<U>(src->height);
                }
                if (!swsCtx_ || swsSrcW_ != src->width || swsSrcH_ != src->height || swsSrcFmt_ != src->format ||
                    swsDstFmt_ != dstAvPixFmt) {
                    if (swsCtx_)
                        api_.sws_freeContext(swsCtx_);
                    swsCtx_ = api_.sws_getContext(src->width, src->height, src->format, int(info_.width),
                                                  int(info_.height), dstAvPixFmt, kSwsBilinear, nullptr, nullptr,
                                                  nullptr);
                    if (!swsCtx_)
                        return false;
                    swsSrcW_ = src->width;
                    swsSrcH_ = src->height;
                    swsSrcFmt_ = src->format;
                    swsDstFmt_ = dstAvPixFmt;
                }
                const size_t rowBytes = size_t(info_.width) * 4u;
                rgbaBuf_.resize(rowBytes * size_t(info_.height));
                uint8_t *dstPlanes[4] = {rgbaBuf_.data(), nullptr, nullptr, nullptr};
                int dstStrides[4] = {int(rowBytes), 0, 0, 0};
                api_.sws_scale(swsCtx_, src->data, src->linesize, 0, src->height, dstPlanes, dstStrides);
                const int64_t rawPts = readAvFramePts(frame_);
                outPtsNs = (rawPts != kAvNoPtsValue) ? rescaleToNs(rawPts, timeBase_) : currentPtsNs_;
                api_.av_frame_unref(frame_);
                if (swFrame_)
                    api_.av_frame_unref(swFrame_);
                eof_ = true;
                return true;
            }
        }
    }

  public:
    LinuxFfmpegDecoder(const LinuxFfmpegApi &api, std::string ownedTempFile)
        : api_(api), ownedTempFile_(std::move(ownedTempFile)) {}

    ~LinuxFfmpegDecoder() override {
        if (swsCtx_)
            api_.sws_freeContext(swsCtx_);
        if (swFrame_)
            api_.av_frame_free(&swFrame_);
        if (frame_)
            api_.av_frame_free(&frame_);
        if (packet_)
            api_.av_packet_free(&packet_);
        if (codecCtx_)
            api_.avcodec_free_context(&codecCtx_);
        if (hwDeviceCtx_ && api_.av_buffer_unref)
            api_.av_buffer_unref(&hwDeviceCtx_);
        if (fmtCtx_)
            api_.avformat_close_input(&fmtCtx_);
        if (!ownedTempFile_.empty())
            ::unlink(ownedTempFile_.c_str());
    }

    bool initFromPath(const std::string &path, std::string &error) {
        if (api_.avformat_open_input(&fmtCtx_, path.c_str(), nullptr, nullptr) != 0 || !fmtCtx_) {
            error = "FFmpeg avformat_open_input failed for " + path;
            return false;
        }
        if (api_.avformat_find_stream_info(fmtCtx_, nullptr) < 0) {
            error = "FFmpeg avformat_find_stream_info failed";
            return false;
        }
        const void *decoder = nullptr;
        videoStreamIdx_ = api_.av_find_best_stream(fmtCtx_, kAvMediaTypeVideo, -1, -1, &decoder, 0);
        if (videoStreamIdx_ < 0 || !decoder) {
            error = "FFmpeg found no decodable video stream";
            return false;
        }
        auto *fmtLead = static_cast<AvFormatContextLead *>(fmtCtx_);
        if (static_cast<unsigned int>(videoStreamIdx_) >= fmtLead->nbStreams || !fmtLead->streams) {
            error = "FFmpeg stream index out of range";
            return false;
        }
        AvStreamLead *stream = fmtLead->streams[videoStreamIdx_];
        if (!stream || !stream->codecpar) {
            error = "FFmpeg video stream codec parameters missing";
            return false;
        }

        codecCtx_ = api_.avcodec_alloc_context3(decoder);
        if (!codecCtx_) {
            error = "FFmpeg avcodec_alloc_context3 failed";
            return false;
        }
        if (api_.avcodec_parameters_to_context(codecCtx_, stream->codecpar) < 0) {
            error = "FFmpeg avcodec_parameters_to_context failed";
            return false;
        }

        // Optional VAAPI hardware acceleration (falls back cleanly to CPU libavcodec if unavailable).
        const bool hwVaapi = tryAttachVaapi(codecCtx_);
        if (api_.avcodec_open2(codecCtx_, decoder, nullptr) != 0) {
            if (hwVaapi) {
                // Retry pure software decode if VAAPI codec open failed on this profile/codec.
                api_.avcodec_free_context(&codecCtx_);
                if (hwDeviceCtx_ && api_.av_buffer_unref)
                    api_.av_buffer_unref(&hwDeviceCtx_);
                codecCtx_ = api_.avcodec_alloc_context3(decoder);
                if (!codecCtx_ || api_.avcodec_parameters_to_context(codecCtx_, stream->codecpar) < 0 ||
                    api_.avcodec_open2(codecCtx_, decoder, nullptr) != 0) {
                    error = "FFmpeg avcodec_open2 failed";
                    return false;
                }
                info_.hwAccelerated = false;
            } else {
                error = "FFmpeg avcodec_open2 failed";
                return false;
            }
        } else {
            info_.hwAccelerated = hwVaapi;
        }

        packet_ = api_.av_packet_alloc();
        frame_ = api_.av_frame_alloc();
        swFrame_ = api_.av_frame_alloc();
        if (!packet_ || !frame_ || !swFrame_) {
            error = "FFmpeg packet/frame allocation failed";
            return false;
        }

        timeBase_ = (stream->timeBase.num > 0 && stream->timeBase.den > 0) ? stream->timeBase : AvRational{1, 90000};
        AvRational fps = api_.av_guess_frame_rate ? api_.av_guess_frame_rate(fmtCtx_, stream, nullptr)
                                                  : stream->avgFrameRate;
        if (fps.num <= 0 || fps.den <= 0)
            fps = {60, 1};

        Q durNs = rescaleToNs(stream->duration, timeBase_);
        if (durNs == 0u && api_.avFormatMajor >= 61u) {
            int64_t fmtDur = kAvNoPtsValue;
            std::memcpy(&fmtDur, static_cast<const uint8_t *>(fmtCtx_) + 104u, sizeof(fmtDur));
            if (fmtDur != kAvNoPtsValue && fmtDur > 0)
                durNs = static_cast<Q>((double(fmtDur) / double(kAvTimeBase)) * 1e9);
        }

        // Decode first frame to lock exact dimensions (works across all lavc versions without relying on
        // version-dependent AVCodecParameters/AVCodecContext width/height offsets).
        if (!decodeNextFrame(kAvPixFmtRgba, currentPtsNs_)) {
            error = "FFmpeg failed to decode initial video frame";
            return false;
        }
        hasCurrent_ = true;
        dirtyUpload_ = true;
        info_.fpsNum = static_cast<U>(fps.num);
        info_.fpsDen = static_cast<U>(fps.den);
        info_.durationNs = durNs;
        info_.backend = kBackendLinuxFfmpeg;
        info_.zeroCopyCapable = false;
        return info_.width > 0u && info_.height > 0u;
    }

    const NativeDecoderInfo &info() const override { return info_; }

    int seekTime(Q ptsNs) override {
        if (!fmtCtx_ || !codecCtx_ || videoStreamIdx_ < 0)
            return -1;
        const int64_t ts = rescaleFromNs(ptsNs, timeBase_);
        if (api_.av_seek_frame(fmtCtx_, videoStreamIdx_, ts, kAvSeekFlagBackward) < 0)
            return -3;
        api_.avcodec_flush_buffers(codecCtx_);
        hasCurrent_ = false;
        eof_ = false;
        dirtyUpload_ = true;
        return 0;
    }

    int decodeFrame(Context &c, const Texture &targetTex, Q targetPtsNs,
                    NativeFrameResult &out) override {
        if (!fmtCtx_ || !codecCtx_ || !targetTex)
            return -2;
        const TextureFormat dstFmt = targetTex.GetFormat();
        const bool isBgra =
            (dstFmt == TextureFormat::BGRA8Unorm || dstFmt == TextureFormat::BGRA8UnormSrgb);
        const bool isRgba =
            (dstFmt == TextureFormat::RGBA8Unorm || dstFmt == TextureFormat::RGBA8UnormSrgb);
        if (!isBgra && !isRgba)
            return -4;
        const int avDstFmt = isBgra ? kAvPixFmtBgra : kAvPixFmtRgba;

        if (hasCurrent_ && targetPtsNs + kPtsMatchEpsilonNs < currentPtsNs_) {
            if (seekTime(targetPtsNs) != 0)
                return -3;
        }
        if (!hasCurrent_) {
            if (!decodeNextFrame(avDstFmt, currentPtsNs_))
                return -3;
            hasCurrent_ = true;
            dirtyUpload_ = true;
        } else if (swsDstFmt_ != avDstFmt && swsDstFmt_ >= 0) {
            // Re-swizzle existing cached RGBA->BGRA or BGRA->RGBA without discarding the initial frame.
            const size_t pxCount = rgbaBuf_.size() / 4u;
            for (size_t i = 0; i < pxCount; ++i)
                std::swap(rgbaBuf_[i * 4u + 0u], rgbaBuf_[i * 4u + 2u]);
            swsDstFmt_ = avDstFmt;
            dirtyUpload_ = true;
        }
        while (!eof_ && currentPtsNs_ + kPtsMatchEpsilonNs < targetPtsNs) {
            Q nextPts = currentPtsNs_;
            if (!decodeNextFrame(avDstFmt, nextPts))
                break;
            currentPtsNs_ = nextPts;
            dirtyUpload_ = true;
            if (currentPtsNs_ >= targetPtsNs)
                break;
        }

        out.ptsNs = currentPtsNs_;
        out.width = info_.width;
        out.height = info_.height;
        out.eof = eof_ && (info_.durationNs == 0u || targetPtsNs + kPtsMatchEpsilonNs >= info_.durationNs);
        out.zeroCopyUsed = false;
        out.uploaded = false;

        if (!dirtyUpload_)
            return 0;

        const U copyW = std::min(info_.width, targetTex.GetWidth());
        const U copyH = std::min(info_.height, targetTex.GetHeight());
        const U srcRowBytes = info_.width * 4u;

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
        c.queue.WriteTexture(&dst, rgbaBuf_.data(), size_t(srcRowBytes) * size_t(copyH), &layout, &ext);
        dirtyUpload_ = false;
        out.uploaded = true;
        return 0;
    }
};

} // namespace

std::unique_ptr<NativeDecoder> openFile(Context &c, const std::string &path, U flags,
                                        std::string &error) {
    (void)c;
    (void)flags;
    const auto &api = LinuxFfmpegApi::get();
    if (!api.ready) {
        error = "Linux dynamic FFmpeg libraries (libavcodec.so.61/libavformat.so.61/libswscale.so.8) unavailable; use PEV0 container";
        return nullptr;
    }
    auto dec = std::make_unique<LinuxFfmpegDecoder>(api, std::string{});
    if (!dec->initFromPath(path, error))
        return nullptr;
    return dec;
}

std::unique_ptr<NativeDecoder> openMemory(Context &c, const uint8_t *data, size_t len, U flags,
                                          std::string &error) {
    (void)c;
    (void)flags;
    const auto &api = LinuxFfmpegApi::get();
    if (!api.ready) {
        error = "Linux dynamic FFmpeg libraries unavailable; in-memory decode supports PEV0 container natively";
        return nullptr;
    }
    if (!data || !len) {
        error = "Linux video openMemory: empty buffer";
        return nullptr;
    }
    static std::atomic<Q> seq{1u};
    const std::string tmpPath = "/tmp/pe_video_" + std::to_string(::getpid()) + "_" +
                                std::to_string(seq.fetch_add(1u, std::memory_order_relaxed)) + ".mp4";
    {
        std::ofstream out(tmpPath, std::ios::binary | std::ios::trunc);
        if (!out) {
            error = "Linux video openMemory: failed to create temporary buffer file";
            return nullptr;
        }
        out.write(reinterpret_cast<const char *>(data), static_cast<std::streamsize>(len));
        if (!out) {
            ::unlink(tmpPath.c_str());
            error = "Linux video openMemory: failed to write temporary buffer file";
            return nullptr;
        }
    }
    auto dec = std::make_unique<LinuxFfmpegDecoder>(api, tmpPath);
    if (!dec->initFromPath(tmpPath, error))
        return nullptr;
    return dec;
}

int writeTestMp4(const std::string &path, U width, U height, U frameCount, U fps,
                 std::string &error) {
    (void)path;
    (void)width;
    (void)height;
    (void)frameCount;
    (void)fps;
    error = "AVAssetWriter test fixture generator is macOS-only; use PEV0 on Linux";
    return -2;
}

} // namespace pe::video_platform
