//! Controller rumble requested by gameplay. A request is presentation only:
//! it validates, becomes one `haptic` event and leaves no trace in the
//! committed frame, so recordings and state digests cannot depend on it.
use super::*;

pub const MAX_RUMBLES:usize=8;
/// Five seconds, the longest effect a browser actuator accepts.
pub const MAX_RUMBLE_TICKS:u32=300;
pub const MAX_LOCAL_SEATS:u8=4;

#[derive(Debug,Clone,Copy,Deserialize,Serialize,PartialEq,Eq)]
#[serde(rename_all="lowercase")]
pub enum Hand{Left,Right,Both}

#[derive(Debug,Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rumble{
    /// Zero-based local seat. Omit to reach every assigned controller.
    #[serde(default)]seat:Option<u8>,
    /// Optional WebXR controller hand target (`left`, `right`, or `both`).
    #[serde(default)]hand:Option<Hand>,
    /// Low-frequency motor, 0..1.
    #[serde(default)]strong:f32,
    /// High-frequency motor, 0..1.
    #[serde(default)]weak:f32,
    /// Duration in 60 Hz ticks.
    ticks:u32,
}
impl Rumble{
    fn validate(&self)->Result<()>{
        let level=|v:f32|v.is_finite()&&(0.0..=1.).contains(&v);
        if !level(self.strong)||!level(self.weak){return Err("rumble strong and weak must be in 0..1".into())}
        if !(1..=MAX_RUMBLE_TICKS).contains(&self.ticks){return Err(format!("rumble ticks must be in 1..{MAX_RUMBLE_TICKS}"))}
        if self.seat.is_some_and(|s|s>=MAX_LOCAL_SEATS){return Err(format!("rumble seat must be below {MAX_LOCAL_SEATS}"))}
        Ok(())
    }
}
/// Validate the whole list before the first event, so a rejected tick emits nothing.
pub(super) fn emit(list:Vec<Rumble>,step:&mut Step,tick:u32)->Result<()>{
    if list.len()>MAX_RUMBLES{return Err(format!("at most {MAX_RUMBLES} rumble requests per tick"))}
    for r in &list{r.validate()?}
    for r in list{
        let mut detail=json!({"strong":r.strong,"weak":r.weak,"ticks":r.ticks});
        if let Some(seat)=r.seat{detail["seat"]=json!(seat)}
        if let Some(hand)=r.hand{detail["hand"]=json!(hand)}
        step.events.push(Event::new(tick,"haptic",None,None,None,&detail.to_string()));
    }
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    fn start(body:&str)->Run{
        let mut p=fixtures::example();
        p.game.armies.clear();p.game.play=Some(Play::default());p.game.terrain=Some(Terrain::default());
        p.kits.clear();p.game.requirements.clear();
        p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,
         "entities":[{"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"mover","name":"Actor","components":{"Driver":{}}}]})).unwrap();
        let src=format!("return {{step(f){{const x=(f.state.x||0)+(f.input.right||0);const out={{state:{{x}},actors:{{mover:{{translation:[x,0,0]}}}}}};{body};return out}}}}");
        p.scripts.insert(p.game.rules.clone(),src.clone());
        Run::new(&p,&cook_rules(&src).unwrap(),119,0).unwrap()
    }
    fn drive(r:&mut Run){
        r.enqueue(Command{id:"go".into(),tick:2,action:Action::Input,input:json!({"right":1}),..Default::default()}).unwrap();
        r.advance(12).unwrap();
    }
    #[test]fn rumble_is_an_event_and_never_state(){
        let mut quiet=start("");
        let mut loud=start("if(f.tick%3===0)out.rumble=[{seat:1,strong:0.75,weak:0.25,ticks:12},{weak:1,ticks:1}]");
        drive(&mut quiet);drive(&mut loud);
        // The script sources differ, so compare everything a recording carries
        // except the simulation id that binds it to its own bytecode.
        assert_eq!(quiet.state,loud.state);
        assert_eq!(quiet.state.digest(),loud.state.digest());
        let (a,b)=(quiet.recording(),loud.recording());
        assert_eq!((&a.inputs,a.ticks,&a.digest),(&b.inputs,b.ticks,&b.digest));
        let haptic=loud.events.iter().filter(|e|e.kind=="haptic").collect::<Vec<_>>();
        assert_eq!(haptic.len(),8);
        let detail=|e:&Event|serde_json::from_str::<Value>(&e.detail).unwrap();
        assert_eq!(haptic[0].tick,3);
        assert_eq!(detail(haptic[0]),json!({"seat":1,"strong":0.75,"weak":0.25,"ticks":12}));
        assert_eq!(detail(haptic[1]),json!({"strong":0.0,"weak":1.0,"ticks":1}));
        assert!(quiet.events.iter().all(|e|e.kind!="haptic"));
        // A replay and a restore reproduce the same cues with no extra state.
        let end=loud.state.digest();let saved=loud.recording();
        loud.seek(4).unwrap();loud.advance(8).unwrap();
        assert_eq!(end,loud.state.digest());
        assert_eq!(loud.events.iter().filter(|e|e.kind=="haptic").count(),8);
        loud.restore(&saved).unwrap();
        assert_eq!(end,loud.state.digest());
        assert_eq!(loud.events.iter().filter(|e|e.kind=="haptic").count(),8);
    }
    #[test]fn invalid_rumble_rejects_the_tick_atomically(){
        for bad in ["[{strong:2,ticks:1}]","[{weak:-0.1,ticks:1}]","[{strong:1}]","[{strong:1,ticks:0}]","[{strong:1,ticks:301}]",
            "[{seat:4,strong:1,ticks:1}]","[{hand:'center',strong:1,ticks:1}]","[{strong:1,ticks:1,pad:0}]","{strong:1,ticks:1}","[1]",
            "Array.from({length:9},()=>({strong:1,ticks:1}))"]{
            let mut r=start(&format!("if(f.tick===2){{out.events=[{{kind:'a'}}];out.rumble={bad}}}"));
            r.step().unwrap();
            let (digest,events)=(r.state.digest(),r.events.len());
            assert!(r.step().is_err(),"accepted {bad}");
            assert_eq!((digest,events),(r.state.digest(),r.events.len()));
        }
    }
}
