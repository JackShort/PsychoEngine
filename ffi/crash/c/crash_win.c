/*
 * pe_crash Windows backend, after `crates/desktop/src/crash/fault.rs`.
 *
 *  - The thread that failed only wakes the watcher, because it may have no stack left. The watcher
 *    has a stack of 1 MiB and loads `dbghelp.dll` before anything goes wrong, as loading it later
 *    could wait for a lock of the thread that failed.
 *  - The text is written first, by the kernel's own calls and without the heap, which may be locked
 *    or damaged. The memory dump comes after it and may hang on such a heap. The program ends after
 *    a while if it does.
 *  - Windows ends a program past its filter when `abort` is called, when the C runtime is called with
 *    an invalid argument and when the heap is damaged. Each of these has a handler here. What still
 *    leaves no report is an end without any exception, and a fast fail, which no handler sees.
 *  - The dump is made of a snapshot and holds only stacks. Any text on them is blanked here.
 *  - The process ends here, without Windows' own error reporting, which may send a report.
 */

#include "pe_crash.h"

#if defined(_WIN32)

#include <windows.h>
#include <winternl.h>
#include <dbghelp.h>
#include <processsnapshot.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define PE_REPORT_CAP      65536
#define PE_WATCHER_WAIT_MS 5000
#define PE_MAX_FRAMES      100
#define PE_REPORTS_KEPT    5
#define PE_PATH_CAP        1024

/* Windows gives the first when it finds the heap damaged. A program that gives up ends with the
 * second, and the two reasons that come here have these numbers. */
#define PE_HEAP_DAMAGED 0xC0000374u
#define PE_GAVE_UP      0xC0000409u
#define PE_WHY_INVALID  5u
#define PE_WHY_ABORT    7u

typedef BOOL (WINAPI *FnMiniDumpWriteDump)(
    HANDLE, DWORD, HANDLE, MINIDUMP_TYPE,
    PMINIDUMP_EXCEPTION_INFORMATION,
    PMINIDUMP_USER_STREAM_INFORMATION,
    PMINIDUMP_CALLBACK_INFORMATION
);
typedef DWORD (WINAPI *FnPssCaptureSnapshot)(HANDLE, PSS_CAPTURE_FLAGS, DWORD, HPSS *);
typedef DWORD (WINAPI *FnPssFreeSnapshot)(HANDLE, HPSS);
typedef LONG  (WINAPI *FnRtlGetVersion)(PRTL_OSVERSIONINFOW);
typedef void (__cdecl *FnAbort)(int);
typedef FnAbort (__cdecl *FnSignal)(int, FnAbort);
typedef _invalid_parameter_handler (__cdecl *FnSetInvalid)(_invalid_parameter_handler);

typedef struct PeWinFault {
    EXCEPTION_POINTERS *ptrs;
    DWORD               thread_id;
    ULONG_PTR           stack_low;
    ULONG_PTR           stack_high;
} PeWinFault;

static struct {
    _Atomic uint32_t installed;
    _Atomic uint32_t watcher_alive;
    _Atomic uint32_t closing;
    _Atomic uint32_t handling_fault;
    _Atomic uint32_t data_lock;
    _Atomic uint32_t stop_requested;
    _Atomic uint32_t progress; /* parts of a report that are done */

    HANDLE wake_event;
    HANDLE done_event;
    HANDLE watcher_thread;
    DWORD  watcher_id;
    PVOID  vectored;
    LPTOP_LEVEL_EXCEPTION_FILTER prev_filter;

    HMODULE              dbghelp_mod;
    FnMiniDumpWriteDump  fn_minidump;
    FnPssCaptureSnapshot fn_pss_capture;
    FnPssFreeSnapshot    fn_pss_free;
    FnRtlGetVersion      fn_rtl_get_version;

    /* C runtime that comes with Windows and that many libraries share, if it is not ours. */
    FnSignal     shared_signal;
    FnSetInvalid shared_invalid;
    HMODULE      shared_runtime;

    HANDLE  report_file;
    char    report_dir[PE_PATH_CAP];     /* as given */
    wchar_t report_dir_nt[PE_PATH_CAP];  /* the kernel's name for it, ending in a backslash */
    size_t  report_dir_nt_len;
    size_t  report_dir_nt_root;          /* length of the part that always exists */
    bool desktop_mode;
    uint64_t start_ms;
    uint64_t log_times[PE_CRASH_LOG_CAP];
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
/* For a report that is asked for, which a fault may interrupt. */
static char g_win_asked_buf[PE_REPORT_CAP];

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
    static const char k_hex[] = "0123456789abcdef";
    char tmp[16];
    size_t n = 0;
    do { tmp[n++] = k_hex[v & 0xfu]; v >>= 4; } while ((v > 0 || n < min_digits) && n < sizeof(tmp));
    bw_put_cstr(w, "0x");
    while (n > 0) bw_put_char(w, tmp[--n]);
}

#include "pe_crash_hidden.h"

/* UTF-16 to UTF-8, worked out here because it must not allocate. */
static void bw_put_wide(BufWriter *w, const wchar_t *s, size_t n) {
    for (size_t i = 0; i < n; i++) {
        uint32_t c = s[i];
        if (c >= 0xD800u && c < 0xDC00u && i + 1 < n && s[i + 1] >= 0xDC00u && s[i + 1] < 0xE000u) {
            c = 0x10000u + ((c - 0xD800u) << 10) + (s[++i] - 0xDC00u);
        } else if (c >= 0xD800u && c < 0xE000u) {
            c = 0xFFFDu;
        }
        if (c < 0x80u) {
            bw_put_char(w, (char)c);
        } else if (c < 0x800u) {
            bw_put_char(w, (char)(0xC0u | c >> 6));
            bw_put_char(w, (char)(0x80u | (c & 0x3Fu)));
        } else {
            if (c < 0x10000u) {
                bw_put_char(w, (char)(0xE0u | c >> 12));
            } else {
                bw_put_char(w, (char)(0xF0u | c >> 18));
                bw_put_char(w, (char)(0x80u | (c >> 12 & 0x3Fu)));
            }
            bw_put_char(w, (char)(0x80u | (c >> 6 & 0x3Fu)));
            bw_put_char(w, (char)(0x80u | (c & 0x3Fu)));
        }
    }
}

static HMODULE module_at(uint64_t address) {
    HMODULE mod = NULL;
    GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        (LPCWSTR)(uintptr_t)address, &mod);
    return mod;
}

