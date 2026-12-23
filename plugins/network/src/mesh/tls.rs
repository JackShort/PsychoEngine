//! Native TLS (`wss://` / `https://`) and mutual TLS (mTLS) helpers for Layer 2 mesh
//! links (`ProxyServer`, `CoordinatorServer`, `ShardServer`, and S2S `MeshListener` / `MeshConnection`).
//!
//! Built directly on the workspace's existing `rustls` (ring provider) and `rustls-pki-types`
//! dependencies with zero extra crates.

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    server::WebPkiClientVerifier,
};
use rustls_pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
    ServerName,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// PEM file configuration for server TLS or mutual TLS (mTLS).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshTlsFiles {
    /// PEM-encoded certificate chain for this node (server cert, or client cert for mTLS).
    pub cert_path: PathBuf,
    /// PEM-encoded private key matching `cert_path`.
    pub key_path: PathBuf,
    /// Optional PEM-encoded CA bundle used to verify peer certificates (required for mTLS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_path: Option<PathBuf>,
    /// Optional expected server DNS name / IP override for outbound TLS verification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
}

/// Compiled `rustls` server TLS configuration (supports both server-only TLS and mTLS).
#[derive(Clone, Debug)]
pub struct MeshServerTls {
    config: Arc<ServerConfig>,
    require_client_auth: bool,
}

impl MeshServerTls {
    /// Load server certificate, private key, and optional client-auth CA bundle from disk.
    pub fn from_pem_files(files: &MeshTlsFiles, require_client_auth: bool) -> Result<Self> {
        let cert_pem = fs::read_to_string(&files.cert_path)
            .with_context(|| format!("read TLS certificate {}", files.cert_path.display()))?;
        let key_pem = fs::read_to_string(&files.key_path)
            .with_context(|| format!("read TLS private key {}", files.key_path.display()))?;
        let ca_pem = match &files.ca_path {
            Some(path) => Some(
                fs::read_to_string(path)
                    .with_context(|| format!("read TLS CA bundle {}", path.display()))?,
            ),
            None => None,
        };
        Self::from_pem_str(&cert_pem, &key_pem, ca_pem.as_deref(), require_client_auth)
    }

    /// Build a server TLS config directly from PEM strings.
    pub fn from_pem_str(
        cert_pem: &str,
        key_pem: &str,
        ca_pem: Option<&str>,
        require_client_auth: bool,
    ) -> Result<Self> {
        let certs = load_certs_from_pem(cert_pem)?;
        let key = load_private_key_from_pem(key_pem)?;
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .context("configure server TLS protocol versions")?;

        let config = if require_client_auth {
            let ca_pem = ca_pem.context("mTLS server requires a CA certificate bundle")?;
            let roots = load_root_store_from_pem(ca_pem)?;
            let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
                .build()
                .context("build mTLS client certificate verifier")?;
            builder
                .with_client_cert_verifier(verifier)
                .with_single_cert(certs, key)
                .context("configure mTLS server identity")?
        } else {
            builder
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .context("configure server TLS identity")?
        };

        Ok(Self {
            config: Arc::new(config),
            require_client_auth,
        })
    }

    pub fn rustls_config(&self) -> Arc<ServerConfig> {
        Arc::clone(&self.config)
    }

    pub fn require_client_auth(&self) -> bool {
        self.require_client_auth
    }
}

/// Compiled `rustls` client TLS configuration for outbound S2S links (supports TLS and mTLS).
#[derive(Clone, Debug)]
pub struct MeshClientTls {
    config: Arc<ClientConfig>,
    server_name: Option<String>,
    has_client_cert: bool,
}

