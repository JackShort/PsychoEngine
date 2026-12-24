//! Room lobby, shareable join codes, dynamic seat claiming, read-only spectators,
//! ready-up, optional host-authorized auto-start, and live player roster state.
//! All simulation authority remains in `Room` and `journal.rs`; spectators never
//! mutate game state or the authoritative input journal.
use super::*;
use host::{HostReply, HostTransport, Invitation};
use journal::Network;
use std::time::{Duration, Instant};

pub(super) const LOBBY_SUBSCRIPTION: &str = "__lobby__";
pub(super) const DEFAULT_MAX_SPECTATORS: usize = 8;
pub(super) const MAX_SPECTATORS_CAP: usize = 1024;
const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const BAD_CODE_WINDOW: Duration = Duration::from_secs(60);
const MAX_BAD_CODES_PER_WINDOW: usize = 60;
const WS_SPECTATOR_GRACE: Duration = Duration::from_secs(5);
const WS_SPECTATOR_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const HTTP_SPECTATOR_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct LobbyConfig {
    pub enabled: bool,
    pub join_code: Option<String>,
    pub max_spectators: usize,
    pub auto_start_ticks: Option<u32>,
    pub min_ready: Option<usize>,
    /// Set by `pe host`. A standby reads it with the rest of this
    /// configuration, so the room stays unattended after a host migration.
    #[serde(default)]
    pub dedicated: Option<Dedicated>,
}

/// How a room runs with no operator. The listener grants the next clock
/// interval when one finishes, and closes the room by itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Dedicated {
    /// Ticks in each clock interval.
    pub interval_ticks: u32,
    /// Close a started match once no player has been connected this long.
    pub empty_seconds: u32,
    /// Keep a finished match readable this long before closing the room.
    pub linger_seconds: u32,
}

/// Clock grants an unattended room may have refused in a row before it
/// stops the match.
pub(super) const GRANT_ATTEMPTS: u32 = 5;

/// What an unattended room does next.
#[derive(Debug, PartialEq)]
pub(super) enum Unattended {
    Wait,
    /// Grant this many ticks of paced play.
    Play(u32),
    /// Close the room and give this reason.
    Close(&'static str),
}

/// What the listener knows when it decides.
pub(super) struct Standing<'a> {
    /// The lobby started the match.
    pub started: bool,
    /// The game has a result or reached its tick limit.
    pub over: bool,
    /// State of the last clock, if there was one.
    pub clock: Option<&'a str>,
    /// Ticks until the game's tick limit.
    pub remaining: u32,
    /// Players with a live connection.
    pub online: usize,
    /// Seconds until this listener expires.
    pub lifetime: u64,
}

/// The timers of an unattended room.
#[derive(Default)]
pub(super) struct Watch {
    over: Option<Instant>,
    empty: Option<Instant>,
}
impl Watch {
    pub fn next(&mut self, policy: &Dedicated, at: Standing, now: Instant) -> Unattended {
        // A clock that failed, for example on a full journal, cannot be
        // continued. The match is over where it stands.
        let stuck = at.clock == Some("failed");
        if at.over || stuck {
            let since = *self.over.get_or_insert(now);
            let linger = Duration::from_secs(policy.linger_seconds.into());
            return if now.duration_since(since) >= linger {
                Unattended::Close(if stuck { "stopped" } else { "ended" })
            } else {
                Unattended::Wait
            };
        }
        // Before the match starts the lobby waits for as long as the
        // listener lives.
        if !at.started {
            return Unattended::Wait;
        }
        if at.online == 0 {
            let since = *self.empty.get_or_insert(now);
            if now.duration_since(since) >= Duration::from_secs(policy.empty_seconds.into()) {
                return Unattended::Close("empty");
            }
        } else {
            self.empty = None;
        }
        // An operator's pause holds. Only a finished interval is followed
        // by the next one, and never past the listener's own deadline.
        if at.clock != Some("finished") {
            return Unattended::Wait;
        }
        let affordable = u32::try_from(at.lifetime.saturating_sub(3) * world::HZ as u64)
            .unwrap_or(u32::MAX);
        match policy.interval_ticks.min(at.remaining).min(affordable) {
            0 => Unattended::Wait,
            ticks => Unattended::Play(ticks),
        }
    }
}

