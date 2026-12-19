//! Restartable checkpoints and passive subscriptions scoped to a host session.
use super::*;
use std::time::{Duration,Instant};
fn schema(db:&Db)->Result<()>{
  db.sql.execute_batch("CREATE TABLE IF NOT EXISTS run_points(
    id TEXT PRIMARY KEY, session TEXT NOT NULL, parent TEXT NOT NULL, revision TEXT NOT NULL, name TEXT NOT NULL,
    tick INTEGER NOT NULL, digest TEXT NOT NULL, created INTEGER NOT NULL, data BLOB NOT NULL);
  CREATE TABLE IF NOT EXISTS run_watches(
    id TEXT PRIMARY KEY, session TEXT NOT NULL, parent TEXT NOT NULL, stream INTEGER NOT NULL, condition TEXT NOT NULL,
    after_seq INTEGER NOT NULL, from_tick INTEGER NOT NULL, cancelled INTEGER NOT NULL);")?;
  Ok(())
}
pub(super) fn load(db:&Db,s:&Session,id:&str)->Result<Live>{
  schema(db)?;
  let (rev,blob):(String,Vec<u8>)=db.sql.query_row("select revision,data from run_points where id=? and session=?",
    params![id,s.id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.context("unknown or forgotten snapshot")?;
  from_saved(&stored(db),rev,serde_json::from_slice(&blob)?,false)
}
pub(super) fn dispatch(db:&Db,s:&Session,op:&str,a:&Value)->Result<Value>{
  schema(db)?;
  match op{
    "run.snapshots"=>{
      let mut q=db.sql.prepare("select id,parent,revision,name,tick,digest,created,length(data) from run_points where session=? order by created,id")?;
      let rows=q.query_map([&s.id],|row|Ok(json!({"snapshot":row.get::<_,String>(0)?,"run":row.get::<_,String>(1)?,
        "revision":row.get::<_,String>(2)?,"name":row.get::<_,String>(3)?,"tick":row.get::<_,u32>(4)?,
        "digest":row.get::<_,String>(5)?,"created":row.get::<_,i64>(6)?,"bytes":row.get::<_,i64>(7)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
      return page(rows,&s.id,a)
    }
    "run.wait"=>return wait(db,s,a),
    "run.forget"|"run.cancel"=>return store::once(&db.sql,&s.actor,op,a,|sql|{
      store::check_active(sql,s)?;
      let (id,ok)=if op=="run.cancel"{
        let id=a.text("subscription")?;
        (id,sql.execute("update run_watches set cancelled=1 where session=? and id=?",params![s.id,id])?)
      }else{
        let id=a.text("snapshot")?;
        (id,sql.execute("delete from run_points where session=? and id=?",params![s.id,id])?)
      };
      ensure!(ok==1,"unknown session handle");
      store::event(sql,op,&s.actor,&json!({"id":id}))?;
      Ok(json!({"id":id,"status":if op=="run.cancel"{"cancelled"}else{"forgotten"}}))
    }),
    _=>{}
  }
  let key=store::request(a)?;
  if let Some(result)=store::receipt(&db.sql,&s.actor,op,key,a)?{return Ok(result)}
  let id=a.text("run")?;
  let live=resume(db,s,id)?;
  let r=&live.run;
  let digest=r.state.digest();
  let tick=r.state.tick;
  store::once(&db.sql,&s.actor,op,a,|sql|{
    store::check_active(sql,s)?;
    let (_,old)=saved(db,s,id)?;
    if live.version!=old.version||a.int("expectedTick",tick)?!=tick{return fault("tick_conflict","Read the current tick",json!({"tick":old.recording.ticks}))}
    let mut v=json!({"run":id,"tick":tick,"digest":digest,"build":live.build,"revision":live.revision,"experiment":live.origin.is_some(),"stream":live.stream,"sequence":r.events.len()});
    if op=="run.snapshot"{
      let handle=store::token(sql,"snap")?;
      let name=a.opt("name").unwrap_or("");
      ensure!(name.len()<=96,"snapshot name too long");
      let count:u32=sql.query_row("select count(*) from run_points where session=?",[&s.id],|r|r.get(0))?;
      ensure!(count<48,"forget an old snapshot before creating another");
      let data=serde_json::to_vec(&old)?;
      sql.execute("insert into run_points values(?,?,?,?,?,?,?,?,?)",params![handle,s.id,id,live.revision,name,tick,digest,store::now(),data])?;
      v["snapshot"]=json!(handle);
    }else{
      let filter=observe::Filter::parse(&a["filter"])?;
      let handle=store::token(sql,"watch")?;
      let count:u32=sql.query_row("select count(*) from run_watches where session=? and cancelled=0",[&s.id],|r|r.get(0))?;
      ensure!(count<64,"cancel an older subscription first");
      let after=a.int("after",r.events.len() as u32)?;
      let from=a.int("fromTick",tick)?;
      ensure!(a["filter"].to_string().len()<=4096,"subscription filter too large");
      ensure!(if filter.condition(){a.get("after").is_none()&&from<=tick}else{a.get("fromTick").is_none()&&after<=r.events.len()as u32},
        "supply a past fromTick for conditions or a prior event sequence after for events");
      sql.execute("insert into run_watches values(?,?,?,?,?,?,?,0)",params![handle,s.id,id,live.stream,a["filter"].to_string(),after,from])?;
      v["subscription"]=json!(handle);v["after"]=json!(after);v["fromTick"]=json!(from);
    }
    store::event(sql,op,&s.actor,&v)?;
    Ok(v)
  })
}
fn wait(db:&Db,s:&Session,a:&Value)->Result<Value>{
    let handle=a.text("subscription")?;
    let ms=a.int("timeoutMs",0)?;
    ensure!(ms<=15000,"passive observation deadline is 0..15000 ms");
    let (id,stream,spec,start_seq,start_tick):(String,u32,String,u32,u32)=db.sql.query_row(
        "select parent,stream,condition,after_seq,from_tick from run_watches where id=? and session=?",params![handle,s.id],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?.context("unknown subscription")?;
    let filter=observe::Filter::parse(&serde_json::from_str(&spec)?)?;
    let mut after=a.int("after",start_seq)? as usize;
    let mut from=a.int("fromTick",start_tick)?;
    ensure!(after>=start_seq as usize&&from>=start_tick,"cursor precedes this subscription");
    let start=Instant::now();
    let deadline=Duration::from_millis(ms.into());
    let mut result=json!({"run":id,"subscription":handle,"stream":stream,"passive":true,"clock":"observation","timeoutMs":ms});
    let mut prior=None;
    loop{
        let (cancelled,stopped):(bool,bool)=db.sql.query_row(
            "select w.cancelled,r.stopped is not null from run_watches w join runs r on w.parent=r.id where w.id=? and w.session=?",
            params![handle,s.id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if cancelled||stopped{result["status"]=json!(if cancelled{"cancelled"}else{"run_ended"});break}
        let ver:i64=db.sql.query_row("PRAGMA data_version",[],|r|r.get(0))?;
        if prior!=Some(ver){
            prior=Some(ver);
            let live=match resume(db,s,&id){
                Ok(r)=>r,
                Err(e)=>{
                    let ended:bool=db.sql.query_row("select stopped is not null from runs where id=? and session=?",params![id,s.id],|r|r.get(0))?;
                    if ended{result["status"]=json!("run_ended");break}
                    return Err(e)
                }
            };
            let mut r=live.run;
            let end=r.state.tick;
            let finished=r.state.result.is_some();
            let count=r.events.len();
            result["build"]=json!(live.build);result["revision"]=json!(live.revision);result["tick"]=json!(end);
            result["digest"]=json!(r.state.digest());result["version"]=json!(live.version);
            if stream!=live.stream||after>count||from>end.saturating_add(1){
                result["status"]=json!("stream_gap");result["currentStream"]=json!(live.stream);break
            }
            if filter.condition(){
                if from<=end{
                    r.seek(from).map_err(anyhow::Error::msg)?;
                    while from<=end{
                       let sample=filter.check(&r,0)?;
                       from+=1;
                       if let Some(sample)=sample{result["match"]=sample;break}
                       if from<=end{r.step().map_err(anyhow::Error::msg)?;}
                    }
                }
            }else if let Some(event)=filter.check(&r,after)?{
                after=event["sequence"].as_u64().unwrap() as usize;
                result["match"]=event;
            }else{after=count;}
            if result.get("match").is_some(){result["status"]=json!("matched");break}
            if finished{result["status"]=json!("run_ended");break}
        }
        if start.elapsed()>=deadline{result["status"]=json!("timed_out");break}
        std::thread::sleep(Duration::from_millis(20).min(deadline.saturating_sub(start.elapsed())));
    }
    result["observedMs"]=json!(start.elapsed().as_secs_f64()*1000.);
    result["after"]=json!(after);result["fromTick"]=json!(from);
    Ok(result)
}
