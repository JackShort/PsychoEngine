//! One development host per running game, with persistent, session-scoped
//! observation handles. Distribution bundles never include this module's JS.
mod build;
pub(crate) use build::Snapshot;
use crate::{
    error::{Args, fault, id},
    evidence, jobs, pack, project,
    store::{self, Db, Session},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

mod audio;
mod update;

const JOURNAL: &str = r#"
CREATE TABLE IF NOT EXISTS development_games(
    id TEXT PRIMARY KEY, actor TEXT NOT NULL, owner TEXT NOT NULL REFERENCES sessions(id),
    build TEXT NOT NULL, revision TEXT NOT NULL REFERENCES revisions(id),
    address TEXT NOT NULL, channel TEXT NOT NULL, controls INTEGER NOT NULL, state TEXT NOT NULL,
    created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS development_links(
    id TEXT PRIMARY KEY, game TEXT NOT NULL REFERENCES development_games(id),
    client TEXT NOT NULL REFERENCES sessions(id), access TEXT NOT NULL,
    watching TEXT, closed INTEGER
);
"#;
struct Host {
    instance: String,
    owner: String,
    build: String,
    revision: String,
    socket: PathBuf,
    channel: String,
    controls: bool,
    state: String,
}
impl Host {
    fn get(db: &Db, s: &Session, instance: &str) -> Result<Self> {
        let row=db.sql.query_row("select id,owner,build,revision,address,channel,controls,state from development_games where id=? and actor=?",
            params![id(instance)?,s.actor],|r|Ok(Self{instance:r.get(0)?,owner:r.get(1)?,build:r.get(2)?,revision:r.get(3)?,
             socket:PathBuf::from(r.get::<_,String>(4)?),channel:r.get(5)?,controls:r.get(6)?,state:r.get(7)?})).optional()?;
        let Some(row) = row else {
            return fault(
                "runtime_unknown",
                "Discover your development games with runtime.list",
                json!({}),
            );
        };
        Ok(row)
    }
    fn info(&self) -> Value {
        json!({"instance":self.instance,"build":self.build,"revision":self.revision,
        "controls":self.controls,"state":self.state,"development":true})
    }
    fn request(&self, op: &str, a: &Value) -> Result<Value> {
        let mut stream = crate::browser::ipc::Stream::connect(&self.socket)
            .context("Development host is unavailable. Check runtime.list")?;
        stream.set_write_timeout(Some(Duration::from_secs(4)))?;
        stream.set_read_timeout(Some(Duration::from_secs(if op == "status" {
            3
        } else {
            20
        })))?;
        let msg = serde_json::to_vec(&json!({"op":op,"args":a,"token":self.channel}))?;
        ensure!(
            msg.len() < 256 * 1024,
            "development request exceeds 256 KiB"
        );
        stream.write_all(&msg)?;
        stream.write_all(b"\n")?;
        let mut bytes = vec![];
        let cap = if op == "capture" {
            32 * 1024 * 1024
        } else {
            6 * 1024 * 1024
        };
        // The host finishes each response with LF. A page reload or a loaded
        // process can delay socket shutdown even when the full reply is here.
        if let Err(e) = BufReader::new(stream.take(cap + 1)).read_until(b'\n', &mut bytes) {
            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) {
                return fault("runtime_timeout", "Development host did not respond within the observation window. Check runtime.list or retry with the same request key.", json!({"instance":self.instance,"request":op}));
            }
            return Err(e.into());
        }
        ensure!(
            bytes.len() as u64 <= cap,
            "observation exceeds buffer, narrow parts or use pagination"
        );
        let mut res: Value =
            serde_json::from_slice(&bytes).context("Incomplete development observation")?;
        if !res.flag("ok") {
            return fault(
                "runtime_observation",
                res.opt("error").unwrap_or("Game observation failed"),
                json!({"instance":self.instance}),
            );
        }
        ensure!(
            res["instance"] == self.instance && res["build"] == self.build,
            "live instance identity mismatch"
        );
        let mut data = res["result"].take();
        data["instance"] = json!(self.instance);
        data["build"] = json!(self.build);
        data["revision"] = json!(self.revision);
        Ok(data)
    }
}
fn launch(db: &Db, h: &Host, a: &Value, mut command: Command) -> Result<Value> {
    let root = jobs::locate(db, &h.build)?;
    let dir = h.socket.parent().context("Missing local runtime folder")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(dir)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(dir)?;
    let config = json!({"root":root,"build":h.build,"instance":h.instance,"controls":h.controls,
        "socket":h.socket,"token":h.channel,"width":a.int("width",1280)?.clamp(320,2560),
        "height":a.int("height",720)?.clamp(240,1600),"visible":a.flag("visible"),"profile":a.opt("profile"),
        "idleMs":a.int("idleMs",1800000)?.clamp(60000,86400000)});
    let log = project::local(&db.root, &format!(".engine/{}.log", h.instance))?;
    let mut child = command
        .arg(pack::root().join("tools/live/host.mjs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log)?)
        .spawn()?;
    serde_json::to_writer(child.stdin.take().context("local host input")?, &config)?;
    let start = Instant::now();
    loop {
        if let Some(exit) = child.try_wait()? {
            let msg = fs::read_to_string(&log)
                .unwrap_or_default()
                .replace(&h.channel, "[private]");
            bail!(
                "WebGPU host ended ({exit}) {}",
                msg.chars().take(1500).collect::<String>()
            )
        }
        if h.socket.exists()
            && let Ok(status) = h.request("status", &json!({}))
        {
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(status);
        }
        if start.elapsed() > Duration::from_secs(45) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Development browser did not become ready within 45 seconds")
        }
        thread::sleep(Duration::from_millis(60));
    }
}
// Reserve first, then launch outside the write transaction. Replaying an open
// request can never replace a scene, even after a host fails or is closed.
fn open(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let build = a.text("build")?;
    if a.get("profile").is_some() {
        ensure!(matches!(a.text("profile")?, "standard" | "compact"), "expected standard or compact profile");
    }
    jobs::locate(db, build)?;
    // Resolve dependencies before reserving a durable launch request.
    let command = crate::browser::command()?;
    let mut created = false;
    let mut out = store::once(&db.sql, &s.actor, "runtime.open", a, |sql| {
        store::check_active(sql, s)?;
        let rev:String=sql.query_row("select revision from builds where id=? order by (revision=?) desc,created desc limit 1",params![build,s.head],|r|r.get(0))?;
        let name = store::token(sql, "game")?;
        let socket = crate::browser::ipc::directory(&store::token(sql, "live")?).join("game");
        let channel = store::token(sql, "local")?;
        sql.execute(
            "insert into development_games values(?,?,?,?,?,?,?,?,'starting',?)",
            params![
                name,
                s.actor,
                s.id,
                build,
                rev,
                socket.to_str(),
                channel,
                a.flag("controls"),
                store::now()
            ],
        )?;
        created = true;
        Ok(json!({"instance":name,"build":build,"revision":rev,"controls":a.flag("controls")}))
    })?;
    let h = Host::get(db, s, out.text("instance")?)?;
    let status = if created {
        let res = launch(db, &h, a, command);
        let state = if res.is_ok() { "running" } else { "failed" };
        db.sql.execute(
            "update development_games set state=? where id=?",
            params![state, h.instance],
        )?;
        store::event(
            &db.sql,
            "runtime.open",
            &s.actor,
            &json!({"instance":h.instance,"state":state,"build":build,"controls":h.controls}),
        )?;
        if res.is_err()
            && let Some(dir) = h.socket.parent()
        {
            let _ = fs::remove_dir(dir);
        }
        res?
    } else if h.state == "running" {
        h.request("status", &json!({}))?
    } else {
        json!({"state":h.state})
    };
    out["status"] = status;
    Ok(out)
}
fn discover(db: &Db, s: &Session) -> Result<Value> {
    let mut query=db.sql.prepare("select id from development_games where actor=? and state in ('starting','running') order by created desc limit 64")?;
    let mut instances = vec![];
    for item in query.query_map([&s.actor], |r| r.get::<_, String>(0))? {
        let h = Host::get(db, s, &item?)?;
        let mut obj = h.info();
        obj["owner"] = json!(s.id == h.owner);
        match h.request("status", &json!({})) {
            Ok(status) => obj["status"] = status,
            Err(_) if h.state == "starting" => {}
            Err(_) => {
                obj["state"] = json!("unavailable");
            }
        }
        instances.push(obj)
    }
    Ok(json!({"instances":instances}))
}
fn associated(db: &Db, s: &Session, key: &str) -> Result<(Host, String)> {
    let v: Option<(String, String)> = db
        .sql
        .query_row(
            "select game,access from development_links where client=? and id=? and closed is null",
            params![s.id, id(key)?],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((instance, access)) = v else {
        return fault(
            "attachment_unknown",
            "Attach to a continuing game through runtime.attach",
            json!({}),
        );
    };
    Ok((Host::get(db, s, &instance)?, access))
}
fn inspect(db: &Db, h: &Host, op: &str, a: &Value) -> Result<Value> {
    if a.get("limit").is_some() {
        ensure!(
            (1..=128).contains(&a.int("limit", 32)?),
            "limit must be 1..128"
        )
    }
    if let Some(selection)=a.get("measureDraw"){
        ensure!(matches!(op,"query"|"capture"),"measureDraw requires runtime.query or runtime.capture");
        ensure!(selection.as_object().is_some_and(|o|o.len()==2)
            && ["plugin","pass"].iter().all(|k|selection[*k].as_str().is_some_and(world::valid_id)),
            "measureDraw expects exactly {{plugin,pass}} with the two installed identifiers");
        // Reject unsupported or unknown shaders before touching the game.
        // A live input replacement preserves the graph from this build.
        let project=store::read(&db.sql,&h.revision)?;
        let graph=project.game.host().and_then(|game|game.plugins.get(selection["plugin"].as_str().unwrap()))
            .and_then(|p|p.manifest.gpu.as_ref()).context("unknown plugin for measureDraw")?;
        let pass=graph.passes.iter().find(|p|p.id==selection["pass"]).context("unknown draw pass for measureDraw")?;
        graph.coverage_wgsl(pass).map_err(anyhow::Error::msg)?;
    }
    if let Some(rows)=a.get("extensionQueries"){
        ensure!(rows.as_array().is_some_and(|r|(1..=32).contains(&r.len()))&&serde_json::to_vec(rows)?.len()<=65536,
            "extensionQueries expects a bounded array of {{plugin,method,args}}");
    }
    if let Some(ranges)=a.get("gpuRanges"){
        let list=ranges.as_array().context("gpuRanges must be an array")?;
        ensure!((1..=8).contains(&list.len()),"supply 1–8 GPU ranges");
        let mut cells=0;
        for row in list{
            for key in ["plugin","resource"]{
                let name=row.text(key)?;
                ensure!(!name.is_empty()&&name.len()<=96&&name.bytes().all(|c|c.is_ascii_alphanumeric()||b"_-.".contains(&c)),"invalid GPU range identifier");
            }
            let n=|k:&str|row[k].as_u64().filter(|v|*v<=u32::MAX as u64).context("gpuRanges needs unsigned x, y, width and height");
            let _=(n("x")?,n("y")?);
            let (w,h)=(n("width")?,n("height")?);
            ensure!((1..=8192).contains(&w)&&(1..=4096).contains(&h),"invalid GPU range dimensions");
            cells+=w*h;
        }
        ensure!(cells<=8192,"gpuRanges exceeds 8192 texels or buffer bytes combined");
    }
    if let Some(points) = a.get("hdrPoints") {
        let values=points.as_array().context("hdrPoints must contain [u,v] pairs")?;
        ensure!((1..=128).contains(&values.len()) && values.iter().all(|v|
            v.as_array().is_some_and(|xy|xy.len()==2 && xy.iter().all(|n|
                n.as_f64().is_some_and(|p|(0.0..=1.0).contains(&p))))),
            "supply 1–128 normalized [u,v] pairs");
    }
    if let Some(parts) = a["parts"].as_array() {
        for part in parts {
            ensure!(
                matches!(
                    part.as_str(),
                    Some(
                        "camera"
                            | "input"
                            | "gameplay"
                            | "renderer"
                            | "lights"
                            | "memory"
                            | "passes"
                            | "entities"
                            | "groups"
                            | "physics"
                            | "events"
                            | "ui"
                            | "audio"
                    )
                ),
                "unknown part {part}"
            )
        }
    }
    if op == "poll" {
        ensure!(
            matches!(
                a.opt("mode").unwrap_or("frames"),
                "frames" | "inputs" | "events"
            ),
            "unknown stream mode"
        );
        ensure!(
            (1..=10000).contains(&a.int("interval", 1)?) && a.int("timeoutMs", 0)? <= 10000,
            "interval must be 1..10000, timeoutMs 0..10000"
        );
        let watching: bool = db.sql.query_row(
            "select watching is not null from development_links where id=?",
            [a.text("attachment")?],
            |r| r.get(0),
        )?;
        ensure!(watching, "call runtime.subscribe before polling");
    }
    let mut result = h.request(op, a)?;
    if let Some(selection)=a.get("measureDraw"){
        let stamp=&result["stamp"];
        let coverage=&result["coverage"];
        if coverage.is_null(){
            result["coverage"]=json!({"unavailable":"This development host does not support draw measurements"});
        }else{
            ensure!(coverage["plugin"]==selection["plugin"]&&coverage["pass"]==selection["pass"]
                &&coverage["frame"]==stamp["gpuFrame"]&&coverage["tick"]==stamp["tick"],
                "measurement does not match the presented draw");
        }
    }
    if op == "trace" {
        let bytes=STANDARD.decode(result.text("gzip")?)?;
        ensure!(bytes.starts_with(&[0x1f,0x8b]),"missing trace header");
        result.as_object_mut().unwrap().remove("gzip");
        let meta=json!({"source":"Perfetto Chrome trace events","instance":h.instance,"build":h.build,
            "window":result["window"],"filename":"game.trace.json.gz","encoding":"gzip"});
        result["artifact"]=evidence::retain(db,&h.revision,"application/gzip",&bytes,meta)?;
    }
    if op == "capture" {
        let bytes = STANDARD.decode(result.text("png")?)?;
        ensure!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "host returned an invalid capture"
        );
        result.as_object_mut().unwrap().remove("png");
        // Keep launch provenance and the edition of this particular presented frame.
        // A subsequent status query can already be observing a different input.
        let stamp = &result["stamp"];
        let input_build = stamp.opt("inputBuild").unwrap_or(&h.build);
        let input_revision = match stamp.opt("inputRevision") {
            Some(revision) => revision,
            None if input_build == h.build => &h.revision,
            None => bail!("capture from changed input lacks a revision"),
        };
        let meta = json!({"source":"WebGPU output","instance":h.instance,"build":h.build,
            "inputBuild":input_build,"inputRevision":input_revision,
            "tick":stamp["tick"],"frame":stamp["frame"],"width":result["width"],"height":result["height"],
            "alpha":stamp["alpha"],"gpuFrame":stamp["gpuFrame"]});
        let artifact=evidence::retain(db,&h.revision,"image/png",&bytes,meta.clone())?;
        if let Some(c)=result.get_mut("coverage").and_then(Value::as_object_mut)
            && let Some(raw)=c.remove("png"){
            ensure!(a.get("measureDraw").is_some(),"unexpected measurement capture");
            let mask=STANDARD.decode(raw.as_str().context("invalid coverage bytes")?)?;
            ensure!(mask.starts_with(b"\x89PNG\r\n\x1a\n")&&mask.len()>=24&&mask.len()<=2*1024*1024,
                "invalid coverage mask");
            let dim=|i:usize|u32::from_be_bytes(mask[i..i+4].try_into().unwrap());
            ensure!(c["size"]==json!([dim(16),dim(20)]),"coverage mask has incorrect dimensions");
            c.insert("sha256".into(),json!(pack::sha(&mask)));
            let saved=evidence::retain(db,&h.revision,"image/png",&mask,json!({
                "operation":"runtime.capture.coverage","presentation":meta,"sample":c,
                "color":pack::sha(&bytes),"output":artifact["id"]}))?;
            c.insert("image".into(),saved["id"].clone());
        }
        result["artifact"]=artifact;
    }
    Ok(result)
}
pub fn dispatch(db: &Db, s: &Session, name: &str, a: &Value) -> Result<Value> {
    db.sql.execute_batch(JOURNAL)?;
    let op = name.strip_prefix("runtime.").context("runtime command")?;
    match op {
        "open" => return open(db, s, a),
        "list" => return discover(db, s),
        "attach" => {
            if let Some(saved) = store::receipt(&db.sql, &s.actor, name, store::request(a)?, a)? {
                return Ok(saved);
            }
            let h = Host::get(db, s, a.text("instance")?)?;
            let access = a.opt("access").unwrap_or("read");
            ensure!(
                matches!(access, "read" | "control"),
                "access should be read or control"
            );
            if access == "control" {
                s.require("execute")?;
                if !h.controls {
                    return fault(
                        "runtime_read_only",
                        "The host owner did not enable control at launch",
                        json!({}),
                    );
                }
            }
            // Do not wait for the browser while holding the project's write
            // lock. Only a read-only status request may be retried here.
            let status = match h.request("status", &json!({})) {
                Err(e) if e.downcast_ref::<crate::error::Fault>()
                    .is_some_and(|f| f.0["code"] == "runtime_timeout") =>
                    h.request("status", &json!({}))?,
                result => result?,
            };
            return store::once(&db.sql, &s.actor, name, a, |sql| {
                store::check_active(sql, s)?;
                let current = Host::get(db, s, &h.instance)?;
                ensure!(current.state == "running", "Development game is no longer running");
                let key = store::token(sql, "watch")?;
                sql.execute(
                    "insert into development_links values(?,?,?,?,null,null)",
                    params![key, h.instance, s.id, access],
                )?;
                let mut v = h.info();
                v["access"] = json!(access);
                v["attachment"] = json!(key);
                v["status"] = status;
                store::event(
                    sql,
                    name,
                    &s.actor,
                    &json!({"session":s.id,"instance":h.instance,"attachment":key,"access":access}),
                )?;
                Ok(v)
            });
        }
        "close" => {
            return store::once(&db.sql, &s.actor, name, a, |sql| {
                let h = Host::get(db, s, a.text("instance")?)?;
                ensure!(
                    h.owner == s.id
                        || !db.sql.query_row(
                            "select closed is null from sessions where id=?",
                            [&h.owner],
                            |r| r.get::<_, bool>(0)
                        )?,
                    "only the owning session may close a game"
                );
                ensure!(h.state != "starting", "host is still starting");
                if h.socket.exists() {
                    h.request("close", &json!({}))?;
                }
                sql.execute(
                    "update development_links set closed=? where game=? and closed is null",
                    params![store::now(), h.instance],
                )?;
                sql.execute(
                    "update development_games set state='closed' where id=?",
                    [&h.instance],
                )?;
                store::event(sql, name, &s.actor, &json!({"instance":h.instance}))?;
                Ok(json!({"instance":h.instance,"build":h.build,"closed":true}))
            });
        }
        "preflight" => return update::preflight(db, a),
        "apply" => return update::apply(db, s, a),
        _ => {}
    }
    if matches!(op, "subscribe" | "input" | "capture" | "trace" | "detach")
        && let Some(saved) = store::receipt(&db.sql, &s.actor, name, store::request(a)?, a)?
    {
        return Ok(saved);
    }
    let key = a.text("attachment")?;
    let (h, access) = associated(db, s, key)?;
    match op {
        "audio" | "audioCapture" | "audition" => audio::dispatch(db,s,&h,&access,name,op,a),
        "query" | "ui" | "poll" | "feel" | "window" => inspect(db, &h, op, a),
        "capture" | "trace" => {
            let result = inspect(db, &h, op, a)?;
            store::once(&db.sql, &s.actor, name, a, |_| Ok(result))
        }
        "subscribe" => store::once(&db.sql, &s.actor, name, a, |sql| {
            let ids: Vec<String> =
                serde_json::from_value(a.get("entities").cloned().unwrap_or(json!([])))?;
            ensure!(ids.len() <= 16, "watch up to 16 entities");
            for name in &ids {
                id(name)?;
            }
            let res = h.request(op, a)?;
            sql.execute(
                "update development_links set watching=? where id=? and closed is null",
                params![serde_json::to_string(&ids)?, key],
            )?;
            Ok(res)
        }),
        "detach" => store::once(&db.sql, &s.actor, name, a, |sql| {
            let res = if h.socket.exists() {
                h.request(op, a)?
            } else {
                json!({"instance":h.instance,"build":h.build,"detached":true})
            };
            sql.execute(
                "update development_links set closed=? where id=?",
                params![store::now(), key],
            )?;
            store::event(
                sql,
                name,
                &s.actor,
                &json!({"instance":h.instance,"session":s.id,"attachment":key}),
            )?;
            Ok(res)
        }),
        "input" => {
            if access != "control" || !h.controls {
                return fault(
                    "runtime_read_only",
                    "This attachment is read-only. Control requires an opted-in host, execute and an explicit control attachment",
                    json!({}),
                );
            }
            let actions = a["actions"].as_array().context("expected actions")?;
            ensure!((1..=32).contains(&actions.len()), "use 1..32 actions");
            let mut wait = 0;
            for action in actions {
                match action.text("type")? {
                    "down" | "up" | "press" => {
                        ensure!(action.text("key")?.len() <= 50, "invalid input key")
                    }
                    "wait" => {
                        wait += action.int("ms", 50)?.min(2000);
                        ensure!(wait <= 6000, "wait limit is 6000 ms per batch")
                    }
                    "reveal" => {
                        action.text("node")?;
                        ensure!(action["key"].is_string()||action["key"].is_i64(),"reveal requires a virtual item key")
                    }
                    "gamepad" => ensure!(matches!(action.text("key")?,"DPadUp"|"DPadDown"|"DPadLeft"|"DPadRight"|"Accept"|"Back"|"Previous"|"Next"),"invalid UI controller key"),
                    "activate" | "focus" => {
                        action.text("node")?;
                    }
                    "click" | "pointer" | "pointerdown" | "pointerup" | "wheel" | "text" | "tab" | "viewport" | "preview" | "push" | "pop" => {}
                    _ => bail!("unsupported input action"),
                }
            }
            ensure!(
                serde_json::to_vec(a)?.len() <= 32 * 1024,
                "input batch exceeds 32 KiB"
            );
            let audit = json!({"instance":h.instance,"build":h.build,"attachment":key,
                "session":s.id,"actions":actions,"key":store::request(a)?,"source":"development intervention"});
            let start = store::event(&db.sql, "runtime.input.request", &s.actor, &audit)?;
            let mut data = a.clone();
            data["requestKey"] = json!(store::request_hash(a));
            let result = match h.request(op, &data) {
                Ok(res) => res,
                Err(err) => {
                    store::event(
                        &db.sql,
                        "runtime.input.failed",
                        &s.actor,
                        &json!({"request":start,"reason":err.to_string()}),
                    )?;
                    return Err(err);
                }
            };
            store::once(&db.sql, &s.actor, name, a, |sql| {
                let seq = store::event(
                    sql,
                    name,
                    &s.actor,
                    &json!({"request":start,"observed":result}),
                )?;
                let mut result = result;
                result["audit"] = json!(seq);
                Ok(result)
            })
        }
        _ => bail!("unknown runtime operation"),
    }
}
/// Privileged development-only updates share one authorization and audit
/// boundary. Payloads are constructed from validated project data by Rust.
pub(crate) fn intervene(
    db: &Db,
    s: &Session,
    op: &str,
    a: &Value,
    payload: &Value,
) -> Result<Value> {
    ensure!(
        matches!(
            op,
            "modelSwap" | "uiSwap" | "pluginSwap" | "paramSwap" | "gpuSwap" | "resourceSwap" | "environmentSwap"
        ),
        "unsupported runtime replacement"
    );
    s.require("execute")?;
    let name = format!("runtime.{op}");
    let key = store::request(a)?;
    if let Some(result) = store::receipt(&db.sql, &s.actor, &name, key, a)? {
        return Ok(result);
    }
    let attachment = a.text("attachment")?;
    let (h, access) = associated(db, s, attachment)?;
    if access != "control" || !h.controls {
        return fault(
            "runtime_read_only",
            "Updating a running development game requires an opted-in control attachment",
            json!({}),
        );
    }
    let detail = json!({"session":s.id,"instance":h.instance,"build":h.build,"operation":op,"attachment":attachment,
        "key":key,"digest":store::request_hash(payload)});
    let event = store::event(&db.sql, "runtime.intervention.request", &s.actor, &detail)?;
    let mut data = payload.clone();
    data["requestKey"] = json!(store::request_hash(a));
    let mut result = match h.request(op, &data) {
        Ok(value) => value,
        Err(err) => {
            store::event(
                &db.sql,
                "runtime.intervention.failed",
                &s.actor,
                &json!({"request":event,"reason":err.to_string()}),
            )?;
            return Err(err);
        }
    };
    normalize_intervention(op, &mut result);
    store::once(&db.sql, &s.actor, &name, a, |sql| {
        result["audit"] = json!(store::event(
            sql,
            &name,
            &s.actor,
            &json!({"request":event,"observation":crate::error::small(&result)})
        )?);
        Ok(result)
    })
}
// A game launched by an earlier development worker can keep running across
// a host upgrade. Preserve its migration report before store::once adds the
// public retry receipt. New workers already call this field epoch.
fn normalize_intervention(op: &str, result: &mut Value) {
    if op == "pluginSwap"
        && let Some(row) = result.as_object_mut()
        && let Some(epoch) = row.remove("receipt")
    {
        row.entry("epoch").or_insert(epoch);
    }
}

#[test]
fn plugin_change_survives_old_and_new_worker_envelopes() {
    let change = json!({"from":"first","to":"second","tick":87,"input":{"result":{"kept":4}}});
    for field in ["receipt", "epoch"] {
        let mut result = json!({"instance":"running","tick":87,field:change});
        normalize_intervention("pluginSwap", &mut result);
        assert!(result.get("receipt").is_none());
        result["receipt"] = json!({"id":"stored","key":"k"});
        assert_eq!(result["epoch"], change);
        assert_eq!(result["receipt"]["key"], "k");
    }
}
