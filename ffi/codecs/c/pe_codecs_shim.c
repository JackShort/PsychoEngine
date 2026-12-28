/*
 * pe_codecs_shim.c: Thin C23 wrapper for author-only native codecs:
 *  - Brotli (RFC 7932): upstream `libbrotli` when headers/libs are vendored or installed,
 *    with automatic live fallback to Apple `<compression.h>` `COMPRESSION_BROTLI` on macOS.
 *  - `meshoptimizer`: wired via `__has_include(<meshoptimizer.h>)` for Phase 2 `packages/art`.
 *  - `ufbx`: wired via `__has_include(<ufbx.h>)` for Phase 2 FBX authoring import.
 *  - `miniaudio`: wired via `__has_include(<miniaudio.h>)` for Phase 2 audio decode.
 */

#include "pe_codecs_shim.h"

#include <math.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* Feature detection via __has_include */
#if defined(__has_include) && __has_include(<brotli/encode.h>) && __has_include(<brotli/decode.h>)
#include <brotli/decode.h>
#include <brotli/encode.h>
#if defined(__APPLE__)
/* `optional=` in package.blood only works for ELF. This asks for the libraries here. */
__asm__(".linker_option \"-lbrotlienc\"\n.linker_option \"-lbrotlidec\"");
#endif
#define PE_BROTLI_MODE PE_BROTLI_BACKEND_LIBBROTLI
#elif defined(__APPLE__)
#include <compression.h>
#define PE_BROTLI_MODE PE_BROTLI_BACKEND_APPLE_COMPRESSION
#else
#define PE_BROTLI_MODE PE_BROTLI_BACKEND_NONE
#endif

#if defined(__has_include) && __has_include(<meshoptimizer.h>)
#include <meshoptimizer.h>
#define PE_HAS_MESHOPT 1
#else
#define PE_HAS_MESHOPT 0
#endif

#if defined(__has_include) && __has_include(<ufbx.h>)
#include <ufbx.h>
#define PE_HAS_UFBX 1
#else
#define PE_HAS_UFBX 0
#endif

#if defined(__has_include) && __has_include(<miniaudio.h>)
#define MA_NO_DEVICE_IO
#define MA_NO_THREADING
#define MA_NO_GENERATION
#define MA_NO_RESOURCE_MANAGER
#define MA_NO_NODE_GRAPH
#define MA_NO_ENGINE
#include <miniaudio.h>
#define PE_HAS_MINIAUDIO 1
#else
#define PE_HAS_MINIAUDIO 0
#endif

void pe_codec_caps(PeCodecCaps *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    out->brotli_backend = PE_BROTLI_MODE;
    out->has_meshopt = PE_HAS_MESHOPT;
    out->has_ufbx = PE_HAS_UFBX;
    out->has_miniaudio = PE_HAS_MINIAUDIO;
#if PE_BROTLI_MODE == PE_BROTLI_BACKEND_LIBBROTLI
    out->brotli_max_quality = 11u;
#elif PE_BROTLI_MODE == PE_BROTLI_BACKEND_APPLE_COMPRESSION
    out->brotli_max_quality = 2u; /* Apple COMPRESSION_BROTLI uses fixed fast profile */
#else
    out->brotli_max_quality = 0u;
#endif
#if PE_HAS_MESHOPT
    out->meshopt_abi_version = MESHOPTIMIZER_VERSION;
#endif
#if PE_HAS_UFBX
    out->ufbx_abi_version = UFBX_HEADER_VERSION;
#endif
#if PE_HAS_MINIAUDIO
    out->miniaudio_abi_version = MA_VERSION_MAJOR * 10000u + MA_VERSION_MINOR * 100u + MA_VERSION_REVISION;
#endif
}

void pe_codec_layout_report(PeCodecLayoutReport *out) {
    if (!out) return;
    out->caps_size        = (uint32_t)sizeof(PeCodecCaps);
    out->caps_align       = (uint32_t)_Alignof(PeCodecCaps);
    out->brotli_res_size  = (uint32_t)sizeof(PeBrotliResult);
    out->brotli_res_align = (uint32_t)_Alignof(PeBrotliResult);
    out->simp_spec_size   = (uint32_t)sizeof(PeMeshoptSimplifySpec);
    out->simp_spec_align  = (uint32_t)_Alignof(PeMeshoptSimplifySpec);
    out->simp_res_size    = (uint32_t)sizeof(PeMeshoptSimplifyResult);
    out->simp_res_align   = (uint32_t)_Alignof(PeMeshoptSimplifyResult);
    out->ufbx_opts_size   = (uint32_t)sizeof(PeUfbxLoadOpts);
    out->ufbx_opts_align  = (uint32_t)_Alignof(PeUfbxLoadOpts);
    out->ufbx_info_size   = (uint32_t)sizeof(PeUfbxSceneInfo);
    out->ufbx_info_align  = (uint32_t)_Alignof(PeUfbxSceneInfo);
    out->ma_res_size      = (uint32_t)sizeof(PeMiniaudioDecodeResult);
    out->ma_res_align     = (uint32_t)_Alignof(PeMiniaudioDecodeResult);
}

/* --- Brotli (RFC 7932) --- */

void pe_codec_brotli_compress(
    const uint8_t *src_ptr, uint64_t src_len,
    uint8_t *dst_ptr,       uint64_t dst_len,
    uint32_t quality,
    PeBrotliResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    out->backend = PE_BROTLI_MODE;

    if (!dst_ptr || dst_len == 0) {
        out->status = PE_CODEC_ERR_DST_TOO_SMALL;
        return;
    }
    if (src_len > 0 && !src_ptr) {
        out->status = PE_CODEC_ERR_INVALID_ARG;
        return;
    }
    /* RFC 7932 empty stream: single byte 0x06 (ISLAST=1, ISLASTEMPTY=1) */
    if (src_len == 0) {
#if PE_BROTLI_MODE == PE_BROTLI_BACKEND_NONE
        out->status = PE_CODEC_ERR_UNAVAILABLE;
        return;
#else
        dst_ptr[0] = 0x06u;
        out->written_bytes = 1;
        out->status = PE_CODEC_OK;
        out->quality_used = quality;
        return;
#endif
    }

#if PE_BROTLI_MODE == PE_BROTLI_BACKEND_LIBBROTLI
    int q = (quality > 11u) ? 11 : (int)quality;
    size_t encoded = (size_t)dst_len;
    BROTLI_BOOL ok = BrotliEncoderCompress(
        q, BROTLI_DEFAULT_WINDOW, BROTLI_MODE_GENERIC,
        (size_t)src_len, src_ptr,
        &encoded, dst_ptr
    );
    if (!ok) {
        out->status = PE_CODEC_ERR_DST_TOO_SMALL;
        return;
    }
    out->written_bytes = (uint64_t)encoded;
    out->quality_used = (uint32_t)q;
    out->status = PE_CODEC_OK;
#elif PE_BROTLI_MODE == PE_BROTLI_BACKEND_APPLE_COMPRESSION
    size_t written = compression_encode_buffer(
        dst_ptr, (size_t)dst_len,
        src_ptr, (size_t)src_len,
        NULL, COMPRESSION_BROTLI
    );
    if (written == 0) {
        out->status = PE_CODEC_ERR_DST_TOO_SMALL;
        return;
    }
    out->written_bytes = (uint64_t)written;
    out->quality_used = 2u;
    out->status = PE_CODEC_OK;
#else
    (void)quality;
    out->status = PE_CODEC_ERR_UNAVAILABLE;
#endif
}

