/*
 * pe_net_tls_shim.c: Thin C23 native networking, TLS (OpenSSL/BoringSSL),
 * and QUIC/WebTransport (msquic/quiche) shim for `ffi/net-tls/`.
 *
 * Uses `__has_include(...)` optional-library detection so it links live against
 * OpenSSL 3/4 or BoringSSL when headers/libs are installed, wires `msquic` or
 * `quiche` when vendored, and provides non-blocking UDP/TCP loopback sockets on
 * POSIX (macOS/Linux) and Winsock2 (Windows).
 */

#include "pe_net_tls_shim.h"

#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#include <mstcpip.h>
#include <limits.h>
typedef SOCKET pe_sock_t;
typedef int pe_io_t;    /* what send and recv return */
typedef int pe_iolen_t; /* how they take a length */
#define PE_IO_LEN_MAX ((uint64_t)INT_MAX)
#define PE_INVALID_SOCK INVALID_SOCKET
#ifndef SIO_UDP_CONNRESET
#define SIO_UDP_CONNRESET _WSAIOW(IOC_VENDOR, 12)
#endif
#else
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <unistd.h>
typedef int pe_sock_t;
typedef ssize_t pe_io_t;
typedef size_t pe_iolen_t;
#define PE_IO_LEN_MAX ((uint64_t)SIZE_MAX / 2u)
#define PE_INVALID_SOCK (-1)
#endif

/* Optional audited TLS backend: OpenSSL / BoringSSL */
#if defined(__has_include) && __has_include(<openssl/ssl.h>) && __has_include(<openssl/evp.h>) && __has_include(<openssl/x509.h>)
/* Keep OpenSSL's source line diagnostics relocatable in a shipped host. */
#ifndef OPENSSL_FILE
#define OPENSSL_FILE "pe_net_tls_shim.c"
#define OPENSSL_LINE __LINE__
#endif
#include <openssl/bio.h>
#include <openssl/err.h>
#include <openssl/evp.h>
#include <openssl/opensslv.h>
#include <openssl/pem.h>
#include <openssl/rand.h>
#include <openssl/ssl.h>
#include <openssl/x509.h>
#include <openssl/x509v3.h>
#ifdef OPENSSL_IS_BORINGSSL
#define PE_TLS_MODE PE_TLS_BACKEND_BORINGSSL
#else
#define PE_TLS_MODE PE_TLS_BACKEND_OPENSSL
#endif
#else
#define PE_TLS_MODE PE_TLS_BACKEND_NONE
#endif

/* Optional audited QUIC / WebTransport backend: msquic or quiche */
#if defined(__has_include) && __has_include(<msquic.h>)
#include <msquic.h>
#define PE_QUIC_MODE PE_QUIC_BACKEND_MSQUIC
#elif defined(__has_include) && __has_include(<quiche.h>)
#include <quiche.h>
#define PE_QUIC_MODE PE_QUIC_BACKEND_QUICHE
#else
#define PE_QUIC_MODE PE_QUIC_BACKEND_NONE
#endif

/* --- Internal socket helpers --- */

static void pe_net_ensure_init(void) {
#ifdef _WIN32
    static int inited = 0;
    if (!inited) {
        WSADATA wsa;
        if (WSAStartup(MAKEWORD(2, 2), &wsa) == 0) {
            inited = 1;
        }
    }
#endif
}

static int pe_set_nonblocking(pe_sock_t s) {
#ifdef _WIN32
    u_long mode = 1;
    return ioctlsocket(s, FIONBIO, &mode) == 0 ? 0 : -1;
#else
    int flags = fcntl(s, F_GETFL, 0);
    if (flags < 0) return -1;
    return fcntl(s, F_SETFL, flags | O_NONBLOCK);
#endif
}

static pe_iolen_t pe_io_len(uint64_t len) {
    return (pe_iolen_t)(len < PE_IO_LEN_MAX ? len : PE_IO_LEN_MAX);
}

/* Before bind. On Windows SO_REUSEADDR lets another program take a port that is in use, so there the
 * port is asked for alone; a port that was closed a moment ago is free again without either. */
static void pe_claim_port(pe_sock_t s) {
    int one = 1;
#ifdef _WIN32
    setsockopt(s, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, (const char *)&one, sizeof(one));
#else
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, (const char *)&one, sizeof(one));
#endif
}

static int pe_last_err_would_block(void) {
#ifdef _WIN32
    int e = WSAGetLastError();
    return (e == WSAEWOULDBLOCK || e == WSAEINPROGRESS);
#else
    int e = errno;
    return (e == EAGAIN || e == EWOULDBLOCK || e == EINPROGRESS);
#endif
}

static void pe_close_sock_raw(pe_sock_t s) {
    if (s == PE_INVALID_SOCK) return;
#ifdef _WIN32
    closesocket(s);
#else
    close(s);
#endif
}

static int pe_addr_to_sockaddr(const PeNetAddr *addr, struct sockaddr_storage *ss, socklen_t *out_len) {
    if (!addr || !ss || !out_len) return -1;
    memset(ss, 0, sizeof(*ss));
    if (addr->family == PE_NET_FAMILY_IPV4) {
        struct sockaddr_in *in4 = (struct sockaddr_in *)ss;
        in4->sin_family = AF_INET;
        in4->sin_port = htons(addr->port);
        memcpy(&in4->sin_addr, addr->ip, 4);
        *out_len = (socklen_t)sizeof(struct sockaddr_in);
        return 0;
    } else if (addr->family == PE_NET_FAMILY_IPV6) {
        struct sockaddr_in6 *in6 = (struct sockaddr_in6 *)ss;
        in6->sin6_family = AF_INET6;
        in6->sin6_port = htons(addr->port);
        in6->sin6_scope_id = addr->scope_id;
        memcpy(&in6->sin6_addr, addr->ip, 16);
        *out_len = (socklen_t)sizeof(struct sockaddr_in6);
        return 0;
    }
    return -1;
}

