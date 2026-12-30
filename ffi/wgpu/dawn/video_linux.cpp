#include "device.hpp"
#include <dlfcn.h>
#include <memory>
#include <mutex>
#include <string>

namespace pe::video_platform {

struct NativeDecoderInfo {
    U width = 0;
    U height = 0;
    U fpsNum = 60;
    U fpsDen = 1;
    Q durationNs = 0;
    U backend = 0; // 4=LinuxGStreamer/VAAPI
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

struct LinuxMediaProbe {
    bool hasGStreamer = false;
    bool hasVaapi = false;

    static const LinuxMediaProbe &get() {
        static LinuxMediaProbe probe;
        static std::once_flag once;
        std::call_once(once, []() {
            void *gst = dlopen("libgstreamer-1.0.so.0", RTLD_LAZY | RTLD_LOCAL);
            if (gst) {
                probe.hasGStreamer = (dlsym(gst, "gst_init_check") != nullptr);
                dlclose(gst);
            }
            void *va = dlopen("libva.so.2", RTLD_LAZY | RTLD_LOCAL);
            if (va) {
                probe.hasVaapi = (dlsym(va, "vaInitialize") != nullptr);
                dlclose(va);
            }
        });
        return probe;
    }
};

} // namespace

std::unique_ptr<NativeDecoder> openFile(Context &c, const std::string &path, U flags,
                                        std::string &error) {
    (void)c;
    (void)path;
    (void)flags;
    const auto &probe = LinuxMediaProbe::get();
    if (probe.hasGStreamer) {
        error = probe.hasVaapi
                    ? "Linux GStreamer+VAAPI detected; container decode requires PEV0 or runtime pipeline"
                    : "Linux GStreamer detected (no VAAPI); use PEV0 container for headless decode";
    } else {
        error = "Linux native media decode unavailable (no libgstreamer-1.0.so.0); use PEV0 container";
    }
    return nullptr;
}

std::unique_ptr<NativeDecoder> openMemory(Context &c, const uint8_t *data, size_t len, U flags,
                                          std::string &error) {
    (void)c;
    (void)data;
    (void)len;
    (void)flags;
    error = "Linux in-memory decode supports PEV0 container natively";
    return nullptr;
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
