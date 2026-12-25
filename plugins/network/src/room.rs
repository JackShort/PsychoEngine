use super::*;

#[derive(Clone, Debug)]
pub(super) struct ProjectedSyncRequest {
    pub client_id: String,
    pub generation: u32,
    pub after: Option<u32>,
    pub known: Option<String>,
}

pub(super) struct Room {
    pub config: Config,
    pub server: Authority,
    pub peers: BTreeMap<String, Peer>,
    pub clock: u32,
    pub trace: Trace,
    pub interventions: u32,
    pub closed: bool,
    /// Quantize-once shared dirty tick slab (`O(dirty objects)` per tick).
    pub slab: slab::TickSlab,
    /// Cached spatial hash grid for `slab.tick` (used in `mode: "projected"`).
    pub grid: Option<relevancy::SpatialGrid>,
    /// Multi-host spatial cell sharding runtime (inert when `config.shard_id == None`).
    pub shard: shard::ShardRuntime,
    /// Deterministic live room hot-patching coordinator (inert until a patch is scheduled).
    pub hotpatches: hotpatch::HotPatchRuntime,
}
impl Room {
    pub fn new(config: Config, source: &Source) -> Result<Self> {
        let run = source.run(config.seed)?;
        ensure!(
            run.simulation == config.simulation && config.seal == source.seal,
            "network build or simulation changed"
        );
        let mut slab = slab::TickSlab::new(&source.project);
        slab.capture(run.state.tick, &run.state, &source.project);
        let grid = (config.mode == ReplicationMode::Projected).then(|| {
            let cell = Self::cell_size(&config, &source.project);
            relevancy::SpatialGrid::build(&slab, cell)
        });
        let shard = shard::ShardRuntime::from_config(&config);
        Ok(Self {
            config,
            server: Authority::new(run),
            peers: BTreeMap::new(),
            clock: 0,
            trace: Trace::default(),
            interventions: 0,
            closed: false,
            slab,
            grid,
            shard,
            hotpatches: hotpatch::HotPatchRuntime::default(),
        })
    }
    pub fn effective_shard_topology(&self) -> Option<&world::network_view::ShardTopology> {
        self.config.shard_topology.as_ref().or_else(|| {
            self.server
                .run
                .template()
                .game
                .play
                .as_ref()
                .and_then(|p| p.network.as_ref())
                .and_then(|n| n.shards.as_ref())
        })
    }
    pub fn active_replica_count_pub(&self) -> usize {
        self.active_replica_count()
    }
    fn cell_size(config: &Config, project: &Project) -> f32 {
        config
            .relevancy
            .as_ref()
            .or_else(|| {
                project
                    .game
                    .play
                    .as_ref()
                    .and_then(|p| p.network.as_ref())
                    .and_then(|n| n.relevancy.as_ref())
            })
            .map_or(32.0, |r| r.cell_size)
    }
    pub fn recapture_slab(&mut self) {
        let project = self.server.run.template();
        self.slab
            .capture(self.server.run.state.tick, &self.server.run.state, project);
        let ghosts = self.shard.all_ghosts();
        if !ghosts.is_empty() {
            self.slab.capture_ghosts(&ghosts);
        }
        if self.config.mode == ReplicationMode::Projected {
            let cell = Self::cell_size(&self.config, project);
            self.grid = Some(relevancy::SpatialGrid::build(&self.slab, cell));
        }
    }
    pub fn tick(&self) -> u32 {
        self.server.run.state.tick
    }
    pub(super) fn peers_at(&self, seat: usize) -> Option<&Peer> {
        self.peers
            .values()
            .find(|p| p.seat == seat && p.status.is_none_or(|until| until > self.tick()))
    }
    /// The seats whose player is connected. One that may still come back isn't there.
    fn present(&self) -> Vec<u8> {
        let here = self.peers.values().filter(|p| p.status.is_none());
        here.map(|p| p.seat as u8).collect()
    }
    fn active_replica_count(&self) -> usize {
        self.peers
            .values()
            .filter(|p| p.status.is_none() && p.has_replicas())
            .count()
    }
    fn join(&mut self, source: &Source, a: &Value, reconnect: bool) -> Result<Value> {
        let id = error::id(a.text("client")?)?;
        ensure!(id != "server", "reserved client ID");
        if let Some(sent) = a.get("handshake") {
            ensure!(
                sent == &self.config.handshake(),
                "incompatible client build, assets or simulation"
            );
        }
        let old = self.peers.get(id);
        let (seat, generation) = if reconnect {
            let old = old.context("unknown disconnected client")?;
            ensure!(
                old.status.is_some_and(|until| until > self.tick()),
                "seat is active or reconnect period elapsed"
            );
            (old.seat, old.generation + 1)
        } else {
            ensure!(
                old.is_none(),
                "client already exists, reconnect the disconnected identifier"
            );
            ensure!(
                self.peers.len() < self.config.client_history(),
                "network peer history is full"
            );
            let index = a.int("seat", u32::MAX)? as usize;
            ensure!(index < self.config.seats.len(), "unknown seat");
            if let Some(owner) = self.peers_at(index) {
                return error::fault(
                    "seat_occupied",
                    "Choose an available seat",
                    json!({"seat":index,"client":owner.id}),
                );
            }
            (index, 1)
        };
        let link = a
            .get("link")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_else(|| old.map_or(self.config.link, |peer| peer.upstream.link));
        let interest = a
            .get("interest")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_else(|| old.map(|p| p.interest.clone()).unwrap_or_default());
        link.validate()?;
        interest.validate(&self.server.run.state)?;
        let with_replicas = self
            .config
            .has_diagnostic_replica(seat, self.active_replica_count());
        let mut peer = Peer::attach(
            id,
            seat,
            generation,
            interest,
            link,
            source,
            &self.config,
            &self.server,
            &self.hotpatches,
            with_replicas,
            &mut self.trace,
        )?;
        if let Some(prev) = old {
            // Retain the sequence watermark. Invalidating in-flight inputs
            // cannot cause an already accepted command to play twice.
            peer.next = prev.next;
            peer.ack = prev.next - 1;
            peer.last_processed = prev.next - 1;
            self.server.processed.insert(id.into(), peer.ack);
        }
        self.peers.insert(id.into(), peer);
        self.trace.note(
            if reconnect { "reconnect" } else { "join" },
            id,
            json!({"seat":seat,"generation":generation}),
        );
        Ok(
            json!({"client":id,"seat":seat,"generation":generation,"handshake":self.config.handshake(),
            "baseline":self.peers[id].summary(&self.config,self.tick()),"ownership":self.ownership()}),
        )
    }
    fn step(&mut self, n: u32, settle: bool) -> Result<Value> {
        ensure!(
            n <= 3600 && self.tick() + n <= world::MAX_TICKS,
            "advance at most 3600 ticks per request"
        );
        let start = self.tick();
        for _ in 0..n {
            if self.tick() >= self.server.run.state.limit || self.server.run.state.result.is_some()
            {
                break;
            }
            self.clock += 1;
            let tick = self.tick() + 1;
            self.trace.tick = tick;
            for p in self.peers.values_mut().filter(|p| p.status.is_none()) {
                p.upstream(&self.config, self.clock, &mut self.server, &mut self.trace)?;
                p.predict(&self.config, tick, &self.hotpatches, &mut self.trace, false)?;
            }
            // Apply any live hot-patches scheduled for this exact tick BEFORE stepping the authority!
            self.hotpatches
                .apply_due(&mut self.server.run, tick, &mut self.trace)?;
            let present = self.present();
            self.server
                .advance(&self.config, &present, &mut self.trace)?;
            // Quantize dirty entities ONCE per tick into the shared tick slab.
            self.recapture_slab();
            // Detect cross-shard hysteresis crossings and enqueue authenticated handoff pushes.
            shard::detect_and_queue_handoffs(self)?;
            for p in self.peers.values_mut().filter(|p| p.status.is_none()) {
                if tick % self.config.snapshot_ticks == 0 {
                    p.send_delta(&self.config, &self.server, self.clock, &mut self.trace)?;
                }
                p.receive(
                    &self.config,
                    &self.server,
                    &self.hotpatches,
                    self.clock,
                    &mut self.trace,
                )?;
            }
        }
        let before = self.clock;
        if settle {
            // Drain replication on a separate virtual wire clock. Do not
            // expire reservations, invent simulation ticks or confirm future input.
            for _ in 0..=600 {
                let mut outstanding = false;
                for p in self.peers.values_mut().filter(|p| p.status.is_none()) {
                    p.upstream(&self.config, self.clock, &mut self.server, &mut self.trace)?;
                    p.send_delta(&self.config, &self.server, self.clock, &mut self.trace)?;
                    p.receive(
                        &self.config,
                        &self.server,
                        &self.hotpatches,
                        self.clock,
                        &mut self.trace,
                    )?;
                    outstanding |= p.upstream.pending() > 0
                        || p.downstream.pending() > 0
                        || p.sent_tick != self.server.run.state.tick;
                }
                if !outstanding {
                    break;
                }
                self.clock += 1;
            }
        }
        let mut result = self.overview();
        result["advanced"] = json!(self.tick() - start);
        result["drainTicks"] = json!(self.clock - before);
        Ok(result)
    }
    pub fn apply(&mut self, source: &Source, op: &str, a: &Value) -> Result<Value> {
        ensure!(!self.closed, "network is closed");
        match op {
            "network.join" | "network.reconnect" => self.join(source, a, op == "network.reconnect"),
            "network.advance" => self.step(a.int("ticks", 1)?, a.flag("settle")),
            "network.close" => {
                self.closed = true;
                Ok(self.overview())
            }
            "network.hotpatch" => {
                let patch = self.hotpatches.complete(a, self.tick())?;
                let scheduled = self
                    .hotpatches
                    .schedule(&self.server.run, patch, &mut self.trace)?;
                Ok(json!({"hotpatch": scheduled}))
            }
            "network.hotpatch.rollback" => {
                let patch_id = a.text("patchId")?;
                let reason = a.opt("reason").unwrap_or("operator_rollback");
                let tick = self.tick();
                let cancelled = self
                    .hotpatches
                    .rollback_scheduled(patch_id, reason, tick, &mut self.trace)?;
                Ok(json!({"hotpatch": cancelled}))
            }
            "network.hotpatch.ack" => {
                let client = a.text("client")?;
                let patch_id = a.text("patchId")?;
                let version = a.int("version", 1)?;
                let digest = a.text("digest")?;
                let ok = a.get("ok").and_then(Value::as_bool).unwrap_or(true);
                let reason = a.opt("reason");
                Ok(self.hotpatches.record_peer_ack(
                    client,
                    patch_id,
                    version,
                    digest,
                    ok,
                    reason,
                    self.tick(),
                    &mut self.trace,
                ))
            }
            "network.shard.ghosts" => {
                let from_shard = a.text("fromShard")?;
                let ghosts: Vec<shard::GhostEntity> =
                    serde_json::from_value(a["ghosts"].clone())?;
                let topo = self
                    .effective_shard_topology()
                    .cloned()
                    .context("room has no shard topology configured")?;
                let ingested = self
                    .shard
                    .ingest_border_ghosts(from_shard, &topo, ghosts)?;
                self.recapture_slab();
                Ok(json!({"fromShard": from_shard, "ingested": ingested, "totalGhosts": self.shard.ghost_count()}))
            }
            "network.shard.import" => {
                let token = a.text("handoffToken")?;
                let retry_key = a.opt("attempt").or_else(|| a.opt("retryKey"));
                let (receipt, idempotent) =
                    shard::import_handoff(self, source, token, retry_key)?;
                Ok(json!({"accepted": true, "idempotent": idempotent, "receipt": receipt}))
            }
            "network.disconnect" | "network.input" | "network.inject" | "network.link" => {
                let id = a.text("client")?;
                let tick = self.tick();
                let p = self.peers.get_mut(id).context("unknown network client")?;
                ensure!(p.status.is_none(), "client is disconnected");
                if let Some(g) = a.get("generation") {
                    ensure!(g == p.generation, "expired client generation");
                }
                match op {
                    "network.input" => {
                        ensure!(
                            self.server.run.state.result.is_none()
                                && tick < self.server.run.state.limit,
                            "match ended"
                        );
                        p.submit(
                            &self.config,
                            &self.server.run.state,
                            tick,
                            self.clock,
                            a,
                            &mut self.trace,
                        )
                    }
                    "network.inject" => {
                        ensure!(
                            p.has_replicas(),
                            "diagnostic fault injection requires diagnostics: all or sampled for this seat"
                        );
                        ensure!(
                            self.interventions < 128,
                            "diagnostic intervention limit reached"
                        );
                        let fault = Fault::new(a, &self.server.run.state)?;
                        ensure!(
                            p.pending_faults.iter().all(|f| f.tick != fault.tick),
                            "one injection per client tick"
                        );
                        self.interventions += 1;
                        let info = json!({"client":id,"targetTick":fault.tick,"entity":fault.entity,"field":a["field"],
                            "offsetMeters":fault.amount,"diagnostic":true});
                        self.trace.note("intervention", id, info.clone());
                        p.pending_faults.push(fault);
                        Ok(info)
                    }
                    "network.link" => {
                        let link: Impairment = serde_json::from_value(a["link"].clone())?;
                        link.validate()?;
                        p.upstream.link = link;
                        p.downstream.link = link;
                        self.trace.note("link", id, json!({"link":link}));
                        Ok(json!({"client":id,"link":link}))
                    }
                    _ => {
                        p.status = Some(tick + self.config.grace_ticks);
                        self.server.disconnect(id, p.seat);
                        self.trace.note("disconnect",id,json!({"seat":p.seat,"graceUntil":p.status,"unconfirmed":p.proposals.len()}));
                        Ok(json!({"client":id,"seat":p.seat,"graceUntil":p.status,"ack":p.ack}))
                    }
                }
            }
            _ => bail!("unknown multiplayer operation {op}"),
        }
    }
    fn ownership(&self) -> Value {
        json!(self.config.seats.iter().enumerate().map(|(i,seat)|{
            let owner=self.peers_at(i);
            let mut row = json!({"seat":i,"client":owner.map(|p|&p.id),"reservedUntil":owner.and_then(|p|p.status),
                "axes":seat.axes,"entities":seat.entities,"ui":seat.ui});
            if let Some(team) = &seat.team {
                row["team"] = json!(team);
            }
            row
        }).collect::<Vec<_>>())
    }
    /// Projected-mode ownership view: redacts entity IDs that the viewer is not
    /// allowed to see (`serverOnly`, another seat's `owner`, opposing `team`).
    fn ownership_for_viewer(&self, viewer_seat: Option<usize>, viewer_team: Option<&str>) -> Value {
        let project = self.server.run.template();
        json!(self.config.seats.iter().enumerate().map(|(i, seat)| {
            let owner = self.peers_at(i);
            let visible_entities: Vec<&String> = seat
                .entities
                .iter()
                .filter(|eid| {
                    let vis = world::network_view::effective_entity_visibility(project, eid);
                    let ent_team = world::network_view::entity_team(project, eid, seat.team.as_deref());
                    world::network_view::can_see(vis, Some(i), ent_team, viewer_seat, viewer_team)
                })
                .collect();
            let mut row = json!({
                "seat": i,
                "client": owner.map(|p| &p.id),
                "reservedUntil": owner.and_then(|p| p.status),
                "axes": seat.axes,
                "entities": visible_entities,
                "ui": seat.ui
            });
            if let Some(team) = &seat.team {
                row["team"] = json!(team);
            }
            row
        }).collect::<Vec<_>>())
    }
    pub fn total_replica_steps(&self) -> u64 {
        self.peers.values().map(|p| p.replica_steps).sum()
    }
    pub fn overview(&self) -> Value {
        let digest = self.server.run.state.digest();
        let active = self
            .peers
            .values()
            .filter(|p| p.status.is_none())
            .collect::<Vec<_>>();
        let confirmed = active
            .iter()
            .map(|p| p.confirmed_tick())
            .min()
            .unwrap_or(self.tick());
        let synced = !active.is_empty()
            && active.iter().all(|p| {
                p.confirmed_tick() == self.tick()
                    && p.confirmed_digest() == digest
                    && p.predicted_digest() == digest
            });
        let clients = self
            .peers
            .values()
            .map(|p| p.summary(&self.config, self.tick()))
            .collect::<Vec<_>>();
        let mut out = json!({"server":{"digest":digest,"tick":self.tick(),"inputs":self.server.run.inputs.values().map(Vec::len).sum::<usize>(),
            "events":self.server.run.events.len(),"pending":self.server.scheduled.values().map(Vec::len).sum::<usize>(),
            "ended":self.server.run.state.result.is_some()||self.tick()>=self.server.run.state.limit},
            "mode":self.config.mode.as_str(),"diagnostics":self.config.diagnostics.as_str(),
            "compactInputs":self.config.compact_inputs,
            "simSteps":{"authority":self.server.authority_steps,"replicas":self.total_replica_steps()},
            "slab":self.slab.summary(),
            "clients":clients,"ownership":self.ownership(),"converged":synced,"confirmedTick":confirmed,
            "wireTick":self.clock,"snapshotTicks":self.config.snapshot_ticks,"maxPrediction":self.config.max_prediction,
            "diagnostic":self.interventions>0,"closed":self.closed,"handshake":self.config.handshake()});
        if self.shard.is_enabled() {
            out["shard"] = self.shard.summary();
        }
        if !self.hotpatches.is_empty() {
            out["hotpatches"] = self.hotpatches.summary();
        }
        out
    }
    pub fn peer(&self, id: &str) -> Result<&Peer> {
        self.peers.get(id).context("unknown client")
    }
    #[allow(dead_code)]
    pub fn peer_mut(&mut self, id: &str) -> Result<&mut Peer> {
        self.peers.get_mut(id).context("unknown client")
    }
    pub fn read(&self, op: &str, key: &str, a: &Value) -> Result<Value> {
        match op {
            "network.history" => return self.trace.history(key, a),
            "network.compare" => {
                let mut info = self.trace.find(a)?;
                info["converged"] = self.overview()["converged"].clone();
                info["confirmedTick"] = self.overview()["confirmedTick"].clone();
                return Ok(info);
            }
            "network.shard.exportGhosts" => {
                let topo = self
                    .effective_shard_topology()
                    .context("room has no shard topology configured")?;
                let ghosts = shard::export_border_ghosts(self, topo)?;
                return Ok(json!({
                    "shardId": self.shard.shard_id,
                    "tick": self.tick(),
                    "ghostsByShard": ghosts,
                }));
            }
            "network.query" => {
                let tick = a.int("tick", self.tick())?;
                ensure!(
                    tick <= self.tick() && self.tick() - tick <= self.config.lag_ticks,
                    "tick outside lag compensation history"
                );
                let prev = sim(self.server.run.branch(tick))?;
                let play = prev
                    .state
                    .play
                    .as_ref()
                    .context("physics queries require game.play")?;
                let level = prev.nav.stage.as_ref().context("missing stage")?;
                let q: world::physics::PhysicsQuery = serde_json::from_value(a["query"].clone())?;
                let hits = sim(play.physics.query(&level.terrain, &q))?;
                return Ok(
                    json!({"sampleTick":tick,"ageTicks":self.tick()-tick,"hits":hits,
                    "sampleDigest":prev.state.digest(),"source":"authoritative history"}),
                );
            }
            _ => {}
        }
        let id = a.opt("client").unwrap_or("server");
        let peer = if id == "server" {
            None
        } else {
            Some(self.peer(id)?)
        };
        let view = a.opt("view").unwrap_or(if peer.is_some() {
            "confirmed"
        } else {
            "server"
        });
        let branched: Option<Run>;
        let run: &Run = match (peer, view) {
            (Some(p), "predicted") => {
                let rep = p
                    .replicas
                    .as_ref()
                    .context("diagnostic replicas are disabled for this seat (diagnostics: off)")?;
                &rep.predicted
            }
            (Some(p), "confirmed" | "replicated") => {
                if let Some(rep) = &p.replicas {
                    &rep.confirmed
                } else {
                    let t = p.confirmed_tick();
                    if t == self.tick() {
                        &self.server.run
                    } else {
                        branched = Some(sim(self.server.run.branch(t))?);
                        branched.as_ref().unwrap()
                    }
                }
            }
            (None, "server") => &self.server.run,
            _ => bail!("use server, or choose client with confirmed, predicted or replicated"),
        };
        match op {
            "network.recording" => {
                ensure!(
                    view != "predicted",
                    "speculation has no committed recording"
                );
                let record = run.recording();
                let mut out = json!({"client":id,"recording":record,"eventHash":world::fingerprint(&run.events),
                    "diagnostic":self.interventions>0,"sampleTick":run.state.tick});
                if a.flag("lossless") {
                    out["recordingText"] = json!(serde_json::to_string(&record)?);
                }
                Ok(out)
            }
            "network.inspect" => {
                let mut result = self.overview();
                result["client"] = json!(id);
                result["view"] = json!(view);
                result["world"] = run.inspect();
                if let Some(fields) = a["fields"].as_array() {
                    ensure!(fields.len() <= 64, "at most 64 JSON pointer fields");
                    let state = serde_json::to_value(&run.state)?;
                    let mut values = json!({});
                    for path in fields {
                        let name = path
                            .as_str()
                            .filter(|s| s.len() <= 256 && s.starts_with('/'))
                            .context("use JSON pointers into world::State")?;
                        values[name] = match state.pointer(name) {
                            Some(x) => json!({"status":"measured","value":error::small(x)}),
                            None => json!({"status":"missing","reason":"no such state field"}),
                        };
                    }
                    result["fields"] = values;
                }
                Ok(result)
            }
            "network.actors" => {
                let alpha = a["alpha"].as_f64().unwrap_or(1.) as f32;
                ensure!(
                    (0.0..=1.0).contains(&alpha),
                    "alpha must be within zero and one"
                );
                let actors = if view == "replicated" {
                    peer.unwrap().interpolate(alpha)
                } else {
                    Interest::default().collect(&run.state, &Seat::default())
                };
                let rows = actors
                    .iter()
                    .filter(|(entity, _)| a.opt("entity").is_none_or(|s| s == entity.as_str()))
                    .map(|(entity, p)| {
                        json!({"entity":entity,"translation":p.at,"rotation":p.rotation,
                        "owner":self.config.seats.iter().position(|s|s.entities.contains(entity))})
                    })
                    .collect();
                let bind = format!(
                    "{}-{}",
                    key,
                    &world::fingerprint(&(id, view, alpha, a.opt("entity")))[..12]
                );
                let mut result = error::page(rows, &bind, a)?;
                result["view"] = json!(view);
                result["sampleTick"] = json!(run.state.tick);
                if view == "replicated" {
                    result["fromTick"] = json!(peer.unwrap().previous_tick);
                    result["alpha"] = json!(alpha);
                }
                Ok(result)
            }
            _ => bail!("unknown network query {op}"),
        }
    }

