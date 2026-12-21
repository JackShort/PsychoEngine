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
}
impl SeatView{
    fn validate(&self)->Result<()>{
        let (eye,target)=(Vec3::from_array(self.eye),Vec3::from_array(self.target));
        crate::validate_clip_planes(self.near_meters,self.far_meters)?;
        if self.eye.iter().chain(&self.target).any(|x|!x.is_finite()||x.abs()>10000.)||(eye-target).length_squared()<0.0001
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
        let result=Self{eye:blend(old.eye,self.eye),target:blend(old.target,self.target),fov:lerp(old.fov,self.fov),roll:lerp(old.roll,self.roll),cut:false,
            near_meters:clip(old.near_meters,self.near_meters,crate::DEFAULT_NEAR_METERS),
            far_meters:clip(old.far_meters,self.far_meters,crate::DEFAULT_FAR_METERS)};
        if result.validate().is_ok(){result}else{self.clone()}
    }
}
impl Arcade{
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
    pub fn seat_views(&self,alpha:f32)->Vec<SeatView>{
        self.views.iter().enumerate().map(|(i,v)|match self.previous_views.get(i){
            Some(old) if self.previous_views.len()==self.views.len()=>v.interpolated(old,alpha),
            _=>SeatView{cut:true,..v.clone()},
        }).collect()
    }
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
        assert_eq!(play(&r).seat_views(1.)[1],SeatView{eye:[-6.,2.,6.],target:[-6.,1.,0.],fov:60.,roll:0.1,cut:false,near_meters:None,far_meters:None});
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
                     "out.views=[{eye:[0,1,0],target:[0,0,0],fov:50,farMeters:10001}]",
                     "out.views=[{eye:[0,1,0],target:[0,0,0],fov:50,nearMeters:0.01,farMeters:2000}]",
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
}
