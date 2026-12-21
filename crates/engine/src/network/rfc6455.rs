//! Zero-dependency RFC 6455 WebSocket framing, HTTP/1.1 upgrade parsing,
//! incremental partial-read-safe FrameParser, and outbound ws:// + wss:// client.
use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use std::{
    collections::{BTreeMap, hash_map::RandomState},
    hash::{BuildHasher, Hasher},
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HTTP_HEADER: usize = 8192;
const MAX_HTTP_BODY: usize = 32768;
const MAX_FRAGMENTS: usize = 256;

/// Read one line of at most `limit` bytes, terminator included. A longer line
/// fails after `limit + 1` bytes, so a peer that never sends a newline cannot
/// make the caller buffer without bound.
fn read_line_capped<R: BufRead>(
    reader: &mut R,
    line: &mut String,
    limit: usize,
    too_long: &'static str,
) -> io::Result<usize> {
    let n = reader.by_ref().take(limit as u64 + 1).read_line(line)?;
    if n > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, too_long));
    }
    Ok(n)
}

/// One live connection. Dropping it frees the slot.
pub(crate) struct ConnSlot(Arc<AtomicUsize>);

impl Drop for ConnSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Admit a freshly accepted connection while fewer than `max` are live.
/// Otherwise answer 503 and close it, so a flood of connections cannot grow
/// the listener's thread count without bound.
pub(crate) fn admit(
    mut stream: TcpStream,
    live: &Arc<AtomicUsize>,
    max: usize,
) -> Option<(TcpStream, ConnSlot)> {
    let claimed = live.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
        (n < max).then_some(n + 1)
    });
    if claimed.is_ok() {
        return Some((stream, ConnSlot(Arc::clone(live))));
    }
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    let _ = write_http_response(
        &mut stream,
        503,
        "application/json",
        &[("Retry-After", "1")],
        b"{\"message\":\"The server is at its connection limit.\"}",
    );
    None
}

/// Minimal FIPS 180-4 SHA-1 used exclusively for RFC 6455 Sec-WebSocket-Accept.
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let mut w = [0u32; 80];
    for chunk in msg.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub(crate) fn accept_key(client_key: &str) -> String {
    let mut input = String::with_capacity(client_key.len() + WS_GUID.len());
    input.push_str(client_key.trim());
    input.push_str(WS_GUID);
    base64::engine::general_purpose::STANDARD.encode(sha1(input.as_bytes()))
}

pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let mut out = [0u8; N];
    let mut i = 0;
    while i < N {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(SEQ.fetch_add(1, Ordering::Relaxed));
        if let Ok(d) = SystemTime::now().duration_since(UNIX_EPOCH) {
            h.write_u128(d.as_nanos());
        }
        let chunk = h.finish().to_le_bytes();
        let take = (N - i).min(chunk.len());
        out[i..i + take].copy_from_slice(&chunk[..take]);
        i += take;
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Opcode {
    Text = 1,
    Binary = 2,
    Close = 8,
    Ping = 9,
    Pong = 10,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub opcode: Opcode,
    pub payload: Vec<u8>,
}

/// Incremental RFC 6455 parser safe across arbitrary partial reads / WouldBlock / TLS boundaries.
pub(crate) struct FrameParser {
    raw: Vec<u8>,
    max_payload: usize,
    require_masked: bool,
    frag_op: Option<Opcode>,
    frag_buf: Vec<u8>,
    frag_count: usize,
}

impl FrameParser {
    pub fn new(max_payload: usize, require_masked: bool) -> Self {
        Self {
            raw: Vec::new(),
            max_payload,
            require_masked,
            frag_op: None,
            frag_buf: Vec::new(),
            frag_count: 0,
        }
    }
    pub fn push(&mut self, bytes: &[u8]) {
        self.raw.extend_from_slice(bytes);
    }
    fn parse_one(&mut self) -> io::Result<Option<(bool, u8, Vec<u8>)>> {
        if self.raw.len() < 2 {
            return Ok(None);
        }
        let b0 = self.raw[0];
        let b1 = self.raw[1];
        let fin = (b0 & 0x80) != 0;
        let rsv = b0 & 0x70;
        let op = b0 & 0x0F;
        let masked = (b1 & 0x80) != 0;
        if rsv != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported websocket rsv bits",
            ));
        }
        if self.require_masked && !masked {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "client websocket frame must be masked",
            ));
        }
        if !self.require_masked && masked {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "server websocket frame must not be masked",
            ));
        }
        let len_code = b1 & 0x7F;
        let (len, mut pos): (usize, usize) = match len_code {
            0..=125 => (len_code as usize, 2),
            126 => {
                if self.raw.len() < 4 {
                    return Ok(None);
                }
                (u16::from_be_bytes([self.raw[2], self.raw[3]]) as usize, 4)
            }
            127 => {
                if self.raw.len() < 10 {
                    return Ok(None);
                }
                let raw_len = u64::from_be_bytes([
                    self.raw[2],
                    self.raw[3],
                    self.raw[4],
                    self.raw[5],
                    self.raw[6],
                    self.raw[7],
                    self.raw[8],
                    self.raw[9],
                ]);
                if (raw_len & (1u64 << 63)) != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid websocket 64-bit length",
                    ));
                }
                let len = usize::try_from(raw_len).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "websocket frame too large")
                })?;
                (len, 10)
            }
            _ => unreachable!(),
        };
        if op >= 8 && (!fin || len > 125) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid websocket control frame",
            ));
        }
        if len > self.max_payload {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "websocket frame exceeds maximum payload size",
            ));
        }
        let mask = if masked {
            if self.raw.len() < pos + 4 {
                return Ok(None);
            }
            let m = [
                self.raw[pos],
                self.raw[pos + 1],
                self.raw[pos + 2],
                self.raw[pos + 3],
            ];
            pos += 4;
            Some(m)
        } else {
            None
        };
        if self.raw.len() < pos + len {
            return Ok(None);
        }
        let mut payload = self.raw[pos..pos + len].to_vec();
        self.raw.drain(..pos + len);
        if self.raw.is_empty() && self.raw.capacity() > 65536 {
            self.raw.shrink_to(4096);
        }
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        Ok(Some((fin, op, payload)))
    }
    /// Extract the next complete frame (control frames return immediately without
    /// discarding any in-progress fragmented data message).
    pub fn next_frame(&mut self) -> io::Result<Option<Frame>> {
        loop {
            let Some((fin, op, payload)) = self.parse_one()? else {
                return Ok(None);
            };
            match op {
                8 => {
                    return Ok(Some(Frame {
                        opcode: Opcode::Close,
                        payload,
                    }));
                }
                9 => {
                    return Ok(Some(Frame {
                        opcode: Opcode::Ping,
                        payload,
                    }));
                }
                10 => {
                    return Ok(Some(Frame {
                        opcode: Opcode::Pong,
                        payload,
                    }));
                }
                1 | 2 => {
                    if self.frag_op.is_some() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "interleaved data frame",
                        ));
                    }
                    let opcode = if op == 1 {
                        Opcode::Text
                    } else {
                        Opcode::Binary
                    };
                    if fin {
                        if opcode == Opcode::Text && std::str::from_utf8(&payload).is_err() {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "invalid utf-8 text frame",
                            ));
                        }
                        return Ok(Some(Frame { opcode, payload }));
                    }
                    self.frag_op = Some(opcode);
                    self.frag_buf = payload;
                    self.frag_count = 1;
                }
                0 => {
                    let Some(opcode) = self.frag_op else {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "unexpected continuation frame",
                        ));
                    };
                    self.frag_count += 1;
                    if self.frag_count > MAX_FRAGMENTS
                        || self.frag_buf.len().saturating_add(payload.len()) > self.max_payload
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "fragmented message exceeds limit",
                        ));
                    }
                    self.frag_buf.extend_from_slice(&payload);
                    if fin {
                        let data = std::mem::take(&mut self.frag_buf);
                        self.frag_op = None;
                        self.frag_count = 0;
                        if opcode == Opcode::Text && std::str::from_utf8(&data).is_err() {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "invalid utf-8 text frame",
                            ));
                        }
                        return Ok(Some(Frame {
                            opcode,
                            payload: data,
                        }));
                    }
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unknown websocket opcode",
                    ));
                }
            }
        }
    }
    /// Blocking read of one complete frame using a persistent parser.
    pub fn read_next<R: Read>(&mut self, reader: &mut R) -> io::Result<Option<Frame>> {
        let mut chunk = [0u8; 8192];
        loop {
            if let Some(frame) = self.next_frame()? {
                return Ok(Some(frame));
            }
            let n = reader.read(&mut chunk)?;
            if n == 0 {
                return Ok(None);
            }
            self.push(&chunk[..n]);
        }
    }
}

