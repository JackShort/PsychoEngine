//! Multi-host spatial cell sharding, read-only border ghost replication, and
//! HMAC/SHA-256-authenticated cross-shard actor & seat handoff.
//!
//! When a room runs without sharding (`config.shard_id == None`), `ShardRuntime`
//! stays completely inert so existing single-host rooms, manifests, and digests
//! remain 100% backward compatible.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest as _, Sha256};
use world::network_view::{ShardRegion, ShardTopology, filter_play_state};

pub(super) const HANDOFF_VERSION: u8 = 1;
pub(super) const DEFAULT_HANDOFF_TTL_TICKS: u32 = 600;
const TOKEN_PREFIX: &str = "shd1_";
const MAX_IMPORTED_CACHE: usize = 4096;
const MAX_GHOSTS_PER_SHARD: usize = 2048;

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex_encode(&h.finalize())
}

/// Standard RFC 2104 HMAC-SHA256 returning lowercase 64-char hex.
pub(super) fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        let mut h = Sha256::new();
        h.update(key);
        k[..32].copy_from_slice(&h.finalize());
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    hex_encode(&outer.finalize())
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn finite3(v: [f32; 3]) -> bool {
    v.iter().all(|x| x.is_finite())
}

fn finite4(v: [f32; 4]) -> bool {
    v.iter().all(|x| x.is_finite())
}

/// Canonical atomic bundle exported when an actor/seat migrates across a shard boundary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ActorHandoff {
    pub version: u8,
    pub handoff_id: String,
    pub source_shard: String,
    pub target_shard: String,
    pub room_build: String,
    pub simulation: String,
    pub entity_id: String,
    pub client_id: String,
    pub seat: usize,
    pub generation: u32,
    pub next_seq: u32,
    pub ack_seq: u32,
    pub handoff_tick: u32,
    pub expires_tick: u32,
    pub cell: [i32; 3],
    pub local_pos: [f32; 3],
    pub world_pos: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub state_payload: Value,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sdk_components: BTreeMap<String, Value>,
    pub handle_generation: u32,
    pub digest: String,
}

impl ActorHandoff {
    /// Deterministic canonical bytes of all content fields excluding `digest`.
    fn canonical_body(&self) -> Result<Vec<u8>> {
        let mut clone = self.clone();
        clone.digest.clear();
        Ok(serde_json::to_vec(&clone)?)
    }

    pub fn compute_digest(&self) -> Result<String> {
        Ok(sha256_hex(&self.canonical_body()?))
    }

    pub fn validate_fields(&self) -> Result<()> {
        ensure!(self.version == HANDOFF_VERSION, "unsupported handoff version");
        ensure!(
            world::valid_id(&self.source_shard)
                && world::valid_id(&self.target_shard)
                && world::valid_id(&self.entity_id)
                && world::valid_id(&self.client_id)
                && !self.handoff_id.is_empty()
                && self.handoff_id.len() <= 128,
            "invalid handoff identifiers"
        );
        ensure!(
            self.source_shard != self.target_shard,
            "handoff source and target shard must differ"
        );
        ensure!(
            self.seat < MAX_SEATS && self.next_seq >= 1 && self.ack_seq < self.next_seq,
            "invalid handoff seat or sequence cursor"
        );
        ensure!(
            self.expires_tick >= self.handoff_tick,
            "invalid handoff expiry tick"
        );
        ensure!(
            finite3(self.local_pos)
                && finite3(self.world_pos)
                && finite4(self.rotation)
                && finite3(self.scale)
                && finite3(self.velocity)
                && finite3(self.angular_velocity),
            "non-finite transform or velocity in handoff bundle"
        );
        Ok(())
    }
}

/// HMAC-SHA256 authenticated cross-shard handoff envelope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SignedHandoff {
    pub bundle: ActorHandoff,
    pub hmac_sha256: String,
}

impl SignedHandoff {
    pub fn sign(mut bundle: ActorHandoff, secret: &str) -> Result<Self> {
        ensure!(
            secret.len() >= 16,
            "shard secret must be at least 16 bytes for HMAC-SHA256 authentication"
        );
        bundle.validate_fields()?;
        bundle.digest = bundle.compute_digest()?;
        let canonical = serde_json::to_vec(&bundle)?;
        let hmac_sha256 = hmac_sha256_hex(secret.as_bytes(), &canonical);
        Ok(Self {
            bundle,
            hmac_sha256,
        })
    }

    pub fn verify(&self, secret: &str) -> Result<()> {
        ensure!(!secret.is_empty(), "missing shard secret");
        self.bundle.validate_fields()?;
        let expected_digest = self.bundle.compute_digest()?;
        ensure!(
            ct_eq(self.bundle.digest.as_bytes(), expected_digest.as_bytes()),
            "handoff content digest mismatch"
        );
        let canonical = serde_json::to_vec(&self.bundle)?;
        let expected_mac = hmac_sha256_hex(secret.as_bytes(), &canonical);
        ensure!(
            ct_eq(self.hmac_sha256.as_bytes(), expected_mac.as_bytes()),
            "handoff HMAC-SHA256 authentication failed"
        );
        Ok(())
    }

