#include "device.hpp"
#include <windows.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <propvarutil.h>
#include <wrl/client.h>
#include <algorithm>
#include <atomic>
#include <cstring>
#include <fstream>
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
    U backend = 0; // 3=WindowsMF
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
using Microsoft::WRL::ComPtr;

constexpr U kBackendWindowsMF = 3u;
constexpr Q kPtsMatchEpsilonNs = 1500000ull;

std::wstring utf8ToWide(const std::string &s) {
    if (s.empty())
        return {};
    const int n = MultiByteToWideChar(CP_UTF8, 0, s.data(), int(s.size()), nullptr, 0);
    if (n <= 0)
        return {};
    std::wstring out(size_t(n), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, s.data(), int(s.size()), out.data(), n);
    return out;
}

struct ScopedComInit {
    bool shouldUninit = false;
    ScopedComInit() {
        const HRESULT hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
        shouldUninit = (hr == S_OK || hr == S_FALSE);
    }
    ~ScopedComInit() {
        if (shouldUninit)
            CoUninitialize();
    }
};

// Dynamic MediaFoundation loader (zero extra DLL import .lib links required on any Windows SDK).
struct WinMfApi {
    bool ready = false;
    HMODULE hMfPlat = nullptr;
    HMODULE hMfReadWrite = nullptr;

    HRESULT(WINAPI *pMFStartup)(ULONG, DWORD) = nullptr;
    HRESULT(WINAPI *pMFShutdown)(void) = nullptr;
    HRESULT(WINAPI *pMFCreateAttributes)(IMFAttributes **, UINT32) = nullptr;
    HRESULT(WINAPI *pMFCreateMediaType)(IMFMediaType **) = nullptr;
    HRESULT(WINAPI *pMFCreateSample)(IMFSample **) = nullptr;
    HRESULT(WINAPI *pMFCreateMemoryBuffer)(DWORD, IMFMediaBuffer **) = nullptr;
    HRESULT(WINAPI *pMFCreateSourceReaderFromURL)(LPCWSTR, IMFAttributes *,
                                                  IMFSourceReader **) = nullptr;
    HRESULT(WINAPI *pMFCreateSinkWriterFromURL)(LPCWSTR, IMFByteStream *, IMFAttributes *,
                                                IMFSinkWriter **) = nullptr;

    static const WinMfApi &get() {
        static WinMfApi api;
        static std::once_flag once;
        std::call_once(once, []() {
            (void)CoInitializeEx(nullptr, COINIT_MULTITHREADED);
            api.hMfPlat = LoadLibraryW(L"mfplat.dll");
            api.hMfReadWrite = LoadLibraryW(L"mfreadwrite.dll");
            if (!api.hMfPlat || !api.hMfReadWrite)
                return;
            api.pMFStartup = reinterpret_cast<decltype(api.pMFStartup)>(
                GetProcAddress(api.hMfPlat, "MFStartup"));
            api.pMFShutdown = reinterpret_cast<decltype(api.pMFShutdown)>(
                GetProcAddress(api.hMfPlat, "MFShutdown"));
            api.pMFCreateAttributes = reinterpret_cast<decltype(api.pMFCreateAttributes)>(
                GetProcAddress(api.hMfPlat, "MFCreateAttributes"));
            api.pMFCreateMediaType = reinterpret_cast<decltype(api.pMFCreateMediaType)>(
                GetProcAddress(api.hMfPlat, "MFCreateMediaType"));
            api.pMFCreateSample = reinterpret_cast<decltype(api.pMFCreateSample)>(
                GetProcAddress(api.hMfPlat, "MFCreateSample"));
            api.pMFCreateMemoryBuffer = reinterpret_cast<decltype(api.pMFCreateMemoryBuffer)>(
                GetProcAddress(api.hMfPlat, "MFCreateMemoryBuffer"));
            api.pMFCreateSourceReaderFromURL =
                reinterpret_cast<decltype(api.pMFCreateSourceReaderFromURL)>(
                    GetProcAddress(api.hMfReadWrite, "MFCreateSourceReaderFromURL"));
            api.pMFCreateSinkWriterFromURL =
                reinterpret_cast<decltype(api.pMFCreateSinkWriterFromURL)>(
                    GetProcAddress(api.hMfReadWrite, "MFCreateSinkWriterFromURL"));
            if (!api.pMFStartup || !api.pMFShutdown || !api.pMFCreateAttributes ||
                !api.pMFCreateMediaType || !api.pMFCreateSourceReaderFromURL)
                return;
            if (SUCCEEDED(api.pMFStartup(MF_VERSION, MFSTARTUP_LITE)))
                api.ready = true;
        });
        return api;
    }
};

