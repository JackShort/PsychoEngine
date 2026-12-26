//! Camera view frustum and multi-view sight helpers.
use art::*;

#[derive(Clone,Copy)]
pub struct View{
 pub eye:Vec3,pub clip:Mat4,pub px:f32,pub compact:bool
}
impl View{
 pub fn visible(&self,p:Vec3,r:f32)->bool{
    let s=self.clip*p.extend(1.);
    let rx=self.clip.row(0).truncate().length()*r*1.45;
    let ry=self.clip.row(1).truncate().length()*r*1.45;
    s.w> -r&&s.x.abs()<=s.w+rx&&s.y.abs()<=s.w+ry
 }
 /// Exact six-plane frustum test for a world-space AABB expanded by `pad`.
 /// Uses WebGPU near (`z >= 0`) for perspective matrices and symmetric depth
 /// (`w + z >= 0`) for orthographic / scale test matrices where row 3 is constant.
 pub fn visible_box(&self,lo:Vec3,hi:Vec3,pad:f32)->bool{
    BoxTest::new(self).visible(lo,hi,pad)
 }
}
/// Plane extents are constant across all the props drawn by one camera.
/// Retain the same mid-point transform and order of operations at the clip edges.
#[derive(Clone,Copy)]
pub(crate) struct BoxTest {
    clip: Mat4,
    planes: [Vec3;6],
    perspective: bool,
}
impl BoxTest {
    pub fn new(view: &View) -> Self {
        let clip = view.clip;
        let x = clip.row(0).truncate();
        let y = clip.row(1).truncate();
        let z = clip.row(2).truncate();
        let w = clip.row(3).truncate();
        let perspective = w != Vec3::ZERO;
        let planes = [(w+x).abs(),(w-x).abs(),(w+y).abs(),(w-y).abs(),
            if perspective { z.abs() } else { (w+z).abs() }, (w-z).abs()];
        Self { clip, planes, perspective }
    }
    #[inline]
    pub fn visible(&self,lo:Vec3,hi:Vec3,pad:f32)->bool {
        let mid = (lo+hi)*0.5;
        let ext = (hi-lo)*0.5+Vec3::splat(pad);
        let p = self.clip*mid.extend(1.);
        p.w+p.x >= -self.planes[0].dot(ext)
            && p.w-p.x >= -self.planes[1].dot(ext)
            && p.w+p.y >= -self.planes[2].dot(ext)
            && p.w-p.y >= -self.planes[3].dot(ext)
            && (if self.perspective { p.z } else { p.w+p.z }) >= -self.planes[4].dot(ext)
            && p.w-p.z >= -self.planes[5].dot(ext)
    }
}
/// Every camera that draws one presentation. Scene extraction runs once for
/// all of them: it keeps what any view sees and refines for the view that sees
/// it largest, so one model list and one set of previous poses serve
/// every view. With a single view each query is that view's own answer.
#[derive(Clone,Copy)]
pub struct Sight<'a>(&'a [View]);
impl<'a> From<&'a View> for Sight<'a>{
 fn from(view:&'a View)->Self{Self(std::slice::from_ref(view))}
}
impl<'a> Sight<'a>{
 /// `views` must not be empty.
 pub fn new(views:&'a [View])->Self{assert!(!views.is_empty());Self(views)}
 pub fn views(&self)->&'a [View]{self.0}
 pub fn first(&self)->&'a View{&self.0[0]}
 pub fn visible(&self,p:Vec3,r:f32)->bool{self.0.iter().any(|v|v.visible(p,r))}
 pub fn visible_box(&self,lo:Vec3,hi:Vec3,pad:f32)->bool{self.0.iter().any(|v|v.visible_box(lo,hi,pad))}
 /// Distance to the closest eye, whether or not that view faces the point.
 pub fn distance(&self,p:Vec3)->f32{self.0.iter().map(|v|v.eye.distance(p)).fold(f32::MAX,f32::min)}
 pub fn distance_squared(&self,p:Vec3)->f32{self.0.iter().map(|v|v.eye.distance_squared(p)).fold(f32::MAX,f32::min)}
 /// The view in which a bounding sphere projects largest. Views that see the
 /// sphere win over views that do not.
 pub fn nearest(&self,p:Vec3,r:f32)->&'a View{
    let mut best=&self.0[0];
    if self.0.len()>1{
        let score=|v:&View|(v.visible(p,r),v.px/v.eye.distance(p).max(0.1));
        let mut top=score(best);
        for v in &self.0[1..]{
            let s=score(v);
            if (s.0&&!top.0)||(s.0==top.0&&s.1>top.1){best=v;top=s}
        }
    }
    best
 }
}

