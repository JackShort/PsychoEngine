#include "device.hpp"
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <wrl/client.h>
#include <dawn/native/D3D12Backend.h>
#include <algorithm>
#include <cmath>
#include <cwchar>
#include <functional>

namespace pe::platform {

using Microsoft::WRL::ComPtr;

namespace {
std::filesystem::path envPathW(const wchar_t *name) {
    DWORD needed = GetEnvironmentVariableW(name, nullptr, 0);
    if (!needed)
        return {};
    std::wstring buf(needed, L'\0');
    DWORD got = GetEnvironmentVariableW(name, buf.data(), needed);
    if (!got || got >= needed)
        return {};
    buf.resize(got);
    return std::filesystem::path(buf);
}

std::wstring utf8ToWide(const uint8_t *data, size_t len) {
    if (!data || !len)
        return {};
    int wlen = MultiByteToWideChar(CP_UTF8, 0, reinterpret_cast<const char *>(data), int(len), nullptr, 0);
    if (wlen <= 0)
        return {};
    std::wstring wide(size_t(wlen), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, reinterpret_cast<const char *>(data), int(len), wide.data(), wlen);
    return wide;
}

std::vector<int> parseVersionParts(const std::wstring &name) {
    std::vector<int> parts;
    int cur = 0;
    bool hasDigit = false;
    for (wchar_t ch : name) {
        if (ch >= L'0' && ch <= L'9') {
            cur = cur * 10 + int(ch - L'0');
            hasDigit = true;
        } else if (ch == L'.') {
            parts.push_back(hasDigit ? cur : 0);
            cur = 0;
            hasDigit = false;
        } else {
            break;
        }
    }
    if (hasDigit)
        parts.push_back(cur);
    return parts;
}

std::vector<std::filesystem::path> candidateDxcDirs(const uint8_t *dxcPath, size_t dxcLen) {
#if defined(_M_ARM64) || defined(__aarch64__)
    constexpr const wchar_t *kArch = L"arm64";
#else
    constexpr const wchar_t *kArch = L"x64";
#endif
    std::vector<std::filesystem::path> out;
    auto pushDir = [&](const std::filesystem::path &dir) {
        if (dir.empty())
            return;
        std::error_code ec;
        if (!std::filesystem::is_directory(dir, ec))
            return;
        if (std::find(out.begin(), out.end(), dir) == out.end())
            out.push_back(dir);
    };

    if (dxcPath && dxcLen) {
        std::filesystem::path p(utf8ToWide(dxcPath, dxcLen));
        std::error_code ec;
        if (std::filesystem::is_regular_file(p, ec))
            p = p.parent_path();
        pushDir(p);
    }

    std::wstring exePath(MAX_PATH, L'\0');
    DWORD got = GetModuleFileNameW(nullptr, exePath.data(), DWORD(exePath.size()));
    if (got > 0 && got < exePath.size()) {
        exePath.resize(got);
        pushDir(std::filesystem::path(exePath).parent_path());
    }

    if (auto envDxc = envPathW(L"PSYCHOENGINE_DXC_DIR"); !envDxc.empty()) {
        pushDir(envDxc);
        pushDir(envDxc / L"bin" / kArch);
        pushDir(envDxc / L"build" / L"native" / L"bin" / kArch);
    }

    if (auto home = envPathW(L"ENGINE_HOME"); !home.empty()) {
        pushDir(home / L"target" / L"native");
    }

    std::wstring found(MAX_PATH, L'\0');
    DWORD n = SearchPathW(nullptr, L"dxcompiler.dll", nullptr, DWORD(found.size()), found.data(), nullptr);
    if (n > 0 && n < found.size()) {
        found.resize(n);
        pushDir(std::filesystem::path(found).parent_path());
    }

    std::vector<std::filesystem::path> sdkRoots;
    if (auto sdkEnv = envPathW(L"WindowsSdkDir"); !sdkEnv.empty())
        sdkRoots.push_back(sdkEnv);
    for (const wchar_t *pf : {L"ProgramFiles(x86)", L"ProgramFiles"}) {
        if (auto base = envPathW(pf); !base.empty())
            sdkRoots.push_back(base / L"Windows Kits" / L"10");
    }
    for (const auto &root : sdkRoots) {
        pushDir(root / L"Redist" / L"D3D" / kArch);
        std::error_code ec;
        const auto binDir = root / L"bin";
        if (!std::filesystem::is_directory(binDir, ec))
            continue;
        std::vector<std::filesystem::path> versions;
        for (const auto &entry : std::filesystem::directory_iterator(binDir, ec)) {
            if (!entry.is_directory(ec))
                continue;
            const auto name = entry.path().filename().wstring();
            if (name.rfind(L"10.", 0) == 0)
                versions.push_back(entry.path());
        }
        std::sort(versions.begin(), versions.end(), [](const auto &a, const auto &b) {
            return parseVersionParts(a.filename().wstring()) > parseVersionParts(b.filename().wstring());
        });
        for (const auto &ver : versions)
            pushDir(ver / kArch);
    }

    // Modern Windows 10/11 includes a self-signing DXC in Edge WebView2 under System32.
    std::wstring sysDir(MAX_PATH, L'\0');
    UINT sysLen = GetSystemDirectoryW(sysDir.data(), UINT(sysDir.size()));
    if (sysLen > 0 && sysLen < sysDir.size()) {
        sysDir.resize(sysLen);
        pushDir(std::filesystem::path(sysDir) / L"Microsoft-Edge-WebView");
    }
    return out;
}

// The version in the resources of a mapped file (resource 1 of the type 16, a version). Reads one
// page or two of it.
bool dxcNewEnough(HMODULE file) {
    static constexpr uint8_t kVsFixedInfo[8] = {
        0xbd, 0x04, 0xef, 0xfe, 0x00, 0x00, 0x01, 0x00,
    };
    const auto found = FindResourceW(file, MAKEINTRESOURCEW(1), MAKEINTRESOURCEW(16));
    const auto loaded = found ? LoadResource(file, found) : nullptr;
    const auto *raw = loaded ? static_cast<const uint8_t *>(LockResource(loaded)) : nullptr;
    if (!raw)
        return false;
    const auto *end = raw + SizeofResource(file, found);
    const auto *info = std::search(raw, end, std::begin(kVsFixedInfo), std::end(kVsFixedInfo));
    if (end - info < 16)
        return false;
    uint32_t high = 0;
    std::memcpy(&high, info + 8, sizeof(high));
    const uint32_t major = high >> 16;
    const uint32_t minor = high & 0xffffu;
    return (major == 1 && minor >= 7) || (major >= 2 && major < 10);
}

bool inspectDxc(const std::filesystem::path &compiler) {
    // Dawn requires IDxcCompiler3 AND DXC >= 1.7 (DXC 1.5 from SDK 10.0.19041 lacks
    // IDxcCompiler3; DXC 1.6 from SDK 10.0.22621 fails CompileShaderDXC with E_FAIL).
    static constexpr uint8_t kIidDxcCompiler3[16] = {
        0x87, 0x46, 0x8b, 0x22, 0x6a, 0x5a, 0x30, 0x47,
        0x90, 0x0c, 0x97, 0x02, 0xb2, 0x20, 0x3f, 0x54,
    };
    std::error_code ec;
    const auto size = std::filesystem::file_size(compiler, ec);
    if (ec || size < 0x1000 || size > 128 * 1024 * 1024)
        return false;
    // As data: nothing of it runs, and only the pages that are looked at are read.
    const auto file = LoadLibraryExW(compiler.c_str(), nullptr, LOAD_LIBRARY_AS_DATAFILE);
    if (!file)
        return false;
    bool good = dxcNewEnough(file);
    if (good) {
        // The low bits of the handle say that it is data. The file starts at the address without them.
        const auto *raw = reinterpret_cast<const uint8_t *>(uintptr_t(file) & ~uintptr_t(3));
        const std::boyer_moore_horspool_searcher id(std::begin(kIidDxcCompiler3), std::end(kIidDxcCompiler3));
        good = std::search(raw, raw + size, id) != raw + size;
    }
    FreeLibrary(file);
    return good;
}

// Each start of a device asks for the same few folders twice.
bool dirHasDxc(const std::filesystem::path &dir) {
    static std::mutex lock;
    static std::unordered_map<std::wstring, bool> known;
    const auto compiler = dir / L"dxcompiler.dll";
    std::error_code ec;
    if (!std::filesystem::is_regular_file(compiler, ec))
        return false;
    Lock guard(lock);
    const auto [entry, fresh] = known.try_emplace(compiler.wstring(), false);
    if (fresh)
        entry->second = inspectDxc(compiler);
    return entry->second;
}

ComPtr<IDXGIAdapter3> findDxgiAdapter(const Context &c) {
    ComPtr<IDXGIFactory4> factory;
    if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))) || !factory)
        return nullptr;

    if (c.info.backend == 4 && c.device) {
        if (auto d3d12Dev = dawn::native::d3d12::GetD3D12Device(c.device.Get())) {
            LUID luid = d3d12Dev->GetAdapterLuid();
            ComPtr<IDXGIAdapter3> adapter3;
            if (SUCCEEDED(factory->EnumAdapterByLuid(luid, IID_PPV_ARGS(&adapter3))) && adapter3)
                return adapter3;
        }
    }

    for (UINT i = 0;; ++i) {
        ComPtr<IDXGIAdapter1> adapter1;
        if (factory->EnumAdapters1(i, &adapter1) == DXGI_ERROR_NOT_FOUND)
            break;
        DXGI_ADAPTER_DESC1 desc{};
        if (FAILED(adapter1->GetDesc1(&desc)))
            continue;
        if (desc.VendorId == c.info.vendor && desc.DeviceId == c.info.device) {
            ComPtr<IDXGIAdapter3> adapter3;
            if (SUCCEEDED(adapter1.As(&adapter3)) && adapter3)
                return adapter3;
        }
    }
    return nullptr;
}
// Canonical cross-platform CS_* color-space enum (shared 1:1 with ffi/wgpu/raw.blood):
//   0 = CS_SRGB                 (SDR sRGB Rec.709 G22 P709)
//   1 = CS_DISPLAY_P3           (Extended Display-P3 / scRGB G10 P709)
//   2 = CS_EXTENDED_SRGB_LINEAR (Extended Linear sRGB / scRGB G10 P709)
//   3 = CS_HDR10_PQ_REC2020     (HDR10 Rec.2020 PQ ST.2084 G2084 P2020)
//   4 = CS_HLG_REC2020          (ITU-R BT.2100 HLG Rec.2020)
constexpr U kCsSrgb = 0u;
constexpr U kCsDisplayP3 = 1u;
constexpr U kCsExtendedSrgbLinear = 2u;
constexpr U kCsHdr10PqRec2020 = 3u;
constexpr U kCsHlgRec2020 = 4u;

