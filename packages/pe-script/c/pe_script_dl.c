#include "pe_script_dl.h"

#include <stdlib.h>
#include <stdatomic.h>
#include <string.h>

#if defined(_WIN32)
#include <windows.h>
#include <malloc.h>
#include <stdio.h>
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
    for (size_t i = 0; i < path_len; ++i) {
        if (path_cstr[i] == '/') path_cstr[i] = '\\';
    }
    wchar_t wpath[4096];
    int wlen = MultiByteToWideChar(CP_UTF8, 0, path_cstr, -1, wpath, 4096);
    HMODULE mod = (wlen > 0) ? LoadLibraryW(wpath) : LoadLibraryA(path_cstr);
    if (!mod) {
        DWORD err = GetLastError();
        char msg[128];
        snprintf(msg, sizeof(msg), "LoadLibraryW failed (err=%lu)", (unsigned long)err);
        copy_err_msg(msg, err_buf, err_cap, out_err_len);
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

int32_t pe_script_dl_invoke_whole(
    uint64_t handle,
    const uint8_t* rt_prefix_ptr, size_t rt_prefix_len,
    const uint8_t* state_in_ptr, size_t state_in_len,
    const uint8_t* input_ptr, size_t input_len,
    uint64_t most,
    uint64_t* out_room,
    PeScriptCallResult* out_res
) {
    if (!out_room) return -1;
    *out_room = 0;
    /* The system gives a page of it when something is written there. */
    uint8_t* room = calloc(1, (size_t)most);
    if (!room) return -4;
    *out_room = (uint64_t)(uintptr_t)room;
    return pe_script_dl_invoke(handle, rt_prefix_ptr, rt_prefix_len, state_in_ptr, state_in_len, input_ptr, input_len, room, (size_t)most, out_res);
}

int32_t pe_script_dl_take(uint64_t room, uint8_t* out_ptr, size_t len) {
    uint8_t* from = (uint8_t*)(uintptr_t)room;
    if (!from) return 0;
    if (out_ptr && len > 0) memcpy(out_ptr, from, len);
    free(from);
    return 0;
}

int32_t pe_script_dl_close(uint64_t handle) {
    if (handle == 0) return 0;
#if defined(_WIN32)
    /* Venom's Windows cdylib runtime registers a per-thread cleanup callback via
       FlsAlloc() without calling FlsFree() on DLL_PROCESS_DETACH. Unmapping the DLL
       with FreeLibrary() leaves a dangling FLS callback that faults (0xC0000005) on
       thread/process exit. Keep the content-addressed DLL image mapped for process
       lifetime; subsequent hot-reloads load distinct BLAKE3-keyed artifact paths. */
    return 0;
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

/* Workers retain only the immutable image. Each invocation has its own
   stop record, diagnostic buffer and thread-local Venom state handles. */
typedef struct PeScriptGame {
    void* lib;
    struct PeScriptGame* image;
    atomic_size_t users;
    TooDeep stop;
    uint64_t (*make)(void);
    int64_t (*enter)(uint64_t live, const void* lent);
    uint64_t (*copy)(uint64_t from);
    uint64_t (*back)(uint64_t live, uint64_t kept);
    void (*drop)(uint64_t which);
    int32_t (*trap_code)(void);
    const char* (*trap_msg)(void);
    uint32_t recording_only;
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
   does, on a part of the stack that holds only the calls to give up. All other faults go to whoever handled
   them before. Windows has no such exit yet: there the program ends. */

#if defined(_WIN32)
static INIT_ONCE win_guard_once = INIT_ONCE_STATIC_INIT;
static _Thread_local const TooDeep* volatile win_inside;
static _Thread_local volatile int win_overflowed;
static _Thread_local int win_stack_guaranteed;

static void win_too_deep(void) {
    const TooDeep* stop = win_inside;
    win_inside = NULL;
    stop->code(0, stop->env);
    abort();
}

static LONG CALLBACK win_on_fault(PEXCEPTION_POINTERS ep) {
    if (ep && ep->ExceptionRecord &&
        ep->ExceptionRecord->ExceptionCode == EXCEPTION_STACK_OVERFLOW &&
        win_inside != NULL) {
#if defined(_M_X64) || defined(__x86_64__)
        DWORD64 sp = ep->ContextRecord->Rsp;
        DWORD64 old_rip = ep->ContextRecord->Rip;
        /* Simulate a call into win_too_deep on the guaranteed stack reserve so SEH unwinding remains intact. */
        sp = (sp & ~(DWORD64)15) - 8;
        *(DWORD64*)(uintptr_t)sp = old_rip;
        ep->ContextRecord->Rsp = sp;
        ep->ContextRecord->Rip = (DWORD64)(uintptr_t)win_too_deep;
        win_overflowed = 1;
        return EXCEPTION_CONTINUE_EXECUTION;
#elif defined(_M_ARM64) || defined(__aarch64__)
        ep->ContextRecord->Lr = ep->ContextRecord->Pc;
        ep->ContextRecord->Pc = (DWORD64)(uintptr_t)win_too_deep;
        win_overflowed = 1;
        return EXCEPTION_CONTINUE_EXECUTION;
#endif
    }
    return EXCEPTION_CONTINUE_SEARCH;
}

static BOOL CALLBACK win_install_guard(PINIT_ONCE once, PVOID param, PVOID* ctx) {
    (void)once; (void)param; (void)ctx;
    AddVectoredExceptionHandler(1, win_on_fault);
    return TRUE;
}

static void win_guard_thread(void) {
    InitOnceExecuteOnce(&win_guard_once, win_install_guard, NULL, NULL);
    if (!win_stack_guaranteed) {
        ULONG guarantee = 65536;
        SetThreadStackGuarantee(&guarantee);
        win_stack_guaranteed = 1;
    }
}
#else
static struct sigaction before_segv, before_bus;
static pthread_once_t guard_once = PTHREAD_ONCE_INIT;
static _Thread_local const TooDeep* volatile inside;
static _Thread_local uintptr_t stack_low;

static void too_deep(void) {
    const TooDeep* stop = inside;
    inside = NULL;
    stop->code(0, stop->env);
    abort(); /* it does not come back */
}

/* Go on in `too_deep` with the stack at `sp`. The answer is whether this machine is known. */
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
    g->back = (uint64_t (*)(uint64_t, uint64_t))find_symbol(handle, "pe_game_back");
    g->drop = (void (*)(uint64_t))find_symbol(handle, "pe_game_drop");
    g->trap_code = (int32_t (*)(void))find_runtime(handle, rt_prefix_ptr, rt_prefix_len, "_last_trap_code");
    g->trap_msg = (const char* (*)(void))find_runtime(handle, rt_prefix_ptr, rt_prefix_len, "_last_trap_msg");
    if (!g->make || !g->enter || !g->copy || !g->drop || !g->trap_code || !g->trap_msg) {
        free(g);
        return -2;
    }
    uint32_t (*rec_only)(void) = (uint32_t (*)(void))find_symbol(handle, "pe_game_recording_only");
    g->recording_only = (rec_only && rec_only() != 0u) ? 1u : 0u;
    void (*tell_stop)(uint64_t) = (void (*)(uint64_t))find_symbol(handle, "pe_game_too_deep");
    if (tell_stop) tell_stop((uint64_t)(uintptr_t)&g->stop);
    if (!g->stop.code) {
        free(g);
        return -2;
    }
    g->image = g;
    atomic_init(&g->users, 1);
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
#if defined(_WIN32)
    win_guard_thread();
    win_overflowed = 0;
    win_inside = &g->stop;
#else
    guard_thread();
    inside = &g->stop;
#endif
    int64_t code = g->enter(live, lent);
#if defined(_WIN32)
    win_inside = NULL;
    if (win_overflowed) {
        win_overflowed = 0;
        _resetstkoflw();
    }
#else
    inside = NULL;
#endif
    return stopped(g) ? -PE_SCRIPT_STATUS_TRAPPED : code;
}

static uint64_t game_copy(uint64_t game, uint64_t from) {
    PeScriptGame* g = (PeScriptGame*)(uintptr_t)game;
    uint64_t copy = g->copy(from);
    return g->trap_code() != 0 ? 0 : copy;
}

static uint64_t game_back(uint64_t game, uint64_t live, uint64_t kept) {
    PeScriptGame* g = (PeScriptGame*)(uintptr_t)game;
    if (g->back) {
        uint64_t again = g->back(live, kept);
        return g->trap_code() != 0 ? 0 : again;
    }
    uint64_t again = g->copy(kept);
    if (g->trap_code() != 0 || again == 0) return 0;
    if (live != 0) g->drop(live);
    return again;
}

static uint64_t game_recording_only(uint64_t game) {
    if (!game) return 0;
    return (uint64_t)((const PeScriptGame*)(uintptr_t)game)->recording_only;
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
    PeScriptGame* image = g->image;
    if (g != image) free(g);
    if (atomic_fetch_sub_explicit(&image->users, 1, memory_order_acq_rel) == 1) {
        pe_script_dl_close((uint64_t)(uintptr_t)image->lib);
        free(image);
    }
    return 0;
}

/* No live script handle or trap text crosses a thread boundary. The caller
   invokes make() on the consuming worker, and closes that state there. */
static uint64_t game_worker(uint64_t game) {
    if (!game) return 0;
    const PeScriptGame* src = (const PeScriptGame*)(uintptr_t)game;
    PeScriptGame* replica = calloc(1, sizeof(*replica));
    if (!replica) return 0;
    replica->image = src->image;
    atomic_fetch_add_explicit(&replica->image->users, 1, memory_order_relaxed);
    replica->stop = src->stop;
    replica->make = src->make;
    replica->enter = src->enter;
    replica->copy = src->copy;
    replica->back = src->back;
    replica->drop = src->drop;
    replica->trap_code = src->trap_code;
    replica->trap_msg = src->trap_msg;
    replica->recording_only = src->recording_only;
    return (uint64_t)(uintptr_t)replica;
}

/* A Venom function value consists of its address and an empty environment. */
uint64_t pe_script_dl_game_gates(void) {
    static const uint64_t gates[] = {
        (uint64_t)(uintptr_t)game_make, 0,
        (uint64_t)(uintptr_t)game_enter, 0,
        (uint64_t)(uintptr_t)game_copy, 0,
        (uint64_t)(uintptr_t)game_back, 0,
        (uint64_t)(uintptr_t)game_drop, 0,
        (uint64_t)(uintptr_t)game_why, 0,
        (uint64_t)(uintptr_t)game_close, 0,
        (uint64_t)(uintptr_t)game_worker, 0,
        (uint64_t)(uintptr_t)game_recording_only, 0
    };
    return (uint64_t)(uintptr_t)gates;
}

/* --- A compiled Venom menu (`venom:<pkg>`) loaded as a dynamic cdylib. See `menu_library.blood`. */

typedef uint32_t (*pe_menu_entry_fn_t)(uint8_t* out_ptr, size_t out_len);
typedef int32_t (*pe_menu_call_fn_t)(
    const uint8_t* in_ptr, size_t in_len,
    uint8_t* out_ptr, size_t out_cap,
    uint64_t* meta_ptr, size_t meta_len
);

#define PE_MENU_MAX_BUF (64u * 1024u * 1024u)

typedef struct PeScriptMenu {
    void* lib;
    pe_menu_entry_fn_t entry;
    pe_menu_call_fn_t view;
    pe_menu_call_fn_t handle;
    int32_t (*trap_code)(void);
    const char* (*trap_msg)(void);
    uint8_t* in_buf;
    size_t in_len;
    size_t in_cap;
    uint8_t* out_buf;
    size_t out_len;
    size_t out_cap;
} PeScriptMenu;

static int menu_ensure_buf(uint8_t** buf, size_t* cap, size_t need) {
    if (need > PE_MENU_MAX_BUF) return 0;
    if (need <= *cap) return 1;
    size_t next = (*cap == 0u) ? 4096u : *cap;
    while (next < need) {
        if (next >= PE_MENU_MAX_BUF / 2u) {
            next = PE_MENU_MAX_BUF;
            break;
        }
        next *= 2u;
    }
    if (next < need) next = need;
    uint8_t* grown = (uint8_t*)realloc(*buf, next);
    if (!grown) return 0;
    *buf = grown;
    *cap = next;
    return 1;
}

static void menu_set_out_cstr(PeScriptMenu* m, const char* msg) {
    if (!msg || !msg[0]) msg = "trap";
    size_t n = strlen(msg);
    if (n > PE_MENU_MAX_BUF) n = PE_MENU_MAX_BUF;
    if (!menu_ensure_buf(&m->out_buf, &m->out_cap, n > 0u ? n : 1u)) {
        m->out_len = 0u;
        return;
    }
    if (n > 0u) memcpy(m->out_buf, msg, n);
    m->out_len = n;
}

int32_t pe_script_dl_open_menu(
    uint64_t handle,
    const uint8_t* rt_prefix_ptr, size_t rt_prefix_len,
    uint64_t* out_menu
) {
    if (handle == 0 || !out_menu) return -1;
    *out_menu = 0;
    pe_menu_entry_fn_t entry = (pe_menu_entry_fn_t)find_symbol(handle, "pe_menu_entry");
    pe_menu_call_fn_t view = (pe_menu_call_fn_t)find_symbol(handle, "pe_menu_view");
    pe_menu_call_fn_t handle_fn = (pe_menu_call_fn_t)find_symbol(handle, "pe_menu_handle");
    int32_t (*trap_code)(void) = (int32_t (*)(void))find_runtime(handle, rt_prefix_ptr, rt_prefix_len, "_last_trap_code");
    const char* (*trap_msg)(void) = (const char* (*)(void))find_runtime(handle, rt_prefix_ptr, rt_prefix_len, "_last_trap_msg");
    if (!entry || !view || !handle_fn || !trap_code || !trap_msg) return -2;
    PeScriptMenu* m = (PeScriptMenu*)calloc(1, sizeof(*m));
    if (!m) return -4;
    m->lib = (void*)(uintptr_t)handle;
    m->entry = entry;
    m->view = view;
    m->handle = handle_fn;
    m->trap_code = trap_code;
    m->trap_msg = trap_msg;
    if (!menu_ensure_buf(&m->out_buf, &m->out_cap, 65536u)) {
        free(m);
        return -4;
    }
    *out_menu = (uint64_t)(uintptr_t)m;
    return 0;
}

static uint64_t menu_in_reset(uint64_t menu, uint64_t reserve) {
    if (!menu) return 0;
    PeScriptMenu* m = (PeScriptMenu*)(uintptr_t)menu;
    m->in_len = 0u;
    if (reserve > 0u && !menu_ensure_buf(&m->in_buf, &m->in_cap, (size_t)reserve)) return 0;
    return 1;
}

static uint64_t menu_in_push(uint64_t menu, uint64_t word, uint64_t count) {
    if (!menu || count == 0u || count > 8u) return 0;
    PeScriptMenu* m = (PeScriptMenu*)(uintptr_t)menu;
    if (!menu_ensure_buf(&m->in_buf, &m->in_cap, m->in_len + (size_t)count)) return 0;
    for (size_t i = 0u; i < (size_t)count; ++i) {
        m->in_buf[m->in_len + i] = (uint8_t)((word >> (i * 8u)) & 0xffu);
    }
    m->in_len += (size_t)count;
    return 1;
}

static int64_t menu_call(uint64_t menu, uint64_t kind) {
    if (!menu) return -1;
    PeScriptMenu* m = (PeScriptMenu*)(uintptr_t)menu;
    m->out_len = 0u;
    if (!menu_ensure_buf(&m->out_buf, &m->out_cap, 4096u)) return -4;
    if (kind == 0u) {
        uint32_t need = m->entry(m->out_buf, m->out_cap);
        if (m->trap_code() != 0) {
            menu_set_out_cstr(m, m->trap_msg());
            return PE_SCRIPT_STATUS_TRAPPED;
        }
        if ((size_t)need > m->out_cap) {
            if (!menu_ensure_buf(&m->out_buf, &m->out_cap, (size_t)need)) return -4;
            need = m->entry(m->out_buf, m->out_cap);
            if (m->trap_code() != 0) {
                menu_set_out_cstr(m, m->trap_msg());
                return PE_SCRIPT_STATUS_TRAPPED;
            }
        }
        m->out_len = ((size_t)need <= m->out_cap) ? (size_t)need : m->out_cap;
        return 0;
    }
    pe_menu_call_fn_t fn = (kind == 1u) ? m->view : (kind == 2u ? m->handle : NULL);
    if (!fn) return -1;
    uint8_t dummy = 0u;
    const uint8_t* in_ptr = (m->in_len > 0u && m->in_buf) ? m->in_buf : &dummy;
    uint64_t meta[2] = {0u, 0u};
    int32_t rc = fn(in_ptr, m->in_len, m->out_buf, m->out_cap, meta, 2u);
    if (m->trap_code() != 0) {
        menu_set_out_cstr(m, m->trap_msg());
        return PE_SCRIPT_STATUS_TRAPPED;
    }
    if (rc == -2 && meta[0] <= PE_MENU_MAX_BUF) {
        if (!menu_ensure_buf(&m->out_buf, &m->out_cap, (size_t)meta[0])) return -4;
        meta[0] = 0u;
        meta[1] = 0u;
        rc = fn(in_ptr, m->in_len, m->out_buf, m->out_cap, meta, 2u);
        if (m->trap_code() != 0) {
            menu_set_out_cstr(m, m->trap_msg());
            return PE_SCRIPT_STATUS_TRAPPED;
        }
    }
    m->out_len = (meta[0] <= m->out_cap) ? (size_t)meta[0] : m->out_cap;
    return (int64_t)rc;
}

static uint64_t menu_out_len(uint64_t menu) {
    if (!menu) return 0;
    return (uint64_t)((const PeScriptMenu*)(uintptr_t)menu)->out_len;
}

static uint64_t menu_out_word(uint64_t menu, uint64_t word_idx) {
    if (!menu) return 0;
    const PeScriptMenu* m = (const PeScriptMenu*)(uintptr_t)menu;
    size_t off = (size_t)word_idx * 8u;
    if (off >= m->out_len || !m->out_buf) return 0;
    size_t take = m->out_len - off;
    if (take > 8u) take = 8u;
    uint64_t word = 0u;
    for (size_t i = 0u; i < take; ++i) {
        word |= ((uint64_t)m->out_buf[off + i]) << (i * 8u);
    }
    return word;
}

static uint64_t menu_close(uint64_t menu) {
    if (!menu) return 0;
    PeScriptMenu* m = (PeScriptMenu*)(uintptr_t)menu;
    void* lib = m->lib;
    free(m->in_buf);
    free(m->out_buf);
    free(m);
    pe_script_dl_close((uint64_t)(uintptr_t)lib);
    return 0;
}

uint64_t pe_script_dl_menu_gates(void) {
    static const uint64_t gates[] = {
        (uint64_t)(uintptr_t)menu_in_reset, 0,
        (uint64_t)(uintptr_t)menu_in_push, 0,
        (uint64_t)(uintptr_t)menu_call, 0,
        (uint64_t)(uintptr_t)menu_out_len, 0,
        (uint64_t)(uintptr_t)menu_out_word, 0,
        (uint64_t)(uintptr_t)menu_close, 0
    };
    return (uint64_t)(uintptr_t)gates;
}

/* A fixed slot in the executable is filled before signing a native export.
   Volatile reads prevent the linker folding its blank value into the code. */
#define PE_STAMP_TAG "PE_NATIVE_GAME_STAMP_01|"
#define PE_STAMP_BLANK "----------------------------------------------------------------"
static const volatile uint8_t pe_game_stamp[] =
    PE_STAMP_TAG PE_STAMP_BLANK PE_STAMP_BLANK PE_STAMP_BLANK;

int32_t pe_script_dl_game_stamp(uint8_t *out, size_t len) {
    if (!out || len != 192u) return -1;
    for (size_t i = 0; i < len; ++i)
        out[i] = pe_game_stamp[sizeof(PE_STAMP_TAG) - 1u + i];
    return 0;
}
