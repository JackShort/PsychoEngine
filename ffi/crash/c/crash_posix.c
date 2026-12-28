/*
 * pe_crash POSIX backend (macOS + Linux).
 *
 * Parity with `crates/desktop/src/crash/signal.rs`:
 *  - Static `sigaltstack` (64 KiB, zero heap allocation).
 *  - `sigaction(SA_SIGINFO | SA_ONSTACK)` for SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGTRAP, SIGABRT,
 *    saving previous actions and altstack so `pe_crash_uninstall()` cleanly restores them.
 *  - Dedicated watcher pthread woken over `FD_CLOEXEC` pipes; signal handler waits up to 5s.
 *  - Zero heap allocation anywhere in the signal handler or report formatter/writer.
 *  - Static 40-line x 1000-byte log ring buffer + pre-captured facts, Mach-O LC_UUID / ELF
 *    NT_GNU_BUILD_ID symbol ID, OS version, and `$HOME`/`$USER` privacy redaction.
 */

#include "pe_crash.h"

#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <execinfo.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>

#if defined(__APPLE__)
#include <mach-o/dyld.h>
#include <malloc/malloc.h>
#include <mach-o/loader.h>
#include <sys/attr.h>
#include <sys/sysctl.h>
#include <sys/ucontext.h>
#define PE_CRASH_THIS_PLAT PE_CRASH_PLAT_MACOS
#else
#include <elf.h>
#include <link.h>
#include <ucontext.h>
#define PE_CRASH_THIS_PLAT PE_CRASH_PLAT_LINUX
#endif

#define PE_ALTSTACK_SIZE  65536
#define PE_MAX_FRAMES     100
#define PE_REPORTS_KEPT   5
#define PE_REPORT_CAP     65536
#define PE_WATCHER_WAIT_MS 5000

static const int k_fatal_signals[6] = {
    SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGTRAP, SIGABRT
};
#define PE_FATAL_SIG_COUNT 6

typedef struct PeFaultSnapshot {
    int       sig;
    int       si_code;
    uintptr_t si_addr;
    uintptr_t pc;
    uintptr_t sp;
    uintptr_t fp;
    uintptr_t lr;
    uint32_t  how;
    uint32_t  is_overflow;
    uint32_t  is_main_thread;
    uintptr_t frames[PE_MAX_FRAMES];
    uint32_t  frame_count;
} PeFaultSnapshot;

static struct {
    _Atomic uint32_t installed;
    _Atomic uint32_t altstack_active;
    _Atomic uint32_t watcher_alive;
    _Atomic uint32_t closing;
    _Atomic uint32_t handling_fault;
    _Atomic uint32_t data_lock;
    _Atomic uint32_t desktop_mode;

    int       wake_pipe[2];
    int       done_pipe[2];
    pthread_t watcher_thread;
    bool      watcher_started;

    stack_t          prev_altstack;
    bool             have_prev_altstack;
    struct sigaction prev_actions[PE_FATAL_SIG_COUNT];
    bool             prev_actions_valid[PE_FATAL_SIG_COUNT];

    uint64_t start_ns;
    char report_dir[1024];
    char name[128];
    char engine[128];
    char game[256];
    char version[128];
    char card[256];
    char os_ver[160];
    char os_short[96];
    char arch_name[32];
    char prog_name[128];
    char symbol_id[96];


    char     log_lines[PE_CRASH_LOG_CAP][PE_CRASH_LOG_LINE_MAX];
    uint32_t log_lens[PE_CRASH_LOG_CAP];
    double   log_times_s[PE_CRASH_LOG_CAP];
    uint32_t log_head;
    uint32_t log_count;
    uint32_t log_total;

    PeFaultSnapshot fault;
} g_crash = {
    .wake_pipe = {-1, -1},
    .done_pipe = {-1, -1},
};

static alignas(16) uint8_t g_altstack_mem[PE_ALTSTACK_SIZE];
static char g_report_buf[PE_REPORT_CAP];

/* --- Spin / try-lock helpers (no pthread_mutex in fault path) --- */

static void spin_lock(_Atomic uint32_t *lk) {
    uint32_t expected = 0;
    while (!atomic_compare_exchange_weak_explicit(
        lk, &expected, 1, memory_order_acquire, memory_order_relaxed)) {
        expected = 0;
    }
}

static bool spin_trylock(_Atomic uint32_t *lk) {
    uint32_t expected = 0;
    return atomic_compare_exchange_strong_explicit(
        lk, &expected, 1, memory_order_acquire, memory_order_relaxed);
}

static void spin_unlock(_Atomic uint32_t *lk) {
    atomic_store_explicit(lk, 0, memory_order_release);
}

/* --- Zero-alloc bounded string writer --- */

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
    if (!s) return;
    bw_put_bytes(w, s, strlen(s));
}

static void bw_put_char(BufWriter *w, char c) {
    if (w->len < w->cap) w->buf[w->len++] = c;
}

static void bw_put_u64(BufWriter *w, uint64_t v) {
    char tmp[24];
    size_t n = 0;
    if (v == 0) {
        bw_put_char(w, '0');
        return;
    }
    while (v > 0 && n < sizeof(tmp)) {
        tmp[n++] = (char)('0' + (v % 10));
        v /= 10;
    }
    while (n > 0) bw_put_char(w, tmp[--n]);
}

static void bw_put_hex(BufWriter *w, uint64_t v, size_t min_digits) {
    static const char k_hex[] = "0123456789abcdef";
    char tmp[16];
    size_t n = 0;
    do {
        tmp[n++] = k_hex[v & 0xfu];
        v >>= 4;
    } while ((v > 0 || n < min_digits) && n < sizeof(tmp));
    bw_put_cstr(w, "0x");
    while (n > 0) bw_put_char(w, tmp[--n]);
}

static uint64_t monotonic_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) == 0) {
        return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
    }
    return 0;
}

static void bw_put_u64_pad(BufWriter *w, uint64_t v, size_t width, char pad) {
    char tmp[24];
    size_t n = 0;
    if (v == 0) {
        tmp[n++] = '0';
    } else {
        while (v > 0 && n < sizeof(tmp)) {
            tmp[n++] = (char)('0' + (v % 10));
            v /= 10;
        }
    }
    while (n < width) bw_put_char(w, pad), width--;
    while (n > 0) bw_put_char(w, tmp[--n]);
}

static void bw_put_fixed(BufWriter *w, double v, uint32_t decimals) {
    if (v < 0.0) {
        bw_put_char(w, '-');
        v = -v;
    }
    uint64_t scale = 1;
    for (uint32_t i = 0; i < decimals; i++) scale *= 10;
    uint64_t scaled = (uint64_t)(v * (double)scale + 0.5);
    bw_put_u64(w, scaled / scale);
    bw_put_char(w, '.');
    bw_put_u64_pad(w, scaled % scale, decimals, '0');
}

#include "pe_crash_hidden.h"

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

/* --- OS version & executable symbol ID detection (called once at install or on demand) --- */

static void detect_os_version(char *dst, size_t cap) {
    if (!dst || cap == 0) return;
    BufWriter w = { .buf = dst, .cap = cap - 1, .len = 0 };
#if defined(__APPLE__)
    char prod[64] = {0};
    char build[64] = {0};
    char arch[64] = {0};
    size_t sz = sizeof(prod) - 1;
    (void)sysctlbyname("kern.osproductversion", prod, &sz, NULL, 0);
    sz = sizeof(build) - 1;
    (void)sysctlbyname("kern.osversion", build, &sz, NULL, 0);
    sz = sizeof(arch) - 1;
    (void)sysctlbyname("hw.machine", arch, &sz, NULL, 0);
    bw_put_cstr(&w, "macOS ");
    bw_put_cstr(&w, prod[0] ? prod : "unknown");
    if (build[0]) {
        bw_put_cstr(&w, " (");
        bw_put_cstr(&w, build);
        bw_put_char(&w, ')');
    }
    if (arch[0]) {
        bw_put_char(&w, ' ');
        bw_put_cstr(&w, arch);
    }
#else
    struct utsname u;
    if (uname(&u) == 0) {
        bw_put_cstr(&w, u.sysname);
        bw_put_char(&w, ' ');
        bw_put_cstr(&w, u.release);
        bw_put_char(&w, ' ');
        bw_put_cstr(&w, u.machine);
    } else {
        bw_put_cstr(&w, "Linux");
    }
#endif
    dst[w.len] = '\0';
}

#if !defined(__APPLE__)
typedef struct ElfBuildIdCtx {
    char  *dst;
    size_t cap;
    bool   found;
} ElfBuildIdCtx;