void pe_codec_brotli_decompress(
    const uint8_t *src_ptr, uint64_t src_len,
    uint8_t *dst_ptr,       uint64_t dst_len,
    PeBrotliResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    out->backend = PE_BROTLI_MODE;

    if (!src_ptr || src_len == 0) {
        out->status = PE_CODEC_ERR_INVALID_ARG;
        return;
    }
    /* RFC 7932 empty stream 0x06 decodes to 0 bytes cleanly */
    if (src_len == 1 && src_ptr[0] == 0x06u) {
#if PE_BROTLI_MODE == PE_BROTLI_BACKEND_NONE
        out->status = PE_CODEC_ERR_UNAVAILABLE;
        return;
#else
        out->written_bytes = 0;
        out->status = PE_CODEC_OK;
        return;
#endif
    }
    if (!dst_ptr || dst_len == 0) {
        out->status = PE_CODEC_ERR_DST_TOO_SMALL;
        return;
    }

#if PE_BROTLI_MODE == PE_BROTLI_BACKEND_LIBBROTLI
    size_t decoded = (size_t)dst_len;
    BrotliDecoderResult r = BrotliDecoderDecompress((size_t)src_len, src_ptr, &decoded, dst_ptr);
    if (r == BROTLI_DECODER_RESULT_SUCCESS) {
        out->written_bytes = (uint64_t)decoded;
        out->status = PE_CODEC_OK;
    } else if (r == BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT) {
        out->status = PE_CODEC_ERR_DST_TOO_SMALL;
    } else {
        out->status = PE_CODEC_ERR_CORRUPT_DATA;
    }
#elif PE_BROTLI_MODE == PE_BROTLI_BACKEND_APPLE_COMPRESSION
    /* Use streaming API to distinguish DST_TOO_SMALL vs CORRUPT_DATA accurately */
    compression_stream st;
    if (compression_stream_init(&st, COMPRESSION_STREAM_DECODE, COMPRESSION_BROTLI) != COMPRESSION_STATUS_OK) {
        out->status = PE_CODEC_ERR_IO;
        return;
    }
    st.src_ptr = src_ptr;
    st.src_size = (size_t)src_len;
    st.dst_ptr = dst_ptr;
    st.dst_size = (size_t)dst_len;

    compression_status cs = compression_stream_process(&st, COMPRESSION_STREAM_FINALIZE);
    size_t produced = (size_t)dst_len - st.dst_size;
    compression_stream_destroy(&st);

    if (cs == COMPRESSION_STATUS_END) {
        out->written_bytes = (uint64_t)produced;
        out->status = PE_CODEC_OK;
    } else if (cs == COMPRESSION_STATUS_OK && st.dst_size == 0) {
        out->status = PE_CODEC_ERR_DST_TOO_SMALL;
    } else {
        out->status = PE_CODEC_ERR_CORRUPT_DATA;
    }
#else
    out->status = PE_CODEC_ERR_UNAVAILABLE;
#endif
}

/* --- meshoptimizer --- */

uint64_t pe_codec_meshopt_build_meshlets_bound(
    uint64_t index_count,
    uint64_t max_vertices,
    uint64_t max_triangles
) {
#if PE_HAS_MESHOPT
    return (uint64_t)meshopt_buildMeshletsBound(
        (size_t)index_count, (size_t)max_vertices, (size_t)max_triangles);
#else
    if (index_count == 0 || max_vertices < 3 || max_triangles == 0) return 0;
    uint64_t max_verts_conservative = max_vertices - 2;
    uint64_t max_tris_conservative = max_triangles;
    uint64_t meshlet_limit_verts = (index_count + max_verts_conservative - 1) / max_verts_conservative;
    uint64_t meshlet_limit_tris = (index_count / 3 + max_tris_conservative - 1) / max_tris_conservative;
    return meshlet_limit_verts > meshlet_limit_tris ? meshlet_limit_verts : meshlet_limit_tris;
#endif
}

int32_t pe_codec_meshopt_optimize_vertex_cache(
    uint32_t *dst_ptr,       uint64_t dst_len,
    const uint32_t *src_ptr, uint64_t src_len,
    uint64_t vertex_count
) {
    if (!dst_ptr || !src_ptr || dst_len < src_len || (src_len % 3) != 0) {
        return PE_CODEC_ERR_INVALID_ARG;
    }
#if PE_HAS_MESHOPT
    meshopt_optimizeVertexCache(dst_ptr, src_ptr, (size_t)src_len, (size_t)vertex_count);
    return PE_CODEC_OK;
#else
    (void)vertex_count;
    return PE_CODEC_ERR_UNAVAILABLE;
#endif
}

int32_t pe_codec_meshopt_optimize_vertex_cache_fifo(
    uint32_t *dst_ptr,       uint64_t dst_len,
    const uint32_t *src_ptr, uint64_t src_len,
    uint64_t vertex_count,
    uint32_t cache_size
) {
    if (!dst_ptr || !src_ptr || dst_len < src_len || (src_len % 3) != 0 || cache_size == 0) {
        return PE_CODEC_ERR_INVALID_ARG;
    }
#if PE_HAS_MESHOPT
    meshopt_optimizeVertexCacheFifo(dst_ptr, src_ptr, (size_t)src_len, (size_t)vertex_count, cache_size);
    return PE_CODEC_OK;
#else
    (void)vertex_count;
    return PE_CODEC_ERR_UNAVAILABLE;
#endif
}

int32_t pe_codec_meshopt_optimize_overdraw(
    uint32_t *dst_ptr,       uint64_t dst_len,
    const uint32_t *src_ptr, uint64_t src_len,
    const float *pos_ptr,    uint64_t pos_len,
    uint64_t vertex_count,
    uint64_t pos_stride,
    float threshold
) {
    if (!dst_ptr || !src_ptr || !pos_ptr || dst_len < src_len || (src_len % 3) != 0 || pos_stride < 12) {
        return PE_CODEC_ERR_INVALID_ARG;
    }
    (void)pos_len;
#if PE_HAS_MESHOPT
    meshopt_optimizeOverdraw(dst_ptr, src_ptr, (size_t)src_len, pos_ptr, (size_t)vertex_count, (size_t)pos_stride, threshold);
    return PE_CODEC_OK;
#else
    (void)vertex_count; (void)threshold;
    return PE_CODEC_ERR_UNAVAILABLE;
#endif
}

uint64_t pe_codec_meshopt_optimize_vertex_fetch(
    uint8_t *dst_verts_ptr,       uint64_t dst_verts_len,
    uint32_t *indices_ptr,        uint64_t indices_len,
    const uint8_t *src_verts_ptr, uint64_t src_verts_len,
    uint64_t vertex_count,
    uint64_t vertex_size
) {
    if (!dst_verts_ptr || !indices_ptr || !src_verts_ptr || vertex_size == 0
        || dst_verts_len < vertex_count * vertex_size || src_verts_len < vertex_count * vertex_size) {
        return 0;
    }
#if PE_HAS_MESHOPT
    return (uint64_t)meshopt_optimizeVertexFetch(
        dst_verts_ptr, indices_ptr, (size_t)indices_len, src_verts_ptr, (size_t)vertex_count, (size_t)vertex_size);
#else
    return 0;
#endif
}

uint64_t pe_codec_meshopt_encode_vertex_buffer(
    uint8_t *dst_ptr,       uint64_t dst_len,
    const uint8_t *src_ptr, uint64_t src_len,
    uint64_t vertex_count,
    uint64_t vertex_size
) {
    if (!dst_ptr || !src_ptr || vertex_size == 0 || src_len < vertex_count * vertex_size) {
        return 0;
    }
#if PE_HAS_MESHOPT
    return (uint64_t)meshopt_encodeVertexBuffer(
        dst_ptr, (size_t)dst_len, src_ptr, (size_t)vertex_count, (size_t)vertex_size);
#else
    (void)dst_len;
    return 0;
#endif
}

