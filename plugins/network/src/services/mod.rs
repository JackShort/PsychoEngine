//! Opt-in local game services. An authored session is the only caller.
//! The browser protocol never reaches this module. There is no background
//! worker and no credential, diagnostics upload or recording-sharing API.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};

mod local;
pub use local::LocalServices;

/// A service lobby reserves the same number of seats a room can open.
const MAX_LOBBY_SEATS: u8 = MAX_SEATS as u8;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Change {
    Identity {
        profile: String,
        display: String,
    },
    Lobby {
        lobby: String,
        host: String,
        seats: u8,
        build: String,
    },
    Join {
        lobby: String,
        profile: String,
        seat: u8,
    },
    Leave {
        lobby: String,
        profile: String,
    },
    Close {
        lobby: String,
        host: String,
    },
    Publish {
        channel: String,
        path: String,
        build: String,
        base: u32,
    },
    Score {
        board: String,
        profile: String,
        points: i64,
    },
    Save {
        profile: String,
        slot: String,
        device: String,
        base: u32,
        data: Value,
    },
    Resolve {
        conflict: String,
        version: u32,
        keep: Choice,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    Current,
    Incoming,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Query {
    Summary,
    Pending,
    Operation { operation: String },
    Identity { profile: String },
    Lobbies,
    Lobby { lobby: String },
    Channel { channel: String },
    Leaders { board: String, limit: Option<u16> },
    Save { profile: String, slot: String },
    Conflict { conflict: String },
}

/// A local provider receives only the contents of its own private namespace.
/// Its implementation must be bounded and transactional: write the next
/// document to `state` and return a small summary. Errors roll back the apply
/// and retain the pending write. Never perform external I/O inside apply.
pub trait ServiceAdapter {
    fn name(&self) -> &'static str;
    fn apply(
        &self,
        operation: &str,
        change: &Change,
        package: Option<&Value>,
        state: &mut Value,
    ) -> Result<ServiceResult>;
    fn read(&self, query: &Query, state: &Value) -> Result<Value>;
}
pub enum ServiceResult {
    Committed(Value),
    Conflict(Value),
}
impl Change {
    fn validate(&self) -> Result<()> {
        use Change::*;
        let names = match self {
            Identity { profile, display } => {
                ensure!(
                    !display.trim().is_empty()
                        && display.len() <= 96
                        && !display.chars().any(char::is_control),
                    "choose a display name of 1–96 bytes"
                );
                vec![profile]
            }
            Lobby {
                lobby,
                host,
                seats,
                build,
            } => {
                ensure!(
                    (1..=MAX_LOBBY_SEATS).contains(seats),
                    "choose one to {MAX_LOBBY_SEATS} seats"
                );
                vec![lobby, host, build]
            }
            Join {
                lobby,
                profile,
                seat,
            } => {
                ensure!(*seat < MAX_LOBBY_SEATS, "seat out of range");
                vec![lobby, profile]
            }
            Leave { lobby, profile } => vec![lobby, profile],
            Close { lobby, host } => vec![lobby, host],
            Publish {
                channel,
                build,
                path,
                ..
            } => {
                ensure!(
                    path.starts_with("dist/") && path.len() <= 256,
                    "use the project-relative network.export path"
                );
                vec![channel, build]
            }
            Score {
                profile,
                board,
                points,
            } => {
                ensure!(
                    (-9007199254740991..=9007199254740991).contains(points),
                    "points must be a safe integer"
                );
                vec![profile, board]
            }
            Save {
                profile,
                slot,
                device,
                data,
                ..
            } => {
                ensure!(data.is_object(), "supply the local save as a JSON object");
                vec![profile, slot, device]
            }
            Resolve { conflict, .. } => vec![conflict],
        };
        for name in names {
            error::id(name)?;
        }
        Ok(())
    }
}

const SQL: &str = "
CREATE TABLE IF NOT EXISTS game_service_state(
 owner TEXT PRIMARY KEY, document TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS game_service_operations(
 seq INTEGER PRIMARY KEY, owner TEXT NOT NULL, operation TEXT NOT NULL, signature TEXT NOT NULL,
 kind TEXT NOT NULL, payload TEXT, status TEXT NOT NULL, result TEXT, created INTEGER NOT NULL,
 UNIQUE(owner,operation)
);
CREATE INDEX IF NOT EXISTS game_service_pending ON game_service_operations(owner,status,seq);
";
fn document(sql: &Connection, owner: &str) -> Result<Value> {
    let body: Option<String> = sql
        .query_row(
            "SELECT document FROM game_service_state WHERE owner=?",
            [owner],
            |r| r.get(0),
        )
        .optional()?;
    Ok(serde_json::from_str(body.as_deref().unwrap_or("{}"))?)
}
fn queue(sql: &Connection, owner: &str) -> Result<Value> {
    let mut q=sql.prepare("SELECT operation,kind,created FROM game_service_operations WHERE owner=? AND status='pending' ORDER BY seq")?;
    let rows=q.query_map([owner],|r|Ok(json!({"operation":r.get::<_,String>(0)?,"kind":r.get::<_,String>(1)?,"created":r.get::<_,i64>(2)?})))?;
    Ok(json!({"writes":rows.collect::<rusqlite::Result<Vec<_>>>()?}))
}
struct Receipt {
    signature: String,
    kind: String,
    status: String,
    payload: Option<String>,
    result: Value,
}
fn lookup(sql: &Connection, owner: &str, operation: &str) -> Result<Option<Receipt>> {
    let row=sql.query_row(
        "SELECT signature,kind,status,payload,coalesce(result,'null') FROM game_service_operations WHERE owner=? AND operation=?",
        params![owner,operation],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,String>(4)?))
    ).optional()?;
    if let Some((signature, kind, status, payload, result)) = row {
        Ok(Some(Receipt {
            signature,
            kind,
            status,
            payload,
            result: serde_json::from_str(&result)?,
        }))
    } else {
        Ok(None)
    }
}
fn summary(id: &str, row: &Receipt) -> Value {
    json!({"operation":id,"kind":row.kind,"status":row.status,"result":row.result})
}

fn read(
    db: &Db,
    s: &Session,
    adapter: &impl ServiceAdapter,
    owner: &str,
    query: Query,
) -> Result<Value> {
    let tx = db.sql.unchecked_transaction()?;
    store::check_active(&tx, s)?;
    let installed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='game_service_operations')",[],|r|r.get(0))?;
    let (pending, total): (u32, u32) = if installed {
        tx.query_row(
        "SELECT count(*) FILTER (WHERE status='pending'),count(*) FROM game_service_operations WHERE owner=?",[owner],
        |row|Ok((row.get(0)?,row.get(1)?)))?
    } else {
        (0, 0)
    };
    let mut result = match &query {
        Query::Pending if !installed => json!({"writes":[]}),
        Query::Pending => queue(&tx, owner)?,
        Query::Operation { operation } => {
            ensure!(installed, "unknown operation");
            summary(
                operation,
                &lookup(&tx, owner, operation)?.context("unknown operation")?,
            )
        }
        _ => {
            let body = if installed {
                document(&tx, owner)?
            } else {
                json!({})
            };
            adapter.read(&query, &body)?
        }
    };
    tx.commit()?;
    if let Query::Channel { .. } = query {
        let package = package::delivery(db, result.text("path")?, result.text("build")?)?;
        ensure!(
            result["manifestSha256"] == package["manifestSha256"],
            "published package changed"
        );
        result["verified"] = json!(true);
    }
    Ok(json!({"configured":total>0,"pending":pending,"total":total,"result":result}))
}

