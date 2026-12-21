use super::*;

/// A seat index travels as a JSON number and as `Command.seat: u8`, so seats
/// `0..=253` (`MAX_SEATS = 254`) sit strictly below `world::PLAYER_NONE = 255`.
/// High seat counts pair with versioned per-seat compact input records (up to
/// 254 seats / 2048 active axes), optional host diagnostic replicas, and
/// scaled WebSocket/relay/WebTransport session limits.
pub const MAX_SEATS: usize = 254;
/// Rooms of up to this many seats keep the journal and client-history
/// budgets that rooms had before larger rooms existed.
const BASE_SEATS: usize = 8;
/// Rooms larger than this default to `diagnostics: "off"` so the authority
/// steps 1 simulation per tick instead of 2N + 1.
pub(super) const DIAGNOSTICS_AUTO_OFF_SEATS: usize = 16;
pub(super) const DEFAULT_DIAGNOSTICS_SAMPLE: usize = 4;
pub(super) const DEFAULT_CHECKPOINT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ReplicationMode {
    /// Deterministic lockstep/rollback (`engine-local-v1`), 100% compatible with v1 recordings.
    #[default]
    Lockstep,
    /// Server-Projected Replication: per-seat visibility redaction,
    /// spatial relevancy, dormancy, priority byte budgets & parent-before-child deltas.
    Projected,
}

impl ReplicationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lockstep => "lockstep",
            Self::Projected => "projected",
        }
    }
    fn is_default(&self) -> bool {
        *self == Self::Lockstep
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum DiagnosticsMode {
    /// Step confirmed + predicted replicas for every connected seat (classic default for <= 16 seats).
    #[default]
    All,
    /// Step diagnostic replicas only for the first `diagnostics_sample` seats.
    Sampled,
    /// Step ONLY the 1 authoritative simulation per tick (default for `pe host`, rooms > 16 seats, and projected mode).
    Off,
}

impl DiagnosticsMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Sampled => "sampled",
            Self::Off => "off",
        }
    }
    fn is_default(&self) -> bool {
        *self == Self::All
    }
}

fn is_false(v: &bool) -> bool {
    !*v
}
fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}
fn default_diagnostics_sample() -> usize {
    DEFAULT_DIAGNOSTICS_SAMPLE
}
fn is_default_sample(v: &usize) -> bool {
    *v == DEFAULT_DIAGNOSTICS_SAMPLE
}

#[derive(Clone, Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Seat {
    pub axes: Vec<String>,
    pub entities: Vec<String>,
    pub ui: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    pub build: String,
    pub revision: String,
    pub seal: String,
    pub simulation: String,
    pub seed: u32,
    pub seats: Vec<Seat>,
    // Older room journals retain their original numeric spellings.
    #[serde(default)]
    pub portable_inputs: bool,
    pub snapshot_ticks: u32,
    pub max_prediction: u32,
    pub grace_ticks: u32,
    pub lag_ticks: u32,
    pub link: Impairment,
    #[serde(default, skip_serializing_if = "ReplicationMode::is_default")]
    pub mode: ReplicationMode,
    #[serde(default, skip_serializing_if = "DiagnosticsMode::is_default")]
    pub diagnostics: DiagnosticsMode,
    #[serde(
        default = "default_diagnostics_sample",
        skip_serializing_if = "is_default_sample"
    )]
    pub diagnostics_sample: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relevancy: Option<world::network_view::RelevancyConfig>,
    /// When true, authority composes versioned v2 per-seat compact input records
    /// lifting the shared 48-axis ceiling to 254 seats / 2048 axes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub compact_inputs: bool,
    /// Enable periodic verified checkpoint compaction in the room journal so
    /// long or high-seat matches never stall at the 8 MiB journal blob ceiling.
    #[serde(default, skip_serializing_if = "is_false")]
    pub checkpoint_journal: bool,
    /// Retain compressed archived inputs across journal checkpoints so
    /// `network.recording` can still export the full match from tick 0.
    #[serde(default, skip_serializing_if = "is_false")]
    pub retain_recording: bool,
    /// Optional byte threshold that triggers journal checkpoint compaction (0 = default 4 MiB).
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub checkpoint_bytes: usize,
    /// Optional op-count threshold that triggers journal checkpoint compaction (0 = journal_operations()).
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub checkpoint_ops: usize,
    /// Optional spatial shard ID this room serves in a multi-host sharded world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard_id: Option<String>,
    /// Optional explicit spatial shard topology override (falls back to `game.play.network.shards`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard_topology: Option<world::network_view::ShardTopology>,
    /// Optional HMAC-SHA256 shared secret authenticating cross-shard actor handoff tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard_secret: Option<String>,
}