int32_t pe_codec_meshopt_decode_vertex_buffer(
    uint8_t *dst_ptr,       uint64_t dst_len,
    uint64_t vertex_count,
    uint64_t vertex_size,
    const uint8_t *src_ptr, uint64_t src_len
) {
    if (!dst_ptr || !src_ptr || vertex_size == 0 || dst_len < vertex_count * vertex_size) {
        return PE_CODEC_ERR_INVALID_ARG;
    }
#if PE_HAS_MESHOPT
    int rc = meshopt_decodeVertexBuffer(
        dst_ptr, (size_t)vertex_count, (size_t)vertex_size, src_ptr, (size_t)src_len);
    return (rc == 0) ? PE_CODEC_OK : PE_CODEC_ERR_CORRUPT_DATA;
#else
    (void)src_len;
    return PE_CODEC_ERR_UNAVAILABLE;
#endif
}

uint64_t pe_codec_meshopt_encode_index_sequence(
    uint8_t *dst_ptr,        uint64_t dst_len,
    const uint32_t *src_ptr, uint64_t src_len
) {
    if (!dst_ptr || !src_ptr || dst_len == 0) return 0;
#if PE_HAS_MESHOPT
    return (uint64_t)meshopt_encodeIndexSequence(dst_ptr, (size_t)dst_len, src_ptr, (size_t)src_len);
#else
    return 0;
#endif
}

int32_t pe_codec_meshopt_decode_index_sequence(
    uint8_t *dst_ptr,       uint64_t dst_len,
    uint64_t index_count,
    uint64_t index_size,
    const uint8_t *src_ptr, uint64_t src_len
) {
    if (!dst_ptr || !src_ptr || (index_size != 2 && index_size != 4) || dst_len < index_count * index_size) {
        return PE_CODEC_ERR_INVALID_ARG;
    }
#if PE_HAS_MESHOPT
    int rc = meshopt_decodeIndexSequence(
        dst_ptr, (size_t)index_count, (size_t)index_size, src_ptr, (size_t)src_len);
    return (rc == 0) ? PE_CODEC_OK : PE_CODEC_ERR_CORRUPT_DATA;
#else
    (void)src_len;
    return PE_CODEC_ERR_UNAVAILABLE;
#endif
}

int32_t pe_codec_meshopt_decode_index_buffer(
    uint8_t *dst_ptr,       uint64_t dst_len,
    uint64_t index_count,
    uint64_t index_size,
    const uint8_t *src_ptr, uint64_t src_len
) {
    if (!dst_ptr || !src_ptr || (index_size != 2 && index_size != 4)
        || (index_count % 3) != 0 || dst_len < index_count * index_size) {
        return PE_CODEC_ERR_INVALID_ARG;
    }
#if PE_HAS_MESHOPT
    int rc = meshopt_decodeIndexBuffer(
        dst_ptr, (size_t)index_count, (size_t)index_size, src_ptr, (size_t)src_len);
    return (rc == 0) ? PE_CODEC_OK : PE_CODEC_ERR_CORRUPT_DATA;
#else
    (void)src_len;
    return PE_CODEC_ERR_UNAVAILABLE;
#endif
}

int32_t pe_codec_meshopt_decode_filter_oct(uint8_t *buf_ptr, uint64_t buf_len, uint64_t count, uint64_t stride) {
    if (!buf_ptr || (stride != 4 && stride != 8) || buf_len < count * stride) return PE_CODEC_ERR_INVALID_ARG;
#if PE_HAS_MESHOPT
    meshopt_decodeFilterOct(buf_ptr, (size_t)count, (size_t)stride);
    return PE_CODEC_OK;
#else
    return PE_CODEC_ERR_UNAVAILABLE;
#endif
}

int32_t pe_codec_meshopt_decode_filter_quat(uint8_t *buf_ptr, uint64_t buf_len, uint64_t count, uint64_t stride) {
    if (!buf_ptr || stride != 8 || buf_len < count * stride) return PE_CODEC_ERR_INVALID_ARG;
#if PE_HAS_MESHOPT
    meshopt_decodeFilterQuat(buf_ptr, (size_t)count, (size_t)stride);
    return PE_CODEC_OK;
#else
    return PE_CODEC_ERR_UNAVAILABLE;
#endif
}

int32_t pe_codec_meshopt_decode_filter_exp(uint8_t *buf_ptr, uint64_t buf_len, uint64_t count, uint64_t stride) {
    if (!buf_ptr || stride == 0 || (stride % 4) != 0 || buf_len < count * stride) return PE_CODEC_ERR_INVALID_ARG;
#if PE_HAS_MESHOPT
    meshopt_decodeFilterExp(buf_ptr, (size_t)count, (size_t)stride);
    return PE_CODEC_OK;
#else
    return PE_CODEC_ERR_UNAVAILABLE;
#endif
}

void pe_codec_meshopt_simplify_with_attributes(
    uint32_t *dst_ptr,          uint64_t dst_len,
    const uint32_t *idx_ptr,    uint64_t idx_len,
    const float *pos_ptr,       uint64_t pos_len,
    const float *attr_ptr,      uint64_t attr_len,
    const float *weight_ptr,    uint64_t weight_len,
    const uint8_t *locks_ptr,   uint64_t locks_len,
    const PeMeshoptSimplifySpec *spec,
    PeMeshoptSimplifyResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (!dst_ptr || !idx_ptr || !pos_ptr || !spec || dst_len < idx_len || (idx_len % 3) != 0) {
        out->status = PE_CODEC_ERR_INVALID_ARG;
        return;
    }
#if PE_HAS_MESHOPT
    float result_error = 0.0f;
    size_t out_n = meshopt_simplifyWithAttributes(
        dst_ptr,
        idx_ptr,
        (size_t)idx_len,
        pos_ptr,
        (size_t)spec->vertex_count,
        (size_t)spec->vertex_stride,
        (attr_len > 0) ? attr_ptr : NULL,
        (attr_len > 0 && spec->vertex_count > 0) ? (size_t)((attr_len * sizeof(float)) / spec->vertex_count) : 0,
        (weight_len > 0) ? weight_ptr : NULL,
        (size_t)spec->attribute_count,
        (locks_len >= spec->vertex_count) ? locks_ptr : NULL,
        (size_t)spec->target_index_count,
        spec->target_error,
        spec->options,
        &result_error
    );
    out->out_index_count = (uint32_t)out_n;
    out->result_error = result_error;
    out->status = PE_CODEC_OK;
    (void)pos_len;
#else
    (void)pos_len; (void)attr_ptr; (void)attr_len;
    (void)weight_ptr; (void)weight_len; (void)locks_ptr; (void)locks_len;
    out->status = PE_CODEC_ERR_UNAVAILABLE;
#endif
}

/* --- ufbx --- */

void pe_codec_ufbx_load_memory(
    const uint8_t *data_ptr, uint64_t data_len,
    const PeUfbxLoadOpts *opts,
    PeUfbxSceneInfo *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (!data_ptr || data_len == 0 || !opts) {
        out->status = PE_CODEC_ERR_INVALID_ARG;
        return;
    }
#if PE_HAS_UFBX
    ufbx_load_opts uopts;
    memset(&uopts, 0, sizeof(uopts));
    uopts.generate_missing_normals = opts->generate_missing_normals != 0;
    uopts.ignore_missing_external_files = opts->load_external_files == 0;
    uopts.target_unit_meters = opts->target_unit_cm ? 0.01f : 1.0f;
    ufbx_error err;
    ufbx_scene *scene = ufbx_load_memory(data_ptr, (size_t)data_len, &uopts, &err);
    if (!scene) {
        out->status = PE_CODEC_ERR_CORRUPT_DATA;
        return;
    }
    out->scene_handle = (uint64_t)(uintptr_t)scene;
    out->node_count = (uint32_t)scene->nodes.count;
    out->mesh_count = (uint32_t)scene->meshes.count;
    out->material_count = (uint32_t)scene->materials.count;
    out->anim_stack_count = (uint32_t)scene->anim_stacks.count;
    out->unit_meters = (float)scene->settings.unit_meters;
    out->status = PE_CODEC_OK;
#else
    out->status = PE_CODEC_ERR_UNAVAILABLE;
#endif
}