class WinMfDecoder final : public NativeDecoder {
    const WinMfApi &api_;
    NativeDecoderInfo info_{};
    ComPtr<IMFSourceReader> reader_;
    Bytes currentFrameBgra_;
    Bytes uploadScratch_;
    Q currentPtsNs_ = 0;
    bool hasCurrent_ = false;
    bool readerEof_ = false;
    bool dirtyUpload_ = true;
    std::wstring ownedTempFile_;
    LONG defaultStride_ = 0;

    bool readNextSampleInto(Bytes &dstBgra, Q &outPtsNs) {
        if (!reader_ || readerEof_)
            return false;
        while (true) {
            DWORD streamIndex = 0;
            DWORD flags = 0;
            LONGLONG timestamp100Ns = 0;
            ComPtr<IMFSample> sample;
            const HRESULT hr = reader_->ReadSample(
                DWORD(MF_SOURCE_READER_FIRST_VIDEO_STREAM), 0, &streamIndex, &flags,
                &timestamp100Ns, &sample);
            if (FAILED(hr) || (flags & MF_SOURCE_READERF_ENDOFSTREAM)) {
                readerEof_ = true;
                return false;
            }
            if (!sample)
                continue;

            ComPtr<IMFMediaBuffer> buf;
            if (FAILED(sample->ConvertToContiguousBuffer(&buf)) || !buf)
                return false;

            BYTE *raw = nullptr;
            DWORD maxLen = 0;
            DWORD curLen = 0;
            if (FAILED(buf->Lock(&raw, &maxLen, &curLen)) || !raw)
                return false;

            const U w = info_.width;
            const U h = info_.height;
            const size_t tightRow = size_t(w) * 4u;
            dstBgra.resize(tightRow * size_t(h));
            const LONG stride = defaultStride_ ? defaultStride_ : LONG(tightRow);
            const size_t absStride = size_t(stride < 0 ? -stride : stride);

            if (absStride >= tightRow && curLen >= absStride * size_t(h)) {
                for (U y = 0; y < h; ++y) {
                    const size_t srcY = stride < 0 ? size_t(h - 1u - y) : size_t(y);
                    std::memcpy(dstBgra.data() + size_t(y) * tightRow, raw + srcY * absStride,
                                tightRow);
                }
            } else {
                const size_t copyBytes = std::min<size_t>(curLen, dstBgra.size());
                std::memcpy(dstBgra.data(), raw, copyBytes);
            }
            buf->Unlock();
            // MFVideoFormat_RGB32 is BGRX (alpha byte is undefined/0); force opaque alpha 255.
            const size_t pxCount = dstBgra.size() / 4u;
            for (size_t i = 0; i < pxCount; ++i)
                dstBgra[i * 4u + 3u] = 255u;
            outPtsNs = timestamp100Ns > 0 ? Q(timestamp100Ns) * 100ull : 0ull;
            return true;
        }
    }

  public:
    WinMfDecoder(const WinMfApi &api, std::wstring ownedTempFile)
        : api_(api), ownedTempFile_(std::move(ownedTempFile)) {}

