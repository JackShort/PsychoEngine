mod timing;
pub use timing::ScriptTiming;
use crate::Result;
use serde::{Deserialize, Serialize};
use psychoscript::{HostCtx, CompiledModule, DisabledClock, DisabledRandom, LiveSession, ProgramOptions, Limits, Root, Runtime, Val};

#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Intent<'a>{
    pub id:usize,pub seat:u8,pub owner:u8,pub active:bool,pub valid_goal:bool,
    pub action:&'a str,pub formation:&'a str,pub cooldown:u32,pub queue_size:usize,
    pub append:bool,pub tick:u32,pub morale:u8,
    pub components:&'a std::collections::BTreeMap<String,serde_json::Value>
}
#[derive(Debug,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verdict { pub id:usize,pub result:String }
pub struct Rules {
    vm:Option<LiveSession>,
    entry:Root,
    pub invocations:u64,
    pub evaluated:u64
}
fn error(d:psychoscript::Diagnostic)->String{
    let at=d.location.map_or_else(String::new,|(line,column)|format!(" at {line}:{column}"));
    format!("{}{at}: {}",d.kind,d.message_lossy())
}
pub const MAX_USER_GAMEPLAY_BYTES:usize=256*1024;
pub const MAX_COOKED_GAMEPLAY_BYTES:usize=288*1024;
fn limits()->Limits {Limits{max_output_bytes:Some(4096),max_result_bytes:Some(256*1024),max_heap_bytes:Some(8*1024*1024),max_steps:Some(100_000),max_source_bytes:Some(MAX_COOKED_GAMEPLAY_BYTES+16*1024),max_value_depth:Some(64),..Default::default()}}
fn runtime()->Runtime{Runtime::make().globals(|_|[("__engineTelemetry",crate::sdk::metrics::host()),("__engineScene",crate::sdk::scene::host()),("__engineWorld",crate::sdk::world_view::host()),("__engineFreeze",crate::sdk::library::freeze_host()),("__engineUiRead",ui_read_host()),("__engineUiWrite",ui_write_host())]).limits(limits()).clock(DisabledClock::new("Use the supplied tick")).random(DisabledRandom::new("Gameplay randomness must come from the world"))}