    pub fn encode_token(&self) -> Result<String> {
        let raw = serde_json::to_vec(self)?;
        ensure!(raw.len() <= 65_536, "handoff bundle exceeds 64 KiB limit");
        Ok(format!("{TOKEN_PREFIX}{}", STANDARD.encode(&raw)))
    }

    pub fn decode_token(token: &str) -> Result<Self> {
        let encoded = token
            .strip_prefix(TOKEN_PREFIX)
            .context("invalid handoff token prefix")?;
        ensure!(encoded.len() <= 96 * 1024, "handoff token too large");
        let raw = STANDARD
            .decode(encoded)
            .context("invalid base64 in handoff token")?;
        let signed: Self =
            serde_json::from_slice(&raw).context("malformed handoff token payload")?;
        Ok(signed)
    }
}

/// Read-only border ghost mirrored from an adjacent authoritative shard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct GhostEntity {
    pub entity_id: String,
    pub source_shard: String,
    pub tick: u32,
    pub world_pos: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub visible: bool,
    #[serde(default)]
    pub velocity: [f32; 3],
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub components: BTreeMap<String, Value>,
    #[serde(default = "always_true")]
    pub read_only: bool,
}

fn always_true() -> bool {
    true
}

impl GhostEntity {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            world::valid_id(&self.entity_id) && world::valid_id(&self.source_shard),
            "invalid border ghost identifier"
        );
        ensure!(
            finite3(self.world_pos)
                && finite4(self.rotation)
                && finite3(self.scale)
                && finite3(self.velocity),
            "non-finite border ghost transform"
        );
        ensure!(self.read_only, "border ghost entities must be read-only");
        Ok(())
    }
}

/// Queued `{kind: "handoff", ...}` push waiting for `host.rs` to deliver reliably to a migrating peer.
#[derive(Clone, Debug)]
pub(super) struct PendingHandoffPush {
    pub client: String,
    pub generation: u32,
    pub payload: Value,
}

/// Receipt recorded on the destination shard upon importing a handoff bundle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HandoffReceipt {
    pub handoff_id: String,
    pub digest: String,
    pub source_shard: String,
    pub target_shard: String,
    pub entity_id: String,
    pub client_id: String,
    pub seat: usize,
    pub generation: u32,
    pub next_seq: u32,
    pub ack_seq: u32,
    pub handoff_tick: u32,
    pub imported_tick: u32,
}

#[derive(Clone, Debug)]
struct ImportedEntry {
    receipt: HandoffReceipt,
    retry_key: Option<String>,
}

/// Per-room spatial sharding state (empty/inert unless `shard_id` is configured).
#[derive(Clone, Default)]
pub(super) struct ShardRuntime {
    pub shard_id: Option<String>,
    pub secret: Option<String>,
    pub handoff_ttl_ticks: u32,
    exported_peers: BTreeMap<(String, u32), String>,
    pending_pushes: VecDeque<PendingHandoffPush>,
    imported: BTreeMap<String, ImportedEntry>,
    ghosts_by_shard: BTreeMap<String, Vec<GhostEntity>>,
    pub handoffs_exported: u64,
    pub handoffs_imported: u64,
    pub handoffs_rejected: u64,
}

impl ShardRuntime {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            shard_id: cfg.shard_id.clone(),
            secret: cfg.shard_secret.clone(),
            handoff_ttl_ticks: DEFAULT_HANDOFF_TTL_TICKS,
            ..Self::default()
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.shard_id.is_some()
    }

    pub fn drain_pushes(&mut self) -> Vec<PendingHandoffPush> {
        self.pending_pushes.drain(..).collect()
    }

    #[cfg(test)]
    pub fn pending_push_count(&self) -> usize {
        self.pending_pushes.len()
    }

    pub fn all_ghosts(&self) -> Vec<&GhostEntity> {
        self.ghosts_by_shard
            .values()
            .flat_map(|list| list.iter())
            .collect()
    }

    pub fn ghost_count(&self) -> usize {
        self.ghosts_by_shard.values().map(Vec::len).sum()
    }

    #[cfg(test)]
    pub fn has_ghost(&self, entity_id: &str) -> bool {
        self.ghosts_by_shard
            .values()
            .any(|list| list.iter().any(|g| g.entity_id == entity_id))
    }

    /// Replace the read-only border ghosts replicated from neighboring shard `from_shard`.
    pub fn ingest_border_ghosts(
        &mut self,
        from_shard: &str,
        topology: &ShardTopology,
        ghosts: Vec<GhostEntity>,
    ) -> Result<usize> {
        let local = self
            .shard_id
            .as_deref()
            .context("shard runtime is not enabled for this room")?;
        ensure!(
            from_shard != local,
            "cannot ingest border ghosts from our own shard"
        );
        ensure!(
            topology.region(from_shard).is_some(),
            "unknown neighbor shard {from_shard:?}"
        );
        ensure!(
            ghosts.len() <= MAX_GHOSTS_PER_SHARD,
            "border ghost batch exceeds limit ({MAX_GHOSTS_PER_SHARD})"
        );
        let mut accepted = Vec::with_capacity(ghosts.len());
        for mut g in ghosts {
            ensure!(
                g.source_shard == from_shard,
                "ghost sourceShard {:?} does not match sender {:?}",
                g.source_shard,
                from_shard
            );
            g.read_only = true;
            g.validate()?;
            accepted.push(g);
        }
        let count = accepted.len();
        if accepted.is_empty() {
            self.ghosts_by_shard.remove(from_shard);
        } else {
            self.ghosts_by_shard.insert(from_shard.to_owned(), accepted);
        }
        Ok(count)
    }

    pub fn remove_ghost_entity(&mut self, entity_id: &str) {
        for list in self.ghosts_by_shard.values_mut() {
            list.retain(|g| g.entity_id != entity_id);
        }
        self.ghosts_by_shard.retain(|_, list| !list.is_empty());
    }

    pub fn clear_exported_peer(&mut self, client: &str) {
        self.exported_peers.retain(|(c, _), _| c != client);
    }

    pub fn summary(&self) -> Value {
        json!({
            "shardId": self.shard_id,
            "handoffsExported": self.handoffs_exported,
            "handoffsImported": self.handoffs_imported,
            "handoffsRejected": self.handoffs_rejected,
            "ghosts": self.ghost_count(),
            "pendingHandoffPushes": self.pending_pushes.len(),
        })
    }
}

