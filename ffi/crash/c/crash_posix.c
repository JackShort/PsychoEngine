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

#include <dlfcn.h>
#include <errno.h>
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
#include <sys/types.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>

#if defined(__APPLE__)
#include <mach-o/dyld.h>
#include <mach-o/loader.h>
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
#define PE_MAX_FRAMES     48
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
    uintptr_t fp;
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

    int       wake_pipe[2];
    int       done_pipe[2];
    pthread_t watcher_thread;
    bool      watcher_started;

    stack_t          prev_altstack;
    bool             have_prev_altstack;
    struct sigaction prev_actions[PE_FATAL_SIG_COUNT];
    bool             prev_actions_valid[PE_FATAL_SIG_COUNT];

    char report_dir[512];
    char name[128];
    char engine[128];
    char game[128];
    char version[128];
    char card[256];
    char os_ver[160];
    char symbol_id[96];
    char home_dir[256];
    char user_name[128];

    char     log_lines[PE_CRASH_LOG_CAP][PE_CRASH_LOG_LINE_MAX];
    uint32_t log_lens[PE_CRASH_LOG_CAP];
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

static void bw_put_redacted(BufWriter *w, const char *s, size_t n) {
    if (!s || n == 0) return;
    size_t home_len = strlen(g_crash.home_dir);
    size_t user_len = strlen(g_crash.user_name);
    size_t i = 0;
    while (i < n && w->len < w->cap) {
        if (home_len >= 3 && i + home_len <= n &&
            memcmp(s + i, g_crash.home_dir, home_len) == 0) {
            bw_put_cstr(w, "<home>");
            i += home_len;
            continue;
        }
        if (user_len >= 3 && i + user_len <= n &&
            memcmp(s + i, g_crash.user_name, user_len) == 0) {
            bw_put_cstr(w, "<user>");
            i += user_len;
            continue;
        }
        bw_put_char(w, s[i++]);
    }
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

/* --- Signal name & code helpers --- */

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
        bw_put_redacted(&w, cause, cause_len);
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
        bw_put_redacted(&w, g_crash.log_lines[idx], llen);
        bw_put_char(&w, '\n');
    }
    if (locked) spin_unlock(&g_crash.data_lock);

    return w.len;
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

    char path[768];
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
            size_t len = format_report_into(
                g_report_buf, sizeof(g_report_buf), NULL, 0, &g_crash.fault);
            (void)write_report_file(g_report_buf, len, NULL, 0, NULL);
            uint8_t ack = 'D';
            (void)write(g_crash.done_pipe[1], &ack, 1);
        }
    }
    atomic_store_explicit(&g_crash.watcher_alive, 0, memory_order_release);
    return NULL;
}

/* --- Async-signal-safe fatal signal handler --- */