#[cfg(any(feature="compiler",test))]
pub fn cook_rules(text:&str)->Result<Vec<u8>>{
    if text.len()>MAX_COOKED_GAMEPLAY_BYTES{return Err(format!("gameplay script exceeds {} KiB ({} / {} bytes)",MAX_COOKED_GAMEPLAY_BYTES/1024,text.len(),MAX_COOKED_GAMEPLAY_BYTES))}
    // One new lexical scope per call. No persistent private closure state across ticks.
    let forbidden=["Date","crypto","random","globalThis","eval","Function","constructor","prototype","__proto__","import","export","console","Promise","async","await","RegExp","Atomics","WebAssembly","SharedArrayBuffer","setTimeout"];
    for word in text.split(|c:char|!c.is_ascii_alphanumeric()&&c!='_'){
        if forbidden.contains(&word){return Err(format!("unsupported gameplay identifier {word}"))}
    }
    let uses_lib_cache=crate::sdk::library::verify_cooked_cache_calls(text)?;
    let lib_prelude=if uses_lib_cache{
        "const __engineLibrary=(()=>{const c=Object.create(null),p=Object.create(null);return (k,f)=>{if(Object.hasOwn(c,k))return p[k]?{...c[k]}:c[k];const v=__engineFreeze(f());c[k]=v;const plain=!!v&&typeof v===\"object\"&&!Array.isArray(v)&&Object.getPrototypeOf(v)===Object.prototype&&Object.keys(v).length<=256;p[k]=plain;return plain?{...v}:v}})();\n"
    }else{""};
    let wrapped=format!(r#"{lib_prelude}return function(input, frame) {{
      const api = (() => {{
{text}
      }})();
      if (frame) {{
        if (!input.rows) {{
          const cursors=input.soundCursors||{{}};
          delete input.soundCursors;
          input.soundCursor=id=>typeof id==="string"&&cursors[id]?.instance===id?structuredClone(cursors[id]):null;
        }}
        return api.step(input);
      }}
      if (typeof api.orders === "function") return api.orders(input);
      if (typeof api.step !== "function") throw new Error("Provide orders or step");
      return input.map(x => ({{ id:x.id, result:"accept" }}));
    }}"#);
    let module=runtime().compile_module(&wrapped,"orders.psy").map_err(error)?;
    let bytes=module.to_bytes_stripped();
    let mut host=Rules::new(&bytes)?;
    host.preflight()?;
    Ok(bytes)
}
impl Rules{
    pub fn new(code:&[u8])->Result<Self>{
        let m=CompiledModule::from_bytes(code).map_err(|e|format!("gameplay module: {e:?}"))?;
        let mut vm=LiveSession::start_boot_only(&runtime(),&ProgramOptions::new()).map_err(error)?;
        let entry=vm.enter(|ctx|{
            let value=ctx.eval_compiled(&m).map_err(|e|ctx.format_val(e))?;
            ctx.root(value).ok_or_else(||"failed to pin gameplay entry point".to_string())
        }).map_err(error)??;
        Ok(Self{vm:Some(vm),entry,invocations:0,evaluated:0})
    }
    /// Prime bytecode and lazy host-call stubs outside the first frame. Use the same
    /// tick-zero preflight accepted by the compiler, with no game or order handles.
    pub fn preflight(&mut self)->Result<()>{
        self.decide(&[Intent{id:0,seat:0,owner:0,active:true,valid_goal:true,action:"move",formation:"fixture",cooldown:0,queue_size:0,append:false,tick:0,morale:100,components:&Default::default()}])?;
        self.vm.as_mut().ok_or("invalidated gameplay VM")?.collect_garbage();
        self.invocations=0;self.evaluated=0;Ok(())
    }
    pub fn heap_bytes(&self)->usize{self.vm.as_ref().map_or(0,LiveSession::heap_bytes)}
    /// Shared VM snapshot for developer tools. The runtime estimates live
    /// reachability and backing capacity using different memory models.
    pub fn memory_estimate(&self)->Option<serde_json::Value>{
        let vm=self.vm.as_ref()?;
        let b=vm.allocated_bytes();
        Some(serde_json::json!({
            "shared":true,"estimated":true,"unit":"bytes","retained":vm.heap_bytes(),
            "allocated":b.total(),"categories":{
                "heapChunks":b.heap_chunks,"heapPayload":b.heap_payload,
                "prototypesOwned":b.protos_owned,"prototypesShared":b.protos_shared,
                "atoms":b.atoms,"tables":b.vm_tables,"host":b.host
            },
            "scope":"VM at the committed cursor. Allocated includes backing capacity. Retained uses the heap-limit model. Do not sum the two."
        }))
    }
    pub(crate) fn invalidate(&mut self){self.vm=None;}
    // A thrown exception and a hard interpreter limit must both retire the
    // session. Only replay or reset may create a successor from trusted code.
    fn enter<T>(&mut self,limits:&Limits,f:impl FnOnce(&mut HostCtx<'_>,Root)->Result<T>)->Result<T>{
        let vm=self.vm.as_mut().ok_or("invalidated gameplay VM, restore a committed checkpoint")?;
        let result=vm.enter_with(limits,|c|f(c,self.entry)).map_err(error).and_then(|r|r);
        if result.is_err(){self.invalidate()}
        result
    }
}
/// Common boundary for the real rule module and a native reference implementation in tests.
pub trait OrderPolicy{
    fn retained(&self)->usize{0}
    fn timed_frame(&mut self,view:&serde_json::Value,budget:u32,_clock:fn()->f64,_sample:&mut Option<ScriptTiming>)->Result<serde_json::Value>{
        self.bounded(view,budget)
    }
    fn bounded(&mut self,view:&serde_json::Value,_budget:u32)->Result<serde_json::Value>{self.frame(view)}
    fn frame(&mut self,_frame:&serde_json::Value)->Result<serde_json::Value>{Err("no gameplay runner".into())}
    fn frame_with_scale(&mut self,frame:&serde_json::Value,_scale:u32)->Result<serde_json::Value>{self.frame(frame)}
    fn decide(&mut self,batch:&[Intent])->Result<Vec<Verdict>>;
}
fn set<'a>(c:&mut HostCtx<'a>,o:Val<'a>,key:&str,v:Val<'a>)->Result<()>{
    c.set(o,key,v).map_err(|e|c.format_val(e))
}
pub(crate) fn component<'a>(c:&mut HostCtx<'a>,value:&serde_json::Value,depth:usize)->Result<Val<'a>>{
    if depth>32{return Err("component input exceeds script nesting limit".into())}
    use serde_json::Value;
    Ok(match value{
        Value::Null=>Val::null(),Value::Bool(b)=>Val::bool(*b),
        Value::Number(n)=>Val::num(n.as_f64().ok_or("component number out of range")?),
        Value::String(s)=>c.string(s),
        Value::Array(list)=>{
           if list.len()<=8{
               let mut stack=[Val::undefined();8];
               for (dst,v) in stack.iter_mut().zip(list){
                   *dst=component(c,v,depth+1)?;
               }
               c.array(&stack[..list.len()])
           }else{
               let arr=c.array_with_capacity(list.len());
               for v in list{
                   let item=component(c,v,depth+1)?;
                   c.array_push(arr,item).map_err(|e|c.format_val(e))?;
               }
               arr
           }
        }
        Value::Object(fields)=>{
           let obj=c.object_with_capacity(fields.len());
           for (key,value) in fields{
               if key=="__proto__"{return Err("invalid component key".into())}
               let v=component(c,value,depth+1)?;
               set(c,obj,key,v)?;
           }
           obj
        }
    })
}
/// Allocate a detached value graph in this invocation. A script never receives a host reference.
fn marshal<'a>(c:&mut HostCtx<'a>,item:&Intent)->Result<Val<'a>>{
    let o=c.object_with_capacity(13);
    for (key,number) in [
        ("id",item.id as f64),("seat",item.seat as f64),("owner",item.owner as f64),
        ("cooldown",item.cooldown as f64),("queueSize",item.queue_size as f64),
        ("tick",item.tick as f64),("morale",item.morale as f64)
    ]{set(c,o,key,Val::num(number))?}
    for (key,flag) in [("active",item.active),("validGoal",item.valid_goal),("append",item.append)]{
        set(c,o,key,Val::bool(flag))?
    }
    let action=c.string(item.action);
    let formation=c.string(item.formation);
    set(c,o,"action",action)?;
    set(c,o,"formation",formation)?;
    let extension=c.object_with_capacity(item.components.len());
    for (key,value) in item.components{
        if key=="__proto__"{return Err("invalid extension key".into())}
        let v=component(c,value,0)?;
        set(c,extension,key,v)?;
    }
    set(c,o,"components",extension)?;
    Ok(o)
}
impl OrderPolicy for Rules{
    fn frame(&mut self,frame:&serde_json::Value)->Result<serde_json::Value>{self.update(frame,250_000)}
    fn frame_with_scale(&mut self,frame:&serde_json::Value,scale:u32)->Result<serde_json::Value>{
        let s=scale.clamp(1,8);
        self.transfer_scaled(frame,250_000*s,s,None,&mut None)
    }
    fn retained(&self)->usize{self.heap_bytes()}
    fn timed_frame(&mut self,view:&serde_json::Value,budget:u32,clock:fn()->f64,sample:&mut Option<ScriptTiming>)->Result<serde_json::Value>{
        self.transfer(view,budget,Some(clock),sample)
    }
    fn bounded(&mut self,view:&serde_json::Value,budget:u32)->Result<serde_json::Value>{self.update(view,budget)}
    fn decide(&mut self,batch:&[Intent])->Result<Vec<Verdict>>{
        if batch.is_empty(){return Ok(Vec::new())}
        if batch.len()>crate::MAX_SOLDIERS{return Err("order batch limit exceeded".into())}
        let answers=self.enter(&limits(),|c,entry|->Result<Vec<Verdict>>{
            let f=c.get_root(entry).ok_or("missing rule module")?;
            let input=c.array_with_capacity(batch.len());
            for item in batch{
                let v=marshal(c,item)?;
                c.array_push(input,v).map_err(|e|c.format_val(e))?;
            }
            let reply=c.call(f,Val::undefined(),&[input]).map_err(|e|c.format_val(e))?;
            if c.array_len(reply)!=Some(batch.len()){
                return Err("rules must return one verdict per request".into())
            }
            let mut results=Vec::with_capacity(batch.len());
            for (i,want) in batch.iter().enumerate(){
                let row=c.get_index(reply,i as u32).map_err(|e|c.format_val(e))?;
                let mut count=0usize;
                let mut id=None;
                let mut result=None;
                c.for_each_own(row,|k,v|{
                    count+=1;
                    match k{
                        "id"=>id=v.as_f64(),
                        "result"=>result=Some(v),
                        _=>{}
                    }
                    Ok(())
                }).map_err(|e|c.format_val(e))?;
                if count!=2{return Err("expected a verdict with id and result".into())}
                let result=result.ok_or("rule verdict is not a string")?;
                let text=c.text(result).ok_or("rule verdict is not a string")?;
                if id!=Some(want.id as f64)||!crate::valid_id(&text){
                    return Err("rules must return valid verdicts in request order".into())
                }
                results.push(Verdict{id:want.id,result:text.into_owned()});
            }
            Ok(results)
        }).map_err(|e|format!("orders handler ({} items, budget 100000): {e}",batch.len()))?;
        self.invocations+=1;self.evaluated+=batch.len() as u64;
        Ok(answers)
    }
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn compiled_module_bounded(){
  let code=cook_rules(include_str!("../../../examples/four-banners/scripts/orders.psy")).unwrap();
  let mut rules=Rules::new(&code).unwrap();
  let item=Intent{id:0,seat:2,owner:0,active:true,valid_goal:true,action:"move",formation:"oak",cooldown:0,queue_size:0,append:false,tick:0,morale:90,components:&Default::default()};
  let batch=vec![item.clone(),Intent{id:1,owner:2,..item}];
  for _ in 0..120{let v=rules.decide(&batch).unwrap();assert_eq!(v[0].result,"foreign");assert_eq!(v[1].result,"accept")}
  assert!(cook_rules("return {orders() {while (true) {} }}").is_err());
  assert!(cook_rules("return Date.now()").is_err())
 }
 #[test] fn json_byte_len_matches_compact_serialization(){
  let samples=[
   serde_json::json!(null),
   serde_json::json!(true),
   serde_json::json!(0),
   serde_json::json!(-123.456789),
   serde_json::json!("plain\n\"quoted\"\\slash\u{0007}π🚀"),
   serde_json::json!({"z":[1,2,3],"a":{"nested":[true,false,null,"ok"]}}),
  ];
  for v in &samples{assert_eq!(crate::json_byte_len(v),v.to_string().len())}
 }
 #[test] fn roundtrip_arrays_and_validate_detached_records(){
  let code=cook_rules("return {step(f){return f.payload}}").unwrap();
  let mut rules=Rules::new(&code).unwrap();
  let payload=serde_json::json!({
   "empty":[],"one":[1],"eight":[0,1,2,3,4,5,6,7],
   "nine":[0,1,2,3,4,5,6,7,8],"twenty":(0..20).collect::<Vec<_>>(),
   "nested":{"b":2,"a":{"c":[1,2,3,4,5,6,7,8,9,10]}}
  });
  let out=rules.frame(&serde_json::json!({"payload":payload})).unwrap();
  assert_eq!(out,payload);
  assert_eq!(out["nested"].as_object().unwrap().keys().collect::<Vec<_>>(),vec!["b","a"]);

  let bad_len=cook_rules("return {step(){const o={};for(let i=0;i<4097;i++)o['k'+i]=1;return o}}").unwrap();
  let err=Rules::new(&bad_len).unwrap().frame(&serde_json::json!({})).unwrap_err();
  assert!(err.contains("oversized gameplay record"),"{err}");

  let long_key=format!("return {{step(){{return {{'{}':1}}}}}}","a".repeat(129));
  let bad_key=cook_rules(&long_key).unwrap();
  let err=Rules::new(&bad_key).unwrap().frame(&serde_json::json!({})).unwrap_err();
  assert!(err.contains("invalid result field name"),"{err}");

  for (bad,want) in [
   ("[{id:0,result:'accept',extra:1}]","expected a verdict with id and result"),
   ("[{id:0,other:1}]","rule verdict is not a string"),
   ("[{a:0,result:'accept'}]","valid verdicts in request order"),
  ]{
   let body=format!("return {{orders(b){{return b[0].tick===0?[{{id:0,result:'accept'}}]:{bad}}}}}");
   let code=cook_rules(&body).unwrap();
   let mut r=Rules::new(&code).unwrap();
   let item=Intent{id:0,seat:0,owner:0,active:true,valid_goal:true,action:"move",formation:"oak",cooldown:0,queue_size:0,append:false,tick:1,morale:90,components:&Default::default()};
   let err=r.decide(&[item]).unwrap_err();
   assert!(err.contains(want),"{body} -> {err}");
  }
 }
}
/// Bound both the result size and nesting depth. Quantization strips the
/// last platform-dependent digits of script trigonometric functions.
pub(crate) fn detached<'a>(c:&mut HostCtx<'a>,v:Val<'a>,allowance:&mut usize,depth:usize,limit:&str)->Result<serde_json::Value>{
    let mut state=Detach{allowance,limit,preserve_f32:crate::sdk::scene::preserve_f32(),scratch:Vec::with_capacity(64)};
    state.value(c,v,depth,None)
}

