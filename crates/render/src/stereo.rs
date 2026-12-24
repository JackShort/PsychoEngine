//! Headset eyes, XR reference-space rig, and diegetic UI placement for the
//! multi-view renderer. A WebXR viewer pose gives each eye a position, an
//! orientation and an off-axis frustum in the session's reference space
//! (`local` or `local-floor`). The game's camera decides where that space sits
//! in the world: its origin aligns standing eye height with the camera's eye,
//! turned to the camera's heading, so the horizon stays level whatever the
//! camera's pitch and roll.
use art::*;
use serde::Deserialize;
use crate::lens::{Lens,MAX_VIEWS};

#[derive(Deserialize,Clone,Debug)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct Eye{
    /// Metres, in the reference space.
    pub position:[f32;3],
    /// Unit quaternion (x, y, z, w), in the reference space.
    pub orientation:[f32;4],
    /// Frustum edges at unit distance: left, right, bottom, top.
    pub tangents:[f32;4],
    /// Left, top, width and height of this eye's part of the picture.
    pub rect:[f32;4],
    /// Optional standing floor offset in metres for `local-floor` reference
    /// space (subtracted from Y so standing eye height aligns with `camera.eye`).
    #[serde(default)]
    pub floor_offset:f32,
}
/// World-space rigid transform placing the active WebXR reference space at the
/// game camera. Shared by stereo eyes, diegetic 3D UI panels, and controller
/// aim rays so laser pointers match what both eyes see.
#[derive(Clone,Copy,Debug)]
pub(crate) struct Rig{
    pub origin:Vec3,
    pub turn:Quat,
}
impl Rig{
    pub(crate) fn from_camera(eye:[f32;3],target:[f32;3],floor_offset:f32)->Result<Self,String>{
        if !floor_offset.is_finite()||!(-10.0..=10.0).contains(&floor_offset){
            return Err("an eye floorOffset must be finite within ±10 m".into())
        }
        let origin=Vec3::from_array(eye)-Vec3::new(0.,floor_offset,0.);
        let turn=heading(eye,target);
        Ok(Self{origin,turn})
    }
    #[cfg_attr(not(feature = "portable-ui"), allow(dead_code))]
    pub(crate) fn point(&self,p:[f32;3])->Vec3{
        self.origin+self.turn*Vec3::from_array(p)
    }
    #[cfg_attr(not(feature = "portable-ui"), allow(dead_code))]
    pub(crate) fn direction(&self,d:[f32;3])->Vec3{
        (self.turn*Vec3::from_array(d)).normalize_or(Vec3::NEG_Z)
    }
    #[cfg_attr(not(feature = "portable-ui"), allow(dead_code))]
    pub(crate) fn orientation(&self,q:[f32;4])->Quat{
        (self.turn*Quat::from_array(q).normalize()).normalize()
    }
    /// Transform an XR-space diegetic 3D panel into world space.
    #[cfg(feature = "portable-ui")]
    pub(crate) fn place_diegetic(&self,spec:&interface::Diegetic)->interface::Diegetic{
        if spec.space!="xr"{return spec.clone()}
        let mut out=spec.clone();
        out.space="world".into();
        out.center=self.point(spec.center).to_array();
        out.orientation=self.orientation(spec.orientation).to_array();
        out
    }
    /// Transform an XR-space controller/hand/gaze ray into world space.
    #[cfg_attr(not(feature = "portable-ui"), allow(dead_code))]
    pub(crate) fn place_ray(&self,origin:[f32;3],direction:[f32;3])->([f32;3],[f32;3]){
        (self.point(origin).to_array(),self.direction(direction).to_array())
    }
    /// Place every eye of one headset frame in world space.
    pub(crate) fn place(&self,eyes:&[Eye],eye:[f32;3],target:[f32;3])->Result<Vec<Lens>,String>{
        if eyes.is_empty()||eyes.len()>MAX_VIEWS{return Err(format!("stereo takes 1 to {MAX_VIEWS} eyes"))}
        let cam_origin=Vec3::from_array(eye);
        // The game's focus distance carries over to every eye.
        let focus=(Vec3::from_array(target)-cam_origin).length().max(0.5);
        eyes.iter().map(|e|{
            let q=Quat::from_array(e.orientation);
            if !e.floor_offset.is_finite()||!(-10.0..=10.0).contains(&e.floor_offset){
                return Err("an eye floorOffset must be finite within ±10 m".into())
            }
            if !(e.position.iter().chain(&e.orientation).all(|v|v.is_finite())&&(q.length_squared()-1.).abs()<1e-3&&e.position.iter().all(|v|v.abs()<1000.)){
                return Err("an eye needs a finite position within 1 km and a unit orientation".into())
            }
            let base=cam_origin-Vec3::new(0.,e.floor_offset,0.);
            let at=base+self.turn*Vec3::from_array(e.position);
            let look=self.turn*q.normalize();
            let lens=Lens{eye:at.to_array(),target:(at+look*Vec3::NEG_Z*focus).to_array(),orientation:Some(look.to_array()),
                tangents:Some(e.tangents),rect:e.rect,..Default::default()};
            lens.check()?;
            Ok(lens)
        }).collect()
    }
}
/// Heading of a look-at camera as a turn about +Y. Looking straight up or
/// down keeps the reference space unturned.
pub(crate) fn heading(eye:[f32;3],target:[f32;3])->Quat{
    let d=Vec3::from_array(target)-Vec3::from_array(eye);
    if d.x.abs()+d.z.abs()<1e-6{return Quat::IDENTITY}
    Quat::from_rotation_y((-d.x).atan2(-d.z))
}
/// The world-space cameras of one headset frame.
#[cfg_attr(target_arch="wasm32",allow(dead_code))]
pub(crate) fn place(eyes:&[Eye],eye:[f32;3],target:[f32;3])->Result<Vec<Lens>,String>{
    if eyes.is_empty()||eyes.len()>MAX_VIEWS{return Err(format!("stereo takes 1 to {MAX_VIEWS} eyes"))}
    let rig=Rig::from_camera(eye,target,eyes[0].floor_offset)?;
    rig.place(eyes,eye,target)
}
#[cfg(test)]mod tests{
    use super::*;
    fn eye(x:f32,q:Quat,rect:[f32;4])->Eye{Eye{position:[x,0.,0.],orientation:q.to_array(),tangents:[-1.,0.8,-0.9,0.9],rect,floor_offset:0.}}
    #[test]fn heading_turns_minus_z_toward_the_target(){
        for target in [[3.,1.,-2.],[-5.,9.,4.],[0.,0.,7.],[2.,-3.,0.]]{
            let q=heading([0.;3],target);
            let ahead=q*Vec3::NEG_Z;
            let flat=Vec3::new(target[0],0.,target[2]).normalize();
            assert!(ahead.abs_diff_eq(flat,1e-5),"{target:?} {ahead:?}");
        }
        assert_eq!(heading([1.,2.,3.],[1.,9.,3.]),Quat::IDENTITY);
    }
    #[test]fn eyes_sit_at_the_camera_and_keep_a_level_horizon(){
        // A camera at (10, 2, 0) looking down toward -X. The head looks straight ahead.
        let (cam,target)=([10.,2.,0.],[4.,-1.,0.]);
        let ipd=0.064;
        let lenses=place(&[eye(-ipd/2.,Quat::IDENTITY,[0.,0.,0.5,1.]),eye(ipd/2.,Quat::IDENTITY,[0.5,0.,0.5,1.])],cam,target).unwrap();
        let [l,r]=[&lenses[0],&lenses[1]];
        // Facing -X, the head's right is -Z, so the eyes straddle the camera along Z.
        let right=heading(cam,target)*Vec3::X;
        assert!(right.abs_diff_eq(Vec3::new(0.,0.,-1.),1e-5));
        assert!(Vec3::from_array(l.eye).abs_diff_eq(Vec3::new(10.,2.,ipd/2.),1e-6));
        assert!(Vec3::from_array(r.eye).abs_diff_eq(Vec3::new(10.,2.,-ipd/2.),1e-6));
        // Both look level along -X, at the camera's focus distance, whatever its pitch.
        let focus=(Vec3::from_array(target)-Vec3::from_array(cam)).length();
        for lens in [l,r]{
            let ahead=(Vec3::from_array(lens.target)-Vec3::from_array(lens.eye))/focus;
            assert!(ahead.abs_diff_eq(Vec3::NEG_X,1e-5),"{ahead:?}");
            assert_eq!(lens.tangents,Some([-1.,0.8,-0.9,0.9]));
        }
        assert_eq!((l.rect,r.rect),([0.,0.,0.5,1.],[0.5,0.,0.5,1.]));
        // The view matrix maps a point straight ahead of the left eye onto its axis.
        let o=l.optic(640.,720.);
        let p=o.view.transform_point3(Vec3::from_array(l.eye)+Vec3::NEG_X*3.);
        assert!(p.abs_diff_eq(Vec3::new(0.,0.,-3.),1e-5),"{p:?}");
    }
    #[test]fn head_turns_compose_with_the_camera_heading(){
        let (cam,target)=([0.,1.6,0.],[0.,1.6,-5.]);
        // Head turned 90 degrees to the left: the eye looks toward -X.
        let left=Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let lens=&place(&[eye(0.,left,[0.,0.,1.,1.])],cam,target).unwrap()[0];
        let ahead=(Vec3::from_array(lens.target)-Vec3::from_array(lens.eye)).normalize();
        assert!(ahead.abs_diff_eq(Vec3::NEG_X,1e-5),"{ahead:?}");
        // The same turn with the camera facing +X looks toward -Z.
        let lens=&place(&[eye(0.,left,[0.,0.,1.,1.])],cam,[5.,1.6,0.]).unwrap()[0];
        let ahead=(Vec3::from_array(lens.target)-Vec3::from_array(lens.eye)).normalize();
        assert!(ahead.abs_diff_eq(Vec3::NEG_Z,1e-5),"{ahead:?}");
    }
    #[test]fn local_floor_standing_and_crouching_align_with_camera_eye(){
        let (cam,target)=([2.,1.6,4.],[2.,1.6,-2.]);
        let standing=Eye{position:[-0.032,1.65,0.],floor_offset:1.6,..eye(0.,Quat::IDENTITY,[0.,0.,0.5,1.])};
        let crouching=Eye{position:[0.032,0.85,0.],floor_offset:1.6,..eye(0.,Quat::IDENTITY,[0.5,0.,0.5,1.])};
        let lenses=place(&[standing,crouching],cam,target).unwrap();
        assert!((lenses[0].eye[1]-1.65).abs()<1e-5);
        assert!((lenses[1].eye[1]-0.85).abs()<1e-5);
    }
    #[cfg(feature = "portable-ui")]
    #[test]fn rig_places_diegetic_panel_and_controller_ray_in_same_world_frame(){
        let (cam,target)=([12.,3.0,-5.],[4.,1.0,-5.]); // looking toward -X with downward pitch
        let rig=Rig::from_camera(cam,target,1.6).unwrap();
        let mut xr_panel=interface::Diegetic::curved([0.,1.65,-1.5],[0.,0.,0.,1.],1.6,0.9,2.0,8);
        xr_panel.space="xr".into();
        let world_panel=rig.place_diegetic(&xr_panel);
        assert_eq!(world_panel.space,"world");
        // Right hand in XR space aims directly at the panel center (0, 1.65, -1.5).
        let xr_hand=[0.25,1.25,-0.3];
        let xr_dir=(Vec3::new(0.,1.65,-1.5)-Vec3::from_array(xr_hand)).normalize().to_array();
        let (w_origin,w_dir)=rig.place_ray(xr_hand,xr_dir);
        let surface=world_panel.build_surface(glam::Vec2::new(1280.,720.),interface::tree::Box2{x:0.,y:0.,width:1280.,height:720.},[1280.,720.],None).unwrap();
        let hit=surface.ray_hit(Vec3::from_array(w_origin),Vec3::from_array(w_dir)).unwrap();
        assert!((hit.uv.x-0.5).abs()<1e-4&&(hit.uv.y-0.5).abs()<1e-4,"expected center hit, got {:?}",hit.uv);
    }
    #[test]fn bad_eyes_are_rejected(){
        let ok=eye(0.,Quat::IDENTITY,[0.,0.,1.,1.]);
        assert!(place(&[ok.clone()],[0.;3],[0.,0.,-1.]).is_ok());
        assert!(place(&vec![ok.clone();5],[0.;3],[0.,0.,-1.]).is_ok());
        assert!(place(&[],[0.;3],[0.,0.,-1.]).is_err());
        assert!(place(&vec![ok.clone();MAX_VIEWS+1],[0.;3],[0.,0.,-1.]).is_err());
        for bad in [Eye{orientation:[0.,0.,0.,2.],..ok.clone()},Eye{position:[f32::NAN,0.,0.],..ok.clone()},
                    Eye{tangents:[1.,-1.,-1.,1.],..ok.clone()},Eye{rect:[0.6,0.,0.5,1.],..ok.clone()},
                    Eye{position:[0.,5000.,0.],..ok.clone()},Eye{floor_offset:25.,..ok.clone()}]{
            assert!(place(&[bad.clone()],[0.;3],[0.,0.,-1.]).is_err(),"{bad:?}");
        }
    }
}
