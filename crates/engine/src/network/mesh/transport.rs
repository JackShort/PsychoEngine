//! Server-to-server framed mesh transport over TCP (or TLS/mTLS) with auth handshake and bounded queues.

use super::{
    protocol::{
        MAX_MESH_FRAME_BYTES, MESH_PROTOCOL_VERSION, MeshMessage, MeshTopology, ShardId,
        decode_mesh_frame, encode_mesh_frame,
    },
    tls::{MeshClientTls, MeshServerTls, MeshStream},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};

const READ_CHUNK_BYTES: usize = 8192;
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(2);
const FRAME_HEADER_BYTES: usize = 7;

/// Constant-time byte slice equality check for shared-secret token verification.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= (ba ^ bb) as usize;
    }
    std::hint::black_box(diff) == 0
}

/// Restores blocking mode on a `TcpListener` when dropped.
struct NonblockingGuard<'a>(&'a TcpListener);

impl Drop for NonblockingGuard<'_> {
    fn drop(&mut self) {
        let _ = self.0.set_nonblocking(false);
    }
}

/// Framed S2S TCP/TLS listener performing optional TLS/mTLS upgrade plus protocol-version
/// and constant-time token authentication.
pub struct MeshListener {
    listener: TcpListener,
    expected_token: String,
    topology: MeshTopology,
    tls: Option<MeshServerTls>,
}

impl MeshListener {
    pub fn bind(
        addr: &str,
        expected_token: impl Into<String>,
        topology: MeshTopology,
    ) -> Result<Self> {
        Self::bind_with_tls(addr, expected_token, topology, None)
    }

    pub fn bind_with_tls(
        addr: &str,
        expected_token: impl Into<String>,
        topology: MeshTopology,
        tls: Option<MeshServerTls>,
    ) -> Result<Self> {
        let listener = TcpListener::bind(addr)
            .with_context(|| format!("bind mesh TCP listener on {addr}"))?;
        Ok(Self {
            listener,
            expected_token: expected_token.into(),
            topology,
            tls,
        })
    }