struct Win32SurfaceState {
    HWND hwnd = nullptr;
    U space = kCsSrgb;
    float minNits = 0.001f;
    float maxNits = 1000.0f;
    float maxCll = 1000.0f;
    float maxFall = 400.0f;
    float paperWhiteNits = 203.0f;
    ComPtr<IDXGISwapChain4> swapChain;
};

std::mutex &win32SurfaceRegistryLock() {
    static std::mutex m;
    return m;
}

std::unordered_map<WGPUSurface, Win32SurfaceState> &win32SurfaceRegistry() {
    static std::unordered_map<WGPUSurface, Win32SurfaceState> map;
    return map;
}

// Builds DXGI_HDR_METADATA_HDR10 with ITU-R BT.2020 primaries + CIE D65 white point.
// DXGI units: primaries/white normalized by 50000 (0.00002/unit), MaxMasteringLuminance in 1 nit,
// MinMasteringLuminance in 0.0001 nit, MaxCLL/MaxFALL in 1 nit.
DXGI_HDR_METADATA_HDR10 buildDxgiHdr10Metadata(float minNits, float maxNits, float maxCll, float maxFall) {
    DXGI_HDR_METADATA_HDR10 meta{};
    meta.RedPrimary[0] = 35400u;   // 0.708
    meta.RedPrimary[1] = 14600u;   // 0.292
    meta.GreenPrimary[0] = 8500u;  // 0.170
    meta.GreenPrimary[1] = 39850u; // 0.797
    meta.BluePrimary[0] = 6550u;   // 0.131
    meta.BluePrimary[1] = 2300u;   // 0.046
    meta.WhitePoint[0] = 15635u;   // 0.3127 (D65)
    meta.WhitePoint[1] = 16450u;   // 0.3290 (D65)
    const float clampedMax = std::clamp(std::isfinite(maxNits) ? maxNits : 1000.0f, 100.0f, 10000.0f);
    const float clampedMin = std::clamp(std::isfinite(minNits) ? minNits : 0.001f, 0.0001f, 5.0f);
    const float clampedCll = std::clamp(std::isfinite(maxCll) ? maxCll : clampedMax, 100.0f, 10000.0f);
    const float clampedFall = std::clamp(std::isfinite(maxFall) ? maxFall : 400.0f, 50.0f, clampedCll);
    meta.MaxMasteringLuminance = static_cast<UINT>(std::lround(clampedMax));
    meta.MinMasteringLuminance = static_cast<UINT>(std::lround(double(clampedMin) * 10000.0));
    meta.MaxContentLightLevel = static_cast<UINT16>(std::lround(clampedCll));
    meta.MaxFrameAverageLightLevel = static_cast<UINT16>(std::lround(clampedFall));
    return meta;
}