static int elf_build_id_cb(struct dl_phdr_info *info, size_t size, void *data) {
    (void)size;
    ElfBuildIdCtx *ctx = (ElfBuildIdCtx *)data;
    if (ctx->found) return 1;
    /* Main executable has empty dlpi_name */
    if (info->dlpi_name && info->dlpi_name[0] != '\0') return 0;
    static const char k_hex[] = "0123456789ABCDEF";
    for (ElfW(Half) i = 0; i < info->dlpi_phnum; i++) {
        const ElfW(Phdr) *ph = &info->dlpi_phdr[i];
        if (ph->p_type != PT_NOTE) continue;
        const uint8_t *p = (const uint8_t *)(info->dlpi_addr + ph->p_vaddr);
        const uint8_t *end = p + ph->p_memsz;
        while (p + sizeof(ElfW(Nhdr)) <= end) {
            const ElfW(Nhdr) *nh = (const ElfW(Nhdr) *)p;
            size_t name_off = sizeof(ElfW(Nhdr));
            size_t desc_off = name_off + ((nh->n_namesz + 3u) & ~3u);
            size_t next_off = desc_off + ((nh->n_descsz + 3u) & ~3u);
            if (p + next_off > end) break;
            if (nh->n_type == NT_GNU_BUILD_ID && nh->n_namesz == 4 &&
                memcmp(p + name_off, "GNU", 4) == 0 && nh->n_descsz > 0) {
                const uint8_t *id = p + desc_off;
                size_t pos = 0;
                for (uint32_t j = 0; j < nh->n_descsz && pos + 2 < ctx->cap; j++) {
                    ctx->dst[pos++] = k_hex[id[j] >> 4];
                    ctx->dst[pos++] = k_hex[id[j] & 0xfu];
                }
                ctx->dst[pos] = '\0';
                ctx->found = true;
                return 1;
            }
            p += next_off;
        }
    }
    return 0;
}
#endif

#if defined(__APPLE__)
static bool extract_macho_uuid(const struct mach_header *hdr, char *dst, size_t cap) {
    if (!hdr || !dst || cap < 33) return false;
    static const char k_hex[] = "0123456789ABCDEF";
    const uint8_t *cmd_ptr = NULL;
    uint32_t ncmds = 0;
    if (hdr->magic == MH_MAGIC_64) {
        const struct mach_header_64 *h64 = (const struct mach_header_64 *)hdr;
        cmd_ptr = (const uint8_t *)(h64 + 1);
        ncmds = h64->ncmds;
    } else if (hdr->magic == MH_MAGIC) {
        cmd_ptr = (const uint8_t *)(hdr + 1);
        ncmds = hdr->ncmds;
    } else {
        return false;
    }
    for (uint32_t i = 0; i < ncmds; i++) {
        const struct load_command *lc = (const struct load_command *)cmd_ptr;
        if (lc->cmdsize < sizeof(struct load_command)) break;
        if (lc->cmd == LC_UUID && lc->cmdsize >= sizeof(struct uuid_command)) {
            const struct uuid_command *uc = (const struct uuid_command *)lc;
            size_t pos = 0;
            for (int j = 0; j < 16 && pos + 2 < cap; j++) {
                dst[pos++] = k_hex[uc->uuid[j] >> 4];
                dst[pos++] = k_hex[uc->uuid[j] & 0xfu];
            }
            dst[pos] = '\0';
            return pos == 32;
        }
        cmd_ptr += lc->cmdsize;
    }
    return false;
}
#endif

static void detect_symbol_id(char *dst, size_t cap) {
    if (!dst || cap == 0) return;
    dst[0] = '\0';
#if defined(__APPLE__)
    const struct mach_header *hdr0 = _dyld_get_image_header(0);
    if (extract_macho_uuid(hdr0, dst, cap)) return;
    Dl_info dli;
    if (dladdr((const void *)detect_symbol_id, &dli) != 0 && dli.dli_fbase) {
        if (extract_macho_uuid((const struct mach_header *)dli.dli_fbase, dst, cap)) return;
    }
    if (cap >= 5) memcpy(dst, "none", 5);
#else
    ElfBuildIdCtx ctx = { .dst = dst, .cap = cap, .found = false };
    (void)dl_iterate_phdr(elf_build_id_cb, &ctx);
    if (!ctx.found && cap >= 5) memcpy(dst, "none", 5);
#endif
}

static void detect_os_and_prog(void) {
    detect_os_version(g_crash.os_ver, sizeof(g_crash.os_ver));
    BufWriter sw = { .buf = g_crash.os_short, .cap = sizeof(g_crash.os_short) - 1, .len = 0 };
#if defined(__APPLE__)
    char prod[64] = {0};
    size_t sz = sizeof(prod) - 1;
    (void)sysctlbyname("kern.osproductversion", prod, &sz, NULL, 0);
    bw_put_cstr(&sw, "macOS ");
    bw_put_cstr(&sw, prod[0] ? prod : "unknown");
#else
    struct utsname u;
    if (uname(&u) == 0) {
        bw_put_cstr(&sw, u.sysname);
        bw_put_char(&sw, ' ');
        bw_put_cstr(&sw, u.release);
    } else {
        bw_put_cstr(&sw, "Linux");
    }
#endif
    g_crash.os_short[sw.len] = '\0';

#if defined(__aarch64__)
    copy_slice_to_cstr(g_crash.arch_name, sizeof(g_crash.arch_name), (const uint8_t *)"aarch64", 7);
#elif defined(__x86_64__)
    copy_slice_to_cstr(g_crash.arch_name, sizeof(g_crash.arch_name), (const uint8_t *)"x86_64", 6);
#else
    copy_slice_to_cstr(g_crash.arch_name, sizeof(g_crash.arch_name), (const uint8_t *)"unknown", 7);
#endif

    g_crash.prog_name[0] = '\0';
#if defined(__APPLE__)
    const char *img0 = _dyld_get_image_name(0);
    if (img0 && img0[0]) {
        const char *base = strrchr(img0, '/');
        base = base ? base + 1 : img0;
        copy_slice_to_cstr(g_crash.prog_name, sizeof(g_crash.prog_name), (const uint8_t *)base, (uint64_t)strlen(base));
    }
#endif
    if (!g_crash.prog_name[0]) {
        const char *nm = g_crash.name[0] ? g_crash.name : "psychoengine-player";
        copy_slice_to_cstr(g_crash.prog_name, sizeof(g_crash.prog_name), (const uint8_t *)nm, (uint64_t)strlen(nm));
    }
}

/* --- Signal name & code helpers --- */

static const char *signal_short_name(int sig) {
    switch (sig) {
        case SIGSEGV: return "SIGSEGV";
        case SIGBUS:  return "SIGBUS";
        case SIGILL:  return "SIGILL";
        case SIGFPE:  return "SIGFPE";
        case SIGTRAP: return "SIGTRAP";
        case SIGABRT: return "SIGABRT";
        default:      return "UNKNOWN";
    }
}

static const char *signal_human_desc(int sig) {
    switch (sig) {
        case SIGSEGV:
        case SIGBUS:  return "access violation";
        case SIGILL:  return "illegal instruction";
        case SIGFPE:  return "arithmetic error";
        case SIGTRAP: return "a check in the program or a library failed";
        case SIGABRT: return "the program or a library gave up";
        default:      return "signal";
    }
}

static const char *signal_name(int sig) {
    switch (sig) {
        case SIGSEGV: return "SIGSEGV (segmentation fault)";
        case SIGBUS:  return "SIGBUS (bus error)";
        case SIGILL:  return "SIGILL (illegal instruction)";
        case SIGFPE:  return "SIGFPE (arithmetic exception)";
        case SIGTRAP: return "SIGTRAP (trace/breakpoint trap)";
        case SIGABRT: return "SIGABRT (abort)";
        default:      return "UNKNOWN_SIGNAL";
    }
}

/* --- Zero-alloc report formatter (shared by live signal watcher AND preview test API) --- */

