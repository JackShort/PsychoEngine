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

#define PE_TLS_BACKEND_NONE       0u
#define PE_TLS_BACKEND_OPENSSL    1u
#define PE_TLS_BACKEND_BORINGSSL  2u

#define PE_QUIC_BACKEND_NONE      0u
#define PE_QUIC_BACKEND_MSQUIC    1u
#define PE_QUIC_BACKEND_QUICHE    2u

#define PE_NET_FAMILY_IPV4        4u
#define PE_NET_FAMILY_IPV6        6u

#define PE_TLS_VER_1_2            0x0303u
#define PE_TLS_VER_1_3            0x0304u

typedef struct PeNetCaps {
    uint32_t tls_backend;
    uint32_t quic_backend;
    uint32_t has_udp;
    uint32_t has_tcp;
    uint32_t tls_version_num;
    uint32_t quic_abi_version;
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

typedef struct PeNetQuicConfig {
    uint32_t is_server;
    uint32_t enable_datagrams;
    uint32_t max_datagram_size;
    uint32_t idle_timeout_ms;
    uint32_t keep_alive_ms;
    uint32_t max_streams;
    uint32_t flags;
    uint32_t _pad;
} PeNetQuicConfig;
_Static_assert(sizeof(PeNetQuicConfig) == 32, "PeNetQuicConfig size mismatch");
_Static_assert(_Alignof(PeNetQuicConfig) == 4, "PeNetQuicConfig align mismatch");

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
    uint32_t quic_cfg_size;
    uint32_t quic_cfg_align;
    uint32_t report_size;
    uint32_t report_align;
} PeNetLayoutReport;
_Static_assert(sizeof(PeNetLayoutReport) == 56, "PeNetLayoutReport size mismatch");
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
int32_t  pe_net_tls_handshake(uint64_t ssl_handle);
void     pe_net_tls_send(uint64_t ssl_handle, const uint8_t *data_ptr, uint64_t data_len, PeNetIoResult *out);
void     pe_net_tls_recv(uint64_t ssl_handle, uint8_t *buf_ptr, uint64_t buf_len, PeNetIoResult *out);
void     pe_net_tls_peer_cert_hashes(uint64_t ssl_handle, PeNetCertHashes *out);
uint32_t pe_net_tls_protocol_version(uint64_t ssl_handle);
void     pe_net_tls_close(uint64_t ssl_handle);

/* Audited QUIC / WebTransport (msquic / quiche via __has_include) */
uint64_t pe_net_quic_endpoint_open(
    const PeNetQuicConfig *cfg,
    const PeNetAddr *bind_addr,
    const uint8_t *cert_pem_ptr, uint64_t cert_pem_len,
    const uint8_t *key_pem_ptr,  uint64_t key_pem_len,
    const uint8_t *alpn_ptr,     uint64_t alpn_len,
    PeNetIoResult *out
);
void     pe_net_quic_send_datagram(
    uint64_t ep_handle,
    uint64_t conn_id,
    const uint8_t *data_ptr, uint64_t data_len,
    PeNetIoResult *out
);
void     pe_net_quic_recv_datagram(
    uint64_t ep_handle,
    uint8_t *buf_ptr, uint64_t buf_len,
    PeNetIoResult *out
);
void     pe_net_quic_endpoint_close(uint64_t ep_handle);

#ifdef __cplusplus
}
#endif

#endif /* PE_NET_TLS_SHIM_H */