/* An address as module and offset, which a PDB turns into a function. */
static void bw_put_place(BufWriter *w, uint64_t address) {
    wchar_t path[PE_PATH_CAP];
    HMODULE mod = module_at(address);
    if (!mod) {
        bw_put_cstr(w, "no module");
        return;
    }
    DWORD n = GetModuleFileNameW(mod, path, PE_PATH_CAP);
    if (!n || n >= PE_PATH_CAP) { bw_put_cstr(w, "unknown module"); return; }
    size_t start = n;
    while (start > 0 && path[start - 1] != L'\\') start--;
    bw_put_wide(w, path + start, n - start);
    bw_put_char(w, '+');
    bw_put_hex(w, address - (uint64_t)(uintptr_t)mod, 1);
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
        bw_put_char(&w, '.');
        bw_put_u64(&w, vi.dwBuildNumber);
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
                /* The age follows in hexadecimal, as a symbol server names the folder of a PDB. */
                int shift = 28;
                while (shift > 0 && cv->age >> shift == 0) shift -= 4;
                for (; shift >= 0; shift -= 4) bw_put_char(&w, k_hex[cv->age >> shift & 0xfu]);
                dst[w.len] = '\0';
                return;
            }
        }
    }
}

static void bw_put_what(BufWriter *w, const EXCEPTION_RECORD *er) {
    ULONG_PTR how = er->NumberParameters > 0 ? er->ExceptionInformation[0] : 0;
    switch (er->ExceptionCode) {
        case EXCEPTION_ACCESS_VIOLATION:
        case EXCEPTION_IN_PAGE_ERROR:
            bw_put_cstr(w, er->ExceptionCode == EXCEPTION_ACCESS_VIOLATION
                ? "access violation" : "a file or its drive became unreadable while");
            if (er->NumberParameters >= 2) {
                bw_put_cstr(w, how == 0 ? " reading" : how == 1 ? " writing" : " running code at");
                bw_put_cstr(w, " address ");
                bw_put_hex(w, er->ExceptionInformation[1], 1);
            }
            break;
        case EXCEPTION_STACK_OVERFLOW:      bw_put_cstr(w, "stack overflow"); break;
        case EXCEPTION_ILLEGAL_INSTRUCTION: bw_put_cstr(w, "illegal instruction"); break;
        case EXCEPTION_INT_DIVIDE_BY_ZERO:  bw_put_cstr(w, "division by zero"); break;
        case EXCEPTION_BREAKPOINT:          bw_put_cstr(w, "a breakpoint without a debugger"); break;
        case 0xC0000017u:                   bw_put_cstr(w, "out of memory"); break;
        case 0xE06D7363u:                   bw_put_cstr(w, "an exception in a C++ library that nothing caught"); break;
        case PE_HEAP_DAMAGED:
            bw_put_cstr(w, "a damaged heap: something wrote past its memory or freed it twice, maybe long before");
            break;
        case PE_GAVE_UP:
            bw_put_cstr(w, how == PE_WHY_INVALID
                ? "a library called the C runtime with an invalid argument" : "the program or a library gave up");
            break;
        default: bw_put_cstr(w, "an exception that nothing caught"); break;
    }
}

/* Desktop reports use the same section names and stack syntax on every
 * host. Keep the generic low-level report for callers of pe_crash_install. */
static void bw_put_padded(BufWriter *out, uint64_t value, size_t digits) {
    size_t len = 1;
    for (uint64_t left = value; left >= 10; left /= 10) ++len;
    while (len++ < digits) bw_put_char(out, '0');
    bw_put_u64(out, value);
}

static void bw_put_call(BufWriter *out, uint64_t index, uint64_t address) {
    bw_put_cstr(out, index < 10 ? "    " : "   ");
    bw_put_u64(out, index);
    bw_put_cstr(out, "  ");
    bw_put_place(out, address);
    bw_put_char(out, '\n');
}

/* The calls of the thread that failed, which does not run. */
static void bw_put_calls(BufWriter *w, const PeWinFault *fault) {
#if defined(_M_X64) || defined(__x86_64__)
    static CONTEXT ctx; /* 1.2 KiB, and only the watcher comes here */
    ctx = *fault->ptrs->ContextRecord;
    for (uint64_t f = 0; f < PE_MAX_FRAMES && (ctx.Rip != 0 || f == 0); f++) {
        bw_put_call(w, f, ctx.Rip);
        /* A damaged stack pointer must not end the report. */
        if (ctx.Rsp % 8 != 0 || ctx.Rsp < fault->stack_low || ctx.Rsp + 8 > fault->stack_high) break;
        DWORD64 img_base = 0;
        PRUNTIME_FUNCTION rf = RtlLookupFunctionEntry(ctx.Rip, &img_base, NULL);
        if (!rf) {
            /* A function without an entry has only its return address there. */
            ctx.Rip = *(const DWORD64 *)(uintptr_t)ctx.Rsp;
            ctx.Rsp += 8;
            continue;
        }
        PVOID hdata = NULL;
        DWORD64 estab = 0;
        RtlVirtualUnwind(UNW_FLAG_NHANDLER, img_base, ctx.Rip, rf, &ctx, &hdata, &estab, NULL);
    }
#else
    (void)w;
    (void)fault;
#endif
}