void pe_codec_ufbx_free_scene(uint64_t scene_handle) {
#if PE_HAS_UFBX
    if (scene_handle != 0) ufbx_free_scene((ufbx_scene *)(uintptr_t)scene_handle);
#else
    (void)scene_handle;
#endif
}

#if PE_HAS_UFBX
typedef struct PeGrowBuf {
    uint8_t *data;
    size_t   len;
    size_t   cap;
    int      oom;
} PeGrowBuf;

static void pgb_reserve(PeGrowBuf *b, size_t add) {
    if (b->oom) return;
    if (add > SIZE_MAX - b->len) { b->oom = 1; return; }
    size_t need = b->len + add;
    if (need <= b->cap) return;
    size_t next = b->cap ? b->cap * 2 : 4096;
    while (next < need) {
        if (next > SIZE_MAX / 2) { next = need; break; }
        next *= 2;
    }
    uint8_t *p = (uint8_t *)realloc(b->data, next);
    if (!p) { b->oom = 1; return; }
    b->data = p;
    b->cap = next;
}

static void pgb_bytes(PeGrowBuf *b, const void *src, size_t n) {
    if (n == 0) return;
    pgb_reserve(b, n);
    if (b->oom) return;
    memcpy(b->data + b->len, src, n);
    b->len += n;
}

static void pgb_u8(PeGrowBuf *b, uint8_t v) { pgb_bytes(b, &v, 1); }
static void pgb_u16(PeGrowBuf *b, uint16_t v) {
    uint8_t tmp[2] = { (uint8_t)(v & 0xffu), (uint8_t)((v >> 8) & 0xffu) };
    pgb_bytes(b, tmp, 2);
}
static void pgb_u32(PeGrowBuf *b, uint32_t v) {
    uint8_t tmp[4] = {
        (uint8_t)(v & 0xffu), (uint8_t)((v >> 8) & 0xffu),
        (uint8_t)((v >> 16) & 0xffu), (uint8_t)((v >> 24) & 0xffu)
    };
    pgb_bytes(b, tmp, 4);
}
static void pgb_i32(PeGrowBuf *b, int32_t v) { pgb_u32(b, (uint32_t)v); }
static void pgb_f32(PeGrowBuf *b, float v) {
    uint32_t bits = 0;
    memcpy(&bits, &v, 4);
    pgb_u32(b, bits);
}
static void pgb_str(PeGrowBuf *b, const char *s, size_t n) {
    pgb_u32(b, (uint32_t)n);
    if (n > 0 && s) pgb_bytes(b, s, n);
}
static void pgb_mat4(PeGrowBuf *b, ufbx_matrix m) {
    /* Column-major 4x4 matching glam::Mat4 */
    pgb_f32(b, (float)m.m00); pgb_f32(b, (float)m.m10); pgb_f32(b, (float)m.m20); pgb_f32(b, 0.0f);
    pgb_f32(b, (float)m.m01); pgb_f32(b, (float)m.m11); pgb_f32(b, (float)m.m21); pgb_f32(b, 0.0f);
    pgb_f32(b, (float)m.m02); pgb_f32(b, (float)m.m12); pgb_f32(b, (float)m.m22); pgb_f32(b, 0.0f);
    pgb_f32(b, (float)m.m03); pgb_f32(b, (float)m.m13); pgb_f32(b, (float)m.m23); pgb_f32(b, 1.0f);
}

typedef struct PeUfbxNodeWalk {
    const ufbx_node **nodes;
    int32_t          *parents;
    int32_t          *typed_to_idx;
    size_t            count;
    size_t            cap;
    size_t            max_typed;
} PeUfbxNodeWalk;

static void ufbx_walk_dfs(PeUfbxNodeWalk *w, const ufbx_node *n, int32_t parent_idx, int depth) {
    if (!n || depth > 512 || w->count >= w->cap) return;
    int32_t my_idx = (int32_t)w->count++;
    w->nodes[my_idx] = n;
    w->parents[my_idx] = parent_idx;
    if (n->typed_id < w->max_typed) {
        w->typed_to_idx[n->typed_id] = my_idx;
    }
    for (size_t i = 0; i < n->children.count; i++) {
        ufbx_walk_dfs(w, n->children.data[i], my_idx, depth + 1);
    }
}

/* Progressive blend shape interpolation matching origin/main fbx_morph.rs::effective */
static void ufbx_effective_weights(const double *keys, size_t n, double weight, float *dst) {
    for (size_t i = 0; i < n; i++) dst[i] = 0.0f;
    if (n == 0 || weight == 0.0) return;
    if (n == 1) {
        double k = keys[0];
        dst[0] = (fabs(k) > 1e-12) ? (float)(weight / k) : (float)weight;
        return;
    }
    if (weight > 0.0) {
        size_t pos_idx[256];
        size_t pn = 0;
        for (size_t i = 0; i < n && pn < 256; i++) {
            if (keys[i] > 0.0) pos_idx[pn++] = i;
        }
        if (pn == 0) return;
        for (size_t i = 0; i < pn; i++) {
            double hi = keys[pos_idx[i]];
            double lo = (i == 0) ? 0.0 : keys[pos_idx[i - 1]];
            if (weight <= hi || i + 1 == pn) {
                double span = hi - lo;
                double t = (fabs(span) > 1e-12) ? (weight - lo) / span : 1.0;
                dst[pos_idx[i]] = (float)t;
                if (i > 0) dst[pos_idx[i - 1]] = (float)(1.0 - t);
                return;
            }
        }
    } else {
        size_t neg_idx[256];
        size_t nn = 0;
        for (size_t i = n; i > 0 && nn < 256; i--) {
            if (keys[i - 1] < 0.0) neg_idx[nn++] = i - 1;
        }
        if (nn == 0) return;
        for (size_t i = 0; i < nn; i++) {
            double hi = keys[neg_idx[i]];
            double lo = (i == 0) ? 0.0 : keys[neg_idx[i - 1]];
            if (weight >= hi || i + 1 == nn) {
                double span = hi - lo;
                double t = (fabs(span) > 1e-12) ? (weight - lo) / span : 1.0;
                dst[neg_idx[i]] = (float)t;
                if (i > 0) dst[neg_idx[i - 1]] = (float)(1.0 - t);
                return;
            }
        }
    }
}
#endif

