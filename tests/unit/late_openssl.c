/* What a program says of OpenSSL, with or without libssl-3.dll and libcrypto-3.dll beside it. See late_openssl.py. */
#include "../../ffi/net-tls/c/pe_net_tls_shim.c"

/* Whether a client would trust a certificate that this authority signed. */
static int trusts(uint64_t tls, const char *path) {
    static uint8_t der[16384];
    FILE *file = tls != 0u ? fopen(path, "rb") : NULL;
    if (!file) return 0;
    const unsigned char *at = der;
    X509 *authority = d2i_X509(NULL, &at, (long)fread(der, 1u, sizeof der, file));
    fclose(file);
    X509_STORE_CTX *look = X509_STORE_CTX_new();
    X509_OBJECT *found = X509_STORE_CTX_init(look, SSL_CTX_get_cert_store((SSL_CTX *)(uintptr_t)tls), authority, NULL) == 1
        ? X509_STORE_CTX_get_obj_by_subject(look, X509_LU_X509, X509_get_subject_name(authority)) : NULL;
    return found != NULL;
}

int main(int argc, char **argv) {
    static uint8_t der[4096], cert[4096], key[4096];
    PeNetCaps caps;
    PeNetCertHashes made, hashed;
    PeNetTlsConfig client = {0};
    client.verify_peer = 1u; /* against the authorities that Windows trusts */
    pe_net_caps(&caps);
    printf("backend %u dtls %u version %u flags %u udp %u\n", caps.tls_backend, caps.dtls, caps.tls_version_num != 0u, caps.flags & 15u, caps.has_udp);
    printf("random %d\n", pe_random_u64() != pe_random_u64());
    pe_net_tls_generate_self_signed((const uint8_t *)"localhost", 9u, 14u, der, sizeof der, cert, sizeof cert, key, sizeof key, &made);
    pe_net_tls_hash_cert_spki(der, made.status == PE_NET_OK ? made.cert_der_len : sizeof der, &hashed);
    printf("certificate %d hash %d\n", made.status, hashed.status);
    uint64_t tls = pe_net_tls_ctx_new_pem(&client, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u), dtls = pe_net_dtls_ctx_new(0u, NULL, 0u, NULL, 0u);
    uint64_t peer = pe_net_dtls_open(dtls, 0u);
    printf("tls %d trusts %d dtls %d peer %d\n", tls != 0u, argc == 2 && trusts(tls, argv[1]), dtls != 0u, peer != 0u);
    return 0;
}
