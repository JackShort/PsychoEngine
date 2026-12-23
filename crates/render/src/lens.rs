//! Camera and placement of one view in a multi-view frame. Pure math, so it
//! is tested natively; the renderer side is in `views.rs`.
use crate::lighting::Frame;
use art::*;
use serde::Deserialize;

pub(crate) const MAX_VIEWS:usize=16;
pub(crate) const DEFAULT_NEAR:f32=world::DEFAULT_NEAR_METERS;
pub(crate) const DEFAULT_FAR:f32=world::DEFAULT_FAR_METERS;
pub(crate) const DEFAULT_VIEWMODEL_NEAR:f32=world::DEFAULT_VIEWMODEL_NEAR_METERS;
pub(crate) const DEFAULT_VIEWMODEL_FAR:f32=world::DEFAULT_VIEWMODEL_FAR_METERS;

/// Whether view `index` should render the first-person viewmodel layer.
/// Primary view (`index == 0`) and stereo eyes default to `true` (respecting an
/// explicit `false`); secondary split/mirror/scope views default to `false`
/// unless they opt in with `viewmodel: true`.
pub(crate) fn viewmodel_enabled(index:usize,view_opt:Option<bool>,camera_opt:Option<bool>,stereo:bool)->bool{
    if index==0||stereo{
        view_opt.or(camera_opt).unwrap_or(true)
    }else{
        view_opt.unwrap_or(false)
    }
}

/// What a view drew last, as if the origin of the world had been `origin` metres from its first
/// place then. In a streamed world it moves. Motion, history and the test for a jump compare
/// places of two frames, so they need both in one.
pub(crate) fn settle(last:&Frame,origin:Vec4)->Frame{
    let by=(origin-last.origin).truncate().extend(0.);
    let mut f=*last;
    if by==Vec4::ZERO{return f}
    f.origin=origin;
    f.eye+=by;f.view+=by;
    f.weather.w+=by.y;f.aerial.z+=by.y;
    f.clip=settle_clip(last.clip,by);
    for row in &mut f.bends[..world::MAX_BENDS]{row.base+=by}
    f
}
pub(crate) fn settle_clip(clip:Mat4,by:Vec4)->Mat4{
    if by==Vec4::ZERO{return clip}
    (clip.as_dmat4()*glam::DMat4::from_translation(-by.truncate().as_dvec3())).as_mat4()
}

/// Build the dedicated Reverse-Z viewmodel projection `(proj, px, near, far)`.
/// Uses `viewmodel_fov` when set, otherwise preserves off-axis `tangents` (e.g.
/// stereo headsets) or inherits `world_fov_deg`. Always applies tight
/// `viewmodel_near_meters` (default 0.01 m) and `DEFAULT_VIEWMODEL_FAR` (100 m).
pub(crate) fn viewmodel_projection(
    world_fov_deg:f32,
    tangents:Option<[f32;4]>,
    viewmodel_fov:Option<f32>,
    viewmodel_near_meters:Option<f32>,
    width:f32,
    height:f32,
)->(Mat4,f32,f32,f32){
    let (vm_fov_opt,near)=world::validate_viewmodel(viewmodel_fov,viewmodel_near_meters)
        .unwrap_or((None,DEFAULT_VIEWMODEL_NEAR));
    let far=DEFAULT_VIEWMODEL_FAR;
    match (vm_fov_opt,tangents){
        (None,Some([l,r,b,t]))=>{
            (off_axis_reverse_z([l,r,b,t],near,far),height/(t-b),near,far)
        }
        (Some(vfov),_)=>{
            let rad=vfov.clamp(10.,120.).to_radians();
            (perspective_reverse_z(rad,width/height,near,far),height/(2.*(rad*0.5).tan()),near,far)
        }
        (None,None)=>{
            let rad=world_fov_deg.clamp(5.,155.).to_radians();
            (perspective_reverse_z(rad,width/height,near,far),height/(2.*(rad*0.5).tan()),near,far)
        }
    }
}

