/*
 * pe_net_tls_shim.c: Thin C23 native networking and TLS/DTLS (OpenSSL/BoringSSL)
 * shim for `ffi/net-tls/`.
 *
 * Uses `__has_include(...)` optional-library detection so it links live against
 * OpenSSL 3/4 or BoringSSL when headers/libs are installed, and provides
 * non-blocking UDP/TCP sockets on POSIX (macOS/Linux) and Winsock2 (Windows).
 */

#include "pe_net_tls_shim.h"

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#include <mstcpip.h>
#include <windows.h>
#include <limits.h>
typedef SOCKET pe_sock_t;
typedef int pe_io_t;    /* what send and recv return */
typedef int pe_iolen_t; /* how they take a length */
typedef HMODULE pe_dylib_t;
#define PE_IO_LEN_MAX ((uint64_t)INT_MAX)
#define PE_INVALID_SOCK INVALID_SOCKET
#ifndef SIO_UDP_CONNRESET
#define SIO_UDP_CONNRESET _WSAIOW(IOC_VENDOR, 12)
#endif
#else
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netdb.h>
#include <netinet/tcp.h>
#include <signal.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>
typedef int pe_sock_t;
typedef ssize_t pe_io_t;
typedef size_t pe_iolen_t;
typedef void *pe_dylib_t;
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

#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
/* Whether OpenSSL is there. On Windows its two libraries lie beside the program and load late, so a game
 * without rooms never reads them. A call into a library that is missing would end the program, so everything
 * that makes a first object of OpenSSL asks here. All other calls take an object that came from those. */
static int pe_tls_ready(void) {
#ifdef _WIN32
    static volatile LONG known = 0; /* 1 there, 2 missing */
    LONG state = InterlockedCompareExchange(&known, 0, 0);
    if (state == 0) {
        state = LoadLibraryW(L"libcrypto-3.dll") && LoadLibraryW(L"libssl-3.dll") ? 1 : 2;
        InterlockedExchange(&known, state);
    }
    return state == 1;
#else
    return 1;
#endif
}
#endif

static uint64_t pe_now_ns(void) {
#ifdef _WIN32
    return (uint64_t)GetTickCount64() * 1000000ull;
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) == 0) {
        return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
    }
    return 0ull;
#endif
}

static uint64_t pe_random_u64(void) {
    uint64_t v = 0u;
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (pe_tls_ready() && RAND_bytes((unsigned char *)&v, (int)sizeof(v)) == 1 && v != 0u) {
        return v;
    }
#endif
    static uint64_t state = 0x9E3779B97F4A7C15ull;
    state ^= pe_now_ns() + 0x517CC1B727220A95ull;
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    v = state * 2685821657736338717ull;
    return v ? v : 1ull;
}

static void *pe_dylib_sym(pe_dylib_t lib, const char *name) {
    if (!lib || !name) return NULL;
#ifdef _WIN32
    return (void *)(uintptr_t)GetProcAddress(lib, name);
#else
    return dlsym(lib, name);
#endif
}

/* Forward declarations for capability probing */
static uint32_t pe_rtc_probe_backend(void);
static uint32_t pe_opus_probe_backend(void);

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
    out->tls_backend = PE_TLS_BACKEND_NONE;
    out->has_udp = 1u;
    out->has_tcp = 1u;
    out->max_datagram_bytes = 1200u;
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (pe_tls_ready()) {
        out->tls_backend = PE_TLS_MODE;
        out->tls_version_num = (uint32_t)(OPENSSL_VERSION_NUMBER & 0xFFFFFFFFu);
        out->flags |= 1u; /* TLS 1.3 capable */
        out->flags |= 2u; /* ECDSA P-256 self-signed certgen capable */
        out->flags |= 4u; /* SPKI SHA-256 pinning capable */
        out->flags |= 8u; /* DTLS 1.2 datagrams */
        out->dtls = 1u;
    }
#endif
    if (pe_rtc_probe_backend() == PE_RTC_BACKEND_LIBDC) {
        out->flags |= 16u; /* Native libdatachannel loaded dynamically */
    }
    out->flags |= 32u; /* WebRTC DataChannel active (native or UDP loopback) */
    if (pe_opus_probe_backend() == PE_OPUS_BACKEND_LIBOPUS) {
        out->flags |= 64u; /* Native libopus loaded dynamically */
    }
    out->flags |= 128u; /* 48 kHz VOIP codec active (libopus or IMA-ADPCM fallback) */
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
    out->report_size       = (uint32_t)sizeof(PeNetLayoutReport);
    out->report_align      = (uint32_t)_Alignof(PeNetLayoutReport);
    out->rtc_stats_size    = (uint32_t)sizeof(PeNetRtcStats);
    out->rtc_stats_align   = (uint32_t)_Alignof(PeNetRtcStats);
    out->opus_info_size    = (uint32_t)sizeof(PeNetOpusInfo);
    out->opus_info_align   = (uint32_t)_Alignof(PeNetOpusInfo);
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

int32_t pe_net_resolve(const uint8_t *host_ptr, uint64_t host_len, uint16_t port, PeNetAddr *out, uint64_t out_len) {
    if (!out || out_len == 0u) return PE_NET_ERR_INVALID_ARG;
    if (!host_ptr || host_len == 0u || host_len > 253u) return PE_NET_ERR_INVALID_ARG;
    pe_net_ensure_init();
    char host[256];
    memcpy(host, host_ptr, (size_t)host_len);
    host[host_len] = '\0';
    struct addrinfo want;
    memset(&want, 0, sizeof(want));
    want.ai_family = AF_UNSPEC;
    want.ai_socktype = SOCK_STREAM;
    struct addrinfo *found = NULL;
    if (getaddrinfo(host, NULL, &want, &found) != 0) return PE_NET_ERR_ADDR;
    int32_t count = 0;
    for (struct addrinfo *a = found; a && (uint64_t)count < out_len; a = a->ai_next) {
        if (a->ai_family != AF_INET && a->ai_family != AF_INET6) continue;
        struct sockaddr_storage ss;
        memset(&ss, 0, sizeof(ss));
        memcpy(&ss, a->ai_addr, (size_t)a->ai_addrlen);
        memset(&out[count], 0, sizeof(out[count]));
        pe_sockaddr_to_addr(&ss, &out[count]);
        out[count].port = port;
        count++;
    }
    freeaddrinfo(found);
    return count > 0 ? count : PE_NET_ERR_ADDR;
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
    if (!pe_tls_ready()) {
        out->status = PE_NET_ERR_UNAVAILABLE;
        return;
    }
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
    if (!pe_tls_ready()) {
        out->status = PE_NET_ERR_UNAVAILABLE;
        return;
    }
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
    if (!pe_tls_ready()) return 0u;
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
#if defined(_WIN32) && !defined(OPENSSL_IS_BORINGSSL)
        /* Those are folders that Windows does not have. It keeps the authorities that it trusts in a store. */
        SSL_CTX_load_verify_store(ctx, "org.openssl.winstore://");
        ERR_clear_error();
#endif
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

    /* The sockets never block, so a write may take a part, and the caller's buffer may have moved
     * or grown by the time it repeats the rest. */
    SSL_CTX_set_mode(ctx, SSL_MODE_ENABLE_PARTIAL_WRITE | SSL_MODE_ACCEPT_MOVING_WRITE_BUFFER);
    if (cfg->is_server) {
        /* A server that asks for certificates refuses to resume a session without this. */
        static const unsigned char name[] = "psychoengine";
        SSL_CTX_set_session_id_context(ctx, name, (unsigned int)(sizeof(name) - 1u));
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

/* OpenSSL writes with write(), which raises SIGPIPE when the other side is gone. That would end the
 * whole server because one player left. */
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
static void pe_quiet_broken_pipe(int64_t tcp_sock) {
#if defined(SO_NOSIGPIPE)
    int one = 1;
    setsockopt((pe_sock_t)tcp_sock, SOL_SOCKET, SO_NOSIGPIPE, (const char *)&one, sizeof(one));
#elif defined(SIGPIPE)
    struct sigaction now;
    (void)tcp_sock;
    if (sigaction(SIGPIPE, NULL, &now) == 0 && now.sa_handler == SIG_DFL) {
        signal(SIGPIPE, SIG_IGN);
    }
#else
    (void)tcp_sock;
#endif
}
#endif

#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
/* A connection that has not started. A client wants a certificate that is good for the name `sni`. */
static SSL *pe_tls_begin(uint64_t ctx_handle, uint32_t is_server, const uint8_t *sni_ptr, uint64_t sni_len) {
    SSL *ssl = ctx_handle != 0u ? SSL_new((SSL_CTX *)(uintptr_t)ctx_handle) : NULL;
    if (!ssl) return NULL;
    if (is_server) {
        SSL_set_accept_state(ssl);
        return ssl;
    }
    SSL_set_connect_state(ssl);
    if (sni_ptr && sni_len > 0 && sni_len < 256u) {
        char host[256];
        memcpy(host, sni_ptr, (size_t)sni_len);
        host[sni_len] = '\0';
        /* A certificate counts only for the server that it names. Without this, whoever has any
         * certificate of a known authority could answer for every other server. */
        X509_VERIFY_PARAM *param = SSL_get0_param(ssl);
        if (X509_VERIFY_PARAM_set1_ip_asc(param, host) != 1) {
            ERR_clear_error();
            if (X509_VERIFY_PARAM_set1_host(param, host, 0) != 1) {
                SSL_free(ssl);
                return NULL;
            }
            SSL_set_tlsext_host_name(ssl, host);
        }
    }
    return ssl;
}

/* What belongs to a connection of pe_net_tls_wrap_apart. */
typedef struct PeTlsApart {
    BIO *far_end;  /* What OpenSSL wrote, and what it has to read */
    uint64_t owed; /* Bytes that are encrypted and still lie there. The caller has not heard that they went */
    int hears;     /* Whether the last call was one that may wait for the other side */
} PeTlsApart;

/* NULL for a connection that OpenSSL reads and writes itself. */
static PeTlsApart *pe_tls_apart(uint64_t ssl_handle) {
    return ssl_handle != 0u ? (PeTlsApart *)SSL_get_app_data((SSL *)(uintptr_t)ssl_handle) : NULL;
}
#endif

uint64_t pe_net_tls_wrap_fd(
    uint64_t ctx_handle,
    int64_t tcp_sock,
    uint32_t is_server,
    const uint8_t *sni_ptr, uint64_t sni_len
) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    SSL *ssl = tcp_sock >= 0 ? pe_tls_begin(ctx_handle, is_server, sni_ptr, sni_len) : NULL;
    if (!ssl) return 0u;
    if (SSL_set_fd(ssl, (int)tcp_sock) != 1) {
        SSL_free(ssl);
        return 0u;
    }
    pe_quiet_broken_pipe(tcp_sock);
    return (uint64_t)(uintptr_t)ssl;
#else
    (void)ctx_handle; (void)tcp_sock; (void)is_server; (void)sni_ptr; (void)sni_len;
    return 0u;
#endif
}

/* A connection whose encrypted bytes the caller carries: out with pe_net_tls_out and pe_net_tls_went, in with
 * pe_net_tls_room and pe_net_tls_came. For sockets that OpenSSL cannot use, as those of the standard library on
 * Windows. pe_net_tls_send counts bytes only after their encrypted form went out, so until then it asks to wait. */
uint64_t pe_net_tls_wrap_apart(uint64_t ctx_handle, uint32_t is_server, const uint8_t *sni_ptr, uint64_t sni_len) {
#if PE_TLS_MODE == PE_TLS_BACKEND_OPENSSL
    SSL *ssl = pe_tls_begin(ctx_handle, is_server, sni_ptr, sni_len);
    PeTlsApart *apart = ssl ? (PeTlsApart *)calloc(1u, sizeof(PeTlsApart)) : NULL;
    BIO *near_end = NULL;
    /* More than the largest record, which has 16 KiB and its wrapping */
    if (!apart || BIO_new_bio_pair(&near_end, 32768u, &apart->far_end, 32768u) != 1) {
        free(apart);
        SSL_free(ssl);
        ERR_clear_error();
        return 0u;
    }
    SSL_set_bio(ssl, near_end, near_end);
    SSL_set_app_data(ssl, apart);
    return (uint64_t)(uintptr_t)ssl;
#else
    (void)ctx_handle; (void)is_server; (void)sni_ptr; (void)sni_len;
    return 0u;
#endif
}

/* Copies what has to go out next, and leaves it there. 0 when there is nothing. */
uint64_t pe_net_tls_out(uint64_t ssl_handle, uint8_t *buf_ptr, uint64_t buf_len) {
#if PE_TLS_MODE == PE_TLS_BACKEND_OPENSSL
    PeTlsApart *apart = pe_tls_apart(ssl_handle);
    char *at = NULL;
    int there = apart && buf_ptr ? BIO_nread0(apart->far_end, &at) : 0;
    if (there <= 0) return 0u;
    uint64_t n = (uint64_t)there < buf_len ? (uint64_t)there : buf_len;
    memcpy(buf_ptr, at, (size_t)n);
    return n;
#else
    (void)ssl_handle; (void)buf_ptr; (void)buf_len;
    return 0u;
#endif
}

/* This many bytes of pe_net_tls_out are on their way. */
void pe_net_tls_went(uint64_t ssl_handle, uint64_t count) {
#if PE_TLS_MODE == PE_TLS_BACKEND_OPENSSL
    PeTlsApart *apart = pe_tls_apart(ssl_handle);
    char *at = NULL;
    if (apart && count > 0u && count <= INT32_MAX) (void)BIO_nread(apart->far_end, &at, (int)count);
#else
    (void)ssl_handle; (void)count;
#endif
}

/* How many bytes of the other side the last call still wants. More have to stay on the socket: nobody would hear
 * of them once they are here. So 0 while only bytes of our own have to go out. */
uint64_t pe_net_tls_room(uint64_t ssl_handle) {
#if PE_TLS_MODE == PE_TLS_BACKEND_OPENSSL
    PeTlsApart *apart = pe_tls_apart(ssl_handle);
    if (!apart || !apart->hears || !SSL_want_read((SSL *)(uintptr_t)ssl_handle)) return 0u;
    return (uint64_t)BIO_ctrl_get_read_request(apart->far_end);
#else
    (void)ssl_handle;
    return 0u;
#endif
}

/* Hands over what the other side sent, no more than there is room for. */
void pe_net_tls_came(uint64_t ssl_handle, const uint8_t *data_ptr, uint64_t data_len) {
#if PE_TLS_MODE == PE_TLS_BACKEND_OPENSSL
    PeTlsApart *apart = pe_tls_apart(ssl_handle);
    if (apart && data_ptr && data_len > 0u && data_len <= INT32_MAX) (void)BIO_write(apart->far_end, data_ptr, (int)data_len);
#else
    (void)ssl_handle; (void)data_ptr; (void)data_len;
#endif
}

/* Says goodbye. What has to go out for it still needs pe_net_tls_out before pe_net_tls_close. */
void pe_net_tls_goodbye(uint64_t ssl_handle) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ssl_handle == 0u) return;
    PeTlsApart *apart = pe_tls_apart(ssl_handle);
    if (apart) apart->hears = 0;
    ERR_clear_error();
    SSL_shutdown((SSL *)(uintptr_t)ssl_handle);
    ERR_clear_error();
