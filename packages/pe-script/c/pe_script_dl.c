#include "pe_script_dl.h"

#include <string.h>

#if defined(_WIN32)
#include <windows.h>
#else
#include <dlfcn.h>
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
    HMODULE mod = LoadLibraryA(path_cstr);
    if (!mod) {
        copy_err_msg("LoadLibraryA failed", err_buf, err_cap, out_err_len);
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