    ~WinMfDecoder() override {
        reader_.Reset();
        if (!ownedTempFile_.empty())
            DeleteFileW(ownedTempFile_.c_str());
    }

    bool initFromPath(const std::wstring &wpath, std::string &error) {
        ScopedComInit com;
        ComPtr<IMFAttributes> attrs;
        if (FAILED(api_.pMFCreateAttributes(&attrs, 2))) {
            error = "MFCreateAttributes failed";
            return false;
        }
        attrs->SetUINT32(MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, TRUE);
        attrs->SetUINT32(MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, TRUE);

        if (FAILED(api_.pMFCreateSourceReaderFromURL(wpath.c_str(), attrs.Get(), &reader_)) ||
            !reader_) {
            error = "MFCreateSourceReaderFromURL failed";
            return false;
        }

        // Select only the first video stream and request RGB32 (BGRA8 little-endian).
        reader_->SetStreamSelection(DWORD(MF_SOURCE_READER_ALL_STREAMS), FALSE);
        reader_->SetStreamSelection(DWORD(MF_SOURCE_READER_FIRST_VIDEO_STREAM), TRUE);

        ComPtr<IMFMediaType> outType;
        if (FAILED(api_.pMFCreateMediaType(&outType)) || !outType) {
            error = "MFCreateMediaType failed";
            return false;
        }
        outType->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
        outType->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_RGB32);
        if (FAILED(reader_->SetCurrentMediaType(DWORD(MF_SOURCE_READER_FIRST_VIDEO_STREAM),
                                                nullptr, outType.Get()))) {
            error = "MediaFoundation SetCurrentMediaType(RGB32) failed";
            return false;
        }

        ComPtr<IMFMediaType> actualType;
        if (FAILED(reader_->GetCurrentMediaType(DWORD(MF_SOURCE_READER_FIRST_VIDEO_STREAM),
                                                &actualType)) ||
            !actualType) {
            error = "MediaFoundation GetCurrentMediaType failed";
            return false;
        }

        UINT32 w = 0, h = 0;
        if (FAILED(MFGetAttributeSize(actualType.Get(), MF_MT_FRAME_SIZE, &w, &h)) || !w || !h) {
            error = "MediaFoundation frame size unavailable";
            return false;
        }
        UINT32 fpsNum = 60, fpsDen = 1;
        if (FAILED(MFGetAttributeRatio(actualType.Get(), MF_MT_FRAME_RATE, &fpsNum, &fpsDen)) ||
            !fpsNum || !fpsDen) {
            fpsNum = 60;
            fpsDen = 1;
        }
        UINT32 strideVal = 0;
        if (SUCCEEDED(actualType->GetUINT32(MF_MT_DEFAULT_STRIDE, &strideVal))) {
            defaultStride_ = static_cast<LONG>(strideVal);
        } else {
            defaultStride_ = static_cast<LONG>(w * 4u);
        }

        Q durationNs = 0;
        PROPVARIANT var;
        PropVariantInit(&var);
        if (SUCCEEDED(reader_->GetPresentationAttribute(DWORD(MF_SOURCE_READER_MEDIASOURCE),
                                                        MF_PD_DURATION, &var))) {
            if (var.vt == VT_UI8)
                durationNs = Q(var.uhVal.QuadPart) * 100ull;
            else if (var.vt == VT_I8 && var.hVal.QuadPart > 0)
                durationNs = Q(var.hVal.QuadPart) * 100ull;
        }
        PropVariantClear(&var);