#else
    (void)ssl_handle;
#endif
}

int32_t pe_net_tls_handshake(uint64_t ssl_handle) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (ssl_handle == 0u) return PE_NET_ERR_INVALID_ARG;
    SSL *ssl = (SSL *)(uintptr_t)ssl_handle;
    /* SSL_get_error also looks at what an earlier connection of this thread left behind. */
    PeTlsApart *apart = pe_tls_apart(ssl_handle);
    if (apart) apart->hears = 1;
    ERR_clear_error();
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
    PeTlsApart *apart = pe_tls_apart(ssl_handle);
    if (apart) apart->hears = apart->owed == 0u;
    if (apart && apart->owed != 0u) {
        if (BIO_ctrl_pending(apart->far_end) != 0u) {
            out->status = PE_NET_ERR_WOULD_BLOCK;
            out->would_block = 1u;
        } else {
            out->bytes = apart->owed;
            apart->owed = 0u;
        }
        return;
    }
    int chunk = (data_len > 0x7FFFFFFFu) ? 0x7FFFFFFF : (int)data_len;
    ERR_clear_error();
    int n = SSL_write(ssl, data_ptr, chunk);
    if (n > 0 && apart) {
        apart->owed = (uint64_t)n;
        out->status = PE_NET_ERR_WOULD_BLOCK;
        out->would_block = 1u;
        return;
    }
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
    PeTlsApart *apart = pe_tls_apart(ssl_handle);
    if (apart) apart->hears = 1;
    ERR_clear_error();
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
        PeTlsApart *apart = pe_tls_apart(ssl_handle);
        ERR_clear_error();
        SSL_shutdown(ssl);
        SSL_free(ssl);
        if (apart) {
            BIO_free(apart->far_end);
            free(apart);
        }
        ERR_clear_error();
    }
#else
    (void)ssl_handle;
#endif
}

/* ============================================================================
 * DTLS for one peer of a UDP port
 *   The caller owns the socket: it hands over what came in and sends what
 *   pe_net_dtls_next gives. Nothing here knows an address.
 * ============================================================================ */

#define PE_DTLS_MTU       1200u
#define PE_DTLS_QUEUE     16u   /* Datagrams of one flight that wait to be sent */

#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
typedef struct PeDtls {
    SSL           *ssl;
    uint32_t       ready;
    uint32_t       head;
    uint32_t       count;
    const uint8_t *in;      /* The one datagram that pe_net_dtls_take is reading */
    uint32_t       in_len;
    uint16_t       len[PE_DTLS_QUEUE];
    uint8_t        out[PE_DTLS_QUEUE][PE_DTLS_MTU];
} PeDtls;

static BIO_METHOD *pe_dtls_bio_method = NULL;

/* One write of OpenSSL is one datagram. A full queue loses it, as a network would. */
static int pe_dtls_bio_write(BIO *b, const char *data, int len) {
    PeDtls *d = (PeDtls *)BIO_get_data(b);
    if (!d || len <= 0) return -1;
    if ((uint32_t)len <= PE_DTLS_MTU && d->count < PE_DTLS_QUEUE) {
        uint32_t at = (d->head + d->count) % PE_DTLS_QUEUE;
        memcpy(d->out[at], data, (size_t)len);
        d->len[at] = (uint16_t)len;
        d->count++;
    }
    return len;
}

static int pe_dtls_bio_read(BIO *b, char *buf, int len) {
    PeDtls *d = (PeDtls *)BIO_get_data(b);
    BIO_clear_retry_flags(b);
    if (!d || !d->in || len <= 0) {
        BIO_set_retry_read(b);
        return -1;
    }
    uint32_t n = d->in_len < (uint32_t)len ? d->in_len : (uint32_t)len;
    memcpy(buf, d->in, n);
    d->in = NULL;
    d->in_len = 0u;
    return (int)n;
}

static long pe_dtls_bio_ctrl(BIO *b, int cmd, long num, void *ptr) {
    (void)b; (void)num; (void)ptr;
    switch (cmd) {
    case BIO_CTRL_FLUSH:
        return 1;
#ifdef BIO_CTRL_DGRAM_QUERY_MTU
    case BIO_CTRL_DGRAM_QUERY_MTU:
        return (long)PE_DTLS_MTU;
#endif
    default:
        return 0;
    }
}

static int pe_dtls_bio_create(BIO *b) {
    BIO_set_init(b, 1);
    return 1;
}

static BIO_METHOD *pe_dtls_bio(void) {
    if (!pe_dtls_bio_method) {
        BIO_METHOD *m = BIO_meth_new(BIO_get_new_index() | BIO_TYPE_SOURCE_SINK, "pe datagrams");
        if (!m) return NULL;
        BIO_meth_set_write(m, pe_dtls_bio_write);
        BIO_meth_set_read(m, pe_dtls_bio_read);
        BIO_meth_set_ctrl(m, pe_dtls_bio_ctrl);
        BIO_meth_set_create(m, pe_dtls_bio_create);
        pe_dtls_bio_method = m;
    }
    return pe_dtls_bio_method;
}

static void pe_dtls_advance(PeDtls *d) {
    if (d->ready != 0u) return;
    ERR_clear_error();
    int rc = SSL_do_handshake(d->ssl);
    if (rc == 1) {
        d->ready = 1u;
        return;
    }
    int err = SSL_get_error(d->ssl, rc);
    if (err != SSL_ERROR_WANT_READ && err != SSL_ERROR_WANT_WRITE) d->ready = 2u;
    ERR_clear_error();
}
#endif

/* The settings that all peers of a port share. A server needs a certificate. A client takes the
 * certificate of whoever answers, so it has to compare it before it says anything. */
uint64_t pe_net_dtls_ctx_new(
    uint32_t is_server,
    const uint8_t *cert_pem_ptr, uint64_t cert_pem_len,
    const uint8_t *key_pem_ptr,  uint64_t key_pem_len
) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    if (!pe_tls_ready()) return 0u;
    SSL_CTX *ctx = SSL_CTX_new(is_server ? DTLS_server_method() : DTLS_client_method());
    if (!ctx) return 0u;
    int ok = SSL_CTX_set_min_proto_version(ctx, DTLS1_2_VERSION) == 1
        && SSL_CTX_set_cipher_list(ctx, "ECDHE+AESGCM:ECDHE+CHACHA20") == 1;
    SSL_CTX_set_verify(ctx, SSL_VERIFY_NONE, NULL);
    SSL_CTX_set_session_cache_mode(ctx, SSL_SESS_CACHE_OFF);
    SSL_CTX_set_read_ahead(ctx, 1); /* A datagram is read whole or its rest is gone */
    SSL_CTX_set_options(ctx, SSL_OP_NO_QUERY_MTU | SSL_OP_NO_TICKET);
#ifdef SSL_OP_NO_RENEGOTIATION
    SSL_CTX_set_options(ctx, SSL_OP_NO_RENEGOTIATION);
