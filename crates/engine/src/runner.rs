//! Durable headless runs. Store a verified input ledger, never executable process state.
use crate::{checkpoint::{self,Mark},store::{self,Db,Session},project,error::{Args,page,fault}};
use anyhow::{Result,ensure,Context};
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
use rusqlite::{params,OptionalExtension};
use std::path::PathBuf;
use world::{Event,Receipt,Run,Recording,Project,Command,PLAYER_NONE,Pos};
mod observe;
mod journal;
mod profile;
mod qa_check;
mod qa_playtest;
mod sweep;
mod triage;
pub mod warm;
mod workers;
pub(crate) use workers::STACK;
pub(crate) fn sweep_job(db:&Db,s:&Session,args:&Value,progress:&mut dyn FnMut(usize,usize)->Result<()>)->Result<sweep::Output>{
    if args["base"]["kind"]==qa_playtest::OP{
        qa_playtest::background(db,s,args,progress)
    }else{
        sweep::background(db,s,args,progress)
    }
}
pub fn qa_check(db:&Db,s:&Session,a:&Value)->Result<Value>{qa_check::run(db,s,a)}
pub fn qa_playtest(db:&Db,s:&Session,a:&Value)->Result<Value>{qa_playtest::dispatch(db,s,a)}
pub fn profile_triage(db:&Db,s:&Session,a:&Value)->Result<Value>{triage::dispatch(db,s,a)}
#[cfg(test)]
mod sweep_tests;
#[cfg(test)]
mod qa_tests;
#[cfg(test)]
mod cutscene_tests;
#[cfg(test)]
mod triage_tests;
#[derive(Serialize,Deserialize)]
struct Saved{
    #[serde(default)] origin:Option<String>,
    #[serde(default)] build:Option<String>,
    #[serde(default)] base_build:Option<String>,
    #[serde(default)] stream:u32,
    #[serde(default)] edits:Vec<world::Intervention>,
    recording:Recording,
    horizon:u32,
    version:u32,
    patches:Vec<Value>,
    paused:Option<String>
}
impl Saved{
    // Ledgers of runs without module changes may predate the stored base build.
    fn base(&self)->Option<String>{
        self.base_build.clone().or_else(||self.build.clone().filter(|_|self.recording.epochs.is_empty()))
    }
    fn live(self,revision:String,run:Run)->Live{
        Live{base_build:self.base(),origin:self.origin,build:self.build,stream:self.stream,revision,run,version:self.version,patches:self.patches}
    }
}
/// Where a fork at tick `t` stands: the revision and build whose program is
/// active there, and the patches up to it. Shared by run.fork and batch forks.
fn fork_point(epochs:&[world::Epoch],revision:&str,build:&Option<String>,patches:&[Value],t:u32)->(String,Option<String>,Vec<Value>){
    let (revision,build)=match epochs.iter().find(|e|e.tick>t){
        Some(e)=>(e.from.clone(),None),None=>(revision.to_string(),build.clone())
    };
    (revision,build,patches.iter().filter(|x|x["tick"].as_u64().unwrap_or_default()<=t as u64).cloned().collect())
}
/// Below this the replay of a light game takes no longer than reading the file. A heavy one
/// needs up to 50 ms for each tick.
const KEEP_FROM:u32=30;
/// Bytes of kept runs in a project.
const KEEP_BYTES:u64=128<<20;
/// Ticks between two looks whether the caller still waits.
pub(crate) const LOOK:u32=60;
type Ended=Mark<(Vec<Event>,Vec<Receipt>)>;
/// Where the end of `r` is kept. The name covers the inputs, the seed, the game and the program.
fn kept(db:&Db,r:&Recording)->Option<PathBuf>{
    if r.ticks<KEEP_FROM||!r.epochs.is_empty(){return None}
    let name=format!("{}-{}",r.integrity,checkpoint::program()?);
    Some(project::local(&db.root,".engine/runs").ok()?.join(name))
}
struct Live{origin:Option<String>,build:Option<String>,base_build:Option<String>,stream:u32,revision:String,run:Run,version:u32,patches:Vec<Value>}
impl Live{
    fn saved(&self)->Saved{
        Saved{origin:self.origin.clone(),build:self.build.clone(),base_build:self.base_build.clone(),stream:self.stream,edits:self.run.interventions().to_vec(),recording:self.run.recording(),horizon:self.run.horizon,version:self.version,patches:self.patches.clone(),paused:self.run.paused_error.clone()}
    }
    /// Keep the end of this run, so that the next call goes on from there. A full disk only
    /// costs that call some time.
    fn keep(&self,db:&Db,r:&Recording){
        if !self.run.interventions().is_empty()||self.run.horizon!=r.ticks{return}
        let Some(path)=kept(db,r)else{return};
        if !path.exists()&&checkpoint::State::of(&self.run)
            .and_then(|state|Mark{ledger:(&self.run.events,&self.run.receipts),state}.write(&path)).is_err(){return}
        if let (Some(folder),Some(name))=(path.parent(),path.file_name().and_then(|n|n.to_str())){
            checkpoint::trim(folder,&[name.to_owned()],KEEP_BYTES);
        }
    }
    fn info(&self,id:&str)->Value{
        let mut v=self.run.inspect();v["build"]=json!(self.build);v["baseBuild"]=json!(self.base_build);v["stream"]=json!(self.stream);
        v["experiment"]=json!(self.origin.is_some());v["origin"]=json!(self.origin);v["interventions"]=json!(self.run.interventions().len());v["run"]=json!(id);v["revision"]=json!(self.revision);v["version"]=json!(self.version);v["patches"]=json!(self.patches);
        v["pending"]=json!(self.run.inputs.range(self.run.state.tick+1..).map(|(_,v)|v.len()).sum::<usize>());
        v
    }
    /// The bookkeeping of run.fork, shared with batch forks.
    fn branch(&self,parent:&str,t:u32,experiment:bool)->Result<Live>{
        let run=self.run.branch(t).map_err(anyhow::Error::msg)?;
        let (revision,build,patches)=fork_point(&self.run.epochs(),&self.revision,&self.build,&self.patches,t);
        Ok(Live{origin:if experiment{Some(parent.to_string())}else{self.origin.clone()},build,base_build:self.base_build.clone(),stream:0,revision,run,version:0,patches})
    }
}
pub fn resolve(db:&Db,s:&Session,a:&Value)->Result<String>{
    if let Some(build)=a.opt("build"){
        let rev=db.sql.query_row("select revision from builds where id=? and (? is null or revision=?) order by created desc limit 1",params![build,a.opt("revision"),a.opt("revision")],|r|r.get(0)).optional()?.context("unknown build or revision mismatch")?;
        Ok(rev)
    }else{Ok(a.opt("revision").unwrap_or(&s.head).to_string())}
}
fn ledger(db:&Db,s:&Session,id:&str)->Result<(String,Vec<u8>)>{
    let row:Option<(String,Vec<u8>)>=db.sql.query_row("select revision,data from runs where id=? and session=? and stopped is null",params![id,s.id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    row.context("run is unknown, stopped or belongs to a different session")
}
fn saved(db:&Db,s:&Session,id:&str)->Result<(String,Saved)>{
    let (rev,bytes)=ledger(db,s,id)?;
    Ok((rev,serde_json::from_slice(&bytes)?))
}
fn timestamp()->f64{
    static START:std::sync::OnceLock<std::time::Instant>=std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()*1000.
}
/// The program of a revision or sealed build. A revision is checked first, and
/// the run that did so comes along for `project::begin`.
fn source(db:&Db,revision:&str,build:Option<&str>)->Result<(Project,Vec<u8>,Option<Run>)>{
    if let Some(id)=build{
        let (p,code,_)=crate::jobs::simulation(db,id)?;
        Ok((p,code,None))
    }else{
        let p=store::read(&db.sql,revision)?;
        let (code,run)=project::check(&p)?;
        Ok((p,code,Some(run)))
    }
}
/// Starts the program of a revision or sealed build at tick 0. The journal
/// serves the calling thread. Sweep workers read a table captured from it.
type Loader<'a>=dyn Fn(&str,Option<&str>,u32,u8)->Result<Run>+'a;
fn stored(db:&Db)->impl Fn(&str,Option<&str>,u32,u8)->Result<Run>+'_{
    move|rev,build,seed,seat|begin(db,rev,build,Some(seed),seat)
}
/// Without a seed, the project's own.
fn begin(db:&Db,rev:&str,build:Option<&str>,seed:Option<u32>,seat:u8)->Result<Run>{
    if let Some(run)=warm::start(db,rev,build,seed,seat)?{return Ok(run)}
    let (p,code,run)=source(db,rev,build)?;
    project::begin(&p,&code,run,seed.unwrap_or(p.game.seed),seat)
}
/// Sees each committed tick of a verifying replay, from 0 to the recorded tick.
type Observer<'a>=dyn FnMut(&Run)->std::result::Result<(),String>+'a;
/// Play a recording on a run at tick 0. The identity of a run covers its compiled scripts, which each
/// version of the engine compiles in its own form. So a recording with another identity counts as
/// well, if its inputs lead to the same state here.
pub(crate) fn follow(run:&mut Run,r:&Recording,see:&mut Observer)->Result<()>{
    if !r.epochs.is_empty()||r.simulation==run.simulation{return run.restore_observed(r,see).map_err(anyhow::Error::msg)}
    let other=|e:String|if e.starts_with(world::OTHER_VERSION)||e=="incompatible_recording"{
        anyhow::anyhow!("incompatible_recording: this was played with other scripts, another world or another version of the engine, and its inputs do not lead to the same state here. Start a new run, or record it again")
    }else{anyhow::Error::msg(e)};
    let mut replay=run.replay(r,&[],"").map_err(other)?;
    see(replay.run()).map_err(anyhow::Error::msg)?;
    loop{
        let [tick,_]=replay.progress();
        let done=replay.advance(||true).map_err(other)?;
        if replay.progress()[0]>tick{see(replay.run()).map_err(anyhow::Error::msg)?;}
        if done{break}
    }
    *run=replay.finish().map_err(other)?;
    Ok(())
}
/// A recording for a player, which takes only those of the build or preview stage in `dir`. Gives
/// another one with the same inputs and the same end, if this one was made by another version of
/// the engine.
pub(crate) fn fitting(db:&Db,revision:&str,dir:&std::path::Path,r:&Recording)->Result<Option<Recording>>{
    if !r.epochs.is_empty(){return Ok(None)}
    let name=dir.file_name().unwrap_or_default().to_string_lossy();
    let code=std::fs::read(dir.join("orders.psbc")).or_else(|_|std::fs::read(dir.join(format!("app-{name}/orders.psbc"))))?;
    let p=store::read(&db.sql,revision)?;
    // An older build in a browser has its own player and its own recordings.
    if world::from_other_engine(&code)||r.simulation==Run::identity(&p,&code){return Ok(None)}
    let mut run=project::run(&p,&code,r.seed,r.seat)?;
    follow(&mut run,r,&mut |_|Ok(()))?;
    Ok(Some(run.recording()))
}
// A live reload can move the active revision off the build without changing
// the program needed to reproduce every tick preceding that code epoch.
fn restore(programs:&Loader,revision:&str,pin:Option<&str>,base:Option<&str>,r:&Recording,profile:bool,edits:Vec<world::Intervention>,ended:Option<Ended>,see:&mut Observer)->Result<Run>{
    let load=|rev:&str,build:Option<&str>|->Result<Run>{programs(rev,build,r.seed,r.seat)};
    let mut run=load(r.epochs.first().map_or(revision,|e|&e.from),base.or(pin.filter(|_|r.epochs.is_empty())))?;
    // Anything in it that doesn't fit the recording costs only the replay.
    if let Some(Mark{ledger:(events,receipts),state})=ended
        &&state.saved().is_ok_and(|state|run.restore_from(r,&state,events,receipts).is_ok()){return Ok(run)}
    if let Some(last)=r.epochs.last(){
        let active=load(revision,pin)?;
        ensure!(last.target==active.simulation,"recording targets a different revision, or another version of the engine made it. Its scripts changed while it played, so it can't go on here. Start a new run");
        for e in &r.epochs[..r.epochs.len()-1]{
            run.trust_epoch(e.clone(),&load(&e.to,None)?).map_err(anyhow::Error::msg)?;
        }
        run.trust_epoch(last.clone(),&active).map_err(anyhow::Error::msg)?;
    }
    run.trust_edits(edits).map_err(anyhow::Error::msg)?;
    if profile{run.capture_profiles(timestamp)}
    follow(&mut run,r,see)?;
    Ok(run)
}
fn resume(db:&Db,s:&Session,id:&str)->Result<Live>{recover(db,s,id,false)}
/// For pictures and sound. A kept state has no particles and no debug drawing.
fn replay(db:&Db,s:&Session,id:&str)->Result<Live>{
    let (rev,old)=saved(db,s,id)?;
    from_saved(&stored(db),None,rev,old,false)
}
pub fn read_only_take(db:&Db,s:&Session,id:&str)->Result<(String,Run)>{
    let live=replay(db,s,id)?;
    Ok((live.revision,live.run))
}
pub fn read_only_live(db:&Db,s:&Session,id:&str)->Result<(String,Option<String>,Run)>{
    let live=replay(db,s,id)?;
    Ok((live.revision,live.build,live.run))
}
fn recover(db:&Db,s:&Session,id:&str,profile:bool)->Result<Live>{
    let (rev,data)=ledger(db,s,id)?;
    let old:Saved=serde_json::from_slice(&data)?;
    if profile{return from_saved(&stored(db),None,rev,old,true)}
    if let Some(run)=warm::find(db,id,&rev,&data,&old){return Ok(old.live(rev,run))}
    let since=std::time::Instant::now();
    let live=from_saved(&stored(db),Some(db),rev,old,false)?;
    warm::waited(since);
    warm::hold(db,id,&live,&data,false);
    Ok(live)
}
/// With `keep`, go on from the end that the project keeps of this run, or replay and keep it.
fn from_saved(programs:&Loader,keep:Option<&Db>,rev:String,old:Saved,profile:bool)->Result<Live>{
    let base_build=old.base();
    let r=&old.recording;
    let keep=keep.filter(|_|old.edits.is_empty()&&old.horizon==r.ticks);
    let ended=keep.and_then(|db|kept(db,r)).and_then(|path|Ended::read(&path));
    let fresh=ended.is_none();
    let mut run=restore(programs,&rev,old.build.as_deref(),old.base_build.as_deref(),r,profile,old.edits,ended,&mut |_|Ok(()))?;
    // Profile the committed prefix exactly once. Replaying a saved future and
    // then seeking back would double-count invocations and attribute future marks.
    if !profile&&old.horizon>run.state.tick{
        run.advance(old.horizon-run.state.tick).map_err(anyhow::Error::msg)?;
        run.seek(r.ticks).map_err(anyhow::Error::msg)?;
    }
    run.paused_error=old.paused;
    let live=Live{base_build,origin:old.origin,build:old.build,stream:old.stream,revision:rev,run,version:old.version,patches:old.patches};
    // What is kept only fits a recording of this version.
    if let Some(db)=keep.filter(|_|fresh&&live.run.simulation==old.recording.simulation){live.keep(db,&old.recording);}
    Ok(live)
}
fn start(db:&Db,s:&Session,a:&Value)->Result<Live>{
    let since=std::time::Instant::now();
    let rev=resolve(db,s,a)?;
    let build=a.opt("build");
    let recording=a.get("recording").map(|v|serde_json::from_value::<Recording>(v.clone())).transpose()?;
    let has_epochs=recording.as_ref().is_some_and(|r|!r.epochs.is_empty());
    let base=if has_epochs{a.opt("baseBuild")}else{
        ensure!(a.opt("baseBuild").is_none_or(|id|Some(id)==build),"baseBuild requires a recording with module changes");
        build
    };
    let run=if let Some(r)=recording{
        restore(&stored(db),&rev,build,base,&r,false,vec![],None,&mut |_|Ok(()))?
    }else{
        let seed=a.get("seed").map(|_|a.int("seed",0)).transpose()?;
        begin(db,&rev,build,seed,a.int("seat",PLAYER_NONE as u32)?.try_into()?)?
    };
    let patches=run.epochs().iter().map(|e|json!(e)).collect();
    warm::waited(since);
    Ok(Live{origin:None,build:build.map(str::to_owned),base_build:base.map(str::to_owned),stream:0,revision:rev,run,version:0,patches})
}
pub fn mutate(db:&Db,s:&Session,op:&str,a:&Value)->Result<Value>{
    let key=store::request(a)?;
    if let Some(value)=store::receipt(&db.sql,&s.actor,op,key,a)?{return Ok(value)}
    let create=op=="run.start"||op=="run.fork";
    let parent=if op=="run.start"{None}else{Some(a.text("run")?)};
    let mut live=match parent{Some(k)=>resume(db,s,k)?,None=>start(db,s,a)?};
    let patched=op=="run.reload"||!live.run.epochs().is_empty();
    let mut stays=true;
    let mut extra=json!({});let mut scheduled=None;let first=live.run.receipts.len();let expected=live.version;
    if parent.is_some()&&a.int("expectedTick",u32::MAX)?!=live.run.state.tick{
        return fault("tick_conflict","Read the current run tick before sending another input",json!({"tick":live.run.state.tick,"digest":live.run.state.digest()}))
    }
    match op{
        "run.start"|"run.stop"=>{},
        "run.input"=>{
            ensure!(live.run.paused_error.is_none(),"run paused after script error, seek first");
            let cmd:Command=serde_json::from_value(a["command"].clone())?;
            let prior=live.run.revision_at(&live.revision).to_string();
            let count=live.run.epochs().len();
            scheduled=Some(live.run.issue(cmd).map_err(anyhow::Error::msg)?);
            if live.run.epochs().len()<count{
                live.revision=prior;
                live.build=None;
                live.patches.retain(|e|e["tick"].as_u64().is_some_and(|k|k<=live.run.state.tick as u64));
            }
        },
        "run.step"=>{
            let n=a.int("ticks",1)?;
            ensure!((1..=world::MAX_PLAY_TICKS).contains(&n),"steps outside 1..{}", world::MAX_PLAY_TICKS);
            let end=live.run.state.tick.saturating_add(n);
            loop{
                let tick=live.run.state.tick;
                if let Err(e)=live.run.advance((end-tick).min(LOOK)){ensure!(live.run.paused_error.is_some(),"{e}")}
                if live.run.state.tick==tick||live.run.state.tick==end||live.run.paused_error.is_some(){break}
                crate::transport::caller_waits()?;
            }
        }
        "run.seek"=>{
            let old=live.run.state.tick;
            live.run.seek(a.int("tick",0)?).map_err(anyhow::Error::msg)?;
            if live.run.state.tick<old{live.stream+=1;}
        },
        "run.restore"=>{
            let mut snapshot=journal::load(db,s,a.text("snapshot")?)?;
            snapshot.version=live.version;
            snapshot.stream=live.stream+1;
            if live.origin.is_some(){snapshot.origin=live.origin.clone();}
            live=snapshot;
            extra["restored"]=json!(a.text("snapshot")?);
        },
        "run.intervene"=>{
            if live.origin.is_none(){return fault("fork_required","Use run.fork with experiment true. This run is unchanged",json!({"tick":live.run.state.tick}))}
            let change=live.run.intervene(a["changes"].clone()).map_err(anyhow::Error::msg)?;
            extra["intervention"]=json!(change);
        },
        "run.until"=>{extra=observe::until(&mut live.run,a)?;},
        "run.fork"=>{
            live=live.branch(parent.unwrap(),a.int("tick",0)?,a.flag("experiment"))?;
        }
        "run.reload"=>{
            let rev=a.text("revision")?;
            let p=store::read(&db.sql,rev)?;
            let (code,run)=project::check(&p)?;
            let next=project::begin(&p,&code,Some(run),live.run.initial.seed,live.run.initial.player)?;
            if live.run.simulation!=next.simulation{
                let from=live.run.revision_at(&live.revision).to_string();
                match live.run.reload(&next,&from,rev){
                    Ok(epoch)=>{
                        live.patches.retain(|e|e["tick"].as_u64().is_some_and(|k|k<=live.run.state.tick as u64));
                        live.patches.push(json!(epoch))
                    },
                    Err(why)=>return fault(if why.starts_with("restart_required"){"restart_required"}else{"migration_rejected"},
                        &why,json!({"before":live.run.simulation,"after":next.simulation,"preserved":live.run.state.digest()}))
                }
            }else{
                live.patches.push(json!({"tick":live.run.state.tick,"from":live.revision,"to":rev}));
                // The run goes on in the world of the old revision, and the next call opens the new one.
                stays=false;
            }
            live.revision=rev.into();live.build=None;
        }
        _=>anyhow::bail!("unknown run operation")
    }
    live.run.state.invariant().map_err(anyhow::Error::msg)?;
    if !create{live.version+=1;}
    let now=live.saved();
    let data=serde_json::to_vec(&now)?;
    let result=store::once(&db.sql,&s.actor,op,a,|sql|{
        store::check_active(sql,s)?;
        crate::transport::caller_waits()?;
        if let Some(run)=parent{
            let (_,current)=saved(db,s,run)?;
            if current.version!=expected{return fault("run_conflict","Run changed while executing",json!({"tick":current.recording.ticks,"retry":"read_then_rebase"}))}
        }
        let id=if create{
            let id=store::token(sql,"run")?;
            sql.execute("insert into runs(id,session,revision,data) values(?,?,?,?)",params![id,s.id,live.revision,data])?;
            id
        }else{
            let id=parent.unwrap();
            sql.execute("update runs set revision=?,data=?,stopped=? where id=?",params![live.revision,data,(op=="run.stop").then(store::now),id])?;
            id.into()
        };
        let mut result=live.info(&id);
        result.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        if let Some(t)=scheduled{result["scheduled"]=json!(t);}
        if matches!(op,"run.step"|"run.until"){
            result["receipts"]=json!(live.run.receipts.iter().skip(first).take(24).collect::<Vec<_>>());
            if let Some((game,stage))=live.run.state.play.as_ref().zip(live.run.nav.stage.as_ref()){
                let notices=game.notices(stage);
                if !notices.is_empty(){result["notices"]=json!(notices);}
            }
            if let Some(err)=&live.run.paused_error{result["failure"]=json!({"message":err,"lastValidTick":live.run.state.tick,"retry":"run.seek"})}
        }
        if op=="run.stop"{result["stopped"]=json!(true)}
        if op=="run.fork"{result["parent"]=json!(parent)}
        let mut event=json!({"run":id,"revision":live.revision,"tick":live.run.state.tick,"stream":live.stream,"experiment":live.origin.is_some()});
        if op=="run.intervene"{event["intervention"]=result["intervention"].clone()}
        if op=="run.restore"{event["snapshot"]=a["snapshot"].clone()}
        store::event(sql,op,&s.actor,&event)?;
        Ok(result)
    })?;
    if op!="run.stop"{
        live.keep(db,&now.recording);
        if stays{warm::hold(db,result.text("run")?,&live,&data,patched);}
    }
    Ok(result)
}
fn compare(mut left:Run,mut right:Run)->Result<Value>{
    let end=left.state.tick.min(right.state.tick);
    let full=left.state.tick==right.state.tick;
    let labels=[left.state.tick,right.state.tick];
    left.seek(0).map_err(anyhow::Error::msg)?;right.seek(0).map_err(anyhow::Error::msg)?;
    for t in 0..=end{
        if left.state!=right.state{
            let first=world::first_diff(&json!(left.state),&json!(right.state),"");
            let events=|r:&Run|r.events.iter().rev().take_while(|e|e.tick==t).take(6).cloned().collect::<Vec<_>>();
            return Ok(json!({"equal":false,"tick":t,"first":first,"left":events(&left),"right":events(&right),"through":t.checked_sub(1)}))
        }
        if t<end{left.step().map_err(anyhow::Error::msg)?;right.step().map_err(anyhow::Error::msg)?}
    }
    let same_inputs=left.recording().inputs==right.recording().inputs;
    Ok(json!({"equal":full,"through":end,"ticks":labels,"sameInputs":same_inputs,"first":null,"sameSimulation":left.simulation==right.simulation}))
}
fn explain(run:&Run,a:&Value)->Result<Value>{
    let k=a.text("input")?;
    let cmd=run.inputs.values().flatten().find(|cmd|cmd.id==k).context("input was never received in this run")?;
    let mut facts=vec![json!({"source":"input","value":cmd})];
    let Some(r)=run.receipts.iter().find(|r|r.id==k)else{return Ok(json!({"facts":facts,"cause":"pending","tick":cmd.tick}))};
    let prior=run.branch(r.tick-1).map_err(anyhow::Error::msg)?;
    facts.push(json!({"source":"before","tick":r.tick-1,"seat":prior.state.player}));
    facts.push(json!({"source":"receipt","value":r}));
    let events:Vec<_>=run.events.iter().filter(|e|e.tick==r.tick).take(12).collect();
    Ok(json!({"facts":facts,"cause":r.reason,"events":events,"tick":r.tick,"predicate":crate::reference::rule(&r.reason)}))
}
pub fn inspect(db:&Db,s:&Session,op:&str,a:&Value)->Result<Value>{
    if op=="state.diff"{return compare(resume(db,s,a.text("left")?)?.run,resume(db,s,a.text("right")?)?.run)}
    if matches!(op,"run.wait"|"run.cancel"|"run.subscribe"|"run.snapshot"|"run.forget"|"run.snapshots"){return journal::dispatch(db,s,op,a)}
    if op=="run.sweep"{return sweep::dispatch(db,s,a)}
    if op=="run.measure"{return observe::measure(db,s,a.text("run")?,a)}
    let id=a.text("run")?;
    if op=="run.recording"{
        let (rev,r)=saved(db,s,id)?;
        if r.origin.is_some()||!r.edits.is_empty(){return fault("experimental_run","Interventions are excluded from player recordings. Use run.snapshot or run.interventions",json!({"run":id}))}
        return Ok(json!({"recording":r.recording,"patches":r.patches,"revision":rev,"build":r.build,"baseBuild":r.base_build}))
    }
    let live=recover(db,s,id,matches!(op,"play.bindings"|"run.profile"))?;let run=&live.run;
    if op=="run.interventions"{
        let mut v=page(run.interventions().iter().map(|e|json!(e)).collect(),&format!("{id}:{}",live.version),a)?;
        v["tick"]=json!(run.state.tick);v["experiment"]=json!(live.origin.is_some());return Ok(v)
    }
    if op=="run.profile"{return profile::inspect(live,a)}
    if op=="play.bindings"{
        let game=run.state.play.as_ref().context("requires a scripted game")?;
        let state=game.sdk.as_ref().context("declare game.play.sdk")?;
        let stage=run.nav.stage.as_ref().context("missing stage")?;
        let plan=stage.plan.as_ref().context("missing SDK plan")?;
        let mut rows=vec![];
        for (key,member) in &state.members{
            if a.opt("id").is_some_and(|id|id!=key){continue}
            for(k,b)in &member.bindings{
                if a.opt("binding").is_some_and(|id|id!=k){continue}
                let owner=format!("{key}/{k}");
                let def=&plan.config.behaviors[&b.module];
                let spec=&stage.actors[key].bindings[k];
                rows.push(json!({"owner":owner,"handle":member.handle,"module":b.module,"params":spec.params,"version":b.version,
                    "enabled":b.enabled,"active":b.active,"state":b.state,"read":def.read,"write":def.write,"hooks":def.hooks,
                    "controls":spec.controls,"plugins":def.plugins,"script":def.script,"budget":def.budget,"batch":def.batch,"interval":def.interval,
                    "trace":run.profiles().trace(&owner),"queries":state.results.get(&owner),
                    "timers":state.timers.values().filter(|t|t.owner==owner).collect::<Vec<_>>(),
                    "pending":state.queue.iter().filter(|t|t.target==owner).collect::<Vec<_>>()}));
            }
        }
        let token=format!("{id}:{}:{:?}:{:?}",live.version,a.opt("id"),a.opt("binding"));
        let mut out=page(rows,&token,a)?;
        out["tick"]=json!(run.state.tick);out["revision"]=json!(live.revision);
        out["world"]=json!({"version":state.version,"timers":state.timers.values().filter(|t|t.owner=="world").collect::<Vec<_>>(),
            "pending":state.queue.iter().filter(|m|m.target=="world").collect::<Vec<_>>()});
        return Ok(out)
    }
    if op=="run.inspect"{return Ok(live.info(id))}
    if matches!(op,"play.inspect"|"play.actors"|"play.why"|"physics.query"){
        let game=run.state.play.as_ref().context("requires a scripted game")?;
        let tick=run.state.tick;
        let stage=run.nav.stage.as_ref().context("missing stage")?;
        if op=="play.why"{return crate::audit::play_why(game,stage,tick,a)}
        if op=="physics.query"{
            let query:world::physics::PhysicsQuery=serde_json::from_value(a["query"].clone())?;
            return Ok(json!({"tick":tick,"hits":game.query_physics(stage,tick,&query).map_err(anyhow::Error::msg)?}))
        }
        if op=="play.inspect"{
            let mut sight=vec![];
            let optics=stage.sample_atmosphere(game.camera.eye,game.camera.target,tick,game.weather(stage));
            if let Some(lines)=a.get("sightLines"){
                let lines=lines.as_array().context("sightLines expects a list of {from, to} points in metres")?;
                ensure!(lines.len()<=1024,"at most 1024 atmosphere sight lines per request");
                for (index,q) in lines.iter().enumerate(){
                    let from:[f32;3]=serde_json::from_value(q["from"].clone())?;
                    let to:[f32;3]=serde_json::from_value(q["to"].clone())?;
                    ensure!(from.iter().chain(&to).all(|x|x.is_finite()),"sight line coordinates must be finite");
                    let mut line=stage.sample_atmosphere(from,to,tick,game.weather(stage));
                    line["index"]=json!(index);
                    sight.push(line);
                }
            }
            let mut report=json!({"tick":tick,"host":"scripted","soundCursors":game.sounds.snapshot(),"soundTimeline":game.sound_timeline.inspect(stage.sound_bank.as_ref().map_err(|e|anyhow::anyhow!("{e}"))?,tick),"weatherTransition":game.weather_blend,"air":{"volumes":stage.atmosphere.volumes,"affectsSight":stage.atmosphere.sight,
                "lines":sight,"optics":optics,"source":"Height fog and 12 samples per intersected volume. Geometry excluded."},"state":game.state,"level":run.level_view(),"ui":game.ui,"contacts":game.physics.events(),"camera":game.camera,
                "cameraSource":"scripted",
                "gravity":game.physics.config().gravity,"weather":game.weather(stage),"freeze":game.locks,
                "controls":game.controls.iter().map(|(k,n)|(k,*n as f64/1000.)).collect::<std::collections::BTreeMap<_,_>>(),
                "outcome":run.state.result,"hits":game.hits,"digest":run.state.digest()});
            if let Some(view)=game.sequence_view(stage,tick){
                report["sequence"]=view;
                if let Some(line)=run.subtitle(){report["sequence"]["subtitle"]=json!(line)}
            }
            let notices=game.notices(stage);
            if !notices.is_empty(){report["notices"]=json!(notices);}
            return Ok(report)
        }
        let near:Option<[f32;3]>=a.get("near").cloned().map(serde_json::from_value).transpose()?;
        let radius=a["radius"].as_f64().unwrap_or(1e6)as f32;
        ensure!(radius>=0.&&radius.is_finite()&&(near.is_some()||a.get("radius").is_none()),"radius needs a centre and a nonnegative distance");
        let mut rows=Vec::new();
        for(k,pose)in &game.poses{
            if a.opt("id").is_some_and(|id|id!=k){continue}
            if !a.flag("dormant")&&game.sdk.as_ref().is_some_and(|s|!s.members.contains_key(k)){continue}
            let dist=near.map(|at|glam::Vec3::from_array(at).distance(glam::Vec3::from_array(pose.translation))).unwrap_or(0.);
            if dist>radius{continue}
            let mut result=game.actor(k).context("missing pose")?;
            if let Some(driver)=stage.actors.get(k){result["data"]=json!(driver.data)}
            if let Some(handle)=game.level_handle(stage,k){result["handle"]=json!(handle);}
            if let Some(m)=game.sdk.as_ref().and_then(|s|s.members.get(k)){
                result["handle"]=json!(m.handle);result["components"]=json!(m.components);
            }
            if let Some(fields)=a["fields"].as_array(){
                result.as_object_mut().unwrap().retain(|n,_|fields.iter().any(|v|v==n));
            }
            result["id"]=json!(k);
            if near.is_some(){result["distance"]=json!(dist);}
            rows.push((dist,k,result));
        }
        rows.sort_by(|a,b|a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        let selection=crate::error::page_query(a,&[]);
        let token=format!("{id}:{}:{}",live.version,&world::fingerprint(&(op,&selection))[..12]);
        let mut out=page(rows.into_iter().map(|(_,_,r)|r).collect(),&token,a)?;
        out["tick"]=json!(tick);
        return Ok(out)
    }
    if op=="trace.explain"{return explain(run,a)}
    let table=if op=="run.events"{"events"}else{a.opt("table").unwrap_or("events")};
    let mut rows=match table{
        "events"=>run.events.iter().enumerate().skip(a.int("after",0)?as usize).filter(|(_,e)|
               a.opt("kind").is_none_or(|kind|kind==e.kind))
            .map(|(i,e)|{let mut v=json!(e);v["sequence"]=json!(i+1);v}).collect::<Vec<Value>>(),
        "receipts"=>run.receipts.iter().map(|r|json!(r)).collect(),
        _=>anyhow::bail!("choose events or receipts")
    };
    if let Some(keys)=a["fields"].as_array(){
        for row in &mut rows{
            if let Some(obj)=row.as_object_mut(){obj.retain(|k,_|keys.iter().any(|f|f==k))}
        }
    }
    let selection=crate::error::page_query(a,&[]);
    let binding=format!("{id}:{}:{}",live.version,&world::fingerprint(&(op,&selection))[..12]);
    let mut out=page(rows,&binding,a)?;out["tick"]=json!(run.state.tick);out["table"]=json!(table);Ok(out)
}
pub fn path(p:&Project,a:&Value)->Result<Value>{
    let nav=world::Navigation::cook(p);
    let pos=|name:&str|->Result<Pos>{
        let [x,z]:[f32;2]=serde_json::from_value(a[name].clone())?;
        let point=Pos::metres(x,z);ensure!(point.inside(),"position outside map");Ok(point)
    };
    let from=pos("from")?;let to=pos("to")?;
    let radius=a["radius"].as_f64().unwrap_or(0.42);
    ensure!((0.01..=500.).contains(&radius),"radius must be 0.01 to 500 metres");
    let result=nav.path(from,to,(radius*100.).round()as i32).map(|v|v.iter().map(|p|p.xy()).collect::<Vec<_>>());
    Ok(json!({"reachable":result.is_some(),"path":result,"radius":radius,"units":"m","simulation":p.simulation_id()}))
}
pub fn terrain(p:&Project,a:&Value)->Result<Value>{
    let points:Vec<[f32;2]>=serde_json::from_value(a["points"].clone())?;
    let r=a["radius"].as_f64().unwrap_or(0.38);
    ensure!((0.0..=500.).contains(&r)&&(1..=4096).contains(&points.len()),"expected 1–4096 samples, radius 0–500 m");
    let t=p.game.terrain();
    let nav=world::Navigation::cook(p);
    let tick=a.int("tick",0)?;
    ensure!(tick<=world::MAX_PLAY_TICKS,"tick must be within 0..={}",world::MAX_PLAY_TICKS);
    let has_ocean=crate::plugin::is_plugin_enabled(p,"ocean");
    let poses=has_ocean.then(||world::geometry::AuthoredSpace::new(p))
        .transpose().map_err(anyhow::Error::msg)?;
    let field=world::plugin::services::static_water_field(p,poses.as_ref().map(|s|&s.physics));
    let seconds=tick as f32/world::HZ as f32;
    let mut rows=Vec::with_capacity(points.len());
    for [x,z] in points{
        ensure!(x.is_finite()&&z.is_finite(),"sample coordinates must be finite");
        let pos=Pos::metres(x,z);
        let y=t.height(x,z);let n=t.normal(x,z);
        let water=field.sample(glam::Vec3::new(x,y,z),seconds).map(|v|v.height);
        let depth=water.map_or(0.,|h|(h-y).max(0.));
        let mut row=json!({"at":[x,z],"height":y,"normal":n.to_array(),"grade":(n.x*n.x+n.z*n.z).sqrt()/n.y,
            "waterDepth":depth,"waterLevel":water,"onPath":t.road(x,z)<1.,
            "terrainClearance":nav.ground.get().filter(|_|pos.inside()).map(|g|g.distance(pos)as f32*0.01),
            "walkable":nav.valid(pos,(r*100.).round()as i32)});
        t.describe(x,z,&mut row);
        rows.push(row);
    }
    Ok(json!({"form":t.form,"water":t.water,"hydrology":has_ocean,"tick":tick,"samples":rows,"radius":r,"units":"m"}))
}
