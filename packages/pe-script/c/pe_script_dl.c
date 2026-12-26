#include "pe_script_dl.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)
#include <malloc.h>
#include <windows.h>
#else
#include <dlfcn.h>
#include <pthread.h>
#include <signal.h>
#if defined(__APPLE__)
#include <sys/ucontext.h>
#else
#include <ucontext.h>
#endif
#endif

typedef uint32_t (*pe_script_abi_fn_t)(uint64_t* out_ptr, size_t out_len);
typedef int32_t (*pe_script_run_fn_t)(
    const uint8_t* state_in_ptr, size_t state_in_len,
    const uint8_t* input_ptr, size_t input_len,
    uint8_t* state_out_ptr, size_t state_out_cap,
    uint64_t* meta_ptr, size_t meta_len
);

static void copy_err_msg(const char* msg, uint8_t* err_buf, size_t err_cap, uint64_t* out_err_len) {
    if (!msg) msg = "unknown dynamic loader error";
    size_t n = strlen(msg);
    if (err_buf && err_cap > 0) {
        size_t copy_n = n < err_cap ? n : err_cap;
        memcpy(err_buf, msg, copy_n);
        if (out_err_len) *out_err_len = (uint64_t)copy_n;
    } else if (out_err_len) {
        *out_err_len = 0;
    }
}

int32_t pe_script_dl_layout_check(
    uint64_t tag_size, uint64_t tag_align,
    uint64_t res_size, uint64_t res_align
) {
    if (tag_size != (uint64_t)sizeof(PeScriptAbiTagC)) return -1;
    if (tag_align != (uint64_t)_Alignof(PeScriptAbiTagC)) return -2;
    if (res_size != (uint64_t)sizeof(PeScriptCallResult)) return -3;
    if (res_align != (uint64_t)_Alignof(PeScriptCallResult)) return -4;
    return 0;
}

#if defined(_WIN32)
/* Load a library by its path in UTF-8. The path becomes a full one with the mark for long paths, since
   LoadLibraryA does not find a folder with letters of another country, nor each path beyond 260 characters. */
static HMODULE load_library(const char* path) {
    wchar_t told[4096], full[4096 + 4];
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, told, 4096)) return NULL;
    DWORD n = GetFullPathNameW(told, 4096, full + 4, NULL);
    if (n == 0) return NULL;
    if (n >= 4096) {
        SetLastError(ERROR_FILENAME_EXCED_RANGE);
        return NULL;
    }
    /* A path on another machine, or one that has the mark, begins with two strokes and stays as it is. */
    if (full[4] == L'\\') return LoadLibraryW(full + 4);
    memcpy(full, L"\\\\?\\", 4 * sizeof(wchar_t));
    return LoadLibraryW(full);
}
#endif

int32_t pe_script_dl_open(
    const uint8_t* path_ptr, size_t path_len,
    uint64_t* out_handle,
    uint8_t* err_buf, size_t err_cap,
    uint64_t* out_err_len
) {
    if (out_handle) *out_handle = 0;
    if (out_err_len) *out_err_len = 0;
    if (!path_ptr || path_len == 0 || path_len >= 4096 || !out_handle) {
        copy_err_msg("invalid dylib path", err_buf, err_cap, out_err_len);
        return -1;
    }
    char path_cstr[4096];
    memcpy(path_cstr, path_ptr, path_len);
    path_cstr[path_len] = '\0';

#if defined(_WIN32)
    HMODULE mod = load_library(path_cstr);
    if (!mod) {
        char why[64];
        snprintf(why, sizeof(why), "Windows error %lu", (unsigned long)GetLastError());
        copy_err_msg(why, err_buf, err_cap, out_err_len);
        return -2;
    }
    *out_handle = (uint64_t)(uintptr_t)mod;
    return 0;
#else
    /* RTLD_LOCAL isolates each script cdylib's exported symbols across live v1 -> v2 reloads. */
    void* mod = dlopen(path_cstr, RTLD_NOW | RTLD_LOCAL);
    if (!mod) {
        copy_err_msg(dlerror(), err_buf, err_cap, out_err_len);
        return -2;
    }
    *out_handle = (uint64_t)(uintptr_t)mod;
    return 0;
#endif
}

