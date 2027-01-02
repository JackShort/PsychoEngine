#ifndef PE_NET_TLS_SHIM_H
#define PE_NET_TLS_SHIM_H

#include <stdalign.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
    PE_NET_OK                 = 0,
    PE_NET_ERR_INVALID_ARG    = -1,
    PE_NET_ERR_WOULD_BLOCK    = -2,
    PE_NET_ERR_CLOSED         = -3,
    PE_NET_ERR_IO             = -4,
    PE_NET_ERR_TLS_HANDSHAKE  = -5,
    PE_NET_ERR_TLS_VERIFY     = -6,
    PE_NET_ERR_CERT           = -7,
    PE_NET_ERR_BUF_TOO_SMALL  = -8,
    PE_NET_ERR_ADDR           = -9,
    PE_NET_ERR_UNAVAILABLE    = -10,
};

#define PE_TLS_BACKEND_NONE         0u
#define PE_TLS_BACKEND_OPENSSL      1u
#define PE_TLS_BACKEND_BORINGSSL    2u


#define PE_RTC_BACKEND_NONE         0u
#define PE_RTC_BACKEND_LIBDC        1u
#define PE_RTC_BACKEND_LOOPBACK_UDP 2u

#define PE_OPUS_BACKEND_NONE        0u
#define PE_OPUS_BACKEND_LIBOPUS     1u
#define PE_OPUS_BACKEND_ADPCM       2u


#define PE_RTC_POLICY_ALL           0u
#define PE_RTC_POLICY_RELAY         1u
#define PE_RTC_FLAG_FORCE_LOOPBACK  1u

#define PE_OPUS_FLAG_DTX            1u
#define PE_OPUS_FLAG_FEC            2u
#define PE_OPUS_FLAG_FORCE_FALLBACK 4u

#define PE_NET_FAMILY_IPV4          4u
#define PE_NET_FAMILY_IPV6          6u

#define PE_TLS_VER_1_2              0x0303u
#define PE_TLS_VER_1_3              0x0304u

typedef struct PeNetCaps {
    uint32_t tls_backend;
    uint32_t dtls;
    uint32_t has_udp;
    uint32_t has_tcp;
    uint32_t tls_version_num;
    uint32_t _pad;
    uint32_t max_datagram_bytes;
    uint32_t flags;
} PeNetCaps;
_Static_assert(sizeof(PeNetCaps) == 32, "PeNetCaps size mismatch");
_Static_assert(_Alignof(PeNetCaps) == 4, "PeNetCaps align mismatch");

typedef struct PeNetAddr {
    uint8_t  ip[16];
    uint16_t port;
    uint16_t family;
    uint32_t scope_id;
} PeNetAddr;
_Static_assert(sizeof(PeNetAddr) == 24, "PeNetAddr size mismatch");
_Static_assert(_Alignof(PeNetAddr) == 4, "PeNetAddr align mismatch");

typedef struct PeNetIoResult {
    uint64_t bytes;
    int32_t  status;
    uint32_t would_block;
} PeNetIoResult;
_Static_assert(sizeof(PeNetIoResult) == 16, "PeNetIoResult size mismatch");
_Static_assert(_Alignof(PeNetIoResult) == 8, "PeNetIoResult align mismatch");

typedef struct PeNetTlsConfig {
    uint32_t is_server;
    uint32_t require_client_auth;
    uint32_t min_tls_version;
    uint32_t verify_peer;
    uint32_t timeout_ms;
    uint32_t flags;
    uint32_t _pad0;
    uint32_t _pad1;
} PeNetTlsConfig;
_Static_assert(sizeof(PeNetTlsConfig) == 32, "PeNetTlsConfig size mismatch");
_Static_assert(_Alignof(PeNetTlsConfig) == 4, "PeNetTlsConfig align mismatch");