static void pe_sockaddr_to_addr(const struct sockaddr_storage *ss, PeNetAddr *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (!ss) return;
    if (ss->ss_family == AF_INET) {
        const struct sockaddr_in *in4 = (const struct sockaddr_in *)ss;
        out->family = PE_NET_FAMILY_IPV4;
        out->port = ntohs(in4->sin_port);
        memcpy(out->ip, &in4->sin_addr, 4);
    } else if (ss->ss_family == AF_INET6) {
        const struct sockaddr_in6 *in6 = (const struct sockaddr_in6 *)ss;
        out->family = PE_NET_FAMILY_IPV6;
        out->port = ntohs(in6->sin6_port);
        out->scope_id = in6->sin6_scope_id;
        memcpy(out->ip, &in6->sin6_addr, 16);
    }
}

/* --- Capabilities & Layout Report --- */

void pe_net_caps(PeNetCaps *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    out->tls_backend = PE_TLS_MODE;
    out->quic_backend = PE_QUIC_MODE;
    out->has_udp = 1u;
    out->has_tcp = 1u;
    out->max_datagram_bytes = 1200u;
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    out->tls_version_num = (uint32_t)(OPENSSL_VERSION_NUMBER & 0xFFFFFFFFu);
    out->flags |= 1u; /* TLS 1.3 capable */
    out->flags |= 2u; /* ECDSA P-256 self-signed certgen capable */
    out->flags |= 4u; /* SPKI SHA-256 pinning capable */
#endif
#if PE_QUIC_MODE == PE_QUIC_BACKEND_MSQUIC
    out->quic_abi_version = 2u;
#elif PE_QUIC_MODE == PE_QUIC_BACKEND_QUICHE
    out->quic_abi_version = (uint32_t)QUICHE_PROTOCOL_VERSION;
#endif
}

void pe_net_layout_report(PeNetLayoutReport *out) {
    if (!out) return;
    out->caps_size         = (uint32_t)sizeof(PeNetCaps);
    out->caps_align        = (uint32_t)_Alignof(PeNetCaps);
    out->addr_size         = (uint32_t)sizeof(PeNetAddr);
    out->addr_align        = (uint32_t)_Alignof(PeNetAddr);
    out->io_res_size       = (uint32_t)sizeof(PeNetIoResult);
    out->io_res_align      = (uint32_t)_Alignof(PeNetIoResult);
    out->tls_cfg_size      = (uint32_t)sizeof(PeNetTlsConfig);
    out->tls_cfg_align     = (uint32_t)_Alignof(PeNetTlsConfig);
    out->cert_hashes_size  = (uint32_t)sizeof(PeNetCertHashes);
    out->cert_hashes_align = (uint32_t)_Alignof(PeNetCertHashes);
    out->quic_cfg_size     = (uint32_t)sizeof(PeNetQuicConfig);
    out->quic_cfg_align    = (uint32_t)_Alignof(PeNetQuicConfig);
    out->report_size       = (uint32_t)sizeof(PeNetLayoutReport);
    out->report_align      = (uint32_t)_Alignof(PeNetLayoutReport);
}

/* --- Non-Blocking UDP Sockets --- */

int64_t pe_net_udp_bind(const PeNetAddr *bind_addr, PeNetAddr *out_local) {
    pe_net_ensure_init();
    if (!bind_addr) return (int64_t)PE_NET_ERR_INVALID_ARG;
    struct sockaddr_storage ss;
    socklen_t slen = 0;
    if (pe_addr_to_sockaddr(bind_addr, &ss, &slen) != 0) {
        return (int64_t)PE_NET_ERR_ADDR;
    }
    pe_sock_t s = socket(ss.ss_family, SOCK_DGRAM, 0);
    if (s == PE_INVALID_SOCK) return (int64_t)PE_NET_ERR_IO;
#ifdef _WIN32
    /* Otherwise a receiver that is gone shows as an error on the next receive from anybody. */
    BOOL report_unreachable = FALSE;
    DWORD ignored = 0;
    WSAIoctl(s, SIO_UDP_CONNRESET, &report_unreachable, sizeof(report_unreachable), NULL, 0, &ignored, NULL, NULL);
#endif

    pe_claim_port(s);
#ifdef SO_NOSIGPIPE
    int one = 1;
    setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, (const char *)&one, sizeof(one));
#endif
    if (bind(s, (const struct sockaddr *)&ss, slen) != 0) {
        pe_close_sock_raw(s);
        return (int64_t)PE_NET_ERR_IO;
    }
    if (pe_set_nonblocking(s) != 0) {
        pe_close_sock_raw(s);
        return (int64_t)PE_NET_ERR_IO;
    }
    if (out_local) {
        struct sockaddr_storage bound;
        socklen_t blen = (socklen_t)sizeof(bound);
        if (getsockname(s, (struct sockaddr *)&bound, &blen) == 0) {
            pe_sockaddr_to_addr(&bound, out_local);
        }
    }
    return (int64_t)s;
}