pub(crate) fn write_frame<W: Write>(
    writer: &mut W,
    opcode: Opcode,
    payload: &[u8],
    client_masked: bool,
) -> io::Result<()> {
    let mut header = Vec::with_capacity(14);
    header.push(0x80 | (opcode as u8));
    let mask_bit = if client_masked { 0x80 } else { 0 };
    let len = payload.len();
    if len <= 125 {
        header.push(mask_bit | (len as u8));
    } else if len <= 65535 {
        header.push(mask_bit | 126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(mask_bit | 127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    if client_masked {
        let mask = random_bytes::<4>();
        header.extend_from_slice(&mask);
        writer.write_all(&header)?;
        let mut chunk = [0u8; 8192];
        let mut offset = 0;
        while offset < payload.len() {
            let n = (payload.len() - offset).min(chunk.len());
            for i in 0..n {
                chunk[i] = payload[offset + i] ^ mask[(offset + i) & 3];
            }
            writer.write_all(&chunk[..n])?;
            offset += n;
        }
    } else {
        writer.write_all(&header)?;
        if !payload.is_empty() {
            writer.write_all(payload)?;
        }
    }
    writer.flush()
}

pub(crate) fn write_close<W: Write>(writer: &mut W, code: u16, client_masked: bool) {
    let _ = write_frame(writer, Opcode::Close, &code.to_be_bytes(), client_masked);
}

/// Binary media frame format shared by ws.rs, relay.rs, relay_client.rs, and web/network.mjs:
/// `[4B req_id BE][2B status BE][2B mime_len BE][mime UTF-8][body bytes]`
pub(crate) fn encode_binary_media(
    req_id: u32,
    status: u16,
    mime: &str,
    body: &[u8],
) -> Vec<u8> {
    let mime_bytes = mime.as_bytes();
    let mime_len = mime_bytes.len().min(u16::MAX as usize);
    let mut out = Vec::with_capacity(8 + mime_len + body.len());
    out.extend_from_slice(&req_id.to_be_bytes());
    out.extend_from_slice(&status.to_be_bytes());
    out.extend_from_slice(&(mime_len as u16).to_be_bytes());
    out.extend_from_slice(&mime_bytes[..mime_len]);
    out.extend_from_slice(body);
    out
}

pub(crate) fn decode_binary_media(raw: &[u8]) -> Option<(u32, u16, &str, &[u8])> {
    if raw.len() < 8 {
        return None;
    }
    let req_id = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let status = u16::from_be_bytes([raw[4], raw[5]]);
    let mime_len = u16::from_be_bytes([raw[6], raw[7]]) as usize;
    if raw.len() < 8 + mime_len {
        return None;
    }
    let mime = std::str::from_utf8(&raw[8..8 + mime_len]).ok()?;
    Some((req_id, status, mime, &raw[8 + mime_len..]))
}

#[derive(Debug)]
pub(crate) struct HttpRequest {
    pub method: String,
    pub target: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
    pub fn path_only(&self) -> &str {
        self.target.split_once('?').map_or(self.target.as_str(), |(p, _)| p)
    }
    pub fn is_websocket_upgrade(&self) -> bool {
        self.method == "GET"
            && self
                .header("upgrade")
                .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
            && self
                .header("connection")
                .is_some_and(|v| v.to_ascii_lowercase().contains("upgrade"))
            && self.header("sec-websocket-version") == Some("13")
            && self
                .header("sec-websocket-key")
                .is_some_and(|k| !k.trim().is_empty() && k.len() <= 64)
    }
}

pub(crate) fn read_http_request<R: BufRead>(reader: &mut R) -> io::Result<Option<HttpRequest>> {
    let mut head = Vec::new();
    let mut line = String::new();
    let n = read_line_capped(
        reader,
        &mut line,
        MAX_HTTP_HEADER,
        "http request line too long",
    )?;
    if n == 0 {
        return Ok(None);
    }
    let first = line.trim_end_matches(['\r', '\n']);
    let mut parts = first.split(' ');
    let Some(method) = parts.next().map(str::to_owned) else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad http line"));
    };
    let Some(target) = parts.next().map(str::to_owned) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "bad http target",
        ));
    };
    let Some(version) = parts.next() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "bad http version",
        ));
    };
    if parts.next().is_some() || !version.starts_with("HTTP/1.") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported http version",
        ));
    }
    head.extend_from_slice(line.as_bytes());
    let mut headers = BTreeMap::new();
    loop {
        line.clear();
        let read = read_line_capped(
            reader,
            &mut line,
            MAX_HTTP_HEADER - head.len(),
            "http headers exceed 8 KiB",
        )?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated http headers",
            ));
        }
        head.extend_from_slice(line.as_bytes());
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "malformed http header",
            ));
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().to_owned();
        headers
            .entry(key)
            .and_modify(|prev: &mut String| {
                prev.push_str(", ");
                prev.push_str(&val);
            })
            .or_insert(val);
    }
    let mut body = Vec::new();
    if let Some(len_str) = headers.get("content-length") {
        let len: usize = len_str
            .trim()
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid content-length"))?;
        if len > MAX_HTTP_BODY {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "http body exceeds 32 KiB",
            ));
        }
        if len > 0 {
            body.resize(len, 0);
            reader.read_exact(&mut body)?;
        }
    }
    Ok(Some(HttpRequest {
        method,
        target,
        headers,
        body,
    }))
}