/// Live and offline draws share one projection and depth reconstruction.
/// Split and headset views retain their own (possibly off-axis) projections.
pub(crate) fn planes(
    clip: Option<[f64; 2]>,
    film: Option<[f64; 2]>,
    offline: bool,
    multiple: bool,
) -> Result<Option<[f32; 2]>, &'static str> {
    if clip.is_some() && (offline || multiple) {
        return Err("clip requires a single live view");
    }
    if film.is_some() && !offline {
        return Err("invalid offline filmClip planes");
    }
    let Some([near, far]) = clip.or(film) else { return Ok(None) };
    // Check Reverse-Z clip bounds in f64 before narrowing the GPU values.
    if !(near.is_finite() && far.is_finite() && near >= 0.001 && far <= 1e7 && far >= near * 1.0001) {
        return Err(if offline {
            "invalid offline filmClip planes"
        } else {
            "clip needs finite [near, far] in metres with 0.001 <= near and near * 1.0001 <= far <= 10000000"
        });
    }
    Ok(Some([near as f32, far as f32]))
}

/// Right-handed WebGPU Reverse-Z perspective matrix mapping [near, far] to [1, 0].
pub(crate) fn perspective_reverse_z(fov:f32,aspect:f32,near:f32,far:f32)->Mat4{
    let f=(0.5*fov).tan().recip();
    let inv=(far-near).recip();
    Mat4::from_cols(
        vec4(f/aspect,0.,0.,0.),
        vec4(0.,f,0.,0.),
        vec4(0.,0.,near*inv,-1.),
        vec4(0.,0.,near*far*inv,0.),
    )
}

/// Right-handed WebGPU Reverse-Z off-axis frustum from unit-distance tangents
/// `[left, right, bottom, top]`, mapping [near, far] to [1, 0].
pub(crate) fn off_axis_reverse_z([l,r,b,t]:[f32;4],near:f32,far:f32)->Mat4{
    let inv=(far-near).recip();
    Mat4::from_cols(
        vec4(2./(r-l),0.,0.,0.),
        vec4(0.,2./(t-b),0.,0.),
        vec4((r+l)/(r-l),(t+b)/(t-b),near*inv,-1.),
        vec4(0.,0.,near*far*inv,0.),
    )
}

/// Exact analytic inverse of `T(jitter) * proj * view` for Reverse-Z, plus the
/// unit-axial view-center ray direction. Avoids catastrophic cancellation at
/// large far/near ratios and large world camera coordinates.
pub(crate) fn inverse_clip_reverse_z(view:Mat4,proj:Mat4,jitter:Vec2,eye:Vec3,near:f32,far:f32)->(Mat4,Vec3){
    let right=view.row(0).truncate()/proj.x_axis.x;
    let up=view.row(1).truncate()/proj.y_axis.y;
    let direction=-view.row(2).truncate()+right*(proj.z_axis.x-jitter.x)+up*(proj.z_axis.y-jitter.y);
    let origin=eye.extend(1.);
    let inv_clip=Mat4::from_cols(
        right.extend(0.),
        up.extend(0.),
        origin*(near.recip()-far.recip()),
        direction.extend(0.)+origin*far.recip(),
    );
    (inv_clip,direction)
}

