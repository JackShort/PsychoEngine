//! Offline generators for the original valley scenery. Every prop has a stable object ID.
use super::*;
use crate::scene::*;
use std::collections::BTreeMap;
use world::{Project,Prop};
const MASONRY:Surface=mat(0x968d7a,ROCK);
const STONE:Surface=mat(0xb9ae91,ROCK);
const TRIM:Surface=mat(0xd1c5a3,ROCK);
const DARK:Surface=mat(0x49342a,WOOD);
const OAK:Surface=mat(0x805136,WOOD);
const CLOTH:Surface=mat(0xf4dfb3,FABRIC);
const IRON:Surface=mat(0x494645,METAL);
const BRASS:Surface=mat(0xe6b459,METAL);
const AMBER:Surface=mat(0xffad48,GLOW);
const MOSS:Surface=mat(0x758432,LEAF);
pub struct Package{pub index:Manifest,pub pages:Vec<Vec<u8>>,
 /// The other files of the foundation, as its page lists them.
 pub parts:Vec<Vec<u8>>,
 /// What a level with baked light keeps where, for `Package::fill`.
 pub room:crate::visual::room::Room}
impl Package{
 /// The foundation as a player has it, all its files one after the other.
 pub fn foundation(&self)->Vec<u8>{std::iter::once(&self.pages[0]).chain(&self.parts).flatten().copied().collect()}
 /// Add the page of baked light, last. It counts one vertex, as pages of
 /// models must, so that no room is kept for more. Without texels a level has the room
 /// and no light yet.
 pub fn fill(&mut self,texels:Vec<u32>,layers:u32,sun:[f32;4],more:crate::visual::light::More)->Result<(),String>{
    let light=self.index.visuals.light.as_mut().ok_or("this level has no room for baked light")?;
    (light.layers,light.sun)=(if texels.is_empty(){0}else{layers},sun);
    if texels.len()!=light.texels(){return Err("baked light has the wrong size".into())}
    let coordinates=std::mem::take(&mut self.room.coordinates);
    let air=more.air.map_or(vec![],|(air,probes)|{light.air=Some(air);probes});
    if air.len()!=light.air.map_or(0,|a|a.count())*crate::visual::light::PROBE{return Err("baked light has the wrong number of probes".into())}
    let mirror=more.mirror.map_or(vec![],|(mirror,texels)|{light.mirror=Some(mirror);texels});
    if mirror.len()!=light.mirror.as_ref().map_or(0,|m|m.texels()){return Err("the reflections of baked light have the wrong size".into())}
    let bytes=light.write(&crate::visual::light::Sheet{coordinates,texels,air,mirror});
    self.index.pages.push(Page{id:light.page,name:"baked-light".into(),visual_vertices:1,digest:world::digest(&bytes),bytes:bytes.len(),priority:0,..Default::default()});
    self.pages.push(bytes);
    Ok(())
 }
 /// The same with a bake that the project keeps. A part that the bake does not
 /// know gets the live light. Returns the entity and number of each such part.
 pub fn lay(&mut self,kept:&crate::visual::kept::Kept)->Result<Vec<(String,u32)>,String>{
    let light=self.index.visuals.light.as_mut().ok_or("this level has no room for baked light")?;
    light.layers=kept.layers;
    let known=kept.parts().map(|(b,texels)|(b.digest.as_str(),(b.size,texels))).collect::<BTreeMap<_,_>>();
    let mut atlas=vec![0;light.texels()];
    let mut unknown=vec![];
    for b in &self.room.blocks{
        // The block has a margin around the part.
        match known.get(b.digest.as_str()).filter(|(size,_)|size[0]<=b.size[0]&&size[1]<=b.size[1]){
            Some((size,texels))=>light.put(&mut atlas,b.place,*size,texels),
            None=>{light.places[b.slot as usize]=0;unknown.push((b.entity.clone(),b.part));}
        }
    }
    self.fill(atlas,kept.layers,kept.sun,crate::visual::light::More{air:kept.air.map(|a|(a,kept.probes.clone())),mirror:kept.mirror.clone().map(|m|(m,kept.cubes.clone()))})?;
    Ok(unknown)
 }
}
pub fn cook(project:&Project,meshes:&BTreeMap<String,Mesh>)->Result<Package,String>{
 cook_with_models(project,meshes,BTreeMap::new())
}
pub fn cook_with_models(project:&Project,meshes:&BTreeMap<String,Mesh>,models:BTreeMap<String,crate::visual::Imported>)->Result<Package,String>{
 cook_with_surfaces(project,meshes,models,None,usize::MAX,&crate::work::Bare)
}
/// With a validated local surface reader, derive card UVs from packaged opacity.
/// Geometry-only callers keep their existing mapping and do no file I/O.
/// What takes long and depends on one model alone goes to the shelf.
pub fn cook_with_surfaces(project:&Project,meshes:&BTreeMap<String,Mesh>,models:BTreeMap<String,crate::visual::Imported>,
 source:Option<&dyn Fn(&world::Asset)->Result<Vec<u8>,String>>,placed:usize,shelf:&dyn crate::work::Shelf)->Result<Package,String>{
 cook_lit(project,meshes,models,source,placed,shelf,None)
}
/// The same, with room for baked light. `Package::fill` must follow it.
pub fn cook_lit(project:&Project,meshes:&BTreeMap<String,Mesh>,models:BTreeMap<String,crate::visual::Imported>,
 source:Option<&dyn Fn(&world::Asset)->Result<Vec<u8>,String>>,placed:usize,shelf:&dyn crate::work::Shelf,light:Option<&crate::visual::room::Ask>)->Result<Package,String>{
 let mut index=Manifest{version:1,..Default::default()};
 let mut base=Geometry::default();
 let mut details:BTreeMap<u32,Geometry>=BTreeMap::new();
 let geom=project.budgets().geometry;
 let scenery_vertices=geom.vertices.min(u32::MAX as usize).saturating_sub(500_000);
 let scenery_indices=geom.indices.min(u32::MAX as usize);
 let proto_vertices=geom.vertices.min(u32::MAX as usize)/2;
 let proto_indices=geom.indices.min(u32::MAX as usize)/2;
 // Keep tiny generated replacements whole. Removing an alpha-tested card
 // from a thicket can expose a hole much larger than the geometry it saves.
 let mut resident_budget=256*1024usize;
 let mut support=crate::refinement::Support::default();
 let mut cutouts=crate::refinement::foliage::Budget::with_geometry_limits(scenery_vertices,scenery_indices);
 for (id,name) in [(1000,"terrain"),(1001,"highlands"),(1002,"meadow"),(1003,"forest")]{index.labels.insert(id,name.into());}
 if ["spruce-tip","pine-spray","beech-bark"].iter().all(|k|project.assets.contains_key(*k)){
    let id=0x700000;
    let asset=&project.assets["spruce-tip"];
    let tips=match source{
        Some(load) if asset.format=="surface"=>
            crate::material::cutouts::resolve::<6>(&asset.settings,21,3,||load(asset))
                .map_err(|e|format!("spruce-tip: {e}"))?,
        _=>None,
    };
    let low=landscape::spruce_sheet(&mut Dice::new(1889),false,tips.as_ref());
    let high=landscape::spruce_sheet(&mut Dice::new(1889),true,tips.as_ref());
    base.add(&low,id,7,INSTANCE|PARENT,237);
    cutouts.protect_near(&mut base,&high,&[53,54],crate::refinement::surface_support(&asset.settings)?,|_|None);
    details.entry(7).or_default().add(&high,id,7,INSTANCE,0);
    index.prototypes.push(Prototype{id,name:"spruce".into(),role:"pine".into(),instances:vec![],scatter:true});
 }
 let mut spatial=crate::refinement::Budget::for_project(project);
 for (key,asset) in &project.assets{
    if asset.format!="prototype"||!meshes.contains_key(key){continue}
    let index_id=0x700000+index.prototypes.len()as u32;
    let role=asset.settings["role"].as_str().unwrap_or("mesh");
    let high=meshes.get(key).ok_or("missing fine prototype")?;
    let low=meshes.get(&format!("{key}~base")).ok_or("missing coarse prototype")?;
    let page=match role{"tree"|"pine"|"shrub"=>7,"arch"|"ruin"|"wall"=>1,"rock"=>8,_=>6};
    let threshold=asset.settings["threshold"].as_u64().unwrap_or(132).clamp(2,4096)as u32;
    let wild=asset.settings["wild"].as_bool().unwrap_or(false);
    let count=if wild||matches!(role,"tree"|"pine"|"shrub"){0}else{
        project.scene.entities.iter().filter_map(|e|e.components.prop.as_ref())
            .filter(|p|p.asset.as_ref().map_or(p.kind==role,|id|id==key)).count()
    };
    let clustered=match crate::refinement::prototype(&asset.settings,high,low,index_id,page,count,base.mesh.indices.len()as u32,
        details.get(&page).map_or(0,|g|g.mesh.indices.len()as u32),&mut spatial,proto_vertices,proto_indices)?{
        Ok(made)=>Some(made),
        Err(why)=>{
            if crate::refinement::refused(&asset.settings,why){index.unclustered.insert(key.clone(),why.into());}
            None
        }
    };
    let (low,refined)=if let Some((foundation,children,_))=&clustered{(foundation,children)}else{(low,high)};
    base.add(low,index_id,page,INSTANCE|PARENT,threshold);
    let masked=matches!(role,"tree"|"pine"|"shrub")||asset.settings["parts"].as_array().is_some_and(|parts|
        parts.iter().any(|part|part["leaves"].as_bool()==Some(true)));
    if clustered.is_none()&&!masked{support.protect(&mut base,high,wild)}
    if clustered.is_none()&&masked{
        // Only explicit leaf materials participate. Keep trunks and other
        // surfaces separate even when they share the same instance tag.
        let slots=asset.settings["parts"].as_array().into_iter().flatten()
            .filter(|p|p["leaves"].as_bool()==Some(true))
            .filter_map(|p|p["slot"].as_u64().filter(|&s|s<32).map(|s|32+s as u8))
            .collect::<std::collections::BTreeSet<_>>();
        let slots=slots.into_iter().collect::<Vec<_>>();
        let policy=crate::refinement::Settings::resolve(&asset.settings)?.unwrap_or_default();
        cutouts.protect_mixed(&mut base,high,&slots,policy.near_support_kib*1024,|slot|{
            let read=source?;
            let map=crate::refinement::foliage::leaf_surface(&project.assets,asset,slot)?;
            let sheet=read(map).ok()?;
            let branches=crate::refinement::foliage::Branches::verified(
                policy.canopy_support_kib,&project.assets,asset,|surface|read(surface).ok());
            Some((sheet,branches))
        });
    }
    let parent=base.clusters.last_mut().ok_or("prototype has no base")?;
    if let Some((_,_,group))=&clustered{
        let extra=group.support_indices();
        parent.coarse[1]-=extra;
        parent.fine[2]|=extra<<8;
    }
    let s=Vec4::from_array(high.bounds());parent.sphere[3]=parent.sphere[3].max(s.w+s.truncate().distance(Vec3::from_slice(&parent.sphere[..3])));
    details.entry(page).or_default().add(refined,index_id,page,INSTANCE,0);
    if let Some((_,_,group))=clustered{index.prototype_hierarchy.push(group)}
    index.prototypes.push(Prototype{id:index_id,name:key.clone(),role:role.into(),instances:vec![],scatter:asset.settings["wild"].as_bool().unwrap_or(false)});
 }
 // A mesh names its lamp in eight bits, where zero means none.
 // Partition emissive-linked lights first in `index.lights` so up to 255
 // emissive-linked prop lights always occupy indices 0..255 regardless of how
 // many total lights exist in the scene.
 let mut emitters:BTreeMap<&str,u8>=BTreeMap::new();
 let mut emissive_lights=Vec::new();
 let mut regular_lights=Vec::new();
 for e in &project.scene.entities{
    let Some(l)=&e.components.light else{continue};
    let lamp=Radiance::local(l,entity_matrix(project,e));
    if let Some(id)=l.emissive.as_deref(){
        let slot=u8::try_from(emissive_lights.len()+1)
            .map_err(|_|"a level holds at most 255 emissive-linked lights")?;
        emitters.insert(id,slot);
        emissive_lights.push(lamp);
    }else{
        regular_lights.push(lamp);
    }
 }
 index.lights=emissive_lights;
 index.lights.extend(regular_lights);
 let mut gas_bytes=0;
 for (i,e) in project.scene.entities.iter().enumerate(){
    if let Some(g)=&e.components.gas && !base.gas.contains_key(&g.asset){
       let id=&g.asset;
       let asset=project.assets.get(id).filter(|a|a.format=="volume").ok_or_else(||format!("{} needs volume asset {id}",e.id))?;
       if !world::valid_id(id)||!(1..=MAX_GAS_CLIP_BYTES).contains(&asset.bytes){return Err(format!("invalid gas clip {id}"))}
       gas_bytes+=asset.bytes;
       if gas_bytes>MAX_GAS_BYTES{return Err("gas clips exceed 64 MiB per foundation".into())}
       let load=source.ok_or("the foundation needs a source for its gas clips")?;
       let bytes=load(asset).map_err(|e|format!("gas clip {id}: {e}"))?;
       if bytes.len()!=asset.bytes{return Err(format!("gas clip size mismatch for {id}"))}
       base.gas.insert(id.clone(),bytes);
    }
    let id=2000+i as u32;
    let mut m=entity_matrix(project,e);
    index.labels.insert(id,e.id.clone());
    let Some(p)=&e.components.prop else{continue};
    if p.kind=="bridge"{m.w_axis.y=e.components.transform.translation[1]+0.02}
    m*=Mat4::from_scale(Vec3::from_array(p.size));
    let options=index.prototypes.iter().enumerate().filter(|(_,x)|match &p.asset{Some(key)=>x.name==*key,None=>x.role==p.kind&&x.role!="mesh"}).map(|(i,_)|i).collect::<Vec<_>>();
    if !options.is_empty(){
        let slot=options[p.variant as usize%options.len()];
        let proto=&mut index.prototypes[slot];
        let mut tint=linear(to_rgb(&p.tint));
        if matches!(p.kind.as_str(),"tree"|"pine"|"shrub"|"rock"){
            let mut dice=Dice::new(id.wrapping_mul(87773)^p.variant);
            m*=rot(dice.f(-PI,PI))*Mat4::from_scale(vec3(dice.f(0.81,1.16),dice.f(0.84,1.21),dice.f(0.79,1.16)));
            tint*=if p.variant%9==7{vec3(1.46,0.697,0.43)}else{vec3(dice.f(0.73,1.24),dice.f(0.792,1.08),dice.f(0.71,1.13))};
        }
        proto.instances.push(Placement::place(m,tint,id,p.casts_shadow));
        if p.kind=="mesh"{
           let high=meshes.get(&proto.name).ok_or("missing model")?;
           let mut lo=Vec3::splat(f32::MAX);let mut hi=-lo;
           for v in &high.verts{let k=m.transform_point3(Vec3::from_array(v.pos));lo=lo.min(k);hi=hi.max(k)}
           index.proxies.push(BoxProxy::bounds(lo,hi,tint*0.44,id,0.))
        }else{proxies(&mut index.proxies,m,p,id,&Mesh::default())}
        continue
    }
    let page=match p.kind.as_str(){
       "arch"|"ruin"|"wall"=>1,
       "house"|"windmill"|"tower"|"bridge"=>2,
       "tree"|"pine"|"shrub"=>if m.w_axis.z<0.{3}else{4},
       "mesh"=>6,
       _=>5
    };
    let flags=if p.casts_shadow{CAST}else{0}|PARENT;
    let first_vertex=base.mesh.verts.len();
    let mut parent=None;
    for detail in [false,true]{
       let mut mesh=Mesh::default();mesh.tag=id;mesh.set(m);
       let mut d=Dice::new(p.variant.wrapping_mul(13).wrapping_add(59)^id.wrapping_mul(947));
       let rgb=to_rgb(&p.tint);
       match p.kind.as_str(){
          "arch"=>arch(&mut mesh,detail,&mut d),
          "ruin"=>ruin(&mut mesh,detail,&mut d),
          "tower"=>tower(&mut mesh,detail,p.variant,&mut d),
          "wall"=>wall(&mut mesh,detail,&mut d),
          "house"=>house(&mut mesh,detail,p.variant,&mut d),
          "tree"=>tree(&mut mesh,detail,&mut d,p.variant),
          "pine"=>landscape::pine(&mut mesh,Vec3::ZERO,7.,0x426440,&mut d,detail),
          "shrub" if project.assets.contains_key("oak-leaves")=>landscape::thicket(&mut mesh,Vec3::ZERO,1.58,&mut d,detail),
          "shrub"=>bush(&mut mesh,vec3(0.,0.65,0.),Vec3::ONE,0x688531,&mut d,detail),
          "rock"=>rock(&mut mesh,detail,&mut d),
          "tent"=>tent(&mut mesh,detail,rgb,p.variant),
          "bridge"=>bridge(&mut mesh,detail),
          "windmill"=>mill(&mut mesh,detail,&mut d),
          "banner"=>flag(&mut mesh,Vec3::ZERO,3.9,rgb),
          "torch"=>lamp(&mut mesh),
          "fence"=>fence(&mut mesh),
          "cart"=>{mesh.cuboid(Vec3::Y*0.8,vec3(1.5,0.85,2.),OAK);for x in [-0.84,0.84]{for z in [-0.64,0.64]{mesh.frustum(vec3(x,0.5,z),vec3(x+x*0.19,0.5,z),0.47,0.47,DARK,12)}}},
          "mesh"=>{
            let key=p.asset.as_ref().ok_or("Mesh needs an asset")?;
            let src=meshes.get(key).ok_or_else(||format!("Missing cooked mesh {key}"))?;
            for v in &src.verts{
               let [x,y,z,_]=v.normal;let c=v.color;
               let rgb=((c[0]as u32)<<16)|((c[1]as u32)<<8)|c[2]as u32;
               mesh.vert(Vec3::from_array(v.pos),vec3(x as f32,y as f32,z as f32),mat(rgb,IMPORTED).finish(1.-v.finish[0]as f32/255.,v.finish[1]as f32/255.),vec2(v.uv[0]as f32,v.uv[1]as f32)/65535.);
            }
            mesh.indices.clone_from(&src.indices);
          }
          "water"=>continue,
          _=>mesh.cuboid(Vec3::Y*0.5,Vec3::ONE,mat(0xffffff,BASE).finish(p.roughness,p.metallic))
       }
       if p.kind!="tent"&&p.kind!="banner"{
           let tint=linear(rgb).map(f32::sqrt);
           for v in &mut mesh.verts{
              for (k,mul) in tint.to_array().iter().enumerate(){v.color[k]=(v.color[k]as f32*mul)as u8}
              if v.finish[2]==GLOW{v.finish[3]=emitters.get(e.id.as_str()).copied().unwrap_or(0)}
              if p.roughness!=0.72{v.finish[0]=((1.-p.roughness)*255.)as u8}
              if p.metallic!=0.{v.finish[1]=(p.metallic*255.)as u8}
           }
       }
       if detail {
          if let Some(k)=parent{
             let cluster:&mut Cluster=&mut base.clusters[k];
             if mesh.indices.len()<=cluster.coarse[1] as usize{
                cluster.coarse[3]=0;cluster.fine[2]=flags&!PARENT;continue
             }
             let bytes=mesh.verts.len()*VERTEX_BYTES+mesh.indices.len()*4;
             if bytes<=16*1024&&bytes<=resident_budget{
                resident_budget-=bytes;
                base.mesh.verts.truncate(first_vertex);
                base.mesh.indices.truncate(cluster.coarse[0]as usize);
                base.clusters.pop();
                base.add(&mesh,id,0,flags&!PARENT,0);
             }else{
                let bounds=Vec4::from_array(mesh.bounds());
                cluster.sphere[3]=cluster.sphere[3].max(bounds.w+Vec4::from_array(cluster.sphere).truncate().distance(bounds.truncate()));
                if !matches!(p.kind.as_str(),"tree"|"pine"|"shrub"){support.protect(&mut base,&mesh,false)}
                details.entry(page).or_default().add(&mesh,id,page,flags,0);
             }
          }
       }else{
          parent=Some(base.clusters.len());
          if mesh.indices.is_empty(){return Err(format!("{} has no faces",e.id))}
          base.add(&mesh,id,page,flags,match p.kind.as_str(){"tree"=>128,"arch"=>90,"tower"=>95,_=>75});
          proxies(&mut index.proxies,m,p,id,&mesh);
       }
       if base.mesh.verts.len()+details.values().map(|d|d.mesh.verts.len()).sum::<usize>()>scenery_vertices{return Err("geometry exceeds vertex budget".into())}
    }
 }
 if index.proxies.len()>MAX_PROXIES{return Err(format!("a level holds at most {MAX_PROXIES} bounce light boxes, this one has {}",index.proxies.len()))}
 // Rounding slack may improve a masked parent only after every other range fits.
 let ceiling=scenery_vertices.saturating_sub(details.values().map(|page|page.mesh.verts.len()).sum());
 cutouts.finish(&mut base,&mut index.prototype_hierarchy,ceiling,spatial.spare());
 let (mut model_pages,room)=crate::visual::compile_lit(project,meshes,models,&mut index.visuals,&mut base.visuals,placed,shelf,light)?;
 index.traced=crate::trace::cook_with(project,&index.visuals,&mut base,shelf);
 let clustered=index.visuals.hierarchy.iter().flat_map(|g|g.spans()).map(|s|s[0]).collect::<std::collections::BTreeSet<_>>();
 let packing=std::iter::once((None,&mut base.visuals)).chain(model_pages.iter_mut().map(|(id,page)|(Some(id),page))).collect::<Vec<_>>();
 crate::work::each(packing.into_iter(),|(id,page)|if id.is_some_and(|id|clustered.contains(id)){page.pack_page()}else{page.pack()});
 let (mut pages,mut parts)=(vec![],vec![]);
 let names=["foundation","arcade","village","copse-north","copse-south","camp","imports","canopy","outcrops"];
 for (id,g) in [(0,base)].into_iter().chain(details){
    let (page,bytes)=if id>0{g.encode(id,names[id as usize],id)}else{
        let visuals=&index.visuals;
        let shares=foundation::with_rays(&visuals.shares,&index.traced.coarse);
        let (page,bytes,files)=g.encode_foundation(&shares,|slot|visuals.models[slot as usize].source.clone());
        parts=files;(page,bytes)
    };
    index.pages.push(page);pages.push(bytes);
 }
 let model_pages=model_pages.into_iter().map(|(id,visuals)|(id,Geometry{visuals,..Default::default()})).collect::<Vec<_>>();
 for(page,bytes)in crate::work::spread(&model_pages,|(_,g)|g.size(),|(id,g)|{let(page,bytes)=g.encode(*id,"",*id);(page.by_contents(),bytes)}){
    index.pages.push(page);pages.push(bytes);
 }
 crate::work::let_go(model_pages);
 Ok(Package{index,pages,parts,room})
}
fn proxies(out:&mut Vec<BoxProxy>,m:Mat4,p:&Prop,id:u32,mesh:&Mesh){
 let mut put=|x:f32,y:f32,z:f32,w:f32,h:f32,d:f32,c:u32|{
    let mut b=BoxProxy::oriented(m,vec3(x,y,z),vec3(w,h,d),c,id,0.);
    let t=linear(to_rgb(&p.tint));
    for j in 0..3{b.albedo[j]*=t[j]}
    out.push(b)
 };
 match p.kind.as_str(){
   "arch"=>{
      for sign in [-1.,1.]{
         put(4.2*sign,2.2,0.,1.83,6.2,2.35,0xb6a78e);
         put(3.85*sign,5.6,0.,2.48,1.,2.2,0xa7957f);
         put(3.44*sign,6.36,0.,3.27,0.71,2.2,0xb9a588);
      }
      put(0.,7.5,0.,10.,1.41,2.34,0xada081)
   }
   "tree"|"pine"=>{put(0.,1.85,0.,0.45,4.,0.45,0x6e5138);put(0.,4.6,0.,3.54,2.45,3.42,0x669134)}
   "rock"|"shrub"=>put(0.,0.52,0.,2.2,1.26,1.7,0x928977),
   "ruin"=>put(0.,1.32,0.,2.5,3.2,2.4,0xa6a088),
   "wall"=>put(0.,1.34,0.,8.22,3.25,1.4,0x93886d),
   "tent"=>put(0.,1.,0.,3.4,2.1,3.,0xcdbe98),
   "tower"=>{put(0.,4.1,0.,5.3,9.7,5.3,0x968b78);put(0.,10.,0.,4.,2.8,4.,0x604b40)}
   "house"=>{put(0.,1.63,0.,4.74,4.,4.37,0xd3b78b);put(0.,4.3,0.,4.,1.36,4.37,0x965638)}
   "windmill"=>put(0.,3.78,0.,4.8,8.6,4.8,0xb89767),
   "bridge"=>put(0.,0.,0.,9.6,0.47,3.2,0x926448),
   "box"=>put(0.,0.5,0.,1.,1.,1.,0xffffff),
   "mesh"=>{
       let mut lo=Vec3::splat(f32::MAX);let mut hi=-lo;
       for v in &mesh.verts{let pos=Vec3::from_array(v.pos);lo=lo.min(pos);hi=hi.max(pos)}
       out.push(BoxProxy::bounds(lo,hi,linear(to_rgb(&p.tint))*0.56,id,0.))
   }
   _=>{}
 }
}
fn arch(m:&mut Mesh,detail:bool,d:&mut Dice){
 // Voussoirs, a stepped cornice and lichen in the mortar joints.
 let steps=if detail{23}else{13};
 let spring=3.92;
 for s in [-1.,1.] {
    let x=4.2*s;
    m.slab(x,1.54,0.,1.9,4.8,2.54,MASONRY);
    m.slab(x,0.18,0.,2.48,1.1,2.97,STONE);
    m.slab(x,0.78,0.,2.26,0.22,2.83,TRIM);
    m.slab(x,spring,0.,2.45,0.39,2.93,TRIM);
    m.slab(x,3.58,0.,2.21,0.27,2.73,STONE);
    m.slab(x,5.7,0.,1.9,3.6,2.16,MASONRY);
    m.slab(s*3.45,6.75,0.,3.,1.55,2.16,MASONRY);
    m.slab(s*2.65,7.28,0.,4.91,0.48,2.16,MASONRY);
    if detail{
       for row in 0..9{
          let y=0.965+row as f32*0.29;
          m.slab(x,y,0.,d.f(1.917,1.965),0.278,d.f(2.55,2.62),STONE.shade(d.f(0.83,1.06)));
       }
       for z in [-1.,1.]{
          for k in [-1.,1.] {
             let px=x+k*0.7;let pz=1.32*z;
             m.cylinder(vec3(px,2.17,pz),2.64,0.183,STONE,9);
             for y in [1.,3.39]{m.cylinder(vec3(px,y,pz),0.25,0.242,TRIM,8)}
          }
          m.slab(x,2.66,1.336*z,0.92,1.4,0.18,MASONRY);
          m.local(tr(x,2.81,1.45*z)*Mat4::from_rotation_z(0.7854),|m|{
             m.slab(0.,0.,0.,0.62,0.62,0.15,TRIM);m.slab(0.,0.,z*0.1,0.388,0.388,0.123,STONE);
             m.cylinder(Vec3::ZERO,0.22,0.19,BRASS,8)
          });
       }
    }
 }
 let polar=|i:f32,r:f32,z:f32|{let t=i*PI/steps as f32;vec3(r*t.cos(),spring+r*t.sin(),z)};
 for q in 0..steps{
   let a=q as f32;let b=a+1.;let top=q==steps/2;let front=if top{1.66}else{1.4};
   let inner=if top{3.02}else{3.18};let outer=if top{4.16}else{4.01};
   let c=if top{TRIM}else{STONE.shade(if detail{d.f(0.86,1.11)}else{1.})};
   for sign in [-1.,1.]{
      let k=sign*front;
      m.quad_n([polar(a,inner,k),polar(a,outer,k),polar(b,outer,k),polar(b,inner,k)],Vec3::Z*sign,c);
      if detail{
         let o=k+sign*0.077;
         m.quad_n([polar(a+0.021,inner+0.024,o),polar(a+0.021,outer-0.035,o),polar(b-0.021,outer-0.035,o),polar(b-0.021,inner+0.024,o)],Vec3::Z*sign,c.shade(1.08))
      }
   }
   m.quad(polar(a,inner,front),polar(b,inner,front),polar(b,inner,-front),polar(a,inner,-front),c.ao(0.76));
   m.quad(polar(a,outer,-front),polar(b,outer,-front),polar(b,outer,front),polar(a,outer,front),c);
 }
 m.slab(0.,7.89,0.,10.51,0.66,2.66,STONE);
 m.slab(0.,8.29,0.,10.96,0.22,2.94,TRIM);
 for i in -5..=5{
    let x=i as f32;
    let h=if i==4||i==5{1.32}else if i< -2{0.73}else{0.27};
    m.slab(x,8.33+h*0.5,0.,0.98,h,2.41,MASONRY.shade(d.f(0.86,1.09)));
    if detail {
       for z in [-1.,1.]{m.slab(x,7.92,z*1.33,0.62,0.44,0.23,TRIM)}
       let n=if i>2||i== -4{7}else{2};
       for _ in 0..n{
          let px=x+d.f(-0.5,0.5);let y=8.36+h;let z=d.f(-1.16,1.24);
          m.stone(vec3(px,y,z),vec3(0.81,0.22,0.39),MOSS.shade(d.f(0.79,1.21)),d,5)
       }
       if i== -4||i==3||i==5{
         for _ in 0..9{
           let z=if d.unit()<0.22{-1.42}else{1.5};
           let px=x+d.f(-0.64,0.64);let len=d.f(0.4,3.7);
           m.frustum(vec3(px,h+8.28,z),vec3(px-0.24,8.36-len,z),0.08,0.014,MOSS,4);
           for k in 0..10{
               let t=k as f32/10.;
               m.stone(vec3(px-t*0.26,8.38-t*len,z),vec3(0.22,0.26,0.18)*(1.-t*0.64),MOSS.shade(d.f(0.71,1.09)),d,4)
           }
         }
       }
    }
 }
}
fn ruin(m:&mut Mesh,detail:bool,d:&mut Dice){
  for i in 0..6{
     let w=if i==0{2.94}else if i==5{2.41}else{2.2};
     m.slab(0.,-0.28+i as f32*0.67,0.,w,0.671,w,STONE.shade(d.f(0.83,1.03)))
  }
  for a in [-0.6,0.6]{m.cylinder(vec3(a,3.81,0.),0.85,0.54,MASONRY,7)}
  if detail{for _ in 0..12{let p=vec3(d.f(-1.4,1.4),3.56,d.f(-1.1,1.1));m.stone(p,vec3(0.54,0.29,0.47),MOSS,d,5)}}
}
fn wall(m:&mut Mesh,detail:bool,d:&mut Dice){
 m.slab(0.,1.1,0.,8.23,3.7,1.43,MASONRY);
 for i in -4..=4{
    m.slab(i as f32,3.,0.,0.96,0.23,1.6,STONE);
    if i%2==0{m.slab(i as f32,3.32,0.,0.92,0.76,1.36,STONE)}
    if detail{m.stone(vec3(i as f32,3.,0.67),vec3(0.58,0.27,0.36),MOSS,d,5)}
 }
}
fn window(m:&mut Mesh,p:Vec3,w:f32,h:f32,detail:bool,on:bool){
 m.local(Mat4::from_translation(p),|m|{
   m.slab(0.,0.,0.,w+0.1,h+0.15,0.14,DARK);
   m.slab(0.,0.,0.08,w-0.08,h-0.075,0.05,if on{mat(0xffb141,GLOW)}else{mat(0x343029,GLASS)});
   if detail{
      m.slab(0.,0.,0.117,0.068,h,0.061,OAK);
      m.slab(0.,0.02,0.117,w,0.06,0.062,OAK);
      m.slab(0.,-h*0.51,0.11,w+0.28,0.13,0.35,OAK)
   }
 })
}
fn house(m:&mut Mesh,detail:bool,v:u32,d:&mut Dice){
 let plaster=mat([0xe6c595,0xdbccaf,0xe3b679,0xd2bf9d][v as usize%4],27);
 let roof=mat([0xbc5434,0x844431,0xa95033,0x824136,0xb36a38,0x3d5253][v as usize%6],SHINGLE);
 m.slab(0.,0.12,0.,4.97,1.58,4.4,MASONRY);
 m.slab(0.,2.,0.,4.77,2.82,4.21,plaster);
 for k in [-1.,1.]{
   m.triangle(vec3(-2.45*k,3.21,2.11*k),vec3(2.45*k,3.21,2.11*k),vec3(0.,5.76,2.11*k),plaster);
   m.local(rot(if k<0.{PI}else{0.}),|m|{
      for x in [-2.31,0.,2.31] {m.slab(x,1.82,2.13,0.16,3.36,0.174,DARK)}
      for y in [0.85,2.12,3.21]{m.slab(0.,y,2.13,4.81,0.15,0.19,DARK)}
      for x in [-1.37,1.37] {window(m,vec3(x,2.63,2.139),0.78,0.78,detail,v%2==0)}
      if k>0.{m.slab(0.,1.,2.24,1.13,2.04,0.12,OAK);m.slab(0.,0.16,2.47,1.5,0.39,0.67,STONE)}
      window(m,vec3(0.,4.03,2.168),0.64,0.73,detail,true);
      if detail{
        for a in [-1.,1.]{m.beam(vec3(0.,3.21,2.17),vec3(a*1.19,4.28,2.17),0.138,0.174,DARK)}
        for x in [-1.13,0.,1.13]{m.slab(x,4.-x.abs()*0.25,2.18,0.148,1.51,0.16,DARK)}
        for z in [-1.49,0.,1.49] {
           m.local(tr(2.39,2.52,z)*rot(FRAC_PI_2),|m|window(m,Vec3::ZERO,0.79,0.84,true,false))
        }
        for y in [0.86,2.01,3.12]{m.slab(2.387,y,0.,0.157,0.146,4.23,DARK)}
        for z in [-0.76,0.76]{m.slab(2.39,2.04,z,0.165,2.46,0.14,DARK)}
      }
   });
   let a=vec3(0.,5.9,0.);let b=vec3(k*2.92,3.06,0.);
   let u=(b-a).normalize();let normal=vec3(k*0.7,0.721,0.).normalize();let depth=Vec3::Z*2.62;
   m.quad_n([b+depth,b-depth,a-depth,a+depth],normal,roof);
   for z in [-2.6,2.6]{m.beam(a+Vec3::Z*z,b+Vec3::Z*z,0.191,0.18,DARK)}
   m.slab(k*2.89,2.984,0.,0.19,0.24,5.32,DARK);
   if detail{
      for j in 0..9{
         let mid=a+u*(0.3+j as f32*0.44)+normal*0.054;
         for i in 0..11{
            let p=mid+Vec3::Z*(-2.41+i as f32*0.48+d.f(-0.02,0.02));
            let w=Vec3::Z*0.241;
            let right=p+u*d.f(0.21,0.27)+normal*0.027;
            let left=p-u*0.25-normal*0.031;
            m.quad_n([right+w,right-w,left-w,left+w],normal,roof.shade(d.f(0.89,1.13)));
         }
      }
   }
 }
 m.frustum(vec3(0.,5.89,-2.74),vec3(0.,5.89,2.74),0.161,0.161,roof.shade(0.8),7);
 m.slab(1.33,5.04,-1.34,0.6,2.1,0.72,MASONRY);m.slab(1.33,6.14,-1.34,0.83,0.27,0.86,STONE);
 if detail{
    m.local(tr(-1.57,0.,3.65)*rot(0.08),fence);
    for i in 0..3{let p=vec3(d.f(-2.3,-1.1),0.35,2.82+i as f32*0.42);m.cylinder(p,0.95,0.342,OAK,9);for j in [-0.26,0.26]{m.cylinder(p+Vec3::Y*j,0.08,0.35,IRON,9)}}
    lamp_offset(m,vec3(1.15,2.05,2.71),0.62);
 }
}
fn mill(m:&mut Mesh,detail:bool,d:&mut Dice){
 m.frustum(Vec3::NEG_Y*0.73,Vec3::Y*7.92,2.74,1.79,mat(0xe0c699,ROCK),14);
 for y in [1.03,3.41,5.37,7.62] {m.cylinder(Vec3::Y*y,0.23,2.88-y*0.106,DARK,14)}
 m.frustum(Vec3::Y*7.91,Vec3::Y*11.23,2.42,0.16,mat(0xa3482d,SHINGLE),14);
 m.slab(0.,1.13,2.46,1.35,2.4,0.46,OAK);
 for i in 0..7 {
    m.local(rot(i as f32*TAU/7.),|m|window(m,vec3(0.,4.42,2.17),0.69,0.95,detail,i%3==0));
 }
 m.frustum(vec3(0.,6.9,1.41),vec3(0.,6.9,3.021),0.54,0.42,OAK,12);
 for k in 0..4 {
    m.local(tr(0.,6.9,2.86)*Mat4::from_rotation_z(k as f32*FRAC_PI_2+0.62),|m|{
       m.slab(0.0,3.,0.,0.22,6.16,0.18,DARK);
       m.slab(0.65,3.72,0.,1.2,4.23,0.056,CLOTH);
       m.slab(1.28,3.74,0.,0.11,4.5,0.13,OAK);
       for n in 0..if detail{10}else{3}{
          m.slab(0.66,1.62+4.14*n as f32/if detail{9.}else{2.},0.042,1.58,0.094,0.093,OAK)
       }
    });
 }
 if detail{
   for a in 0..12 {
     m.local(rot(a as f32*TAU/12.),|m|{
       m.slab(0.,3.34,2.84,1.66,0.16,1.08,OAK);
       m.slab(0.,3.68,3.31,0.101,0.81,0.11,DARK);m.slab(0.,4.067,3.32,1.81,0.088,0.103,OAK)
     });
   }
   bush(m,vec3(-2.,0.44,1.78),vec3(1.67,0.86,1.4),0x647d36,d,true)
 }
}
fn tower(m:&mut Mesh,detail:bool,v:u32,d:&mut Dice){
 m.local(Mat4::from_scale(Vec3::splat(if v==2{1.53}else{1.})),|m|{
   m.frustum(Vec3::NEG_Y*1.22,Vec3::Y*9.,3.17,2.64,MASONRY,14);
   for (y,r) in [(1.03,3.24),(5.,3.02),(8.7,2.96),(9.56,3.36)] {
     m.cylinder(vec3(0.,y,0.),0.37,r,STONE,14);
   }
   m.cylinder(vec3(0.,9.52,0.),1.03,3.19,STONE,14);
   for k in 0..14{
     m.local(rot(k as f32*TAU/14.),|m|{
        m.slab(0.,10.36,2.93,0.93,1.04,0.54,MASONRY.shade(d.f(0.88,1.14)));
        if k%2==0{
           window(m,vec3(0.,7.,2.66),0.46,1.32,detail,k%4==0);
           if detail{
             m.slab(0.,8.042,2.79,0.73,0.25,0.4,TRIM);
             m.slab(0.,6.25,2.74,0.67,0.19,0.49,STONE)
           }
        }
        if detail{
          m.beam(vec3(0.,8.4,2.59),vec3(0.,9.27,3.12),0.5,0.49,STONE)
        }
     })
   }
   let roof=mat(if v==1{0x49525a}else{0x963e28},SHINGLE);
   m.cylinder(vec3(0.,10.5,0.),2.8,2.11,STONE,14);
   m.frustum(Vec3::Y*11.72,Vec3::Y*17.53,2.74,0.07,roof,14);
   if detail{for i in 0..8 {let a=i as f32*0.65;m.frustum(Vec3::Y*(11.7+a),Vec3::Y*(12.05+a),2.84-a*0.46,2.62-a*0.46,roof.shade(0.85),14)}}
   flag(m,vec3(0.,16.9,0.),4.,if v==1{0x477a7a}else{0xad3331})
 });
}
fn bridge(m:&mut Mesh,detail:bool){
   for j in -10i32..=10{
      let t=j as f32*0.5;let y=0.4-0.016*t*t;
      m.slab(t,y,0.,0.49,0.25,3.14,OAK);
      if j%5==0{for k in [-1.,1.]{m.slab(t,y-0.07,k*1.49,0.23,2.28,0.23,DARK)}}
   }
   for k in [-1.,1.]{
     for j in -2..2{
        let a=j as f32*2.5;let b=a+2.5;
        m.beam(vec3(a,1.26-0.016*a*a,k*1.51),vec3(b,1.26-0.016*b*b,k*1.51),0.16,0.14,OAK);
        m.beam(vec3(a,0.14-0.016*a*a,k*1.51),vec3(b,0.14-0.016*b*b,k*1.51),0.24,0.25,DARK);
        if detail{m.beam(vec3(a,0.18-0.016*a*a,k*1.51),vec3(b,1.22-0.016*b*b,k*1.51),0.094,0.093,OAK)}
     }
   }
}
fn fence(m:&mut Mesh){
 for i in [-2.,0.,2.]{m.slab(i,0.44,0.,0.19,1.61,0.19,DARK)}
 for y in [0.42,0.92]{m.slab(0.,y,0.,4.53,0.15,0.16,OAK)}
}
fn lamp_offset(m:&mut Mesh,p:Vec3,s:f32){m.local(Mat4::from_translation(p)*Mat4::from_scale(Vec3::splat(s)),|m|{
   m.slab(0.,0.,0.,0.41,0.72,0.39,AMBER);
   for y in [-0.36,0.36]{m.slab(0.,y,0.,0.49,0.087,0.49,IRON)}
   for a in [-0.214,0.214]{for b in [-0.214,0.214]{m.slab(a,0.,b,0.037,0.73,0.036,IRON)}}
   m.frustum(vec3(0.,0.4,0.),vec3(0.,0.62,0.),0.41,0.083,BRASS,4)
})}
fn lamp(m:&mut Mesh){
 m.slab(0.,1.54,0.,0.14,3.35,0.14,OAK);m.slab(0.31,3.14,0.,1.06,0.162,0.16,DARK);
 lamp_offset(m,vec3(0.67,2.61,0.),0.79)
}
fn flag(m:&mut Mesh,p:Vec3,h:f32,c:u32){
 m.cylinder(p+Vec3::Y*h*0.5,h,0.056,OAK,7);
 m.oval(p+Vec3::Y*h,Vec3::splat(0.111),BRASS,7,4);
 for k in 0..9{
    let a=k as f32/9.;let b=(k+1)as f32/9.;
    let pt=|t:f32,y:f32|p+vec3(1.7*t,h-0.28-y+0.16*t,0.155*(t*7.).sin());
    let i=m.verts.len()as u32;
    for (f,y) in [(a,1.),(b,1.),(b,0.),(a,0.)]{m.vert(pt(f,y),Vec3::Z,mat(c,STANDARD),vec2(f,y));}
    m.face(i,i+1,i+2,i+3)
 }
}
fn tent(m:&mut Mesh,detail:bool,c:u32,v:u32){
 let trim=mat(c,FABRIC);
 let col=mat(0xe4d1a3,FABRIC);
 let n=if detail{16}else{8};
 let point=|i:u32,y:f32,r:f32|{let t=(i as f32+0.5)*TAU/n as f32;vec3(t.sin()*r,y,t.cos()*r)};
 let h=if v%2==0{3.3}else{2.96};
 for i in 0..n{
    let c=if i%2==0{trim}else{CLOTH};
    m.triangle(point(i,1.89,2.18),point(i+1,1.89,2.18),Vec3::Y*h,c);
    m.quad(point(i,-0.46,2.),point(i+1,-0.46,2.),point(i+1,1.94,1.86),point(i,1.94,1.86),col);
    let a=point(i,1.93,2.2);let b=point(i+1,1.93,2.2);
    m.triangle(a,(a+b)*0.5-Vec3::Y*0.35,b,c);
    if detail&&i%2==0{
       m.frustum(a,point(i,0.0,2.54),0.018,0.02,DARK,4);
       m.cylinder(point(i,0.14,2.54),0.52,0.05,OAK,5)
    }
 }
 m.slab(0.,0.83,-1.98,0.98,1.83,0.16,DARK);
 m.slab(0.,1.66,-2.08,1.31,0.23,0.31,trim);
 if detail||v%2==0{flag(m,Vec3::Y*(h-0.3),1.76,c)}
}
fn bush(m:&mut Mesh,p:Vec3,r:Vec3,color:u32,d:&mut Dice,detail:bool){
 let leaf=mat(color,LEAF);
 m.stone(p,r,leaf,d,if detail{9}else{6});
 if detail{
   for _ in 0..42{
      let u=d.f(-0.82,1.);
      let (a,b)=d.f(0.,TAU).sin_cos();
      let t=(1.-u*u).sqrt();
      let dir=vec3(a*t,u,b*t);
      let q=p+r*dir*d.f(0.92,1.14);
      let w=vec3(b,d.f(-0.33,0.24),-a)*r.x*d.f(0.09,0.22);
      let top=q+(dir+Vec3::Y*d.f(0.,0.8))*r.y*0.26;
      let n=(dir+Vec3::Y*0.58).normalize();
      let c=leaf.shade(d.f(0.87,1.24)*(1.+0.14*u));
      let start=m.vert(q-w,n,c,Vec2::ZERO);
      m.vert(q+w,n,c,Vec2::X);m.vert(top,n,c,Vec2::Y);
      m.indices.extend_from_slice(&[start,start+1,start+2])
   }
 }
}
fn tree(m:&mut Mesh,detail:bool,d:&mut Dice,v:u32){
 let color=[0x7f9c33,0x9a9e2a,0x839d36,0x9aa02e,0x79963b,0xa68327,0x6a9336,0x7b922e,0xb26728,0x758d37][v as usize%10];
 let f=d.f(0.81,1.19);
 let wood=mat(0x5c462f,WOOD);
 let variant=v%4;
 m.local(Mat4::from_scale(Vec3::splat(f)),|m|{
    let lower=vec3(-0.13,1.95,0.23);
    let center=vec3(0.11,3.95,-0.14);
    m.frustum(Vec3::NEG_Y*0.58,lower,0.556,0.344,wood,8);
    m.frustum(lower,center,0.36,0.21,wood,8);
    if detail{
       for j in 0..7{
          let (x,z)=(j as f32*TAU/7.).sin_cos();
          m.frustum(vec3(x*1.2,-0.21,z*1.2),Vec3::Y*1.14,0.125,0.239,wood,5)
       }
    }
    let mut crowns=vec![];
    for j in 0..8{
       let a=j as f32*2.41;let (x,z)=a.sin_cos();
       let width=d.f(1.21,2.31)*(if variant==2{0.71}else{1.});
       let tip=vec3(x*width,d.f(3.42,4.81)+j as f32*0.24,z*width);
       let mid=lower.lerp(tip,0.58)+vec3(0.14,-0.28,0.086);
       m.frustum(lower+Vec3::Y*(j as f32*0.086),mid,0.23,0.138,wood,6);
       m.frustum(mid,tip,0.145,0.083,wood,5);
       let radius=d.f(1.19,1.67);
       crowns.push((tip,vec3(radius,radius*d.f(0.74,1.2),radius*d.f(0.84,1.2)),shade(color,d.f(0.89,1.13))));
    }
    crowns.push((vec3(0.16,6.35,0.42),vec3(2.,1.64,1.96),shade(color,1.09)));
    for (p,r,c) in crowns{
       bush(m,p,r,c,d,detail);
       if detail{for _ in 0..4{
           let off=vec3(d.f(-1.,1.),d.f(-0.4,0.98),d.f(-1.,1.)).normalize_or_zero()*r*0.8;
           m.stone(p+off,r*d.f(0.32,0.63),mat(shade(c,d.f(0.83,1.17)),LEAF),d,6)
       }}
    }
    if detail{bush(m,vec3(-0.6,0.22,0.54),vec3(0.83,0.61,0.61),0x718432,d,true)}
 });
}
fn rock(m:&mut Mesh,detail:bool,d:&mut Dice){
 m.stone(vec3(0.,0.36,0.),vec3(1.42,1.21,1.35),mat(0x8b8a79,ROCK),d,7);
 if detail{
    for _ in 0..6{
      let p=vec3(d.f(-1.26,1.26),0.21,d.f(-1.4,1.26));
      m.stone(p,vec3(0.74,0.63,0.68)*d.f(0.34,1.2),MASONRY.shade(d.f(0.77,1.1)),d,6)
    }
    bush(m,vec3(0.6,0.79,0.),vec3(1.,0.67,0.77),0x7b853e,d,true)
 }
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn two_emitters_share_one_resident_clip(){
    let mut project=world::fixtures::example();
    project.assets.clear();
    let data=vec![7u8,8,9];
    project.assets.insert("clip".into(),serde_json::from_value(serde_json::json!({
        "digest":world::digest(&data),"format":"volume","source":"fixture","license":"original","bytes":data.len()
    })).unwrap());
    project.scene.entities=(0..2).map(|i|world::Entity{
        id:format!("emitter{i}"),name:"gas".into(),parent:None,tags:vec![],
        components:world::Components{gas:Some(serde_json::from_value(serde_json::json!({"asset":"clip"})).unwrap()),..Default::default()}
    }).collect();
    let calls=std::cell::Cell::new(0);
    let load=|_:&world::Asset|{calls.set(calls.get()+1);Ok(data.clone())};
    let made=cook_with_surfaces(&project,&BTreeMap::new(),BTreeMap::new(),Some(&load),usize::MAX,&crate::work::Bare).unwrap();
    assert_eq!(calls.get(),1);
    let read=Geometry::decode(&made.index.pages[0],&made.foundation()).unwrap();
    assert_eq!(read.gas,BTreeMap::from([("clip".to_owned(),data)]));
 }
 #[test]fn small_replacements_keep_their_whole_silhouette_with_a_bounded_resident_budget(){
    let mut project=world::fixtures::example();
    project.assets.clear();
    project.assets.insert("oak-leaves".into(),serde_json::from_value(serde_json::json!({
        "digest":"","format":"image","source":"fixture","license":"original"
    })).unwrap());
    project.scene.entities=(0..40).map(|i|world::Entity{
        id:format!("bush{i}"),name:"bush".into(),parent:None,tags:vec![],
        components:world::Components{prop:Some(Prop{kind:"shrub".into(),..Default::default()}),..Default::default()}
    }).collect();
    let pack=cook(&project,&BTreeMap::new()).unwrap();
    let g=Geometry::decode(&pack.index.pages[0],&pack.pages[0]).unwrap();
    let capacity=256*1024/(64*(VERTEX_BYTES*4+6*4));
    assert_eq!(g.clusters.len(),40);
    for(i,c)in g.clusters.iter().enumerate(){
        assert_eq!(c.coarse[2],2000+i as u32);
        assert_eq!(c.coarse[3]==0,i<capacity);
        assert_eq!(c.fine[2]&PARENT==0,i<capacity);
        assert_eq!(c.coarse[1],if i<capacity{64*6}else{16*6});
    }
    let hi=Geometry::decode(&pack.index.pages[1],&pack.pages[1]).unwrap();
    assert_eq!(hi.clusters.len(),40-capacity);
 }
 #[test]fn a_level_may_light_a_whole_city(){
    let lamp=|i:usize,emissive:Option<&str>|world::Entity{
        id:format!("lamp_{i}"),name:"lamp".into(),parent:None,tags:vec![],
        components:world::Components{
            transform:world::Transform::at((i%40) as f32*20.,6.,(i/40) as f32*20.),
            light:Some(world::Light{color:"#ffb878".into(),lumens:9000.,radius:27.,spot:None,shadow:None,scattering:None,source:None,profile:None,emissive:emissive.map(Into::into),flicker:None}),
            ..Default::default()
        },
    };
    const CITY:usize=5000;
    let mut p=world::fixtures::example();
    p.scene.entities.retain(|e|e.components.light.is_none());
    p.scene.entities.extend((0..CITY).map(|i|lamp(i,None)));
    assert_eq!(cook(&p,&BTreeMap::new()).unwrap().index.lights.len(),CITY);
    // Emissive-linked lights are partitioned first into indices 0..255 regardless
    // of their declaration index among 5,000+ lights.
    let first=p.scene.entities.len()-CITY;
    for i in [254,255,256,CITY-1]{
        p.scene.entities[first+i]=lamp(i,Some("glow"));
        let made=cook(&p,&BTreeMap::new()).expect("late emissive light must partition into 0..255");
        assert_eq!(made.index.lights.len(),CITY);
        let expected_x=(i%40) as f32*20.;
        let expected_z=(i/40) as f32*20.;
        assert!((made.index.lights[0].pos_radius[0]-expected_x).abs()<1e-4,"lamp {i} must be partitioned to index 0");
        assert!((made.index.lights[0].pos_radius[2]-expected_z).abs()<1e-4,"lamp {i} must be partitioned to index 0");
        p.scene.entities[first+i]=lamp(i,None);
    }
    // Up to 255 emissive-linked lights anywhere in the scene all succeed; a 256th fails cleanly.
    for k in 0..255usize{
        let idx=CITY-1-k;
        p.scene.entities[first+idx]=lamp(idx,Some(&format!("torch_{k}")));
    }
    assert_eq!(cook(&p,&BTreeMap::new()).unwrap().index.lights.len(),CITY);
    p.scene.entities[first]=lamp(0,Some("torch_overflow"));
    let err=cook(&p,&BTreeMap::new()).err().expect("256th emissive light must fail");
    assert!(err.contains("255 emissive-linked"),"{err}");
    assert!(MAX_PROXIES>=262_144);
 }
 #[test]fn pages(){
    let mut p=world::fixtures::example();
    for i in 0..12u32 {
        let x=(i as f32 - 5.5) * 4.0;
        for (tag,kind,z) in [("wall","wall",-12.0),("house","house",12.0),("tree","tree",-20.0),("pine","pine",20.0),("rock","rock",0.0)] {
            p.scene.entities.push(world::Entity{
                id:format!("{tag}_{i}"),name:tag.into(),parent:None,tags:vec![],
                components:world::Components{
                    transform:world::Transform::at(x,0.,z),
                    prop:Some(Prop{kind:kind.into(),variant:i,..Default::default()}),
                    ..Default::default()
                },
            });
        }
    }
    let pack=cook(&p,&BTreeMap::new()).unwrap();
    assert!(pack.pages.len()>3);let mut ids=BTreeMap::new();
    for (page,data) in pack.index.pages.iter().zip(&pack.pages){
      let g=Geometry::decode(page,data).unwrap();
      println!("{}: {} vertices, {} triangles, {} chunks, {} bytes",page.name,page.vertex_count,page.index_count/3,g.clusters.len(),page.bytes);
      for c in g.clusters{
          if page.id==0{ids.insert(c.coarse[2],c.coarse[3]);}else{assert_eq!(ids[&c.coarse[2]],page.id);}
      }
    }
    assert!(pack.index.proxies.len()>=50);
 }
}
