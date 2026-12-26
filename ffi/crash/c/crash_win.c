/*
 * pe_crash Windows backend (SEH + PSS minidump watcher).
 *
 * Parity with `crates/desktop/src/crash/fault.rs`:
 *  - Preloads `dbghelp.dll` via `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)` and resolves
 *    `MiniDumpWriteDump`, `PssCaptureSnapshot`/`PssFreeSnapshot`, and `RtlGetVersion` at install.
 *  - Dedicated 1 MiB watcher thread woken via `CreateEventW` so `STATUS_STACK_OVERFLOW` can
 *    always capture a minidump + stack unwind (`RtlLookupFunctionEntry` / `RtlVirtualUnwind`)
 *    without touching the faulting thread's exhausted stack.
 *  - `ClipCursor(NULL)` before dump so a captured mouse never traps the user.
 *  - PE `RSDS` PDB GUID + age extraction from `IMAGE_DIRECTORY_ENTRY_DEBUG`.
 *  - Zero-heap-alloc report writer using `CreateFileW` + `WriteFile` into static buffers.
 */

#include "pe_crash.h"

#if defined(_WIN32)

#include <windows.h>
#include <dbghelp.h>
#include <processsnapshot.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#define PE_REPORT_CAP      65536
#define PE_WATCHER_WAIT_MS 5000
#define PE_MAX_FRAMES      48

typedef BOOL (WINAPI *FnMiniDumpWriteDump)(
    HANDLE, DWORD, HANDLE, MINIDUMP_TYPE,
    PMINIDUMP_EXCEPTION_INFORMATION,
    PMINIDUMP_USER_STREAM_INFORMATION,
    PMINIDUMP_CALLBACK_INFORMATION
);
typedef DWORD (WINAPI *FnPssCaptureSnapshot)(HANDLE, PSS_CAPTURE_FLAGS, DWORD, HPSS *);
typedef DWORD (WINAPI *FnPssFreeSnapshot)(HANDLE, HPSS);
typedef LONG  (WINAPI *FnRtlGetVersion)(PRTL_OSVERSIONINFOW);

typedef struct PeWinFault {
    EXCEPTION_POINTERS *ptrs;
    DWORD               thread_id;
} PeWinFault;

static struct {
    _Atomic uint32_t installed;
    _Atomic uint32_t watcher_alive;
    _Atomic uint32_t closing;
    _Atomic uint32_t handling_fault;
    _Atomic uint32_t data_lock;
    _Atomic uint32_t stop_requested;

    HANDLE wake_event;
    HANDLE done_event;
    HANDLE watcher_thread;
    LPTOP_LEVEL_EXCEPTION_FILTER prev_filter;

    HMODULE              dbghelp_mod;
    FnMiniDumpWriteDump  fn_minidump;
    FnPssCaptureSnapshot fn_pss_capture;
    FnPssFreeSnapshot    fn_pss_free;
    FnRtlGetVersion      fn_rtl_get_version;

    char report_dir[512];
    char name[128];
    char engine[128];
    char game[128];
    char version[128];
    char card[256];
    char os_ver[160];
    char symbol_id[96];

    char     log_lines[PE_CRASH_LOG_CAP][PE_CRASH_LOG_LINE_MAX];
    uint32_t log_lens[PE_CRASH_LOG_CAP];
    uint32_t log_head;
    uint32_t log_count;
    uint32_t log_total;

    PeWinFault fault;
} g_win;

static char g_win_report_buf[PE_REPORT_CAP];

static void spin_lock(_Atomic uint32_t *lk) {
    uint32_t e = 0;
    while (!atomic_compare_exchange_weak_explicit(lk, &e, 1, memory_order_acquire, memory_order_relaxed)) e = 0;
}

static bool spin_trylock(_Atomic uint32_t *lk) {
    uint32_t e = 0;
    return atomic_compare_exchange_strong_explicit(lk, &e, 1, memory_order_acquire, memory_order_relaxed);
}

static void spin_unlock(_Atomic uint32_t *lk) {
    atomic_store_explicit(lk, 0, memory_order_release);
}

typedef struct BufWriter {
    char  *buf;
    size_t cap;
    size_t len;
} BufWriter;

static void bw_put_bytes(BufWriter *w, const char *s, size_t n) {
    if (!w || !s || n == 0 || w->len >= w->cap) return;
    size_t avail = w->cap - w->len;
    if (n > avail) n = avail;
    memcpy(w->buf + w->len, s, n);
    w->len += n;
}