/// Export read-only border ghosts for every authoritative entity in `room` whose position
/// falls inside one or more neighboring shards' `ghostBorderCells` rings.
pub(super) fn export_border_ghosts(
    room: &Room,
    topology: &ShardTopology,
) -> Result<BTreeMap<String, Vec<GhostEntity>>> {
    let local_shard = room
        .shard
        .shard_id
        .as_deref()
        .context("room is not configured with a shardId")?;
    let mut out: BTreeMap<String, Vec<GhostEntity>> = BTreeMap::new();
    let Some(play) = &room.server.run.state.play else {
        return Ok(out);
    };
    let project = room.server.run.template();
    let tick = room.tick();
    for (entity_id, pose) in &play.poses {
        let targets = topology.ghost_targets_for_pos(local_shard, pose.translation);
        if targets.is_empty() {
            continue;
        }
        let velocity = play
            .physics
            .pose(entity_id)
            .map_or([0.0; 3], |b| b.velocity);
        let mut components = BTreeMap::new();
        if let Some(sdk) = &play.sdk
            && let Some(member) = sdk.members.get(entity_id)
        {
            for (k, v) in &member.components {
                let vis = world::network_view::effective_component_visibility(project, entity_id, k);
                if vis == world::network_view::Visibility::All {
                    components.insert(k.clone(), v.clone());
                }
            }
        }
        let ghost = GhostEntity {
            entity_id: entity_id.clone(),
            source_shard: local_shard.to_owned(),
            tick,
            world_pos: pose.translation,
            rotation: pose.rotation,
            scale: pose.scale,
            visible: pose.visible,
            velocity,
            components,
            read_only: true,
        };
        for target in targets {
            out.entry(target.id.clone()).or_default().push(ghost.clone());
        }
    }
    Ok(out)
}

/// Build the `{kind: "handoff", ...}` wire push payload sent to a migrating client.
pub(super) fn handoff_push_payload(
    source_shard: &str,
    target: &ShardRegion,
    bundle: &ActorHandoff,
    token: &str,
) -> Value {
    let mut msg = json!({
        "kind": "handoff",
        "sourceShard": source_shard,
        "shard": target.id,
        "url": target.url,
        "wsUrl": target.ws_url,
        "handoffToken": token,
        "handoffTick": bundle.handoff_tick,
        "expiresTick": bundle.expires_tick,
        "nextSeq": bundle.next_seq,
        "ackSeq": bundle.ack_seq,
        "entity": bundle.entity_id,
        "client": bundle.client_id,
        "seat": bundle.seat,
        "generation": bundle.generation,
        "digest": bundle.digest,
    });
    if let Some(dg) = &target.datagram {
        msg["datagram"] = dg.clone();
    }
    msg
}