int32_t pe_script_dl_query_abi(uint64_t handle, PeScriptAbiTagC* out_tag) {
    if (handle == 0 || !out_tag) return -1;
    memset(out_tag, 0, sizeof(*out_tag));

#if defined(_WIN32)
    FARPROC raw = GetProcAddress((HMODULE)(uintptr_t)handle, "pe_script_abi_tag");
    pe_script_abi_fn_t fn = (pe_script_abi_fn_t)(void*)raw;
#else
    void* raw = dlsym((void*)(uintptr_t)handle, "pe_script_abi_tag");
    pe_script_abi_fn_t fn = (pe_script_abi_fn_t)raw;
#endif
    if (!fn) return -2;

    uint64_t words[4] = {0, 0, 0, 0};
    uint32_t ok = fn(words, 4);
    if (ok == 0) return -3;

    out_tag->abi_version = (uint32_t)words[0];
    out_tag->flags = (uint32_t)words[1];
    out_tag->state_layout_hash = words[2];
    out_tag->module_hash = words[3];
    return 0;
}

static void* find_symbol(uint64_t handle, const char* name) {
#if defined(_WIN32)
    return (void*)GetProcAddress((HMODULE)(uintptr_t)handle, name);
#else
    return dlsym((void*)(uintptr_t)handle, name);
#endif
}

/* A function of the runtime inside the script, by the prefix that it was compiled with. */
static void* find_runtime(uint64_t handle, const uint8_t* prefix, size_t len, const char* suffix) {
    char name[96];
    size_t n = strlen(suffix);
    if (!prefix || len == 0 || len + n >= sizeof(name)) return NULL;
    memcpy(name, prefix, len);
    memcpy(name + len, suffix, n + 1);
    return find_symbol(handle, name);
}

int32_t pe_script_dl_invoke(
    uint64_t handle,
    const uint8_t* rt_prefix_ptr, size_t rt_prefix_len,
    const uint8_t* state_in_ptr, size_t state_in_len,
    const uint8_t* input_ptr, size_t input_len,
    uint8_t* state_out_ptr, size_t state_out_cap,
    PeScriptCallResult* out_res
) {
    if (handle == 0 || !out_res) return -1;
    memset(out_res, 0, sizeof(*out_res));

    pe_script_run_fn_t fn = (pe_script_run_fn_t)find_symbol(handle, "pe_script_run");
    if (!fn) return -2;
    typedef int32_t (*trap_code_fn_t)(void);
    typedef const char* (*trap_msg_fn_t)(void);
    trap_code_fn_t trap_code = (trap_code_fn_t)find_runtime(handle, rt_prefix_ptr, rt_prefix_len, "_last_trap_code");
    trap_msg_fn_t trap_msg = (trap_msg_fn_t)find_runtime(handle, rt_prefix_ptr, rt_prefix_len, "_last_trap_msg");
    /* Without them nobody could tell a trap from a result. */
    if (!trap_code || !trap_msg) return -3;

    uint64_t meta[4] = {0, 0, 0, 0};
    uint8_t dummy_in = 0;
    const uint8_t* s_ptr = state_in_len > 0 ? state_in_ptr : &dummy_in;
    const uint8_t* i_ptr = input_len > 0 ? input_ptr : &dummy_in;

    int32_t rc = fn(s_ptr, state_in_len, i_ptr, input_len, state_out_ptr, state_out_cap, meta, 4);
    out_res->status = rc;
    out_res->out_len = (uint32_t)meta[0];
    out_res->fuel_used = meta[1];
    out_res->reserved = meta[2];
    /* A call that traps comes back with a zero, which is the status of success. */
    if (trap_code() != 0) {
        uint64_t len = 0;
        copy_err_msg(trap_msg(), state_out_ptr, state_out_cap, &len);
        out_res->status = PE_SCRIPT_STATUS_TRAPPED;
        out_res->out_len = (uint32_t)len;
    }
    return 0;
}

int32_t pe_script_dl_close(uint64_t handle) {
    if (handle == 0) return 0;
#if defined(_WIN32)
    return FreeLibrary((HMODULE)(uintptr_t)handle) ? 0 : -1;
#else
    return dlclose((void*)(uintptr_t)handle) == 0 ? 0 : -1;
#endif
}

/* --- A game's scripts as one library, which keeps their states. See `game_library.blood`. */

/* A function of Venom as a value. */
typedef struct {
    int64_t (*code)(uint64_t, uint64_t);
    uint64_t env;
} TooDeep;

