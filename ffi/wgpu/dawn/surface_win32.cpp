#include "device.hpp"
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <wrl/client.h>
#include <dawn/native/D3D12Backend.h>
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
    SurfaceSourceWindowsHWND source{};
    source.hwnd = reinterpret_cast<void *>(uintptr_t(handleA));
    source.hinstance =
        handleB ? reinterpret_cast<void *>(uintptr_t(handleB)) : static_cast<void *>(GetModuleHandleW(nullptr));
    SurfaceDescriptor d{};
    d.nextInChain = &source;
    auto surface = instance.CreateSurface(&d);
    if (!surface)
        error = "Win32 surface creation failed";
    return surface;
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