void pe_codec_ufbx_extract_scene(
    const uint8_t *data_ptr, uint64_t data_len,
    uint32_t fps,
    PeUfbxExtractResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (!data_ptr || data_len == 0) {
        out->status = PE_CODEC_ERR_INVALID_ARG;
        return;
    }
#if PE_HAS_UFBX
    uint32_t sample_fps = (fps >= 1 && fps <= 120) ? fps : 30u;
    ufbx_load_opts uopts;
    memset(&uopts, 0, sizeof(uopts));
    uopts.target_axes = ufbx_axes_right_handed_y_up;
    uopts.target_unit_meters = 1.0;
    uopts.ignore_embedded = true;
    uopts.load_external_files = false;
    uopts.ignore_missing_external_files = true;
    uopts.generate_missing_normals = true;
    uopts.normalize_normals = true;
    uopts.clean_skin_weights = true;
    uopts.node_depth_limit = 512;
    uopts.file_format = UFBX_FILE_FORMAT_FBX;
    uopts.temp_allocator.memory_limit = 512u * 1024u * 1024u;
    uopts.result_allocator.memory_limit = 512u * 1024u * 1024u;

    ufbx_error err;
    ufbx_scene *scene = ufbx_load_memory(data_ptr, (size_t)data_len, &uopts, &err);
    if (!scene) {
        out->status = PE_CODEC_ERR_CORRUPT_DATA;
        return;
    }
    if (scene->nodes.count > 65536 || scene->meshes.count > 65536) {
        ufbx_free_scene(scene);
        out->status = PE_CODEC_ERR_CORRUPT_DATA;
        return;
    }

    /* 1. Walk node hierarchy DFS starting from root_node */
    size_t max_nodes = scene->nodes.count + 1;
    PeUfbxNodeWalk walk;
    walk.nodes = (const ufbx_node **)calloc(max_nodes, sizeof(const ufbx_node *));
    walk.parents = (int32_t *)calloc(max_nodes, sizeof(int32_t));
    walk.max_typed = max_nodes + 16;
    walk.typed_to_idx = (int32_t *)malloc(walk.max_typed * sizeof(int32_t));
    walk.count = 0;
    walk.cap = max_nodes;
    if (!walk.nodes || !walk.parents || !walk.typed_to_idx) {
        free(walk.nodes); free(walk.parents); free(walk.typed_to_idx);
        ufbx_free_scene(scene);
        out->status = PE_CODEC_ERR_IO;
        return;
    }
    for (size_t i = 0; i < walk.max_typed; i++) walk.typed_to_idx[i] = -1;
    if (scene->root_node) {
        ufbx_walk_dfs(&walk, scene->root_node, -1, 0);
    }

    /* Map material typed_id -> mat_idx */
    size_t mat_count = scene->materials.count;
    int32_t *mat_typed_to_idx = (int32_t *)malloc((mat_count + 16) * sizeof(int32_t));
    if (mat_typed_to_idx) {
        for (size_t i = 0; i < mat_count + 16; i++) mat_typed_to_idx[i] = -1;
        for (size_t i = 0; i < mat_count; i++) {
            uint32_t tid = scene->materials.data[i]->typed_id;
            if (tid < mat_count + 16) mat_typed_to_idx[tid] = (int32_t)i;
        }
    }

    /* Collect skins (one per mesh node that has skin_deformers) */
    const ufbx_skin_deformer **skins = (const ufbx_skin_deformer **)calloc(walk.count + 1, sizeof(const ufbx_skin_deformer *));
    int32_t *node_skin_idx = (int32_t *)malloc((walk.count + 1) * sizeof(int32_t));
    size_t skin_count = 0;
    size_t total_mesh_parts = 0;
    for (size_t ni = 0; ni < walk.count; ni++) {
        node_skin_idx[ni] = -1;
        const ufbx_node *n = walk.nodes[ni];
        if (!n->mesh || n->mesh->num_triangles == 0) continue;
        if (n->mesh->skin_deformers.count > 0) {
            const ufbx_skin_deformer *sd = n->mesh->skin_deformers.data[0];
            if (sd->clusters.count > 0) {
                node_skin_idx[ni] = (int32_t)skin_count;
                skins[skin_count++] = sd;
            }
        }
        size_t np = n->mesh->material_parts.count;
        if (np == 0) {
            total_mesh_parts += 1;
        } else {
            for (size_t pi = 0; pi < np; pi++) {
                if (n->mesh->material_parts.data[pi].num_triangles > 0) total_mesh_parts += 1;
            }
        }
    }

    PeGrowBuf b = { NULL, 0, 0, 0 };
    pgb_bytes(&b, "UFBX", 4);
    pgb_u32(&b, 1u);
    pgb_u32(&b, (uint32_t)walk.count);
    pgb_u32(&b, (uint32_t)mat_count);
    pgb_u32(&b, (uint32_t)total_mesh_parts);
    pgb_u32(&b, (uint32_t)skin_count);
    pgb_u32(&b, (uint32_t)scene->anim_stacks.count);

    /* Materials */
    for (size_t mi = 0; mi < mat_count; mi++) {
        const ufbx_material *m = scene->materials.data[mi];
        pgb_str(&b, m->name.data, m->name.length);
        float bc[4] = { 0.8f, 0.8f, 0.8f, 1.0f };
        if (m->pbr.base_color.has_value) {
            bc[0] = (float)m->pbr.base_color.value_vec4.x;
            bc[1] = (float)m->pbr.base_color.value_vec4.y;
            bc[2] = (float)m->pbr.base_color.value_vec4.z;
        } else if (m->fbx.diffuse_color.has_value) {
            bc[0] = (float)m->fbx.diffuse_color.value_vec4.x;
            bc[1] = (float)m->fbx.diffuse_color.value_vec4.y;
            bc[2] = (float)m->fbx.diffuse_color.value_vec4.z;
        }
        float opacity = 1.0f;
        if (m->pbr.opacity.has_value) opacity = (float)m->pbr.opacity.value_vec4.x;
        else if (m->fbx.transparency_factor.has_value) opacity = 1.0f - (float)m->fbx.transparency_factor.value_vec4.x;
        if (opacity < 0.0f) opacity = 0.0f;
        if (opacity > 1.0f) opacity = 1.0f;
        bc[3] = opacity;
        float metallic = m->pbr.metalness.has_value ? (float)m->pbr.metalness.value_vec4.x : 0.0f;
        float roughness = 0.55f;
        if (m->pbr.roughness.has_value) {
            roughness = (float)m->pbr.roughness.value_vec4.x;
            if (m->features.roughness_as_glossiness.enabled) roughness = 1.0f - roughness;
        } else if (m->fbx.specular_exponent.has_value) {
            double ns = m->fbx.specular_exponent.value_vec4.x;
            if (ns < 0.0) ns = 0.0;
            if (ns > 1000.0) ns = 1000.0;
            roughness = (float)(1.0 - sqrt(ns / 1000.0));
        }
        float em[3] = { 0.0f, 0.0f, 0.0f };
        if (m->pbr.emission_color.has_value) {
            float ef = m->pbr.emission_factor.has_value ? (float)m->pbr.emission_factor.value_vec4.x : 1.0f;
            em[0] = (float)m->pbr.emission_color.value_vec4.x * ef;
            em[1] = (float)m->pbr.emission_color.value_vec4.y * ef;
            em[2] = (float)m->pbr.emission_color.value_vec4.z * ef;
        }
        float ior = m->pbr.specular_ior.has_value ? (float)m->pbr.specular_ior.value_vec4.x : 1.5f;
        float trans = m->pbr.transmission_factor.has_value ? (float)m->pbr.transmission_factor.value_vec4.x : 0.0f;
        float coat = m->pbr.coat_factor.has_value ? (float)m->pbr.coat_factor.value_vec4.x : 0.0f;
        float nscale = m->fbx.bump_factor.has_value ? (float)m->fbx.bump_factor.value_vec4.x : 1.0f;
        uint8_t ds = m->features.double_sided.enabled ? 1u : 0u;
        uint8_t am = (opacity < 0.999f) ? 2u : 0u;
        for (int k = 0; k < 4; k++) pgb_f32(&b, bc[k]);
        pgb_f32(&b, metallic);
        pgb_f32(&b, roughness);
        for (int k = 0; k < 3; k++) pgb_f32(&b, em[k]);
        pgb_f32(&b, ior);
        pgb_f32(&b, trans);
        pgb_f32(&b, coat);
        pgb_f32(&b, nscale);
        pgb_u8(&b, ds);
        pgb_u8(&b, am);
    }

    /* Nodes */
    for (size_t ni = 0; ni < walk.count; ni++) {
        const ufbx_node *n = walk.nodes[ni];
        pgb_str(&b, n->name.data, n->name.length);
        pgb_i32(&b, walk.parents[ni]);
        pgb_f32(&b, (float)n->local_transform.translation.x);
        pgb_f32(&b, (float)n->local_transform.translation.y);
        pgb_f32(&b, (float)n->local_transform.translation.z);
        pgb_f32(&b, (float)n->local_transform.rotation.x);
        pgb_f32(&b, (float)n->local_transform.rotation.y);
        pgb_f32(&b, (float)n->local_transform.rotation.z);
        pgb_f32(&b, (float)n->local_transform.rotation.w);
        pgb_f32(&b, (float)n->local_transform.scale.x);
        pgb_f32(&b, (float)n->local_transform.scale.y);
        pgb_f32(&b, (float)n->local_transform.scale.z);
        pgb_mat4(&b, n->geometry_to_node);
    }

    /* Skins */
    for (size_t si = 0; si < skin_count; si++) {
        const ufbx_skin_deformer *sd = skins[si];
        pgb_str(&b, sd->name.data, sd->name.length);
        uint32_t jc = (uint32_t)sd->clusters.count;
        pgb_u32(&b, jc);
        for (size_t ci = 0; ci < sd->clusters.count; ci++) {
            const ufbx_skin_cluster *cl = sd->clusters.data[ci];
            uint32_t jnode = 0;
            if (cl->bone_node && cl->bone_node->typed_id < walk.max_typed && walk.typed_to_idx[cl->bone_node->typed_id] >= 0) {
                jnode = (uint32_t)walk.typed_to_idx[cl->bone_node->typed_id];
            }
            pgb_u32(&b, jnode);
        }
        for (size_t ci = 0; ci < sd->clusters.count; ci++) {
            pgb_mat4(&b, sd->clusters.data[ci]->geometry_to_bone);
        }
    }

    /* Meshes (split by material_part, preserving blend shapes & skinning) */
    for (size_t ni = 0; ni < walk.count; ni++) {
        const ufbx_node *n = walk.nodes[ni];
        const ufbx_mesh *mesh = n->mesh;
        if (!mesh || mesh->num_triangles == 0) continue;

        const ufbx_skin_deformer *sd = (node_skin_idx[ni] >= 0) ? skins[node_skin_idx[ni]] : NULL;
        size_t max_tri_idx = (mesh->max_face_triangles > 0 ? mesh->max_face_triangles : 1) * 3;
        uint32_t *tri_tmp = (uint32_t *)malloc(max_tri_idx * sizeof(uint32_t));
        if (!tri_tmp) { b.oom = 1; break; }

        /* Gather blend shape targets across all blend deformers */
        typedef struct PeBlendSlot {
            const ufbx_blend_shape *shape;
            const char *name;
            size_t name_len;
            float rest_weight;
        } PeBlendSlot;
        PeBlendSlot blend_slots[256];
        size_t blend_count = 0;
        for (size_t bdi = 0; bdi < mesh->blend_deformers.count; bdi++) {
            const ufbx_blend_deformer *bd = mesh->blend_deformers.data[bdi];
            for (size_t bci = 0; bci < bd->channels.count; bci++) {
                const ufbx_blend_channel *bc = bd->channels.data[bci];
                if (bc->keyframes.count > 0) {
                    double keys[256];
                    float eff[256];
                    size_t kn = bc->keyframes.count < 256 ? bc->keyframes.count : 256;
                    for (size_t ki = 0; ki < kn; ki++) keys[ki] = bc->keyframes.data[ki].target_weight;
                    ufbx_effective_weights(keys, kn, bc->weight, eff);
                    for (size_t ki = 0; ki < kn && blend_count < 256; ki++) {
                        const ufbx_blend_shape *sh = bc->keyframes.data[ki].shape;
                        if (!sh) continue;
                        const char *nm = (kn == 1 && bc->name.length > 0) ? bc->name.data : sh->name.data;
                        size_t nml = (kn == 1 && bc->name.length > 0) ? bc->name.length : sh->name.length;
                        blend_slots[blend_count].shape = sh;
                        blend_slots[blend_count].name = nm;
                        blend_slots[blend_count].name_len = nml;
                        blend_slots[blend_count].rest_weight = eff[ki];
                        blend_count++;
                    }
                } else if (bc->target_shape && blend_count < 256) {
                    blend_slots[blend_count].shape = bc->target_shape;
                    blend_slots[blend_count].name = bc->name.length > 0 ? bc->name.data : bc->target_shape->name.data;
                    blend_slots[blend_count].name_len = bc->name.length > 0 ? bc->name.length : bc->target_shape->name.length;
                    blend_slots[blend_count].rest_weight = (float)bc->weight;
                    blend_count++;
                }
            }
        }

        size_t num_parts = mesh->material_parts.count;
        size_t iter_parts = (num_parts == 0) ? 1 : num_parts;
        for (size_t pi = 0; pi < iter_parts; pi++) {
            size_t part_tris = (num_parts == 0) ? mesh->num_triangles : mesh->material_parts.data[pi].num_triangles;
            if (part_tris == 0) continue;

            int32_t mat_idx = -1;
            if (num_parts > 0) {
                uint32_t mslot = mesh->material_parts.data[pi].index;
                const ufbx_material *m = NULL;
                if (mslot < n->materials.count) m = n->materials.data[mslot];
                else if (mslot < mesh->materials.count) m = mesh->materials.data[mslot];
                if (m && mat_typed_to_idx && m->typed_id < mat_count + 16) {
                    mat_idx = mat_typed_to_idx[m->typed_id];
                }
            }

            /* Collect all triangulated corner indices for this part */
            size_t face_count = (num_parts == 0) ? mesh->faces.count : mesh->material_parts.data[pi].face_indices.count;
            uint32_t *corners = (uint32_t *)malloc((part_tris * 3 + 16) * sizeof(uint32_t));
            size_t corner_len = 0;
            if (!corners) { b.oom = 1; break; }
            for (size_t fi = 0; fi < face_count; fi++) {
                uint32_t face_id = (num_parts == 0) ? (uint32_t)fi : mesh->material_parts.data[pi].face_indices.data[fi];
                if (face_id >= mesh->faces.count) continue;
                ufbx_face face = mesh->faces.data[face_id];
                if (face.num_indices < 3) continue;
                uint32_t ntris = ufbx_triangulate_face(tri_tmp, max_tri_idx, mesh, face);
                for (uint32_t k = 0; k < ntris * 3 && corner_len < part_tris * 3; k++) {
                    corners[corner_len++] = tri_tmp[k];
                }
            }

            uint32_t flags = 0;
            if (mesh->vertex_uv.exists) flags |= 1u;
            if (mesh->vertex_color.exists) flags |= 2u;
            if (sd != NULL) flags |= 4u;

            pgb_str(&b, mesh->name.data, mesh->name.length);
            pgb_i32(&b, (int32_t)ni);
            pgb_i32(&b, node_skin_idx[ni]);
            pgb_i32(&b, mat_idx);
            pgb_u32(&b, (uint32_t)corner_len);
            pgb_u32(&b, (uint32_t)corner_len);
            pgb_u32(&b, flags);

            /* Positions */
            for (size_t ci = 0; ci < corner_len; ci++) {
                ufbx_vec3 p = ufbx_get_vertex_vec3(&mesh->vertex_position, corners[ci]);
                pgb_f32(&b, (float)p.x); pgb_f32(&b, (float)p.y); pgb_f32(&b, (float)p.z);
            }
            /* Normals */
            for (size_t ci = 0; ci < corner_len; ci++) {
                ufbx_vec3 nv = { .x = 0.0, .y = 1.0, .z = 0.0 };
                if (mesh->vertex_normal.exists) {
                    nv = ufbx_get_vertex_vec3(&mesh->vertex_normal, corners[ci]);
                }
                pgb_f32(&b, (float)nv.x); pgb_f32(&b, (float)nv.y); pgb_f32(&b, (float)nv.z);
            }
            /* UV0 (V-flipped to glTF convention) */
            if (flags & 1u) {
                for (size_t ci = 0; ci < corner_len; ci++) {
                    ufbx_vec2 uv = ufbx_get_vertex_vec2(&mesh->vertex_uv, corners[ci]);
                    pgb_f32(&b, (float)uv.x); pgb_f32(&b, (float)(1.0 - uv.y));
                }
            }
            /* Colors */
            if (flags & 2u) {
                for (size_t ci = 0; ci < corner_len; ci++) {
                    ufbx_vec4 c = ufbx_get_vertex_vec4(&mesh->vertex_color, corners[ci]);
                    double vals[4] = { c.x, c.y, c.z, c.w };
                    for (int k = 0; k < 4; k++) {
                        double v = vals[k] < 0.0 ? 0.0 : (vals[k] > 1.0 ? 1.0 : vals[k]);
                        pgb_u8(&b, (uint8_t)lround(v * 255.0));
                    }
                }
            }
            /* Skinning (top 4 sorted weights from ufbx_skin_deformer) */
            if (flags & 4u) {
                for (size_t ci = 0; ci < corner_len; ci++) {
                    uint32_t vtx = mesh->vertex_indices.data[corners[ci]];
                    uint16_t js[4] = { 0, 0, 0, 0 };
                    if (vtx < sd->vertices.count) {
                        ufbx_skin_vertex sv = sd->vertices.data[vtx];
                        size_t nw = sv.num_weights < 4 ? sv.num_weights : 4;
                        for (size_t k = 0; k < nw; k++) {
                            js[k] = (uint16_t)sd->weights.data[sv.weight_begin + k].cluster_index;
                        }
                    }
                    for (int k = 0; k < 4; k++) pgb_u16(&b, js[k]);
                }
                for (size_t ci = 0; ci < corner_len; ci++) {
                    uint32_t vtx = mesh->vertex_indices.data[corners[ci]];
                    float ws[4] = { 0.0f, 0.0f, 0.0f, 0.0f };
                    if (vtx < sd->vertices.count) {
                        ufbx_skin_vertex sv = sd->vertices.data[vtx];
                        size_t nw = sv.num_weights < 4 ? sv.num_weights : 4;
                        for (size_t k = 0; k < nw; k++) {
                            ws[k] = (float)sd->weights.data[sv.weight_begin + k].weight;
                        }
                    }
                    for (int k = 0; k < 4; k++) pgb_f32(&b, ws[k]);
                }
            }
            /* Indices */
            for (size_t ci = 0; ci < corner_len; ci++) pgb_u32(&b, (uint32_t)ci);

            /* Blend shape morph targets */
            pgb_u32(&b, (uint32_t)blend_count);
            if (blend_count > 0) {
                float *v_pos = (float *)calloc(mesh->num_vertices * 3 + 3, sizeof(float));
                float *v_nrm = (float *)calloc(mesh->num_vertices * 3 + 3, sizeof(float));
                for (size_t ti = 0; ti < blend_count; ti++) {
                    const ufbx_blend_shape *sh = blend_slots[ti].shape;
                    pgb_str(&b, blend_slots[ti].name, blend_slots[ti].name_len);
                    pgb_f32(&b, blend_slots[ti].rest_weight);
                    memset(v_pos, 0, mesh->num_vertices * 3 * sizeof(float));
                    memset(v_nrm, 0, mesh->num_vertices * 3 * sizeof(float));
                    for (size_t oi = 0; oi < sh->num_offsets; oi++) {
                        uint32_t vid = sh->offset_vertices.data[oi];
                        if (vid >= mesh->num_vertices) continue;
                        if (oi < sh->position_offsets.count) {
                            v_pos[vid * 3 + 0] = (float)sh->position_offsets.data[oi].x;
                            v_pos[vid * 3 + 1] = (float)sh->position_offsets.data[oi].y;
                            v_pos[vid * 3 + 2] = (float)sh->position_offsets.data[oi].z;
                        }
                        if (oi < sh->normal_offsets.count) {
                            v_nrm[vid * 3 + 0] = (float)sh->normal_offsets.data[oi].x;
                            v_nrm[vid * 3 + 1] = (float)sh->normal_offsets.data[oi].y;
                            v_nrm[vid * 3 + 2] = (float)sh->normal_offsets.data[oi].z;
                        }
                    }
                    for (size_t ci = 0; ci < corner_len; ci++) {
                        uint32_t vtx = mesh->vertex_indices.data[corners[ci]];
                        pgb_f32(&b, v_pos[vtx * 3 + 0]);
                        pgb_f32(&b, v_pos[vtx * 3 + 1]);
                        pgb_f32(&b, v_pos[vtx * 3 + 2]);
                    }
                    for (size_t ci = 0; ci < corner_len; ci++) {
                        uint32_t vtx = mesh->vertex_indices.data[corners[ci]];
                        pgb_f32(&b, v_nrm[vtx * 3 + 0]);
                        pgb_f32(&b, v_nrm[vtx * 3 + 1]);
                        pgb_f32(&b, v_nrm[vtx * 3 + 2]);
                    }
                }
                free(v_pos);
                free(v_nrm);
            }
            free(corners);
        }
        free(tri_tmp);
    }

    /* Animations (baked T/R/S + evaluated blend weights) */
    for (size_t ai = 0; ai < scene->anim_stacks.count; ai++) {
        const ufbx_anim_stack *stack = scene->anim_stacks.data[ai];
        ufbx_bake_opts bopts;
        memset(&bopts, 0, sizeof(bopts));
        bopts.trim_start_time = true;
        bopts.key_reduction_enabled = true;
        bopts.key_reduction_rotation = true;
        bopts.key_reduction_threshold = 0.00005;
        bopts.key_reduction_passes = 3;
        bopts.max_keyframe_segments = 4096;
        bopts.resample_rate = (double)sample_fps;
        bopts.maximum_sample_rate = (double)sample_fps;
        ufbx_error berr;
        ufbx_baked_anim *baked = ufbx_bake_anim(scene, stack->anim, &bopts, &berr);
        pgb_str(&b, stack->name.data, stack->name.length);
        float dur = (baked && baked->playback_duration > 0.0) ? (float)baked->playback_duration : 0.0f;
        if (baked && baked->key_time_max > (double)dur) dur = (float)baked->key_time_max;
        pgb_f32(&b, dur);

        /* Reserve channel_count slot and patch after writing channels */
        size_t ch_count_pos = b.len;
        pgb_u32(&b, 0u);
        uint32_t ch_written = 0;

        if (baked) {
            for (size_t bni = 0; bni < baked->nodes.count; bni++) {
                const ufbx_baked_node *bn = &baked->nodes.data[bni];
                if (bn->typed_id >= walk.max_typed || walk.typed_to_idx[bn->typed_id] < 0) continue;
                uint32_t nidx = (uint32_t)walk.typed_to_idx[bn->typed_id];
                if (bn->translation_keys.count > 0 && !bn->constant_translation) {
                    pgb_u32(&b, nidx); pgb_u8(&b, 0u); pgb_u16(&b, 0u);
                    pgb_u32(&b, (uint32_t)bn->translation_keys.count);
                    for (size_t k = 0; k < bn->translation_keys.count; k++) {
                        pgb_f32(&b, (float)bn->translation_keys.data[k].time);
                        pgb_f32(&b, (float)bn->translation_keys.data[k].value.x);
                        pgb_f32(&b, (float)bn->translation_keys.data[k].value.y);
                        pgb_f32(&b, (float)bn->translation_keys.data[k].value.z);
                        pgb_f32(&b, 0.0f);
                    }
                    ch_written++;
                }
                if (bn->rotation_keys.count > 0 && !bn->constant_rotation) {
                    pgb_u32(&b, nidx); pgb_u8(&b, 1u); pgb_u16(&b, 0u);
                    pgb_u32(&b, (uint32_t)bn->rotation_keys.count);
                    for (size_t k = 0; k < bn->rotation_keys.count; k++) {
                        pgb_f32(&b, (float)bn->rotation_keys.data[k].time);
                        pgb_f32(&b, (float)bn->rotation_keys.data[k].value.x);
                        pgb_f32(&b, (float)bn->rotation_keys.data[k].value.y);
                        pgb_f32(&b, (float)bn->rotation_keys.data[k].value.z);
                        pgb_f32(&b, (float)bn->rotation_keys.data[k].value.w);
                    }
                    ch_written++;
                }
                if (bn->scale_keys.count > 0 && !bn->constant_scale) {
                    pgb_u32(&b, nidx); pgb_u8(&b, 2u); pgb_u16(&b, 0u);
                    pgb_u32(&b, (uint32_t)bn->scale_keys.count);
                    for (size_t k = 0; k < bn->scale_keys.count; k++) {
                        pgb_f32(&b, (float)bn->scale_keys.data[k].time);
                        pgb_f32(&b, (float)bn->scale_keys.data[k].value.x);
                        pgb_f32(&b, (float)bn->scale_keys.data[k].value.y);
                        pgb_f32(&b, (float)bn->scale_keys.data[k].value.z);
                        pgb_f32(&b, 0.0f);
                    }
                    ch_written++;
                }
            }

            /* Blend shape weight curves */
            double t_start = stack->anim->time_begin > 0.0 ? stack->anim->time_begin : 0.0;
            size_t steps = (size_t)ceil((double)dur * (double)sample_fps);
            if (steps > 4096) steps = 4096;
            size_t n_times = steps + 1;
            for (size_t ni = 0; ni < walk.count; ni++) {
                const ufbx_node *n = walk.nodes[ni];
                if (!n->mesh || n->mesh->blend_deformers.count == 0) continue;
                /* Count total targets on this mesh */
                size_t width = 0;
                const ufbx_blend_channel *chans[256];
                size_t nchans = 0;
                for (size_t bdi = 0; bdi < n->mesh->blend_deformers.count; bdi++) {
                    const ufbx_blend_deformer *bd = n->mesh->blend_deformers.data[bdi];
                    for (size_t bci = 0; bci < bd->channels.count && nchans < 256; bci++) {
                        const ufbx_blend_channel *bc = bd->channels.data[bci];
                        size_t kn = bc->keyframes.count > 0 ? bc->keyframes.count : (bc->target_shape ? 1 : 0);
                        if (kn == 0) continue;
                        chans[nchans++] = bc;
                        width += kn;
                    }
                }
                if (width == 0 || width > 256) continue;
                float *vals = (float *)calloc(n_times * width, sizeof(float));
                if (!vals) { b.oom = 1; break; }
                int any_diff = 0;
                for (size_t ti = 0; ti < n_times; ti++) {
                    double t = (ti == steps) ? (double)dur : ((double)ti / (double)sample_fps);
                    size_t off = 0;
                    for (size_t ci = 0; ci < nchans; ci++) {
                        const ufbx_blend_channel *bc = chans[ci];
                        double w = ufbx_evaluate_blend_weight(stack->anim, bc, t_start + t);
                        if (fabs(w - bc->weight) > 1e-6) any_diff = 1;
                        if (bc->keyframes.count > 0) {
                            double keys[256];
                            size_t kn = bc->keyframes.count < 256 ? bc->keyframes.count : 256;
                            for (size_t ki = 0; ki < kn; ki++) keys[ki] = bc->keyframes.data[ki].target_weight;
                            ufbx_effective_weights(keys, kn, w, vals + ti * width + off);
                            off += kn;
                        } else {
                            vals[ti * width + off] = (float)w;
                            off += 1;
                        }
                    }
                }
                if (any_diff) {
                    for (size_t first = 0; first < width; first += 4) {
                        pgb_u32(&b, (uint32_t)ni);
                        pgb_u8(&b, 3u);
                        pgb_u16(&b, (uint16_t)first);
                        pgb_u32(&b, (uint32_t)n_times);
                        for (size_t ti = 0; ti < n_times; ti++) {
                            float t = (ti == steps) ? dur : ((float)ti / (float)sample_fps);
                            pgb_f32(&b, t);
                            for (size_t lane = 0; lane < 4; lane++) {
                                float v = (first + lane < width) ? vals[ti * width + first + lane] : 0.0f;
                                pgb_f32(&b, v);
                            }
                        }
                        ch_written++;
                    }
                }
                free(vals);
            }
            ufbx_free_baked_anim(baked);
        }
        if (!b.oom && ch_count_pos + 4 <= b.len) {
            b.data[ch_count_pos + 0] = (uint8_t)(ch_written & 0xffu);
            b.data[ch_count_pos + 1] = (uint8_t)((ch_written >> 8) & 0xffu);
            b.data[ch_count_pos + 2] = (uint8_t)((ch_written >> 16) & 0xffu);
            b.data[ch_count_pos + 3] = (uint8_t)((ch_written >> 24) & 0xffu);
        }
    }

    free(skins);
    free(node_skin_idx);
    free(mat_typed_to_idx);
    free(walk.nodes);
    free(walk.parents);
    free(walk.typed_to_idx);
    ufbx_free_scene(scene);

    if (b.oom || !b.data) {
        free(b.data);
        out->status = PE_CODEC_ERR_IO;
        return;
    }
    out->buf_ptr = (uint64_t)(uintptr_t)b.data;
    out->byte_len = (uint64_t)b.len;
    out->status = PE_CODEC_OK;
#else
    (void)fps;
    out->status = PE_CODEC_ERR_UNAVAILABLE;
#endif
}