    /// The digest this authority committed at a tick, if it has that tick.
    /// Tick zero is the pinned build and seed, which the handshake checks.
    fn committed(&self, tick: u32) -> Option<&str> {
        self.server.commit_at(tick).map(|c| c.digest.as_str())
    }
    /// A client that names the digest of its confirmed tick may hold history
    /// this authority never committed: after host migration it can be ahead
    /// of the new authority, or hold ticks the new one replaced. Such a
    /// client gets a full baseline, never deltas on top of a different past.
    fn cursor(&self, after: Option<u32>, known: Option<&str>, end: u32) -> (Option<u32>, bool) {
        match (after, known) {
            (Some(tick), Some(digest))
                if tick > end
                    || (tick > 0
                        && self.config.mode == ReplicationMode::Lockstep
                        && self.committed(tick) != Some(digest)) =>
            {
                (None, true)
            }
            _ => (after, false),
        }
    }

    fn visible_events_in_range(&self, start_tick: u32, end_tick: u32) -> Vec<codec::BinaryEvent> {
        let mut by_tick: BTreeMap<u32, Vec<&world::Event>> = BTreeMap::new();
        for ev in &self.server.run.events {
            if ev.tick > start_tick && ev.tick <= end_tick {
                by_tick.entry(ev.tick).or_default().push(ev);
            }
        }
        let mut out = Vec::new();
        for (tick, list) in by_tick {
            let owned: Vec<world::Event> = list.iter().map(|e| (*e).clone()).collect();
            let ids = event_ids(&owned);
            for (ev, id) in owned.into_iter().zip(ids) {
                out.push(codec::BinaryEvent {
                    tick,
                    id,
                    kind: ev.kind,
                    detail: ev.detail,
                });
            }
        }
        out
    }

