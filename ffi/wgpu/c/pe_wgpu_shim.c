/* PsychoEngine — Defensive `wgpu-native` C23 Shim & Full 36-Opcode `pe-gpu-abi` Executor.
 *
 * Incorporates all 8 battle-tested `wgpu-native` safety patterns:
 *   1. Refcounted `PeDeviceLost` latch + case-insensitive `"device is lost"` error-scope matcher.
 *   2. Heap-allocated 2-owner refcounted async wait states (`PeAdapterWait`, `PeDeviceWait`, `PeMapWait`)
 *      for `WGPUCallbackMode_AllowSpontaneous` timeout safety (zero UAF on late callback).
 *   3. Process-shared mutex-guarded `WGPUInstance` singleton (prevents NVIDIA Vulkan teardown crash).
 *   4. `wgpuInstanceEnumerateAdapters(..., NULL) > 0` pre-check before `wgpuInstanceCreateSurface`.
 *   5. Error-scoped `create_encoder_checked` + `probe_device_lost` + safe unpresented surface discard.
 *   6. `mappedAtCreation` staging uploads under error scopes (prevents fatal OOM in `wgpuQueueWriteBuffer`).
 *   7. Headless `compatibleSurface = NULL` offscreen target + bounded striped `copy_rows` `MapRead`.
 *   8. `MemoryHints::MemoryUsage` extension hook via `pe_wgpu_ext.h`.
 *
 * Executes ALL 36 `pe-gpu-abi` opcodes (1..=36) on real `wgpu-native` v27 (Apple Metal / Vulkan / DX12),
 * including real WGSL shader compilation, compute & render pipelines, bind groups, passes, copies,
 * SDL3 `CAMetalLayer` surface acquisition/present, and synchronous `wgpuBufferMapAsync` + `wgpuDevicePoll`
 * pixel/buffer readbacks!
 */
#define _POSIX_C_SOURCE 200809L
#include "pe_wgpu_shim.h"

#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

#if defined(__has_include)
#  if __has_include(<webgpu/webgpu.h>) && __has_include(<webgpu/wgpu.h>)
#    define PE_WGPU_HAS_NATIVE 1
#  endif
#endif
#ifndef PE_WGPU_HAS_NATIVE
#  define PE_WGPU_HAS_NATIVE 0
#endif

/* Pattern #1: Case-insensitive `"device is lost"` detector for wgpu-core #[error(transparent)] scopes. */
uint32_t pe_wgpu_msg_is_device_lost(const uint8_t *msg, size_t len) {
    static const char needle[] = "device is lost";
    const size_t nlen = sizeof(needle) - 1u;
    if (!msg || len < nlen) return 0u;
    for (size_t i = 0u; i + nlen <= len; i++) {
        size_t j = 0u;
        for (; j < nlen; j++) {
            uint8_t c = msg[i + j];
            if (c >= 'A' && c <= 'Z') c = (uint8_t)(c + ('a' - 'A'));
            if (c != (uint8_t)needle[j]) break;
        }
        if (j == nlen) return 1u;
    }
    return 0u;
}

/* Pattern #7 helper: 256-byte row alignment & maxBufferSize-bounded stripe calculation. */
int32_t pe_wgpu_plan_row_copy(uint32_t width, uint32_t height, uint32_t bpp, uint64_t max_buffer_size, PeWgpuRowCopyLayout *out) {
    if (!out || width == 0u || height == 0u || bpp == 0u || bpp > 16u) return -1;
    uint64_t tight64 = (uint64_t)width * (uint64_t)bpp;
    if (tight64 > (uint64_t)UINT32_MAX - 256u) return -1;
    uint32_t tight = (uint32_t)tight64;
    uint32_t bpr   = (tight + (PE_WGPU_COPY_BYTES_PER_ROW_ALIGN - 1u)) & ~(PE_WGPU_COPY_BYTES_PER_ROW_ALIGN - 1u);
    if (bpr == 0u || max_buffer_size < (uint64_t)bpr) return -2;
    uint64_t fit = max_buffer_size / (uint64_t)bpr;
    uint32_t rows_per_stripe = (fit < (uint64_t)height) ? (uint32_t)fit : height;
    if (rows_per_stripe == 0u) return -2;
    uint32_t stripes = (height + rows_per_stripe - 1u) / rows_per_stripe;
    out->bytes_per_row   = bpr;
    out->tight_row_bytes = tight;
    out->rows_per_stripe = rows_per_stripe;
    out->stripe_count    = stripes;
    return 0;
}

void pe_wgpu_layout_report(PeWgpuLayoutReport *out) {
    if (!out) return;
    out->card_mem_size      = (uint32_t)sizeof(PeWgpuCardMemory);
    out->card_mem_align     = (uint32_t)_Alignof(PeWgpuCardMemory);
    out->limits_size        = (uint32_t)sizeof(PeWgpuLimits);
    out->limits_align       = (uint32_t)_Alignof(PeWgpuLimits);
    out->adapter_info_size  = (uint32_t)sizeof(PeWgpuAdapterInfo);
    out->adapter_info_align = (uint32_t)_Alignof(PeWgpuAdapterInfo);
    out->surface_cfg_size   = (uint32_t)sizeof(PeWgpuSurfaceConfig);
    out->surface_cfg_align  = (uint32_t)_Alignof(PeWgpuSurfaceConfig);
    out->dxil_stats_size    = (uint32_t)sizeof(PeWgpuDxilStats);
    out->dxil_stats_align   = (uint32_t)_Alignof(PeWgpuDxilStats);
    out->row_copy_size      = (uint32_t)sizeof(PeWgpuRowCopyLayout);
    out->row_copy_align     = (uint32_t)_Alignof(PeWgpuRowCopyLayout);
    out->surf_ext_size      = (uint32_t)sizeof(PeWgpuSurfaceConfigExtras);
    out->surf_ext_align     = (uint32_t)_Alignof(PeWgpuSurfaceConfigExtras);
    out->tlas_inst_size     = (uint32_t)sizeof(PeWgpuTlasInstanceDesc);
    out->tlas_inst_align    = (uint32_t)_Alignof(PeWgpuTlasInstanceDesc);
}

uint32_t pe_wgpu_has_native_backend(void) {
    return (uint32_t)PE_WGPU_HAS_NATIVE;
}

uint32_t pe_wgpu_has_ext_backend(void) {
#if defined(PE_WGPU_HAS_EXT_LIB)
    return 1u;
#else
    return 0u;
#endif
}

#if PE_WGPU_HAS_NATIVE
#include <pthread.h>
#include <time.h>
#include <webgpu/webgpu.h>
#include <webgpu/wgpu.h>
#if defined(__APPLE__)
#include <objc/message.h>
#include <objc/runtime.h>
#endif

#define PE_WGPU_MAX_CTX        8u
#define PE_WGPU_MAX_RESOURCES  4096u
#define PE_WGPU_MAX_READBACKS  16u
#define PE_WGPU_MAX_PENDING_RB 16u

/* Canonical `pe-gpu-abi` 36 opcodes (matching `packages/pe-gpu-abi/src/wire.blood`). */
enum {
    PE_OP_CREATE_BUFFER            = 1u,
    PE_OP_CREATE_TEXTURE           = 2u,
    PE_OP_CREATE_TEXTURE_VIEW      = 3u,
    PE_OP_CREATE_SAMPLER           = 4u,
    PE_OP_CREATE_SHADER_MODULE     = 5u,
    PE_OP_CREATE_BIND_GROUP_LAYOUT = 6u,
    PE_OP_CREATE_PIPELINE_LAYOUT   = 7u,
    PE_OP_CREATE_BIND_GROUP        = 8u,
    PE_OP_CREATE_RENDER_PIPELINE   = 9u,
    PE_OP_CREATE_COMPUTE_PIPELINE  = 10u,
    PE_OP_CREATE_QUERY_SET         = 11u,
    PE_OP_DESTROY_RESOURCE         = 12u,
    PE_OP_CONFIGURE_SURFACE        = 13u,
    PE_OP_WRITE_BUFFER             = 14u,
    PE_OP_WRITE_TEXTURE            = 15u,
    PE_OP_SUBMIT                   = 16u,
    PE_OP_BEGIN_RENDER_PASS        = 17u,
    PE_OP_BEGIN_COMPUTE_PASS       = 18u,
    PE_OP_END_PASS                 = 19u,
    PE_OP_COPY_BUFFER_TO_BUFFER    = 20u,
    PE_OP_COPY_TEXTURE_TO_BUFFER   = 21u,
    PE_OP_COPY_TEXTURE_TO_TEXTURE  = 22u,
    PE_OP_CLEAR_BUFFER             = 23u,
    PE_OP_RESOLVE_QUERY_SET        = 24u,
    PE_OP_SET_PIPELINE             = 25u,
    PE_OP_SET_BIND_GROUP           = 26u,
    PE_OP_SET_VERTEX_BUFFER        = 27u,
    PE_OP_SET_INDEX_BUFFER         = 28u,
    PE_OP_SET_VIEWPORT             = 29u,
    PE_OP_SET_SCISSOR_RECT         = 30u,
    PE_OP_DRAW                     = 31u,
    PE_OP_DRAW_INDEXED             = 32u,
    PE_OP_DRAW_INDIRECT            = 33u,
    PE_OP_DISPATCH_WORKGROUPS      = 34u,
    PE_OP_ERROR_SCOPE              = 35u,
    PE_OP_MAP_ASYNC                = 36u,
};

enum {
    PE_RES_NONE              = 0u,
    PE_RES_BUFFER            = 1u,
    PE_RES_TEXTURE           = 2u,
    PE_RES_TEXTURE_VIEW      = 3u,
    PE_RES_SAMPLER           = 4u,
    PE_RES_SHADER_MODULE     = 5u,
    PE_RES_BIND_GROUP_LAYOUT = 6u,
    PE_RES_PIPELINE_LAYOUT   = 7u,
    PE_RES_BIND_GROUP        = 8u,
    PE_RES_RENDER_PIPELINE   = 9u,
    PE_RES_COMPUTE_PIPELINE  = 10u,
    PE_RES_QUERY_SET         = 11u,
};

typedef struct {
    uint32_t kind;
    void    *handle;
    uint64_t size;
} PeResSlot;

typedef struct {
    bool     used;
    uint32_t req_id;
    uint8_t *data;
    size_t   len;
} PeReadbackEntry;

typedef struct {
    uint32_t   req_id;
    WGPUBuffer buf;
    uint64_t   offset;
    uint64_t   size;
} PePendingReadback;

typedef struct {
    _Atomic uint32_t refs;
    _Atomic bool     lost;
} PeDeviceLost;

static PeDeviceLost *dl_retain(PeDeviceLost *dl) {
    if (dl) atomic_fetch_add_explicit(&dl->refs, 1u, memory_order_relaxed);
    return dl;
}

static void dl_release(PeDeviceLost *dl) {
    if (dl && atomic_fetch_sub_explicit(&dl->refs, 1u, memory_order_acq_rel) == 1u) {
        free(dl);
    }
}

typedef struct {
    _Atomic uint32_t refs;
    _Atomic bool     done;
    WGPUAdapter      adapter;
} PeAdapterWait;

static void adapter_wait_release(PeAdapterWait *w) {
    if (atomic_fetch_sub_explicit(&w->refs, 1u, memory_order_acq_rel) == 1u) {
        if (w->adapter) wgpuAdapterRelease(w->adapter);
        free(w);
    }
}

static void on_adapter_cb(WGPURequestAdapterStatus st, WGPUAdapter a, WGPUStringView msg, void *u1, void *u2) {
    (void)msg; (void)u2;
    PeAdapterWait *w = (PeAdapterWait *)u1;
    if (!w) { if (a) wgpuAdapterRelease(a); return; }
    if (st == WGPURequestAdapterStatus_Success) w->adapter = a;
    else if (a) wgpuAdapterRelease(a);
    atomic_store_explicit(&w->done, true, memory_order_release);
    adapter_wait_release(w);
}

typedef struct {
    _Atomic uint32_t refs;
    _Atomic bool     done;
    WGPUDevice       device;
    PeDeviceLost    *lost;
} PeDeviceWait;

static void device_wait_release(PeDeviceWait *w) {
    if (atomic_fetch_sub_explicit(&w->refs, 1u, memory_order_acq_rel) == 1u) {
        if (w->device) wgpuDeviceRelease(w->device);
        dl_release(w->lost);
        free(w);
    }
}

static void on_device_cb(WGPURequestDeviceStatus st, WGPUDevice d, WGPUStringView msg, void *u1, void *u2) {
    (void)msg; (void)u2;
    PeDeviceWait *w = (PeDeviceWait *)u1;
    if (!w) { if (d) wgpuDeviceRelease(d); return; }
    if (st == WGPURequestDeviceStatus_Success) w->device = d;
    else if (d) wgpuDeviceRelease(d);
    atomic_store_explicit(&w->done, true, memory_order_release);
    device_wait_release(w);
}

typedef struct {
    _Atomic uint32_t   refs;
    _Atomic bool       done;
    WGPUMapAsyncStatus status;
    WGPUBuffer         buf;
    PeDeviceLost      *lost;
} PeMapWait;

static void map_wait_release(PeMapWait *w) {
    if (atomic_fetch_sub_explicit(&w->refs, 1u, memory_order_acq_rel) == 1u) {
        if (w->buf) {
            if (w->status == WGPUMapAsyncStatus_Success) wgpuBufferUnmap(w->buf);
            wgpuBufferRelease(w->buf);
        }
        dl_release(w->lost);
        free(w);
    }
}

static void on_map_cb(WGPUMapAsyncStatus st, WGPUStringView msg, void *u1, void *u2) {
    (void)msg; (void)u2;
    PeMapWait *w = (PeMapWait *)u1;
    if (!w) return;
    w->status = st;
    atomic_store_explicit(&w->done, true, memory_order_release);
    map_wait_release(w);
}

typedef struct {
    WGPUInstance       instance;
    WGPUSurface        surface;
    WGPUAdapter        adapter;
    WGPUDevice         device;
    WGPUQueue          queue;
    WGPUTexture        headless_tex;
    WGPUTextureView    headless_view;
    WGPUBuffer         readback_buf;
    uint64_t           readback_cap;
    uint32_t           headless_w;
    uint32_t           headless_h;
    uint32_t           headless_bpp;
    WGPUTextureFormat  surface_format;
    uint64_t           max_buffer;
    uint32_t           enabled_features;
    bool               headless;
    bool               surface_configured;
    PeDeviceLost      *device_lost;
    pthread_mutex_t    err_mu;
    char               last_err[512];
    PeResSlot         *res_table;
    PeReadbackEntry    readbacks[PE_WGPU_MAX_READBACKS];
    _Atomic uint32_t   broken_off_count;
    bool               broken_off_watch;
    bool               in_use;
} PeWgpuCtx;