enum PathSeg<'a>{
    Key(&'a str),
    Index(usize),
}
struct PathNode<'a>{
    parent:Option<&'a PathNode<'a>>,
    seg:PathSeg<'a>,
}
impl PathNode<'_>{
    fn format_path(&self)->String{
        use std::fmt::Write;
        let mut segs=Vec::new();
        let mut cur=Some(self);
        while let Some(node)=cur{
            segs.push(&node.seg);
            cur=node.parent;
        }
        segs.reverse();
        let mut out=String::new();
        for seg in segs{
            match seg{
                PathSeg::Key(k)=>{
                    let simple=!k.is_empty()&&k.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-');
                    if simple{
                        if !out.is_empty(){out.push('.')}
                        out.push_str(k);
                    }else{
                        let _=write!(out,"[{k:?}]");
                    }
                }
                PathSeg::Index(i)=>{
                    let _=write!(out,"[{i}]");
                }
            }
        }
        out
    }
}
fn at_path(msg:impl std::fmt::Display,path:Option<&PathNode<'_>>)->String{
    match path{
        Some(node)=>format!("{msg} at {}",node.format_path()),
        None=>msg.to_string(),
    }
}

// Retain the existing decimal normalization for ordinary arithmetic. When
// requested, preserve an exact f32 or use its nearest f32 if rounding at
// eight places would change the value a typed component receives.
fn canonical_number(x:f64,preserve_f32:bool)->f64{
    if x.abs()>1e7 || x.fract()==0.{return x}
    let decimal=(x*1e8).round()/1e8;
    if preserve_f32{
        let single=x as f32;
        if f64::from(single)==x || decimal as f32!=single{return f64::from(single)}
    }
    decimal
}