ComPtr<IDXGIOutput6> findDxgiOutput6(const Context &c, HWND hwnd) {
    auto adapter3 = findDxgiAdapter(c);
    if (!adapter3)
        return nullptr;
    HMONITOR targetMon = hwnd ? MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) : nullptr;
    ComPtr<IDXGIOutput6> fallback;
    for (UINT i = 0;; ++i) {
        ComPtr<IDXGIOutput> output;
        if (adapter3->EnumOutputs(i, &output) == DXGI_ERROR_NOT_FOUND)
            break;
        ComPtr<IDXGIOutput6> output6;
        if (FAILED(output.As(&output6)) || !output6)
            continue;
        if (!fallback)
            fallback = output6;
        if (targetMon) {
            DXGI_OUTPUT_DESC1 desc1{};
            if (SUCCEEDED(output6->GetDesc1(&desc1)) && desc1.Monitor == targetMon)
                return output6;
        }
    }
    return fallback;
}

float queryWindowsSdrWhiteNits(const wchar_t *deviceName) {
#if defined(DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL)
    if (!deviceName || !*deviceName)
        return 0.0f;
    UINT32 pathCount = 0;
    UINT32 modeCount = 0;
    if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &pathCount, &modeCount) != ERROR_SUCCESS ||
        !pathCount)
        return 0.0f;
    std::vector<DISPLAYCONFIG_PATH_INFO> paths(pathCount);
    std::vector<DISPLAYCONFIG_MODE_INFO> modes(modeCount);
    if (QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &pathCount, paths.data(), &modeCount, modes.data(), nullptr) !=
        ERROR_SUCCESS)
        return 0.0f;
    for (UINT32 i = 0; i < pathCount; ++i) {
        DISPLAYCONFIG_SOURCE_DEVICE_NAME srcName{};
        srcName.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        srcName.header.size = sizeof(srcName);
        srcName.header.adapterId = paths[i].sourceInfo.adapterId;
        srcName.header.id = paths[i].sourceInfo.id;
        if (DisplayConfigGetDeviceInfo(&srcName.header) != ERROR_SUCCESS)
            continue;
        if (std::wcscmp(srcName.viewGdiDeviceName, deviceName) != 0)
            continue;
        DISPLAYCONFIG_SDR_WHITE_LEVEL sdr{};
        sdr.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
        sdr.header.size = sizeof(sdr);
        sdr.header.adapterId = paths[i].targetInfo.adapterId;
        sdr.header.id = paths[i].targetInfo.id;
        if (DisplayConfigGetDeviceInfo(&sdr.header) == ERROR_SUCCESS && sdr.SDRWhiteLevel > 0u) {
            return std::clamp((static_cast<float>(sdr.SDRWhiteLevel) / 1000.0f) * 80.0f, 80.0f, 480.0f);
        }
    }