static pthread_mutex_t  g_inst_mu            = PTHREAD_MUTEX_INITIALIZER;
static WGPUInstance     g_shared_instance    = NULL;
static uint32_t         g_shared_refs        = 0u;
static PeWgpuCtx        g_ctxs[PE_WGPU_MAX_CTX];
static _Atomic bool     g_broken_off_listen  = false;
static _Atomic uint32_t g_broken_off_total   = 0u;

static void ctx_set_err(PeWgpuCtx *c, const char *data, size_t len);
static PeWgpuCtx *get_ctx(uint64_t id);

static void ctx_note_broken_off(PeWgpuCtx *c, const char *reason) {
    if (c) atomic_fetch_add_explicit(&c->broken_off_count, 1u, memory_order_relaxed);
    atomic_fetch_add_explicit(&g_broken_off_total, 1u, memory_order_relaxed);
    if (c && reason && reason[0] != '\0') {
        ctx_set_err(c, reason, strlen(reason));
    }
}

/* Probe Metal command queue health after GPU submit when `broken_off` listening is enabled
 * (parity with origin/main `31bef08e4` crates/render/src/broken_off.rs). */
static void ctx_probe_metal_broken_off(PeWgpuCtx *c) {
    if (!c || !c->broken_off_watch || !c->queue) return;
#if defined(__APPLE__)
    void *mtl_queue = wgpuQueueGetNativeMetalCommandQueue(c->queue);
    if (!mtl_queue) return;
    id (*send_id)(id, SEL) = (id (*)(id, SEL))objc_msgSend;
    void (*send_void)(id, SEL) = (void (*)(id, SEL))objc_msgSend;
    unsigned long (*send_ul)(id, SEL) = (unsigned long (*)(id, SEL))objc_msgSend;
    const char *(*send_cstr)(id, SEL) = (const char *(*)(id, SEL))objc_msgSend;

    id pool = send_id(send_id((id)objc_getClass("NSAutoreleasePool"), sel_registerName("alloc")), sel_registerName("init"));
    id cmd_buf = send_id((id)mtl_queue, sel_registerName("commandBuffer"));
    if (cmd_buf) {
        send_void(cmd_buf, sel_registerName("commit"));
        send_void(cmd_buf, sel_registerName("waitUntilCompleted"));
        /* MTLCommandBufferStatusError == 5 */
        unsigned long st = send_ul(cmd_buf, sel_registerName("status"));
        if (st == 5ul) {
            id err = send_id(cmd_buf, sel_registerName("error"));
            const char *desc = "Metal command buffer aborted by macOS";
            if (err) {
                id ns_desc = send_id(err, sel_registerName("localizedDescription"));
                if (ns_desc) {
                    const char *utf8 = send_cstr(ns_desc, sel_registerName("UTF8String"));
                    if (utf8) desc = utf8;
                }
            }
            ctx_note_broken_off(c, desc);
        }
    }
    if (pool) send_void(pool, sel_registerName("drain"));
#endif
}

void pe_wgpu_broken_off_listen(void) {
    atomic_store_explicit(&g_broken_off_listen, true, memory_order_release);
}

uint32_t pe_wgpu_broken_off_is_listening(void) {
    if (atomic_load_explicit(&g_broken_off_listen, memory_order_acquire)) return 1u;
    const char *env = getenv("PSYCHOENGINE_HEAR_LOSSES");
    return (env && env[0] != '\0') ? 1u : 0u;
}

uint32_t pe_wgpu_broken_off_total(void) {
    return atomic_load_explicit(&g_broken_off_total, memory_order_acquire);
}

uint32_t pe_wgpu_broken_off_context_count(uint64_t ctx_id) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c) return 0u;
    return atomic_load_explicit(&c->broken_off_count, memory_order_acquire);
}

void pe_wgpu_broken_off_inject_for_test(uint64_t ctx_id, uint32_t count) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    for (uint32_t i = 0u; i < count; i++) {
        ctx_note_broken_off(c, "injected Metal broken_off loss for verification");
    }
}

static void ctx_set_err(PeWgpuCtx *c, const char *data, size_t len) {
    if (!c || !data || len == 0u) return;
    pthread_mutex_lock(&c->err_mu);
    size_t n = len < sizeof(c->last_err) - 1u ? len : sizeof(c->last_err) - 1u;
    memcpy(c->last_err, data, n);
    c->last_err[n] = '\0';
    pthread_mutex_unlock(&c->err_mu);
}

static void on_device_lost_cb(WGPUDevice const *d, WGPUDeviceLostReason r, WGPUStringView msg, void *u1, void *u2) {
    (void)d; (void)r; (void)msg; (void)u2;
    PeDeviceLost *dl = (PeDeviceLost *)u1;
    if (dl) atomic_store_explicit(&dl->lost, true, memory_order_release);
}

static void on_uncaptured_err_cb(WGPUDevice const *d, WGPUErrorType type, WGPUStringView msg, void *u1, void *u2) {
    (void)d; (void)type; (void)u2;
    PeWgpuCtx *c = (PeWgpuCtx *)u1;
    if (!c) return;
    if (msg.data && pe_wgpu_msg_is_device_lost((const uint8_t *)msg.data, msg.length)) {
        if (c->device_lost) atomic_store_explicit(&c->device_lost->lost, true, memory_order_release);
    }
    ctx_set_err(c, msg.data, msg.length);
}

static void on_scope_cb(WGPUPopErrorScopeStatus st, WGPUErrorType type, WGPUStringView msg, void *u1, void *u2) {
    if (st != WGPUPopErrorScopeStatus_Success || type != WGPUErrorType_NoError) {
        if (u1) *(bool *)u1 = true;
        PeWgpuCtx *c = (PeWgpuCtx *)u2;
        if (c && msg.data && msg.length > 0u) {
            ctx_set_err(c, msg.data, msg.length);
            if (pe_wgpu_msg_is_device_lost((const uint8_t *)msg.data, msg.length)) {
                if (c->device_lost) atomic_store_explicit(&c->device_lost->lost, true, memory_order_release);
            }
        }
    }
}

static bool ctx_is_lost(const PeWgpuCtx *c) {
    return !c || !c->device_lost || atomic_load_explicit(&c->device_lost->lost, memory_order_acquire);
}

static void ctx_push_scopes(PeWgpuCtx *c) {
    wgpuDevicePushErrorScope(c->device, WGPUErrorFilter_Validation);
    wgpuDevicePushErrorScope(c->device, WGPUErrorFilter_OutOfMemory);
}

static void ctx_pop_scopes(PeWgpuCtx *c, bool *failed) {
    WGPUPopErrorScopeCallbackInfo pop = WGPU_POP_ERROR_SCOPE_CALLBACK_INFO_INIT;
    pop.mode      = WGPUCallbackMode_AllowSpontaneous;
    pop.callback  = on_scope_cb;
    pop.userdata1 = failed;
    pop.userdata2 = c;
    wgpuDevicePopErrorScope(c->device, pop);
    wgpuDevicePopErrorScope(c->device, pop);
    wgpuInstanceProcessEvents(c->instance);
    if (ctx_is_lost(c)) *failed = true;
}

static void release_res_slot(PeResSlot *slot) {
    if (!slot || !slot->handle) {
        if (slot) { slot->kind = PE_RES_NONE; slot->size = 0u; }
        return;
    }
    switch (slot->kind) {
        case PE_RES_BUFFER:
            wgpuBufferDestroy((WGPUBuffer)slot->handle);
            wgpuBufferRelease((WGPUBuffer)slot->handle);
            break;
        case PE_RES_TEXTURE:
            wgpuTextureDestroy((WGPUTexture)slot->handle);
            wgpuTextureRelease((WGPUTexture)slot->handle);
            break;
        case PE_RES_TEXTURE_VIEW:
            wgpuTextureViewRelease((WGPUTextureView)slot->handle);
            break;
        case PE_RES_SAMPLER:
            wgpuSamplerRelease((WGPUSampler)slot->handle);
            break;
        case PE_RES_SHADER_MODULE:
            wgpuShaderModuleRelease((WGPUShaderModule)slot->handle);
            break;
        case PE_RES_BIND_GROUP_LAYOUT:
            wgpuBindGroupLayoutRelease((WGPUBindGroupLayout)slot->handle);
            break;
        case PE_RES_PIPELINE_LAYOUT:
            wgpuPipelineLayoutRelease((WGPUPipelineLayout)slot->handle);
            break;
        case PE_RES_BIND_GROUP:
            wgpuBindGroupRelease((WGPUBindGroup)slot->handle);
            break;
        case PE_RES_RENDER_PIPELINE:
            wgpuRenderPipelineRelease((WGPURenderPipeline)slot->handle);
            break;
        case PE_RES_COMPUTE_PIPELINE:
            wgpuComputePipelineRelease((WGPUComputePipeline)slot->handle);
            break;
        case PE_RES_QUERY_SET:
            wgpuQuerySetDestroy((WGPUQuerySet)slot->handle);
            wgpuQuerySetRelease((WGPUQuerySet)slot->handle);
            break;
        default:
            break;
    }
    slot->kind   = PE_RES_NONE;
    slot->handle = NULL;
    slot->size   = 0u;
}

static void ctx_store_res(PeWgpuCtx *c, uint32_t id, uint32_t kind, void *handle, uint64_t size) {
    if (!c || !c->res_table || id == 0u || id >= PE_WGPU_MAX_RESOURCES) return;
    if (c->res_table[id].handle) release_res_slot(&c->res_table[id]);
    c->res_table[id].kind   = kind;
    c->res_table[id].handle = handle;
    c->res_table[id].size   = size;
}

static void *ctx_get_res(PeWgpuCtx *c, uint32_t id, uint32_t expect_kind) {
    if (!c || !c->res_table || id == 0u || id >= PE_WGPU_MAX_RESOURCES) return NULL;
    PeResSlot *s = &c->res_table[id];
    if (expect_kind != PE_RES_NONE && s->kind != expect_kind) return NULL;
    return s->handle;
}

static void ctx_clear_readbacks(PeWgpuCtx *c) {
    if (!c) return;
    for (uint32_t i = 0u; i < PE_WGPU_MAX_READBACKS; i++) {
        free(c->readbacks[i].data);
        c->readbacks[i].data   = NULL;
        c->readbacks[i].len    = 0u;
        c->readbacks[i].req_id = 0u;
        c->readbacks[i].used   = false;
    }
}

static void ctx_store_readback(PeWgpuCtx *c, uint32_t req_id, const uint8_t *bytes, size_t len) {
    if (!c || !bytes || len == 0u) return;
    uint32_t slot = PE_WGPU_MAX_READBACKS;
    for (uint32_t i = 0u; i < PE_WGPU_MAX_READBACKS; i++) {
        if (c->readbacks[i].used && c->readbacks[i].req_id == req_id) { slot = i; break; }
    }
    if (slot == PE_WGPU_MAX_READBACKS) {
        for (uint32_t i = 0u; i < PE_WGPU_MAX_READBACKS; i++) {
            if (!c->readbacks[i].used) { slot = i; break; }
        }
    }
    if (slot == PE_WGPU_MAX_READBACKS) slot = 0u;
    free(c->readbacks[slot].data);
    uint8_t *copy = (uint8_t *)malloc(len);
    if (!copy) { c->readbacks[slot].used = false; c->readbacks[slot].data = NULL; c->readbacks[slot].len = 0u; return; }
    memcpy(copy, bytes, len);
    c->readbacks[slot].used   = true;
    c->readbacks[slot].req_id = req_id;
    c->readbacks[slot].data   = copy;
    c->readbacks[slot].len    = len;
}

static WGPUInstance acquire_shared_instance(uint32_t backends, uint32_t flags, uint32_t dx12_compiler, const uint8_t *dxc_path, size_t dxc_path_len) {
    pthread_mutex_lock(&g_inst_mu);
    if (!g_shared_instance) {
        WGPUInstanceExtras extras = { 0 };
        extras.chain.sType = (WGPUSType)WGPUSType_InstanceExtras;
        if (backends & PE_WGPU_BACKEND_VULKAN) extras.backends |= WGPUInstanceBackend_Vulkan;
        if (backends & PE_WGPU_BACKEND_METAL)  extras.backends |= WGPUInstanceBackend_Metal;
        if (backends & PE_WGPU_BACKEND_DX12)   extras.backends |= WGPUInstanceBackend_DX12;
        if (flags & PE_WGPU_FLAG_VALIDATION)   extras.flags    |= WGPUInstanceFlag_Validation;
        if (flags & PE_WGPU_FLAG_DEBUG)        extras.flags    |= WGPUInstanceFlag_Debug;
        extras.dx12ShaderCompiler = (dx12_compiler == PE_WGPU_DX12_DXC) ? WGPUDx12Compiler_Dxc : WGPUDx12Compiler_Fxc;
        if (dxc_path && dxc_path_len > 0u) {
            extras.dxcPath.data   = (const char *)dxc_path;
            extras.dxcPath.length = dxc_path_len;
        }
        WGPUInstanceDescriptor desc = WGPU_INSTANCE_DESCRIPTOR_INIT;
        desc.nextInChain = &extras.chain;
        g_shared_instance = wgpuCreateInstance(&desc);
    }
    WGPUInstance inst = g_shared_instance;
    if (inst) g_shared_refs++;
    pthread_mutex_unlock(&g_inst_mu);
    return inst;
}

static void release_shared_instance(void) {
    pthread_mutex_lock(&g_inst_mu);
    if (g_shared_refs > 0u && --g_shared_refs == 0u) {
        if (g_shared_instance) {
            wgpuInstanceRelease(g_shared_instance);
            g_shared_instance = NULL;
        }
    }
    pthread_mutex_unlock(&g_inst_mu);
}

static PeWgpuCtx *get_ctx(uint64_t id) {
    if (id == 0u || id > PE_WGPU_MAX_CTX) return NULL;
    PeWgpuCtx *c = &g_ctxs[id - 1u];
    return c->in_use ? c : NULL;
}