static size_t format_report_into(
    char *dst,
    size_t dst_cap,
    const char *cause,
    size_t cause_len,
    const PeFaultSnapshot *fault
) {
    if (!dst || dst_cap == 0) return 0;
    BufWriter w = { .buf = dst, .cap = dst_cap, .len = 0 };

    bw_put_cstr(&w, "=== PsychoEngine Crash Report ===\n");
    bw_put_cstr(&w, "engine: ");
    bw_put_cstr(&w, g_crash.engine[0] ? g_crash.engine : "unknown");
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "game: ");
    bw_put_cstr(&w, g_crash.game[0] ? g_crash.game : "unknown");
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "version: ");
    bw_put_cstr(&w, g_crash.version[0] ? g_crash.version : "unknown");
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "card: ");
    bw_put_cstr(&w, g_crash.card[0] ? g_crash.card : "unknown");
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "os: ");
    bw_put_cstr(&w, g_crash.os_ver[0] ? g_crash.os_ver : "unknown");
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "symbol_id: ");
    bw_put_cstr(&w, g_crash.symbol_id[0] ? g_crash.symbol_id : "unavailable");
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "closing: ");
    bw_put_cstr(&w, atomic_load_explicit(&g_crash.closing, memory_order_relaxed) ? "yes\n" : "no\n");

    if (fault) {
        bw_put_cstr(&w, "signal: ");
        bw_put_cstr(&w, signal_name(fault->sig));
        bw_put_cstr(&w, " (");
        bw_put_u64(&w, (uint64_t)(fault->sig > 0 ? fault->sig : 0));
        bw_put_cstr(&w, "), code=");
        bw_put_u64(&w, (uint64_t)(fault->si_code > 0 ? fault->si_code : 0));
        bw_put_cstr(&w, ", addr=");
        bw_put_hex(&w, (uint64_t)fault->si_addr, 1);
        bw_put_cstr(&w, ", pc=");
        bw_put_hex(&w, (uint64_t)fault->pc, 1);
        bw_put_char(&w, '\n');

        if (fault->frame_count > 0) {
            bw_put_cstr(&w, "\n--- Backtrace ---\n");
            for (uint32_t i = 0; i < fault->frame_count && i < PE_MAX_FRAMES; i++) {
                bw_put_cstr(&w, "  #");
                bw_put_u64(&w, i);
                bw_put_char(&w, ' ');
                bw_put_hex(&w, (uint64_t)fault->frames[i], 12);
                Dl_info dli;
                if (dladdr((void *)fault->frames[i], &dli) != 0 && dli.dli_fname) {
                    const char *base = strrchr(dli.dli_fname, '/');
                    base = base ? base + 1 : dli.dli_fname;
                    bw_put_char(&w, ' ');
                    bw_put_cstr(&w, base);
                    if (dli.dli_fbase && fault->frames[i] >= (uintptr_t)dli.dli_fbase) {
                        bw_put_char(&w, '+');
                        bw_put_hex(&w, (uint64_t)(fault->frames[i] - (uintptr_t)dli.dli_fbase), 1);
                    }
                    if (dli.dli_sname) {
                        bw_put_char(&w, ' ');
                        bw_put_cstr(&w, dli.dli_sname);
                    }
                }
                bw_put_char(&w, '\n');
            }
        }
    } else if (cause && cause_len > 0) {
        bw_put_cstr(&w, "cause: ");
        hidden_write(&w, cause, cause_len);
        bw_put_char(&w, '\n');
    }

    bw_put_cstr(&w, "\n--- Recent Log ---\n");
    bool locked = spin_trylock(&g_crash.data_lock);
    uint32_t count = g_crash.log_count;
    if (count > PE_CRASH_LOG_CAP) count = PE_CRASH_LOG_CAP;
    uint32_t start = (g_crash.log_head + PE_CRASH_LOG_CAP - count) % PE_CRASH_LOG_CAP;
    for (uint32_t i = 0; i < count; i++) {
        uint32_t idx = (start + i) % PE_CRASH_LOG_CAP;
        uint32_t llen = g_crash.log_lens[idx];
        if (llen > PE_CRASH_LOG_LINE_MAX) llen = PE_CRASH_LOG_LINE_MAX;
        hidden_write(&w, g_crash.log_lines[idx], llen);
        bw_put_char(&w, '\n');
    }
    if (locked) spin_unlock(&g_crash.data_lock);

    return w.len;
}

/* --- Desktop crash report formatter & file manager (`origin/main:crates/desktop/src/crash.rs`) --- */

static const char *k_saved_notice = "A report was saved on this computer. It has not been sent to anyone.";

typedef struct UtcTime {
    uint64_t year, month, day, hour, minute, second, millis;
} UtcTime;

static UtcTime utc_time_now(void) {
    struct timeval tv;
    if (gettimeofday(&tv, NULL) != 0) {
        tv.tv_sec = (time_t)time(NULL);
        tv.tv_usec = 0;
    }
    uint64_t secs = tv.tv_sec > 0 ? (uint64_t)tv.tv_sec : 0;
    uint64_t ms = tv.tv_usec >= 0 ? (uint64_t)(tv.tv_usec / 1000) : 0;
    uint64_t days = secs / 86400ULL + 719468ULL;
    uint64_t era = days / 146097ULL;
    uint64_t day = days % 146097ULL;
    uint64_t year = (day - day / 1460ULL + day / 36524ULL - day / 146096ULL) / 365ULL;
    day = day - (365ULL * year + year / 4ULL - year / 100ULL);
    uint64_t mp = (5ULL * day + 2ULL) / 153ULL;
    UtcTime t;
    t.year   = era * 400ULL + year + (mp >= 10ULL ? 1ULL : 0ULL);
    t.month  = mp < 10ULL ? mp + 3ULL : mp - 9ULL;
    t.day    = day - (153ULL * mp + 2ULL) / 5ULL + 1ULL;
    t.hour   = (secs / 3600ULL) % 24ULL;
    t.minute = (secs / 60ULL) % 60ULL;
    t.second = secs % 60ULL;
    t.millis = ms;
    return t;
}

static void bw_put_place_plain(BufWriter *w, uintptr_t addr) {
    Dl_info dli;
    if (addr != 0 && dladdr((const void *)addr, &dli) != 0 && dli.dli_fname && dli.dli_fbase) {
        const char *base = strrchr(dli.dli_fname, '/');
        base = base ? base + 1 : dli.dli_fname;
        bw_put_cstr(w, base);
        bw_put_char(w, '+');
        uint64_t off = addr >= (uintptr_t)dli.dli_fbase ? (uint64_t)(addr - (uintptr_t)dli.dli_fbase) : 0;
        bw_put_hex(w, off, 1);
    } else {
        bw_put_cstr(w, "no module, ");
        bw_put_hex(w, (uint64_t)addr, 1);
    }
}

static void bw_put_place_full(BufWriter *w, uintptr_t addr) {
    bw_put_place_plain(w, addr);
    Dl_info dli;
    if (addr != 0 && dladdr((const void *)addr, &dli) != 0 && dli.dli_fname && dli.dli_fbase && dli.dli_sname) {
        const char *base = strrchr(dli.dli_fname, '/');
        base = base ? base + 1 : dli.dli_fname;
        /* Program symbols are resolved offline by scripts/crash_symbols.py (matches origin/main). */
        if (strcmp(base, g_crash.prog_name) != 0 && (uintptr_t)dli.dli_saddr > (uintptr_t)dli.dli_fbase) {
            bw_put_cstr(w, "  ");
            bw_put_cstr(w, dli.dli_sname);
        }
    }
}

static void bw_put_fault_what(BufWriter *w, const PeFaultSnapshot *f) {
    if (f->is_overflow) {
        bw_put_cstr(w, "stack overflow");
    } else {
        bw_put_cstr(w, signal_human_desc(f->sig));
        if (f->sig == SIGSEGV || f->sig == SIGBUS) {
            const char *how_str = NULL;
            if (f->how == 1) how_str = "reading";
            else if (f->how == 2) how_str = "writing";
            else if (f->how == 3) how_str = "running code at";
            if (how_str) {
                bw_put_char(w, ' ');
                bw_put_cstr(w, how_str);
                bw_put_cstr(w, " address ");
                bw_put_hex(w, (uint64_t)f->si_addr, 1);
            }
        }
    }
    bw_put_cstr(w, " (signal ");
    bw_put_u64(w, (uint64_t)(f->sig > 0 ? f->sig : 0));
    bw_put_cstr(w, ", ");
    bw_put_cstr(w, signal_short_name(f->sig));
    bw_put_cstr(w, ") in ");
    bw_put_place_plain(w, f->frame_count > 0 ? f->frames[0] : f->pc);
}

