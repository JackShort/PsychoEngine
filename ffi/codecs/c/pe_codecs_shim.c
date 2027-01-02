/*
 * pe_codecs_shim.c: Thin C23 wrapper for author-only native codecs:
 *  - Brotli (RFC 7932): upstream `libbrotli` when headers/libs are vendored or installed,
 *    with automatic live fallback to Apple `<compression.h>` `COMPRESSION_BROTLI` on macOS.
 *  - `meshoptimizer`: wired via `__has_include(<meshoptimizer.h>)` for Phase 2 `packages/art`.
 *  - `ufbx` has a file of its own, `pe_fbx.c`.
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
    out->fbx_spec_size    = (uint32_t)sizeof(PeFbxSpec);
    out->fbx_spec_align   = (uint32_t)_Alignof(PeFbxSpec);
    out->fbx_res_size     = (uint32_t)sizeof(PeFbxResult);
    out->fbx_res_align    = (uint32_t)_Alignof(PeFbxResult);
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
