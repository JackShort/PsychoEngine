use art::{*,cast::*,scene::*};
use crate::rig::*;
use super::gpu::*;
use std::{ops::Range,collections::BTreeSet};
use wgpu::{self as w,Buffer,BufferUsages as B};
use serde_json::{json,Value};

/// Everything outside the independently swappable Visual and PBR streams.
/// Capture before procedural terrain appends its runtime instances.
pub(crate) fn fixed_signature(m:&Manifest,base:&[u8],visual_bytes:usize)->String{
    let geometry=if visual_bytes==0{m.pages[0].digest.clone()}else{world::digest(&base[..base.len()-visual_bytes])};
    let pages=m.pages.iter().filter(|p|p.id>0&&p.id<32).collect::<Vec<_>>();
    world::fingerprint(&(m.version,geometry,pages,&m.prototypes,&m.prototype_hierarchy,&m.actors,&m.proxies,&m.lights,&m.switches,&m.labels))
}

pub(crate) fn check_manifest(manifest:&Manifest)->Result<(),String>{
    let mut ids=BTreeSet::new();
    if manifest.version!=1||manifest.pages.is_empty()||manifest.pages[0].id!=0||manifest.pages.len()>1056
      ||manifest.pages.iter().any(|p|p.id>=1056||!ids.insert(p.id)||p.id>0&&((p.id>=32)!=(p.visual_vertices>0)))
      ||manifest.proxies.len()>2048||manifest.lights.len()>crate::lighting::clusters::MAX_LAMPS{return Err("incompatible scenery manifest".into())}
    Ok(())
}