pub(crate) fn write_ws_upgrade<W: Write>(writer: &mut W, client_key: &str) -> io::Result<()> {
    let accept = accept_key(client_key);
    write!(
        writer,
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    )?;
    writer.flush()
}

pub(crate) fn status_reason(status: u16) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        410 => "Gone",
        413 => "Payload Too Large",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

pub(crate) fn write_http_response<W: Write>(
    writer: &mut W,
    status: u16,
    mime: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> io::Result<()> {
    let reason = status_reason(status);
    write!(
        writer,
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {mime}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n",
        body.len()
    )?;
    for (k, v) in extra_headers {
        write!(writer, "{k}: {v}\r\n")?;
    }
    writer.write_all(b"\r\n")?;
    if !body.is_empty() {
        writer.write_all(body)?;
    }
    writer.flush()
}

/// Parsed ws:// or wss:// endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WsUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl WsUrl {
    pub fn parse(raw: &str) -> Result<Self> {
        let (tls, rest) = if let Some(r) = raw.strip_prefix("wss://") {
            (true, r)
        } else if let Some(r) = raw.strip_prefix("ws://") {
            (false, r)
        } else {
            bail!("expected a ws:// or wss:// URL");
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        ensure!(!authority.is_empty(), "missing WebSocket host");
        ensure!(
            !authority.contains('@')
                && !raw.chars().any(|c| c.is_control() || c.is_whitespace()),
            "invalid WebSocket URL"
        );
        let default_port = if tls { 443 } else { 80 };
        let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
            let Some((h, tail)) = bracketed.split_once(']') else {
                bail!("invalid IPv6 host in WebSocket URL");
            };
            let port = if let Some(p) = tail.strip_prefix(':') {
                p.parse::<u16>().context("invalid port in WebSocket URL")?
            } else {
                ensure!(tail.is_empty(), "invalid IPv6 authority in WebSocket URL");
                default_port
            };
            (h.to_owned(), port)
        } else if let Some((h, p)) = authority.rsplit_once(':') {
            (
                h.to_owned(),
                p.parse::<u16>().context("invalid port in WebSocket URL")?,
            )
        } else {
            (authority.to_owned(), default_port)
        };
        ensure!(!host.is_empty() && port != 0, "invalid WebSocket host/port");
        Ok(Self {
            tls,
            host,
            port,
            path: path.to_owned(),
        })
    }
    pub fn host_header(&self) -> String {
        let default_port = if self.tls { 443 } else { 80 };
        let h = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == default_port {
            h
        } else {
            format!("{h}:{}", self.port)
        }
    }
}