#else
    (void)deviceName;
#endif
    return 0.0f;
}

bool applyDxgiSwapChainHdr(IDXGISwapChain4 *swapChain, U space, const DXGI_HDR_METADATA_HDR10 &meta,
                           std::string &error) {
    if (!swapChain)
        return true;
    const bool isHdr10OrHlg = (space == kCsHdr10PqRec2020 || space == kCsHlgRec2020);
    const bool isExtendedLinear = (space == kCsDisplayP3 || space == kCsExtendedSrgbLinear);
    const DXGI_COLOR_SPACE_TYPE cs = isHdr10OrHlg       ? DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
                                     : isExtendedLinear ? DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709
                                                        : DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
    UINT support = 0u;
    if (FAILED(swapChain->CheckColorSpaceSupport(cs, &support)) ||
        !(support & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT)) {
        error = "DXGI swapchain does not support requested HDR/EDR color space";
        return false;
    }
    if (FAILED(swapChain->SetColorSpace1(cs))) {
        error = "IDXGISwapChain4::SetColorSpace1 failed";
        return false;
    }
    if (isHdr10OrHlg) {
        DXGI_HDR_METADATA_HDR10 copy = meta;
        if (FAILED(swapChain->SetHDRMetaData(DXGI_HDR_METADATA_TYPE_HDR10, sizeof(copy), &copy))) {
            error = "IDXGISwapChain4::SetHDRMetaData(HDR10) failed";
            return false;
        }
    } else if (isExtendedLinear) {
        DXGI_HDR_METADATA_HDR10 copy = meta;
        (void)swapChain->SetHDRMetaData(DXGI_HDR_METADATA_TYPE_HDR10, sizeof(copy), &copy);
    } else {
        (void)swapChain->SetHDRMetaData(DXGI_HDR_METADATA_TYPE_NONE, 0u, nullptr);
    }
    return true;
}
} // namespace

void withAutoreleasePool(void (*fn)(void *), void *ctx) {
    fn(ctx);
}

std::vector<BackendType> preferredBackends(U mask, U, std::string &error) {
    const U effective = mask ? mask : 7u;
    std::vector<BackendType> out;
    if (effective & 4u)
        out.push_back(BackendType::D3D12);
    if (effective & 1u)
        out.push_back(BackendType::Vulkan);
    if (out.empty())
        error = "Windows requires D3D12 or Vulkan backend";
    return out;
}

Surface createSurface(const Instance &instance, U kind, Q handleA, Q handleB, std::string &error) {
    if (kind != 2 || !handleA) {
        error = "Expected a Win32 HWND";
        return nullptr;
    }
    HWND hwnd = reinterpret_cast<HWND>(uintptr_t(handleA));
    SurfaceSourceWindowsHWND source{};
    source.hwnd = reinterpret_cast<void *>(hwnd);
    source.hinstance =
        handleB ? reinterpret_cast<void *>(uintptr_t(handleB)) : static_cast<void *>(GetModuleHandleW(nullptr));
    SurfaceDescriptor d{};
    d.nextInChain = &source;
    auto surface = instance.CreateSurface(&d);
    if (!surface) {
        error = "Win32 surface creation failed";
        return nullptr;
    }
    Lock g(win32SurfaceRegistryLock());
    Win32SurfaceState st{};
    st.hwnd = hwnd;
    win32SurfaceRegistry()[surface.Get()] = std::move(st);
    return surface;
}

