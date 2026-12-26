/* PsychoEngine Phase 1 — Pinned `wgpu-native` v31 Extension Contract (`pe_wgpu_ext.h`).
 *
 * Bridges the 5 exact gaps between upstream `wgpu-native` (`webgpu.h` + `wgpu.h`) and
 * PsychoEngine's `wgpu 31.0.1` usage (~220 LOC additive Rust module `pe_wgpu_ext.rs`
 * compiled into our pinned `wgpu-native` v31 release):
 *   1. `card.rs`       — adapter.as_hal VRAM telemetry (VK_EXT_memory_budget / DXGI / Metal)
 *   2. `loss.rs`       — device.as_hal::<Dx12> GetDeviceRemovedReason / RemoveDevice
 *   3. `output.rs`     — HDR swapchain color spaces (ExtendedSrgb / ExtendedSrgbLinear)
 *   4. `presentation`  — bounded-timeout device poll (PollType::Wait { timeout })
 *   5. `ray_query.rs`  — optional Vulkan/DX12 BLAS/TLAS acceleration structures
 *   6. `MemoryHints`   — selectable MemoryUsage hint (8/4 MiB initial blocks vs 128/64 MiB)
 */
#ifndef PE_WGPU_EXT_H
#define PE_WGPU_EXT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Card memory source codes (mirrors crates/render/src/card.rs). */
#define PE_WGPU_MEM_SRC_UNKNOWN            0u
#define PE_WGPU_MEM_SRC_VK_BUDGET          1u
#define PE_WGPU_MEM_SRC_VK_HEAPS           2u
#define PE_WGPU_MEM_SRC_DXGI               3u
#define PE_WGPU_MEM_SRC_METAL_WORKING_SET  4u
#define PE_WGPU_MEM_SRC_PRETENDED          5u

/* Adapter device kind codes (mirrors crates/render/src/pools.rs Kind). */
#define PE_WGPU_CARD_UNKNOWN    0u
#define PE_WGPU_CARD_DISCRETE   1u
#define PE_WGPU_CARD_UNIFIED    2u
#define PE_WGPU_CARD_INTEGRATED 3u
#define PE_WGPU_CARD_SOFTWARE   4u

/* Surface color space bits (mirrors wgpu 31 SurfaceColorSpaces / SurfaceColorSpace). */
#define PE_WGPU_CS_SRGB                 0u
#define PE_WGPU_CS_EXTENDED_SRGB        1u
#define PE_WGPU_CS_EXTENDED_SRGB_LINEAR 2u

#define PE_WGPU_CS_BIT_SRGB                 (1u << 0)
#define PE_WGPU_CS_BIT_EXTENDED_SRGB        (1u << 1)
#define PE_WGPU_CS_BIT_EXTENDED_SRGB_LINEAR (1u << 2)

/* Memory allocation hint (mirrors wgt::MemoryHints). */
#define PE_WGPU_MEMORY_HINT_PERFORMANCE 0u
#define PE_WGPU_MEMORY_HINT_MEMORY_USAGE 1u

/* Poll result codes for pe_wgpu_device_poll_timeout. */
#define PE_WGPU_POLL_READY   0
#define PE_WGPU_POLL_TIMEOUT 1
#define PE_WGPU_POLL_LOST    -1

/* Acceleration structure geometry/build flags (Phase 3 Vulkan/DX12 ray_query.rs). */
#define PE_WGPU_ACCEL_PREFER_FAST_TRACE (1u << 0)
#define PE_WGPU_ACCEL_GEOM_OPAQUE       (1u << 0)

typedef struct PeWgpuCardMemory {
    uint64_t total_bytes;
    uint64_t budget_bytes;
    uint64_t used_bytes;
    uint32_t kind;
    uint32_t source;
    uint32_t has_total;
    uint32_t has_budget;
    uint32_t has_used;
    uint32_t _pad;
} PeWgpuCardMemory;
_Static_assert(sizeof(PeWgpuCardMemory) == 48, "PeWgpuCardMemory size");
_Static_assert(_Alignof(PeWgpuCardMemory) == 8, "PeWgpuCardMemory align");

typedef struct PeWgpuSurfaceConfigExtras {
    uint32_t color_space;   /* PE_WGPU_CS_* */
    uint32_t memory_hint;   /* PE_WGPU_MEMORY_HINT_* */
    uint32_t max_latency;   /* desired_maximum_frame_latency (1..=3) */
    uint32_t _pad;
} PeWgpuSurfaceConfigExtras;
_Static_assert(sizeof(PeWgpuSurfaceConfigExtras) == 16, "PeWgpuSurfaceConfigExtras size");
_Static_assert(_Alignof(PeWgpuSurfaceConfigExtras) == 4, "PeWgpuSurfaceConfigExtras align");

typedef struct PeWgpuTlasInstanceDesc {
    uint64_t blas_handle;
    float    transform[12]; /* row-major 3x4 affine matrix */
    uint32_t custom_data;
    uint32_t mask_and_flags; /* low 8 bits: mask, upper 24 bits: flags */
} PeWgpuTlasInstanceDesc;
_Static_assert(sizeof(PeWgpuTlasInstanceDesc) == 64, "PeWgpuTlasInstanceDesc size");
_Static_assert(_Alignof(PeWgpuTlasInstanceDesc) == 8, "PeWgpuTlasInstanceDesc align");

#if defined(PE_WGPU_HAS_EXT_LIB)
/* Implemented by pinned `wgpu-native` v31 `pe_wgpu_ext.rs` when linked. */
int32_t  pe_wgpu_ext_adapter_memory_info(void *adapter, PeWgpuCardMemory *out);
int32_t  pe_wgpu_ext_dx12_removed_reason(void *device, uint32_t *out_hresult);
int32_t  pe_wgpu_ext_dx12_remove_device(void *device);
uint32_t pe_wgpu_ext_surface_color_spaces(void *surface, void *adapter, uint32_t format);
int32_t  pe_wgpu_ext_surface_configure_hdr(void *surface, const void *cfg, const PeWgpuSurfaceConfigExtras *ext);
int32_t  pe_wgpu_ext_device_poll_timeout(void *device, uint64_t submission_index, uint32_t timeout_ms);
uint64_t pe_wgpu_ext_create_blas(void *device, uint32_t vertex_count, uint32_t flags);
uint64_t pe_wgpu_ext_create_tlas(void *device, uint32_t max_instances, uint32_t flags);
int32_t  pe_wgpu_ext_tlas_set_instances(uint64_t tlas, const PeWgpuTlasInstanceDesc *insts, size_t count);
int32_t  pe_wgpu_ext_encoder_build_accel(void *encoder, const uint64_t *blas_handles, size_t blas_count, uint64_t tlas);
void     pe_wgpu_ext_release_accel(uint64_t handle);
#endif

#ifdef __cplusplus
}
#endif

#endif /* PE_WGPU_EXT_H */