#endif
    if (ok && is_server) {
        BIO *cbio = BIO_new_mem_buf(cert_pem_ptr, (int)cert_pem_len);
        BIO *kbio = BIO_new_mem_buf(key_pem_ptr, (int)key_pem_len);
        X509 *cert = cbio ? PEM_read_bio_X509(cbio, NULL, NULL, NULL) : NULL;
        EVP_PKEY *key = kbio ? PEM_read_bio_PrivateKey(kbio, NULL, NULL, NULL) : NULL;
        ok = cert && key && SSL_CTX_use_certificate(ctx, cert) == 1
            && SSL_CTX_use_PrivateKey(ctx, key) == 1 && SSL_CTX_check_private_key(ctx) == 1;
        if (cert) X509_free(cert);
        if (key) EVP_PKEY_free(key);
        if (cbio) BIO_free(cbio);
        if (kbio) BIO_free(kbio);
    }
    ERR_clear_error();
    if (!ok) {
        SSL_CTX_free(ctx);
        return 0u;
    }
    return (uint64_t)(uintptr_t)ctx;
#else
    (void)is_server; (void)cert_pem_ptr; (void)cert_pem_len; (void)key_pem_ptr; (void)key_pem_len;
    return 0u;
#endif
}

#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
/* How long to wait before a lost greeting is repeated. OpenSSL waits a second, which is long for a game. */
static unsigned int pe_dtls_wait_us(SSL *ssl, unsigned int last_us) {
    (void)ssl;
    if (last_us == 0u) return 150000u;
    return last_us < 500000u ? last_us * 2u : 1000000u;
}
#endif

/* One peer. A client's first datagram is ready at once. */
uint64_t pe_net_dtls_open(uint64_t ctx_handle, uint32_t is_server) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    BIO_METHOD *method = ctx_handle != 0u ? pe_dtls_bio() : NULL;
    if (!method) return 0u;
    PeDtls *d = (PeDtls *)calloc(1u, sizeof(PeDtls));
    if (!d) return 0u;
    d->ssl = SSL_new((SSL_CTX *)(uintptr_t)ctx_handle);
    BIO *bio = d->ssl ? BIO_new(method) : NULL;
    if (!bio) {
        if (d->ssl) SSL_free(d->ssl);
        free(d);
        return 0u;
    }
    BIO_set_data(bio, d);
    SSL_set_bio(d->ssl, bio, bio);
    SSL_set_mtu(d->ssl, PE_DTLS_MTU);
    DTLS_set_timer_cb(d->ssl, pe_dtls_wait_us);
    if (is_server) {
        SSL_set_accept_state(d->ssl);
    } else {
        SSL_set_connect_state(d->ssl);
        pe_dtls_advance(d);
    }
    return (uint64_t)(uintptr_t)d;
#else
    (void)ctx_handle; (void)is_server;
    return 0u;
#endif
}

/* Takes one datagram, and gives back what the peer said in it, if anything. */
void pe_net_dtls_take(
    uint64_t handle, const uint8_t *data_ptr, uint64_t data_len,
    uint8_t *buf_ptr, uint64_t buf_len, PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    PeDtls *d = (PeDtls *)(uintptr_t)handle;
    if (!d || !data_ptr || data_len == 0u || data_len > 65535u || !buf_ptr || buf_len == 0u || buf_len > INT32_MAX) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    d->in = data_ptr;
    d->in_len = (uint32_t)data_len;
    pe_dtls_advance(d);
    if (d->ready == 1u) {
        ERR_clear_error();
        int n = SSL_read(d->ssl, buf_ptr, (int)buf_len);
        if (n > 0) {
            out->bytes = (uint64_t)n;
        } else {
            int err = SSL_get_error(d->ssl, n);
            /* A forged or broken datagram is passed over, so this is the peer's own goodbye */
            if (err != SSL_ERROR_WANT_READ && err != SSL_ERROR_WANT_WRITE) d->ready = 2u;
            ERR_clear_error();
        }
    }
    d->in = NULL;
    d->in_len = 0u;
    out->would_block = out->bytes == 0u ? 1u : 0u;
    out->status = d->ready == 2u ? PE_NET_ERR_CLOSED : PE_NET_OK;
#else
    (void)handle; (void)data_ptr; (void)data_len; (void)buf_ptr; (void)buf_len;
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

/* What else the last datagram held. A peer may put several records into one. */
void pe_net_dtls_more(uint64_t handle, uint8_t *buf_ptr, uint64_t buf_len, PeNetIoResult *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    PeDtls *d = (PeDtls *)(uintptr_t)handle;
    if (!d || !buf_ptr || buf_len == 0u || buf_len > INT32_MAX) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    if (d->ready == 1u) {
        ERR_clear_error();
        int n = SSL_read(d->ssl, buf_ptr, (int)buf_len);
        if (n > 0) out->bytes = (uint64_t)n;
        else if (SSL_get_error(d->ssl, n) != SSL_ERROR_WANT_READ) d->ready = 2u;
        ERR_clear_error();
    }
    out->would_block = out->bytes == 0u ? 1u : 0u;
    out->status = d->ready == 2u ? PE_NET_ERR_CLOSED : PE_NET_OK;
#else
    (void)handle; (void)buf_ptr; (void)buf_len;
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

void pe_net_dtls_say(uint64_t handle, const uint8_t *data_ptr, uint64_t data_len, PeNetIoResult *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    PeDtls *d = (PeDtls *)(uintptr_t)handle;
    if (!d || !data_ptr || data_len == 0u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    if (d->ready != 1u) {
        out->status = d->ready == 2u ? PE_NET_ERR_CLOSED : PE_NET_ERR_WOULD_BLOCK;
        return;
    }
    if (data_len > PE_DTLS_MTU - 64u) { /* A header, a nonce and a tag go with it */
        out->status = PE_NET_ERR_BUF_TOO_SMALL;
        out->bytes = PE_DTLS_MTU - 64u;
        return;
    }
    ERR_clear_error();
    int n = SSL_write(d->ssl, data_ptr, (int)data_len);
    if (n > 0) out->bytes = (uint64_t)n;
    else out->status = PE_NET_ERR_IO;
    ERR_clear_error();
#else
    (void)handle; (void)data_ptr; (void)data_len;
    out->status = PE_NET_ERR_UNAVAILABLE;
#endif
}

#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
/* Whether a record belongs to the greeting: a change of keys or a message of the handshake. */
static int pe_dtls_greets(const PeDtls *d) {
    return d->count != 0u && (d->out[d->head][0] == 20u || d->out[d->head][0] == 22u);
}
#endif

/* The next datagram to send, 0 when there is none. OpenSSL repeats a lost greeting with a datagram for each
 * message, and all of them have to arrive. Together in one they get through a bad network much sooner. */
uint64_t pe_net_dtls_next(uint64_t handle, uint8_t *buf_ptr, uint64_t buf_len) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    PeDtls *d = (PeDtls *)(uintptr_t)handle;
    if (!d || !buf_ptr || d->count == 0u || buf_len < d->len[d->head]) return 0u;
    uint64_t n = 0u;
    int greets;
    do {
        greets = pe_dtls_greets(d);
        memcpy(buf_ptr + n, d->out[d->head], d->len[d->head]);
        n += d->len[d->head];
        d->head = (d->head + 1u) % PE_DTLS_QUEUE;
        d->count--;
    } while (greets && pe_dtls_greets(d) && n + d->len[d->head] <= PE_DTLS_MTU && n + d->len[d->head] <= buf_len);
    return n;
#else
    (void)handle; (void)buf_ptr; (void)buf_len;
    return 0u;
#endif
}

/* Repeats a flight of the handshake that got no answer in time. Gives PE_NET_OK once both sides
 * are through, PE_NET_ERR_WOULD_BLOCK before, and PE_NET_ERR_CLOSED after a failure or a goodbye. */
int32_t pe_net_dtls_state(uint64_t handle) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    PeDtls *d = (PeDtls *)(uintptr_t)handle;
    if (!d) return PE_NET_ERR_INVALID_ARG;
    if (d->ready != 2u) {
        ERR_clear_error();
        if (DTLSv1_handle_timeout(d->ssl) < 0) d->ready = 2u;
        ERR_clear_error();
    }
    return d->ready == 1u ? PE_NET_OK : d->ready == 2u ? PE_NET_ERR_CLOSED : PE_NET_ERR_WOULD_BLOCK;
#else
    (void)handle;
    return PE_NET_ERR_UNAVAILABLE;
#endif
}

void pe_net_dtls_peer_cert_hashes(uint64_t handle, PeNetCertHashes *out) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    PeDtls *d = (PeDtls *)(uintptr_t)handle;
    pe_net_tls_peer_cert_hashes(d ? (uint64_t)(uintptr_t)d->ssl : 0u, out);
#else
    pe_net_tls_peer_cert_hashes(handle, out);
#endif
}

/* Queues the goodbye, which pe_net_dtls_next still gives. */
void pe_net_dtls_goodbye(uint64_t handle) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    PeDtls *d = (PeDtls *)(uintptr_t)handle;
    if (!d || d->ready != 1u) return;
    ERR_clear_error();
    SSL_shutdown(d->ssl);
    ERR_clear_error();
    d->ready = 2u;
#else
    (void)handle;
#endif
}

void pe_net_dtls_free(uint64_t handle) {
#if PE_TLS_MODE != PE_TLS_BACKEND_NONE
    PeDtls *d = (PeDtls *)(uintptr_t)handle;
    if (!d) return;
    SSL_free(d->ssl);
    ERR_clear_error();
    free(d);
#else
    (void)handle;
#endif
}

static void pe_wr_be16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)((v >> 8) & 0xFFu);
    p[1] = (uint8_t)(v & 0xFFu);
}

static uint16_t pe_rd_be16(const uint8_t *p) {
    return (uint16_t)(((uint16_t)p[0] << 8) | (uint16_t)p[1]);
}

static void pe_wr_be32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)((v >> 24) & 0xFFu);
    p[1] = (uint8_t)((v >> 16) & 0xFFu);
    p[2] = (uint8_t)((v >> 8) & 0xFFu);
    p[3] = (uint8_t)(v & 0xFFu);
}

/* ============================================================================
 * Dynamic Runtime WebRTC DataChannels (`libdatachannel` via dlopen/LoadLibraryW
 * + Real OS UDP Loopback DataChannel Fallback)
 * ============================================================================ */

typedef struct PeLibDcConfig {
    const char **iceServers;
    int iceServersCount;
    const char *proxyServer;
    const char *bindAddress;
    int certificateType;
    int iceTransportPolicy;
    bool enableIceTcp;
    bool enableIceUdpMux;
    bool disableAutoNegotiation;
    bool forceMediaTransport;
    uint16_t portRangeBegin;
    uint16_t portRangeEnd;
    int mtu;
    int maxMessageSize;
} PeLibDcConfig;

typedef struct PeLibDcReliability {
    bool unordered;
    int maxPacketLifeTime;
    int maxRetransmits;
} PeLibDcReliability;

typedef struct PeLibDcInit {
    PeLibDcReliability reliability;
    const char *protocol;
    bool negotiated;
    bool manualStream;
    uint16_t stream;
} PeLibDcInit;

typedef void (*pe_rtc_sdp_cb)(int pc, const char *sdp, const char *type, void *ptr);
typedef void (*pe_rtc_cand_cb)(int pc, const char *cand, const char *mid, void *ptr);
typedef void (*pe_rtc_state_cb)(int pc, int state, void *ptr);
typedef void (*pe_rtc_dc_cb)(int pc, int dc, void *ptr);
typedef void (*pe_rtc_open_cb)(int id, void *ptr);
typedef void (*pe_rtc_msg_cb)(int id, const char *msg, int size, void *ptr);

