#ifndef PE_CODECS_SHIM_H
#define PE_CODECS_SHIM_H

#include <stdalign.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
    PE_CODEC_OK               = 0,
    PE_CODEC_ERR_INVALID_ARG  = -1,
    PE_CODEC_ERR_DST_TOO_SMALL = -2,
    PE_CODEC_ERR_CORRUPT_DATA = -3,
    PE_CODEC_ERR_IO           = -4,
    PE_CODEC_ERR_UNAVAILABLE  = -10,
};

#define PE_BROTLI_BACKEND_NONE              0
#define PE_BROTLI_BACKEND_LIBBROTLI         1
#define PE_BROTLI_BACKEND_APPLE_COMPRESSION 2

enum {
    PE_MESHOPT_OPT_LOCK_BORDER    = 1u << 0,
    PE_MESHOPT_OPT_SPARSE         = 1u << 1,
    PE_MESHOPT_OPT_ERROR_ABSOLUTE = 1u << 2,
    PE_MESHOPT_OPT_PRUNE          = 1u << 3,
};

typedef struct PeCodecCaps {
    uint32_t brotli_backend;
    uint32_t has_meshopt;
    uint32_t has_ufbx;
    uint32_t has_miniaudio;
    uint32_t brotli_max_quality;
    uint32_t meshopt_abi_version;
    uint32_t ufbx_abi_version;
    uint32_t miniaudio_abi_version;
} PeCodecCaps;
_Static_assert(sizeof(PeCodecCaps) == 32, "PeCodecCaps size mismatch");
_Static_assert(_Alignof(PeCodecCaps) == 4, "PeCodecCaps align mismatch");

typedef struct PeBrotliResult {
    uint64_t written_bytes;
    int32_t  status;
    uint32_t backend;
    uint32_t quality_used;
    uint32_t _pad;
} PeBrotliResult;
_Static_assert(sizeof(PeBrotliResult) == 24, "PeBrotliResult size mismatch");
_Static_assert(_Alignof(PeBrotliResult) == 8, "PeBrotliResult align mismatch");

typedef struct PeMeshoptSimplifySpec {
    uint32_t target_index_count;
    float    target_error;
    uint32_t options;
    uint32_t vertex_stride;
    uint32_t vertex_count;
    uint32_t attribute_count;
} PeMeshoptSimplifySpec;
_Static_assert(sizeof(PeMeshoptSimplifySpec) == 24, "PeMeshoptSimplifySpec size mismatch");
_Static_assert(_Alignof(PeMeshoptSimplifySpec) == 4, "PeMeshoptSimplifySpec align mismatch");

typedef struct PeMeshoptSimplifyResult {
    uint32_t out_index_count;
    float    result_error;
    int32_t  status;
    uint32_t _pad;
} PeMeshoptSimplifyResult;
_Static_assert(sizeof(PeMeshoptSimplifyResult) == 16, "PeMeshoptSimplifyResult size mismatch");
_Static_assert(_Alignof(PeMeshoptSimplifyResult) == 4, "PeMeshoptSimplifyResult align mismatch");

typedef struct PeUfbxLoadOpts {
    uint32_t generate_missing_normals;
    uint32_t triangulate;
    uint32_t load_external_files;
    uint32_t target_unit_cm;
} PeUfbxLoadOpts;
_Static_assert(sizeof(PeUfbxLoadOpts) == 16, "PeUfbxLoadOpts size mismatch");
_Static_assert(_Alignof(PeUfbxLoadOpts) == 4, "PeUfbxLoadOpts align mismatch");

typedef struct PeUfbxSceneInfo {
    uint64_t scene_handle;
    uint32_t node_count;
    uint32_t mesh_count;
    uint32_t material_count;
    uint32_t anim_stack_count;
    float    unit_meters;
    int32_t  status;
} PeUfbxSceneInfo;
_Static_assert(sizeof(PeUfbxSceneInfo) == 32, "PeUfbxSceneInfo size mismatch");
_Static_assert(_Alignof(PeUfbxSceneInfo) == 8, "PeUfbxSceneInfo align mismatch");

