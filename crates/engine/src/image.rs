//! Bounded PNG decoding for source palettes, embedded maps and capture measurements.
use anyhow::{ensure,Context,Result};
use std::io::Cursor;
use glam::{Vec2,Vec3};
pub struct Image{pub w:u32,pub h:u32,pub pixels:Vec<[u8;4]>}
impl Image{
    pub fn decode(bytes:&[u8])->Result<Self>{
        let mut decoder=png::Decoder::new_with_limits(Cursor::new(bytes),png::Limits{bytes:80*1024*1024});
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut data=decoder.read_info()?;
        let size=data.output_buffer_size().context("unsupported image size")?;
        let info=data.info();
        ensure!(info.width<=8192&&info.height<=8192&&u64::from(info.width)*u64::from(info.height)<=16_777_216&&size<=64*1024*1024,"PNG exceeds decode budget");
        let mut buf=vec![0;size];let out=data.next_frame(&mut buf)?;
        ensure!(out.bit_depth==png::BitDepth::Eight,"8-bit PNG conversion failed");
        let pixels=buf[..out.buffer_size()].chunks_exact(out.color_type.samples()).map(|b|match b{
            [g]=>[*g,*g,*g,255],[g,a]=>[*g,*g,*g,*a],[r,g,b]=>[*r,*g,*b,255],[r,g,b,a]=>[*r,*g,*b,*a],_=>unreachable!()
        }).collect();
        Ok(Self{w:out.width,h:out.height,pixels})
    }
    pub fn linear(&self,uv:Vec2)->Vec3{
        let x=(uv.x.clamp(0.,1.)*(self.w-1)as f32).round()as u32;
        let y=(uv.y.clamp(0.,1.)*(self.h-1)as f32).round()as u32;
        let [r,g,b,_]=self.pixels[(y*self.w+x)as usize];
        let rgb=Vec3::new(r as f32,g as f32,b as f32)/255.;rgb*rgb
    }
}