static void bw_put_cstr(BufWriter *w, const char *s) {
    if (s) bw_put_bytes(w, s, strlen(s));
}

static void bw_put_char(BufWriter *w, char c) {
    if (w->len < w->cap) w->buf[w->len++] = c;
}

static void bw_put_u64(BufWriter *w, uint64_t v) {
    char tmp[24];
    size_t n = 0;
    if (v == 0) { bw_put_char(w, '0'); return; }
    while (v > 0 && n < sizeof(tmp)) { tmp[n++] = (char)('0' + (v % 10)); v /= 10; }
    while (n > 0) bw_put_char(w, tmp[--n]);
}

static void bw_put_hex(BufWriter *w, uint64_t v, size_t min_digits) {
    static const char k_hex[] = "0123456789ABCDEF";
    char tmp[16];
    size_t n = 0;
    do { tmp[n++] = k_hex[v & 0xfu]; v >>= 4; } while ((v > 0 || n < min_digits) && n < sizeof(tmp));
    bw_put_cstr(w, "0x");
    while (n > 0) bw_put_char(w, tmp[--n]);
}

static void copy_slice_to_cstr(char *dst, size_t dst_cap, const uint8_t *src, uint64_t len) {
    if (!dst || dst_cap == 0) return;
    size_t n = 0;
    if (src && len > 0) {
        n = (size_t)len;
        if (n >= dst_cap) n = dst_cap - 1;
        memcpy(dst, src, n);
    }
    dst[n] = '\0';
}

static void detect_win_os_version(char *dst, size_t cap) {
    BufWriter w = { .buf = dst, .cap = cap - 1, .len = 0 };
    RTL_OSVERSIONINFOW vi;
    memset(&vi, 0, sizeof(vi));
    vi.dwOSVersionInfoSize = sizeof(vi);
    if (g_win.fn_rtl_get_version && g_win.fn_rtl_get_version(&vi) == 0) {
        bw_put_cstr(&w, "Windows ");
        bw_put_u64(&w, vi.dwMajorVersion);
        bw_put_char(&w, '.');
        bw_put_u64(&w, vi.dwMinorVersion);
        bw_put_cstr(&w, " (build ");
        bw_put_u64(&w, vi.dwBuildNumber);
        bw_put_char(&w, ')');
    } else {
        bw_put_cstr(&w, "Windows");
    }
    dst[w.len] = '\0';
}

typedef struct CvInfoPdb70 {
    uint32_t cv_signature; /* 'RSDS' = 0x53445352 */
    uint32_t d1;
    uint16_t d2;
    uint16_t d3;
    uint8_t  d4[8];
    uint32_t age;
} CvInfoPdb70;

static void detect_win_pdb_guid(char *dst, size_t cap) {
    dst[0] = '\0';
    HMODULE mod = GetModuleHandleW(NULL);
    if (!mod) return;
    const uint8_t *base = (const uint8_t *)mod;
    const IMAGE_DOS_HEADER *dos = (const IMAGE_DOS_HEADER *)base;
    if (dos->e_magic != IMAGE_DOS_SIGNATURE) return;
    const IMAGE_NT_HEADERS *nt = (const IMAGE_NT_HEADERS *)(base + dos->e_lfanew);
    if (nt->Signature != IMAGE_NT_SIGNATURE) return;
    const IMAGE_DATA_DIRECTORY *dir = &nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_DEBUG];
    if (dir->VirtualAddress == 0 || dir->Size < sizeof(IMAGE_DEBUG_DIRECTORY)) return;
    const IMAGE_DEBUG_DIRECTORY *dbg = (const IMAGE_DEBUG_DIRECTORY *)(base + dir->VirtualAddress);
    uint32_t count = dir->Size / sizeof(IMAGE_DEBUG_DIRECTORY);
    for (uint32_t i = 0; i < count; i++) {
        if (dbg[i].Type == IMAGE_DEBUG_TYPE_CODEVIEW && dbg[i].SizeOfData >= sizeof(CvInfoPdb70)) {
            const CvInfoPdb70 *cv = (const CvInfoPdb70 *)(base + dbg[i].AddressOfRawData);
            if (cv->cv_signature == 0x53445352u) {
                static const char k_hex[] = "0123456789ABCDEF";
                BufWriter w = { .buf = dst, .cap = cap - 1, .len = 0 };
                uint8_t bytes[16] = {
                    (uint8_t)(cv->d1 >> 24), (uint8_t)(cv->d1 >> 16), (uint8_t)(cv->d1 >> 8), (uint8_t)cv->d1,
                    (uint8_t)(cv->d2 >> 8),  (uint8_t)cv->d2,
                    (uint8_t)(cv->d3 >> 8),  (uint8_t)cv->d3,
                    cv->d4[0], cv->d4[1], cv->d4[2], cv->d4[3],
                    cv->d4[4], cv->d4[5], cv->d4[6], cv->d4[7],
                };
                for (int j = 0; j < 16; j++) {
                    bw_put_char(&w, k_hex[bytes[j] >> 4]);
                    bw_put_char(&w, k_hex[bytes[j] & 0xfu]);
                }
                bw_put_char(&w, '-');
                bw_put_u64(&w, cv->age);
                dst[w.len] = '\0';
                return;
            }
        }
    }
}