typedef struct PeUfbxExtractResult {
    uint64_t buf_ptr;
    uint64_t byte_len;
    int32_t  status;
    uint32_t _pad;
} PeUfbxExtractResult;
_Static_assert(sizeof(PeUfbxExtractResult) == 24, "PeUfbxExtractResult size mismatch");
_Static_assert(_Alignof(PeUfbxExtractResult) == 8, "PeUfbxExtractResult align mismatch");

typedef struct PeMiniaudioDecodeResult {
    uint64_t pcm_ptr;
    uint64_t frame_count;
    uint32_t sample_rate;
    uint32_t channels;
    int32_t  status;
    uint32_t _pad;
} PeMiniaudioDecodeResult;
_Static_assert(sizeof(PeMiniaudioDecodeResult) == 32, "PeMiniaudioDecodeResult size mismatch");
_Static_assert(_Alignof(PeMiniaudioDecodeResult) == 8, "PeMiniaudioDecodeResult align mismatch");

typedef struct PeCodecLayoutReport {
    uint32_t caps_size;
    uint32_t caps_align;
    uint32_t brotli_res_size;
    uint32_t brotli_res_align;
    uint32_t simp_spec_size;
    uint32_t simp_spec_align;
    uint32_t simp_res_size;
    uint32_t simp_res_align;
    uint32_t ufbx_opts_size;
    uint32_t ufbx_opts_align;
    uint32_t ufbx_info_size;
    uint32_t ufbx_info_align;
    uint32_t ma_res_size;
    uint32_t ma_res_align;
} PeCodecLayoutReport;
_Static_assert(sizeof(PeCodecLayoutReport) == 56, "PeCodecLayoutReport size mismatch");
_Static_assert(_Alignof(PeCodecLayoutReport) == 4, "PeCodecLayoutReport align mismatch");

void pe_codec_caps(PeCodecCaps *out);
void pe_codec_layout_report(PeCodecLayoutReport *out);

/* Brotli (RFC 7932) */
void pe_codec_brotli_compress(
    const uint8_t *src_ptr, uint64_t src_len,
    uint8_t *dst_ptr,       uint64_t dst_len,
    uint32_t quality,
    PeBrotliResult *out
);
void pe_codec_brotli_decompress(
    const uint8_t *src_ptr, uint64_t src_len,
    uint8_t *dst_ptr,       uint64_t dst_len,
    PeBrotliResult *out
);