static WGPUTextureFormat map_wire_format(uint32_t code, WGPUTextureFormat swap_fmt) {
    switch (code) {
        case 0u:  return swap_fmt != WGPUTextureFormat_Undefined ? swap_fmt : WGPUTextureFormat_BGRA8Unorm;
        case 1u:  return WGPUTextureFormat_R8Unorm;
        case 2u:  return WGPUTextureFormat_RG8Uint;
        case 3u:  return WGPUTextureFormat_R16Float;
        case 4u:  return WGPUTextureFormat_RGBA8Unorm;
        case 5u:  return WGPUTextureFormat_RGBA8UnormSrgb;
        case 6u:  return WGPUTextureFormat_BGRA8Unorm;
        case 7u:  return WGPUTextureFormat_BGRA8UnormSrgb;
        case 8u:  return WGPUTextureFormat_RGBA16Float;
        case 9u:  return WGPUTextureFormat_RGBA32Float;
        case 10u: return WGPUTextureFormat_Depth32Float;
        default:  return WGPUTextureFormat_RGBA8Unorm;
    }
}

static WGPUCompareFunction map_compare_op(uint32_t code) {
    switch (code) {
        case 0u: return WGPUCompareFunction_Never;
        case 1u: return WGPUCompareFunction_Less;
        case 2u: return WGPUCompareFunction_Equal;
        case 3u: return WGPUCompareFunction_LessEqual;
        case 4u: return WGPUCompareFunction_Greater;
        case 5u: return WGPUCompareFunction_NotEqual;
        case 6u: return WGPUCompareFunction_GreaterEqual;
        case 7u: return WGPUCompareFunction_Always;
        default: return WGPUCompareFunction_GreaterEqual;
    }
}

static WGPUAddressMode map_address_mode(uint32_t code) {
    switch (code) {
        case 1u: return WGPUAddressMode_Repeat;
        case 2u: return WGPUAddressMode_MirrorRepeat;
        default: return WGPUAddressMode_ClampToEdge;
    }
}

static WGPUFilterMode map_filter_mode(uint32_t code) {
    return (code == 0u) ? WGPUFilterMode_Nearest : WGPUFilterMode_Linear;
}

static WGPUCullMode map_cull_mode(uint32_t code) {
    switch (code) {
        case 1u: return WGPUCullMode_Front;
        case 2u: return WGPUCullMode_Back;
        default: return WGPUCullMode_None;
    }
}

static WGPUTextureViewDimension map_view_dim(uint32_t code) {
    switch (code) {
        case 1u: return WGPUTextureViewDimension_2DArray;
        case 2u: return WGPUTextureViewDimension_Cube;
        case 3u: return WGPUTextureViewDimension_3D;
        default: return WGPUTextureViewDimension_2D;
    }
}

static WGPUStringView payload_str(const uint8_t *payload, size_t payload_bytes, uint32_t off, uint32_t len) {
    WGPUStringView sv = WGPU_STRING_VIEW_INIT;
    if (payload && len > 0u && (size_t)off <= payload_bytes && (size_t)len <= payload_bytes - (size_t)off) {
        sv.data   = (const char *)(payload + off);
        sv.length = (size_t)len;
    }
    return sv;
}

static float u32_bits_to_f32(uint32_t bits) {
    float f = 0.0f;
    memcpy(&f, &bits, sizeof(f));
    return f;
}

uint64_t pe_wgpu_context_create(
    uint32_t backends, uint32_t flags, uint32_t dx12_compiler,
    const uint8_t *dxc_path, size_t dxc_path_len,
    uint32_t surface_kind, uint64_t surface_handle_a, uint64_t surface_handle_b,
    uint32_t force_software, uint32_t wanted_features, uint32_t memory_hint
) {
    (void)memory_hint;
    uint32_t idx = PE_WGPU_MAX_CTX;
    for (uint32_t i = 0u; i < PE_WGPU_MAX_CTX; i++) {
        if (!g_ctxs[i].in_use) { idx = i; break; }
    }
    if (idx == PE_WGPU_MAX_CTX) return 0u;

    PeWgpuCtx *c = &g_ctxs[idx];
    memset(c, 0, sizeof(*c));
    pthread_mutex_init(&c->err_mu, NULL);
    c->in_use           = true;
    c->headless         = (surface_kind == 0u);
    c->surface_format   = WGPUTextureFormat_BGRA8Unorm;
    c->broken_off_watch = (pe_wgpu_broken_off_is_listening() != 0u);
    atomic_init(&c->broken_off_count, 0u);
    c->res_table        = (PeResSlot *)calloc(PE_WGPU_MAX_RESOURCES, sizeof(PeResSlot));
    if (!c->res_table) { pe_wgpu_context_destroy((uint64_t)idx + 1u); return 0u; }

    c->instance = acquire_shared_instance(backends, flags, dx12_compiler, dxc_path, dxc_path_len);
    if (!c->instance) { pe_wgpu_context_destroy((uint64_t)idx + 1u); return 0u; }

    /* Pattern #4: Pre-check adapter count before wgpuInstanceCreateSurface so wgpu-native never aborts. */
    WGPUInstanceEnumerateAdapterOptions eopts = { 0 };
    if (backends & PE_WGPU_BACKEND_VULKAN) eopts.backends |= WGPUInstanceBackend_Vulkan;
    if (backends & PE_WGPU_BACKEND_METAL)  eopts.backends |= WGPUInstanceBackend_Metal;
    if (backends & PE_WGPU_BACKEND_DX12)   eopts.backends |= WGPUInstanceBackend_DX12;
    if (wgpuInstanceEnumerateAdapters(c->instance, &eopts, NULL) == 0u) {
        pe_wgpu_context_destroy((uint64_t)idx + 1u);
        return 0u;
    }

    if (!c->headless) {
        WGPUSurfaceDescriptor sd = WGPU_SURFACE_DESCRIPTOR_INIT;
#if defined(__APPLE__)
        WGPUSurfaceSourceMetalLayer ml = WGPU_SURFACE_SOURCE_METAL_LAYER_INIT;
        ml.layer = (void *)(uintptr_t)surface_handle_a;
        sd.nextInChain = &ml.chain;
        (void)surface_handle_b;
#elif defined(_WIN32)
        WGPUSurfaceSourceWindowsHWND wh = WGPU_SURFACE_SOURCE_WINDOWS_HWND_INIT;
        wh.hwnd      = (void *)(uintptr_t)surface_handle_a;
        wh.hinstance = (void *)(uintptr_t)surface_handle_b;
        sd.nextInChain = &wh.chain;
#else
        WGPUSurfaceSourceWaylandSurface wl = WGPU_SURFACE_SOURCE_WAYLAND_SURFACE_INIT;
        WGPUSurfaceSourceXlibWindow     xl = WGPU_SURFACE_SOURCE_XLIB_WINDOW_INIT;
        if (surface_kind == 3u) {
            wl.surface = (void *)(uintptr_t)surface_handle_a;
            wl.display = (void *)(uintptr_t)surface_handle_b;
            sd.nextInChain = &wl.chain;
        } else {
            xl.window  = (uint64_t)surface_handle_a;
            xl.display = (void *)(uintptr_t)surface_handle_b;
            sd.nextInChain = &xl.chain;
        }
#endif
        c->surface = wgpuInstanceCreateSurface(c->instance, &sd);
        if (!c->surface) { pe_wgpu_context_destroy((uint64_t)idx + 1u); return 0u; }
    }

    /* Pattern #2: 2-owner refcounted AdapterWait. */
    WGPURequestAdapterOptions aopts = WGPU_REQUEST_ADAPTER_OPTIONS_INIT;
    aopts.compatibleSurface    = c->surface;
    aopts.forceFallbackAdapter = force_software != 0u;
    aopts.powerPreference      = force_software ? WGPUPowerPreference_LowPower : WGPUPowerPreference_HighPerformance;
    PeAdapterWait *aw = (PeAdapterWait *)calloc(1, sizeof(*aw));
    if (!aw) { pe_wgpu_context_destroy((uint64_t)idx + 1u); return 0u; }
    atomic_init(&aw->refs, 2u);
    atomic_init(&aw->done, false);
    WGPURequestAdapterCallbackInfo aci = WGPU_REQUEST_ADAPTER_CALLBACK_INFO_INIT;
    aci.mode      = WGPUCallbackMode_AllowSpontaneous;
    aci.callback  = on_adapter_cb;
    aci.userdata1 = aw;
    wgpuInstanceRequestAdapter(c->instance, &aopts, aci);
    for (int i = 0; i < 1000 && !atomic_load_explicit(&aw->done, memory_order_acquire); i++) {
        wgpuInstanceProcessEvents(c->instance);
        if (i >= 16) { struct timespec ts = { 0, 1000000L }; nanosleep(&ts, NULL); }
    }
    if (atomic_load_explicit(&aw->done, memory_order_acquire)) {
        c->adapter = aw->adapter;
        aw->adapter = NULL;
    }
    adapter_wait_release(aw);
    if (!c->adapter) { pe_wgpu_context_destroy((uint64_t)idx + 1u); return 0u; }

    /* Pattern #1 + #2: Refcounted DeviceLost + 2-owner DeviceWait. */
    c->device_lost = (PeDeviceLost *)calloc(1, sizeof(*c->device_lost));
    PeDeviceWait *dw = (PeDeviceWait *)calloc(1, sizeof(*dw));
    if (!c->device_lost || !dw) {
        free(dw);
        pe_wgpu_context_destroy((uint64_t)idx + 1u);
        return 0u;
    }
    atomic_init(&c->device_lost->refs, 1u);
    atomic_init(&c->device_lost->lost, false);
    atomic_init(&dw->refs, 2u);
    atomic_init(&dw->done, false);
    dw->lost = dl_retain(c->device_lost);

    WGPUFeatureName req_feats[6];
    size_t req_count = 0u;
    uint32_t enabled = 0u;
    if ((wanted_features & PE_WGPU_FEAT_TIMESTAMP_QUERY) && wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_TimestampQuery)) {
        req_feats[req_count++] = WGPUFeatureName_TimestampQuery;
        enabled |= PE_WGPU_FEAT_TIMESTAMP_QUERY;
    }
    if ((wanted_features & PE_WGPU_FEAT_SHADER_F16) && wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_ShaderF16)) {
        req_feats[req_count++] = WGPUFeatureName_ShaderF16;
        enabled |= PE_WGPU_FEAT_SHADER_F16;
    }
    if ((wanted_features & PE_WGPU_FEAT_BC) && wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_TextureCompressionBC)) {
        req_feats[req_count++] = WGPUFeatureName_TextureCompressionBC;
        enabled |= PE_WGPU_FEAT_BC;
    }
    if ((wanted_features & PE_WGPU_FEAT_ASTC) && wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_TextureCompressionASTC)) {
        req_feats[req_count++] = WGPUFeatureName_TextureCompressionASTC;
        enabled |= PE_WGPU_FEAT_ASTC;
    }
    if ((wanted_features & PE_WGPU_FEAT_ETC2) && wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_TextureCompressionETC2)) {
        req_feats[req_count++] = WGPUFeatureName_TextureCompressionETC2;
        enabled |= PE_WGPU_FEAT_ETC2;
    }
    c->enabled_features = enabled;

    WGPULimits alim = WGPU_LIMITS_INIT;
    wgpuAdapterGetLimits(c->adapter, &alim);
    WGPUDeviceDescriptor ddesc = WGPU_DEVICE_DESCRIPTOR_INIT;
    ddesc.requiredFeatureCount = req_count;
    ddesc.requiredFeatures     = req_count ? req_feats : NULL;
    ddesc.requiredLimits       = &alim;
    ddesc.deviceLostCallbackInfo.mode      = WGPUCallbackMode_AllowSpontaneous;
    ddesc.deviceLostCallbackInfo.callback  = on_device_lost_cb;
    ddesc.deviceLostCallbackInfo.userdata1 = c->device_lost;
    ddesc.uncapturedErrorCallbackInfo.callback  = on_uncaptured_err_cb;
    ddesc.uncapturedErrorCallbackInfo.userdata1 = c;
    WGPURequestDeviceCallbackInfo dci = WGPU_REQUEST_DEVICE_CALLBACK_INFO_INIT;
    dci.mode      = WGPUCallbackMode_AllowSpontaneous;
    dci.callback  = on_device_cb;
    dci.userdata1 = dw;
    wgpuAdapterRequestDevice(c->adapter, &ddesc, dci);
    for (int i = 0; i < 1000 && !atomic_load_explicit(&dw->done, memory_order_acquire); i++) {
        wgpuInstanceProcessEvents(c->instance);
        if (i >= 16) { struct timespec ts = { 0, 1000000L }; nanosleep(&ts, NULL); }
    }
    if (atomic_load_explicit(&dw->done, memory_order_acquire)) {
        c->device = dw->device;
        dw->device = NULL;
    }
    device_wait_release(dw);
    if (!c->device) { pe_wgpu_context_destroy((uint64_t)idx + 1u); return 0u; }

    c->queue = wgpuDeviceGetQueue(c->device);
    WGPULimits dlim = WGPU_LIMITS_INIT;
    if (wgpuDeviceGetLimits(c->device, &dlim) == WGPUStatus_Success) {
        c->max_buffer = dlim.maxBufferSize;
    }
    return (uint64_t)idx + 1u;
}

void pe_wgpu_clear_resources(uint64_t ctx_id) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c) return;
    if (c->device && !ctx_is_lost(c)) wgpuDevicePoll(c->device, true, NULL);
    if (c->res_table) {
        for (uint32_t i = 0u; i < PE_WGPU_MAX_RESOURCES; i++) {
            if (c->res_table[i].handle) release_res_slot(&c->res_table[i]);
        }
    }
    ctx_clear_readbacks(c);
}

void pe_wgpu_context_destroy(uint64_t ctx_id) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c) return;
    if (c->device && !ctx_is_lost(c)) wgpuDevicePoll(c->device, true, NULL);
    if (c->res_table) {
        for (uint32_t i = 0u; i < PE_WGPU_MAX_RESOURCES; i++) {
            if (c->res_table[i].handle) release_res_slot(&c->res_table[i]);
        }
        free(c->res_table);
        c->res_table = NULL;
    }
    ctx_clear_readbacks(c);
    if (c->surface && c->surface_configured) wgpuSurfaceUnconfigure(c->surface);
    if (c->readback_buf) wgpuBufferRelease(c->readback_buf);
    if (c->headless_view) wgpuTextureViewRelease(c->headless_view);
    if (c->headless_tex) wgpuTextureRelease(c->headless_tex);
    if (c->queue) wgpuQueueRelease(c->queue);
    if (c->device) wgpuDeviceRelease(c->device);
    if (c->adapter) wgpuAdapterRelease(c->adapter);
    if (c->surface) wgpuSurfaceRelease(c->surface);
    dl_release(c->device_lost);
    if (c->instance) release_shared_instance();
    pthread_mutex_destroy(&c->err_mu);
    memset(c, 0, sizeof(*c));
}

