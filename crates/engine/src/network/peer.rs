//! Replicas receive only encoded data. The confirmed simulation executes each
//! committed input once. Speculation and its event history are disposable.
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
struct Forecast {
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
pub(super) struct Peer {
    pub id: String,
    pub seat: usize,
    pub interest: Interest,
    pub upstream: Channel,
    pub downstream: Channel,
    pub confirmed: Run,
    pub predicted: Run,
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
    history: VecDeque<Forecast>,
}

fn copy_current(run: &Run) -> Result<Run> {
    // Start a private VM and navigation scratch arena. Ordinary saves are
    // still verified by Run.restore. Only a verified in-memory state can
    // seed speculation, never an arbitrary state supplied by a peer.
    let mut copy = sim(run.branch(0))?;
    copy.state.clone_from(&run.state);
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
    pub fn attach(
        id: &str,
        seat: usize,
        generation: u32,
        interest: Interest,
        link: Impairment,
        source: &Source,
        cfg: &Config,
        auth: &Authority,
        trace: &mut Trace,
    ) -> Result<Self> {
        let actors = interest.collect(&auth.run.state, &cfg.seats[seat]);
        let baseline = Baseline {
            handshake: cfg.handshake(),
            recording: auth.run.recording(),
            actors,
            ack: 0,
        };
        let data = serde_json::to_vec(&baseline)?;
        let base: Baseline = serde_json::from_slice(&data)?;
        ensure!(
            base.handshake == cfg.handshake(),
            "incompatible simulation or assets"
        );
        let mut confirmed = source.run(cfg.seed)?;
        sim(confirmed.restore(&base.recording))?;
        let predicted = copy_current(&confirmed)?;
        let tick = confirmed.state.tick;
        trace.note(
            "baseline",
            id,
            json!({"bytes":data.len(),"tick":tick,"seat":seat,"generation":generation,
            "actors":base.actors.len(),"digest":confirmed.state.digest()}),
        );
        let seen = confirmed
            .events
            .iter()
            .fold(BTreeMap::<u32, Vec<_>>::new(), |mut m, e| {
                m.entry(e.tick).or_default().push(e.clone());
                m
            })
            .values()
            .flat_map(|v| event_ids(v))
            .collect();
        Ok(Self {
            id: id.to_owned(),
            seat,
            generation,
            interest,
            upstream: Channel::new(id, "input", link, cfg.seed),
            downstream: Channel::new(id, "state", link, cfg.seed),
            confirmed,
            predicted,
            next: 1,
            last_requested: tick,
            last_arrival: tick,
            last_processed: 0,
            sent_tick: tick,
            previous_tick: tick,
            actors: base.actors.clone(),
            previous_actors: base.actors.clone(),
            sent_actors: base.actors,
            ack: 0,
            status: None,
            seen,
            pending_faults: vec![],
            proposals: VecDeque::new(),
            errors: Errors::default(),
            history: VecDeque::new(),
            baseline_bytes: data.len() as u64,
        })
    }
    pub fn submit(
        &mut self,
        cfg: &Config,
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
        p.validate(cfg, &self.confirmed.state, self.seat)?;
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
            commits: auth.commits[self.sent_tick as usize..to as usize].to_vec(),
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
        trace: &mut Trace,
        replay: bool,
    ) -> Result<()> {
        let limit = target.min(self.confirmed.state.tick + cfg.max_prediction);
        let mut last = self.confirmed.state.tick;
        let mut schedule = BTreeMap::new();
        for p in &self.proposals {
            last = p.tick.max(last + 1);
            schedule.insert(last, p);
        }
        while self.predicted.state.tick < limit && self.predicted.state.result.is_none() {
            let tick = self.predicted.state.tick + 1;
            let local = schedule.get(&tick).copied().into_iter().collect::<Vec<_>>();
            let cmds = compose(cfg, &self.predicted.state, &local)?;
            for c in cmds {
                sim(self.predicted.enqueue(c))?;
            }
            sim(self.predicted.step())?;
            if replay {
                self.errors.replayed_ticks += 1;
            }
            self.history.push_back(Forecast {
                tick,
                digest: self.predicted.state.digest(),
                anchors: focus(&cfg.seats[self.seat], &self.predicted.state),
            });
        }
        if target > limit && !replay {
            self.errors.degraded_ticks += 1;
            if self.errors.degraded_ticks == 1 {
                trace.note(
                    "degraded",
                    &self.id,
                    json!({"limit":limit,"lastAckTick":self.confirmed.state.tick}),
                );
            }
        }
        Ok(())
    }
    pub fn receive(
        &mut self,
        cfg: &Config,
        auth: &Authority,
        now: u32,
        trace: &mut Trace,
    ) -> Result<()> {
        while let Some(bytes) = self.downstream.receive(now, trace) {
            let delta: Delta = serde_json::from_slice(&bytes)?;
            ensure!(
                delta.from == self.confirmed.state.tick
                    && delta.commits.len() == (delta.to - delta.from) as usize,
                "non-contiguous server snapshot"
            );
            let mut first_error = None;
            for commit in &delta.commits {
                ensure!(
                    commit.tick == self.confirmed.state.tick + 1,
                    "bad commit order"
                );
                let start = self.confirmed.events.len();
                for cmd in &commit.commands {
                    sim(self.confirmed.enqueue(cmd.clone()))?;
                }
                sim(self.confirmed.step())?;
                let injected = self.pending_faults.iter().any(|f| f.tick == commit.tick);
                for f in &self.pending_faults {
                    if f.tick == commit.tick {
                        f.apply(&mut self.confirmed.state)?;
                    }
                }
                self.pending_faults.retain(|f| f.tick > commit.tick);
                if self.confirmed.state.digest() != commit.digest {
                    // Resolve field diagnostics from a trusted historical
                    // server run only when the received commitment fails.
                    let expected = sim(auth.run.branch(commit.tick))?;
                    trace.mismatch(&self.id, &expected.state, &self.confirmed.state, injected)?;
                    let bytes = serde_json::to_vec(&expected.recording())?;
                    sim(self.confirmed.restore(&serde_json::from_slice(&bytes)?))?;
                    ensure!(
                        self.confirmed.state.digest() == commit.digest,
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
                let actual = event_ids(&self.confirmed.events[start..]);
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
                if self.history.front().is_some_and(|f| f.tick == commit.tick) {
                    let f = self.history.pop_front().unwrap();
                    let error = f
                        .anchors
                        .iter()
                        .filter_map(|(id, a)| {
                            pose(&self.confirmed.state, id).map(|p| distance(p.at, a.at))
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
            let old = self.predicted.state.tick;
            if first_error.is_some() || old < delta.to {
                self.predicted = copy_current(&self.confirmed)?;
                self.history.clear();
                let replay = old.saturating_sub(delta.to);
                if let Some(at) = first_error {
                    self.errors.corrections += 1;
                    self.errors.last_correction = Some(at);
                    self.errors.rewound_ticks += old.saturating_sub(at) + 1;
                    trace.note("rollback",&self.id,json!({"tick":at,"previousHead":old,"restoreTick":delta.to,
                        "replayTicks":replay,"remainingInputs":self.proposals.len(),"ack":self.ack}));
                }
                self.predict(cfg, old, trace, true)?;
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
        let lag = server.saturating_sub(self.confirmed.state.tick);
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
            "tick":self.confirmed.state.tick,"digest":self.confirmed.state.digest(),
            "predictedTick":self.predicted.state.tick,"predicted":self.predicted.state.digest(),
            "pending":self.proposals.len(),"ack":self.ack,"next":self.next,"lag":lag,"actors":self.actors.len(),
            "wire":{"input":self.upstream.counters(),"state":self.downstream.counters(),"baselineBytes":self.baseline_bytes},
            "prediction":self.errors,"events":self.seen.len(),"link":self.upstream.link,"interest":self.interest})
    }
}
