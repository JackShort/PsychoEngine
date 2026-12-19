//! Headset eyes for the multi-view renderer. A WebXR viewer pose gives each
//! eye a position, an orientation and an off-axis frustum in the session's
//! reference space. The game's camera decides where that space sits in the
//! world: its origin is the camera's eye, turned to the camera's heading, so
//! the horizon stays level whatever the camera's pitch and roll.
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
}
/// Heading of a look-at camera as a turn about +Y. Looking straight up or
/// down keeps the reference space unturned.
pub(crate) fn heading(eye:[f32;3],target:[f32;3])->Quat{
    let d=Vec3::from_array(target)-Vec3::from_array(eye);
    if d.x.abs()+d.z.abs()<1e-6{return Quat::IDENTITY}
    Quat::from_rotation_y((-d.x).atan2(-d.z))
}
/// The world-space cameras of one headset frame.
pub(crate) fn place(eyes:&[Eye],eye:[f32;3],target:[f32;3])->Result<Vec<Lens>,String>{
    if eyes.is_empty()||eyes.len()>MAX_VIEWS{return Err(format!("stereo takes 1 to {MAX_VIEWS} eyes"))}
    let origin=Vec3::from_array(eye);
    let turn=heading(eye,target);
    // The game's focus distance carries over to every eye.
    let focus=(Vec3::from_array(target)-origin).length().max(0.5);
    eyes.iter().map(|e|{
        let q=Quat::from_array(e.orientation);
        if !(e.position.iter().chain(&e.orientation).all(|v|v.is_finite())&&(q.length_squared()-1.).abs()<1e-3&&e.position.iter().all(|v|v.abs()<1000.)){
            return Err("an eye needs a finite position within 1 km and a unit orientation".into())
        }
        let at=origin+turn*Vec3::from_array(e.position);
        let look=turn*q.normalize();
        let lens=Lens{eye:at.to_array(),target:(at+look*Vec3::NEG_Z*focus).to_array(),orientation:Some(look.to_array()),
            tangents:Some(e.tangents),rect:e.rect,..Default::default()};
        lens.check()?;
        Ok(lens)
    }).collect()
}
#[cfg(test)]mod tests{
    use super::*;
    fn eye(x:f32,q:Quat,rect:[f32;4])->Eye{Eye{position:[x,0.,0.],orientation:q.to_array(),tangents:[-1.,0.8,-0.9,0.9],rect}}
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
    #[test]fn bad_eyes_are_rejected(){
        let ok=eye(0.,Quat::IDENTITY,[0.,0.,1.,1.]);
        assert!(place(&[ok.clone()],[0.;3],[0.,0.,-1.]).is_ok());
        assert!(place(&[],[0.;3],[0.,0.,-1.]).is_err());
        assert!(place(&vec![ok.clone();5],[0.;3],[0.,0.,-1.]).is_err());
        for bad in [Eye{orientation:[0.,0.,0.,2.],..ok.clone()},Eye{position:[f32::NAN,0.,0.],..ok.clone()},
                    Eye{tangents:[1.,-1.,-1.,1.],..ok.clone()},Eye{rect:[0.6,0.,0.5,1.],..ok.clone()},Eye{position:[0.,5000.,0.],..ok.clone()}]{
            assert!(place(&[bad.clone()],[0.;3],[0.,0.,-1.]).is_err(),"{bad:?}");
        }
    }
}