int32_t pe_wgpu_context_adapter_info(uint64_t ctx_id, PeWgpuAdapterInfo *out) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || !c->adapter || !out) return -1;
    memset(out, 0, sizeof(*out));
    WGPUAdapterInfo info = WGPU_ADAPTER_INFO_INIT;
    if (wgpuAdapterGetInfo(c->adapter, &info) != WGPUStatus_Success) return -2;
    out->vendor_id = info.vendorID;
    out->device_id = info.deviceID;
    if (info.backendType == WGPUBackendType_Vulkan) out->backend = PE_WGPU_BACKEND_VULKAN;
    else if (info.backendType == WGPUBackendType_Metal) out->backend = PE_WGPU_BACKEND_METAL;
    else if (info.backendType == WGPUBackendType_D3D12) out->backend = PE_WGPU_BACKEND_DX12;
    if (info.adapterType == WGPUAdapterType_DiscreteGPU) out->card_kind = PE_WGPU_CARD_DISCRETE;
    else if (info.adapterType == WGPUAdapterType_IntegratedGPU)
        out->card_kind = (out->backend == PE_WGPU_BACKEND_METAL) ? PE_WGPU_CARD_UNIFIED : PE_WGPU_CARD_INTEGRATED;
    else if (info.adapterType == WGPUAdapterType_CPU) out->card_kind = PE_WGPU_CARD_SOFTWARE;
    uint32_t feats = 0u;
    if (wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_TimestampQuery))         feats |= PE_WGPU_FEAT_TIMESTAMP_QUERY;
    if (wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_ShaderF16))              feats |= PE_WGPU_FEAT_SHADER_F16;
    if (wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_TextureCompressionBC))   feats |= PE_WGPU_FEAT_BC;
    if (wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_TextureCompressionASTC)) feats |= PE_WGPU_FEAT_ASTC;
    if (wgpuAdapterHasFeature(c->adapter, WGPUFeatureName_TextureCompressionETC2)) feats |= PE_WGPU_FEAT_ETC2;
    out->features = feats;
    if (info.device.data && info.device.length > 0u) {
        size_t n = info.device.length < sizeof(out->name) ? info.device.length : sizeof(out->name);
        memcpy(out->name, info.device.data, n);
        out->name_len = (uint32_t)n;
    }
    wgpuAdapterInfoFreeMembers(info);
    return 0;
}

int32_t pe_wgpu_context_limits(uint64_t ctx_id, PeWgpuLimits *out) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || !c->device || !out) return -1;
    WGPULimits lim = WGPU_LIMITS_INIT;
    if (wgpuDeviceGetLimits(c->device, &lim) != WGPUStatus_Success) return -2;
    out->max_buffer_size                 = lim.maxBufferSize;
    out->max_storage_buffer_binding_size = lim.maxStorageBufferBindingSize;
    out->max_uniform_buffer_binding_size = lim.maxUniformBufferBindingSize;
    out->max_texture_dimension_2d        = lim.maxTextureDimension2D;
    out->max_storage_buffers_per_stage   = lim.maxStorageBuffersPerShaderStage;
    out->max_sampled_textures_per_stage  = lim.maxSampledTexturesPerShaderStage;
    out->max_compute_workgroups_per_dim  = lim.maxComputeWorkgroupsPerDimension;
    out->max_tlas_instance_count         = 0u;
    out->_pad                            = 0u;
    return 0;
}

int32_t pe_wgpu_context_card_memory(uint64_t ctx_id, PeWgpuCardMemory *out) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || !c->adapter || !out) return -1;
    memset(out, 0, sizeof(*out));
#if defined(PE_WGPU_HAS_EXT_LIB)
    return pe_wgpu_ext_adapter_memory_info(c->adapter, out);
#else
    return -3; /* Caller falls back to OS probe (e.g. Metal pkg/objc VRAM probe on macOS) */
#endif
}

uint32_t pe_wgpu_context_is_device_lost(uint64_t ctx_id) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    return ctx_is_lost(c) ? 1u : 0u;
}

uint64_t pe_wgpu_context_last_error(uint64_t ctx_id, uint8_t *out, size_t out_cap) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c) return 0u;
    pthread_mutex_lock(&c->err_mu);
    size_t len = strlen(c->last_err);
    if (out && out_cap > 0u && len > 0u) {
        size_t n = len < out_cap ? len : out_cap;
        memcpy(out, c->last_err, n);
    }
    pthread_mutex_unlock(&c->err_mu);
    return (uint64_t)len;
}

int32_t pe_wgpu_context_configure_surface(uint64_t ctx_id, const PeWgpuSurfaceConfig *cfg) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || !cfg || ctx_is_lost(c)) return -1;
    WGPUTextureFormat fmt = (cfg->format <= 10u)
        ? map_wire_format(cfg->format, c->surface_format)
        : (WGPUTextureFormat)cfg->format;
    if (c->headless) {
        if (c->headless_view) { wgpuTextureViewRelease(c->headless_view); c->headless_view = NULL; }
        if (c->headless_tex) { wgpuTextureRelease(c->headless_tex); c->headless_tex = NULL; }
        WGPUTextureDescriptor td = WGPU_TEXTURE_DESCRIPTOR_INIT;
        td.usage  = WGPUTextureUsage_RenderAttachment | WGPUTextureUsage_CopySrc | WGPUTextureUsage_TextureBinding;
        td.size   = (WGPUExtent3D){ cfg->width, cfg->height, 1u };
        td.format = fmt;
        bool failed = false;
        ctx_push_scopes(c);
        c->headless_tex = wgpuDeviceCreateTexture(c->device, &td);
        if (c->headless_tex) {
            c->headless_view = wgpuTextureCreateView(c->headless_tex, NULL);
        }
        ctx_pop_scopes(c, &failed);
        if (failed || !c->headless_tex || !c->headless_view) return -2;
        c->headless_w     = cfg->width;
        c->headless_h     = cfg->height;
        c->headless_bpp   = (fmt == WGPUTextureFormat_RGBA16Float) ? 8u : 4u;
        c->surface_format = fmt;
        return 0;
    }
    WGPUSurfaceConfiguration sc = WGPU_SURFACE_CONFIGURATION_INIT;
    sc.device      = c->device;
    sc.format      = fmt;
    sc.usage       = cfg->usage ? (WGPUTextureUsage)cfg->usage : WGPUTextureUsage_RenderAttachment;
    sc.width       = cfg->width;
    sc.height      = cfg->height;
    sc.presentMode = (cfg->present_mode == 1u) ? WGPUPresentMode_Immediate
                   : (cfg->present_mode == 2u) ? WGPUPresentMode_Mailbox : WGPUPresentMode_Fifo;
    sc.alphaMode   = (cfg->alpha_mode == 1u) ? WGPUCompositeAlphaMode_Opaque
                   : (cfg->alpha_mode == 2u) ? WGPUCompositeAlphaMode_Premultiplied : WGPUCompositeAlphaMode_Auto;
#if defined(PE_WGPU_HAS_EXT_LIB)
    PeWgpuSurfaceConfigExtras ext = { .color_space = cfg->color_space, .memory_hint = PE_WGPU_MEMORY_HINT_MEMORY_USAGE, .max_latency = cfg->max_latency };
    if (pe_wgpu_ext_surface_configure_hdr(c->surface, &sc, &ext) != 0) return -2;
#else
    WGPUSurfaceConfigurationExtras sext = { 0 };
    if (cfg->max_latency > 0u) {
        sext.chain.sType = (WGPUSType)WGPUSType_SurfaceConfigurationExtras;
        sext.desiredMaximumFrameLatency = cfg->max_latency;
        sc.nextInChain = &sext.chain;
    }
    wgpuSurfaceConfigure(c->surface, &sc);
#endif
    c->surface_format     = fmt;
    c->surface_configured = true;
    return 0;
}

int32_t pe_wgpu_context_poll_timeout(uint64_t ctx_id, uint64_t submission_idx, uint32_t timeout_ms) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || ctx_is_lost(c)) return PE_WGPU_POLL_LOST;
#if defined(PE_WGPU_HAS_EXT_LIB)
    return pe_wgpu_ext_device_poll_timeout(c->device, submission_idx, timeout_ms);
#else
    WGPUSubmissionIndex si = (WGPUSubmissionIndex)submission_idx;
    const WGPUSubmissionIndex *ptr = submission_idx ? &si : NULL;
    if (timeout_ms == 0u) {
        return wgpuDevicePoll(c->device, false, ptr) ? PE_WGPU_POLL_READY : PE_WGPU_POLL_TIMEOUT;
    }
    for (uint32_t elapsed = 0u; elapsed < timeout_ms; elapsed += 2u) {
        if (ctx_is_lost(c)) return PE_WGPU_POLL_LOST;
        if (wgpuDevicePoll(c->device, false, ptr)) return PE_WGPU_POLL_READY;
        struct timespec ts = { 0, 2000000L };
        nanosleep(&ts, NULL);
    }
    return PE_WGPU_POLL_TIMEOUT;
#endif
}

int32_t pe_wgpu_context_dx12_removed_reason(uint64_t ctx_id, uint32_t *out_hresult) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || !out_hresult) return -1;
#if defined(PE_WGPU_HAS_EXT_LIB)
    return pe_wgpu_ext_dx12_removed_reason(c->device, out_hresult);
#else
    *out_hresult = 0u;
    return -3;
#endif
}

int32_t pe_wgpu_context_dx12_remove_device(uint64_t ctx_id) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c) return -1;
#if defined(PE_WGPU_HAS_EXT_LIB)
    return pe_wgpu_ext_dx12_remove_device(c->device);
#else
    return -3;
#endif
}

/* Pattern #5: Error-scoped encoder creation prevents passing an invalid encoder to Finish. */
uint64_t pe_wgpu_create_encoder_checked(uint64_t ctx_id) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || !c->device || ctx_is_lost(c)) return 0u;
    bool failed = false;
    ctx_push_scopes(c);
    WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(c->device, NULL);
    ctx_pop_scopes(c, &failed);
    if (!failed && enc && !ctx_is_lost(c)) return (uint64_t)(uintptr_t)enc;
    if (enc) wgpuCommandEncoderRelease(enc);
    if (c->device_lost) atomic_store_explicit(&c->device_lost->lost, true, memory_order_release);
    return 0u;
}

void pe_wgpu_release_encoder(uint64_t enc_raw) {
    if (enc_raw) wgpuCommandEncoderRelease((WGPUCommandEncoder)(uintptr_t)enc_raw);
}

/* Pattern #6: mappedAtCreation staging buffer under error scopes (prevents OOM device loss). */
int32_t pe_wgpu_upload_staged(uint64_t ctx_id, uint64_t enc_raw, uint64_t dst_buf_raw, uint64_t dst_offset, const uint8_t *data, size_t len) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || !enc_raw || !dst_buf_raw || !data || len == 0u || ctx_is_lost(c)) return -1;
    WGPUBufferDescriptor bd = WGPU_BUFFER_DESCRIPTOR_INIT;
    bd.usage            = WGPUBufferUsage_MapWrite | WGPUBufferUsage_CopySrc;
    bd.size             = (uint64_t)((len + 3u) & ~3u);
    bd.mappedAtCreation = true;
    bool failed = false;
    ctx_push_scopes(c);
    WGPUBuffer staging = wgpuDeviceCreateBuffer(c->device, &bd);
    ctx_pop_scopes(c, &failed);
    if (failed || !staging) { if (staging) wgpuBufferRelease(staging); return -2; }
    void *mapped = wgpuBufferGetMappedRange(staging, 0u, (size_t)bd.size);
    if (!mapped) { wgpuBufferRelease(staging); return -2; }
    memcpy(mapped, data, len);
    wgpuBufferUnmap(staging);
    wgpuCommandEncoderCopyBufferToBuffer(
        (WGPUCommandEncoder)(uintptr_t)enc_raw, staging, 0u,
        (WGPUBuffer)(uintptr_t)dst_buf_raw, dst_offset, (uint64_t)bd.size
    );
    wgpuBufferRelease(staging);
    return 0;
}

/* Helper: synchronously map a `MapRead` buffer using 2-owner refcounted `PeMapWait` + `wgpuDevicePoll`. */
static int32_t map_buffer_sync(PeWgpuCtx *c, WGPUBuffer buf, uint64_t offset, size_t size, uint8_t *dst) {
    if (!c || !buf || !dst || size == 0u || ctx_is_lost(c)) return -1;
    PeMapWait *mw = (PeMapWait *)calloc(1, sizeof(*mw));
    if (!mw) return -2;
    atomic_init(&mw->refs, 2u);
    atomic_init(&mw->done, false);
    wgpuBufferAddRef(buf);
    mw->buf  = buf;
    mw->lost = dl_retain(c->device_lost);

    WGPUBufferMapCallbackInfo mci = WGPU_BUFFER_MAP_CALLBACK_INFO_INIT;
    mci.mode      = WGPUCallbackMode_AllowSpontaneous;
    mci.callback  = on_map_cb;
    mci.userdata1 = mw;
    wgpuBufferMapAsync(buf, WGPUMapMode_Read, (size_t)offset, size, mci);

    for (int i = 0; i < 256 && !atomic_load_explicit(&mw->done, memory_order_acquire) && !ctx_is_lost(c); i++) {
        wgpuInstanceProcessEvents(c->instance);
        wgpuDevicePoll(c->device, true, NULL);
    }
    if (!atomic_load_explicit(&mw->done, memory_order_acquire)) {
        map_wait_release(mw);
        return -3;
    }
    WGPUMapAsyncStatus mst = mw->status;
    mw->buf = NULL;
    map_wait_release(mw);
    if (mst != WGPUMapAsyncStatus_Success) {
        wgpuBufferRelease(buf);
        return -4;
    }
    const uint8_t *mapped = (const uint8_t *)wgpuBufferGetConstMappedRange(buf, (size_t)offset, size);
    if (!mapped) {
        wgpuBufferUnmap(buf);
        wgpuBufferRelease(buf);
        return -5;
    }
    memcpy(dst, mapped, size);
    wgpuBufferUnmap(buf);
    wgpuBufferRelease(buf);
    return 0;
}

