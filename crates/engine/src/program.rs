//! Psychoscript authoring profile. The only host operation is a bounded call into the registry.
use crate::{store::{Db,Session,transaction,request},registry,error::{message,fault,Args}};
use anyhow::{Result,ensure,Context};
use serde_json::{json,Value};
use psychoscript::{Runtime,HostValue,HostFunction,Data,ProgramOptions,DisabledClock,DisabledRandom,Limits};
use rusqlite::{OptionalExtension,params};
use std::{sync::{Arc,atomic::{AtomicUsize,Ordering}},time::Instant};

pub fn normalize(v:&mut Value){
    match v{
        Value::Array(xs)=>for x in xs{normalize(x)},
        Value::Object(obj)=>for x in obj.values_mut(){normalize(x)},
        Value::Number(n) if n.is_f64()=>{
            if let Some(d)=n.as_f64(){if d.fract()==0.0&&d.abs()<=9_007_199_254_740_991.{*v=json!(d as i64);}}
        }
        _=>{}
    }
}
pub type Host=Arc<dyn Fn(&str,Value)->Result<Value>+Sync+Send>;
const PRELUDE:&str=r#"async function call(name, args = {}) {
    const response = engineCall(name, args)
    if (!response.ok) throw new Error(name + " " + response.code + " " + response.message + " " + JSON.stringify(response).slice(0,1024))
    return response.data
}
"#;

