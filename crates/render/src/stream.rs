use art::{*,scene::*};
use crate::rig::*;
use super::gpu::*;
use std::collections::BTreeSet;
use wgpu::{self as w,Buffer,BufferUsages as B};
use serde_json::{json,Value};

/// Everything outside the independently swappable Visual and PBR streams.
/// Capture before procedural terrain appends its runtime instances.
pub(crate) fn fixed_signature(m:&Manifest,base:&[u8])->String{
    let geometry=world::digest(&base[..Geometry::fixed_bytes(base).unwrap_or(base.len())]);
    let pages=m.pages.iter().filter(|p|p.id>0&&p.id<32).collect::<Vec<_>>();
    world::fingerprint(&(m.version,geometry,pages,m.pages.first().map(|p|&p.gas),&m.prototypes,&m.prototype_hierarchy,&m.proxies,&m.lights,&m.labels))
}

/// Maximum static box proxies admitted in a scenery manifest.
pub(crate) const MAX_MANIFEST_PROXIES:usize=art::scene::MAX_PROXIES;

pub(crate) fn check_manifest(manifest:&Manifest,native:bool)->Result<(),String>{
    let max_page_id=art::refinement::Limits::for_native(native).max_page_id;
    // The players search the list by ID, so it is in order.
    if manifest.version!=1||manifest.pages.is_empty()||manifest.pages[0].id!=0||manifest.pages.len()>max_page_id as usize
      ||manifest.pages.iter().any(|p|p.id>=max_page_id||p.id>0&&((p.id>=32)!=(p.visual_vertices>0)))
      ||!manifest.pages.is_sorted_by(|a,b|a.id<b.id)
      ||manifest.proxies.len()>MAX_MANIFEST_PROXIES{return Err("incompatible scenery manifest".into())}
    Ok(())
}

pub(crate) struct StaticShadowCluster{
 pub tag:u32,
 pub asset:String,
 pub triangles:usize,
 pub bounds:crate::shadow_attribution::BoundsAabb,
}

