use art::{*,scene::*};
use crate::{rig::Sight,gpu::empty};
use crate::refinement::{Cuts,Jobs};
use wgpu::{Buffer,BufferUsages as B,Device,Queue};
use std::ops::Range;

#[derive(Clone,Copy,bytemuck::Pod,bytemuck::Zeroable)]
#[repr(C)]
struct Object{
    model:Mat4,
    tint_tag:Vec4,
}
struct Draw{
    indices:Range<u32>,placements:Range<u32>
}
pub struct Instances{
    pub cuts:Option<Cuts>,
    jobs:Jobs,cluster_base:Vec<Option<usize>>,
    pub buffer:Buffer,
    items:Vec<Object>,batches:Vec<Draw>,shadows:Vec<Draw>,
    /// Casters for each distant sun cascade: those within `reach` metres
    /// of the shadow focus. A zero reach leaves the layer empty.
    distant:[Vec<Draw>;2],pub focus:Vec3,pub reach:[f32;2],
    /// The near and far pair also takes casters this close to the focus.
    pub pair:f32,
    pub draws:usize,pub fine:usize, pub count:usize,
    pub deferred:usize,pub peak:f32,pub requests:Vec<u32>,
    pub triangles:usize
}
impl Instances{
    pub fn new(d:&Device,groups:&[Prototype],forest:&[art::refinement::Group],output:usize)->Result<Self,String>{
        let n=groups.iter().map(|g|g.instances.len()).sum::<usize>();
        if n>50000||groups.len()>512||groups.iter().any(|g|g.instances.iter().any(|v|{
           let m=Mat4::from_cols_array(&v.matrix);
           !m.is_finite()||m.determinant().abs()<1e-10||v.color.iter().any(|x|!x.is_finite())
        })){return Err("invalid prototype placements".into())}
        let buffer=empty(d,"prop instances",B::VERTEX|B::COPY_DST,(n*2+1)*std::mem::size_of::<Object>());
        let mut jobs=Jobs::default();
        let cluster_base=groups.iter().map(|g|{
            let group=forest.iter().position(|tree|tree.slot==g.id)?;
            let base=jobs.rows.len();
            for v in &g.instances{jobs.add(group,v.tag);}
            Some(base)
        }).collect();
        let cuts=Cuts::new(d,forest,&jobs,true,output)?;
        Ok(Self{buffer,cuts,jobs,cluster_base,items:Vec::with_capacity(n*2+1),batches:vec![],shadows:vec![],distant:[vec![],vec![]],focus:Vec3::ZERO,reach:[0.;2],pair:0.,draws:0,fine:0,count:n,deferred:0,peak:0.,requests:vec![],triangles:0})
    }
    pub fn update(&mut self,q:&Queue,groups:&[Prototype],clusters:&[Cluster],sight:Sight<'_>){
        let compact=sight.first().compact;
        self.items.clear();self.batches.clear();self.shadows.clear();self.requests.clear();
        for list in &mut self.distant{list.clear()}
        self.items.push(Object{model:Mat4::IDENTITY,tint_tag:vec4(1.,1.,1.,0.)});
        self.draws=0;self.fine=0;self.deferred=0;self.peak=0.;self.triangles=0;
        self.jobs.reset();
        for (group,proto) in groups.iter().enumerate(){
            let clustered=self.cluster_base[group];
            let Some(c)=clusters.iter().find(|c|c.coarse[2]==proto.id)else{continue};
            let local=Vec3::from_slice(&c.sphere[..3]);
            let th=c.fine[3]as f32*if compact{1.34}else{1.};
            // The last bin uses extra near-view source faces only during
            // a page miss. It never changes the distant or shadow draws.
            // Bins 5 and 6 hold the casters of the two distant sun cascades.
            let mut bins:[Vec<Object>;7]=std::array::from_fn(|_|vec![]);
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
                let away=p.distance(self.focus);
                if v.shadow&&(sight.distance(p)<=131.+r||self.pair>0.&&away<=self.pair+r){
                   bins[2+(high&&px>th*1.25)as usize].push(actor);
                }
                for layer in 0..2{
                   if v.shadow&&self.reach[layer]>0.&&away<=self.reach[layer]+r{bins[5+layer].push(actor)}
                }
            }
            if needed&&!self.requests.contains(&c.coarse[3]){self.requests.push(c.coarse[3]);}
            for (i,bin) in bins.iter().enumerate(){
                if bin.is_empty(){continue}
                let a=self.items.len()as u32;
                let mut block=if i%2==1&&i<5{c.fine}else{c.coarse};
                if i==4{block[1]=c.fallback_indices()}
                self.items.extend_from_slice(bin);
                let draw=Draw{indices:block[0]..block[0]+block[1],placements:a..self.items.len()as u32};
                if i<2||i==4{self.triangles+=bin.len()*(block[1]as usize/3);self.batches.push(draw)}
                else if i>=5{self.distant[i-5].push(draw)}
                else{self.shadows.push(draw)}
            }
        }
        q.write_buffer(&self.buffer,0,bytemuck::cast_slice(&self.items));
    }
    pub(crate) fn submitted(&self)->impl Iterator<Item=(Range<u32>,Range<u32>)>+'_{
        self.batches.iter().map(|v|(v.indices.clone(),v.placements.clone()))
    }
    pub fn prepare_cut(&mut self,q:&Queue,pixels:f32){
        if let Some(c)=&mut self.cuts{c.prepare(q,&self.jobs,pixels)}
    }
    #[cfg(target_arch="wasm32")]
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
    /// Coarse casters of one distant sun cascade.
    pub fn draw_distant(&self,p:&mut wgpu::RenderPass<'_>,source:&Buffer,layer:usize){
        p.set_index_buffer(source.slice(..),wgpu::IndexFormat::Uint32);
        for item in &self.distant[layer]{p.draw_indexed(item.indices.clone(),0,item.placements.clone())}
    }
    pub fn draw(&self,p:&mut wgpu::RenderPass<'_>,source:&Buffer,shadow:bool){
        p.set_index_buffer(source.slice(..),wgpu::IndexFormat::Uint32);
        let batch=if shadow{&self.shadows}else{&self.batches};
        for item in batch{p.draw_indexed(item.indices.clone(),0,item.placements.clone())}
        if !shadow&&let Some(c)=&self.cuts{c.draw(p,&self.buffer,std::mem::size_of::<Object>()as u64,None)}
    }
}