typedef struct PeNetCertHashes {
    uint8_t  cert_sha256[32];
    uint8_t  spki_sha256[32];
    uint32_t cert_der_len;
    uint32_t cert_pem_len;
    uint32_t key_pem_len;
    int32_t  status;
} PeNetCertHashes;
_Static_assert(sizeof(PeNetCertHashes) == 80, "PeNetCertHashes size mismatch");
_Static_assert(_Alignof(PeNetCertHashes) == 4, "PeNetCertHashes align mismatch");

typedef struct PeNetRtcStats {
    uint64_t messages_sent;
    uint64_t messages_recv;
    uint64_t bytes_sent;
    uint64_t bytes_recv;
    uint64_t dropped;
    uint32_t backend;
    uint32_t state;
    uint32_t open_channels;
    uint32_t local_candidates;
    uint32_t remote_candidates;
    uint32_t local_udp_port;
} PeNetRtcStats;
_Static_assert(sizeof(PeNetRtcStats) == 64, "PeNetRtcStats size mismatch");
_Static_assert(_Alignof(PeNetRtcStats) == 8, "PeNetRtcStats align mismatch");

typedef struct PeNetOpusInfo {
    uint32_t backend;
    uint32_t sample_rate;
    uint32_t frame_samples;
    uint32_t min_bitrate_bps;
    uint32_t max_bitrate_bps;
    uint32_t supports_dtx;
    uint32_t supports_fec;
    uint32_t flags;
} PeNetOpusInfo;
_Static_assert(sizeof(PeNetOpusInfo) == 32, "PeNetOpusInfo size mismatch");
_Static_assert(_Alignof(PeNetOpusInfo) == 4, "PeNetOpusInfo align mismatch");

typedef struct PeNetLayoutReport {
    uint32_t caps_size;
    uint32_t caps_align;
    uint32_t addr_size;
    uint32_t addr_align;
    uint32_t io_res_size;
    uint32_t io_res_align;
    uint32_t tls_cfg_size;
    uint32_t tls_cfg_align;
    uint32_t cert_hashes_size;
    uint32_t cert_hashes_align;
    uint32_t report_size;
    uint32_t report_align;
    uint32_t rtc_stats_size;
    uint32_t rtc_stats_align;
    uint32_t opus_info_size;
    uint32_t opus_info_align;
} PeNetLayoutReport;
_Static_assert(sizeof(PeNetLayoutReport) == 64, "PeNetLayoutReport size mismatch");
_Static_assert(_Alignof(PeNetLayoutReport) == 4, "PeNetLayoutReport align mismatch");

/* Capability & ABI layout lockstep */
void pe_net_caps(PeNetCaps *out);
void pe_net_layout_report(PeNetLayoutReport *out);

/* Non-blocking UDP sockets */
int64_t pe_net_udp_bind(const PeNetAddr *bind_addr, PeNetAddr *out_local);
void    pe_net_udp_send_to(
    int64_t sock,
    const uint8_t *data_ptr, uint64_t data_len,
    const PeNetAddr *dst_addr,
    PeNetIoResult *out
);
void    pe_net_udp_recv_from(
    int64_t sock,
    uint8_t *buf_ptr, uint64_t buf_len,
    PeNetAddr *out_from,
    PeNetIoResult *out
);
void    pe_net_udp_close(int64_t sock);

/* Non-blocking TCP sockets */
int64_t pe_net_tcp_listen(const PeNetAddr *bind_addr, uint32_t backlog, PeNetAddr *out_local);
int64_t pe_net_tcp_accept(int64_t listener, PeNetAddr *out_peer, PeNetIoResult *out);
/* The addresses of a host name or of an address in text, best one first. Returns how many it wrote,
 * or an error. Blocks while the system looks them up. */
int32_t pe_net_resolve(const uint8_t *host_ptr, uint64_t host_len, uint16_t port, PeNetAddr *out, uint64_t out_len);
int64_t pe_net_tcp_connect(const PeNetAddr *remote_addr, PeNetIoResult *out);
void    pe_net_tcp_send(int64_t sock, const uint8_t *data_ptr, uint64_t data_len, PeNetIoResult *out);
void    pe_net_tcp_recv(int64_t sock, uint8_t *buf_ptr, uint64_t buf_len, PeNetIoResult *out);
void    pe_net_tcp_close(int64_t sock);