int32_t pe_codec_ufbx_copy_buf(
    uint64_t buf_ptr,
    uint64_t src_len,
    uint8_t *dst_ptr,
    uint64_t dst_len
) {
    if (buf_ptr == 0 || !dst_ptr || dst_len < src_len) return PE_CODEC_ERR_INVALID_ARG;
    if (src_len > 0) memcpy(dst_ptr, (const void *)(uintptr_t)buf_ptr, (size_t)src_len);
    return PE_CODEC_OK;
}

void pe_codec_ufbx_free_buf(uint64_t buf_ptr) {
    if (buf_ptr != 0) free((void *)(uintptr_t)buf_ptr);
}

/* --- miniaudio --- */

void pe_codec_miniaudio_decode_memory(
    const uint8_t *data_ptr, uint64_t data_len,
    uint32_t target_channels,
    uint32_t target_sample_rate,
    PeMiniaudioDecodeResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (!data_ptr || data_len == 0) {
        out->status = PE_CODEC_ERR_INVALID_ARG;
        return;
    }
#if PE_HAS_MINIAUDIO
    ma_decoder_config cfg = ma_decoder_config_init(ma_format_f32, target_channels, target_sample_rate);
    ma_uint64 frames = 0;
    void *pcm = NULL;
    ma_result r = ma_decode_memory(data_ptr, (size_t)data_len, &cfg, &frames, &pcm);
    if (r != MA_SUCCESS || !pcm) {
        out->status = PE_CODEC_ERR_CORRUPT_DATA;
        return;
    }
    out->pcm_ptr = (uint64_t)(uintptr_t)pcm;
    out->frame_count = (uint64_t)frames;
    out->sample_rate = cfg.sampleRate;
    out->channels = cfg.channels;
    out->status = PE_CODEC_OK;
#else
    (void)target_channels; (void)target_sample_rate;
    out->status = PE_CODEC_ERR_UNAVAILABLE;
#endif
}

int32_t pe_codec_miniaudio_copy_pcm(
    uint64_t pcm_ptr,
    uint64_t src_samples,
    float *dst_ptr,
    uint64_t dst_len
) {
    if (pcm_ptr == 0 || !dst_ptr || dst_len == 0) {
        return PE_CODEC_ERR_INVALID_ARG;
    }
    uint64_t n = src_samples < dst_len ? src_samples : dst_len;
    memcpy(dst_ptr, (const void *)(uintptr_t)pcm_ptr, (size_t)(n * sizeof(float)));
    return PE_CODEC_OK;
}

void pe_codec_miniaudio_free_pcm(uint64_t pcm_ptr) {
#if PE_HAS_MINIAUDIO
    if (pcm_ptr != 0) ma_free((void *)(uintptr_t)pcm_ptr, NULL);
#else
    (void)pcm_ptr;
#endif
}