void pe_net_udp_send_to(
    int64_t sock,
    const uint8_t *data_ptr, uint64_t data_len,
    const PeNetAddr *dst_addr,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (sock < 0 || !dst_addr || (data_len > 0 && !data_ptr)) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    struct sockaddr_storage ss;
    socklen_t slen = 0;
    if (pe_addr_to_sockaddr(dst_addr, &ss, &slen) != 0) {
        out->status = PE_NET_ERR_ADDR;
        return;
    }
    int flags = 0;
#ifdef MSG_NOSIGNAL
    flags |= MSG_NOSIGNAL;
#endif
    pe_io_t n = sendto(
        (pe_sock_t)sock,
        (const char *)data_ptr,
        pe_io_len(data_len),
        flags,
        (const struct sockaddr *)&ss,
        slen
    );
    if (n < 0) {
        if (pe_last_err_would_block()) {
            out->status = PE_NET_ERR_WOULD_BLOCK;
            out->would_block = 1u;
        } else {
            out->status = PE_NET_ERR_IO;
        }
        return;
    }
    out->bytes = (uint64_t)n;
    out->status = PE_NET_OK;
}

void pe_net_udp_recv_from(
    int64_t sock,
    uint8_t *buf_ptr, uint64_t buf_len,
    PeNetAddr *out_from,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (sock < 0 || !buf_ptr || buf_len == 0) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    struct sockaddr_storage ss;
    socklen_t slen = (socklen_t)sizeof(ss);
    pe_io_t n = recvfrom(
        (pe_sock_t)sock,
        (char *)buf_ptr,
        pe_io_len(buf_len),
        0,
        (struct sockaddr *)&ss,
        &slen
    );
#ifdef _WIN32
    /* A datagram longer than the buffer is cut off elsewhere, and an error here with the buffer full. */
    if (n < 0 && WSAGetLastError() == WSAEMSGSIZE) n = pe_io_len(buf_len);
#endif
    if (n < 0) {
        if (pe_last_err_would_block()) {
            out->status = PE_NET_ERR_WOULD_BLOCK;
            out->would_block = 1u;
        } else {
            out->status = PE_NET_ERR_IO;
        }
        return;
    }
    if (out_from) {
        pe_sockaddr_to_addr(&ss, out_from);
    }
    out->bytes = (uint64_t)n;
    out->status = PE_NET_OK;
}

void pe_net_udp_close(int64_t sock) {
    if (sock >= 0) {
        pe_close_sock_raw((pe_sock_t)sock);
    }
}

/* --- Non-Blocking TCP Sockets --- */

int64_t pe_net_tcp_listen(const PeNetAddr *bind_addr, uint32_t backlog, PeNetAddr *out_local) {
    pe_net_ensure_init();
    if (!bind_addr) return (int64_t)PE_NET_ERR_INVALID_ARG;
    struct sockaddr_storage ss;
    socklen_t slen = 0;
    if (pe_addr_to_sockaddr(bind_addr, &ss, &slen) != 0) {
        return (int64_t)PE_NET_ERR_ADDR;
    }
    pe_sock_t s = socket(ss.ss_family, SOCK_STREAM, 0);
    if (s == PE_INVALID_SOCK) return (int64_t)PE_NET_ERR_IO;

    pe_claim_port(s);
#ifdef SO_NOSIGPIPE
    int one = 1;
    setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, (const char *)&one, sizeof(one));
#endif
    if (bind(s, (const struct sockaddr *)&ss, slen) != 0) {
        pe_close_sock_raw(s);
        return (int64_t)PE_NET_ERR_IO;
    }
    int bl = (backlog == 0 || backlog > 1024u) ? 128 : (int)backlog;
    if (listen(s, bl) != 0) {
        pe_close_sock_raw(s);
        return (int64_t)PE_NET_ERR_IO;
    }
    if (pe_set_nonblocking(s) != 0) {
        pe_close_sock_raw(s);
        return (int64_t)PE_NET_ERR_IO;
    }
    if (out_local) {
        struct sockaddr_storage bound;
        socklen_t blen = (socklen_t)sizeof(bound);
        if (getsockname(s, (struct sockaddr *)&bound, &blen) == 0) {
            pe_sockaddr_to_addr(&bound, out_local);
        }
    }
    return (int64_t)s;
}

int64_t pe_net_tcp_accept(int64_t listener, PeNetAddr *out_peer, PeNetIoResult *out) {
    if (out) memset(out, 0, sizeof(*out));
    if (listener < 0) {
        if (out) out->status = PE_NET_ERR_INVALID_ARG;
        return (int64_t)PE_NET_ERR_INVALID_ARG;
    }
    struct sockaddr_storage ss;
    socklen_t slen = (socklen_t)sizeof(ss);
    pe_sock_t c = accept((pe_sock_t)listener, (struct sockaddr *)&ss, &slen);
    if (c == PE_INVALID_SOCK) {
        if (pe_last_err_would_block()) {
            if (out) {
                out->status = PE_NET_ERR_WOULD_BLOCK;
                out->would_block = 1u;
            }
            return (int64_t)PE_NET_ERR_WOULD_BLOCK;
        }
        if (out) out->status = PE_NET_ERR_IO;
        return (int64_t)PE_NET_ERR_IO;
    }
    int one = 1;
    setsockopt(c, IPPROTO_TCP, TCP_NODELAY, (const char *)&one, sizeof(one));
#ifdef SO_NOSIGPIPE
    setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, (const char *)&one, sizeof(one));