        info_.width = w;
        info_.height = h;
        info_.fpsNum = fpsNum;
        info_.fpsDen = fpsDen;
        info_.durationNs = durationNs;
        info_.backend = kBackendWindowsMF;
        info_.hwAccelerated = true;
        info_.zeroCopyCapable = false;
        return true;
    }

    const NativeDecoderInfo &info() const override { return info_; }

    int seekTime(Q ptsNs) override {
        if (!reader_)
            return -1;
        PROPVARIANT pos;
        PropVariantInit(&pos);
        pos.vt = VT_I8;
        pos.hVal.QuadPart = static_cast<LONGLONG>(ptsNs / 100ull);
        const HRESULT hr = reader_->SetCurrentPosition(GUID_NULL, pos);
        PropVariantClear(&pos);
        if (FAILED(hr))
            return -3;
        hasCurrent_ = false;
        readerEof_ = false;
        dirtyUpload_ = true;
        return 0;
    }

    int decodeFrame(Context &c, const Texture &targetTex, Q targetPtsNs,
                    NativeFrameResult &out) override {
        if (!reader_ || !targetTex)
            return -2;
        if (hasCurrent_ && targetPtsNs + kPtsMatchEpsilonNs < currentPtsNs_) {
            if (seekTime(targetPtsNs) != 0)
                return -3;
        }
        if (!hasCurrent_) {
            if (!readNextSampleInto(currentFrameBgra_, currentPtsNs_))
                return -3;
            hasCurrent_ = true;
            dirtyUpload_ = true;
        }
        while (!readerEof_ && currentPtsNs_ + kPtsMatchEpsilonNs < targetPtsNs) {
            Bytes candidate;
            Q candPts = 0;
            if (!readNextSampleInto(candidate, candPts))
                break;
            currentFrameBgra_ = std::move(candidate);
            currentPtsNs_ = candPts;
            dirtyUpload_ = true;
            if (currentPtsNs_ >= targetPtsNs)
                break;
        }

        out.ptsNs = currentPtsNs_;
        out.width = info_.width;
        out.height = info_.height;
        out.eof = readerEof_ &&
                  (info_.durationNs == 0 || targetPtsNs + kPtsMatchEpsilonNs >= info_.durationNs);
        out.zeroCopyUsed = false;
        out.uploaded = false;

        if (!dirtyUpload_)
            return 0;

        const TextureFormat dstFmt = targetTex.GetFormat();
        const bool isBgra =
            (dstFmt == TextureFormat::BGRA8Unorm || dstFmt == TextureFormat::BGRA8UnormSrgb);
        const bool isRgba =
            (dstFmt == TextureFormat::RGBA8Unorm || dstFmt == TextureFormat::RGBA8UnormSrgb);
        if (!isBgra && !isRgba)
            return -4;

        const U copyW = std::min(info_.width, targetTex.GetWidth());
        const U copyH = std::min(info_.height, targetTex.GetHeight());
        const U rowBytes = info_.width * 4u;
        const uint8_t *uploadPtr = currentFrameBgra_.data();

        if (isRgba) {
            uploadScratch_.resize(currentFrameBgra_.size());
            const size_t px = size_t(info_.width) * size_t(info_.height);
            for (size_t i = 0; i < px; ++i) {
                uploadScratch_[i * 4u + 0u] = currentFrameBgra_[i * 4u + 2u];
                uploadScratch_[i * 4u + 1u] = currentFrameBgra_[i * 4u + 1u];
                uploadScratch_[i * 4u + 2u] = currentFrameBgra_[i * 4u + 0u];
                uploadScratch_[i * 4u + 3u] = 255u;
            }
            uploadPtr = uploadScratch_.data();
        }

        TexelCopyTextureInfo dst{};
        dst.texture = targetTex;
        TexelCopyBufferLayout layout{};
        layout.bytesPerRow = rowBytes;
        layout.rowsPerImage = info_.height;
        Extent3D ext{copyW, copyH, 1};
        c.queue.WriteTexture(&dst, uploadPtr, size_t(rowBytes) * size_t(copyH), &layout, &ext);
        dirtyUpload_ = false;
        out.uploaded = true;
        return 0;
    }
};

} // namespace

std::unique_ptr<NativeDecoder> openFile(Context &, const std::string &path, U,
                                        std::string &error) {
    const auto &api = WinMfApi::get();
    if (!api.ready) {
        error = "Windows MediaFoundation DLLs unavailable";
        return nullptr;
    }
    auto dec = std::make_unique<WinMfDecoder>(api, std::wstring());
    if (!dec->initFromPath(utf8ToWide(path), error))
        return nullptr;
    return dec;
}

