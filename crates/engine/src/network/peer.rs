//! Replicas receive only encoded data. When host diagnostics are enabled, the
//! confirmed simulation executes each committed input once and speculation is
//! disposable. When `diagnostics: "off"` (the default for `pe host`, rooms
//! over 16 seats, and Server-Projected mode), the host holds lightweight peer
//! cursors and steps only 1 simulation per tick.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Delta {
    pub from: u32,
    pub to: u32,
    pub ack: u32,
    pub commits: Vec<Commit>,
    pub changed: Actors,
    pub removed: Vec<String>,
}
#[derive(Serialize, Deserialize)]
struct Baseline {
    handshake: Value,
    recording: Recording,
    actors: Actors,
    ack: u32,
}
pub(super) struct Forecast {
    tick: u32,
    digest: String,
    anchors: Actors,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Errors {
    samples: u32,
    misses: u32,
    corrections: u32,
    rewound_ticks: u32,
    replayed_ticks: u32,
    last_correction: Option<u32>,
    max_error_meters: f32,
    last_error_meters: f32,
    degraded_ticks: u32,
    repairs: u32,
}
pub(super) struct DiagnosticReplicas {
    pub confirmed: Run,
    pub predicted: Run,
    pub history: VecDeque<Forecast>,
}
pub(super) struct Peer {
    pub id: String,
    pub seat: usize,
    pub interest: Interest,
    pub upstream: Channel,
    pub downstream: Channel,
    /// Present only when host diagnostics allocate confirmed+predicted replicas for this seat.
    pub replicas: Option<DiagnosticReplicas>,
    pub confirmed_tick: u32,
    pub confirmed_digest: String,
    pub replica_steps: u64,
    pub proposals: VecDeque<Proposal>,
    pub pending_faults: Vec<Fault>,
    pub next: u32,
    pub last_requested: u32,
    pub last_arrival: u32,
    pub last_processed: u32,
    pub actors: Actors,
    pub previous_actors: Actors,
    sent_actors: Actors,
    pub previous_tick: u32,
    pub sent_tick: u32,
    pub ack: u32,
    pub status: Option<u32>,
    pub generation: u32,
    seen: BTreeSet<String>,
    pub errors: Errors,
    pub baseline_bytes: u64,
    /// Per-seat Server-Projected baseline, string table, and starvation accumulator.
    pub projection: relevancy::SeatProjectionState,
}

fn copy_current(run: &Run) -> Result<Run> {
    copy_current_with_patches(run, None)
}

fn copy_current_with_patches(
    run: &Run,
    hotpatches: Option<&hotpatch::HotPatchRuntime>,
) -> Result<Run> {
    // Start a private VM and navigation scratch arena. Ordinary saves are
    // still verified by Run.restore. Only a verified in-memory state can
    // seed speculation, never an arbitrary state supplied by a peer.
    let mut copy = if let Some(code) = hotpatches.and_then(|h| h.latest_script_bytecode()) {
        let mut r = sim(Run::new(
            run.template(),
            code,
            run.initial.seed,
            run.initial.player,
        ))?;
        sim(world::network_view::restore_verified_state(
            &mut r,
            run.state.clone(),
            &run.state.digest(),
        ))?;
        r
    } else {
        let mut r = sim(run.branch(0))?;
        r.state.clone_from(&run.state);
        r
    };
    // A new VM starts on the entry level. Prediction must use the current
    // level's navigation and behavior tables after a scene transition.
    if run.active_level().is_some() {
        copy.nav.clone_from(&run.nav);
    }
    copy.trail.clone_from(&run.trail);
    copy.horizon = run.state.tick;
    Ok(copy)
}
fn focus(seat: &Seat, state: &State) -> Actors {
    seat.entities
        .iter()
        .filter_map(|id| pose(state, id).map(|p| (id.clone(), p)))
        .collect()
}

impl Peer {
    pub fn has_replicas(&self) -> bool {
        self.replicas.is_some()
    }
    pub fn confirmed_tick(&self) -> u32 {
        self.replicas
            .as_ref()
            .map_or(self.confirmed_tick, |r| r.confirmed.state.tick)
    }
    pub fn confirmed_digest(&self) -> String {
        self.replicas
            .as_ref()
            .map_or_else(|| self.confirmed_digest.clone(), |r| r.confirmed.state.digest())
    }
    pub fn predicted_tick(&self) -> u32 {
        self.replicas
            .as_ref()
            .map_or(self.confirmed_tick, |r| r.predicted.state.tick)
    }
    pub fn predicted_digest(&self) -> String {
        self.replicas
            .as_ref()
            .map_or_else(|| self.confirmed_digest.clone(), |r| r.predicted.state.digest())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn attach(
        id: &str,
        seat: usize,
        generation: u32,
        interest: Interest,
        link: Impairment,
        source: &Source,
        cfg: &Config,
        auth: &Authority,
        hotpatches: &hotpatch::HotPatchRuntime,
        with_replicas: bool,
        trace: &mut Trace,
    ) -> Result<Self> {
        let actors = if cfg.mode == ReplicationMode::Projected {
            Actors::new()
        } else {
            interest.collect(&auth.run.state, &cfg.seats[seat])
        };

        let (replicas, confirmed_tick, confirmed_digest, seen, baseline_bytes) = if with_replicas {
            let baseline = Baseline {
                handshake: cfg.handshake(),
                recording: auth.run.recording(),
                actors: actors.clone(),
                ack: 0,
            };
            let data = serde_json::to_vec(&baseline)?;
            let base: Baseline = serde_json::from_slice(&data)?;
            ensure!(
                base.handshake == cfg.handshake(),
                "incompatible simulation or assets"
            );
            let confirmed = if auth.run.epochs().is_empty() {
                let mut c = source.run(cfg.seed)?;
                sim(c.restore(&base.recording))?;
                c
            } else {
                // After a live room hot-patch epoch, clone the verified current run directly
                // while retaining the hot-patched template/bytecode.
                copy_current_with_patches(&auth.run, Some(hotpatches))?
            };
            let predicted = copy_current_with_patches(&confirmed, Some(hotpatches))?;
            let tick = confirmed.state.tick;
            let digest = confirmed.state.digest();
            let seen: BTreeSet<String> = confirmed
                .events
                .iter()
                .fold(BTreeMap::<u32, Vec<_>>::new(), |mut m, e| {
                    m.entry(e.tick).or_default().push(e.clone());
                    m
                })
                .values()
                .flat_map(|v| event_ids(v))
                .collect();
            trace.note(
                "baseline",
                id,
                json!({"bytes":data.len(),"tick":tick,"seat":seat,"generation":generation,
                "actors":base.actors.len(),"digest":digest}),
            );
            (
                Some(DiagnosticReplicas {
                    confirmed,
                    predicted,
                    history: VecDeque::new(),
                }),
                tick,
                digest,
                seen,
                data.len() as u64,
            )
        } else {
            let tick = auth.run.state.tick;
            let digest = auth.run.state.digest();
            let seen: BTreeSet<String> = auth
                .run
                .events
                .iter()
                .fold(BTreeMap::<u32, Vec<_>>::new(), |mut m, e| {
                    m.entry(e.tick).or_default().push(e.clone());
                    m
                })
                .values()
                .flat_map(|v| event_ids(v))
                .collect();
            trace.note(
                "baseline",
                id,
                json!({"bytes":0,"tick":tick,"seat":seat,"generation":generation,
                "actors":actors.len(),"digest":digest,"diagnosticReplica":false}),
            );
            (None, tick, digest, seen, 0)
        };

        Ok(Self {
            id: id.to_owned(),
            seat,
            generation,
            interest,
            upstream: Channel::new(id, "input", link, cfg.seed),
            downstream: Channel::new(id, "state", link, cfg.seed),
            replicas,
            confirmed_tick,
            confirmed_digest,
            replica_steps: 0,
            next: 1,
            last_requested: confirmed_tick,
            last_arrival: confirmed_tick,
            last_processed: 0,
            sent_tick: confirmed_tick,
            previous_tick: confirmed_tick,
            actors: actors.clone(),
            previous_actors: actors.clone(),
            sent_actors: actors,
            ack: 0,
            status: None,
            seen,
            pending_faults: vec![],
            proposals: VecDeque::new(),
            errors: Errors::default(),
            baseline_bytes,
            projection: relevancy::SeatProjectionState::default(),
        })
    }

    /// Restore a lightweight peer cursor from a verified journal checkpoint.
    #[allow(clippy::too_many_arguments)]
    pub fn from_checkpoint(
        id: String,
        seat: usize,
        generation: u32,
        next: u32,
        ack: u32,
        last_requested: u32,
        last_arrival: u32,
        last_processed: u32,
        status: Option<u32>,
        interest: Interest,
        link: Impairment,
        cfg: &Config,
        auth: &Authority,
        with_replicas: bool,
    ) -> Result<Self> {
        let tick = auth.run.state.tick;
        let digest = auth.run.state.digest();
        let actors = if cfg.mode == ReplicationMode::Projected {
            Actors::new()
        } else {
            interest.collect(&auth.run.state, &cfg.seats[seat])
        };
        let replicas = if with_replicas {
            let confirmed = copy_current(&auth.run)?;
            let predicted = copy_current(&auth.run)?;
            Some(DiagnosticReplicas {
                confirmed,
                predicted,
                history: VecDeque::new(),
            })
        } else {
            None
        };
        Ok(Self {
            id: id.clone(),
            seat,
            interest,
            upstream: Channel::new(&id, "input", link, cfg.seed),
            downstream: Channel::new(&id, "state", link, cfg.seed),
            replicas,
            confirmed_tick: tick,
            confirmed_digest: digest,
            replica_steps: 0,
            proposals: VecDeque::new(),
            pending_faults: vec![],
            next,
            last_requested,
            last_arrival,
            last_processed,
            actors: actors.clone(),
            previous_actors: actors.clone(),
            sent_actors: actors,
            previous_tick: tick,
            sent_tick: tick,
            ack,
            status,
            generation,
            seen: BTreeSet::new(),
            errors: Errors::default(),
            baseline_bytes: 0,
            projection: relevancy::SeatProjectionState::default(),
        })
    }

    pub fn submit(
        &mut self,
        cfg: &Config,
        state: &State,
        tick: u32,
        now: u32,
        a: &Value,
        trace: &mut Trace,
    ) -> Result<Value> {
        ensure!(self.status.is_none(), "reconnect before sending input");
        let p = Proposal::parse(
            a,
            &self.id,
            self.seat,
            self.next,
            tick.max(self.last_requested) + 1,
        )?;
        let validation_state = self
            .replicas
            .as_ref()
            .map_or(state, |r| &r.confirmed.state);
        p.validate(cfg, validation_state, self.seat)?;
        ensure!(
            p.tick > self.last_requested && p.tick > tick,
            "send at most one input per seat per tick, in tick order"
        );
        let extra = a.int("delayTicks", 0)?;
        ensure!(extra <= 240, "delayTicks must be at most 240");
        let data = serde_json::to_vec(&p)?;
        self.upstream.send(now, extra, data, trace)?;
        self.last_requested = p.tick;
        self.next += 1;
        let report = json!({"client":self.id,"seat":self.seat,"sequence":p.sequence,"requestedTick":p.tick,
            "generation":self.generation,"pending":self.proposals.len()+1});
        self.proposals.push_back(p);
        Ok(report)
    }
    pub fn upstream(
        &mut self,
        cfg: &Config,
        now: u32,
        auth: &mut Authority,
        trace: &mut Trace,
    ) -> Result<()> {
        while let Some(data) = self.upstream.receive(now, trace) {
            let p: Proposal = serde_json::from_slice(&data)?;
            ensure!(
                p.sequence == self.last_processed + 1,
                "input sequence gap or duplicate"
            );
            self.last_arrival =
                auth.propose(cfg, self.seat, &self.id, p, self.last_arrival, trace)?;
            self.last_processed += 1;
        }
        Ok(())
    }
    pub fn send_delta(
        &mut self,
        cfg: &Config,
        auth: &Authority,
        now: u32,
        trace: &mut Trace,
    ) -> Result<()> {
        let to = auth.run.state.tick;
        if to == self.sent_tick || !self.downstream.available() {
            return Ok(());
        }
        // In Server-Projected mode, wire deltas are generated on demand via
        // `relevancy::project_for_seat` from the shared quantize-once `TickSlab`
        // so secret server state never crosses the lockstep delta channel.
        if cfg.mode == ReplicationMode::Projected {
            let ack = auth.processed.get(&self.id).copied().unwrap_or(self.ack);
            self.ack = self.ack.max(ack);
            self.proposals.retain(|p| p.sequence > self.ack);
            self.previous_tick = self.sent_tick;
            self.sent_tick = to;
            self.confirmed_tick = to;
            self.confirmed_digest = auth.run.state.digest();
            return Ok(());
        }
        let commits = auth
            .commits_range(self.sent_tick, to)
            .map(|slice| slice.to_vec())
            .unwrap_or_default();
        let actors = self
            .interest
            .collect(&auth.run.state, &cfg.seats[self.seat]);
        let changed = actors
            .iter()
            .filter(|(id, p)| self.sent_actors.get(*id) != Some(*p))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let removed = self
            .sent_actors
            .keys()
            .filter(|id| !actors.contains_key(*id))
            .cloned()
            .collect();
        let delta = Delta {
            from: self.sent_tick,
            to,
            ack: auth.processed.get(&self.id).copied().unwrap_or_default(),
            commits,
            changed,
            removed,
        };
        let payload = serde_json::to_vec(&delta)?;
        trace.note(
            "replication",
            &self.id,
            json!({"from":self.sent_tick,"to":to,"ack":delta.ack,"actors":actors.len(),
            "changed":delta.changed.len(),"removed":delta.removed.len(),"bytes":payload.len()}),
        );
        self.downstream.send(now, 0, payload, trace)?;
        self.sent_tick = to;
        self.sent_actors = actors;
        Ok(())
    }
    pub fn predict(
        &mut self,
        cfg: &Config,
        target: u32,
        hotpatches: &hotpatch::HotPatchRuntime,
        trace: &mut Trace,
        replay: bool,
    ) -> Result<()> {
        let Some(rep) = &mut self.replicas else {
            return Ok(());
        };
        let limit = target.min(rep.confirmed.state.tick + cfg.max_prediction);
        let mut last = rep.confirmed.state.tick;
        let mut schedule = BTreeMap::new();
        for p in &self.proposals {
            last = p.tick.max(last + 1);
            schedule.insert(last, p);
        }
        while rep.predicted.state.tick < limit && rep.predicted.state.result.is_none() {
            let tick = rep.predicted.state.tick + 1;
            hotpatches.apply_for_replica(&mut rep.predicted, tick)?;
            let local = schedule.get(&tick).copied().into_iter().collect::<Vec<_>>();
            let cmds = compose(cfg, &rep.predicted.state, &local)?;
            for c in cmds {
                sim(rep.predicted.enqueue(c))?;
            }
            sim(rep.predicted.step())?;
            self.replica_steps += 1;
            if replay {
                self.errors.replayed_ticks += 1;
            }
            rep.history.push_back(Forecast {
                tick,
                digest: rep.predicted.state.digest(),
                anchors: focus(&cfg.seats[self.seat], &rep.predicted.state),
            });
        }
        if target > limit && !replay {
            self.errors.degraded_ticks += 1;
            if self.errors.degraded_ticks == 1 {
                trace.note(
                    "degraded",
                    &self.id,
                    json!({"limit":limit,"lastAckTick":rep.confirmed.state.tick}),
                );
            }
        }
        Ok(())
    }
    pub fn receive(
        &mut self,
        cfg: &Config,
        auth: &Authority,
        hotpatches: &hotpatch::HotPatchRuntime,
        now: u32,
        trace: &mut Trace,
    ) -> Result<()> {
        while let Some(bytes) = self.downstream.receive(now, trace) {
            let delta: Delta = serde_json::from_slice(&bytes)?;
            let current_tick = self.confirmed_tick();
            ensure!(
                delta.from == current_tick
                    && (delta.commits.is_empty()
                        || delta.commits.len() == (delta.to - delta.from) as usize),
                "non-contiguous server snapshot"
            );
            let mut first_error = None;
            if let Some(rep) = &mut self.replicas {
                ensure!(
                    delta.commits.len() == (delta.to - delta.from) as usize,
                    "non-contiguous server snapshot"
                );
                for commit in &delta.commits {
                    ensure!(
                        commit.tick == rep.confirmed.state.tick + 1,
                        "bad commit order"
                    );
                    hotpatches.apply_for_replica(&mut rep.confirmed, commit.tick)?;
                    let start = rep.confirmed.events.len();
                    for cmd in &commit.commands {
                        sim(rep.confirmed.enqueue(cmd.clone()))?;
                    }
                    sim(rep.confirmed.step())?;
                    self.replica_steps += 1;
                    let injected = self.pending_faults.iter().any(|f| f.tick == commit.tick);
                    for f in &self.pending_faults {
                        if f.tick == commit.tick {
                            f.apply(&mut rep.confirmed.state)?;
                        }
                    }
                    self.pending_faults.retain(|f| f.tick > commit.tick);
                    if rep.confirmed.state.digest() != commit.digest {
                        let expected = sim(auth.run.branch(commit.tick))?;
                        trace.mismatch(&self.id, &expected.state, &rep.confirmed.state, injected)?;
                        let bytes = serde_json::to_vec(&expected.recording())?;
                        sim(rep.confirmed.restore(&serde_json::from_slice(&bytes)?))?;
                        ensure!(
                            rep.confirmed.state.digest() == commit.digest,
                            "baseline replay mismatch at tick {}",
                            commit.tick
                        );
                        self.errors.repairs += 1;
                        self.baseline_bytes += bytes.len() as u64;
                        trace.note(
                            "repair",
                            &self.id,
                            json!({"tick":commit.tick,"baselineBytes":bytes.len()}),
                        );
                    }
                    let actual = event_ids(&rep.confirmed.events[start..]);
                    ensure!(
                        actual == commit.events,
                        "event ledger mismatch at tick {}",
                        commit.tick
                    );
                    for id in actual {
                        if self.seen.insert(id.clone()) {
                            trace.note("event", &self.id, json!({"tick":commit.tick,"event":id}));
                        }
                    }
                    if rep.history.front().is_some_and(|f| f.tick == commit.tick) {
                        let f = rep.history.pop_front().unwrap();
                        let error = f
                            .anchors
                            .iter()
                            .filter_map(|(id, a)| {
                                pose(&rep.confirmed.state, id).map(|p| distance(p.at, a.at))
                            })
                            .fold(0_f32, f32::max);
                        let ok = f.digest == commit.digest;
                        self.errors.samples += 1;
                        self.errors.last_error_meters = error;
                        self.errors.max_error_meters = self.errors.max_error_meters.max(error);
                        if !ok {
                            self.errors.misses += 1;
                            first_error.get_or_insert(commit.tick);
                        }
                        trace.note("prediction",&self.id,json!({"tick":commit.tick,"match":ok,"predicted":f.digest,
                            "authoritative":commit.digest,"maxOwnedErrorMeters":error,"anchors":f.anchors.len()}));
                    }
                }
                self.confirmed_tick = rep.confirmed.state.tick;
                self.confirmed_digest = rep.confirmed.state.digest();
            } else {
                // Lightweight peer cursor (diagnostics: "off" or unsampled seat):
                // zero host replica stepping; track commits, events and digests directly.
                for commit in &delta.commits {
                    for id in &commit.events {
                        if self.seen.insert(id.clone()) {
                            trace.note("event", &self.id, json!({"tick":commit.tick,"event":id}));
                        }
                    }
                    self.confirmed_tick = commit.tick;
                    self.confirmed_digest = commit.digest.clone();
                }
                if delta.commits.is_empty() {
                    self.confirmed_tick = delta.to;
                    self.confirmed_digest = auth.run.state.digest();
                }
            }
            ensure!(
                delta.ack >= self.ack && delta.ack < self.next,
                "invalid server acknowledgment"
            );
            self.ack = delta.ack;
            self.proposals.retain(|p| p.sequence > self.ack);
            self.previous_tick = delta.from;
            self.previous_actors.clone_from(&self.actors);
            for id in delta.removed {
                self.actors.remove(&id);
            }
            self.actors.extend(delta.changed);
            if let Some(rep) = &mut self.replicas {
                let old = rep.predicted.state.tick;
                if first_error.is_some() || old < delta.to {
                    rep.predicted = copy_current_with_patches(&rep.confirmed, Some(hotpatches))?;
                    rep.history.clear();
                    let replay = old.saturating_sub(delta.to);
                    if let Some(at) = first_error {
                        self.errors.corrections += 1;
                        self.errors.last_correction = Some(at);
                        self.errors.rewound_ticks += old.saturating_sub(at) + 1;
                        trace.note("rollback",&self.id,json!({"tick":at,"previousHead":old,"restoreTick":delta.to,
                            "replayTicks":replay,"remainingInputs":self.proposals.len(),"ack":self.ack}));
                    }
                    self.predict(cfg, old, hotpatches, trace, true)?;
                }
            }
        }
        Ok(())
    }
    pub fn interpolate(&self, t: f32) -> Actors {
        self.actors
            .iter()
            .map(|(id, p)| {
                let old = self.previous_actors.get(id).unwrap_or(p);
                (id.clone(), old.blend(p, t))
            })
            .collect()
    }
    pub fn summary(&self, cfg: &Config, server: u32) -> Value {
        let tick = self.confirmed_tick();
        let digest = self.confirmed_digest();
        let pred_tick = self.predicted_tick();
        let pred_digest = self.predicted_digest();
        let lag = server.saturating_sub(tick);
        let status = if let Some(until) = self.status {
            if server < until {
                "disconnected"
            } else {
                "expired"
            }
        } else if lag > cfg.max_prediction {
            "degraded"
        } else {
            "connected"
        };
        json!({"client":self.id,"generation":self.generation,"seat":self.seat,"status":status,"graceUntil":self.status,
            "tick":tick,"digest":digest,"predictedTick":pred_tick,"predicted":pred_digest,
            "diagnosticReplica":self.has_replicas(),
            "pending":self.proposals.len(),"ack":self.ack,"next":self.next,"lag":lag,"actors":self.actors.len(),
            "wire":{"input":self.upstream.counters(),"state":self.downstream.counters(),"baselineBytes":self.baseline_bytes},
            "prediction":self.errors,"events":self.seen.len(),"link":self.upstream.link,"interest":self.interest})
    }
}