static size_t format_desktop_report(
    char *dst, size_t cap, const char *cause, size_t cause_len, const PeWinFault *fault
) {
    BufWriter w = { .buf = dst, .cap = cap, .len = 0 };
    bw_put_cstr(&w, g_win.name[0] ? g_win.name : "The game");
    bw_put_cstr(&w, " stopped because of an error.\nThis file was written on this computer and has not been sent to anyone.\n\nWhat happened: ");
    if (fault && fault->ptrs && fault->ptrs->ExceptionRecord) {
        const EXCEPTION_RECORD *er = fault->ptrs->ExceptionRecord;
        bw_put_what(&w, er);
        bw_put_cstr(&w, " (code ");
        bw_put_hex(&w, er->ExceptionCode, 8);
        bw_put_cstr(&w, ") in ");
        bw_put_place(&w, (uint64_t)(uintptr_t)er->ExceptionAddress);
    } else if (cause) hidden_write(&w, cause, cause_len);
    else bw_put_cstr(&w, "an unexpected error");
    SYSTEMTIME now;
    GetSystemTime(&now);
    bw_put_cstr(&w, "\nTime:          ");
    bw_put_padded(&w, now.wYear, 4);
    bw_put_char(&w, '-');
    bw_put_padded(&w, now.wMonth, 2);
    bw_put_char(&w, '-');
    bw_put_padded(&w, now.wDay, 2);
    bw_put_char(&w, ' ');
    bw_put_padded(&w, now.wHour, 2);
    bw_put_char(&w, ':');
    bw_put_padded(&w, now.wMinute, 2);
    bw_put_char(&w, ':');
    bw_put_padded(&w, now.wSecond, 2);
    bw_put_cstr(&w, " UTC, ");
    uint64_t elapsed = GetTickCount64() - g_win.start_ms;
    bw_put_u64(&w, elapsed / 1000);
    bw_put_char(&w, '.');
    bw_put_u64(&w, (elapsed % 1000) / 100);
    bw_put_cstr(&w, " s after the start\nGame:          ");
    bw_put_cstr(&w, g_win.game[0] ? g_win.game : "unknown");
    if (g_win.version[0]) {
        bw_put_cstr(&w, "\nVersion:       ");
        bw_put_cstr(&w, g_win.version);
    }
    bw_put_cstr(&w, "\nEngine:        ");
    bw_put_cstr(&w, g_win.engine);
    bw_put_cstr(&w, "\nSystem:        ");
    bw_put_cstr(&w, g_win.os_ver);
#if defined(_M_ARM64) || defined(__aarch64__)
    bw_put_cstr(&w, ", aarch64");
#else
    bw_put_cstr(&w, ", x86_64");
#endif
    bw_put_cstr(&w, "\nSymbols:       ");
    bw_put_cstr(&w, g_win.symbol_id[0] ? g_win.symbol_id : "unavailable");
    bw_put_cstr(&w, "\nGraphics card: ");
    bw_put_cstr(&w, g_win.card[0] ? g_win.card : "none opened");
    if (atomic_load_explicit(&g_win.closing, memory_order_relaxed)) bw_put_cstr(&w, "\nThe game was closing.");
    bw_put_cstr(&w, "\n\nLast messages, in seconds after the start\n");
    if (spin_trylock(&g_win.data_lock)) {
        uint32_t count = g_win.log_count > PE_CRASH_LOG_CAP ? PE_CRASH_LOG_CAP : g_win.log_count;
        uint32_t start = (g_win.log_head + PE_CRASH_LOG_CAP - count) % PE_CRASH_LOG_CAP;
        for (uint32_t i = 0; i < count; ++i) {
            uint32_t idx = (start + i) % PE_CRASH_LOG_CAP;
            uint64_t ms = g_win.log_times[idx];
            bw_put_cstr(&w, "  ");
            bw_put_u64(&w, ms / 1000);
            bw_put_char(&w, '.');
            bw_put_padded(&w, ms % 1000, 3);
            bw_put_cstr(&w, "  ");
            hidden_write(&w, g_win.log_lines[idx], g_win.log_lens[idx]);
            bw_put_char(&w, '\n');
        }
        spin_unlock(&g_win.data_lock);
    }
    bw_put_cstr(&w, "\nStack, innermost call first\n");
    if (fault && fault->ptrs && fault->ptrs->ContextRecord) {
        bw_put_calls(&w, fault);
    } else {
        void *calls[PE_MAX_FRAMES];
        USHORT count = RtlCaptureStackBackTrace(0, PE_MAX_FRAMES, calls, NULL);
        for (USHORT i = 0; i < count; ++i) bw_put_call(&w, i, (uint64_t)(uintptr_t)calls[i]);
    }
    return w.len;
}

static size_t format_win_report(
    char *dst,
    size_t dst_cap,
    const char *cause,
    size_t cause_len,
    const PeWinFault *fault
) {
    if (g_win.desktop_mode) return format_desktop_report(dst, dst_cap, cause, cause_len, fault);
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
        bw_put_what(&w, er);
        bw_put_cstr(&w, " (code ");
        bw_put_hex(&w, er->ExceptionCode, 8);
        bw_put_cstr(&w, ") in ");
        bw_put_place(&w, (uint64_t)(uintptr_t)er->ExceptionAddress);
        bw_put_char(&w, '\n');
        if (fault->ptrs->ContextRecord) {
            bw_put_cstr(&w, "\n--- Backtrace ---\n");
            bw_put_calls(&w, fault);
        }
    } else if (cause && cause_len > 0) {
        bw_put_cstr(&w, "cause: ");
        hidden_write(&w, cause, cause_len);
        bw_put_char(&w, '\n');
    }

    bw_put_cstr(&w, "\n--- Recent Log ---\n");
    bool locked = spin_trylock(&g_win.data_lock);
    uint32_t count = g_win.log_count > PE_CRASH_LOG_CAP ? PE_CRASH_LOG_CAP : g_win.log_count;
    uint32_t start = (g_win.log_head + PE_CRASH_LOG_CAP - count) % PE_CRASH_LOG_CAP;
    for (uint32_t i = 0; i < count; i++) {
        uint32_t idx = (start + i) % PE_CRASH_LOG_CAP;
        uint32_t llen = g_win.log_lens[idx] > PE_CRASH_LOG_LINE_MAX ? PE_CRASH_LOG_LINE_MAX : g_win.log_lens[idx];
        hidden_write(&w, g_win.log_lines[idx], llen);
        bw_put_char(&w, '\n');
    }
    if (locked) spin_unlock(&g_win.data_lock);
    return w.len;
}

/* --- Files, by the kernel's own calls: `CreateFileW` would need the heap --- */

static HANDLE nt_open(wchar_t *path, size_t len, ACCESS_MASK access, ULONG how, ULONG kind) {
    UNICODE_STRING name;
    name.Buffer        = path;
    name.Length        = (USHORT)(len * sizeof(wchar_t));
    name.MaximumLength = name.Length;
    OBJECT_ATTRIBUTES about;
    InitializeObjectAttributes(&about, &name, OBJ_CASE_INSENSITIVE, NULL, NULL);
    IO_STATUS_BLOCK status;
    HANDLE file = NULL;
    NTSTATUS made = NtCreateFile(
        &file, access | SYNCHRONIZE, &about, &status, NULL, FILE_ATTRIBUTE_NORMAL,
        FILE_SHARE_READ | FILE_SHARE_WRITE, how, kind | FILE_SYNCHRONOUS_IO_NONALERT, NULL, 0);
    return made >= 0 ? file : NULL;
}

/* The name of a report without its ending, which the text and the dump share. */
typedef struct ReportName {
    char   text[192];
    size_t len;
} ReportName;

static void report_name(ReportName *out, uint32_t attempt) {
    FILETIME ft;
    GetSystemTimeAsFileTime(&ft);
    uint64_t ticks = (uint64_t)ft.dwHighDateTime << 32 | ft.dwLowDateTime;
    BufWriter w = { .buf = out->text, .cap = sizeof(out->text), .len = 0 };
    bw_put_cstr(&w, !g_win.desktop_mode && g_win.name[0] ? g_win.name : "psychoengine");
    bw_put_cstr(&w, "-crash-");
    bw_put_u64(&w, ticks / 10000000u - 11644473600u);
    bw_put_char(&w, '-');
    bw_put_u64(&w, GetCurrentProcessId());
    if (attempt > 0) {
        bw_put_char(&w, '-');
        bw_put_u64(&w, attempt);
    }
    out->len = w.len;
}