    /// Server-Projected sync (`mode: "projected"`): updates per-seat prioritizer
    /// & baseline state and returns BOTH the JSON projected view AND the `0xB1` binary delta.
    pub fn sync_projected(
        &mut self,
        id: &str,
        generation: u32,
        after: Option<u32>,
        known: Option<&str>,
        clock_json: Option<Value>,
    ) -> Result<relevancy::ProjectedPacket> {
        ensure!(
            self.config.mode == ReplicationMode::Projected,
            "sync_projected requires mode: projected"
        );
        let (seat_idx, ack, ack_tick, next_seq, last_req, status_str, interest, end, team) = {
            let p = self.peer(id)?;
            ensure!(
                !self.closed && p.status.is_none() && p.generation == generation,
                "client disconnected or replaced"
            );
            let status_str = p.summary(&self.config, self.tick())["status"]
                .as_str()
                .unwrap_or("connected")
                .to_owned();
            let team = self.config.seats[p.seat].team.clone();
            let eff_ack = p
                .ack
                .max(self.server.processed.get(id).copied().unwrap_or(0));
            let ack_tick = self
                .server
                .processed_tick
                .get(id)
                .copied()
                .unwrap_or(self.tick());
            (
                p.seat,
                eff_ack,
                ack_tick,
                p.next,
                p.last_requested,
                status_str,
                p.interest.clone(),
                self.tick(),
                team,
            )
        };
        if self.slab.tick != end || self.grid.is_none() {
            self.recapture_slab();
        }
        let (after, rewound) = self.cursor(after, known, end);
        let start = after.unwrap_or(0);
        let is_baseline = after.is_none() || end.saturating_sub(start) > 180 || rewound;
        let visible_events = if is_baseline && after.is_none() {
            vec![]
        } else {
            self.visible_events_in_range(start, end)
        };
        let viewer = relevancy::ViewerContext {
            client_id: id,
            seat: Some(seat_idx),
            generation,
            team: team.as_deref(),
            interest: &interest,
            ack,
            ack_seq: Some(ack),
            ack_tick: Some(ack_tick),
            next_seq,
            last_requested: last_req,
            status: &status_str,
        };
        let mut seat_state = std::mem::take(&mut self.peers.get_mut(id).unwrap().projection);
        let project = self.server.run.template();
        let grid = self.grid.as_ref().unwrap();
        let pkt = relevancy::project_for_seat(
            &self.config,
            project,
            &self.server.run,
            &self.slab,
            grid,
            &viewer,
            &mut seat_state,
            start,
            is_baseline,
            rewound,
            visible_events,
            clock_json,
        );
        self.peers.get_mut(id).unwrap().projection = seat_state;
        let mut pkt = pkt?;
        pkt.json["ownership"] = self.ownership_for_viewer(Some(seat_idx), team.as_deref());
        if is_baseline && !self.hotpatches.is_empty() {
            pkt.json["hotpatches"] = json!(self.hotpatches.baseline_entries());
        }
        Ok(pkt)
    }