typedef struct {
    void* lib;
    TooDeep stop;
    uint64_t (*make)(void);
    int64_t (*enter)(uint64_t live, const void* lent);
    uint64_t (*copy)(uint64_t from);
    void (*drop)(uint64_t which);
    int32_t (*trap_code)(void);
    const char* (*trap_msg)(void);
    /* Why the last call stopped, or an empty text. */
    char why[1024];
} PeScriptGame;

/* Keep the reason of a trap. The answer is whether the last call had one. */
static int stopped(PeScriptGame* g) {
    g->why[0] = 0;
    if (g->trap_code() == 0) return 0;
    const char* msg = g->trap_msg();
    strncpy(g->why, msg && msg[0] ? msg : "trap", sizeof(g->why) - 1);
    g->why[sizeof(g->why) - 1] = 0;
    return 1;
}

/* A script that calls itself without an end reaches the guard page below the stack long before its steps are
   used up. The thread goes on in the script's own library then, in a function that stops it as any other fault
   does. All other faults go to whoever handled them before. */

static _Thread_local const TooDeep* volatile inside;
static _Thread_local volatile int fell;

static void too_deep(void) {
    const TooDeep* stop = inside;
    inside = NULL;
    fell = 1;
    stop->code(0, stop->env);
    abort(); /* it does not come back */
}

#if defined(_WIN32)
/* What Windows keeps of a full stack: for a call to the system that has to end first, for the handler and for
   `too_deep`. */
#define ROOM_TO_STOP (64u << 10)

static INIT_ONCE guard_once = INIT_ONCE_STATIC_INIT;
static _Thread_local int guarded;
/* The library whose script runs. */
static _Thread_local void* inside_lib;
/* Nothing can run here. A call to the system that returns to this place gives the thread back to the handler,
   and `back` is where it would have gone on. */
static const unsigned char landing[16] = {0};
static _Thread_local DWORD64 back;

#if defined(_M_X64) || defined(__x86_64__)
static int in_script(DWORD64 at) {
    PVOID base = NULL;
    return RtlPcToFileHeader((PVOID)(uintptr_t)at, &base) != NULL && base == inside_lib;
}

/* Give up the innermost call of `c`. */
static void leave(CONTEXT* c) {
    DWORD64 base = 0, frame = 0;
    PVOID data = NULL;
    PRUNTIME_FUNCTION known = RtlLookupFunctionEntry(c->Rip, &base, NULL);
    if (known) {
        RtlVirtualUnwind(UNW_FLAG_NHANDLER, base, c->Rip, known, c, &data, &frame, NULL);
        return;
    }
    c->Rip = *(const DWORD64*)(uintptr_t)c->Rsp;
    c->Rsp += 8;
}

/* A call to the system may hold a lock, such as that of the memory, and would keep it for ever if it were given
   up. So it ends first, and only then the script stops. The answer is whether `c` is in such a call. */
static int let_it_end(const CONTEXT* c) {
    CONTEXT up = *c;
    if (in_script(up.Rip)) return 0;
    for (int i = 0; i < 64; i++) {
        leave(&up);
        if (!in_script(up.Rip)) continue;
        DWORD64* returns_to = (DWORD64*)(uintptr_t)(up.Rsp - 8);
        if (*returns_to != up.Rip) return 0;
        back = up.Rip;
        *returns_to = (DWORD64)(uintptr_t)landing;
        return 1;
    }
    return 0;
}

/* Go on in `too_deep` as if the code at `c` had called it. The way out of a fault may walk back over all calls,
   so none of them may get lost. */
static LONG stop_at(CONTEXT* c) {
    c->Rsp -= 8;
    *(DWORD64*)(uintptr_t)c->Rsp = c->Rip;
    c->Rip = (DWORD64)(uintptr_t)too_deep;
    return EXCEPTION_CONTINUE_EXECUTION;
}
#endif

static LONG CALLBACK on_fault(EXCEPTION_POINTERS* fault) {
#if defined(_M_X64) || defined(__x86_64__)
    CONTEXT* c = fault->ContextRecord;
    if (!inside) return EXCEPTION_CONTINUE_SEARCH;
    if (back && c->Rip == (DWORD64)(uintptr_t)landing) {
        c->Rip = back;
        return stop_at(c);
    }
    if (fault->ExceptionRecord->ExceptionCode != EXCEPTION_STACK_OVERFLOW || back) return EXCEPTION_CONTINUE_SEARCH;
    if (let_it_end(c)) return EXCEPTION_CONTINUE_EXECUTION;
    /* The call that found no room may be half made. The one before it is whole. */
    do leave(c); while (c->Rsp & 15);
    return stop_at(c);
#else
    (void)fault;
    return EXCEPTION_CONTINUE_SEARCH;
#endif
}