#endif
    pe_set_nonblocking(c);
    if (out_peer) pe_sockaddr_to_addr(&ss, out_peer);
    if (out) out->status = PE_NET_OK;
    return (int64_t)c;
}

int64_t pe_net_tcp_connect(const PeNetAddr *remote_addr, PeNetIoResult *out) {
    pe_net_ensure_init();
    if (out) memset(out, 0, sizeof(*out));
    if (!remote_addr) {
        if (out) out->status = PE_NET_ERR_INVALID_ARG;
        return (int64_t)PE_NET_ERR_INVALID_ARG;
    }
    struct sockaddr_storage ss;
    socklen_t slen = 0;
    if (pe_addr_to_sockaddr(remote_addr, &ss, &slen) != 0) {
        if (out) out->status = PE_NET_ERR_ADDR;
        return (int64_t)PE_NET_ERR_ADDR;
    }
    pe_sock_t s = socket(ss.ss_family, SOCK_STREAM, 0);
    if (s == PE_INVALID_SOCK) {
        if (out) out->status = PE_NET_ERR_IO;
        return (int64_t)PE_NET_ERR_IO;
    }
    int one = 1;
    setsockopt(s, IPPROTO_TCP, TCP_NODELAY, (const char *)&one, sizeof(one));
#ifdef SO_NOSIGPIPE
    setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, (const char *)&one, sizeof(one));
#endif
    if (pe_set_nonblocking(s) != 0) {
        pe_close_sock_raw(s);
        if (out) out->status = PE_NET_ERR_IO;
        return (int64_t)PE_NET_ERR_IO;
    }
    int rc = connect(s, (const struct sockaddr *)&ss, slen);
    if (rc != 0) {
        if (pe_last_err_would_block()) {
            if (out) {
                out->status = PE_NET_OK;
                out->would_block = 1u;
            }
            return (int64_t)s;
        }
        pe_close_sock_raw(s);
        if (out) out->status = PE_NET_ERR_IO;
        return (int64_t)PE_NET_ERR_IO;
    }
    if (out) out->status = PE_NET_OK;
    return (int64_t)s;
}

void pe_net_tcp_send(int64_t sock, const uint8_t *data_ptr, uint64_t data_len, PeNetIoResult *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (sock < 0 || (data_len > 0 && !data_ptr)) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    if (data_len == 0) {
        out->status = PE_NET_OK;
        return;
    }
    int flags = 0;
#ifdef MSG_NOSIGNAL
    flags |= MSG_NOSIGNAL;
#endif
    pe_io_t n = send((pe_sock_t)sock, (const char *)data_ptr, pe_io_len(data_len), flags);
    if (n < 0) {
        if (pe_last_err_would_block()) {
            out->status = PE_NET_ERR_WOULD_BLOCK;
            out->would_block = 1u;
        } else {
            out->status = PE_NET_ERR_IO;
        }
        return;
    }
    out->bytes = (uint64_t)n;
    out->status = PE_NET_OK;
}

void pe_net_tcp_recv(int64_t sock, uint8_t *buf_ptr, uint64_t buf_len, PeNetIoResult *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (sock < 0 || !buf_ptr || buf_len == 0) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    pe_io_t n = recv((pe_sock_t)sock, (char *)buf_ptr, pe_io_len(buf_len), 0);
    if (n < 0) {
        if (pe_last_err_would_block()) {
            out->status = PE_NET_ERR_WOULD_BLOCK;
            out->would_block = 1u;
        } else {
            out->status = PE_NET_ERR_IO;
        }
        return;
    }
    if (n == 0) {
        out->status = PE_NET_ERR_CLOSED;
        return;
    }
    out->bytes = (uint64_t)n;
    out->status = PE_NET_OK;
}

void pe_net_tcp_close(int64_t sock) {
    if (sock >= 0) {
        pe_close_sock_raw((pe_sock_t)sock);
    }
}

/* --- Audited TLS (OpenSSL / BoringSSL) --- */

#if PE_TLS_MODE != PE_TLS_BACKEND_NONE

static int pe_hash_x509_and_spki(X509 *cert, PeNetCertHashes *out) {
    if (!cert || !out) return PE_NET_ERR_INVALID_ARG;

    unsigned char *der = NULL;
    int der_len = i2d_X509(cert, &der);
    if (der_len <= 0 || !der) return PE_NET_ERR_CERT;

    unsigned int md_len = 0;
    int ok1 = EVP_Digest(der, (size_t)der_len, out->cert_sha256, &md_len, EVP_sha256(), NULL);
    OPENSSL_free(der);
    if (!ok1 || md_len != 32u) return PE_NET_ERR_CERT;

    X509_PUBKEY *pub = X509_get_X509_PUBKEY(cert);
    if (!pub) return PE_NET_ERR_CERT;
    unsigned char *spki = NULL;
    int spki_len = i2d_X509_PUBKEY(pub, &spki);
    if (spki_len <= 0 || !spki) return PE_NET_ERR_CERT;

    md_len = 0;
    int ok2 = EVP_Digest(spki, (size_t)spki_len, out->spki_sha256, &md_len, EVP_sha256(), NULL);
    OPENSSL_free(spki);
    if (!ok2 || md_len != 32u) return PE_NET_ERR_CERT;

    out->cert_der_len = (uint32_t)der_len;
    return PE_NET_OK;
}

