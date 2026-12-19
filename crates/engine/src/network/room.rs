use super::*;

pub(super) struct Room {
    pub config: Config,
    pub server: Authority,
    pub peers: BTreeMap<String, Peer>,
    pub clock: u32,
    pub trace: Trace,
    pub interventions: u32,
    pub closed: bool,
}
impl Room {
    pub fn new(config: Config, source: &Source) -> Result<Self> {
        let run = source.run(config.seed)?;
        ensure!(
            run.simulation == config.simulation && config.seal == source.seal,
            "network build or simulation changed"
        );
        Ok(Self {
            config,
            server: Authority::new(run),
            peers: BTreeMap::new(),
            clock: 0,
            trace: Trace::default(),
            interventions: 0,
            closed: false,
        })
    }
    pub fn tick(&self) -> u32 {
        self.server.run.state.tick
    }
    pub(super) fn peers_at(&self, seat: usize) -> Option<&Peer> {
        self.peers
            .values()
            .find(|p| p.seat == seat && p.status.is_none_or(|until| until > self.tick()))
    }
    fn owner_list(&self) -> Vec<u8> {
        (0..self.config.seats.len())
            .filter(|&i| self.peers_at(i).is_some())
            .map(|i| i as u8)
            .collect()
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
        let mut peer = Peer::attach(
            id,
            seat,
            generation,
            interest,
            link,
            source,
            &self.config,
            &self.server,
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
                p.predict(&self.config, tick, &mut self.trace, false)?;
            }
            let active = self.owner_list();
            self.server
                .advance(&self.config, &active, &mut self.trace)?;
            for p in self.peers.values_mut().filter(|p| p.status.is_none()) {
                if tick % self.config.snapshot_ticks == 0 {
                    p.send_delta(&self.config, &self.server, self.clock, &mut self.trace)?;
                }
                p.receive(&self.config, &self.server, self.clock, &mut self.trace)?;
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
                    p.receive(&self.config, &self.server, self.clock, &mut self.trace)?;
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
                        p.submit(&self.config, tick, self.clock, a, &mut self.trace)
                    }
                    "network.inject" => {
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
            json!({"seat":i,"client":owner.map(|p|&p.id),"reservedUntil":owner.and_then(|p|p.status),
                "axes":seat.axes,"entities":seat.entities,"ui":seat.ui})
        }).collect::<Vec<_>>())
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
            .map(|p| p.confirmed.state.tick)
            .min()
            .unwrap_or(self.tick());
        let synced = !active.is_empty()
            && active.iter().all(|p| {
                p.confirmed.state.tick == self.tick()
                    && p.confirmed.state.digest() == digest
                    && p.predicted.state.digest() == digest
            });
        let clients = self
            .peers
            .values()
            .map(|p| p.summary(&self.config, self.tick()))
            .collect::<Vec<_>>();
        json!({"server":{"digest":digest,"tick":self.tick(),"inputs":self.server.run.inputs.values().map(Vec::len).sum::<usize>(),
            "events":self.server.run.events.len(),"pending":self.server.scheduled.values().map(Vec::len).sum::<usize>(),
            "ended":self.server.run.state.result.is_some()||self.tick()>=self.server.run.state.limit},
            "clients":clients,"ownership":self.ownership(),"converged":synced,"confirmedTick":confirmed,
            "wireTick":self.clock,"snapshotTicks":self.config.snapshot_ticks,"maxPrediction":self.config.max_prediction,
            "diagnostic":self.interventions>0,"closed":self.closed,"handshake":self.config.handshake()})
    }
    pub fn peer(&self, id: &str) -> Result<&Peer> {
        self.peers.get(id).context("unknown client")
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
        let run = match (peer, view) {
            (Some(p), "predicted") => &p.predicted,
            (Some(p), "confirmed" | "replicated") => &p.confirmed,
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
        (tick > 0)
            .then(|| self.server.commits.get(tick as usize - 1))
            .flatten()
            .map(|c| c.digest.as_str())
    }
    /// A client that names the digest of its confirmed tick may hold history
    /// this authority never committed: after host migration it can be ahead
    /// of the new authority, or hold ticks the new one replaced. Such a
    /// client gets a full baseline, never deltas on top of a different past.
    fn cursor(&self, after: Option<u32>, known: Option<&str>, end: u32) -> (Option<u32>, bool) {
        match (after, known) {
            (Some(tick), Some(digest))
                if tick > end || (tick > 0 && self.committed(tick) != Some(digest)) =>
            {
                (None, true)
            }
            _ => (after, false),
        }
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
        let end = p.confirmed.state.tick;
        let (after, rewound) = self.cursor(after, known, end);
        let start = after.unwrap_or(0);
        ensure!(start <= end, "cursor beyond last confirmed tick");
        let baseline = after.is_none() || end - start > 180;
        let settings = &self.config.seats[p.seat];
        let mut response = json!({"protocol":PROTOCOL,"role":"player","spectator":false,"client":id,"generation":generation,"seat":p.seat,
            "handshake":self.config.handshake(),"slot":settings,"ownership":self.ownership(),"serverTick":self.tick(),
            "status":p.summary(&self.config,self.tick())["status"],"from":start,"to":end,"ack":p.ack,"next":p.next,
            "maxPrediction":self.config.max_prediction,"lastRequested":p.last_requested,"digest":p.confirmed.state.digest()});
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
            response["recording"] = json!(serde_json::to_string(&p.confirmed.recording())?);
            // Late joins begin at the current state. A client that was
            // previously in sync may have missed committed sound and goal
            // IDs while outside the ordinary 180-tick window.
            if after.is_some() {
                let commits = &self.server.commits[start as usize..end as usize];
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
            for c in &self.server.commits[start as usize..end as usize] {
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
        let (after, rewound) = self.cursor(after, known, end);
        let start = after.unwrap_or(0);
        ensure!(start <= end, "cursor beyond last confirmed tick");
        let baseline = after.is_none() || end - start > 180;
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
            if after.is_some() {
                let commits = &self.server.commits[start as usize..end as usize];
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
            for c in &self.server.commits[start as usize..end as usize] {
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
        assert!(validate_seats(&axis_seats(MAX_SEATS), &state).is_ok());
        for count in [0, MAX_SEATS + 1] {
            let error = validate_seats(&axis_seats(count), &state).unwrap_err();
            assert_eq!(error.to_string(), "assign one to 16 seats");
        }

        let mut room = scripted_room(&source, MAX_SEATS);
        for seat in 0..MAX_SEATS {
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
        for seat in (0..MAX_SEATS).rev() {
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
        assert_eq!(step["ownership"].as_array().unwrap().len(), MAX_SEATS);

        let play = room.server.run.state.play.as_ref().unwrap();
        for seat in 0..MAX_SEATS {
            assert_eq!(play.state[format!("p{seat}")], (seat as f64 + 1.) / 100.);
        }
        // All sixteen proposals for tick 1 became one canonical control record.
        assert_eq!(room.server.commits[0].commands.len(), 1);
        let digest = room.server.run.state.digest();
        assert_eq!(room.peers.len(), MAX_SEATS);
        for peer in room.peers.values() {
            assert_eq!(peer.confirmed.state.digest(), digest);
            assert_eq!(peer.predicted.state.digest(), digest);
            assert_eq!(peer.ack, 1);
        }
    }

    #[test]
    fn client_history_and_journal_budgets_grow_only_past_eight_seats() {
        let source = scripted_source(AXIS_SCRIPT);
        for (seats, history, operations) in
            [(1, 32, 10_000), (8, 32, 10_000), (9, 36, 20_000), (16, 64, 20_000)]
        {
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
}