/// Outbound WebSocket stream supporting both plain TCP (`ws://`) and
/// rustls TLS (`wss://`).
pub(crate) enum ClientStream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Read for ClientStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}
impl Write for ClientStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

impl ClientStream {
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.set_read_timeout(timeout),
            Self::Tls(s) => s.sock.set_read_timeout(timeout),
        }
    }
    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.set_write_timeout(timeout),
            Self::Tls(s) => s.sock.set_write_timeout(timeout),
        }
    }
    pub fn shutdown(&self) {
        let sock = match self {
            Self::Plain(s) => s,
            Self::Tls(s) => &s.sock,
        };
        let _ = sock.shutdown(std::net::Shutdown::Both);
    }
}

/// Connect to a `ws://` or `wss://` endpoint and complete RFC 6455 client upgrade.
/// Returns the underlying stream plus any already-buffered bytes after the HTTP headers.
pub(crate) fn connect_ws(
    url: &str,
    extra_headers: &[(&str, &str)],
    timeout: Duration,
) -> Result<(ClientStream, Vec<u8>)> {
    connect_ws_with_tls(url, extra_headers, timeout, None)
}

/// Connect to a `ws://` or `wss://` endpoint with an optional custom `rustls::ClientConfig`
/// (for private/self-signed CA roots in tests or private deployments).
pub(crate) fn connect_ws_with_tls(
    url: &str,
    extra_headers: &[(&str, &str)],
    timeout: Duration,
    custom_tls: Option<Arc<rustls::ClientConfig>>,
) -> Result<(ClientStream, Vec<u8>)> {
    let parsed = WsUrl::parse(url)?;
    let addrs: Vec<std::net::SocketAddr> = (parsed.host.as_str(), parsed.port)
        .to_socket_addrs()
        .with_context(|| format!("cannot resolve {}", parsed.host))?
        .collect();
    ensure!(
        !addrs.is_empty(),
        "no address resolved for WebSocket host"
    );
    let mut last_err = None;
    let mut connected = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                connected = Some(stream);
                break;
            }
            Err(err) => last_err = Some(err),
        }
    }
    let tcp = match connected {
        Some(stream) => stream,
        None => {
            let err = last_err.unwrap_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "cannot connect")
            });
            return Err(err)
                .with_context(|| format!("cannot connect to {}:{}", parsed.host, parsed.port));
        }
    };
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let mut stream = if parsed.tls {
        let config = match custom_tls {
            Some(cfg) => cfg,
            None => {
                let roots = rustls::RootCertStore::from_iter(
                    webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
                );
                #[allow(deprecated)]
                let provider = Arc::new(rustls::crypto::ring::default_provider());
                Arc::new(
                    rustls::ClientConfig::builder_with_provider(provider)
                        .with_safe_default_protocol_versions()
                        .context("tls protocol versions")?
                        .with_root_certificates(roots)
                        .with_no_client_auth(),
                )
            }
        };
        let server_name = rustls_pki_types::ServerName::try_from(parsed.host.clone())
            .map_err(|_| anyhow::anyhow!("invalid TLS server name {}", parsed.host))?;
        let conn = rustls::ClientConnection::new(config, server_name)
            .context("tls handshake setup failed")?;
        ClientStream::Tls(Box::new(rustls::StreamOwned::new(conn, tcp)))
    } else {
        ClientStream::Plain(tcp)
    };

    let key = base64::engine::general_purpose::STANDARD.encode(random_bytes::<16>());
    let host_hdr = parsed.host_header();
    write!(
        stream,
        "GET {} HTTP/1.1\r\n\
         Host: {host_hdr}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\n\
         Sec-WebSocket-Version: 13\r\n",
        parsed.path
    )?;
    for (k, v) in extra_headers {
        write!(stream, "{k}: {v}\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    read_line_capped(
        &mut reader,
        &mut status_line,
        MAX_HTTP_HEADER,
        "WebSocket response headers too large",
    )?;
    ensure!(
        status_line.starts_with("HTTP/1.1 101"),
        "WebSocket upgrade rejected: {}",
        status_line.trim()
    );
    let mut headers = BTreeMap::new();
    let mut total = status_line.len();
    loop {
        let mut line = String::new();
        let n = read_line_capped(
            &mut reader,
            &mut line,
            MAX_HTTP_HEADER - total,
            "WebSocket response headers too large",
        )?;
        ensure!(n > 0, "truncated WebSocket upgrade response");
        total += n;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let expected = accept_key(&key);
    ensure!(
        headers.get("sec-websocket-accept").map(String::as_str) == Some(expected.as_str()),
        "WebSocket server returned invalid Sec-WebSocket-Accept"
    );
    let leftover = reader.buffer().to_vec();
    let inner = reader.into_inner();
    Ok((inner, leftover))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn rfc6455_accept_vector() {
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn frame_roundtrip_all_sizes_and_masking_with_partial_feeds() {
        for size in [0usize, 1, 125, 126, 4096, 70000] {
            let payload: Vec<u8> = (0..size).map(|i| (i * 31 + 7) as u8).collect();
            for masked in [false, true] {
                let mut wire = Vec::new();
                write_frame(&mut wire, Opcode::Binary, &payload, masked).unwrap();
                let mut parser = FrameParser::new(100_000, masked);
                // Feed byte-by-byte at start and in chunks to verify partial-read safety.
                let mut got = None;
                for chunk in wire.chunks(7) {
                    parser.push(chunk);
                    if let Some(f) = parser.next_frame().unwrap() {
                        got = Some(f);
                    }
                }
                let frame = got.expect("expected decoded frame");
                assert_eq!(frame.opcode, Opcode::Binary);
                assert_eq!(frame.payload, payload);
            }
        }
    }

    #[test]
    fn rejects_unmasked_client_and_oversize_frames() {
        let mut wire = Vec::new();
        write_frame(&mut wire, Opcode::Text, b"hello", false).unwrap();
        let mut p1 = FrameParser::new(1024, true);
        p1.push(&wire);
        assert!(p1.next_frame().is_err());

        let mut big = Vec::new();
        write_frame(&mut big, Opcode::Binary, &vec![42u8; 512], true).unwrap();
        let mut p2 = FrameParser::new(256, true);
        p2.push(&big);
        assert!(p2.next_frame().is_err());
    }

    #[test]
    fn reassembles_fragmented_text_with_interleaved_ping() {
        let mut wire = Vec::new();
        // Fragment 1: fin=0, op=Text(1), unmasked, "hel"
        wire.extend_from_slice(&[0x01, 0x03, b'h', b'e', b'l']);
        // Interleaved Ping: fin=1, op=Ping(9), unmasked, "x"
        wire.extend_from_slice(&[0x89, 0x01, b'x']);
        // Fragment 2: fin=1, op=Cont(0), unmasked, "lo"
        wire.extend_from_slice(&[0x80, 0x02, b'l', b'o']);
        let mut parser = FrameParser::new(1024, false);
        parser.push(&wire);
        let ping = parser.next_frame().unwrap().unwrap();
        assert_eq!(ping.opcode, Opcode::Ping);
        assert_eq!(ping.payload, b"x");
        let text = parser.next_frame().unwrap().unwrap();
        assert_eq!(text.opcode, Opcode::Text);
        assert_eq!(text.payload, b"hello");
    }

    #[test]
    fn binary_media_envelope_roundtrip() {
        let encoded = encode_binary_media(42, 200, "application/wasm", b"\0asm\x01\0\0\0");
        let (id, status, mime, body) = decode_binary_media(&encoded).unwrap();
        assert_eq!((id, status, mime), (42, 200, "application/wasm"));
        assert_eq!(body, b"\0asm\x01\0\0\0");
    }

    #[test]
    fn ws_url_parsing() {
        let u = WsUrl::parse("ws://100.117.189.71:7777/r/rm_1/ws").unwrap();
        assert!(!u.tls);
        assert_eq!(u.host, "100.117.189.71");
        assert_eq!(u.port, 7777);
        assert_eq!(u.path, "/r/rm_1/ws");

        let s = WsUrl::parse("wss://relay.example.com/host").unwrap();
        assert!(s.tls);
        assert_eq!(s.port, 443);
        assert_eq!(s.host_header(), "relay.example.com");

        assert!(WsUrl::parse("http://localhost:8080").is_err());
        assert!(WsUrl::parse("ws://user@host/ws").is_err());
    }

    #[test]
    fn http_upgrade_request_parsing() {
        let raw = b"GET /r/abc/ws?x=1 HTTP/1.1\r\nHost: 100.117.189.71:7777\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n";
        let mut cur = Cursor::new(&raw[..]);
        let req = read_http_request(&mut cur).unwrap().unwrap();
        assert!(req.is_websocket_upgrade());
        assert_eq!(req.path_only(), "/r/abc/ws");
    }

    fn padded_request(total: usize) -> Vec<u8> {
        let tail = b"\r\n\r\n";
        let mut raw = b"GET / HTTP/1.1\r\nX-Pad: ".to_vec();
        raw.resize(total - tail.len(), b'a');
        raw.extend_from_slice(tail);
        raw
    }

    #[test]
    fn http_head_is_accepted_up_to_the_limit_and_refused_past_it() {
        let mut fits = Cursor::new(padded_request(MAX_HTTP_HEADER));
        assert!(read_http_request(&mut fits).unwrap().is_some());
        let mut over = Cursor::new(padded_request(MAX_HTTP_HEADER + 1));
        assert!(read_http_request(&mut over).is_err());
    }

    #[test]
    fn endless_http_lines_fail_instead_of_buffering() {
        // Neither stream ever sends a newline. Reading must stop at the limit.
        let mut request_line = BufReader::new(io::repeat(b'a'));
        assert!(read_http_request(&mut request_line).is_err());

        let mut header_line =
            BufReader::new(Cursor::new(b"GET / HTTP/1.1\r\nX-Pad: ".to_vec()).chain(io::repeat(b'a')));
        assert!(read_http_request(&mut header_line).is_err());
    }

    #[test]
    fn admit_refuses_connections_over_the_limit_until_a_slot_frees() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let live = Arc::new(AtomicUsize::new(0));
        let connect = || {
            let client = TcpStream::connect(addr).unwrap();
            let (server, _) = listener.accept().unwrap();
            (client, admit(server, &live, 1))
        };

        let (_first_client, first) = connect();
        assert!(first.is_some());

        let (mut refused_client, refused) = connect();
        assert!(refused.is_none());
        let mut reply = String::new();
        refused_client.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 503 "), "{reply}");

        drop(first);
        let (_third_client, third) = connect();
        assert!(third.is_some());
    }
}