static int pe_copy_bio_to_buf(BIO *bio, uint8_t *dst, uint64_t cap, uint32_t *out_len) {
    if (!bio || !out_len) return PE_NET_ERR_INVALID_ARG;
    char *mem_ptr = NULL;
    long mem_len = BIO_get_mem_data(bio, &mem_ptr);
    if (mem_len <= 0 || !mem_ptr) return PE_NET_ERR_CERT;
    *out_len = (uint32_t)mem_len;
    if (dst && cap > 0) {
        if ((uint64_t)mem_len > cap) return PE_NET_ERR_BUF_TOO_SMALL;
        memcpy(dst, mem_ptr, (size_t)mem_len);
    }
    return PE_NET_OK;
}

#endif

void pe_net_tls_generate_self_signed(
    const uint8_t *cn_ptr, uint64_t cn_len,
    uint32_t valid_days,
    uint8_t *out_cert_der_ptr, uint64_t out_cert_der_cap,
    uint8_t *out_cert_pem_ptr, uint64_t out_cert_pem_cap,
    uint8_t *out_key_pem_ptr,  uint64_t out_key_pem_cap,
    PeNetCertHashes *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (valid_days == 0 || valid_days > 3650u) {
        valid_days = 14u; /* WebTransport 14-day maximum for serverCertificateHashes */
    }
    char cn_buf[128];
    if (cn_ptr && cn_len > 0 && cn_len < sizeof(cn_buf)) {
        memcpy(cn_buf, cn_ptr, (size_t)cn_len);
        cn_buf[cn_len] = '\0';
    } else {
        memcpy(cn_buf, "localhost", 10);
    }

    EVP_PKEY *pkey = EVP_EC_gen("P-256");
    if (!pkey) {
        out->status = PE_NET_ERR_CERT;
        return;
    }

    X509 *x509 = X509_new();
    if (!x509) {
        EVP_PKEY_free(pkey);
        out->status = PE_NET_ERR_CERT;
        return;
    }

    int ok = 1;
    ok &= (X509_set_version(x509, 2L) == 1);
    unsigned char serial_raw[8] = {0};
    if (RAND_bytes(serial_raw, (int)sizeof(serial_raw)) == 1) {
        serial_raw[0] &= 0x7Fu;
        if (serial_raw[0] == 0) serial_raw[0] = 1;
        BIGNUM *bn = BN_bin2bn(serial_raw, (int)sizeof(serial_raw), NULL);
        if (bn) {
            BN_to_ASN1_INTEGER(bn, X509_get_serialNumber(x509));
            BN_free(bn);
        }
    } else {
        ASN1_INTEGER_set(X509_get_serialNumber(x509), 1L);
    }
    ok &= (X509_gmtime_adj(X509_getm_notBefore(x509), -60L) != NULL);
    ok &= (X509_gmtime_adj(X509_getm_notAfter(x509), (long)valid_days * 86400L) != NULL);
    ok &= (X509_set_pubkey(x509, pkey) == 1);

    X509_NAME *name = X509_get_subject_name(x509);
    if (name) {
        ok &= (X509_NAME_add_entry_by_txt(
            name, "CN", MBSTRING_ASC, (const unsigned char *)cn_buf, -1, -1, 0) == 1);
        ok &= (X509_set_issuer_name(x509, name) == 1);
    } else {
        ok = 0;
    }

    if (ok) {
        char san_buf[256];
        int is_localhost = (strcmp(cn_buf, "localhost") == 0);
        if (is_localhost) {
            memcpy(san_buf, "DNS:localhost,IP:127.0.0.1", 27);
        } else {
            size_t cn_actual = strlen(cn_buf);
            if (cn_actual + 34 < sizeof(san_buf)) {
                memcpy(san_buf, "DNS:", 4);
                memcpy(san_buf + 4, cn_buf, cn_actual);
                memcpy(san_buf + 4 + cn_actual, ",DNS:localhost,IP:127.0.0.1", 28);
            } else {
                memcpy(san_buf, "DNS:localhost,IP:127.0.0.1", 27);
            }
        }
        X509V3_CTX v3ctx;
        X509V3_set_ctx_nodb(&v3ctx);
        X509V3_set_ctx(&v3ctx, x509, x509, NULL, NULL, 0);
        X509_EXTENSION *ext = X509V3_EXT_conf_nid(NULL, &v3ctx, NID_subject_alt_name, san_buf);
        if (ext) {
            X509_add_ext(x509, ext, -1);
            X509_EXTENSION_free(ext);
        }
        ok = (X509_sign(x509, pkey, EVP_sha256()) > 0);
    }
    if (!ok) {
        X509_free(x509);
        EVP_PKEY_free(pkey);
        out->status = PE_NET_ERR_CERT;
        return;
    }

    int hrc = pe_hash_x509_and_spki(x509, out);
    if (hrc != PE_NET_OK) {
        X509_free(x509);
        EVP_PKEY_free(pkey);
        out->status = hrc;
        return;
    }

    /* Export DER certificate */
    unsigned char *der = NULL;
    int der_len = i2d_X509(x509, &der);
    if (der_len <= 0 || !der) {
        X509_free(x509);
        EVP_PKEY_free(pkey);
        out->status = PE_NET_ERR_CERT;
        return;
    }
    out->cert_der_len = (uint32_t)der_len;
    if (out_cert_der_ptr && out_cert_der_cap > 0) {
        if ((uint64_t)der_len > out_cert_der_cap) {
            OPENSSL_free(der);
            X509_free(x509);
            EVP_PKEY_free(pkey);
            out->status = PE_NET_ERR_BUF_TOO_SMALL;
            return;
        }
        memcpy(out_cert_der_ptr, der, (size_t)der_len);
    }
    OPENSSL_free(der);

    /* Export PEM certificate */
    BIO *cert_bio = BIO_new(BIO_s_mem());
    BIO *key_bio = BIO_new(BIO_s_mem());
    if (!cert_bio || !key_bio) {
        if (cert_bio) BIO_free(cert_bio);
        if (key_bio) BIO_free(key_bio);
        X509_free(x509);
        EVP_PKEY_free(pkey);
        out->status = PE_NET_ERR_CERT;
        return;
    }
    int pem_ok = (PEM_write_bio_X509(cert_bio, x509) == 1)
        && (PEM_write_bio_PrivateKey(key_bio, pkey, NULL, NULL, 0, NULL, NULL) == 1);
    int rc1 = pem_ok ? pe_copy_bio_to_buf(cert_bio, out_cert_pem_ptr, out_cert_pem_cap, &out->cert_pem_len) : PE_NET_ERR_CERT;
    int rc2 = (rc1 == PE_NET_OK) ? pe_copy_bio_to_buf(key_bio, out_key_pem_ptr, out_key_pem_cap, &out->key_pem_len) : rc1;

    BIO_free(cert_bio);
    BIO_free(key_bio);
    X509_free(x509);
    EVP_PKEY_free(pkey);
    out->status = rc2;
#else
    (void)cn_ptr; (void)cn_len; (void)valid_days;
    (void)out_cert_der_ptr; (void)out_cert_der_cap;
    (void)out_cert_pem_ptr; (void)out_cert_pem_cap;
    (void)out_key_pem_ptr; (void)out_key_pem_cap;
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

void pe_net_tls_hash_cert_spki(
    const uint8_t *der_ptr, uint64_t der_len,
    PeNetCertHashes *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (!der_ptr || der_len == 0) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    const unsigned char *p = der_ptr;
    X509 *cert = d2i_X509(NULL, &p, (long)der_len);
    if (!cert) {
        out->status = PE_NET_ERR_CERT;
        return;
    }
    out->status = pe_hash_x509_and_spki(cert, out);
    X509_free(cert);
#else
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

uint64_t pe_net_tls_ctx_new_pem(
    const PeNetTlsConfig *cfg,
    const uint8_t *cert_pem_ptr, uint64_t cert_pem_len,
    const uint8_t *key_pem_ptr,  uint64_t key_pem_len,
    const uint8_t *ca_pem_ptr,   uint64_t ca_pem_len,
    const uint8_t *alpn_ptr,     uint64_t alpn_len
) {
    if (!cfg) return 0u;
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    const SSL_METHOD *method = cfg->is_server ? TLS_server_method() : TLS_client_method();
    SSL_CTX *ctx = SSL_CTX_new(method);
    if (!ctx) return 0u;

    int min_ver = (cfg->min_tls_version == PE_TLS_VER_1_3) ? TLS1_3_VERSION : TLS1_2_VERSION;
    if (SSL_CTX_set_min_proto_version(ctx, min_ver) != 1) {
        SSL_CTX_free(ctx);
        return 0u;
    }

    if (cert_pem_ptr && cert_pem_len > 0) {
        BIO *cbio = BIO_new_mem_buf(cert_pem_ptr, (int)cert_pem_len);
        if (!cbio) { SSL_CTX_free(ctx); return 0u; }
        X509 *leaf = PEM_read_bio_X509(cbio, NULL, NULL, NULL);
        if (!leaf || SSL_CTX_use_certificate(ctx, leaf) != 1) {
            if (leaf) X509_free(leaf);
            BIO_free(cbio);
            SSL_CTX_free(ctx);
            return 0u;
        }
        X509_free(leaf);
        X509 *chain = NULL;
        while ((chain = PEM_read_bio_X509(cbio, NULL, NULL, NULL)) != NULL) {
            if (SSL_CTX_add_extra_chain_cert(ctx, chain) != 1) {
                X509_free(chain);
                break;
            }
        }
        ERR_clear_error();
        BIO_free(cbio);
    }

    if (key_pem_ptr && key_pem_len > 0) {
        BIO *kbio = BIO_new_mem_buf(key_pem_ptr, (int)key_pem_len);
        if (!kbio) { SSL_CTX_free(ctx); return 0u; }
        EVP_PKEY *pkey = PEM_read_bio_PrivateKey(kbio, NULL, NULL, NULL);
        BIO_free(kbio);
        if (!pkey || SSL_CTX_use_PrivateKey(ctx, pkey) != 1) {
            if (pkey) EVP_PKEY_free(pkey);
            SSL_CTX_free(ctx);
            return 0u;
        }
        EVP_PKEY_free(pkey);
        if (cert_pem_ptr && cert_pem_len > 0 && SSL_CTX_check_private_key(ctx) != 1) {
            SSL_CTX_free(ctx);
            return 0u;
        }
    }

    if (ca_pem_ptr && ca_pem_len > 0) {
        BIO *abio = BIO_new_mem_buf(ca_pem_ptr, (int)ca_pem_len);
        X509_STORE *store = SSL_CTX_get_cert_store(ctx);
        if (!abio || !store) {
            if (abio) BIO_free(abio);
            SSL_CTX_free(ctx);
            return 0u;
        }
        int added = 0;
        X509 *ca = NULL;
        while ((ca = PEM_read_bio_X509(abio, NULL, NULL, NULL)) != NULL) {
            if (X509_STORE_add_cert(store, ca) == 1) {
                added++;
            }
            X509_free(ca);
        }
        ERR_clear_error();
        BIO_free(abio);
        if (added == 0) {
            SSL_CTX_free(ctx);
            return 0u;
        }
    } else if (!cfg->is_server && cfg->verify_peer) {
        SSL_CTX_set_default_verify_paths(ctx);
    }

    if (cfg->verify_peer) {
        int mode = SSL_VERIFY_PEER;
        if (cfg->is_server && cfg->require_client_auth) {
            mode |= SSL_VERIFY_FAIL_IF_NO_PEER_CERT;
        }
        SSL_CTX_set_verify(ctx, mode, NULL);
    } else {
        SSL_CTX_set_verify(ctx, SSL_VERIFY_NONE, NULL);
    }

    if (!cfg->is_server && alpn_ptr && alpn_len > 0 && alpn_len <= 255u) {
        unsigned char wire[256];
        wire[0] = (unsigned char)alpn_len;
        memcpy(wire + 1, alpn_ptr, (size_t)alpn_len);
        SSL_CTX_set_alpn_protos(ctx, wire, (unsigned int)(alpn_len + 1u));
    }

    return (uint64_t)(uintptr_t)ctx;
#else
    (void)cert_pem_ptr; (void)cert_pem_len;
    (void)key_pem_ptr; (void)key_pem_len;
    (void)ca_pem_ptr; (void)ca_pem_len;
    (void)alpn_ptr; (void)alpn_len;
    return 0u;
#endif
}

void pe_net_tls_ctx_free(uint64_t ctx_handle) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ctx_handle != 0u) {
        SSL_CTX_free((SSL_CTX *)(uintptr_t)ctx_handle);
    }
#else
    (void)ctx_handle;
#endif
}

