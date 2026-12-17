//! Original modular cast. Each segment is modelled around its own anatomical pivot.
//! Replacing a piece does not change animation or the lifetime of a game object.
use super::*;
pub const BODY:usize=0;
pub const RIDER:usize=1;
pub const HORSE:usize=2;
pub const ENGINE:usize=3;
pub const GUIDON:usize=4;
pub const RIG_TYPES:usize=5;
pub use world::visual::ensemble::{JOINTS,LEVELS,LEG,HIP,MOUNT,SADDLE};

const LINEN:Surface=mat(0xf9e9c3,FABRIC);
const BRASS:Surface=mat(0xffc55d,METAL);
const GOLD:Surface=mat(0xf9ca63,BASE);
const PLATE:Surface=mat(0xb8c0c2,METAL);
const STEEL:Surface=mat(0x727d87,METAL);
const MAIL:Surface=mat(0x404856,METAL);
const LEATHER:Surface=mat(0x53322a,WOOD);
const TAN:Surface=mat(0x95603f,WOOD);
const BOOT:Surface=mat(0x35262a,BASE);
const TEAM_COLOR:Surface=mat(0xffffff,TEAM);
const BADGE_COLOR:Surface=mat(0xffffff,BADGE);
const HIDE:Surface=mat(0xffffff,FUR);
const COAL:Surface=mat(0x241d21,HAIR);
const FACE:Surface=mat(0xf3b286,SKIN);