pub(super) struct Spectator {
    pub id: String,
    pub name: String,
    pub key: String,
    pub synced_tick: Option<u32>,
    pub synced_clock: Option<Value>,
    pub synced_roster_rev: Option<u64>,
    pub last_actors: Actors,
    pub last_actors_tick: u32,
    pub projection: relevancy::SeatProjectionState,
    pub binary_delta: bool,
    pub connected_once: bool,
    pub detached_since: Option<Instant>,
    pub last_seen: Instant,
    /// Digest of the token a previous host issued. See `Invitation::adopted`.
    pub adopted: Option<String>,
}

pub(super) struct Lobby {
    pub config: LobbyConfig,
    pub seat_labels: Vec<String>,
    pub ready: BTreeMap<String, bool>,
    pub names: BTreeMap<String, String>,
    pub spectators: Vec<Spectator>,
    next_spec: u32,
    pub auto_started: bool,
    pub revision: u64,
    pub last_pushed_revision: u64,
    last_state_fp: String,
    bad_codes: VecDeque<Instant>,
    /// The standby that takes this room over if the host stops answering,
    /// and when it last reported in. Players read it from the roster.
    pub successor: Option<standby::Successor>,
    successor_seen: Option<Instant>,
}

pub(super) fn generate_join_code() -> String {
    let raw = rfc6455::random_bytes::<8>();
    let mut out = String::with_capacity(9);
    for (idx, b) in raw.iter().enumerate() {
        if idx == 4 {
            out.push('-');
        }
        out.push(CODE_ALPHABET[(*b as usize) % CODE_ALPHABET.len()] as char);
    }
    out
}

pub(super) fn validate_join_code(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(
        (4..=32).contains(&trimmed.len())
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && trimmed.bytes().any(|b| b.is_ascii_alphanumeric()),
        "joinCode must be 4 to 32 ASCII letters, digits or hyphens"
    );
    Ok(trimmed.to_ascii_uppercase())
}

fn normalize_code(raw: &str) -> Vec<u8> {
    raw.bytes()
        .filter(|b| !matches!(b, b'-' | b' ' | b'\t' | b'\r' | b'\n'))
        .map(|b| b.to_ascii_uppercase())
        .collect()
}

