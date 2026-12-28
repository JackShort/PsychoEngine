//! Durable, leased builds, captures and film renders. Only the lease owner can publish a result.
use crate::{assets,desktop,error::{self,Args},pack,project,store::{self,Db,Session,now,transaction,token}};
use anyhow::{Context,Result,ensure};
use rusqlite::{params,OptionalExtension};
use serde_json::{Value,json};
use std::{fs,path::{Path,PathBuf},process::{Command,Stdio},time::{Instant,Duration},thread,sync::{Arc,mpsc},collections::BTreeMap};

/// How the background jobs of a plugin's own operation run. The plugin queues
/// them with [`submit`] and offers this from `AuthorPlugin::job`.
#[derive(Clone,Copy)]
pub struct JobKind{
    /// Gets the arguments that were queued. Report progress as an object. An
    /// error from the report means that nobody waits for the job any more, so
    /// return it.
    pub run:fn(&Db,&Session,&Value,&mut dyn FnMut(&Value)->Result<()>)->Result<Value>,
    /// What a failure names as its `module` and as the way on.
    pub module:&'static str,
    pub recovery:&'static str,
}
fn kind(op:&str)->Option<JobKind>{crate::plugin::global_author_registry().job(op)}
/// A job to queue.
pub struct NewJob<'a>{
    pub operation:&'a str,
    pub revision:&'a str,
    /// For `JobKind::run`. `fingerprint` is the request's unless it is given.
    /// `job.status` shows `plan` and `build`.
    pub args:Value,
    /// More fields for the answer.
    pub answer:Value,
    /// Looks at the other jobs, as nothing else can queue one meanwhile.
    pub check:&'a dyn Fn(&rusqlite::Connection)->Result<()>,
}
/// Queue a job of a plugin's operation and start it.
pub fn submit(db:&Db,s:&Session,a:&Value,mut job:NewJob)->Result<Value>{
    s.require("execute")?;
    if job.args["fingerprint"].is_null(){job.args["fingerprint"]=json!(store::request_hash(a))}
    let result=store::once(&db.sql,&s.actor,job.operation,a,|sql|enqueue(sql,s,&job))?;
    launch(db,s,result.text("id")?)?;
    Ok(result)
}
/// The answer to a request that queued its job before. Ask first when the
/// arguments of the job cost something to work out or may be gone by now.
pub fn queued(db:&Db,s:&Session,op:&str,a:&Value)->Result<Option<Value>>{
    let Some(out)=store::receipt(&db.sql,&s.actor,op,store::request(a)?,a)?else{return Ok(None)};
    launch(db,s,out.text("id")?)?;
    Ok(Some(out))
}
fn enqueue(sql:&rusqlite::Connection,s:&Session,job:&NewJob)->Result<Value>{
    store::check_active(sql,s)?;
    ensure!(!queue_full(sql,s)?,"wait for an existing job before queuing another");
    (job.check)(sql)?;
    let id=token(sql,"job")?;
    sql.execute("insert into jobs(id,session,revision,operation,args,state,created,updated) values(?,?,?,?,?,'queued',?,?)",
        params![id,s.id,job.revision,job.operation,job.args.to_string(),now(),now()])?;
    let mut receipt=json!({"id":id,"revision":job.revision,"state":"queued","fingerprint":job.args["fingerprint"]});
    receipt.as_object_mut().unwrap().extend(job.answer.as_object().into_iter().flatten().map(|(k,v)|(k.clone(),v.clone())));
    store::event(sql,"job.queued",&s.actor,&receipt)?;
    Ok(receipt)
}

const LEASE:i64=9;