/* Audited OpenSSL / BoringSSL TLS & X.509 certificate / SPKI pinning */
void pe_net_tls_generate_self_signed(
    const uint8_t *cn_ptr, uint64_t cn_len,
    uint32_t valid_days,
    uint8_t *out_cert_der_ptr, uint64_t out_cert_der_cap,
    uint8_t *out_cert_pem_ptr, uint64_t out_cert_pem_cap,
    uint8_t *out_key_pem_ptr,  uint64_t out_key_pem_cap,
    PeNetCertHashes *out
);
void pe_net_tls_hash_cert_spki(
    const uint8_t *der_ptr, uint64_t der_len,
    PeNetCertHashes *out
);
uint64_t pe_net_tls_ctx_new_pem(
    const PeNetTlsConfig *cfg,
    const uint8_t *cert_pem_ptr, uint64_t cert_pem_len,
    const uint8_t *key_pem_ptr,  uint64_t key_pem_len,
    const uint8_t *ca_pem_ptr,   uint64_t ca_pem_len,
    const uint8_t *alpn_ptr,     uint64_t alpn_len
);
void     pe_net_tls_ctx_free(uint64_t ctx_handle);
uint64_t pe_net_tls_wrap_fd(
    uint64_t ctx_handle,
    int64_t tcp_sock,
    uint32_t is_server,
    const uint8_t *sni_ptr, uint64_t sni_len
);
uint64_t pe_net_tls_wrap_apart(uint64_t ctx_handle, uint32_t is_server, const uint8_t *sni_ptr, uint64_t sni_len);
uint64_t pe_net_tls_out(uint64_t ssl_handle, uint8_t *buf_ptr, uint64_t buf_len);
void     pe_net_tls_went(uint64_t ssl_handle, uint64_t count);
uint64_t pe_net_tls_room(uint64_t ssl_handle);
void     pe_net_tls_came(uint64_t ssl_handle, const uint8_t *data_ptr, uint64_t data_len);
void     pe_net_tls_goodbye(uint64_t ssl_handle);
int32_t  pe_net_tls_handshake(uint64_t ssl_handle);
void     pe_net_tls_send(uint64_t ssl_handle, const uint8_t *data_ptr, uint64_t data_len, PeNetIoResult *out);
void     pe_net_tls_recv(uint64_t ssl_handle, uint8_t *buf_ptr, uint64_t buf_len, PeNetIoResult *out);
void     pe_net_tls_peer_cert_hashes(uint64_t ssl_handle, PeNetCertHashes *out);
uint32_t pe_net_tls_protocol_version(uint64_t ssl_handle);
void     pe_net_tls_close(uint64_t ssl_handle);

/* DTLS 1.2 for one peer of a UDP port. The caller owns the socket. */
uint64_t pe_net_dtls_ctx_new(
    uint32_t is_server,
    const uint8_t *cert_pem_ptr, uint64_t cert_pem_len,
    const uint8_t *key_pem_ptr,  uint64_t key_pem_len
);
uint64_t pe_net_dtls_open(uint64_t ctx_handle, uint32_t is_server);
void     pe_net_dtls_take(
    uint64_t handle, const uint8_t *data_ptr, uint64_t data_len,
    uint8_t *buf_ptr, uint64_t buf_len, PeNetIoResult *out
);
void     pe_net_dtls_more(uint64_t handle, uint8_t *buf_ptr, uint64_t buf_len, PeNetIoResult *out);
void     pe_net_dtls_say(uint64_t handle, const uint8_t *data_ptr, uint64_t data_len, PeNetIoResult *out);
uint64_t pe_net_dtls_next(uint64_t handle, uint8_t *buf_ptr, uint64_t buf_len);
int32_t  pe_net_dtls_state(uint64_t handle);
void     pe_net_dtls_peer_cert_hashes(uint64_t handle, PeNetCertHashes *out);
void     pe_net_dtls_goodbye(uint64_t handle);
void     pe_net_dtls_free(uint64_t handle);