pub struct Resources{
 pub fixed_signature:String,pub model_generation:u32,
 pub manifest:Manifest,pub visuals:Option<crate::visual::Visuals>,pub instances:crate::instances::Instances,
 /// Legacy scenery for the traced scene. Model parts keep theirs in `visuals`.
 pub scenery_trace:crate::traced::Library,
 pub fixed:Buffer,pub source:Buffer,pub shadow:Buffer,pub shadow_count:u32,
 pub sorted:Buffer,pub commands:Buffer,pub clusters:Buffer,
 pub rig_vertices:Buffer,pub rig_indices:Buffer,pub parts:[Range<u32>;BATCHES],pub poses:Buffer,
 pub part_vertices:[usize;BATCHES],
 pub ranges:Vec<Cluster>,pub resident:BTreeSet<u32>,pub requests:Vec<u32>,
 /// Pages that left residency, or were refused room, since the client
 /// last asked. The client forgets it fetched them.
 pub released:Vec<u32>,
 pub vertex_count:usize,pub index_count:usize,bytes:usize,pub pending:usize,pub max_extent:f32,
 pub checks:u32,pub misses:u32,pub peak_error:f32,
}
impl Resources{
 pub fn new(d:&w::Device,q:&w::Queue,p:&world::Project,mut manifest:Manifest,base:&[u8],budgets:&crate::tier::RenderBudgets,actors:&[ensemble::Outfit])->Result<Self,String>{
    let compact=budgets.tier.compact();
    check_manifest(&manifest)?;
    let mut g=Geometry::decode(&manifest.pages[0],base)?;
    art::refinement::validate_prototypes(&manifest,&g)?;
    let fixed_signature=fixed_signature(&manifest,base,g.visuals.byte_len());
    // Traced geometry comes from the same resident pages. The compact profile has none.
    let scenery_trace=crate::traced::scenery(&g,&manifest.traced,if compact{0}else{crate::traced::SCENERY_ROWS});
    let visuals=crate::visual::Visuals::new(d,q,p,&manifest,std::mem::take(&mut g.visuals),if compact{0}else{crate::traced::VISUAL_ROWS},budgets)?;
    let landscape=landscape::valley_instanced(p,compact,&mut manifest.prototypes);g.absorb(&landscape);drop(landscape);
    let instances=crate::instances::Instances::new(d,&manifest.prototypes,&manifest.prototype_hierarchy,budgets.cut_indices)?;
    let index_count=g.mesh.indices.len();let vertex_count=g.mesh.verts.len();
    let max_vertices=manifest.pages.iter().skip(1).try_fold(vertex_count,|s,t|s.checked_add(t.vertex_count as usize)).ok_or("vertex capacity")?;
    let max_indices=manifest.pages.iter().skip(1).try_fold(index_count,|s,t|s.checked_add(t.index_count as usize)).ok_or("index capacity")?;
    let geom=p.budgets().geometry;
    let v_limit=geom.vertices.max(MAX_VERTICES);
    let i_limit=geom.indices.max(MAX_INDICES);
    if max_vertices>v_limit||max_indices>i_limit||g.clusters.len()>MAX_CLUSTERS{return Err("scene exceeds GPU buffer budget".into())}
    let fixed=empty(d,"resident scenery vertices",B::VERTEX|B::COPY_DST|B::COPY_SRC,max_vertices*VERTEX_BYTES);
    let source=empty(d,"source indices",B::STORAGE|B::COPY_DST|B::COPY_SRC|B::INDEX,max_indices*4);
    if vertex_count!=0{q.write_buffer(&fixed,0,bytemuck::cast_slice(&g.mesh.verts));}
    if index_count!=0{q.write_buffer(&source,0,bytemuck::cast_slice(&g.mesh.indices));}
    let mut shadow_indices=vec![];
    for c in &g.clusters{
        if c.fine[2]&CAST==0{continue}
        let begin=c.coarse[0]as usize;
        shadow_indices.extend_from_slice(&g.mesh.indices[begin..begin+c.coarse[1]as usize])
    }
    let shadow=if shadow_indices.is_empty(){empty(d,"empty shadow mesh",B::INDEX,4)}else{upload(d,"resident shadow mesh",B::INDEX,&shadow_indices)};
    let shadow_count=shadow_indices.len()as u32;
    let clusters=if g.clusters.is_empty(){empty(d,"empty cluster hierarchy",B::STORAGE,std::mem::size_of::<Cluster>())}else{upload(d,"cluster hierarchy",B::STORAGE|B::COPY_DST,&g.clusters)};
    let sorted=empty(d,"compact visible indices",B::STORAGE|B::INDEX|B::COPY_SRC,max_indices*4);
    let commands=empty(d,"indexed indirect commands and counters",B::STORAGE|B::INDIRECT|B::COPY_DST|B::COPY_SRC,48+16*g.clusters.len().max(1));
    let mut merged=Mesh::default();
    let mut parts:[Range<u32>;BATCHES]=std::array::from_fn(|_|0..0);
    let mut part_vertices=[0;BATCHES];
    let human=actors.iter().find(|a|a.body.info.kind=="human");
    let horse=actors.iter().find(|a|a.body.info.kind=="horse");
    let c=p.counts();
    for k in 0..BATCHES{
        let tier=k%LEVELS;
        let start=merged.indices.len()as u32;
        let first=merged.verts.len();
        if p.game.armies.is_empty()&&(k/LEVELS!=BODY||c.players==0){continue}
        match k/LEVELS{
           RIDER if human.is_some()=>{parts[k]=parts[tier].clone();part_vertices[k]=part_vertices[tier];continue}
           BODY if human.is_some()=>{
               merged.join(&human.unwrap().lod[tier]);
               if !p.game.armies.is_empty(){regalia(&mut merged,tier);}
           }
           BODY if p.game.armies.is_empty()=>merged.join(&traveler(tier)),
           HORSE if horse.is_some()=>{merged.join(&horse.unwrap().lod[tier]);tack(&mut merged,tier)},
           model_id=>merged.join(&model(model_id,tier))
        }
        parts[k]=start..merged.indices.len()as u32;
        part_vertices[k]=merged.verts.len()-first;
    }
    let rig_vertices=if merged.verts.is_empty(){empty(d,"empty cast vertices",B::VERTEX,4)}else{upload(d,"cast vertices",B::VERTEX|B::COPY_SRC,&merged.verts)};
    let rig_indices=if merged.indices.is_empty(){empty(d,"empty cast indices",B::INDEX,4)}else{upload(d,"cast indices",B::INDEX|B::STORAGE|B::COPY_SRC,&merged.indices)};
    let poses=empty(d,"rig palettes",B::STORAGE|B::COPY_DST,(c.soldiers+c.horses+c.siege+c.groups+c.players).max(1)*std::mem::size_of::<Skin>());
    let bytes=[&fixed,&source,&shadow,&clusters,&sorted,&commands,&rig_vertices,&rig_indices,&poses,&instances.buffer].iter().map(|b|b.size()as usize).sum::<usize>()
        +instances.cuts.as_ref().map_or(0,|v|v.bytes);
    Ok(Self{fixed_signature,model_generation:0,manifest,visuals,instances,scenery_trace,fixed,source,shadow,shadow_count,sorted,commands,clusters,rig_vertices,rig_indices,parts,poses,
       ranges:g.clusters,part_vertices,resident:BTreeSet::from([0]),requests:vec![],released:vec![],vertex_count,index_count,bytes,pending:0,max_extent:0.,checks:0,misses:0,peak_error:0.})
 }
 /// Models count as they are now. Fine cloth, hair and instance lists add buffers while the game runs.
 pub fn gpu_bytes(&self)->usize{self.bytes+self.visuals.as_ref().map_or(0,|v|v.bytes)}
 /// Rows of the traced scene from absolute row `base` of the occluder buffer.
 pub fn trace(&self,base:u32)->crate::traced::Mesh{
    let empty=crate::traced::Library::default();
    let visuals=self.visuals.as_ref().map_or(&empty,|v|&v.traced);
    crate::traced::assemble(&[&self.scenery_trace,visuals],base)
 }
 pub fn install(&mut self,q:&w::Queue,id:u32,blob:&[u8])->Result<(),String>{
    if self.resident.contains(&id){return Ok(())}
    let page=self.manifest.pages.iter().find(|p|p.id==id).ok_or("unknown page")?;
    let mut data=Geometry::decode(page,blob)?;
    if id>=32{
        let installed=self.visuals.as_mut().ok_or("no visual library")?.install(q,id,&self.manifest.visuals,data.visuals)?;
        self.release();
        if installed{self.resident.insert(id);}
        return Ok(())
    }
    art::refinement::verify_prototype_page(&self.manifest.prototype_hierarchy,id,&data)?;
    let mut next=self.ranges.clone();
    let mut seen=BTreeSet::new();
    for c in data.clusters{
        let parent=next.iter_mut().find(|k|k.coarse[2]==c.coarse[2]&&k.coarse[3]==id).ok_or("missing cluster parent")?;
        if c.coarse[1]==0||!seen.insert(c.coarse[2]){return Err("invalid detail coverage".into())}
        parent.fine[0]=c.coarse[0]+self.index_count as u32;
        parent.fine[1]=c.coarse[1];
    }
    if next.iter().any(|c|c.coarse[3]==id&&c.fine[1]==0){return Err("incomplete detail page".into())}
    for i in &mut data.mesh.indices{*i+=self.vertex_count as u32}
    q.write_buffer(&self.fixed,(self.vertex_count*VERTEX_BYTES)as u64,bytemuck::cast_slice(&data.mesh.verts));
    q.write_buffer(&self.source,(self.index_count*4)as u64,bytemuck::cast_slice(&data.mesh.indices));
    // Publish only once both ranges are queued. The parent remains valid on any earlier error.
    q.write_buffer(&self.clusters,0,bytemuck::cast_slice(&next));
    if let Some(c)=&mut self.instances.cuts{c.install(q,id,self.index_count as u32,data.mesh.indices.len() as u32)}
    self.ranges=next;
    self.vertex_count+=data.mesh.verts.len();self.index_count+=data.mesh.indices.len();
    self.resident.insert(id);
    Ok(())
 }
 /// Forget pages the model pool let go, right after each change to it.
 pub(crate) fn release(&mut self){
    let Some(v)=&mut self.visuals else{return};
    for id in v.released.drain(..){self.resident.remove(&id);self.released.push(id);}
 }
 /// Clear the indirect draw and its counters before a view culls into them.
 pub fn rewind(&self,q:&w::Queue){
    q.write_buffer(&self.commands,0,bytemuck::cast_slice(&[0u32,1,0,0,0,0,0,0,0,0,0,0]));
 }
 pub fn set_sun_cascades(
    &mut self,
    frustums:[crate::cascades::Frustum;crate::cascades::CASCADES],
    focus:Vec3,
    pair:f32,
    local_shadows:bool,
 ) {
    self.instances.focus=focus;
    self.instances.pair=pair;
    self.instances.set_sun_cascades(frustums,local_shadows);
    if let Some(v)=&mut self.visuals{
        v.set_sun_cascades(frustums,focus,pair);
    }
 }
 pub(crate) fn shadow_state(
    &self,
    cast:&Cast,
    frustums:&[crate::cascades::Frustum;crate::cascades::CASCADES],
    wind_strength:f32,
    seconds:f32,
 ) -> crate::render::ShadowState {
    let mut state=crate::render::ShadowState::default();
    let visual_wind=self.visuals.as_ref().is_some_and(|v|v.has_wind());
    let wind=wind_strength!=0.&&(self.shadow_count>0||self.instances.count>0||visual_wind);
    state.wind=wind;
    if let Some(v)=&self.visuals{
        let (sh,sc,dh,dc)=v.sun_shadow_hashes();
        state.static_hashes=sh;
        state.static_counts=sc;
        state.dynamic_hashes=dh;
        state.dynamic_counts=dc;
    }
    let wind_mix=if wind{
        ((wind_strength.to_bits() as u64)<<32)|(seconds.to_bits() as u64)
    }else{0};
    for k in 0..crate::cascades::CASCADES{
        if !frustums[k].active{continue}
        if self.shadow_count>0{
            if wind{
                let h=(self.shadow_count as u64).wrapping_mul(0x9e3779b97f4a7c15)^wind_mix;
                state.dynamic_hashes[k]=state.dynamic_hashes[k].wrapping_mul(0x100000001b3)^h;
                state.dynamic_counts[k]+=1;
            }else{
                let h=(self.shadow_count as u64).wrapping_mul(0x9e3779b97f4a7c15);
                state.static_hashes[k]=state.static_hashes[k].wrapping_mul(0x100000001b3)^h;
                state.static_counts[k]+=1;
            }
        }
        if self.instances.cascade_counts[k]>0{
            let h=self.instances.cascade_hashes[k];
            if wind{
                state.dynamic_hashes[k]=state.dynamic_hashes[k].wrapping_mul(0x100000001b3)^(h^wind_mix);
                state.dynamic_counts[k]+=self.instances.cascade_counts[k];
            }else{
                state.static_hashes[k]=state.static_hashes[k].wrapping_mul(0x100000001b3)^h;
                state.static_counts[k]+=self.instances.cascade_counts[k];
            }
        }
    }
    let (ch,cc,ca)=cast.cascade_state(frustums,wind_strength,seconds);
    for k in 0..crate::cascades::CASCADES{
        if cc[k]>0{
            state.dynamic_hashes[k]=state.dynamic_hashes[k].wrapping_mul(0x100000001b3)^ch[k];
            state.dynamic_counts[k]+=cc[k];
            state.has_cast_actors[k]=ca[k];
        }
    }
    state
 }
 pub fn commit_shadows(&mut self,q:&w::Queue,actions:[crate::cascades::Action;crate::cascades::CASCADES],wind:bool)->bool{
    self.instances.commit_shadows(q,actions,wind);
    self.visuals.as_mut().is_some_and(|v|v.commit_shadows(q,actions))
 }
 #[allow(clippy::too_many_arguments)]
 pub fn update(&mut self,q:&w::Queue,cast:&Cast,sight:Sight<'_>,state:&world::State,alpha:f32,reset:bool,audit:bool,extra:usize){
    self.rewind(q);
    if !cast.skins.is_empty(){q.write_buffer(&self.poses,0,bytemuck::cast_slice(&cast.skins));}
    self.instances.update(q,&self.manifest.prototypes,&self.ranges,sight);
    self.requests.clone_from(&self.instances.requests);self.pending=self.instances.deferred;self.max_extent=self.instances.peak;self.checks+=1;
    for c in &self.ranges{
        let page=c.coarse[3];if c.fine[2]&INSTANCE!=0||page==0||self.resident.contains(&page){continue}
        let s=Vec4::from_array(c.sphere);
        // The largest projection among the views that see the cluster.
        let Some(estimate)=sight.views().iter().filter(|view|view.visible(s.truncate(),s.w+1.)).map(|view|{
            let w=(view.clip*s.truncate().extend(1.)).w;
            2.*(s.w+0.32)*view.px/(w-s.w-0.32).max(0.1)
        }).reduce(f32::max)else{continue};
        if estimate>=c.fine[3]as f32{
            self.pending+=1;self.max_extent=self.max_extent.max(estimate)
        }
        if estimate>=c.fine[3]as f32*0.64&&!self.requests.contains(&page){self.requests.push(page)}
    }
    if let Some(visuals)=&mut self.visuals{
        let budget=4096usize.saturating_sub(self.manifest.proxies.len()+extra+cast.proxies.len());
        visuals.update(q,&self.manifest.visuals,state,sight,alpha,reset,audit,budget);
        self.requests.extend(visuals.requests());
    }
    self.misses+=self.pending as u32;
    self.peak_error=self.peak_error.max(self.max_extent);
    self.requests.sort();
 }
 pub fn opaque_triangles(&self,cast:&Cast)->(usize,usize,usize,usize){
     let visuals=self.visuals.as_ref().map_or(0,|v|v.opaque_triangles());
     let instanced=self.instances.triangles+self.instances.cuts.as_ref().map_or(0,|c|c.triangles());
     let actors=self.parts.iter().zip(cast.ranges.iter()).map(|(p,r)|(p.len()/3)*r.len()).sum();
     let static_resident=self.index_count/3;
     (visuals,instanced,actors,static_resident)
 }
 pub fn transparent_triangles(&self)->usize{
     self.visuals.as_ref().map_or(0,|v|v.transparent_triangles())
 }
 pub fn opaque_draws(&self,cast:&Cast)->usize{
     let visuals=self.visuals.as_ref().map_or(0,|v|v.opaque_draws());
     let actors=self.parts.iter().zip(cast.ranges.iter()).filter(|(p,r)|!p.is_empty()&&!r.is_empty()).count();
     let static_draw=usize::from(!self.ranges.is_empty());
     visuals+self.instances.draws+actors+static_draw
 }
 pub fn transparent_draws(&self)->usize{
     self.visuals.as_ref().map_or(0,|v|v.transparent_draws())
 }
 pub fn report(&self)->Value{
     let visual_opaque=self.visuals.as_ref().map_or(0,|v|v.opaque_triangles());
     let instanced_triangles=self.instances.triangles+self.instances.cuts.as_ref().map_or(0,|c|c.triangles());
     let transparent_triangles=self.transparent_triangles();
     json!({"modelGeneration":self.model_generation,"visuals":self.visuals.as_ref().map(|v|v.report()),"pages":self.manifest.pages.len(),"resident":self.resident,"requested":self.pending_pages(),"clusters":self.ranges.len(),
       "prototypeRefinement":self.instances.cuts.as_ref().map(|v|v.report()),
       "residency":self.visuals.as_ref().map(|v|v.residency_report()),
       "residentPageBytes":self.manifest.pages.iter().filter(|p|self.resident.contains(&p.id)).map(|p|p.bytes).sum::<usize>(),
       "instances":self.instances.count,"visibleInstances":self.instances.draws,"fineInstances":self.instances.fine,
       "instancedTriangles":instanced_triangles,
       "directInstancedTriangles":self.instances.triangles,
       "opaqueTriangles":visual_opaque+instanced_triangles+self.index_count/3,
       "transparentTriangles":transparent_triangles,
       "residentVertices":self.vertex_count,"residentIndices":self.index_count,"bytes":self.gpu_bytes(),
       "parentCandidates":self.pending,"projectedDiameter":self.max_extent,"peakMissDiameter":self.peak_error,"missingCandidates":self.misses,"frames":self.checks})
 }
 pub fn draw_actors(&self,p:&mut w::RenderPass<'_>,cast:&Cast){
    p.set_vertex_buffer(0,self.rig_vertices.slice(..));p.set_index_buffer(self.rig_indices.slice(..),w::IndexFormat::Uint32);
    for (k,instances) in cast.ranges.iter().enumerate(){
      if !instances.is_empty(){p.draw_indexed(self.parts[k].clone(),0,instances.clone())}
    }
 }
}