struct Detach<'a,'b>{
    allowance:&'b mut usize,
    limit:&'b str,
    preserve_f32:bool,
    scratch:Vec<(String,Val<'a>)>,
}
impl<'a> Detach<'a,'_>{
    fn charge(&mut self,size:usize,path:Option<&PathNode<'_>>)->Result<()>{
        *self.allowance=self.allowance.checked_sub(size).ok_or_else(||at_path(self.limit,path))?;
        Ok(())
    }
    fn value(&mut self,c:&mut HostCtx<'a>,v:Val<'a>,depth:usize,path:Option<&PathNode<'_>>)->Result<serde_json::Value>{
        use serde_json::Value;
        self.charge(8,path)?;
        if depth>32{return Err(at_path("cyclic or excessively nested gameplay result",path))}
        if let Some(x)=v.as_f64(){
            if !x.is_finite()||x.abs()>9.007199254740991e15{return Err(at_path("invalid gameplay number",path))}
            let y=canonical_number(x,self.preserve_f32);
            return Ok(if y.fract()==0.{Value::from(y as i64)}else{Value::from(y)})
        }
        if let Some(b)=v.as_bool(){return Ok(Value::Bool(b))}
        if v.is_null(){return Ok(Value::Null)}
        if let Some(s)=c.text(v){self.charge(s.len(),path)?;return Ok(Value::String(s.into_owned()))}
        if let Some(n)=c.array_len(v){
            if n>8192{return Err(at_path("oversized gameplay list",path))}
            let mut out=Vec::with_capacity(n);
            for i in 0..n{
                let field=c.get_index(v,i as u32).map_err(|e|c.format_val(e))?;
                let next=PathNode{parent:path,seg:PathSeg::Index(i)};
                out.push(self.value(c,field,depth+1,Some(&next))?)
            }
            return Ok(Value::Array(out))
        }
        if c.type_of(v)!="object"{return Err(at_path(format!("gameplay output contains {}",c.type_of(v)),path))}
        let base=self.scratch.len();
        let mut oversized=false;
        if let Err(e)=c.for_each_own(v,|k,field|{
            if self.scratch.len()-base>=4096{
                oversized=true;
                return Err(Val::undefined());
            }
            self.scratch.push((k.to_owned(),field));
            Ok(())
        }){
            self.scratch.truncate(base);
            if oversized{return Err(at_path("oversized gameplay record",path))}
            return Err(c.format_val(e));
        }
        let end=self.scratch.len();
        let mut out=serde_json::Map::with_capacity(end-base);
        for i in base..end{
            let key=std::mem::take(&mut self.scratch[i].0);
            let field=self.scratch[i].1;
            if key=="__proto__"||key.len()>128{
                self.scratch.truncate(base);
                return Err(at_path("invalid result field name",path));
            }
            if let Err(e)=self.charge(key.len(),path){
                self.scratch.truncate(base);
                return Err(e);
            }
            let next=PathNode{parent:path,seg:PathSeg::Key(&key)};
            let value=match self.value(c,field,depth+1,Some(&next)){
                Ok(v)=>v,
                Err(e)=>{self.scratch.truncate(base);return Err(e);}
            };
            out.insert(key,value);
        }
        self.scratch.truncate(base);
        Ok(Value::Object(out))
    }
}
// The linked SDK marks the active callback on its private call object.
// Consult it only on failure and trust only declared handlers and owners
// from this invocation. No game or script state is taken from the marker.
fn failed_hook<'a>(c:&mut HostCtx<'a>,arg:Val<'a>,frame:&serde_json::Value)->Option<String>{
    let rows=frame["rows"].as_array()?;
    let value=c.get(arg,"__handler").ok()?;
    let hook=c.text(value)?.into_owned();
    if hook!="step"&&!crate::sdk::HOOKS.contains(&hook.as_str()){return None}
    let binding=c.get(arg,"__binding").ok().and_then(|v|c.text(v).map(|s|s.into_owned()));
    let owner=binding.filter(|id|rows.iter().any(|r|r["owner"]==*id));
    Some(match owner{
        Some(id) if rows.len()>1=>format!("handler {hook}, binding {id}"),
        _=>format!("handler {hook}"),
    })
}
impl Rules{
    fn update(&mut self,frame:&serde_json::Value,budget:u32)->Result<serde_json::Value>{
        self.transfer(frame,budget,None,&mut None)
    }
    fn transfer(&mut self,frame:&serde_json::Value,budget:u32,clock:Option<fn()->f64>,sample:&mut Option<ScriptTiming>)->Result<serde_json::Value>{
        self.transfer_scaled(frame,budget,1,clock,sample)
    }
    fn transfer_scaled(&mut self,frame:&serde_json::Value,budget:u32,scale:u32,clock:Option<fn()->f64>,sample:&mut Option<ScriptTiming>)->Result<serde_json::Value>{
        let s=scale.clamp(1,8) as usize;
        let result_cap=256*1024*s;
        let mut l=limits();
        l.max_steps=Some(budget as u64);
        l.max_result_bytes=Some(result_cap);
        l.max_heap_bytes=Some(8*1024*1024*(s as u64));
        let result_msg=if s==1{"gameplay result exceeds 256 KiB".to_string()}else{format!("gameplay result exceeds {} KiB",result_cap/1024)};
        let mut hook=None;
        let mut stamps=[0.;6];
        let mut mark=|i:usize|if let Some(now)=clock{stamps[i]=now()};
        mark(0);
        let answer=self.enter(&l,|c,entry|->Result<_>{
            let f=c.get_root(entry).ok_or("missing gameplay module")?;
            mark(1);
            let arg=component(c,frame,0)?;
            mark(2);
            let reply=c.call(f,Val::undefined(),&[arg,Val::bool(true)]).map_err(|e|{
                hook=failed_hook(c,arg,frame);
                c.format_val(e)
            })?;
            mark(3);
            let value=detached(c,reply,&mut result_cap.clone(),0,&result_msg)?;
            mark(4);
            Ok(value)
        }).map_err(|e|match hook{Some(site)=>format!("{site}: {e}"),None=>e})?;
        mark(5);
        if clock.is_some(){*sample=Some(ScriptTiming::record(stamps))}
        self.invocations+=1;self.evaluated+=1;
        Ok(answer)
    }
    /// Evaluate a UI frame whose `game` record has lazy, read-tracked top-level
    /// properties. Only keys actually read by the interface script are marshaled
    /// into the VM, and the exact set of accessed keys is returned alongside
    /// the untouched `game` map so callers can safely skip unchanged frames.
    pub fn eval_tracked_ui_frame(
        &mut self,
        game:serde_json::Map<String,serde_json::Value>,
        rest:&serde_json::Value,
        budget:u32,
    )->Result<(serde_json::Value,serde_json::Map<String,serde_json::Value>,std::collections::BTreeSet<String>)>{
        let keys:Vec<String>=game.keys().cloned().collect();
        let mut guard=UiScopeGuard::enter(game)?;
        let mut l=limits();l.max_steps=Some(budget as u64);
        let answer=self.enter(&l,|c,entry|->Result<_>{
            let f=c.get_root(entry).ok_or("missing gameplay module")?;
            let arg=component(c,rest,0)?;
            let game_obj=build_tracked_game(c,&keys)?;
            set(c,arg,"game",game_obj)?;
            let reply=c.call(f,Val::undefined(),&[arg,Val::bool(true)]).map_err(|e|c.format_val(e))?;
            detached(c,reply,&mut (256*1024),0,"gameplay result exceeds 256 KiB")
        });
        let (fields,read_keys)=guard.finish();
        let value=answer?;
        self.invocations+=1;self.evaluated+=1;
        Ok((value,fields,read_keys))
    }
}

