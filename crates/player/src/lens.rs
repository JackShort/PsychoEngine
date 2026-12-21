//! Camera and placement of one view in a multi-view frame. Pure math, so it
//! is tested natively; the renderer side is in `views.rs`.
use art::*;
use serde::Deserialize;

pub(crate) const MAX_VIEWS:usize=4;
const NEAR:f32=0.07;
const FAR:f32=490.;
pub(crate) const DEFAULT_PLANES: [f32; 2] = [NEAR, FAR];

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
    // Match cinema's limits, checking in f64 before narrowing the GPU values.
    if !(near >= 0.01 && far <= 10000. && far >= near * 1.0001 && far <= near * 100000.) {
        return Err(if offline {
            "invalid offline filmClip planes"
        } else {
            "clip needs [near, far] in metres with 0.01 <= near, near * 1.0001 <= far <= 10000 and far / near <= 100000"
        });
    }
    Ok(Some([near as f32, far as f32]))
}

/// Exact camera-space form of the inverse, with a homogeneous inverse
/// distance of (1-z)/near + z/far. Keep the first two columns independent
/// of camera translation so depth reconstruction can use them as a ray basis.
pub(crate) fn inverse_clip(view: Mat4, proj: Mat4, jitter: Vec2, eye: Vec3, near: f32, far: f32) -> Mat4 {
    let right = view.row(0).truncate() / proj.x_axis.x;
    let up = view.row(1).truncate() / proj.y_axis.y;
    let direction = -view.row(2).truncate() - right * jitter.x - up * jitter.y;
    let origin = eye.extend(1.);
    Mat4::from_cols(
        right.extend(0.),
        up.extend(0.),
        origin * (far.recip() - near.recip()),
        direction.extend(0.) + origin * near.recip(),
    )
}

/// One camera of a multi-view frame.
#[derive(Deserialize,Clone,Debug)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct Lens{
    pub eye:[f32;3],pub target:[f32;3],pub fov:f32,pub roll:f32,
    /// Left, top, width and height as fractions of the display.
    pub rect:[f32;4],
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
    fn default()->Self{Self{eye:[0.,52.,59.],target:[0.;3],fov:49.,roll:0.,rect:[0.,0.,1.,1.],orientation:None,tangents:None,cut:false}}
}
pub(crate) struct Optic{pub view:Mat4,pub proj:Mat4,pub px:f32}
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
    /// View and projection for a target of `width` by `height` pixels, using
    /// the fixed live clip planes that the shaders assume.
    pub fn optic(&self,width:f32,height:f32)->Optic{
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
                let mut proj=Mat4::perspective_rh(2.*((t-b)*0.5).atan(),(r-l)/(t-b),NEAR,FAR);
                // Shear the frustum off axis. Depth rows are unchanged.
                proj.z_axis.x=(r+l)/(r-l);
                proj.z_axis.y=(t+b)/(t-b);
                Optic{view,proj,px:height/(t-b)}
            }
            None=>{
                let fov=self.fov.clamp(5.,155.).to_radians();
                Optic{view,proj:Mat4::perspective_rh(fov,width/height,NEAR,FAR),px:height/(2.*(fov*0.5).tan())}
            }
        }
    }
}
/// Screen areas for local players: two side by side on a landscape display
/// and stacked on a portrait one, three or four in a two by two grid with
/// the fourth corner left dark for three.
pub(crate) fn split(players:usize,[w,h]:[u32;2])->Vec<[f32;4]>{
    match players{
        0|1=>vec![[0.,0.,1.,1.]],
        2 if w>=h=>vec![[0.,0.,0.5,1.],[0.5,0.,0.5,1.]],
        2=>vec![[0.,0.,1.,0.5],[0.,0.5,1.,0.5]],
        n=>[[0.,0.,0.5,0.5],[0.5,0.,0.5,0.5],[0.,0.5,0.5,0.5],[0.5,0.5,0.5,0.5]][..n.min(MAX_VIEWS)].to_vec(),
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
        for invalid in [[0., 490.], [0.01, 1001.], [10., 10.0001], [5., 10001.], [f64::NAN, 1.]] {
            assert!(planes(Some(invalid), None, false, false).is_err());
            assert!(planes(None, Some(invalid), true, false).is_err());
        }
    }
    #[test]
    fn distant_layers_keep_their_order_through_jitter_and_reconstruction() {
        let [n, z] = planes(Some([12., 1600.]), None, false, false).unwrap().unwrap();
        let proj = Mat4::perspective_rh(32f32.to_radians(), 16./9., n, z);
        let forward = vec3(-0.4, -0.7, -0.6).normalize();
        for distance in [300., 800., 1100.] {
            let surface = vec3(50., 20., -30.);
            let eye = surface - distance * forward;
            let view = Mat4::look_to_rh(eye, forward, Vec3::Y);
            for jitter in [vec2(0., -0.00037), vec2(-0.00055, 0.00096)] {
                let clip = tr(jitter.x, jitter.y, 0.) * proj * view;
                let inv = inverse_clip(view, proj, jitter, eye, n, z);
                let front = clip.project_point3(surface);
                let behind = clip.project_point3(surface - Vec3::Y * 0.0465);
                assert!(front.z > 0. && behind.z < 1. && front.z < behind.z);
                // Same axial distance and ray reconstruction as the shared shader.
                let d = n * z / (n + (1. - front.z) * (z - n));
                let shift = front.truncate() - jitter;
                let ray = clip.row(3).truncate() + inv.x_axis.truncate() * shift.x + inv.y_axis.truncate() * shift.y;
                assert!((eye + d * ray).distance(surface) < 0.02);
            }
        }
    }
    #[test]fn players_split_the_display(){
        assert_eq!(split(1,[1280,720]),vec![[0.,0.,1.,1.]]);
        assert_eq!(split(2,[1280,720]),vec![[0.,0.,0.5,1.],[0.5,0.,0.5,1.]]);
        assert_eq!(split(2,[720,1280]),vec![[0.,0.,1.,0.5],[0.,0.5,1.,0.5]]);
        assert_eq!(split(3,[1280,720]).len(),3);
        let four=split(9,[1280,720]);
        assert_eq!(four.len(),4);
        // Every pixel belongs to exactly one view.
        let mut covered=vec![0u8;1281*721];
        for r in &four{let [x,y,w,h]=place(*r,[1281,721]);for j in y..y+h{for i in x..x+w{covered[(j*1281+i)as usize]+=1}}}
        assert!(covered.iter().all(|&c|c==1));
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
                     Lens{fov:f32::NAN,..Default::default()}]{
            assert!(lens.check().is_err(),"{lens:?}")
        }
        assert!(Lens::default().check().is_ok());
    }
}