/// One camera of a multi-view frame.
#[derive(Deserialize,Clone,Debug)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct Lens{
    pub eye:[f32;3],pub target:[f32;3],pub fov:f32,pub roll:f32,
    /// Left, top, width and height as fractions of the display.
    pub rect:[f32;4],
    /// Optional near and far clip distances along the view axis in metres.
    pub near_meters:Option<f32>,
    pub far_meters:Option<f32>,
    /// Optional independent vertical FOV in degrees (10–120) for first-person viewmodels.
    pub viewmodel_fov:Option<f32>,
    /// Optional near clip distance in metres (0.002–1.0, default 0.01) for first-person viewmodels.
    pub viewmodel_near_meters:Option<f32>,
    /// Whether this view draws first-person viewmodels (primary defaults true; secondary false).
    pub viewmodel:Option<bool>,
    /// Camera rotation as a unit quaternion (x, y, z, w). Replaces the
    /// direction to `target` and `roll`. `target` still anchors focus.
    pub orientation:Option<[f32;4]>,
    /// Frustum edges at unit distance: left, right, bottom, top. Replaces
    /// `fov` and the aspect ratio, and may be off axis.
    pub tangents:Option<[f32;4]>,
    /// Restart this view's temporal history.
    pub cut:bool,
}
impl Default for Lens{
    fn default()->Self{Self{eye:[0.,52.,59.],target:[0.;3],fov:49.,roll:0.,rect:[0.,0.,1.,1.],near_meters:None,far_meters:None,viewmodel_fov:None,viewmodel_near_meters:None,viewmodel:None,orientation:None,tangents:None,cut:false}}
}
pub(crate) struct Optic{pub view:Mat4,pub proj:Mat4,pub px:f32,pub near:f32,pub far:f32,pub directed:bool}
impl Lens{
    pub fn check(&self)->Result<(),String>{
        let finite=|v:&[f32]|v.iter().all(|x|x.is_finite());
        let [x,y,w,h]=self.rect;
        if !finite(&self.rect)||x<0.||y<0.||w<=0.||h<=0.||x+w>1.0001||y+h>1.0001{
            return Err("a view rect is left, top, width and height within 0..1".into())
        }
        if !finite(&self.eye)||!finite(&self.target)||!self.fov.is_finite()||!self.roll.is_finite(){
            return Err("a view needs a finite eye, target, fov and roll".into())
        }
        world::validate_clip_planes(self.near_meters,self.far_meters)?;
        world::validate_viewmodel(self.viewmodel_fov,self.viewmodel_near_meters)?;
        if let Some(q)=self.orientation&&!(finite(&q)&&(Quat::from_array(q).length_squared()-1.).abs()<1e-3){
            return Err("a view orientation is a unit quaternion".into())
        }
        if let Some([l,r,b,t])=self.tangents&&
           !(finite(&[l,r,b,t])&&r-l>=0.02&&t-b>=0.02&&l> -12.&&r<12.&&b> -12.&&t<12.){
            return Err("view tangents are left, right, bottom, top with left<right and bottom<top".into())
        }
        Ok(())
    }
    /// Vertical field of view in degrees, as the lens compiler expects it.
    pub fn vertical(&self)->f32{
        match self.tangents{Some([_,_,b,t])=>(t.atan()-b.atan()).to_degrees(),None=>self.fov}
    }
    /// View and Reverse-Z projection for a target of `width` by `height` pixels.
    pub fn optic(&self,width:f32,height:f32)->Optic{
        let (near,far)=world::validate_clip_planes(self.near_meters,self.far_meters)
            .unwrap_or((DEFAULT_NEAR,DEFAULT_FAR));
        let directed=self.near_meters.is_some()||self.far_meters.is_some();
        let eye=Vec3::from_array(self.eye);
        let view=match self.orientation{
            Some(q)=>Mat4::from_quat(Quat::from_array(q).normalize().conjugate())*Mat4::from_translation(-eye),
            None=>{
                let dir=(Vec3::from_array(self.target)-eye).normalize_or(Vec3::NEG_Z);
                let up=if dir.y.abs()>0.99995{Vec3::NEG_Z}else{Vec3::Y};
                Mat4::from_rotation_z(-self.roll)*Mat4::look_to_rh(eye,dir,up)
            }
        };
        match self.tangents{
            Some([l,r,b,t])=>{
                let proj=off_axis_reverse_z([l,r,b,t],near,far);
                Optic{view,proj,px:height/(t-b),near,far,directed}
            }
            None=>{
                let fov=self.fov.clamp(5.,155.).to_radians();
                Optic{view,proj:perspective_reverse_z(fov,width/height,near,far),px:height/(2.*(fov*0.5).tan()),near,far,directed}
            }
        }
    }
}
/// Screen areas for local players: two side by side on a landscape display
/// and stacked on a portrait one, three or four in a two by two grid, and
/// up to `MAX_VIEWS` in a balanced grid that tiles the display without gaps.
pub(crate) fn split(players:usize,[w,h]:[u32;2])->Vec<[f32;4]>{
    match players{
        0|1=>vec![[0.,0.,1.,1.]],
        2 if w>=h=>vec![[0.,0.,0.5,1.],[0.5,0.,0.5,1.]],
        2=>vec![[0.,0.,1.,0.5],[0.,0.5,1.,0.5]],
        3|4=>[[0.,0.,0.5,0.5],[0.5,0.,0.5,0.5],[0.,0.5,0.5,0.5],[0.5,0.5,0.5,0.5]][..players].to_vec(),
        n=>{
            let count=n.min(MAX_VIEWS);
            let mut cols=(count as f32).sqrt().ceil()as usize;
            let mut rows=count.div_ceil(cols);
            if h>w{std::mem::swap(&mut cols,&mut rows);}
            (0..count).map(|i|{
                let (c,r)=(i%cols,i/cols);
                let x0=c as f32/cols as f32;
                let x1=(c+1)as f32/cols as f32;
                let y0=r as f32/rows as f32;
                let y1=(r+1)as f32/rows as f32;
                [x0,y0,x1-x0,y1-y0]
            }).collect()
        }
    }
}
/// Where the lighting every view shares is placed: the sun cascades and the
/// probe volume. One camera keeps its own target and near cascade size. With
/// several, the centre moves between their targets and the near cascade
/// grows to reach each of them, up to the far cascade's 148 metres.
pub(crate) fn anchor(focus:Vec3,near_size:f32,lenses:&[Lens])->(Vec3,f32){
    if lenses.len()<2{return (focus,near_size)}
    let targets=lenses.iter().map(|l|Vec3::from_array(l.target)).collect::<Vec<_>>();
    let center=targets.iter().sum::<Vec3>()/targets.len()as f32;
    let reach=targets.iter().map(|t|(*t-center).length()).fold(0.,f32::max);
    (center,near_size.max(2.*reach+18.).min(148.))
}
/// Display pixels covered by a rect, and the same rect in resolve pixels.
pub(crate) fn place(rect:[f32;4],[w,h]:[u32;2])->[u32;4]{
    let edge=|v:f32,n:u32|((v*n as f32).round()as u32).min(n);
    let (x0,y0)=(edge(rect[0],w),edge(rect[1],h));
    [x0,y0,edge(rect[0]+rect[2],w).saturating_sub(x0),edge(rect[1]+rect[3],h).saturating_sub(y0)]
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]
    fn live_clip_is_opt_in_and_separate_from_film() {
        let live = Some([12., 1600.]);
        assert_eq!(planes(None, None, false, false), Ok(None));
        assert_eq!(planes(None, None, true, false), Ok(None));
        assert_eq!(planes(live, None, false, false), Ok(Some([12., 1600.])));
        assert_eq!(planes(None, live, true, false), Ok(Some([12., 1600.])));
        assert!(planes(live, None, true, false).is_err());
        assert!(planes(live, live, true, false).is_err());
        assert!(planes(None, live, false, false).is_err());
        assert!(planes(live, None, false, true).is_err());
        for valid in [[0.01, 1001.], [0.001, 1e7], [0.05, 500_000.], [5., 10001.]] {
            assert_eq!(planes(Some(valid), None, false, false), Ok(Some([valid[0] as f32, valid[1] as f32])));
            assert_eq!(planes(None, Some(valid), true, false), Ok(Some([valid[0] as f32, valid[1] as f32])));
        }
        for invalid in [[0., 490.], [0.0005, 100.], [10., 10.0001], [5., 1e7 + 1.], [f64::NAN, 1.], [0.1, f64::INFINITY]] {
            assert!(planes(Some(invalid), None, false, false).is_err());
            assert!(planes(None, Some(invalid), true, false).is_err());
        }
    }
    #[test]
    fn distant_layers_keep_their_order_through_jitter_and_reconstruction() {
        let [n, z] = planes(Some([12., 1600.]), None, false, false).unwrap().unwrap();
        let proj = perspective_reverse_z(32f32.to_radians(), 16./9., n, z);
        let forward = vec3(-0.4, -0.7, -0.6).normalize();
        for distance in [300., 800., 1100.] {
            let surface = vec3(50., 20., -30.);
            let eye = surface - distance * forward;
            let view = Mat4::look_to_rh(eye, forward, Vec3::Y);
            for jitter in [vec2(0., -0.00037), vec2(-0.00055, 0.00096)] {
                let clip = tr(jitter.x, jitter.y, 0.) * proj * view;
                let (inv, dir) = inverse_clip_reverse_z(view, proj, jitter, eye, n, z);
                let front = clip.project_point3(surface);
                let behind = clip.project_point3(surface - Vec3::Y * 0.0465);
                assert!(front.z > 0. && front.z < 1. && behind.z > 0. && front.z > behind.z);
                // Same axial distance and ray reconstruction as the shared shader.
                let d = n * z / (n + front.z * (z - n));
                let ray = dir + inv.x_axis.truncate() * front.x + inv.y_axis.truncate() * front.y;
                assert!((eye + d * ray).distance(surface) < 0.02);
            }
        }
    }
    #[test]fn a_moved_origin_is_no_motion(){
        let clip=Mat4::perspective_rh(1.,1.6,0.1,500.)*Mat4::look_at_rh(vec3(3.,2.,9.),vec3(1.,1.,0.),Vec3::Y);
        let mut last=Frame{eye:vec4(3.,2.,9.,4.),view:vec4(1.,1.,0.,3.9),weather:vec4(1.,0.4,0.,-0.6),aerial:vec4(1.,2.,-0.6,3.),clip,..Default::default()};
        last.bends[0].base=vec4(5.,0.,6.,2.);
        last.bends[world::MAX_BENDS-1].base=vec4(-3.,1.,9.,0.5);
        // A world that stays where it is keeps every bit.
        let bits=|f:&Frame|bytemuck::bytes_of(f).to_vec();
        assert_eq!(bits(&settle(&last,Vec4::ZERO)),bits(&last));
        let by=vec4(-256.,-64.,128.,0.);
        let now=settle(&last,by);
        assert_eq!((now.eye,now.view,now.origin),(last.eye+by,last.view+by,by));
        assert_eq!((now.weather.w,now.aerial.z,now.bends[0].base),(-64.6,-64.6,last.bends[0].base+by));
        assert_eq!(now.bends[1].base,last.bends[1].base+by);
        assert_eq!(now.bends[world::MAX_BENDS-1].base,last.bends[world::MAX_BENDS-1].base+by);
        for p in [vec3(0.,0.,0.),vec3(4.,1.,-7.),vec3(-30.,8.,-60.)]{
            let old=last.clip.project_point3(p);
            assert!(now.clip.project_point3(p+by.truncate()).abs_diff_eq(old,2e-5),"{p}");
        }
        // Several moves between two frames are one, and the way back leads to the start.
        let back=settle(&settle(&now,vec4(640.,0.,0.,0.)),Vec4::ZERO);
        assert_eq!((back.eye,back.view),(last.eye,last.view));
        assert!(back.clip.abs_diff_eq(last.clip,1e-4));
    }
    #[test]fn players_split_the_display(){
        assert_eq!(split(1,[1280,720]),vec![[0.,0.,1.,1.]]);
        assert_eq!(split(2,[1280,720]),vec![[0.,0.,0.5,1.],[0.5,0.,0.5,1.]]);
        assert_eq!(split(2,[720,1280]),vec![[0.,0.,1.,0.5],[0.,0.5,1.,0.5]]);
        assert_eq!(split(3,[1280,720]).len(),3);
        for n in [4usize,9,16]{
            let grid=split(n,[1280,720]);
            assert_eq!(grid.len(),n);
            // Every pixel belongs to exactly one view.
            let mut covered=vec![0u8;1281*721];
            for r in &grid{let [x,y,w,h]=place(*r,[1281,721]);for j in y..y+h{for i in x..x+w{covered[(j*1281+i)as usize]+=1}}}
            assert!(covered.iter().all(|&c|c==1),"exact pixel coverage failed for {n} views");
        }
        assert_eq!(split(MAX_VIEWS+5,[1280,720]).len(),MAX_VIEWS);
    }
    #[test]fn rects_tile_the_display_without_gaps(){
        assert_eq!(place([0.,0.,0.5,1.],[1281,720]),[0,0,641,720]);
        assert_eq!(place([0.5,0.,0.5,1.],[1281,720]),[641,0,640,720]);
        assert_eq!(place([0.,0.5,1.,0.5],[1280,721]),[0,361,1280,360]);
    }
    #[test]fn an_off_axis_pair_matches_the_symmetric_frustum(){
        let whole=Lens{eye:[1.,2.,3.],target:[0.,1.,-4.],fov:50.,..Default::default()};
        let (w,h)=(1280.,720.);
        let o=whole.optic(w,h);
        let t=(25f32).to_radians().tan();let a=t*w/h;
        let same=Lens{tangents:Some([-a,a,-t,t]),..whole.clone()}.optic(w,h);
        assert!(same.proj.abs_diff_eq(o.proj,1e-6)&&(same.px-o.px).abs()<1e-3);
        // The left half of the frustum maps the centre column to its right edge.
        let left=Lens{tangents:Some([-a,0.,-t,t]),..whole.clone()}.optic(w/2.,h);
        let p=vec4(0.,0.3,-5.,1.);
        let (full,half)=(o.proj*p,left.proj*p);
        assert!((full.x/full.w).abs()<1e-6&&(half.x/half.w-1.).abs()<1e-5);
        assert!((full.y/full.w-half.y/half.w).abs()<1e-6&&(full.z/full.w-half.z/half.w).abs()<1e-6);
        assert!((left.px-o.px).abs()<1e-3);
        assert!((Lens{tangents:Some([-a,0.,-t,t]),..whole.clone()}.vertical()-50.).abs()<1e-4);
    }
    #[test]fn an_orientation_replaces_the_target_direction(){
        let lens=Lens{eye:[1.,2.,3.],target:[1.,2.,-9.],..Default::default()};
        let turned=Lens{orientation:Some([0.,0.,0.,1.]),target:[50.,0.,0.],..lens.clone()};
        assert!(turned.optic(640.,360.).view.abs_diff_eq(lens.optic(640.,360.).view,1e-6));
        let q=Quat::from_rotation_y(0.7);
        let yaw=Lens{orientation:Some(q.to_array()),..lens.clone()}.optic(640.,360.).view;
        let ahead=Vec3::from_array(lens.eye)+q*Vec3::NEG_Z*4.;
        let v=yaw.transform_point3(ahead);
        assert!(v.x.abs()<1e-5&&v.y.abs()<1e-5&&(v.z+4.).abs()<1e-5);
    }
    #[test]fn shared_lighting_reaches_every_view(){
        let focus=Vec3::new(1.,0.,2.);
        let at=|x:f32,z:f32|Lens{target:[x,0.,z],..Default::default()};
        // No views or one view: exactly the single-camera placement.
        assert_eq!(anchor(focus,30.,&[]),(focus,30.));
        assert_eq!(anchor(focus,30.,&[at(9.,9.)]),(focus,30.));
        // Two players 40 m apart: centred between them, both inside the near cascade.
        let (center,size)=anchor(focus,30.,&[at(-20.,0.),at(20.,0.)]);
        assert!(center.abs_diff_eq(Vec3::ZERO,1e-6)&&size>=2.*20.+18.);
        // Close together keeps the authored size; far apart stops at the far cascade.
        assert_eq!(anchor(focus,40.,&[at(0.,0.),at(1.,0.)]).1,40.);
        assert_eq!(anchor(focus,30.,&[at(-500.,0.),at(500.,0.)]).1,148.);
    }
    #[test]fn bad_views_are_rejected(){
        for lens in [Lens{rect:[0.5,0.,0.6,1.],..Default::default()},Lens{rect:[0.,0.,0.,1.],..Default::default()},
                     Lens{orientation:Some([0.,0.,0.,2.]),..Default::default()},Lens{tangents:Some([0.2,0.1,-1.,1.]),..Default::default()},
                     Lens{fov:f32::NAN,..Default::default()},
                     Lens{near_meters:Some(0.0),..Default::default()},
                     Lens{far_meters:Some(f32::NAN),..Default::default()},
                     Lens{near_meters:Some(10.),far_meters:Some(10.),..Default::default()}]{
            assert!(lens.check().is_err(),"{lens:?}")
        }
        assert!(Lens::default().check().is_ok());
        assert!(Lens{near_meters:Some(0.01),far_meters:Some(1000.),..Default::default()}.check().is_ok());
        assert!(Lens{near_meters:Some(0.07),far_meters:Some(2000.),..Default::default()}.check().is_ok());
        assert!(Lens{near_meters:Some(0.5),far_meters:Some(10000.),..Default::default()}.check().is_ok());
        assert!(Lens{viewmodel_fov:Some(60.),viewmodel_near_meters:Some(0.01),viewmodel:Some(true),..Default::default()}.check().is_ok());
        assert!(Lens{viewmodel_fov:Some(9.),..Default::default()}.check().is_err());
        assert!(Lens{viewmodel_fov:Some(121.),..Default::default()}.check().is_err());
        assert!(Lens{viewmodel_near_meters:Some(0.001),..Default::default()}.check().is_err());
        assert!(Lens{viewmodel_near_meters:Some(1.1),..Default::default()}.check().is_err());
    }
    #[test]fn viewmodel_visibility_defaults_and_independent_projection(){
        // Primary view defaults on, respects explicit false; secondary views default off, respect explicit true.
        assert!(viewmodel_enabled(0,None,None,false));
        assert!(!viewmodel_enabled(0,None,Some(false),false));
        assert!(!viewmodel_enabled(0,Some(false),Some(true),false));
        assert!(!viewmodel_enabled(1,None,None,false));
        assert!(!viewmodel_enabled(1,None,Some(true),false));
        assert!(viewmodel_enabled(1,Some(true),None,false));
        // Stereo eyes inherit primary camera opt-in/out so both eyes match.
        assert!(viewmodel_enabled(1,None,None,true));
        assert!(!viewmodel_enabled(1,None,Some(false),true));

        // Independent viewmodel FOV and tight 0.01 m near clip.
        let (p_narrow,px_narrow,near,far)=viewmodel_projection(95.,None,Some(50.),Some(0.01),1280.,720.);
        let (p_wide,px_wide,_,_)=viewmodel_projection(95.,None,Some(90.),Some(0.01),1280.,720.);
        assert_eq!((near,far),(0.01,DEFAULT_VIEWMODEL_FAR));
        assert!(px_narrow>px_wide*1.5);
        // Point at 0.02 m (inside world 0.07 m near clip) stays cleanly inside viewmodel Reverse-Z [0, 1].
        let tip=p_narrow.project_point3(vec3(0.,0.,-0.02));
        assert!(tip.z>0.&&tip.z<1.,"tip z={}",tip.z);
        // Narrower viewmodel FOV projects an off-axis point larger on screen than wider FOV.
        let edge_narrow=p_narrow.project_point3(vec3(0.2,0.,-1.));
        let edge_wide=p_wide.project_point3(vec3(0.2,0.,-1.));
        assert!(edge_narrow.x>edge_wide.x*1.5);
    }
    #[test]fn reverse_z_endpoints_and_analytic_inverse_round_trip(){
        let cases=[
            (DEFAULT_NEAR,DEFAULT_FAR,None,Vec2::ZERO,[12.,40.,80.]),
            (0.01,18.,None,vec2(0.001,-0.002),[0.5,1.2,3.4]),
            (0.07,2000.,None,vec2(-0.0005,0.0008),[420.,510.,680.]),
            (0.5,10000.,Some([-0.9,0.7,-0.6,0.8]),vec2(0.0003,-0.0004),[-900.,320.,1100.]),
        ];
        for (near,far,tangents,jitter,eye) in cases{
            let lens=Lens{eye,target:[eye[0]-10.,eye[1]-30.,eye[2]-50.],fov:32.,roll:0.15,near_meters:Some(near),far_meters:Some(far),tangents,..Default::default()};
            let o=lens.optic(1600.,900.);
            assert_eq!((o.near,o.far,o.directed),(near,far,true));
            let clip=Mat4::from_translation(jitter.extend(0.))*o.proj*o.view;
            let (inv_clip,dir)=inverse_clip_reverse_z(o.view,o.proj,jitter,Vec3::from_array(eye),near,far);
            // Reverse-Z maps near -> 1.0 and far -> 0.0 along camera -Z.
            let near_ndc=o.proj.project_point3(vec3(0.,0.,-near));
            let far_ndc=o.proj.project_point3(vec3(0.,0.,-far));
            assert!((near_ndc.z-1.).abs()<1e-5,"near={near} far={far} z={}",near_ndc.z);
            assert!(far_ndc.z.abs()<1e-5,"near={near} far={far} z={}",far_ndc.z);
            // Round-trip world points via inv_clip and via eye + ray * axial(z).
            for frac in [0.002f32,0.1,0.5,0.95]{
                let axial=near+(far-near)*frac;
                let world=Vec3::from_array(eye)+dir*axial+inv_clip.x_axis.truncate()*0.3*axial-inv_clip.y_axis.truncate()*0.2*axial;
                let c=clip*world.extend(1.);
                let ndc=c.truncate()/c.w;
                assert!(ndc.z>0.&&ndc.z<1.,"axial={axial} ndc={ndc:?}");
                let h=inv_clip*ndc.extend(1.);
                let back=h.truncate()/h.w;
                let axial_back=near*far/(near+ndc.z*(far-near));
                let ray_back=Vec3::from_array(eye)+(dir+inv_clip.x_axis.truncate()*ndc.x+inv_clip.y_axis.truncate()*ndc.y)*axial_back;
                let tol=(axial*1e-4).max(1e-3);
                assert!((axial_back-axial).abs()<tol,"axial mismatch: {axial_back} vs {axial}");
                assert!(back.distance(world)<tol,"inv_clip mismatch: {back:?} vs {world:?}");
                assert!(ray_back.distance(world)<tol,"ray_back mismatch: {ray_back:?} vs {world:?}");
            }
        }
    }
    #[test]fn reverse_z_resolves_thin_markings_at_tactical_and_overview_distances(){
        // ER-01 (19 mm at 300 m), ER-02 (46.5 mm at 300 m), and ER-04 (20 mm at 1000 m with far=2000 m).
        let checks=[
            (DEFAULT_NEAR,DEFAULT_FAR,230.0f32,0.019f32),
            (DEFAULT_NEAR,DEFAULT_FAR,300.0f32,0.019f32),
            (DEFAULT_NEAR,DEFAULT_FAR,300.0f32,0.0465f32),
            (DEFAULT_NEAR,2000.0f32,1000.0f32,0.020f32),
        ];
        for (near,far,dist,gap) in checks{
            let proj=perspective_reverse_z(32f32.to_radians(),16./9.,near,far);
            let z_at=|d:f32|{let c=proj*vec4(0.,0.,-d,1.);c.z/c.w};
            let z_top=z_at(dist-gap);
            let z_base=z_at(dist);
            assert!(z_top>z_base,"Reverse-Z must place top surface in front of base: top={z_top:?} base={z_base:?}");
            let ulps=z_top.to_bits()-z_base.to_bits();
            assert!(ulps>=50,"expected generous Reverse-Z ULP separation for gap={gap}m at {dist}m (far={far}m), got {ulps} ULPs");
        }
        // Long Reverse-Z far planes (up to 10,000 km) preserve depth order and analytic inverse.
        let [near,far]=planes(Some([0.01,1e7]),None,false,false).unwrap().unwrap();
        let proj=perspective_reverse_z(45f32.to_radians(),16./9.,near,far);
        let z_at=|d:f32|{let c=proj*vec4(0.,0.,-d,1.);c.z/c.w};
        let z_near=z_at(100_000. - 1.0);
        let z_far=z_at(100_000.);
        assert!(z_near>z_far&&z_far>0.,"Reverse-Z must separate 1 m at 100 km with far=1e7 m");
    }
}