#[path="author_budget.rs"] mod author_budget;
pub use author_budget::{background,profiles};
pub(crate) use author_budget::budget;
pub fn execute(db:&Db,s:&Session,a:&Value,invoke:Host)->Result<Value>{run(db,s,a,invoke,None)}
fn run(db:&Db,s:&Session,a:&Value,invoke:Host,pinned:Option<(&str,&str,&str)>)->Result<Value>{
    let limits=budget(a,pinned.is_some())?;
    let profile=if pinned.is_some(){"background"}else{"interactive"};
    let preview_paths=Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let previews=preview_paths.clone();
    let video_paths=Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let videos=video_paths.clone();
    let audio_paths=Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let audios=audio_paths.clone();
    let thumbnails=Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let thumbs=thumbnails.clone();
    let task=request(a)?.to_string();let actor=s.actor.clone();let root=db.root.clone();
    let hash=crate::store::request_hash(a);
    let source=a.text("source")?;
    ensure!(source.len()<=128*1024,"script exceeds 128 KiB");
    let tx=transaction(&db.sql)?;
    crate::store::check_active(&tx,s)?;
    let init=json!({"session":s.id,"task":task,"revision":pinned.map(|p|p.0.to_owned()).unwrap_or(crate::store::head(&tx,&s.branch)?),"profile":profile,"branch":s.branch,"input":a["input"]});
    tx.execute("insert or ignore into programs(actor,task,input,context) values(?,?,?,?)",params![actor,task,hash,init.to_string()])?;
    let (first,ctx,old):(String,String,Option<String>)=tx.query_row("select input,context,result from programs where actor=? and task=?",params![actor,task],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if first!=hash&&first!=world::fingerprint(a){return fault("request_key_mismatch","This script key is already bound to different input",json!({}))}
    if let Some(out)=old{return Ok(serde_json::from_str(&out)?)}
    tx.commit()?;
    let context:Value=serde_json::from_str(&ctx)?;
    let ctr=Arc::new(AtomicUsize::new(0));
    let bytes=Arc::new(AtomicUsize::new(0));
    let bytes_read=bytes.clone();
    let init_time=Instant::now();
    let (session,scope,task_id,invocations)=(s.id.clone(),actor.clone(),task.clone(),ctr.clone());
    let host=HostFunction::new(move|args,_|{
        let op=args.first().and_then(HostValue::as_str).unwrap_or("");
        let result=(||->Result<Value>{
            ensure!(args.len()==2,"expected call(name, args)");
            let check=op=="script.checkpoint"&&profile=="background";
            let command=if check{None}else{Some(registry::get(op)?)};
            ensure!(registry::script_allowed(op),"operation unavailable in authoring code");
            let n=invocations.fetch_add(1,Ordering::Relaxed);
            ensure!(n<128&&init_time.elapsed().as_millis()<u128::from(limits.timeout_ms.unwrap()),"host work budget exhausted");
            let mut arg=args[1].to_json().context("expected JSON arguments")?;
            normalize(&mut arg);
            ensure!(arg.is_object()&&arg.get("session").is_none(),"the host binds the session");
            if command.is_some_and(|cmd|cmd.session()){arg["session"]=json!(session)}
            ensure!(arg.to_string().len()<1024*1024,"host call input exceeds 1 MiB");
            let input=world::fingerprint(&(op,crate::store::canonical_request(&arg)));let journal=Db::open(&root,&scope)?;
            let prior:Option<(String,String)>=journal.sql.query_row("select input,result from program_calls where actor=? and task=? and ordinal=?",params![scope,task_id,n],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            let reply=if let Some((before,data))=prior{
                ensure!(before==input||before==world::fingerprint(&(op,&arg)),"different call during program retry at index {n}");
                data
            }else{
                let data=serde_json::to_string(&invoke(op,arg)?)?;
                ensure!(data.len()<=1024*1024,"host result exceeds 1 MiB, request a smaller page");
                journal.sql.execute("insert or ignore into program_calls values(?,?,?,?,?)",params![scope,task_id,n,input,data])?;
                let (saved,reply):(String,String)=journal.sql.query_row("select input,result from program_calls where actor=? and task=? and ordinal=?",params![scope,task_id,n],|r|Ok((r.get(0)?,r.get(1)?)))?;
                ensure!(saved==input,"concurrent script retries diverged");
                reply
            };
            ensure!(bytes.fetch_add(reply.len(),Ordering::Relaxed)+reply.len()<=8*1024*1024,"host results exceed budget, request a smaller page");
            let result:Value=serde_json::from_str(&reply)?;
            if matches!(op,"render.capture"|"render.sweep"|"runtime.capture"|"film.direct"|"film.preview"|"film.encode"|"job.wait"){
                let media=if op=="job.wait"{&result["result"]}else{&result};
                thumbs.lock().unwrap().extend(media["thumbnails"].as_array().into_iter().flatten().cloned());
                previews.lock().unwrap().extend(media["previews"].as_array().into_iter().flatten().cloned());
                if let Some(v)=media.get("videoPath").filter(|v|v.is_string()){
                    videos.lock().unwrap().push(v.clone());
                }
                if let Some(a)=media.get("audioPath").filter(|v|v.is_string()){
                    audios.lock().unwrap().push(a.clone());
                }
            }
            Ok(result)
        })();
        let out=match result{Ok(data)=>json!({"ok":true,"data":data}),Err(e)=>message(op,&e)};
        HostValue::from_json(&out)
    });
    let vm=Runtime::make().clock(DisabledClock::new("Use the revision or tick")).random(DisabledRandom::new("Supply a seed in ctx.input"))
        .globals(move|_|[("engineCall",host.clone())])
        .limits(limits);
    let options=ProgramOptions::new().bindings([("ctx",Data::from_json(&context))]).run_id(task.clone());
    let prelude=format!("{PRELUDE}{}",include_str!("preview.psy"));
    let code=format!("{prelude}{source}");
    let outcome=if let Some((_,job,lease))=pinned{
        author_budget::drive(db,job,lease,vm.program(code.as_str(),&options))?
    }else{vm.execute_with(code.as_str(),&options)};
    let calls=ctr.load(Ordering::Relaxed);
    let usage=json!({"profile":profile,"elapsedMs":init_time.elapsed().as_millis() as u64,
        "maxSteps":limits.max_steps,"heapMiB":limits.max_heap_bytes.unwrap()/1048576,"timeoutMs":limits.timeout_ms,
        "calls":calls,"hostResultBytes":bytes_read.load(Ordering::Relaxed)});
    let mut value=match outcome.json(){
        Ok(v)=>v,Err(e)=>return fault("script_error",&e.message_lossy(),json!({"kind":format!("{:?}",e.kind),"location":format!("{:?}",e.location),
            "usage":usage,"fix":match format!("{:?}",e.kind).as_str(){
                "StepExceeded"|"MemoryLimitExceeded"|"SliceExceeded"|"TimeoutExceeded"|"ObjectLimitExceeded"=>"Use script.submit with explicit maxSteps, heapMiB and timeoutMs or checkpoint smaller batches. Check for infinite loops.",
                _=>"Inspect the reported line after subtracting hostLines. Check the operation with describe."},
            "hostLines":prelude.lines().count(),"calls":calls,"context":{"task":task,"revision":context["revision"],"session":s.id},"logs":outcome.log_lines()}))
    };
    normalize(&mut value);
    let out=json!({"result":value,"usage":usage,"thumbnails":*thumbnails.lock().unwrap(),"previews":*preview_paths.lock().unwrap(),"videos":*video_paths.lock().unwrap(),"audios":*audio_paths.lock().unwrap(),"calls":calls,"revision":context["revision"],"task":task,"logs":outcome.log_lines(),"truncated":outcome.truncated});
    db.sql.execute("update programs set result=? where actor=? and task=? and result is null",params![out.to_string(),actor,task])?;
    let saved:String=db.sql.query_row("select result from programs where actor=? and task=?",params![actor,task],|r|r.get(0))?;
    Ok(serde_json::from_str(&saved)?)
}