    /// Batched Server-Projected sync (`mode: "projected"`): recaptures the shared
    /// tick slab and spatial grid ONCE per batch, fans out per-seat projection via
    /// [`relevancy::project_seats_parallel`], restores each peer's updated
    /// [`relevancy::SeatProjectionState`], attaches redacted ownership, and returns
    /// `(client_id, ProjectedPacket)` in deterministic request order.
    pub fn sync_projected_batch(
        &mut self,
        requests: &[ProjectedSyncRequest],
        clock_json: Option<Value>,
    ) -> Result<Vec<(String, relevancy::ProjectedPacket)>> {
        ensure!(
            self.config.mode == ReplicationMode::Projected,
            "sync_projected_batch requires mode: projected"
        );
        if self.closed || requests.is_empty() {
            return Ok(Vec::new());
        }
        let end = self.tick();
        if self.slab.tick != end || self.grid.is_none() {
            self.recapture_slab();
        }

        struct PreparedSeat {
            client_id: String,
            seat_idx: usize,
            generation: u32,
            team: Option<String>,
            interest: Interest,
            ack: u32,
            ack_tick: u32,
            next_seq: u32,
            last_req: u32,
            status_str: String,
            from_tick: u32,
            is_baseline: bool,
            rewound: bool,
        }

        let mut prepared: Vec<PreparedSeat> = Vec::with_capacity(requests.len());
        let mut seat_states: Vec<relevancy::SeatProjectionState> =
            Vec::with_capacity(requests.len());
        let mut event_lists: Vec<Vec<codec::BinaryEvent>> = Vec::with_capacity(requests.len());
        let mut events_cache: BTreeMap<u32, Vec<codec::BinaryEvent>> = BTreeMap::new();
        let mut seen_clients: BTreeSet<&str> = BTreeSet::new();

        for req in requests {
            let Some(p) = self.peers.get(&req.client_id) else {
                continue;
            };
            if p.status.is_some() || p.generation != req.generation {
                continue;
            }
            if !seen_clients.insert(req.client_id.as_str()) {
                continue;
            }
            let status_str = p.summary(&self.config, end)["status"]
                .as_str()
                .unwrap_or("connected")
                .to_owned();
            let seat_idx = p.seat;
            let team = self.config.seats[seat_idx].team.clone();
            let interest = p.interest.clone();
            let ack = p
                .ack
                .max(self.server.processed.get(&req.client_id).copied().unwrap_or(0));
            let ack_tick = self
                .server
                .processed_tick
                .get(&req.client_id)
                .copied()
                .unwrap_or(end);
            let next_seq = p.next;
            let last_req = p.last_requested;

            let (after, rewound) = self.cursor(req.after, req.known.as_deref(), end);
            let start = after.unwrap_or(0);
            let is_baseline = after.is_none() || end.saturating_sub(start) > 180 || rewound;
            let visible_events = if is_baseline && after.is_none() {
                Vec::new()
            } else {
                events_cache
                    .entry(start)
                    .or_insert_with(|| self.visible_events_in_range(start, end))
                    .clone()
            };

            let seat_state =
                std::mem::take(&mut self.peers.get_mut(&req.client_id).unwrap().projection);
            prepared.push(PreparedSeat {
                client_id: req.client_id.clone(),
                seat_idx,
                generation: req.generation,
                team,
                interest,
                ack,
                ack_tick,
                next_seq,
                last_req,
                status_str,
                from_tick: start,
                is_baseline,
                rewound,
            });
            seat_states.push(seat_state);
            event_lists.push(visible_events);
        }

        if prepared.is_empty() {
            return Ok(Vec::new());
        }

        let mut jobs: Vec<relevancy::SeatProjectionJob<'_>> = prepared
            .iter()
            .zip(seat_states.iter_mut())
            .zip(event_lists)
            .map(|((prep, st), visible_events)| relevancy::SeatProjectionJob {
                viewer: relevancy::ViewerContext {
                    client_id: &prep.client_id,
                    seat: Some(prep.seat_idx),
                    generation: prep.generation,
                    team: prep.team.as_deref(),
                    interest: &prep.interest,
                    ack: prep.ack,
                    ack_seq: Some(prep.ack),
                    ack_tick: Some(prep.ack_tick),
                    next_seq: prep.next_seq,
                    last_requested: prep.last_req,
                    status: &prep.status_str,
                },
                state: st,
                from_tick: prep.from_tick,
                is_baseline: prep.is_baseline,
                rewound: prep.rewound,
                visible_events,
                clock_json: clock_json.clone(),
            })
            .collect();

        let results = {
            let project = self.server.run.template();
            let terrain = self.server.run.nav.stage.as_deref().map(|s| &s.terrain);
            let grid = self.grid.as_ref().unwrap();
            relevancy::project_seats_parallel(
                &self.config,
                project,
                &self.server.run.state,
                terrain,
                &self.slab,
                grid,
                &mut jobs,
            )
        };
        drop(jobs);

        // Always restore every peer's updated projection state before propagating any error.
        for (prep, seat_state) in prepared.iter().zip(seat_states) {
            if let Some(peer) = self.peers.get_mut(&prep.client_id) {
                peer.projection = seat_state;
            }
        }

        let mut out = Vec::with_capacity(prepared.len());
        for (prep, res) in prepared.into_iter().zip(results) {
            let mut pkt = res?;
            pkt.json["ownership"] =
                self.ownership_for_viewer(Some(prep.seat_idx), prep.team.as_deref());
            if prep.is_baseline && !self.hotpatches.is_empty() {
                pkt.json["hotpatches"] = json!(self.hotpatches.baseline_entries());
            }
            out.push((prep.client_id, pkt));
        }
        Ok(out)
    }

    /// Spectator projection in `mode: "projected"` (`viewer.seat = None` -> sees ONLY `Visibility::All`).
    pub fn sync_spectator_projected(
        &mut self,
        id: &str,
        after: Option<u32>,
        known: Option<&str>,
        seat_state: &mut relevancy::SeatProjectionState,
        clock_json: Option<Value>,
    ) -> Result<relevancy::ProjectedPacket> {
        ensure!(!self.closed, "network is closed");
        let end = self.tick();
        if self.slab.tick != end || self.grid.is_none() {
            self.recapture_slab();
        }
        let (after, rewound) = self.cursor(after, known, end);
        let start = after.unwrap_or(0);
        let is_baseline = after.is_none() || end.saturating_sub(start) > 180 || rewound;
        let visible_events = if is_baseline && after.is_none() {
            vec![]
        } else {
            self.visible_events_in_range(start, end)
        };
        let interest = Interest::default();
        let viewer = relevancy::ViewerContext {
            client_id: id,
            seat: None,
            generation: 1,
            team: None,
            interest: &interest,
            ack: 0,
            ack_seq: None,
            ack_tick: None,
            next_seq: 1,
            last_requested: 0,
            status: "spectating",
        };
        let project = self.server.run.template();
        let grid = self.grid.as_ref().unwrap();
        let mut pkt = relevancy::project_for_seat(
            &self.config,
            project,
            &self.server.run,
            &self.slab,
            grid,
            &viewer,
            seat_state,
            start,
            is_baseline,
            rewound,
            visible_events,
            clock_json,
        )?;
        pkt.json["ownership"] = self.ownership_for_viewer(None, None);
        if is_baseline && !self.hotpatches.is_empty() {
            pkt.json["hotpatches"] = json!(self.hotpatches.baseline_entries());
        }
        Ok(pkt)
    }

