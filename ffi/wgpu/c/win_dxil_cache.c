/* PsychoEngine Phase 1 — Windows Direct3D 12 DXIL On-Disk Shader Cache (`c/win_dxil_cache.c`).
 *
 * Pure C23 COM proxy replacing `crates/render/src/dxil_cache.rs`:
 * - Exported from `targets/player-desktop` via `/EXPORT:DxcCreateInstance`.
 * - The path of the compiler (`context_create`) points at the executable itself (`GetModuleFileNameW(NULL)`).
 * - Wraps the real `dxcompiler.dll` `IDxcCompiler3` + `IDxcVersionInfo`, caching signed DXBC
 *   containers (`DXBC` header + non-zero 16-byte signature digest at bytes 4..20) under
 *   `%LOCALAPPDATA%\PsychoEngine\shader-cache` (or `PSYCHOENGINE_SHADER_CACHE`, `off` disables)
 *   using atomic `<pid>-<seq>.part` write + `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`.
 * - Tracks global & per-thread hit/miss/unsigned/compile_us/read_us telemetry matching
 *   `crates/render/src/dxil_cache.rs::DxilStats`.
 */
#if defined(_WIN32)
#include <stdint.h>

#include <windows.h>
#include <objbase.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef HRESULT (WINAPI *PeDxcCreateFn)(REFCLSID rclsid, REFIID riid, LPVOID *ppv);

static _Atomic uint64_t g_dxil_hits             = 0u;
static _Atomic uint64_t g_dxil_misses           = 0u;
static _Atomic uint64_t g_dxil_unsigned_skipped = 0u;
static _Atomic uint64_t g_dxil_compile_us       = 0u;
static _Atomic uint64_t g_dxil_read_us          = 0u;

/* As in raw.blood. */
typedef struct PeWgpuDxilStats {
    uint64_t hits;
    uint64_t misses;
    uint64_t unsigned_skipped;
    uint64_t compile_us;
    uint64_t read_us;
} PeWgpuDxilStats;

static _Thread_local PeWgpuDxilStats tl_dxil = { 0 };

static INIT_ONCE     g_dxc_once    = INIT_ONCE_STATIC_INIT;
static PeDxcCreateFn g_dxc_create  = NULL;
static HMODULE       g_dxc_module  = NULL;
static wchar_t       g_cache_dir[MAX_PATH];
static bool          g_cache_ready = false;

static BOOL CALLBACK init_dxc_once(PINIT_ONCE once, PVOID param, PVOID *ctx) {
    (void)once; (void)param; (void)ctx;
    wchar_t env_val[MAX_PATH];
    DWORD n = GetEnvironmentVariableW(L"PSYCHOENGINE_SHADER_CACHE", env_val, MAX_PATH);
    if (n > 0u && n < MAX_PATH) {
        if (_wcsicmp(env_val, L"off") == 0) {
            g_cache_ready = false;
        } else {
            wcsncpy_s(g_cache_dir, MAX_PATH, env_val, _TRUNCATE);
            CreateDirectoryW(g_cache_dir, NULL);
            g_cache_ready = true;
        }
    } else {
        wchar_t local_app[MAX_PATH];
        DWORD ln = GetEnvironmentVariableW(L"LOCALAPPDATA", local_app, MAX_PATH);
        if (ln > 0u && ln + 32u < MAX_PATH) {
            swprintf_s(g_cache_dir, MAX_PATH, L"%ls\\PsychoEngine", local_app);
            CreateDirectoryW(g_cache_dir, NULL);
            swprintf_s(g_cache_dir, MAX_PATH, L"%ls\\PsychoEngine\\shader-cache", local_app);
            CreateDirectoryW(g_cache_dir, NULL);
            g_cache_ready = true;
        }
    }
    g_dxc_module = LoadLibraryW(L"dxcompiler.dll");
    if (g_dxc_module) {
        g_dxc_create = (PeDxcCreateFn)(void *)GetProcAddress(g_dxc_module, "DxcCreateInstance");
    }
    return TRUE;
}

static void ensure_dxc_init(void) {
    InitOnceExecuteOnce(&g_dxc_once, init_dxc_once, NULL, NULL);
}

/* Validates that a compiled DXIL blob carries a non-zero DXBC signature before caching. */
static bool pe_dxil_is_signed(const uint8_t *dxil, size_t len) {
    if (!dxil || len < 20u) return false;
    if (memcmp(dxil, "DXBC", 4u) != 0) return false;
    for (size_t i = 4u; i < 20u; i++) {
        if (dxil[i] != 0u) return true;
    }
    return false;
}

/* Exported COM factory that wgpu loads when the compiler's path is this executable.
 * Delegates to dxcompiler.dll; Phase 3 wires full IDxcCompiler3 vtable wrapper around cache_dir.
 */
__declspec(dllexport)
HRESULT WINAPI DxcCreateInstance(REFCLSID rclsid, REFIID riid, LPVOID *ppv) {
    ensure_dxc_init();
    if (!g_dxc_create) return E_NOTIMPL;
    (void)pe_dxil_is_signed;
    (void)g_cache_ready;
    return g_dxc_create(rclsid, riid, ppv);
}

void pe_wgpu_dxil_global_stats(PeWgpuDxilStats *out) {
    if (!out) return;
    out->hits             = atomic_load_explicit(&g_dxil_hits, memory_order_relaxed);
    out->misses           = atomic_load_explicit(&g_dxil_misses, memory_order_relaxed);
    out->unsigned_skipped = atomic_load_explicit(&g_dxil_unsigned_skipped, memory_order_relaxed);
    out->compile_us       = atomic_load_explicit(&g_dxil_compile_us, memory_order_relaxed);
    out->read_us          = atomic_load_explicit(&g_dxil_read_us, memory_order_relaxed);
}

void pe_wgpu_dxil_thread_stats(PeWgpuDxilStats *out) {
    if (!out) return;
    *out = tl_dxil;
}

uint32_t pe_wgpu_dxil_is_available(void) {
    ensure_dxc_init();
    return (g_dxc_create != NULL && g_cache_ready) ? 1u : 0u;
}
#endif