static void extract_pc_fp(void *uctx, uintptr_t *out_pc, uintptr_t *out_fp) {
    *out_pc = 0;
    *out_fp = 0;
    if (!uctx) return;
    ucontext_t *uc = (ucontext_t *)uctx;
#if defined(__APPLE__) && defined(__aarch64__)
    *out_pc = (uintptr_t)uc->uc_mcontext->__ss.__pc;
    *out_fp = (uintptr_t)uc->uc_mcontext->__ss.__fp;
#elif defined(__APPLE__) && defined(__x86_64__)
    *out_pc = (uintptr_t)uc->uc_mcontext->__ss.__rip;
    *out_fp = (uintptr_t)uc->uc_mcontext->__ss.__rbp;
#elif defined(__linux__) && defined(__aarch64__)
    *out_pc = (uintptr_t)uc->uc_mcontext.pc;
    *out_fp = (uintptr_t)uc->uc_mcontext.regs[29];
#elif defined(__linux__) && defined(__x86_64__)
    *out_pc = (uintptr_t)uc->uc_mcontext.gregs[REG_RIP];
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

    uintptr_t pc = 0, fp = 0;
    extract_pc_fp(uctx, &pc, &fp);

    g_crash.fault.sig = sig;
    g_crash.fault.si_code = info ? info->si_code : 0;
    g_crash.fault.si_addr = info ? (uintptr_t)info->si_addr : 0;
    g_crash.fault.pc = pc;
    g_crash.fault.fp = fp;

    uint32_t n = 0;
#if defined(__aarch64__)
    const uintptr_t k_pac_mask = ((uintptr_t)1 << 47) - 1;
#else
    const uintptr_t k_pac_mask = ~(uintptr_t)0;
#endif
    if (pc != 0) g_crash.fault.frames[n++] = pc & k_pac_mask;
    /* Bounded monotonic frame-pointer walk (never reads below previous FP) */
    uintptr_t cur_fp = fp;
    for (uint32_t step = 0; step < PE_MAX_FRAMES && n < PE_MAX_FRAMES; step++) {
        if (cur_fp == 0 || (cur_fp & (sizeof(uintptr_t) - 1)) != 0) break;
        const uintptr_t *pair = (const uintptr_t *)cur_fp;
        uintptr_t next_fp = pair[0];
        uintptr_t ret_pc = pair[1] & k_pac_mask;
        if (ret_pc == 0) break;
        g_crash.fault.frames[n++] = ret_pc;
        if (next_fp <= cur_fp || (next_fp - cur_fp) > (1u << 22)) break;
        cur_fp = next_fp;
    }
    g_crash.fault.frame_count = n;

    if (g_crash.wake_pipe[1] >= 0) {
        uint8_t cmd = 'F';
        (void)write(g_crash.wake_pipe[1], &cmd, 1);
        struct pollfd pfd = { .fd = g_crash.done_pipe[0], .events = POLLIN, .revents = 0 };
        (void)poll(&pfd, 1, PE_WATCHER_WAIT_MS);
    }

    signal(sig, SIG_DFL);
    raise(sig);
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

    spin_lock(&g_crash.data_lock);
    copy_slice_to_cstr(g_crash.report_dir, sizeof(g_crash.report_dir), dir_ptr, dir_len);
    copy_slice_to_cstr(g_crash.name, sizeof(g_crash.name), name_ptr, name_len);
    copy_slice_to_cstr(g_crash.engine, sizeof(g_crash.engine), engine_ptr, engine_len);
    copy_slice_to_cstr(g_crash.game, sizeof(g_crash.game), game_ptr, game_len);
    copy_slice_to_cstr(g_crash.version, sizeof(g_crash.version), version_ptr, version_len);
    copy_slice_to_cstr(g_crash.card, sizeof(g_crash.card), card_ptr, card_len);

    const char *home = getenv("HOME");
    copy_slice_to_cstr(g_crash.home_dir, sizeof(g_crash.home_dir),
                       (const uint8_t *)home, home ? (uint64_t)strlen(home) : 0);
    const char *user = getenv("USER");
    copy_slice_to_cstr(g_crash.user_name, sizeof(g_crash.user_name),
                       (const uint8_t *)user, user ? (uint64_t)strlen(user) : 0);

    detect_os_version(g_crash.os_ver, sizeof(g_crash.os_ver));
    detect_symbol_id(g_crash.symbol_id, sizeof(g_crash.symbol_id));
    g_crash.log_head = 0;
    g_crash.log_count = 0;
    g_crash.log_total = 0;
    spin_unlock(&g_crash.data_lock);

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

void pe_crash_push_log(const uint8_t *line_ptr, uint64_t line_len) {
    if (!line_ptr || line_len == 0) return;
    size_t n = (size_t)line_len;
    if (n > PE_CRASH_LOG_LINE_MAX) n = PE_CRASH_LOG_LINE_MAX;
    spin_lock(&g_crash.data_lock);
    uint32_t idx = g_crash.log_head;
    memcpy(g_crash.log_lines[idx], line_ptr, n);
    g_crash.log_lens[idx] = (uint32_t)n;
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

static void trigger_stack_overflow(uint64_t depth) {
    volatile uint8_t pad[1024];
    pad[0] = (uint8_t)depth;
    g_stack_sink += pad[0];
    trigger_stack_overflow(depth + 1);
}

void pe_crash_trigger_trial(uint32_t kind) {
    switch (kind) {
        case PE_CRASH_TRIAL_FAULT: {
            volatile int *p = NULL;
            g_stack_sink = (uint64_t)(*p);
            break;
        }
        case PE_CRASH_TRIAL_STACK:
            trigger_stack_overflow(1);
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