/* Pattern #7: Striped MapRead readback using 2-owner MapWait. */
int32_t pe_wgpu_read_headless_pixels(uint64_t ctx_id, uint8_t *dst, size_t dst_cap, uint32_t *out_w, uint32_t *out_h) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || !c->headless || !c->headless_tex || ctx_is_lost(c)) return -1;
    if (out_w) *out_w = c->headless_w;
    if (out_h) *out_h = c->headless_h;
    PeWgpuRowCopyLayout lay;
    if (pe_wgpu_plan_row_copy(c->headless_w, c->headless_h, c->headless_bpp, c->max_buffer, &lay) != 0) return -2;
    size_t need_bytes = (size_t)lay.tight_row_bytes * (size_t)c->headless_h;
    if (!dst || dst_cap < need_bytes) return -3;

    uint64_t stage_bytes = (uint64_t)lay.bytes_per_row * (uint64_t)lay.rows_per_stripe;
    if (!c->readback_buf || c->readback_cap < stage_bytes) {
        if (c->readback_buf) wgpuBufferRelease(c->readback_buf);
        WGPUBufferDescriptor bd = WGPU_BUFFER_DESCRIPTOR_INIT;
        bd.usage = WGPUBufferUsage_CopyDst | WGPUBufferUsage_MapRead;
        bd.size  = stage_bytes;
        bool failed = false;
        ctx_push_scopes(c);
        c->readback_buf = wgpuDeviceCreateBuffer(c->device, &bd);
        ctx_pop_scopes(c, &failed);
        if (failed || !c->readback_buf) { c->readback_buf = NULL; c->readback_cap = 0u; return -4; }
        c->readback_cap = stage_bytes;
    }

    uint8_t *stripe_tmp = (uint8_t *)malloc((size_t)stage_bytes);
    if (!stripe_tmp) return -6;

    for (uint32_t y = 0u; y < c->headless_h; y += lay.rows_per_stripe) {
        uint32_t rows = (c->headless_h - y < lay.rows_per_stripe) ? (c->headless_h - y) : lay.rows_per_stripe;
        uint64_t enc_raw = pe_wgpu_create_encoder_checked(ctx_id);
        if (!enc_raw) { free(stripe_tmp); return -5; }
        WGPUCommandEncoder enc = (WGPUCommandEncoder)(uintptr_t)enc_raw;
        WGPUTexelCopyTextureInfo src = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
        src.texture  = c->headless_tex;
        src.origin.y = y;
        WGPUTexelCopyBufferInfo cpy = WGPU_TEXEL_COPY_BUFFER_INFO_INIT;
        cpy.buffer              = c->readback_buf;
        cpy.layout.bytesPerRow  = lay.bytes_per_row;
        cpy.layout.rowsPerImage = rows;
        WGPUExtent3D ext = { c->headless_w, rows, 1u };
        bool failed = false;
        ctx_push_scopes(c);
        wgpuCommandEncoderCopyTextureToBuffer(enc, &src, &cpy, &ext);
        WGPUCommandBuffer cb = ctx_is_lost(c) ? NULL : wgpuCommandEncoderFinish(enc, NULL);
        wgpuCommandEncoderRelease(enc);
        ctx_pop_scopes(c, &failed);
        if (!cb || failed) { if (cb) wgpuCommandBufferRelease(cb); free(stripe_tmp); return -5; }
        wgpuQueueSubmit(c->queue, 1u, &cb);
        wgpuCommandBufferRelease(cb);

        size_t chunk_bytes = (size_t)lay.bytes_per_row * (size_t)rows;
        if (map_buffer_sync(c, c->readback_buf, 0u, chunk_bytes, stripe_tmp) != 0) {
            free(stripe_tmp);
            return -6;
        }
        for (uint32_t r = 0u; r < rows; r++) {
            memcpy(dst + (size_t)(y + r) * lay.tight_row_bytes, stripe_tmp + (size_t)r * lay.bytes_per_row, lay.tight_row_bytes);
        }
    }
    free(stripe_tmp);
    return 0;
}

/* Real WGSL shader compilation verification on native GPU (Metal / Vulkan / DX12) under error scopes. */
int32_t pe_wgpu_compile_wgsl(uint64_t ctx_id, const uint8_t *label, size_t label_len, const uint8_t *wgsl, size_t wgsl_len) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c || !c->device || !wgsl || wgsl_len == 0u || ctx_is_lost(c)) return -1;

    WGPUShaderSourceWGSL src = WGPU_SHADER_SOURCE_WGSL_INIT;
    src.code.data   = (const char *)wgsl;
    src.code.length = wgsl_len;

    WGPUShaderModuleDescriptor smd = WGPU_SHADER_MODULE_DESCRIPTOR_INIT;
    smd.nextInChain = &src.chain;
    if (label && label_len > 0u) {
        smd.label.data   = (const char *)label;
        smd.label.length = label_len;
    }

    bool failed = false;
    ctx_push_scopes(c);
    WGPUShaderModule mod = wgpuDeviceCreateShaderModule(c->device, &smd);
    ctx_pop_scopes(c, &failed);
    if (mod) wgpuShaderModuleRelease(mod);
    return (failed || !mod) ? -2 : 0;
}