pub(super) struct Source {
    pub project: Project,
    pub code: Vec<u8>,
    pub seal: String,
}
impl Source {
    pub fn read(db: &Db, build: &str, verify_media: bool) -> Result<Self> {
        if verify_media {
            pack::verify(&jobs::locate(db, build)?)?;
        }
        let (project, code, seal) = jobs::simulation(db, build)?;
        Ok(Self {
            project,
            code,
            seal,
        })
    }
    pub fn run(&self, seed: u32) -> Result<Run> {
        let seat = if self.project.game.armies.is_empty() {
            0
        } else {
            world::PLAYER_NONE
        };
        project::run(&self.project, &self.code, seed, seat)
    }
}
impl Config {
    pub fn create(db: &Db, s: &Session, a: &Value, source: &Source) -> Result<Self> {
        let seed = a.int("seed", source.project.game.seed)?;
        let run = source.run(seed)?;
        let battle = run.state.sides > 0;
        let mode: ReplicationMode = a
            .get("mode")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .context("mode must be \"lockstep\" or \"projected\"")?
            .unwrap_or(ReplicationMode::Lockstep);
        let explicit_compact = a.flag("compactInputs");
        let mut seats: Vec<Seat> = if let Some(v) = a.get("seats") {
            serde_json::from_value(v.clone())?
        } else if battle {
            (0..run.state.sides)
                .map(|n| Seat {
                    entities: run
                        .state
                        .groups
                        .iter()
                        .filter(|g| g.owner as usize == n)
                        .map(|g| g.id.clone())
                        .collect(),
                    ..Seat::default()
                })
                .collect()
        } else if let Some(play) = &source.project.game.play {
            // Share the checked authoring map with the player. The sealed
            // interface can override game.play.controls, and a movement
            // map with no explicit move flag still binds WASD.
            let build = jobs::locate(db, a.text("build")?)?;
            let data = fs::read(project::local(&build, "manifest.json")?)?;
            ensure!(pack::sha(&data) == source.seal, "network manifest changed");
            let m: Value = serde_json::from_slice(&data)?;
            let layout = m["presentation"]
                .get("controls")
                .filter(|x| !x.is_null())
                .unwrap_or(&play.controls);
            let resolved =
                interface::controls::resolve(layout, &json!({})).map_err(anyhow::Error::msg)?;
            let axes = resolved["bindings"]
                .as_array()
                .context("invalid control map")?
                .iter()
                .filter_map(|binding| binding.opt("id").map(str::to_owned))
                .collect::<BTreeSet<_>>();
            vec![Seat {
                axes: axes.into_iter().collect(),
                ui: true,
                ..Seat::default()
            }]
        } else {
            vec![Seat::default()]
        };
        seat_count(seats.len())?;
        if battle {
            ensure!(seats.len() == run.state.sides, "use one seat per army");
            for (idx, seat) in seats.iter_mut().enumerate() {
                let ids = run
                    .state
                    .groups
                    .iter()
                    .filter(|g| g.owner as usize == idx)
                    .map(|g| g.id.clone())
                    .collect::<Vec<_>>();
                ensure!(
                    seat.entities.is_empty() || seat.entities == ids,
                    "army ownership comes from the sealed build"
                );
                seat.entities = ids;
            }
        }
        if run.state.walker.is_some() {
            ensure!(seats.len() == 1, "the authored walker has one seat");
        }
        let compact_inputs =
            validate_seats_with_mode(&seats, &run.state, mode, explicit_compact)?;
        let diagnostics: DiagnosticsMode = if let Some(v) = a.get("diagnostics") {
            serde_json::from_value(v.clone())
                .context("diagnostics must be \"off\", \"sampled\", or \"all\"")?
        } else if seats.len() > DIAGNOSTICS_AUTO_OFF_SEATS || mode == ReplicationMode::Projected {
            DiagnosticsMode::Off
        } else {
            DiagnosticsMode::All
        };
        let diagnostics_sample = a.int("diagnosticsSample", DEFAULT_DIAGNOSTICS_SAMPLE as u32)? as usize;
        ensure!(
            (1..=16).contains(&diagnostics_sample),
            "diagnosticsSample must be 1–16"
        );
        let relevancy: Option<world::network_view::RelevancyConfig> = a
            .get("relevancy")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?;
        if let Some(rel) = &relevancy {
            sim(rel.validate())?;
        }
        let checkpoint_journal = a
            .get("checkpointJournal")
            .and_then(Value::as_bool)
            .unwrap_or(seats.len() > DIAGNOSTICS_AUTO_OFF_SEATS || mode == ReplicationMode::Projected);
        let retain_recording = a
            .get("retainRecording")
            .and_then(Value::as_bool)
            .unwrap_or(mode == ReplicationMode::Lockstep && seats.len() <= DIAGNOSTICS_AUTO_OFF_SEATS);
        let checkpoint_bytes = a.int("checkpointBytes", 0)? as usize;
        ensure!(
            checkpoint_bytes == 0 || (4096..=6 * 1024 * 1024).contains(&checkpoint_bytes),
            "checkpointBytes must be 0 or 4096–6291456"
        );
        let checkpoint_ops = a.int("checkpointOps", 0)? as usize;
        ensure!(
            checkpoint_ops <= 400_000,
            "checkpointOps must be 0–400000"
        );
        let bounded = |name: &str, default, lo, hi| -> Result<u32> {
            let n = a.int(name, default)?;
            ensure!((lo..=hi).contains(&n), "{name} must be {lo}–{hi} ticks");
            Ok(n)
        };
        let link: Impairment = a
            .get("link")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        link.validate()?;
        let shard_id = a
            .opt("shardId")
            .map(|id| {
                ensure!(world::valid_id(id), "invalid shardId {id:?}");
                Ok::<_, anyhow::Error>(id.to_owned())
            })
            .transpose()?;
        let shard_topology: Option<world::network_view::ShardTopology> = a
            .get("shards")
            .or_else(|| a.get("shardTopology"))
            .cloned()
            .map(serde_json::from_value)
            .transpose()?;
        if let Some(topo) = &shard_topology {
            sim(topo.validate())?;
        }
        let shard_secret = a
            .opt("shardSecret")
            .map(|s| {
                ensure!(
                    (16..=256).contains(&s.len()),
                    "shardSecret must be 16 to 256 bytes"
                );
                Ok::<_, anyhow::Error>(s.to_owned())
            })
            .transpose()?;
        if let Some(sid) = &shard_id {
            let eff_topo = shard_topology.as_ref().or_else(|| {
                source
                    .project
                    .game
                    .play
                    .as_ref()
                    .and_then(|p| p.network.as_ref())
                    .and_then(|n| n.shards.as_ref())
            });
            if let Some(topo) = eff_topo {
                ensure!(
                    topo.region(sid).is_some(),
                    "shardId {sid:?} is not defined in shard topology"
                );
            }
        }
        Ok(Self {
            build: a.text("build")?.into(),
            revision: runner::resolve(db, s, a)?,
            simulation: run.simulation,
            seal: source.seal.clone(),
            seed,
            seats,
            portable_inputs: true,
            snapshot_ticks: bounded("snapshotTicks", 3, 1, 60)?,
            max_prediction: bounded("maxPrediction", 12, 1, 120)?,
            grace_ticks: bounded("graceTicks", 180, 1, 1800)?,
            lag_ticks: bounded("lagTicks", 24, 0, 120)?,
            link,
            mode,
            diagnostics,
            diagnostics_sample,
            relevancy,
            compact_inputs,
            checkpoint_journal,
            retain_recording,
            checkpoint_bytes,
            checkpoint_ops,
            shard_id,
            shard_topology,
            shard_secret,
        })
    }
    /// Client IDs a room remembers, connected or not: four per seat, and
    /// never fewer than the 32 that every room had at eight seats.
    pub fn client_history(&self) -> usize {
        (self.seats.len() * 4).max(BASE_SEATS * 4)
    }
    /// Journal operations a room accepts before compaction (or ceiling when checkpointing is off).
    pub fn journal_operations(&self) -> usize {
        10_000 * self.seats.len().div_ceil(BASE_SEATS).max(1)
    }
    pub fn effective_checkpoint_bytes(&self) -> usize {
        if self.checkpoint_bytes > 0 {
            self.checkpoint_bytes
        } else {
            DEFAULT_CHECKPOINT_BYTES
        }
    }
    pub fn effective_checkpoint_ops(&self) -> usize {
        if self.checkpoint_ops > 0 {
            self.checkpoint_ops
        } else {
            self.journal_operations()
        }
    }
    /// Whether the host should allocate confirmed+predicted diagnostic replicas for this seat index.
    pub fn has_diagnostic_replica(&self, seat: usize, active_replica_count: usize) -> bool {
        if self.mode == ReplicationMode::Projected {
            return false;
        }
        match self.diagnostics {
            DiagnosticsMode::Off => false,
            DiagnosticsMode::All => true,
            DiagnosticsMode::Sampled => {
                seat < self.diagnostics_sample && active_replica_count < self.diagnostics_sample
            }
        }
    }
    pub fn handshake(&self) -> Value {
        let mut hs = json!({
            "protocol": PROTOCOL,
            "version": world::ENGINE_API,
            "simulation": self.simulation,
            "build": self.build,
            "manifestSha256": self.seal,
            "tickRate": world::HZ
        });
        if self.mode == ReplicationMode::Projected {
            hs["mode"] = json!("projected");
        }
        hs
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Interest {
    pub entity: Option<String>,
    pub center: Option<[f32; 3]>,
    pub radius: Option<f32>,
    pub ids: Vec<String>,
}
impl Interest {
    pub fn validate(&self, state: &State) -> Result<()> {
        ensure!(
            !(self.entity.is_some() && self.center.is_some()),
            "use an interest entity or point"
        );
        if let Some(id) = &self.entity {
            ensure!(pose(state, id).is_some(), "unknown interest anchor {id}");
        }
        if let Some(data) = self.center {
            ensure!(
                data.iter().all(|v| v.abs() <= 100000.),
                "invalid interest center"
            );
        }
        if let Some(r) = self.radius {
            ensure!(
                r.is_finite()
                    && r > 0.
                    && r <= 100000.
                    && (self.entity.is_some() || self.center.is_some()),
                "interest radius requires a center or entity"
            );
        }
        ensure!(
            self.ids.len() <= 512 && self.ids.iter().all(|id| world::valid_id(id)),
            "invalid explicit interest IDs"
        );
        Ok(())
    }
    pub fn collect(&self, state: &State, seat: &Seat) -> Actors {
        let center = self
            .entity
            .as_deref()
            .and_then(|id| pose(state, id))
            .map(|v| v.at)
            .or(self.center);
        let mut out = BTreeMap::new();
        let mut add = |id: &str, p: Actor| {
            if !seat.entities.iter().any(|x| x == id) {
                if !self.ids.is_empty() && !self.ids.iter().any(|x| x == id) {
                    return;
                }
                if let Some(r) = self.radius
                    && !center.is_some_and(|c| distance(c, p.at) <= r)
                {
                    return;
                }
            }
            out.insert(id.into(), p);
        };
        if let Some(play) = &state.play {
            for (id, obj) in &play.poses {
                if obj.visible {
                    add(id, Actor::from(obj));
                }
            }
        }
        for g in &state.groups {
            add(&g.id, Actor::xz(g.center));
        }
        for (i, u) in state.units.iter().enumerate() {
            let g = &state.groups[u.group];
            add(&format!("{}-{:02}", g.id, i - g.first), Actor::xz(u.p));
        }
        if let Some(w) = &state.walker {
            add("player", Actor::xz(w.p));
        }
        out
    }
}
pub(super) type Actors = BTreeMap<String, Actor>;
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct Actor {
    pub at: [f32; 3],
    pub rotation: [f32; 4],
}
impl Actor {
    pub fn xz(p: world::Pos) -> Self {
        let [x, z] = p.xy();
        Self {
            at: [x, 0., z],
            rotation: [0., 0., 0., 1.],
        }
    }
    pub fn blend(&self, to: &Self, t: f32) -> Self {
        let a = glam::Quat::from_array(self.rotation);
        let b = glam::Quat::from_array(to.rotation);
        let point = glam::Vec3::from_array(self.at).lerp(to.at.into(), t);
        Self {
            at: point.to_array(),
            rotation: a.slerp(b, t).to_array(),
        }
    }
}
impl From<&world::Presentation> for Actor {
    fn from(p: &world::Presentation) -> Self {
        Self {
            at: p.translation,
            rotation: p.rotation,
        }
    }
}
pub(super) fn seat_count(seats: usize) -> Result<()> {
    ensure!(
        (1..=MAX_SEATS).contains(&seats),
        "assign one to {MAX_SEATS} seats"
    );
    Ok(())
}
#[allow(dead_code)]
pub(super) fn validate_seats(seats: &[Seat], state: &State) -> Result<()> {
    validate_seats_with_mode(seats, state, ReplicationMode::Lockstep, false)?;
    Ok(())
}
pub(super) fn validate_seats_with_mode(
    seats: &[Seat],
    state: &State,
    mode: ReplicationMode,
    explicit_compact: bool,
) -> Result<bool> {
    seat_count(seats.len())?;
    let allow_shared_names = explicit_compact || mode == ReplicationMode::Projected;
    let mut global_axes = BTreeSet::new();
    let mut total_axes = 0usize;
    let mut owners = BTreeSet::new();
    let mut ui = false;
    for seat in seats {
        ensure!(
            seat.entities.len() <= 512,
            "at most 512 interest anchors per seat"
        );
        ensure!(
            state.play.is_some() || seat.axes.is_empty() && !seat.ui,
            "axes and UI belong to scripted scenes"
        );
        if let Some(team) = &seat.team {
            ensure!(world::valid_id(team), "invalid seat team {team:?}");
        }
        ensure!(
            seat.axes.len() <= world::network_view::MAX_SEAT_AXES,
            "at most {} axes per seat",
            world::network_view::MAX_SEAT_AXES
        );
        if seat.ui {
            ui = true;
        }
        let mut seat_axes = BTreeSet::new();
        for axis in &seat.axes {
            ensure!(
                world::valid_id(axis)
                    && !matches!(axis.as_str(), "uiEvents" | "params" | "triggers" | "v" | "seats")
                    && seat_axes.insert(axis),
                "invalid or multiply assigned axis {axis}"
            );
            if !allow_shared_names {
                ensure!(
                    global_axes.insert(axis),
                    "invalid or multiply assigned axis {axis}"
                );
            }
            total_axes += 1;
        }
        for id in &seat.entities {
            ensure!(
                world::valid_id(id) && owners.insert(id),
                "invalid or multiply owned entity {id}"
            );
            ensure!(pose(state, id).is_some(), "unknown network entity {id}");
        }
    }
    let needs_compact = allow_shared_names
        || total_axes + usize::from(ui) > world::network_view::MAX_V1_FIELDS;
    ensure!(
        total_axes <= world::network_view::MAX_TOTAL_AXES,
        "at most {} control fields across all seats",
        world::network_view::MAX_TOTAL_AXES
    );
    Ok(needs_compact)
}
pub(super) fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    glam::Vec3::from_array(a).distance(b.into())
}
pub(super) fn pose(state: &State, id: &str) -> Option<Actor> {
    if let Some(play) = &state.play {
        return play.poses.get(id).map(Actor::from);
    }
    if id == "player"
        && let Some(w) = &state.walker
    {
        return Some(Actor::xz(w.p));
    }
    if let Some(g) = state.groups.iter().find(|g| g.id == id) {
        return Some(Actor::xz(g.center));
    }
    let (group, index) = id.rsplit_once('-')?;
    let g = state.groups.iter().find(|g| g.id == group)?;
    let n = index.parse::<usize>().ok()?;
    if n >= g.count {
        return None;
    }
    state.units.get(g.first + n).map(|u| Actor::xz(u.p))
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn seat_scaling_to_254_preserves_legacy_budgets_and_rejects_player_none() {
        assert_eq!(MAX_SEATS, 254);
        assert!(MAX_SEATS < usize::from(world::PLAYER_NONE));
        assert!(seat_count(1).is_ok());
        assert!(seat_count(64).is_ok());
        assert!(seat_count(200).is_ok());
        assert!(seat_count(254).is_ok());
        assert!(seat_count(0).is_err());
        assert!(seat_count(255).is_err());

        let source = scripted_source(AXIS_SCRIPT);
        let state = source.run(7).unwrap().state;

        // Validate 254 seats with unique axes AND shared axes (projected mode).
        let unique_254 = axis_seats(254);
        assert_eq!(
            validate_seats_with_mode(&unique_254, &state, ReplicationMode::Lockstep, false).unwrap(),
            true
        );
        let shared_254: Vec<Seat> = (0..254)
            .map(|_| Seat {
                axes: vec!["moveX".into(), "moveY".into(), "jump".into()],
                entities: vec![],
                ui: false,
                team: None,
            })
            .collect();
        assert_eq!(
            validate_seats_with_mode(&shared_254, &state, ReplicationMode::Projected, false)
                .unwrap(),
            true
        );
        // Rejects 255 seats (PLAYER_NONE collision) and > 2048 total axes.
        assert!(
            validate_seats_with_mode(&axis_seats(255), &state, ReplicationMode::Projected, false)
                .is_err()
        );
        let too_many_axes: Vec<Seat> = (0..254)
            .map(|_| Seat {
                axes: (0..9).map(|k| format!("ax{k}")).collect(),
                entities: vec![],
                ui: false,
                team: None,
            })
            .collect();
        assert!(
            validate_seats_with_mode(&too_many_axes, &state, ReplicationMode::Projected, false)
                .is_err()
        );

        // Verify backwards-compatible budgets for <= 8 & <= 64 seats and clean scaling up to 254.
        for (seats, history, ops) in [
            (1, 32, 10_000),
            (8, 32, 10_000),
            (9, 36, 20_000),
            (16, 64, 20_000),
            (64, 256, 80_000),
            (200, 800, 250_000),
            (254, 1016, 320_000),
        ] {
            let cfg = scripted_config(&source, axis_seats(seats));
            assert_eq!(cfg.client_history(), history, "{seats} seats client_history");
            assert_eq!(cfg.journal_operations(), ops, "{seats} seats journal_operations");
            assert_eq!(cfg.effective_checkpoint_ops(), ops, "{seats} seats checkpoint_ops");
        }
    }
}