/* The kernel's path of a report. Zero if it does not fit. Names are ASCII or UTF-8 of the caller. */
static size_t report_path(wchar_t *path, size_t cap, const ReportName *name, const wchar_t *ending) {
    size_t n = g_win.report_dir_nt_len;
    size_t e = wcslen(ending);
    if (n == 0) return 0;
    memcpy(path, g_win.report_dir_nt, n * sizeof(wchar_t));
    int wide = MultiByteToWideChar(CP_UTF8, 0, name->text, (int)name->len, path + n, (int)(cap - n - e - 1));
    if (wide <= 0) return 0;
    n += (size_t)wide;
    memcpy(path + n, ending, (e + 1) * sizeof(wchar_t));
    return n + e;
}

static HANDLE create_report(ReportName *name) {
    wchar_t path[PE_PATH_CAP + 256];
    /* Make the folder and those above it. Where one exists this does nothing. */
    memcpy(path, g_win.report_dir_nt, sizeof(g_win.report_dir_nt));
    for (size_t i = g_win.report_dir_nt_root; i < g_win.report_dir_nt_len; i++) {
        if (path[i] != L'\\') continue;
        HANDLE dir = nt_open(path, i, GENERIC_READ, FILE_OPEN_IF, FILE_DIRECTORY_FILE);
        if (dir) CloseHandle(dir);
    }
    for (uint32_t attempt = 0; attempt < 32; attempt++) {
        report_name(name, attempt);
        size_t len = report_path(path, _countof(path), name, L".txt");
        if (len == 0) return NULL;
        HANDLE file = nt_open(path, len, GENERIC_READ | GENERIC_WRITE, FILE_CREATE, FILE_NON_DIRECTORY_FILE);
        if (file) return file;
    }
    return NULL;
}

static bool write_all(HANDLE file, const char *buf, size_t len) {
    while (len > 0) {
        DWORD written = 0;
        if (!WriteFile(file, buf, (DWORD)len, &written, NULL) || written == 0) return false;
        buf += written;
        len -= written;
    }
    return true;
}

/* The oldest reports go, each with its dump. Other files are left alone. Needs the heap. */
static void tidy_reports(void) {
    static struct { wchar_t name[MAX_PATH]; uint64_t time; } found[256];
    static wchar_t path[PE_PATH_CAP + MAX_PATH];
    wchar_t name[_countof(g_win.name) + 16];
    const wchar_t *dir = g_win.report_dir_nt;
    size_t dir_len = g_win.report_dir_nt_len;
    /* `\\?\` is what other calls want for the kernel's `\??\`. */
    memcpy(path, dir, dir_len * sizeof(wchar_t));
    path[1] = L'\\';
    int name_len = MultiByteToWideChar(CP_UTF8, 0, !g_win.desktop_mode && g_win.name[0] ? g_win.name : "psychoengine", -1, name, _countof(g_win.name));
    if (name_len <= 0) return;
    wcscpy_s(path + dir_len, _countof(path) - dir_len, name);
    wcscat_s(path, _countof(path), L"-crash-*.txt");
    size_t count = 0;
    WIN32_FIND_DATAW fd;
    HANDLE search = FindFirstFileW(path, &fd);
    if (search == INVALID_HANDLE_VALUE) return;
    do {
        wcscpy_s(found[count].name, MAX_PATH, fd.cFileName);
        found[count].time = (uint64_t)fd.ftLastWriteTime.dwHighDateTime << 32 | fd.ftLastWriteTime.dwLowDateTime;
        count++;
    } while (count < _countof(found) && FindNextFileW(search, &fd));
    FindClose(search);
    for (size_t i = 0; i < count; i++) {
        size_t newer = 0;
        for (size_t j = 0; j < count; j++) {
            newer += found[j].time > found[i].time || (found[j].time == found[i].time && j > i);
        }
        if (newer < PE_REPORTS_KEPT) continue;
        wcscpy_s(path + dir_len, _countof(path) - dir_len, found[i].name);
        DeleteFileW(path);
        wcscpy_s(path + wcslen(path) - 3, 4, L"dmp");
        DeleteFileW(path);
    }
}

/* --- Memory dump --- */

/* Leaves the watcher out of the dump: it knows the report's path, and Windows does not filter the
 * stack of the thread that writes. Also says that the dump is of a snapshot. */
static BOOL CALLBACK dump_callback(PVOID param, const PMINIDUMP_CALLBACK_INPUT about, PMINIDUMP_CALLBACK_OUTPUT answer) {
    (void)param;
    if (about->CallbackType == IsProcessSnapshotCallback) {
        answer->Status = S_FALSE;
        return TRUE;
    }
    return about->CallbackType != IncludeThreadCallback || about->IncludeThread.ThreadId != g_win.watcher_id;
}

static bool file_at(HANDLE file, uint32_t at, void *buf, DWORD len, bool write) {
    LARGE_INTEGER to;
    to.QuadPart = at;
    DWORD done = 0;
    if (!SetFilePointerEx(file, to, NULL, FILE_BEGIN)) return false;
    BOOL ok = write ? WriteFile(file, buf, len, &done, NULL) : ReadFile(file, buf, len, &done, NULL);
    return ok && done == len;
}

/* Blank the dump's table of functions. Windows writes parts of its heap there that it never filled,
 * where pieces of any text can be left, such as paths. Debuggers read the table from the programs. */
static bool blank_scraps(HANDLE file) {
    static char zero[4096];
    uint32_t head[2]; /* count and place of the streams */
    if (!file_at(file, 8, head, sizeof(head), false)) return false;
    for (uint32_t i = 0; i < head[0]; i++) {
        uint32_t entry[3]; /* kind, size and place */
        if (!file_at(file, head[1] + 12 * i, entry, sizeof(entry), false)) return false;
        if (entry[0] != FunctionTableStream) continue;
        for (uint32_t off = 0; off < entry[1]; off += sizeof(zero)) {
            DWORD part = entry[1] - off < sizeof(zero) ? entry[1] - off : (DWORD)sizeof(zero);
            if (!file_at(file, entry[2] + off, zero, part, true)) return false;
        }
        if (!file_at(file, head[1] + 12 * i, zero, 12, true)) return false;
    }
    return true;
}

/* Blank what a stack holds besides addresses of code and of stacks, which is all that a debugger needs
 * to follow the calls. `MiniDumpFilterMemory` promises the same, but on Windows 11 (build 26300) the
 * dump holds the same text with it as without. */
