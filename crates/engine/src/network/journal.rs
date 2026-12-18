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