std::unique_ptr<NativeDecoder> openMemory(Context &, const uint8_t *data, size_t len, U,
                                          std::string &error) {
    if (!data || !len) {
        error = "empty video buffer";
        return nullptr;
    }
    const auto &api = WinMfApi::get();
    if (!api.ready) {
        error = "Windows MediaFoundation DLLs unavailable";
        return nullptr;
    }
    wchar_t tmpDir[MAX_PATH]{};
    if (!GetTempPathW(MAX_PATH, tmpDir)) {
        error = "GetTempPathW failed";
        return nullptr;
    }
    static std::atomic<Q> seq{1};
    std::wstring tmpPath = std::wstring(tmpDir) + L"pe-video-mem-" +
                           std::to_wstring(GetCurrentProcessId()) + L"-" +
                           std::to_wstring(seq.fetch_add(1u)) + L".mp4";
    {
        std::ofstream out(tmpPath, std::ios::binary | std::ios::trunc);
        if (!out) {
            error = "failed to stage temporary video file";
            return nullptr;
        }
        out.write(reinterpret_cast<const char *>(data), std::streamsize(len));
        if (!out) {
            out.close();
            DeleteFileW(tmpPath.c_str());
            error = "failed to write temporary video file";
            return nullptr;
        }
    }
    auto dec = std::make_unique<WinMfDecoder>(api, tmpPath);
    if (!dec->initFromPath(tmpPath, error))
        return nullptr;
    return dec;
}

