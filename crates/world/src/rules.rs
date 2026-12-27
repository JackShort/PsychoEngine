#[cfg(any(feature="compiler",test))]
mod names;
#[cfg(any(feature="compiler",test))]
mod program;
#[cfg(any(feature="compiler",test))]
pub use program::{Program,Source};
#[cfg(any(feature="compiler",test))]
pub(crate) use names::with_stack;
#[cfg(any(feature="compiler",test))]
pub use names::holdings;
mod timing;
mod pieces;
mod reply;
mod actor_rows;
pub(crate) use actor_rows::Rows as ActorRows;
mod view;
pub use pieces::Piece;
pub use view::ViewReply;
pub use timing::ScriptTiming;
pub(crate) mod values;
pub use values::FrameActors;
use crate::{Result,sdk::library::Loading};
use std::{collections::{BTreeMap,BTreeSet},sync::{Arc,Mutex,Weak,atomic::{AtomicUsize,Ordering::Relaxed}}};
use psychoscript::{HostCtx, CompiledModule, DisabledClock, DisabledRandom, LiveSession, ProgramOptions, Limits, Root, Runtime, Val};

pub struct Rules {
    /// Gone after an error.
    machine:Option<Machine>,
    crew:Arc<Crew>,
    /// Why the last call has to be made again.
    again:Option<Again>,
    /// Whether a view gets the state of the game in one piece, because it can't read it field by field.
    whole:bool,
    /// The game's states of the last ticks. The next one is written over one that nobody reads any more.
    states:Vec<crate::Lent<serde_json::Value>>,
    pub invocations:u64,
    pub evaluated:u64
}
/// The rules of a run without their VM, which can't go to another thread.
pub struct Resting{crew:Arc<Crew>,invocations:u64,evaluated:u64}
impl Resting{
    pub(crate) fn new(code:&[u8])->Result<Self>{Ok(Self{crew:Crew::of(code)?,invocations:0,evaluated:0})}
    /// With a new VM. It does the same as the old one, since nothing of a run stays in any.
    pub(crate) fn wake(self)->Result<Rules>{
        let Self{crew,invocations,evaluated}=self;
        Ok(Rules{machine:Some(Machine::start(&crew.module)?),crew,again:None,whole:false,states:vec![],invocations,evaluated})
    }
}
/// A VM with a script in it. It stays on its thread.
struct Machine{
    vm:LiveSession,
    entry:Root,
    /// How many rows it has the SDK's functions for.
    places:usize,
    /// Whether it holds only what the next call needs.
    fresh:bool,
    /// Whether it may grow beyond the usual limit. One that was full has such a VM after it.
    large:bool,
}
/// How many arrays, objects and functions a library may make while it loads. The libraries that a
/// call uses may hold twice as many, and it still has room for so many of its own.
const ROOM:usize=psychoscript::DEFAULT_MAX_OBJECTS;
/// The script engine has a limit for the objects and strings in a VM, and clears none away while a
/// script runs. So how many a call can make depends on what the VM still holds of others.
fn full(d:&psychoscript::Diagnostic)->bool{crowded(d).is_some()}
/// Why a call must be made again. What a VM did before may not decide whether a call passes.
#[doc(hidden)]
pub enum Again{
    /// It needs a library that this VM does not have.
    Load(String),
    /// Its VM was full. It has to pass in one that holds nothing else. A call that passes in any
    /// other passes there too, so that VM alone decides.
    Afresh,
}
impl Machine{
    fn start(m:&CompiledModule)->Result<Self>{
        let mut vm=LiveSession::start_boot_only(&runtime(),&ProgramOptions::new()).map_err(error)?;
        let entry=vm.enter(|ctx|{
            let value=ctx.eval_compiled(m).map_err(|e|ctx.format_val(e))?;
            ctx.set_data(Loading::default());
            ctx.root(value).ok_or_else(||"failed to pin gameplay entry point".to_string())
        }).map_err(error)??;
        Ok(Self{vm,entry,places:0,fresh:false,large:false})
    }
    fn has(&self,library:&str)->bool{self.vm.with_data(|l:&Loading|l.tried.contains(library))==Some(true)}
    /// Load a library in an entry of its own.
    fn load(&mut self,name:&str,l:&Limits)->std::result::Result<(),psychoscript::Diagnostic>{
        let Self{vm,entry,..}=self;
        vm.enter_with(l,|c|{
            let name=c.string(name);
            // What it throws, it throws again where the script asks for it.
            if let Some(f)=c.get_root(*entry){let _=c.call(f,Val::undefined(),&[name,Val::bool(false)]);}
        })?;
        vm.with_data_mut(|l:&mut Loading|l.tried.insert(name.into()));
        Ok(())
    }
}
/// What all VMs with the same script share. A script can't leave anything in one for a later call,
/// so any of them can make a call, for any run of the game.
#[doc(hidden)]
pub struct Crew{
    module:CompiledModule,
    digest:String,
    /// Modules whose calls ahead of their turn were for nothing, and for how many passes they stay
    /// in order.
    paused:Mutex<BTreeMap<String,u32>>,
    /// Tests of the object limit set a small one, which takes them less time.
    #[cfg(test)]
    room:AtomicUsize,
}
std::thread_local!{
    /// The VMs that this thread keeps for calls ahead of their turn, and whose they are.
    static HANDS:std::cell::RefCell<Vec<(Weak<Crew>,Machine)>>=const{std::cell::RefCell::new(vec![])};
}
impl Crew{
    fn of(code:&[u8])->Result<Arc<Self>>{
        static CREWS:Mutex<Vec<Weak<Crew>>>=Mutex::new(vec![]);
        let digest=crate::digest(code);
        let mut crews=CREWS.lock().unwrap_or_else(|e|e.into_inner());
        crews.retain(|crew|crew.strong_count()>0);
        if let Some(crew)=crews.iter().filter_map(Weak::upgrade).find(|crew|crew.digest==digest){return Ok(crew)}
        let module=CompiledModule::from_bytes(code).map_err(|e|if from_other_engine(code){OTHER_ENGINE.into()}else{format!("gameplay module: {}",e.message())})?;
        let crew=Arc::new(Self{module,digest,paused:Default::default(),#[cfg(test)]room:AtomicUsize::new(ROOM)});
        crews.push(Arc::downgrade(&crew));
        Ok(crew)
    }
    fn room(&self)->usize{
        #[cfg(test)]
        return self.room.load(Relaxed);
        #[cfg(not(test))]
        ROOM
    }
    /// The limits of an entry. In a large VM there is room for what the libraries may hold, for what
    /// one more or a call makes, and for some objects of the engine's own. A VM must never grow
    /// beyond its limit: a call could use the places that were cleared, also those above it.
    fn limits(&self,steps:u32,large:bool)->Limits{
        let (objects,strings)=(self.room(),2*self.room());
        let more=|n:usize,held:usize|if large{n+held+100_000}else{n};
        Limits{max_steps:Some(steps as u64),max_objects:Some(more(objects,2*objects)),max_strings:Some(more(strings,2*strings)),..limits()}
    }
    /// How many bytes the libraries of a VM may hold. An object takes at least 64 of them, and a
    /// string 16 and as many where it is used.
    fn held(&self)->usize{2*self.room()*psychoscript::OBJECT_BYTES as usize}
    fn too_large(&self)->String{
        format!("the libraries of this call hold more than {} MB. Use fewer or smaller ones in one call, or put numbers into one long array instead of an array or object for each row",self.held()/1_000_000)
    }
    /// The modules that stay in order in this pass.
    pub(crate) fn paused(&self)->BTreeSet<String>{
        let mut paused=self.paused.lock().unwrap_or_else(|e|e.into_inner());
        let now=paused.keys().cloned().collect();
        paused.retain(|_,left|{*left-=1;*left>0});
        now
    }
    pub(crate) fn pause(&self,module:&str){self.paused.lock().unwrap_or_else(|e|e.into_inner()).insert(module.into(),60);}
    fn take(&self)->Option<Machine>{
        HANDS.with_borrow_mut(|hands|{
            hands.retain(|(of,_)|of.strong_count()>0);
            let at=hands.iter().position(|(of,_)|std::ptr::eq(of.as_ptr(),self))?;
            Some(hands.swap_remove(at).1)
        })
    }
    fn keep(self:&Arc<Self>,machine:Machine){HANDS.with_borrow_mut(|hands|hands.push((Arc::downgrade(self),machine)))}
    /// This thread's VM, or a new one.
    pub(crate) fn hand(self:&Arc<Self>)->Hand{
        Hand(Rules{machine:self.take(),crew:self.clone(),again:None,whole:false,states:vec![],invocations:0,evaluated:0})
    }
    /// Start the VMs of `threads` threads, so that the first tick need not.
    fn warm(self:&Arc<Self>,threads:usize){
        let (begun,start)=(AtomicUsize::new(0),std::time::Instant::now());
        crate::parallel::par_map_seated(&vec![();threads],2,||(),|_,()|{
            // A script that fails here fails again in the tick, where it is reported.
            let _=self.hand().0.preflight();
            // Nobody takes the place of a thread that is still waking up.
            begun.fetch_add(1,Relaxed);
            while begun.load(Relaxed)<threads&&start.elapsed()<std::time::Duration::from_millis(20){std::thread::yield_now()}
        });
    }
}
/// A thread's own VM for calls ahead of their turn. The thread keeps it for the next tick.
pub(crate) struct Hand(Rules);
impl OrderPolicy for Hand{
    fn call(&mut self,frame:&dyn CallFrame,budget:u32,clock:Option<fn()->f64>,sample:&mut Option<ScriptTiming>)->Result<serde_json::Value>{
        if self.0.machine.is_none(){self.0.machine=Some(Machine::start(&self.0.crew.module)?);}
        self.0.call(frame,budget,clock,sample)
    }
    fn again(&mut self)->Option<Again>{self.0.again()}
    fn load(&mut self,libraries:&[String],steps:u32,afresh:bool)->Result<()>{self.0.load(libraries,steps,afresh)}
}
impl Drop for Hand{
    fn drop(&mut self){if let Some(machine)=self.0.machine.take(){self.0.crew.keep(machine)}}
}
fn error(d:psychoscript::Diagnostic)->String{
    let at=d.location.map_or_else(String::new,|(line,column)|format!(" at {line}:{column}"));
    let says=match crowded(&d){
        Some((things,millions))=>format!("This call made too many {things}. It has room for {millions} million of its own, and what it no longer uses counts until it ends. Make fewer, use them again, or spread the work over several ticks."),
        None=>d.message_lossy().into(),
    };
    format!("{}{at}: {says}",d.kind)
}
/// What there are too many of in a VM that is full, and how many millions a call or a library may
/// make in any case. The script engine's own words name a setting that a game does not have.
fn crowded(d:&psychoscript::Diagnostic)->Option<(&'static str,usize)>{
    use psychoscript::DiagnosticKind::*;
    match d.kind{
        ObjectLimitExceeded=>Some(("arrays, objects and functions",ROOM/1_000_000)),
        StringLimitExceeded=>Some(("strings",2*ROOM/1_000_000)),
        _=>None,
    }
}
/// How deep values may nest on their way into a script and out of it. The reader of
/// saved state stops at 128 levels, and the state and the tools around a script's
/// value take some of them.
pub const MAX_NESTING:usize=100;
pub const MAX_USER_GAMEPLAY_BYTES:usize=4*1024*1024;
pub const MAX_COOKED_GAMEPLAY_BYTES:usize=4*1024*1024+32*1024;
fn limits()->Limits {Limits{max_output_bytes:None,max_result_bytes:None,max_heap_bytes:None,max_steps:Some(100_000_000),max_source_bytes:Some(usize::MAX),max_value_depth:Some(256),..Default::default()}}
fn runtime()->Runtime{Runtime::make().globals(|_|[("__engineTelemetry",crate::sdk::metrics::host()),("__engineScene",crate::sdk::scene::host()),("__engineWorld",crate::sdk::world_view::host()),("__engineFreeze",crate::sdk::library::freeze_host()),("__engineMissing",crate::sdk::library::missing_host()),("__engineUiRead",view::read_host()),("__engineUiWrite",view::write_host())]).limits(limits()).clock(DisabledClock::new("Use the supplied tick")).random(DisabledRandom::new("Gameplay randomness must come from the world"))}

/// What opening a module gives that another version of the script engine compiled.
pub const OTHER_ENGINE:&str="the scripts of this game were compiled by another version of the engine. Build the game again with this one";
/// Which modules this program runs: the id in their header, as text. Every player holds it, so that
/// the engine finds it in the file of one without starting it. A new version of the script engine
/// may need a new one. The test `a_player_names_the_modules_it_runs` says which.
pub const SCRIPT_MARK:&str="pe-script-modules:e10c610b0bf43609";
/// Whether another version of the script engine compiled this module. No other can run it.
pub fn from_other_engine(code:&[u8])->bool{
    // Nothing else in a player would keep the mark in it.
    std::hint::black_box(SCRIPT_MARK);
    // The version is checked before the rest, so the header is enough.
    CompiledModule::from_bytes(code.get(..24).unwrap_or(code)).is_err_and(|e|["different build","format version"].iter().any(|s|e.message().contains(s)))
}

#[cfg(any(feature="compiler",test))]
pub fn cook_rules(script:&(impl Source+?Sized))->Result<Vec<u8>>{
    let text=script.text();
    // One new lexical scope per call. No persistent private closure state across ticks.
    let cache_calls=crate::sdk::library::verify_cooked_cache_calls(text);
    let lib_prelude=if cache_calls!=Ok(false){
        "const __engineLibrary=(()=>{const c=Object.create(null),p=Object.create(null);return (k,f)=>{if(Object.hasOwn(c,k))return p[k]?{...c[k]}:c[k];if(__engineMissing(k))throw new Error(\"library \"+k+\" is not loaded\");const v=__engineFreeze(f());c[k]=v;const plain=!!v&&typeof v===\"object\"&&!Array.isArray(v)&&Object.getPrototypeOf(v)===Object.prototype&&Object.keys(v).length<=256;p[k]=plain;return plain?{...v}:v}})();\n"
    }else{""};
    // The functions that the SDK gives to scripts, kept between calls.
    let (kit,reserve)=if text.contains("__engineKit.run("){
        (include_str!("sdk/kit.psy"),"      if (typeof input === \"number\") return __engineKit.reserve(input);\n")
    }else{("","")};
    let load=if !kit.is_empty()&&!lib_prelude.is_empty(){
        "      if (typeof input === \"string\") { __engineKit.drop(); api.library(input); return true; }\n"
    }else{""};
    let head=format!(r#"{lib_prelude}{}{kit}return function(input, frame) {{
{reserve}      const api = (() => {{
"#,names::lock_builtins(text));
    let wrapped=format!(r#"{head}{text}
      }})();
{load}      if (frame) {{
        if (!input.rows) {{
          const cursors=input.soundCursors||{{}};
          delete input.soundCursors;
          input.soundCursor=id=>typeof id==="string"&&cursors[id]?.instance===id?structuredClone(cursors[id]):null;
        }}
        return api.step(input);
      }}
      if (typeof api.step !== "function") throw new Error("Provide step");
      return true;
    }}"#);
    // Compiling runs nothing. It also refuses source nested too deeply to parse again.
    let module=runtime().compile_module(&wrapped,"orders.psy").map_err(|e|names::compile_error(script,&wrapped,head.len(),e))?;
    cache_calls.map_err(|at|names::refused(script,at,"__engineLibrary"))?;
    names::check(script,&wrapped,head.len())?;
    let bytes=module.to_bytes_stripped();
    let mut host=Rules::new(&bytes)?;
    host.preflight()?;
    Ok(bytes)
}
impl Rules{
    pub fn new(code:&[u8])->Result<Self>{
        Resting::new(code)?.wake()
    }
    pub(crate) fn crew(&self)->Arc<Crew>{self.crew.clone()}
    /// The rules of `crew` with the VM of this thread, or a new one. `keep` leaves it for the next.
    pub(crate) fn of_thread(crew:Arc<Crew>)->Self{
        let machine=crew.take().or_else(||Machine::start(&crew.module).ok());
        Self{machine,crew,again:None,whole:false,states:vec![],invocations:0,evaluated:0}
    }
    pub(crate) fn keep(mut self){if let Some(machine)=self.machine.take(){self.crew.keep(machine)}}
    fn vm(&mut self)->Result<&mut LiveSession>{
        self.machine.as_mut().map(|m|&mut m.vm).ok_or("invalidated gameplay VM, restore a committed checkpoint".into())
    }
    /// As `preflight`, for the VMs of the other threads that `calls` in one tick would use.
    pub(crate) fn warm(&mut self,calls:usize)->Result<()>{
        let threads=crate::parallel::worker_count(calls,crate::sdk::SDK_CALL_PARALLEL_THRESHOLD);
        if threads>1&&let Some(crew)=self.lend(){
            crew.warm(threads);
            self.reclaim()?;
        }
        Ok(())
    }
    /// Prime bytecode and lazy host-call stubs outside the first frame. Use the same
    /// tick-zero preflight accepted by the compiler, without executing a live gameplay step.
    pub fn preflight(&mut self)->Result<()>{
        self.enter(&limits(),|c,entry|->Result<()>{
            let f=c.get_root(entry).ok_or("missing rule module")?;
            let reply=c.call(f,Val::undefined(),&[Val::undefined(),Val::bool(false)]).map_err(|e|c.format_val(e))?;
            if reply.as_bool()!=Some(true){return Err("invalid gameplay preflight result".into())}
            Ok(())
        })?;
        self.vm()?.collect_garbage();
        self.invocations=0;self.evaluated=0;Ok(())
    }
    pub fn heap_bytes(&self)->usize{self.machine.as_ref().map_or(0,|m|m.vm.heap_bytes())}
    /// Shared VM snapshot for developer tools. The runtime estimates live
    /// reachability and backing capacity using different memory models.
    pub fn memory_estimate(&self)->Option<serde_json::Value>{
        let vm=&self.machine.as_ref()?.vm;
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
    fn apart(&mut self,on:bool){
        if let Some(m)=&mut self.machine{m.vm.with_data_mut(|l:&mut Loading|l.apart=on);}
    }
    pub(crate) fn invalidate(&mut self){self.machine=None;}
    pub(crate) fn rest(self)->Resting{Resting{crew:self.crew,invocations:self.invocations,evaluated:self.evaluated}}
    fn limits(&self,steps:u32)->Limits{self.crew.limits(steps,self.machine.as_ref().is_some_and(|m|m.large))}
    /// Make a call. Without the SDK nothing outside the VM has to be put back if it must be made again.
    fn transfer<T>(&mut self,frame:&dyn CallFrame,budget:u32,clock:Option<fn()->f64>,sample:&mut Option<ScriptTiming>,
        read:impl for<'a> Fn(&mut HostCtx<'a>,Val<'a>)->Result<T>)->Result<T>{
        let answer=self.attempt(frame,budget,clock,sample,&read);
        if !matches!(self.again.take(),Some(Again::Afresh)){return answer}
        self.load(&[],0,true)?;
        self.attempt(frame,budget,clock,sample,&read)
    }
    // A thrown exception and a hard interpreter limit must both retire the
    // session. Only replay or reset may create a successor from trusted code.
    fn enter<T>(&mut self,limits:&Limits,f:impl FnOnce(&mut HostCtx<'_>,Root)->Result<T>)->Result<T>{
        let Machine{vm,entry,fresh,..}=self.machine.as_mut().ok_or("invalidated gameplay VM, restore a committed checkpoint")?;
        let result=vm.enter_with(limits,|c|f(c,*entry));
        let missing=vm.with_data_mut(|l:&mut Loading|l.missing.take()).flatten();
        let intact=missing.is_some()&&!vm.is_fatal();
        let full=!*fresh&&result.as_ref().is_err_and(full);
        self.again=missing.map(Again::Load).or(full.then_some(Again::Afresh));
        let result=result.map_err(error).and_then(|r|r);
        if result.is_err()&&!intact{self.invalidate()}
        result
    }
}
#[cfg(test)]
impl Rules{
    /// How many objects a library of this script may make.
    pub(crate) fn set_room(&mut self,objects:usize){self.crew.room.store(objects,Relaxed)}
    /// The VMs of all threads for this script, and the bytes that they take together.
    pub(crate) fn crew_memory(&mut self)->[u64;2]{
        let crew=self.lend().unwrap();
        let (begun,start)=(AtomicUsize::new(0),std::time::Instant::now());
        let seen=Mutex::new(BTreeMap::new());
        crate::parallel::par_map_seated(&[();16],2,||(),|_,()|{
            if let Some(machine)=crew.take(){
                seen.lock().unwrap().insert(format!("{:?}",std::thread::current().id()),machine.vm.allocated_bytes().total() as u64);
                crew.keep(machine);
            }
            begun.fetch_add(1,Relaxed);
            while begun.load(Relaxed)<16&&start.elapsed()<std::time::Duration::from_millis(200){std::thread::yield_now()}
        });
        self.reclaim().unwrap();
        let seen=seen.into_inner().unwrap();
        [seen.len() as u64,seen.values().sum()]
    }
    pub(crate) fn in_script(&mut self,f:impl FnOnce(&mut HostCtx<'_>)->Result<()>){self.enter(&limits(),|c,_|f(c)).unwrap()}
}
/// What a call hands to its script.
#[doc(hidden)]
pub trait CallFrame{
    /// How many owners the call is for, if it comes from the SDK.
    fn rows(&self)->Option<usize>;
    fn owns(&self,id:&str)->bool;
    fn write<'a>(&self,c:&mut HostCtx<'a>)->Result<Val<'a>>;
    fn json(&self)->Result<serde_json::Value>;
    /// The state of the game, in the call that returns the next one.
    fn state(&self)->Option<&crate::Lent<serde_json::Value>>{None}
}
impl CallFrame for serde_json::Value{
    fn rows(&self)->Option<usize>{self["rows"].as_array().map(Vec::len)}
    fn owns(&self,id:&str)->bool{self["rows"].as_array().is_some_and(|rows|rows.iter().any(|r|r["owner"]==id))}
    fn write<'a>(&self,c:&mut HostCtx<'a>)->Result<Val<'a>>{component(c,self,0)}
    fn json(&self)->Result<serde_json::Value>{Ok(self.clone())}
}
/// A frame whose empty `actors` and `contacts` are written from the world.
struct WithActors<'f>(&'f serde_json::Value,&'f dyn FrameActors);
impl CallFrame for WithActors<'_>{
    fn rows(&self)->Option<usize>{self.0.rows()}
    fn owns(&self,id:&str)->bool{self.0.owns(id)}
    fn write<'a>(&self,c:&mut HostCtx<'a>)->Result<Val<'a>>{
        let serde_json::Value::Object(fields)=self.0 else{return self.0.write(c)};
        let arg=c.object_with_capacity(fields.len());
        for (key,value) in fields{
            let v=match key.as_str(){
                "actors"=>self.1.write(c,1)?,
                "contacts"=>values::value(c,self.1.contacts(),1)?,
                _=>component(c,value,1)?,
            };
            set(c,arg,key,v)?;
        }
        Ok(arg)
    }
    fn json(&self)->Result<serde_json::Value>{
        let mut frame=self.0.clone();
        frame["actors"]=self.1.json()?;
        frame["contacts"]=serde_json::json!(self.1.contacts());
        Ok(frame)
    }
}
/// Common boundary for the real rule module and a native reference implementation in tests.
pub trait OrderPolicy{
    fn retained(&self)->usize{0}
    /// What other threads need to make calls to the same script. The VM of this one goes along,
    /// until `reclaim`.
    #[doc(hidden)]
    fn lend(&mut self)->Option<Arc<Crew>>{None}
    /// Take the VM back.
    #[doc(hidden)]
    fn reclaim(&mut self)->Result<()>{Ok(())}
    /// Count a call that another VM made.
    #[doc(hidden)]
    fn credit(&mut self){}
    /// Whether the last call has to be made again. What it returned counts for nothing then.
    #[doc(hidden)]
    fn again(&mut self)->Option<Again>{None}
    /// Load the libraries that the VM does not have, each within so many steps. `afresh` starts
    /// with a new VM, which then holds nothing else.
    #[doc(hidden)]
    fn load(&mut self,_libraries:&[String],_steps:u32,_afresh:bool)->Result<()>{Ok(())}
    fn timed_frame(&mut self,view:&serde_json::Value,budget:u32,_clock:fn()->f64,_sample:&mut Option<ScriptTiming>)->Result<serde_json::Value>{
        self.bounded(view,budget)
    }
    fn bounded(&mut self,view:&serde_json::Value,_budget:u32)->Result<serde_json::Value>{self.frame(view)}
    /// The same for a frame that need not become JSON.
    #[doc(hidden)]
    fn call(&mut self,frame:&dyn CallFrame,budget:u32,clock:Option<fn()->f64>,sample:&mut Option<ScriptTiming>)->Result<serde_json::Value>{
        let view=frame.json()?;
        match clock{Some(now)=>self.timed_frame(&view,budget,now,sample),None=>self.bounded(&view,budget)}
    }
    fn frame(&mut self,_frame:&serde_json::Value)->Result<serde_json::Value>{Err("no gameplay runner".into())}
    fn frame_with_scale(&mut self,frame:&serde_json::Value,_scale:u32)->Result<serde_json::Value>{self.frame(frame)}
    /// A frame whose empty `actors` and `contacts` are filled in here.
    #[doc(hidden)]
    fn frame_with_actors(&mut self,mut frame:serde_json::Value,actors:&dyn FrameActors,scale:u32)->Result<serde_json::Value>{
        frame["actors"]=actors.json()?;
        frame["contacts"]=serde_json::json!(actors.contacts());
        self.frame_with_scale(&frame,scale)
    }
    /// The same, with the reply as a `T`. `json` reads one that comes as JSON.
    #[doc(hidden)]
    fn step_with_actors<T:serde::de::DeserializeOwned>(&mut self,frame:serde_json::Value,actors:&dyn FrameActors,scale:u32,json:fn(serde_json::Value)->Result<T>)->Result<T>{
        json(self.frame_with_actors(frame,actors,scale)?)
    }
}
pub(crate) fn set<'a>(c:&mut HostCtx<'a>,o:Val<'a>,key:&str,v:Val<'a>)->Result<()>{
    c.set(o,key,v).map_err(|e|c.format_val(e))
}
// Keep scalar fields in their caller. Only a list or record needs room for its children.
#[inline(always)]
pub(crate) fn component<'a>(c:&mut HostCtx<'a>,value:&serde_json::Value,depth:usize)->Result<Val<'a>>{
    if depth>MAX_NESTING{return Err(format!("script input is nested deeper than {MAX_NESTING} levels"))}
    use serde_json::Value;
    Ok(match value{
        Value::Null=>Val::null(),Value::Bool(b)=>Val::bool(*b),
        Value::Number(n)=>Val::num(n.as_f64().ok_or("component number out of range")?),
        Value::String(s)=>c.string(s),
        Value::Array(_)|Value::Object(_)=>return container(c,value,depth),
    })
}
#[inline(never)]
fn container<'a>(c:&mut HostCtx<'a>,value:&serde_json::Value,depth:usize)->Result<Val<'a>>{
    use serde_json::Value;
    Ok(match value{
        Value::Array(list)=>{
            let mut few=[Val::undefined();FEW];
            let mut many=vec![];
            for (v,to) in list.iter().zip(room(&mut few,&mut many,list.len())){*to=component(c,v,depth+1)?}
            c.array(if many.is_empty(){&few[..list.len()]}else{&many})
        }
        Value::Object(fields)=>{
            let mut few=[("",Val::undefined());FEW];
            let mut many=vec![];
            for ((key,value),to) in fields.iter().zip(room(&mut few,&mut many,fields.len())){
                if key=="__proto__"{return Err("invalid component key".into())}
                *to=(key,component(c,value,depth+1)?);
            }
            c.object_from(if many.is_empty(){&few[..fields.len()]}else{&many})
        }
        _=>unreachable!("a scalar has no children"),
    })
}
/// Lists and objects of up to this many values need no memory of their own on their way into a script.
const FEW:usize=16;
fn room<'a,T:Copy>(few:&'a mut [T;FEW],many:&'a mut Vec<T>,n:usize)->&'a mut [T]{
    if n<=FEW{return few}
    *many=vec![few[0];n];
    many
}
impl OrderPolicy for Rules{
    fn lend(&mut self)->Option<Arc<Crew>>{
        self.crew.keep(self.machine.take()?);
        Some(self.crew.clone())
    }
    fn reclaim(&mut self)->Result<()>{
        // A call that failed took its VM with it. It is made again in order, and needs one.
        let machine=match self.crew.take(){Some(m)=>m,None=>Machine::start(&self.crew.module)?};
        self.machine=Some(machine);
        Ok(())
    }
    fn credit(&mut self){self.invocations+=1;self.evaluated+=1;}
    fn frame(&mut self,frame:&serde_json::Value)->Result<serde_json::Value>{self.update(frame,250_000)}
    fn frame_with_scale(&mut self,frame:&serde_json::Value,scale:u32)->Result<serde_json::Value>{
        let s=scale.clamp(1,64);
        self.transfer(frame,250_000u32.saturating_mul(s),None,&mut None,whole)
    }
    fn frame_with_actors(&mut self,frame:serde_json::Value,actors:&dyn FrameActors,scale:u32)->Result<serde_json::Value>{
        self.transfer(&WithActors(&frame,actors),250_000u32.saturating_mul(scale.clamp(1,64)),None,&mut None,whole)
    }
    fn step_with_actors<T:serde::de::DeserializeOwned>(&mut self,frame:serde_json::Value,actors:&dyn FrameActors,scale:u32,json:fn(serde_json::Value)->Result<T>)->Result<T>{
        let budget=250_000u32.saturating_mul(scale.clamp(1,64));
        // A reply that cannot be read directly is JSON first, which says what is wrong with it.
        let answer=self.transfer(&WithActors(&frame,actors),budget,None,&mut None,|c,v|match reply::read(c,v){
            Some(made)=>Ok(Ok(made)),
            None=>whole(c,v).map(Err),
        })?;
        answer.or_else(json)
    }
    fn retained(&self)->usize{self.heap_bytes()}
    fn again(&mut self)->Option<Again>{self.again.take()}
    fn load(&mut self,libraries:&[String],steps:u32,afresh:bool)->Result<()>{
        // The call may have caught the error and run out of steps.
        let mut machine=match self.machine.take().filter(|_|!afresh){Some(m)=>m,None=>Machine::start(&self.crew.module)?};
        let failed=|name:&str,e|match crowded(&e){
            Some((things,millions))=>format!("library {name} did not load: {}: It made too many {things}. A library may make {millions} million while it loads, and what it no longer uses counts as well. Make fewer, or split it into several libraries.",e.kind),
            None=>format!("library {name} did not load: {}",error(e)),
        };
        machine.large|=afresh;
        let l=self.crew.limits(steps,machine.large);
        for name in libraries{
            if machine.has(name){continue}
            // A library has to load within the usual limit. A large VM can't tell, and one that is
            // full can't either. So it shows that in a VM of its own. For a new VM all have shown it.
            let alone=||->Result<()>{Machine::start(&self.crew.module)?.load(name,&self.crew.limits(steps,false)).map_err(|e|failed(name,e))};
            if machine.large&&!afresh{alone()?}
            if afresh{machine.vm.collect_garbage()}
            let Err(e)=machine.load(name,&l)else{continue};
            if !full(&e){return Err(failed(name,e))}
            // Each has shown that it fits alone, so there are too many of them.
            if afresh{return Err(self.crew.too_large())}
            if !machine.large{alone()?}
            return self.load(libraries,steps,true)
        }
        if machine.vm.heap_bytes()>self.crew.held(){
            if !afresh{return self.load(libraries,steps,true)}
            return Err(self.crew.too_large())
        }
        machine.fresh=afresh;
        self.machine=Some(machine);
        Ok(())
    }
    fn timed_frame(&mut self,view:&serde_json::Value,budget:u32,clock:fn()->f64,sample:&mut Option<ScriptTiming>)->Result<serde_json::Value>{
        self.transfer(view,budget,Some(clock),sample,whole)
    }
    fn call(&mut self,frame:&dyn CallFrame,budget:u32,clock:Option<fn()->f64>,sample:&mut Option<ScriptTiming>)->Result<serde_json::Value>{
        self.apart(true);
        let state=frame.state();
        let last=std::cell::Cell::new(state.and_then(|_|self.unread()));
        let answer=self.attempt(frame,budget,clock,sample,&|c,v|{
            let mut out=last.take().map_or(serde_json::Value::Null,reply_with);
            let mut room=usize::MAX;
            let mut read=Detach::new(&mut room,OVERFLOW);
            read.direct=state.is_some()&&crate::sdk::scene::direct_actors();
            read.write(c,v,0,None,&mut out)?;
            Ok(out)
        });
        self.apart(false);
        if let Some(state)=state{
            if self.states.len()==STATES{self.states.remove(0);}
            self.states.push(state.clone());
        }
        answer
    }
    fn bounded(&mut self,view:&serde_json::Value,budget:u32)->Result<serde_json::Value>{self.update(view,budget)}
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn compiled_module_bounded(){
  let code=cook_rules("return { step(f) { return { n: (f.n || 0) + 1 }; } }").unwrap();
  // What another script engine compiled is told apart from what is damaged.
  let with=|at:usize|{let mut code=code.clone();code[at]^=1;code};
  assert!(!from_other_engine(&code)&&!from_other_engine(b"psbc"));
  for at in [4,8]{assert!(from_other_engine(&with(at)));assert_eq!(Rules::new(&with(at)).err().unwrap(),OTHER_ENGINE);}
  let damaged=with(code.len()-1);
  assert!(!from_other_engine(&damaged)&&Rules::new(&damaged).err().unwrap().starts_with("gameplay module: "));
  let mut rules=Rules::new(&code).unwrap();
  for i in 0..120{
   let v=rules.frame(&serde_json::json!({"n":i})).unwrap();
   assert_eq!(v["n"],i+1);
  }
  assert!(cook_rules("return { orders(b) { return b; } }").is_err());
  assert!(cook_rules("while (true) {} return { step() {} }").is_err());
  assert!(cook_rules("return Date.now()").is_err());
  let hung=cook_rules("return { step() { while (true) {} } }").unwrap();
  assert!(Rules::new(&hung).unwrap().frame(&serde_json::json!({})).is_err());
 }
 #[test] fn a_player_names_the_modules_it_runs(){
  let code=cook_rules("return { step(f) { return {}; } }").unwrap();
  let mark=format!("pe-script-modules:{:016x}",u64::from_le_bytes(code[8..16].try_into().unwrap()));
  assert_eq!(SCRIPT_MARK,mark,"the script engine is another version. Set SCRIPT_MARK in crates/world/src/rules.rs to {mark}");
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
  for v in &samples{
   let n=v.to_string().len();
   assert_eq!(crate::json_byte_len(v),n);
   assert!(!crate::json_longer(v,n)&&crate::json_longer(v,n-1));
  }
 }
 #[test] fn what_a_script_may_return_can_go_back_in_and_into_a_save(){
  for sdk in [false,true]{
   let mut p=crate::fixtures::example();
   p.game.play=Some(serde_json::from_value(if sdk{serde_json::json!({"sdk":{"version":1}})}else{serde_json::json!({})}).unwrap());
   p.game.terrain=Some(crate::Terrain::default());
   p.kits.clear();p.game.requirements.clear();
   p.scene=serde_json::from_value(serde_json::json!({"schema":1,"scene":p.game.scene,"entities":[
    {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}}]})).unwrap();
   // The SDK returns the state as `results[0].state`, a bare script as `state`.
   let around=if sdk{3}else{1};
   let mut run=|levels:usize|{
    let src=format!("return {{step(f){{if(f.tick>1)return {{state:f.state}};let v=1;for(let i=1;i<{levels};i++)v=i%2?[v]:{{v}};return {{state:{{v}}}}}}}}");
    p.scripts.insert(p.game.rules.clone(),src.clone());
    let code=cook_rules(&crate::sdk::link(&p,&src).unwrap()).unwrap();
    let mut run=crate::Run::new(&p,&code,1,0).unwrap();
    run.advance(3)?;
    let mut later=crate::Run::new(&p,&code,1,0).unwrap();
    later.resume(&run.saved()?)?;
    assert_eq!(later.state.digest(),run.state.digest());
    run.restore(&run.recording())?;
    later.advance(1)
   };
   run(40).unwrap();
   run(MAX_NESTING-around).unwrap();
   // One level more is refused by the tick that returns it.
   let e=run(MAX_NESTING-around+1).unwrap_err();
   assert!(e.contains("tick 1 stopped")&&e.contains("nested deeper than 100 levels at "),"{e}");
  }
 }
 #[test] fn a_tree_read_against_the_last_one_is_the_tree(){
  use serde_json::json;
  let code=cook_rules("return {step(u){return {tree:u.tree.map(f=>typeof f==='string'?[undefined,()=>1,NaN,{tag:'text',props:{at:Infinity}},{tag:'text',children:[[()=>1]]}][+f]:f),state:{},local:{},commands:[],windows:{}}}}").unwrap();
  let mut rules=Rules::new(&code).unwrap();
  let element=|n:f64,text:&str|json!({"tag":"button","props":{"id":"a","n":n,"list":[1,2.5,[true,null]],"10":1,"2":{"x":n}},"text":text,"source":"f:1:2",
   "children":[{"tag":"text","props":{},"text":"in","children":[]},{"tag":"panel","props":{"n":n},"children":[{"tag":"text","props":{},"text":text,"runs":["a",{"tag":"span","text":text}],"children":[]}]}]});
  let trees=[
   json!([element(1.,"one")]),json!([element(1.,"one")]),json!([element(0.1234567891234,"one")]),json!([element(0.1234567891234,"two")]),
   json!([element(-0.,"two")]),json!([element(3.,"two"),null,false]),json!([null,element(3.,"two")]),json!([7,[1],{"tag":"text","extra":1}]),
   json!([{"tag":"text"},{"props":{}},{"tag":3,"text":4,"source":5,"children":{"a":1}},{}]),json!([{"tag":"text","props":null,"runs":null,"text":null}]),
   json!([{"tag":"text","props":{"a":1,"b":2}}]),json!([{"tag":"text","props":{"b":2,"a":1}}]),json!([{"tag":"text","props":{"b":2}}]),json!([]),
  ];
  let mut last:Vec<std::rc::Rc<Piece>>=vec![];
  for (i,tree) in trees.iter().enumerate(){
   let ui=json!({"tree":tree}).as_object().unwrap().clone();
   let whole=rules.frame(&json!(ui)).unwrap();
   let (reply,_)=rules.show(ui,None,&last,false,1_000_000).unwrap();
   let now=reply.tree.unwrap();
   assert_eq!(now,whole["tree"].as_array().unwrap().iter().map(|v|std::rc::Rc::new(Piece::of(v))).collect::<Vec<_>>(),"{tree}");
   if i==1{assert!(std::rc::Rc::ptr_eq(&now[0],&last[0]))}
   // Another number leaves the child without one as it is.
   if i==2{assert!(!std::rc::Rc::ptr_eq(&now[0],&last[0])&&std::rc::Rc::ptr_eq(&now[0].children[0],&last[0].children[0]))}
   last=now;
  }
  // What is no value stops both with the same words.
  for i in 0..5{
   let ui=json!({"tree":[i.to_string()]}).as_object().unwrap().clone();
   let errors=[Rules::new(&code).unwrap().frame(&json!(ui)).unwrap_err(),Rules::new(&code).unwrap().show(ui,None,&last,false,1_000_000).unwrap_err()];
   assert_eq!(errors[0],errors[1]);
  }
 }
 #[test] fn a_value_written_over_another_is_the_value(){
  use serde_json::json;
  let of=|values:&[serde_json::Value]|{
   let mut rules=Rules::new(&cook_rules("return {step(){}}").unwrap()).unwrap();
   rules.in_script(|c|{
    for old in values{for new in values{
     let v=component(c,new,0)?;
     let mut out=old.clone();
     let mut room=usize::MAX;
     let mut detach=Detach::new(&mut room,OVERFLOW);
     detach.write(c,v,0,None,&mut out)?;
     assert!(detach.scratch.is_empty()&&detach.names.is_empty());
     let left=std::mem::replace(detach.allowance,usize::MAX);
     // The same as text too, so in the same order, and as large for the limit.
     assert_eq!(out.to_string(),new.to_string(),"over {old}");
     assert_eq!(detach.value(c,v,0,None)?.to_string(),new.to_string());
     assert_eq!(left,*detach.allowance);
    }}
    Ok(())
   });
  };
  of(&[
   json!(null),json!(true),json!(7),json!(0.25),json!("text"),json!(""),json!([]),json!({}),
   json!([-1,0.25,9007199254740991_i64]),json!([0.125,-9007199254740991_i64,-0.75]),
   json!([1,"a",[2,3],{"n":1}]),json!([1,"b",[2],{"n":2,"m":3},5]),json!((0..200).collect::<Vec<_>>()),json!([{"n":[1]},[],"x"]),
   json!({"a":1,"b":[1,2],"c":{"d":"e"}}),json!({"a":2,"b":[3,2,1],"c":{"d":"f"}}),json!({"b":[1],"a":1,"c":{"d":4}}),
   json!({"a":1,"c":{"d":"e","f":{}}}),json!({"a":1,"b":[1,2],"c":{"d":"e"},"z":0}),json!({"z":{"a":1},"a":"long enough to need more room"}),
  ]);
  // The states of a run, each written over one from some ticks before.
  let code=cook_rules("return {step(f){const s=f.rows[0].state;s.n++;s.list.push({at:s.n/3,id:'i'+s.n});if(s.n%3===0)s.list.shift();if(s.n%7===0){delete s.byId['k'+(s.n-7)];s.byId['k'+s.n]=[s.n]}if(s.n===50)throw 'stop';return {output:{n:s.n},results:[{owner:'world',state:s}]}}}").unwrap();
  let run=|reuse:bool|{
   struct Turn(crate::Lent<serde_json::Value>,bool);
   impl CallFrame for Turn{
    fn rows(&self)->Option<usize>{None}
    fn owns(&self,_:&str)->bool{false}
    fn write<'a>(&self,c:&mut HostCtx<'a>)->Result<Val<'a>>{component(c,&serde_json::json!({"rows":[{"state":*self.0}]}),0)}
    fn json(&self)->Result<serde_json::Value>{unreachable!()}
    fn state(&self)->Option<&crate::Lent<serde_json::Value>>{self.1.then_some(&self.0)}
   }
   let mut rules=Rules::new(&code).unwrap();
   let mut state=crate::Lent::from(json!({"n":0,"list":[],"byId":{}}));
   let (mut seen,mut held)=(vec![],vec![]);
   for tick in 1..50{
    let mut reply=rules.call(&Turn(state.clone(),reuse),250_000,None,&mut None).unwrap();
    assert_eq!(reply["output"]["n"],tick);
    if tick%5==0{held.push((state.clone(),state.to_string()))}
    state=reply["results"][0]["state"].take().into();
    seen.push(state.to_string());
   }
   assert_eq!(rules.states.len(),if reuse{STATES}else{0});
   assert!(rules.call(&Turn(state.clone(),reuse),250_000,None,&mut None).is_err());
   // Nobody else's copy has changed.
   for (state,text) in held{assert_eq!(state.to_string(),text)}
   assert_eq!(state.to_string(),*seen.last().unwrap());
   seen
  };
  assert_eq!(run(true),run(false));
 }
 #[test] fn replacing_lists_preserves_the_budget_and_error_path(){
  use serde_json::{Value,json};
  let mut rules=Rules::new(&cook_rules("return {step(){}}").unwrap()).unwrap();
  rules.in_script(|c|{
   let mut out=Value::Null;
   for n in [FEW,FEW-1,FEW+1,99,0,FEW]{
    let items=(0..n).map(|i|json!({"i":i,"text":"θ 🌐","values":[null,true,-2,0.25]})).collect::<Vec<_>>();
    let input=json!({"items":items,"tail":["ä"]});
    let v=component(c,&input,0)?;
    let mut room=usize::MAX;
    Detach::new(&mut room,OVERFLOW).write(c,v,0,None,&mut out)?;
    assert_eq!(out.to_string(),input.to_string());
    let used=usize::MAX-room;
    let mut room=used;
    Detach::new(&mut room,OVERFLOW).write(c,v,0,None,&mut out)?;
    assert_eq!(room,0);
    assert_eq!(out.to_string(),input.to_string());
    let mut short=used-1;
    let message=Detach::new(&mut short,OVERFLOW).write(c,v,0,None,&mut out).unwrap_err();
    assert_eq!(message,"gameplay result overflow at tail[0]");
    assert_eq!(short,1);
   }
   let v=c.array(&[Val::num(2.),Val::num(f64::NAN)]);
   let mut room=usize::MAX;
   let message=Detach::new(&mut room,OVERFLOW).write(c,v,0,None,&mut out).unwrap_err();
   assert_eq!(message,"invalid gameplay number at [1]");
   Ok(())
  });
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

  let ok_len=cook_rules("return {step(){const o={};for(let i=0;i<4097;i++)o['k'+i]=1;return o}}").unwrap();
  assert_eq!(Rules::new(&ok_len).unwrap().frame(&serde_json::json!({})).unwrap().as_object().unwrap().len(),4097);

  let bad_len=cook_rules("return {step(){const o={};for(let i=0;i<65537;i++)o['k'+i]=1;return o}}").unwrap();
  let err=Rules::new(&bad_len).unwrap().frame(&serde_json::json!({})).unwrap_err();
  assert!(err.contains("oversized gameplay record"),"{err}");

  let long_key=format!("return {{step(){{return {{'{}':1}}}}}}","a".repeat(129));
  let bad_key=cook_rules(&long_key).unwrap();
  let err=Rules::new(&bad_key).unwrap().frame(&serde_json::json!({})).unwrap_err();
  assert!(err.contains("invalid result field name"),"{err}");
 }
}
fn whole<'a>(c:&mut HostCtx<'a>,v:Val<'a>)->Result<serde_json::Value>{
    let mut room=usize::MAX;
    detached(c,v,&mut room,0,OVERFLOW)
}
const OVERFLOW:&str="gameplay result overflow";
/// Bound both the result size and nesting depth. Quantization strips the
/// last platform-dependent digits of script trigonometric functions.
pub(crate) fn detached<'a>(c:&mut HostCtx<'a>,v:Val<'a>,allowance:&mut usize,depth:usize,limit:&str)->Result<serde_json::Value>{
    Detach::new(allowance,limit).value(c,v,depth,None)
}

