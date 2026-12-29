//! Shared vertex, scene and animation conventions for the web renderer and asset cooker.
//! Models in this crate are original procedural art, in metres, Y up, +Z forward.
pub use glam::{Mat3,Mat4,Vec2,Vec3,Vec4,Quat,vec2,vec3,vec4};
pub use std::f32::consts::{PI,TAU,FRAC_PI_2};
mod shapes;
pub use shapes::*;
pub mod scene;
pub mod camera;
pub mod radiance;
pub mod backdrop;
pub mod transfer;
pub mod refinement;
pub mod visual;
pub mod trace;
pub mod landscape;
pub mod cover;
mod clearing;
pub mod cloth;
pub mod work;
pub mod simplify;
#[cfg(feature="cook")]
pub mod props;

#[derive(Clone,Copy)]
pub struct Dice(u32);
impl Dice{
    pub fn new(seed:u32)->Self{Self(seed)}
    pub fn next_u32(&mut self)->u32{self.0=self.0.wrapping_add(0x9e3779b9);world::mix(self.0)}
    pub fn unit(&mut self)->f32{(self.next_u32()>>8)as f32/16777216.0}
    pub fn f(&mut self,min:f32,max:f32)->f32{min+(max-min)*self.unit()}
    pub fn choose<T:Copy>(&mut self,choices:&[T])->T{choices[self.next_u32()as usize%choices.len()]}
}
pub fn ground(x:f32,z:f32)->Vec3{vec3(x,landscape::height(x,z),z)}
pub fn rot(angle:f32)->Mat4{Mat4::from_rotation_y(angle)}
pub fn tr(x:f32,y:f32,z:f32)->Mat4{Mat4::from_translation(vec3(x,y,z))}
pub fn trs(t:Vec3,angles:Vec3,s:Vec3)->Mat4{
 Mat4::from_scale_rotation_translation(s,Quat::from_euler(glam::EulerRot::YXZ,angles.y,angles.x,angles.z),t)
}
pub fn to_rgb(s:&str)->u32{u32::from_str_radix(s.trim_start_matches('#'),16).unwrap_or(0xffffff)}
pub fn linear(color:u32)->Vec3{
 let x=vec3(((color>>16)&255)as f32,((color>>8)&255)as f32,(color&255)as f32)/255.;
 x*x
}
pub fn shade(color:u32,mul:f32)->u32{
 let scale=|c:u32|((c&255)as f32*mul).clamp(0.,255.)as u32;
 (scale(color>>16)<<16)|(scale(color>>8)<<8)|scale(color)
}

pub mod material;

