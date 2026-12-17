//! WebAssembly boundary. DOM input and audio live on the page. This instance runs in a worker.
mod materials;
mod audio;
#[cfg(target_arch="wasm32")]mod dome;
/// Secondary Wasm instance on the streaming worker. No GPU resource ownership.
#[wasm_bindgen]
pub fn prepare_tile(data:&[u8])->JsResult<Vec<u8>>{art::material::prepare(data).map_err(err)}
#[wasm_bindgen]
pub fn prepare_background(data:&[u8])->JsResult<Vec<u8>>{art::backdrop::decode(data).map_err(err)}
mod instances;
mod refinement;
mod visual;
mod stream;
mod levels;
#[cfg(any(target_arch="wasm32",test))]mod camera_arm;
#[cfg(target_arch="wasm32")]mod render;
#[cfg(target_arch="wasm32")]mod ui;
#[cfg(target_arch="wasm32")]mod effects;
#[cfg(target_arch="wasm32")]mod emission;
#[cfg(target_arch="wasm32")]mod timing;
mod gpu;mod lighting;
mod lamps;
mod shadows;
mod rig;
use wasm_bindgen::prelude::*;
use world::{Command,Project,Run,Recording,PLAYER_NONE};
use serde_json::{json,Value};

#[cfg(target_arch="wasm32")]
#[wasm_bindgen]
extern "C"{
    #[wasm_bindgen(js_namespace = performance,js_name = now)]
    fn timestamp()->f64;
}
fn err(e:impl std::fmt::Display)->JsValue{JsValue::from_str(&e.to_string())}
type JsResult<T>=std::result::Result<T,JsValue>;
// A restore can replace simulation state even at an unchanged tick.
fn scene_epoch()->u32{
    std::thread_local!{static NEXT:std::cell::Cell<u32>=const{std::cell::Cell::new(0)}}
    NEXT.with(|v|{let id=v.get().wrapping_add(1);v.set(id);id})
}
#[wasm_bindgen]
pub struct Game{
    renderer_epoch:u32,
    base_revision:String,
    project:Project,run:Run,metrics:Vec<f32>,monitoring:bool,spans:Vec<f64>,
}
#[wasm_bindgen]
impl Game{
    #[wasm_bindgen(constructor)]
    pub fn new(project:&str,code:&[u8])->JsResult<Game>{
        std::panic::set_hook(Box::new(|info|web_sys::console::error_1(&info.to_string().into())));
        let project:Project=serde_json::from_str(project).map_err(err)?;
        let mut run=Run::new(&project,code,project.game.seed,PLAYER_NONE).map_err(err)?;
        run.rules.preflight().map_err(err)?;
        let mut game=Game{renderer_epoch:scene_epoch(),base_revision:String::new(),project,run,metrics:Vec::new(),monitoring:false,spans:vec![]};
        game.sync_level()?;
        Ok(game)
    }
    pub fn reset(&mut self,seed:u32,seat:u8)->JsResult<()> { let current=self.edition();self.run.restart(seed,seat).map_err(err)?;self.base_revision=current;self.renderer_epoch=scene_epoch();self.sync_level() }
    /// Return a checked binding proposal without changing the simulation.
    pub fn bindings(&self,source:&str,overrides:&str)->JsResult<String>{
        let layout=serde_json::from_str(source).map_err(err)?;
        let remap=serde_json::from_str(overrides).map_err(err)?;
        interface::controls::resolve(&layout,&remap).map(|p|p.to_string()).map_err(err)
    }
    /// Record only changes. The same sampled axis values drive a native run and
    /// the browser, including a branch taken halfway through a recording.
    pub fn controls(&mut self,text:&str)->JsResult<u32>{
        let input:serde_json::Value=serde_json::from_str(text).map_err(err)?;
        self.run.control(input).map_err(err)
    }
    /// Same pure query methods visible to gameplay. No direct storage access.
    pub fn extension_queries(&self,queries:&str)->JsResult<String>{
        if queries.len()>65536{return Err(err("extensionQueries exceeds 64 KiB"))}
        let requests=serde_json::from_str(queries).map_err(err)?;
        self.run.extension_queries(&requests).map(|r|r.to_string()).map_err(err)
    }
    pub fn game_camera(&self,alpha:f32)->String{
        self.run.state.play.as_ref().map(|g|json!(g.camera.interpolated(&g.previous_camera,alpha.clamp(0.,1.))).to_string()).unwrap_or("null".into())
    }
    pub fn command(&mut self,text:&str)->JsResult<u32>{
        let cmd:Command=serde_json::from_str(text).map_err(err)?;
        self.run.enqueue(cmd).map_err(err)
    }
    pub fn advance(&mut self,ticks:u32)->JsResult<u32>{let tick=self.run.advance(ticks).map_err(err)?;self.sync_level()?;Ok(tick)}
    /// Real-time frame batch. The regular bulk advance path stays independent of observation.
    #[cfg(target_arch="wasm32")]
    pub fn advance_profiled(&mut self,n:u32)->JsResult<u32>{
        self.run.observe(Some(timestamp));
        for _ in 0..n.min(30){
            if self.ended(){break}
            let result=self.run.step();
            if let Err(reason)=result{self.run.observe(None);return Err(err(reason))}
            if self.monitoring&&self.spans.len()<8*384{
                self.spans.push(self.tick()as f64);
                self.spans.extend_from_slice(&self.run.timing_boundaries());
            }
            if self.metrics.len()<7*384{self.metrics.extend_from_slice(&self.run.timing());}
        }
        self.run.observe(None);self.sync_level()?;Ok(self.tick())
    }
    pub fn instrument(&mut self,enabled:bool){self.monitoring=enabled;self.run.instrument(enabled)}
    pub fn tick_spans(&mut self)->Vec<f64>{std::mem::take(&mut self.spans)}
    pub fn metric_samples(&mut self)->String{self.run.drain_metrics().to_string()}
    pub fn timings(&mut self)->Vec<f32>{std::mem::take(&mut self.metrics)}
    pub fn tick(&self)->u32{self.run.state.tick}
    pub fn edition(&self)->String{self.run.revision_at(&self.base_revision).to_owned()}
    pub fn horizon(&self)->u32{self.run.horizon}
    pub fn ended(&self)->bool{self.run.state.result.is_some()}
    pub fn seat(&self)->u8{self.run.state.player}
    pub fn seek(&mut self,tick:u32)->JsResult<u32>{let tick=self.run.seek(tick).map_err(err)?;self.sync_level()?;Ok(tick)}
    pub fn restore(&mut self,text:&str)->JsResult<()>{
        let r:Recording=serde_json::from_str(text).map_err(err)?;
        self.run.restore_known(&r).map_err(err)?;self.renderer_epoch=scene_epoch();self.sync_level()
    }
    pub fn save(&self)->String{serde_json::to_string(&self.run.recording()).unwrap()}
    pub fn status(&self)->String{serde_json::to_string(&self.run.inspect()).unwrap()}
    pub fn digest(&self)->String{self.run.state.digest()}
    pub fn events(&self,from:usize)->String{
        let events=&self.run.events;
        serde_json::to_string(&events[from.min(events.len())..]).unwrap()
    }
    pub fn receipts(&self)->String{serde_json::to_string(&self.run.receipts).unwrap()}
    /// Select just the poses needed for a live, read-only trajectory sample.
    pub fn motion_sample(&self,ids:&str,alpha:f32)->JsResult<String>{
        let ids:Vec<String>=serde_json::from_str(ids).map_err(err)?;
        if ids.len()>16{return Err(err("at most 16 selected actors"))}
        let s=&self.run.state;
        let mut actors=serde_json::Map::new();
        let mut sample=json!({"tick":s.tick});
        if let Some(g)=&s.play{
            sample["input"]=json!(g.controls.iter().map(|(k,v)|(k,*v as f64/1000.)).collect::<std::collections::BTreeMap<_,_>>());
            sample["camera"]=json!(g.camera.interpolated(&g.previous_camera,alpha));
        }
        if let Some(g)=s.host(){
            for k in &ids{
                if g.sdk.as_ref().is_some_and(|sdk|!sdk.members.contains_key(k)){continue}
                let Some(pose)=s.presentation(k,alpha)else{continue};
                let mut data=json!({"translation":pose.translation,"rotation":pose.rotation,"visible":pose.visible,"clip":pose.clip,
                    "seconds":pose.seconds,"animation":pose.animation});
                if let Some(b)=g.physics.pose(k){
                    data["bodyVelocity"]=json!(b.velocity);data["grounded"]=json!(b.grounded);
                }
                actors.insert(k.clone(),data);
            }
        }
        if s.play.is_none(){
            for k in ids{
                if let Some(g)=s.groups.iter().find(|g|g.id==k){
                    let [x,z]=g.center.xy();
                    actors.insert(k,json!({"translation":self.project.game.terrain().position(x,z).to_array(),"clip":g.state()}));
                }
            }
        }
        sample["actors"]=Value::Object(actors);
        Ok(sample.to_string())
    }
    pub fn ledger(&self)->String{serde_json::to_string(&self.run.state).unwrap()}
    pub fn hud(&self)->String{self.run.hud().to_string()}
}
#[wasm_bindgen]
impl Game {
  /// Ground heights for UI ray picks. Physics and pose solving use the source function.
  pub fn terrain(&self)->Vec<f32>{
      let mut data=Vec::with_capacity(257*257);
      for row in -128..=128{for col in -128..=128{
          data.push(self.project.game.terrain().height(col as f32*0.5,row as f32*0.5))
      }}
      data
  }
  pub fn positions(&self)->Vec<f32>{
     let s=&self.run.state;
     if let Some(w)=&s.walker{let [x,z]=w.p.xy();return vec![x,z,0.,100.]}
     let mut data=Vec::with_capacity(s.units.len()*4);
     for unit in &s.units{
        let [x,z]=unit.p.xy();
        data.extend_from_slice(&[x,z,unit.group as f32,unit.health as f32]);
     }
     data
  }
  pub fn preview(&self,batch:&str)->JsResult<String>{
      let cmd:Command=serde_json::from_str(batch).map_err(err)?;
      let mut r=self.run.branch(self.run.state.tick).map_err(err)?;
      r.enqueue(cmd.clone()).map_err(err)?;r.step().map_err(err)?;
      let paths=cmd.groups.iter().filter_map(|i|r.state.groups.get(*i)).map(|g|&g.path).collect::<Vec<_>>();
      Ok(json!({"receipt":r.receipts.last(),"paths":paths}).to_string())
  }
}
#[cfg(all(target_arch="wasm32",feature="verification"))]
#[wasm_bindgen]
impl Game {
    pub fn rule_time(&mut self,n:u32,batch:bool)->JsResult<f64>{
        world::verification::exercise(&mut self.run.rules,n as usize,batch,timestamp).map_err(err)
    }
}