    /// Encode an incremental lockstep tick delta as a `0xB1` binary frame for capable peers.
    pub fn encode_lockstep_binary_delta(
        &self,
        id: &str,
        generation: u32,
        after: u32,
        clock: Option<&Value>,
    ) -> Result<Option<Vec<u8>>> {
        let p = self.peer(id)?;
        ensure!(
            !self.closed && p.status.is_none() && p.generation == generation,
            "client disconnected or replaced"
        );
        let end = p.confirmed_tick();
        if after > end || end - after > 180 {
            return Ok(None);
        }
        let Some(commits) = self.server.commits_range(after, end) else {
            return Ok(None);
        };
        let mut names = Vec::new();
        let mut entities = Vec::new();
        for (&net_id, ent) in &self.slab.current {
            if ent.last_changed_tick <= after {
                continue;
            }
            if let Some(delta) = codec::BinaryEntityDelta::from_quantized(ent, None, None, None) {
                names.push((net_id, ent.id.clone()));
                entities.push(delta);
            }
        }
        let frame = codec::BinaryDeltaFrame {
            flags: 0,
            from_tick: after,
            to_tick: end,
            server_tick: self.tick(),
            ack: p.ack,
            next_seq: p.next,
            seat: p.seat as u8,
            generation,
            digest: p.confirmed_digest(),
            names,
            entities,
            removed: self.slab.removed.clone(),
            state_json: None,
            events: vec![],
            clock_json: clock.and_then(|c| serde_json::to_vec(c).ok()),
            commits: commits.to_vec(),
            ack_seq: None,
            ack_tick: None,
        };
        Ok(Some(codec::encode_delta(&frame)?))
    }

    // A browser receives the state of its own reliable channel only. It can
    // request a baseline or a bounded contiguous interval of tick deltas.
    pub fn sync(
        &self,
        id: &str,
        generation: u32,
        after: Option<u32>,
        known: Option<&str>,
    ) -> Result<Value> {
        let p = self.peer(id)?;
        ensure!(
            !self.closed && p.status.is_none() && p.generation == generation,
            "client disconnected or replaced"
        );
        if self.config.mode == ReplicationMode::Projected {
            // Read-only projected snapshot (used when caller has `&Room`).
            let end = self.tick();
            let (after, rewound) = self.cursor(after, known, end);
            let start = after.unwrap_or(0);
            let is_baseline = after.is_none() || end.saturating_sub(start) > 180 || rewound;
            let status_str = p.summary(&self.config, end)["status"]
                .as_str()
                .unwrap_or("connected")
                .to_owned();
            let eff_ack = p
                .ack
                .max(self.server.processed.get(id).copied().unwrap_or(0));
            let ack_tick = self.server.processed_tick.get(id).copied().unwrap_or(end);
            let viewer = relevancy::ViewerContext {
                client_id: id,
                seat: Some(p.seat),
                generation,
                team: self.config.seats[p.seat].team.as_deref(),
                interest: &p.interest,
                ack: eff_ack,
                ack_seq: Some(eff_ack),
                ack_tick: Some(ack_tick),
                next_seq: p.next,
                last_requested: p.last_requested,
                status: &status_str,
            };
            let project = self.server.run.template();
            let cell = Self::cell_size(&self.config, project);
            let grid_owned;
            let grid = match &self.grid {
                Some(g) => g,
                None => {
                    grid_owned = relevancy::SpatialGrid::build(&self.slab, cell);
                    &grid_owned
                }
            };
            let mut temp = p.projection.clone();
            let visible_events = if is_baseline && after.is_none() {
                vec![]
            } else {
                self.visible_events_in_range(start, end)
            };
            let mut pkt = relevancy::project_for_seat(
                &self.config,
                project,
                &self.server.run,
                &self.slab,
                grid,
                &viewer,
                &mut temp,
                start,
                is_baseline,
                rewound,
                visible_events,
                None,
            )?;
            pkt.json["ownership"] =
                self.ownership_for_viewer(Some(p.seat), self.config.seats[p.seat].team.as_deref());
            if is_baseline && !self.hotpatches.is_empty() {
                pkt.json["hotpatches"] = json!(self.hotpatches.baseline_entries());
            }
            return Ok(pkt.json);
        }
        let end = p.confirmed_tick();
        let (after, rewound) = self.cursor(after, known, end);
        let start = after.unwrap_or(0);
        ensure!(start <= end, "cursor beyond last confirmed tick");
        let commits_slice = self.server.commits_range(start, end);
        let baseline = after.is_none() || end - start > 180 || commits_slice.is_none();
        let settings = &self.config.seats[p.seat];
        let mut response = json!({"protocol":PROTOCOL,"role":"player","spectator":false,"client":id,"generation":generation,"seat":p.seat,
            "handshake":self.config.handshake(),"slot":settings,"ownership":self.ownership(),"serverTick":self.tick(),
            "status":p.summary(&self.config,self.tick())["status"],"from":start,"to":end,"ack":p.ack,"next":p.next,
            "maxPrediction":self.config.max_prediction,"lastRequested":p.last_requested,"digest":p.confirmed_digest()});
        if rewound {
            response["rewound"] = json!(true);
        }
        if !baseline && (start == end || start == p.previous_tick) {
            let mut changed = Actors::new();
            let mut removed = Vec::new();
            if start != end {
                changed.extend(
                    p.actors
                        .iter()
                        .filter(|(id, pose)| p.previous_actors.get(*id) != Some(*pose))
                        .map(|(k, v)| (k.clone(), v.clone())),
                );
                removed.extend(
                    p.previous_actors
                        .keys()
                        .filter(|id| !p.actors.contains_key(*id))
                        .cloned(),
                );
            }
            response["changed"] = json!(changed);
            response["removed"] = json!(removed);
        } else {
            response["actors"] = json!(p.actors);
        }
        if baseline {
            // A JS value round trip changes numeric tokens such as 1.0 to 1.
            // The replay digest covers command bytes, not just field values.
            let rec = if let Some(rep) = &p.replicas {
                rep.confirmed.recording()
            } else if end == self.tick() {
                self.server.run.recording()
            } else {
                sim(self.server.run.branch(end))?.recording()
            };
            response["recording"] = json!(serde_json::to_string(&rec)?);
            if !self.hotpatches.is_empty() {
                response["hotpatches"] = json!(self.hotpatches.baseline_entries());
            }
            if after.is_some()
                && let Some(commits) = commits_slice
            {
                let total = commits.iter().map(|c| c.events.len()).sum::<usize>();
                let keep = total.min(4096);
                let events = commits
                    .iter()
                    .flat_map(|c| &c.events)
                    .skip(total - keep)
                    .collect::<Vec<_>>();
                response["eventIds"] = json!(events);
                response["eventGap"] = json!(total - keep);
            }
        } else {
            let mut commits = Vec::new();
            for c in commits_slice.unwrap() {
                let commands = c
                    .commands
                    .iter()
                    .map(serde_json::to_string)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                commits.push(
                    json!({"tick":c.tick,"digest":c.digest,"commands":commands,"events":c.events}),
                );
            }
            response["commits"] = json!(commits);
        }
        response["commandEncoding"] = json!("json-text");
        Ok(response)
    }