static BOOL CALLBACK install_guard(PINIT_ONCE once, PVOID with, PVOID* out) {
    (void)once, (void)with, (void)out;
    return AddVectoredExceptionHandler(1, on_fault) != NULL;
}

static void guard_thread(void) {
    if (guarded) return;
    guarded = 1;
    InitOnceExecuteOnce(&guard_once, install_guard, NULL, NULL);
    ULONG room = 0;
    if (SetThreadStackGuarantee(&room) && room < ROOM_TO_STOP) {
        room = ROOM_TO_STOP;
        SetThreadStackGuarantee(&room);
    }
}
#else
static struct sigaction before_segv, before_bus;
static pthread_once_t guard_once = PTHREAD_ONCE_INIT;
static _Thread_local uintptr_t stack_low;

/* Go on in `too_deep` with the stack at `sp`, which overwrites only calls that are given up. The answer is
   whether this machine is known. */
static int go_on(void* context, uintptr_t sp) {
    ucontext_t* c = context;
#if defined(__APPLE__) && defined(__aarch64__)
    __darwin_arm_thread_state64_set_sp(c->uc_mcontext->__ss, sp);
    __darwin_arm_thread_state64_set_fp(c->uc_mcontext->__ss, 0);
    __darwin_arm_thread_state64_set_pc_fptr(c->uc_mcontext->__ss, too_deep);
#elif defined(__APPLE__) && defined(__x86_64__)
    c->uc_mcontext->__ss.__rsp = sp - 8;
    c->uc_mcontext->__ss.__rbp = 0;
    c->uc_mcontext->__ss.__rip = (uintptr_t)too_deep;
#elif defined(__linux__) && defined(__aarch64__)
    c->uc_mcontext.sp = sp;
    c->uc_mcontext.regs[29] = 0;
    c->uc_mcontext.pc = (uintptr_t)too_deep;
#elif defined(__linux__) && defined(__x86_64__)
    c->uc_mcontext.gregs[REG_RSP] = (greg_t)(sp - 8);
    c->uc_mcontext.gregs[REG_RBP] = 0;
    c->uc_mcontext.gregs[REG_RIP] = (greg_t)(uintptr_t)too_deep;
#else
    return 0;
#endif
    return 1;
}

static void on_fault(int sig, siginfo_t* info, void* context) {
    uintptr_t at = (uintptr_t)info->si_addr;
    if (inside && at < stack_low + 65536 && at + (1u << 20) > stack_low) {
        if (go_on(context, (stack_low + 262144) & ~(uintptr_t)15)) return;
    }
    struct sigaction* old = sig == SIGSEGV ? &before_segv : &before_bus;
    if (old->sa_flags & SA_SIGINFO) old->sa_sigaction(sig, info, context);
    else if (old->sa_handler != SIG_DFL && old->sa_handler != SIG_IGN) old->sa_handler(sig);
    else sigaction(sig, old, NULL); /* the fault comes again and ends the program */
}

static void install_guard(void) {
    struct sigaction now = {0};
    now.sa_sigaction = on_fault;
    now.sa_flags = SA_SIGINFO | SA_ONSTACK;
    sigemptyset(&now.sa_mask);
    sigaction(SIGSEGV, &now, &before_segv);
    sigaction(SIGBUS, &now, &before_bus);
}

/* The handler needs a stack of its own, because the one of the thread is full. */
static void guard_thread(void) {
    if (stack_low) return;
    pthread_once(&guard_once, install_guard);
#if defined(__APPLE__)
    stack_low = (uintptr_t)pthread_get_stackaddr_np(pthread_self()) - pthread_get_stacksize_np(pthread_self());
#else
    pthread_attr_t attr;
    void* low = NULL;
    size_t size = 0;
    if (pthread_getattr_np(pthread_self(), &attr) == 0) {
        pthread_attr_getstack(&attr, &low, &size);
        pthread_attr_destroy(&attr);
    }
    stack_low = low ? (uintptr_t)low : 1;
#endif
    stack_t has;
    if (sigaltstack(NULL, &has) == 0 && (has.ss_flags & SS_DISABLE)) {
        stack_t own = {0};
        own.ss_size = 65536;
        own.ss_sp = malloc(own.ss_size);
        if (own.ss_sp) sigaltstack(&own, NULL);
    }
}
#endif