impl MeshClientTls {
    /// Load client CA roots and optional client certificate/key (for mTLS) from disk.
    pub fn from_pem_files(files: &MeshTlsFiles) -> Result<Self> {
        let ca_pem = match &files.ca_path {
            Some(path) => Some(
                fs::read_to_string(path)
                    .with_context(|| format!("read TLS CA bundle {}", path.display()))?,
            ),
            None => None,
        };
        let has_client_files = !files.cert_path.as_os_str().is_empty()
            || !files.key_path.as_os_str().is_empty();
        let (cert_pem, key_pem) = if has_client_files {
            ensure!(
                !files.cert_path.as_os_str().is_empty() && !files.key_path.as_os_str().is_empty(),
                "mTLS client requires both cert_path and key_path"
            );
            (
                Some(
                    fs::read_to_string(&files.cert_path).with_context(|| {
                        format!("read client TLS certificate {}", files.cert_path.display())
                    })?,
                ),
                Some(
                    fs::read_to_string(&files.key_path).with_context(|| {
                        format!("read client TLS private key {}", files.key_path.display())
                    })?,
                ),
            )
        } else {
            (None, None)
        };
        Self::from_pem_str(
            ca_pem.as_deref(),
            cert_pem.as_deref(),
            key_pem.as_deref(),
            files.server_name.clone(),
        )
    }

    /// Build a client TLS config directly from PEM strings.
    pub fn from_pem_str(
        ca_pem: Option<&str>,
        client_cert_pem: Option<&str>,
        client_key_pem: Option<&str>,
        server_name: Option<String>,
    ) -> Result<Self> {
        let roots = match ca_pem {
            Some(pem) => load_root_store_from_pem(pem)?,
            None => RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
        };
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .context("configure client TLS protocol versions")?
            .with_root_certificates(roots);

        let (config, has_client_cert) = match (client_cert_pem, client_key_pem) {
            (Some(cert), Some(key)) => {
                let certs = load_certs_from_pem(cert)?;
                let key = load_private_key_from_pem(key)?;
                (
                    builder
                        .with_client_auth_cert(certs, key)
                        .context("configure mTLS client certificate")?,
                    true,
                )
            }
            (None, None) => (builder.with_no_client_auth(), false),
            _ => bail!("mTLS client requires both certificate and private key"),
        };

        Ok(Self {
            config: Arc::new(config),
            server_name,
            has_client_cert,
        })
    }

    pub fn rustls_config(&self) -> Arc<ClientConfig> {
        Arc::clone(&self.config)
    }

    pub fn has_client_cert(&self) -> bool {
        self.has_client_cert
    }

    /// Resolve the TLS `ServerName` for an endpoint `host:port` string, honoring `server_name`.
    pub fn resolve_server_name(&self, endpoint: &str) -> Result<ServerName<'static>> {
        let candidate = match self.server_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => explicit.to_owned(),
            None => extract_host(endpoint),
        };
        if let Ok(ip) = candidate.parse::<IpAddr>() {
            return Ok(ServerName::from(ip));
        }
        ServerName::try_from(candidate.clone())
            .map_err(|_| anyhow::anyhow!("invalid TLS server name {candidate:?}"))
    }
}

/// Convenience pair holding both server and client TLS configs for dual-role mesh nodes (shards).
#[derive(Clone, Debug)]
pub struct MeshS2sTls {
    pub server: MeshServerTls,
    pub client: MeshClientTls,
}

impl MeshS2sTls {
    /// Load mutual TLS (mTLS) server + client configs from one `MeshTlsFiles` spec.
    pub fn from_mtls_files(files: &MeshTlsFiles) -> Result<Self> {
        let server = MeshServerTls::from_pem_files(files, true)?;
        let client = MeshClientTls::from_pem_files(files)?;
        Ok(Self { server, client })
    }
}

