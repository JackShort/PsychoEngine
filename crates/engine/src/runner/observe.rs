//! Deterministic fixed-tick observation. No writes or hidden advancement of a
//! player's timeline. All selectors in a batch share a single reconstruction.
use super::*;
use std::collections::BTreeSet;

#[derive(Default,Deserialize,Debug)]
#[serde(rename_all="camelCase",deny_unknown_fields,default)]
pub(super) struct Probe {
    name:String,entity:Option<String>,field:String,reduce:Option<String>,
    test:Option<String>,value:Value,
}
#[derive(Deserialize,Default)]
#[serde(rename_all="camelCase",deny_unknown_fields,default)]
pub(super) struct Filter{
    kind:Option<String>,entity:Option<String>,fields:std::collections::BTreeMap<String,Value>,condition:Option<Probe>
}
impl Filter{
    pub fn parse(v:&Value)->Result<Self>{
        let f:Self=serde_json::from_value(v.clone())?;
        if let Some(c)=&f.condition{
            ensure!(f.kind.is_none()&&f.entity.is_none()&&f.fields.is_empty(),"a condition selects committed state separately from events");
            c.validate()?;
            ensure!(c.test.is_some(),"a condition needs a test");
        }else{
            ensure!(f.fields.len()<=16&&f.fields.keys().all(|k|k.starts_with('/')&&k.len()<=256),"filter fields use JSON pointers")
        }
        Ok(f)
    }
    pub fn condition(&self)->bool{self.condition.is_some()}
    pub fn check(&self,r:&Run,after:usize)->Result<Option<Value>>{
        if let Some(c)=&self.condition{
            let sample=c.read(r)?;
            return Ok(c.matches(&sample).then(||json!({"tick":r.state.tick,"sample":sample,"source":"committed state"})))
        }
        for (i,e)in r.events.iter().enumerate().skip(after){
            if self.kind.as_deref().is_some_and(|x|x!=e.kind){continue}
            let mut row=json!(e);
            row["sequence"]=json!(i+1);
            row["data"]=serde_json::from_str(&e.detail).unwrap_or_else(|_|json!(e.detail));
            if let Some(id)=&self.entity{
                let d=&row["data"];
                if ![&d["entity"],&d["id"],&d["actor"],&d["source"],&d["target"],&d["handle"],&d["owner"]].iter()
                  .any(|v|v.as_str().is_some_and(|k|k==id||k.split('/').next()==Some(id.as_str()))||v["id"]==*id)
                  &&!d.as_array().is_some_and(|items|items.iter().any(|v|v==id))
                  &&!e.group.and_then(|k|r.state.groups.get(k)).is_some_and(|g|g.id==*id){continue}
            }
            if self.fields.iter().all(|(k,v)|row.pointer(k)==Some(v)){return Ok(Some(row))}
        }
        Ok(None)
    }
}
fn at(root:&Value,p:&str)->Option<Value>{root.pointer(p).cloned()}
impl Probe{
   fn validate(&self)->Result<()>{
       ensure!(self.field.starts_with('/')&&self.field.len()<=256,"field must be a JSON pointer, e.g. /translation/0 or /state/score");
       ensure!(self.name.len()<=96&&self.entity.as_ref().is_none_or(|k|world::valid_id(k)),"invalid name or entity");
       if let Some(t)=self.test.as_deref(){
          match t{
            "eq"|"ne"|"present"|"missing"|"absent"=>{},
            "gt"|"ge"|"lt"|"le"=>ensure!(self.value.is_number(),"order tests require numeric value"),
            _=>anyhow::bail!("test uses eq, ne, present, missing, absent, gt, ge, lt or le")
          }
       }
       ensure!(self.reduce.as_deref().is_none_or(|r|matches!(r,"length"|"magnitude"|"sum")),"unknown reduction");
       Ok(())
   }
   fn read(&self,r:&Run)->Result<Value>{
       let state=&r.state;
       let key=&self.field[..];
       let v=if let Some(id)=&self.entity{
           if let Some(game)=&state.play{
               if !game.poses.contains_key(id)||game.sdk.as_ref().is_some_and(|s|!s.members.contains_key(id)){
                   return Ok(json!({"status":"absent_entity"}))
               }
               let mut data=game.actor(id).context("actor is missing")?;
               if let Some(m)=game.sdk.as_ref().and_then(|s|s.members.get(id)){
                   data["components"]=json!(m.components);data["bindings"]=json!(m.bindings);
                   data["handle"]=json!(m.handle);
               }
               if let Some(stage)=&r.nav.stage{data["data"]=stage.actors[id].data.clone();}
               at(&data,key)
           }else if let Some(g)=state.groups.iter().find(|g|g.id==*id){
               at(&json!(g),key)
           }else if let Some((g,k))=id.rsplit_once('-').and_then(|(g,n)|Some((state.groups.iter().find(|row|row.id==g)?,n.parse::<usize>().ok()?))){
               let Some(u)=g.first.checked_add(k).and_then(|i|state.units.get(i)).filter(|u|state.groups[u.group].id==g.id)else{return Ok(json!({"status":"absent_entity"}))};
               at(&json!(u),key)
           }else{return Ok(json!({"status":"absent_entity"}))}
       }else if let Some(game)=&state.play{
           let (prefix,rest)=key[1..].split_once('/').map_or((&key[1..],""),|(p,_)|(p,&key[p.len()+1..]));
           match prefix{
               "state"=>at(&game.state,rest),"ui"=>at(&game.ui,rest),"hits"=>at(&game.hits,rest),
               "outcome"=>at(&json!(state.result),rest),"camera"=>at(&json!(game.camera),rest),
               "weather"=>at(&json!(game.weather(r.nav.stage.as_ref().unwrap())),rest),
               "gravity"=>at(&json!(game.physics.config().gravity),rest),
               "contacts"=>at(&json!(game.physics.events()),rest),
               "input"=>at(&json!(game.controls.iter().map(|(k,v)|(k,*v as f64/1000.)).collect::<std::collections::BTreeMap<_,_>>()),rest),
               "tick"=>at(&json!(state.tick),rest),_=>at(&json!(state),key)
           }
       }else{at(&json!(state),key)};
       let Some(mut value)=v else{return Ok(json!({"status":"missing_field"}))};
       if let Some(op)=&self.reduce{
           value=match op.as_str(){
              "length"=>json!(value.as_array().map(Vec::len).or_else(||value.as_object().map(|x|x.len())).or_else(||value.as_str().map(|s|s.chars().count())).context("length requires a collection")?),
              _=>{
                let list=value.as_array().context("magnitude and sum require numeric arrays")?;
                let norm=op=="magnitude";
                let mut acc=0_f64;
                for v in list{let x=v.as_f64().context("expected numeric array")?;acc+=if norm{x*x}else{x}}
                ensure!(acc.is_finite(),"nonfinite reduction");
                json!(if norm{acc.sqrt()}else{acc})
              }
           };
       }
       ensure!(value.to_string().len()<=4096,"large sample needs a narrower field or reduction");
       Ok(json!({"status":"measured","value":value}))
   }
   fn matches(&self,v:&Value)->bool{
       let measured=v["status"]=="measured";
       let val=&v["value"];
       let pair=val.as_f64().zip(self.value.as_f64());
       let eq=val==&self.value||pair.is_some_and(|(x,y)|x==y);
       match self.test.as_deref().unwrap_or(""){
           "present"=>measured,"missing"=>v["status"]=="missing_field","absent"=>v["status"]=="absent_entity",
           "eq"=>measured&&eq,"ne"=>measured&&!eq,"gt"=>pair.is_some_and(|(x,y)|x>y),
           "ge"=>pair.is_some_and(|(x,y)|x>=y),"lt"=>pair.is_some_and(|(x,y)|x<y),"le"=>pair.is_some_and(|(x,y)|x<=y),_=>false
       }
   }
}
#[derive(Default)]
struct Stats{
   samples:u32,measured:u32,numeric:u32,absent:u32,missing:u32,mean:f64,
   first:Value,last:Value,min:Option<(f64,u32)>,max:Option<(f64,u32)>,first_match:Option<u32>
}
impl Stats{
   fn add(&mut self,v:&Value,p:&Probe,tick:u32){
       if self.samples==0{self.first=v.clone()}
       self.samples+=1;self.last=v.clone();
       if self.first_match.is_none()&&p.matches(v){self.first_match=Some(tick)}
       match v["status"].as_str(){
           Some("absent_entity")=>self.absent+=1,
           Some("missing_field")=>self.missing+=1,
           _=>self.measured+=1
       }
       if let Some(x)=v["value"].as_f64(){
          self.numeric+=1;
          self.mean+=(x-self.mean)/self.numeric as f64;
          if self.min.is_none_or(|(k,_)|x<k){self.min=Some((x,tick))}
          if self.max.is_none_or(|(k,_)|x>k){self.max=Some((x,tick))}
       }
   }
   fn report(&self)->Value{
       let extreme=|(value,tick):(f64,u32)|json!({"tick":tick,"value":value});
       json!({"samples":self.samples,"measured":self.measured,"absentEntity":self.absent,"missingField":self.missing,
         "first":self.first,"last":self.last,"firstMatchTick":self.first_match,"numeric":self.numeric,
         "min":self.min.map(extreme),"max":self.max.map(extreme),"mean":(self.numeric>0).then_some(self.mean)})
   }
}
/// Probes are parsed, checked and named once, then shared by every replay.
pub(super) fn probes(v:&Value)->Result<Vec<Probe>>{
    let mut probes:Vec<Probe>=serde_json::from_value(v.clone())?;
    ensure!((1..=32).contains(&probes.len()),"measure 1–32 probes per replay");
    let mut unique=BTreeSet::new();
    for (i,p) in probes.iter_mut().enumerate(){
        p.validate()?;
        if p.name.is_empty(){p.name=format!("p{i}")}
        ensure!(unique.insert(p.name.clone()),"duplicate probe name")
    }
    Ok(probes)
}
/// One forward pass over committed ticks. Single-run measurement and sweep
/// variants share this reader, so equal timelines give equal reports.
pub(super) struct Sampler<'a>{
    probes:&'a [Probe],from:u32,every:u32,stats:Vec<Stats>,
    raw:Option<(u32,u32)>,rows:Vec<Value>,bytes:usize,count:u32,
}
impl<'a> Sampler<'a>{
    pub fn new(probes:&'a [Probe],from:u32,every:u32,raw:Option<(u32,u32)>)->Self{
        Self{probes,from,every,stats:probes.iter().map(|_|Stats::default()).collect(),raw,rows:vec![],bytes:0,count:0}
    }
    pub fn due(&self,tick:u32)->bool{tick>=self.from&&(tick-self.from)%self.every==0}
    /// Samples taken so far. Sample `i` is always tick `from + i * every`.
    pub fn count(&self)->u32{self.count}
    pub fn last(&self)->Option<u32>{self.count.checked_sub(1).map(|i|self.from+i*self.every)}
    /// Read the committed tick when it is due. Ticks must arrive in order.
    pub fn see(&mut self,r:&Run)->Result<()>{
        let t=r.state.tick;
        if !self.due(t){return Ok(())}
        let i=self.count;
        ensure!(t==self.from+i*self.every,"run stopped before measurement finished");
        let mut row=json!({"tick":t,"samples":{}});
        let include=self.raw.is_some_and(|(offset,limit)|i>=offset&&i-offset<limit)&&self.bytes<1_500_000;
        for (p,s) in self.probes.iter().zip(&mut self.stats){
            let v=p.read(r)?;
            s.add(&v,p,t);
            if include{row["samples"][&p.name]=v;}
        }
        if include{self.bytes+=row.to_string().len();self.rows.push(row)}
        self.count+=1;
        Ok(())
    }
    pub fn summary(&self)->std::collections::BTreeMap<&String,Value>{
        self.probes.iter().zip(&self.stats).map(|(p,s)|(&p.name,s.report())).collect()
    }
    pub fn rows(self)->Vec<Value>{self.rows}
}
/// run.measure. Probes are read during the replay that verifies the stored
/// recording, so a measurement costs one pass over the ledger. Ticks cannot be
/// replayed in parallel: each one starts from the state the previous one left.
pub(super) fn measure(db:&Db,s:&Session,id:&str,a:&Value)->Result<Value>{
    let (rev,old)=saved(db,s,id)?;
    let tick=old.recording.ticks;
    let from=a.int("from",0)?;
    let to=a.int("to",tick)?;
    let every=a.int("every",1)?;
    ensure!(from<=to&&to<=old.horizon.max(tick)&&every>0,"expected a recorded interval and a positive cadence");
    let probes=probes(&a["probes"])?;
    let count=(to-from)/every+1;
    let raw=a.flag("raw");
    ensure!(count as usize*probes.len()<=300000,"narrow the interval or reduce the cadence");
    let offset=a.int("start",0)?;
    let limit=a.int("limit",120)?;
    ensure!((1..=1000).contains(&limit)&&offset<=count,"limit 1..1000, start must fit in the sampled window");
    let mut sampler=Sampler::new(&probes,from,every,raw.then_some((offset,limit)));
    // A reload changes the simulation id. Report the one of the last sampled tick.
    let mut simulation=String::new();
    let mut see=|r:&Run|->std::result::Result<(),String>{
        if r.state.tick>to||!sampler.due(r.state.tick){return Ok(())}
        sampler.see(r).map_err(|e|format!("{e:#}"))?;
        if simulation!=r.simulation{simulation=r.simulation.clone()}
        Ok(())
    };
    let mut run=restore(&stored(db),&rev,old.build.as_deref(),old.base_build.as_deref(),&old.recording,false,old.edits,&mut see)?;
    // A run that was sought back keeps its recorded future. Measure it by stepping on.
    while run.state.tick<to{
        let before=run.state.tick;
        ensure!(run.advance(1).map_err(anyhow::Error::msg)?>before,"run stopped before measurement finished");
        see(&run).map_err(anyhow::Error::msg)?;
    }
    ensure!(sampler.count()==count,"run stopped before measurement finished");
    let summary=json!(sampler.summary());
    let last=sampler.last();
    let rows=sampler.rows();
    let next=offset+rows.len()as u32;
    Ok(json!({"run":id,"build":old.build,"revision":rev,"simulation":simulation,"tick":tick,
        "digest":old.recording.digest,"source":"fixed-step reconstruction","from":from,"to":to,"every":every,"lastSample":last,
        "experiment":old.origin.is_some(),"summary":summary,"rows":rows,"next":(raw&&next<count).then_some(next)}))
}
/// The earlier two-pass measurement: rebuild the run, seek back, replay again.
/// Kept as the reference the one-pass reader is tested against.
#[cfg(test)]
pub(super) fn measure_two_pass(mut live:Live,id:&str,a:&Value)->Result<Value>{
    let r=&mut live.run;
    let tick=r.state.tick;
    let digest=r.state.digest();
    let from=a.int("from",0)?;
    let to=a.int("to",tick)?;
    let every=a.int("every",1)?;
    ensure!(from<=to&&to<=r.horizon&&every>0,"expected a recorded interval and a positive cadence");
    let probes=probes(&a["probes"])?;
    let count=(to-from)/every+1;
    let raw=a.flag("raw");
    ensure!(count as usize*probes.len()<=300000,"narrow the interval or reduce the cadence");
    let offset=a.int("start",0)?;
    let limit=a.int("limit",120)?;
    ensure!((1..=1000).contains(&limit)&&offset<=count,"limit 1..1000, start must fit in the sampled window");
    let mut sampler=Sampler::new(&probes,from,every,raw.then_some((offset,limit)));
    r.seek(from).map_err(anyhow::Error::msg)?;
    for i in 0..count{
        if i>0{r.advance(every).map_err(anyhow::Error::msg)?;}
        ensure!(from+i*every==r.state.tick,"run stopped before measurement finished");
        sampler.see(r)?;
    }
    let summary=json!(sampler.summary());
    let rows=sampler.rows();
    let next=offset+rows.len()as u32;
    Ok(json!({"run":id,"build":live.build,"revision":live.revision,"simulation":r.simulation,"tick":tick,
        "digest":digest,"source":"fixed-step reconstruction","from":from,"to":to,"every":every,"lastSample":r.state.tick,
        "experiment":live.origin.is_some(),"summary":summary,"rows":rows,"next":(raw&&next<count).then_some(next)}))
}
pub(super) fn until(r:&mut Run,a:&Value)->Result<Value>{
    let n=a.int("maxTicks",600)?;
    ensure!((1..=world::MAX_TICKS).contains(&n),"maxTicks must be in 1..36000");
    let filter=Filter::parse(&a["filter"])?;
    let start=r.state.tick;
    let mut after=r.events.len();
    loop{
        let matched=filter.check(r,after)?;
        let reason=if matched.is_some(){"matched"}else if r.state.result.is_some(){"run_ended"}
            else if r.paused_error.is_some(){"paused_error"}else if r.state.tick-start>=n{"tick_limit"}else{
               after=r.events.len();
               if let Err(e)=r.step(){ensure!(r.paused_error.is_some(),"{e}")}
               continue
            };
        return Ok(json!({"status":reason,"match":matched,"advanced":r.state.tick-start,"sequence":r.events.len()}))
    }
}