void attachDxgiSwapChain(WGPUSurface surface, IDXGISwapChain4 *swapChain) {
    if (!surface)
        return;
    Lock g(win32SurfaceRegistryLock());
    win32SurfaceRegistry()[surface].swapChain = swapChain;
}

int querySurfaceHdr(const Context &c, SurfaceHdr *out) {
    if (!out)
        return -1;
    *out = {};
    bool supportsRgba16f = false;
    bool supportsRgb10a2 = false;
    HWND hwnd = nullptr;
    if (c.surface) {
        SurfaceCapabilities caps{};
        if (c.surface.GetCapabilities(c.adapter, &caps) != Status::Success)
            return -2;
        for (size_t i = 0; i < caps.presentModeCount; ++i) {
            auto m = caps.presentModes[i];
            out->present |= m == PresentMode::Fifo        ? 1u
                            : m == PresentMode::Immediate ? 2u
                            : m == PresentMode::Mailbox   ? 4u
                                                          : 8u;
        }
        for (size_t i = 0; i < caps.formatCount; ++i) {
            if (caps.formats[i] == TextureFormat::RGBA16Float)
                supportsRgba16f = true;
            if (caps.formats[i] == TextureFormat::RGB10A2Unorm)
                supportsRgb10a2 = true;
        }
        Lock g(win32SurfaceRegistryLock());
        auto it = win32SurfaceRegistry().find(c.surface.Get());
        if (it != win32SurfaceRegistry().end())
            hwnd = it->second.hwnd;
    } else {
        out->present = 1u;
        supportsRgba16f = true;
        supportsRgb10a2 = true;
    }

    auto output6 = findDxgiOutput6(c, hwnd);
    if (!output6) {
        if (supportsRgba16f)
            out->extended |= 1u | 2u;
        if (supportsRgb10a2)
            out->extended |= 4u | 8u;
        out->coarse = 0u;
        return 0;
    }

    DXGI_OUTPUT_DESC1 desc1{};
    if (FAILED(output6->GetDesc1(&desc1))) {
        out->coarse = 0u;
        return 0;
    }

    const bool isHdr = (desc1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
    if (supportsRgba16f)
        out->extended |= 1u | 2u; // Extended Display-P3 + scRGB G10 P709 (CS_DISPLAY_P3 / CS_EXTENDED_SRGB_LINEAR)
    if (supportsRgb10a2 || isHdr)
        out->extended |= 4u | 8u; // HDR10 Rec.2020 PQ (CS_HDR10_PQ_REC2020) + HLG (CS_HLG_REC2020)

    out->coarse = isHdr ? 2u : 1u;
    const float reportedWhite = queryWindowsSdrWhiteNits(desc1.DeviceName);
    const float paperWhite = reportedWhite > 0.0f ? reportedWhite : (isHdr ? 203.0f : 80.0f);
    const float peakNits =
        (isHdr && desc1.MaxLuminance > 0.0f) ? std::clamp(desc1.MaxLuminance, paperWhite, 10000.0f) : 100.0f;
    const float headroom = isHdr ? std::clamp(peakNits / std::max(paperWhite, 80.0f), 1.0f, 64.0f) : 1.0f;

    out->white = paperWhite;
    out->peak = peakNits;
    out->headroom = headroom;
    out->potential = headroom;
    out->current = headroom;
    return 0;
}

int configureSurface(Context &c, const SurfaceCfg &cfg, std::string &error) {
    std::lock_guard guard(c.lock);
    if (!cfg.width || !cfg.height || cfg.width > c.limits.maxTextureDimension2D ||
        cfg.height > c.limits.maxTextureDimension2D) {
        error = "surface dimensions exceed GPU capabilities";
        return c.fail(error);
    }

    TextureFormat requested = pe::format(cfg.format, c.format);
    if ((cfg.space == kCsDisplayP3 || cfg.space == kCsExtendedSrgbLinear) &&
        requested != TextureFormat::RGBA16Float)
        requested = TextureFormat::RGBA16Float;
    else if ((cfg.space == kCsHdr10PqRec2020 || cfg.space == kCsHlgRec2020) &&
             requested != TextureFormat::RGB10A2Unorm && requested != TextureFormat::RGBA16Float)
        requested = TextureFormat::RGB10A2Unorm;
    if (requested == TextureFormat::Undefined) {
        error = "unsupported surface format";
        return c.fail(error);
    }

    c.width = cfg.width;
    c.height = cfg.height;
    c.image = nullptr;
    c.window = nullptr;
    auto usage = TextureUsage(cfg.usage) | TextureUsage::RenderAttachment;
    TextureFormat selected = requested;

    if (!c.surface) {
        TextureDescriptor d{};
        d.label = "Headless screen";
        d.format = selected;
        d.size = {c.width, c.height, 1};
        d.usage = usage | TextureUsage::CopySrc | TextureUsage::TextureBinding;
        c.image = c.device.CreateTexture(&d);
        if (c.image)
            c.window = c.image.CreateView();
        c.configured = bool(c.window);
    } else {
        SurfaceCapabilities caps{};
        if (c.surface.GetCapabilities(c.adapter, &caps) != Status::Success || !caps.formatCount) {
            error = "surface capabilities unavailable";
            return c.fail(error);
        }
        auto hasFmt = [&](TextureFormat fmt) {
            return std::find(caps.formats, caps.formats + caps.formatCount, fmt) !=
                   caps.formats + caps.formatCount;
        };
        if (!hasFmt(selected)) {
            if ((cfg.space == kCsHdr10PqRec2020 || cfg.space == kCsHlgRec2020) &&
                hasFmt(TextureFormat::RGBA16Float))
                selected = TextureFormat::RGBA16Float;
            else if ((cfg.space == kCsDisplayP3 || cfg.space == kCsExtendedSrgbLinear) &&
                     hasFmt(TextureFormat::RGBA16Float))
                selected = TextureFormat::RGBA16Float;
            else
                selected = caps.formats[0];
        }

        SurfaceConfiguration sc{};
        sc.width = c.width;
        sc.height = c.height;
        sc.device = c.device;
        sc.format = selected;
        sc.usage = usage | (caps.usages & TextureUsage::CopySrc);
        auto mode = cfg.present == 1u   ? PresentMode::Immediate
                    : cfg.present == 2u ? PresentMode::Mailbox
                    : cfg.present == 3u ? PresentMode::FifoRelaxed
                                        : PresentMode::Fifo;
        if (std::find(caps.presentModes, caps.presentModes + caps.presentModeCount, mode) !=
            caps.presentModes + caps.presentModeCount)
            sc.presentMode = mode;
        auto alpha = cfg.alpha == 1u   ? CompositeAlphaMode::Opaque
                     : cfg.alpha == 2u ? CompositeAlphaMode::Premultiplied
                                       : CompositeAlphaMode::Auto;
        if (alpha != CompositeAlphaMode::Auto &&
            std::find(caps.alphaModes, caps.alphaModes + caps.alphaModeCount, alpha) !=
                caps.alphaModes + caps.alphaModeCount)
            sc.alphaMode = alpha;
        else
            sc.alphaMode = CompositeAlphaMode::Auto;
        c.surface.Configure(&sc);
        c.configured = true;

        Win32SurfaceState st{};
        {
            Lock g(win32SurfaceRegistryLock());
            auto &entry = win32SurfaceRegistry()[c.surface.Get()];
            entry.space = cfg.space;
            if (auto out6 = findDxgiOutput6(c, entry.hwnd)) {
                DXGI_OUTPUT_DESC1 desc1{};
                if (SUCCEEDED(out6->GetDesc1(&desc1))) {
                    if (desc1.MaxLuminance >= 100.0f)
                        entry.maxNits = desc1.MaxLuminance;
                    if (desc1.MinLuminance > 0.0f && desc1.MinLuminance <= 5.0f)
                        entry.minNits = desc1.MinLuminance;
                    if (desc1.MaxFullFrameLuminance >= 50.0f)
                        entry.maxFall = desc1.MaxFullFrameLuminance;
                }
            }
            st = entry;
        }
        if (st.swapChain) {
            const auto meta = buildDxgiHdr10Metadata(st.minNits, st.maxNits, st.maxCll, st.maxFall);
            if (!applyDxgiSwapChainHdr(st.swapChain.Get(), st.space, meta, error))
                return c.fail(error);
        }
    }

    c.format = selected;
    return c.configured ? 0 : c.fail("unable to configure screen");
}

int applyHdr10Metadata(const Context &c, float minNits, float maxNits, float maxCll, float maxFall,
                       float paperWhiteNits) {
    if (!c.surface)
        return -2;
    Win32SurfaceState st{};
    {
        Lock g(win32SurfaceRegistryLock());
        auto it = win32SurfaceRegistry().find(c.surface.Get());
        if (it == win32SurfaceRegistry().end())
            return -2;
        it->second.minNits = std::clamp(std::isfinite(minNits) ? minNits : 0.001f, 0.0001f, 5.0f);
        it->second.maxNits = std::clamp(std::isfinite(maxNits) ? maxNits : 1000.0f, 100.0f, 10000.0f);
        it->second.maxCll = std::clamp(std::isfinite(maxCll) ? maxCll : it->second.maxNits, 100.0f, 10000.0f);
        it->second.maxFall = std::clamp(std::isfinite(maxFall) ? maxFall : 400.0f, 50.0f, it->second.maxCll);
        it->second.paperWhiteNits =
            std::clamp(std::isfinite(paperWhiteNits) ? paperWhiteNits : 203.0f, 80.0f, 400.0f);
        st = it->second;
    }
    if (st.swapChain) {
        std::string err;
        const auto meta = buildDxgiHdr10Metadata(st.minNits, st.maxNits, st.maxCll, st.maxFall);
        if (!applyDxgiSwapChainHdr(st.swapChain.Get(), st.space, meta, err))
            return -2;
    }
    return 0;
}

std::vector<std::string> runtimeSearchPaths(const uint8_t *dxcPath, size_t dxcLen) {
    auto toUtf8Dir = [](const std::filesystem::path &dir) -> std::string {
        if (dir.empty())
            return {};
        std::wstring w = dir.wstring();
        if (!w.empty() && w.back() != L'\\' && w.back() != L'/')
            w.push_back(L'\\');
        int len = WideCharToMultiByte(CP_UTF8, 0, w.c_str(), int(w.size()), nullptr, 0, nullptr, nullptr);
        if (len <= 0)
            return {};
        std::string out(size_t(len), '\0');
        WideCharToMultiByte(CP_UTF8, 0, w.c_str(), int(w.size()), out.data(), len, nullptr, nullptr);
        return out;
    };
    std::vector<std::string> dirs;
    auto pushUnique = [&](std::string d) {
        if (!d.empty() && std::find(dirs.begin(), dirs.end(), d) == dirs.end())
            dirs.push_back(std::move(d));
    };
    // Put only directories with a Dawn-compatible DXC (>= 1.7) into additionalRuntimeSearchPaths
    // so Dawn never picks up an older DXC 1.5/1.6 DLL ahead of a working one.
    const auto candidates = candidateDxcDirs(dxcPath, dxcLen);
    for (const auto &dir : candidates) {
        if (dirHasDxc(dir))
            pushUnique(toUtf8Dir(dir));
    }
    std::wstring sysDir(MAX_PATH, L'\0');
    UINT sysLen = GetSystemDirectoryW(sysDir.data(), UINT(sysDir.size()));
    if (sysLen > 0 && sysLen < sysDir.size()) {
        sysDir.resize(sysLen);
        pushUnique(toUtf8Dir(std::filesystem::path(sysDir)));
    }
    return dirs;
}

bool prepareD3D12Compiler(U dx12Compiler, const uint8_t *dxcPath, size_t dxcLen) {
    if (dx12Compiler == 0)
        return false; // DX12_FXC explicitly requested
    // Pre-load dxil.dll before dxcompiler.dll so DXC < 1.8.2505 finds its
    // validator even when dxil.dll is not on PATH or beside the test executable.
    auto tryDir = [](const std::filesystem::path &dir) -> bool {
        if (!dirHasDxc(dir))
            return false;
        std::error_code ec;
        const auto compiler = dir / L"dxcompiler.dll";
        const auto dxil = dir / L"dxil.dll";
        if (std::filesystem::is_regular_file(dxil, ec))
            LoadLibraryW(dxil.c_str());
        return LoadLibraryW(compiler.c_str()) != nullptr;
    };
    for (const auto &dir : candidateDxcDirs(dxcPath, dxcLen)) {
        if (tryDir(dir))
            return true;
    }
    if (GetModuleHandleW(L"dxcompiler.dll"))
        return true;
    return false;
}

U cardKind(wgpu::AdapterType type, const Adapter &) {
    switch (type) {
    case wgpu::AdapterType::DiscreteGPU:
        return 1;
    case wgpu::AdapterType::IntegratedGPU:
        return 3;
    case wgpu::AdapterType::CPU:
        return 4;
    default:
        return 0;
    }
}

int queryCardMemory(const Context &c, CardMemory *out) {
    auto adapter3 = findDxgiAdapter(c);
    if (!adapter3)
        return -2;
    DXGI_QUERY_VIDEO_MEMORY_INFO memInfo{};
    if (FAILED(adapter3->QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &memInfo)))
        return -2;
    DXGI_ADAPTER_DESC1 desc{};
    Q own = 0;
    if (SUCCEEDED(adapter3->GetDesc1(&desc)))
        own = static_cast<Q>(desc.DedicatedVideoMemory);
    const Q budget = static_cast<Q>(memInfo.Budget);
    const Q used = static_cast<Q>(memInfo.CurrentUsage);
    // An integrated card has little dedicated video memory; its local segment
    // budget reflects the host memory available to it.
    const Q total = (c.info.kind == 1 && own > 0) ? own : budget;
    *out = {total, budget, used, c.info.kind, 3u, 1u, 1u, 1u, 0u};
    return 0;
}