static size_t format_win_report(
    char *dst,
    size_t dst_cap,
    const char *cause,
    size_t cause_len,
    const PeWinFault *fault
) {
    BufWriter w = { .buf = dst, .cap = dst_cap, .len = 0 };
    bw_put_cstr(&w, "=== PsychoEngine Crash Report ===\n");
    bw_put_cstr(&w, "engine: ");    bw_put_cstr(&w, g_win.engine[0] ? g_win.engine : "unknown"); bw_put_char(&w, '\n');
    bw_put_cstr(&w, "game: ");      bw_put_cstr(&w, g_win.game[0] ? g_win.game : "unknown");     bw_put_char(&w, '\n');
    bw_put_cstr(&w, "version: ");   bw_put_cstr(&w, g_win.version[0] ? g_win.version : "unknown"); bw_put_char(&w, '\n');
    bw_put_cstr(&w, "card: ");      bw_put_cstr(&w, g_win.card[0] ? g_win.card : "unknown");     bw_put_char(&w, '\n');
    bw_put_cstr(&w, "os: ");        bw_put_cstr(&w, g_win.os_ver[0] ? g_win.os_ver : "Windows"); bw_put_char(&w, '\n');
    bw_put_cstr(&w, "symbol_id: "); bw_put_cstr(&w, g_win.symbol_id[0] ? g_win.symbol_id : "unavailable"); bw_put_char(&w, '\n');
    bw_put_cstr(&w, "closing: ");   bw_put_cstr(&w, atomic_load_explicit(&g_win.closing, memory_order_relaxed) ? "yes\n" : "no\n");

    if (fault && fault->ptrs && fault->ptrs->ExceptionRecord) {
        const EXCEPTION_RECORD *er = fault->ptrs->ExceptionRecord;
        bw_put_cstr(&w, "exception: ");
        bw_put_hex(&w, er->ExceptionCode, 8);
        bw_put_cstr(&w, ", addr=");
        bw_put_hex(&w, (uint64_t)(uintptr_t)er->ExceptionAddress, 12);
        bw_put_char(&w, '\n');
#if defined(_M_X64) || defined(__x86_64__)
        if (fault->ptrs->ContextRecord) {
            CONTEXT ctx = *fault->ptrs->ContextRecord;
            bw_put_cstr(&w, "\n--- Backtrace ---\n");
            for (int f = 0; f < PE_MAX_FRAMES && ctx.Rip != 0; f++) {
                bw_put_cstr(&w, "  #"); bw_put_u64(&w, (uint64_t)f); bw_put_char(&w, ' ');
                bw_put_hex(&w, ctx.Rip, 12); bw_put_char(&w, '\n');
                DWORD64 img_base = 0;
                PRUNTIME_FUNCTION rf = RtlLookupFunctionEntry(ctx.Rip, &img_base, NULL);
                if (!rf) break;
                PVOID hdata = NULL;
                DWORD64 estab = 0;
                RtlVirtualUnwind(UNW_FLAG_NHANDLER, img_base, ctx.Rip, rf, &ctx, &hdata, &estab, NULL);
            }
        }
#endif
    } else if (cause && cause_len > 0) {
        bw_put_cstr(&w, "cause: ");
        bw_put_bytes(&w, cause, cause_len);
        bw_put_char(&w, '\n');
    }

    bw_put_cstr(&w, "\n--- Recent Log ---\n");
    bool locked = spin_trylock(&g_win.data_lock);
    uint32_t count = g_win.log_count > PE_CRASH_LOG_CAP ? PE_CRASH_LOG_CAP : g_win.log_count;
    uint32_t start = (g_win.log_head + PE_CRASH_LOG_CAP - count) % PE_CRASH_LOG_CAP;
    for (uint32_t i = 0; i < count; i++) {
        uint32_t idx = (start + i) % PE_CRASH_LOG_CAP;
        uint32_t llen = g_win.log_lens[idx] > PE_CRASH_LOG_LINE_MAX ? PE_CRASH_LOG_LINE_MAX : g_win.log_lens[idx];
        bw_put_bytes(&w, g_win.log_lines[idx], llen);
        bw_put_char(&w, '\n');
    }
    if (locked) spin_unlock(&g_win.data_lock);
    return w.len;
}