/// Export and sign an atomic `ActorHandoff` for `(client_id, entity_id)` heading to `target_shard`.
pub(super) fn export_actor_handoff(
    room: &Room,
    topology: &ShardTopology,
    client_id: &str,
    entity_id: &str,
    target_shard: &str,
) -> Result<(SignedHandoff, String)> {
    let local_shard = room
        .shard
        .shard_id
        .as_deref()
        .context("room is not configured with a shardId")?;
    let secret = room
        .shard
        .secret
        .as_deref()
        .context("shardSecret is required to sign cross-shard handoff tokens")?;
    ensure!(
        topology.region(local_shard).is_some(),
        "local shard {local_shard:?} missing from topology"
    );
    ensure!(
        topology.region(target_shard).is_some(),
        "target shard {target_shard:?} missing from topology"
    );
    let peer = room.peer(client_id)?;
    ensure!(peer.status.is_none(), "cannot hand off disconnected client");
    let play = room
        .server
        .run
        .state
        .play
        .as_ref()
        .context("cross-shard handoff requires a scripted play scene")?;
    let pose = play
        .poses
        .get(entity_id)
        .with_context(|| format!("unknown entity {entity_id:?} for shard handoff"))?;
    let (velocity, angular_velocity) = play
        .physics
        .pose(entity_id)
        .map_or(([0.0; 3], [0.0; 3]), |b| (b.velocity, b.angular_velocity));
    let (cell, local_pos) = topology.cell_and_local(pose.translation);
    let project = room.server.run.template();
    let team = room.config.seats[peer.seat].team.as_deref();
    let state_payload = filter_play_state(project, &play.state, Some(peer.seat), team);
    let mut sdk_components = BTreeMap::new();
    let mut handle_generation = 1u32;
    if let Some(sdk) = &play.sdk {
        if let Some(member) = sdk.members.get(entity_id) {
            sdk_components = member.components.clone();
        }
        if let Some(&generation_num) = sdk.generations.get(entity_id) {
            handle_generation = generation_num;
        }
    } else if let Some(entity) = project.by_id(entity_id)
        && let Some(driver) = &entity.components.driver
    {
        sdk_components = driver.components.clone();
        if !driver.data.is_null() {
            sdk_components.insert("data".into(), driver.data.clone());
        }
    }
    let ack_seq = peer
        .ack
        .max(room.server.processed.get(client_id).copied().unwrap_or(0));
    let handoff_tick = room.tick();
    let ttl = if room.shard.handoff_ttl_ticks > 0 {
        room.shard.handoff_ttl_ticks
    } else {
        DEFAULT_HANDOFF_TTL_TICKS
    };
    let handoff_id = format!(
        "ho_{}",
        &sha256_hex(
            format!(
                "{local_shard}:{target_shard}:{handoff_tick}:{client_id}:{entity_id}:{}",
                peer.next
            )
            .as_bytes()
        )[..24]
    );
    let bundle = ActorHandoff {
        version: HANDOFF_VERSION,
        handoff_id,
        source_shard: local_shard.to_owned(),
        target_shard: target_shard.to_owned(),
        room_build: room.config.build.clone(),
        simulation: room.config.simulation.clone(),
        entity_id: entity_id.to_owned(),
        client_id: client_id.to_owned(),
        seat: peer.seat,
        generation: peer.generation,
        next_seq: peer.next,
        ack_seq,
        handoff_tick,
        expires_tick: handoff_tick.saturating_add(ttl),
        cell,
        local_pos,
        world_pos: pose.translation,
        rotation: pose.rotation,
        scale: pose.scale,
        velocity,
        angular_velocity,
        state_payload,
        sdk_components,
        handle_generation,
        digest: String::new(),
    };
    let signed = SignedHandoff::sign(bundle, secret)?;
    let token = signed.encode_token()?;
    Ok((signed, token))
}

/// Scan active seated actors on this shard after a simulation tick; whenever an owned actor
/// crosses outside this shard's hysteresis box into another shard's core, export an authenticated
/// handoff bundle and enqueue a `{kind: "handoff", ...}` push for that client.
pub(super) fn detect_and_queue_handoffs(room: &mut Room) -> Result<usize> {
    let Some(local_shard) = room.shard.shard_id.clone() else {
        return Ok(0);
    };
    if room.shard.secret.is_none() {
        return Ok(0);
    }
    let Some(topology) = room.effective_shard_topology().cloned() else {
        return Ok(0);
    };
    let Some(play) = &room.server.run.state.play else {
        return Ok(0);
    };
    let mut candidates: Vec<(String, usize, u32, String, ShardRegion)> = Vec::new();
    for peer in room.peers.values() {
        if peer.status.is_some() {
            continue;
        }
        let key = (peer.id.clone(), peer.generation);
        if room.shard.exported_peers.contains_key(&key) {
            continue;
        }
        let Some(entity_id) = room
            .config
            .seats
            .get(peer.seat)
            .and_then(|s| s.entities.first())
        else {
            continue;
        };
        let Some(pose) = play.poses.get(entity_id) else {
            continue;
        };
        if let Some(target) = topology.handoff_target(&local_shard, pose.translation) {
            candidates.push((
                peer.id.clone(),
                peer.seat,
                peer.generation,
                entity_id.clone(),
                target.clone(),
            ));
        }
    }
    let mut queued = 0usize;
    for (client_id, _seat, generation, entity_id, target) in candidates {
        let (signed, token) =
            export_actor_handoff(room, &topology, &client_id, &entity_id, &target.id)?;
        let payload = handoff_push_payload(&local_shard, &target, &signed.bundle, &token);
        room.shard
            .exported_peers
            .insert((client_id.clone(), generation), target.id.clone());
        room.shard.pending_pushes.push_back(PendingHandoffPush {
            client: client_id.clone(),
            generation,
            payload,
        });
        room.shard.handoffs_exported += 1;
        room.trace.note(
            "shard.handoff",
            &client_id,
            json!({
                "sourceShard": local_shard,
                "targetShard": target.id,
                "entity": entity_id,
                "tick": signed.bundle.handoff_tick,
                "nextSeq": signed.bundle.next_seq,
                "digest": signed.bundle.digest,
            }),
        );
        queued += 1;
    }
    Ok(queued)
}