static bool blank_text(HANDLE file) {
    static struct { uint64_t start, end; } keep[4096];
    static uint64_t words[8192];
    uint32_t head[2], modules = 0, memory = 0, count = 0, kept = 0;
    if (!file_at(file, 8, head, sizeof(head), false)) return false;
    for (uint32_t i = 0; i < head[0]; i++) {
        uint32_t entry[3];
        if (!file_at(file, head[1] + 12 * i, entry, sizeof(entry), false)) return false;
        if (entry[0] == ModuleListStream) modules = entry[2];
        if (entry[0] == MemoryListStream) memory = entry[2];
    }
    if (!modules || !memory) return false;
    if (!file_at(file, modules, &count, 4, false) || count > _countof(keep)) return false;
    for (uint32_t i = 0; i < count; i++) {
        MINIDUMP_MODULE mod;
        if (!file_at(file, modules + 4 + i * (uint32_t)sizeof(mod), &mod, sizeof(mod), false)) return false;
        keep[kept].start = mod.BaseOfImage;
        keep[kept++].end = mod.BaseOfImage + mod.SizeOfImage;
    }
    uint32_t mods = kept;
    if (!file_at(file, memory, &count, 4, false)) return false;
    /* First the places of all stacks, then their contents. The rest is code, and a page that Windows
     * shares with every program. */
    for (int pass = 0; pass < 2; pass++) {
        for (uint32_t i = 0; i < count; i++) {
            MINIDUMP_MEMORY_DESCRIPTOR mem;
            if (!file_at(file, memory + 4 + i * (uint32_t)sizeof(mem), &mem, sizeof(mem), false)) return false;
            bool other = mem.StartOfMemoryRange >> 16 == 0x7FFEu;
            for (uint32_t k = 0; k < mods && !other; k++) {
                other = mem.StartOfMemoryRange >= keep[k].start && mem.StartOfMemoryRange < keep[k].end;
            }
            if (other) continue;
            if (pass == 0) {
                if (kept == _countof(keep)) return false;
                keep[kept].start = mem.StartOfMemoryRange;
                keep[kept++].end = mem.StartOfMemoryRange + mem.Memory.DataSize;
                continue;
            }
            for (uint32_t off = 0; off < mem.Memory.DataSize; off += sizeof(words)) {
                uint32_t part = mem.Memory.DataSize - off;
                if (part > sizeof(words)) part = sizeof(words);
                words[(part - 1) / 8] = 0;
                if (!file_at(file, mem.Memory.Rva + off, words, part, false)) return false;
                for (uint32_t k = 0; k < (part + 7) / 8; k++) {
                    bool address = false;
                    for (uint32_t m = 0; m < kept && !address; m++) {
                        address = words[k] >= keep[m].start && words[k] < keep[m].end;
                    }
                    if (!address) words[k] = 0;
                }
                if (!file_at(file, mem.Memory.Rva + off, words, part, true)) return false;
            }
        }
    }
    return true;
}

/* A file that is to be deleted goes when its last handle closes, also if the process just ends. */
static bool set_temporary(HANDLE file, bool temporary) {
    FILE_DISPOSITION_INFO info = { temporary };
    return SetFileInformationByHandle(file, FileDispositionInfo, &info, sizeof(info)) != 0;
}

static bool write_dump(HANDLE file, const PeWinFault *fault) {
    if (!g_win.fn_minidump || !g_win.fn_pss_capture || !g_win.fn_pss_free) return false;
    /* Of a process that runs, Windows would pause every other thread. One that holds a lock the dump
     * needs would hold it for good, and the thread that ends the program after a while would be
     * paused with it. */
    HPSS snap = NULL;
    PSS_CAPTURE_FLAGS what = PSS_CAPTURE_VA_CLONE | PSS_CAPTURE_THREADS | PSS_CAPTURE_THREAD_CONTEXT;
    if (g_win.fn_pss_capture(GetCurrentProcess(), what, CONTEXT_ALL, &snap) != ERROR_SUCCESS) return false;
    MINIDUMP_EXCEPTION_INFORMATION mei = { fault->thread_id, fault->ptrs, FALSE };
    MINIDUMP_CALLBACK_INFORMATION  cb  = { dump_callback, NULL };
    /* The second leaves out the folders of the modules. For the first see `blank_text`. */
    MINIDUMP_TYPE kind = (MINIDUMP_TYPE)(MiniDumpFilterMemory | MiniDumpFilterModulePaths | MiniDumpWithUnloadedModules);
    BOOL done = g_win.fn_minidump(snap, GetCurrentProcessId(), file, kind, &mei, NULL, &cb);
    g_win.fn_pss_free(GetCurrentProcess(), snap);
    /* Better none than one that may name the player. */
    return done && blank_scraps(file) && blank_text(file);
}

/* --- What the watcher does --- */

static void say(const char *text, size_t len) {
    HANDLE err = GetStdHandle(STD_ERROR_HANDLE);
    if (err && err != INVALID_HANDLE_VALUE) (void)write_all(err, text, len);
}

static void report_fault(const PeWinFault *fault) {
    size_t rlen = format_win_report(g_win_report_buf, sizeof(g_win_report_buf), NULL, 0, fault);
    ReportName name;
    HANDLE text = create_report(&name);
    if (text) (void)write_all(text, g_win_report_buf, rlen);
    g_win.report_file = text;
    atomic_store_explicit(&g_win.progress, 1, memory_order_release);

    BufWriter w = { .buf = g_win_report_buf, .cap = sizeof(g_win_report_buf), .len = 0 };
    bw_put_cstr(&w, "The game stopped because of an error: ");
    bw_put_what(&w, fault->ptrs->ExceptionRecord);
    bw_put_cstr(&w, ".\n");
    if (text) {
        bw_put_cstr(&w, "A report was saved on this computer. It has not been sent to anyone.\n");
        bw_put_cstr(&w, g_win.report_dir);
        if (w.len > 0 && w.buf[w.len-1] != '/' && w.buf[w.len-1] != '\\') bw_put_char(&w, '\\');
        bw_put_bytes(&w, name.text, name.len);
        bw_put_cstr(&w, ".txt\n");
    }
    say(w.buf, w.len);

    /* All that follows needs the heap. */
    bool damaged = fault->ptrs->ExceptionRecord->ExceptionCode == PE_HEAP_DAMAGED;
    bool made = false;
    if (text && !damaged) {
        static wchar_t path[PE_PATH_CAP + 256];
        size_t len = report_path(path, _countof(path), &name, L".dmp");
        HANDLE dump = len ? nt_open(path, len, GENERIC_READ | GENERIC_WRITE | DELETE, FILE_CREATE, FILE_NON_DIRECTORY_FILE) : NULL;
        if (dump) {
            /* It stays only when it is whole and without text. */
            made = set_temporary(dump, true) && write_dump(dump, fault) && set_temporary(dump, false);
            CloseHandle(dump);
        }
    }
    /* The thread that failed may have said that there is no dump, see `pe_win_unhandled_filter`. */
    text = InterlockedExchangePointer(&g_win.report_file, NULL);
    if (text) {
        w.len = 0;
        bw_put_cstr(&w, "\nMemory dump: ");
        if (made) {
            bw_put_bytes(&w, name.text, name.len);
            bw_put_cstr(&w, ".dmp, beside this file. It holds the stacks of all threads.\n");
        } else {
            bw_put_cstr(&w, damaged ? "none, because the heap is damaged.\n" : "none, Windows could not write it.\n");
        }
        (void)write_all(text, w.buf, w.len);
        CloseHandle(text);
    }
    atomic_store_explicit(&g_win.progress, 2, memory_order_release);
    if (!damaged) tidy_reports();
}

