#ifndef PE_CRASH_H
#define PE_CRASH_H

#include <stdalign.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
    PE_CRASH_PLAT_LINUX   = 0,
    PE_CRASH_PLAT_MACOS   = 1,
    PE_CRASH_PLAT_WINDOWS = 2,
};

enum {
    PE_CRASH_TRIAL_NONE    = 0,
    PE_CRASH_TRIAL_FAULT   = 1,
    PE_CRASH_TRIAL_STACK   = 2,
    PE_CRASH_TRIAL_ABORT   = 3,
    PE_CRASH_TRIAL_ILLEGAL = 4,
    PE_CRASH_TRIAL_HEAP    = 5, /* these two only on Windows */
    PE_CRASH_TRIAL_OLD_HEAP = 6,
    PE_CRASH_TRIAL_PANIC   = 7,
};

enum {
    PE_CRASH_LOG_CAP      = 40,
    PE_CRASH_LOG_LINE_MAX = 1000,
};

typedef struct PeCrashStatus {
    uint32_t installed;
    uint32_t altstack_active;
    uint32_t watcher_alive;
    uint32_t closing;
    uint32_t log_lines_stored;
    uint32_t log_lines_total;
    uint32_t platform_id;
    uint32_t signal_count;
} PeCrashStatus;
_Static_assert(sizeof(PeCrashStatus) == 32, "PeCrashStatus size mismatch");
_Static_assert(_Alignof(PeCrashStatus) == 4, "PeCrashStatus align mismatch");

typedef struct PeCrashLayoutReport {
    uint32_t status_size;
    uint32_t status_align;
    uint32_t report_size;
    uint32_t report_align;
} PeCrashLayoutReport;
_Static_assert(sizeof(PeCrashLayoutReport) == 16, "PeCrashLayoutReport size mismatch");
_Static_assert(_Alignof(PeCrashLayoutReport) == 4, "PeCrashLayoutReport align mismatch");

void pe_crash_layout_report(PeCrashLayoutReport *out);

int32_t pe_crash_install(
    const uint8_t *dir_ptr,     uint64_t dir_len,
    const uint8_t *name_ptr,    uint64_t name_len,
    const uint8_t *engine_ptr,  uint64_t engine_len,
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len
);

int32_t pe_crash_uninstall(void);

int32_t pe_crash_set_facts(
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len
);

void pe_crash_push_log(const uint8_t *line_ptr, uint64_t line_len);
void pe_crash_set_closing(uint32_t closing);
void pe_crash_status(PeCrashStatus *out);

uint64_t pe_crash_symbol_id(uint8_t *out_ptr, uint64_t out_len);
uint64_t pe_crash_image_symbol_id(uint32_t image_idx, uint8_t *out_ptr, uint64_t out_len);
uint64_t pe_crash_os_version(uint8_t *out_ptr, uint64_t out_len);

uint64_t pe_crash_format_report_preview(
    const uint8_t *cause_ptr, uint64_t cause_len,
    uint8_t *out_ptr,         uint64_t out_len
);

int32_t pe_crash_write_report_now(
    const uint8_t *cause_ptr,    uint64_t cause_len,
    uint8_t *out_path_ptr,       uint64_t out_path_len,
    uint64_t *out_path_written
);

void pe_crash_trigger_trial(uint32_t kind);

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
);

int32_t pe_crash_set_desktop_facts(
    const uint8_t *name_ptr,    uint64_t name_len,
    const uint8_t *game_ptr,    uint64_t game_len,
    const uint8_t *version_ptr, uint64_t version_len,
    const uint8_t *card_ptr,    uint64_t card_len
);

uint64_t pe_crash_desktop_preview(
    const uint8_t *cause_ptr, uint64_t cause_len,
    uint8_t *out_ptr,         uint64_t out_len
);

void pe_crash_run_trial(uint32_t kind);
void pe_crash_exit_now(int32_t code);

#ifdef __cplusplus
}
#endif

#endif /* PE_CRASH_H */