pub fn model(kind:usize,tier:usize)->Mesh{
    let mut m=Mesh::default();
    match kind{
        BODY|RIDER=>knight(&mut m,tier,kind==RIDER),
        HORSE=>charger(&mut m,tier),
        ENGINE=>sunwheel(&mut m,tier),
        GUIDON=>guidon(&mut m,tier),
        _=>{}
    }
    m
}
fn kite(m:&mut Mesh,t:usize){
    let rows=[[0.393,0.237],[0.313,0.299],[-0.084,0.259],[-0.296,0.143],[-0.452,0.002]];
    for k in 0..if t==2{2}else{3}{
       let z=k as f32*0.03;
       let r=[1.,0.94,0.856][k];
       let surface=[LEATHER,GOLD,BADGE_COLOR][if t==2&&k==1{2}else{k}];
       for pair in rows.windows(2){
          let a=pair[0];let b=pair[1];
          let offset=m.verts.len()as u32;
          for [x,y] in [[-b[1],b[0]],[b[1],b[0]],[a[1],a[0]],[-a[1],a[0]]]{
             m.vert(vec3(x*r,y*r,z-y.abs()*0.094),vec3(x*1.4,y*0.85,1.),surface,vec2(0.5+x*1.69,0.474-y*1.17));
          }
          m.face(offset,offset+1,offset+2,offset+3);
       }
    }
    if t==0{
       for x in [-0.213,0.213]{for y in [-0.116,0.298]{m.oval(vec3(x,y,0.069-y.abs()*0.088),Vec3::splat(0.022),BRASS,6,3)}}
    }
}
fn knight(m:&mut Mesh,t:usize,mounted:bool){
    let high=t==0;let far=t==2;
    let n=[12,8,5][t];
    // A gambeson under a surcoat, belted at the hips.
    m.bone(0).frustum(Vec3::NEG_Y*0.248,Vec3::Y*0.174,if mounted{0.252}else{0.312},0.204,TEAM_COLOR,n);
    m.bone(1);
    m.rings(Vec3::ZERO,&[
      [0.04,0.208,0.144,0.],[0.273,0.255,0.189,0.015],[0.43,0.277,0.186,0.014],[0.533,0.124,0.143,0.]
    ],TEAM_COLOR,n);
    m.cylinder(vec3(0.,0.104,0.),0.104,0.232,LEATHER,n);
    if !far{
      m.slab(0.,0.103,0.231,0.124,0.097,0.029,BRASS);
      m.slab(0.,0.103,0.249,0.067,0.051,0.019,LEATHER);
      m.frustum(vec3(0.,0.459,0.008),vec3(0.,0.61,0.),0.189,0.145,MAIL,n);
      m.local(tr(0.,0.32,0.211)*Mat4::from_rotation_x(0.03),|m|{
          m.quad_n([vec3(-0.106,-0.12,0.),vec3(0.106,-0.12,0.),vec3(0.106,0.12,0.),vec3(-0.106,0.12,0.)],Vec3::Z,BADGE_COLOR)
      });
      m.local(Mat4::from_scale(vec3(1.,1.,0.91)),|m|{
          m.cylinder(Vec3::Y*0.52,0.079,0.243,TEAM_COLOR.shade(0.82),n);
      });
    }
    if high{
       m.beam(vec3(-0.226,0.473,0.125),vec3(0.128,0.12,0.178),0.068,0.046,TAN);
       m.oval(vec3(-0.198,0.452,0.161),vec3(0.054,0.055,0.027),BRASS,9,4);
       m.slab(-0.224,0.057,0.057,0.121,0.166,0.143,TAN);
       m.slab(-0.224,0.08,0.132,0.113,0.065,0.024,LEATHER);
       for k in -3i32..=3{
          let z=(k as f32*0.49).cos();
          m.slab((k as f32*0.49).sin()*0.228,0.098,0.23*z,0.017,0.028,0.019,BRASS);
       }
       m.bone(0).frustum(Vec3::NEG_Y*0.257,Vec3::NEG_Y*0.229,if mounted{0.258}else{0.317},if mounted{0.255}else{0.312},BRASS,n);
    }
    // Head pivot at the base of the neck.
    m.bone(2);
    if !far{
       m.oval(vec3(0.,0.166,0.026),vec3(0.172,0.214,0.171),FACE,n,7);
       m.oval(vec3(0.,0.055,0.063),vec3(0.161,0.116,0.142),mat(0x694635,HAIR),n,5);
       m.slab(0.,0.129,0.199,0.055,0.086,0.056,FACE.shade(0.94));
       if high{
          for s in [-1.,1.]{
             m.oval(vec3(s*0.072,0.169,0.174),vec3(0.033,0.017,0.013),mat(0xfff1d9,EYE),9,5);
             m.oval(vec3(s*0.071,0.168,0.186),vec3(0.016,0.016,0.008),mat(0x2a1d18,EYE),8,4);
             m.beam(vec3(0.035*s,0.194,0.202),vec3(0.112*s,0.201,0.174),0.025,0.025,COAL);
             m.beam(vec3(0.004*s,0.095,0.209),vec3(0.091*s,0.072,0.192),0.035,0.026,mat(0x5a3423,HAIR));
          }
          m.slab(0.,0.047,0.204,0.093,0.015,0.009,mat(0x261c1b,BASE));
       }
       m.frustum(vec3(0.,0.198,0.),vec3(0.,0.245,0.),0.227,0.218,BRASS,n);
       for s in [-1.,1.]{
          m.local(tr(s*0.153,0.102,0.074)*rot(s*0.619)*Mat4::from_rotation_z(-s*0.152),|m|{
             m.slab(0.,0.,0.,0.069,0.221,0.163,STEEL);
             m.slab(0.,-0.094,0.083,0.079,0.043,0.015,BRASS)
          })
       }
    }else{
       m.cylinder(vec3(0.,0.107,0.011),0.25,0.17,MAIL,n);
       m.slab(0.,0.118,0.151,0.215,0.152,0.074,FACE);
    }
    m.rings(Vec3::ZERO,&[
        [0.226,0.217,0.236,0.003],[0.332,0.192,0.187,0.001],[0.404,0.129,0.137,0.0],[0.454,0.012,0.012,0.]
    ],PLATE,n);
    m.cylinder(vec3(0.,0.238,0.006),0.047,0.233,if far{BRASS}else{STEEL},n);
    if !far{
       m.frustum(vec3(0.,0.395,0.0),vec3(0.,0.48,0.),0.118,0.057,BRASS,n);
       m.beam(vec3(0.,0.387,0.116),vec3(0.,0.245,0.247),0.051,0.032,BRASS);
       for i in 0..if high{6}else{2}{
          let t=i as f32*0.473;
          m.local(tr((t*5.).cos()*0.022,0.534,-0.034-t*0.03)*Mat4::from_rotation_x(-0.53-t*0.27),|m|{
              m.oval(Vec3::ZERO,vec3(0.054,0.157,0.068),TEAM_COLOR.shade(1.09-t*0.122),6,4)
          });
       }
    }else{
       m.frustum(vec3(0.,0.414,0.),vec3(0.,0.652,-0.177),0.098,0.058,TEAM_COLOR,n);
    }
    for i in 0u8..2{
       let side=i as f32*2.-1.;
       m.bone(3+i).frustum(Vec3::ZERO,Vec3::NEG_Y*0.31,0.118,0.092,MAIL,n);
       if far{
          m.cylinder(Vec3::NEG_Y*0.036,0.207,0.154,PLATE,5)
       }else{
          m.oval(vec3(0.036*side,0.,0.0),vec3(0.161,0.136,0.181),PLATE,n,5);
          m.cylinder(vec3(0.036*side,-0.063,0.),0.057,0.172,BRASS,n);
          m.cylinder(vec3(0.03*side,-0.108,0.),0.054,0.15,STEEL,n);
       }
       m.bone(5+i).frustum(Vec3::ZERO,Vec3::NEG_Y*0.261,0.096,0.067,if far{LEATHER}else{STEEL},n);
       if !far{
         for y in [-0.051,-0.211]{m.cylinder(Vec3::Y*y,0.03,0.099,LEATHER,n)}
         m.oval(Vec3::NEG_Y*0.296,vec3(0.087,0.111,0.097),TAN,n,4);
       }else{m.cylinder(Vec3::NEG_Y*0.272,0.123,0.093,TAN,n)}
       m.bone(7+i).frustum(Vec3::Y*0.034,Vec3::NEG_Y*LEG,0.118,0.102,MAIL,n);
       m.bone(9+i).frustum(Vec3::Y*0.018,Vec3::NEG_Y*LEG,0.11,0.081,LEATHER,n);
       if !far{
          m.cylinder(vec3(0.,-0.09,0.),0.072,0.126,TAN,n);
          m.oval(vec3(0.,0.,0.081),vec3(0.113,0.134,0.072),STEEL,n,4);
          m.cylinder(Vec3::NEG_Y*0.368,0.063,0.105,BOOT,n);
       }
       m.bone(11+i);
       if far{m.slab(0.,-0.035,0.046,0.168,0.158,0.275,BOOT)}
       else{
          m.oval(vec3(0.,-0.015,0.063),vec3(0.106,0.089,0.175),LEATHER,n,4);
          m.slab(0.,-0.082,0.061,0.181,0.054,0.291,BOOT);
       }
    }
    m.bone(13);kite(m,t);
    // The raised hand carries a small ceremonial pennon.
    m.bone(14);
    m.cylinder(vec3(0.,0.251,0.),1.54,0.031,LEATHER,if far{4}else{7});
    m.frustum(Vec3::Y*0.99,Vec3::Y*1.124,0.061,0.032,BRASS,6);
    if !far{m.oval(Vec3::Y*1.1,Vec3::splat(0.058),BRASS,6,4)}
    m.triangle(vec3(0.,0.989,0.),vec3(-0.392,0.87,-0.09),vec3(0.,0.756,0.),TEAM_COLOR);
    cape(m,t,mounted);
}
pub fn regalia(m:&mut Mesh,t:usize){
    m.bone(13);
    m.local(Mat4::from_scale(Vec3::splat(0.89)),|m|kite(m,t));
    cape(m,t,false);
}
fn cape(m:&mut Mesh,t:usize,mounted:bool){
    m.bone(cloth::BACK);
    let panel=cloth::Pattern{width:0.493,hem:0.806,length:if mounted{0.769}else{0.882},
        wrap:0.036,trail:0.234,pleats:3.46,depth:[0.044,0.027,0.008][t]};
    // Pleats release below the shoulder seam. Allow clearance for the
    // moving shoulder plates without moving the collar off the spine.
    let drape=|u,v|{
        let mut p=panel.point(u,v);
        p.z*=0.37+0.63*landscape::smooth(0.,0.66,v);
        p.z-=0.056*landscape::smooth(0.,0.17,v)*(1.-landscape::smooth(0.27,0.73,v));
        p
    };
    fabric(m,[19,7,2][t],[6,3,2][t],1.,0xe9e7de,drape);
    if t==0{
        for u in [0.221,0.779]{
            let clasp=drape(u,0.038)-Vec3::Z*0.013;
            m.oval(clasp,vec3(0.024,0.025,0.013),BRASS,6,3);
        }
    }
}
// A clean UV grid preserves the registered design at every mesh level.
fn fabric(m:&mut Mesh,cols:u32,rows:u32,side:f32,rgb:u32,point:impl Fn(f32,f32)->Vec3){
    let w=cols+1;
    let du=0.38/cols as f32;
    let dv=0.32/rows as f32;
    for j in 0..=rows{
        let v=j as f32/rows as f32;
        for k in 0..=cols{
            let u=k as f32/cols as f32;
            let p=point(u,v);
            let n=cloth::frame(&point,u,v,du,dv)*side;
            let dip=(point((u-du).max(0.),v)+point((u+du).min(1.),v)-2.*p).dot(n);
            let shade=(1.-9.4*dip.max(0.)).clamp(0.65,1.);
            let dye=mat(rgb,CAPE).ao((0.61+0.36*v.sqrt())*shade).shade(0.57+0.43*shade);
            let i=m.vert(p,n,dye,vec2(u,v));
            if k>0&&j>0{
                if side>0.{m.face(i-w-1,i-w,i,i-1)}else{m.face(i-w-1,i-1,i,i-w)}
            }
        }
    }
}
fn charger(m:&mut Mesh,t:usize){
 let high=t==0;let far=t==2;let n=[12,8,6][t];let rings=[7,5,3][t];
 m.bone(0);
 // Barrel, withers, hindquarters, quilt, saddle and fittings.
 m.oval(vec3(0.,0.018,-0.15),vec3(0.389,0.437,0.983),HIDE,n,rings);
 m.oval(vec3(0.,-0.02,0.503),vec3(0.369,0.461,0.406),HIDE,n,rings);
 m.oval(vec3(0.,0.035,-0.717),vec3(0.396,0.423,0.446),HIDE,n,rings);
 for s in [-1.,1.]{
    m.local(tr(0.363*s,0.061,-0.22)*Mat4::from_rotation_z(0.132*s),|m|{
        m.slab(0.,0.0,0.,0.079,0.613,0.968,TEAM_COLOR);
        m.slab(0.,-0.298,0.,0.087,0.061,0.991,GOLD);
        if !far{
           m.local(rot(s*FRAC_PI_2),|m|{
             m.quad_n([vec3(-0.169,-0.187,0.046),vec3(0.169,-0.187,0.046),vec3(0.169,0.155,0.046),vec3(-0.169,0.155,0.046)],Vec3::Z,BADGE_COLOR)
           });
           m.slab(0.,0.08,0.38,0.097,0.43,0.074,LEATHER);
        }
    });
    if !far{
       m.beam(vec3(s*0.372,0.21,0.486),vec3(s*0.334,-0.043,0.733),0.075,0.061,TAN);
       m.beam(vec3(s*0.334,-0.043,0.733),vec3(s*0.185,-0.115,0.878),0.075,0.059,TAN);
       m.beam(vec3(s*0.185,-0.115,0.878),vec3(0.0,-0.145,0.902),0.075,0.062,TAN);
       m.oval(vec3(s*0.246,0.311,-0.416),vec3(0.151,0.184,0.142),TAN,n,5)
    }
 }
 m.oval(vec3(0.0,-0.14,0.94),vec3(0.081,0.082,0.034),BRASS,8,4);
 m.oval(SADDLE-Vec3::Y*0.114,vec3(0.326,0.11,0.436),LEATHER,n,rings);
 if !far{
    m.cylinder(vec3(0.,0.456,0.183),0.121,0.134,TAN,n);
    m.frustum(vec3(-0.237,0.516,-0.328),vec3(0.237,0.516,-0.328),0.064,0.064,TAN,n)
 }
 m.bone(1);
 m.rings(Vec3::ZERO,&[
   [-0.28,0.318,0.369,0.07],[0.096,0.331,0.382,0.038],[0.421,0.216,0.305,0.182],
   [0.702,0.169,0.237,0.292],[0.825,0.133,0.147,0.351]
 ],HIDE,n);
 m.beam(vec3(0.,0.723,0.123),vec3(0.,0.132,-0.351),0.184,0.227,COAL);
 if !far{
    for j in 0..if high{12}else{6}{
       let f=j as f32/if high{12.}else{6.};
       m.local(tr(-0.113+0.041*f.sin(),0.221+f*0.573,-0.34+f*0.495)*Mat4::from_rotation_z(-0.41),|m|{
           m.oval(Vec3::ZERO,vec3(0.086,0.236,0.098),COAL,6,4)
       })
    }
 }
 m.bone(2);
 m.local(Mat4::from_rotation_x(0.834),|m|{
    m.oval(vec3(0.,0.037,0.067),vec3(0.198,0.252,0.261),HIDE,n,rings);
    m.oval(vec3(0.,0.034,0.274),vec3(0.151,0.177,0.301),HIDE,n,rings);
    m.oval(vec3(0.,0.021,0.502),vec3(0.154,0.131,0.152),mat(0x503532,FUR),n,rings);
    for s in [-1.,1.]{
       m.frustum(vec3(s*0.094,0.211,-0.041),vec3(s*0.158,0.413,-0.135),0.069,0.018,HIDE,n);
       m.oval(vec3(0.166*s,0.103,0.203),vec3(0.039,0.044,0.054),mat(0x160f0b,EYE),n,rings);
       if !far{
          m.oval(vec3(0.194*s,0.116,0.211),Vec3::splat(0.012),mat(0xffebc6,EYE),6,3);
          m.oval(vec3(0.091*s,0.074,0.596),vec3(0.031,0.023,0.039),mat(0x241312,BASE),6,4);
          m.beam(vec3(0.198*s,0.02,0.02),vec3(0.145*s,0.01,0.451),0.036,0.037,LEATHER);
          m.oval(vec3(0.141*s,0.018,0.403),Vec3::splat(0.047),BRASS,8,4);
          m.beam(vec3(0.145*s,0.013,0.431),vec3(0.254*s,-0.794,-0.487),0.018,0.016,TAN)
       }
    }
    m.local(tr(0.,0.039,0.411)*Mat4::from_rotation_x(FRAC_PI_2),|m|m.cylinder(Vec3::ZERO,0.043,0.164,TAN,n));
    m.beam(vec3(0.,0.266,0.061),vec3(0.,0.183,0.42),0.069,0.043,LINEN);
    if high{m.oval(vec3(0.,0.261,0.187),vec3(0.067,0.037,0.089),BRASS,n,5)}
 });
 m.bone(3);
 m.frustum(Vec3::ZERO,vec3(0.,-0.63,-0.252),0.108,0.173,COAL,n);
 m.frustum(vec3(0.,-0.62,-0.251),vec3(0.,-1.,-0.31),0.169,0.043,COAL,n);
 for i in 0..4{
    let front=i<2;
    m.bone(4+i);
    m.frustum(Vec3::Y*0.137,Vec3::NEG_Y*0.558,if front{0.143}else{0.195},0.081,HIDE,n);
    if !far{m.oval(vec3(0.,-0.056,0.),vec3(0.146,0.319,if front{0.184}else{0.263}),HIDE,n,rings)}
    m.bone(8+i);
    m.frustum(Vec3::Y*0.04,Vec3::NEG_Y*0.483,0.079,0.053,HIDE,n);
    m.frustum(Vec3::NEG_Y*0.327,Vec3::NEG_Y*0.532,0.067,0.057,LINEN,n);
    if !far{m.oval(Vec3::ZERO,Vec3::splat(0.099),HIDE,n,rings)}
    m.bone(12+i);
    m.frustum(vec3(0.,-0.11,0.036),Vec3::Y*0.047,0.105,0.062,BOOT,n)
 }
}
fn sunwheel(m:&mut Mesh,t:usize){
 let high=t==0;let n=[16,12,8][t];
 m.bone(0);
 m.slab(0.,0.823,0.,1.68,0.639,2.33,LEATHER);
 m.slab(0.,1.2,0.,1.85,0.221,2.54,TAN);
 m.slab(0.,0.566,0.,1.82,0.155,2.61,STEEL);
 for k in [-1.,1.]{
    m.slab(0.,0.895,k*1.24,1.64,0.43,0.108,TEAM_COLOR);
    m.slab(k*0.845,0.916,0.,0.131,0.436,2.42,TEAM_COLOR);
    m.slab(k*0.63,1.707,-0.49,0.291,1.782,0.29,TAN);
    m.frustum(vec3(k*0.63,2.5,-0.49),vec3(k*0.63,2.89,-0.49),0.224,0.023,BRASS,n);
    m.beam(vec3(k*0.634,1.21,0.632),vec3(k*0.634,2.25,-0.49),0.222,0.222,LEATHER);
    m.beam(vec3(k*0.63,1.21,-1.13),vec3(k*0.634,2.36,-0.49),0.216,0.215,TAN);
 }
 m.slab(0.,2.47,-0.5,1.56,0.143,0.32,TEAM_COLOR);
 m.slab(0.,2.51,-0.5,1.61,0.068,0.359,GOLD);
 for k in 0..4{
    m.bone(1+k);
    m.frustum(vec3(-0.121,0.,0.),vec3(0.121,0.,0.),0.523,0.523,LEATHER,n);
    m.frustum(vec3(-0.076,0.,0.),vec3(0.076,0.,0.),0.541,0.541,STEEL,n);
    m.frustum(vec3(-0.18,0.,0.),vec3(0.18,0.,0.),0.142,0.142,BRASS,n);
    if t<2{
       for i in 0..6{m.local(Mat4::from_rotation_x(i as f32*PI/6.),|m|m.slab(0.,0.,0.,0.284,0.845,0.062,TAN))}
    }
 }
 // A revolving heraldic disk and suspended sunstone distinguish the two crew members' shared model.
 m.bone(5);
 m.frustum(vec3(0.,0.,-0.127),vec3(0.,0.,0.127),0.657,0.657,TEAM_COLOR,n);
 for i in 0..12{
    m.local(Mat4::from_rotation_z(i as f32*TAU/12.),|m|{
       m.slab(0.,0.572,0.,0.075,0.48,0.322,BRASS);
       if high{m.oval(vec3(0.,0.584,0.159),Vec3::splat(0.053),GOLD,8,4)}
    })
 }
 m.oval(vec3(0.,0.,0.148),vec3(0.371,0.371,0.169),BRASS,n,6);
 m.oval(vec3(0.,0.,0.23),vec3(0.265,0.265,0.126),mat(0xffb050,GLOW),n,6)
}
fn guidon(m:&mut Mesh,t:usize){
 let n=[8,6,5][t];
 m.cylinder(Vec3::Y*1.87,3.9,0.039,LEATHER,n);
 m.cylinder(Vec3::Y*3.74,0.292,0.069,BRASS,n);
 m.oval(Vec3::Y*3.965,Vec3::splat(0.104),BRASS,n,4);
 let cols=[16,10,5][t];let rows=[12,7,4][t];
 for row in 0..=rows{
   let v=row as f32/rows as f32;
   for col in 0..=cols{
      let u=col as f32/cols as f32;
      let edge=1.-0.152*(1.-(v*2.-1.).abs())*u.powi(4);
      let i=m.vert(vec3(u*edge*1.48,3.735-v*1.084,0.),Vec3::Z,mat(0xffffff,FLAG),vec2(u,v));
      let w=cols+1;
      if col>0&&row>0{m.face(i-w-1,i-w,i,i-1)}
   }
 }
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn validate(){
  for id in 0..RIG_TYPES{
    for t in 0..LEVELS{
        let src=model(id,t);
        assert!(src.verts.iter().all(|v|v.pos.iter().all(|x|x.is_finite())&&(v.finish[3]as usize)<JOINTS));
        assert!(src.indices.iter().all(|&i|(i as usize)<src.verts.len()));
        println!("type {id}, tier {t}, {} tris",src.indices.len()/3)
    }
  }
 }
}
/// Attachment surfaces follow the back, muzzle and moving hand independently.
pub fn tack(m:&mut Mesh,t:usize){
    let near=t==0;
    let fine=t<2;
    let leather=mat(0xac7145,28);
    let oxhide=mat(0x834828,28);
    let trim=mat(0xb5844b,METAL);
    let steps=[16,10,6][t];
    m.bone(0);
    m.oval(SADDLE-Vec3::Y*0.106,vec3(0.244,0.097,0.366),oxhide,steps,if near{6}else{3});
    if fine{
        for z in [-0.383,0.143]{
            m.oval(vec3(0.,0.486,z),vec3(0.22,0.08,0.069),leather,steps,4);
            m.frustum(vec3(-0.173,0.529,z),vec3(0.173,0.529,z),0.023,0.023,trim,6)
        }
    }
    for s in [-1.,1.]{
        // The upper edge is caught under the saddle. Cut away the two
        // corners at the shoulder and haunch and roll the hem over the ribs.
        fabric(m,[17,7,3][t],[8,5,3][t],s,0xdbceb5,|u,v|{
            let edge=2.*u-1.;
            let arc=1.-(1.-v).powi(4);
            let w=(u*24.9+v*1.61+0.65*(u*9.2-v*4.7).sin()).sin();
            let rib=0.121+(0.175+0.036*(1.-u))*arc;
            let bulge=0.017*(1.-u)*v*(2.-v);
            let crease=[0.021,0.014,0.004][t]*w*v*(0.72+edge*edge);
            let x=rib+bulge+crease;
            let y=0.401+0.012*(1.-u)-0.044*edge.powi(4)*(1.-v)-v*(0.593+0.175*v)
                +0.127*v*edge.powi(4)+0.015*v*w;
            vec3(s*x,y,-0.621+u*0.854-0.022*v*v)
        });
        if !fine{continue}
        for z in [-0.163,0.052]{
            m.beam(vec3(s*0.206,0.41,z),vec3(s*0.329,0.132,z),0.055,0.04,leather);
            m.beam(vec3(s*0.329,0.132,z),vec3(s*0.351,-0.237,z),0.055,0.04,oxhide);
            m.beam(vec3(s*0.351,-0.237,z),vec3(s*0.163,-0.361,z),0.055,0.04,leather);
            m.oval(vec3(s*0.35,0.075,z),vec3(0.027,0.036,0.037),trim,6,3)
        }
        if near{
            // A shaped satchel with a separately folded flap and keeper.
            let seat=vec3(s*0.335,0.205,-0.377);
            m.rings(seat,&[[-0.15,0.003,0.077,0.],[-0.135,0.069,0.118,0.],[-0.099,0.09,0.148,0.],
                [0.089,0.088,0.154,0.],[0.136,0.044,0.134,0.],[0.148,0.001,0.12,0.]],leather,8);
            m.rings(seat,&[[0.004,0.096,0.153,0.],[0.021,0.104,0.16,0.],
                [0.111,0.096,0.155,0.],[0.146,0.057,0.142,0.],[0.16,0.001,0.12,0.]],oxhide,8);
            m.beam(vec3(s*0.434,0.312,-0.377),vec3(s*0.419,0.134,-0.377),0.02,0.038,leather);
            m.oval(vec3(s*0.436,0.187,-0.377),vec3(0.009,0.024,0.026),trim,7,3);
            for z in [-0.46,-0.294]{m.oval(vec3(s*0.432,0.255,z),Vec3::splat(0.011),trim,5,3)}
            m.beam(vec3(s*0.23,0.41,0.132),vec3(s*0.431,-0.089,-0.067),0.024,0.031,leather);
            m.beam(vec3(s*0.431,-0.09,-0.067),vec3(s*0.415,-0.209,0.029),0.022,0.021,trim);
            m.beam(vec3(s*0.48,-0.211,0.029),vec3(s*0.33,-0.211,0.029),0.018,0.022,trim);
        }
        // A separate short strip follows each segment of the curved reins.
        for i in 0..3{
            m.bone(if s>0.{4+i}else{7+i}).slab(0.,0.5,0.,0.014,1.02,0.014,oxhide);
        }
        m.bone(23);
        let cheek=vec3(s*0.128,1.9,0.947);
        let bit=vec3(s*0.097,1.665,1.131);
        let brow=vec3(s*0.117,2.032,0.919);
        m.beam(cheek,bit,0.035,0.034,leather);
        m.beam(cheek,brow,0.033,0.03,oxhide);
        m.beam(brow,vec3(s*0.084,2.094,0.858),0.035,0.037,oxhide);
        m.beam(brow,vec3(s*0.112,2.028,1.029),0.036,0.037,leather);
        m.beam(vec3(s*0.112,2.028,1.029),vec3(0.,2.022,1.095),0.038,0.035,leather);
        m.beam(bit,vec3(s*0.076,1.718,1.198),0.036,0.031,oxhide);
        m.beam(vec3(s*0.076,1.718,1.198),vec3(0.,1.724,1.237),0.036,0.037,leather);
        m.oval(bit,vec3(0.024,0.042,0.041),trim,9,4);
        if near{
            m.oval(cheek,Vec3::splat(0.021),trim,8,4);
            m.oval(brow,Vec3::splat(0.025),trim,8,4);
            m.oval(vec3(0.,2.021,1.107),vec3(0.048,0.05,0.017),trim,8,4);
        }
        m.bone(0);
    }
}
/// The walking template uses the shared locomotion rig with a hood and satchel.
pub fn traveler(tier:usize)->Mesh{
    let n=[14,10,6][tier];let mut m=Mesh::default();
    let wool=mat(0x334952,FABRIC);
    let gild=mat(0xe0a448,BASE);
    m.bone(0).frustum(Vec3::NEG_Y*0.252,Vec3::Y*0.154,0.273,0.194,wool,n);
    m.bone(0).cylinder(Vec3::NEG_Y*0.239,0.021,0.276,gild,n);
    m.bone(1).rings(Vec3::ZERO,&[
        [-0.012,0.201,0.151,0.],[0.26,0.237,0.168,0.],[0.424,0.286,0.171,0.],[0.572,0.141,0.142,0.]
    ],TEAM_COLOR,n);
    m.cylinder(Vec3::Y*0.081,0.083,0.216,LEATHER,n);
    m.slab(0.,0.086,0.222,0.084,0.067,0.022,BRASS);
    m.frustum(Vec3::Y*0.44,Vec3::Y*0.581,0.319,0.227,TEAM_COLOR.shade(0.91),n);
    m.cylinder(Vec3::Y*0.451,0.041,0.32,gild,n);
    m.oval(vec3(0.,0.501,0.292),vec3(0.042,0.057,0.028),BRASS,n,5);
    m.slab(0.,0.305,-0.225,0.369,0.389,0.213,TAN);
    m.slab(0.,0.387,-0.329,0.386,0.143,0.038,LEATHER);
    m.frustum(vec3(-0.25,0.513,-0.235),vec3(0.25,0.513,-0.235),0.093,0.093,LINEN,n);
    for side in [-1.,1.]{
        m.slab(side*0.108,0.319,-0.348,0.042,0.288,0.021,LEATHER);
        m.slab(side*0.108,0.291,-0.36,0.056,0.049,0.025,BRASS);
        m.beam(vec3(side*0.131,0.54,-0.216),vec3(side*0.131,0.102,0.169),0.062,0.042,TAN);
    }
    m.bone(2).oval(vec3(0.,0.158,-0.026),vec3(0.222,0.25,0.236),TEAM_COLOR,n,n/2+1);
    m.oval(vec3(0.,0.151,0.094),vec3(0.179,0.19,0.156),COAL,n,7);
    m.oval(vec3(0.,0.104,0.143),vec3(0.144,0.15,0.117),FACE,n,n/2);
    for i in 0u8..2{
        let side=2.*i as f32-1.;
        if tier<2{
            m.oval(vec3(side*0.061,0.138,0.25),vec3(0.015,0.023,0.013),COAL,7,4);
            m.oval(vec3(side*0.066,0.07,0.244),vec3(0.034,0.017,0.011),mat(0xca7655,SKIN),7,3);
        }
    }
    m.bone(2).frustum(vec3(0.,0.219,-0.095),vec3(0.,0.412,-0.211),0.178,0.029,TEAM_COLOR,n);
    for i in 0u8..2{
        m.bone(3+i).frustum(Vec3::Y*0.072,Vec3::NEG_Y*0.316,0.101,0.093,TEAM_COLOR,n);
        m.bone(5+i).frustum(Vec3::Y*0.01,Vec3::NEG_Y*0.261,0.096,0.063,wool,n);
        m.cylinder(Vec3::NEG_Y*0.209,0.045,0.082,gild,n);
        m.oval(Vec3::NEG_Y*0.296,vec3(0.078,0.112,0.083),LEATHER,n,5);
        m.bone(7+i).frustum(Vec3::Y*0.045,Vec3::NEG_Y*LEG,0.11,0.089,wool,n);
        m.bone(9+i).frustum(Vec3::Y*0.04,Vec3::NEG_Y*LEG,0.099,0.073,LEATHER,n);
        m.cylinder(Vec3::NEG_Y*0.062,0.055,0.111,TAN,n);
        m.bone(11+i).oval(vec3(0.,0.,0.044),vec3(0.099,0.111,0.168),BOOT,n,5);
    }
    m
}
