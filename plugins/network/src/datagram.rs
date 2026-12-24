//! Unreliable datagrams next to the WebSocket host, over WebTransport.
//!
//! A browser opens a WebTransport session to a UDP port of the same listener
//! and sends and receives the same JSON frames the WebSocket carries, each
//! inside one or a few QUIC datagrams. Nothing on this path is retransmitted
//! or ordered. The frames that travel here are safe to lose, repeat or
//! reorder: an input names its sequence number and the host answers a
//! repeat with the stored receipt, and a tick delta names the interval it
//! covers, so a client that misses one asks for it on the reliable channel.
//!
//! QUIC and HTTP/3 need an async runtime. It is one thread that only accepts
//! sessions and reads datagrams. The room loop and its bounds stay as they
//! are for the WebSocket host.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use wtransport::{Endpoint as Quic, Identity, ServerConfig, VarInt};

/// Sessions with a completed handshake (scaled for 254-seat rooms/proxies + spectators).
pub(super) const MAX_SESSIONS: usize = 320;
/// Sessions plus handshakes in progress.
const MAX_CONNECTIONS: usize = 512;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// A session whose path went dead is dropped after this long.
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const KEEP_ALIVE: Duration = Duration::from_secs(3);
/// Frames a session may deliver to the room in one second.
const MAX_FRAMES_PER_SECOND: u32 = 240;

const MAGIC: u8 = 0xD1;
const HEADER: usize = 7;
/// A frame is split into at most this many datagrams (synced with `web/network.mjs`).
pub(super) const MAX_FRAGMENTS: usize = 64;
/// Payload bytes per datagram. QUIC guarantees a little over 1,200 bytes on
/// any path, and a WebTransport datagram spends a few of them on its header.
pub(super) const FRAGMENT_BYTES: usize = 1100;
/// The largest frame this path carries. Larger ones use the reliable channel.
pub(super) const MAX_FRAME: usize = 65_536;
/// Frames a receiver holds while their other datagrams are in flight.
const MAX_PARTIAL: usize = 64;

/// Split one frame into datagrams: a magic byte, a frame number, this
/// datagram's index, the count, then a slice of the frame.
pub(super) fn split(id: u32, frame: &[u8], chunk: usize) -> Option<Vec<Vec<u8>>> {
    let chunk = chunk.min(FRAGMENT_BYTES);
    let max_bytes = (chunk.saturating_mul(MAX_FRAGMENTS)).min(MAX_FRAME);
    if chunk == 0 || frame.is_empty() || frame.len() > max_bytes {
        return None;
    }
    let count = frame.len().div_ceil(chunk);
    Some(
        frame
            .chunks(chunk)
            .enumerate()
            .map(|(index, part)| {
                let mut out = Vec::with_capacity(HEADER + part.len());
                out.push(MAGIC);
                out.extend_from_slice(&id.to_be_bytes());
                out.push(index as u8);
                out.push(count as u8);
                out.extend_from_slice(part);
                out
            })
            .collect(),
    )
}

struct Partial {
    id: u32,
    parts: Vec<Option<Vec<u8>>>,
    missing: usize,
}

/// Puts frames back together. Datagrams may arrive in any order, more than
/// once or not at all. Memory is bounded: at most `MAX_PARTIAL` unfinished
/// frames of `MAX_FRAME` bytes, and the oldest is dropped for a new one.
#[derive(Default)]
pub(super) struct Reassembly {
    partial: VecDeque<Partial>,
    /// Frames already delivered, so a late copy is not delivered again.
    done: VecDeque<u32>,
}
impl Reassembly {
    pub fn accept(&mut self, datagram: &[u8]) -> Option<Vec<u8>> {
        if datagram.len() <= HEADER
            || datagram.len() > HEADER + FRAGMENT_BYTES
            || datagram[0] != MAGIC
        {
            return None;
        }
        let id = u32::from_be_bytes(datagram[1..5].try_into().ok()?);
        let (index, count) = (datagram[5] as usize, datagram[6] as usize);
        if count == 0 || count > MAX_FRAGMENTS || index >= count || self.done.contains(&id) {
            return None;
        }
        let body = &datagram[HEADER..];
        if count == 1 {
            self.finish(id);
            return Some(body.to_vec());
        }
        let slot = match self.partial.iter().position(|p| p.id == id) {
            Some(slot) => slot,
            None => {
                if self.partial.len() == MAX_PARTIAL {
                    self.partial.pop_front();
                }
                self.partial.push_back(Partial {
                    id,
                    parts: vec![None; count],
                    missing: count,
                });
                self.partial.len() - 1
            }
        };
        let entry = &mut self.partial[slot];
        if entry.parts.len() != count || entry.parts[index].is_some() {
            return None;
        }
        entry.parts[index] = Some(body.to_vec());
        entry.missing -= 1;
        if entry.missing > 0 {
            return None;
        }
        let entry = self.partial.remove(slot)?;
        self.finish(id);
        Some(entry.parts.into_iter().flatten().flatten().collect())
    }
    fn finish(&mut self, id: u32) {
        if self.done.len() == 64 {
            self.done.pop_front();
        }
        self.done.push_back(id);
    }
}

