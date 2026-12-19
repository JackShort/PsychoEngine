//! Optimistic append of input journal operations. Replaying a network run
//! happens outside the project transaction and checks the authority digest.
use super::*;
use rusqlite::{OptionalExtension, params};
#[derive(Serialize, Deserialize, PartialEq)]
struct ActionRecord {
    op: String,
    args: Value,
}
#[derive(Serialize, Deserialize)]
struct Document {
    config: Config,
    log: Vec<ActionRecord>,
    digest: String,
}

pub(super) struct Network {
    pub id: String,
    pub version: u32,
    pub room: Room,
    source: Source,
    document: Document,
}
impl Network {
    fn start(db: &Db, s: &Session, a: &Value) -> Result<Self> {
        let build = a.text("build")?;
        let source = Source::read(db, build, true)?;
        let config = Config::create(db, s, a, &source)?;
        let room = Room::new(config.clone(), &source)?;
        let document = Document {
            config,
            log: vec![],
            digest: room.server.run.state.digest(),
        };
        Ok(Self {
            id: store::token(&db.sql, "net")?,
            version: 0,
            room,
            source,
            document,
        })
    }
    pub fn load(db: &Db, s: &Session, id: &str) -> Result<Self> {
        let exists:bool=db.sql.query_row("select exists(select 1 from sqlite_master where type='table' and name='network_rooms')",[],|r|r.get(0))?;
        ensure!(exists, "open a local multiplayer room first");
        let row: Option<(u32, Vec<u8>)> = db
            .sql
            .query_row(
                "select version,document from network_rooms where id=? and session=?",
                params![id, s.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (version, bytes) = row.context("unknown network or wrong session")?;
        let document: Document = serde_json::from_slice(&bytes)?;
        let source = Source::read(db, &document.config.build, false)?;
        let mut room = Room::new(document.config.clone(), &source)?;
        for entry in &document.log {
            room.apply(&source, &entry.op, &entry.args)?;
        }
        ensure!(
            document.digest == room.server.run.state.digest(),
            "authority replay differs from the committed network record"
        );
        Ok(Self {
            id: id.into(),
            version,
            room,
            source,
            document,
        })
    }
    pub fn refresh(&mut self, db: &Db, s: &Session) -> Result<()> {
        let version: u32 = db.sql.query_row(
            "select version from network_rooms where id=? and session=?",
            params![self.id, s.id],
            |r| r.get(0),
        )?;
        if version != self.version {
            // Browser peers may receive many requests between CLI edits.
            // Apply just the missing suffix of the session journal.
            let (version, bytes): (u32, Vec<u8>) = db.sql.query_row(
                "select version,document from network_rooms where id=? and session=?",
                params![self.id, s.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let next: Document = serde_json::from_slice(&bytes)?;
            ensure!(
                version as usize == next.log.len() + 1
                    && next.log.starts_with(&self.document.log)
                    && world::fingerprint(&next.config)
                        == world::fingerprint(&self.document.config),
                "network journal prefix changed"
            );
            for entry in &next.log[self.document.log.len()..] {
                self.room.apply(&self.source, &entry.op, &entry.args)?;
            }
            ensure!(
                self.room.server.run.state.digest() == next.digest,
                "network replay diverged"
            );
            self.document = next;
            self.version = version;
        }
        Ok(())
    }
    fn identify(&self, mut result: Value) -> Value {
        result["network"] = json!(self.id);
        result["build"] = json!(self.room.config.build);
        result["revision"] = json!(self.room.config.revision);
        result["tick"] = json!(self.room.tick());
        result["version"] = json!(self.version);
        result["measurement"] =
            json!("native authoritative and independent client simulations, explicit 60 Hz ticks");
        result
    }
    fn mutate(
        &mut self,
        db: &Db,
        s: &Session,
        op: &str,
        a: &Value,
        pulse: Option<&pace::Pulse>,
    ) -> Result<Value> {
        if let Some(expected) = a.get("version") {
            ensure!(
                expected == self.version,
                "stale network version, inspect before retrying"
            );
        }
        let was = self.version;
        let result = if op == "network.open" {
            self.room.overview()
        } else {
            ensure!(
                self.document.log.len() < self.room.config.journal_operations(),
                "network input journal is full"
            );
            let mut args = a.clone();
            for name in ["session", "requestKey", "version", "network"] {
                args.as_object_mut().unwrap().remove(name);
            }
            let data = self.room.apply(&self.source, op, &args)?;
            self.document.log.push(ActionRecord {
                op: op.into(),
                args,
            });
            data
        };
        self.document.digest = self.room.server.run.state.digest();
        let bytes = serde_json::to_vec(&self.document)?;
        ensure!(bytes.len() <= 8 * 1024 * 1024, "room journal exceeds 8 MiB");
        self.version += 1;
        store::once(&db.sql, &s.actor, op, a, |sql| {
            store::check_active(sql, s)?;
            if op == "network.advance" {
                pace::authorize(
                    sql,
                    &self.id,
                    pulse,
                    self.room.tick(),
                    result["server"]["ended"] == true,
                )?;
            }
            if op == "network.open" {
                sql.execute_batch(
                    "create table if not exists network_rooms(
                    id text primary key,session text not null references sessions(id),
                    version integer not null,document blob not null,closed integer not null)",
                )?;
                sql.execute(
                    "insert into network_rooms values(?,?,?,?,0)",
                    params![self.id, s.id, self.version, bytes],
                )?;
            } else {
                let n = sql.execute(
                    "update network_rooms set version=?,document=?,closed=?
                    where id=? and session=? and version=? and closed=0",
                    params![self.version, bytes, self.room.closed, self.id, s.id, was],
                )?;
                if n != 1 {
                    return error::fault(
                        "network_changed",
                        "Another operation advanced this local authority. Inspect and retry",
                        json!({"network":self.id,"expectedVersion":was}),
                    );
                }
            }
            store::event(
                sql,
                op,
                &s.actor,
                &json!({"session":s.id,"network":self.id,"version":self.version,
                "tick":self.room.tick(),"client":a["client"],"diagnostic":self.room.interventions>0}),
            )?;
            let result = if let Some(p) = pulse {
                json!({"advanced":result["advanced"],"clock":p.id})
            } else {
                result
            };
            Ok(self.identify(result))
        })
    }
    /// The journal past `after` operations, for a standby host. One reply
    /// carries about `budget` bytes of operations and says whether more wait.
    /// The digest is present only when the reply reaches the end.
    pub fn replicate(&self, after: usize, budget: usize) -> Result<Value> {
        let total = self.document.log.len();
        ensure!(after <= total, "the standby is ahead of this journal");
        let mut entries = Vec::new();
        let mut bytes = 0;
        for entry in &self.document.log[after..] {
            let value = serde_json::to_value(entry)?;
            bytes += value.to_string().len();
            entries.push(value);
            if bytes >= budget {
                break;
            }
        }
        let to = after + entries.len();
        let mut out = json!({"network":self.id,"from":after,"entries":entries,"total":total,
            "more":to < total,"closed":self.room.closed,"tick":self.room.tick()});
        if to == total {
            out["digest"] = json!(self.document.digest);
        }
        if after == 0 {
            out["config"] = serde_json::to_value(&self.document.config)?;
        }
        Ok(out)
    }
    /// Store a verified replica as a room of this session. The standby
    /// becomes its authority and every later operation appends as usual.
    pub fn adopt(db: &Db, s: &Session, replica: Replica) -> Result<Self> {
        ensure!(!replica.room.closed, "the host closed this room");
        let bytes = serde_json::to_vec(&replica.document)?;
        ensure!(bytes.len() <= 8 * 1024 * 1024, "room journal exceeds 8 MiB");
        let version = replica.document.log.len() as u32 + 1;
        let tx = store::transaction(&db.sql)?;
        store::check_active(&tx, s)?;
        tx.execute_batch(
            "create table if not exists network_rooms(
            id text primary key,session text not null references sessions(id),
            version integer not null,document blob not null,closed integer not null)",
        )?;
        let stored = tx.execute(
            "insert or ignore into network_rooms values(?,?,?,?,0)",
            params![replica.id, s.id, version, bytes],
        )?;
        ensure!(stored == 1, "this project already holds room {}", replica.id);
        store::event(
            &tx,
            "network.adopt",
            &s.actor,
            &json!({"session":s.id,"network":replica.id,"version":version,"tick":replica.room.tick()}),
        )?;
        tx.commit()?;
        Ok(Self {
            id: replica.id,
            version,
            room: replica.room,
            source: replica.source,
            document: replica.document,
        })
    }
    /// End the room from inside its own listener.
    pub fn close(&mut self, db: &Db, s: &Session, reason: &str) -> Result<()> {
        let tx = store::transaction(&db.sql)?;
        store::check_active(&tx, s)?;
        pace::pause(&tx, s, &json!({"network":self.id}))?;
        tx.commit()?;
        let args = json!({"session":s.id,"network":self.id,
            "requestKey":format!("network/{}/close/{reason}/{}",self.id,self.version)});
        self.mutate(db, s, "network.close", &args, None)?;
        Ok(())
    }
    pub fn seat_labels(&self) -> Vec<String> {
        self.room
            .config
            .seats
            .iter()
            .enumerate()
            .map(|(i, seat)| {
                if let Some(army) = self.source.project.game.armies.get(i)
                    && !army.name.trim().is_empty()
                {
                    army.name.clone()
                } else if seat.entities.len() == 1 {
                    format!("Seat {} · {}", i + 1, seat.entities[0])
                } else {
                    format!("Seat {}", i + 1)
                }
            })
            .collect()
    }
    pub fn pulse(&mut self, db: &Db, s: &Session, p: &pace::Pulse) -> Result<()> {
        ensure!(self.room.tick() == p.from, "stale clock cursor");
        let args = json!({"session":s.id,"network":self.id,"ticks":p.count,"settle":p.settle,
             "requestKey":format!("network/{}/{}/{}",self.id,p.id,p.from)});
        self.mutate(db, s, "network.advance", &args, Some(p))?;
        Ok(())
    }
    pub fn submit(&mut self, db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
        ensure!(
            matches!(
                op,
                "network.join" | "network.input" | "network.disconnect" | "network.reconnect"
            ),
            "unexpected remote operation"
        );
        if let Some(old) = store::receipt(&db.sql, &s.actor, op, store::request(a)?, a)? {
            return Ok(old);
        }
        let result = self.mutate(db, s, op, a, None);
        if result.is_err() {
            *self = Self::load(db, s, &self.id)?;
        }
        result
    }
}

/// A standby's copy of a room: the same configuration and operations, replayed
/// on the standby's own sealed build and checked against the host's digest.
pub(super) struct Replica {
    pub id: String,
    pub room: Room,
    document: Document,
    source: Source,
}
impl Replica {
    pub fn new(id: &str, config: Config, source: Source) -> Result<Self> {
        seat_count(config.seats.len())?;
        let room = Room::new(config.clone(), &source)?;
        let digest = room.server.run.state.digest();
        Ok(Self {
            id: error::id(id)?.into(),
            room,
            document: Document {
                config,
                log: vec![],
                digest,
            },
            source,
        })
    }
    /// Begin from the first reply of a host. The room's sealed build must
    /// already exist in this project with the same ID and manifest.
    pub fn open(db: &Db, update: &Value) -> Result<Self> {
        let config: Config = serde_json::from_value(update["config"].clone())
            .context("the host sent no room configuration")?;
        let source = Source::read(db, &config.build, true)
            .context("build this room's sealed build in the standby project first")?;
        let id = error::id(update.text("network")?)?;
        // A takeover stores the room here. Refuse now, not at the takeover,
        // when this is the host's own project or an earlier copy of the room.
        let held = db
            .sql
            .query_row("select 1 from network_rooms where id=?", [id], |_| Ok(()))
            .is_ok();
        ensure!(
            !held,
            "this project already holds room {id}; run the standby from another copy of the project"
        );
        Self::new(id, config, source)
    }
    pub fn operations(&self) -> usize {
        self.document.log.len()
    }
    /// Apply the next contiguous operations. Any error leaves a replica that
    /// must be discarded, since a room cannot undo part of a batch.
    pub fn extend(&mut self, update: &Value) -> Result<()> {
        ensure!(
            update["network"] == self.id.as_str(),
            "the standby stream changed rooms"
        );
        let from = update["from"].as_u64().context("missing journal cursor")? as usize;
        ensure!(
            from == self.document.log.len(),
            "the standby stream skipped or repeated operations"
        );
        let entries: Vec<ActionRecord> = serde_json::from_value(update["entries"].clone())?;
        ensure!(
            from + entries.len() <= self.room.config.journal_operations(),
            "network input journal is full"
        );
        for entry in entries {
            self.room.apply(&self.source, &entry.op, &entry.args)?;
            self.document.log.push(entry);
        }
        self.document.digest = self.room.server.run.state.digest();
        if let Some(digest) = update["digest"].as_str() {
            ensure!(
                digest == self.document.digest,
                "standby replay differs from the host"
            );
        }
        Ok(())
    }
}

pub fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    s.require("execute")?;
    if matches!(op, "network.services" | "network.enqueue" | "network.flush" | "network.cancel") {
        return services::dispatch_with(db, s, &services::LocalServices, op, a);
    }
    let read = matches!(
        op,
        "network.inspect"
            | "network.actors"
            | "network.history"
            | "network.compare"
            | "network.recording"
            | "network.query"
            | "network.verify"
    );
    if !read && let Some(old) = store::receipt(&db.sql, &s.actor, op, store::request(a)?, a)? {
        return Ok(old);
    }
    if op == "network.standby" {
        return standby::start(db, s, a);
    }
    if op == "network.pause" {
        return store::once(&db.sql, &s.actor, op, a, |sql| {
            store::check_active(sql, s)?;
            let clock = pace::pause(sql, s, a)?;
            store::event(
                sql,
                op,
                &s.actor,
                &json!({"session":s.id,"network":a["network"],"clock":clock["id"]}),
            )?;
            Ok(json!({"network":a["network"],"clock":clock}))
        });
    }
    if op == "network.close" {
        let tx = store::transaction(&db.sql)?;
        store::check_active(&tx, s)?;
        pace::pause(&tx, s, a)?;
        tx.commit()?;
    }
    let mut network = if op == "network.open" {
        Network::start(db, s, a)?
    } else {
        Network::load(db, s, a.text("network")?)?
    };
    if op == "network.export" {
        return package::export(db, s, &network.room.config, a);
    }
    if op == "network.verify" {
        return package::verify(db, &network.room.config, a);
    }
    if read {
        let bind = format!("{}-{}", network.id, network.version);
        let mut result = network.identify(network.room.read(op, &bind, a)?);
        if op == "network.inspect" {
            result["clock"] = pace::status(&db.sql, &network.id)?;
        }
        return Ok(result);
    }
    if op == "network.play" {
        return store::once(&db.sql, &s.actor, op, a, |sql| {
            store::check_active(sql, s)?;
            let clock = pace::play(sql, &network, a)?;
            store::event(
                sql,
                op,
                &s.actor,
                &json!({"session":s.id,"network":network.id,"clock":clock["id"],"target":clock["targetTick"]}),
            )?;
            Ok(network.identify(json!({"clock":clock})))
        });
    }
    if op == "network.listen" {
        let result = network.identify(host::listen(db, s, &network, a)?);
        return store::once(&db.sql, &s.actor, op, a, |sql| {
            store::check_active(sql, s)?;
            pace::register(sql, &network.id, &result)?;
            store::event(
                sql,
                op,
                &s.actor,
                &json!({"session":s.id,"network":network.id,"ttlSeconds":result["ttlSeconds"]}),
            )?;
            Ok(result)
        });
    }
    network.mutate(db, s, op, a, None)
}

#[cfg(test)]
impl Network {
    /// A room with no project database behind it.
    pub(super) fn scripted(id: &str, config: Config, source: Source) -> Self {
        let replica = Replica::new(id, config, source).unwrap();
        Self {
            id: replica.id,
            version: 1,
            room: replica.room,
            source: replica.source,
            document: replica.document,
        }
    }
    /// What `mutate` does to the room and its journal, without the store.
    pub(super) fn record(&mut self, op: &str, args: Value) -> Result<Value> {
        let result = self.room.apply(&self.source, op, &args)?;
        self.document.log.push(ActionRecord {
            op: op.into(),
            args,
        });
        self.document.digest = self.room.server.run.state.digest();
        self.version += 1;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    fn played(seats: usize) -> Network {
        let source = scripted_source(AXIS_SCRIPT);
        let config = scripted_config(&source, axis_seats(seats));
        let mut host = Network::scripted("net_host", config, source);
        let handshake = host.room.config.handshake();
        for seat in 0..seats {
            host.record(
                "network.join",
                json!({"client":format!("player-{seat}"),"seat":seat,"handshake":handshake}),
            )
            .unwrap();
        }
        for round in 1..=4u32 {
            for seat in 0..seats {
                host.record(
                    "network.input",
                    json!({"client":format!("player-{seat}"),"sequence":round,
                        "input":{format!("p{seat}"):f64::from(round) / 10.}}),
                )
                .unwrap();
            }
            host.record("network.advance", json!({"ticks":3,"settle":true}))
                .unwrap();
        }
        host
    }

    fn follow(host: &Network, budget: usize) -> (Replica, usize) {
        let first = host.replicate(0, budget).unwrap();
        let config = serde_json::from_value(first["config"].clone()).unwrap();
        let mut replica =
            Replica::new("net_host", config, scripted_source(AXIS_SCRIPT)).unwrap();
        replica.extend(&first).unwrap();
        let mut replies = 1;
        while replica.operations() < host.document.log.len() {
            let next = host.replicate(replica.operations(), budget).unwrap();
            assert!(next.get("config").is_none());
            replica.extend(&next).unwrap();
            replies += 1;
        }
        (replica, replies)
    }

    #[test]
    fn a_standby_replays_the_journal_to_the_same_digest_in_bounded_replies() {
        let host = played(3);
        let total = host.document.log.len();
        assert_eq!(total, 3 + 4 * 4);

        // One reply when the budget allows, several when it does not.
        let (whole, replies) = follow(&host, 1 << 20);
        assert_eq!(replies, 1);
        assert_eq!(whole.room.server.run.state.digest(), host.document.digest);
        let (replica, replies) = follow(&host, 200);
        assert!(replies > 4, "{replies} replies");
        assert_eq!(replica.operations(), total);
        assert_eq!(replica.room.tick(), host.room.tick());
        assert_eq!(replica.room.server.run.state.digest(), host.document.digest);
        // The replica rebuilt every seat's replica and commit, not just the world.
        assert_eq!(replica.room.server.commits.len(), host.room.server.commits.len());
        for (id, peer) in &host.room.peers {
            let copy = &replica.room.peers[id];
            assert_eq!((copy.seat, copy.generation, copy.next), (peer.seat, peer.generation, peer.next));
            assert_eq!(copy.confirmed.state.digest(), peer.confirmed.state.digest());
        }

        // Only a partial reply omits the digest, and a reply never runs past the end.
        let partial = host.replicate(0, 200).unwrap();
        assert_eq!(partial["more"], true);
        assert!(partial.get("digest").is_none());
        assert!(host.replicate(total + 1, 200).is_err());
        let end = host.replicate(total, 200).unwrap();
        assert_eq!(end["entries"], json!([]));
        assert_eq!(end["digest"], json!(host.document.digest));
    }

    #[test]
    fn a_standby_rejects_gaps_repeats_another_room_and_a_wrong_digest() {
        let host = played(2);
        let first = host.replicate(0, 200).unwrap();
        let config: Config = serde_json::from_value(first["config"].clone()).unwrap();
        let fresh = || Replica::new("net_host", config.clone(), scripted_source(AXIS_SCRIPT)).unwrap();

        let mut replica = fresh();
        replica.extend(&first).unwrap();
        assert!(replica.extend(&first).is_err(), "repeated operations");
        let skipped = host.replicate(replica.operations() + 1, 200).unwrap();
        assert!(replica.extend(&skipped).is_err(), "skipped an operation");

        let mut other = first.clone();
        other["network"] = json!("net_other");
        assert!(fresh().extend(&other).is_err());

        let mut forged = host.replicate(0, 1 << 20).unwrap();
        forged["digest"] = json!("0".repeat(64));
        let error = fresh().extend(&forged).unwrap_err();
        assert_eq!(error.to_string(), "standby replay differs from the host");

        // A standby with a different sealed build cannot follow at all.
        let mut source = scripted_source(AXIS_SCRIPT);
        source.seal = "another-seal".into();
        assert!(Replica::new("net_host", config.clone(), source).is_err());
    }

    #[test]
    fn a_promoted_replica_keeps_sequences_and_serves_digest_checked_sync() {
        let mut host = played(2);
        // The standby stops two operations short: one accepted input and the
        // advance that committed it reached players but not the standby.
        let (mut promoted, _) = follow(&host, 1 << 20);
        let source = scripted_source(AXIS_SCRIPT);
        host.record(
            "network.input",
            json!({"client":"player-0","sequence":5,"input":{"p0":0.9}}),
        )
        .unwrap();
        host.record("network.advance", json!({"ticks":3,"settle":true}))
            .unwrap();
        let lost_tick = host.room.tick();
        let lost_digest = host.room.server.run.state.digest();
        let kept_tick = promoted.room.tick();
        let kept_digest = promoted.room.server.run.state.digest();
        assert_eq!(lost_tick, kept_tick + 3);

        // The new authority expects the sequence it last saw, so the input
        // the old host alone accepted can be sent again and nothing runs twice.
        let room = &mut promoted.room;
        assert!(
            room.apply(&source, "network.input", &json!({"client":"player-0","sequence":6,"input":{"p0":0.9}}))
                .is_err()
        );
        room.apply(&source, "network.input", &json!({"client":"player-0","sequence":5,"input":{"p0":0.9}}))
            .unwrap();
        room.apply(&source, "network.advance", &json!({"ticks":3,"settle":true}))
            .unwrap();
        // The same input on the same tick gives the same world as the old host had.
        assert_eq!(room.tick(), lost_tick);
        assert_eq!(room.server.run.state.digest(), lost_digest);
        room.apply(&source, "network.advance", &json!({"ticks":3,"settle":true}))
            .unwrap();

        // A player whose confirmed tick and digest the new authority also
        // committed continues with deltas across the takeover.
        let delta = room.sync("player-1", 1, Some(kept_tick), Some(&kept_digest)).unwrap();
        assert!(delta.get("recording").is_none() && delta.get("rewound").is_none());
        assert_eq!(delta["commits"].as_array().unwrap().len(), 6);
        assert_eq!(delta["from"], kept_tick);

        // A player holding a tick this authority committed differently, or
        // one it has not reached, gets a baseline instead of deltas.
        let wrong = "f".repeat(64);
        for (tick, digest) in [(kept_tick, wrong.as_str()), (room.tick() + 9, kept_digest.as_str())] {
            let baseline = room.sync("player-1", 1, Some(tick), Some(digest)).unwrap();
            assert_eq!(baseline["rewound"], true);
            assert!(baseline["recording"].is_string() && baseline.get("commits").is_none());
            assert_eq!(baseline["to"], room.tick());
        }
        // Without a digest the cursor behaves as it always has.
        assert!(room.sync("player-1", 1, Some(room.tick() + 9), None).is_err());
        let (watching, _) = room
            .sync_spectator("spec-1", Some(kept_tick), Some(&wrong), &Actors::new(), 0)
            .unwrap();
        assert_eq!(watching["rewound"], true);
    }
}