    pub fn is_tls(&self) -> bool {
        self.tls.is_some()
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.listener.local_addr()?)
    }

    pub fn topology(&self) -> &MeshTopology {
        &self.topology
    }

    pub fn set_topology(&mut self, topology: MeshTopology) {
        self.topology = topology;
    }

    /// Accept one incoming TCP peer, perform optional TLS/mTLS upgrade, authenticate
    /// `MeshMessage::Hello`, send `MeshMessage::Welcome`, and return
    /// `(connection, sender_name, optional_shard_id)`.
    pub fn accept_handshake(
        &self,
        timeout: Duration,
    ) -> Result<(MeshConnection, String, Option<ShardId>)> {
        let deadline = Instant::now() + timeout;
        self.listener.set_nonblocking(true)?;
        let _guard = NonblockingGuard(&self.listener);

        let stream = loop {
            match self.listener.accept() {
                Ok((stream, _peer)) => {
                    stream.set_nonblocking(false)?;
                    let _ = stream.set_nodelay(true);
                    break stream;
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    let now = Instant::now();
                    if now >= deadline {
                        bail!("timed out waiting for incoming mesh peer after {timeout:?}");
                    }
                    std::thread::sleep(ACCEPT_POLL_INTERVAL.min(deadline - now));
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        };
        drop(_guard);

        self.finish_accept_handshake(stream, deadline)
    }

    /// Non-blocking check for one incoming TCP peer: returns `Ok(None)` immediately if no
    /// connection is queued, otherwise performs the optional TLS/mTLS upgrade and
    /// `Hello`/`Welcome` handshake within `handshake_timeout`.
    pub fn try_accept_handshake(
        &self,
        handshake_timeout: Duration,
    ) -> Result<Option<(MeshConnection, String, Option<ShardId>)>> {
        self.listener.set_nonblocking(true)?;
        let _guard = NonblockingGuard(&self.listener);
        let stream = match self.listener.accept() {
            Ok((stream, _peer)) => {
                stream.set_nonblocking(false)?;
                let _ = stream.set_nodelay(true);
                stream
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        drop(_guard);

        let deadline = Instant::now() + handshake_timeout;
        self.finish_accept_handshake(stream, deadline).map(Some)
    }

    fn finish_accept_handshake(
        &self,
        stream: TcpStream,
        deadline: Instant,
    ) -> Result<(MeshConnection, String, Option<ShardId>)> {
        let mesh_stream = match &self.tls {
            Some(tls) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                ensure!(!remaining.is_zero(), "timed out awaiting mesh TLS handshake");
                MeshStream::accept_tls(stream, tls, remaining)?
            }
            None => MeshStream::plain(stream),
        };

        let mut conn = MeshConnection::from_stream(mesh_stream);
        let remaining = deadline.saturating_duration_since(Instant::now());
        let Some(hello) = conn.recv_timeout(remaining)? else {
            bail!("timed out awaiting MeshMessage::Hello handshake");
        };

        let MeshMessage::Hello {
            sender,
            shard,
            token,
            protocol_version,
        } = hello
        else {
            bail!("expected MeshMessage::Hello during handshake");
        };

        ensure!(
            protocol_version == MESH_PROTOCOL_VERSION,
            "mesh handshake protocol version mismatch: expected {MESH_PROTOCOL_VERSION}, got {protocol_version}"
        );
        ensure!(
            ct_eq(token.as_bytes(), self.expected_token.as_bytes()),
            "mesh handshake authentication failed: invalid token"
        );

        let write_remaining = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        conn.stream.set_write_timeout(Some(write_remaining))?;
        conn.send(&MeshMessage::Welcome {
            topology: self.topology.clone(),
        })?;
        let _ = conn.stream.set_write_timeout(None);
        let _ = conn.stream.set_read_timeout(None);

        Ok((conn, sender, shard))
    }
}

/// Authenticated framed TCP/TLS link carrying length-prefixed `MeshMessage` envelopes.
pub struct MeshConnection {
    stream: MeshStream,
    read_buf: Vec<u8>,
}

impl MeshConnection {
    pub(crate) fn from_stream(stream: MeshStream) -> Self {
        Self {
            stream,
            read_buf: Vec::new(),
        }
    }

    pub fn is_tls(&self) -> bool {
        self.stream.is_tls()
    }

    /// Connect to a `MeshListener`, exchange `Hello`/`Welcome`, and return `(connection, topology)`.
    pub fn connect(
        addr: &str,
        sender: impl Into<String>,
        shard: Option<ShardId>,
        token: impl Into<String>,
        timeout: Duration,
    ) -> Result<(Self, MeshTopology)> {
        Self::connect_with_tls(addr, sender, shard, token, timeout, None)
    }

    /// Connect to a `MeshListener` with optional client TLS/mTLS, exchange `Hello`/`Welcome`,
    /// and return `(connection, topology)`.
    pub fn connect_with_tls(
        addr: &str,
        sender: impl Into<String>,
        shard: Option<ShardId>,
        token: impl Into<String>,
        timeout: Duration,
        tls: Option<&MeshClientTls>,
    ) -> Result<(Self, MeshTopology)> {
        let deadline = Instant::now() + timeout;
        let addrs: Vec<SocketAddr> = addr
            .to_socket_addrs()
            .with_context(|| format!("resolve mesh endpoint {addr}"))?
            .collect();
        ensure!(
            !addrs.is_empty(),
            "mesh endpoint {addr} resolved to zero socket addresses"
        );

        let mut last_err = None;
        let mut connected = None;
        for sock_addr in addrs {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1));
            match TcpStream::connect_timeout(&sock_addr, remaining) {
                Ok(stream) => {
                    connected = Some(stream);
                    break;
                }
                Err(err) => last_err = Some(err),
            }
        }
        let stream = match connected {
            Some(stream) => stream,
            None => {
                let err = last_err.unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::NotConnected, "failed to connect")
                });
                return Err(err).with_context(|| format!("connect mesh TCP stream to {addr}"));
            }
        };

        let _ = stream.set_nodelay(true);
        let mesh_stream = match tls {
            Some(client_tls) => {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1));
                MeshStream::connect_tls(stream, client_tls, addr, remaining)?
            }
            None => MeshStream::plain(stream),
        };
        let mut conn = Self::from_stream(mesh_stream);

        let write_remaining = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        conn.stream.set_write_timeout(Some(write_remaining))?;
        conn.send(&MeshMessage::Hello {
            sender: sender.into(),
            shard,
            token: token.into(),
            protocol_version: MESH_PROTOCOL_VERSION,
        })?;

        let read_remaining = deadline.saturating_duration_since(Instant::now());
        let Some(reply) = conn.recv_timeout(read_remaining)? else {
            bail!("timed out awaiting MeshMessage::Welcome from {addr}");
        };
        let MeshMessage::Welcome { topology } = reply else {
            bail!("expected MeshMessage::Welcome during handshake");
        };

        let _ = conn.stream.set_write_timeout(None);
        let _ = conn.stream.set_read_timeout(None);
        Ok((conn, topology))
    }

    /// Encode, write, and flush one framed `MeshMessage`.
    pub fn send(&mut self, msg: &MeshMessage) -> Result<()> {
        let frame = encode_mesh_frame(msg)?;
        self.stream.write_all(&frame)?;
        self.stream.flush()?;
        Ok(())
    }

    /// Receive the next complete `MeshMessage`, buffering partial reads across calls.
    ///
    /// Returns `Ok(None)` if the socket reports `WouldBlock`/`TimedOut` before a complete frame
    /// arrives. Enforces `MAX_MESH_FRAME_BYTES` as soon as the 7-byte frame header is buffered.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<Option<MeshMessage>> {
        if let Some(msg) = try_pop_buffered_frame(&mut self.read_buf)? {
            return Ok(Some(msg));
        }

        if timeout.is_zero() {
            self.stream.set_nonblocking(true)?;
            let res = recv_frame_nonblocking(&mut self.stream, &mut self.read_buf);
            let _ = self.stream.set_nonblocking(false);
            return res;
        }

        let deadline = Instant::now() + timeout;
        let mut chunk = [0u8; READ_CHUNK_BYTES];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            self.stream.set_read_timeout(Some(remaining))?;
            let max_read = next_read_limit(&self.read_buf, chunk.len());
            match self.stream.read(&mut chunk[..max_read]) {
                Ok(0) => {
                    if self.read_buf.is_empty() {
                        bail!("mesh peer closed connection");
                    }
                    bail!(
                        "unexpected EOF with {} partial mesh frame bytes buffered",
                        self.read_buf.len()
                    );
                }
                Ok(n) => {
                    self.read_buf.extend_from_slice(&chunk[..n]);
                    if let Some(msg) = try_pop_buffered_frame(&mut self.read_buf)? {
                        return Ok(Some(msg));
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut =>
                {
                    return Ok(None);
                }
                Err(err) => return Err(err.into()),
            }
        }
    }

    pub fn peer_addr(&self) -> Result<SocketAddr> {
        Ok(self.stream.peer_addr()?)
    }

    pub fn try_recv(&mut self) -> Result<Option<MeshMessage>> {
        self.recv_timeout(Duration::ZERO)
    }
}