/// Run one registry operation in a project, actor and adapter specific
/// namespace. Session renewal preserves queued writes for the same actor.
pub fn dispatch_with(
    db: &Db,
    s: &Session,
    adapter: &impl ServiceAdapter,
    op: &str,
    a: &Value,
) -> Result<Value> {
    s.require("execute")?;
    let name = error::id(adapter.name())?;
    let space = error::id(a.opt("space").unwrap_or("default"))?;
    let owner = world::fingerprint(&(&s.actor, name, space));
    let stamp = |mut out: Value| {
        out["space"] = json!(space);
        out["provider"] = json!(name);
        out
    };
    if op == "network.services" {
        let q = if let Some(raw) = a.get("query") {
            serde_json::from_value(raw.clone())?
        } else {
            Query::Summary
        };
        return read(db, s, adapter, &owner, q).map(stamp);
    }
    ensure!(
        matches!(op, "network.enqueue" | "network.flush" | "network.cancel"),
        "unknown local service command"
    );
    let id = error::id(a.text("operation")?)?;
    // Keep service receipts isolated even when different host adapters share
    // the same database, agent and user-selected request key.
    let receipt_op = format!("{op}/{name}");
    if let Some(prev) = store::receipt(&db.sql, &s.actor, &receipt_op, store::request(a)?, a)? {
        return Ok(prev);
    }
    let mut proposal = None;
    if op == "network.enqueue" {
        let requested = &a["change"];
        ensure!(
            serde_json::to_vec(requested)?.len() <= 65536,
            "service writes support up to 64 KiB"
        );
        let change: Change = serde_json::from_value(requested.clone())?;
        change.validate()?;
        let package = if let Change::Publish { build, path, .. } = &change {
            Some(package::delivery(db, path, build)?)
        } else {
            None
        };
        if let Change::Lobby { build, .. } = &change {
            jobs::simulation(db, build)?;
        }
        proposal = Some((
            store::request_hash(requested),
            requested.text("kind")?.to_owned(),
            serde_json::to_string(&(change, package))?,
        ));
    }
    store::once(&db.sql, &s.actor, &receipt_op, a, |sql| {
        store::check_active(sql, s)?;
        sql.execute_batch(SQL)?;
        let prev = lookup(sql, &owner, id)?;
        if let Some((signature, kind, body)) = proposal {
            if let Some(existing) = prev {
                ensure!(
                    signature == existing.signature,
                    "operation ID already used for a different change"
                );
                return Ok(stamp(summary(id, &existing)));
            }
            let (all,pending):(u32,u32)=sql.query_row("SELECT count(*),count(*) FILTER (WHERE status='pending') FROM game_service_operations WHERE owner=?",[&owner],|r|Ok((r.get(0)?,r.get(1)?)))?;
            ensure!(
                pending < 64,
                "flush or cancel a pending write before enqueueing another"
            );
            ensure!(
                all < 8192,
                "local service namespace has reached its operation limit"
            );
            sql.execute("INSERT INTO game_service_operations(owner,operation,signature,kind,payload,status,created) VALUES(?,?,?,?,?,'pending',?)",
                params![owner,id,signature,kind,body,store::now()])?;
            return Ok(stamp(
                json!({"operation":id,"kind":kind,"status":"pending"}),
            ));
        }
        let row = prev.context("unknown operation")?;
        if row.status != "pending" {
            ensure!(
                op != "network.cancel" || row.status == "cancelled",
                "only pending operations can be cancelled"
            );
            return Ok(stamp(summary(id, &row)));
        }
        let (status, result) = if op == "network.cancel" {
            ("cancelled", json!({}))
        } else {
            let (change, package): (Change, Option<Value>) =
                serde_json::from_str(row.payload.as_deref().context("missing pending write")?)?;
            if let Change::Publish { build, path, .. } = &change {
                let verified = package::delivery(db, path, build)?;
                ensure!(Some(verified) == package, "package changed since enqueue");
            }
            let mut state = document(sql, &owner)?;
            let outcome = adapter.apply(id, &change, package.as_ref(), &mut state)?;
            let text = serde_json::to_string(&state)?;
            ensure!(
                text.len() <= 64 * 1024 * 1024,
                "provider state exceeds 64 MiB"
            );
            sql.execute("INSERT INTO game_service_state(owner,document) VALUES(?,?) ON CONFLICT(owner) DO UPDATE SET document=excluded.document",params![owner,text])?;
            match outcome {
                ServiceResult::Committed(v) => ("committed", v),
                ServiceResult::Conflict(v) => ("conflict", v),
            }
        };
        let data = serde_json::to_string(&result)?;
        ensure!(
            data.len() <= 16384,
            "service result should contain a brief receipt"
        );
        sql.execute("UPDATE game_service_operations SET status=?,payload=NULL,result=? WHERE owner=? AND operation=?",
            params![status,data,owner,id])?;
        Ok(stamp(
            json!({"operation":id,"kind":row.kind,"status":status,"result":result}),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // The replacement adapter deliberately understands no game details.
    // It can shape the local view but receives no session or database.
    struct Counter;
    impl ServiceAdapter for Counter {
        fn name(&self) -> &'static str {
            "counter-v1"
        }
        fn apply(
            &self,
            id: &str,
            _: &Change,
            _: Option<&Value>,
            state: &mut Value,
        ) -> Result<ServiceResult> {
            state["count"] = json!(state.int("count", 0)? + 1);
            ensure!(id != "fail", "test provider unavailable");
            Ok(ServiceResult::Committed(json!({"key":id})))
        }
        fn read(&self, _: &Query, state: &Value) -> Result<Value> {
            Ok(state.clone())
        }
    }

    #[test]
    fn lobby_reserves_as_many_seats_as_a_room_can_open() {
        let lobby = |seats: u8| Change::Lobby {
            lobby: "arena".into(),
            host: "host".into(),
            seats,
            build: "build".into(),
        };
        let join = |seat: u8| Change::Join {
            lobby: "arena".into(),
            profile: "guest".into(),
            seat,
        };
        assert!(lobby(MAX_LOBBY_SEATS).validate().is_ok());
        assert!(lobby(MAX_LOBBY_SEATS + 1).validate().is_err());
        assert!(lobby(0).validate().is_err());
        assert!(join(MAX_LOBBY_SEATS - 1).validate().is_ok());
        assert!(join(MAX_LOBBY_SEATS).validate().is_err());
    }

    #[test]
    fn local_adapter_swap_retry_and_rollback() {
        let db = Db {
            root: PathBuf::new(),
            sql: Connection::open_in_memory().unwrap(),
        };
        db.sql.execute_batch(
            "CREATE TABLE sessions(id TEXT, actor TEXT, closed INTEGER);
             INSERT INTO sessions VALUES('test','host',NULL);
             CREATE TABLE receipts(actor TEXT,operation TEXT,request_key TEXT,input TEXT,result TEXT,created INTEGER);"
        ).unwrap();
        let mut session = Session {
            id: "test".into(),
            actor: "host".into(),
            branch: String::new(),
            grants: vec!["execute".into()],
            head: String::new(),
            active: true,
        };
        let request = |id: &str, key: &str| json!({"operation":id,"requestKey":key,"change":{"kind":"identity","profile":"guest","display":"Player"}});
        let submit = request("create", "first");
        let commit = json!({"operation":"create","requestKey":"apply"});
        let inspect = json!({});
        let run = |op: &str, args: &Value| dispatch_with(&db, &session, &Counter, op, args);
        let initial = run("network.services", &inspect).unwrap();
        assert_eq!(initial["configured"], false);
        run("network.enqueue", &submit).unwrap();
        let result = run("network.flush", &commit).unwrap();
        assert_eq!(result["status"], "committed");
        assert_eq!(run("network.flush", &commit).unwrap(), result);
        run(
            "network.flush",
            &json!({"operation":"create","requestKey":"later"}),
        )
        .unwrap();
        run("network.enqueue", &request("fail", "second")).unwrap();
        let failed = json!({"operation":"fail","requestKey":"retry"});
        assert!(run("network.flush", &failed).is_err());
        let read = run("network.services", &inspect).unwrap();
        assert_eq!(read["pending"], 1);
        assert_eq!(read["result"]["count"], 1);
        let apply = |op: &str, args: &Value| dispatch_with(&db, &session, &LocalServices, op, args);
        assert_eq!(
            apply("network.services", &inspect).unwrap()["configured"],
            false
        );
        apply("network.enqueue", &submit).unwrap();
        apply("network.flush", &commit).unwrap();
        assert_eq!(
            apply("network.services", &inspect).unwrap()["result"]["profiles"],
            1
        );
        session.grants.clear();
        assert!(dispatch_with(&db, &session, &Counter, "network.services", &inspect).is_err());
    }
}