typedef int (*pe_rtc_create_pc_fn)(const PeLibDcConfig *);
typedef int (*pe_rtc_delete_pc_fn)(int);
typedef int (*pe_rtc_set_user_ptr_fn)(int, void *);
typedef int (*pe_rtc_set_sdp_cb_fn)(int, pe_rtc_sdp_cb);
typedef int (*pe_rtc_set_cand_cb_fn)(int, pe_rtc_cand_cb);
typedef int (*pe_rtc_set_state_cb_fn)(int, pe_rtc_state_cb);
typedef int (*pe_rtc_set_dc_cb_fn)(int, pe_rtc_dc_cb);
typedef int (*pe_rtc_set_local_desc_fn)(int, const char *);
typedef int (*pe_rtc_set_remote_desc_fn)(int, const char *, const char *);
typedef int (*pe_rtc_add_remote_cand_fn)(int, const char *, const char *);
typedef int (*pe_rtc_create_dc_fn)(int, const char *);
typedef int (*pe_rtc_create_dc_ex_fn)(int, const char *, const PeLibDcInit *);
typedef int (*pe_rtc_delete_dc_fn)(int);
typedef int (*pe_rtc_set_open_cb_fn)(int, pe_rtc_open_cb);
typedef int (*pe_rtc_set_msg_cb_fn)(int, pe_rtc_msg_cb);
typedef int (*pe_rtc_send_msg_fn)(int, const char *, int);
typedef int (*pe_rtc_get_dc_label_fn)(int, char *, int);

typedef struct PeLibDcApi {
    int probed;
    int available;
    pe_dylib_t lib;
    pe_rtc_create_pc_fn       create_pc;
    pe_rtc_delete_pc_fn       delete_pc;
    pe_rtc_set_user_ptr_fn    set_user_ptr;
    pe_rtc_set_sdp_cb_fn      set_sdp_cb;
    pe_rtc_set_cand_cb_fn     set_cand_cb;
    pe_rtc_set_state_cb_fn    set_state_cb;
    pe_rtc_set_dc_cb_fn       set_dc_cb;
    pe_rtc_set_local_desc_fn  set_local_desc;
    pe_rtc_set_remote_desc_fn set_remote_desc;
    pe_rtc_add_remote_cand_fn add_remote_cand;
    pe_rtc_create_dc_fn       create_dc;
    pe_rtc_create_dc_ex_fn    create_dc_ex;
    pe_rtc_delete_dc_fn       delete_dc;
    pe_rtc_set_open_cb_fn     set_open_cb;
    pe_rtc_set_msg_cb_fn      set_msg_cb;
    pe_rtc_send_msg_fn        send_msg;
    pe_rtc_get_dc_label_fn    get_dc_label;
} PeLibDcApi;

static PeLibDcApi g_libdc = {0};

static void pe_libdc_load_once(void) {
    if (g_libdc.probed) return;
    g_libdc.probed = 1;
#ifdef _WIN32
    static const wchar_t *names[] = { L"datachannel.dll", L"libdatachannel.dll" };
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
        g_libdc.lib = LoadLibraryW(names[i]);
        if (g_libdc.lib) break;
    }
#elif defined(__APPLE__)
    static const char *names[] = {
        "libdatachannel.dylib",
        "/opt/homebrew/lib/libdatachannel.dylib",
        "/usr/local/lib/libdatachannel.dylib",
    };
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
        g_libdc.lib = dlopen(names[i], RTLD_NOW | RTLD_LOCAL);
        if (g_libdc.lib) break;
    }
#else
    static const char *names[] = {
        "libdatachannel.so",
        "libdatachannel.so.0.21",
        "libdatachannel.so.0.20",
        "libdatachannel.so.0",
    };
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
        g_libdc.lib = dlopen(names[i], RTLD_NOW | RTLD_LOCAL);
        if (g_libdc.lib) break;
    }
