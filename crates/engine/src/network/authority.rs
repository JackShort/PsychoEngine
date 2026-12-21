//! The sole writer of committed state. Each seat can propose only its
//! declared axes or orders. Every transition still runs the game's policy.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proposal {
    pub sequence: u32,
    pub seat: usize,
    pub tick: u32,
    pub command: Command,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<RangeCheck>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RangeCheck {
    tick: u32,
    observer: String,
    target: String,
    meters: f32,
}
impl RangeCheck {
    fn check(&self, cfg: &Config, seat: usize, run: &Run) -> Result<Value> {
        ensure!(
            self.tick <= run.state.tick && run.state.tick - self.tick <= cfg.lag_ticks,
            "observation outside lag compensation window"
        );
        ensure!(
            cfg.seats[seat].entities.contains(&self.observer),
            "observer not owned by this seat"
        );
        ensure!(
            self.meters.is_finite() && self.meters >= 0. && self.meters <= 1e5,
            "invalid requested distance"
        );
        let prev = sim(run.branch(self.tick))?;
        let a = pose(&prev.state, &self.observer).context("observer missing at sample tick")?;
        let b = pose(&prev.state, &self.target).context("subject missing at sample tick")?;
        let d = distance(a.at, b.at);
        Ok(
            json!({"sampleTick":self.tick,"age":run.state.tick-self.tick,"meters":d,"within":d<=self.meters,
            "observer":self.observer,"target":self.target,"digest":prev.state.digest()}),
        )
    }
}
impl Proposal {
    pub fn parse(
        a: &Value,
        client: &str,
        seat: usize,
        next: u32,
        default_tick: u32,
    ) -> Result<Self> {
        let sequence = a.int("sequence", next)?;
        ensure!(sequence == next, "expected sequence {next}");
        let tick = a.int("tick", default_tick)?;
        let mut command = match (a.get("input"), a.get("command")) {
            (Some(value), None) => Command {
                action: Action::Input,
                input: value.clone(),
                ..Default::default()
            },
            (None, Some(value)) => {
                for key in ["tick", "seat", "id", "controlledSeats"] {
                    ensure!(value.get(key).is_none(), "the server assigns {key}");
                }
                serde_json::from_value(value.clone())?
            }
            _ => bail!("supply exactly one input record or command"),
        };
        command.seat = seat as u8;
        command.tick = tick;
        command.id = format!("net-{}-{sequence}", &world::digest(client.as_bytes())[..16]);
        let condition = a
            .get("condition")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?;
        Ok(Self {
            sequence,
            seat,
            tick,
            command,
            condition,
        })
    }
    pub fn validate(&self, cfg: &Config, state: &State, owner: usize) -> Result<()> {
        ensure!(
            self.command.controlled_seats.is_empty()
                && self.seat == owner
                && self.command.seat as usize == owner,
            "seat does not belong to the connection"
        );
        ensure!(
            self.tick == self.command.tick
                && self.tick <= state.limit
                && self.tick <= state.tick + 120,
            "invalid input tick"
        );
        ensure!(
            self.tick > 0 && self.command.id.len() <= 96,
            "invalid envelope"
        );
        let p = &self.command;
        let seat = &cfg.seats[owner];
        ensure!(
            p.entity.as_deref().is_none_or(world::valid_id),
            "invalid order entity"
        );
        if state.play.is_none() {
            ensure!(
                p.input.is_null(),
                "ordinary orders cannot include script input"
            );
            ensure!(
                p.groups.len() <= world::MAX_GROUPS
                    && p.groups.iter().collect::<BTreeSet<_>>().len() == p.groups.len(),
                "repeated or excessive groups in one order"
            );
        }
        if state.play.is_some() {
            ensure!(
                p.action == Action::Input
                    && p.groups.is_empty()
                    && p.entity.is_none()
                    && p.target.is_none()
                    && p.point.is_none()
                    && p.facing.is_none()
                    && !p.append,
                "scripted scene expects a control record"
            );
            sim(world::controls(&p.input))?;
            if let Some(events) = p.input.get("uiEvents") {
                let list = events.as_array().context("uiEvents must be a list")?;
                ensure!(
                    list.len() <= 32 && events.to_string().len() <= 8192,
                    "seat {owner} UI event list exceeds per-seat budget"
                );
            }
            for key in p.input.as_object().unwrap().keys() {
                ensure!(
                    seat.axes.contains(key) || (seat.ui && key == "uiEvents"),
                    "seat {owner} does not own {key}"
                );
            }
        } else if state.walker.is_some() {
            ensure!(
                owner == 0
                    && matches!(
                        p.action,
                        Action::Walk | Action::Use | Action::Choose | Action::Cancel | Action::Dash
                    ),
                "unexpected walker input"
            );
        } else {
            ensure!(
                matches!(
                    p.action,
                    Action::Hold
                        | Action::Move
                        | Action::Engage
                        | Action::Advance
                        | Action::Rally
                        | Action::Regroup
                ),
                "unexpected army action"
            );
            ensure!(
                !p.groups.is_empty()
                    && p.groups.len() <= world::MAX_GROUPS
                    && p.groups.iter().all(|&i| state
                        .groups
                        .get(i)
                        .is_some_and(|g| g.owner as usize == owner)),
                "seat {owner} does not own that formation"
            );
        }
        ensure!(
            serde_json::to_vec(&self.command)?.len() <= 16384,
            "input exceeds 16 KiB"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Commit {
    pub tick: u32,
    pub digest: String,
    pub commands: Vec<Command>,
    pub events: Vec<String>,
}
pub(super) struct Due {
    pub client: String,
    pub proposal: Proposal,
}
pub(super) struct Authority {
    pub run: Run,
    pub commits: Vec<Commit>,
    /// Tick immediately before `commits[0]` (0 for uncompacted rooms).
    pub commits_base_tick: u32,
    /// Total authoritative simulation steps executed by this authority.
    pub authority_steps: u64,
    pub scheduled: BTreeMap<u32, Vec<Due>>,
    pub processed: BTreeMap<String, u32>,
    /// Authoritative simulation tick at which each client's latest `processed` sequence executed.
    pub processed_tick: BTreeMap<String, u32>,
    pub controllers: Vec<u8>,
}
impl Authority {
    pub fn new(run: Run) -> Self {
        let base = run.state.tick;
        Self {
            run,
            commits: vec![],
            commits_base_tick: base,
            authority_steps: 0,
            scheduled: BTreeMap::new(),
            processed: BTreeMap::new(),
            processed_tick: BTreeMap::new(),
            controllers: vec![],
        }
    }
    pub fn commit_at(&self, tick: u32) -> Option<&Commit> {
        if tick == 0 || tick <= self.commits_base_tick {
            return None;
        }
        self.commits.get((tick - self.commits_base_tick - 1) as usize)
    }
    pub fn commits_range(&self, start: u32, end: u32) -> Option<&[Commit]> {
        if start < self.commits_base_tick || end < start {
            return None;
        }
        let lo = (start - self.commits_base_tick) as usize;
        let hi = (end - self.commits_base_tick) as usize;
        self.commits.get(lo..hi)
    }
    pub fn trim_commits(&mut self, keep_window: u32) {
        let keep = keep_window as usize;
        if self.commits.len() > keep {
            let drop_n = self.commits.len() - keep;
            self.commits.drain(0..drop_n);
            self.commits_base_tick += drop_n as u32;
        }
    }
    pub fn propose(
        &mut self,
        cfg: &Config,
        owner: usize,
        client: &str,
        p: Proposal,
        after: u32,
        trace: &mut Trace,
    ) -> Result<u32> {
        p.validate(cfg, &self.run.state, owner)?;
        let tick = p.tick.max(self.run.state.tick + 1).max(after + 1);
        if tick > self.run.state.limit || self.run.state.result.is_some() {
            trace.note(
                "decision",
                client,
                json!({"sequence":p.sequence,"accepted":false,"reason":"matchEnded"}),
            );
            return Ok(after);
        }
        trace.note(
            "input",
            client,
            json!({"sequence":p.sequence,"requestedTick":p.tick,"scheduledTick":tick,
            "arrivedAt":self.run.state.tick,"lateTicks":tick-p.tick,"seat":owner}),
        );
        self.scheduled.entry(tick).or_default().push(Due {
            client: client.into(),
            proposal: p,
        });
        Ok(tick)
    }
    pub fn disconnect(&mut self, client: &str, seat: usize) {
        for v in self.scheduled.values_mut() {
            v.retain(|d| d.client != client);
        }
        self.processed.remove(client);
        self.processed_tick.remove(client);
        if self.run.state.play.is_some() {
            let tick = self.run.state.tick + 1;
            let release = Proposal {
                sequence: 0,
                seat,
                tick,
                command: Command {
                    action: Action::Input,
                    input: json!({}),
                    seat: seat as u8,
                    id: format!("release-{seat}-{tick}"),
                    tick,
                    ..Default::default()
                },
                condition: None,
            };
            self.scheduled.entry(tick).or_default().push(Due {
                client: String::new(),
                proposal: release,
            });
        }
    }
    pub fn advance(&mut self, cfg: &Config, active: &[u8], trace: &mut Trace) -> Result<()> {
        let tick = self.run.state.tick + 1;
        let mut due = self.scheduled.remove(&tick).unwrap_or_default();
        due.sort_by_key(|d| (d.proposal.seat, d.proposal.sequence));
        let mut proposals = Vec::new();
        for entry in &due {
            let p = &entry.proposal;
            if entry.client.is_empty() {
                proposals.push(p);
                continue;
            }
            self.processed.insert(entry.client.clone(), p.sequence);
            self.processed_tick.insert(entry.client.clone(), tick);
            if let Some(check) = &p.condition {
                let verdict = check
                    .check(cfg, p.seat, &self.run)
                    .unwrap_or_else(|e| json!({"within":false,"reason":e.to_string()}));
                trace.note("lag", &entry.client, verdict.clone());
                if verdict["within"] != true {
                    trace.note(
                        "decision",
                        &entry.client,
                        json!({"sequence":p.sequence,"accepted":false,"reason":"rangeCheck"}),
                    );
                    continue;
                }
            }
            proposals.push(p);
        }
        let mut commands = Vec::new();
        if self.run.state.sides > 0 && self.controllers != active {
            self.controllers = active.to_vec();
            commands.push(controllers(tick, active));
        }
        commands.extend(compose(cfg, &self.run.state, &proposals)?);
        let start = self.run.events.len();
        let receipts = self.run.receipts.len();
        for c in &commands {
            sim(self.run.enqueue(c.clone()))?;
        }
        sim(self.run.step())?;
        self.authority_steps += 1;
        for p in proposals {
            let Some(entry) = due.iter().find(|x| x.proposal.command.id == p.command.id) else {
                continue;
            };
            if entry.client.is_empty() {
                continue;
            }
            let receipt = self.run.receipts[receipts..]
                .iter()
                .find(|item| self.run.state.play.is_some() || item.id == p.command.id)
                .context("missing authoritative verdict")?;
            trace.note("decision",&entry.client,json!({"sequence":p.sequence,"accepted":receipt.accepted,
                "id":receipt.id,"reason":receipt.reason,"requestedTick":p.tick,"committedTick":tick}));
        }
        let events = event_ids(&self.run.events[start..]);
        self.commits.push(Commit {
            tick,
            digest: self.run.state.digest(),
            commands,
            events,
        });
        Ok(())
    }
}
pub(super) fn event_ids(events: &[world::Event]) -> Vec<String> {
    events
        .iter()
        .enumerate()
        .map(|(i, e)| format!("event_{}", &world::fingerprint(&(e, i))[..24]))
        .collect()
}

// JSON.stringify emits whole-valued numbers without a decimal point. Keep a
// new campaign's ordinary control records portable through such readers.
// The transport also retains exact command text for older pinned recordings.
fn portable_numbers(value: &mut Value) {
    match value {
        Value::Number(n) if n.is_f64() => {
            let x = n.as_f64().unwrap();
            if x.fract() == 0. && x.abs() <= 9_007_199_254_740_991. {
                *value = json!(x as i64);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(portable_numbers),
        Value::Object(o) => o.values_mut().for_each(portable_numbers),
        _ => {}
    }
}

pub(super) fn compose(
    cfg: &Config,
    state: &State,
    proposals: &[&Proposal],
) -> Result<Vec<Command>> {
    let tick = state.tick + 1;
    if proposals.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(play) = &state.play {
        if cfg.compact_inputs {
            // Versioned v2 per-seat compact input record: lifts the shared 48-axis limit
            // to 64 seats / 512 axes while allowing per-seat axis namespaces.
            let mut by_seat: BTreeMap<u8, serde_json::Map<String, Value>> = BTreeMap::new();
            if !play.seat_controls.is_empty() {
                for (&seat_idx, axes) in &play.seat_controls {
                    let mut m = serde_json::Map::new();
                    for (axis, &v) in axes {
                        m.insert(axis.clone(), json!(f64::from(v) / 1000.));
                    }
                    if !m.is_empty() {
                        by_seat.insert(seat_idx, m);
                    }
                }
            } else {
                // Reconstruct per-seat held axes from flat controls when migrating from tick 0.
                for (seat_idx, seat_cfg) in cfg.seats.iter().enumerate() {
                    let mut m = serde_json::Map::new();
                    for axis in &seat_cfg.axes {
                        if let Some(&v) = play.controls.get(axis) {
                            m.insert(axis.clone(), json!(f64::from(v) / 1000.));
                        }
                    }
                    if !m.is_empty() {
                        by_seat.insert(seat_idx as u8, m);
                    }
                }
            }
            let mut ui_events = Vec::new();
            let mut ui_bytes = 2usize;
            for proposal in proposals {
                let seat_u8 = proposal.seat as u8;
                let mut next_axes = serde_json::Map::new();
                let fields = proposal
                    .command
                    .input
                    .as_object()
                    .context("expected an input record")?;
                for (key, value) in fields {
                    if key == "uiEvents" {
                        let events = value.as_array().context("uiEvents must be a list")?;
                        for event in events {
                            if ui_events.len() >= world::MAX_UI_EVENTS {
                                break;
                            }
                            let mut tagged = event
                                .as_object()
                                .context("UI event must be an object")?
                                .clone();
                            tagged.insert("seat".into(), json!(proposal.seat));
                            let mut tagged = Value::Object(tagged);
                            if cfg.portable_inputs {
                                portable_numbers(&mut tagged);
                            }
                            let cost =
                                tagged.to_string().len() + usize::from(!ui_events.is_empty());
                            if ui_bytes + cost > world::MAX_UI_EVENTS_BYTES {
                                break;
                            }
                            ui_bytes += cost;
                            ui_events.push(tagged);
                        }
                    } else {
                        next_axes.insert(key.clone(), value.clone());
                    }
                }
                if next_axes.is_empty() {
                    by_seat.remove(&seat_u8);
                } else {
                    by_seat.insert(seat_u8, next_axes);
                }
            }
            let mut seats_obj = serde_json::Map::new();
            for (seat_idx, axes) in by_seat {
                seats_obj.insert(seat_idx.to_string(), Value::Object(axes));
            }
            let mut record = serde_json::Map::new();
            record.insert("v".into(), json!(world::network_view::INPUT_RECORD_V2));
            record.insert("seats".into(), Value::Object(seats_obj));
            if !ui_events.is_empty() {
                record.insert("uiEvents".into(), Value::Array(ui_events));
            }
            let mut input = Value::Object(record);
            if cfg.portable_inputs {
                portable_numbers(&mut input);
            }
            return Ok(vec![Command {
                action: Action::Input,
                input,
                seat: 0,
                id: format!("net-{tick}"),
                tick,
                ..Default::default()
            }]);
        }
        // A client can release its own held controls without clearing another
        // player's controls. The authored script sees one canonical axis map,
        // with interface events from all ui-enabled seats merged in seat order
        // and tagged with the originating seat index.
        let mut input = serde_json::Map::new();
        for (axis, value) in &play.controls {
            input.insert(axis.clone(), json!(*value as f64 / 1000.));
        }
        let mut ui_events = Vec::new();
        let mut ui_bytes = 2usize; // "[]"
        for proposal in proposals {
            let seat = &cfg.seats[proposal.seat];
            for name in &seat.axes {
                input.remove(name);
            }
            let fields = proposal
                .command
                .input
                .as_object()
                .context("expected an input record")?;
            for (key, value) in fields {
                if key == "uiEvents" {
                    let events = value.as_array().context("uiEvents must be a list")?;
                    for event in events {
                        if ui_events.len() >= world::MAX_UI_EVENTS {
                            break;
                        }
                        let mut tagged = event
                            .as_object()
                            .context("UI event must be an object")?
                            .clone();
                        tagged.insert("seat".into(), json!(proposal.seat));
                        let mut tagged = Value::Object(tagged);
                        if cfg.portable_inputs {
                            portable_numbers(&mut tagged);
                        }
                        let cost = tagged.to_string().len() + usize::from(!ui_events.is_empty());
                        if ui_bytes + cost > world::MAX_UI_EVENTS_BYTES {
                            break;
                        }
                        ui_bytes += cost;
                        ui_events.push(tagged);
                    }
                } else {
                    input.insert(key.clone(), value.clone());
                }
            }
        }
        if !ui_events.is_empty() {
            input.insert("uiEvents".into(), Value::Array(ui_events));
        }
        let mut input = Value::Object(input);
        if cfg.portable_inputs {
            portable_numbers(&mut input);
        }
        return Ok(vec![Command {
            action: Action::Input,
            input,
            seat: 0,
            id: format!("net-{tick}"),
            tick,
            ..Default::default()
        }]);
    }
    Ok(proposals
        .iter()
        .map(|p| {
            let mut c = p.command.clone();
            c.tick = tick;
            c
        })
        .collect())
}

// The server owns the seat assignment command. A peer cannot propose it.
pub(super) fn controllers(tick: u32, seats: &[u8]) -> Command {
    Command {
        action: Action::TakeSeat,
        id: format!("seats-{tick}"),
        tick,
        seat: seats.first().copied().unwrap_or(world::PLAYER_NONE),
        controlled_seats: if seats.len() > 1 {
            seats.to_vec()
        } else {
            Vec::new()
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scripted_source(src: &str) -> Source {
        let mut project = project::template("blank").unwrap();
        project.game.play.as_mut().unwrap().sdk = None;
        project.scripts.insert(project.game.rules.clone(), src.into());
        let code = world::cook_rules(src).unwrap();
        Source {
            project,
            code,
            seal: "test-seal".into(),
        }
    }

    #[test]
    fn multi_seat_ui_events_merge_in_seat_order_and_tag_seat() {
        let source = scripted_source(
            r#"return {step(f){
                const log = (f.state.log || []).slice();
                for (const e of f.uiEvents || []) {
                    log.push({tick: f.tick, seat: e.seat, kind: e.kind, label: e.label});
                }
                return {state: {log, p1: f.input.p1 || 0, p2: f.input.p2 || 0}};
            }}"#,
        );
        let run = source.run(7).unwrap();
        let seats = vec![
            Seat {
                axes: vec!["p1".into()],
                entities: vec![],
                ui: true,
                team: None,
            },
            Seat {
                axes: vec!["p2".into()],
                entities: vec![],
                ui: true,
                team: None,
            },
            Seat {
                axes: vec!["p3".into()],
                entities: vec![],
                ui: false,
                team: None,
            },
        ];
        validate_seats(&seats, &run.state).unwrap();

        let cfg = Config {
            build: "test-build".into(),
            revision: "rev1".into(),
            seal: source.seal.clone(),
            simulation: run.simulation.clone(),
            seed: 7,
            seats,
            portable_inputs: true,
            snapshot_ticks: 1,
            max_prediction: 8,
            grace_ticks: 60,
            lag_ticks: 12,
            link: Impairment::default(),
            mode: ReplicationMode::Lockstep,
            diagnostics: DiagnosticsMode::All,
            diagnostics_sample: DEFAULT_DIAGNOSTICS_SAMPLE,
            relevancy: None,
            compact_inputs: false,
            checkpoint_journal: false,
            retain_recording: false,
            checkpoint_bytes: 0,
            checkpoint_ops: 0,
            shard_id: None,
            shard_topology: None,
            shard_secret: None,
        };
        let mut room = Room::new(cfg, &source).unwrap();
        let hs = room.config.handshake();
        room.apply(
            &source,
            "network.join",
            &json!({"client":"alice","seat":0,"handshake":hs}),
        )
        .unwrap();
        room.apply(
            &source,
            "network.join",
            &json!({"client":"bob","seat":1,"handshake":hs}),
        )
        .unwrap();
        room.apply(
            &source,
            "network.join",
            &json!({"client":"charlie","seat":2,"handshake":hs}),
        )
        .unwrap();

        // Seat 2 has ui: false, so uiEvents must be rejected.
        assert!(
            room.apply(
                &source,
                "network.input",
                &json!({"client":"charlie","sequence":1,"tick":1,"input":{"uiEvents":[{"kind":"nope"}]}}),
            )
            .is_err()
        );

        // Both seat 0 and seat 1 send uiEvents + axes for tick 1.
        // Seat 1 attempts to spoof seat: 99, which authority must overwrite to 1.
        room.apply(
            &source,
            "network.input",
            &json!({
                "client":"bob","sequence":1,"tick":1,
                "input":{"p2":0.5,"uiEvents":[{"kind":"cast","label":"frost","seat":99}]}
            }),
        )
        .unwrap();
        room.apply(
            &source,
            "network.input",
            &json!({
                "client":"alice","sequence":1,"tick":1,
                "input":{"p1":1,"uiEvents":[{"kind":"move","label":"north"}]}
            }),
        )
        .unwrap();

        let step = room
            .apply(&source, "network.advance", &json!({"ticks":3,"settle":true}))
            .unwrap();
        assert_eq!(step["converged"], true);

        let play = room.server.run.state.play.as_ref().unwrap();
        assert_eq!(play.state["p1"], 1);
        assert_eq!(play.state["p2"], 0.5);
        assert_eq!(
            play.state["log"],
            json!([
                {"tick": 1, "seat": 0, "kind": "move", "label": "north"},
                {"tick": 1, "seat": 1, "kind": "cast", "label": "frost"}
            ])
        );
        let auth_digest = room.server.run.state.digest();
        for peer in room.peers.values() {
            assert_eq!(peer.confirmed_digest(), auth_digest);
            assert_eq!(peer.predicted_digest(), auth_digest);
            assert_eq!(json!(&peer.errors)["repairs"], 0);
        }
    }
}