/// Unified stream abstraction over plain TCP and `rustls` server/client TLS.
pub enum MeshStream {
    Plain(TcpStream),
    TlsServer(Box<StreamOwned<ServerConnection, TcpStream>>),
    TlsClient(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl MeshStream {
    pub fn plain(stream: TcpStream) -> Self {
        Self::Plain(stream)
    }

    /// Wrap an accepted `TcpStream` in a `rustls::ServerConnection` and complete the TLS handshake.
    pub fn accept_tls(
        stream: TcpStream,
        tls: &MeshServerTls,
        timeout: Duration,
    ) -> Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let conn = ServerConnection::new(tls.rustls_config())
            .context("initialize server TLS connection")?;
        let mut owned = StreamOwned::new(conn, stream);
        complete_server_handshake(&mut owned, timeout)?;
        let _ = owned.sock.set_read_timeout(None);
        let _ = owned.sock.set_write_timeout(None);
        Ok(Self::TlsServer(Box::new(owned)))
    }

    /// Wrap a connected `TcpStream` in a `rustls::ClientConnection` and complete the TLS handshake.
    pub fn connect_tls(
        stream: TcpStream,
        tls: &MeshClientTls,
        endpoint: &str,
        timeout: Duration,
    ) -> Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let server_name = tls.resolve_server_name(endpoint)?;
        let conn = ClientConnection::new(tls.rustls_config(), server_name)
            .context("initialize client TLS connection")?;
        let mut owned = StreamOwned::new(conn, stream);
        complete_client_handshake(&mut owned, timeout)?;
        let _ = owned.sock.set_read_timeout(None);
        let _ = owned.sock.set_write_timeout(None);
        Ok(Self::TlsClient(Box::new(owned)))
    }

    pub fn is_tls(&self) -> bool {
        !matches!(self, Self::Plain(_))
    }

    fn sock(&self) -> &TcpStream {
        match self {
            Self::Plain(s) => s,
            Self::TlsServer(s) => &s.sock,
            Self::TlsClient(s) => &s.sock,
        }
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.sock().set_read_timeout(timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.sock().set_write_timeout(timeout)
    }

    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.sock().set_nonblocking(nonblocking)
    }

    pub fn set_nodelay(&self, nodelay: bool) -> io::Result<()> {
        self.sock().set_nodelay(nodelay)
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.sock().peer_addr()
    }

    pub fn shutdown(&self) {
        let _ = self.sock().shutdown(std::net::Shutdown::Both);
    }
}

impl Read for MeshStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::TlsServer(s) => s.read(buf),
            Self::TlsClient(s) => s.read(buf),
        }
    }
}

impl Write for MeshStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::TlsServer(s) => s.write(buf),
            Self::TlsClient(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::TlsServer(s) => s.flush(),
            Self::TlsClient(s) => s.flush(),
        }
    }
}

fn complete_server_handshake(
    owned: &mut StreamOwned<ServerConnection, TcpStream>,
    timeout: Duration,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    while owned.conn.is_handshaking() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "timed out during server TLS handshake");
        owned.sock.set_read_timeout(Some(remaining))?;
        owned.sock.set_write_timeout(Some(remaining))?;
        owned
            .conn
            .complete_io(&mut owned.sock)
            .context("server TLS handshake failed")?;
    }
    Ok(())
}

fn complete_client_handshake(
    owned: &mut StreamOwned<ClientConnection, TcpStream>,
    timeout: Duration,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    while owned.conn.is_handshaking() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "timed out during client TLS handshake");
        owned.sock.set_read_timeout(Some(remaining))?;
        owned.sock.set_write_timeout(Some(remaining))?;
        owned
            .conn
            .complete_io(&mut owned.sock)
            .context("client TLS handshake failed")?;
    }
    Ok(())
}

fn extract_host(endpoint: &str) -> String {
    let trimmed = endpoint.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((host, _)) = rest.split_once(']')
    {
        return host.to_owned();
    }
    if let Some((host, _port)) = trimmed.rsplit_once(':') {
        return host.to_owned();
    }
    trimmed.to_owned()
}

