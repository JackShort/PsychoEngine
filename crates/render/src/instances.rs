use art::{*,scene::*};
use crate::{cascades::{Action,CASCADES,Frustum},rig::Sight,gpu::empty};
use crate::refinement::{Cuts,Jobs};
use wgpu::{Buffer,BufferUsages as B,Device,Queue};
use std::ops::Range;

#[derive(Clone,Copy,bytemuck::Pod,bytemuck::Zeroable)]
#[repr(C)]
struct Object{
    model:Mat4,
    tint_tag:Vec4,
}
#[derive(Clone)]
struct Draw{
    indices:Range<u32>,placements:Range<u32>
}
pub struct Instances{
    device:Device,
    pub cuts:Option<Cuts>,
    jobs:Jobs,cluster_base:Vec<Option<usize>>,
    pub buffer:Buffer,
    items:Vec<Object>,batches:Vec<Draw>,shadows:Vec<Draw>,
    /// Per-cascade frustum-culled shadow draws for the 5 sun cascades.
    cascades:[Vec<Draw>;CASCADES],
    pending_objects:[Vec<Object>;CASCADES],
    pending_draws:[Vec<Draw>;CASCADES],
    pub cascade_hashes:[u64;CASCADES],
    pub cascade_counts:[u32;CASCADES],
    sun_frustums:Option<[Frustum;CASCADES]>,
    pub local_shadows:bool,
    /// Legacy radial bounds retained for local shadow maps and non-cascade callers.
    pub focus:Vec3,
    pub pair:f32,
    pub draws:usize,pub fine:usize, pub count:usize,
    pub deferred:usize,pub peak:f32,pub requests:Vec<u32>,
    pub triangles:usize,
    pub shadow_triangles:usize,
    collect_shadow_attribution:bool,
    pending_attr:[Vec<crate::shadow_attribution::RawCasterSubmission>;CASCADES],
    committed_attr:Vec<crate::shadow_attribution::RawCasterSubmission>,
}
impl Instances{
    pub fn new(d:&Device,groups:&[Prototype],forest:&[art::refinement::Group],output:usize,native:bool)->Result<Self,String>{
        let n=groups.iter().map(|g|g.instances.len()).sum::<usize>();
        let (max_instances,max_groups)=if native{(200_000,2_048)}else{(50_000,512)};
        if n>max_instances||groups.len()>max_groups||groups.iter().any(|g|g.instances.iter().any(|v|{
           let m=Mat4::from_cols_array(&v.matrix);
           !m.is_finite()||m.determinant().abs()<1e-10||v.color.iter().any(|x|!x.is_finite())
        })){return Err("invalid prototype placements".into())}
        let buf_bytes=((n*2+1) as u64).saturating_mul(std::mem::size_of::<Object>() as u64);
        if buf_bytes>d.limits().max_buffer_size{
            return Err("prototype instance buffer exceeds adapter limit".into());
        }
        let buffer=empty(d,"prop instances",B::VERTEX|B::COPY_DST,buf_bytes as usize);
        let mut jobs=Jobs::default();
        let cluster_base=groups.iter().map(|g|{
            let group=forest.iter().position(|tree|tree.slot==g.id)?;
            let base=jobs.rows.len();
            for v in &g.instances{jobs.add(group,v.tag);}
            Some(base)
        }).collect();
        let cuts=Cuts::new(d,forest,&jobs,true,output,native)?;
        Ok(Self{
            device:d.clone(),buffer,cuts,jobs,cluster_base,items:Vec::with_capacity(n*2+1),
            batches:vec![],shadows:vec![],
            cascades:std::array::from_fn(|_|vec![]),
            pending_objects:std::array::from_fn(|_|vec![]),
            pending_draws:std::array::from_fn(|_|vec![]),
            cascade_hashes:[0;CASCADES],cascade_counts:[0;CASCADES],
            sun_frustums:None,local_shadows:true,
            focus:Vec3::ZERO,pair:0.,
            draws:0,fine:0,count:n,deferred:0,peak:0.,requests:vec![],triangles:0,
            shadow_triangles:0,
            collect_shadow_attribution:false,
            pending_attr:std::array::from_fn(|_|vec![]),
            committed_attr:vec![],
        })
    }
    pub fn set_sun_cascades(&mut self,frustums:[Frustum;CASCADES],local_shadows:bool){
        self.sun_frustums=Some(frustums);
        self.local_shadows=local_shadows;
    }
    pub fn set_shadow_attribution(&mut self,enabled:bool){
        self.collect_shadow_attribution=enabled;
    }
    pub(crate) fn shadow_attribution(&self)->&[crate::shadow_attribution::RawCasterSubmission]{
        &self.committed_attr
    }
    pub fn update(&mut self,q:&Queue,groups:&[Prototype],clusters:&[Cluster],sight:Sight<'_>){
        let compact=sight.first().compact;
        self.items.clear();self.batches.clear();self.shadows.clear();self.requests.clear();
        for k in 0..CASCADES{
            self.cascades[k].clear();
            self.pending_objects[k].clear();
            self.pending_draws[k].clear();
            self.pending_attr[k].clear();
            self.cascade_hashes[k]=0;
            self.cascade_counts[k]=0;
        }
        self.committed_attr.clear();
        self.shadow_triangles=0;
        self.items.push(Object{model:Mat4::IDENTITY,tint_tag:vec4(1.,1.,1.,0.)});
        self.draws=0;self.fine=0;self.deferred=0;self.peak=0.;self.triangles=0;
        self.jobs.reset();
        let sun_frustums=self.sun_frustums;
        let want_local=sun_frustums.is_none()||self.local_shadows;
        for (group,proto) in groups.iter().enumerate(){
            let clustered=self.cluster_base[group];
            let Some(c)=clusters.iter().find(|c|c.coarse[2]==proto.id)else{continue};
            let local=Vec3::from_slice(&c.sphere[..3]);
            let th=c.fine[3]as f32*if compact{1.34}else{1.};
            // Bins 0..=4: visible coarse, visible fine, local shadow coarse,
            // local shadow fine, fallback support.
            let mut bins:[Vec<Object>;5]=std::array::from_fn(|_|vec![]);
            // Per-cascade bins: coarse and (for near/far/detail) fine.
            let mut sun_coarse:[Vec<Object>;CASCADES]=std::array::from_fn(|_|vec![]);
            let mut sun_fine:[Vec<Object>;CASCADES]=std::array::from_fn(|_|vec![]);
            let mut needed=false;
            for (placement,v) in proto.instances.iter().enumerate(){
                let model=Mat4::from_cols_array(&v.matrix);
                let p=model.transform_point3(local);
                let r=c.sphere[3]*model.x_axis.length().max(model.y_axis.length()).max(model.z_axis.length());
                let view=sight.nearest(p,r+0.25);
                let dist=p.distance(view.eye);
                let px=r*view.px*2./(dist-0.32*r).max(0.1);
                let visible=sight.visible(p,r+0.25);
                let actor=Object{model,tint_tag:Vec3::from_array(v.color).extend(v.tag as f32)};
                let near=clustered.is_none()&&px>=th&&(v.tag!=1003||dist<22.);
                let high=near&&c.fine[1]>0;
                if let Some(start)=clustered.filter(|_|visible){
                   self.jobs.submit(start+placement,self.items.len(),model);
                   self.items.push(actor);
                   self.draws+=1;
                }else if visible{
                   if px>=th*0.7&&c.fine[1]==0&&v.tag!=1003{needed=true}
                   if px>=th&&c.fine[1]==0&&v.tag!=1003{self.deferred+=1;self.peak=self.peak.max(px)}
                   let bin=if near&&!high&&c.support_indices()>0{4}else{high as usize};
                   bins[bin].push(actor);
                   self.draws+=1;self.fine+=high as usize;
                }
                if !v.shadow{continue}
                let fine_shadow=high&&px>th*1.25;
                if want_local{
                   let away=p.distance(self.focus);
                   if sight.distance(p)<=131.+r||self.pair>0.&&away<=self.pair+r{
                      bins[2+fine_shadow as usize].push(actor);
                   }
                }
                if let Some(frustums)=sun_frustums{
                   // Pad sphere slightly for wind sway in terrain_shadow.
                   let sr=r+0.5;
                   for (k,frustum) in frustums.iter().enumerate(){
                      if !frustum.intersects_sphere(p,sr){continue}
                      // Distant cascades (2, 3) always cast coarse geometry.
                      let use_fine=fine_shadow&&(k<2||k==crate::cascades::DETAIL_CASCADE);
                      let block=if use_fine{c.fine}else{c.coarse};
                      if use_fine{sun_fine[k].push(actor)}else{sun_coarse[k].push(actor)}
                      if self.collect_shadow_attribution{
                         let lod=if use_fine{
                            crate::shadow_attribution::CasterLod::Fine
                         }else if clustered.is_some(){
                            crate::shadow_attribution::CasterLod::Foundation
                         }else{
                            crate::shadow_attribution::CasterLod::Coarse
                         };
                         let asset=if !proto.name.is_empty(){
                            proto.name.clone()
                         }else{
                            format!("prototype#{}",proto.id)
                         };
                         self.pending_attr[k].push(crate::shadow_attribution::RawCasterSubmission{
                            cascade:k,
                            source:crate::shadow_attribution::CasterSource::Prototype,
                            asset,
                            lod,
                            bucket:crate::shadow_attribution::CasterBucket::Static,
                            instance_key:(u64::from(proto.id)<<32)|(placement as u64),
                            draw_key:(u64::from(proto.id)<<1)|u64::from(use_fine),
                            triangles:block[1] as usize/3,
                            bounds:crate::shadow_attribution::BoundsAabb::from_sphere(p.to_array(),r),
                            reasons:crate::shadow_attribution::CasterReasons::STATIC_FULL_REDRAW,
                            entity:None,
                            tag:(v.tag!=0).then_some(v.tag),
                         });
                      }
                      let stamp=(proto.id as u64).wrapping_mul(0x9e3779b97f4a7c15)
                         ^((placement as u64)<<16)
                         ^((block[0] as u64)<<32)
                         ^(block[1] as u64);
                      self.cascade_hashes[k]=self.cascade_hashes[k].wrapping_mul(0x100000001b3)^stamp;
                      self.cascade_counts[k]+=1;
                   }
                }
            }
            if needed&&!self.requests.contains(&c.coarse[3]){self.requests.push(c.coarse[3]);}
            for (i,bin) in bins.iter().enumerate(){
                if bin.is_empty(){continue}
                let a=self.items.len()as u32;
                let mut block=if i%2==1{c.fine}else{c.coarse};
                if i==4{block[1]=c.fallback_indices()}
                self.items.extend_from_slice(bin);
                let draw=Draw{indices:block[0]..block[0]+block[1],placements:a..self.items.len()as u32};
                if i<2||i==4{self.triangles+=bin.len()*(block[1]as usize/3);self.batches.push(draw)}
                else{self.shadows.push(draw)}
            }
            for k in 0..CASCADES{
                for (bin,block) in [(&sun_coarse[k],c.coarse),(&sun_fine[k],c.fine)]{
                    if bin.is_empty(){continue}
                    let a=self.pending_objects[k].len()as u32;
                    self.pending_objects[k].extend_from_slice(bin);
                    let b=self.pending_objects[k].len()as u32;
                    self.pending_draws[k].push(Draw{indices:block[0]..block[0]+block[1],placements:a..b});
                }
            }
        }
        if sun_frustums.is_none(){
            self.upload(q);
        }
    }
    /// Append instance placements only for cascades that actually draw this frame,
    /// then upload the vertex buffer once.
    pub fn commit_shadows(&mut self,q:&Queue,actions:[Action;CASCADES],wind:[bool;CASCADES]){
        self.shadow_triangles=0;
        self.committed_attr.clear();
        for k in 0..CASCADES{
            let need=if wind[k]{actions[k].draws_dynamic()}else{actions[k].draws_static()};
            if !need||self.pending_draws[k].is_empty(){
                self.pending_objects[k].clear();
                self.pending_draws[k].clear();
                self.pending_attr[k].clear();
                continue;
            }
            let base=self.items.len()as u32;
            self.items.extend_from_slice(&self.pending_objects[k]);
            for d in self.pending_draws[k].drain(..){
                let tris=(d.indices.len()/3)*d.placements.len();
                self.shadow_triangles+=tris;
                self.cascades[k].push(Draw{
                    indices:d.indices,
                    placements:base+d.placements.start..base+d.placements.end,
                });
            }
            if self.collect_shadow_attribution{
                let bucket=if wind[k]{
                    crate::shadow_attribution::CasterBucket::Dynamic
                }else{
                    crate::shadow_attribution::CasterBucket::Static
                };
                let reasons=if wind[k]{
                    crate::shadow_attribution::CasterReasons::GLOBAL_WIND_BUCKET
                }else{
                    crate::shadow_attribution::CasterReasons::STATIC_FULL_REDRAW
                };
                for mut item in self.pending_attr[k].drain(..){
                    item.bucket=bucket;
                    item.reasons=reasons;
                    self.committed_attr.push(item);
                }
            }else{
                self.pending_attr[k].clear();
            }
            self.pending_objects[k].clear();
        }
        self.upload(q);
    }
    fn upload(&mut self,q:&Queue){
        let bytes=self.items.len()*std::mem::size_of::<Object>();
        if bytes as u64>self.buffer.size(){
            let cap=(self.items.len().next_power_of_two()).max(1)*std::mem::size_of::<Object>();
            self.buffer=empty(&self.device,"prop instances",B::VERTEX|B::COPY_DST,cap);
        }
        q.write_buffer(&self.buffer,0,bytemuck::cast_slice(&self.items));
    }
    pub(crate) fn submitted(&self)->impl Iterator<Item=(Range<u32>,Range<u32>)>+'_{
        self.batches.iter().map(|v|(v.indices.clone(),v.placements.clone()))
    }
    pub fn prepare_cut(&mut self,q:&Queue,pixels:f32){
        if let Some(c)=&mut self.cuts{c.prepare(q,&self.jobs,pixels,false)}
    }
    pub(crate) fn selected(&self,lo:u32,hi:u32,draws:&[(Range<u32>,Range<u32>)])->Vec<(Range<u32>,Vec<(u32,Mat4)>)>{
        draws.iter().filter_map(|(indices,placements)|{
            let values=self.items[placements.start as usize..placements.end as usize].iter()
                .filter_map(|item|{
                    let tag=item.tint_tag.w as u32;
                    (lo<=tag&&tag<=hi).then_some((tag,item.model))
                }).collect::<Vec<_>>();
            (!values.is_empty()).then(||(indices.clone(),values))
        }).collect()
    }
    /// Frustum-culled casters of one sun cascade (0=near, 1=far, 2..3=distant, 4=detail).
    pub fn draw_cascade(&self,p:&mut wgpu::RenderPass<'_>,source:&Buffer,cascade:usize){
        let list=&self.cascades[cascade];
        if list.is_empty(){return}
        p.set_index_buffer(source.slice(..),wgpu::IndexFormat::Uint32);
        for item in list{p.draw_indexed(item.indices.clone(),0,item.placements.clone())}
    }
    pub fn draw(&self,p:&mut wgpu::RenderPass<'_>,source:&Buffer,shadow:bool){
        p.set_index_buffer(source.slice(..),wgpu::IndexFormat::Uint32);
        let batch=if shadow{&self.shadows}else{&self.batches};
        for item in batch{p.draw_indexed(item.indices.clone(),0,item.placements.clone())}
        if !shadow&&let Some(c)=&self.cuts{c.draw(p,&self.buffer,std::mem::size_of::<Object>()as u64,None)}
    }
}