pub struct Resources{
 pub(crate) gas:Option<crate::render::gas::Volumes>,
 pub native:bool,
 pub fixed_signature:String,pub model_generation:u32,
 pub manifest:Manifest,pub visuals:Option<crate::visual::Visuals>,pub instances:crate::instances::Instances,
 /// Legacy scenery for the traced scene. Model parts keep theirs in `visuals`.
 pub scenery_trace:crate::traced::Library,
 pub fixed:Buffer,pub source:Buffer,pub shadow:Buffer,pub shadow_count:u32,
 pub(crate) shadow_clusters:Vec<StaticShadowCluster>,
 pub sorted:Buffer,pub commands:Buffer,pub clusters:Buffer,
 pub ranges:Vec<Cluster>,pub resident:BTreeSet<u32>,pub requests:Vec<u32>,
 /// Pages that left residency, or were refused room, since the client
 /// last asked. The client forgets it fetched them.
 pub released:Vec<u32>,
 pub vertex_count:usize,pub index_count:usize,bytes:usize,pub pending:usize,pub max_extent:f32,
 pub checks:u32,pub misses:u32,pub peak_error:f32,
}
/// Checks and decodes the file of one page, on any thread.
pub struct PageReader{page:art::scene::Page,native:bool,light:bool}
impl PageReader{
 pub fn read(&self,file:&[u8])->Result<ReadyPage,String>{
    let data=if self.light{
        if file.len()!=self.page.bytes||world::digest(file)!=self.page.digest{return Err("invalid page of baked light".into())}
        Body::Light(file.to_vec())
    }else{Body::Mesh(Geometry::decode_for(&self.page,file,self.native)?)};
    Ok(ReadyPage{id:self.page.id,digest:self.page.digest.clone(),data})
 }
}
/// What a page holds: geometry, or the light that was baked for its level.
enum Body{Mesh(Geometry),Light(Vec<u8>)}
/// A decoded page. Only its upload is left for the renderer.
#[cfg_attr(target_arch="wasm32",allow(dead_code))]
pub struct ReadyPage{id:u32,digest:String,data:Body}
#[cfg(any(not(target_arch="wasm32"),target_feature="atomics"))]
impl ReadyPage{
 pub(crate) fn id(&self)->u32{self.id}
}
impl Resources{
 /// `base` is let go as soon as it is decoded, if it is given away.
 pub fn new<'a>(d:&w::Device,q:&w::Queue,p:&world::Project,mut manifest:Manifest,base:impl Into<std::borrow::Cow<'a,[u8]>>,budgets:&crate::tier::RenderBudgets,sims:Option<&dyn crate::gpu_sim::SimPrograms>)->Result<Self,String>{
    let compact=budgets.tier.compact();
    let native=p.budgets().is_unlimited();
    check_manifest(&manifest,native)?;
    let base=base.into();
    let fixed_signature=fixed_signature(&manifest,&base);
    let mut g=Geometry::decode_for(&manifest.pages[0],base,native)?;
    art::refinement::validate_prototypes(&manifest,&g)?;
    let gas=crate::render::gas::Volumes::new(d,q,p,std::mem::take(&mut g.gas))?;
    // Traced geometry comes from the same resident pages. The compact profile has none.
    let scenery_trace=crate::traced::scenery(&g,&manifest.traced,if compact{0}else{crate::traced::SCENERY_ROWS});
    let visuals=crate::visual::Visuals::new(d,q,p,&manifest,std::mem::take(&mut g.visuals),if compact{0}else{crate::traced::VISUAL_ROWS},budgets,sims)?;
    let landscape=landscape::valley_instanced(p,compact,&mut manifest.prototypes);g.absorb(&landscape);drop(landscape);
    let instances=crate::instances::Instances::new(d,&manifest.prototypes,&manifest.prototype_hierarchy,budgets.cut_indices,native)?;
    let index_count=g.mesh.indices.len();let vertex_count=g.mesh.verts.len();
    let max_vertices=manifest.pages.iter().skip(1).try_fold(vertex_count,|s,t|s.checked_add(t.vertex_count as usize)).ok_or("vertex capacity")?;
    let max_indices=manifest.pages.iter().skip(1).try_fold(index_count,|s,t|s.checked_add(t.index_count as usize)).ok_or("index capacity")?;
    let geom=p.budgets().geometry;
    let v_limit=geom.vertices.max(MAX_VERTICES);
    let i_limit=geom.indices.max(MAX_INDICES);
    if max_vertices>v_limit||max_indices>i_limit||g.clusters.len()>MAX_CLUSTERS{return Err("scene exceeds GPU buffer budget".into())}
    let limits=d.limits();
    let vertex_bytes=(max_vertices as u64).saturating_mul(VERTEX_BYTES as u64);
    let index_bytes=(max_indices as u64).saturating_mul(4);
    if vertex_bytes>limits.max_buffer_size||index_bytes>(limits.max_storage_buffer_binding_size as u64).min(limits.max_buffer_size){
        return Err(format!(
            "scenery geometry ({:.1} MiB vertices, {:.1} MiB indices) exceeds adapter buffer limits ({:.1} MiB buffer, {:.1} MiB storage)",
            vertex_bytes as f64 / 1_048_576., index_bytes as f64 / 1_048_576.,
            limits.max_buffer_size as f64 / 1_048_576., limits.max_storage_buffer_binding_size as f64 / 1_048_576.
        ))
    }
    let fixed=empty(d,"resident scenery vertices",B::VERTEX|B::COPY_DST|B::COPY_SRC,max_vertices*VERTEX_BYTES);
    let source=empty(d,"source indices",B::STORAGE|B::COPY_DST|B::COPY_SRC|B::INDEX,max_indices*4);
    if vertex_count!=0{q.write_buffer(&fixed,0,bytemuck::cast_slice(&g.mesh.verts));}
    if index_count!=0{q.write_buffer(&source,0,bytemuck::cast_slice(&g.mesh.indices));}
    let mut shadow_indices=vec![];
    let mut shadow_clusters=vec![];
    for c in &g.clusters{
        if c.fine[2]&CAST==0{continue}
        let begin=c.coarse[0]as usize;
        let len=c.coarse[1]as usize;
        let slice=&g.mesh.indices[begin..begin+len];
        shadow_indices.extend_from_slice(slice);
        let tag=c.coarse[2];
        let asset=manifest.labels.get(&tag).cloned().unwrap_or_else(||match tag{
            1000=>"terrain".to_owned(),
            0=>"staticMesh".to_owned(),
            id=>format!("staticMesh#{id}"),
        });
        let mut bounds=crate::shadow_attribution::BoundsAabb::empty();
        for &idx in slice{
            if let Some(v)=g.mesh.verts.get(idx as usize){
                bounds.union_point(v.pos);
            }
        }
        if !bounds.is_valid(){
            bounds=crate::shadow_attribution::BoundsAabb::from_sphere([c.sphere[0],c.sphere[1],c.sphere[2]],c.sphere[3]);
        }
        shadow_clusters.push(StaticShadowCluster{tag,asset,triangles:len/3,bounds});
    }
    let shadow=if shadow_indices.is_empty(){empty(d,"empty shadow mesh",B::INDEX,4)}else{upload(d,"resident shadow mesh",B::INDEX,&shadow_indices)};
    let shadow_count=shadow_indices.len()as u32;
    let clusters=if g.clusters.is_empty(){empty(d,"empty cluster hierarchy",B::STORAGE,std::mem::size_of::<Cluster>())}else{upload(d,"cluster hierarchy",B::STORAGE|B::COPY_DST,&g.clusters)};
    let sorted=empty(d,"compact visible indices",B::STORAGE|B::INDEX|B::COPY_SRC,max_indices*4);
    let commands=empty(d,"indexed indirect commands and counters",B::STORAGE|B::INDIRECT|B::COPY_DST|B::COPY_SRC,48+16*g.clusters.len().max(1));
    let bytes=[&fixed,&source,&shadow,&clusters,&sorted,&commands,&instances.buffer].iter().map(|b|b.size()as usize).sum::<usize>()
        +instances.cuts.as_ref().map_or(0,|v|v.bytes)+gas.as_ref().map_or(0,|v|v.bytes);
    Ok(Self{native,gas,fixed_signature,model_generation:0,manifest,visuals,instances,scenery_trace,fixed,source,shadow,shadow_count,shadow_clusters,sorted,commands,clusters,
       ranges:g.clusters,resident:BTreeSet::from([0]),requests:vec![],released:vec![],vertex_count,index_count,bytes,pending:0,max_extent:0.,checks:0,misses:0,peak_error:0.})
 }
 /// Models count as they are now. Fine cloth, hair and instance lists add buffers while the game runs.
 pub fn gpu_bytes(&self)->usize{self.bytes+self.visuals.as_ref().map_or(0,|v|v.bytes)}
 /// Rows of the traced scene from absolute row `base` of the occluder buffer.
 pub fn trace(&self,base:u32)->crate::traced::Mesh{
    let empty=crate::traced::Library::default();
    let visuals=self.visuals.as_ref().map_or(&empty,|v|&v.traced);
    crate::traced::assemble(&[&self.scenery_trace,visuals],base)
 }
 fn page(&self,id:u32)->Result<&art::scene::Page,String>{
    self.manifest.pages.binary_search_by_key(&id,|p|p.id).map(|i|&self.manifest.pages[i]).map_err(|_|"unknown page".into())
 }
 pub fn reader(&self,id:u32)->Result<PageReader,String>{
    let light=self.visuals.as_ref().and_then(|v|v.baked.as_ref()).is_some_and(|b|b.light.page==id);
    Ok(PageReader{page:self.page(id)?.clone(),native:self.native,light})
 }
 #[cfg(any(not(target_arch="wasm32"),target_feature="atomics"))]
 pub fn install_ready(&mut self,q:&w::Queue,ready:ReadyPage)->Result<(),String>{
    if self.page(ready.id)?.digest!=ready.digest{return Err(format!("geometry page {} is from another build",ready.id))}
    self.place(q,ready.id,ready.data)
 }
 pub fn install(&mut self,q:&w::Queue,id:u32,blob:&[u8])->Result<(),String>{
    if self.resident.contains(&id){return Ok(())}
    let data=self.reader(id)?.read(blob)?.data;
    self.place(q,id,data)
 }
 fn place(&mut self,q:&w::Queue,id:u32,data:Body)->Result<(),String>{
    if self.resident.contains(&id){return Ok(())}
    let mut data=match data{
        Body::Mesh(data)=>data,
        Body::Light(blob)=>{
            self.visuals.as_mut().and_then(|v|v.baked.as_mut()).ok_or("no baked light")?.install(q,&blob)?;
            self.resident.insert(id);
            return Ok(())
        }
    };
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
 /// Whether a page holds clusters of the models' hierarchies.
 pub(crate) fn clusters(&self,id:u32)->bool{
    self.visuals.as_ref().and_then(|v|v.cuts.as_ref()).is_some_and(|c|c.pages.contains(&id))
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
    frame:u32,
 ) {
    self.instances.focus=focus;
    self.instances.pair=pair;
    // Props only stand and sway.
    self.instances.set_sun_cascades(frustums.map(crate::cascades::Frustum::of_still),local_shadows);
    if let Some(v)=&mut self.visuals{
        v.set_sun_cascades(frustums,focus,pair,local_shadows,frame);
    }
 }
 pub(crate) fn shadow_state(
    &self,
    frustums:&[crate::cascades::Frustum;crate::cascades::CASCADES],
    wind_strength:f32,
    seconds:f32,
 ) -> crate::render::ShadowState {
    let mut state=crate::render::ShadowState::default();
    let visual_wind=self.visuals.as_ref().is_some_and(|v|v.has_wind());
    let wind=wind_strength!=0.&&(self.shadow_count>0||self.instances.count>0||visual_wind);
    state.wind=frustums.map(|f|wind&&!f.calm);
    if let Some(v)=&self.visuals{
        let (sh,sc,dh,dc)=v.sun_shadow_hashes();
        let (wh,nwh)=v.sun_dynamic_split_hashes();
        state.static_hashes=sh;
        state.static_counts=sc;
        state.static_places=v.sun_static_places();
        state.dynamic_hashes=dh;
        state.dynamic_counts=dc;
        state.wind_hashes=wh;
        state.non_wind_dynamic_hashes=nwh;
    }
    let wind_mix=if wind{
        ((wind_strength.to_bits() as u64)<<32)|(seconds.to_bits() as u64)
    }else{0};
    for k in 0..crate::cascades::CASCADES{
        if !frustums[k].active{continue}
        let wind=state.wind[k];
        if self.shadow_count>0{
            if wind{
                let h=(self.shadow_count as u64).wrapping_mul(0x9e3779b97f4a7c15)^wind_mix;
                state.dynamic_hashes[k]=state.dynamic_hashes[k].wrapping_mul(0x100000001b3)^h;
                state.wind_hashes[k]=state.wind_hashes[k].wrapping_mul(0x100000001b3)^h;
                state.dynamic_counts[k]+=1;
            }else{
                let h=(self.shadow_count as u64).wrapping_mul(0x9e3779b97f4a7c15);
                state.static_hashes[k]=state.static_hashes[k].wrapping_mul(0x100000001b3)^h;
                state.static_places[k]=state.static_places[k].wrapping_mul(0x100000001b3)^h;
                state.others[k]=state.others[k].wrapping_mul(0x100000001b3)^h;
                state.static_counts[k]+=1;
            }
        }
        if self.instances.cascade_counts[k]>0{
            let h=self.instances.cascade_hashes[k];
            if wind{
                let wh=h^wind_mix;
                state.dynamic_hashes[k]=state.dynamic_hashes[k].wrapping_mul(0x100000001b3)^wh;
                state.wind_hashes[k]=state.wind_hashes[k].wrapping_mul(0x100000001b3)^wh;
                state.dynamic_counts[k]+=self.instances.cascade_counts[k];
            }else{
                state.static_hashes[k]=state.static_hashes[k].wrapping_mul(0x100000001b3)^h;
                state.static_places[k]=state.static_places[k].wrapping_mul(0x100000001b3)^h;
                state.others[k]=state.others[k].wrapping_mul(0x100000001b3)^h;
                state.static_counts[k]+=self.instances.cascade_counts[k];
            }
        }
    }
    state
 }
 pub fn set_shadow_attribution(&mut self,enabled:bool){
    self.instances.set_shadow_attribution(enabled);
    if let Some(v)=&mut self.visuals{
        v.set_shadow_attribution(enabled);
    }
 }
 pub fn commit_shadows(&mut self,q:&dyn crate::post::Mail,actions:[crate::cascades::Action;crate::cascades::CASCADES],lamps:[&[crate::shadows::Draw];2],wind:[bool;crate::cascades::CASCADES],tiles:&crate::sun_tiles::Due)->bool{
    self.instances.commit_shadows(q,actions,wind);
    self.visuals.as_mut().is_some_and(|v|v.commit_shadows(q,actions,lamps,tiles))
 }
 #[allow(clippy::too_many_arguments)]
 pub(crate) fn build_shadow_attribution(
    &self,
    frame:u32,
    tick:u32,
    actions:[crate::cascades::Action;crate::cascades::CASCADES],
    reasons:&[Vec<crate::cascades::RefreshReason>;crate::cascades::CASCADES],
    has_dynamic:[bool;crate::cascades::CASCADES],
    wind:[bool;crate::cascades::CASCADES],
    clock:Option<&crate::timing::Timer>,
 ) -> crate::shadow_attribution::ShadowAttribution {
    use crate::cascades::{Action,CASCADES};
    use crate::shadow_attribution::{
        CasterBucket,CasterLod,CasterReasons,CasterSource,RawCasterSubmission,RendererShadowTotals,
        ShadowAttribution,
    };
    let mut subs=Vec::new();
    if let Some(v)=&self.visuals{
        subs.extend_from_slice(v.shadow_attribution());
    }
    subs.extend_from_slice(self.instances.shadow_attribution());
    let mut static_mesh_renderer_tris=0usize;
    if self.shadow_count>0{
        for k in 0..CASCADES{
            let (bucket,creasons)=if wind[k]{
                (CasterBucket::Dynamic,CasterReasons::GLOBAL_WIND_BUCKET)
            }else{
                (CasterBucket::Static,CasterReasons::STATIC_FULL_REDRAW)
            };
            let drawn=if wind[k]{
                actions[k].draws_dynamic()&&(actions[k]==Action::Full||has_dynamic[k])
            }else{
                actions[k].draws_static()
            };
            if !drawn{continue}
            static_mesh_renderer_tris+=self.shadow_count as usize/3;
            for (cluster_idx,cluster) in self.shadow_clusters.iter().enumerate(){
                if cluster.triangles==0{continue}
                subs.push(RawCasterSubmission{
                    cascade:k,
                    source:CasterSource::StaticMesh,
                    asset:cluster.asset.clone(),
                    lod:CasterLod::Static,
                    bucket,
                    instance_key:cluster_idx as u64,
                    draw_key:0,
                    triangles:cluster.triangles,
                    bounds:cluster.bounds,
                    reasons:creasons,
                    entity:None,
                    tag:(cluster.tag!=0).then_some(cluster.tag),
                });
            }
        }
    }
    let timings=std::array::from_fn(|k|clock.and_then(|c|c.sun_cascade_timing(k)));
    let renderer_totals=RendererShadowTotals{
        visuals:self.visuals.as_ref().map_or(0,|v|v.shadow_triangles()),
        instances:self.instances.shadow_triangles,
        static_mesh:static_mesh_renderer_tris,
    };
    ShadowAttribution::build(frame,tick,wind.contains(&true),actions,reasons,timings,subs,renderer_totals)
 }
 #[allow(clippy::too_many_arguments)]
 pub fn update(&mut self,q:&dyn crate::post::Mail,sight:Sight<'_>,state:&world::State,terrain:&world::Terrain,alpha:f32,reset:bool,audit:bool,extra:usize,custom:Option<&mut crate::materials::CustomMaterials>){
    self.rewind(q);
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
        let budget=crate::lighting::dynamic_proxy_budget(self.manifest.proxies.len(),extra);
        visuals.update(q,&self.manifest.visuals,state,Some(terrain),sight,alpha,reset,audit,budget,custom);
        self.requests.extend(visuals.requests());
    }
    self.misses+=self.pending as u32;
    self.peak_error=self.peak_error.max(self.max_extent);
    self.requests.sort();
 }
 pub fn opaque_triangles(&self)->(usize,usize,usize){
     let visuals=self.visuals.as_ref().map_or(0,|v|v.opaque_triangles());
     let instanced=self.instances.triangles+self.instances.cuts.as_ref().map_or(0,|c|c.triangles());
     let static_resident=self.index_count/3;
     (visuals,instanced,static_resident)
 }
 pub fn transparent_triangles(&self)->usize{
     self.visuals.as_ref().map_or(0,|v|v.transparent_triangles())
 }
 pub fn opaque_draws(&self)->usize{
     let visuals=self.visuals.as_ref().map_or(0,|v|v.opaque_draws());
     let static_draw=usize::from(!self.ranges.is_empty());
     visuals+self.instances.draws+static_draw
 }
 pub fn transparent_draws(&self)->usize{
     self.visuals.as_ref().map_or(0,|v|v.transparent_draws())
 }
 pub fn frame_report(&self)->Value{
     if self.manifest.pages.len() <= 256 { return self.report() }
     let (visual,instanced,resident)=self.opaque_triangles();
     json!({"summary":true,"modelGeneration":self.model_generation,
         "visuals":self.visuals.as_ref().map(|v|v.frame_totals()),
         "pages":self.manifest.pages.len(),"residentCount":self.resident.len(),"clusters":self.ranges.len(),
         "instances":self.instances.count,"visibleInstances":self.instances.draws,"fineInstances":self.instances.fine,
         "opaqueTriangles":visual+instanced+resident,"transparentTriangles":self.transparent_triangles(),
         "residentVertices":self.vertex_count,"residentIndices":self.index_count,"bytes":self.gpu_bytes(),
         "missingCandidates":self.misses,"frames":self.checks})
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
       "instancedShadowTriangles":self.instances.shadow_triangles,
       "staticShadowMeshTriangles":self.shadow_count as usize/3,
       "directInstancedTriangles":self.instances.triangles,
       "opaqueTriangles":visual_opaque+instanced_triangles+self.index_count/3,
       "transparentTriangles":transparent_triangles,
       "residentVertices":self.vertex_count,"residentIndices":self.index_count,"bytes":self.gpu_bytes(),
       "parentCandidates":self.pending,"projectedDiameter":self.max_extent,"peakMissDiameter":self.peak_error,"missingCandidates":self.misses,"frames":self.checks})
 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_manifest_distinguishes_portable_and_native_page_limits() {
        let mut manifest = Manifest {
            version: 1,
            pages: vec![
                Page { id: 0, name: "foundation".into(), ..Default::default() },
                Page {
                    id: art::refinement::PORTABLE_MAX_PAGE_ID,
                    name: "models-1056".into(),
                    visual_vertices: 3,
                    visual_indices: 3,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert!(check_manifest(&manifest, false).is_err());
        assert!(check_manifest(&manifest, true).is_ok());

        manifest.pages[1].id = art::refinement::NATIVE_MAX_PAGE_ID - 1;
        assert!(check_manifest(&manifest, true).is_ok());

        manifest.pages[1].id = art::refinement::NATIVE_MAX_PAGE_ID;
        assert!(check_manifest(&manifest, true).is_err());

        // A player takes as many pages as the cooker makes, whatever the project is for.
        for target in ["any", "web", "native"] {
            let mut p = world::fixtures::example();
            p.game.budgets = Some(serde_json::from_value(serde_json::json!({"target": target})).unwrap());
            let most = art::refinement::Limits::for_project(&p).max_page_id;
            for (id, fits) in [(most - 1, true), (most, false)] {
                manifest.pages[1].id = id;
                assert_eq!(check_manifest(&manifest, p.budgets().is_unlimited()).is_ok(), fits, "{target} {id}");
            }
        }
    }

    #[test]
    fn check_manifest_accepts_up_to_32768_proxies() {
        let mut manifest = Manifest {
            version: 1,
            pages: vec![Page { id: 0, name: "foundation".into(), ..Default::default() }],
            proxies: vec![BoxProxy::default(); 2_049],
            ..Default::default()
        };
        assert!(check_manifest(&manifest, false).is_ok());
        assert!(check_manifest(&manifest, true).is_ok());

        manifest.proxies.resize(MAX_MANIFEST_PROXIES, BoxProxy::default());
        assert!(check_manifest(&manifest, false).is_ok());
        assert!(check_manifest(&manifest, true).is_ok());

        manifest.proxies.push(BoxProxy::default());
        assert!(check_manifest(&manifest, false).is_err());
        assert!(check_manifest(&manifest, true).is_err());
    }
}