/* Dynamic runtime WebRTC DataChannels (libdatachannel via dlopen/LoadLibraryW + UDP loopback) */
uint32_t pe_net_rtc_backend_mode(void);
uint64_t pe_net_rtc_peer_create(
    const uint8_t *ice_csv_ptr, uint64_t ice_csv_len,
    uint32_t ice_policy,
    uint32_t flags
);
void     pe_net_rtc_peer_destroy(uint64_t pc_handle);
int32_t  pe_net_rtc_set_local_description(
    uint64_t pc_handle,
    const uint8_t *type_ptr, uint64_t type_len
);
int32_t  pe_net_rtc_set_remote_description(
    uint64_t pc_handle,
    const uint8_t *sdp_ptr, uint64_t sdp_len,
    const uint8_t *type_ptr, uint64_t type_len
);
int32_t  pe_net_rtc_add_remote_candidate(
    uint64_t pc_handle,
    const uint8_t *cand_ptr, uint64_t cand_len,
    const uint8_t *mid_ptr, uint64_t mid_len
);
void     pe_net_rtc_pop_local_sdp(
    uint64_t pc_handle,
    uint8_t *out_sdp_ptr, uint64_t out_sdp_cap,
    uint8_t *out_type_ptr, uint64_t out_type_cap,
    PeNetIoResult *out
);
void     pe_net_rtc_pop_local_candidate(
    uint64_t pc_handle,
    uint8_t *out_cand_ptr, uint64_t out_cand_cap,
    PeNetIoResult *out
);
uint64_t pe_net_rtc_dc_create(
    uint64_t pc_handle,
    const uint8_t *label_ptr, uint64_t label_len,
    uint32_t ordered,
    int32_t max_retransmits
);
void     pe_net_rtc_dc_send(
    uint64_t dc_handle,
    const uint8_t *data_ptr, uint64_t data_len,
    PeNetIoResult *out
);
void     pe_net_rtc_dc_recv(
    uint64_t dc_handle,
    uint8_t *buf_ptr, uint64_t buf_len,
    PeNetIoResult *out
);
void     pe_net_rtc_dc_close(uint64_t dc_handle);
void     pe_net_rtc_poll(uint64_t pc_handle, PeNetIoResult *out);
void     pe_net_rtc_stats(uint64_t pc_handle, PeNetRtcStats *out);

/* Dynamic runtime 48 kHz Opus VOIP codec (libopus via dlopen/LoadLibraryW + 48 kHz IMA-ADPCM fallback) */
void     pe_net_opus_info(PeNetOpusInfo *out);
uint64_t pe_net_opus_encoder_create(
    uint32_t sample_rate,
    uint32_t channels,
    uint32_t bitrate_bps,
    uint32_t flags
);
void     pe_net_opus_encoder_destroy(uint64_t enc_handle);
void     pe_net_opus_encode_f32(
    uint64_t enc_handle,
    const float *pcm_ptr, uint64_t pcm_samples,
    uint8_t *out_ptr, uint64_t out_cap,
    PeNetIoResult *out
);
uint64_t pe_net_opus_decoder_create(
    uint32_t sample_rate,
    uint32_t channels,
    uint32_t flags
);
void     pe_net_opus_decoder_destroy(uint64_t dec_handle);
void     pe_net_opus_decode_f32(
    uint64_t dec_handle,
    const uint8_t *pkt_ptr, uint64_t pkt_len,
    float *out_pcm_ptr, uint64_t out_pcm_cap,
    uint32_t decode_fec,
    PeNetIoResult *out
);

#ifdef __cplusplus
}
#endif

#endif /* PE_NET_TLS_SHIM_H */