static size_t format_desktop_report_into(
    char *dst,
    size_t dst_cap,
    const char *cause,
    size_t cause_len,
    const PeFaultSnapshot *fault,
    const uintptr_t *panic_frames,
    uint32_t panic_frame_count
) {
    if (!dst || dst_cap == 0) return 0;
    BufWriter w = { .buf = dst, .cap = dst_cap, .len = 0 };
    UtcTime t = utc_time_now();
    uint64_t now_ns = monotonic_ns();
    double after_s = (now_ns > g_crash.start_ns) ? (double)(now_ns - g_crash.start_ns) / 1e9 : 0.0;

    bw_put_cstr(&w, g_crash.name[0] ? g_crash.name : "PsychoEngine");
    bw_put_cstr(&w, " stopped because of an error.\n");
    bw_put_cstr(&w, "This file was written on this computer and has not been sent to anyone.\n\n");

    bw_put_cstr(&w, "What happened: ");
    if (fault) {
        bw_put_fault_what(&w, fault);
    } else if (cause && cause_len > 0) {
        hidden_write(&w, cause, cause_len);
    } else {
        bw_put_cstr(&w, "unknown error");
    }
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "Time:          ");
    bw_put_u64_pad(&w, t.year, 4, '0'); bw_put_char(&w, '-');
    bw_put_u64_pad(&w, t.month, 2, '0'); bw_put_char(&w, '-');
    bw_put_u64_pad(&w, t.day, 2, '0'); bw_put_char(&w, ' ');
    bw_put_u64_pad(&w, t.hour, 2, '0'); bw_put_char(&w, ':');
    bw_put_u64_pad(&w, t.minute, 2, '0'); bw_put_char(&w, ':');
    bw_put_u64_pad(&w, t.second, 2, '0');
    bw_put_cstr(&w, " UTC, ");
    bw_put_fixed(&w, after_s, 1);
    bw_put_cstr(&w, " s after the start\n");

    bw_put_cstr(&w, "Game:          ");
    bw_put_cstr(&w, g_crash.game[0] ? g_crash.game : "unknown");
    bw_put_char(&w, '\n');

    if (g_crash.version[0]) {
        bw_put_cstr(&w, "Version:       ");
        bw_put_cstr(&w, g_crash.version);
        bw_put_char(&w, '\n');
    }

    bw_put_cstr(&w, "Engine:        ");
    bw_put_cstr(&w, g_crash.engine[0] ? g_crash.engine : "PsychoEngine 0.2.0");
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "System:        ");
    bw_put_cstr(&w, g_crash.os_short[0] ? g_crash.os_short : "unknown");
    bw_put_cstr(&w, ", ");
    bw_put_cstr(&w, g_crash.arch_name[0] ? g_crash.arch_name : "unknown");
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "Symbols:       ");
    bw_put_cstr(&w, g_crash.symbol_id[0] ? g_crash.symbol_id : "none");
    if (g_crash.prog_name[0]) {
        bw_put_cstr(&w, " (");
        bw_put_cstr(&w, g_crash.prog_name);
        bw_put_char(&w, ')');
    }
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "Graphics card: ");
    bw_put_cstr(&w, g_crash.card[0] ? g_crash.card : "none opened");
    bw_put_char(&w, '\n');

    bw_put_cstr(&w, "\nLast messages, in seconds after the start\n");
    bool locked = spin_trylock(&g_crash.data_lock);
    if (!locked) {
        bw_put_cstr(&w, "  lost, the crash came while one was written\n");
    } else if (g_crash.log_count == 0) {
        bw_put_cstr(&w, "  none\n");
    } else {
        uint32_t count = g_crash.log_count;
        if (count > PE_CRASH_LOG_CAP) count = PE_CRASH_LOG_CAP;
        uint32_t start = (g_crash.log_head + PE_CRASH_LOG_CAP - count) % PE_CRASH_LOG_CAP;
        for (uint32_t i = 0; i < count; i++) {
            uint32_t idx = (start + i) % PE_CRASH_LOG_CAP;
            uint32_t llen = g_crash.log_lens[idx];
            if (llen > PE_CRASH_LOG_LINE_MAX) llen = PE_CRASH_LOG_LINE_MAX;
            bw_put_cstr(&w, "  ");
            bw_put_fixed(&w, g_crash.log_times_s[idx], 3);
            bw_put_cstr(&w, "  ");
            hidden_write(&w, g_crash.log_lines[idx], llen);
            bw_put_char(&w, '\n');
        }
        spin_unlock(&g_crash.data_lock);
    }

    if (fault) {
        bw_put_cstr(&w, "\nStack of the ");
        bw_put_cstr(&w, fault->is_main_thread ? "main" : "failed");
        bw_put_cstr(&w, " thread, innermost call first\n");
        uint32_t out_idx = 0;
        if (fault->frame_count > 0) {
            bw_put_cstr(&w, "  ");
            bw_put_u64_pad(&w, out_idx++, 3, ' ');
            bw_put_cstr(&w, "  ");
            bw_put_place_full(&w, fault->frames[0]);
            bw_put_char(&w, '\n');
        }
        if (fault->lr != 0 && (fault->frame_count < 2 || fault->lr != fault->frames[1])) {
            Dl_info dli_lr;
            if (dladdr((const void *)fault->lr, &dli_lr) != 0 && dli_lr.dli_fbase) {
                bw_put_cstr(&w, "  ");
                bw_put_u64_pad(&w, out_idx++, 3, ' ');
                bw_put_cstr(&w, "  ");
                bw_put_place_full(&w, fault->lr);
                bw_put_char(&w, '\n');
            }
        }
        for (uint32_t i = 1; i < fault->frame_count && out_idx < PE_MAX_FRAMES; i++) {
            bw_put_cstr(&w, "  ");
            bw_put_u64_pad(&w, out_idx++, 3, ' ');
            bw_put_cstr(&w, "  ");
            bw_put_place_full(&w, fault->frames[i]);
            bw_put_char(&w, '\n');
        }
#if defined(__APPLE__)
        bw_put_cstr(&w, "\nmacOS keeps a crash log of all threads too. The Console app lists it under Crash Reports.\n");
#endif
    } else if (panic_frames && panic_frame_count > 0) {
        bw_put_cstr(&w, "\nStack, innermost call first\n");
        for (uint32_t i = 0; i < panic_frame_count && i < PE_MAX_FRAMES; i++) {
            bw_put_cstr(&w, "  ");
            bw_put_u64_pad(&w, i, 3, ' ');
            bw_put_cstr(&w, "  ");
            bw_put_place_full(&w, panic_frames[i]);
            bw_put_char(&w, '\n');
        }
    }

    return w.len;
}

static void mkdirs_for_path(char *path, size_t len) {
    for (size_t i = 1; i < len; i++) {
        if (path[i] == '/') {
            path[i] = '\0';
            (void)mkdir(path, 0755);
            path[i] = '/';
        }
    }
}

static bool is_desktop_report_name(const char *name) {
    size_t len = strlen(name);
    if (len < 24) return false;
    const char *ext = name + len - 4;
    if (strcmp(ext, ".txt") != 0 && strcmp(ext, ".dmp") != 0) return false;
    /* YYYY-MM-DD-HHMMSSmmm-<pid>.txt -> 5 dash-separated digit parts, lengths 4,2,2,9,1+ */
    const size_t want[4] = {4, 2, 2, 9};
    size_t pos = 0;
    for (int part = 0; part < 4; part++) {
        for (size_t k = 0; k < want[part]; k++) {
            if (pos >= len - 4 || name[pos] < '0' || name[pos] > '9') return false;
            pos++;
        }
        if (pos >= len - 4 || name[pos] != '-') return false;
        pos++;
    }
    if (pos >= len - 4) return false;
    while (pos < len - 4) {
        if (name[pos] < '0' || name[pos] > '9') return false;
        pos++;
    }
    return true;
}

static void tidy_desktop_reports(const char *folder) {
    char names[64][96];
    size_t n = 0;
#if defined(__APPLE__)
    /* opendir allocates a DIR and its buffer. The interrupted thread can
       hold malloc's lock, so let the kernel fill our own buffer directly. */
    int fd = open(folder, O_RDONLY | O_CLOEXEC | O_DIRECTORY);
    if (fd < 0) return;
    struct attrlist wanted = {
        .bitmapcount = ATTR_BIT_MAP_COUNT,
        .commonattr = ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_NAME
    };
    struct listed {
        uint32_t size;
        attribute_set_t attributes;
        attrreference_t name;
    };
    _Alignas(uint64_t) char entries[8192];
    while (n < 64) {
        int count = getattrlistbulk(fd, &wanted, entries, sizeof(entries), FSOPT_PACK_INVAL_ATTRS);
        if (count <= 0) break;
        size_t at = 0;
        for (int i = 0; i < count && n < 64; ++i) {
            struct listed found;
            if (sizeof(found) > sizeof(entries) - at) break;
            memcpy(&found, entries + at, sizeof(found));
            if (found.size < sizeof(found) || found.size > sizeof(entries) - at) break;
            const char *row = entries + at;
            at += found.size;
            if (!(found.attributes.commonattr & ATTR_CMN_NAME) || found.name.attr_dataoffset < 0) continue;
            size_t start = offsetof(struct listed, name) + (size_t)found.name.attr_dataoffset;
            size_t length = found.name.attr_length;
            if (!length || length > sizeof(names[0]) || start > found.size || length > found.size - start) continue;
            const char *file = row + start;
            if (!file[length - 1] && is_desktop_report_name(file)) memcpy(names[n++], file, length);
        }
    }
    close(fd);
#else
    DIR *d = opendir(folder);
    if (!d) return;
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL && n < 64) {
        if (is_desktop_report_name(ent->d_name) && strlen(ent->d_name) < sizeof(names[0])) {
            strcpy(names[n++], ent->d_name);
        }
    }
    closedir(d);