static DWORD WINAPI pe_win_watcher_main(LPVOID arg) {
    (void)arg;
    g_win.watcher_id = GetCurrentThreadId();
    atomic_store_explicit(&g_win.watcher_alive, 1, memory_order_release);
    SetEvent(g_win.done_event); /* `pe_crash_install` waits for this */
    WaitForSingleObject(g_win.wake_event, INFINITE);
    if (atomic_load_explicit(&g_win.stop_requested, memory_order_acquire) == 0) {
        report_fault(&g_win.fault);
        SetEvent(g_win.done_event);
    }
    atomic_store_explicit(&g_win.watcher_alive, 0, memory_order_release);
    return 0;
}

/* --- Handlers. They run on the thread that failed, with as little of its stack as possible --- */

static void end_process(DWORD code) {
    TerminateProcess(GetCurrentProcess(), code);
}

static LONG WINAPI pe_win_unhandled_filter(EXCEPTION_POINTERS *ptrs) {
    DWORD code = ptrs->ExceptionRecord->ExceptionCode;
    DWORD me = GetCurrentThreadId();
    uint32_t expected = 0;
    if (!atomic_compare_exchange_strong_explicit(&g_win.handling_fault, &expected, 1, memory_order_acq_rel, memory_order_acquire)) {
        /* The report itself failed. Any other thread waits until the process ends. */
        if (me == g_win.watcher_id || me == g_win.fault.thread_id) end_process(code);
        Sleep(INFINITE);
    }
    ClipCursor(NULL); /* a game may have confined the mouse to its window */
    g_win.fault.ptrs = ptrs;
    g_win.fault.thread_id = me;
    GetCurrentThreadStackLimits(&g_win.fault.stack_low, &g_win.fault.stack_high);
    if (me != g_win.watcher_id) {
        SetEvent(g_win.wake_event);
        uint32_t before = 0;
        for (DWORD waited = 0; WaitForSingleObject(g_win.done_event, 100) == WAIT_TIMEOUT; waited += 100) {
            uint32_t now = atomic_load_explicit(&g_win.progress, memory_order_acquire);
            if (now != before) {
                before = now;
                waited = 0;
            } else if (waited >= PE_WATCHER_WAIT_MS) {
                /* It hangs, mostly on a lock that this thread holds, such as the heap's. */
                static const char none[] = "\nMemory dump: none, Windows could not write it.\n";
                HANDLE text = InterlockedExchangePointer(&g_win.report_file, NULL);
                if (text) (void)write_all(text, none, sizeof(none) - 1);
                break;
            }
        }
    }
    end_process(code);
    return EXCEPTION_CONTINUE_SEARCH;
}

/* Sees every exception first, also those that a library catches itself. So it only compares. */
static LONG CALLBACK heap_damaged(EXCEPTION_POINTERS *ptrs) {
    if (ptrs->ExceptionRecord->ExceptionCode != PE_HEAP_DAMAGED) return EXCEPTION_CONTINUE_SEARCH;
    return pe_win_unhandled_filter(ptrs);
}

/* Report a library that gave up as if it were a fault at the place that called the C runtime. */
static void gave_up(ULONG_PTR why) {
    CONTEXT ctx;
    RtlCaptureContext(&ctx);
    void *calls[16];
    USHORT count = RtlCaptureStackBackTrace(2, _countof(calls), calls, NULL);
    EXCEPTION_RECORD er;
    memset(&er, 0, sizeof(er));
    er.ExceptionCode = PE_GAVE_UP;
    er.NumberParameters = 1;
    er.ExceptionInformation[0] = why;
    for (USHORT i = 0; i < count && !er.ExceptionAddress; i++) {
        if (module_at((uint64_t)(uintptr_t)calls[i]) != g_win.shared_runtime) er.ExceptionAddress = calls[i];
    }
    EXCEPTION_POINTERS ptrs = { &er, &ctx };
    pe_win_unhandled_filter(&ptrs);
}

static void __cdecl aborted(int sig) {
    /* The runtime forgets a handler that it has called. Another thread that gives up must not end
     * the program during the report. */
    signal(sig, aborted);
    if (g_win.shared_signal) g_win.shared_signal(sig, aborted);
    gave_up(PE_WHY_ABORT);
}

static void __cdecl invalid_argument(const wchar_t *a, const wchar_t *b, const wchar_t *c, unsigned int d, uintptr_t e) {
    (void)a; (void)b; (void)c; (void)d; (void)e;
    gave_up(PE_WHY_INVALID);
}

/* After an invalid argument the program goes on if the handler returns: the call only fails. So a
 * library that has set such a handler keeps it. After `abort` it ends anyway. */
static void take_runtime(FnSignal set_signal, FnSetInvalid set_invalid) {
    if (set_signal) set_signal(SIGABRT, aborted);
    if (set_invalid) {
        _invalid_parameter_handler before = set_invalid(invalid_argument);
        if (before && before != invalid_argument) set_invalid(before);
    }
}

static void give_back_runtime(FnSignal set_signal, FnSetInvalid set_invalid) {
    if (set_signal) {
        FnAbort before = set_signal(SIGABRT, SIG_DFL);
        if (before != aborted && before != SIG_ERR) set_signal(SIGABRT, before);
    }
    if (set_invalid) {
        _invalid_parameter_handler before = set_invalid(NULL);
        if (before != invalid_argument) set_invalid(before);
    }
}