/* Full 36-Opcode `pe-gpu-abi` Command Stream Executor on real `wgpu-native`. */
int32_t pe_wgpu_execute_stream(
    uint64_t ctx_id,
    const uint32_t *cmds,
    size_t cmd_words,
    const uint8_t *payload,
    size_t payload_bytes,
    PeWgpuExecReport *out
) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (out) memset(out, 0, sizeof(*out));
    if (!c || !c->device || !c->queue || ctx_is_lost(c)) return -1;
    if (cmd_words > 0u && !cmds) return -1;

    PeWgpuExecReport rep;
    memset(&rep, 0, sizeof(rep));

    WGPUCommandEncoder     enc          = NULL;
    WGPURenderPassEncoder  render_pass  = NULL;
    WGPUComputePassEncoder compute_pass = NULL;
    bool                   surf_active  = false;
    WGPUSurfaceTexture     surf_tex     = WGPU_SURFACE_TEXTURE_INIT;
    WGPUTextureView        surf_view    = NULL;

    PePendingReadback pending_rb[PE_WGPU_MAX_PENDING_RB];
    uint32_t          pending_rb_count = 0u;

    size_t ip = 0u;
    int32_t status = 0;

    while (ip < cmd_words) {
        uint32_t word0 = cmds[ip];
        uint32_t op    = word0 & 0xffffu;
        size_t   words = (size_t)(word0 >> 16u);
        if (op == 0u || op > 36u || words == 0u || ip + words > cmd_words) {
            status = -2;
            break;
        }
        rep.packets_decoded++;

        switch (op) {
            case PE_OP_CREATE_BUFFER: {
                if (words < 6u) { status = -2; break; }
                uint32_t id = cmds[ip + 1u];
                uint64_t sz = (uint64_t)cmds[ip + 2u];
                uint64_t aligned_sz = (sz + 3u) & ~3u;
                if (aligned_sz == 0u) aligned_sz = 4u;
                WGPUBufferDescriptor bd = WGPU_BUFFER_DESCRIPTOR_INIT;
                bd.label = payload_str(payload, payload_bytes, cmds[ip + 4u], cmds[ip + 5u]);
                bd.size  = aligned_sz;
                bd.usage = (WGPUBufferUsage)cmds[ip + 3u];
                bool failed = false;
                ctx_push_scopes(c);
                WGPUBuffer b = wgpuDeviceCreateBuffer(c->device, &bd);
                ctx_pop_scopes(c, &failed);
                if (failed || !b) { rep.validation_errors++; if (b) wgpuBufferRelease(b); }
                else { ctx_store_res(c, id, PE_RES_BUFFER, b, aligned_sz); rep.resources_created++; }
                break;
            }
            case PE_OP_CREATE_TEXTURE: {
                if (words < 9u) { status = -2; break; }
                uint32_t id = cmds[ip + 1u];
                WGPUTextureDescriptor td = WGPU_TEXTURE_DESCRIPTOR_INIT;
                td.size.width              = cmds[ip + 2u];
                td.size.height             = cmds[ip + 3u];
                td.size.depthOrArrayLayers = cmds[ip + 4u] ? cmds[ip + 4u] : 1u;
                td.mipLevelCount           = cmds[ip + 5u] ? cmds[ip + 5u] : 1u;
                td.sampleCount             = cmds[ip + 6u] ? cmds[ip + 6u] : 1u;
                td.format                  = map_wire_format(cmds[ip + 7u], c->surface_format);
                td.usage                   = (WGPUTextureUsage)cmds[ip + 8u];
                td.dimension               = WGPUTextureDimension_2D;
                bool failed = false;
                ctx_push_scopes(c);
                WGPUTexture t = wgpuDeviceCreateTexture(c->device, &td);
                ctx_pop_scopes(c, &failed);
                if (failed || !t) { rep.validation_errors++; if (t) wgpuTextureRelease(t); }
                else { ctx_store_res(c, id, PE_RES_TEXTURE, t, 0u); rep.resources_created++; }
                break;
            }
            case PE_OP_CREATE_TEXTURE_VIEW: {
                if (words < 7u) { status = -2; break; }
                uint32_t id     = cmds[ip + 1u];
                uint32_t tex_id = cmds[ip + 2u];
                WGPUTexture tex = (WGPUTexture)ctx_get_res(c, tex_id, PE_RES_TEXTURE);
                if (!tex) { rep.validation_errors++; break; }
                WGPUTextureViewDescriptor tvd = WGPU_TEXTURE_VIEW_DESCRIPTOR_INIT;
                tvd.format        = map_wire_format(cmds[ip + 3u], c->surface_format);
                tvd.baseMipLevel  = cmds[ip + 4u];
                tvd.mipLevelCount = cmds[ip + 5u] ? cmds[ip + 5u] : 1u;
                tvd.dimension     = map_view_dim(cmds[ip + 6u]);
                bool failed = false;
                ctx_push_scopes(c);
                WGPUTextureView tv = wgpuTextureCreateView(tex, &tvd);
                ctx_pop_scopes(c, &failed);
                if (failed || !tv) { rep.validation_errors++; if (tv) wgpuTextureViewRelease(tv); }
                else { ctx_store_res(c, id, PE_RES_TEXTURE_VIEW, tv, 0u); rep.resources_created++; }
                break;
            }
            case PE_OP_CREATE_SAMPLER: {
                if (words < 6u) { status = -2; break; }
                uint32_t id = cmds[ip + 1u];
                WGPUSamplerDescriptor sd = WGPU_SAMPLER_DESCRIPTOR_INIT;
                WGPUAddressMode am = map_address_mode(cmds[ip + 2u]);
                sd.addressModeU  = am;
                sd.addressModeV  = am;
                sd.addressModeW  = am;
                sd.magFilter     = map_filter_mode(cmds[ip + 3u]);
                sd.minFilter     = map_filter_mode(cmds[ip + 4u]);
                sd.mipmapFilter  = (cmds[ip + 4u] == 0u) ? WGPUMipmapFilterMode_Nearest : WGPUMipmapFilterMode_Linear;
                if (cmds[ip + 5u] != 0xffu) sd.compare = map_compare_op(cmds[ip + 5u]);
                bool failed = false;
                ctx_push_scopes(c);
                WGPUSampler smp = wgpuDeviceCreateSampler(c->device, &sd);
                ctx_pop_scopes(c, &failed);
                if (failed || !smp) { rep.validation_errors++; if (smp) wgpuSamplerRelease(smp); }
                else { ctx_store_res(c, id, PE_RES_SAMPLER, smp, 0u); rep.resources_created++; }
                break;
            }
            case PE_OP_CREATE_SHADER_MODULE: {
                if (words < 6u) { status = -2; break; }
                uint32_t id = cmds[ip + 1u];
                WGPUShaderSourceWGSL wsrc = WGPU_SHADER_SOURCE_WGSL_INIT;
                wsrc.code = payload_str(payload, payload_bytes, cmds[ip + 2u], cmds[ip + 3u]);
                WGPUShaderModuleDescriptor smd = WGPU_SHADER_MODULE_DESCRIPTOR_INIT;
                smd.nextInChain = &wsrc.chain;
                smd.label       = payload_str(payload, payload_bytes, cmds[ip + 4u], cmds[ip + 5u]);
                bool failed = false;
                ctx_push_scopes(c);
                WGPUShaderModule sm = wgpuDeviceCreateShaderModule(c->device, &smd);
                ctx_pop_scopes(c, &failed);
                if (failed || !sm) { rep.validation_errors++; if (sm) wgpuShaderModuleRelease(sm); }
                else { ctx_store_res(c, id, PE_RES_SHADER_MODULE, sm, 0u); rep.resources_created++; rep.shader_modules_ok++; }
                break;
            }
            case PE_OP_CREATE_BIND_GROUP_LAYOUT: {
                if (words < 3u) { status = -2; break; }
                uint32_t id    = cmds[ip + 1u];
                uint32_t count = cmds[ip + 2u];
                if (words < 3u + (size_t)count * 4u) { status = -2; break; }
                WGPUBindGroupLayoutEntry stack_entries[16];
                WGPUBindGroupLayoutEntry *entries = (count <= 16u)
                    ? stack_entries
                    : (WGPUBindGroupLayoutEntry *)calloc(count, sizeof(WGPUBindGroupLayoutEntry));
                if (!entries && count > 0u) { status = -3; break; }
                for (uint32_t j = 0u; j < count; j++) {
                    size_t b = ip + 3u + (size_t)j * 4u;
                    entries[j] = WGPU_BIND_GROUP_LAYOUT_ENTRY_INIT;
                    entries[j].binding    = cmds[b];
                    entries[j].visibility = (WGPUShaderStage)cmds[b + 1u];
                    uint32_t kind = cmds[b + 2u];
                    uint32_t aux  = cmds[b + 3u];
                    if (kind == PE_RES_BUFFER) {
                        entries[j].buffer = WGPU_BUFFER_BINDING_LAYOUT_INIT;
                        if (aux == 1u)      entries[j].buffer.type = WGPUBufferBindingType_Storage;
                        else if (aux == 2u) entries[j].buffer.type = WGPUBufferBindingType_ReadOnlyStorage;
                        else                entries[j].buffer.type = WGPUBufferBindingType_Uniform;
                    } else if (kind == PE_RES_TEXTURE_VIEW) {
                        entries[j].texture = WGPU_TEXTURE_BINDING_LAYOUT_INIT;
                        entries[j].texture.sampleType    = WGPUTextureSampleType_Float;
                        entries[j].texture.viewDimension = WGPUTextureViewDimension_2D;
                    } else if (kind == PE_RES_SAMPLER) {
                        entries[j].sampler = WGPU_SAMPLER_BINDING_LAYOUT_INIT;
                        entries[j].sampler.type = WGPUSamplerBindingType_Filtering;
                    } else {
                        entries[j].buffer = WGPU_BUFFER_BINDING_LAYOUT_INIT;
                        entries[j].buffer.type = (aux == 1u) ? WGPUBufferBindingType_Storage : WGPUBufferBindingType_ReadOnlyStorage;
                    }
                }
                WGPUBindGroupLayoutDescriptor bgld = WGPU_BIND_GROUP_LAYOUT_DESCRIPTOR_INIT;
                bgld.entryCount = count;
                bgld.entries    = count ? entries : NULL;
                bool failed = false;
                ctx_push_scopes(c);
                WGPUBindGroupLayout bgl = wgpuDeviceCreateBindGroupLayout(c->device, &bgld);
                ctx_pop_scopes(c, &failed);
                if (entries != stack_entries) free(entries);
                if (failed || !bgl) { rep.validation_errors++; if (bgl) wgpuBindGroupLayoutRelease(bgl); }
                else { ctx_store_res(c, id, PE_RES_BIND_GROUP_LAYOUT, bgl, 0u); rep.resources_created++; }
                break;
            }
            case PE_OP_CREATE_PIPELINE_LAYOUT: {
                if (words < 3u) { status = -2; break; }
                uint32_t id    = cmds[ip + 1u];
                uint32_t count = cmds[ip + 2u];
                if (words < 3u + (size_t)count) { status = -2; break; }
                WGPUBindGroupLayout bgls[16];
                uint32_t use_n = count < 16u ? count : 16u;
                bool ok_bgls = true;
                for (uint32_t j = 0u; j < use_n; j++) {
                    bgls[j] = (WGPUBindGroupLayout)ctx_get_res(c, cmds[ip + 3u + j], PE_RES_BIND_GROUP_LAYOUT);
                    if (!bgls[j]) ok_bgls = false;
                }
                if (!ok_bgls) { rep.validation_errors++; break; }
                WGPUPipelineLayoutDescriptor pld = WGPU_PIPELINE_LAYOUT_DESCRIPTOR_INIT;
                pld.bindGroupLayoutCount = use_n;
                pld.bindGroupLayouts     = use_n ? bgls : NULL;
                bool failed = false;
                ctx_push_scopes(c);
                WGPUPipelineLayout pl = wgpuDeviceCreatePipelineLayout(c->device, &pld);
                ctx_pop_scopes(c, &failed);
                if (failed || !pl) { rep.validation_errors++; if (pl) wgpuPipelineLayoutRelease(pl); }
                else { ctx_store_res(c, id, PE_RES_PIPELINE_LAYOUT, pl, 0u); rep.resources_created++; }
                break;
            }
            case PE_OP_CREATE_BIND_GROUP: {
                if (words < 6u) { status = -2; break; }
                uint32_t id         = cmds[ip + 1u];
                uint32_t owner_id   = cmds[ip + 2u];
                uint32_t owner_kind = cmds[ip + 3u];
                uint32_t group_idx  = cmds[ip + 4u];
                uint32_t count      = cmds[ip + 5u];
                if (words < 6u + (size_t)count * 5u) { status = -2; break; }

                WGPUBindGroupLayout bgl = NULL;
                bool release_bgl = false;
                if (owner_kind == 0u) {
                    bgl = (WGPUBindGroupLayout)ctx_get_res(c, owner_id, PE_RES_BIND_GROUP_LAYOUT);
                } else if (owner_kind == 1u) {
                    WGPURenderPipeline rp = (WGPURenderPipeline)ctx_get_res(c, owner_id, PE_RES_RENDER_PIPELINE);
                    if (rp) { bgl = wgpuRenderPipelineGetBindGroupLayout(rp, group_idx); release_bgl = true; }
                } else if (owner_kind == 2u) {
                    WGPUComputePipeline cp = (WGPUComputePipeline)ctx_get_res(c, owner_id, PE_RES_COMPUTE_PIPELINE);
                    if (cp) { bgl = wgpuComputePipelineGetBindGroupLayout(cp, group_idx); release_bgl = true; }
                }
                if (!bgl) { rep.validation_errors++; break; }

                WGPUBindGroupEntry stack_entries[16];
                WGPUBindGroupEntry *entries = (count <= 16u)
                    ? stack_entries
                    : (WGPUBindGroupEntry *)calloc(count, sizeof(WGPUBindGroupEntry));
                bool ok_ent = (entries != NULL || count == 0u);
                for (uint32_t j = 0u; ok_ent && j < count; j++) {
                    size_t b = ip + 6u + (size_t)j * 5u;
                    entries[j] = WGPU_BIND_GROUP_ENTRY_INIT;
                    entries[j].binding = cmds[b];
                    uint32_t rk = cmds[b + 1u];
                    uint32_t ri = cmds[b + 2u];
                    if (rk == PE_RES_BUFFER) {
                        WGPUBuffer buf = (WGPUBuffer)ctx_get_res(c, ri, PE_RES_BUFFER);
                        if (!buf) { ok_ent = false; break; }
                        entries[j].buffer = buf;
                        entries[j].offset = (uint64_t)cmds[b + 3u];
                        entries[j].size   = cmds[b + 4u] ? (uint64_t)cmds[b + 4u] : WGPU_WHOLE_SIZE;
                    } else if (rk == PE_RES_TEXTURE_VIEW) {
                        WGPUTextureView tv = (WGPUTextureView)ctx_get_res(c, ri, PE_RES_TEXTURE_VIEW);
                        if (!tv) { ok_ent = false; break; }
                        entries[j].textureView = tv;
                    } else if (rk == PE_RES_SAMPLER) {
                        WGPUSampler smp = (WGPUSampler)ctx_get_res(c, ri, PE_RES_SAMPLER);
                        if (!smp) { ok_ent = false; break; }
                        entries[j].sampler = smp;
                    }
                }
                if (!ok_ent) {
                    if (entries != stack_entries) free(entries);
                    if (release_bgl) wgpuBindGroupLayoutRelease(bgl);
                    rep.validation_errors++;
                    break;
                }
                WGPUBindGroupDescriptor bgd = WGPU_BIND_GROUP_DESCRIPTOR_INIT;
                bgd.layout     = bgl;
                bgd.entryCount = count;
                bgd.entries    = count ? entries : NULL;
                bool failed = false;
                ctx_push_scopes(c);
                WGPUBindGroup bg = wgpuDeviceCreateBindGroup(c->device, &bgd);
                ctx_pop_scopes(c, &failed);
                if (entries != stack_entries) free(entries);
                if (release_bgl) wgpuBindGroupLayoutRelease(bgl);
                if (failed || !bg) { rep.validation_errors++; if (bg) wgpuBindGroupRelease(bg); }
                else { ctx_store_res(c, id, PE_RES_BIND_GROUP, bg, 0u); rep.resources_created++; }
                break;
            }
            case PE_OP_CREATE_RENDER_PIPELINE: {
                if (words < 15u) { status = -2; break; }
                uint32_t id          = cmds[ip + 1u];
                uint32_t layout_id   = cmds[ip + 2u];
                uint32_t shader_id   = cmds[ip + 3u];
                WGPUShaderModule sm  = (WGPUShaderModule)ctx_get_res(c, shader_id, PE_RES_SHADER_MODULE);
                if (!sm) { rep.validation_errors++; break; }
                WGPUPipelineLayout pl = layout_id ? (WGPUPipelineLayout)ctx_get_res(c, layout_id, PE_RES_PIPELINE_LAYOUT) : NULL;

                WGPUVertexAttribute vattrs[3];
                WGPUVertexBufferLayout vbl = WGPU_VERTEX_BUFFER_LAYOUT_INIT;
                uint32_t stride = cmds[ip + 10u];
                if (stride > 0u) {
                    vbl.arrayStride = stride;
                    vbl.stepMode    = WGPUVertexStepMode_Vertex;
                    vattrs[0] = WGPU_VERTEX_ATTRIBUTE_INIT;
                    vattrs[0].format = WGPUVertexFormat_Float32x3;
                    vattrs[0].offset = 0u;
                    vattrs[0].shaderLocation = 0u;
                    vbl.attributeCount = 1u;
                    if (stride >= 24u) {
                        vattrs[1] = WGPU_VERTEX_ATTRIBUTE_INIT;
                        vattrs[1].format = WGPUVertexFormat_Float32x3;
                        vattrs[1].offset = 12u;
                        vattrs[1].shaderLocation = 1u;
                        vbl.attributeCount = 2u;
                    }
                    if (stride >= 32u) {
                        vattrs[2] = WGPU_VERTEX_ATTRIBUTE_INIT;
                        vattrs[2].format = WGPUVertexFormat_Float32x2;
                        vattrs[2].offset = 24u;
                        vattrs[2].shaderLocation = 2u;
                        vbl.attributeCount = 3u;
                    }
                    vbl.attributes = vattrs;
                }

                uint32_t dflags = cmds[ip + 12u];
                WGPUBlendState blend = WGPU_BLEND_STATE_INIT;
                blend.color.srcFactor = WGPUBlendFactor_SrcAlpha;
                blend.color.dstFactor = WGPUBlendFactor_OneMinusSrcAlpha;
                blend.color.operation = WGPUBlendOperation_Add;
                blend.alpha.srcFactor = WGPUBlendFactor_One;
                blend.alpha.dstFactor = WGPUBlendFactor_OneMinusSrcAlpha;
                blend.alpha.operation = WGPUBlendOperation_Add;

                WGPUColorTargetState cts = WGPU_COLOR_TARGET_STATE_INIT;
                cts.format    = map_wire_format(cmds[ip + 8u], c->surface_format);
                cts.writeMask = WGPUColorWriteMask_All;
                if ((dflags & 32u) != 0u) cts.blend = &blend;

                WGPUFragmentState frag = WGPU_FRAGMENT_STATE_INIT;
                frag.module      = sm;
                frag.entryPoint  = payload_str(payload, payload_bytes, cmds[ip + 6u], cmds[ip + 7u]);
                frag.targetCount = 1u;
                frag.targets     = &cts;

                WGPUDepthStencilState dss = WGPU_DEPTH_STENCIL_STATE_INIT;
                bool has_depth = (cmds[ip + 9u] != 0xffu);
                if (has_depth) {
                    dss.format            = map_wire_format(cmds[ip + 9u], c->surface_format);
                    dss.depthWriteEnabled = (dflags & 1u) ? WGPUOptionalBool_True : WGPUOptionalBool_False;
                    dss.depthCompare      = map_compare_op((dflags >> 1u) & 7u);
                }

                WGPURenderPipelineDescriptor rpd = WGPU_RENDER_PIPELINE_DESCRIPTOR_INIT;
                rpd.layout                = pl;
                rpd.vertex.module         = sm;
                rpd.vertex.entryPoint     = payload_str(payload, payload_bytes, cmds[ip + 4u], cmds[ip + 5u]);
                rpd.vertex.bufferCount    = stride > 0u ? 1u : 0u;
                rpd.vertex.buffers        = stride > 0u ? &vbl : NULL;
                rpd.primitive.topology    = WGPUPrimitiveTopology_TriangleList;
                rpd.primitive.frontFace   = WGPUFrontFace_CCW;
                rpd.primitive.cullMode    = map_cull_mode(cmds[ip + 11u]);
                rpd.multisample.count     = cmds[ip + 13u] ? cmds[ip + 13u] : 1u;
                rpd.multisample.mask      = 0xffffffffu;
                rpd.depthStencil          = has_depth ? &dss : NULL;
                rpd.fragment              = &frag;

                bool failed = false;
                ctx_push_scopes(c);
                WGPURenderPipeline rp = wgpuDeviceCreateRenderPipeline(c->device, &rpd);
                ctx_pop_scopes(c, &failed);
                if (failed || !rp) { rep.validation_errors++; if (rp) wgpuRenderPipelineRelease(rp); }
                else { ctx_store_res(c, id, PE_RES_RENDER_PIPELINE, rp, 0u); rep.resources_created++; rep.render_pipelines_ok++; }
                break;
            }
            case PE_OP_CREATE_COMPUTE_PIPELINE: {
                if (words < 7u) { status = -2; break; }
                uint32_t id        = cmds[ip + 1u];
                uint32_t layout_id = cmds[ip + 2u];
                uint32_t shader_id = cmds[ip + 3u];
                WGPUShaderModule sm = (WGPUShaderModule)ctx_get_res(c, shader_id, PE_RES_SHADER_MODULE);
                if (!sm) { rep.validation_errors++; break; }
                WGPUPipelineLayout pl = layout_id ? (WGPUPipelineLayout)ctx_get_res(c, layout_id, PE_RES_PIPELINE_LAYOUT) : NULL;

                WGPUComputePipelineDescriptor cpd = WGPU_COMPUTE_PIPELINE_DESCRIPTOR_INIT;
                cpd.layout             = pl;
                cpd.compute.module     = sm;
                cpd.compute.entryPoint = payload_str(payload, payload_bytes, cmds[ip + 4u], cmds[ip + 5u]);

                bool failed = false;
                ctx_push_scopes(c);
                WGPUComputePipeline cp = wgpuDeviceCreateComputePipeline(c->device, &cpd);
                ctx_pop_scopes(c, &failed);
                if (failed || !cp) { rep.validation_errors++; if (cp) wgpuComputePipelineRelease(cp); }
                else { ctx_store_res(c, id, PE_RES_COMPUTE_PIPELINE, cp, 0u); rep.resources_created++; rep.compute_pipelines_ok++; }
                break;
            }
            case PE_OP_CREATE_QUERY_SET: {
                if (words < 4u) { status = -2; break; }
                uint32_t id = cmds[ip + 1u];
                uint32_t qt = cmds[ip + 2u];
                if (qt == 1u && !(c->enabled_features & PE_WGPU_FEAT_TIMESTAMP_QUERY)) {
                    /* Timestamp query not enabled on this device; skip without failing stream. */
                    break;
                }
                WGPUQuerySetDescriptor qsd = WGPU_QUERY_SET_DESCRIPTOR_INIT;
                qsd.type  = (qt == 1u) ? WGPUQueryType_Timestamp : WGPUQueryType_Occlusion;
                qsd.count = cmds[ip + 3u];
                bool failed = false;
                ctx_push_scopes(c);
                WGPUQuerySet qs = wgpuDeviceCreateQuerySet(c->device, &qsd);
                ctx_pop_scopes(c, &failed);
                if (failed || !qs) { rep.validation_errors++; if (qs) wgpuQuerySetRelease(qs); }
                else { ctx_store_res(c, id, PE_RES_QUERY_SET, qs, 0u); rep.resources_created++; }
                break;
            }
            case PE_OP_DESTROY_RESOURCE: {
                if (words < 3u) { status = -2; break; }
                uint32_t id = cmds[ip + 2u];
                if (id > 0u && id < PE_WGPU_MAX_RESOURCES && c->res_table[id].handle) {
                    release_res_slot(&c->res_table[id]);
                    rep.resources_destroyed++;
                }
                break;
            }
            case PE_OP_CONFIGURE_SURFACE: {
                if (words < 5u) { status = -2; break; }
                PeWgpuSurfaceConfig scfg;
                memset(&scfg, 0, sizeof(scfg));
                scfg.width      = cmds[ip + 1u];
                scfg.height     = cmds[ip + 2u];
                scfg.format     = cmds[ip + 3u];
                scfg.usage      = (uint32_t)WGPUTextureUsage_RenderAttachment;
                scfg.alpha_mode = (cmds[ip + 4u] == 1u) ? 2u : 1u;
                if (pe_wgpu_context_configure_surface(ctx_id, &scfg) != 0) {
                    rep.validation_errors++;
                }
                break;
            }
            case PE_OP_WRITE_BUFFER: {
                if (words < 5u) { status = -2; break; }
                WGPUBuffer buf = (WGPUBuffer)ctx_get_res(c, cmds[ip + 1u], PE_RES_BUFFER);
                uint32_t dst_off = cmds[ip + 2u];
                uint32_t pay_off = cmds[ip + 3u];
                uint32_t pay_len = cmds[ip + 4u];
                if (buf && payload && (size_t)pay_off + (size_t)pay_len <= payload_bytes) {
                    wgpuQueueWriteBuffer(c->queue, buf, (uint64_t)dst_off, payload + pay_off, (size_t)pay_len);
                    rep.buffer_writes++;
                } else {
                    rep.validation_errors++;
                }
                break;
            }
            case PE_OP_WRITE_TEXTURE: {
                if (words < 10u) { status = -2; break; }
                WGPUTexture tex = (WGPUTexture)ctx_get_res(c, cmds[ip + 1u], PE_RES_TEXTURE);
                uint32_t pay_off = cmds[ip + 8u];
                uint32_t pay_len = cmds[ip + 9u];
                if (tex && payload && (size_t)pay_off + (size_t)pay_len <= payload_bytes) {
                    WGPUTexelCopyTextureInfo dst = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
                    dst.texture  = tex;
                    dst.mipLevel = cmds[ip + 2u];
                    dst.origin.x = cmds[ip + 3u];
                    dst.origin.y = cmds[ip + 4u];
                    WGPUTexelCopyBufferLayout lay = WGPU_TEXEL_COPY_BUFFER_LAYOUT_INIT;
                    lay.bytesPerRow  = cmds[ip + 7u];
                    lay.rowsPerImage = cmds[ip + 6u];
                    WGPUExtent3D ext = { cmds[ip + 5u], cmds[ip + 6u], 1u };
                    wgpuQueueWriteTexture(c->queue, &dst, payload + pay_off, (size_t)pay_len, &lay, &ext);
                    rep.texture_writes++;
                } else {
                    rep.validation_errors++;
                }
                break;
            }
            case PE_OP_BEGIN_RENDER_PASS: {
                if (words < 12u) { status = -2; break; }
                if (!enc) {
                    uint64_t er = pe_wgpu_create_encoder_checked(ctx_id);
                    if (!er) { status = -4; break; }
                    enc = (WGPUCommandEncoder)(uintptr_t)er;
                }
                uint32_t color_id = cmds[ip + 1u];
                WGPUTextureView color_view = NULL;
                if (color_id == 0u) {
                    if (!c->headless && c->surface && c->surface_configured) {
                        if (!surf_active) {
                            surf_tex = WGPU_SURFACE_TEXTURE_INIT;
                            wgpuSurfaceGetCurrentTexture(c->surface, &surf_tex);
                            if (surf_tex.texture &&
                                (surf_tex.status == WGPUSurfaceGetCurrentTextureStatus_SuccessOptimal ||
                                 surf_tex.status == WGPUSurfaceGetCurrentTextureStatus_SuccessSuboptimal)) {
                                surf_view   = wgpuTextureCreateView(surf_tex.texture, NULL);
                                surf_active = (surf_view != NULL);
                            }
                        }
                        color_view = surf_view;
                    } else {
                        color_view = c->headless_view;
                    }
                } else {
                    color_view = (WGPUTextureView)ctx_get_res(c, color_id, PE_RES_TEXTURE_VIEW);
                }
                if (!color_view) { rep.validation_errors++; break; }

                WGPURenderPassColorAttachment ca = WGPU_RENDER_PASS_COLOR_ATTACHMENT_INIT;
                ca.view       = color_view;
                ca.loadOp     = cmds[ip + 2u] ? WGPULoadOp_Clear : WGPULoadOp_Load;
                ca.storeOp    = WGPUStoreOp_Store;
                ca.clearValue = (WGPUColor){
                    (double)u32_bits_to_f32(cmds[ip + 3u]),
                    (double)u32_bits_to_f32(cmds[ip + 4u]),
                    (double)u32_bits_to_f32(cmds[ip + 5u]),
                    (double)u32_bits_to_f32(cmds[ip + 6u]),
                };

                WGPURenderPassDepthStencilAttachment dsa = WGPU_RENDER_PASS_DEPTH_STENCIL_ATTACHMENT_INIT;
                uint32_t depth_id = cmds[ip + 7u];
                bool use_depth = false;
                if (depth_id != 0u) {
                    WGPUTextureView dv = (WGPUTextureView)ctx_get_res(c, depth_id, PE_RES_TEXTURE_VIEW);
                    if (dv) {
                        dsa.view            = dv;
                        dsa.depthLoadOp     = cmds[ip + 8u] ? WGPULoadOp_Clear : WGPULoadOp_Load;
                        dsa.depthStoreOp    = WGPUStoreOp_Store;
                        dsa.depthClearValue = u32_bits_to_f32(cmds[ip + 9u]);
                        use_depth           = true;
                    }
                }

                WGPURenderPassDescriptor rpd = WGPU_RENDER_PASS_DESCRIPTOR_INIT;
                rpd.label                  = payload_str(payload, payload_bytes, cmds[ip + 10u], cmds[ip + 11u]);
                rpd.colorAttachmentCount   = 1u;
                rpd.colorAttachments       = &ca;
                rpd.depthStencilAttachment = use_depth ? &dsa : NULL;
                render_pass = wgpuCommandEncoderBeginRenderPass(enc, &rpd);
                rep.render_passes++;
                break;
            }
            case PE_OP_BEGIN_COMPUTE_PASS: {
                if (words < 3u) { status = -2; break; }
                if (!enc) {
                    uint64_t er = pe_wgpu_create_encoder_checked(ctx_id);
                    if (!er) { status = -4; break; }
                    enc = (WGPUCommandEncoder)(uintptr_t)er;
                }
                WGPUComputePassDescriptor cpd = WGPU_COMPUTE_PASS_DESCRIPTOR_INIT;
                cpd.label = payload_str(payload, payload_bytes, cmds[ip + 1u], cmds[ip + 2u]);
                compute_pass = wgpuCommandEncoderBeginComputePass(enc, &cpd);
                rep.compute_passes++;
                break;
            }
            case PE_OP_END_PASS: {
                if (words < 2u) { status = -2; break; }
                if (cmds[ip + 1u] == 1u) {
                    if (compute_pass) {
                        wgpuComputePassEncoderEnd(compute_pass);
                        wgpuComputePassEncoderRelease(compute_pass);
                        compute_pass = NULL;
                    }
                } else {
                    if (render_pass) {
                        wgpuRenderPassEncoderEnd(render_pass);
                        wgpuRenderPassEncoderRelease(render_pass);
                        render_pass = NULL;
                    }
                }
                break;
            }
            case PE_OP_COPY_BUFFER_TO_BUFFER: {
                if (words < 6u) { status = -2; break; }
                if (!enc) {
                    uint64_t er = pe_wgpu_create_encoder_checked(ctx_id);
                    if (!er) { status = -4; break; }
                    enc = (WGPUCommandEncoder)(uintptr_t)er;
                }
                WGPUBuffer src = (WGPUBuffer)ctx_get_res(c, cmds[ip + 1u], PE_RES_BUFFER);
                WGPUBuffer dst = (WGPUBuffer)ctx_get_res(c, cmds[ip + 3u], PE_RES_BUFFER);
                if (src && dst) {
                    wgpuCommandEncoderCopyBufferToBuffer(enc, src, cmds[ip + 2u], dst, cmds[ip + 4u], cmds[ip + 5u]);
                } else {
                    rep.validation_errors++;
                }
                break;
            }
            case PE_OP_COPY_TEXTURE_TO_BUFFER: {
                if (words < 9u) { status = -2; break; }
                if (!enc) {
                    uint64_t er = pe_wgpu_create_encoder_checked(ctx_id);
                    if (!er) { status = -4; break; }
                    enc = (WGPUCommandEncoder)(uintptr_t)er;
                }
                WGPUTexture src_t = (WGPUTexture)ctx_get_res(c, cmds[ip + 1u], PE_RES_TEXTURE);
                WGPUBuffer  dst_b = (WGPUBuffer)ctx_get_res(c, cmds[ip + 3u], PE_RES_BUFFER);
                if (src_t && dst_b) {
                    WGPUTexelCopyTextureInfo src = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
                    src.texture  = src_t;
                    src.mipLevel = cmds[ip + 2u];
                    WGPUTexelCopyBufferInfo dst = WGPU_TEXEL_COPY_BUFFER_INFO_INIT;
                    dst.buffer              = dst_b;
                    dst.layout.offset       = cmds[ip + 4u];
                    dst.layout.bytesPerRow  = cmds[ip + 5u];
                    dst.layout.rowsPerImage = cmds[ip + 6u];
                    WGPUExtent3D ext = { cmds[ip + 7u], cmds[ip + 8u], 1u };
                    wgpuCommandEncoderCopyTextureToBuffer(enc, &src, &dst, &ext);
                } else {
                    rep.validation_errors++;
                }
                break;
            }
            case PE_OP_COPY_TEXTURE_TO_TEXTURE: {
                if (words < 9u) { status = -2; break; }
                if (!enc) {
                    uint64_t er = pe_wgpu_create_encoder_checked(ctx_id);
                    if (!er) { status = -4; break; }
                    enc = (WGPUCommandEncoder)(uintptr_t)er;
                }
                WGPUTexture src_t = (WGPUTexture)ctx_get_res(c, cmds[ip + 1u], PE_RES_TEXTURE);
                WGPUTexture dst_t = (WGPUTexture)ctx_get_res(c, cmds[ip + 3u], PE_RES_TEXTURE);
                if (src_t && dst_t) {
                    WGPUTexelCopyTextureInfo src = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
                    src.texture  = src_t;
                    src.mipLevel = cmds[ip + 2u];
                    src.origin.x = cmds[ip + 5u];
                    src.origin.y = cmds[ip + 6u];
                    WGPUTexelCopyTextureInfo dst = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
                    dst.texture  = dst_t;
                    dst.mipLevel = cmds[ip + 4u];
                    WGPUExtent3D ext = { cmds[ip + 7u], cmds[ip + 8u], 1u };
                    wgpuCommandEncoderCopyTextureToTexture(enc, &src, &dst, &ext);
                } else {
                    rep.validation_errors++;
                }
                break;
            }
            case PE_OP_CLEAR_BUFFER: {
                if (words < 4u) { status = -2; break; }
                if (!enc) {
                    uint64_t er = pe_wgpu_create_encoder_checked(ctx_id);
                    if (!er) { status = -4; break; }
                    enc = (WGPUCommandEncoder)(uintptr_t)er;
                }
                WGPUBuffer b = (WGPUBuffer)ctx_get_res(c, cmds[ip + 1u], PE_RES_BUFFER);
                if (b) wgpuCommandEncoderClearBuffer(enc, b, cmds[ip + 2u], cmds[ip + 3u]);
                else   rep.validation_errors++;
                break;
            }
            case PE_OP_RESOLVE_QUERY_SET: {
                if (words < 6u) { status = -2; break; }
                WGPUQuerySet qs = (WGPUQuerySet)ctx_get_res(c, cmds[ip + 1u], PE_RES_QUERY_SET);
                WGPUBuffer   db = (WGPUBuffer)ctx_get_res(c, cmds[ip + 4u], PE_RES_BUFFER);
                if (qs && db) {
                    if (!enc) {
                        uint64_t er = pe_wgpu_create_encoder_checked(ctx_id);
                        if (!er) { status = -4; break; }
                        enc = (WGPUCommandEncoder)(uintptr_t)er;
                    }
                    wgpuCommandEncoderResolveQuerySet(enc, qs, cmds[ip + 2u], cmds[ip + 3u], db, cmds[ip + 5u]);
                }
                break;
            }
            case PE_OP_SET_PIPELINE: {
                if (words < 3u) { status = -2; break; }
                if (cmds[ip + 1u] == 1u) {
                    WGPUComputePipeline cp = (WGPUComputePipeline)ctx_get_res(c, cmds[ip + 2u], PE_RES_COMPUTE_PIPELINE);
                    if (compute_pass && cp) wgpuComputePassEncoderSetPipeline(compute_pass, cp);
                    else rep.validation_errors++;
                } else {
                    WGPURenderPipeline rp = (WGPURenderPipeline)ctx_get_res(c, cmds[ip + 2u], PE_RES_RENDER_PIPELINE);
                    if (render_pass && rp) wgpuRenderPassEncoderSetPipeline(render_pass, rp);
                    else rep.validation_errors++;
                }
                break;
            }
            case PE_OP_SET_BIND_GROUP: {
                if (words < 5u) { status = -2; break; }
                uint32_t pk = cmds[ip + 1u];
                uint32_t gi = cmds[ip + 2u];
                WGPUBindGroup bg = (WGPUBindGroup)ctx_get_res(c, cmds[ip + 3u], PE_RES_BIND_GROUP);
                uint32_t dyn_n = cmds[ip + 4u];
                const uint32_t *dyn_p = (dyn_n > 0u && words >= 5u + (size_t)dyn_n) ? &cmds[ip + 5u] : NULL;
                if (bg) {
                    if (pk == 1u && compute_pass) wgpuComputePassEncoderSetBindGroup(compute_pass, gi, bg, dyn_n, dyn_p);
                    else if (pk == 0u && render_pass) wgpuRenderPassEncoderSetBindGroup(render_pass, gi, bg, dyn_n, dyn_p);
                } else {
                    rep.validation_errors++;
                }
                break;
            }
            case PE_OP_SET_VERTEX_BUFFER: {
                if (words < 5u) { status = -2; break; }
                WGPUBuffer vb = (WGPUBuffer)ctx_get_res(c, cmds[ip + 2u], PE_RES_BUFFER);
                if (render_pass && vb) {
                    uint64_t sz = cmds[ip + 4u] ? (uint64_t)cmds[ip + 4u] : WGPU_WHOLE_SIZE;
                    wgpuRenderPassEncoderSetVertexBuffer(render_pass, cmds[ip + 1u], vb, cmds[ip + 3u], sz);
                }
                break;
            }
            case PE_OP_SET_INDEX_BUFFER: {
                if (words < 5u) { status = -2; break; }
                WGPUBuffer ib = (WGPUBuffer)ctx_get_res(c, cmds[ip + 1u], PE_RES_BUFFER);
                if (render_pass && ib) {
                    WGPUIndexFormat fmt = cmds[ip + 2u] ? WGPUIndexFormat_Uint32 : WGPUIndexFormat_Uint16;
                    uint64_t sz = cmds[ip + 4u] ? (uint64_t)cmds[ip + 4u] : WGPU_WHOLE_SIZE;
                    wgpuRenderPassEncoderSetIndexBuffer(render_pass, ib, fmt, cmds[ip + 3u], sz);
                }
                break;
            }
            case PE_OP_SET_VIEWPORT: {
                if (words < 7u) { status = -2; break; }
                if (render_pass) {
                    wgpuRenderPassEncoderSetViewport(
                        render_pass,
                        u32_bits_to_f32(cmds[ip + 1u]), u32_bits_to_f32(cmds[ip + 2u]),
                        u32_bits_to_f32(cmds[ip + 3u]), u32_bits_to_f32(cmds[ip + 4u]),
                        u32_bits_to_f32(cmds[ip + 5u]), u32_bits_to_f32(cmds[ip + 6u])
                    );
                }
                break;
            }
            case PE_OP_SET_SCISSOR_RECT: {
                if (words < 5u) { status = -2; break; }
                if (render_pass) {
                    wgpuRenderPassEncoderSetScissorRect(render_pass, cmds[ip + 1u], cmds[ip + 2u], cmds[ip + 3u], cmds[ip + 4u]);
                }
                break;
            }
            case PE_OP_DRAW: {
                if (words < 5u) { status = -2; break; }
                if (render_pass) {
                    wgpuRenderPassEncoderDraw(render_pass, cmds[ip + 1u], cmds[ip + 2u], cmds[ip + 3u], cmds[ip + 4u]);
                    rep.draw_calls++;
                }
                break;
            }
            case PE_OP_DRAW_INDEXED: {
                if (words < 6u) { status = -2; break; }
                if (render_pass) {
                    wgpuRenderPassEncoderDrawIndexed(
                        render_pass, cmds[ip + 1u], cmds[ip + 2u], cmds[ip + 3u],
                        (int32_t)cmds[ip + 4u], cmds[ip + 5u]
                    );
                    rep.draw_calls++;
                }
                break;
            }
            case PE_OP_DRAW_INDIRECT: {
                if (words < 4u) { status = -2; break; }
                WGPUBuffer ib = (WGPUBuffer)ctx_get_res(c, cmds[ip + 2u], PE_RES_BUFFER);
                if (render_pass && ib) {
                    if (cmds[ip + 1u]) wgpuRenderPassEncoderDrawIndexedIndirect(render_pass, ib, cmds[ip + 3u]);
                    else               wgpuRenderPassEncoderDrawIndirect(render_pass, ib, cmds[ip + 3u]);
                    rep.draw_calls++;
                }
                break;
            }
            case PE_OP_DISPATCH_WORKGROUPS: {
                if (words < 4u) { status = -2; break; }
                if (compute_pass) {
                    wgpuComputePassEncoderDispatchWorkgroups(compute_pass, cmds[ip + 1u], cmds[ip + 2u], cmds[ip + 3u]);
                    rep.compute_dispatches++;
                }
                break;
            }
            case PE_OP_ERROR_SCOPE: {
                if (words < 3u) { status = -2; break; }
                if (cmds[ip + 1u] == 0u) {
                    uint32_t f = cmds[ip + 2u];
                    WGPUErrorFilter wf = (f == 1u) ? WGPUErrorFilter_OutOfMemory : WGPUErrorFilter_Validation;
                    wgpuDevicePushErrorScope(c->device, wf);
                } else {
                    bool pop_err = false;
                    WGPUPopErrorScopeCallbackInfo pop = WGPU_POP_ERROR_SCOPE_CALLBACK_INFO_INIT;
                    pop.mode      = WGPUCallbackMode_AllowSpontaneous;
                    pop.callback  = on_scope_cb;
                    pop.userdata1 = &pop_err;
                    pop.userdata2 = c;
                    wgpuDevicePopErrorScope(c->device, pop);
                    wgpuInstanceProcessEvents(c->instance);
                    if (pop_err) rep.validation_errors++;
                }
                break;
            }
            case PE_OP_MAP_ASYNC: {
                if (words < 5u) { status = -2; break; }
                WGPUBuffer b = (WGPUBuffer)ctx_get_res(c, cmds[ip + 2u], PE_RES_BUFFER);
                if (b && pending_rb_count < PE_WGPU_MAX_PENDING_RB) {
                    pending_rb[pending_rb_count].req_id = cmds[ip + 1u];
                    pending_rb[pending_rb_count].buf    = b;
                    pending_rb[pending_rb_count].offset = (uint64_t)cmds[ip + 3u];
                    pending_rb[pending_rb_count].size   = (uint64_t)cmds[ip + 4u];
                    pending_rb_count++;
                } else {
                    rep.validation_errors++;
                }
                break;
            }
            case PE_OP_SUBMIT: {
                if (render_pass)  { wgpuRenderPassEncoderEnd(render_pass); wgpuRenderPassEncoderRelease(render_pass); render_pass = NULL; }
                if (compute_pass) { wgpuComputePassEncoderEnd(compute_pass); wgpuComputePassEncoderRelease(compute_pass); compute_pass = NULL; }
                if (enc) {
                    bool failed = false;
                    ctx_push_scopes(c);
                    WGPUCommandBuffer cb = ctx_is_lost(c) ? NULL : wgpuCommandEncoderFinish(enc, NULL);
                    wgpuCommandEncoderRelease(enc);
                    enc = NULL;
                    if (cb && !failed) {
                        wgpuQueueSubmit(c->queue, 1u, &cb);
                        wgpuCommandBufferRelease(cb);
                        rep.submits++;
                        ctx_probe_metal_broken_off(c);
                    } else if (cb) {
                        wgpuCommandBufferRelease(cb);
                    }
                    ctx_pop_scopes(c, &failed);
                    if (failed) rep.validation_errors++;
                }
                if (surf_active) {
                    if (surf_view) { wgpuTextureViewRelease(surf_view); surf_view = NULL; }
                    if (!ctx_is_lost(c) && c->surface) {
                        if (wgpuSurfacePresent(c->surface) == WGPUStatus_Success) {
                            rep.surfaces_presented++;
                        }
                    }
                    if (surf_tex.texture) { wgpuTextureRelease(surf_tex.texture); surf_tex.texture = NULL; }
                    surf_active = false;
                }
                for (uint32_t r = 0u; r < pending_rb_count; r++) {
                    size_t rsz = (size_t)pending_rb[r].size;
                    uint8_t *tmp = (uint8_t *)malloc(rsz);
                    if (tmp) {
                        if (map_buffer_sync(c, pending_rb[r].buf, pending_rb[r].offset, rsz, tmp) == 0) {
                            ctx_store_readback(c, pending_rb[r].req_id, tmp, rsz);
                            rep.readbacks_completed++;
                        } else {
                            rep.validation_errors++;
                        }
                        free(tmp);
                    }
                }
                pending_rb_count = 0u;
                break;
            }
            default:
                status = -2;
                break;
        }
        if (status != 0) break;
        ip += words;
    }

    /* Defensive cleanup of any dangling encoder / pass / unpresented surface texture (Pattern #5). */
    if (render_pass)  { wgpuRenderPassEncoderEnd(render_pass); wgpuRenderPassEncoderRelease(render_pass); }
    if (compute_pass) { wgpuComputePassEncoderEnd(compute_pass); wgpuComputePassEncoderRelease(compute_pass); }
    if (enc)          { wgpuCommandEncoderRelease(enc); }
    if (surf_active)  {
        if (surf_view) wgpuTextureViewRelease(surf_view);
        if (surf_tex.texture) wgpuTextureRelease(surf_tex.texture);
    }

    if (out) *out = rep;
    return status;
}