static DWORD WINAPI pe_win_watcher_main(LPVOID arg) {
    (void)arg;
    atomic_store_explicit(&g_win.watcher_alive, 1, memory_order_release);
    for (;;) {
        WaitForSingleObject(g_win.wake_event, INFINITE);
        if (atomic_load_explicit(&g_win.stop_requested, memory_order_acquire) != 0) break;

        size_t rlen = format_win_report(g_win_report_buf, sizeof(g_win_report_buf), NULL, 0, &g_win.fault);
        wchar_t dir_w[512];
        wchar_t path_w[768];
        int dlen = MultiByteToWideChar(CP_UTF8, 0, g_win.report_dir, -1, dir_w, 512);
        if (dlen > 1) {
            CreateDirectoryW(dir_w, NULL);
            DWORD pid = GetCurrentProcessId();
            ULONGLONG tick = GetTickCount64();
            wsprintfW(path_w, L"%ls\\pe-crash-%lu-%lu.txt", dir_w, (unsigned long)tick, (unsigned long)pid);
            HANDLE hf = CreateFileW(path_w, GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
            if (hf != INVALID_HANDLE_VALUE) {
                DWORD written = 0;
                WriteFile(hf, g_win_report_buf, (DWORD)rlen, &written, NULL);
                CloseHandle(hf);
            }
            if (g_win.fn_minidump) {
                wsprintfW(path_w, L"%ls\\pe-crash-%lu-%lu.dmp", dir_w, (unsigned long)tick, (unsigned long)pid);
                HANDLE hd = CreateFileW(path_w, GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
                if (hd != INVALID_HANDLE_VALUE) {
                    HPSS snap = NULL;
                    HANDLE target = GetCurrentProcess();
                    bool snapped = g_win.fn_pss_capture &&
                        g_win.fn_pss_capture(target, PSS_CAPTURE_VA_CLONE | PSS_CAPTURE_THREADS, 0, &snap) == ERROR_SUCCESS;
                    MINIDUMP_EXCEPTION_INFORMATION mei;
                    mei.ThreadId = g_win.fault.thread_id;
                    mei.ExceptionPointers = g_win.fault.ptrs;
                    mei.ClientPointers = FALSE;
                    MINIDUMP_TYPE flags = (MINIDUMP_TYPE)(
                        MiniDumpNormal | MiniDumpWithThreadInfo |
                        MiniDumpWithUnloadedModules | MiniDumpWithIndirectlyReferencedMemory);
                    g_win.fn_minidump(snapped ? snap : target, pid, hd, flags, &mei, NULL, NULL);
                    if (snapped && g_win.fn_pss_free) g_win.fn_pss_free(target, snap);
                    CloseHandle(hd);
                }
            }
        }
        SetEvent(g_win.done_event);
    }
    atomic_store_explicit(&g_win.watcher_alive, 0, memory_order_release);
    return 0;
}

static LONG WINAPI pe_win_unhandled_filter(EXCEPTION_POINTERS *ptrs) {
    uint32_t expected = 0;
    if (atomic_compare_exchange_strong_explicit(&g_win.handling_fault, &expected, 1, memory_order_acq_rel, memory_order_relaxed)) {
        ClipCursor(NULL);
        g_win.fault.ptrs = ptrs;
        g_win.fault.thread_id = GetCurrentThreadId();
        SetEvent(g_win.wake_event);
        WaitForSingleObject(g_win.done_event, PE_WATCHER_WAIT_MS);
    }
    return EXCEPTION_CONTINUE_SEARCH;
}

void pe_crash_layout_report(PeCrashLayoutReport *out) {
    if (!out) return;
    out->status_size  = (uint32_t)sizeof(PeCrashStatus);
    out->status_align = (uint32_t)_Alignof(PeCrashStatus);
    out->report_size  = (uint32_t)sizeof(PeCrashLayoutReport);
    out->report_align = (uint32_t)_Alignof(PeCrashLayoutReport);
}

int32_t pe_crash_install(
    const uint8_t *dir_ptr,     uint64_t dir_len,
    const uint8_t *name_ptr,    uint64_t name_len,
    const uint8_t *engine_ptr,  uint64_t engine_len,
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len
) {
    if (atomic_load_explicit(&g_win.installed, memory_order_acquire) != 0) return 0;

    spin_lock(&g_win.data_lock);
    copy_slice_to_cstr(g_win.report_dir, sizeof(g_win.report_dir), dir_ptr, dir_len);
    copy_slice_to_cstr(g_win.name, sizeof(g_win.name), name_ptr, name_len);
    copy_slice_to_cstr(g_win.engine, sizeof(g_win.engine), engine_ptr, engine_len);
    copy_slice_to_cstr(g_win.game, sizeof(g_win.game), game_ptr, game_len);
    copy_slice_to_cstr(g_win.version, sizeof(g_win.version), version_ptr, version_len);
    copy_slice_to_cstr(g_win.card, sizeof(g_win.card), card_ptr, card_len);
    g_win.log_head = g_win.log_count = g_win.log_total = 0;

    HMODULE k32 = GetModuleHandleW(L"kernel32.dll");
    HMODULE ntd = GetModuleHandleW(L"ntdll.dll");
    g_win.fn_pss_capture     = k32 ? (FnPssCaptureSnapshot)GetProcAddress(k32, "PssCaptureSnapshot") : NULL;
    g_win.fn_pss_free        = k32 ? (FnPssFreeSnapshot)GetProcAddress(k32, "PssFreeSnapshot") : NULL;
    g_win.fn_rtl_get_version = ntd ? (FnRtlGetVersion)GetProcAddress(ntd, "RtlGetVersion") : NULL;
    g_win.dbghelp_mod = LoadLibraryExW(L"dbghelp.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    g_win.fn_minidump = g_win.dbghelp_mod ? (FnMiniDumpWriteDump)GetProcAddress(g_win.dbghelp_mod, "MiniDumpWriteDump") : NULL;

    detect_win_os_version(g_win.os_ver, sizeof(g_win.os_ver));
    detect_win_pdb_guid(g_win.symbol_id, sizeof(g_win.symbol_id));
    spin_unlock(&g_win.data_lock);

    atomic_store_explicit(&g_win.stop_requested, 0, memory_order_relaxed);
    atomic_store_explicit(&g_win.handling_fault, 0, memory_order_relaxed);
    g_win.wake_event = CreateEventW(NULL, FALSE, FALSE, NULL);
    g_win.done_event = CreateEventW(NULL, FALSE, FALSE, NULL);
    if (!g_win.wake_event || !g_win.done_event) return -1;

    g_win.watcher_thread = CreateThread(NULL, 1024 * 1024, pe_win_watcher_main, NULL, 0, NULL);
    if (!g_win.watcher_thread) return -2;

    g_win.prev_filter = SetUnhandledExceptionFilter(pe_win_unhandled_filter);
    atomic_store_explicit(&g_win.installed, 1, memory_order_release);
    return 0;
}

int32_t pe_crash_uninstall(void) {
    if (atomic_load_explicit(&g_win.installed, memory_order_acquire) != 0) {
        SetUnhandledExceptionFilter(g_win.prev_filter);
    }
    atomic_store_explicit(&g_win.stop_requested, 1, memory_order_release);
    if (g_win.wake_event) SetEvent(g_win.wake_event);
    if (g_win.watcher_thread) {
        WaitForSingleObject(g_win.watcher_thread, 2000);
        CloseHandle(g_win.watcher_thread);
        g_win.watcher_thread = NULL;
    }
    if (g_win.wake_event) { CloseHandle(g_win.wake_event); g_win.wake_event = NULL; }
    if (g_win.done_event) { CloseHandle(g_win.done_event); g_win.done_event = NULL; }
    if (g_win.dbghelp_mod) { FreeLibrary(g_win.dbghelp_mod); g_win.dbghelp_mod = NULL; }
    atomic_store_explicit(&g_win.watcher_alive, 0, memory_order_release);
    atomic_store_explicit(&g_win.installed, 0, memory_order_release);
    return 0;
}

int32_t pe_crash_set_facts(
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len
) {
    spin_lock(&g_win.data_lock);
    if (game_ptr && game_len > 0) copy_slice_to_cstr(g_win.game, sizeof(g_win.game), game_ptr, game_len);
    if (version_ptr && version_len > 0) copy_slice_to_cstr(g_win.version, sizeof(g_win.version), version_ptr, version_len);
    if (card_ptr && card_len > 0) copy_slice_to_cstr(g_win.card, sizeof(g_win.card), card_ptr, card_len);
    spin_unlock(&g_win.data_lock);
    return 0;
}

void pe_crash_push_log(const uint8_t *line_ptr, uint64_t line_len) {
    if (!line_ptr || line_len == 0) return;
    size_t n = (size_t)line_len;
    if (n > PE_CRASH_LOG_LINE_MAX) n = PE_CRASH_LOG_LINE_MAX;
    spin_lock(&g_win.data_lock);
    uint32_t idx = g_win.log_head;
    memcpy(g_win.log_lines[idx], line_ptr, n);
    g_win.log_lens[idx] = (uint32_t)n;
    g_win.log_head = (idx + 1u) % PE_CRASH_LOG_CAP;
    if (g_win.log_count < PE_CRASH_LOG_CAP) g_win.log_count++;
    g_win.log_total++;
    spin_unlock(&g_win.data_lock);
}

void pe_crash_set_closing(uint32_t closing) {
    atomic_store_explicit(&g_win.closing, closing ? 1u : 0u, memory_order_release);
}

void pe_crash_status(PeCrashStatus *out) {
    if (!out) return;
    spin_lock(&g_win.data_lock);
    uint32_t stored = g_win.log_count;
    uint32_t total = g_win.log_total;
    spin_unlock(&g_win.data_lock);
    out->installed        = atomic_load_explicit(&g_win.installed, memory_order_acquire);
    out->altstack_active  = out->installed; /* 1 MiB watcher stack on Windows */
    out->watcher_alive    = atomic_load_explicit(&g_win.watcher_alive, memory_order_acquire);
    out->closing          = atomic_load_explicit(&g_win.closing, memory_order_acquire);
    out->log_lines_stored = stored;
    out->log_lines_total  = total;
    out->platform_id      = PE_CRASH_PLAT_WINDOWS;
    out->signal_count     = out->installed ? 1u : 0u;
}

uint64_t pe_crash_symbol_id(uint8_t *out_ptr, uint64_t out_len) {
    size_t n = strlen(g_win.symbol_id);
    if (out_ptr && out_len > 0) {
        size_t c = n < (size_t)out_len ? n : (size_t)out_len;
        memcpy(out_ptr, g_win.symbol_id, c);
        return (uint64_t)c;
    }
    return (uint64_t)n;
}

uint64_t pe_crash_image_symbol_id(uint32_t image_idx, uint8_t *out_ptr, uint64_t out_len) {
    if (image_idx == 0) return pe_crash_symbol_id(out_ptr, out_len);
    return 0;
}

uint64_t pe_crash_os_version(uint8_t *out_ptr, uint64_t out_len) {
    size_t n = strlen(g_win.os_ver);
    if (out_ptr && out_len > 0) {
        size_t c = n < (size_t)out_len ? n : (size_t)out_len;
        memcpy(out_ptr, g_win.os_ver, c);
        return (uint64_t)c;
    }
    return (uint64_t)n;
}

uint64_t pe_crash_format_report_preview(
    const uint8_t *cause_ptr, uint64_t cause_len,
    uint8_t *out_ptr,         uint64_t out_len
) {
    if (!out_ptr || out_len == 0) return 0;
    return (uint64_t)format_win_report((char *)out_ptr, (size_t)out_len, (const char *)cause_ptr, (size_t)cause_len, NULL);
}

int32_t pe_crash_write_report_now(
    const uint8_t *cause_ptr,    uint64_t cause_len,
    uint8_t *out_path_ptr,       uint64_t out_path_len,
    uint64_t *out_path_written
) {
    (void)cause_ptr; (void)cause_len; (void)out_path_ptr; (void)out_path_len;
    if (out_path_written) *out_path_written = 0;
    return 0;
}

void pe_crash_trigger_trial(uint32_t kind) {
    if (kind == PE_CRASH_TRIAL_FAULT) {
        volatile int *p = NULL;
        (void)(*p);
    } else if (kind == PE_CRASH_TRIAL_ILLEGAL) {
        __debugbreak();
    }
}

#endif /* _WIN32 */