enum PathSeg<'a>{
    Key(&'a str),
    Index(usize),
}
struct PathNode<'a>{
    parent:Option<&'a PathNode<'a>>,
    seg:PathSeg<'a>,
}
impl PathSeg<'_>{
    fn append(&self,out:&mut String){
        use std::fmt::Write;
        match self{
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
}
impl PathNode<'_>{
    fn format_path(&self)->String{
        let mut segs=Vec::new();
        let mut cur=Some(self);
        while let Some(node)=cur{
            segs.push(&node.seg);
            cur=node.parent;
        }
        segs.reverse();
        let mut out=String::new();
        for seg in segs{
            seg.append(&mut out);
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
    direct:bool,
    allowance:&'b mut usize,
    limit:&'b str,
    preserve_f32:bool,
    /// Values awaiting a recursive read. Only a changed suffix needs names of its own.
    scratch:Vec<Val<'a>>,
    names:Vec<String>,
}
impl<'a,'b> Detach<'a,'b>{
    fn new(allowance:&'b mut usize,limit:&'b str)->Self{
        Self{direct:false,allowance,limit,preserve_f32:crate::sdk::scene::preserve_f32(),scratch:Vec::with_capacity(64),names:Vec::new()}
    }
    fn charge(&mut self,size:usize,path:Option<&PathNode<'_>>)->Result<()>{
        *self.allowance=self.allowance.checked_sub(size).ok_or_else(||at_path(self.limit,path))?;
        Ok(())
    }
    fn value(&mut self,c:&mut HostCtx<'a>,v:Val<'a>,depth:usize,path:Option<&PathNode<'_>>)->Result<serde_json::Value>{
        let mut out=serde_json::Value::Null;
        self.write(c,v,depth,path,&mut out)?;
        Ok(out)
    }
    /// Make `out` this value. Names, texts and lists that it already has keep their memory, which is
    /// most of the work for a large state. After an error it holds some of both.
    #[inline(always)]
    fn write(&mut self,c:&mut HostCtx<'a>,v:Val<'a>,depth:usize,path:Option<&PathNode<'_>>,out:&mut serde_json::Value)->Result<()>{
        use serde_json::Value;
        self.charge(8,path)?;
        if depth>MAX_NESTING{return Err(at_path(format!("gameplay result is cyclic or nested deeper than {MAX_NESTING} levels"),path))}
        if let Some(x)=v.as_f64(){
            if !x.is_finite()||x.abs()>9.007199254740991e15{return Err(at_path("invalid gameplay number",path))}
            let y=canonical_number(x,self.preserve_f32);
            let number=if y.fract()==0.{serde_json::Number::from(y as i64)}
                else{serde_json::Number::from_f64(y).expect("finite gameplay number")};
            // Most lists of numbers replace other numbers. Avoid dropping the enclosing value.
            match out{Value::Number(old)=>*old=number,_=>*out=Value::Number(number)}
            return Ok(())
        }
        if let Some(b)=v.as_bool(){*out=Value::Bool(b);return Ok(())}
        if v.is_null(){*out=Value::Null;return Ok(())}
        self.write_heap(c,v,depth,path,out)
    }
    // Keep the record traversal off the stack for every nested list and
    // string. Most lists fit the existing allocation and keep their length.
    #[inline(never)]
    fn list(&mut self,c:&mut HostCtx<'a>,v:Val<'a>,n:usize,depth:usize,path:Option<&PathNode<'_>>,out:&mut serde_json::Value)->Result<()>{
        use serde_json::Value;
        if n>65536{return Err(at_path("oversized gameplay list",path))}
        if !out.is_array(){*out=Value::Array(Vec::with_capacity(n))}
        let Value::Array(list)=out else{unreachable!()};
        if list.len()>n{list.truncate(n)}
        list.reserve(n-list.len());
        for (i,item) in list.iter_mut().enumerate(){
            let field=c.get_index(v,i as u32).map_err(|e|c.format_val(e))?;
            let next=PathNode{parent:path,seg:PathSeg::Index(i)};
            self.write(c,field,depth+1,Some(&next),item)?;
        }
        // Materialize additional items only after their script reads pass.
        for i in list.len()..n{
            let field=c.get_index(v,i as u32).map_err(|e|c.format_val(e))?;
            let next=PathNode{parent:path,seg:PathSeg::Index(i)};
            list.push(self.value(c,field,depth+1,Some(&next))?);
        }
        if list.capacity()/4>n.max(16){list.shrink_to_fit()}
        Ok(())
    }
    #[inline(never)]
    fn write_heap(&mut self,c:&mut HostCtx<'a>,v:Val<'a>,depth:usize,path:Option<&PathNode<'_>>,out:&mut serde_json::Value)->Result<()>{
        use serde_json::Value;
        if let Some(result)=c.with_str(v,|s|{
            self.charge(s.len(),path)?;
            match out{Value::String(old)=>s.clone_into(old),_=>*out=Value::String(s.to_owned())}
            Ok(())
        }){return result}
        if let Some(n)=c.array_len(v){
            return self.list(c,v,n,depth,path,out)
        }
        if self.direct&&depth==2&&let Some(here @ PathNode{seg:PathSeg::Key("actors"),parent:Some(PathNode{seg:PathSeg::Key("output"),parent:None})})=path
            &&c.type_of(v)=="object"{
            // This is the SDK's output.actors, never a similarly named
            // property inside state, a command, a scene query or a UI.
            let rows=ActorRows::read(c,v,self.preserve_f32,self.allowance,self.limit,depth,here)?;
            crate::sdk::scene::actor_rows(rows)?;
            *out=Value::Null;
            return Ok(())
        }
        self.record(c,v,depth,path,out)
    }
    #[inline(never)]
    fn record(&mut self,c:&mut HostCtx<'a>,v:Val<'a>,depth:usize,path:Option<&PathNode<'_>>,out:&mut serde_json::Value)->Result<()>{
        use serde_json::Value;
        if c.type_of(v)!="object"{return Err(at_path(format!("gameplay output contains {}",c.type_of(v)),path))}
        if !out.is_object(){*out=Value::Object(serde_json::Map::new())}
        let Value::Object(old)=out else{unreachable!()};
        let (base,saved)=(self.scratch.len(),self.names.len());
        let mut oversized=false;
        // The first fields often have the names of the old ones, in the same order.
        let mut names=old.keys();
        if let Err(e)=c.for_each_own(v,|k,field|{
            if self.scratch.len()-base>=65_536{
                oversized=true;
                return Err(Val::undefined());
            }
            if self.names.len()!=saved||names.next().is_none_or(|name|name!=k){
                self.names.push(k.to_owned());
            }
            self.scratch.push(field);
            Ok(())
        }){
            self.scratch.truncate(base);
            self.names.truncate(saved);
            if oversized{return Err(at_path("oversized gameplay record",path))}
            return Err(c.format_val(e));
        }
        let end=self.scratch.len();
        let mut field=|this:&mut Self,i:usize,key:&str,out:&mut Value|{
            if key=="__proto__"||key.len()>128{return Err(at_path("invalid result field name",path))}
            this.charge(key.len(),path)?;
            let v=this.scratch[i];
            this.write(c,v,depth+1,Some(&PathNode{parent:path,seg:PathSeg::Key(key)}),out)
        };
        if self.names.len()==saved&&old.len()==end-base{
            let result=old.iter_mut().zip(base..end).try_for_each(|((key,out),i)|field(self,i,key,out));
            self.scratch.truncate(base);
            return result
        }
        let made={
            let old=std::mem::take(old);
            let mut made=serde_json::Map::with_capacity(end-base);
            let changed=end-(self.names.len()-saved);
            let first=changed-base;
            // When even the first name changed, the old map is already the lookup we need.
            let (mut kept,mut rest)=if first==0{
                (Vec::new().into_iter(),old)
            }else{
                let mut before=old.into_iter();
                let kept=before.by_ref().take(first).collect::<Vec<_>>().into_iter();
                (kept,before.collect::<serde_json::Map<_,_>>())
            };
            (base..end).try_for_each(|i|{
                let (key,mut out)=if i<changed{
                    kept.next().expect("the names before the first other one")
                }else{
                    let key=std::mem::take(&mut self.names[saved+(i-changed)]);
                    // A fresh output object has no old fields, even on later ticks.
                    let out=if rest.is_empty(){Value::Null}else{rest.remove(&key).unwrap_or(Value::Null)};
                    (key,out)
                };
                field(self,i,&key,&mut out)?;
                made.insert(key,out);
                Ok::<(),String>(())
            }).map(|()|made)
        };
        self.scratch.truncate(base);
        self.names.truncate(saved);
        *out=Value::Object(made?);
        Ok(())
    }
}
// The linked SDK marks the active callback on its private call object.
// Consult it only on failure and trust only declared handlers and owners
// from this invocation. No game or script state is taken from the marker.
fn failed_hook<'a>(c:&mut HostCtx<'a>,arg:Val<'a>,frame:&dyn CallFrame)->Option<String>{
    let rows=frame.rows()?;
    let value=c.get(arg,"__handler").ok()?;
    let hook=c.text(value)?.into_owned();
    if hook!="step"&&!crate::sdk::HOOKS.contains(&hook.as_str()){return None}
    let binding=c.get(arg,"__binding").ok().and_then(|v|c.text(v).map(|s|s.into_owned()));
    let owner=binding.filter(|id|frame.owns(id));
    Some(match owner{
        Some(id) if rows>1=>format!("handler {hook}, binding {id}"),
        _=>format!("handler {hook}"),
    })
}
/// How many states to wait for. Pictures and the ticks ahead of them still read the newest.
const STATES:usize=4;
/// The reply of the world script around its state, as the SDK returns it.
fn reply_with(state:serde_json::Value)->serde_json::Value{
    use serde_json::{Map,Value};
    let around=|key:&str,v|Value::Object(Map::from_iter([(key.to_owned(),v)]));
    around("results",Value::Array(vec![around("state",state)]))
}
impl Rules{
    fn unread(&mut self)->Option<serde_json::Value>{
        let at=self.states.iter().position(crate::Lent::alone)?;
        Some(self.states.remove(at).into_inner())
    }
    fn update(&mut self,frame:&serde_json::Value,budget:u32)->Result<serde_json::Value>{
        self.transfer(frame,budget,None,&mut None,whole)
    }
    fn attempt<T>(&mut self,frame:&dyn CallFrame,budget:u32,clock:Option<fn()->f64>,sample:&mut Option<ScriptTiming>,
        read:&impl for<'a> Fn(&mut HostCtx<'a>,Val<'a>)->Result<T>)->Result<T>{
        self.reserve(frame.rows().unwrap_or(0))?;
        if let Some(m)=self.machine.as_mut().filter(|m|m.fresh){m.vm.collect_garbage()}
        let l=self.limits(budget);
        let mut hook=None;
        let mut stamps=[0.;6];
        let mut mark=|i:usize|if let Some(now)=clock{stamps[i]=now()};
        mark(0);
        let answer=self.enter(&l,|c,entry|->Result<_>{
            let f=c.get_root(entry).ok_or("missing gameplay module")?;
            mark(1);
            let arg=frame.write(c)?;
            mark(2);
            let reply=c.call(f,Val::undefined(),&[arg,Val::bool(true)]).map_err(|e|{
                hook=failed_hook(c,arg,frame);
                c.format_val(e)
            })?;
            mark(3);
            let value=read(c,reply)?;
            mark(4);
            Ok(value)
        });
        if let Some(m)=&mut self.machine{m.fresh=false}
        let answer=answer.map_err(|e|match hook{Some(site)=>format!("{site}: {e}"),None=>e})?;
        mark(5);
        if clock.is_some(){
            let steps=self.machine.as_ref().and_then(|m|m.vm.last_entry_steps()).unwrap_or(0);
            *sample=Some(ScriptTiming::record(stamps,steps));
        }
        self.invocations+=1;self.evaluated+=1;
        Ok(answer)
    }
    /// Make the SDK's functions for a call with so many rows. Its steps count for no call, so
    /// one takes the same steps whatever this VM ran before.
    fn reserve(&mut self,rows:usize)->Result<()>{
        if self.machine.as_ref().is_some_and(|m|rows<=m.places){return Ok(())}
        let want=rows.next_power_of_two();
        let made=self.enter(&self.limits(100_000_000),|c,entry|{
            let f=c.get_root(entry).ok_or("missing gameplay module")?;
            let reply=c.call(f,Val::undefined(),&[Val::num(want as f64),Val::bool(false)]).map_err(|e|c.format_val(e))?;
            Ok(reply.as_f64())
        })?;
        // A script without the SDK has none to make.
        if let Some(m)=&mut self.machine{m.places=made.map_or(usize::MAX,|n|n as usize);}
        Ok(())
    }
}