fn try_pop_buffered_frame(read_buf: &mut Vec<u8>) -> Result<Option<MeshMessage>> {
    if let Some((msg, consumed)) = decode_mesh_frame(read_buf)? {
        read_buf.drain(..consumed);
        return Ok(Some(msg));
    }
    if read_buf.len() >= FRAME_HEADER_BYTES {
        let len = u32::from_le_bytes(read_buf[3..7].try_into().unwrap()) as usize;
        ensure!(
            len <= MAX_MESH_FRAME_BYTES,
            "mesh frame payload {len} exceeds limit {MAX_MESH_FRAME_BYTES}"
        );
    }
    Ok(None)
}

fn next_read_limit(read_buf: &[u8], chunk_cap: usize) -> usize {
    if read_buf.len() >= FRAME_HEADER_BYTES {
        let payload_len = u32::from_le_bytes(read_buf[3..7].try_into().unwrap()) as usize;
        let frame_total = FRAME_HEADER_BYTES.saturating_add(payload_len);
        let needed = frame_total.saturating_sub(read_buf.len()).max(1);
        needed.min(chunk_cap)
    } else {
        chunk_cap
    }
}

fn recv_frame_nonblocking<R: Read>(
    reader: &mut R,
    read_buf: &mut Vec<u8>,
) -> Result<Option<MeshMessage>> {
    if let Some(msg) = try_pop_buffered_frame(read_buf)? {
        return Ok(Some(msg));
    }
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    loop {
        let max_read = next_read_limit(read_buf, chunk.len());
        match reader.read(&mut chunk[..max_read]) {
            Ok(0) => {
                if read_buf.is_empty() {
                    bail!("mesh peer closed connection");
                }
                bail!(
                    "unexpected EOF with {} partial mesh frame bytes buffered",
                    read_buf.len()
                );
            }
            Ok(n) => {
                read_buf.extend_from_slice(&chunk[..n]);
                if let Some(msg) = try_pop_buffered_frame(read_buf)? {
                    return Ok(Some(msg));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::mesh::protocol::{
        BorderGhost, CellBounds, CrossShardIntent, EntitySubtreeSnapshot, ForwardedInput,
        GhostBatch, GlobalNetId, HandoffAck, HandoffOffer, MESH_FRAME_MAGIC, MeshEntity, MeshEvent,
        ShardAssignment, SlabFrame, SubtreeEntityRecord,
    };
    use serde_json::json;
    use std::collections::BTreeMap;
    use world::network_view::Visibility;

    fn sample_topology() -> MeshTopology {
        let mut shards = BTreeMap::new();
        shards.insert(
            ShardId(1),
            ShardAssignment {
                shard: ShardId(1),
                bounds: CellBounds::new([0, 0, 0], [3, 0, 3]),
                address: "127.0.0.1:7501".into(),
                epoch: 1,
            },
        );
        shards.insert(
            ShardId(2),
            ShardAssignment {
                shard: ShardId(2),
                bounds: CellBounds::new([4, 0, 0], [7, 0, 3]),
                address: "127.0.0.1:7502".into(),
                epoch: 1,
            },
        );
        MeshTopology {
            version: 3,
            cell_size: 64.0,
            shards,
        }
    }

    fn sample_mesh_entity(origin: u16, local: u32, owner: ShardId) -> MeshEntity {
        let mut components = BTreeMap::new();
        components.insert("hp".into(), json!(95));
        MeshEntity {
            global_id: GlobalNetId::new(origin, local),
            id: format!("ent_{origin}_{local}"),
            owner_shard: owner,
            authority_epoch: 2,
            authoritative: true,
            pos: [120_000, 0, 34_000],
            rot: 12345,
            scale: [1000, 1000, 1000],
            visible: true,
            clip: "walk".into(),
            seconds_ms: 420,
            tint: [255, 240, 220],
            emission: 256,
            opacity: 255,
            parent_global_id: None,
            parent_id: None,
            components,
            state_hash: 0xDEAD_BEEF,
            last_changed_tick: 88,
            sleeping: false,
            owner_seat: Some(1),
            team: Some("alpha".into()),
            visibility: Visibility::All,
        }
    }

    fn sample_messages() -> Vec<MeshMessage> {
        let ent = sample_mesh_entity(1, 10, ShardId(1));
        let gid = ent.global_id;

        let ghost_batch = MeshMessage::GhostBatch(GhostBatch {
            from_shard: ShardId(1),
            to_shard: ShardId(2),
            tick: 120,
            topology_version: 3,
            ghosts: vec![BorderGhost {
                entity: ent.clone(),
                linear_velocity: [3.2, 0.0, -1.0],
                radius_m: 1.25,
            }],
            removed: vec![GlobalNetId::new(1, 9)],
        });

        let handoff_offer = MeshMessage::HandoffOffer(HandoffOffer {
            handoff_id: 9001,
            from_shard: ShardId(1),
            to_shard: ShardId(2),
            tick: 121,
            snapshot: EntitySubtreeSnapshot {
                root_global_id: gid,
                root_id: ent.id.clone(),
                authority_epoch: 3,
                owner_seat: Some(1),
                last_input_seq: 55,
                entities: vec![SubtreeEntityRecord {
                    global_id: gid,
                    id: ent.id.clone(),
                    parent_id: None,
                    translation: [256.5, 0.0, 12.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                    linear_velocity: [4.0, 0.0, 0.0],
                    angular_velocity: [0.0, 0.0, 0.0],
                    grounded: true,
                    visible: true,
                    components: ent.components.clone(),
                    presentation: None,
                }],
                actor_state: BTreeMap::new(),
                timers: Vec::new(),
            },
            buffered_inputs: vec![ForwardedInput {
                seat: 1,
                sequence: 56,
                tick: 121,
                payload: json!({"moveX": 1.0}),
            }],
        });

        let handoff_ack = MeshMessage::HandoffAck(HandoffAck {
            handoff_id: 9001,
            root_global_id: gid,
            new_owner: ShardId(2),
            new_epoch: 3,
            accepted_tick: 122,
            seat: Some(1),
        });

        let slab_frame = MeshMessage::SlabFrame(SlabFrame {
            shard: ShardId(2),
            tick: 122,
            topology_version: 3,
            digest: "abc123def".into(),
            entities: vec![ent],
            removed: vec![],
            events: vec![MeshEvent {
                id: "ev1".into(),
                tick: 122,
                kind: "handoff".into(),
                detail: "ok".into(),
            }],
        });

        let cross_shard_intent = MeshMessage::CrossShardIntent(CrossShardIntent {
            origin_shard: ShardId(1),
            intent_id: 404,
            target_shard: ShardId(2),
            target_entity: gid,
            source_tick: 123,
            kind: "damage".into(),
            payload: json!({"amount": 25, "source": "laser"}),
        });

        vec![
            ghost_batch,
            handoff_offer,
            handoff_ack,
            slab_frame,
            cross_shard_intent,
        ]
    }

    /// Mock reader yielding at most `max_chunk` bytes per `read` call.
    struct ChunkedReader {
        data: Vec<u8>,
        pos: usize,
        max_chunk: usize,
    }

    impl Read for ChunkedReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pos >= self.data.len() {
                return Ok(0);
            }
            let take = (self.data.len() - self.pos)
                .min(self.max_chunk)
                .min(buf.len());
            buf[..take].copy_from_slice(&self.data[self.pos..self.pos + take]);
            self.pos += take;
            Ok(take)
        }
    }

    #[test]
    fn ct_eq_verifies_equal_and_distinct_tokens() {
        assert!(ct_eq(b"mesh-secret-token", b"mesh-secret-token"));
        assert!(!ct_eq(b"mesh-secret-token", b"mesh-secret-tokeN"));
        assert!(!ct_eq(b"mesh-secret-token", b"mesh-secret"));
        assert!(!ct_eq(b"", b"x"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn chunked_three_byte_stream_reassembles_all_frames_and_rejects_oversized() {
        let messages = sample_messages();
        let mut wire = Vec::new();
        for msg in &messages {
            wire.extend_from_slice(&encode_mesh_frame(msg).unwrap());
        }

        let mut reader = ChunkedReader {
            data: wire,
            pos: 0,
            max_chunk: 3,
        };
        let mut read_buf = Vec::new();
        let mut decoded = Vec::new();
        for _ in 0..messages.len() {
            let msg = recv_frame_nonblocking(&mut reader, &mut read_buf)
                .unwrap()
                .expect("expected decoded frame");
            decoded.push(msg);
        }
        assert_eq!(decoded, messages);
        assert!(read_buf.is_empty());

        // Oversized header must fail immediately once the 7-byte header is buffered.
        let mut oversized = Vec::new();
        oversized.extend_from_slice(&MESH_FRAME_MAGIC);
        oversized.push(MESH_PROTOCOL_VERSION);
        oversized.extend_from_slice(&((MAX_MESH_FRAME_BYTES as u32) + 1).to_le_bytes());
        let mut bad_reader = ChunkedReader {
            data: oversized,
            pos: 0,
            max_chunk: 3,
        };
        let mut bad_buf = Vec::new();
        assert!(recv_frame_nonblocking(&mut bad_reader, &mut bad_buf).is_err());

        // Partial frame paused with WouldBlock preserves buffer and completes once resumed.
        struct PausingReader {
            data: Vec<u8>,
            pos: usize,
            pause_at: usize,
            paused: bool,
        }
        impl Read for PausingReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if !self.paused && self.pos >= self.pause_at {
                    self.paused = true;
                    return Err(io::Error::from(io::ErrorKind::WouldBlock));
                }
                if self.pos >= self.data.len() {
                    return Ok(0);
                }
                let limit = if !self.paused {
                    self.pause_at - self.pos
                } else {
                    self.data.len() - self.pos
                };
                let take = limit.min(3).min(buf.len());
                buf[..take].copy_from_slice(&self.data[self.pos..self.pos + take]);
                self.pos += take;
                Ok(take)
            }
        }

        let single_wire = encode_mesh_frame(&messages[0]).unwrap();
        let mut pausing = PausingReader {
            pause_at: single_wire.len() / 2,
            data: single_wire,
            pos: 0,
            paused: false,
        };
        let mut partial_buf = Vec::new();
        assert_eq!(
            recv_frame_nonblocking(&mut pausing, &mut partial_buf).unwrap(),
            None
        );
        assert!(!partial_buf.is_empty());
        assert_eq!(
            recv_frame_nonblocking(&mut pausing, &mut partial_buf).unwrap(),
            Some(messages[0].clone())
        );
        assert!(partial_buf.is_empty());
    }

    #[test]
    fn tcp_loopback_handshake_wrong_token_rejection_and_message_roundtrip() {
        let topology = sample_topology();
        let listener = MeshListener::bind("127.0.0.1:0", "cluster-secret-42", topology.clone())
            .expect("bind loopback MeshListener");
        assert!(!listener.is_tls());
        let addr = listener.local_addr().unwrap().to_string();
        let timeout = Duration::from_secs(3);

        // 1. Wrong token must be rejected on both sides
        let addr_bad = addr.clone();
        let bad_client = std::thread::spawn(move || {
            MeshConnection::connect(
                &addr_bad,
                "rogue-shard",
                Some(ShardId(9)),
                "wrong-token",
                timeout,
            )
        });
        let reject_err = listener
            .accept_handshake(timeout)
            .err()
            .expect("wrong token must be rejected");
        assert!(
            reject_err.to_string().contains("invalid token"),
            "unexpected handshake rejection error: {reject_err}"
        );
        assert!(bad_client.join().unwrap().is_err());

        // 1b. Protocol version mismatch inside Hello must also be rejected
        let addr_bad_ver = addr.clone();
        let bad_ver_client = std::thread::spawn(move || {
            let mut tcp = TcpStream::connect(&addr_bad_ver).unwrap();
            let bad_hello = encode_mesh_frame(&MeshMessage::Hello {
                sender: "old-shard".into(),
                shard: Some(ShardId(8)),
                token: "cluster-secret-42".into(),
                protocol_version: MESH_PROTOCOL_VERSION.wrapping_add(1),
            })
            .unwrap();
            tcp.write_all(&bad_hello).unwrap();
            tcp.flush().unwrap();
            let mut conn = MeshConnection::from_stream(MeshStream::plain(tcp));
            conn.recv_timeout(timeout)
        });
        let ver_err = listener
            .accept_handshake(timeout)
            .err()
            .expect("mismatched protocol version must be rejected");
        assert!(
            ver_err.to_string().contains("protocol version mismatch"),
            "unexpected version rejection error: {ver_err}"
        );
        assert!(bad_ver_client.join().unwrap().is_err());

        // 2. Valid handshake + full roundtrip of all S2S mesh message types
        let messages = sample_messages();
        let messages_for_client = messages.clone();
        let expected_topo = topology.clone();
        let addr_ok = addr.clone();

        let client_handle = std::thread::spawn(move || {
            let (mut conn, welcome_topo) = MeshConnection::connect(
                &addr_ok,
                "shard-1",
                Some(ShardId(1)),
                "cluster-secret-42",
                timeout,
            )
            .expect("valid client handshake");
            assert_eq!(welcome_topo, expected_topo);
            assert!(!conn.is_tls());
            assert!(conn.peer_addr().is_ok());

            for msg in &messages_for_client {
                conn.send(msg).unwrap();
                let echoed = conn
                    .recv_timeout(timeout)
                    .unwrap()
                    .expect("expected echoed message");
                assert_eq!(&echoed, msg);
            }

            // Timeout with no incoming data cleanly returns Ok(None)
            assert_eq!(
                conn.recv_timeout(Duration::from_millis(30)).unwrap(),
                None
            );
        });

        let (mut server_conn, sender, shard) = listener
            .accept_handshake(timeout)
            .expect("valid server handshake");
        assert_eq!(sender, "shard-1");
        assert_eq!(shard, Some(ShardId(1)));
        assert!(!server_conn.is_tls());
        assert!(server_conn.peer_addr().is_ok());

        for expected in &messages {
            let received = server_conn
                .recv_timeout(timeout)
                .unwrap()
                .expect("expected message from client");
            assert_eq!(&received, expected);
            server_conn.send(&received).unwrap();
        }

        client_handle.join().unwrap();
    }

    #[test]
    fn tcp_loopback_chunked_three_byte_stream_reassembly() {
        let listener = MeshListener::bind("127.0.0.1:0", "chunk-secret", sample_topology())
            .expect("bind loopback MeshListener");
        let addr = listener.local_addr().unwrap().to_string();
        let timeout = Duration::from_secs(3);
        let messages = sample_messages();

        // Send valid Hello + all sample frames in tiny 3-byte TCP writes!
        let mut raw_stream = Vec::new();
        raw_stream.extend_from_slice(
            &encode_mesh_frame(&MeshMessage::Hello {
                sender: "chunked-peer".into(),
                shard: Some(ShardId(2)),
                token: "chunk-secret".into(),
                protocol_version: MESH_PROTOCOL_VERSION,
            })
            .unwrap(),
        );
        let hello_len = raw_stream.len();
        for msg in &messages {
            raw_stream.extend_from_slice(&encode_mesh_frame(msg).unwrap());
        }

        let writer = std::thread::spawn(move || {
            let mut tcp = TcpStream::connect(&addr).unwrap();
            let _ = tcp.set_nodelay(true);

            // Drip-feed Hello in 3-byte chunks
            for piece in raw_stream[..hello_len].chunks(3) {
                tcp.write_all(piece).unwrap();
                tcp.flush().unwrap();
            }

            // Read Welcome via MeshConnection wrapper so client stays in sync
            let mut conn = MeshConnection::from_stream(MeshStream::plain(tcp));
            let welcome = conn.recv_timeout(timeout).unwrap().unwrap();
            assert!(matches!(welcome, MeshMessage::Welcome { .. }));

            // Drip-feed all 5 S2S frames in 3-byte chunks
            for piece in raw_stream[hello_len..].chunks(3) {
                conn.stream.write_all(piece).unwrap();
                conn.stream.flush().unwrap();
            }
        });

        let (mut server_conn, sender, shard) = listener.accept_handshake(timeout).unwrap();
        assert_eq!(sender, "chunked-peer");
        assert_eq!(shard, Some(ShardId(2)));

        for expected in &messages {
            let got = server_conn
                .recv_timeout(timeout)
                .unwrap()
                .expect("expected reassembled frame");
            assert_eq!(&got, expected);
        }

        writer.join().unwrap();
    }

    #[test]
    fn tcp_loopback_mtls_handshake_roundtrip_and_rogue_cert_rejection() {
        let bundle = super::super::tls::test_certs::generate_test_mtls_bundle("transport");
        let s2s = bundle.s2s_mtls();
        let valid_client = bundle.s2s_client_mtls();
        let rogue_client = MeshClientTls::from_pem_files(&bundle.rogue_client_files())
            .expect("load rogue client TLS");

        let topology = sample_topology();
        let token = "mtls-cluster-secret-99";
        let listener = match MeshListener::bind_with_tls(
            "127.0.0.1:0",
            token,
            topology.clone(),
            Some(s2s.server),
        ) {
            Ok(l) => l,
            Err(err)
                if err
                    .chain()
                    .any(|c| c.to_string().contains("PermissionDenied") || c.to_string().contains("Operation not permitted")) =>
            {
                return;
            }
            Err(err) => panic!("bind mTLS MeshListener failed: {err:#}"),
        };
        assert!(listener.is_tls());
        let addr = listener.local_addr().unwrap().to_string();
        let timeout = Duration::from_secs(3);

        // Non-blocking try_accept_handshake returns Ok(None) when no peer is queued.
        assert!(listener.try_accept_handshake(timeout).unwrap().is_none());

        // 1. Rogue client certificate signed by an untrusted CA must be rejected even with the valid token.
        let addr_rogue = addr.clone();
        let rogue_tls_for_thread = rogue_client.clone();
        let rogue_handle = std::thread::spawn(move || {
            MeshConnection::connect_with_tls(
                &addr_rogue,
                "rogue-shard",
                Some(ShardId(9)),
                token,
                timeout,
                Some(&rogue_tls_for_thread),
            )
        });
        assert!(
            listener.accept_handshake(timeout).is_err(),
            "server mTLS must reject rogue client certificate"
        );
        assert!(
            rogue_handle.join().unwrap().is_err(),
            "rogue client must fail mTLS handshake"
        );

        // 2. Valid client certificate with wrong token must still be rejected.
        let addr_bad_tok = addr.clone();
        let valid_tls_for_bad_tok = valid_client.clone();
        let bad_tok_handle = std::thread::spawn(move || {
            MeshConnection::connect_with_tls(
                &addr_bad_tok,
                "bad-token-shard",
                Some(ShardId(8)),
                "wrong-secret-token",
                timeout,
                Some(&valid_tls_for_bad_tok),
            )
        });
        let tok_err = listener
            .accept_handshake(timeout)
            .err()
            .expect("wrong token must be rejected even with a valid client cert");
        assert!(
            tok_err.to_string().contains("invalid token"),
            "unexpected wrong-token error over mTLS: {tok_err:#}"
        );
        assert!(bad_tok_handle.join().unwrap().is_err());

        // 3. Valid mTLS handshake (via try_accept_handshake) + non-blocking try_recv() + message roundtrip.
        let messages = sample_messages();
        let messages_for_client = messages.clone();
        let expected_topo = topology.clone();
        let addr_ok = addr.clone();

        let client_handle = std::thread::spawn(move || {
            let (mut conn, welcome_topo) = MeshConnection::connect_with_tls(
                &addr_ok,
                "shard-mtls-1",
                Some(ShardId(1)),
                token,
                timeout,
                Some(&valid_client),
            )
            .expect("valid mTLS connect");
            assert!(conn.is_tls());
            assert_eq!(welcome_topo, expected_topo);
            assert!(conn.peer_addr().is_ok());

            // Non-blocking try_recv() over idle TLS link returns Ok(None).
            assert_eq!(conn.try_recv().unwrap(), None);

            // Roundtrip every S2S message variant; read echoes via non-blocking try_recv() polling.
            for msg in &messages_for_client {
                conn.send(msg).unwrap();
                let wait_deadline = Instant::now() + timeout;
                let echoed = loop {
                    if let Some(m) = conn.try_recv().unwrap() {
                        break m;
                    }
                    assert!(
                        Instant::now() < wait_deadline,
                        "timed out awaiting echoed mTLS frame via try_recv"
                    );
                    std::thread::sleep(Duration::from_millis(1));
                };
                assert_eq!(&echoed, msg);
            }

            // Back-to-back multi-frame burst verifies buffered TLS plaintext draining.
            conn.send(&messages_for_client[0]).unwrap();
            conn.send(&messages_for_client[1]).unwrap();
            for expected in &messages_for_client[..2] {
                let echoed = conn
                    .recv_timeout(timeout)
                    .unwrap()
                    .expect("expected burst echo over mTLS");
                assert_eq!(&echoed, expected);
            }

            assert_eq!(conn.try_recv().unwrap(), None);
            assert_eq!(
                conn.recv_timeout(Duration::from_millis(30)).unwrap(),
                None
            );
        });

        let accept_deadline = Instant::now() + timeout;
        let (mut server_conn, sender, shard) = loop {
            if let Some(accepted) = listener.try_accept_handshake(timeout).unwrap() {
                break accepted;
            }
            assert!(
                Instant::now() < accept_deadline,
                "timed out waiting for valid mTLS peer via try_accept_handshake"
            );
            std::thread::sleep(Duration::from_millis(2));
        };
        assert!(server_conn.is_tls());
        assert_eq!(sender, "shard-mtls-1");
        assert_eq!(shard, Some(ShardId(1)));
        assert!(server_conn.peer_addr().is_ok());

        for expected in &messages {
            let wait_deadline = Instant::now() + timeout;
            let received = loop {
                if let Some(m) = server_conn.try_recv().unwrap() {
                    break m;
                }
                assert!(
                    Instant::now() < wait_deadline,
                    "timed out waiting for client mTLS frame via try_recv"
                );
                std::thread::sleep(Duration::from_millis(1));
            };
            assert_eq!(&received, expected);
            server_conn.send(&received).unwrap();
        }

        // Echo the 2-frame back-to-back burst.
        for expected in &messages[..2] {
            let wait_deadline = Instant::now() + timeout;
            let received = loop {
                if let Some(m) = server_conn.try_recv().unwrap() {
                    break m;
                }
                assert!(
                    Instant::now() < wait_deadline,
                    "timed out waiting for burst mTLS frame via try_recv"
                );
                std::thread::sleep(Duration::from_millis(1));
            };
            assert_eq!(&received, expected);
            server_conn.send(&received).unwrap();
        }

        client_handle.join().unwrap();
    }
}
