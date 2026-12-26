/* PsychoEngine Phase 1-4 — Defensive `wgpu-native` C23 Shim ABI Header.
 * Struct layouts MUST match `ffi/wgpu/raw.blood` (`@repr(C, nopad) @derive(abi.C)`).
 */
#ifndef PE_WGPU_SHIM_H
#define PE_WGPU_SHIM_H

#include "pe_wgpu_ext.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Backend bitmask (mirrors wgpu::Backends). */
#define PE_WGPU_BACKEND_VULKAN (1u << 0)
#define PE_WGPU_BACKEND_METAL  (1u << 1)
#define PE_WGPU_BACKEND_DX12   (1u << 2)
#define PE_WGPU_BACKEND_ALL    (PE_WGPU_BACKEND_VULKAN | PE_WGPU_BACKEND_METAL | PE_WGPU_BACKEND_DX12)

/* Instance flags. */
#define PE_WGPU_FLAG_VALIDATION (1u << 0)
#define PE_WGPU_FLAG_DEBUG      (1u << 1)

/* DX12 shader compiler choice. */
#define PE_WGPU_DX12_FXC 0u
#define PE_WGPU_DX12_DXC 1u

/* Optional device feature bits (exact 6 features used by PsychoEngine). */
#define PE_WGPU_FEAT_TIMESTAMP_QUERY (1u << 0)
#define PE_WGPU_FEAT_SHADER_F16      (1u << 1)
#define PE_WGPU_FEAT_BC              (1u << 2)
#define PE_WGPU_FEAT_ASTC            (1u << 3)
#define PE_WGPU_FEAT_ETC2            (1u << 4)
#define PE_WGPU_FEAT_RAY_QUERY       (1u << 5)

/* WebGPU alignment constants. */
#define PE_WGPU_COPY_BYTES_PER_ROW_ALIGN  256u
#define PE_WGPU_QUERY_RESOLVE_ALIGN       256u

typedef struct PeWgpuLimits {
    uint64_t max_buffer_size;
    uint64_t max_storage_buffer_binding_size;
    uint64_t max_uniform_buffer_binding_size;
    uint32_t max_texture_dimension_2d;
    uint32_t max_storage_buffers_per_stage;
    uint32_t max_sampled_textures_per_stage;
    uint32_t max_compute_workgroups_per_dim;
    uint32_t max_tlas_instance_count;
    uint32_t _pad;
} PeWgpuLimits;
_Static_assert(sizeof(PeWgpuLimits) == 48, "PeWgpuLimits size");
_Static_assert(_Alignof(PeWgpuLimits) == 8, "PeWgpuLimits align");

typedef struct PeWgpuAdapterInfo {
    uint32_t backend;     /* PE_WGPU_BACKEND_* single bit */
    uint32_t card_kind;   /* PE_WGPU_CARD_* */
    uint32_t vendor_id;
    uint32_t device_id;
    uint32_t features;    /* PE_WGPU_FEAT_* bitmask */
    uint32_t name_len;
    uint8_t  name[96];
} PeWgpuAdapterInfo;
_Static_assert(sizeof(PeWgpuAdapterInfo) == 120, "PeWgpuAdapterInfo size");
_Static_assert(_Alignof(PeWgpuAdapterInfo) == 4, "PeWgpuAdapterInfo align");

typedef struct PeWgpuSurfaceConfig {
    uint32_t width;
    uint32_t height;
    uint32_t format;        /* WGPUTextureFormat discriminant */
    uint32_t usage;         /* WGPUTextureUsage bitmask */
    uint32_t present_mode;  /* 0=Fifo, 1=Immediate, 2=Mailbox */
    uint32_t alpha_mode;    /* 0=Auto, 1=Opaque, 2=Premultiplied */
    uint32_t color_space;   /* PE_WGPU_CS_* */
    uint32_t max_latency;   /* desired_maximum_frame_latency */
} PeWgpuSurfaceConfig;
_Static_assert(sizeof(PeWgpuSurfaceConfig) == 32, "PeWgpuSurfaceConfig size");
_Static_assert(_Alignof(PeWgpuSurfaceConfig) == 4, "PeWgpuSurfaceConfig align");

typedef struct PeWgpuDxilStats {
    uint64_t hits;
    uint64_t misses;
    uint64_t unsigned_skipped;
    uint64_t compile_us;
    uint64_t read_us;
} PeWgpuDxilStats;
_Static_assert(sizeof(PeWgpuDxilStats) == 40, "PeWgpuDxilStats size");
_Static_assert(_Alignof(PeWgpuDxilStats) == 8, "PeWgpuDxilStats align");

typedef struct PeWgpuRowCopyLayout {
    uint32_t bytes_per_row;     /* 256-byte aligned */
    uint32_t tight_row_bytes;   /* width * bpp */
    uint32_t rows_per_stripe;   /* bounded by max_buffer_size */
    uint32_t stripe_count;
} PeWgpuRowCopyLayout;
_Static_assert(sizeof(PeWgpuRowCopyLayout) == 16, "PeWgpuRowCopyLayout size");
_Static_assert(_Alignof(PeWgpuRowCopyLayout) == 4, "PeWgpuRowCopyLayout align");

typedef struct PeWgpuExecReport {
    uint32_t packets_decoded;
    uint32_t resources_created;
    uint32_t resources_destroyed;
    uint32_t shader_modules_ok;
    uint32_t render_pipelines_ok;
    uint32_t compute_pipelines_ok;
    uint32_t buffer_writes;
    uint32_t texture_writes;
    uint32_t compute_passes;
    uint32_t compute_dispatches;
    uint32_t render_passes;
    uint32_t draw_calls;
    uint32_t readbacks_completed;
    uint32_t submits;
    uint32_t validation_errors;
    uint32_t surfaces_presented;
} PeWgpuExecReport;
_Static_assert(sizeof(PeWgpuExecReport) == 64, "PeWgpuExecReport size");
_Static_assert(_Alignof(PeWgpuExecReport) == 4, "PeWgpuExecReport align");