fn parse_pem_blocks(pem: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let mut blocks = Vec::new();
    let mut current_label: Option<String> = None;
    let mut b64 = String::new();
    for raw in pem.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("-----BEGIN ")
            && let Some(label) = rest.strip_suffix("-----")
        {
            ensure!(current_label.is_none(), "nested PEM header");
            current_label = Some(label.to_owned());
            b64.clear();
        } else if let Some(rest) = line.strip_prefix("-----END ")
            && let Some(label) = rest.strip_suffix("-----")
        {
            let expected = current_label
                .take()
                .context("unexpected PEM footer without header")?;
            ensure!(expected == label, "mismatched PEM footer {label}");
            let der = base64::engine::general_purpose::STANDARD
                .decode(&b64)
                .context("invalid base64 in PEM block")?;
            blocks.push((expected, der));
            b64.clear();
        } else if current_label.is_some() && !line.is_empty() {
            b64.push_str(line);
        }
    }
    ensure!(current_label.is_none(), "unterminated PEM block");
    Ok(blocks)
}

fn load_certs_from_pem(pem: &str) -> Result<Vec<CertificateDer<'static>>> {
    let certs: Vec<CertificateDer<'static>> = parse_pem_blocks(pem)?
        .into_iter()
        .filter(|(label, _)| label == "CERTIFICATE")
        .map(|(_, der)| CertificateDer::from(der))
        .collect();
    ensure!(!certs.is_empty(), "no CERTIFICATE blocks found in PEM");
    Ok(certs)
}

fn load_private_key_from_pem(pem: &str) -> Result<PrivateKeyDer<'static>> {
    for (label, der) in parse_pem_blocks(pem)? {
        match label.as_str() {
            "PRIVATE KEY" => return Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der))),
            "RSA PRIVATE KEY" => return Ok(PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(der))),
            "EC PRIVATE KEY" => return Ok(PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(der))),
            _ => continue,
        }
    }
    bail!("no supported PRIVATE KEY block found in PEM")
}

fn load_root_store_from_pem(ca_pem: &str) -> Result<RootCertStore> {
    let certs = load_certs_from_pem(ca_pem)?;
    let mut store = RootCertStore::empty();
    let (added, _ignored) = store.add_parsable_certificates(certs);
    ensure!(added > 0, "no valid CA certificates loaded from PEM");
    Ok(store)
}

/// Generate a complete temporary X.509 v3 CA + server + client + rogue-CA certificate bundle
/// for loopback TLS and mTLS tests (uses ECDSA P-256 via system `openssl`).
#[cfg(test)]
pub(crate) mod test_certs {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use std::{path::Path, process::Command};

    #[derive(Clone, Debug)]
    pub(crate) struct TestMtlsBundle {
        pub dir: PathBuf,
        pub ca_cert: PathBuf,
        pub server_cert: PathBuf,
        pub server_key: PathBuf,
        pub client_cert: PathBuf,
        pub client_key: PathBuf,
        pub rogue_client_cert: PathBuf,
        pub rogue_client_key: PathBuf,
    }

    impl TestMtlsBundle {
        pub(crate) fn server_files(&self) -> MeshTlsFiles {
            MeshTlsFiles {
                cert_path: self.server_cert.clone(),
                key_path: self.server_key.clone(),
                ca_path: Some(self.ca_cert.clone()),
                server_name: Some("localhost".into()),
            }
        }

        pub(crate) fn client_files(&self) -> MeshTlsFiles {
            MeshTlsFiles {
                cert_path: self.client_cert.clone(),
                key_path: self.client_key.clone(),
                ca_path: Some(self.ca_cert.clone()),
                server_name: Some("localhost".into()),
            }
        }

        pub(crate) fn rogue_client_files(&self) -> MeshTlsFiles {
            MeshTlsFiles {
                cert_path: self.rogue_client_cert.clone(),
                key_path: self.rogue_client_key.clone(),
                ca_path: Some(self.ca_cert.clone()),
                server_name: Some("localhost".into()),
            }
        }

        pub(crate) fn proxy_server_tls(&self) -> MeshServerTls {
            MeshServerTls::from_pem_files(&self.server_files(), false).expect("proxy server tls")
        }