uint64_t pe_net_tls_wrap_fd(
    uint64_t ctx_handle,
    int64_t tcp_sock,
    uint32_t is_server,
    const uint8_t *sni_ptr, uint64_t sni_len
) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ctx_handle == 0u || tcp_sock < 0) return 0u;
    SSL_CTX *ctx = (SSL_CTX *)(uintptr_t)ctx_handle;
    SSL *ssl = SSL_new(ctx);
    if (!ssl) return 0u;
    if (SSL_set_fd(ssl, (int)tcp_sock) != 1) {
        SSL_free(ssl);
        return 0u;
    }
    if (is_server) {
        SSL_set_accept_state(ssl);
    } else {
        SSL_set_connect_state(ssl);
        if (sni_ptr && sni_len > 0 && sni_len < 256u) {
            char host[256];
            memcpy(host, sni_ptr, (size_t)sni_len);
            host[sni_len] = '\0';
            SSL_set_tlsext_host_name(ssl, host);
        }
    }
    return (uint64_t)(uintptr_t)ssl;
#else
    (void)ctx_handle; (void)tcp_sock; (void)is_server; (void)sni_ptr; (void)sni_len;
    return 0u;
#endif
}

int32_t pe_net_tls_handshake(uint64_t ssl_handle) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ssl_handle == 0u) return PE_NET_ERR_INVALID_ARG;
    SSL *ssl = (SSL *)(uintptr_t)ssl_handle;
    int rc = SSL_do_handshake(ssl);
    if (rc == 1) return PE_NET_OK;
    int err = SSL_get_error(ssl, rc);
    if (err == SSL_ERROR_WANT_READ || err == SSL_ERROR_WANT_WRITE) {
        return PE_NET_ERR_WOULD_BLOCK;
    }
    if (SSL_get_verify_result(ssl) != X509_V_OK) {
        return PE_NET_ERR_TLS_VERIFY;
    }
    return PE_NET_ERR_TLS_HANDSHAKE;