/// Deterministic loss for diagnostics and tests: drops `percent` of the
/// datagrams that pass, in a fixed pattern.
pub(super) struct Loss {
    percent: u32,
    seen: AtomicU32,
}
impl Loss {
    pub fn new(percent: u32) -> Self {
        Self {
            percent: percent.min(90),
            seen: AtomicU32::new(0),
        }
    }
    pub fn drops(&self) -> bool {
        if self.percent == 0 {
            return false;
        }
        // A fixed odd multiplier spreads the dropped ones through the stream.
        let n = self.seen.fetch_add(1, Ordering::Relaxed);
        n.wrapping_mul(2_654_435_761) % 100 < self.percent
    }
}

/// The sending half of one session. Sending never blocks.
pub(super) struct Outbound {
    link: wtransport::Connection,
    next: AtomicU32,
    loss: Arc<Loss>,
}
impl Outbound {
    /// False when the frame is too large, the browser offers no datagrams or
    /// the session has ended. A true result is no promise of delivery.
    pub fn send(&self, frame: &[u8]) -> bool {
        let Some(limit) = self.link.max_datagram_size() else {
            return false;
        };
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let Some(parts) = split(id, frame, limit.saturating_sub(HEADER)) else {
            return false;
        };
        parts
            .into_iter()
            .all(|part| self.loss.drops() || self.link.send_datagram(part).is_ok())
    }
    pub fn close(&self) {
        self.link.close(VarInt::from_u32(0), b"closed");
    }
}

/// What the listener needs from the room it serves.
pub(super) trait Room: Send + Sync + 'static {
    /// Whether a session request for this path, from this page, may connect.
    fn admits(&self, path: &str, origin: Option<&str>, authority: &str) -> bool;
    /// A session opened for `path`. `None` refuses it.
    fn open(&self, path: &str, out: Outbound) -> Option<Box<dyn Session>>;
}
pub(super) trait Session: Send {
    /// One whole frame arrived.
    fn frame(&mut self, bytes: Vec<u8>);
    fn close(&mut self);
}

/// A running datagram listener. Dropping it closes every session.
pub(super) struct Listener {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}
impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

/// A bound socket and a certificate, before any session is accepted. The
/// room publishes the port and the certificate hash, then starts it.
pub(super) struct Prepared {
    socket: std::net::UdpSocket,
    identity: Identity,
    pub port: u16,
    /// SHA-256 of the certificate, base64, for `serverCertificateHashes`
    /// in the browser.
    pub certificate: String,
}

/// Bind the UDP port and make the certificate. It lives only in this
/// process and is valid for 14 days, the longest a browser accepts for a
/// certificate it is given by hash. `prefer` is tried first, so the UDP port
/// can carry the same number as the listener's TCP port.
pub(super) fn prepare(prefer: SocketAddr, names: &[String]) -> Result<Prepared> {
    let socket = std::net::UdpSocket::bind(prefer)
        .or_else(|_| std::net::UdpSocket::bind(SocketAddr::new(prefer.ip(), 0)))
        .with_context(|| format!("cannot bind the datagram listener on {}", prefer.ip()))?;
    socket.set_nonblocking(true)?;
    let identity = Identity::self_signed(names).context("cannot create a datagram certificate")?;
    let certificate = STANDARD.encode(Sha256::digest(
        identity
            .certificate_chain()
            .as_slice()
            .first()
            .context("missing datagram certificate")?
            .der(),
    ));
    Ok(Prepared {
        port: socket.local_addr()?.port(),
        socket,
        identity,
        certificate,
    })
}