#endif
    /* Insertion sort ascending */
    for (size_t i = 1; i < n; i++) {
        char cur[96];
        strcpy(cur, names[i]);
        size_t j = i;
        while (j > 0 && strcmp(names[j - 1], cur) > 0) {
            strcpy(names[j], names[j - 1]);
            j--;
        }
        strcpy(names[j], cur);
    }
    /* Deduplicate stems */
    char stems[64][96];
    size_t ns = 0;
    for (size_t i = 0; i < n; i++) {
        size_t slen = strlen(names[i]) - 4;
        if (ns == 0 || strlen(stems[ns - 1]) != slen || memcmp(stems[ns - 1], names[i], slen) != 0) {
            memcpy(stems[ns], names[i], slen);
            stems[ns][slen] = '\0';
            ns++;
        }
    }
    if (ns <= PE_REPORTS_KEPT) return;
    size_t drop = ns - PE_REPORTS_KEPT;
    char full[1280];
    for (size_t i = 0; i < n; i++) {
        size_t slen = strlen(names[i]) - 4;
        for (size_t k = 0; k < drop; k++) {
            if (strlen(stems[k]) == slen && memcmp(stems[k], names[i], slen) == 0) {
                BufWriter fw = { .buf = full, .cap = sizeof(full) - 1, .len = 0 };
                bw_put_cstr(&fw, folder);
                if (fw.len > 0 && full[fw.len - 1] != '/') bw_put_char(&fw, '/');
                bw_put_cstr(&fw, names[i]);
                full[fw.len] = '\0';
                (void)unlink(full);
                break;
            }
        }
    }
}

static int32_t write_desktop_report_file(
    const char *buf,
    size_t len,
    char *out_path,
    size_t out_path_cap,
    uint64_t *out_path_written
) {
    if (out_path_written) *out_path_written = 0;
    if (!g_crash.report_dir[0]) return -1;

    UtcTime t = utc_time_now();
    uint64_t pid = (uint64_t)getpid();
    char path[1280];
    int fd = -1;
    size_t path_len = 0;
    for (uint32_t attempt = 0; attempt < 64; attempt++) {
        uint64_t ms = (t.millis + attempt) % 1000ULL;
        uint64_t sec = t.second + (t.millis + attempt) / 1000ULL;
        BufWriter pw = { .buf = path, .cap = sizeof(path) - 1, .len = 0 };
        bw_put_cstr(&pw, g_crash.report_dir);
        if (pw.len > 0 && path[pw.len - 1] != '/') bw_put_char(&pw, '/');
        bw_put_u64_pad(&pw, t.year, 4, '0'); bw_put_char(&pw, '-');
        bw_put_u64_pad(&pw, t.month, 2, '0'); bw_put_char(&pw, '-');
        bw_put_u64_pad(&pw, t.day, 2, '0'); bw_put_char(&pw, '-');
        bw_put_u64_pad(&pw, t.hour, 2, '0');
        bw_put_u64_pad(&pw, t.minute, 2, '0');
        bw_put_u64_pad(&pw, sec % 60ULL, 2, '0');
        bw_put_u64_pad(&pw, ms, 3, '0');
        bw_put_char(&pw, '-');
        bw_put_u64(&pw, pid);
        bw_put_cstr(&pw, ".txt");
        path[pw.len] = '\0';
        path_len = pw.len;

        mkdirs_for_path(path, path_len);
        fd = open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0644);
        if (fd >= 0) break;
        if (errno != EEXIST) return -2;
    }
    if (fd < 0) return -3;

    size_t off = 0;
    while (off < len) {
        ssize_t n = write(fd, buf + off, len - off);
        if (n < 0) {
            if (errno == EINTR) continue;
            close(fd);
            (void)unlink(path);
            return -4;
        }
        off += (size_t)n;
    }
    close(fd);


    if (out_path && out_path_cap > 0) {
        size_t copy = path_len < out_path_cap ? path_len : out_path_cap;
        memcpy(out_path, path, copy);
        if (out_path_written) *out_path_written = (uint64_t)copy;
    }
    return 0;
}

static void write_stderr_raw(const char *s, size_t n) {
    size_t off = 0;
    while (off < n) {
        ssize_t r = write(2, s + off, n - off);
        if (r < 0) {
            if (errno == EINTR) continue;
            break;
        }
        off += (size_t)r;
    }
}

static int32_t write_report_file(
    const char *buf,
    size_t len,
    char *out_path,
    size_t out_path_cap,
    uint64_t *out_path_written
) {
    if (out_path_written) *out_path_written = 0;
    if (!g_crash.report_dir[0]) return -1;

    (void)mkdir(g_crash.report_dir, 0700);

    uint64_t now = (uint64_t)time(NULL);
    uint64_t pid = (uint64_t)getpid();
    const char *nm = g_crash.name[0] ? g_crash.name : "psychoengine";

    char path[1280];
    int fd = -1;
    size_t path_len = 0;
    for (uint32_t attempt = 0; attempt < 32; attempt++) {
        BufWriter pw = { .buf = path, .cap = sizeof(path) - 1, .len = 0 };
        bw_put_cstr(&pw, g_crash.report_dir);
        if (pw.len > 0 && path[pw.len - 1] != '/') bw_put_char(&pw, '/');
        bw_put_cstr(&pw, nm);
        bw_put_cstr(&pw, "-crash-");
        bw_put_u64(&pw, now);
        bw_put_char(&pw, '-');
        bw_put_u64(&pw, pid);
        if (attempt > 0) {
            bw_put_char(&pw, '-');
            bw_put_u64(&pw, attempt);
        }
        bw_put_cstr(&pw, ".txt");
        path[pw.len] = '\0';
        path_len = pw.len;

        fd = open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
        if (fd >= 0) break;
        if (errno != EEXIST) return -2;
    }
    if (fd < 0) return -3;

    size_t off = 0;
    while (off < len) {
        ssize_t n = write(fd, buf + off, len - off);
        if (n < 0) {
            if (errno == EINTR) continue;
            close(fd);
            return -4;
        }
        off += (size_t)n;
    }
    close(fd);

    if (out_path && out_path_cap > 0) {
        size_t copy = path_len < out_path_cap ? path_len : out_path_cap;
        memcpy(out_path, path, copy);
        if (out_path_written) *out_path_written = (uint64_t)copy;
    }
    return 0;
}

/* --- Watcher thread --- */

