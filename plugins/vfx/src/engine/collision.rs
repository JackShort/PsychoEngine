//! Bounded trilinear samples in world metres. Distances are positive
//! outside a surface. A missing cell never extrapolates an infinite wall.
use super::*;
use plan::{Module,GRID_SHIFT,SCENE,SDF,SENSORS,IGNORE_OWNER};

pub(super) fn valid(m: &Module, table: &[Vec4; 32], used: usize) -> bool {
    let which = m.mode & (WATER | TERRAIN | SCENE | SDF);
    if which.count_ones() > 1 || m.mode & 12 != 0 || !(0.0..=100.).contains(&m.a[1]) ||
        !(0.0..=1.).contains(&m.a[2]) || !(0.0..=1.).contains(&m.a[3]) {
        return false;
    }
    if which != SCENE && m.mode & (SENSORS|IGNORE_OWNER) != 0 { return false; }
    let first=((m.mode>>GRID_SHIFT)&31) as usize;
    if which != SDF && first != 0 {return false}
    if which == SCENE {
        return (m.a[1]==0. || m.a[1]>=0.001)
            && m.b.iter().all(|x| (0.0..=65535.).contains(x) && *x as u32 as f32==*x)
            && (m.b[0] != 0. || m.b[1] != 0.)
            && (m.b[2] != 0. || m.b[3] != 0.);
    }
    if which != SDF { return true; }
    let dim=table[first];
    if first<used || !finite(dim) || m.b[3]<0.0001 ||
        !dim[..3].iter().all(|x| (2.0..=31.).contains(x) && *x as usize as f32==*x) {
        return false;
    }
    let count=(dim[0]*dim[1]*dim[2]) as usize;
    let end=first+1+count.div_ceil(4);
    end<=32 && table[first+1..end].iter().all(|p|finite(*p))
}
#[inline(never)]
pub(super) fn sample(table:&[Vec4;32], m:&Module, p:Vec3, tick:u32) -> Option<Surface> {
    let head=((m.mode>>GRID_SHIFT)&31) as usize;
    let dim=table[head];
    let q=scale(sub(p,xyz(m.b)),1./m.b[3]);
    if !(0..3).all(|j|q[j]>=0.&&q[j]<=dim[j]-1.) {return None}
    let mut base=[0usize;3];
    let mut t=[0.;3];
    for i in 0..3 {
        base[i]=(q[i] as usize).min(dim[i] as usize-2);
        t[i]=q[i]-base[i] as f32;
    }
    let index=(base[2]*dim[1] as usize+base[1])*dim[0] as usize+base[0];
    let w=dim[0] as usize;
    let slab=w*dim[1] as usize;
    let at=|offset:usize| {
        let n=index+offset;
        table[head+1+(n>>2)][n & 3]
    };
    let blend=|a:f32,b:f32,u:f32|a+(b-a)*u;
    let x=|offset:usize|blend(at(offset),at(offset+1),t[0]);
    let dx=|offset:usize|at(offset+1)-at(offset);
    let a=x(0); let b=x(w); let c=x(slab); let d=x(slab+w);
    let v=blend(a,b,t[1]);
    let h=blend(c,d,t[1]);
    let distance=blend(v,h,t[2]);
    if distance>m.a[1] {return Some(Surface::default())}
    let normal=unit([
        blend(blend(dx(0),dx(w),t[1]),blend(dx(slab),dx(slab+w),t[1]),t[2]),
        blend(b-a,d-c,t[2]),h-v]);
    if !finite(normal)||normal==[0.;3] {return None}
    Some(Surface{tick,wet:1,point:sub(p,scale(normal,distance)),normal,velocity:[0.;3]})
}