int64_t pe_wgpu_take_readback(uint64_t ctx_id, uint32_t req_id, uint8_t *dst, size_t dst_cap) {
    PeWgpuCtx *c = get_ctx(ctx_id);
    if (!c) return -1;
    for (uint32_t i = 0u; i < PE_WGPU_MAX_READBACKS; i++) {
        if (c->readbacks[i].used && c->readbacks[i].req_id == req_id) {
            size_t len = c->readbacks[i].len;
            if (!dst || dst_cap == 0u) return (int64_t)len;
            if (dst_cap < len) return -2;
            memcpy(dst, c->readbacks[i].data, len);
            free(c->readbacks[i].data);
            c->readbacks[i].data   = NULL;
            c->readbacks[i].len    = 0u;
            c->readbacks[i].req_id = 0u;
            c->readbacks[i].used   = false;
            return (int64_t)len;
        }
    }
    return -3;
}

#else /* !PE_WGPU_HAS_NATIVE */

uint64_t pe_wgpu_context_create(
    uint32_t backends, uint32_t flags, uint32_t dx12_compiler,
    const uint8_t *dxc_path, size_t dxc_path_len,
    uint32_t surface_kind, uint64_t surface_handle_a, uint64_t surface_handle_b,
    uint32_t force_software, uint32_t wanted_features, uint32_t memory_hint
) {
    (void)backends; (void)flags; (void)dx12_compiler; (void)dxc_path; (void)dxc_path_len;
    (void)surface_kind; (void)surface_handle_a; (void)surface_handle_b;
    (void)force_software; (void)wanted_features; (void)memory_hint;
    return 0u;
}
void     pe_wgpu_context_destroy(uint64_t ctx_id) { (void)ctx_id; }
int32_t  pe_wgpu_context_adapter_info(uint64_t ctx_id, PeWgpuAdapterInfo *out) { (void)ctx_id; (void)out; return -3; }
int32_t  pe_wgpu_context_limits(uint64_t ctx_id, PeWgpuLimits *out) { (void)ctx_id; (void)out; return -3; }
int32_t  pe_wgpu_context_card_memory(uint64_t ctx_id, PeWgpuCardMemory *out) { (void)ctx_id; (void)out; return -3; }
uint32_t pe_wgpu_context_is_device_lost(uint64_t ctx_id) { (void)ctx_id; return 0u; }
uint64_t pe_wgpu_context_last_error(uint64_t ctx_id, uint8_t *out, size_t out_cap) { (void)ctx_id; (void)out; (void)out_cap; return 0u; }
int32_t  pe_wgpu_context_configure_surface(uint64_t ctx_id, const PeWgpuSurfaceConfig *cfg) { (void)ctx_id; (void)cfg; return -3; }
int32_t  pe_wgpu_context_poll_timeout(uint64_t ctx_id, uint64_t submission_idx, uint32_t timeout_ms) { (void)ctx_id; (void)submission_idx; (void)timeout_ms; return -3; }
int32_t  pe_wgpu_context_dx12_removed_reason(uint64_t ctx_id, uint32_t *out_hresult) { (void)ctx_id; if (out_hresult) *out_hresult = 0u; return -3; }
int32_t  pe_wgpu_context_dx12_remove_device(uint64_t ctx_id) { (void)ctx_id; return -3; }
uint64_t pe_wgpu_create_encoder_checked(uint64_t ctx_id) { (void)ctx_id; return 0u; }
void     pe_wgpu_release_encoder(uint64_t enc_raw) { (void)enc_raw; }
int32_t  pe_wgpu_upload_staged(uint64_t ctx_id, uint64_t enc_raw, uint64_t dst_buf_raw, uint64_t dst_offset, const uint8_t *data, size_t len) {
    (void)ctx_id; (void)enc_raw; (void)dst_buf_raw; (void)dst_offset; (void)data; (void)len; return -3;
}
int32_t  pe_wgpu_read_headless_pixels(uint64_t ctx_id, uint8_t *dst, size_t dst_cap, uint32_t *out_w, uint32_t *out_h) {
    (void)ctx_id; (void)dst; (void)dst_cap; if (out_w) *out_w = 0u; if (out_h) *out_h = 0u; return -3;
}
int32_t  pe_wgpu_compile_wgsl(uint64_t ctx_id, const uint8_t *label, size_t label_len, const uint8_t *wgsl, size_t wgsl_len) {
    (void)ctx_id; (void)label; (void)label_len; (void)wgsl; (void)wgsl_len; return -3;
}
int32_t  pe_wgpu_execute_stream(uint64_t ctx_id, const uint32_t *cmds, size_t cmd_words, const uint8_t *payload, size_t payload_bytes, PeWgpuExecReport *out) {
    (void)ctx_id; (void)cmds; (void)cmd_words; (void)payload; (void)payload_bytes; if (out) memset(out, 0, sizeof(*out)); return -3;
}
int64_t  pe_wgpu_take_readback(uint64_t ctx_id, uint32_t req_id, uint8_t *dst, size_t dst_cap) {
    (void)ctx_id; (void)req_id; (void)dst; (void)dst_cap; return -3;
}
void     pe_wgpu_clear_resources(uint64_t ctx_id) { (void)ctx_id; }
void     pe_wgpu_broken_off_listen(void) {}
uint32_t pe_wgpu_broken_off_is_listening(void) { return 0u; }
uint32_t pe_wgpu_broken_off_total(void) { return 0u; }
uint32_t pe_wgpu_broken_off_context_count(uint64_t ctx_id) { (void)ctx_id; return 0u; }
void     pe_wgpu_broken_off_inject_for_test(uint64_t ctx_id, uint32_t count) { (void)ctx_id; (void)count; }
#endif /* PE_WGPU_HAS_NATIVE */

#if !defined(_WIN32)
void     pe_wgpu_dxil_global_stats(PeWgpuDxilStats *out) { if (out) memset(out, 0, sizeof(*out)); }
void     pe_wgpu_dxil_thread_stats(PeWgpuDxilStats *out) { if (out) memset(out, 0, sizeof(*out)); }
uint32_t pe_wgpu_dxil_is_available(void) { return 0u; }
#endif
