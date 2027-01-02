#ifndef PE_SCRIPT_DL_H
#define PE_SCRIPT_DL_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct PeScriptAbiTagC {
    uint32_t abi_version;
    uint32_t flags;
    uint64_t state_layout_hash;
    uint64_t module_hash;
} PeScriptAbiTagC;

typedef struct PeScriptCallResult {
    int32_t status;
    uint32_t out_len;
    uint64_t fuel_used;
    uint64_t reserved;
} PeScriptCallResult;

_Static_assert(sizeof(PeScriptAbiTagC) == 24, "PeScriptAbiTagC must be 24 bytes");
_Static_assert(_Alignof(PeScriptAbiTagC) == 8, "PeScriptAbiTagC must be 8-byte aligned");
_Static_assert(offsetof(PeScriptAbiTagC, abi_version) == 0, "abi_version offset");
_Static_assert(offsetof(PeScriptAbiTagC, flags) == 4, "flags offset");
_Static_assert(offsetof(PeScriptAbiTagC, state_layout_hash) == 8, "state_layout_hash offset");
_Static_assert(offsetof(PeScriptAbiTagC, module_hash) == 16, "module_hash offset");

_Static_assert(sizeof(PeScriptCallResult) == 24, "PeScriptCallResult must be 24 bytes");
_Static_assert(_Alignof(PeScriptCallResult) == 8, "PeScriptCallResult must be 8-byte aligned");
_Static_assert(offsetof(PeScriptCallResult, status) == 0, "status offset");
_Static_assert(offsetof(PeScriptCallResult, out_len) == 4, "out_len offset");
_Static_assert(offsetof(PeScriptCallResult, fuel_used) == 8, "fuel_used offset");
_Static_assert(offsetof(PeScriptCallResult, reserved) == 16, "reserved offset");

int32_t pe_script_dl_layout_check(
    uint64_t tag_size, uint64_t tag_align,
    uint64_t res_size, uint64_t res_align
);

int32_t pe_script_dl_open(
    const uint8_t* path_ptr, size_t path_len,
    uint64_t* out_handle,
    uint8_t* err_buf, size_t err_cap,
    uint64_t* out_err_len
);

int32_t pe_script_dl_query_abi(
    uint64_t handle,
    PeScriptAbiTagC* out_tag
);

/* The status of a call that trapped. Its message is in `state_out`. */
#define PE_SCRIPT_STATUS_TRAPPED 101

int32_t pe_script_dl_invoke(
    uint64_t handle,
    const uint8_t* rt_prefix_ptr, size_t rt_prefix_len,
    const uint8_t* state_in_ptr, size_t state_in_len,
    const uint8_t* input_ptr, size_t input_len,
    uint8_t* state_out_ptr, size_t state_out_cap,
    PeScriptCallResult* out_res
);

/* The same with room for `most` bytes, which costs only what the script writes. The answer stays in `*out_room` until
   `pe_script_dl_take` copies its first `len` bytes and frees it. */
int32_t pe_script_dl_invoke_whole(
    uint64_t handle,
    const uint8_t* rt_prefix_ptr, size_t rt_prefix_len,
    const uint8_t* state_in_ptr, size_t state_in_len,
    const uint8_t* input_ptr, size_t input_len,
    uint64_t most,
    uint64_t* out_room,
    PeScriptCallResult* out_res
);

int32_t pe_script_dl_take(uint64_t room, uint8_t* out_ptr, size_t len);

int32_t pe_script_dl_close(uint64_t handle);

/* Take a library that `pe_script_dl_open` opened as the scripts of a game. `shape` tells whether both sides
   were made from the same rows. -2: it is no game, -3: another shape. */
int32_t pe_script_dl_open_game(
    uint64_t handle,
    const uint8_t* rt_prefix_ptr, size_t rt_prefix_len,
    uint64_t shape,
    uint64_t* out_game
);

uint64_t pe_script_dl_game_gates(void);
int32_t pe_script_dl_game_stamp(uint8_t *out, size_t len);

/* Take a library opened with `pe_script_dl_open` as a compiled Venom menu (`venom:<pkg>`).
   Returns 0 on success, -1 on invalid args, -2 if required menu symbols are missing, -4 on OOM. */
int32_t pe_script_dl_open_menu(
    uint64_t handle,
    const uint8_t* rt_prefix_ptr, size_t rt_prefix_len,
    uint64_t* out_menu
);

uint64_t pe_script_dl_menu_gates(void);

#ifdef __cplusplus
}
#endif

#endif