static void *pe_watcher_main(void *arg) {
    (void)arg;
    atomic_store_explicit(&g_crash.watcher_alive, 1, memory_order_release);
    for (;;) {
        uint8_t cmd = 0;
        ssize_t r = read(g_crash.wake_pipe[0], &cmd, 1);
        if (r < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (r == 0 || cmd == 'Q') break;
        if (cmd == 'F') {
            if (atomic_load_explicit(&g_crash.desktop_mode, memory_order_acquire) != 0) {
                char saved_path[1280];
                uint64_t saved_len = 0;
                size_t len = format_desktop_report_into(
                    g_report_buf, sizeof(g_report_buf), NULL, 0, &g_crash.fault, NULL, 0);
                int32_t wr = write_desktop_report_file(
                    g_report_buf, len, saved_path, sizeof(saved_path) - 1, &saved_len);
                char msg[2048];
                BufWriter mw = { .buf = msg, .cap = sizeof(msg), .len = 0 };
                bw_put_cstr(&mw, "The game stopped because of an error: ");
                bw_put_fault_what(&mw, &g_crash.fault);
                bw_put_cstr(&mw, ".\n");
                if (wr == 0 && saved_len > 0) {
                    bw_put_char(&mw, '\n');
                    bw_put_cstr(&mw, k_saved_notice);
                    bw_put_char(&mw, '\n');
                    bw_put_bytes(&mw, saved_path, (size_t)saved_len);
                    bw_put_char(&mw, '\n');
                }
                write_stderr_raw(msg, mw.len);
                if (wr == 0) tidy_desktop_reports(g_crash.report_dir);
            } else {
                size_t len = format_report_into(
                    g_report_buf, sizeof(g_report_buf), NULL, 0, &g_crash.fault);
                (void)write_report_file(g_report_buf, len, NULL, 0, NULL);
            }
            uint8_t ack = 'D';
            (void)write(g_crash.done_pipe[1], &ack, 1);
        }
    }
    atomic_store_explicit(&g_crash.watcher_alive, 0, memory_order_release);
    return NULL;
}

/* --- Async-signal-safe fatal signal handler --- */

static void extract_regs(void *uctx, uintptr_t *out_pc, uintptr_t *out_sp, uintptr_t *out_fp, uintptr_t *out_lr, uint32_t *out_how) {
    *out_pc = 0; *out_sp = 0; *out_fp = 0; *out_lr = 0; *out_how = 0;
    if (!uctx) return;
    ucontext_t *uc = (ucontext_t *)uctx;
#if defined(__APPLE__) && defined(__aarch64__)
    *out_pc = (uintptr_t)uc->uc_mcontext->__ss.__pc;
    *out_sp = (uintptr_t)uc->uc_mcontext->__ss.__sp;
    *out_fp = (uintptr_t)uc->uc_mcontext->__ss.__fp;
    *out_lr = (uintptr_t)uc->uc_mcontext->__ss.__lr;
    uint32_t esr = uc->uc_mcontext->__es.__esr;
    uint32_t ec = esr >> 26;
    if (ec == 0x20 || ec == 0x21) *out_how = 3;
    else if (ec == 0x24 || ec == 0x25) *out_how = 1u + ((esr >> 6) & 1u);
#elif defined(__APPLE__) && defined(__x86_64__)
    *out_pc = (uintptr_t)uc->uc_mcontext->__ss.__rip;
    *out_sp = (uintptr_t)uc->uc_mcontext->__ss.__rsp;
    *out_fp = (uintptr_t)uc->uc_mcontext->__ss.__rbp;
    if (uc->uc_mcontext->__es.__trapno == 14) {
        uint32_t err = uc->uc_mcontext->__es.__err;
        if (err & 16u) *out_how = 3;
        else *out_how = 1u + ((err >> 1) & 1u);
    }
#elif defined(__linux__) && defined(__aarch64__)
    *out_pc = (uintptr_t)uc->uc_mcontext.pc;
    *out_sp = (uintptr_t)uc->uc_mcontext.sp;
    *out_fp = (uintptr_t)uc->uc_mcontext.regs[29];
    *out_lr = (uintptr_t)uc->uc_mcontext.regs[30];
#elif defined(__linux__) && defined(__x86_64__)
    *out_pc = (uintptr_t)uc->uc_mcontext.gregs[REG_RIP];
    *out_sp = (uintptr_t)uc->uc_mcontext.gregs[REG_RSP];
    *out_fp = (uintptr_t)uc->uc_mcontext.gregs[REG_RBP];
#else
    (void)uc;
#endif
}

static void pe_signal_handler(int sig, siginfo_t *info, void *uctx) {
    uint32_t expected = 0;
    if (!atomic_compare_exchange_strong_explicit(
            &g_crash.handling_fault, &expected, 1,
            memory_order_acq_rel, memory_order_relaxed)) {
        signal(sig, SIG_DFL);
        raise(sig);
        return;
    }

    uintptr_t pc = 0, sp = 0, fp = 0, lr = 0;
    uint32_t how = 0;
    extract_regs(uctx, &pc, &sp, &fp, &lr, &how);

#if defined(__aarch64__)
    const uintptr_t k_pac_mask = ((uintptr_t)1 << 47) - 1;
#else
    const uintptr_t k_pac_mask = ~(uintptr_t)0;
#endif

    g_crash.fault.sig = sig;
    g_crash.fault.si_code = info ? info->si_code : 0;
    g_crash.fault.si_addr = info ? (uintptr_t)info->si_addr : 0;
    g_crash.fault.pc = pc & k_pac_mask;
    g_crash.fault.sp = sp;
    g_crash.fault.fp = fp;
    g_crash.fault.lr = lr & k_pac_mask;
    g_crash.fault.how = how;
    g_crash.fault.is_overflow = 0;
    g_crash.fault.is_main_thread = 1;

    uintptr_t low = 0, high = ~(uintptr_t)0;
#if defined(__APPLE__)
    pthread_t me = pthread_self();
    g_crash.fault.is_main_thread = pthread_main_np() != 0 ? 1u : 0u;
    high = (uintptr_t)pthread_get_stackaddr_np(me);
    size_t st_sz = pthread_get_stacksize_np(me);
    low = high > st_sz ? (high - st_sz) : 0;
    if (sig == SIGSEGV || sig == SIGBUS) {
        uintptr_t at = g_crash.fault.si_addr;
        uintptr_t diff = at >= sp ? (at - sp) : (sp - at);
        size_t page = (size_t)getpagesize();
        if (at < low + page && diff < ((uintptr_t)1 << 20)) {
            g_crash.fault.is_overflow = 1u;
        }
    }
#endif

    uint32_t n = 0;
    if (pc != 0) g_crash.fault.frames[n++] = pc & k_pac_mask;
    /* Bounded monotonic frame-pointer walk inside thread stack bounds */
    uintptr_t cur_fp = fp;
    for (uint32_t step = 0; step < PE_MAX_FRAMES && n < PE_MAX_FRAMES; step++) {
        if (cur_fp == 0 || (cur_fp & (sizeof(uintptr_t) - 1)) != 0) break;
        if (cur_fp < low || cur_fp + 2 * sizeof(uintptr_t) > high) break;
        const uintptr_t *pair = (const uintptr_t *)cur_fp;
        uintptr_t next_fp = pair[0];
        uintptr_t ret_pc = pair[1] & k_pac_mask;
        if (ret_pc == 0) break;
        g_crash.fault.frames[n++] = ret_pc;
        if (next_fp <= cur_fp || (next_fp - cur_fp) > ((uintptr_t)1 << 22)) break;
        cur_fp = next_fp;
    }
    g_crash.fault.frame_count = n;

    if (g_crash.wake_pipe[1] >= 0) {
        uint8_t cmd = 'F';
        (void)write(g_crash.wake_pipe[1], &cmd, 1);
        struct pollfd pfd = { .fd = g_crash.done_pipe[0], .events = POLLIN, .revents = 0 };
        while (poll(&pfd, 1, PE_WATCHER_WAIT_MS) < 0 && errno == EINTR) {}
    }

    signal(sig, SIG_DFL);
    int code = info ? info->si_code : 0;
    if (sig == SIGABRT || code == 0 || code == 0x10001) {
        raise(sig);
    }
}

static void set_cloexec(int fd) {
    if (fd < 0) return;
    int flags = fcntl(fd, F_GETFD);
    if (flags >= 0) (void)fcntl(fd, F_SETFD, flags | FD_CLOEXEC);
}

/* --- Exported C ABI --- */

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
    spin_lock(&g_crash.data_lock);
    copy_slice_to_cstr(g_crash.report_dir, sizeof(g_crash.report_dir), dir_ptr, dir_len);
    copy_slice_to_cstr(g_crash.name, sizeof(g_crash.name), name_ptr, name_len);
    copy_slice_to_cstr(g_crash.engine, sizeof(g_crash.engine), engine_ptr, engine_len);
    copy_slice_to_cstr(g_crash.game, sizeof(g_crash.game), game_ptr, game_len);
    copy_slice_to_cstr(g_crash.version, sizeof(g_crash.version), version_ptr, version_len);
    copy_slice_to_cstr(g_crash.card, sizeof(g_crash.card), card_ptr, card_len);
    hidden_count = 0;
    hidden_add((const char *)data_ptr, data_len, "<game data>", true);
    hidden_add((const char *)content_ptr, content_len, "<game content>", true);
    hidden_add((const char *)exe_ptr, exe_len, "<game folder>", true);
    hidden_environment();
    detect_os_and_prog();
    detect_symbol_id(g_crash.symbol_id, sizeof(g_crash.symbol_id));
    if (g_crash.start_ns == 0) g_crash.start_ns = monotonic_ns();
    if (atomic_load_explicit(&g_crash.installed, memory_order_acquire) == 0) {
        g_crash.log_head = 0;
        g_crash.log_count = 0;
        g_crash.log_total = 0;
    }
    spin_unlock(&g_crash.data_lock);

    atomic_store_explicit(&g_crash.desktop_mode, desktop_mode ? 1u : 0u, memory_order_release);

    if (atomic_load_explicit(&g_crash.installed, memory_order_acquire) != 0) {
        return 0;
    }

    atomic_store_explicit(&g_crash.closing, 0, memory_order_relaxed);
    atomic_store_explicit(&g_crash.handling_fault, 0, memory_order_relaxed);

    if (pipe(g_crash.wake_pipe) != 0) return -1;
    if (pipe(g_crash.done_pipe) != 0) {
        close(g_crash.wake_pipe[0]); close(g_crash.wake_pipe[1]);
        g_crash.wake_pipe[0] = g_crash.wake_pipe[1] = -1;
        return -2;
    }
    set_cloexec(g_crash.wake_pipe[0]);
    set_cloexec(g_crash.wake_pipe[1]);
    set_cloexec(g_crash.done_pipe[0]);
    set_cloexec(g_crash.done_pipe[1]);

    stack_t ss;
    memset(&ss, 0, sizeof(ss));
    ss.ss_sp = g_altstack_mem;
    ss.ss_size = PE_ALTSTACK_SIZE;
    ss.ss_flags = 0;
    if (sigaltstack(&ss, &g_crash.prev_altstack) == 0) {
        g_crash.have_prev_altstack = true;
        atomic_store_explicit(&g_crash.altstack_active, 1, memory_order_release);
    }

    if (pthread_create(&g_crash.watcher_thread, NULL, pe_watcher_main, NULL) != 0) {
        (void)pe_crash_uninstall();
        return -3;
    }
    g_crash.watcher_started = true;

    /* Wait briefly for watcher thread to enter ready loop */
    for (int i = 0; i < 200 && atomic_load_explicit(&g_crash.watcher_alive, memory_order_acquire) == 0; i++) {
        struct timespec ts = { .tv_sec = 0, .tv_nsec = 1000000L };
        nanosleep(&ts, NULL);
    }

    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_sigaction = pe_signal_handler;
    sigemptyset(&sa.sa_mask);
    sa.sa_flags = SA_SIGINFO | SA_ONSTACK;

    for (int i = 0; i < PE_FATAL_SIG_COUNT; i++) {
        if (sigaction(k_fatal_signals[i], &sa, &g_crash.prev_actions[i]) == 0) {
            g_crash.prev_actions_valid[i] = true;
        } else {
            g_crash.prev_actions_valid[i] = false;
        }
    }

    atomic_store_explicit(&g_crash.installed, 1, memory_order_release);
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
    if (atomic_load_explicit(&g_crash.installed, memory_order_acquire) != 0) {
        return 0;
    }
    return install_common(
        dir_ptr, dir_len, name_ptr, name_len, engine_ptr, engine_len,
        game_ptr, game_len, version_ptr, version_len, card_ptr, card_len,
        NULL, 0, NULL, 0, NULL, 0, false
    );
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
    return install_common(
        dir_ptr, dir_len, name_ptr, name_len, engine_ptr, engine_len,
        game_ptr, game_len, version_ptr, version_len, card_ptr, card_len,
        data_ptr, data_len, content_ptr, content_len, exe_ptr, exe_len, true
    );
}