int dx12RemovedReason(const Context &c, U *outHr) {
    if (c.info.backend != 4 || !c.device)
        return -2;
    auto dev = dawn::native::d3d12::GetD3D12Device(c.device.Get());
    if (!dev)
        return -2;
    *outHr = static_cast<U>(dev->GetDeviceRemovedReason());
    return 0;
}

int dx12RemoveDevice(const Context &c) {
    if (c.info.backend != 4 || !c.device)
        return -2;
    auto dev = dawn::native::d3d12::GetD3D12Device(c.device.Get());
    if (!dev)
        return -2;
    ComPtr<ID3D12Device5> dev5;
    if (FAILED(dev.As(&dev5)) || !dev5)
        return -2;
    dev5->RemoveDevice();
    return 0;
}

std::filesystem::path cacheDirectory() {
    if (auto local = envPathW(L"LOCALAPPDATA"); !local.empty())
        return local / L"PsychoEngine" / L"dawn-cache";
    if (auto tmp = envPathW(L"TEMP"); !tmp.empty())
        return tmp / L"PsychoEngine" / L"dawn-cache";
    return {};
}

bool atomicRename(const std::filesystem::path &from, const std::filesystem::path &to) {
    return MoveFileExW(from.c_str(), to.c_str(), MOVEFILE_REPLACE_EXISTING) != 0;
}