/* The kernel's name for the folder, worked out while the heap still works. */
static bool resolve_report_dir(void) {
    wchar_t given[PE_PATH_CAP];
    wchar_t full[PE_PATH_CAP];
    g_win.report_dir_nt_len = 0;
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, g_win.report_dir, -1, given, PE_PATH_CAP) <= 1) return false;
    const wchar_t *from = wcsncmp(given, L"\\\\?\\", 4) == 0 ? given + 4 : given;
    bool share = from != given && _wcsnicmp(from, L"UNC\\", 4) == 0;
    if (share) from += 4;
    const wchar_t *path = from;
    size_t n = wcslen(from);
    if (from == given) {
        n = GetFullPathNameW(given, PE_PATH_CAP, full, NULL);
        if (n == 0 || n >= PE_PATH_CAP) return false;
        path = full;
        if (n > 2 && full[0] == L'\\' && full[1] == L'\\') {
            share = true;
            path += 2;
            n -= 2;
        }
    }
    const wchar_t *lead = share ? L"\\??\\UNC\\" : L"\\??\\";
    size_t lead_len = wcslen(lead);
    if (lead_len + n + 2 > PE_PATH_CAP) return false;
    memcpy(g_win.report_dir_nt, lead, lead_len * sizeof(wchar_t));
    memcpy(g_win.report_dir_nt + lead_len, path, n * sizeof(wchar_t));
    n += lead_len;
    if (g_win.report_dir_nt[n - 1] != L'\\') g_win.report_dir_nt[n++] = L'\\';
    g_win.report_dir_nt[n] = L'\0';
    g_win.report_dir_nt_len = n;
    /* A drive, or a server with its share, is there or cannot be made. */
    size_t root = lead_len;
    for (int parts = share ? 2 : 1; parts > 0 && root < n; root++) {
        if (g_win.report_dir_nt[root] == L'\\') parts--;
    }
    g_win.report_dir_nt_root = root;
    return true;
}

static void release_handles(void) {
    if (g_win.wake_event) { CloseHandle(g_win.wake_event); g_win.wake_event = NULL; }
    if (g_win.done_event) { CloseHandle(g_win.done_event); g_win.done_event = NULL; }
    if (g_win.dbghelp_mod) { FreeLibrary(g_win.dbghelp_mod); g_win.dbghelp_mod = NULL; g_win.fn_minidump = NULL; }
}

void pe_crash_layout_report(PeCrashLayoutReport *out) {
    if (!out) return;
    out->status_size  = (uint32_t)sizeof(PeCrashStatus);
    out->status_align = (uint32_t)_Alignof(PeCrashStatus);
    out->report_size  = (uint32_t)sizeof(PeCrashLayoutReport);
    out->report_align = (uint32_t)_Alignof(PeCrashLayoutReport);
}

static int32_t install_common(
    const uint8_t *dir_ptr,     uint64_t dir_len,
    const uint8_t *name_ptr,    uint64_t name_len,
    const uint8_t *engine_ptr,  uint64_t engine_len,
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len,
    const uint8_t *data_ptr,    uint64_t data_len,
    const uint8_t *content_ptr, uint64_t content_len,
    const uint8_t *exe_ptr,     uint64_t exe_len,
    bool desktop_mode
) {
    bool installed = atomic_load_explicit(&g_win.installed, memory_order_acquire) != 0;
    if (dir_len >= sizeof(g_win.report_dir)) return -3;

    spin_lock(&g_win.data_lock);
    copy_slice_to_cstr(g_win.report_dir, sizeof(g_win.report_dir), dir_ptr, dir_len);
    copy_slice_to_cstr(g_win.name, sizeof(g_win.name), name_ptr, name_len);
    copy_slice_to_cstr(g_win.engine, sizeof(g_win.engine), engine_ptr, engine_len);
    copy_slice_to_cstr(g_win.game, sizeof(g_win.game), game_ptr, game_len);
    copy_slice_to_cstr(g_win.version, sizeof(g_win.version), version_ptr, version_len);
    copy_slice_to_cstr(g_win.card, sizeof(g_win.card), card_ptr, card_len);
    g_win.desktop_mode = desktop_mode;
    if (!installed) {
        g_win.log_head = g_win.log_count = g_win.log_total = 0;
        g_win.start_ms = GetTickCount64();
    }
    hidden_count = 0;
    hidden_add((const char *)data_ptr, data_len, "<game data>", true);
    hidden_add((const char *)content_ptr, content_len, "<game content>", true);
    hidden_add((const char *)exe_ptr, exe_len, "<game folder>", true);
    hidden_environment();
    bool folder_known = resolve_report_dir();
    if (installed) {
        spin_unlock(&g_win.data_lock);
        return folder_known ? 0 : -3;
    }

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
    if (!folder_known) {
        release_handles();
        return -3;
    }

    atomic_store_explicit(&g_win.stop_requested, 0, memory_order_relaxed);
    atomic_store_explicit(&g_win.handling_fault, 0, memory_order_relaxed);
    atomic_store_explicit(&g_win.progress, 0, memory_order_relaxed);
    g_win.wake_event = CreateEventW(NULL, FALSE, FALSE, NULL);
    g_win.done_event = CreateEventW(NULL, FALSE, FALSE, NULL);
    if (!g_win.wake_event || !g_win.done_event) {
        release_handles();
        return -1;
    }

    g_win.watcher_thread = CreateThread(NULL, 1024 * 1024, pe_win_watcher_main, NULL, STACK_SIZE_PARAM_IS_A_RESERVATION, NULL);
    if (!g_win.watcher_thread) {
        release_handles();
        return -2;
    }
    WaitForSingleObject(g_win.done_event, PE_WATCHER_WAIT_MS);

    g_win.prev_filter = SetUnhandledExceptionFilter(pe_win_unhandled_filter);
    g_win.vectored = AddVectoredExceptionHandler(1, heap_damaged);
    /* A program can have a C runtime of its own while its libraries share the one of Windows. */
    g_win.shared_runtime = GetModuleHandleW(L"ucrtbase.dll");
    g_win.shared_signal = NULL;
    g_win.shared_invalid = NULL;
    if (g_win.shared_runtime) {
        g_win.shared_signal = (FnSignal)(void *)GetProcAddress(g_win.shared_runtime, "signal");
        g_win.shared_invalid = (FnSetInvalid)(void *)GetProcAddress(g_win.shared_runtime, "_set_invalid_parameter_handler");
    }
    take_runtime(signal, _set_invalid_parameter_handler);
    take_runtime(g_win.shared_signal, g_win.shared_invalid);
    atomic_store_explicit(&g_win.installed, 1, memory_order_release);
    return 0;
}

int32_t pe_crash_install(
    const uint8_t *dir_ptr,     uint64_t dir_len,
    const uint8_t *name_ptr,    uint64_t name_len,
    const uint8_t *engine_ptr,  uint64_t engine_len,
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len
) {
    return install_common(dir_ptr, dir_len, name_ptr, name_len, engine_ptr, engine_len,
        game_ptr, game_len, version_ptr, version_len, card_ptr, card_len, NULL, 0, NULL, 0, NULL, 0, false);
}