int writeTestMp4(const std::string &path, U width, U height, U frameCount, U fps,
                 std::string &error) {
    ScopedComInit com;
    const auto &api = WinMfApi::get();
    if (!api.ready || !api.pMFCreateSinkWriterFromURL || !api.pMFCreateSample ||
        !api.pMFCreateMemoryBuffer) {
        error = "Windows MediaFoundation IMFSinkWriter API unavailable";
        return -2;
    }
    const U w = std::max<U>(16u, (width + 1u) & ~1u);
    const U h = std::max<U>(16u, (height + 1u) & ~1u);
    const U safeFps = std::max<U>(1u, fps);
    const std::wstring wpath = utf8ToWide(path);
    if (wpath.empty()) {
        error = "invalid MP4 output path";
        return -2;
    }
    DeleteFileW(wpath.c_str());

    // Use default/inbox H.264 encoder MFT so tiny test resolutions (e.g. 64x64)
    // succeed even on GPUs whose hardware encoder enforces larger minimum dimensions.
    ComPtr<IMFAttributes> writerAttrs;
    if (SUCCEEDED(api.pMFCreateAttributes(&writerAttrs, 1)) && writerAttrs) {
        writerAttrs->SetUINT32(MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, FALSE);
    }

    ComPtr<IMFSinkWriter> writer;
    if (FAILED(api.pMFCreateSinkWriterFromURL(wpath.c_str(), nullptr, writerAttrs.Get(),
                                              &writer)) ||
        !writer) {
        error = "MFCreateSinkWriterFromURL failed";
        return -3;
    }

    ComPtr<IMFMediaType> outType;
    if (FAILED(api.pMFCreateMediaType(&outType)) || !outType) {
        error = "MFCreateMediaType(H264) failed";
        return -3;
    }
    outType->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
    outType->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_H264);
    outType->SetUINT32(MF_MT_AVG_BITRATE, 800000u);
    outType->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
    MFSetAttributeSize(outType.Get(), MF_MT_FRAME_SIZE, w, h);
    MFSetAttributeRatio(outType.Get(), MF_MT_FRAME_RATE, safeFps, 1u);
    MFSetAttributeRatio(outType.Get(), MF_MT_PIXEL_ASPECT_RATIO, 1u, 1u);

    DWORD streamIndex = 0;
    if (FAILED(writer->AddStream(outType.Get(), &streamIndex))) {
        error = "IMFSinkWriter::AddStream(H264) failed";
        return -3;
    }

    ComPtr<IMFMediaType> inType;
    if (FAILED(api.pMFCreateMediaType(&inType)) || !inType) {
        error = "MFCreateMediaType(RGB32) failed";
        return -3;
    }
    inType->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
    inType->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_RGB32);
    inType->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
    MFSetAttributeSize(inType.Get(), MF_MT_FRAME_SIZE, w, h);
    MFSetAttributeRatio(inType.Get(), MF_MT_FRAME_RATE, safeFps, 1u);
    MFSetAttributeRatio(inType.Get(), MF_MT_PIXEL_ASPECT_RATIO, 1u, 1u);
    inType->SetUINT32(MF_MT_DEFAULT_STRIDE, w * 4u);

    if (FAILED(writer->SetInputMediaType(streamIndex, inType.Get(), nullptr))) {
        error = "IMFSinkWriter::SetInputMediaType(RGB32) failed";
        return -3;
    }
    if (FAILED(writer->BeginWriting())) {
        error = "IMFSinkWriter::BeginWriting failed";
        return -3;
    }

    // Exact same 6-color BGRA palette as video_apple.mm for 1:1 cross-platform H.264 test parity.
    static constexpr uint8_t kPalette[6][4] = {
        {20, 20, 240, 255},  // Frame 0: Red    (B=20,  G=20,  R=240)
        {20, 240, 20, 255},  // Frame 1: Green  (B=20,  G=240, R=20)
        {240, 20, 20, 255},  // Frame 2: Blue   (B=240, G=20,  R=20)
        {20, 240, 240, 255}, // Frame 3: Yellow (B=20,  G=240, R=240)
        {240, 240, 20, 255}, // Frame 4: Cyan   (B=240, G=240, R=20)
        {240, 20, 240, 255}, // Frame 5: Magenta(B=240, G=20,  R=240)
    };

    const DWORD frameBytes = w * h * 4u;
    const LONGLONG frameDur100Ns = 10000000ll / LONGLONG(safeFps);

    for (U fi = 0; fi < frameCount; ++fi) {
        ComPtr<IMFMediaBuffer> buf;
        if (FAILED(api.pMFCreateMemoryBuffer(frameBytes, &buf)) || !buf) {
            error = "MFCreateMemoryBuffer failed";
            return -4;
        }
        BYTE *dst = nullptr;
        if (FAILED(buf->Lock(&dst, nullptr, nullptr)) || !dst) {
            error = "IMFMediaBuffer::Lock failed";
            return -4;
        }
        const uint8_t *bgra = kPalette[fi % 6u];
        const size_t pxCount = size_t(w) * size_t(h);
        for (size_t i = 0; i < pxCount; ++i) {
            dst[i * 4u + 0u] = bgra[0];
            dst[i * 4u + 1u] = bgra[1];
            dst[i * 4u + 2u] = bgra[2];
            dst[i * 4u + 3u] = bgra[3];
        }
        buf->Unlock();
        buf->SetCurrentLength(frameBytes);

        ComPtr<IMFSample> sample;
        if (FAILED(api.pMFCreateSample(&sample)) || !sample) {
            error = "MFCreateSample failed";
            return -4;
        }
        sample->AddBuffer(buf.Get());
        sample->SetSampleTime(LONGLONG(fi) * frameDur100Ns);
        sample->SetSampleDuration(frameDur100Ns);
        if (FAILED(writer->WriteSample(streamIndex, sample.Get()))) {
            error = "IMFSinkWriter::WriteSample failed";
            return -4;
        }
    }

    if (FAILED(writer->Finalize())) {
        error = "IMFSinkWriter::Finalize failed";
        return -5;
    }
    return 0;
}

} // namespace pe::video_platform
