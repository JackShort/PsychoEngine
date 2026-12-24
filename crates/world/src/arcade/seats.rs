//! One camera per local player. A step result may return `views`, a list of
//! up to four cameras drawn side by side or in a grid. The list is part of the
//! committed frame like `camera`, so a replay shows the same split. An empty
//! list, the default, keeps the single `camera`.
use super::*;

pub const MAX_VIEWS:usize=MAX_LOCAL_SEATS as usize;

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct SeatView{
    pub eye:[f32;3],pub target:[f32;3],pub fov:f32,
    #[serde(default)]pub roll:f32,
    /// Restart this view's temporal history, as after a teleport.
    #[serde(default)]pub cut:bool,
    #[serde(default,skip_serializing_if="Option::is_none")]pub near_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub far_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub viewmodel_fov:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub viewmodel_near_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub viewmodel:Option<bool>,
}
impl SeatView{
    fn validate(&self)->Result<()>{
        let (eye,target)=(Vec3::from_array(self.eye),Vec3::from_array(self.target));
        crate::validate_clip_planes(self.near_meters,self.far_meters)?;
        crate::validate_viewmodel(self.viewmodel_fov,self.viewmodel_near_meters)?;
        if self.eye.iter().chain(&self.target).any(|x|!x.is_finite()||x.abs()>100_000.)||(eye-target).length_squared()<0.0001
            ||!(5.0..=155.).contains(&self.fov)||!self.roll.is_finite()||self.roll.abs()>100.{
            return Err("a view requires distinct eye and target, FOV 5–155 degrees and finite roll".into())
        }
        Ok(())
    }
    fn interpolated(&self,old:&Self,alpha:f32)->Self{
        if self.cut||alpha>=1.{return self.clone()}
        let blend=|a,b|Vec3::from_array(a).lerp(Vec3::from_array(b),alpha).to_array();
        let lerp=|a:f32,b:f32|a+(b-a)*alpha;
        let clip=|a:Option<f32>,b:Option<f32>,d:f32|match (a,b){(None,None)=>None,_=>Some(lerp(a.unwrap_or(d),b.unwrap_or(d)))};
        let viewmodel_fov=match (old.viewmodel_fov,self.viewmodel_fov){
            (None,None)=>None,
            (Some(a),Some(b))=>Some(lerp(a,b)),
            (Some(a),None)=>Some(lerp(a,self.fov.clamp(10.,120.))),
            (None,Some(b))=>Some(lerp(old.fov.clamp(10.,120.),b)),
        };
        let result=Self{eye:blend(old.eye,self.eye),target:blend(old.target,self.target),fov:lerp(old.fov,self.fov),roll:lerp(old.roll,self.roll),cut:false,
            near_meters:clip(old.near_meters,self.near_meters,crate::DEFAULT_NEAR_METERS),
            far_meters:clip(old.far_meters,self.far_meters,crate::DEFAULT_FAR_METERS),
            viewmodel_fov,
            viewmodel_near_meters:clip(old.viewmodel_near_meters,self.viewmodel_near_meters,crate::DEFAULT_VIEWMODEL_NEAR_METERS),
            viewmodel:self.viewmodel};
        if result.validate().is_ok(){result}else{self.clone()}
    }
}
/// Whether a camera went farther in one tick than any that only follows: 8 m, where the renderer
/// drops the last picture too, or a turn of 30 degrees, less than a cut to the same place needs.
pub(super) fn leaped(from:[[f32;3];2],to:[[f32;3];2])->bool{
    let [[a,b],[c,d]]=[from,to].map(|v|v.map(Vec3::from_array));
    a.distance(c)>8.||(b-a).normalize_or_zero().dot((d-c).normalize_or_zero())<0.866
}
impl Lens{
    /// The camera between two ticks. In a tick that moved the origin, `moved` says whether the game
    /// cut this camera itself. `old` counts in the frame of `self`.
    pub fn across(&self,old:&Self,alpha:f32,moved:Option<bool>)->Self{
        Self{cut:self.cut&&(moved.is_none_or(|own|own)||leaped([old.eye,old.target],[self.eye,self.target])),..self.clone()}.interpolated(old,alpha)
    }
}
/// Cameras that a tick cut. When the origin of a streamed world moves, every camera is marked as
/// cut, so the `level.rebased` event names the ones that the game cut itself in that tick.
#[derive(Debug,Clone,Default,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Cuts{
    #[serde(skip_serializing_if="std::ops::Not::not")]pub camera:bool,
    /// Places in the list of `views`.
    #[serde(skip_serializing_if="Vec::is_empty")]pub views:Vec<usize>,
    #[serde(skip_serializing_if="Vec::is_empty")]pub targets:Vec<String>,
}
impl Cuts{
    pub fn is_empty(&self)->bool{!self.camera&&self.views.is_empty()&&self.targets.is_empty()}
    /// The game's own cuts of a tick that moved the origin, or `None` in every other tick.
    pub fn moved(events:&[Event],tick:u32)->Option<Self>{
        let e=events.iter().rev().take_while(|e|e.tick==tick).find(|e|e.kind=="level.rebased")?;
        Some(serde_json::from_str::<Value>(&e.detail).ok().and_then(|mut v|serde_json::from_value(v["cuts"].take()).ok()).unwrap_or_default())
    }
}
/// The last tick in which each camera was cut, for a player that draws after several ticks.
/// Presentation only: never serialized, hashed or compared.
#[derive(Debug,Clone,Default)]
pub struct LastCuts{camera:u32,views:[u32;MAX_VIEWS],targets:BTreeMap<String,u32>}
impl PartialEq for LastCuts{fn eq(&self,_:&Self)->bool{true}}
impl Arcade{
    /// The cameras that this tick cut, with `moved` as in `seat_views_across`.
    pub(crate) fn cuts(&self,moved:Option<&Cuts>)->Cuts{
        let leap=|own:bool,old:[[f32;3];2],now:[[f32;3];2]|moved.is_none()||own||leaped(old,now);
        let (now,old)=(&self.camera,&self.previous_camera);
        let same=self.previous_views.len()==self.views.len();
        Cuts{
            camera:now.cut&&leap(moved.is_some_and(|m|m.camera),[old.eye,old.target],[now.eye,now.target]),
            views:self.views.iter().enumerate().filter(|(i,v)|!same||v.cut&&{
                let old=&self.previous_views[*i];
                leap(moved.is_some_and(|m|m.views.contains(i)),[old.eye,old.target],[v.eye,v.target])
            }).map(|(i,_)|i).collect(),
            targets:self.render_targets.iter().filter(|(id,v)|self.previous_render_targets.get(*id).is_none_or(|old|v.cut
                &&leap(moved.is_some_and(|m|m.targets.contains(id)),[old.eye,old.target],[v.eye,v.target]))).map(|(id,_)|id.clone()).collect(),
        }
    }
    /// Remember the cuts of a finished tick.
    pub(super) fn note_cuts(&mut self,tick:u32,moved:Option<&Cuts>){
        let cuts=self.cuts(moved);
        if cuts.camera{self.last_cuts.camera=tick}
        for i in cuts.views{self.last_cuts.views[i]=tick}
        for id in cuts.targets{self.last_cuts.targets.insert(id,tick);}
    }
    /// The cameras whose last cut came after tick `shown` and before the present one, so that no
    /// picture has shown it. A player that draws once in several ticks would smear them.
    pub fn missed_cuts(&self,shown:u32,tick:u32)->Cuts{
        let missed=|at:u32|at>shown&&at<tick;
        Cuts{
            camera:missed(self.last_cuts.camera),
            views:(0..self.views.len()).filter(|&i|missed(self.last_cuts.views[i])).collect(),
            targets:self.last_cuts.targets.iter().filter(|(_,at)|missed(**at)).map(|(id,_)|id.clone()).collect(),
        }
    }
    /// The camera for a display frame, with `moved` as in `seat_views_across`.
    pub fn camera_across(&self,alpha:f32,moved:Option<&Cuts>)->Lens{
        self.camera.across(&self.previous_camera,alpha,moved.map(|m|m.camera))
    }
    /// Carry the cameras into the next tick and apply a step's replacement.
    /// A camera lock holds the current list, as it holds `camera`.
    pub(super) fn commit_views(&mut self,next:Option<Vec<SeatView>>,locked:bool)->Result<()>{
        if let Some(list)=&next{
            if list.len()>MAX_VIEWS{return Err(format!("at most {MAX_VIEWS} views"))}
            for v in list{v.validate()?}
        }
        let next=next.filter(|_|!locked);
        if self.views.is_empty()&&next.as_ref().is_none_or(Vec::is_empty){
            self.previous_views.clear();
            return Ok(())
        }
        self.previous_views.clone_from(&self.views);
        for v in &mut self.views{v.cut=false}
        if let Some(list)=next{self.views=list}
        Ok(())
    }
    /// The cameras for a display frame `alpha` of the way from the previous
    /// tick. A view with no counterpart in the previous tick starts in place.
    pub fn seat_views(&self,alpha:f32)->Vec<SeatView>{self.seat_views_across(alpha,None)}
    /// The same, where `moved` holds the game's own cuts if the origin of a streamed world moved in
    /// this tick. That marks every view as cut, but only one that the game cut or that leaped is.
    pub fn seat_views_across(&self,alpha:f32,moved:Option<&Cuts>)->Vec<SeatView>{
        let cuts=self.cuts(moved).views;
        self.views.iter().enumerate().map(|(i,v)|match self.previous_views.get(i){
            Some(old) if self.previous_views.len()==self.views.len()=>SeatView{cut:cuts.contains(&i),..v.clone()}.interpolated(old,alpha),
            _=>SeatView{cut:true,..v.clone()},
        }).collect()
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn start(body:&str)->Run{
        let mut p=fixtures::example();
        p.game.play=Some(Play::default());p.game.terrain=Some(Terrain::default());
        p.kits.clear();p.game.requirements.clear();
        p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,
         "entities":[{"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"mover","name":"Actor","components":{"Driver":{}}}]})).unwrap();
        let src=format!("return {{step(f){{const x=(f.state.x||0)+(f.input.right||0)+(f.input.rightP2||0)*2;const out={{state:{{x}},actors:{{mover:{{translation:[x,0,0]}}}}}};{body};return out}}}}");
        p.scripts.insert(p.game.rules.clone(),src.clone());
        Run::new(&p,&cook_rules(&src).unwrap(),119,0).unwrap()
    }
    #[test]fn views_follow_the_step_and_interpolate(){
        let mut r=start("if(f.tick>=3&&f.tick<6)out.views=[{eye:[x,2,6],target:[x,1,0],fov:50},{eye:[-x,2,6],target:[-x,1,0],fov:60,roll:.1}];if(f.tick===8)out.views=[]");
        r.enqueue(Command{id:"go".into(),tick:2,action:Action::Input,input:json!({"right":1,"rightP2":0.5}),..Default::default()}).unwrap();
        r.advance(2).unwrap();
        let play=|r:&Run|r.state.play.clone().unwrap();
        assert!(play(&r).views.is_empty()&&play(&r).seat_views(0.5).is_empty());
        // A game without views serializes exactly as before.
        assert!(serde_json::to_value(play(&r)).unwrap().get("views").is_none());
        r.advance(1).unwrap();
        let first=play(&r).seat_views(0.5);
        assert_eq!(first.len(),2);
        assert!(first.iter().all(|v|v.cut),"new views start in place");
        assert_eq!(first[0].eye,[4.,2.,6.]);
        r.advance(1).unwrap();
        let mid=play(&r).seat_views(0.5);
        assert_eq!((mid[0].eye,mid[1].eye,mid[0].cut),([5.,2.,6.],[-5.,2.,6.],false));
        assert_eq!(play(&r).seat_views(1.)[1],SeatView{eye:[-6.,2.,6.],target:[-6.,1.,0.],fov:60.,roll:0.1,cut:false,near_meters:None,far_meters:None,viewmodel_fov:None,viewmodel_near_meters:None,viewmodel:None});
        // A move of a streamed world's origin marks every camera as cut. One that only follows glides
        // on, one that leaps or turns away in the same tick is cut.
        let mut g=play(&r);
        let old=([5.,2.,6.],[5.,1.,0.]);
        (g.previous_camera.eye,g.previous_camera.target)=old;
        (g.previous_views[0].eye,g.previous_views[0].target)=old;
        let monitor:RenderTargetState=serde_json::from_value(json!({"eye":old.0,"target":old.1,"fov":50,"cut":true})).unwrap();
        g.previous_render_targets.insert("cctv".into(),monitor.clone());
        for (eye,target,leaps) in [([6.,2.,6.],[6.,1.,0.],false),([1285.,2.,6.],[1285.,1.,0.],true),([5.,2.,6.],[9.,1.,6.],true)]{
            (g.camera.eye,g.camera.target,g.camera.cut)=(eye,target,true);
            (g.views[0].eye,g.views[0].target,g.views[0].cut)=(eye,target,true);
            g.render_targets.insert("cctv".into(),RenderTargetState{eye,target,..monitor.clone()});
            let own=Cuts{camera:true,views:vec![0],targets:vec!["cctv".into()]};
            for (moved,cut) in [(None,true),(Some(Cuts::default()),leaps),(Some(own),true)]{
                let moved=moved.as_ref();
                let (a,b)=(g.camera_across(0.5,moved),&g.seat_views_across(0.5,moved)[0]);
                let c=&g.render_targets_across(0.5,moved)["cctv"];
                let at=if cut{eye}else{[5.5,2.,6.]};
                assert_eq!([(a.eye,a.cut),(b.eye,b.cut),(c.eye,c.cut)],[(at,cut);3]);
            }
        }
        // A player that last drew before the views appeared in tick 3 hears of it, and no other does.
        assert_eq!([2,3].map(|shown|play(&r).missed_cuts(shown,4).views),[vec![0,1],vec![]]);
        assert!(play(&r).missed_cuts(2,3).is_empty(),"the present tick shows its own cuts");
        // The list persists until a step replaces it.
        r.advance(3).unwrap();
        assert_eq!(play(&r).seat_views(1.)[0].eye,[8.,2.,6.]);
        assert_eq!(play(&r).seat_views(0.25)[0].eye,[8.,2.,6.]);
        r.advance(1).unwrap();
        assert!(play(&r).views.is_empty()&&play(&r).previous_views.len()==2);
        r.advance(1).unwrap();
        assert!(serde_json::to_value(play(&r)).unwrap().get("previousViews").is_none());
        // The cameras are committed state: a replay reproduces them.
        let end=r.state.digest();
        r.seek(4).unwrap();
        assert_eq!(play(&r).seat_views(1.)[0].eye,[6.,2.,6.]);
        r.advance(5).unwrap();
        assert_eq!(end,r.state.digest());
    }
    #[test]fn bad_views_reject_the_tick(){
        for body in ["out.views=[{eye:[0,0,0],target:[0,0,0],fov:50}]","out.views=[{eye:[0,1,0],target:[0,0,0],fov:2}]",
                     "out.views=[{eye:[0,1,0],target:[0,0,0],fov:50,grade:{}}]","out.views={}",
                     "out.views=[{eye:[0,1,0],target:[0,0,0],fov:50,nearMeters:0.005}]",
                     "out.views=[{eye:[0,1,0],target:[0,0,0],fov:50,farMeters:10000001}]",
                     "out.views=[{eye:[0,1,0],target:[0,0,0],fov:50,nearMeters:10,farMeters:5}]",
                     "out.views=[1,2,3,4,5].map(i=>({eye:[i,1,0],target:[0,0,0],fov:50}))"]{
            let mut r=start(&format!("if(f.tick===2){{{body}}}"));
            r.step().unwrap();
            let digest=r.state.digest();
            assert!(r.step().is_err(),"accepted {body}");
            assert_eq!(digest,r.state.digest());
        }
    }
    #[test]fn live_camera_and_views_accept_and_interpolate_clip_planes(){
        let mut r=start("if(f.tick===2){out.camera={eye:[0,500,500],target:[0,0,0],fov:32,nearMeters:0.07,farMeters:2000};out.views=[{eye:[0,500,500],target:[0,0,0],fov:32,farMeters:1800}]}if(f.tick===3){out.camera={eye:[0,200,200],target:[0,0,0],fov:32,nearMeters:0.27,farMeters:1000};out.views=[{eye:[0,200,200],target:[0,0,0],fov:32,farMeters:1000}]}");
        r.advance(2).unwrap();
        let play=r.state.play.as_ref().unwrap();
        assert_eq!((play.camera.near_meters,play.camera.far_meters),(Some(0.07),Some(2000.)));
        assert_eq!(play.seat_views(1.)[0].far_meters,Some(1800.));
        r.advance(1).unwrap();
        let play=r.state.play.as_ref().unwrap();
        let mid_cam=play.camera.interpolated(&play.previous_camera,0.5);
        assert!((mid_cam.near_meters.unwrap()-0.17).abs()<1e-5);
        assert!((mid_cam.far_meters.unwrap()-1500.).abs()<1e-4);
        assert!((play.seat_views(0.5)[0].far_meters.unwrap()-1400.).abs()<1e-4);
    }
    #[test]fn live_camera_and_views_validate_and_interpolate_viewmodel_settings(){
        let mut r=start("if(f.tick===2){out.camera={eye:[0,2,6],target:[0,2,0],fov:90,viewmodelFov:60,viewmodelNearMeters:0.01,viewmodel:true};out.views=[{eye:[0,2,6],target:[0,2,0],fov:90,viewmodelFov:55,viewmodelNearMeters:0.015,viewmodel:true},{eye:[5,2,6],target:[5,2,0],fov:70,viewmodel:false}]}if(f.tick===3){out.camera={eye:[0,2,6],target:[0,2,0],fov:45,viewmodelFov:50,viewmodelNearMeters:0.03,viewmodel:true};out.views=[{eye:[0,2,6],target:[0,2,0],fov:45,viewmodelFov:45,viewmodelNearMeters:0.025,viewmodel:true},{eye:[5,2,6],target:[5,2,0],fov:70,viewmodel:false}]}");
        r.advance(2).unwrap();
        let play=r.state.play.as_ref().unwrap();
        assert_eq!((play.camera.viewmodel_fov,play.camera.viewmodel_near_meters,play.camera.viewmodel),(Some(60.),Some(0.01),Some(true)));
        assert_eq!(play.seat_views(1.)[0].viewmodel,Some(true));
        assert_eq!(play.seat_views(1.)[1].viewmodel,Some(false));
        r.advance(1).unwrap();
        let play=r.state.play.as_ref().unwrap();
        let mid_cam=play.camera.interpolated(&play.previous_camera,0.5);
        assert!((mid_cam.viewmodel_fov.unwrap()-55.).abs()<1e-4);
        assert!((mid_cam.viewmodel_near_meters.unwrap()-0.02).abs()<1e-5);
        let mid_views=play.seat_views(0.5);
        assert!((mid_views[0].viewmodel_fov.unwrap()-50.).abs()<1e-4);
        assert!((mid_views[0].viewmodel_near_meters.unwrap()-0.02).abs()<1e-5);
        for bad in [
            "out.camera={eye:[0,2,6],target:[0,2,0],fov:90,viewmodelFov:9}",
            "out.camera={eye:[0,2,6],target:[0,2,0],fov:90,viewmodelFov:121}",
            "out.camera={eye:[0,2,6],target:[0,2,0],fov:90,viewmodelNearMeters:0.001}",
            "out.camera={eye:[0,2,6],target:[0,2,0],fov:90,viewmodelNearMeters:1.5}",
            "out.views=[{eye:[0,2,6],target:[0,2,0],fov:90,viewmodelFov:125}]",
            "out.views=[{eye:[0,2,6],target:[0,2,0],fov:90,viewmodelNearMeters:0.001}]",
        ]{
            let mut r=start(&format!("if(f.tick===2){{{bad}}}"));
            r.step().unwrap();
            assert!(r.step().is_err(),"accepted {bad}");
        }
    }
    #[test]fn camera_component_validates_and_serializes_viewmodel_settings(){
        let mut p=fixtures::example();
        p.game.play=Some(Play::default());p.game.terrain=Some(Terrain::default());
        p.kits.clear();p.game.requirements.clear();
        let make=|cam:Value|{
            let mut q=p.clone();
            q.scene=serde_json::from_value(json!({"schema":1,"scene":q.game.scene,
                "entities":[{"id":"cam","name":"Camera","components":{"Transform":{"translation":[0,1.7,0]},"Camera":cam}}]})).unwrap();
            q
        };
        // Default camera omits viewmodel keys when serialized.
        let plain=make(json!({"target":[0,1.7,-5],"fov":75}));
        assert!(plain.issues().is_empty(),"{:?}",plain.issues());
        let plain_json=serde_json::to_value(plain.scene.entities[0].components.camera.as_ref().unwrap()).unwrap();
        assert!(plain_json.get("viewmodelFov").is_none()&&plain_json.get("viewmodelNearMeters").is_none()&&plain_json.get("viewmodel").is_none());

        // Valid viewmodel settings pass and round-trip.
        let valid=make(json!({"target":[0,1.7,-5],"fov":90,"viewmodelFov":60,"viewmodelNearMeters":0.01,"viewmodel":true}));
        assert!(valid.issues().is_empty(),"{:?}",valid.issues());
        let cam=valid.scene.entities[0].components.camera.as_ref().unwrap();
        assert_eq!((cam.viewmodel_fov,cam.viewmodel_near_meters,cam.viewmodel),(Some(60.),Some(0.01),Some(true)));

        // Invalid viewmodelFov or viewmodelNearMeters produces camera.viewmodel issue.
        for bad in [
            json!({"target":[0,1.7,-5],"fov":90,"viewmodelFov":5}),
            json!({"target":[0,1.7,-5],"fov":90,"viewmodelFov":125}),
            json!({"target":[0,1.7,-5],"fov":90,"viewmodelNearMeters":0.001}),
            json!({"target":[0,1.7,-5],"fov":90,"viewmodelNearMeters":2.0}),
        ]{
            let issues=make(bad.clone()).issues();
            assert!(issues.iter().any(|i|i.rule=="camera.viewmodel"),"expected camera.viewmodel issue for {bad}, got {issues:?}");
        }
    }
}