    // Read-only spectator sync directly from the authoritative server run and
    // committed tick log. Never mutates room state, seats or the input journal.
    pub fn sync_spectator(
        &self,
        id: &str,
        after: Option<u32>,
        known: Option<&str>,
        previous_actors: &Actors,
        previous_tick: u32,
    ) -> Result<(Value, Actors)> {
        ensure!(!self.closed, "network is closed");
        let end = self.tick();
        if self.config.mode == ReplicationMode::Projected {
            let (after, rewound) = self.cursor(after, known, end);
            let start = after.unwrap_or(0);
            let is_baseline = after.is_none() || end.saturating_sub(start) > 180 || rewound;
            let interest = Interest::default();
            let viewer = relevancy::ViewerContext {
                client_id: id,
                seat: None,
                generation: 1,
                team: None,
                interest: &interest,
                ack: 0,
                ack_seq: None,
                ack_tick: None,
                next_seq: 1,
                last_requested: 0,
                status: "spectating",
            };
            let project = self.server.run.template();
            let cell = Self::cell_size(&self.config, project);
            let grid_owned;
            let grid = match &self.grid {
                Some(g) => g,
                None => {
                    grid_owned = relevancy::SpatialGrid::build(&self.slab, cell);
                    &grid_owned
                }
            };
            let mut temp = relevancy::SeatProjectionState::default();
            let visible_events = if is_baseline && after.is_none() {
                vec![]
            } else {
                self.visible_events_in_range(start, end)
            };
            let mut pkt = relevancy::project_for_seat(
                &self.config,
                project,
                &self.server.run,
                &self.slab,
                grid,
                &viewer,
                &mut temp,
                start,
                is_baseline,
                rewound,
                visible_events,
                None,
            )?;
            pkt.json["ownership"] = self.ownership_for_viewer(None, None);
            if is_baseline && !self.hotpatches.is_empty() {
                pkt.json["hotpatches"] = json!(self.hotpatches.baseline_entries());
            }
            let actors: Actors = temp
                .sent_baselines
                .values()
                .map(|e| (e.id.clone(), e.actor()))
                .collect();
            return Ok((pkt.json, actors));
        }
        let (after, rewound) = self.cursor(after, known, end);
        let start = after.unwrap_or(0);
        ensure!(start <= end, "cursor beyond last confirmed tick");
        let commits_slice = self.server.commits_range(start, end);
        let baseline = after.is_none() || end - start > 180 || commits_slice.is_none();
        let actors = Interest::default().collect(&self.server.run.state, &Seat::default());
        let mut response = json!({
            "protocol": PROTOCOL,
            "role": "spectator",
            "spectator": true,
            "client": id,
            "generation": 1,
            "seat": Value::Null,
            "handshake": self.config.handshake(),
            "slot": Seat::default(),
            "ownership": self.ownership(),
            "serverTick": end,
            "status": "spectating",
            "from": start,
            "to": end,
            "ack": 0,
            "next": 1,
            "maxPrediction": 0,
            "lastRequested": 0,
            "digest": self.server.run.state.digest()
        });
        if rewound {
            response["rewound"] = json!(true);
        }
        if !baseline && (start == end || start == previous_tick) {
            let mut changed = Actors::new();
            let mut removed = Vec::new();
            if start != end {
                changed.extend(
                    actors
                        .iter()
                        .filter(|(aid, pose)| previous_actors.get(*aid) != Some(*pose))
                        .map(|(k, v)| (k.clone(), v.clone())),
                );
                removed.extend(
                    previous_actors
                        .keys()
                        .filter(|aid| !actors.contains_key(*aid))
                        .cloned(),
                );
            }
            response["changed"] = json!(changed);
            response["removed"] = json!(removed);
        } else {
            response["actors"] = json!(actors);
        }
        if baseline {
            response["recording"] = json!(serde_json::to_string(&self.server.run.recording())?);
            if !self.hotpatches.is_empty() {
                response["hotpatches"] = json!(self.hotpatches.baseline_entries());
            }
            if after.is_some()
                && let Some(commits) = commits_slice
            {
                let total = commits.iter().map(|c| c.events.len()).sum::<usize>();
                let keep = total.min(4096);
                let events = commits
                    .iter()
                    .flat_map(|c| &c.events)
                    .skip(total - keep)
                    .collect::<Vec<_>>();
                response["eventIds"] = json!(events);
                response["eventGap"] = json!(total - keep);
            }
        } else {
            let mut commits = Vec::new();
            for c in commits_slice.unwrap() {
                let commands = c
                    .commands
                    .iter()
                    .map(serde_json::to_string)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                commits.push(
                    json!({"tick":c.tick,"digest":c.digest,"commands":commands,"events":c.events}),
                );
            }
            response["commits"] = json!(commits);
        }
        response["commandEncoding"] = json!("json-text");
        Ok((response, actors))
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn sixteen_seats_commit_simultaneous_input_and_converge() {
        let source = scripted_source(AXIS_SCRIPT);
        let state = source.run(7).unwrap().state;
        assert!(validate_seats(&axis_seats(16), &state).is_ok());
        for count in [0, MAX_SEATS + 1] {
            let error = validate_seats(&axis_seats(count), &state).unwrap_err();
            assert_eq!(error.to_string(), format!("assign one to {MAX_SEATS} seats"));
        }

        let mut room = scripted_room(&source, 16);
        for seat in 0..16 {
            join(&mut room, &source, &format!("player-{seat}"), seat).unwrap();
        }
        // The seat count does not loosen ownership: seat 15 cannot move seat 0.
        assert!(
            room.apply(
                &source,
                "network.input",
                &json!({"client":"player-15","sequence":1,"tick":1,"input":{"p0":1}}),
            )
            .is_err()
        );
        // Submit in reverse so the commit order comes from the seat index.
        // Controls are fixed point in thousandths, so use exact hundredths.
        for seat in (0..16).rev() {
            room.apply(
                &source,
                "network.input",
                &json!({"client":format!("player-{seat}"),"sequence":1,"tick":1,
                    "input":{format!("p{seat}"):(seat as f64 + 1.) / 100.}}),
            )
            .unwrap();
        }
        let step = room
            .apply(&source, "network.advance", &json!({"ticks":3,"settle":true}))
            .unwrap();
        assert_eq!(step["converged"], true);
        assert_eq!(step["ownership"].as_array().unwrap().len(), 16);

        let play = room.server.run.state.play.as_ref().unwrap();
        for seat in 0..16 {
            assert_eq!(play.state[format!("p{seat}")], (seat as f64 + 1.) / 100.);
        }
        // All sixteen proposals for tick 1 became one canonical control record.
        assert_eq!(room.server.commits[0].commands.len(), 1);
        let digest = room.server.run.state.digest();
        assert_eq!(room.peers.len(), 16);
        for peer in room.peers.values() {
            assert_eq!(peer.confirmed_digest(), digest);
            assert_eq!(peer.predicted_digest(), digest);
            assert_eq!(peer.ack, 1);
        }
    }

    #[test]
    fn sixty_four_seat_room_steps_once_per_tick_with_compact_inputs_and_quantize_once_slab() {
        let script = r#"return {step(f){
            const state = {ticks: (f.state.ticks || 0) + 1};
            for (const name of Object.keys(f.input)) { state[name] = f.input[name]; }
            return {state, actors: {mover: {translation: [f.tick * 0.25, 0, 0]}}};
        }}"#;
        let mut project = project::template("blank").unwrap();
        project.game.play.as_mut().unwrap().sdk = None;
        project.scene.entities.push(serde_json::from_value(json!({
            "id": "mover", "name": "Mover",
            "components": {"Transform": {"translation": [0, 0, 0]}, "Driver": {}}
        })).unwrap());
        project.scripts.insert(project.game.rules.clone(), script.into());
        let code = world::cook_rules(script).unwrap();
        let source = Source { project, code, seal: "test-seal".into() };

        let mut cfg = scripted_config(&source, axis_seats(64));
        cfg.diagnostics = DiagnosticsMode::Off;
        cfg.compact_inputs = true;
        let mut room = Room::new(cfg, &source).unwrap();

        for seat in 0..64 {
            join(&mut room, &source, &format!("player-{seat}"), seat).unwrap();
        }
        assert_eq!(room.peers.len(), 64);
        assert!(room.peers.values().all(|p| !p.has_replicas()));

        // Every one of the 64 seats submits input for tick 1 (past the old 48-axis limit!).
        for seat in (0..64).rev() {
            room.apply(
                &source,
                "network.input",
                &json!({"client": format!("player-{seat}"), "sequence": 1, "tick": 1,
                    "input": {format!("p{seat}"): (seat as f64 + 1.) / 100.}}),
            )
            .unwrap();
        }
        let step = room
            .apply(&source, "network.advance", &json!({"ticks": 5, "settle": true}))
            .unwrap();
        assert_eq!(step["converged"], true);
        // Proves 1 sim/tick instead of 2*64 + 1 = 129 sims/tick!
        assert_eq!(step["simSteps"]["authority"], 5);
        assert_eq!(step["simSteps"]["replicas"], 0);
        // Proves quantize-once slab: 1 dirty actor per tick -> 5 quantizations after initial capture, NOT 5 * 64 = 320!
        assert_eq!(room.slab.last_tick_dirty, 1);
        assert_eq!(room.slab.total_quantizations, 1 + 5);