/* meshoptimizer (parity with crates/art/src/refinement/{builder,support}.rs & meshopt 0.6) */
uint64_t pe_codec_meshopt_build_meshlets_bound(
    uint64_t index_count,
    uint64_t max_vertices,
    uint64_t max_triangles
);
int32_t pe_codec_meshopt_optimize_vertex_cache(
    uint32_t *dst_ptr,       uint64_t dst_len,
    const uint32_t *src_ptr, uint64_t src_len,
    uint64_t vertex_count
);
int32_t pe_codec_meshopt_optimize_vertex_cache_fifo(
    uint32_t *dst_ptr,       uint64_t dst_len,
    const uint32_t *src_ptr, uint64_t src_len,
    uint64_t vertex_count,
    uint32_t cache_size
);
int32_t pe_codec_meshopt_optimize_overdraw(
    uint32_t *dst_ptr,       uint64_t dst_len,
    const uint32_t *src_ptr, uint64_t src_len,
    const float *pos_ptr,    uint64_t pos_len,
    uint64_t vertex_count,
    uint64_t pos_stride,
    float threshold
);
uint64_t pe_codec_meshopt_optimize_vertex_fetch(
    uint8_t *dst_verts_ptr,       uint64_t dst_verts_len,
    uint32_t *indices_ptr,        uint64_t indices_len,
    const uint8_t *src_verts_ptr, uint64_t src_verts_len,
    uint64_t vertex_count,
    uint64_t vertex_size
);
uint64_t pe_codec_meshopt_encode_vertex_buffer(
    uint8_t *dst_ptr,       uint64_t dst_len,
    const uint8_t *src_ptr, uint64_t src_len,
    uint64_t vertex_count,
    uint64_t vertex_size
);
int32_t pe_codec_meshopt_decode_vertex_buffer(
    uint8_t *dst_ptr,       uint64_t dst_len,
    uint64_t vertex_count,
    uint64_t vertex_size,
    const uint8_t *src_ptr, uint64_t src_len
);
uint64_t pe_codec_meshopt_encode_index_sequence(
    uint8_t *dst_ptr,        uint64_t dst_len,
    const uint32_t *src_ptr, uint64_t src_len
);
int32_t pe_codec_meshopt_decode_index_sequence(
    uint8_t *dst_ptr,       uint64_t dst_len,
    uint64_t index_count,
    uint64_t index_size,
    const uint8_t *src_ptr, uint64_t src_len
);
int32_t pe_codec_meshopt_decode_index_buffer(
    uint8_t *dst_ptr,       uint64_t dst_len,
    uint64_t index_count,
    uint64_t index_size,
    const uint8_t *src_ptr, uint64_t src_len
);
int32_t pe_codec_meshopt_decode_filter_oct(uint8_t *buf_ptr, uint64_t buf_len, uint64_t count, uint64_t stride);
int32_t pe_codec_meshopt_decode_filter_quat(uint8_t *buf_ptr, uint64_t buf_len, uint64_t count, uint64_t stride);
int32_t pe_codec_meshopt_decode_filter_exp(uint8_t *buf_ptr, uint64_t buf_len, uint64_t count, uint64_t stride);
void pe_codec_meshopt_simplify_with_attributes(
    uint32_t *dst_ptr,          uint64_t dst_len,
    const uint32_t *idx_ptr,    uint64_t idx_len,
    const float *pos_ptr,       uint64_t pos_len,
    const float *attr_ptr,      uint64_t attr_len,
    const float *weight_ptr,    uint64_t weight_len,
    const uint8_t *locks_ptr,   uint64_t locks_len,
    const PeMeshoptSimplifySpec *spec,
    PeMeshoptSimplifyResult *out
);

/* ufbx (FBX scene loader + full UFBX_BIN1 scene extractor) */
void pe_codec_ufbx_load_memory(
    const uint8_t *data_ptr, uint64_t data_len,
    const PeUfbxLoadOpts *opts,
    PeUfbxSceneInfo *out
);
void pe_codec_ufbx_free_scene(uint64_t scene_handle);
void pe_codec_ufbx_extract_scene(
    const uint8_t *data_ptr, uint64_t data_len,
    uint32_t fps,
    PeUfbxExtractResult *out
);
int32_t pe_codec_ufbx_copy_buf(
    uint64_t buf_ptr,
    uint64_t src_len,
    uint8_t *dst_ptr,
    uint64_t dst_len
);
void pe_codec_ufbx_free_buf(uint64_t buf_ptr);

/* miniaudio (MP3/FLAC/OGG/WAV -> f32 PCM) */
void pe_codec_miniaudio_decode_memory(
    const uint8_t *data_ptr, uint64_t data_len,
    uint32_t target_channels,
    uint32_t target_sample_rate,
    PeMiniaudioDecodeResult *out
);
int32_t pe_codec_miniaudio_copy_pcm(
    uint64_t pcm_ptr,
    uint64_t src_samples,
    float *dst_ptr,
    uint64_t dst_len
);
void pe_codec_miniaudio_free_pcm(uint64_t pcm_ptr);

#ifdef __cplusplus
}
#endif

#endif /* PE_CODECS_SHIM_H */