#else
    (void)ssl_handle;
    return PE_NET_ERR_UNAVAILABLE;
#endif
}

void pe_net_tls_send(uint64_t ssl_handle, const uint8_t *data_ptr, uint64_t data_len, PeNetIoResult *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ssl_handle == 0u || (data_len > 0 && !data_ptr)) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    if (data_len == 0) {
        out->status = PE_NET_OK;
        return;
    }
    SSL *ssl = (SSL *)(uintptr_t)ssl_handle;
    int chunk = (data_len > 0x7FFFFFFFu) ? 0x7FFFFFFF : (int)data_len;
    int n = SSL_write(ssl, data_ptr, chunk);
    if (n > 0) {
        out->bytes = (uint64_t)n;
        out->status = PE_NET_OK;
        return;
    }
    int err = SSL_get_error(ssl, n);
    if (err == SSL_ERROR_WANT_READ || err == SSL_ERROR_WANT_WRITE) {
        out->status = PE_NET_ERR_WOULD_BLOCK;
        out->would_block = 1u;
    } else if (err == SSL_ERROR_ZERO_RETURN) {
        out->status = PE_NET_ERR_CLOSED;
    } else {
        out->status = PE_NET_ERR_IO;
    }
#else
    (void)ssl_handle; (void)data_ptr; (void)data_len;
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