int32_t pe_script_dl_open_game(
    uint64_t handle,
    const uint8_t* rt_prefix_ptr, size_t rt_prefix_len,
    uint64_t shape,
    uint64_t* out_game
) {
    if (handle == 0 || !out_game) return -1;
    *out_game = 0;
    uint64_t (*their_shape)(void) = (uint64_t (*)(void))find_symbol(handle, "pe_game_shape");
    if (!their_shape) return -2;
    if (their_shape() != shape) return -3;
    PeScriptGame* g = calloc(1, sizeof(*g));
    if (!g) return -4;
    g->lib = (void*)(uintptr_t)handle;
    g->make = (uint64_t (*)(void))find_symbol(handle, "pe_game_make");
    g->enter = (int64_t (*)(uint64_t, const void*))find_symbol(handle, "pe_game_enter");
    g->copy = (uint64_t (*)(uint64_t))find_symbol(handle, "pe_game_copy");
    g->drop = (void (*)(uint64_t))find_symbol(handle, "pe_game_drop");
    g->trap_code = (int32_t (*)(void))find_runtime(handle, rt_prefix_ptr, rt_prefix_len, "_last_trap_code");
    g->trap_msg = (const char* (*)(void))find_runtime(handle, rt_prefix_ptr, rt_prefix_len, "_last_trap_msg");
    if (!g->make || !g->enter || !g->copy || !g->drop || !g->trap_code || !g->trap_msg) {
        free(g);
        return -2;
    }
    void (*tell_stop)(uint64_t) = (void (*)(uint64_t))find_symbol(handle, "pe_game_too_deep");
    if (tell_stop) tell_stop((uint64_t)(uintptr_t)&g->stop);
    if (!g->stop.code) {
        free(g);
        return -2;
    }
    *out_game = (uint64_t)(uintptr_t)g;
    return 0;
}

static uint64_t game_make(uint64_t game) {
    PeScriptGame* g = (PeScriptGame*)(uintptr_t)game;
    uint64_t live = g->make();
    return stopped(g) ? 0 : live;
}

static int64_t game_enter(uint64_t game, uint64_t live, const void* lent) {
    PeScriptGame* g = (PeScriptGame*)(uintptr_t)game;
    guard_thread();
#if defined(_WIN32)
    inside_lib = g->lib;
    back = 0;
#endif
    fell = 0;
    inside = &g->stop;
    int64_t code = g->enter(live, lent);
    inside = NULL;
#if defined(_WIN32)
    /* Windows warns of a full stack once. Without this, the next time ends the program. */
    if (fell) _resetstkoflw();
#endif
    return stopped(g) ? -PE_SCRIPT_STATUS_TRAPPED : code;
}

static uint64_t game_copy(uint64_t game, uint64_t from) {
    PeScriptGame* g = (PeScriptGame*)(uintptr_t)game;
    uint64_t copy = g->copy(from);
    return g->trap_code() != 0 ? 0 : copy;
}

static uint64_t game_drop(uint64_t game, uint64_t which) {
    ((PeScriptGame*)(uintptr_t)game)->drop(which);
    return 0;
}

/* Eight bytes of the reason, from the `part`-th on. */
static uint64_t game_why(uint64_t game, uint64_t part) {
    uint64_t word = 0;
    PeScriptGame* g = (PeScriptGame*)(uintptr_t)game;
    if (part < sizeof(g->why) / sizeof(word)) memcpy(&word, g->why + part * sizeof(word), sizeof(word));
    return word;
}

static uint64_t game_close(uint64_t game) {
    PeScriptGame* g = (PeScriptGame*)(uintptr_t)game;
    pe_script_dl_close((uint64_t)(uintptr_t)g->lib);
    free(g);
    return 0;
}

/* The functions above as six values that Venom can call: for each its address and an empty environment. */
uint64_t pe_script_dl_game_gates(void) {
    static uint64_t gates[12];
    gates[0] = (uint64_t)(uintptr_t)game_make;
    gates[2] = (uint64_t)(uintptr_t)game_enter;
    gates[4] = (uint64_t)(uintptr_t)game_copy;
    gates[6] = (uint64_t)(uintptr_t)game_drop;
    gates[8] = (uint64_t)(uintptr_t)game_why;
    gates[10] = (uint64_t)(uintptr_t)game_close;
    return (uint64_t)(uintptr_t)gates;
}