impl Prepared {
/// Accept sessions on a thread of their own.
pub fn start(self, loss: u32, room: Arc<dyn Room>) -> Result<Listener> {
    let Prepared {
        socket, identity, ..
    } = self;
    let (started, ready) = mpsc::sync_channel::<Result<()>>(1);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let loss = Arc::new(Loss::new(loss));
    std::thread::Builder::new()
        .name("datagrams".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    let _ = started.send(Err(e.into()));
                    return;
                }
            };
            runtime.block_on(async move {
                let config = ServerConfig::builder()
                    .with_bind_socket(socket)
                    .with_identity(identity)
                    .max_idle_timeout(Some(IDLE_TIMEOUT))
                    .expect("a valid idle timeout")
                    .keep_alive_interval(Some(KEEP_ALIVE))
                    .build();
                let endpoint = match Quic::server(config) {
                    Ok(endpoint) => endpoint,
                    Err(e) => {
                        let _ = started.send(Err(e.into()));
                        return;
                    }
                };
                let _ = started.send(Ok(()));
                let live = Arc::new(AtomicUsize::new(0));
                let sessions = Arc::new(AtomicUsize::new(0));
                tokio::pin!(stopped);
                loop {
                    let incoming = tokio::select! {
                        _ = &mut stopped => break,
                        incoming = endpoint.accept() => incoming,
                    };
                    // Refuse before the handshake costs anything.
                    if live.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                        incoming.refuse();
                        continue;
                    }
                    live.fetch_add(1, Ordering::SeqCst);
                    let (room, live, sessions, loss) = (
                        Arc::clone(&room),
                        Arc::clone(&live),
                        Arc::clone(&sessions),
                        Arc::clone(&loss),
                    );
                    tokio::spawn(async move {
                        serve(incoming, room, sessions, loss).await;
                        live.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                endpoint.close(VarInt::from_u32(0), b"closed");
            });
        })?;
    ready
        .recv_timeout(Duration::from_secs(5))
        .context("the datagram listener did not start")?
        .context("cannot start the datagram listener")?;
    Ok(Listener { stop: Some(stop) })
}
}