typedef struct PeWgpuLayoutReport {
    uint32_t card_mem_size;
    uint32_t card_mem_align;
    uint32_t limits_size;
    uint32_t limits_align;
    uint32_t adapter_info_size;
    uint32_t adapter_info_align;
    uint32_t surface_cfg_size;
    uint32_t surface_cfg_align;
    uint32_t dxil_stats_size;
    uint32_t dxil_stats_align;
    uint32_t row_copy_size;
    uint32_t row_copy_align;
    uint32_t surf_ext_size;
    uint32_t surf_ext_align;
    uint32_t tlas_inst_size;
    uint32_t tlas_inst_align;
} PeWgpuLayoutReport;
_Static_assert(sizeof(PeWgpuLayoutReport) == 64, "PeWgpuLayoutReport size");
_Static_assert(_Alignof(PeWgpuLayoutReport) == 4, "PeWgpuLayoutReport align");

/* Shim diagnostics & layout verification */
uint32_t pe_wgpu_has_native_backend(void);
uint32_t pe_wgpu_has_ext_backend(void);
void     pe_wgpu_layout_report(PeWgpuLayoutReport *out);
uint32_t pe_wgpu_msg_is_device_lost(const uint8_t *msg, size_t len);
int32_t  pe_wgpu_plan_row_copy(uint32_t width, uint32_t height, uint32_t bpp, uint64_t max_buffer_size, PeWgpuRowCopyLayout *out);

/* Defensive Instance / Device / Surface Lifecycle (all 8 wgpu_linux.c safety patterns) */
uint64_t pe_wgpu_context_create(
    uint32_t backends,
    uint32_t flags,
    uint32_t dx12_compiler,
    const uint8_t *dxc_path,
    size_t dxc_path_len,
    uint32_t surface_kind,     /* 0=Headless, 1=Metal, 2=Win32, 3=Wayland, 4=X11 */
    uint64_t surface_handle_a,
    uint64_t surface_handle_b,
    uint32_t force_software,
    uint32_t wanted_features,
    uint32_t memory_hint
);
void     pe_wgpu_context_destroy(uint64_t ctx_id);
int32_t  pe_wgpu_context_adapter_info(uint64_t ctx_id, PeWgpuAdapterInfo *out);
int32_t  pe_wgpu_context_limits(uint64_t ctx_id, PeWgpuLimits *out);
int32_t  pe_wgpu_context_card_memory(uint64_t ctx_id, PeWgpuCardMemory *out);
uint32_t pe_wgpu_context_is_device_lost(uint64_t ctx_id);
uint64_t pe_wgpu_context_last_error(uint64_t ctx_id, uint8_t *out, size_t out_cap);
int32_t  pe_wgpu_context_configure_surface(uint64_t ctx_id, const PeWgpuSurfaceConfig *cfg);
int32_t  pe_wgpu_context_poll_timeout(uint64_t ctx_id, uint64_t submission_idx, uint32_t timeout_ms);
int32_t  pe_wgpu_context_dx12_removed_reason(uint64_t ctx_id, uint32_t *out_hresult);
int32_t  pe_wgpu_context_dx12_remove_device(uint64_t ctx_id);

/* Error-scoped encoder, mappedAtCreation staged upload, and striped headless MapRead readback */
uint64_t pe_wgpu_create_encoder_checked(uint64_t ctx_id);
void     pe_wgpu_release_encoder(uint64_t enc_raw);
int32_t  pe_wgpu_upload_staged(uint64_t ctx_id, uint64_t enc_raw, uint64_t dst_buf_raw, uint64_t dst_offset, const uint8_t *data, size_t len);
int32_t  pe_wgpu_read_headless_pixels(uint64_t ctx_id, uint8_t *dst, size_t dst_cap, uint32_t *out_w, uint32_t *out_h);

/* Real `pe-gpu-abi` 36-opcode native `wgpu-native` execution, WGSL compile, & GPU readback */
int32_t  pe_wgpu_compile_wgsl(uint64_t ctx_id, const uint8_t *label, size_t label_len, const uint8_t *wgsl, size_t wgsl_len);
int32_t  pe_wgpu_execute_stream(
    uint64_t ctx_id,
    const uint32_t *cmds,
    size_t cmd_words,
    const uint8_t *payload,
    size_t payload_bytes,
    PeWgpuExecReport *out
);
int64_t  pe_wgpu_take_readback(uint64_t ctx_id, uint32_t req_id, uint8_t *dst, size_t dst_cap);
void     pe_wgpu_clear_resources(uint64_t ctx_id);

/* macOS Metal lost-work (`broken_off`, origin/main 31bef08e4) listener & telemetry */
void     pe_wgpu_broken_off_listen(void);
uint32_t pe_wgpu_broken_off_is_listening(void);
uint32_t pe_wgpu_broken_off_total(void);
uint32_t pe_wgpu_broken_off_context_count(uint64_t ctx_id);
void     pe_wgpu_broken_off_inject_for_test(uint64_t ctx_id, uint32_t count);

/* Windows DXIL disk-cache telemetry (zeros on non-Windows) */
void     pe_wgpu_dxil_global_stats(PeWgpuDxilStats *out);
void     pe_wgpu_dxil_thread_stats(PeWgpuDxilStats *out);
uint32_t pe_wgpu_dxil_is_available(void);

#ifdef __cplusplus
}
#endif

#endif /* PE_WGPU_SHIM_H */