U queryUpscalerFeatures(const Context &) {
    return 0;
}

bool createNativeUpscaler(Context &, UpscalerResource &, std::string &) {
    return false;
}

int dispatchNativeUpscaler(Job &, UpscalerResource &, const Texture &, const Texture &, const Texture &,
                           const Texture &, const Texture &, float, float, bool, float) {
    return -1;
}

} // namespace pe::platform

extern "C" {

PE_WGPU_EXPORT int pe_wgpu_surface_configure_hdr(pe::Q id, const pe::SurfaceCfg *cfg) {
    auto c = pe::find(id);
    if (!c || !cfg)
        return -1;
    std::string err;
    return pe::platform::configureSurface(*c, *cfg, err) ? -2 : 0;
}

PE_WGPU_EXPORT int pe_wgpu_surface_query_hdr(pe::Q id, pe::SurfaceHdr *out) {
    auto c = pe::find(id);
    if (!c || !out)
        return -1;
    return pe::platform::querySurfaceHdr(*c, out);
}

PE_WGPU_EXPORT int pe_wgpu_surface_set_hdr10_metadata(pe::Q id, float minNits, float maxNits, float maxCll,
                                                      float maxFall, float paperWhiteNits) {
    auto c = pe::find(id);
    if (!c)
        return -1;
    return pe::platform::applyHdr10Metadata(*c, minNits, maxNits, maxCll, maxFall, paperWhiteNits);
}

} // extern "C"