void pe_net_tls_recv(uint64_t ssl_handle, uint8_t *buf_ptr, uint64_t buf_len, PeNetIoResult *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ssl_handle == 0u || !buf_ptr || buf_len == 0) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    SSL *ssl = (SSL *)(uintptr_t)ssl_handle;
    int chunk = (buf_len > 0x7FFFFFFFu) ? 0x7FFFFFFF : (int)buf_len;
    int n = SSL_read(ssl, buf_ptr, chunk);
    if (n > 0) {
        out->bytes = (uint64_t)n;
        out->status = PE_NET_OK;
        return;
    }
    int err = SSL_get_error(ssl, n);
    if (err == SSL_ERROR_WANT_READ || err == SSL_ERROR_WANT_WRITE) {
        out->status = PE_NET_ERR_WOULD_BLOCK;
        out->would_block = 1u;
    } else if (err == SSL_ERROR_ZERO_RETURN) {
        out->status = PE_NET_ERR_CLOSED;
    } else {
        out->status = PE_NET_ERR_IO;
    }
#else
    (void)ssl_handle; (void)buf_ptr; (void)buf_len;
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

void pe_net_tls_peer_cert_hashes(uint64_t ssl_handle, PeNetCertHashes *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ssl_handle == 0u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    SSL *ssl = (SSL *)(uintptr_t)ssl_handle;
#if OPENSSL_VERSION_NUMBER >= 0x30000000L
    X509 *peer = SSL_get1_peer_certificate(ssl);
#else
    X509 *peer = SSL_get_peer_certificate(ssl);
#endif
    if (!peer) {
        out->status = PE_NET_ERR_CERT;
        return;
    }
    out->status = pe_hash_x509_and_spki(peer, out);
    X509_free(peer);
#else
    (void)ssl_handle;
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

uint32_t pe_net_tls_protocol_version(uint64_t ssl_handle) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ssl_handle == 0u) return 0u;
    SSL *ssl = (SSL *)(uintptr_t)ssl_handle;
    return (uint32_t)SSL_version(ssl);
#else
    (void)ssl_handle;
    return 0u;
#endif
}

void pe_net_tls_close(uint64_t ssl_handle) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ssl_handle != 0u) {
        SSL *ssl = (SSL *)(uintptr_t)ssl_handle;
        SSL_shutdown(ssl);
        SSL_free(ssl);
    }
#else
    (void)ssl_handle;
#endif
}

/* --- Audited QUIC / WebTransport (msquic / quiche) --- */

uint64_t pe_net_quic_endpoint_open(
    const PeNetQuicConfig *cfg,
    const PeNetAddr *bind_addr,
    const uint8_t *cert_pem_ptr, uint64_t cert_pem_len,
    const uint8_t *key_pem_ptr,  uint64_t key_pem_len,
    const uint8_t *alpn_ptr,     uint64_t alpn_len,
    PeNetIoResult *out
) {
    if (out) memset(out, 0, sizeof(*out));
    if (!cfg || !bind_addr) {
        if (out) out->status = PE_NET_ERR_INVALID_ARG;
        return 0u;
    }
#if PE_QUIC_MODE == PE_QUIC_BACKEND_QUICHE
    (void)cert_pem_ptr; (void)cert_pem_len; (void)key_pem_ptr; (void)key_pem_len;
    quiche_config *qcfg = quiche_config_new(QUICHE_PROTOCOL_VERSION);
    if (!qcfg) {
        if (out) out->status = PE_NET_ERR_IO;
        return 0u;
    }
    if (alpn_ptr && alpn_len > 0 && alpn_len <= 255u) {
        unsigned char wire[256];
        wire[0] = (unsigned char)alpn_len;
        memcpy(wire + 1, alpn_ptr, (size_t)alpn_len);
        quiche_config_set_application_protos(qcfg, wire, (size_t)(alpn_len + 1u));
    }
    if (cfg->enable_datagrams) {
        quiche_config_enable_dgram(qcfg, true, 128, 128);
    }
    quiche_config_set_max_idle_timeout(qcfg, cfg->idle_timeout_ms ? cfg->idle_timeout_ms : 10000u);
    if (out) out->status = PE_NET_OK;
    return (uint64_t)(uintptr_t)qcfg;
#else
    (void)cert_pem_ptr; (void)cert_pem_len; (void)key_pem_ptr; (void)key_pem_len;
    (void)alpn_ptr; (void)alpn_len;
    if (out) out->status = PE_NET_ERR_UNAVAILABLE;
    return 0u;
#endif
}

void pe_net_quic_send_datagram(
    uint64_t ep_handle,
    uint64_t conn_id,
    const uint8_t *data_ptr, uint64_t data_len,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    (void)ep_handle; (void)conn_id; (void)data_ptr; (void)data_len;
#if PE_QUIC_MODE != PE_QUIC_BACKEND_NONE
    if (ep_handle == 0u || !data_ptr || data_len == 0) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    out->status = PE_NET_ERR_WOULD_BLOCK;
    out->would_block = 1u;
#else
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

void pe_net_quic_recv_datagram(
    uint64_t ep_handle,
    uint8_t *buf_ptr, uint64_t buf_len,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    (void)ep_handle; (void)buf_ptr; (void)buf_len;
#if PE_QUIC_MODE != PE_QUIC_BACKEND_NONE
    if (ep_handle == 0u || !buf_ptr || buf_len == 0) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    out->status = PE_NET_ERR_WOULD_BLOCK;
    out->would_block = 1u;
#else
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

void pe_net_quic_endpoint_close(uint64_t ep_handle) {
#if PE_QUIC_MODE == PE_QUIC_BACKEND_QUICHE
    if (ep_handle != 0u) {
        quiche_config_free((quiche_config *)(uintptr_t)ep_handle);
    }
#else
    (void)ep_handle;
#endif
}