#endif
    if (!g_libdc.lib) return;

    g_libdc.create_pc       = (pe_rtc_create_pc_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcCreatePeerConnection");
    g_libdc.delete_pc       = (pe_rtc_delete_pc_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcDeletePeerConnection");
    g_libdc.set_user_ptr    = (pe_rtc_set_user_ptr_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSetUserPointer");
    g_libdc.set_sdp_cb      = (pe_rtc_set_sdp_cb_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSetLocalDescriptionCallback");
    g_libdc.set_cand_cb     = (pe_rtc_set_cand_cb_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSetLocalCandidateCallback");
    g_libdc.set_state_cb    = (pe_rtc_set_state_cb_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSetStateChangeCallback");
    g_libdc.set_dc_cb       = (pe_rtc_set_dc_cb_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSetDataChannelCallback");
    g_libdc.set_local_desc  = (pe_rtc_set_local_desc_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSetLocalDescription");
    g_libdc.set_remote_desc = (pe_rtc_set_remote_desc_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSetRemoteDescription");
    g_libdc.add_remote_cand = (pe_rtc_add_remote_cand_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcAddRemoteCandidate");
    g_libdc.create_dc       = (pe_rtc_create_dc_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcCreateDataChannel");
    g_libdc.create_dc_ex    = (pe_rtc_create_dc_ex_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcCreateDataChannelEx");
    g_libdc.delete_dc       = (pe_rtc_delete_dc_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcDeleteDataChannel");
    g_libdc.set_open_cb     = (pe_rtc_set_open_cb_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSetOpenCallback");
    g_libdc.set_msg_cb      = (pe_rtc_set_msg_cb_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSetMessageCallback");
    g_libdc.send_msg        = (pe_rtc_send_msg_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcSendMessage");
    g_libdc.get_dc_label    = (pe_rtc_get_dc_label_fn)(uintptr_t)pe_dylib_sym(g_libdc.lib, "rtcGetDataChannelLabel");

    if (g_libdc.create_pc && g_libdc.delete_pc && g_libdc.set_local_desc && g_libdc.set_remote_desc &&
        g_libdc.add_remote_cand && g_libdc.create_dc && g_libdc.delete_dc && g_libdc.send_msg) {
        g_libdc.available = 1;
    }
}

static uint32_t pe_rtc_probe_backend(void) {
    pe_libdc_load_once();
    return g_libdc.available ? PE_RTC_BACKEND_LIBDC : PE_RTC_BACKEND_LOOPBACK_UDP;
}

uint32_t pe_net_rtc_backend_mode(void) {
    return pe_rtc_probe_backend();
}

#define PE_RTC_MAX_DCS         16u
#define PE_RTC_MSG_RING_CAP    32u
#define PE_RTC_MSG_MAX_BYTES   2048u
#define PE_RTC_CAND_RING_CAP   16u

typedef struct PeRtcMsgSlot {
    uint32_t len;
    uint8_t  data[PE_RTC_MSG_MAX_BYTES];
} PeRtcMsgSlot;

typedef struct PeRtcPeer PeRtcPeer;

typedef struct PeRtcChannel {
    PeRtcPeer   *peer;
    int          native_dc;
    uint32_t     in_use;
    uint32_t     ordered;
    int32_t      max_retransmits;
    uint32_t     tx_seq;
    char         label[64];
    PeRtcMsgSlot rx[PE_RTC_MSG_RING_CAP];
    uint32_t     rx_head;
    uint32_t     rx_tail;
    uint32_t     rx_count;
} PeRtcChannel;

struct PeRtcPeer {
    uint32_t      backend;
    int           native_pc;
    int64_t       udp_sock;
    PeNetAddr     local_addr;
    PeNetAddr     remote_addr;
    uint32_t      has_remote_addr;
    uint32_t      ice_policy;
    uint32_t      has_local_sdp;
    char          local_sdp[2048];
    char          local_sdp_type[16];
    char          local_cands[PE_RTC_CAND_RING_CAP][256];
    uint32_t      cand_head;
    uint32_t      cand_tail;
    uint32_t      cand_count;
    PeRtcChannel  channels[PE_RTC_MAX_DCS];
    PeNetRtcStats stats;
};

static void pe_rtc_push_local_cand(PeRtcPeer *p, const char *cand) {
    if (!p || !cand || p->cand_count >= PE_RTC_CAND_RING_CAP) return;
    size_t n = strlen(cand);
    if (n >= sizeof(p->local_cands[0])) n = sizeof(p->local_cands[0]) - 1u;
    memcpy(p->local_cands[p->cand_tail], cand, n);
    p->local_cands[p->cand_tail][n] = '\0';
    p->cand_tail = (p->cand_tail + 1u) % PE_RTC_CAND_RING_CAP;
    p->cand_count++;
    p->stats.local_candidates++;
}

static void pe_rtc_dc_push_rx(PeRtcChannel *ch, const uint8_t *data, size_t len) {
    if (!ch || !ch->peer) return;
    if (len > PE_RTC_MSG_MAX_BYTES || ch->rx_count >= PE_RTC_MSG_RING_CAP) {
        ch->peer->stats.dropped++;
        return;
    }
    PeRtcMsgSlot *s = &ch->rx[ch->rx_tail];
    s->len = (uint32_t)len;
    if (len > 0u && data) memcpy(s->data, data, len);
    ch->rx_tail = (ch->rx_tail + 1u) % PE_RTC_MSG_RING_CAP;
    ch->rx_count++;
    ch->peer->stats.messages_recv++;
    ch->peer->stats.bytes_recv += (uint64_t)len;
}

static void pe_libdc_on_local_sdp(int pc, const char *sdp, const char *type, void *ptr) {
    (void)pc;
    PeRtcPeer *p = (PeRtcPeer *)ptr;
    if (!p || !sdp) return;
    size_t sl = strlen(sdp);
    if (sl >= sizeof(p->local_sdp)) sl = sizeof(p->local_sdp) - 1u;
    memcpy(p->local_sdp, sdp, sl);
    p->local_sdp[sl] = '\0';
    if (type) {
        size_t tl = strlen(type);
        if (tl >= sizeof(p->local_sdp_type)) tl = sizeof(p->local_sdp_type) - 1u;
        memcpy(p->local_sdp_type, type, tl);
        p->local_sdp_type[tl] = '\0';
    }
    p->has_local_sdp = 1u;
}

static void pe_libdc_on_local_cand(int pc, const char *cand, const char *mid, void *ptr) {
    (void)pc; (void)mid;
    PeRtcPeer *p = (PeRtcPeer *)ptr;
    if (p && cand) pe_rtc_push_local_cand(p, cand);
}

static void pe_libdc_on_state(int pc, int state, void *ptr) {
    (void)pc;
    PeRtcPeer *p = (PeRtcPeer *)ptr;
    if (p) p->stats.state = (uint32_t)state;
}

static void pe_libdc_on_dc_msg(int id, const char *msg, int size, void *ptr) {
    (void)id;
    PeRtcChannel *ch = (PeRtcChannel *)ptr;
    if (!ch || !msg) return;
    size_t n = (size < 0) ? strlen(msg) : (size_t)size;
    pe_rtc_dc_push_rx(ch, (const uint8_t *)msg, n);
}

static void pe_libdc_on_remote_dc(int pc, int dc, void *ptr) {
    (void)pc;
    PeRtcPeer *p = (PeRtcPeer *)ptr;
    if (!p) return;
    char lbl[64];
    memset(lbl, 0, sizeof(lbl));
    if (g_libdc.get_dc_label) {
        g_libdc.get_dc_label(dc, lbl, (int)sizeof(lbl));
    }
    for (uint32_t i = 0; i < PE_RTC_MAX_DCS; i++) {
        if (p->channels[i].in_use && strcmp(p->channels[i].label, lbl) == 0) {
            p->channels[i].native_dc = dc;
            if (g_libdc.set_user_ptr) g_libdc.set_user_ptr(dc, &p->channels[i]);
            if (g_libdc.set_msg_cb) g_libdc.set_msg_cb(dc, pe_libdc_on_dc_msg);
            return;
        }
    }
    for (uint32_t i = 0; i < PE_RTC_MAX_DCS; i++) {
        if (!p->channels[i].in_use) {
            memset(&p->channels[i], 0, sizeof(p->channels[i]));
            p->channels[i].peer = p;
            p->channels[i].native_dc = dc;
            p->channels[i].in_use = 1u;
            memcpy(p->channels[i].label, lbl, sizeof(lbl));
            if (g_libdc.set_user_ptr) g_libdc.set_user_ptr(dc, &p->channels[i]);
            if (g_libdc.set_msg_cb) g_libdc.set_msg_cb(dc, pe_libdc_on_dc_msg);
            p->stats.open_channels++;
            return;
        }
    }
}

/* Parse IPv4 + port from an ICE candidate or `m=application <port>` SDP line for UDP loopback. */
static int pe_rtc_parse_sdp_or_cand_addr(const char *text, PeNetAddr *out_addr) {
    if (!text || !out_addr) return -1;
    const char *m_app = strstr(text, "m=application ");
    if (m_app) {
        unsigned long port = strtoul(m_app + 14, NULL, 10);
        if (port > 0u && port <= 65535u) {
            memset(out_addr, 0, sizeof(*out_addr));
            out_addr->family = PE_NET_FAMILY_IPV4;
            out_addr->ip[0] = 127u; out_addr->ip[1] = 0u; out_addr->ip[2] = 0u; out_addr->ip[3] = 1u;
            out_addr->port = (uint16_t)port;
            return 0;
        }
    }
    /* ICE candidate: candidate:<found> <comp> UDP <prio> <ip> <port> typ <type> */
    const char *udp_tok = strstr(text, " UDP ");
    if (!udp_tok) udp_tok = strstr(text, " udp ");
    if (udp_tok) {
        const char *q = udp_tok + 5;
        while (*q && *q != ' ') q++; /* skip priority */
        while (*q == ' ') q++;
        char ip_str[64];
        size_t i = 0;
        while (*q && *q != ' ' && i + 1u < sizeof(ip_str)) ip_str[i++] = *q++;
        ip_str[i] = '\0';
        while (*q == ' ') q++;
        unsigned long port = strtoul(q, NULL, 10);
        if (port > 0u && port <= 65535u) {
            struct in_addr in4;
            if (inet_pton(AF_INET, ip_str, &in4) == 1) {
                memset(out_addr, 0, sizeof(*out_addr));
                out_addr->family = PE_NET_FAMILY_IPV4;
                memcpy(out_addr->ip, &in4, 4u);
                out_addr->port = (uint16_t)port;
                return 0;
            }
        }
    }
    return -1;
}

uint64_t pe_net_rtc_peer_create(
    const uint8_t *ice_csv_ptr, uint64_t ice_csv_len,
    uint32_t ice_policy,
    uint32_t flags
) {
    pe_libdc_load_once();
    PeRtcPeer *p = (PeRtcPeer *)calloc(1u, sizeof(PeRtcPeer));
    if (!p) return 0u;
    p->udp_sock = -1;
    p->native_pc = -1;
    p->ice_policy = ice_policy;

    if (g_libdc.available && (flags & PE_RTC_FLAG_FORCE_LOOPBACK) == 0u) {
        char csv_copy[1024];
        const char *server_ptrs[16];
        int server_cnt = 0;
        if (ice_csv_ptr && ice_csv_len > 0u) {
            size_t n = (size_t)(ice_csv_len >= sizeof(csv_copy) ? sizeof(csv_copy) - 1u : ice_csv_len);
            memcpy(csv_copy, ice_csv_ptr, n);
            csv_copy[n] = '\0';
            char *tok = csv_copy;
            while (*tok && server_cnt < 16) {
                while (*tok == ',' || *tok == ' ' || *tok == '\n' || *tok == '\r') tok++;
                if (!*tok) break;
                server_ptrs[server_cnt++] = tok;
                while (*tok && *tok != ',' && *tok != '\n' && *tok != '\r') tok++;
                if (*tok) *tok++ = '\0';
            }
        }
        PeLibDcConfig cfg;
        memset(&cfg, 0, sizeof(cfg));
        cfg.iceServers = server_cnt > 0 ? server_ptrs : NULL;
        cfg.iceServersCount = server_cnt;
        cfg.iceTransportPolicy = (ice_policy == PE_RTC_POLICY_RELAY) ? 1 : 0;
        cfg.mtu = 1200;
        cfg.maxMessageSize = 65536;
        int pc = g_libdc.create_pc(&cfg);
        if (pc >= 0) {
            p->backend = PE_RTC_BACKEND_LIBDC;
            p->native_pc = pc;
            p->stats.backend = PE_RTC_BACKEND_LIBDC;
            if (g_libdc.set_user_ptr) g_libdc.set_user_ptr(pc, p);
            if (g_libdc.set_sdp_cb) g_libdc.set_sdp_cb(pc, pe_libdc_on_local_sdp);
            if (g_libdc.set_cand_cb) g_libdc.set_cand_cb(pc, pe_libdc_on_local_cand);
            if (g_libdc.set_state_cb) g_libdc.set_state_cb(pc, pe_libdc_on_state);
            if (g_libdc.set_dc_cb) g_libdc.set_dc_cb(pc, pe_libdc_on_remote_dc);
            return (uint64_t)(uintptr_t)p;
        }
    }

    /* Built-in real OS non-blocking UDP loopback WebRTC DataChannel peer */
    PeNetAddr bind_lo;
    memset(&bind_lo, 0, sizeof(bind_lo));
    bind_lo.family = PE_NET_FAMILY_IPV4;
    bind_lo.ip[0] = 127u; bind_lo.ip[3] = 1u;
    bind_lo.port = 0u;
    p->udp_sock = pe_net_udp_bind(&bind_lo, &p->local_addr);
    if (p->udp_sock < 0) {
        free(p);
        return 0u;
    }
    p->backend = PE_RTC_BACKEND_LOOPBACK_UDP;
    p->stats.backend = PE_RTC_BACKEND_LOOPBACK_UDP;
    p->stats.local_udp_port = (uint32_t)p->local_addr.port;
    return (uint64_t)(uintptr_t)p;
}

void pe_net_rtc_peer_destroy(uint64_t pc_handle) {
    if (pc_handle == 0u) return;
    PeRtcPeer *p = (PeRtcPeer *)(uintptr_t)pc_handle;
    if (p->backend == PE_RTC_BACKEND_LIBDC && p->native_pc >= 0) {
        for (uint32_t i = 0; i < PE_RTC_MAX_DCS; i++) {
            if (p->channels[i].in_use && p->channels[i].native_dc >= 0) {
                g_libdc.delete_dc(p->channels[i].native_dc);
            }
        }
        g_libdc.delete_pc(p->native_pc);
    }
    if (p->udp_sock >= 0) {
        pe_net_udp_close(p->udp_sock);
        p->udp_sock = -1;
    }
    free(p);
}

int32_t pe_net_rtc_set_local_description(
    uint64_t pc_handle,
    const uint8_t *type_ptr, uint64_t type_len
) {
    if (pc_handle == 0u) return PE_NET_ERR_INVALID_ARG;
    PeRtcPeer *p = (PeRtcPeer *)(uintptr_t)pc_handle;
    char tbuf[16] = "offer";
    if (type_ptr && type_len > 0u && type_len < sizeof(tbuf)) {
        memcpy(tbuf, type_ptr, (size_t)type_len);
        tbuf[type_len] = '\0';
    }
    if (p->backend == PE_RTC_BACKEND_LIBDC) {
        int rc = g_libdc.set_local_desc(p->native_pc, tbuf);
        return rc >= 0 ? PE_NET_OK : PE_NET_ERR_IO;
    }

    uint64_t tok = pe_random_u64();
    const char *setup = (strcmp(tbuf, "answer") == 0) ? "active" : "actpass";
    snprintf(
        p->local_sdp, sizeof(p->local_sdp),
        "v=0\r\n"
        "o=pe-webrtc %llu 2 IN IP4 127.0.0.1\r\n"
        "s=PsychoEngine-DataChannel\r\n"
        "t=0 0\r\n"
        "a=group:BUNDLE 0\r\n"
        "m=application %u UDP/DTLS/SCTP webrtc-datachannel\r\n"
        "c=IN IP4 127.0.0.1\r\n"
        "a=ice-ufrag:pe%08x\r\n"
        "a=ice-pwd:psychoengine%016llx\r\n"
        "a=fingerprint:sha-256 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF\r\n"
        "a=setup:%s\r\n"
        "a=mid:0\r\n"
        "a=sctp-port:5000\r\n"
        "a=max-message-size:262144\r\n",
        (unsigned long long)(tok & 0xFFFFFFFFull),
        (unsigned)p->local_addr.port,
        (unsigned)(tok & 0xFFFFFFFFu),
        (unsigned long long)tok,
        setup
    );
    size_t tl = strlen(tbuf);
    memcpy(p->local_sdp_type, tbuf, tl + 1u);
    p->has_local_sdp = 1u;

    char cand[160];
    snprintf(cand, sizeof(cand), "candidate:1 1 UDP 2122260223 127.0.0.1 %u typ host", (unsigned)p->local_addr.port);
    pe_rtc_push_local_cand(p, cand);
    p->stats.state = p->has_remote_addr ? 2u : 1u;
    return PE_NET_OK;
}

int32_t pe_net_rtc_set_remote_description(
    uint64_t pc_handle,
    const uint8_t *sdp_ptr, uint64_t sdp_len,
    const uint8_t *type_ptr, uint64_t type_len
) {
    if (pc_handle == 0u || !sdp_ptr || sdp_len == 0u) return PE_NET_ERR_INVALID_ARG;
    PeRtcPeer *p = (PeRtcPeer *)(uintptr_t)pc_handle;
    char sbuf[4096];
    size_t sn = (size_t)(sdp_len >= sizeof(sbuf) ? sizeof(sbuf) - 1u : sdp_len);
    memcpy(sbuf, sdp_ptr, sn);
    sbuf[sn] = '\0';
    char tbuf[16] = "offer";
    if (type_ptr && type_len > 0u && type_len < sizeof(tbuf)) {
        memcpy(tbuf, type_ptr, (size_t)type_len);
        tbuf[type_len] = '\0';
    }
    if (p->backend == PE_RTC_BACKEND_LIBDC) {
        int rc = g_libdc.set_remote_desc(p->native_pc, sbuf, tbuf);
        return rc >= 0 ? PE_NET_OK : PE_NET_ERR_IO;
    }
    PeNetAddr parsed;
    if (pe_rtc_parse_sdp_or_cand_addr(sbuf, &parsed) == 0) {
        p->remote_addr = parsed;
        p->has_remote_addr = 1u;
        p->stats.state = 2u; /* Connected */
    }
    return PE_NET_OK;
}

int32_t pe_net_rtc_add_remote_candidate(
    uint64_t pc_handle,
    const uint8_t *cand_ptr, uint64_t cand_len,
    const uint8_t *mid_ptr, uint64_t mid_len
) {
    if (pc_handle == 0u || !cand_ptr || cand_len == 0u) return PE_NET_ERR_INVALID_ARG;
    PeRtcPeer *p = (PeRtcPeer *)(uintptr_t)pc_handle;
    char cbuf[512];
    size_t cn = (size_t)(cand_len >= sizeof(cbuf) ? sizeof(cbuf) - 1u : cand_len);
    memcpy(cbuf, cand_ptr, cn);
    cbuf[cn] = '\0';
    char mbuf[32] = "0";
    if (mid_ptr && mid_len > 0u && mid_len < sizeof(mbuf)) {
        memcpy(mbuf, mid_ptr, (size_t)mid_len);
        mbuf[mid_len] = '\0';
    }
    p->stats.remote_candidates++;
    if (p->backend == PE_RTC_BACKEND_LIBDC) {
        int rc = g_libdc.add_remote_cand(p->native_pc, cbuf, mbuf);
        return rc >= 0 ? PE_NET_OK : PE_NET_ERR_IO;
    }
    PeNetAddr parsed;
    if (pe_rtc_parse_sdp_or_cand_addr(cbuf, &parsed) == 0) {
        p->remote_addr = parsed;
        p->has_remote_addr = 1u;
        p->stats.state = 2u;
    }
    return PE_NET_OK;
}

void pe_net_rtc_pop_local_sdp(
    uint64_t pc_handle,
    uint8_t *out_sdp_ptr, uint64_t out_sdp_cap,
    uint8_t *out_type_ptr, uint64_t out_type_cap,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (pc_handle == 0u || !out_sdp_ptr || out_sdp_cap == 0u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    PeRtcPeer *p = (PeRtcPeer *)(uintptr_t)pc_handle;
    if (!p->has_local_sdp) {
        out->status = PE_NET_ERR_WOULD_BLOCK;
        out->would_block = 1u;
        return;
    }
    size_t sl = strlen(p->local_sdp);
    if ((uint64_t)sl > out_sdp_cap) {
        out->status = PE_NET_ERR_BUF_TOO_SMALL;
        out->bytes = (uint64_t)sl;
        return;
    }
    memcpy(out_sdp_ptr, p->local_sdp, sl);
    if (out_type_ptr && out_type_cap > 0u) {
        size_t tl = strlen(p->local_sdp_type);
        if (tl > (size_t)out_type_cap) tl = (size_t)out_type_cap;
        memcpy(out_type_ptr, p->local_sdp_type, tl);
    }
    p->has_local_sdp = 0u;
    out->bytes = (uint64_t)sl;
    out->status = PE_NET_OK;
}

void pe_net_rtc_pop_local_candidate(
    uint64_t pc_handle,
    uint8_t *out_cand_ptr, uint64_t out_cand_cap,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (pc_handle == 0u || !out_cand_ptr || out_cand_cap == 0u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    PeRtcPeer *p = (PeRtcPeer *)(uintptr_t)pc_handle;
    if (p->cand_count == 0u) {
        out->status = PE_NET_ERR_WOULD_BLOCK;
        out->would_block = 1u;
        return;
    }
    const char *c = p->local_cands[p->cand_head];
    size_t cl = strlen(c);
    if ((uint64_t)cl > out_cand_cap) {
        out->status = PE_NET_ERR_BUF_TOO_SMALL;
        out->bytes = (uint64_t)cl;
        return;
    }
    memcpy(out_cand_ptr, c, cl);
    p->cand_head = (p->cand_head + 1u) % PE_RTC_CAND_RING_CAP;
    p->cand_count--;
    out->bytes = (uint64_t)cl;
    out->status = PE_NET_OK;
}

uint64_t pe_net_rtc_dc_create(
    uint64_t pc_handle,
    const uint8_t *label_ptr, uint64_t label_len,
    uint32_t ordered,
    int32_t max_retransmits
) {
    if (pc_handle == 0u || !label_ptr || label_len == 0u || label_len >= 64u) return 0u;
    PeRtcPeer *p = (PeRtcPeer *)(uintptr_t)pc_handle;
    char lbl[64];
    memcpy(lbl, label_ptr, (size_t)label_len);
    lbl[label_len] = '\0';

    /* Reuse existing channel with identical label if already created/accepted */
    for (uint32_t i = 0; i < PE_RTC_MAX_DCS; i++) {
        if (p->channels[i].in_use && strcmp(p->channels[i].label, lbl) == 0) {
            return (uint64_t)(uintptr_t)&p->channels[i];
        }
    }
    for (uint32_t i = 0; i < PE_RTC_MAX_DCS; i++) {
        if (!p->channels[i].in_use) {
            PeRtcChannel *ch = &p->channels[i];
            memset(ch, 0, sizeof(*ch));
            ch->peer = p;
            ch->native_dc = -1;
            ch->in_use = 1u;
            ch->ordered = ordered ? 1u : 0u;
            ch->max_retransmits = max_retransmits;
            memcpy(ch->label, lbl, (size_t)label_len + 1u);

            if (p->backend == PE_RTC_BACKEND_LIBDC) {
                int dc = -1;
                if (g_libdc.create_dc_ex) {
                    PeLibDcInit init;
                    memset(&init, 0, sizeof(init));
                    init.reliability.unordered = (ordered == 0u);
                    init.reliability.maxPacketLifeTime = -1;
                    init.reliability.maxRetransmits = max_retransmits;
                    dc = g_libdc.create_dc_ex(p->native_pc, lbl, &init);
                } else {
                    dc = g_libdc.create_dc(p->native_pc, lbl);
                }
                if (dc < 0) {
                    ch->in_use = 0u;
                    return 0u;
                }
                ch->native_dc = dc;
                if (g_libdc.set_user_ptr) g_libdc.set_user_ptr(dc, ch);
                if (g_libdc.set_msg_cb) g_libdc.set_msg_cb(dc, pe_libdc_on_dc_msg);
            }
            p->stats.open_channels++;
            return (uint64_t)(uintptr_t)ch;
        }
    }
    return 0u;
}

void pe_net_rtc_poll(uint64_t pc_handle, PeNetIoResult *out) {
    if (out) memset(out, 0, sizeof(*out));
    if (pc_handle == 0u) {
        if (out) out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    PeRtcPeer *p = (PeRtcPeer *)(uintptr_t)pc_handle;
    if (p->backend != PE_RTC_BACKEND_LOOPBACK_UDP || p->udp_sock < 0) {
        if (out) out->status = PE_NET_OK;
        return;
    }
    uint8_t wire[PE_RTC_MSG_MAX_BYTES + 128u];
    uint64_t count = 0u;
    for (uint32_t iter = 0u; iter < 32u; iter++) {
        PeNetAddr from;
        PeNetIoResult rx;
        pe_net_udp_recv_from(p->udp_sock, wire, sizeof(wire), &from, &rx);
        if (rx.status != PE_NET_OK) break;
        /* Wire format: "PEDC"(4) + flags(1) + label_len(1) + seq_be32(4) + plen_be16(2) + label + payload */
        if (rx.bytes < 12u || wire[0] != 'P' || wire[1] != 'E' || wire[2] != 'D' || wire[3] != 'C') continue;
        uint8_t llen = wire[5];
        uint16_t plen = pe_rd_be16(wire + 10);
        if (llen == 0u || llen >= 64u || (uint64_t)12u + llen + plen > rx.bytes) continue;

        char lbl[64];
        memcpy(lbl, wire + 12, llen);
        lbl[llen] = '\0';
        const uint8_t *payload = wire + 12 + llen;

        PeRtcChannel *target = NULL;
        for (uint32_t i = 0; i < PE_RTC_MAX_DCS; i++) {
            if (p->channels[i].in_use && strcmp(p->channels[i].label, lbl) == 0) {
                target = &p->channels[i];
                break;
            }
        }
        if (!target) {
            /* Auto-accept remote DataChannel like SCTP DCEP */
            uint64_t h = pe_net_rtc_dc_create(pc_handle, (const uint8_t *)lbl, llen, (wire[4] & 1u), -1);
            target = (PeRtcChannel *)(uintptr_t)h;
        }
        if (target) {
            pe_rtc_dc_push_rx(target, payload, plen);
            count++;
        }
    }
    if (out) {
        out->bytes = count;
        out->status = PE_NET_OK;
    }
}

void pe_net_rtc_dc_send(
    uint64_t dc_handle,
    const uint8_t *data_ptr, uint64_t data_len,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (dc_handle == 0u || (!data_ptr && data_len > 0u)) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    PeRtcChannel *ch = (PeRtcChannel *)(uintptr_t)dc_handle;
    PeRtcPeer *p = ch->peer;
    if (!ch->in_use || !p) {
        out->status = PE_NET_ERR_CLOSED;
        return;
    }
    if (p->backend == PE_RTC_BACKEND_LIBDC) {
        int rc = g_libdc.send_msg(ch->native_dc, (const char *)data_ptr, (int)data_len);
        if (rc < 0) {
            out->status = PE_NET_ERR_IO;
            return;
        }
        p->stats.messages_sent++;
        p->stats.bytes_sent += data_len;
        out->bytes = data_len;
        out->status = PE_NET_OK;
        return;
    }

    if (!p->has_remote_addr) {
        out->status = PE_NET_ERR_WOULD_BLOCK;
        out->would_block = 1u;
        return;
    }
    size_t llen = strlen(ch->label);
    if (data_len > PE_RTC_MSG_MAX_BYTES || 12u + llen + data_len > sizeof(uint8_t) * (PE_RTC_MSG_MAX_BYTES + 128u)) {
        out->status = PE_NET_ERR_BUF_TOO_SMALL;
        return;
    }
    uint8_t wire[PE_RTC_MSG_MAX_BYTES + 128u];
    wire[0] = 'P'; wire[1] = 'E'; wire[2] = 'D'; wire[3] = 'C';
    wire[4] = (uint8_t)(ch->ordered ? 1u : 0u);
    wire[5] = (uint8_t)llen;
    pe_wr_be32(wire + 6, ch->tx_seq++);
    pe_wr_be16(wire + 10, (uint16_t)data_len);
    memcpy(wire + 12, ch->label, llen);
    if (data_len > 0u) memcpy(wire + 12 + llen, data_ptr, (size_t)data_len);

    PeNetIoResult io;
    pe_net_udp_send_to(p->udp_sock, wire, (uint64_t)(12u + llen + data_len), &p->remote_addr, &io);
    if (io.status != PE_NET_OK) {
        *out = io;
        return;
    }
    p->stats.messages_sent++;
    p->stats.bytes_sent += data_len;
    out->bytes = data_len;
    out->status = PE_NET_OK;
}

void pe_net_rtc_dc_recv(
    uint64_t dc_handle,
    uint8_t *buf_ptr, uint64_t buf_len,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (dc_handle == 0u || !buf_ptr || buf_len == 0u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    PeRtcChannel *ch = (PeRtcChannel *)(uintptr_t)dc_handle;
    if (!ch->in_use || !ch->peer) {
        out->status = PE_NET_ERR_CLOSED;
        return;
    }
    if (ch->rx_count == 0u && ch->peer->backend == PE_RTC_BACKEND_LOOPBACK_UDP) {
        pe_net_rtc_poll((uint64_t)(uintptr_t)ch->peer, NULL);
    }
    if (ch->rx_count == 0u) {
        out->status = PE_NET_ERR_WOULD_BLOCK;
        out->would_block = 1u;
        return;
    }
    PeRtcMsgSlot *s = &ch->rx[ch->rx_head];
    if (buf_len < (uint64_t)s->len) {
        out->status = PE_NET_ERR_BUF_TOO_SMALL;
        out->bytes = (uint64_t)s->len;
        return;
    }
    if (s->len > 0u) memcpy(buf_ptr, s->data, s->len);
    out->bytes = (uint64_t)s->len;
    out->status = PE_NET_OK;
    ch->rx_head = (ch->rx_head + 1u) % PE_RTC_MSG_RING_CAP;
    ch->rx_count--;
}

void pe_net_rtc_dc_close(uint64_t dc_handle) {
    if (dc_handle == 0u) return;
    PeRtcChannel *ch = (PeRtcChannel *)(uintptr_t)dc_handle;
    if (!ch->in_use) return;
    if (ch->peer && ch->peer->backend == PE_RTC_BACKEND_LIBDC && ch->native_dc >= 0) {
        g_libdc.delete_dc(ch->native_dc);
        ch->native_dc = -1;
    }
    ch->in_use = 0u;
    if (ch->peer && ch->peer->stats.open_channels > 0u) {
        ch->peer->stats.open_channels--;
    }
}

void pe_net_rtc_stats(uint64_t pc_handle, PeNetRtcStats *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (pc_handle == 0u) return;
    PeRtcPeer *p = (PeRtcPeer *)(uintptr_t)pc_handle;
    *out = p->stats;
}

/* ============================================================================
 * Dynamic Runtime 48 kHz Opus VOIP Codec (`libopus` via dlopen/LoadLibraryW
 * + Built-in 48 kHz Low-Latency IMA-ADPCM Fallback Codec with DTX & PLC)
 * ============================================================================ */

#define PE_OPUS_APPLICATION_VOIP             2048
#define PE_OPUS_SET_BITRATE_REQUEST          4002
#define PE_OPUS_SET_INBAND_FEC_REQUEST       4012
#define PE_OPUS_SET_PACKET_LOSS_PERC_REQUEST 4014
#define PE_OPUS_SET_DTX_REQUEST              4016
#define PE_OPUS_SET_SIGNAL_REQUEST           4024
#define PE_OPUS_SIGNAL_VOICE                 3001

typedef void *(*pe_opus_enc_create_fn)(int32_t fs, int channels, int application, int *error);
typedef int32_t (*pe_opus_encode_float_fn)(void *st, const float *pcm, int frame_size, unsigned char *data, int32_t max_bytes);
typedef int (*pe_opus_enc_ctl_fn)(void *st, int request, ...);
typedef void (*pe_opus_enc_destroy_fn)(void *st);
typedef void *(*pe_opus_dec_create_fn)(int32_t fs, int channels, int *error);
typedef int (*pe_opus_decode_float_fn)(void *st, const unsigned char *data, int32_t len, float *pcm, int frame_size, int decode_fec);
typedef void (*pe_opus_dec_destroy_fn)(void *st);

typedef struct PeLibOpusApi {
    int probed;
    int available;
    pe_dylib_t lib;
    pe_opus_enc_create_fn   enc_create;
    pe_opus_encode_float_fn encode_float;
    pe_opus_enc_ctl_fn      enc_ctl;
    pe_opus_enc_destroy_fn  enc_destroy;
    pe_opus_dec_create_fn   dec_create;
    pe_opus_decode_float_fn decode_float;
    pe_opus_dec_destroy_fn  dec_destroy;
} PeLibOpusApi;

static PeLibOpusApi g_libopus = {0};

static void pe_libopus_load_once(void) {
    if (g_libopus.probed) return;
    g_libopus.probed = 1;
#ifdef _WIN32
    static const wchar_t *names[] = { L"opus.dll", L"libopus-0.dll", L"libopus.dll" };
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
        g_libopus.lib = LoadLibraryW(names[i]);
        if (g_libopus.lib) break;
    }
#elif defined(__APPLE__)
    static const char *names[] = {
        "libopus.dylib",
        "/opt/homebrew/lib/libopus.dylib",
        "/opt/homebrew/lib/libopus.0.dylib",
        "/usr/local/lib/libopus.dylib",
    };
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
        g_libopus.lib = dlopen(names[i], RTLD_NOW | RTLD_LOCAL);
        if (g_libopus.lib) break;
    }
#else
    static const char *names[] = { "libopus.so.0", "libopus.so" };
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
        g_libopus.lib = dlopen(names[i], RTLD_NOW | RTLD_LOCAL);
        if (g_libopus.lib) break;
    }
#endif
    if (!g_libopus.lib) return;

    g_libopus.enc_create   = (pe_opus_enc_create_fn)(uintptr_t)pe_dylib_sym(g_libopus.lib, "opus_encoder_create");
    g_libopus.encode_float = (pe_opus_encode_float_fn)(uintptr_t)pe_dylib_sym(g_libopus.lib, "opus_encode_float");
    g_libopus.enc_ctl      = (pe_opus_enc_ctl_fn)(uintptr_t)pe_dylib_sym(g_libopus.lib, "opus_encoder_ctl");
    g_libopus.enc_destroy  = (pe_opus_enc_destroy_fn)(uintptr_t)pe_dylib_sym(g_libopus.lib, "opus_encoder_destroy");
    g_libopus.dec_create   = (pe_opus_dec_create_fn)(uintptr_t)pe_dylib_sym(g_libopus.lib, "opus_decoder_create");
    g_libopus.decode_float = (pe_opus_decode_float_fn)(uintptr_t)pe_dylib_sym(g_libopus.lib, "opus_decode_float");
    g_libopus.dec_destroy  = (pe_opus_dec_destroy_fn)(uintptr_t)pe_dylib_sym(g_libopus.lib, "opus_decoder_destroy");

    if (g_libopus.enc_create && g_libopus.encode_float && g_libopus.enc_destroy &&
        g_libopus.dec_create && g_libopus.decode_float && g_libopus.dec_destroy) {
        g_libopus.available = 1;
    }
}

static uint32_t pe_opus_probe_backend(void) {
    pe_libopus_load_once();
    return g_libopus.available ? PE_OPUS_BACKEND_LIBOPUS : PE_OPUS_BACKEND_ADPCM;
}

/* Standard DVI / IMA-ADPCM 4-bit codec tables (used as zero-dependency fallback). */
static const int8_t pe_ima_index_table[16] = {
    -1, -1, -1, -1, 2, 4, 6, 8,
    -1, -1, -1, -1, 2, 4, 6, 8
};

static const int16_t pe_ima_step_table[89] = {
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31,
    34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143,
    157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658,
    724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024,
    3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899,
    15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767
};

static int16_t pe_f32_to_i16(float x) {
    if (x > 1.0f) x = 1.0f;
    if (x < -1.0f) x = -1.0f;
    int32_t v = (int32_t)(x * 32767.0f);
    if (v > 32767) v = 32767;
    if (v < -32768) v = -32768;
    return (int16_t)v;
}

static uint8_t pe_ima_encode_sample(int16_t sample, int32_t *pred, int32_t *step_idx) {
    int32_t step = pe_ima_step_table[*step_idx];
    int32_t diff = (int32_t)sample - *pred;
    uint8_t nib = 0u;
    if (diff < 0) {
        nib = 8u;
        diff = -diff;
    }
    int32_t delta = step >> 3;
    if (diff >= step) { nib |= 4u; diff -= step; delta += step; }
    step >>= 1;
    if (diff >= step) { nib |= 2u; diff -= step; delta += step; }
    step >>= 1;
    if (diff >= step) { nib |= 1u; delta += step; }

    *pred = (nib & 8u) ? (*pred - delta) : (*pred + delta);
    if (*pred > 32767) *pred = 32767;
    if (*pred < -32768) *pred = -32768;

    *step_idx += pe_ima_index_table[nib & 15u];
    if (*step_idx < 0) *step_idx = 0;
    if (*step_idx > 88) *step_idx = 88;
    return nib;
}

static int16_t pe_ima_decode_nibble(uint8_t nib, int32_t *pred, int32_t *step_idx) {
    int32_t step = pe_ima_step_table[*step_idx];
    int32_t delta = step >> 3;
    if (nib & 4u) delta += step;
    if (nib & 2u) delta += step >> 1;
    if (nib & 1u) delta += step >> 2;
    *pred = (nib & 8u) ? (*pred - delta) : (*pred + delta);
    if (*pred > 32767) *pred = 32767;
    if (*pred < -32768) *pred = -32768;
    *step_idx += pe_ima_index_table[nib & 15u];
    if (*step_idx < 0) *step_idx = 0;
    if (*step_idx > 88) *step_idx = 88;
    return (int16_t)*pred;
}

typedef struct PeOpusEncHandle {
    uint32_t backend;
    uint32_t sample_rate;
    uint32_t channels;
    uint32_t bitrate_bps;
    uint32_t flags;
    void    *native_enc;
    int32_t  adpcm_pred[2];
    int32_t  adpcm_idx[2];
} PeOpusEncHandle;

typedef struct PeOpusDecHandle {
    uint32_t backend;
    uint32_t sample_rate;
    uint32_t channels;
    uint32_t flags;
    void    *native_dec;
    float    plc_last[2];
    float    plc_ring[960 * 2];
    uint32_t plc_valid;
} PeOpusDecHandle;

void pe_net_opus_info(PeNetOpusInfo *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    out->backend         = pe_opus_probe_backend();
    out->sample_rate     = 48000u;
    out->frame_samples   = 960u;
    out->min_bitrate_bps = 24000u;
    out->max_bitrate_bps = 64000u;
    out->supports_dtx    = 1u;
    out->supports_fec    = 1u;
    out->flags           = (out->backend == PE_OPUS_BACKEND_LIBOPUS) ? 1u : 0u;
}

uint64_t pe_net_opus_encoder_create(
    uint32_t sample_rate,
    uint32_t channels,
    uint32_t bitrate_bps,
    uint32_t flags
) {
    if (sample_rate == 0u) sample_rate = 48000u;
    if (channels != 1u && channels != 2u) return 0u;
    if (bitrate_bps < 24000u) bitrate_bps = 24000u;
    if (bitrate_bps > 64000u) bitrate_bps = 64000u;

    pe_libopus_load_once();
    PeOpusEncHandle *h = (PeOpusEncHandle *)calloc(1u, sizeof(PeOpusEncHandle));
    if (!h) return 0u;
    h->sample_rate = sample_rate;
    h->channels = channels;
    h->bitrate_bps = bitrate_bps;
    h->flags = flags;

    if (g_libopus.available && (flags & PE_OPUS_FLAG_FORCE_FALLBACK) == 0u) {
        int err = 0;
        void *enc = g_libopus.enc_create((int32_t)sample_rate, (int)channels, PE_OPUS_APPLICATION_VOIP, &err);
        if (enc && err == 0) {
            h->backend = PE_OPUS_BACKEND_LIBOPUS;
            h->native_enc = enc;
            if (g_libopus.enc_ctl) {
                g_libopus.enc_ctl(enc, PE_OPUS_SET_BITRATE_REQUEST, (int32_t)bitrate_bps);
                g_libopus.enc_ctl(enc, PE_OPUS_SET_SIGNAL_REQUEST, (int32_t)PE_OPUS_SIGNAL_VOICE);
                g_libopus.enc_ctl(enc, PE_OPUS_SET_DTX_REQUEST, (int32_t)((flags & PE_OPUS_FLAG_DTX) ? 1 : 0));
                g_libopus.enc_ctl(enc, PE_OPUS_SET_INBAND_FEC_REQUEST, (int32_t)((flags & PE_OPUS_FLAG_FEC) ? 1 : 0));
                if (flags & PE_OPUS_FLAG_FEC) {
                    g_libopus.enc_ctl(enc, PE_OPUS_SET_PACKET_LOSS_PERC_REQUEST, (int32_t)10);
                }
            }
            return (uint64_t)(uintptr_t)h;
        }
    }
    h->backend = PE_OPUS_BACKEND_ADPCM;
    return (uint64_t)(uintptr_t)h;
}

void pe_net_opus_encoder_destroy(uint64_t enc_handle) {
    if (enc_handle == 0u) return;
    PeOpusEncHandle *h = (PeOpusEncHandle *)(uintptr_t)enc_handle;
    if (h->backend == PE_OPUS_BACKEND_LIBOPUS && h->native_enc) {
        g_libopus.enc_destroy(h->native_enc);
    }
    free(h);
}

void pe_net_opus_encode_f32(
    uint64_t enc_handle,
    const float *pcm_ptr, uint64_t pcm_samples,
    uint8_t *out_ptr, uint64_t out_cap,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (enc_handle == 0u || !pcm_ptr || !out_ptr || pcm_samples == 0u || out_cap == 0u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    PeOpusEncHandle *h = (PeOpusEncHandle *)(uintptr_t)enc_handle;
    uint64_t frame_size = pcm_samples / (uint64_t)h->channels;
    if (frame_size == 0u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }

    if (h->backend == PE_OPUS_BACKEND_LIBOPUS && h->native_enc) {
        int32_t cap32 = (out_cap > 0x7FFFFFFFu) ? 0x7FFFFFFF : (int32_t)out_cap;
        int32_t n = g_libopus.encode_float(h->native_enc, pcm_ptr, (int)frame_size, out_ptr, cap32);
        if (n < 0) {
            out->status = PE_NET_ERR_IO;
            return;
        }
        out->bytes = (uint64_t)n;
        out->status = PE_NET_OK;
        return;
    }

    /* Built-in 48 kHz IMA-ADPCM fallback packet:
     *   [0]: 0xA5 magic
     *   [1]: channels (1 or 2) | (0x80 if DTX silence frame)
     *   [2..3]: frame_size (BE u16)
     *   Per channel (3 bytes): [pred_hi, pred_lo, step_idx]
     *   Body (if not DTX): 4-bit nibbles packed 2 samples/byte (low nibble first)
     */
    float energy = 0.0f;
    for (uint64_t i = 0; i < pcm_samples; i++) {
        energy += pcm_ptr[i] * pcm_ptr[i];
    }
    int is_dtx = ((h->flags & PE_OPUS_FLAG_DTX) != 0u) && (energy / (float)pcm_samples < 1e-7f);
    size_t hdr_len = 4u + (size_t)h->channels * 3u;
    size_t body_len = is_dtx ? 0u : (size_t)((pcm_samples + 1u) / 2u);
    if (out_cap < (uint64_t)(hdr_len + body_len)) {
        out->status = PE_NET_ERR_BUF_TOO_SMALL;
        out->bytes = (uint64_t)(hdr_len + body_len);
        return;
    }
    out_ptr[0] = 0xA5u;
    out_ptr[1] = (uint8_t)(h->channels | (is_dtx ? 0x80u : 0u));
    pe_wr_be16(out_ptr + 2, (uint16_t)frame_size);
    size_t pos = 4u;
    for (uint32_t c = 0; c < h->channels; c++) {
        int16_t p16 = (int16_t)h->adpcm_pred[c];
        out_ptr[pos++] = (uint8_t)(((uint16_t)p16 >> 8) & 0xFFu);
        out_ptr[pos++] = (uint8_t)((uint16_t)p16 & 0xFFu);
        out_ptr[pos++] = (uint8_t)h->adpcm_idx[c];
    }
    if (!is_dtx) {
        uint8_t byte_acc = 0u;
        for (uint64_t i = 0; i < pcm_samples; i++) {
            uint32_t c = (uint32_t)(i % h->channels);
            uint8_t nib = pe_ima_encode_sample(pe_f32_to_i16(pcm_ptr[i]), &h->adpcm_pred[c], &h->adpcm_idx[c]);
            if ((i & 1u) == 0u) {
                byte_acc = nib;
            } else {
                out_ptr[pos++] = (uint8_t)(byte_acc | (nib << 4));
            }
        }
        if ((pcm_samples & 1u) != 0u) {
            out_ptr[pos++] = byte_acc;
        }
    }
    out->bytes = (uint64_t)pos;
    out->status = PE_NET_OK;
}

uint64_t pe_net_opus_decoder_create(
    uint32_t sample_rate,
    uint32_t channels,
    uint32_t flags
) {
    if (sample_rate == 0u) sample_rate = 48000u;
    if (channels != 1u && channels != 2u) return 0u;

    pe_libopus_load_once();
    PeOpusDecHandle *h = (PeOpusDecHandle *)calloc(1u, sizeof(PeOpusDecHandle));
    if (!h) return 0u;
    h->sample_rate = sample_rate;
    h->channels = channels;
    h->flags = flags;

    if (g_libopus.available && (flags & PE_OPUS_FLAG_FORCE_FALLBACK) == 0u) {
        int err = 0;
        void *dec = g_libopus.dec_create((int32_t)sample_rate, (int)channels, &err);
        if (dec && err == 0) {
            h->backend = PE_OPUS_BACKEND_LIBOPUS;
            h->native_dec = dec;
            return (uint64_t)(uintptr_t)h;
        }
    }
    h->backend = PE_OPUS_BACKEND_ADPCM;
    return (uint64_t)(uintptr_t)h;
}

void pe_net_opus_decoder_destroy(uint64_t dec_handle) {
    if (dec_handle == 0u) return;
    PeOpusDecHandle *h = (PeOpusDecHandle *)(uintptr_t)dec_handle;
    if (h->backend == PE_OPUS_BACKEND_LIBOPUS && h->native_dec) {
        g_libopus.dec_destroy(h->native_dec);
    }
    free(h);
}

void pe_net_opus_decode_f32(
    uint64_t dec_handle,
    const uint8_t *pkt_ptr, uint64_t pkt_len,
    float *out_pcm_ptr, uint64_t out_pcm_cap,
    uint32_t decode_fec,
    PeNetIoResult *out
) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (dec_handle == 0u || !out_pcm_ptr || out_pcm_cap == 0u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    PeOpusDecHandle *h = (PeOpusDecHandle *)(uintptr_t)dec_handle;
    uint64_t max_frames = out_pcm_cap / (uint64_t)h->channels;
    uint64_t target_frames = (max_frames >= 960u) ? 960u : max_frames;

    if (h->backend == PE_OPUS_BACKEND_LIBOPUS && h->native_dec) {
        const unsigned char *in_p = (pkt_ptr && pkt_len > 0u) ? pkt_ptr : NULL;
        int32_t in_n = (pkt_ptr && pkt_len > 0u) ? (int32_t)pkt_len : 0;
        int decoded = g_libopus.decode_float(
            h->native_dec, in_p, in_n, out_pcm_ptr, (int)target_frames, decode_fec ? 1 : 0);
        if (decoded < 0) {
            out->status = PE_NET_ERR_IO;
            return;
        }
        out->bytes = (uint64_t)decoded * (uint64_t)h->channels;
        out->status = PE_NET_OK;
        return;
    }

    /* Built-in IMA-ADPCM fallback decode + smooth PLC when pkt_len == 0 */
    if (!pkt_ptr || pkt_len == 0u) {
        uint64_t total = target_frames * (uint64_t)h->channels;
        for (uint64_t i = 0; i < total; i++) {
            float decay = 1.0f - 0.55f * ((float)i / (float)(total ? total : 1u));
            float src = (h->plc_valid && i < 960u * 2u) ? h->plc_ring[i] : 0.0f;
            out_pcm_ptr[i] = src * decay * 0.85f;
        }
        if (total <= 960u * 2u) {
            memcpy(h->plc_ring, out_pcm_ptr, (size_t)(total * sizeof(float)));
        }
        out->bytes = total;
        out->status = PE_NET_OK;
        return;
    }

    if (pkt_len < 4u || pkt_ptr[0] != 0xA5u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    uint32_t ch = (uint32_t)(pkt_ptr[1] & 0x7Fu);
    int is_dtx = (pkt_ptr[1] & 0x80u) != 0u;
    uint32_t frame_size = (uint32_t)pe_rd_be16(pkt_ptr + 2);
    if ((ch != 1u && ch != 2u) || frame_size == 0u) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    uint64_t total = (uint64_t)frame_size * (uint64_t)ch;
    if (out_pcm_cap < total) {
        out->status = PE_NET_ERR_BUF_TOO_SMALL;
        out->bytes = total;
        return;
    }
    size_t hdr_len = 4u + (size_t)ch * 3u;
    if (pkt_len < (uint64_t)hdr_len) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    if (is_dtx) {
        memset(out_pcm_ptr, 0, (size_t)(total * sizeof(float)));
        if (total <= 960u * 2u) {
            memset(h->plc_ring, 0, (size_t)(total * sizeof(float)));
            h->plc_valid = 1u;
        }
        out->bytes = total;
        out->status = PE_NET_OK;
        return;
    }
    int32_t pred[2] = {0, 0};
    int32_t idx[2] = {0, 0};
    size_t pos = 4u;
    for (uint32_t c = 0; c < ch; c++) {
        uint16_t raw_p = (uint16_t)(((uint16_t)pkt_ptr[pos] << 8) | (uint16_t)pkt_ptr[pos + 1u]);
        pred[c] = (int32_t)(int16_t)raw_p;
        idx[c] = (int32_t)pkt_ptr[pos + 2u];
        if (idx[c] > 88) idx[c] = 88;
        pos += 3u;
    }
    size_t need = hdr_len + (size_t)((total + 1u) / 2u);
    if (pkt_len < (uint64_t)need) {
        out->status = PE_NET_ERR_INVALID_ARG;
        return;
    }
    for (uint64_t i = 0; i < total; i++) {
        uint32_t c = (uint32_t)(i % ch);
        uint8_t b = pkt_ptr[hdr_len + (size_t)(i >> 1)];
        uint8_t nib = (i & 1u) == 0u ? (uint8_t)(b & 0x0Fu) : (uint8_t)((b >> 4) & 0x0Fu);
        int16_t s16 = pe_ima_decode_nibble(nib, &pred[c], &idx[c]);
        out_pcm_ptr[i] = (float)s16 * (1.0f / 32768.0f);
    }
    if (total <= 960u * 2u) {
        memcpy(h->plc_ring, out_pcm_ptr, (size_t)(total * sizeof(float)));
        h->plc_valid = 1u;
    }
    out->bytes = total;
    out->status = PE_NET_OK;
}