/// Atomically verify and import an authenticated cross-shard `ActorHandoff` token on the
/// destination shard.
///
/// - Rejects tampered HMAC/digest, expired tokens, wrong-shard tokens, and mismatched builds.
/// - Rejects duplicate token replays unless the caller supplies the exact same `retry_key`
///   used on the initial acceptance (enabling idempotent network retries with zero double-mutation).
pub(super) fn import_handoff(
    room: &mut Room,
    source: &Source,
    token: &str,
    retry_key: Option<&str>,
) -> Result<(HandoffReceipt, bool)> {
    let local_shard = room
        .shard
        .shard_id
        .clone()
        .context("destination room is not configured with a shardId")?;
    let secret = room
        .shard
        .secret
        .clone()
        .context("destination room is missing shardSecret")?;
    let signed = match SignedHandoff::decode_token(token) {
        Ok(s) => s,
        Err(e) => {
            room.shard.handoffs_rejected += 1;
            return Err(e);
        }
    };
    if let Err(e) = signed.verify(&secret) {
        room.shard.handoffs_rejected += 1;
        return Err(e);
    }
    let b = &signed.bundle;
    if b.target_shard != local_shard {
        room.shard.handoffs_rejected += 1;
        bail!(
            "handoff token targets shard {:?}, not {:?}",
            b.target_shard,
            local_shard
        );
    }
    if b.source_shard == local_shard {
        room.shard.handoffs_rejected += 1;
        bail!("cannot import handoff originating from our own shard");
    }
    if b.room_build != room.config.build {
        room.shard.handoffs_rejected += 1;
        bail!("handoff build mismatch");
    }
    if room.tick() > b.expires_tick {
        room.shard.handoffs_rejected += 1;
        bail!(
            "handoff token expired at tick {} (current tick {})",
            b.expires_tick,
            room.tick()
        );
    }
    if let Some(existing) = room.shard.imported.get(&b.digest) {
        if retry_key.is_some() && existing.retry_key.as_deref() == retry_key {
            return Ok((existing.receipt.clone(), true));
        }
        room.shard.handoffs_rejected += 1;
        bail!("duplicate handoff token replay");
    }

    // Resolve seat on destination shard (prefer original seat if matching/unoccupied, else free seat).
    let target_seat = if b.seat < room.config.seats.len()
        && room
            .peers_at(b.seat)
            .is_none_or(|owner| owner.id == b.client_id)
    {
        b.seat
    } else {
        (0..room.config.seats.len())
            .find(|&i| {
                room.config.seats[i].entities.contains(&b.entity_id)
                    && room.peers_at(i).is_none_or(|owner| owner.id == b.client_id)
            })
            .or_else(|| (0..room.config.seats.len()).find(|&i| room.peers_at(i).is_none()))
            .context("destination shard has no available seat for migrating player")?
    };

    // Apply authoritative actor pose, velocity, SDK components, and state slice.
    let play = room
        .server
        .run
        .state
        .play
        .as_mut()
        .context("destination shard requires a scripted play scene")?;
    let entry = play.poses.entry(b.entity_id.clone()).or_default();
    entry.translation = b.world_pos;
    entry.rotation = b.rotation;
    entry.scale = b.scale;
    entry.visible = true;
    let updated_pose = entry.clone();
    play.previous.insert(b.entity_id.clone(), updated_pose);
    if play.physics.body(&b.entity_id).is_some() {
        let _ = play.physics.apply(
            &b.entity_id,
            world::physics::BodyAction::Teleport {
                translation: b.world_pos,
                rotation: b.rotation,
            },
        );
        let _ = play
            .physics
            .apply(&b.entity_id, world::physics::BodyAction::Velocity(b.velocity));
        let _ = play.physics.apply(
            &b.entity_id,
            world::physics::BodyAction::AngularVelocity(b.angular_velocity),
        );
    }
    if let Some(sdk) = play.sdk.as_mut() {
        if let Some(member) = sdk.members.get_mut(&b.entity_id) {
            for (k, v) in &b.sdk_components {
                member.components.insert(k.clone(), v.clone());
            }
        }
        sdk.generations
            .insert(b.entity_id.clone(), b.handle_generation);
    }
    if let (Some(dst), Some(src)) = (play.state.as_object_mut(), b.state_payload.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    sim(room.server.run.state.invariant())?;

    // Clear any stale read-only ghost for this entity now that we own it authoritatively.
    room.shard.remove_ghost_entity(&b.entity_id);
    room.shard.clear_exported_peer(&b.client_id);

    // Attach or update the migrating peer while preserving sequence continuity (`next_seq`, `ack_seq`).
    let link = room.config.link;
    let with_replicas = room
        .config
        .has_diagnostic_replica(target_seat, room.active_replica_count_pub());
    let mut peer = Peer::attach(
        &b.client_id,
        target_seat,
        b.generation,
        Interest::default(),
        link,
        source,
        &room.config,
        &room.server,
        &room.hotpatches,
        with_replicas,
        &mut room.trace,
    )?;
    peer.next = b.next_seq;
    peer.ack = b.ack_seq;
    peer.last_processed = b.ack_seq;
    room.server.processed.insert(b.client_id.clone(), b.ack_seq);
    room.peers.insert(b.client_id.clone(), peer);

    // Refresh TickSlab & SpatialGrid immediately so the imported actor replicates on the next sync!
    room.recapture_slab();

    let receipt = HandoffReceipt {
        handoff_id: b.handoff_id.clone(),
        digest: b.digest.clone(),
        source_shard: b.source_shard.clone(),
        target_shard: local_shard,
        entity_id: b.entity_id.clone(),
        client_id: b.client_id.clone(),
        seat: target_seat,
        generation: b.generation,
        next_seq: b.next_seq,
        ack_seq: b.ack_seq,
        handoff_tick: b.handoff_tick,
        imported_tick: room.tick(),
    };
    if room.shard.imported.len() >= MAX_IMPORTED_CACHE
        && let Some(oldest_key) = room
            .shard
            .imported
            .iter()
            .min_by_key(|(_, v)| v.receipt.imported_tick)
            .map(|(k, _)| k.clone())
    {
        room.shard.imported.remove(&oldest_key);
    }
    room.shard.imported.insert(
        b.digest.clone(),
        ImportedEntry {
            receipt: receipt.clone(),
            retry_key: retry_key.map(str::to_owned),
        },
    );
    room.shard.handoffs_imported += 1;
    room.trace.note(
        "shard.import",
        &b.client_id,
        json!({
            "sourceShard": b.source_shard,
            "targetShard": receipt.target_shard,
            "entity": b.entity_id,
            "seat": target_seat,
            "nextSeq": b.next_seq,
            "ackSeq": b.ack_seq,
            "digest": b.digest,
        }),
    );
    Ok((receipt, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::testing::*;

    const SHARD_SECRET: &str = "super-secret-cluster-hmac-key-2026";

    fn sharded_topology() -> ShardTopology {
        serde_json::from_value(json!({
            "cellSize": 64.0,
            "hysteresisCells": 0.25,
            "ghostBorderCells": 1,
            "regions": [
                {
                    "id": "shard-west",
                    "min": [-2, -1, -2],
                    "max": [0, 1, 2],
                    "url": "http://127.0.0.1:7101/west/",
                    "wsUrl": "ws://127.0.0.1:7101/west/ws"
                },
                {
                    "id": "shard-east",
                    "min": [1, -1, -2],
                    "max": [3, 1, 2],
                    "url": "http://127.0.0.1:7102/east/",
                    "wsUrl": "ws://127.0.0.1:7102/east/ws",
                    "datagram": {
                        "url": "https://127.0.0.1:7102/east/wt",
                        "certificateHashes": ["AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="],
                        "maxFrameBytes": 8800
                    }
                }
            ]
        }))
        .unwrap()
    }

    fn sharded_source() -> Source {
        let script = r#"return {step(f){
            const mx = f.input.moveX || 0;
            const prevX = typeof f.state.heroX === "number" ? f.state.heroX : 50;
            const heroX = prevX + mx * 6.0;
            const inv = f.state.inventory || ["sword"];
            return {
                state: { heroX, inventory: inv, lastTick: f.tick },
                actors: {
                    hero: { translation: [heroX, 0, 0] }
                }
            };
        }}"#;
        let mut project = project::template("blank").unwrap();
        project.game.play.as_mut().unwrap().sdk = None;
        project.game.play.as_mut().unwrap().state = json!({"heroX": 50.0, "inventory": ["sword", "shield"]});
        project.game.play.as_mut().unwrap().network = Some(
            serde_json::from_value(json!({
                "relevancy": {"cellSize": 32, "radius": 120, "dormancyTicks": 0, "byteBudget": 4096},
                "shards": sharded_topology()
            }))
            .unwrap(),
        );
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "hero", "name": "Hero",
                "components": {
                    "Transform": {"translation": [50, 0, 0]},
                    "Driver": {"data": {"hp": 95, "guild": "vanguard"}}
                }
            }))
            .unwrap(),
        );
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "eastSentinel", "name": "Sentinel",
                "components": {"Transform": {"translation": [70, 0, 0]}, "Driver": {}}
            }))
            .unwrap(),
        );
        project
            .scripts
            .insert(project.game.rules.clone(), script.into());
        let code = world::cook_rules(script).unwrap();
        Source {
            project,
            code,
            seal: "shard-seal".into(),
        }
    }

    #[test]
    fn cross_shard_physics_velocity_and_ghost_promotion_roundtrip() {
        let script = r#"return {step(f){ return {}; }}"#;
        let mut project = project::template("blank").unwrap();
        project.game.play.as_mut().unwrap().sdk = None;
        project.game.play.as_mut().unwrap().network = Some(
            serde_json::from_value(json!({
                "relevancy": {"cellSize": 32, "radius": 120, "dormancyTicks": 0, "byteBudget": 4096},
                "shards": sharded_topology()
            }))
            .unwrap(),
        );
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "crate", "name": "Crate",
                "components": {
                    "Transform": {"translation": [85, 2, 0]},
                    "Body": {"kind": "dynamic", "mass": 2.0, "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}},
                    "Driver": {}
                }
            }))
            .unwrap(),
        );
        project
            .scripts
            .insert(project.game.rules.clone(), script.into());
        let code = world::cook_rules(script).unwrap();
        let source = Source {
            project,
            code,
            seal: "phys-seal".into(),
        };
        let seats = vec![Seat {
            axes: vec!["moveX".into()],
            entities: vec!["crate".into()],
            ui: false,
            team: None,
        }];
        let mut cfg_w = scripted_config(&source, seats.clone());
        cfg_w.mode = ReplicationMode::Projected;
        cfg_w.diagnostics = DiagnosticsMode::Off;
        cfg_w.shard_id = Some("shard-west".into());
        cfg_w.shard_secret = Some(SHARD_SECRET.into());
        let mut west = Room::new(cfg_w, &source).unwrap();

        let mut cfg_e = scripted_config(&source, seats);
        cfg_e.mode = ReplicationMode::Projected;
        cfg_e.diagnostics = DiagnosticsMode::Off;
        cfg_e.shard_id = Some("shard-east".into());
        cfg_e.shard_secret = Some(SHARD_SECRET.into());
        let mut east = Room::new(cfg_e, &source).unwrap();

        join(&mut west, &source, "alice", 0).unwrap();
        west.server
            .run
            .state
            .play
            .as_mut()
            .unwrap()
            .physics
            .apply("crate", world::physics::BodyAction::Velocity([4.5, 0.0, -1.25]))
            .unwrap();

        let topo = sharded_topology();
        // Seed a read-only border ghost on east for `crate` BEFORE handoff import.
        let ghost = GhostEntity {
            entity_id: "crate".into(),
            source_shard: "shard-west".into(),
            tick: 0,
            world_pos: [85.0, 2.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            visible: true,
            velocity: [4.5, 0.0, -1.25],
            components: BTreeMap::new(),
            read_only: true,
        };
        east.shard
            .ingest_border_ghosts("shard-west", &topo, vec![ghost])
            .unwrap();
        assert!(east.shard.has_ghost("crate"));

        let (_signed, token) =
            export_actor_handoff(&west, &topo, "alice", "crate", "shard-east").unwrap();
        let (receipt, _) = import_handoff(&mut east, &source, &token, None).unwrap();
        assert_eq!(receipt.entity_id, "crate");
        // Importing authoritatively clears the stale read-only border ghost and preserves linear velocity!
        assert!(!east.shard.has_ghost("crate"));
        let vel = east
            .server
            .run
            .state
            .play
            .as_ref()
            .unwrap()
            .physics
            .pose("crate")
            .unwrap()
            .velocity;
        assert!((vel[0] - 4.5).abs() < 1e-4 && (vel[2] + 1.25).abs() < 1e-4);
    }

    fn make_shard_room(source: &Source, shard_id: &str) -> Room {
        let seats = vec![Seat {
            axes: vec!["moveX".into()],
            entities: vec!["hero".into()],
            ui: false,
            team: Some("blue".into()),
        }];
        let mut cfg = scripted_config(source, seats);
        cfg.mode = ReplicationMode::Projected;
        cfg.diagnostics = DiagnosticsMode::Off;
        cfg.compact_inputs = true;
        cfg.shard_id = Some(shard_id.into());
        cfg.shard_secret = Some(SHARD_SECRET.into());
        Room::new(cfg, source).unwrap()
    }

    #[test]
    fn two_shard_handoff_roundtrip_border_ghosts_and_security_rejection() {
        let source = sharded_source();
        let topo = sharded_topology();
        let mut west = make_shard_room(&source, "shard-west");
        let mut east = make_shard_room(&source, "shard-east");

        join(&mut west, &source, "alice", 0).unwrap();

        // 1. Border ghost replication: eastSentinel at x=70 (cell [1,0,0]) is within west's ghost ring!
        let east_ghosts = export_border_ghosts(&east, &topo).unwrap();
        let mut ghosts_for_west = east_ghosts.get("shard-west").cloned().unwrap_or_default();
        assert!(
            ghosts_for_west.iter().any(|g| g.entity_id == "eastSentinel"),
            "eastSentinel near seam must be exported as border ghost to shard-west"
        );
        // Also include an east-only actor not resident in west's local poses to verify
        // read-only ghost injection into west's TickSlab + projected delta stream.
        ghosts_for_west.push(GhostEntity {
            entity_id: "eastBorderGuard".into(),
            source_shard: "shard-east".into(),
            tick: east.tick(),
            world_pos: [70.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            visible: true,
            velocity: [0.0, 0.0, 0.0],
            components: BTreeMap::new(),
            read_only: true,
        });
        west.shard
            .ingest_border_ghosts("shard-east", &topo, ghosts_for_west)
            .unwrap();
        assert!(west.shard.has_ghost("eastBorderGuard"));
        west.recapture_slab();
        let sync_before = west.sync_projected("alice", 1, None, None, None).unwrap();
        assert!(
            sync_before
                .selected_ids
                .contains(&"eastBorderGuard".to_owned()),
            "player approaching seam on west must see east's border ghost entity before crossing!"
        );
        let ghost_json = sync_before.json["entities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == "eastBorderGuard")
            .expect("ghost entity must appear in projected entities JSON");
        assert_eq!(ghost_json["components"]["_ghost"]["sourceShard"], "shard-east");
        assert_eq!(ghost_json["components"]["_ghost"]["readOnly"], true);

        // 2. Drive alice eastward: x starts at 50, +6m/tick.
        //    Tick 1 -> 56, Tick 2 -> 62, Tick 3 -> 68 (inside west hysteresis 64+16=80 -> NO handoff yet!).
        for seq in 1..=3u32 {
            west.apply(
                &source,
                "network.input",
                &json!({"client": "alice", "sequence": seq, "input": {"moveX": 1.0}}),
            )
            .unwrap();
            west.apply(&source, "network.advance", &json!({"ticks": 1}))
                .unwrap();
        }
        assert_eq!(
            west.shard.pending_push_count(),
            0,
            "actor at x=68 is inside 16m hysteresis margin and must NOT ping-pong hand off yet"
        );

        //    Tick 4 -> 74, Tick 5 -> 80, Tick 6 -> 86 (> 80m hysteresis threshold -> triggers handoff!).
        for seq in 4..=6u32 {
            west.apply(
                &source,
                "network.input",
                &json!({"client": "alice", "sequence": seq, "input": {"moveX": 1.0}}),
            )
            .unwrap();
            west.apply(&source, "network.advance", &json!({"ticks": 1}))
                .unwrap();
        }
        let pushes = west.shard.drain_pushes();
        assert_eq!(pushes.len(), 1, "expected exactly one handoff push after crossing hysteresis");
        let push = &pushes[0].payload;
        assert_eq!(push["kind"], "handoff");
        assert_eq!(push["shard"], "shard-east");
        assert_eq!(push["wsUrl"], "ws://127.0.0.1:7102/east/ws");
        assert_eq!(push["nextSeq"], 7);
        assert_eq!(push["handoffTick"], 6);
        assert!(push["datagram"]["url"].as_str().unwrap().contains("/east/wt"));
        let token = push["handoffToken"].as_str().unwrap().to_owned();

        // 3. Security checks BEFORE importing on east:
        //    a) Wrong shard rejects token.
        assert!(
            import_handoff(&mut west, &source, &token, None)
                .unwrap_err()
                .to_string()
                .contains("targets shard")
        );
        //    b) Tampered payload / HMAC is rejected.
        let mut tampered_signed = SignedHandoff::decode_token(&token).unwrap();
        tampered_signed.bundle.world_pos[0] = 9999.0;
        let tampered_token = tampered_signed.encode_token().unwrap();
        assert!(import_handoff(&mut east, &source, &tampered_token, None).is_err());

        //    c) Expired token is rejected.
        let mut expired_bundle = SignedHandoff::decode_token(&token).unwrap().bundle;
        expired_bundle.handoff_tick = 1;
        expired_bundle.expires_tick = 1;
        let expired_token = SignedHandoff::sign(expired_bundle, SHARD_SECRET)
            .unwrap()
            .encode_token()
            .unwrap();
        east.apply(&source, "network.advance", &json!({"ticks": 2}))
            .unwrap();
        assert!(
            import_handoff(&mut east, &source, &expired_token, None)
                .unwrap_err()
                .to_string()
                .contains("expired")
        );

        // 4. Valid import on east preserves pose, state, and sequence continuity (nextSeq=7, ackSeq=6)!
        let (receipt, idempotent) =
            import_handoff(&mut east, &source, &token, Some("attempt-1")).unwrap();
        assert!(!idempotent);
        assert_eq!(receipt.client_id, "alice");
        assert_eq!(receipt.next_seq, 7);
        assert_eq!(receipt.ack_seq, 6);
        let decoded_signed = SignedHandoff::decode_token(&token).unwrap();
        assert_eq!(
            decoded_signed.bundle.sdk_components.get("data"),
            Some(&json!({"hp": 95, "guild": "vanguard"}))
        );
        assert_eq!(decoded_signed.bundle.handle_generation, 1);
        let east_hero = &east.server.run.state.play.as_ref().unwrap().poses["hero"];
        assert!((east_hero.translation[0] - 86.0).abs() < 1e-4);
        assert_eq!(
            east.server.run.state.play.as_ref().unwrap().state["inventory"],
            json!(["sword", "shield"])
        );
        assert_eq!(east.peer("alice").unwrap().next, 7);
        assert_eq!(east.peer("alice").unwrap().ack, 6);

        // 5. Idempotent retry with matching retryKey succeeds without mutating state twice;
        //    duplicate replay without matching retryKey is rejected!
        let (receipt_retry, was_idempotent) =
            import_handoff(&mut east, &source, &token, Some("attempt-1")).unwrap();
        assert!(was_idempotent);
        assert_eq!(receipt_retry, receipt);
        assert!(
            import_handoff(&mut east, &source, &token, Some("different-attempt"))
                .unwrap_err()
                .to_string()
                .contains("duplicate handoff token replay")
        );
        assert!(
            import_handoff(&mut east, &source, &token, None)
                .unwrap_err()
                .to_string()
                .contains("duplicate handoff token replay")
        );

        // 6. Client continues sending seq 7 on destination shard seamlessly!
        east.apply(
            &source,
            "network.input",
            &json!({"client": "alice", "sequence": 7, "input": {"moveX": 1.0}}),
        )
        .unwrap();
        east.apply(&source, "network.advance", &json!({"ticks": 1}))
            .unwrap();
        assert_eq!(east.peer("alice").unwrap().ack, 7);
        assert!(east.server.run.state.play.as_ref().unwrap().poses["hero"].translation[0] > 90.0);
    }
}