async fn serve(
    incoming: wtransport::endpoint::IncomingSession,
    room: Arc<dyn Room>,
    sessions: Arc<AtomicUsize>,
    loss: Arc<Loss>,
) {
    let Ok(Ok(request)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, incoming).await else {
        return;
    };
    let path = request.path().to_owned();
    if !room.admits(&path, request.origin(), request.authority()) {
        request.forbidden().await;
        return;
    }
    if sessions.fetch_add(1, Ordering::SeqCst) >= MAX_SESSIONS {
        sessions.fetch_sub(1, Ordering::SeqCst);
        request.too_many_requests().await;
        return;
    }
    if let Ok(Ok(link)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, request.accept()).await {
        let out = Outbound {
            link: link.clone(),
            next: AtomicU32::new(1),
            loss: Arc::clone(&loss),
        };
        if let Some(mut session) = room.open(&path, out) {
            let mut parts = Reassembly::default();
            let (mut window, mut frames) = (Instant::now(), 0u32);
            while let Ok(datagram) = link.receive_datagram().await {
                if loss.drops() {
                    continue;
                }
                let Some(frame) = parts.accept(&datagram.payload()) else {
                    continue;
                };
                if window.elapsed() >= Duration::from_secs(1) {
                    (window, frames) = (Instant::now(), 0);
                }
                frames += 1;
                if frames <= MAX_FRAMES_PER_SECOND {
                    session.frame(frame);
                }
            }
            session.close();
        }
        link.close(VarInt::from_u32(0), b"closed");
    }
    sessions.fetch_sub(1, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn frames_survive_any_order_and_repeats_and_are_delivered_once() {
        let whole = frame(FRAGMENT_BYTES * 3 + 17);
        let parts = split(9, &whole, FRAGMENT_BYTES).unwrap();
        assert_eq!(parts.len(), 4);
        assert!(parts.iter().all(|p| p.len() <= HEADER + FRAGMENT_BYTES));

        let mut inbox = Reassembly::default();
        for index in [3, 0, 0, 2, 3] {
            assert_eq!(inbox.accept(&parts[index]), None);
        }
        assert_eq!(inbox.accept(&parts[1]), Some(whole.clone()));
        // Late copies of a delivered frame are dropped, whole or in part.
        for part in &parts {
            assert_eq!(inbox.accept(part), None);
        }
        let small = split(10, b"{\"type\":\"req\"}", FRAGMENT_BYTES).unwrap();
        assert_eq!(small.len(), 1);
        assert_eq!(inbox.accept(&small[0]).unwrap(), b"{\"type\":\"req\"}");
        assert_eq!(inbox.accept(&small[0]), None);
    }

    #[test]
    fn a_lost_datagram_loses_only_its_own_frame() {
        let (first, second) = (frame(3000), frame(2500));
        let a = split(1, &first, FRAGMENT_BYTES).unwrap();
        let b = split(2, &second, FRAGMENT_BYTES).unwrap();
        let mut inbox = Reassembly::default();
        // Frame 1 loses its middle datagram. Frame 2 arrives interleaved.
        assert_eq!(inbox.accept(&a[0]), None);
        assert_eq!(inbox.accept(&b[1]), None);
        assert_eq!(inbox.accept(&a[2]), None);
        assert_eq!(inbox.accept(&b[2]), None);
        assert_eq!(inbox.accept(&b[0]), Some(second));
        assert_eq!(inbox.partial.len(), 1);
    }

    #[test]
    fn reassembly_and_splitting_are_bounded() {
        assert!(split(1, &frame(MAX_FRAME), FRAGMENT_BYTES).is_some());
        assert!(split(1, &frame(MAX_FRAME + 1), FRAGMENT_BYTES).is_none());
        assert!(split(1, &[], FRAGMENT_BYTES).is_none());
        assert!(split(1, b"x", 0).is_none());
        // A path with a small datagram limit carries smaller frames.
        assert_eq!(
            split(1, &frame(MAX_FRAGMENTS * 100), 100).unwrap().len(),
            MAX_FRAGMENTS
        );
        assert!(split(1, &frame(MAX_FRAGMENTS * 100 + 1), 100).is_none());
        let mut inbox = Reassembly::default();
        // Verify full MAX_FRAME (64 KiB) roundtrips cleanly across fragments.
        let full = frame(MAX_FRAME);
        let full_parts = split(4, &full, FRAGMENT_BYTES).unwrap();
        assert!(full_parts.len() <= MAX_FRAGMENTS);
        let mut delivered = None;
        for part in &full_parts {
            if let Some(done) = inbox.accept(part) {
                delivered = Some(done);
            }
        }
        assert_eq!(delivered, Some(full));
        // Malformed datagrams: wrong magic, no body, too long, bad counts.
        let good = split(5, &frame(10), FRAGMENT_BYTES).unwrap().remove(0);
        let mut wrong = good.clone();
        wrong[0] = 0;
        assert_eq!(inbox.accept(&wrong), None);
        assert_eq!(inbox.accept(&good[..HEADER]), None);
        assert_eq!(inbox.accept(&vec![MAGIC; HEADER + FRAGMENT_BYTES + 1]), None);
        for (index, count) in [(0u8, 0u8), (0, (MAX_FRAGMENTS + 1) as u8), (2, 2)] {
            let mut bad = good.clone();
            (bad[5], bad[6]) = (index, count);
            assert_eq!(inbox.accept(&bad), None);
        }
        // A datagram that disagrees with its frame's count is dropped.
        let two = split(6, &frame(FRAGMENT_BYTES + 1), FRAGMENT_BYTES).unwrap();
        assert_eq!(inbox.accept(&two[0]), None);
        let mut liar = two[1].clone();
        liar[6] = 3;
        assert_eq!(inbox.accept(&liar), None);
        assert_eq!(inbox.accept(&two[1]), Some(frame(FRAGMENT_BYTES + 1)));

        // Unfinished frames never exceed the cap: the oldest makes room.
        for id in 100..100 + 3 * MAX_PARTIAL as u32 {
            let parts = split(id, &frame(FRAGMENT_BYTES * 2), FRAGMENT_BYTES).unwrap();
            assert_eq!(inbox.accept(&parts[0]), None);
            assert!(inbox.partial.len() <= MAX_PARTIAL);
        }
        assert_eq!(inbox.partial.len(), MAX_PARTIAL);
        assert!(inbox.done.len() <= 64);
    }

    #[test]
    fn diagnostic_loss_drops_about_the_requested_share() {
        assert!(!(0..1000).any(|_| Loss::new(0).drops()));
        let loss = Loss::new(30);
        let dropped = (0..10_000).filter(|_| loss.drops()).count();
        assert!((2_700..=3_300).contains(&dropped), "{dropped}");
        // It never drops everything, whatever is asked.
        let most = Loss::new(100);
        assert!((0..1000).filter(|_| most.drops()).count() < 950);
    }
}