        pub(crate) fn s2s_mtls(&self) -> MeshS2sTls {
            MeshS2sTls::from_mtls_files(&self.server_files()).expect("s2s mtls")
        }

        pub(crate) fn s2s_client_mtls(&self) -> MeshClientTls {
            MeshClientTls::from_pem_files(&self.client_files()).expect("s2s client mtls")
        }

        pub(crate) fn browser_client_tls(&self) -> MeshClientTls {
            let ca_pem = fs::read_to_string(&self.ca_cert).expect("read ca");
            MeshClientTls::from_pem_str(Some(&ca_pem), None, None, Some("localhost".into()))
                .expect("browser client tls")
        }
    }

    impl Drop for TestMtlsBundle {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn run_openssl(args: &[&str]) -> Result<()> {
        let out = Command::new("openssl")
            .args(args)
            .output()
            .context("spawn openssl for test certificate generation")?;
        ensure!(
            out.status.success(),
            "openssl {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    }

    fn generate_ca_and_leaf(
        dir: &Path,
        prefix: &str,
        cn: &str,
        ca_cert: Option<&Path>,
        ca_key: Option<&Path>,
        ext_contents: &str,
    ) -> Result<(PathBuf, PathBuf)> {
        let key = dir.join(format!("{prefix}.key"));
        let csr = dir.join(format!("{prefix}.csr"));
        let cert = dir.join(format!("{prefix}.crt"));
        let ext = dir.join(format!("{prefix}.ext"));
        fs::write(&ext, ext_contents)?;

        // The openssl of macOS drops a leading zero byte of the private key, so
        // one key in 256 is too short for rustls. Draw another one then.
        loop {
            run_openssl(&[
                "ecparam",
                "-name",
                "prime256v1",
                "-genkey",
                "-noout",
                "-out",
                key.to_str().unwrap(),
            ])?;
            let pem: String = fs::read_to_string(&key)?
                .lines()
                .filter(|line| !line.starts_with('-'))
                .collect();
            // SEQUENCE, INTEGER 1, then OCTET STRING with its length in byte 6.
            if STANDARD.decode(pem)?.get(6) == Some(&32) {
                break;
            }
        }

        match (ca_cert, ca_key) {
            (None, None) => {
                let subj = format!("/CN={cn}");
                run_openssl(&[
                    "req",
                    "-x509",
                    "-new",
                    "-key",
                    key.to_str().unwrap(),
                    "-sha256",
                    "-days",
                    "7",
                    "-subj",
                    &subj,
                    "-addext",
                    "basicConstraints=critical,CA:TRUE",
                    "-addext",
                    "keyUsage=critical,keyCertSign,cRLSign",
                    "-out",
                    cert.to_str().unwrap(),
                ])?;
            }
            (Some(ca_c), Some(ca_k)) => {
                let subj = format!("/CN={cn}");
                run_openssl(&[
                    "req",
                    "-new",
                    "-key",
                    key.to_str().unwrap(),
                    "-subj",
                    &subj,
                    "-out",
                    csr.to_str().unwrap(),
                ])?;
                run_openssl(&[
                    "x509",
                    "-req",
                    "-in",
                    csr.to_str().unwrap(),
                    "-CA",
                    ca_c.to_str().unwrap(),
                    "-CAkey",
                    ca_k.to_str().unwrap(),
                    "-CAcreateserial",
                    "-sha256",
                    "-days",
                    "7",
                    "-extfile",
                    ext.to_str().unwrap(),
                    "-out",
                    cert.to_str().unwrap(),
                ])?;
            }
            _ => unreachable!(),
        }
        Ok((cert, key))
    }

    pub(crate) fn generate_test_mtls_bundle(tag: &str) -> TestMtlsBundle {
        let unique = format!(
            "pe-mesh-tls-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).expect("create temp cert dir");

        let ca_ext = "basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n";
        let leaf_ext = "basicConstraints=CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n";

        let (ca_cert, ca_key) =
            generate_ca_and_leaf(&dir, "ca", "PsychoMeshTestCA", None, None, ca_ext)
                .expect("generate test CA");
        let (server_cert, server_key) = generate_ca_and_leaf(
            &dir,
            "server",
            "localhost",
            Some(&ca_cert),
            Some(&ca_key),
            leaf_ext,
        )
        .expect("generate server cert");
        let (client_cert, client_key) = generate_ca_and_leaf(
            &dir,
            "client",
            "mesh-node",
            Some(&ca_cert),
            Some(&ca_key),
            leaf_ext,
        )
        .expect("generate client cert");

        let (rogue_ca_cert, rogue_ca_key) =
            generate_ca_and_leaf(&dir, "rogue-ca", "RogueCA", None, None, ca_ext)
                .expect("generate rogue CA");
        let (rogue_client_cert, rogue_client_key) = generate_ca_and_leaf(
            &dir,
            "rogue-client",
            "rogue-node",
            Some(&rogue_ca_cert),
            Some(&rogue_ca_key),
            leaf_ext,
        )
        .expect("generate rogue client cert");

        TestMtlsBundle {
            dir,
            ca_cert,
            server_cert,
            server_key,
            client_cert,
            client_key,
            rogue_client_cert,
            rogue_client_key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn mtls_handshake_succeeds_for_trusted_peer_and_rejects_rogue_client() {
        let bundle = test_certs::generate_test_mtls_bundle("unit");
        let server_tls = MeshServerTls::from_pem_files(&bundle.server_files(), true)
            .expect("load mTLS server config");
        let valid_client_tls = MeshClientTls::from_pem_files(&bundle.client_files())
            .expect("load mTLS client config");
        let rogue_client_tls = MeshClientTls::from_pem_files(&bundle.rogue_client_files())
            .expect("load rogue client config");

        assert!(server_tls.require_client_auth());
        assert!(valid_client_tls.has_client_cert());

        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => return,
            Err(err) => panic!("bind loopback: {err}"),
        };
        let addr = listener.local_addr().unwrap();

        // 1. Valid mTLS handshake + bidirectional byte transfer.
        let srv_tls_1 = server_tls.clone();
        let (s1_tx, s1_rx) = std::sync::mpsc::channel();
        let h1 = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let mut stream =
                MeshStream::accept_tls(tcp, &srv_tls_1, Duration::from_secs(3)).unwrap();
            assert!(stream.is_tls());
            let mut buf = [0u8; 5];
            stream.read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"hello");
            stream.write_all(b"world").unwrap();
            stream.flush().unwrap();
            let _ = s1_tx.send(listener);
        });

        let tcp1 = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
        let mut client1 =
            MeshStream::connect_tls(tcp1, &valid_client_tls, &addr.to_string(), Duration::from_secs(3))
                .expect("valid mTLS connect");
        client1.write_all(b"hello").unwrap();
        client1.flush().unwrap();
        let mut reply = [0u8; 5];
        client1.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"world");
        h1.join().unwrap();

        // 2. Rogue client certificate signed by an untrusted CA must be rejected by server mTLS.
        let listener = s1_rx.recv().unwrap();
        let srv_tls_2 = server_tls;
        let h2 = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let res = MeshStream::accept_tls(tcp, &srv_tls_2, Duration::from_secs(3));
            assert!(res.is_err(), "server mTLS must reject rogue client cert");
        });

        let tcp2 = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
        let client_res = MeshStream::connect_tls(
            tcp2,
            &rogue_client_tls,
            &addr.to_string(),
            Duration::from_secs(3),
        );
        if let Ok(mut rogue_stream) = client_res {
            let mut buf = [0u8; 8];
            let _ = rogue_stream.write_all(b"ping");
            let _ = rogue_stream.flush();
            let read_res = rogue_stream.read(&mut buf);
            assert!(
                read_res.is_err() || matches!(read_res, Ok(0)),
                "rogue client must be disconnected by server mTLS"
            );
        }
        h2.join().unwrap();
    }
}