// Only the CLI knows how to handle __worker. Library embedders and Rust test
// binaries use an in-process thread. A CLI can exit immediately after submit,
// so decide at entry, independent of the executable name or installation path.
static CLI_WORKERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opt in from the executable that implements the private worker entry point.
pub fn enable_cli_workers() {
    CLI_WORKERS.store(true, std::sync::atomic::Ordering::Relaxed);
}
fn frontend(files:&BTreeMap<String,Vec<u8>>)->BTreeMap<&String,String>{
    files.iter().map(|(k,v)|(k,world::digest(v))).collect()
}
fn build_limits(budgets: &world::ResolvedBudgets) -> Value {
    let unconstrained = budgets.is_unlimited();
    let ref_limits = art::refinement::Limits::for_native(unconstrained);
    let scenery_vertices = budgets.geometry.vertices.min(u32::MAX as usize).saturating_sub(500_000);
    let scenery_indices = budgets.geometry.indices.min(u32::MAX as usize);
    json!({
        "standardStartup": 8_000_000,
        "compactStartup": 6_000_000,
        "detailPages": ref_limits.detail_pages,
        "placedNodes": ref_limits.placed_nodes,
        "placedGroups": ref_limits.placed_groups,
        "cutIndices": ref_limits.cut_indices,
        "morphDeltas": art::visual::max_morph_deltas(unconstrained),
        "animationKeys": world::visual::evaluator::max_keys(unconstrained),
        "parts": art::visual::max_parts(unconstrained),
        "sceneryVertices": scenery_vertices,
        "sceneryIndices": scenery_indices,
    })
}
fn plan(db:&Db,rev:&str)->Result<Value>{
    let p=store::read(&db.sql,rev)?;
    let budgets=p.budgets();
    let web=pack::build_frontend(&p)?;
    let code=project::compile(&p)?;
    let rights=assets::check_rights(&p).err().map(|e|e.to_string());
    let sources=p.assets.iter().map(|(name,v)|(name,&v.digest)).collect::<BTreeMap<_,_>>();
    let bytes=p.assets.values().map(|v|v.bytes).sum::<usize>();
    let build_target=if budgets.is_native(){"native"}else{"webgpu"};
    let settings=json!({"engine":crate::VERSION,"api":world::ENGINE_API,"tree":world::fingerprint(&p),
        "module":world::digest(&code),"client":frontend(&web),"sources":sources,"target":build_target,"wire":pack::WIRE_FORMAT});
    Ok(json!({"revision":rev,"inputs":settings,"fingerprint":world::fingerprint(&settings),"sourceBytes":bytes,
        "entities":p.scene.entities.len(),"deliverable":rights.is_none(),"rightsError":rights,
        "target":budgets.target.as_str(),"budgets":budgets,"webPortabilityWarnings":budgets.web_portability_warnings_for_project(&p),
        "limits":build_limits(&budgets)}))
}
// Preflight offers a read-only snapshot of these same admission checks.
// Only the transaction in queue reserves a slot.
pub fn queue_full(sql:&rusqlite::Connection,s:&Session)->Result<bool>{
    let count:i64=sql.query_row("select count(*) from jobs j join sessions s on s.id=j.session where s.actor=? and j.state in ('queued','running') and j.updated>?",params![s.actor,now()-LEASE],|r|r.get(0))?;
    Ok(count>=2)
}
fn queue_build(db:&Db,s:&Session,a:&Value)->Result<Value>{
    let op="build.create";
    if let Some(out)=queued(db,s,op,a)?{return Ok(out)}
    let args=plan(db,a.opt("revision").unwrap_or(&s.head))?;
    ensure!(args["deliverable"]==true,"{}",args["rightsError"]);
    let revision=args.text("revision")?.to_owned();
    let job=NewJob{operation:op,revision:&revision,args,answer:json!({}),check:&|_|Ok(())};
    submit(db,s,a,job)
}
pub fn submit_script(db:&Db,s:&Session,a:&Value,service:&crate::service::Service)->Result<Value>{
    let op="script.submit";
    crate::program::budget(a,true)?;
    let _=a.text("source")?;
    let args=json!({"request":a,"grants":s.grants,"state":crate::project::canonical(&service.state)?,
        "cacheNamespace":service.cache_namespace()?,"fingerprint":store::request_hash(a)});
    let result=store::once(&db.sql,&s.actor,op,a,|sql|{
        let revision=store::head(sql,&s.branch)?;
        enqueue(sql,s,&NewJob{operation:op,revision:&revision,args:args.clone(),answer:json!({}),check:&|_|Ok(())})
    })?;
    launch(db,s,result.text("id")?)?;
    Ok(result)
}
/// Queue a run.sweep that is too long for one call. The caller has checked the
/// plan. `summary.base` pins the run the worker must find unchanged.
pub(crate) fn submit_sweep(db:&Db,s:&Session,a:&Value,revision:&str,mut summary:Value)->Result<Value>{
    let args=json!({"request":a,"base":summary["base"]});
    summary["mode"]=json!("job");
    submit(db,s,a,NewJob{operation:"run.sweep",revision,args,answer:summary,check:&|_|Ok(())})
}
/// Queue a render.capture. `request` pins the build that the caller sealed.
pub(crate) fn submit_capture(db:&Db,s:&Session,a:&Value,revision:&str,request:Value)->Result<Value>{
    let build=request["build"].clone();
    let answer=if build.is_string(){json!({"build":build})}else{json!({})};
    submit(db,s,a,NewJob{operation:"render.capture",revision,args:json!({"build":build,"request":request}),answer,check:&|_|Ok(())})
}
fn stage(db:&Db,lease:&str)->Result<PathBuf>{
    project::local(&db.root,&format!(".engine/work/{}",error::id(lease)?))
}
fn output(db:&Db,build:&str)->Result<PathBuf>{
    ensure!(build.len()==20&&build.bytes().all(|b|b.is_ascii_hexdigit()),"invalid build id");
    project::local(&db.root,&format!(".engine/builds/{build}"))
}
pub fn locate(db:&Db,build:&str)->Result<PathBuf>{
    Ok(manifest(db,build)?.0)
}
pub(crate) fn manifest(db:&Db,build:&str)->Result<(PathBuf,Vec<u8>)>{
    let path=output(db,build)?;
    let expected:String=db.sql.query_row("select manifest_sha256 from build_seals where id=?",[build],|r|r.get(0)).optional()?.context("unknown build")?;
    let bytes=fs::read(project::local(&path,"manifest.json")?)?;
    ensure!(pack::sha(&bytes)==expected,"build manifest differs from the stored seal");
    Ok((path,bytes))
}
/// Load only the simulation, even for a build with gigabytes of scenery.
/// Check both payloads against the exact manifest bytes authenticated above.
pub fn simulation(db:&Db,build:&str)->Result<(world::Project,Vec<u8>,String)>{
    let ([project,code],seal)=payloads(db,build)?;
    of_this_engine(build,&code)?;
    Ok((serde_json::from_slice(&project)?,code,seal))
}
/// A module as another version of the script engine would have compiled it, by its header.
#[cfg(test)]
pub(crate) fn by_another_engine(code:&[u8])->Vec<u8>{
    let mut code=code.to_vec();code[8]^=1;code
}
fn of_this_engine(build:&str,code:&[u8])->Result<()>{
    ensure!(!world::from_other_engine(code),"build {build} was made with another version of the engine, and this one can't run its scripts. Make a new build of the revision with build.create and start its runs again, or leave out build where the revision is enough");
    Ok(())
}
/// Refuse a build that the desktop player of this engine can't run. In a browser every build runs,
/// because it has its own player.
pub(crate) fn plays_here(db:&Db,build:&str)->Result<()>{
    let (base,_)=manifest(db,build)?;
    // Whoever plays it checks the file itself.
    fs::read(project::local(&base,&format!("app-{build}/orders.psbc"))?).map_or(Ok(()),|code|of_this_engine(build,&code))
}
/// The world and the program of a build as they were sealed, and the digest of its manifest.
/// The checks take a small part of the time that opening the world does.
pub(crate) fn payloads(db:&Db,build:&str)->Result<([Vec<u8>;2],String)>{
    let (base,signed)=manifest(db,build)?;
    let manifest:Value=serde_json::from_slice(&signed)?;
    let load=|name:&str|->Result<Vec<u8>>{
        let bytes=fs::read(project::local(&base,&format!("app-{build}/{name}"))?)?;
        ensure!(manifest["files"][name]["sha256"]==pack::sha(&bytes),
            "sealed {name} differs from the build");
        Ok(bytes)
    };
    Ok(([load("world.json")?,load("orders.psbc")?],pack::sha(&signed)))
}
fn previous_build(db:&Db)->Option<pack::Previous>{
    let id:String=db.sql.query_row(
        "select id from builds order by created desc, rowid desc limit 1",[],|r|r.get(0)
    ).ok()?;
    let (root,bytes)=manifest(db,&id).ok()?;
    let manifest:Value=serde_json::from_slice(&bytes).ok()?;
    if manifest["build"]!=id||manifest["wire"]!=pack::WIRE_FORMAT{return None}
    Some(pack::Previous{root,manifest,mode:pack::ReuseMode::DevImmutable})
}
fn complete(db:&Db,s:&Session,id:&str,lease:&str,steps:&pack::Steps)->Result<()>{
    let (rev,args,operation):(String,String,String)=db.sql.query_row("select revision,args,operation from jobs where id=? and session=? and state='running' and lease=?",
        params![id,s.id,lease],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.context("lease lost")?;
    let plan:Value=serde_json::from_str(&args)?;
    if operation=="script.submit"{
        let service=crate::service::Service{actor:s.actor.clone(),allowed:serde_json::from_value(plan["grants"].clone())?,
            scope:Some(db.root.clone()),state:PathBuf::from(plan.text("state")?),
            submitted_namespace:plan.opt("cacheNamespace").map(str::to_owned)};
        let receipt=crate::program::background(db,s,&plan["request"],&rev,id,lease,service)?;
        let tx=transaction(&db.sql)?;
        store::check_active(&tx,s)?;
        let won=tx.execute("update jobs set state='succeeded',result=?,lease=null,updated=? where id=? and session=? and state='running' and lease=?",
             params![receipt.to_string(),now(),id,s.id,lease])?;
        if won==1{store::event(&tx,"job.succeeded",&s.actor,&json!({"job":id,"revision":rev}))?;}
        tx.commit()?;
        return Ok(())
    }
    if operation=="run.sweep"{
        let mut shown=usize::MAX;
        let output=crate::runner::sweep_job(db,s,&plan,&mut |done,total|{
            // Renewing the lease is the heartbeat's work. Publish progress
            // when it moves and otherwise only confirm the lease is current.
            let held=if done==shown{
                db.sql.query_row("select exists(select 1 from jobs where id=? and session=? and state='running' and lease=?)",
                    params![id,s.id,lease],|row|row.get(0))?
            }else{
                shown=done;
                db.sql.execute("update jobs set updated=?,result=? where id=? and session=? and state='running' and lease=?",
                    params![now(),json!({"completed":done,"total":total}).to_string(),id,s.id,lease])?==1
            };
            ensure!(held,"sweep cancelled or superseded");Ok(())
        })?;
        // Persisted variants and the result become visible together, and only to the lease owner.
        let tx=transaction(&db.sql)?;
        store::check_active(&tx,s)?;
        let held:bool=tx.query_row("select exists(select 1 from jobs where id=? and session=? and state='running' and lease=?)",
            params![id,s.id,lease],|row|row.get(0))?;
        if !held{return Ok(())}
        let result=output.publish(&tx,s)?;
        tx.execute("update jobs set state='succeeded',result=?,lease=null,updated=? where id=? and session=? and state='running' and lease=?",
            params![result.to_string(),now(),id,s.id,lease])?;
        store::event(&tx,"job.succeeded",&s.actor,&json!({"job":id,"revision":rev}))?;
        tx.commit()?;
        return Ok(())
    }
    let own=kind(&operation);
    if operation=="render.capture"||own.is_some(){
        let mut last=Value::Null;
        let mut report=|value:&Value|{
            // The heartbeat thread already renews the lease. Repeated polls
            // during one GPU operation need only check whether it is current.
            let active=if value==&last{
                db.sql.query_row("select exists(select 1 from jobs where id=? and session=? and state='running' and lease=?)",
                    params![id,s.id,lease],|row|row.get(0))?
            }else{
                let changed=db.sql.execute("update jobs set updated=?,result=? where id=? and session=? and state='running' and lease=?",
                    params![now(),value.to_string(),id,s.id,lease])?;
                last=value.clone();
                changed==1
            };
            ensure!(active,"job cancelled or superseded");Ok(())
        };
        let result=match own{
            Some(own)=>(own.run)(db,s,&plan,&mut report)?,
            None=>crate::preview::background(db,s,&plan["request"],&mut report)?,
        };
        let tx=transaction(&db.sql)?;
        store::check_active(&tx,s)?;
        let won=tx.execute("update jobs set state='succeeded',result=?,lease=null,updated=? where id=? and session=? and state='running' and lease=?",
            params![result.to_string(),now(),id,s.id,lease])?;
        if won==1{
            let mut told=json!({"job":id,"revision":rev});
            if plan["plan"].is_string(){told["plan"]=plan["plan"].clone()}
            store::event(&tx,"job.succeeded",&s.actor,&told)?;
        }
        tx.commit()?;
        return Ok(())
    }
    ensure!(operation=="build.create","no plugin in this build runs {operation}");
    let p=store::read(&db.sql,&rev)?;
    let web=pack::build_frontend(&p)?;
    let inputs=&plan["inputs"];
    ensure!(world::fingerprint(&p)==inputs["tree"]&&inputs["client"]==json!(frontend(&web))&&inputs["engine"]==crate::VERSION
        &&inputs["wire"]==pack::WIRE_FORMAT&&inputs["module"]==world::digest(&project::compile(&p)?),"inputs changed since scheduling. Queue a fresh build");
    let temp=stage(db,lease)?;
    ensure!(!temp.exists(),"build staging area exists");
    let result=pack::export_incremental(&p,&db.root,&temp,web,previous_build(db),steps)?;
    let build=result.text("build")?;
    if let Some(parts)=steps.parts.lock().expect("parts of a build").take(){parts.write(&temp)?;}
    let dest=output(db,build)?;
    let seal=pack::sha(&fs::read(temp.join("manifest.json"))?);
    let tx=transaction(&db.sql)?;
    store::check_active(&tx,s)?;
    let won=tx.execute("update jobs set state='succeeded',result=?,lease=null,updated=? where id=? and session=? and state='running' and lease=?",
        params![result.to_string(),now(),id,s.id,lease])?;
    if won==0{return Ok(())}
    fs::create_dir_all(dest.parent().unwrap())?;
    if dest.exists(){
        let old=pack::verify(&dest)?;
        ensure!(old["manifestSha256"]==seal,"existing build conflict. Retry after verifying the stored files");
    }else{fs::rename(&temp,&dest)?}
    tx.execute("insert or ignore into build_seals values(?,?,?,?)",params![build,seal,args,result.to_string()])?;
    let pinned:String=tx.query_row("select manifest_sha256 from build_seals where id=?",[build],|r|r.get(0))?;
    ensure!(pinned==seal,"inconsistent manifest pin");
    tx.execute("insert or ignore into builds values(?,?,?,?)",params![build,rev,format!(".engine/builds/{build}"),now()])?;
    store::event(&tx,"job.succeeded",&s.actor,&json!({"job":id,"build":build,"revision":rev}))?;
    tx.commit()?;Ok(())
}
fn fail(db:&Db,s:&Session,id:&str,lease:&str,err:&anyhow::Error)->Result<()>{
    let tx=transaction(&db.sql)?;
    let op:String=tx.query_row("select operation from jobs where id=? and session=?",params![id,s.id],|r|r.get(0))?;
    let mut reason=error::message(&op,err);
    let own=kind(&op);
    if op=="script.submit"{
        reason["module"]=json!("script");
        let prior:Option<String>=tx.query_row("select result from jobs where id=? and lease=?",params![id,lease],|r|r.get(0)).optional()?.flatten();
        if let Some(v)=prior{reason["lastProgress"]=serde_json::from_str(&v)?;}
    }else if op=="render.capture"||own.is_some(){
        let (module,recovery)=own.map_or(("preview","Queue the capture again with a new requestKey"),|k|(k.module,k.recovery));
        reason["module"]=json!(module);
        reason["recovery"]=json!(recovery);
        let prior:Option<String>=tx.query_row("select result from jobs where id=? and session=? and state='running' and lease=?",
            params![id,s.id,lease],|r|r.get(0)).optional()?.flatten();
        if let Some(saved)=prior.and_then(|v|serde_json::from_str::<Value>(&v).ok()){
            reason["lastProgress"]=saved;
        }
    }else if op=="run.sweep"{
        reason["module"]=json!("sweep");
        reason["recovery"]=json!("Check the base run with run.inspect and queue the sweep again with a new requestKey");
    }else if op!="build.create"{
        reason["recovery"]=json!("Run it with a pe that has the plugin of this operation");
    }else{
        reason["module"]=json!("web.export");
        reason["recovery"]=json!("Correct the inputs and queue a fresh build");
    }
    let changed=tx.execute("update jobs set state='failed',result=?,lease=null,updated=? where id=? and session=? and state='running' and lease=?",
        params![reason.to_string(),now(),id,s.id,lease])?;
    if changed>0{store::event(&tx,"job.failed",&s.actor,&json!({"job":id,"error":reason}))?;}
    tx.commit()?;Ok(())
}
/// Folders of workers that were cut off, by a restart of the computer or a full disk for example.
/// Such a job starts anew under another lease, so nobody comes back for what they hold. The export
/// of a large level leaves gigabytes.
fn abandoned(db:&Db)->Result<Vec<PathBuf>>{
    let folder=project::local(&db.root,".engine/work")?;
    let mut leases=db.sql.prepare("select lease from jobs where state='running' and updated>=? and lease is not null")?;
    let alive=leases.query_map([now()-LEASE],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    let Ok(all)=fs::read_dir(folder) else{return Ok(vec![])};
    Ok(all.flatten().filter(|f|f.file_type().is_ok_and(|t|t.is_dir()))
        .filter(|f|f.file_name().to_str().is_some_and(|n|n.starts_with("lease_")&&!alive.contains(n)))
        .map(|f|f.path()).collect())
}
/// Working folders of commands that were cut off: films, encoders, previews and the like. Each has
/// a name of its own from `store::token`, and nothing tells whose it is. But they all write as they
/// go, so one in which nothing changed for so long has nobody any more.
fn forgotten(db:&Db,quiet:Duration)->Result<Vec<PathBuf>>{
    let Ok(all)=fs::read_dir(project::local(&db.root,".engine/work")?) else{return Ok(vec![])};
    let ours=|n:&str|n.rsplit_once('_').is_some_and(|(kind,id)|kind!="lease"&&id.len()==32&&id.bytes().all(|b|b.is_ascii_hexdigit()));
    let still=|m:std::io::Result<fs::Metadata>|m.and_then(|m|m.modified()).is_ok_and(|t|t.elapsed().is_ok_and(|age|age>=quiet));
    Ok(all.flatten().filter(|f|f.file_type().is_ok_and(|t|t.is_dir())&&f.file_name().to_str().is_some_and(ours))
        .filter(|f|still(f.metadata())&&fs::read_dir(f.path()).is_ok_and(|inside|inside.flatten().all(|f|still(f.metadata()))))
        .map(|f|f.path()).collect())
}
/// Every worker clears what others left. One that wakes with the computer renews its lease within
/// two seconds, so a folder goes only if it is still nobody's after `pause`.
fn sweep(db:&Db,pause:Duration)->Result<()>{
    for path in forgotten(db,Duration::from_secs(24*3600))?{let _=fs::remove_dir_all(path);}
    let first=abandoned(db)?;
    if first.is_empty(){return Ok(())}
    thread::sleep(pause);
    for path in abandoned(db)?.iter().filter(|p|first.contains(p)){let _=fs::remove_dir_all(path);}
    Ok(())
}
pub fn worker(root:&Path,actor:&str,sid:&str,id:&str,lease:&str)->Result<()>{
    let db=Db::open(root,actor)?;
    crate::shelf::keep_tiles(&db.root);
    let (place,who)=(root.to_path_buf(),actor.to_string());
    let sweeper=thread::spawn(move||{let _=Db::open(&place,&who).and_then(|db|sweep(&db,Duration::from_secs(5)));});
    let s=db.session(actor,sid)?;
    s.require("execute")?;
    let (stop,watch)=mpsc::channel();
    let key=id.to_string();let ticket=lease.to_string();
    let file=project::for_library(project::local(root,".engine/journal.sqlite")?);
    let steps=Arc::new(pack::Steps::default());let told=steps.clone();
    let pulse=thread::spawn(move||->Result<()>{
        let sql=rusqlite::Connection::open(file)?;
        while matches!(watch.recv_timeout(Duration::from_secs(2)),Err(mpsc::RecvTimeoutError::Timeout)){
            // Of the jobs, only a build has steps. The others write their own progress.
            let progress=told.report().map(|v|v.to_string());
            if sql.execute("update jobs set updated=?,result=coalesce(?,result) where id=? and lease=? and state='running'",params![now(),progress,key,ticket])?==0{break}
        }
        Ok(())
    });
    let outcome=complete(&db,&s,id,lease,&steps);
    let _=stop.send(());let _=pulse.join();
    if let Err(err)=outcome{fail(&db,&s,id,lease,&err)?;}
    let temp=stage(&db,lease)?;
    if temp.is_dir(){let _=fs::remove_dir_all(temp);}
    let _=fs::remove_file(log(&db,id)?);
    let _=sweeper.join();
    Ok(())
}
/// Where the next worker of a job writes what goes wrong. Without the file the job runs all the same.
fn notes(file:&Path,lease:&str)->Stdio{
    let open=||->std::io::Result<fs::File>{
        if let Some(dir)=file.parent(){fs::create_dir_all(dir)?}
        let mut out=fs::OpenOptions::new().create(true).append(true).open(file)?;
        std::io::Write::write_all(&mut out,format!("== worker {lease}\n").as_bytes())?;
        Ok(out)
    };
    open().map_or_else(|_|Stdio::null(),Stdio::from)
}
/// What the workers of a job wrote before they stopped, one part for each worker.
fn log(db:&Db,id:&str)->Result<PathBuf>{
    project::local(&db.root,&format!(".engine/work/{}.log",error::id(id)?))
}
/// How often a worker of the job crashed, and what the last one said. A worker that was stopped
/// from outside, with the computer for example, says nothing and is not counted.
fn crashes(text:&str)->(usize,Option<String>){
    let marks=["panicked at","has overflowed its stack","memory allocation of"];
    let parts:Vec<_>=text.split("== worker ").filter_map(|part|marks.iter().filter_map(|m|part.find(m)).min()
        .map(|at|part[part[..at].rfind('\n').map_or(0,|n|n+1)..].lines().take(3).map(str::trim).filter(|l|!l.is_empty()&&!l.starts_with("note:")&&!l.starts_with("stack backtrace"))
            .collect::<Vec<_>>().join(" ").chars().take(600).collect::<String>())).collect();
    (parts.len(),parts.last().cloned())
}
/// Reconcile after a restart. A late worker loses its right to promote when its lease changes.
/// A job whose worker crashed gets a second one. After the second crash it fails with the reason.
fn launch(db:&Db,s:&Session,id:&str)->Result<()>{
    let file=log(db,id)?;
    if let (2..,Some(last))=crashes(&String::from_utf8_lossy(&fs::read(&file).unwrap_or_default())){
        let lost:Option<String>=db.sql.query_row("select lease from jobs where id=? and session=? and state='running' and updated<?",
            params![id,s.id,now()-LEASE],|r|r.get(0)).optional()?.flatten();
        if let Some(lease)=lost{
            fail(db,s,id,&lease,&anyhow::anyhow!("the worker of this job crashed twice: {last}"))?;
            let _=fs::remove_file(file);
        }
        return Ok(())
    }
    let tx=transaction(&db.sql)?;
    store::check_active(&tx,s)?;
    let lease=token(&tx,"lease")?;
    let rows=tx.execute("update jobs set state='running',lease=?,updated=? where id=? and session=? and (state='queued' or (state='running' and updated<?))",
        params![lease,now(),id,s.id,now()-LEASE])?;
    if rows==0{return Ok(())}
    store::event(&tx,"job.started",&s.actor,&json!({"job":id}))?;
    tx.commit()?;
    if CLI_WORKERS.load(std::sync::atomic::Ordering::Relaxed){
        let result=std::env::current_exe().and_then(|binary| {
            Command::new(binary).arg("__worker").arg(&db.root).args([&s.actor,&s.id,id,&lease])
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(notes(&file,&lease)).spawn()
        });
        match result{
            Ok(mut process)=>{thread::spawn(move||{let _=process.wait();});},
            Err(e)=>fail(db,s,id,&lease,&e.into())?
        }
    }else{
        let (root,actor,sid,id)=(db.root.clone(),s.actor.clone(),s.id.clone(),id.to_string());
        // Without a thread the job stays running until its lease runs out, and
        // the next look at it starts another.
        let _=thread::Builder::new().name("job".into()).stack_size(crate::runner::STACK)
            .spawn(move||{let _=worker(&root,&actor,&sid,&id,&lease);});
    }
    Ok(())
}
fn status(db:&Db,s:&Session,id:&str)->Result<Value>{
    let (base,data,info)=db.sql.query_row("select revision,operation,state,created,updated,result,args from jobs where id=? and session=?",params![id,s.id],|r|{
        Ok((json!({"id":id,"revision":r.get::<_,String>(0)?,"operation":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,
            "created":r.get::<_,i64>(3)?,"updated":r.get::<_,i64>(4)?}),r.get::<_,Option<String>>(5)?,r.get::<_,String>(6)?))
    }).optional()?.context("job is unknown or belongs to another session")?;
    let mut out=base;
    let args=serde_json::from_str::<Value>(&info)?;
    out["fingerprint"]=args["fingerprint"].clone();
    if args.get("plan").is_some(){out["plan"]=args["plan"].clone();out["build"]=args["build"].clone()}
    if let Some(text)=data{
        let data:Value=serde_json::from_str(&text)?;
        if out["state"]=="succeeded"{
            if !data["build"].is_null(){out["build"]=data["build"].clone()}
            out["result"]=data
        }else if out["state"]=="failed"{out["error"]=data}
        else{out["progress"]=data}
    }
    if out["state"]=="running"&&out["updated"].as_i64().unwrap_or_default()<now()-LEASE{out["state"]=json!("interrupted")}
    Ok(out)
}
/// The state of `job` once it has ended, or after `timeoutMs`.
pub fn wait(db:&Db,s:&Session,a:&Value)->Result<Value>{
    let id=a.text("job")?;
    let start=Instant::now();
    let deadline=start+Duration::from_millis(u64::from(a.int("timeoutMs",30000)?.min(3_600_000)));
    loop{
        let result=status(db,s,id)?;
        match result.opt("state"){
            Some("queued"|"interrupted")=>launch(db,s,id)?,
            Some("running")=>{},
            _=>return Ok(result)
        }
        if Instant::now()>=deadline{return Ok(result)}
        // Look often at first, so that a quick job does not wait.
        thread::sleep((start.elapsed()/16).clamp(Duration::from_millis(5),Duration::from_millis(60)));
    }
}
fn export(db:&Db,s:&Session,a:&Value)->Result<Value>{
    let op="export.web";
    if let Some(old)=store::receipt(&db.sql,&s.actor,op,store::request(a)?,a)?{return Ok(old)}
    let revision=crate::runner::resolve(db,s,a)?;
    if a.get("build").is_none(){
        let p=store::read(&db.sql,&revision)?;
        ensure!(!p.budgets().is_native(),"project targets native (game.budgets.target = \"native\"); use export.native or set game.budgets.target to \"web\"");
    }
    let build=if let Some(id)=a.opt("build"){id.to_string()}else{
        db.sql.query_row("select id from builds where revision=? order by created desc,rowid desc limit 1",[&revision],|r|r.get(0)).optional()?.context("build this revision with build.create first")?
    };
    if a.get("build").is_some(){
        // It brings its own player, so another version of the engine may have made it.
        let ([built,_],_)=payloads(db,&build)?;
        let built:world::Project=serde_json::from_slice(&built)?;
        ensure!(!built.budgets().is_native(),"build targets native (game.budgets.target = \"native\"); use export.native or set game.budgets.target to \"web\"");
    }
    let dir=locate(db,&build)?;
    let proof=pack::verify(&dir)?;
    let sealed_manifest:Value=project::json_file(dir.join("manifest.json"))?;
    ensure!(sealed_manifest["target"].as_str()!=Some("native"),"build targets native (game.budgets.target = \"native\"); use export.native or set game.budgets.target to \"web\"");
    pack::require_notices(&sealed_manifest)?;
    let layers=scenes_of(&dir,&sealed_manifest).and_then(|files|crate::browser_layers::exported(files.iter().map(|(name,data)|(name.as_str(),data))))?;
    let options=pack::ExportOptions::from_args(a)?;
    let debug_draw=pack::debug_draw_requested(a)?;
    let input=Path::new(a.text("path")?);
    let relative=if input.is_absolute(){input.strip_prefix(&db.root).context("path must be beneath the project dist directory")?}else{input};
    let suffix=relative.strip_prefix("dist").context("use dist/<name>")?;
    ensure!(!suffix.as_os_str().is_empty(),"choose a subdirectory under dist");
    let dest=project::local(&db.root,relative.to_str().context("invalid path")?)?;
    let parent=dest.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    let temp=parent.join(token(&db.sql,"export")?);
    fs::create_dir(&temp)?;
    let outcome=(||->Result<Value>{
        let (exported_proof,compressed_only_files)=if options.active(){
            pack::copy_export_with_options(&dir,&temp,options)?
        }else{
            pack::each(&pack::release_files(&dir)?,|item|{
                let name=item.text("path")?;
                let variants=if item["brotli"]["only"]==1{
                    vec![format!("{name}.br")]
                }else{
                    let mut list=vec![name.to_owned(),format!("{name}.gz")];
                    if item.get("brotli").is_some(){list.push(format!("{name}.br"))}
                    list
                };
                for file in variants{
                    let to=project::local(&temp,&file)?;
                    fs::create_dir_all(to.parent().unwrap())?;
                    fs::copy(project::local(&dir,&file)?,&to)?;
                }
                Ok(())
            })?;
            ensure!(pack::verify(&temp)?==proof,"output copy verification failed");
            (proof.clone(),0)
        };
        let exported_proof=if debug_draw{pack::mark_debug_draw(&temp,options.max_file_bytes)?}else{exported_proof};
        store::once(&db.sql,&s.actor,op,a,|sql|{
            store::check_active(sql,s)?;
            if dest.exists(){
                ensure!(pack::verify(&dest).ok().as_ref()==Some(&exported_proof),"destination exists with different content. Choose an unused directory");
            }else{fs::rename(&temp,&dest)?;}
            let mut out=json!({"path":dest,"build":build,"revision":revision,"manifestSha256":exported_proof["manifestSha256"],"verified":exported_proof["verified"]});
            if let Some(warning)=&layers{out["warnings"]=json!([warning]);}
            if let Some(profile)=a.get("deliveryProfile"){out["deliveryProfile"]=profile.clone();}
            if debug_draw{out["debugDraw"]=json!(true);}
            if options.active(){
                out["compressedOnlyFiles"]=json!(compressed_only_files);
                if let Some(limit)=options.max_file_bytes{out["maxFileBytes"]=json!(limit);}
            }
            store::event(sql,"export.web",&s.actor,&json!({"build":build,"revision":revision}))?;
            Ok(out)
        })
    })();
    if temp.exists(){let _=fs::remove_dir_all(&temp);}
    outcome
}
/// The files of a build that say what its scenes hold.
fn scenes_of(dir:&Path,manifest:&Value)->Result<Vec<(String,Vec<u8>)>>{
    let files=manifest["files"].as_object().into_iter().flatten().filter(|(name,_)|crate::browser_layers::wants(name));
    files.map(|(name,entry)|Ok((name.clone(),pack::read_logical(dir,entry.text("path")?,Some(entry))?))).collect()
}
fn beneath_dist(db:&Db,path:&str)->Result<PathBuf>{
    let input=Path::new(path);
    let relative=if input.is_absolute(){input.strip_prefix(&db.root).context("path must be beneath the project dist directory")?}else{input};
    let suffix=relative.strip_prefix("dist").context("use dist/<name>")?;
    ensure!(!suffix.as_os_str().is_empty(),"choose a subdirectory under dist");
    project::local(&db.root,relative.to_str().context("invalid path")?)
}
/// An exported desktop game as one zip.
fn export_zip(db:&Db,s:&Session,a:&Value)->Result<Value>{
    let op="export.zip";
    if let Some(old)=store::receipt(&db.sql,&s.actor,op,store::request(a)?,a)?{return Ok(old)}
    let folder=beneath_dist(db,a.text("path")?)?;
    let output=a.opt("output").map(|o|beneath_dist(db,o)).transpose()?;
    let out=desktop::archive::write(&folder,output.as_deref())?;
    store::once(&db.sql,&s.actor,op,a,|sql|{
        store::check_active(sql,s)?;
        store::event(sql,op,&s.actor,&json!({"sha256":out["sha256"]}))?;
        Ok(out)
    })
}
/// The newest build of a revision for the desktop player. Nobody asked for just that one, so where
/// another version of the engine made it, `make` gives one that plays, and the text says so.
pub(crate) fn newest(db:&Db,revision:&str,make:impl FnOnce()->Result<String>)->Result<(String,Option<String>)>{
    let id:String=db.sql.query_row("select id from builds where revision=? order by created desc,rowid desc limit 1",[revision],|r|r.get(0)).optional()?.context("build this revision with build.create first")?;
    if plays_here(db,&id).is_ok(){return Ok((id,None))}
    let build=make()?;
    let told=format!("The newest build of this revision, {id}, was made with another version of the engine. This export has build {build} of the same revision, made with this one");
    Ok((build,Some(told)))
}
/// The same sealed build as `export.web`, beside a desktop player.
fn export_native(db:&Db,s:&Session,a:&Value)->Result<Value>{
    let op="export.native";
    if let Some(old)=store::receipt(&db.sql,&s.actor,op,store::request(a)?,a)?{return Ok(old)}
    let revision=crate::runner::resolve(db,s,a)?;
    let (build,rebuilt)=match a.opt("build"){
        Some(id)=>(id.to_string(),None),
        None=>newest(db,&revision,||crate::preview::build(db,s,a,&revision))?,
    };
    let dir=locate(db,&build)?;
    plays_here(db,&build)?;
    pack::verify(&dir)?;
    let player=desktop::find(desktop::Target::parse(a.opt("target"))?)?;
    let options=pack::NativeOptions{
        root:db.root.clone(),
        icon:a.opt("icon").map(str::to_string),
        app:a["app"]==true,
    };
    let dest=beneath_dist(db,a.text("path")?)?;
    let parent=dest.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    let temp=parent.join(token(&db.sql,"export")?);
    fs::create_dir(&temp)?;
    let outcome=(||->Result<Value>{
        let proof=pack::export_native(&dir,&temp,&player,&options)?;
        store::once(&db.sql,&s.actor,op,a,|sql|{
            store::check_active(sql,s)?;
            if dest.exists(){
                let content=match proof.opt("app"){Some(app)=>dest.join(app).join("Contents/Resources/content"),None=>dest.join("content")};
                // Exports for two platforms share their content, so the program counts too.
                for (file,key) in [(content.join("manifest.json"),"manifestSha256"),(dest.join(proof.text("executable")?),"playerSha256")]{
                    let existing=fs::read(file).ok().map(|bytes|pack::sha(&bytes));
                    ensure!(existing.as_deref()==proof[key].as_str(),"destination exists with different content. Choose an unused directory");
                }
            }else{fs::rename(&temp,&dest)?;}
            let mut out=json!({"path":dest,"build":build,"revision":revision,"executable":dest.join(proof.text("executable")?),"target":proof["target"],
                "manifestSha256":proof["manifestSha256"],"files":proof["files"],"playerSha256":proof["playerSha256"],"icon":proof["icon"]});
            if let Some(app)=proof.opt("app"){out["app"]=json!(dest.join(app))}
            for key in ["version","shaderCompiler","warnings"]{if let Some(v)=proof.get(key){out[key]=v.clone();}}
            if let Some(why)=&rebuilt{out["rebuilt"]=json!(why)}
            desktop::check_place(&mut out);
            store::event(sql,"export.native",&s.actor,&json!({"build":build,"revision":revision}))?;
            Ok(out)
        })
    })();
    if temp.exists(){let _=fs::remove_dir_all(&temp);}
    outcome
}
pub fn dispatch(db:&Db,s:&Session,op:&str,a:&Value)->Result<Value>{
    ensure!(op=="export.native"||a.opt("target").is_none_or(|t|matches!(t,"webgpu"|"web")),"target must be webgpu");
    match op{
        "build.plan"=>{
            let rev=a.opt("revision").unwrap_or(&s.head);
            let mut out=plan(db,rev)?;
            if a.flag("usage"){
                let p=store::read(&db.sql,rev)?;
                let textures=crate::importers::texture_usage(&db.root,&p)?;
                if !p.budgets().is_native()&&let Some(why)=crate::browser_layers::sentence(&textures)&&let Some(list)=out["webPortabilityWarnings"].as_array_mut(){
                    list.push(json!(why));
                }
                out["usage"]=json!({"source":assets::source_usage(&p),"textures":textures});
            }
            Ok(out)
        }
        "build.create"=>queue_build(db,s,a),
        "build.list"=>{
            let mut q=db.sql.prepare("select id,revision,created from builds order by created desc,rowid desc limit ?")?;
            let rows=q.query_map([a.int("limit",20)?.clamp(1,250)],|r|Ok(json!({"build":r.get::<_,String>(0)?,"revision":r.get::<_,String>(1)?,"created":r.get::<_,i64>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(json!({"builds":rows}))
        }
        "build.verify"=>pack::verify(&locate(db,a.text("build")?)?),
        "job.list"=>{
            let mut q=db.sql.prepare("select id from jobs where session=? order by created desc,rowid desc limit ?")?;
            let ids=q.query_map(params![s.id,a.int("limit",25)?.clamp(1,100)],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let rows=ids.iter().map(|key|status(db,s,key)).collect::<Result<Vec<_>>>()?;
            Ok(json!({"jobs":rows}))
        }
        "job.wait"=>wait(db,s,a),
        "job.status"=>status(db,s,a.text("job")?),
        "job.cancel"=>store::once(&db.sql,&s.actor,op,a,|sql|{
            store::check_active(sql,s)?;
            let id=a.text("job")?;
            let n=sql.execute("update jobs set state='cancelled',updated=?,lease=null where id=? and session=? and state in ('queued','running')",params![now(),id,s.id])?;
            if n>0{store::event(sql,"job.cancelled",&s.actor,&json!({"job":id}))?;}
            status(db,s,id)
        }),
        "export.web"=>export(db,s,a),
        "export.native"=>export_native(db,s,a),
        "export.zip"=>export_zip(db,s,a),
        "publish.plan"=>{
            let build=a.text("build")?;
            let path=locate(db,build)?;
            let verified=pack::verify(&path)?;
            pack::require_notices(&project::json_file(path.join("manifest.json"))?)?;
            let files=pack::release_files(&path)?;
            Ok(json!({"build":build,"files":files,"verified":verified["verified"],"published":false,"entry":"index.html",
                "compression":"Negotiate br (.br where listed) and gzip (.gz) with Accept-Encoding. Keep the original MIME type. Set Content-Encoding and Vary. Use plain files otherwise. Where brotli.direct is 1 (including brotli.only), serve the exact .br path as application/octet-stream without Content-Encoding.",
                "rollback":"Keep the prior hashed folder and restore its manifest and index together."}))
        }
        _=>anyhow::bail!("unknown build operation")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Result<Self> {
            let id = token(&rusqlite::Connection::open_in_memory()?, tag)?;
            let dir = std::env::temp_dir().join(id);
            fs::create_dir(&dir)?;
            project::write(&dir, &world::fixtures::example())?;
            Ok(Self(dir))
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn open_session(db: &Db) -> Result<Session> {
        let grants = ["read", "stage", "commit", "execute"].map(String::from);
        let opened = db.new_session("ada", &json!({"branch":"main","key":"open/main"}), &grants)?;
        db.session("ada", opened.text("session")?)
    }

    #[test]
    fn export_web_blocks_native_target_budgets_and_allows_web_overrides() -> Result<()> {
        let dir = TempDir::new("jobs_native_guard")?;
        let db = Db::open(&dir.0, "ada")?;
        let s = open_session(&db)?;

        // Desktop profile sets target = "native": export.web must refuse and point to export.native.
        let edited = db.edit(
            &s,
            "game.set",
            &json!({"base": s.head, "key": "set-desktop"}),
            |p| {
                p.game.budgets = Some(world::Budgets {
                    profile: Some("desktop".into()),
                    ..Default::default()
                });
                Ok(json!({}))
            },
        )?;
        let rev_desktop = edited.text("revision")?.to_string();
        let err = dispatch(
            &db,
            &db.session("ada", &s.id)?,
            "export.web",
            &json!({"revision": rev_desktop, "path": "dist/web", "requestKey": "export-desktop"}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("export.native"), "unexpected error: {err}");

        // Explicit target = "web" with raised limits passes the native-target guard
        // (proceeding to require build.create first) while still surfacing web warnings.
        let edited = db.edit(
            &db.session("ada", &s.id)?,
            "game.set",
            &json!({"base": rev_desktop, "key": "set-web-high"}),
            |p| {
                p.game.budgets = Some(world::Budgets {
                    target: Some(world::BudgetTarget::Web),
                    world: Some(world::WorldBudgets {
                        entities: Some(64_000),
                        bodies: Some(32_000),
                        ..Default::default()
                    }),
                    ..Default::default()
                });
                Ok(json!({}))
            },
        )?;
        let rev_web = edited.text("revision")?.to_string();
        let err = dispatch(
            &db,
            &db.session("ada", &s.id)?,
            "export.web",
            &json!({"revision": rev_web, "path": "dist/web", "requestKey": "export-web-high"}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("build.create"),
            "expected web target to pass native guard and reach build lookup, got: {err}"
        );
        let loaded = store::read(&db.sql, &rev_web)?;
        assert!(!loaded.budgets().web_portability_warnings().is_empty());
        Ok(())
    }

    #[test]
    fn a_job_whose_worker_crashes_twice_fails_with_the_reason() -> Result<()> {
        let dir = TempDir::new("jobs_crash")?;
        let db = Db::open(&dir.0, "ada")?;
        let s = open_session(&db)?;
        let lapsed = |id: &str| {
            db.sql.execute(
                "insert into jobs(id,session,revision,operation,args,state,created,updated,lease) values(?,?,?,'build.create','{}','running',0,0,'lease_a')",
                params![id, s.id, s.head],
            )
        };
        let said = |id: &str, text: &str| -> Result<()> {
            let file = log(&db, id)?;
            fs::create_dir_all(file.parent().unwrap())?;
            Ok(fs::write(file, text)?)
        };
        let panic = "== worker lease_a\n\nthread 'pe-world-7' (12) panicked at crates/world/src/clip.rs:112:35:\nindex out of bounds: the len is 1 but the index is 1\nstack backtrace:\n";
        lapsed("job_a")?;
        said("job_a", &format!("{panic}{panic}"))?;
        let out = wait(&db, &s, &json!({"job": "job_a", "timeoutMs": 4000}))?;
        assert_eq!(out["state"], "failed", "{out}");
        let text = out["error"]["message"].as_str().unwrap();
        assert!(text.contains("crashed twice") && text.contains("clip.rs:112:35") && text.contains("the index is 1"), "{text}");
        assert!(!text.contains("backtrace") && !log(&db, "job_a")?.exists(), "{text}");

        // One crash and any number of stops from outside get another worker.
        lapsed("job_b")?;
        said("job_b", &format!("== worker lease_x\n== worker lease_y\n{panic}== worker lease_z\n"))?;
        launch(&db, &s, "job_b")?;
        let lease: Option<String> = db.sql.query_row("select lease from jobs where id='job_b'", [], |r| r.get(0))?;
        assert_ne!(lease.as_deref(), Some("lease_a"));
        Ok(())
    }

    #[test]
    fn what_a_worker_that_was_cut_off_left_is_cleared() -> Result<()> {
        let dir = TempDir::new("jobs_sweep")?;
        let db = Db::open(&dir.0, "ada")?;
        let s = open_session(&db)?;
        let work = dir.0.join(".engine/work");
        let job = |id: &str, state: &str, updated: i64, lease: &str| -> Result<()> {
            db.sql.execute(
                "insert into jobs(id,session,revision,operation,args,state,created,updated,lease) values(?,?,?,'build.create','{}',?,0,?,?)",
                params![id, s.id, s.head, state, updated, lease],
            )?;
            fs::create_dir_all(work.join(lease).join("app"))?;
            Ok(fs::write(work.join(lease).join("app/models.mesh"), "half")?)
        };
        job("job_cut", "running", 0, "lease_cut")?;
        job("job_done", "succeeded", now(), "lease_done")?;
        job("job_busy", "running", now(), "lease_busy")?;
        job("job_wakes", "running", 0, "lease_wakes")?;
        // Another worker may have a folder of its own kind here, and a job keeps its log.
        fs::create_dir_all(work.join("probe_1"))?;
        fs::write(work.join("job_cut.log"), "")?;
        let file = project::for_library(project::local(&dir.0, ".engine/journal.sqlite")?);
        let pulse = thread::spawn(move || -> Result<()> {
            thread::sleep(Duration::from_millis(200));
            rusqlite::Connection::open(file)?.execute("update jobs set updated=? where id='job_wakes'", [now()])?;
            Ok(())
        });
        sweep(&db, Duration::from_secs(2))?;
        pulse.join().unwrap()?;
        let mut left: Vec<_> = fs::read_dir(&work)?.flatten().map(|f| f.file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["job_cut.log", "lease_busy", "lease_wakes", "probe_1"]);
        sweep(&db, Duration::from_secs(3600))?;
        Ok(())
    }

    #[test]
    fn a_working_folder_goes_once_nothing_in_it_changes() -> Result<()> {
        let dir = TempDir::new("jobs_forgotten")?;
        let db = Db::open(&dir.0, "ada")?;
        let work = dir.0.join(".engine/work");
        let film = store::token(&db.sql, "cinema")?;
        for name in [film.as_str(), "trial-stage", "lease_00112233445566778899aabbccddeeff"] {
            fs::create_dir_all(work.join(name).join("states"))?;
            fs::write(work.join(name).join("readback.bin"), "half")?;
        }
        thread::sleep(Duration::from_millis(1200));
        let names = |quiet| -> Result<Vec<_>> { Ok(forgotten(&db, quiet)?.iter().map(|p| p.file_name().unwrap().to_owned()).collect()) };
        assert_eq!(names(Duration::from_secs(1))?, [film.as_str()]);
        // The folder keeps its time when a file in it is written again.
        fs::write(work.join(&film).join("readback.bin"), "next")?;
        assert!(names(Duration::from_secs(1))?.is_empty());
        sweep(&db, Duration::ZERO)?;
        assert!(work.join(&film).is_dir());
        Ok(())
    }

    #[test]
    fn build_limits_differentiate_desktop_native_from_web_target() {
        let web = world::ResolvedBudgets::web();
        let web_limits = build_limits(&web);
        assert_eq!(web_limits["detailPages"], json!(art::refinement::PORTABLE_DETAIL_PAGES));
        assert_eq!(web_limits["placedNodes"], json!(art::refinement::MAX_PLACED_NODES));
        assert_eq!(web_limits["placedGroups"], json!(art::refinement::MAX_PLACED_GROUPS));
        assert_eq!(web_limits["cutIndices"], json!(art::refinement::MAX_CUT_INDICES));
        assert_eq!(web_limits["morphDeltas"], json!(art::visual::MAX_MORPH_DELTAS));
        assert_eq!(web_limits["parts"], json!(art::visual::MAX_PARTS));
        assert_eq!(web_limits["sceneryVertices"], json!(world::budgets::DEFAULT_GEOMETRY_VERTICES - 500_000));

        let native = world::ResolvedBudgets::profile("desktop").unwrap();
        let native_limits = build_limits(&native);
        assert_eq!(native_limits["detailPages"], json!(art::refinement::NATIVE_DETAIL_PAGES));
        assert_eq!(native_limits["placedNodes"], json!(art::refinement::NATIVE_MAX_PLACED_NODES));
        assert_eq!(native_limits["placedGroups"], json!(art::refinement::NATIVE_MAX_PLACED_GROUPS));
        assert_eq!(native_limits["cutIndices"], json!(art::refinement::NATIVE_MAX_CUT_INDICES));
        assert_eq!(native_limits["morphDeltas"], json!(art::visual::NATIVE_MAX_MORPH_DELTAS));
        assert_eq!(native_limits["parts"], json!(art::visual::NATIVE_MAX_PARTS));
        assert!(native_limits["sceneryVertices"].as_u64().unwrap() > world::budgets::MAX_GEOMETRY_VERTICES as u64);

        // Default unconstrained projects (`BudgetTarget::Any`) must not be downgraded to web limits.
        let any = world::ResolvedBudgets::default();
        assert_eq!(any.target, world::BudgetTarget::Any);
        let any_limits = build_limits(&any);
        assert_eq!(any_limits["detailPages"], json!(art::refinement::NATIVE_DETAIL_PAGES));
        assert_eq!(any_limits["placedNodes"], json!(art::refinement::NATIVE_MAX_PLACED_NODES));
        assert_eq!(any_limits["morphDeltas"], json!(art::visual::NATIVE_MAX_MORPH_DELTAS));
        assert_eq!(any_limits["parts"], json!(art::visual::NATIVE_MAX_PARTS));
    }
}