fn eq_const_time(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(super) fn sanitize_name(raw: Option<&str>, fallback: &str) -> String {
    let Some(s) = raw else {
        return fallback.to_owned();
    };
    let mut out = String::new();
    let mut last_space = true;
    for ch in s.chars() {
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            if !last_space && out.chars().count() < 24 {
                out.push(' ');
                last_space = true;
            }
        } else if out.chars().count() < 24 {
            out.push(ch);
            last_space = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn derive_client_id(
    name: &str,
    existing: &BTreeMap<String, Peer>,
    seat: usize,
) -> String {
    let mut slug = String::new();
    let mut prev_sep = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if matches!(ch, ' ' | '-' | '_' | '.') && !prev_sep && slug.len() < 24 {
            slug.push('-');
            prev_sep = true;
        }
        if slug.len() >= 24 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty()
        || !slug.as_bytes()[0].is_ascii_alphanumeric()
        || slug == "server"
        || !world::valid_id(&slug)
    {
        slug = format!("player-{}", seat + 1);
    }
    if !existing.contains_key(&slug) {
        return slug;
    }
    for suffix in 2..1000u32 {
        let candidate = format!("{slug}-{suffix}");
        if candidate.len() <= 32 && !existing.contains_key(&candidate) {
            return candidate;
        }
    }
    format!("seat-{}-{}", seat + 1, existing.len() + 1)
}

impl Lobby {
    pub fn new(config: LobbyConfig, n: &Network) -> Self {
        let seat_labels = n.seat_labels();
        let mut names = BTreeMap::new();
        for id in n.room.peers.keys() {
            names.insert(id.clone(), id.clone());
        }
        Self {
            config,
            seat_labels,
            ready: BTreeMap::new(),
            names,
            spectators: Vec::new(),
            next_spec: 1,
            auto_started: false,
            revision: 1,
            last_pushed_revision: 0,
            last_state_fp: String::new(),
            bad_codes: VecDeque::new(),
            successor: None,
            successor_seen: None,
        }
    }

    /// Whether a different standby is reporting to this host right now.
    pub fn has_other_successor(&self, next: &standby::Successor) -> bool {
        self.successor.as_ref().is_some_and(|current| current != next)
            && self
                .successor_seen
                .is_some_and(|seen| seen.elapsed() < standby::RIVAL_WINDOW)
    }
    /// A standby reported in. Players learn of a new or changed successor
    /// through the next roster revision.
    pub fn set_successor(&mut self, next: standby::Successor) {
        self.successor_seen = Some(Instant::now());
        if self.successor.as_ref() != Some(&next) {
            self.successor = Some(next);
            self.bump();
        }
    }

    /// Continue the lobby of the host this standby replaced.
    pub fn adopt(&mut self, adopted: &standby::Adoption) {
        self.names.extend(adopted.names.clone());
        self.ready.extend(adopted.ready.clone());
        self.auto_started = adopted.auto_started;
        // Players reach a new host only after they notice the old one is
        // gone, so give each spectator a minute before its slot is pruned.
        let seen = Instant::now() + standby::RETURN_GRACE;
        for (index, spec) in adopted.spectators.iter().enumerate() {
            self.spectators.push(Spectator {
                id: spec.id.clone(),
                name: spec.name.clone(),
                key: spec.placeholder.clone(),
                synced_tick: None,
                synced_clock: None,
                synced_roster_rev: None,
                last_actors: Actors::new(),
                last_actors_tick: 0,
                projection: relevancy::SeatProjectionState::default(),
                binary_delta: false,
                connected_once: false,
                detached_since: None,
                last_seen: seen,
                adopted: Some(spec.key.clone()),
            });
            self.next_spec = self.next_spec.max(index as u32 + 2);
        }
        for spec in &self.spectators {
            if let Some(n) = spec.id.strip_prefix("spec-").and_then(|n| n.parse::<u32>().ok()) {
                self.next_spec = self.next_spec.max(n + 1);
            }
        }
        self.bump();
    }

    pub fn min_ready(&self, seat_count: usize) -> usize {
        self.config
            .min_ready
            .unwrap_or(seat_count)
            .min(seat_count)
            .max(1)
    }

    pub fn verify_code(&mut self, candidate: Option<&str>) -> std::result::Result<(), HostReply> {
        let now = Instant::now();
        while self
            .bad_codes
            .front()
            .is_some_and(|t| now.duration_since(*t) >= BAD_CODE_WINDOW)
        {
            self.bad_codes.pop_front();
        }
        if self.bad_codes.len() >= MAX_BAD_CODES_PER_WINDOW {
            return Err(HostReply::json(
                429,
                json!({"message":"Too many invalid join code attempts. Wait a moment and try again."}),
            ));
        }
        let Some(expected) = self.config.join_code.as_deref() else {
            return Err(HostReply::json(
                404,
                json!({"message":"This room does not accept join codes."}),
            ));
        };
        let Some(given) = candidate.filter(|s| !s.trim().is_empty() && s.len() <= 64) else {
            self.bad_codes.push_back(now);
            return Err(HostReply::json(
                403,
                json!({"message":"Enter the room join code from your host."}),
            ));
        };
        let expected_norm = normalize_code(expected);
        let given_norm = normalize_code(given);
        if !eq_const_time(&expected_norm, &given_norm) {
            self.bad_codes.push_back(now);
            return Err(HostReply::json(
                403,
                json!({"message":"Invalid room join code."}),
            ));
        }
        Ok(())
    }

    pub fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn has_spectator_key(&self, key: Option<&str>) -> bool {
        let Some(k) = key else {
            return false;
        };
        self.spectators.iter().any(|s| s.key == k)
    }

    pub fn find_spectator_mut(&mut self, key: &str) -> Option<&mut Spectator> {
        self.spectators.iter_mut().find(|s| s.key == key)
    }

    pub fn remove_spectator(&mut self, key: &str) -> Option<Spectator> {
        let idx = self.spectators.iter().position(|s| s.key == key)?;
        let removed = self.spectators.remove(idx);
        self.bump();
        Some(removed)
    }

    pub fn clear_ready(&mut self, client: &str) {
        if self.ready.insert(client.to_owned(), false) == Some(true) {
            self.bump();
        }
    }

    pub fn prune_spectators<T: HostTransport>(&mut self, adapter: &T) {
        let now = Instant::now();
        let push_mode = adapter.supports_push();
        let before = self.spectators.len();
        self.spectators.retain_mut(|spec| {
            if push_mode {
                if adapter.has_subscriber(&spec.key) {
                    spec.connected_once = true;
                    spec.detached_since = None;
                    spec.last_seen = now;
                    true
                } else if spec.connected_once {
                    let since = *spec.detached_since.get_or_insert(now);
                    now.duration_since(since) < WS_SPECTATOR_GRACE
                } else {
                    now.duration_since(spec.last_seen) < WS_SPECTATOR_CONNECT_TIMEOUT
                }
            } else {
                now.duration_since(spec.last_seen) < HTTP_SPECTATOR_IDLE_TIMEOUT
            }
        });
        if self.spectators.len() != before {
            self.bump();
        }
    }

    /// Detect external ownership / reservation expiry / online presence changes
    /// and advance `self.revision` so all connected peers and lobby browsers stay in sync.
    pub fn sync_live_state<T: HostTransport>(&mut self, n: &Network, seats: &[Invitation], adapter: &T) {
        self.prune_spectators(adapter);
        if self
            .successor_seen
            .is_some_and(|seen| seen.elapsed() >= standby::SUCCESSOR_FRESH)
        {
            self.successor = None;
            self.successor_seen = None;
            self.bump();
        }
        // Clear ready state for any client no longer actively seated.
        for (client, is_ready) in self.ready.iter_mut() {
            if *is_ready
                && !n
                    .room
                    .peers
                    .get(client)
                    .is_some_and(|p| p.status.is_none())
            {
                *is_ready = false;
            }
        }
        let seat_fp: Vec<(usize, Option<&str>, Option<u32>, bool, bool)> = (0..n.room.config.seats.len())
            .map(|i| {
                let owner = n.room.peers_at(i);
                let inv = owner.and_then(|p| seats.iter().find(|s| s.client == p.id));
                let online = owner.is_some_and(|p| p.status.is_none())
                    && inv.is_some_and(|s| {
                        if adapter.supports_push() {
                            adapter.has_subscriber(&s.key)
                        } else {
                            s.synced_tick.is_some()
                        }
                    });
                let ready = owner.is_some_and(|p| {
                    p.status.is_none() && self.ready.get(&p.id).copied().unwrap_or(false)
                });
                (
                    i,
                    owner.map(|p| p.id.as_str()),
                    owner.and_then(|p| p.status),
                    online,
                    ready,
                )
            })
            .collect();
        let spec_fp: Vec<(&str, &str, bool)> = self
            .spectators
            .iter()
            .map(|s| {
                let online = if adapter.supports_push() {
                    adapter.has_subscriber(&s.key)
                } else {
                    true
                };
                (s.id.as_str(), s.name.as_str(), online)
            })
            .collect();
        let fp = world::fingerprint(&(seat_fp, spec_fp));
        if self.last_state_fp.is_empty() {
            self.last_state_fp = fp;
        } else if self.last_state_fp != fp {
            self.last_state_fp = fp;
            self.bump();
        }
    }

    pub fn ready_counts(&self, n: &Network) -> (usize, usize, usize, usize, bool) {
        let total = n.room.config.seats.len();
        let mut claimed = 0usize;
        let mut ready = 0usize;
        for i in 0..total {
            if let Some(owner) = n.room.peers_at(i)
                && owner.status.is_none()
            {
                claimed += 1;
                if self.ready.get(&owner.id).copied().unwrap_or(false) {
                    ready += 1;
                }
            }
        }
        let min_ready = self.min_ready(total);
        let all_ready = claimed >= min_ready && ready == claimed;
        (claimed, total.saturating_sub(claimed), ready, min_ready, all_ready)
    }

    pub fn roster_json<T: HostTransport>(
        &self,
        n: &Network,
        seats: &[Invitation],
        adapter: &T,
    ) -> Value {
        let seat_rows: Vec<Value> = n
            .room
            .config
            .seats
            .iter()
            .enumerate()
            .map(|(i, seat)| {
                let owner = n.room.peers_at(i);
                let inv = owner.and_then(|p| seats.iter().find(|s| s.client == p.id));
                let status = match owner {
                    None => "open",
                    Some(p) if p.status.is_some() => "reserved",
                    Some(_) => "claimed",
                };
                let online = owner.is_some_and(|p| p.status.is_none())
                    && inv.is_some_and(|s| {
                        if adapter.supports_push() {
                            adapter.has_subscriber(&s.key)
                        } else {
                            s.synced_tick.is_some()
                        }
                    });
                let is_ready = owner.is_some_and(|p| {
                    p.status.is_none() && self.ready.get(&p.id).copied().unwrap_or(false)
                });
                let name = owner.map(|p| {
                    self.names
                        .get(&p.id)
                        .cloned()
                        .unwrap_or_else(|| p.id.clone())
                });
                let label = self
                    .seat_labels
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| format!("Seat {}", i + 1));
                let visible_entities: Vec<&String> =
                    if n.room.config.mode == ReplicationMode::Projected {
                        let project = n.room.server.run.template();
                        seat.entities
                            .iter()
                            .filter(|eid| {
                                world::network_view::effective_entity_visibility(project, eid)
                                    == world::network_view::Visibility::All
                            })
                            .collect()
                    } else {
                        seat.entities.iter().collect()
                    };
                json!({
                    "seat": i,
                    "label": label,
                    "axes": seat.axes,
                    "entities": visible_entities,
                    "ui": seat.ui,
                    "status": status,
                    "client": owner.map(|p| &p.id),
                    "name": name,
                    "online": online,
                    "ready": is_ready,
                    "reservedUntil": owner.and_then(|p| p.status),
                })
            })
            .collect();
        let spectators: Vec<Value> = self
            .spectators
            .iter()
            .map(|s| {
                let online = if adapter.supports_push() {
                    adapter.has_subscriber(&s.key)
                } else {
                    true
                };
                json!({
                    "id": s.id,
                    "name": s.name,
                    "online": online,
                })
            })
            .collect();
        let (claimed, open, ready_count, min_ready, all_ready) = self.ready_counts(n);
        let mut roster = json!({
            "revision": self.revision,
            "seats": seat_rows,
            "spectators": spectators,
            "maxSpectators": self.config.max_spectators,
            "claimedCount": claimed,
            "openCount": open,
            "readyCount": ready_count,
            "minReady": min_ready,
            "allReady": all_ready,
            "autoStartTicks": self.config.auto_start_ticks,
            "autoStarted": self.auto_started,
            "successor": self.successor,
        });
        // An unattended room says so. Older pages ignore the field.
        if let Some(policy) = &self.config.dedicated {
            roster["dedicated"] = json!({"emptySeconds":policy.empty_seconds,
                "lingerSeconds":policy.linger_seconds});
        }
        roster
    }

    pub fn maybe_auto_start(
        &mut self,
        db: &Db,
        s: &Session,
        n: &Network,
        listener: &str,
    ) -> Result<Option<Value>> {
        let Some(ticks) = self.config.auto_start_ticks else {
            return Ok(None);
        };
        if self.auto_started || n.room.closed || n.room.server.run.state.result.is_some() {
            return Ok(None);
        }
        let (_, _, _, _, all_ready) = self.ready_counts(n);
        if !all_ready {
            return Ok(None);
        }
        if !pace::status(&db.sql, &n.id)?.is_null() {
            return Ok(None);
        }
        let remaining = n.room.server.run.state.limit.saturating_sub(n.room.tick());
        let grant = ticks.min(remaining);
        if grant == 0 {
            return Ok(None);
        }
        let clock = self.play(db, s, n, listener, grant)?;
        self.auto_started = true;
        Ok(Some(clock))
    }
    /// Grant the listener an interval of paced play, as `network.play` does.
    pub fn play(
        &mut self,
        db: &Db,
        s: &Session,
        n: &Network,
        listener: &str,
        ticks: u32,
    ) -> Result<Value> {
        let args = json!({
            "network": n.id,
            "listener": listener,
            "ticks": ticks
        });
        let sql = store::transaction(&db.sql)?;
        store::check_active(&sql, s)?;
        let clock = pace::play(&sql, n, &args)?;
        store::event(
            &sql,
            "network.play",
            &s.actor,
            &json!({
                "session": s.id,
                "network": n.id,
                "clock": clock["id"],
                "target": clock["targetTick"],
                "autoStart": true
            }),
        )?;
        sql.commit()?;
        self.bump();
        Ok(clock)
    }

    pub fn claim_seat<T: HostTransport>(
        &mut self,
        db: &Db,
        s: &Session,
        n: &mut Network,
        seats: &mut Vec<Invitation>,
        adapter: &T,
        data: &Value,
        from_spectator_key: Option<&str>,
    ) -> std::result::Result<(Value, Option<(String, String)>), HostReply> {
        if !self.config.enabled {
            return Err(HostReply::json(
                404,
                json!({"message":"This room does not allow dynamic seat claiming."}),
            ));
        }
        if from_spectator_key.is_none() {
            self.verify_code(data.opt("code"))?;
        }
        if data.get("handshake") != Some(&n.room.config.handshake()) {
            return Err(HostReply::json(
                400,
                json!({"message":"Incompatible build handshake."}),
            ));
        }
        let seat_count = n.room.config.seats.len();
        let requested_seat = if let Some(raw_seat) = data.get("seat") {
            let Some(idx) = raw_seat.as_u64().and_then(|v| usize::try_from(v).ok()) else {
                return Err(HostReply::json(
                    400,
                    json!({"message":"Choose a valid zero-based seat index."}),
                ));
            };
            if idx >= seat_count {
                return Err(HostReply::json(
                    400,
                    json!({"message":"Unknown seat index for this room."}),
                ));
            }
            idx
        } else {
            let Some(open) = (0..seat_count).find(|&i| n.room.peers_at(i).is_none()) else {
                return Err(HostReply::json(
                    409,
                    json!({
                        "message":"All player seats are full. You can still watch as a spectator.",
                        "roster": self.roster_json(n, seats, adapter)
                    }),
                ));
            };
            open
        };

        if n.room.peers_at(requested_seat).is_some() {
            return Err(HostReply::json(
                409,
                json!({
                    "message":"That seat is already taken. Choose another seat.",
                    "roster": self.roster_json(n, seats, adapter)
                }),
            ));
        }

        let spec_name = from_spectator_key.and_then(|k| {
            self.spectators
                .iter()
                .find(|sp| sp.key == k)
                .map(|sp| sp.name.clone())
        });
        let fallback_name = spec_name
            .as_deref()
            .unwrap_or_else(|| {
                self.seat_labels
                    .get(requested_seat)
                    .map(String::as_str)
                    .unwrap_or("Player")
            });
        let display_name = sanitize_name(data.opt("name"), fallback_name);

        let client_id = if let Some(explicit) = data.opt("client").filter(|s| !s.is_empty()) {
            if !world::valid_id(explicit) || explicit == "server" {
                return Err(HostReply::json(
                    400,
                    json!({"message":"Invalid client identifier."}),
                ));
            }
            if n.room.peers.contains_key(explicit) {
                derive_client_id(explicit, &n.room.peers, requested_seat)
            } else {
                explicit.to_owned()
            }
        } else {
            derive_client_id(&display_name, &n.room.peers, requested_seat)
        };

        let req_key = match store::token(&db.sql, "claim") {
            Ok(t) => format!("network/{}/lobby/{}", n.id, t),
            Err(e) => {
                return Err(HostReply::json(
                    500,
                    json!({"message": format!("could not mint claim key: {e}")}),
                ));
            }
        };
        let join_args = json!({
            "session": s.id,
            "network": n.id,
            "client": client_id,
            "seat": requested_seat,
            "handshake": n.room.config.handshake(),
            "requestKey": req_key
        });
        let info = match n.submit(db, s, "network.join", &join_args) {
            Ok(v) => v,
            Err(e) => {
                return Err(HostReply::json(
                    409,
                    json!({
                        "message": e.to_string(),
                        "roster": self.roster_json(n, seats, adapter)
                    }),
                ));
            }
        };
        let key = match store::token(&db.sql, "peer") {
            Ok(k) => k,
            Err(e) => {
                return Err(HostReply::json(
                    500,
                    json!({"message": format!("could not mint invitation: {e}")}),
                ));
            }
        };
        let generation = info.int("generation", 1).unwrap_or(1);
        seats.push(Invitation {
            client: client_id.clone(),
            generation,
            key: key.clone(),
            adopted: None,
            retry: None,
            synced_tick: None,
            synced_clock: None,
            synced_roster_rev: None,
            binary_delta: false,
        });
        self.names.insert(client_id.clone(), display_name.clone());
        self.ready.insert(client_id.clone(), false);

        let rotated = if let Some(old_spec_key) = from_spectator_key {
            let _ = self.remove_spectator(old_spec_key);
            Some((old_spec_key.to_owned(), key.clone()))
        } else {
            None
        };
        self.bump();
        let roster = self.roster_json(n, seats, adapter);
        let clock = pace::status(&db.sql, &n.id).unwrap_or(Value::Null);
        Ok((
            json!({
                "role": "player",
                "spectator": false,
                "client": client_id,
                "name": display_name,
                "seat": requested_seat,
                "generation": generation,
                "invitation": key,
                "handshake": n.room.config.handshake(),
                "clock": clock,
                "roster": roster
            }),
            rotated,
        ))
    }

    pub fn join_spectator<T: HostTransport>(
        &mut self,
        db: &Db,
        n: &Network,
        seats: &[Invitation],
        adapter: &T,
        data: &Value,
    ) -> std::result::Result<Value, HostReply> {
        if !self.config.enabled || self.config.max_spectators == 0 {
            return Err(HostReply::json(
                404,
                json!({"message":"Spectating is not enabled for this room."}),
            ));
        }
        self.verify_code(data.opt("code"))?;
        if data.get("handshake") != Some(&n.room.config.handshake()) {
            return Err(HostReply::json(
                400,
                json!({"message":"Incompatible build handshake."}),
            ));
        }
        self.prune_spectators(adapter);
        if self.spectators.len() >= self.config.max_spectators {
            return Err(HostReply::json(
                409,
                json!({
                    "message":"Spectator slots are full.",
                    "roster": self.roster_json(n, seats, adapter)
                }),
            ));
        }
        let num = self.next_spec;
        self.next_spec += 1;
        let id = format!("spec-{num}");
        let default_name = format!("Spectator {num}");
        let name = sanitize_name(data.opt("name"), &default_name);
        let key = match store::token(&db.sql, "spec") {
            Ok(k) => k,
            Err(e) => {
                return Err(HostReply::json(
                    500,
                    json!({"message": format!("could not mint spectator token: {e}")}),
                ));
            }
        };
        let actors = Interest::default().collect(&n.room.server.run.state, &Seat::default());
        self.spectators.push(Spectator {
            id: id.clone(),
            name: name.clone(),
            key: key.clone(),
            synced_tick: None,
            synced_clock: None,
            synced_roster_rev: None,
            last_actors: actors,
            last_actors_tick: n.room.tick(),
            connected_once: false,
            detached_since: None,
            last_seen: Instant::now(),
            adopted: None,
            projection: relevancy::SeatProjectionState::default(),
            binary_delta: false,
        });
        self.bump();
        let roster = self.roster_json(n, seats, adapter);
        let clock = pace::status(&db.sql, &n.id).unwrap_or(Value::Null);
        Ok(json!({
            "role": "spectator",
            "spectator": true,
            "client": id,
            "name": name,
            "seat": Value::Null,
            "generation": 1,
            "invitation": key,
            "handshake": n.room.config.handshake(),
            "clock": clock,
            "roster": roster
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unattended_room_keeps_its_clock_running_and_closes_itself() {
        let policy = Dedicated {
            interval_ticks: 600,
            empty_seconds: 20,
            linger_seconds: 5,
        };
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let standing = |started, clock, online| Standing {
            started,
            over: false,
            clock,
            remaining: 9000,
            online,
            lifetime: 3000,
        };
        let mut watch = Watch::default();

        // The lobby waits for players as long as the listener lives, with
        // nobody connected and no clock.
        assert_eq!(watch.next(&policy, standing(false, None, 0), at(0)), Unattended::Wait);
        assert_eq!(watch.next(&policy, standing(false, None, 0), at(900)), Unattended::Wait);

        // A started match gets the next interval when one finishes, and
        // only then. A pause by an operator holds.
        for clock in ["queued", "running", "paused", "expired"] {
            let next = watch.next(&policy, standing(true, Some(clock), 2), at(901));
            assert_eq!(next, Unattended::Wait, "{clock}");
        }
        assert_eq!(
            watch.next(&policy, standing(true, Some("finished"), 2), at(902)),
            Unattended::Play(600)
        );
        // The interval never passes the game's tick limit or the
        // listener's own deadline.
        let near_limit = Standing {
            remaining: 45,
            ..standing(true, Some("finished"), 2)
        };
        assert_eq!(watch.next(&policy, near_limit, at(903)), Unattended::Play(45));
        let near_deadline = Standing {
            lifetime: 8,
            ..standing(true, Some("finished"), 2)
        };
        assert_eq!(watch.next(&policy, near_deadline, at(903)), Unattended::Play(300));
        let at_deadline = Standing {
            lifetime: 3,
            ..standing(true, Some("finished"), 2)
        };
        assert_eq!(watch.next(&policy, at_deadline, at(903)), Unattended::Wait);

        // The match goes on while everyone is away, for a while. A player
        // who comes back starts that time again.
        assert_eq!(
            watch.next(&policy, standing(true, Some("finished"), 0), at(910)),
            Unattended::Play(600)
        );
        assert_eq!(watch.next(&policy, standing(true, Some("running"), 0), at(929)), Unattended::Wait);
        assert_eq!(watch.next(&policy, standing(true, Some("running"), 1), at(929)), Unattended::Wait);
        assert_eq!(watch.next(&policy, standing(true, Some("running"), 0), at(940)), Unattended::Wait);
        assert_eq!(watch.next(&policy, standing(true, Some("running"), 0), at(959)), Unattended::Wait);
        assert_eq!(
            watch.next(&policy, standing(true, Some("running"), 0), at(960)),
            Unattended::Close("empty")
        );

        // A finished game stays readable for the linger time, then closes,
        // whoever is still connected.
        let mut watch = Watch::default();
        let over = || Standing {
            over: true,
            remaining: 0,
            ..standing(true, Some("finished"), 2)
        };
        assert_eq!(watch.next(&policy, over(), at(1000)), Unattended::Wait);
        assert_eq!(watch.next(&policy, over(), at(1004)), Unattended::Wait);
        assert_eq!(watch.next(&policy, over(), at(1005)), Unattended::Close("ended"));

        // A clock that failed, as on a full journal, is not granted again.
        let mut watch = Watch::default();
        assert_eq!(watch.next(&policy, standing(true, Some("failed"), 2), at(0)), Unattended::Wait);
        assert_eq!(
            watch.next(&policy, standing(true, Some("failed"), 2), at(5)),
            Unattended::Close("stopped")
        );

        // A standby reads the policy with the rest of the lobby settings,
        // and settings written before it existed still load.
        let config = LobbyConfig {
            enabled: true,
            dedicated: Some(policy.clone()),
            ..Default::default()
        };
        let copy: LobbyConfig = serde_json::from_value(json!(config)).unwrap();
        assert_eq!(copy.dedicated, Some(policy));
        let old: LobbyConfig = serde_json::from_value(json!({"enabled":true,"join_code":null,
            "max_spectators":0,"auto_start_ticks":null,"min_ready":null}))
        .unwrap();
        assert_eq!(old.dedicated, None);
    }

    #[test]
    fn join_code_generation_validation_and_normalization() {
        let code = generate_join_code();
        assert_eq!(code.len(), 9);
        assert_eq!(code.as_bytes()[4], b'-');
        assert_eq!(validate_join_code(&code).unwrap(), code);
        assert_eq!(validate_join_code(" abcd-ef23 ").unwrap(), "ABCD-EF23");
        assert!(validate_join_code("ab").is_err());
        assert!(validate_join_code("----").is_err());
        assert!(validate_join_code("bad code!").is_err());

        let expected = normalize_code(&code);
        let lowered_no_dash = normalize_code(&code.replace('-', "").to_ascii_lowercase());
        assert!(eq_const_time(&expected, &lowered_no_dash));
        assert!(!eq_const_time(&expected, &normalize_code("ZZZZ-ZZZZ")));
    }

    #[test]
    fn display_name_sanitization_and_client_id_derivation() {
        assert_eq!(sanitize_name(Some("  Alice\t\n  Smith  "), "Fallback"), "Alice Smith");
        assert_eq!(sanitize_name(Some("   \x07  "), "Seat 1"), "Seat 1");
        assert_eq!(sanitize_name(None, "Seat 1"), "Seat 1");
        let long = "a".repeat(40);
        assert_eq!(sanitize_name(Some(&long), "x").len(), 24);

        let empty = BTreeMap::new();
        assert_eq!(derive_client_id("Alice Smith!", &empty, 0), "alice-smith");
        assert_eq!(derive_client_id("server", &empty, 1), "player-2");
        assert_eq!(derive_client_id("🚀", &empty, 2), "player-3");
    }
}