        let play = room.server.run.state.play.as_ref().unwrap();
        for seat in 0..64 {
            let expected = (seat as f64 + 1.) / 100.;
            let actual = play.state[format!("p{seat}")].as_f64().unwrap();
            assert!((actual - expected).abs() < 1e-6, "seat {seat}: {actual} != {expected}");
        }
        // Sampled diagnostics allocates replicas only for the configured sample count.
        let mut sampled_cfg = scripted_config(&source, axis_seats(20));
        sampled_cfg.diagnostics = DiagnosticsMode::Sampled;
        sampled_cfg.diagnostics_sample = 3;
        let mut sampled = Room::new(sampled_cfg, &source).unwrap();
        for seat in 0..20 {
            join(&mut sampled, &source, &format!("s-{seat}"), seat).unwrap();
        }
        assert_eq!(sampled.peers.values().filter(|p| p.has_replicas()).count(), 3);
    }

    /// Two people and a seat without one watch a cutscene that all have to skip. Once each seat
    /// has an axis of its own, and once they share the names.
    #[test]
    fn a_room_skips_a_cutscene_when_everybody_there_agrees() {
        let script = r#"return {step(f){
            const state = {seen: f.sequenceState && f.sequenceState.skipVotes || null, log: f.state.log || []};
            for (const e of f.sequenceEvents || []) state.log.push(f.tick + ":" + e.type);
            const by = f.tick === 2 || f.tick === 32;
            return by ? {state, sequence: {play: "intro", holdInput: true, skip: "skip", skipBy: "all"}} : {state};
        }}"#;
        for compact in [false, true] {
            let mut source = scripted_source(script);
            let shot = json!({"id":"a","range":[0,600],"tracks":{"eye":[0,2,5],"target":[0,0,0],"fov":40}});
            source.project.game.play.as_mut().unwrap().sequences =
                serde_json::from_value(json!({"intro":{"version":1,"fps":[60,1],"shots":[shot]}})).unwrap();
            let seats = ["", "P2", "P3"].map(|suffix| Seat {
                axes: vec![format!("skip{}", if compact { "" } else { suffix })],
                entities: vec![],
                ui: false,
                team: None,
            });
            let axis = |seat: usize| if compact || seat == 0 { "skip" } else { "skipP2" };
            let mut cfg = scripted_config(&source, seats.into());
            cfg.compact_inputs = compact;
            let mut room = Room::new(cfg, &source).unwrap();
            join(&mut room, &source, "ann", 0).unwrap();
            join(&mut room, &source, "ben", 1).unwrap();
            let press = |room: &mut Room, client: &str, seat: usize, sequence: u32, down: u32| {
                let tick = room.tick() + 1;
                let input = json!({"client":client,"sequence":sequence,"tick":tick,"input":{axis(seat):down}});
                room.apply(&source, "network.input", &input).unwrap();
            };
            let advance = |room: &mut Room, ticks: u32| {
                let step = room.apply(&source, "network.advance", &json!({"ticks":ticks,"settle":true})).unwrap();
                assert_eq!(step["converged"], true);
                let digest = room.server.run.state.digest();
                for peer in room.peers.values().filter(|p| p.status.is_none()) {
                    assert_eq!(peer.confirmed_digest(), digest);
                }
                room.server.run.state.play.as_ref().unwrap().state.clone()
            };
            advance(&mut room, 5);
            // Nobody may say for others who is there.
            let forged = json!({"client":"ann","sequence":1,"tick":6,"input":{"voters":[0]}});
            assert!(room.apply(&source, "network.input", &forged).is_err());
            press(&mut room, "ann", 0, 1, 1);
            let state = advance(&mut room, 5);
            assert_eq!(state["seen"], json!({"seats":[0],"of":2,"needed":2}), "compact {compact}");
            assert_eq!(state["log"], json!(["3:start"]));
            press(&mut room, "ann", 0, 2, 0);
            press(&mut room, "ben", 1, 1, 1);
            let state = advance(&mut room, 5);
            assert_eq!(state["log"], json!(["3:start", "11:skip", "11:end"]));
            // The next time one agrees and the other goes away.
            press(&mut room, "ben", 1, 2, 0);
            advance(&mut room, 20);
            press(&mut room, "ann", 0, 3, 1);
            let state = advance(&mut room, 5);
            assert_eq!((state["log"].as_array().unwrap().len(), &state["seen"]["of"]), (4, &json!(2)));
            room.apply(&source, "network.disconnect", &json!({"client":"ben"})).unwrap();
            let state = advance(&mut room, 1);
            assert_eq!(state["log"][4], "41:skip");
            // The room names the seats at each start and when one goes, and in no other tick.
            let named = room.server.commits.iter().filter(|c| c.commands.iter().any(|c| world::network_view::names_voters(&c.input)));
            assert_eq!(named.map(|c| c.tick).collect::<Vec<_>>(), [3, 33, 41]);
        }
    }

    #[test]
    fn client_history_and_journal_budgets_grow_only_past_eight_seats() {
        let source = scripted_source(AXIS_SCRIPT);
        for (seats, history, operations) in [
            (1, 32, 10_000),
            (8, 32, 10_000),
            (9, 36, 20_000),
            (16, 64, 20_000),
            (64, 256, 80_000),
            (200, 800, 250_000),
            (254, 1016, 320_000),
        ] {
            let config = scripted_config(&source, axis_seats(seats));
            assert_eq!(config.client_history(), history, "{seats} seats");
            assert_eq!(config.journal_operations(), operations, "{seats} seats");
        }

        // Fill every seat, let each reservation lapse and seat new clients
        // until the room refuses another identifier.
        let fill = |seats: usize| {
            let mut room = scripted_room(&source, seats);
            let mut joined = 0;
            loop {
                for seat in 0..seats {
                    let client = format!("client-{joined}");
                    if join(&mut room, &source, &client, seat).is_err() {
                        return joined;
                    }
                    joined += 1;
                }
                for id in room
                    .peers
                    .values()
                    .filter(|p| p.status.is_none())
                    .map(|p| p.id.clone())
                    .collect::<Vec<_>>()
                {
                    room.apply(&source, "network.disconnect", &json!({"client":id}))
                        .unwrap();
                }
                room.apply(&source, "network.advance", &json!({"ticks":3}))
                    .unwrap();
            }
        };
        assert_eq!(fill(8), 32);
        assert_eq!(fill(16), 64);
    }

    #[test]
    fn two_hundred_seat_projected_room_with_diagnostics_off() {
        const SEATS: usize = 200;
        let script = r#"return {step(f){
            const actors = {};
            const inputs = f.seatInputs || {};
            for (let i = 0; i < 200; i++) {
                const s = inputs[String(i)] || {};
                const dx = (s.moveX || 0) * 2.0;
                const bx = (i % 20) * 12;
                const bz = Math.floor(i / 20) * 12;
                actors['p' + i] = {translation: [bx + dx + f.tick * 0.25, 0, bz]};
            }
            return {state: {tick: f.tick}, actors};
        }}"#;
        let mut project = project::template("blank").unwrap();
        project.game.play.as_mut().unwrap().sdk = None;
        project.game.play.as_mut().unwrap().network = Some(
            serde_json::from_value(json!({
                "relevancy": {"cellSize": 16, "radius": 32, "dormancyTicks": 30, "byteBudget": 900}
            }))
            .unwrap(),
        );
        for i in 0..SEATS {
            let x = (i % 20) as f32 * 12.0;
            let z = (i / 20) as f32 * 12.0;
            project.scene.entities.push(
                serde_json::from_value(json!({
                    "id": format!("p{i}"), "name": format!("P{i}"),
                    "components": {"Transform": {"translation": [x, 0, z]}, "Driver": {}}
                }))
                .unwrap(),
            );
        }
        project.scripts.insert(project.game.rules.clone(), script.into());
        let code = world::cook_rules(script).unwrap();
        let source = Source {
            project,
            code,
            seal: "projected-200-seal".into(),
        };
        let seats: Vec<Seat> = (0..SEATS)
            .map(|i| Seat {
                axes: vec!["moveX".into(), "moveY".into()],
                entities: vec![format!("p{i}")],
                ui: false,
                team: Some(if i % 2 == 0 { "blue" } else { "red" }.into()),
            })
            .collect();
        let state = source.run(7).unwrap().state;
        assert!(
            validate_seats_with_mode(&seats, &state, ReplicationMode::Projected, false).unwrap()
        );
        assert!(
            validate_seats_with_mode(&axis_seats(MAX_SEATS), &state, ReplicationMode::Lockstep, false)
                .is_ok()
        );
        assert!(
            validate_seats_with_mode(
                &axis_seats(MAX_SEATS + 1),
                &state,
                ReplicationMode::Projected,
                false
            )
            .is_err()
        );

        let mut cfg = scripted_config(&source, seats);
        cfg.mode = ReplicationMode::Projected;
        cfg.diagnostics = DiagnosticsMode::Off;
        cfg.compact_inputs = true;
        let mut room = Room::new(cfg, &source).unwrap();
        assert_eq!(room.config.mode, ReplicationMode::Projected);
        assert_eq!(room.config.diagnostics, DiagnosticsMode::Off);
        assert_eq!(room.config.seats.len(), SEATS);

        for seat in 0..SEATS {
            join(&mut room, &source, &format!("player-{seat}"), seat).unwrap();
        }
        assert_eq!(room.peers.len(), SEATS);
        assert!(room.peers.values().all(|p| !p.has_replicas()));

        // Submit inputs from first, middle, and last seats using shared axis names (`moveX`).
        for (seat, val) in [(0usize, 0.5), (100, -0.5), (199, 1.0)] {
            room.apply(
                &source,
                "network.input",
                &json!({
                    "client": format!("player-{seat}"),
                    "sequence": 1,
                    "tick": 1,
                    "input": {"moveX": val}
                }),
            )
            .unwrap();
        }
        let step = room
            .apply(&source, "network.advance", &json!({"ticks": 3, "settle": true}))
            .unwrap();
        assert_eq!(step["mode"], "projected");
        assert_eq!(step["diagnostics"], "off");
        assert_eq!(step["converged"], true);
        assert_eq!(step["simSteps"]["authority"], 3);
        assert_eq!(step["simSteps"]["replicas"], 0);

        // Verify projected sync works cleanly for seat 0 and seat 199 with spatial culling.
        let pkt0 = room.sync_projected("player-0", 1, None, None, None).unwrap();
        assert_eq!(pkt0.binary.seat, 0);
        assert!(pkt0.selected_ids.contains(&"p0".to_owned()));
        assert!(!pkt0.selected_ids.contains(&"p199".to_owned()));

        let pkt199 = room.sync_projected("player-199", 1, None, None, None).unwrap();
        assert_eq!(pkt199.binary.seat, 199);
        assert!(pkt199.selected_ids.contains(&"p199".to_owned()));
        assert!(!pkt199.selected_ids.contains(&"p0".to_owned()));
    }

    #[test]
    fn sync_projected_batch_matches_sequential_sync_projected_across_32_seats() {
        const SEATS: usize = 32;
        let script = r#"return {step(f){
            const actors = {};
            const inputs = f.seatInputs || {};
            for (let i = 0; i < 32; i++) {
                const s = inputs[String(i)] || {};
                const dx = (s.moveX || 0) * 1.5;
                const bx = (i % 8) * 10;
                const bz = Math.floor(i / 8) * 10;
                actors['p' + i] = {translation: [bx + dx + f.tick * 0.25, 0, bz + ((i % 3) - 1) * f.tick * 0.1]};
                actors['hand' + i] = {translation: [bx + dx + f.tick * 0.25, 1, bz]};
            }
            actors.turretBase = {translation: [15 + f.tick * 0.1, 0, 15]};
            actors.turretBarrel = {translation: [15 + f.tick * 0.1, 1.5, 15]};
            return {
                state: {publicScore: f.tick * 3, secretSeed: "hidden", blueIntel: "flank-" + f.tick},
                actors
            };
        }}"#;
        let mut project = project::template("blank").unwrap();
        project.game.play.as_mut().unwrap().sdk = None;
        project.game.play.as_mut().unwrap().network = Some(
            serde_json::from_value(json!({
                "relevancy": {"cellSize": 16, "radius": 38, "dormancyTicks": 2, "byteBudget": 340},
                "stateVisibility": {
                    "publicScore": "all",
                    "secretSeed": "serverOnly",
                    "blueIntel": "team"
                },
                "stateTeams": {"blueIntel": "blue"}
            }))
            .unwrap(),
        );
        for i in 0..SEATS {
            let x = (i % 8) as f32 * 10.0;
            let z = (i / 8) as f32 * 10.0;
            project.scene.entities.push(
                serde_json::from_value(json!({
                    "id": format!("p{i}"), "name": format!("P{i}"),
                    "components": {"Transform": {"translation": [x, 0, z]}, "Driver": {}}
                }))
                .unwrap(),
            );
            project.scene.entities.push(
                serde_json::from_value(json!({
                    "id": format!("hand{i}"), "name": format!("Hand{i}"),
                    "components": {"Transform": {"translation": [x, 1, z]}, "Driver": {"visibility": "owner"}}
                }))
                .unwrap(),
            );
        }
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "secretVault", "name": "Vault",
                "components": {"Transform": {"translation": [10, 0, 10]}, "Driver": {"visibility": "serverOnly"}}
            }))
            .unwrap(),
        );
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "turretBase", "name": "Base",
                "components": {"Transform": {"translation": [15, 0, 15]}, "Driver": {}}
            }))
            .unwrap(),
        );
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "turretBarrel", "name": "Barrel", "parent": "turretBase",
                "components": {"Transform": {"translation": [0, 1.5, 0]}, "Driver": {}}
            }))
            .unwrap(),
        );
        project.scripts.insert(project.game.rules.clone(), script.into());
        let code = world::cook_rules(script).unwrap();
        let source = Source {
            project,
            code,
            seal: "projected-batch-32-seal".into(),
        };
        let seats: Vec<Seat> = (0..SEATS)
            .map(|i| Seat {
                axes: vec!["moveX".into(), "moveY".into()],
                entities: vec![format!("p{i}"), format!("hand{i}")],
                ui: false,
                team: Some(if i % 2 == 0 { "blue" } else { "red" }.into()),
            })
            .collect();

        let make_room = || {
            let mut cfg = scripted_config(&source, seats.clone());
            cfg.mode = ReplicationMode::Projected;
            cfg.diagnostics = DiagnosticsMode::Off;
            cfg.compact_inputs = true;
            let mut room = Room::new(cfg, &source).unwrap();
            for seat in 0..SEATS {
                join(&mut room, &source, &format!("player-{seat}"), seat).unwrap();
            }
            room
        };
        let mut seq_room = make_room();
        let mut batch_room = make_room();

        // Submit identical inputs across a handful of seats before advancing.
        for room in [&mut seq_room, &mut batch_room] {
            for (seat, val) in [(0usize, 0.5), (11, -0.75), (23, 0.25), (31, 1.0)] {
                room.apply(
                    &source,
                    "network.input",
                    &json!({
                        "client": format!("player-{seat}"),
                        "sequence": 1,
                        "tick": 1,
                        "input": {"moveX": val}
                    }),
                )
                .unwrap();
            }
        }

        // Verify baseline (tick 0) AND 4 incremental ticks under budget saturation & clock attachment.
        for step_idx in 0..=4u32 {
            if step_idx > 0 {
                seq_room
                    .apply(&source, "network.advance", &json!({"ticks": 1, "settle": true}))
                    .unwrap();
                batch_room
                    .apply(&source, "network.advance", &json!({"ticks": 1, "settle": true}))
                    .unwrap();
            }
            let after = if step_idx == 0 {
                None
            } else {
                Some(step_idx - 1)
            };
            let clock = Some(json!({"id": "clk-1", "state": "running", "tick": step_idx}));

            let mut seq_packets = Vec::with_capacity(SEATS);
            for seat in 0..SEATS {
                let id = format!("player-{seat}");
                let pkt = seq_room
                    .sync_projected(&id, 1, after, None, clock.clone())
                    .unwrap();
                seq_packets.push((id, pkt));
            }

            // Include an unknown client and a stale generation in the batch request list
            // to confirm invalid peers are cleanly skipped without disrupting ordering.
            let mut requests: Vec<ProjectedSyncRequest> = (0..SEATS)
                .map(|seat| ProjectedSyncRequest {
                    client_id: format!("player-{seat}"),
                    generation: 1,
                    after,
                    known: None,
                })
                .collect();
            requests.insert(
                0,
                ProjectedSyncRequest {
                    client_id: "ghost-peer".into(),
                    generation: 1,
                    after,
                    known: None,
                },
            );
            requests.push(ProjectedSyncRequest {
                client_id: "player-0".into(),
                generation: 99,
                after,
                known: None,
            });

            let batch_packets = batch_room
                .sync_projected_batch(&requests, clock.clone())
                .unwrap();
            assert_eq!(batch_packets.len(), SEATS);

            for seat in 0..SEATS {
                let (seq_id, seq_pkt) = &seq_packets[seat];
                let (batch_id, batch_pkt) = &batch_packets[seat];
                assert_eq!(batch_id, seq_id, "tick {step_idx} seat {seat} order mismatch");
                let seq_bin = codec::encode_delta(&seq_pkt.binary).unwrap();
                let batch_bin = codec::encode_delta(&batch_pkt.binary).unwrap();
                assert_eq!(
                    batch_bin, seq_bin,
                    "tick {step_idx} seat {seat} 0xB1 binary packet diverged"
                );
                assert_eq!(
                    batch_pkt.json, seq_pkt.json,
                    "tick {step_idx} seat {seat} JSON packet diverged"
                );
                assert_eq!(batch_pkt.projected_digest, seq_pkt.projected_digest);

                let seq_state = &seq_room.peers[seq_id].projection;
                let batch_state = &batch_room.peers[batch_id].projection;
                assert_eq!(batch_state.known_names, seq_state.known_names);
                assert_eq!(batch_state.sent_baselines, seq_state.sent_baselines);
                assert_eq!(batch_state.sent_components, seq_state.sent_components);
                assert_eq!(batch_state.starvation, seq_state.starvation);
                assert_eq!(batch_state.last_state_hash, seq_state.last_state_hash);
                assert_eq!(batch_state.last_tick, seq_state.last_tick);
                assert_eq!(batch_state.total_delivered, seq_state.total_delivered);
                assert_eq!(batch_state.total_deferred, seq_state.total_deferred);
            }
        }
    }
}