#if defined(_MSVC_STL_UPDATE) && _MSVC_STL_UPDATE <= 202503L
// Official prebuilt Dawn Windows archives are compiled with newer MSVC STL toolsets
// that emit calls to vectorized algorithm helpers added after VS 2022 17.14 (202503L).
// Provide exact fallbacks when compiling/linking against VS 2022 <= 17.14.
extern "C" {
const void *__stdcall __std_min_element_1u(const void *first, const void *last) noexcept {
    return std::min_element(static_cast<const uint8_t *>(first), static_cast<const uint8_t *>(last));
}
const void *__stdcall __std_min_element_4u(const void *first, const void *last) noexcept {
    return std::min_element(static_cast<const uint32_t *>(first), static_cast<const uint32_t *>(last));
}
const void *__stdcall __std_min_element_8u(const void *first, const void *last) noexcept {
    return std::min_element(static_cast<const uint64_t *>(first), static_cast<const uint64_t *>(last));
}
const void *__stdcall __std_max_element_4u(const void *first, const void *last) noexcept {
    return std::max_element(static_cast<const uint32_t *>(first), static_cast<const uint32_t *>(last));
}
void *__stdcall __std_unique_4(void *first, void *last) noexcept {
    return std::unique(static_cast<uint32_t *>(first), static_cast<uint32_t *>(last));
}
void *__stdcall __std_unique_8(void *first, void *last) noexcept {
    return std::unique(static_cast<uint64_t *>(first), static_cast<uint64_t *>(last));
}
void __stdcall __std_rotate(void *first, void *mid, void *last) noexcept {
    std::rotate(static_cast<uint8_t *>(first), static_cast<uint8_t *>(mid), static_cast<uint8_t *>(last));
}
size_t __stdcall __std_find_first_not_of_trivial_pos_1(const void *haystack, size_t haystackLen,
                                                       const void *needle, size_t needleLen) noexcept {
    const auto *h = static_cast<const uint8_t *>(haystack);
    const auto *n = static_cast<const uint8_t *>(needle);
    bool present[256]{};
    for (size_t i = 0; i < needleLen; ++i)
        present[n[i]] = true;
    for (size_t i = 0; i < haystackLen; ++i) {
        if (!present[h[i]])
            return i;
    }
    return static_cast<size_t>(-1);
}
} // extern "C"
#endif