struct UiScope{
    fields:serde_json::Map<String,serde_json::Value>,
    read_keys:std::collections::BTreeSet<String>,
}
std::thread_local!{
    static UI_SCOPE:std::cell::RefCell<Option<UiScope>>=const{std::cell::RefCell::new(None)};
}
struct UiScopeGuard{active:bool}
impl UiScopeGuard{
    fn enter(fields:serde_json::Map<String,serde_json::Value>)->Result<Self>{
        UI_SCOPE.with(|cell|{
            let mut slot=cell.borrow_mut();
            if slot.is_some(){return Err("nested UI VM evaluation".into())}
            *slot=Some(UiScope{fields,read_keys:Default::default()});
            Ok(Self{active:true})
        })
    }
    fn finish(&mut self)->(serde_json::Map<String,serde_json::Value>,std::collections::BTreeSet<String>){
        self.active=false;
        UI_SCOPE.with(|cell|{
            cell.borrow_mut().take().map(|s|(s.fields,s.read_keys)).unwrap_or_default()
        })
    }
}
impl Drop for UiScopeGuard{
    fn drop(&mut self){
        if self.active{
            UI_SCOPE.with(|cell|{let _=cell.borrow_mut().take();});
        }
    }
}
fn define_data_prop<'a>(c:&mut HostCtx<'a>,obj:Val<'a>,key:Val<'a>,val:Val<'a>)->std::result::Result<(),Val<'a>>{
    let obj_ctor=c.get_global("Object")?;
    let def_prop=c.get(obj_ctor,"defineProperty")?;
    let desc=c.object_with_capacity(4);
    c.set(desc,"value",val)?;
    c.set(desc,"enumerable",Val::bool(true))?;
    c.set(desc,"writable",Val::bool(true))?;
    c.set(desc,"configurable",Val::bool(true))?;
    c.call(def_prop,obj_ctor,&[obj,key,desc])?;
    Ok(())
}
fn build_tracked_game<'a>(c:&mut HostCtx<'a>,keys:&[String])->Result<Val<'a>>{
    let game_obj=c.object_with_capacity(keys.len());
    let obj_ctor=c.get_global("Object").map_err(|e|c.format_val(e))?;
    let def_prop=c.get(obj_ctor,"defineProperty").map_err(|e|c.format_val(e))?;
    let reader=c.get_global("__engineUiRead").map_err(|e|c.format_val(e))?;
    let writer=c.get_global("__engineUiWrite").map_err(|e|c.format_val(e))?;
    let bind_fn=c.get(reader,"bind").map_err(|e|c.format_val(e))?;
    for k in keys{
        let key_val=c.string(k);
        let getter=c.call(bind_fn,reader,&[game_obj,key_val]).map_err(|e|c.format_val(e))?;
        let setter=c.call(bind_fn,writer,&[game_obj,key_val]).map_err(|e|c.format_val(e))?;
        let desc=c.object_with_capacity(4);
        set(c,desc,"enumerable",Val::bool(true))?;
        set(c,desc,"configurable",Val::bool(true))?;
        set(c,desc,"get",getter)?;
        set(c,desc,"set",setter)?;
        c.call(def_prop,obj_ctor,&[game_obj,key_val,desc]).map_err(|e|c.format_val(e))?;
    }
    Ok(game_obj)
}
fn ui_read_host()->psychoscript::HostFunction{
    psychoscript::HostFunction::direct(|cx,args|{
        let key_val=args.get(0);
        let Some(key)=cx.text(key_val).map(|s|s.into_owned())else{return Ok(Val::undefined())};
        let value=UI_SCOPE.with(|cell|->Result<Option<Val<'_>>>{
            let mut slot=cell.borrow_mut();
            let Some(scope)=slot.as_mut()else{return Ok(None)};
            scope.read_keys.insert(key.clone());
            match scope.fields.get(&key){
                Some(v)=>Ok(Some(component(cx,v,0)?)),
                None=>Ok(Some(Val::undefined())),
            }
        }).map_err(|e|cx.error(&e))?;
        let Some(js_val)=value else{return Ok(Val::undefined())};
        let this_obj=args.this();
        if cx.object_id(this_obj).is_some(){
            define_data_prop(cx,this_obj,key_val,js_val)?;
        }
        Ok(js_val)
    })
}
fn ui_write_host()->psychoscript::HostFunction{
    psychoscript::HostFunction::direct(|cx,args|{
        let key_val=args.get(0);
        let new_val=args.get(1);
        let Some(key)=cx.text(key_val).map(|s|s.into_owned())else{return Ok(Val::undefined())};
        let active=UI_SCOPE.with(|cell|{
            let mut slot=cell.borrow_mut();
            let Some(scope)=slot.as_mut()else{return false};
            scope.read_keys.insert(key);
            true
        });
        if active{
            let this_obj=args.this();
            if cx.object_id(this_obj).is_some(){
                define_data_prop(cx,this_obj,key_val,new_val)?;
            }
        }
        Ok(Val::undefined())
    })
}