int32_t pe_crash_uninstall(void) {
    for (int i = 0; i < PE_FATAL_SIG_COUNT; i++) {
        if (g_crash.prev_actions_valid[i]) {
            (void)sigaction(k_fatal_signals[i], &g_crash.prev_actions[i], NULL);
            g_crash.prev_actions_valid[i] = false;
        }
    }

    if (g_crash.watcher_started) {
        if (g_crash.wake_pipe[1] >= 0) {
            uint8_t q = 'Q';
            (void)write(g_crash.wake_pipe[1], &q, 1);
        }
        (void)pthread_join(g_crash.watcher_thread, NULL);
        g_crash.watcher_started = false;
    }

    if (g_crash.wake_pipe[0] >= 0) { close(g_crash.wake_pipe[0]); g_crash.wake_pipe[0] = -1; }
    if (g_crash.wake_pipe[1] >= 0) { close(g_crash.wake_pipe[1]); g_crash.wake_pipe[1] = -1; }
    if (g_crash.done_pipe[0] >= 0) { close(g_crash.done_pipe[0]); g_crash.done_pipe[0] = -1; }
    if (g_crash.done_pipe[1] >= 0) { close(g_crash.done_pipe[1]); g_crash.done_pipe[1] = -1; }

    if (g_crash.have_prev_altstack) {
        stack_t restore = g_crash.prev_altstack;
        if (restore.ss_flags & SS_DISABLE) {
            memset(&restore, 0, sizeof(restore));
            restore.ss_flags = SS_DISABLE;
        }
        (void)sigaltstack(&restore, NULL);
        g_crash.have_prev_altstack = false;
    }

    atomic_store_explicit(&g_crash.altstack_active, 0, memory_order_release);
    atomic_store_explicit(&g_crash.watcher_alive, 0, memory_order_release);
    atomic_store_explicit(&g_crash.desktop_mode, 0, memory_order_release);
    atomic_store_explicit(&g_crash.installed, 0, memory_order_release);
    return 0;
}

int32_t pe_crash_set_facts(
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len
) {
    spin_lock(&g_crash.data_lock);
    if (game_ptr && game_len > 0) {
        copy_slice_to_cstr(g_crash.game, sizeof(g_crash.game), game_ptr, game_len);
    }
    if (version_ptr && version_len > 0) {
        copy_slice_to_cstr(g_crash.version, sizeof(g_crash.version), version_ptr, version_len);
    }
    if (card_ptr && card_len > 0) {
        copy_slice_to_cstr(g_crash.card, sizeof(g_crash.card), card_ptr, card_len);
    }
    spin_unlock(&g_crash.data_lock);
    return 0;
}

int32_t pe_crash_set_desktop_facts(
    const uint8_t *name_ptr,    uint64_t name_len,
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len
) {
    spin_lock(&g_crash.data_lock);
    if (name_ptr && name_len > 0) {
        copy_slice_to_cstr(g_crash.name, sizeof(g_crash.name), name_ptr, name_len);
    }
    if (game_ptr && game_len > 0) {
        copy_slice_to_cstr(g_crash.game, sizeof(g_crash.game), game_ptr, game_len);
    }
    copy_slice_to_cstr(g_crash.version, sizeof(g_crash.version), version_ptr, version_len);
    copy_slice_to_cstr(g_crash.card, sizeof(g_crash.card), card_ptr, card_len);
    spin_unlock(&g_crash.data_lock);
    return 0;
}

void pe_crash_push_log(const uint8_t *line_ptr, uint64_t line_len) {
    if (!line_ptr || line_len == 0) return;
    size_t n = (size_t)line_len;
    if (n > PE_CRASH_LOG_LINE_MAX) n = PE_CRASH_LOG_LINE_MAX;
    uint64_t now_ns = monotonic_ns();
    spin_lock(&g_crash.data_lock);
    uint32_t idx = g_crash.log_head;
    memcpy(g_crash.log_lines[idx], line_ptr, n);
    g_crash.log_lens[idx] = (uint32_t)n;
    g_crash.log_times_s[idx] = (now_ns > g_crash.start_ns && g_crash.start_ns > 0)
        ? (double)(now_ns - g_crash.start_ns) / 1e9 : 0.0;
    g_crash.log_head = (idx + 1u) % PE_CRASH_LOG_CAP;
    if (g_crash.log_count < PE_CRASH_LOG_CAP) g_crash.log_count++;
    g_crash.log_total++;
    spin_unlock(&g_crash.data_lock);
}

void pe_crash_set_closing(uint32_t closing) {
    atomic_store_explicit(&g_crash.closing, closing ? 1u : 0u, memory_order_release);
}

void pe_crash_status(PeCrashStatus *out) {
    if (!out) return;
    spin_lock(&g_crash.data_lock);
    uint32_t stored = g_crash.log_count;
    uint32_t total = g_crash.log_total;
    spin_unlock(&g_crash.data_lock);

    out->installed        = atomic_load_explicit(&g_crash.installed, memory_order_acquire);
    out->altstack_active  = atomic_load_explicit(&g_crash.altstack_active, memory_order_acquire);
    out->watcher_alive    = atomic_load_explicit(&g_crash.watcher_alive, memory_order_acquire);
    out->closing          = atomic_load_explicit(&g_crash.closing, memory_order_acquire);
    out->log_lines_stored = stored;
    out->log_lines_total  = total;
    out->platform_id      = PE_CRASH_THIS_PLAT;
    out->signal_count     = out->installed ? PE_FATAL_SIG_COUNT : 0u;
}

uint64_t pe_crash_symbol_id(uint8_t *out_ptr, uint64_t out_len) {
    char tmp[96];
    if (g_crash.symbol_id[0]) {
        strncpy(tmp, g_crash.symbol_id, sizeof(tmp) - 1);
        tmp[sizeof(tmp) - 1] = '\0';
    } else {
        detect_symbol_id(tmp, sizeof(tmp));
    }
    size_t n = strlen(tmp);
    if (out_ptr && out_len > 0) {
        size_t c = n < (size_t)out_len ? n : (size_t)out_len;
        memcpy(out_ptr, tmp, c);
        return (uint64_t)c;
    }
    return (uint64_t)n;
}