#[cfg(test)] mod tests{
 use super::*;
 #[test]fn sight_keeps_what_any_view_sees_and_refines_for_the_largest(){
    let look=|eye:Vec3,to:Vec3,px:f32|View{eye,clip:Mat4::perspective_rh(0.85,1.78,0.08,350.)*Mat4::look_at_rh(eye,to,Vec3::Y),px,compact:false};
    let west=look(vec3(-40.,2.,0.),vec3(-80.,2.,0.),760.);
    let east=look(vec3(40.,2.,0.),vec3(80.,2.,0.),760.);
    let p=vec3(60.,2.,0.);
    // One view answers for itself, bit for bit.
    let alone=Sight::from(&west);
    assert!(std::ptr::eq(alone.nearest(p,1.),&west));
    assert_eq!(alone.visible(p,1.),west.visible(p,1.));
    assert_eq!(alone.distance(p).to_bits(),west.eye.distance(p).to_bits());
    assert_eq!(alone.distance_squared(p).to_bits(),west.eye.distance_squared(p).to_bits());
    let views=[west,east];
    let both=Sight::new(&views);
    assert!(!west.visible(p,1.)&&east.visible(p,1.)&&both.visible(p,1.));
    assert!(std::ptr::eq(both.nearest(p,1.),&views[1]));
    assert_eq!(both.distance(p),20.);
    // A view that faces the point wins over a closer one that looks away.
    let behind=vec3(-30.,2.,0.);
    let facing=look(vec3(60.,2.,0.),behind,760.);
    let pair=[west,facing];
    assert!(!west.visible(behind,1.)&&facing.visible(behind,1.));
    assert!(std::ptr::eq(Sight::new(&pair).nearest(behind,1.),&pair[1]));
    assert_eq!(Sight::new(&pair).distance(behind),10.);
    // Seen by neither, the larger projection decides.
    let hidden=vec3(0.,2.,300.);
    let sharp=View{px:2000.,..west};
    let two=[east,sharp];
    assert!(!Sight::new(&two).visible(hidden,1.));
    assert!(std::ptr::eq(Sight::new(&two).nearest(hidden,1.),&two[1]));
 }
 #[test]fn visible_box_culls_ground_beneath_upward_sky_camera(){
    let eye=vec3(15.,2.,15.);
    // Look straight up at empty sky (up vector along -Z).
    let sky=View{
        eye,
        clip:Mat4::perspective_rh(0.85,1.78,0.1,350.)*Mat4::look_at_rh(eye,eye+Vec3::Y*100.,Vec3::NEG_Z),
        px:760.,
        compact:false,
    };
    // Flat ground chunk directly below the camera is behind the near plane,
    // even though its bounding sphere would overlap the eye.
    assert!(!sky.visible_box(vec3(-10.,-0.5,-10.),vec3(40.,0.25,40.),0.));
    // A tall roof directly above the camera remains visible.
    assert!(sky.visible_box(vec3(10.,12.,10.),vec3(20.,18.,20.),0.));
    // A chunk off to the side at ground height is outside the upward frustum.
    assert!(!sky.visible_box(vec3(60.,0.,60.),vec3(85.,10.,85.),0.));
 }
}