int32_t pe_crash_uninstall(void) {
    if (atomic_load_explicit(&g_win.installed, memory_order_acquire) == 0) return 0;
    give_back_runtime(signal, _set_invalid_parameter_handler);
    give_back_runtime(g_win.shared_signal, g_win.shared_invalid);
    if (g_win.vectored) RemoveVectoredExceptionHandler(g_win.vectored);
    g_win.vectored = NULL;
    SetUnhandledExceptionFilter(g_win.prev_filter);
    atomic_store_explicit(&g_win.stop_requested, 1, memory_order_release);
    SetEvent(g_win.wake_event);
    WaitForSingleObject(g_win.watcher_thread, 2000);
    CloseHandle(g_win.watcher_thread);
    g_win.watcher_thread = NULL;
    release_handles();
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
    g_win.log_times[idx] = GetTickCount64() - g_win.start_ms;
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
    if (out_path_written) *out_path_written = 0;
    if (g_win.report_dir_nt_len == 0) return -1;
    size_t len = format_win_report(g_win_asked_buf, sizeof(g_win_asked_buf), (const char *)cause_ptr, (size_t)cause_len, NULL);
    ReportName name;
    HANDLE file = create_report(&name);
    if (!file) return -3;
    bool kept = write_all(file, g_win_asked_buf, len);
    CloseHandle(file);
    if (!kept) return -4;
    tidy_reports();
    if (out_path_ptr && out_path_len > 0) {
        /* The folder as it was given, with the slash that it uses. */
        BufWriter w = { .buf = (char *)out_path_ptr, .cap = (size_t)out_path_len, .len = 0 };
        bw_put_cstr(&w, g_win.report_dir);
        char last = w.len > 0 ? w.buf[w.len - 1] : '/';
        if (last != '/' && last != '\\') bw_put_char(&w, strchr(g_win.report_dir, '\\') ? '\\' : '/');
        bw_put_bytes(&w, name.text, name.len);
        bw_put_cstr(&w, ".txt");
        if (out_path_written) *out_path_written = (uint64_t)w.len;
    }
    return 0;
}

static volatile uint64_t g_stack_sink = 0;

__declspec(noinline) void deeper(uint64_t depth) {
    volatile uint8_t pad[1024];
    pad[depth & 1023] = (uint8_t)depth;
    if (depth != UINT64_MAX) deeper(depth + 1);
    g_stack_sink += pad[depth & 1023];
}

void pe_crash_trigger_trial(uint32_t kind) {
    switch (kind) {
        case PE_CRASH_TRIAL_HEAP:
        case PE_CRASH_TRIAL_OLD_HEAP:
            /* A thread that fails while it holds the heap's lock. */
            HeapLock(GetProcessHeap());
            [[fallthrough]];
        case PE_CRASH_TRIAL_FAULT: {
            volatile uint64_t *p = (volatile uint64_t *)(uintptr_t)8;
            *p = 1;
            break;
        }
        case PE_CRASH_TRIAL_STACK:
            deeper(1);
            break;
        case PE_CRASH_TRIAL_ABORT:
            abort();
        case PE_CRASH_TRIAL_ILLEGAL:
#if defined(__clang__)
            __builtin_trap();
#else
            __ud2();
#endif
            break;
        default:
            break;
    }
}

int32_t pe_crash_install_desktop(
    const uint8_t *dir_ptr,     uint64_t dir_len,
    const uint8_t *name_ptr,    uint64_t name_len,
    const uint8_t *engine_ptr,  uint64_t engine_len,
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len,
    const uint8_t *data_ptr,    uint64_t data_len,
    const uint8_t *content_ptr, uint64_t content_len,
    const uint8_t *exe_ptr,     uint64_t exe_len
) {
    return install_common(dir_ptr, dir_len, name_ptr, name_len, engine_ptr, engine_len,
        game_ptr, game_len, version_ptr, version_len, card_ptr, card_len, data_ptr, data_len,
        content_ptr, content_len, exe_ptr, exe_len, true);
}

int32_t pe_crash_set_desktop_facts(
    const uint8_t *name_ptr,    uint64_t name_len,
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len
) {
    if (name_ptr && name_len) {
        spin_lock(&g_win.data_lock);
        copy_slice_to_cstr(g_win.name, sizeof(g_win.name), name_ptr, name_len);
        spin_unlock(&g_win.data_lock);
    }
    return pe_crash_set_facts(game_ptr, game_len, version_ptr, version_len, card_ptr, card_len);
}

uint64_t pe_crash_desktop_preview(
    const uint8_t *cause_ptr, uint64_t cause_len,
    uint8_t *out_ptr,         uint64_t out_len
) {
    if (!out_ptr || !out_len) return 0;
    return (uint64_t)format_desktop_report((char *)out_ptr, out_len, (const char *)cause_ptr, cause_len, NULL);
}

/* Keep the same exported diagnostic symbol as the other desktop hosts. */
#if defined(__clang__)
__attribute__((noinline))
void pe_crash_trial_run_impl(uint32_t kind) __asm__("RNvNtCs1_5crash5Trial3run");
#endif
__declspec(noinline) void pe_crash_trial_run_impl(uint32_t kind) {
    const char *label = "--crash-test: Unknown";
    if (kind == PE_CRASH_TRIAL_PANIC) label = "--crash-test: Panic";
    else if (kind == PE_CRASH_TRIAL_FAULT) label = "--crash-test: Fault";
    else if (kind == PE_CRASH_TRIAL_STACK) label = "--crash-test: Overflow";
    else if (kind == PE_CRASH_TRIAL_HEAP || kind == PE_CRASH_TRIAL_OLD_HEAP) label = "--crash-test: Heap";
    else if (kind == PE_CRASH_TRIAL_ABORT) label = "--crash-test: Abort";
    else if (kind == PE_CRASH_TRIAL_ILLEGAL) label = "--crash-test: Illegal";
    pe_crash_push_log((const uint8_t *)label, (uint64_t)strlen(label));
    if (kind == PE_CRASH_TRIAL_PANIC) {
        const char *msg = "--crash-test asked for this panic";
        uint8_t pbuf[PE_PATH_CAP + 256];
        uint64_t pwritten = 0;
        int32_t rc = pe_crash_write_report_now((const uint8_t *)msg, (uint64_t)strlen(msg), pbuf, sizeof(pbuf), &pwritten);
        say(msg,strlen(msg));
        say("\n",1);
        if (rc == 0) {
            say((const char *)pbuf, (size_t)pwritten);
            say("\n",1);
        }
        TerminateProcess(GetCurrentProcess(), 101u);
    }
    pe_crash_trigger_trial(kind);
    g_stack_sink++; /* retain this caller for the native fault trial */
}

void pe_crash_run_trial(uint32_t kind) {
    pe_crash_trial_run_impl(kind);
    g_stack_sink++;
}

void pe_crash_exit_now(int32_t code) {
    TerminateProcess(GetCurrentProcess(), (UINT)code);
}

#endif /* _WIN32 */