uint64_t pe_crash_image_symbol_id(uint32_t image_idx, uint8_t *out_ptr, uint64_t out_len) {
    char tmp[96];
    tmp[0] = '\0';
#if defined(__APPLE__)
    uint32_t count = _dyld_image_count();
    if (image_idx < count) {
        const struct mach_header *hdr = _dyld_get_image_header(image_idx);
        (void)extract_macho_uuid(hdr, tmp, sizeof(tmp));
    }
#else
    if (image_idx == 0) detect_symbol_id(tmp, sizeof(tmp));
#endif
    size_t n = strlen(tmp);
    if (out_ptr && out_len > 0) {
        size_t c = n < (size_t)out_len ? n : (size_t)out_len;
        memcpy(out_ptr, tmp, c);
        return (uint64_t)c;
    }
    return (uint64_t)n;
}

uint64_t pe_crash_os_version(uint8_t *out_ptr, uint64_t out_len) {
    char tmp[160];
    if (g_crash.os_ver[0]) {
        strncpy(tmp, g_crash.os_ver, sizeof(tmp) - 1);
        tmp[sizeof(tmp) - 1] = '\0';
    } else {
        detect_os_version(tmp, sizeof(tmp));
    }
    size_t n = strlen(tmp);
    if (out_ptr && out_len > 0) {
        size_t c = n < (size_t)out_len ? n : (size_t)out_len;
        memcpy(out_ptr, tmp, c);
        return (uint64_t)c;
    }
    return (uint64_t)n;
}

uint64_t pe_crash_format_report_preview(
    const uint8_t *cause_ptr, uint64_t cause_len,
    uint8_t *out_ptr,         uint64_t out_len
) {
    if (!out_ptr || out_len == 0) return 0;
    size_t written = format_report_into(
        (char *)out_ptr, (size_t)out_len,
        (const char *)cause_ptr, (size_t)cause_len,
        NULL
    );
    return (uint64_t)written;
}

uint64_t pe_crash_desktop_preview(
    const uint8_t *cause_ptr, uint64_t cause_len,
    uint8_t *out_ptr,         uint64_t out_len
) {
    if (!out_ptr || out_len == 0) return 0;
    void *raw_bt[PE_MAX_FRAMES];
    int bt_n = backtrace(raw_bt, PE_MAX_FRAMES);
    uintptr_t frames[PE_MAX_FRAMES];
    uint32_t n = 0;
#if defined(__aarch64__)
    const uintptr_t k_pac_mask = ((uintptr_t)1 << 47) - 1;
#else
    const uintptr_t k_pac_mask = ~(uintptr_t)0;
#endif
    for (int i = 0; i < bt_n && n < PE_MAX_FRAMES; i++) {
        frames[n++] = ((uintptr_t)raw_bt[i]) & k_pac_mask;
    }
    size_t written = format_desktop_report_into(
        (char *)out_ptr, (size_t)out_len,
        (const char *)cause_ptr, (size_t)cause_len,
        NULL, frames, n
    );
    return (uint64_t)written;
}

int32_t pe_crash_write_report_now(
    const uint8_t *cause_ptr,    uint64_t cause_len,
    uint8_t *out_path_ptr,       uint64_t out_path_len,
    uint64_t *out_path_written
) {
    size_t len = format_report_into(
        g_report_buf, sizeof(g_report_buf),
        (const char *)cause_ptr, (size_t)cause_len,
        NULL
    );
    return write_report_file(
        g_report_buf, len,
        (char *)out_path_ptr, (size_t)out_path_len,
        out_path_written
    );
}

static volatile uint64_t g_stack_sink = 0;

__attribute__((noinline))
uint64_t deeper(uint64_t n) {
    volatile uint64_t here[64];
    for (int i = 0; i < 64; i++) here[i] = n;
    if (n == UINT64_MAX) return 0;
    uint64_t res = deeper(n + 1) + here[7];
    g_stack_sink = res;
    return res;
}

__attribute__((noinline))
static void desktop_panic_now(const char *msg) {
    void *raw_bt[PE_MAX_FRAMES];
    int bt_n = backtrace(raw_bt, PE_MAX_FRAMES);
    uintptr_t frames[PE_MAX_FRAMES];
    uint32_t n = 0;
#if defined(__aarch64__)
    const uintptr_t k_pac_mask = ((uintptr_t)1 << 47) - 1;
#else
    const uintptr_t k_pac_mask = ~(uintptr_t)0;
#endif
    for (int i = 0; i < bt_n && n < PE_MAX_FRAMES; i++) {
        frames[n++] = ((uintptr_t)raw_bt[i]) & k_pac_mask;
    }
    char saved_path[1280];
    uint64_t saved_len = 0;
    size_t len = format_desktop_report_into(
        g_report_buf, sizeof(g_report_buf),
        msg, strlen(msg), NULL, frames, n
    );
    int32_t wr = write_desktop_report_file(
        g_report_buf, len, saved_path, sizeof(saved_path) - 1, &saved_len
    );
    char notice[2048];
    BufWriter nw = { .buf = notice, .cap = sizeof(notice), .len = 0 };
    bw_put_cstr(&nw, msg);
    bw_put_char(&nw, '\n');
    if (wr == 0 && saved_len > 0) {
        bw_put_cstr(&nw, k_saved_notice);
        bw_put_char(&nw, '\n');
        bw_put_bytes(&nw, saved_path, (size_t)saved_len);
        bw_put_char(&nw, '\n');
    }
    write_stderr_raw(notice, nw.len);
    if (wr == 0) tidy_desktop_reports(g_crash.report_dir);
    signal(SIGABRT, SIG_DFL);
    abort();
}

/* Symbol name decodes via `scripts/crash_symbols.py::plain` to `crash::Trial::run`. */
#if defined(__APPLE__)
__attribute__((noinline))
void pe_crash_trial_run_impl(uint32_t kind) __asm__("_RNvNtCs1_5crash5Trial3run");
#else
__attribute__((noinline))
void pe_crash_trial_run_impl(uint32_t kind) __asm__("RNvNtCs1_5crash5Trial3run");
#endif

__attribute__((noinline))
void pe_crash_trial_run_impl(uint32_t kind) {
    const char *label = "--crash-test: Unknown";
    if (kind == PE_CRASH_TRIAL_PANIC) label = "--crash-test: Panic";
    else if (kind == PE_CRASH_TRIAL_FAULT) label = "--crash-test: Fault";
    else if (kind == PE_CRASH_TRIAL_HEAP || kind == PE_CRASH_TRIAL_OLD_HEAP) label = "--crash-test: Heap";
    else if (kind == PE_CRASH_TRIAL_STACK) label = "--crash-test: Overflow";
    else if (kind == PE_CRASH_TRIAL_ABORT) label = "--crash-test: Abort";
    else if (kind == PE_CRASH_TRIAL_ILLEGAL) label = "--crash-test: Illegal";
    pe_crash_push_log((const uint8_t *)label, (uint64_t)strlen(label));

    switch (kind) {
        case PE_CRASH_TRIAL_PANIC:
            desktop_panic_now("--crash-test asked for this panic");
            break;
        case PE_CRASH_TRIAL_HEAP:
        case PE_CRASH_TRIAL_OLD_HEAP:
#if defined(__APPLE__)
            // Exercise the actual signal path while malloc is unavailable. The
            // failing process never returns from this test-only branch.
            {
                malloc_zone_t *zone = malloc_default_zone();
                zone->introspect->force_lock(zone);
            }
#endif
            [[fallthrough]];
        case PE_CRASH_TRIAL_FAULT: {
            volatile uintptr_t addr = 8;
            volatile uint64_t *p = (volatile uint64_t *)addr;
            *p = 1;
            __asm__ volatile("" ::: "memory");
            break;
        }
        case PE_CRASH_TRIAL_STACK:
            g_stack_sink = deeper(0);
            __asm__ volatile("" ::: "memory");
            break;
        case PE_CRASH_TRIAL_ABORT:
            abort();
            break;
        case PE_CRASH_TRIAL_ILLEGAL:
            __builtin_trap();
            break;
        default:
            break;
    }
}

void pe_crash_run_trial(uint32_t kind) {
    pe_crash_trial_run_impl(kind);
    __asm__ volatile("" ::: "memory");
}

void pe_crash_trigger_trial(uint32_t kind) {
    pe_crash_run_trial(kind);
}

void pe_crash_exit_now(int32_t code) {
    _exit(code);
}
