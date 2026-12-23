use art::{*,scene::{BoxProxy,Radiance,Manifest}};
use wgpu::{self as w,Buffer,BufferUsages as B};
use super::gpu::*;
use bytemuck::{Pod,Zeroable};
use serde_json::{json,Value};
mod tiles;
pub(crate) mod clusters;
mod rigid;
mod partition;

#[derive(Clone,Copy,Default,Pod,Zeroable)]
#[repr(C)]
pub struct AirCell {
    pub center:Vec4, pub radius:Vec4, pub albedo:Vec4,
    pub style:[u32;4],
}
#[derive(Clone,Copy,Default,Pod,Zeroable)]
#[repr(C)]
pub struct ReflectionBox {
    pub center_fade:Vec4, pub extent_gain:Vec4, pub capture:Vec4,
}
#[derive(Clone,Copy,Pod,Zeroable)]
#[repr(C)]
pub struct Frame {
    pub clip:Mat4,pub previous:Mat4,pub inv_clip:Mat4,
    pub sun_near:Mat4,pub sun_far:Mat4,
    pub eye:Vec4,pub view:Vec4,pub sun:Vec4,pub weather:Vec4,pub grade:Vec4,
    pub screen:Vec4,pub lens:Vec4,
    pub grid0:Vec4,pub grid1:Vec4,pub old_grid1:Vec4,
    pub dims0:[u32;4],pub dims1:[u32;4],pub grid_params:Vec4,
    pub counts:[u32;4],pub settings:[u32;4],pub trace:[u32;4],pub aux:Vec4,pub mask:[u32;4],pub land:Vec4,pub trail:Vec4,pub lake:Vec4,pub sky:Vec4,pub zenith:Vec4,
    pub storm:Vec4,pub air_counts:[u32;4],pub air:[AirCell;world::climate::MAX_VOLUMES],pub material_ids:[[u32;4];world::graphics::MAX_MATERIALS],
    pub ground_layers:[[u32;4];2],pub ground_rates:[[f32;4];2],pub ground_albedo:[Vec4;5],pub sky_diffuse:[Vec4;9],
    pub reflection_counts:[u32;4],pub reflections:[ReflectionBox;world::reflections::MAX_PROBES],
    pub shadow_slots:[[[u32;4];32];clusters::MAX_LAMPS/128],pub shadow_clip:[Mat4;crate::shadows::LEGACY],pub shadow_pitch:Vec4,
    pub display:[Vec4;5],pub optics:Vec4,
    pub solar:Vec4,pub lunar:Vec4,pub direct:Vec4,pub aerial:Vec4,
    pub domain:Vec4,pub exposure_ctrl:Vec4,pub prev_eye:Vec4,pub motion_ctrl:Vec4,
    pub shading:[u32;4],pub occlusion:Vec4,pub occlusion_range:Vec4,
    pub cluster:[u32;4],pub cluster_grid:[[f32;4];clusters::LEVELS],
    pub cascade:[u32;4],pub sun_wide:[Mat4;crate::cascades::LAYERS],pub cascade_pitch:Vec4,pub cascade_depth:Vec4,pub soft:Vec4,pub cascade_mid:Vec4,pub refraction:Vec4,
    pub decal:[u32;4],pub decal_grid:[[f32;4];clusters::LEVELS],
    /// Traced geometry: first row, instance tree rows, uses, visits per
    /// probe ray. Reflection reach, roughness fade and visits. See trace.wgsl.
    pub mesh:[u32;4],pub mesh_reach:Vec4,
    /// Planet-scale volumetric cloud parameters and sun-aligned shadow projection.
    pub cloud_shell:Vec4,pub cloud_shape:Vec4,pub cloud_detail:Vec4,pub cloud_light:Vec4,
    pub cloud_motion:Vec4,pub cloud_ctrl:[u32;4],pub cloud_shadow_u:Vec4,pub cloud_shadow_v:Vec4,
    /// Reverse-Z camera clip planes (near, far, 1/near, 1/far) and center ray (dir.xyz, directed).
    pub clip_planes:Vec4,pub camera_dir:Vec4,
    /// Per-tick runtime parameter overrides for authored `game.gpu.materials` and `passes`.
    pub material_params:[Vec4;world::graphics::MAX_MATERIALS],pub pass_params:[Vec4;world::graphics::MAX_SCREEN_PASSES],
    /// Render-to-texture pass state: x = 0 display / (r+1) during RTT pass r,
    /// y = populated layer mask, z/w = optional hidden entity tags.
    pub rtt:[u32;4],
    /// 3D froxel light cluster vertical origins per level (xyz) and height slice count (w).
    pub cluster_y:Vec4,
    /// Foliage bend volumes: rows in use now and last frame, then how much
    /// each of them moved, four bits a row. See bends.rs.
    pub bend:[u32;4],
    pub bends:[crate::bends::Row;crate::bends::ROWS],
}
impl Default for Frame{
    fn default()->Self{Self::zeroed()}
}
impl Frame{
    pub fn atmosphere(&mut self,env:&world::Environment,weather:&world::climate::Weather,field:Option<world::climate::field::Field<'_>>){
        self.storm=vec4(weather.snow,weather.lightning,
             weather.wetness.unwrap_or(self.weather.z),weather.snow_cover.unwrap_or(weather.snow));
        if let Some(s)=&env.atmosphere{
            for (target,v) in self.air.iter_mut().zip(&s.volumes){
                target.center=v.origin(self.eye.w).extend(v.scale);
                let scale=field.map_or(1.,|g|g.sample(target.center.truncate(),weather).density);
                target.radius=Vec3::from_array(v.radii).extend(v.density*scale);
                target.albedo=Vec3::from_array(v.albedo).extend(v.erosion);
                target.style=[v.seed,(v.kind==world::climate::Medium::Mist) as u32,0,0];
                self.air_counts[0]+=1;
            }
        }
    }
}
/// Four 16-byte vectors (64 B = one cache line) on the GPU. See Probe in light.wgsl.
/// Position stays FP32; SH irradiance and visibility moments pack to FP16.
/// Inspection and film verification keep their original nine-vector FP32 layout.
const PROBE_SIZE:usize=4*16;
#[inline]
fn f16_to_f32(bits:u16)->f32{
    let sign=(u32::from(bits)&0x8000)<<16;
    let exp=(bits>>10)&0x1F;
    let mant=u32::from(bits&0x03FF);
    let out=if exp==0{
        if mant==0{sign}else{
            let shift=mant.leading_zeros()-21;
            let e=127-14-shift;
            let m=(mant<<(shift+1))&0x03FF;
            sign|(e<<23)|(m<<13)
        }
    }else if exp==31{
        sign|0x7F80_0000|(mant<<13)
    }else{
        sign|((u32::from(exp)+112)<<23)|(mant<<13)
    };
    f32::from_bits(out)
}
pub(crate) fn unpack_probes(bytes:&[u8])->Vec<f32>{
    let mut out=Vec::with_capacity(bytes.len()/PROBE_SIZE*36);
    for record in bytes.chunks_exact(PROBE_SIZE){
        let u32_at=|i:usize|u32::from_le_bytes(record[i*4..i*4+4].try_into().unwrap());
        let f16_pair=|i:usize|{
            let w=u32_at(i);
            [f16_to_f32(w as u16),f16_to_f32((w>>16)as u16)]
        };
        let px=f32::from_bits(u32_at(0));
        let py=f32::from_bits(u32_at(1));
        let pz=f32::from_bits(u32_at(2));
        let meta=u32_at(3);
        let valid=(meta&1)as f32;
        let rays=((meta>>1)&0x7FFF)as f32;
        let age=((meta>>16)&0xFFFF)as f32;
        let [r0,r1]=f16_pair(4);let [r2,zr]=f16_pair(5);
        let [x0,x1]=f16_pair(6);let [x2,zg]=f16_pair(7);
        let [y0,y1]=f16_pair(8);let [y2,zb]=f16_pair(9);
        let [p0,p1]=f16_pair(10);let [p2,m0]=f16_pair(11);
        let [m1,m2]=f16_pair(12);let [p20,p21]=f16_pair(13);
        let [p22,m20]=f16_pair(14);let [m21,m22]=f16_pair(15);
        out.extend_from_slice(&[
            r0,r1,r2,1.,
            x0,x1,x2,0.,
            y0,y1,y2,0.,
            zr,zg,zb,0.,
            px,py,pz,valid,
            p0,p1,p2,age,
            m0,m1,m2,rays,
            p20,p21,p22,0.,
            m20,m21,m22,0.,
        ]);
    }
    out
}
/// Static proxies whose entity the traced rows replace keep a negative
/// emission, which traced probe rays skip. Lamp visibility reads them all.
fn cover(proxies:&[BoxProxy],covered:&std::collections::BTreeSet<u32>)->Vec<BoxProxy>{
    proxies.iter().map(|p|{
        let mut p=*p;
        if p.min[3]>=0.&&covered.contains(&(p.min[3]as u32)){p.max[3]=-1.-p.max[3];}
        p
    }).collect()
}
fn mid(a:&BoxProxy)->Vec3{(Vec4::from_array(a.min)+Vec4::from_array(a.max)).truncate()*0.5}
/// Depth-first stackless traversal. A miss jumps to the next sibling, or exits the root.
/// A leaf stores the material regardless of which visual page is resident.
/// When a subtree contains only covered proxies (replaced by traced triangles),
/// its interior root carries `albedo[3] = -1.` so traced rays skip the whole subtree
/// in one step while box-only rays and probe relocation still descend normally.
fn flatten(out:&mut Vec<BoxProxy>,primitives:&mut[BoxProxy],plane_count:usize){
    flatten_impl::<true>(out,primitives,plane_count);
}
fn flatten_impl<const SURFACE:bool>(out:&mut Vec<BoxProxy>,primitives:&mut[BoxProxy],plane_count:usize){
    if primitives.is_empty(){return}
    // Partition uncovered leaves left and covered leaves right at the tree root
    // so traced rays skip every covered proxy with a single branch.
    let mut uncovered=0usize;
    for i in 0..primitives.len(){
        if primitives[i].max[3]>=0.{
            primitives.swap(i,uncovered);
            uncovered+=1;
        }
    }
    if uncovered>0&&uncovered<primitives.len(){
        let start=out.len();
        let mut lo=Vec3::splat(f32::MAX);let mut hi=-lo;
        for b in primitives.iter(){
            lo=lo.min(Vec4::from_array(b.min).truncate());hi=hi.max(Vec4::from_array(b.max).truncate());
        }
        out.push(BoxProxy::bounds(lo,hi,Vec3::ZERO,0,0.));
        let (left,right)=primitives.split_at_mut(uncovered);
        flatten_rec::<SURFACE>(out,left,plane_count,1);
        flatten_rec::<SURFACE>(out,right,plane_count,1);
        out[start].min[3]=out.len()as f32;
        return;
    }
    flatten_rec::<SURFACE>(out,primitives,plane_count,0);
}
fn flatten_rec<const SURFACE:bool>(out:&mut Vec<BoxProxy>,primitives:&mut[BoxProxy],plane_count:usize,depth:u32)->bool{
    if primitives.is_empty(){return true}
    let start=out.len();
    if primitives.len()==1{
        let mut node=primitives[0];
        // Interior nodes have hi.w=0. Leaf hi.w is the mean opacity.
        // Keep the GPU hierarchy at 48 bytes per node.
        let coverage=if node.albedo[3]<0.{(-node.albedo[3]).clamp(1e-5,1.)}else{1.};
        // Dynamic leaves with a narrow phase carry a private row number
        // in place of a positive source tag. Emission remains independent.
        let covered=node.max[3]<0.;
        node.albedo[3]=node.max[3];
        let tag = -node.min[3];
        node.max[3]=if tag>=2. && tag<=plane_count as f32+1. && tag.fract()==0. {tag}else{coverage};
        node.min[3]=(start+1)as f32;
        out.push(node);return covered
    }
    let mut lo=Vec3::splat(f32::MAX);let mut hi=-lo;
    for b in primitives.iter(){
        lo=lo.min(Vec4::from_array(b.min).truncate());hi=hi.max(Vec4::from_array(b.max).truncate())
    }
    let span=hi-lo;
    let axis=if span.x>span.y&&span.x>span.z{0}else if span.y>span.z{1}else{2};
    let k=if SURFACE&&depth<40{partition::split(primitives,lo,hi)}else{None}.unwrap_or_else(||{
        let k=primitives.len()/2;
        primitives.select_nth_unstable_by(k,|a,b|mid(a)[axis].total_cmp(&mid(b)[axis]));
        k
    });
    out.push(BoxProxy::bounds(lo,hi,Vec3::ZERO,0,0.));
    let (left,right)=primitives.split_at_mut(k);
    let a=flatten_rec::<SURFACE>(out,left,plane_count,depth+1);
    let b=flatten_rec::<SURFACE>(out,right,plane_count,depth+1);
    out[start].min[3]=out.len()as f32;
    if a&&b{out[start].albedo[3]=-1.;}
    a&&b
}
pub fn shadow_matrix(center:Vec3,sun:Vec3,width:f32,res:u32)->Mat4{
    crate::cascades::matrix(center,sun,width,res,118.)
}
/// Restrict immediate refresh to the old and new source volumes plus a
/// bounce margin. The rest of the grid continues its staggered refresh.
fn dirty_lamps(pending:&mut [u32],frame:&Frame,old:&[Radiance],now:&[Radiance]){
    for i in 0..old.len().max(now.len()){
        if old.get(i)==now.get(i){continue}
        for lamp in [old.get(i),now.get(i)].into_iter().flatten(){
            if lamp.color_watts[3]==0.{continue}
            let src=Vec4::from_array(lamp.pos_radius);
            for (k,(grid,[w,h,z,_],offset)) in [(frame.grid0,frame.dims0,0),(frame.grid1,frame.dims1,frame.dims0[3])].into_iter().enumerate(){
                let spacing=vec3(grid.w,frame.grid_params[k],grid.w);
                let r=src.w+if k==0{9.}else{6.};
                let delta=src.truncate()-grid.truncate();
                let lo=((delta-r)/spacing).ceil().as_ivec3().max(glam::IVec3::ZERO);
                let hi=((delta+r)/spacing).floor().as_ivec3().min(glam::ivec3(w as i32,h as i32,z as i32)-1);
                for y in lo.y..=hi.y{for j in lo.z..=hi.z{for x in lo.x..=hi.x{
                    let pos=vec3(x as f32,y as f32,j as f32)*spacing;
                    if pos.distance_squared(delta)<=r*r{
                        let idx=offset+x as u32+w*(j as u32+z*y as u32);
                        pending[idx as usize]|=1;
                    }
                }}}
            }
        }
    }
}
/// Traced geometry after the box rows of the occluder buffer.
#[derive(Default)]
pub struct Traced{
 pub capacity:usize,pub rows:usize,pub tree:u32,pub summary:crate::traced::Mesh,
 pub albedo_cache:crate::traced::SurfaceAlbedoCache,
 pub tlas_refits:u64,
 /// Whether the last update traced it, and why it cannot.
 pub active:bool,pub reason:Option<String>,dirty:bool,
}
/// First row of the traced geometry in the occluder buffer.
pub const TRACE_BASE:u32=rigid::ROWS as u32;
/// Maximum traced triangle/instance rows admitted into the occluder buffer.
pub const TRACED_ROW_BUDGET:usize=crate::traced::VISUAL_ROWS+crate::traced::SCENERY_ROWS;
/// Uses of the traced geometry in `Frame::mesh`.
pub const TRACE_PROBES:u32=1;
pub const TRACE_REFLECTIONS:u32=2;
pub const TRACE_LAMPS:u32=4;
/// Bit 1 of `Frame::shading[1]`: marks the dedicated first-person viewmodel pass
/// so `shade_surface` skips aerial fog and tags `color.a` with negative distance
/// (`-dist`) for TAA silhouette disocclusion and world DoF exclusion.
pub const VIEWMODEL_PASS:u32=2;
/// Threads that share one probe's rays in update_probes (probes.wgsl).
pub const PROBE_LANES:u32=16;
pub struct Transport{
 rigid:rigid::Records,pub traced:Traced,
 pub count:usize,pub dims:[[u32;4];2],pub buffers:[Buffer;2],pub acceleration:Buffer,
 pub lights:Buffer,pub tiles:Buffer,pub cluster_words:Buffer,pub clusters:clusters::Clusters,pub layout:clusters::Layout,pub cluster_focus:[f32;3],pub heights:Buffer,pub changes:Buffer,
 pub statics:Vec<BoxProxy>,pub nodes:Vec<BoxProxy>,pub bright:Vec<Radiance>,pub last:Vec<BoxProxy>,
 pub hot:Vec<Vec4>,pub history:u32,pub pending:Vec<u32>,pub compact:bool,pub changed:u32,pub rays:u32,pub coverage:tiles::Coverage,
 pub old_center:Vec4,pub tile_origin:[f32;2],pub coarse_origin:[f32;2],coarse_layers:[f32;2],pub terrain_origin:[f32;2],pub bytes:usize,
 pub reflection_map:Image,pub reflection_write:w::TextureView,all_probes:Vec<world::reflections::ReflectionProbe>,probes:Vec<world::reflections::ReflectionProbe>,active_probe_indices:Vec<usize>,probe_capacity:usize,probe_cursor:u32,probe_initialized:bool,pub reflection_rays:u32,
 water_field:Option<Box<dyn world::plugin::services::WaterField>>,
 /// The traced rows as ray-query structures, where the device traces in hardware.
 #[cfg(not(target_arch="wasm32"))]pub hardware:Option<crate::ray_query::Scene>,
}
fn dim(w:u32,h:u32)->[u32;4]{[w,h,w,w*h*w]}
/// Metres between coarse probes, along the ground and upward.
fn coarse_step(compact:bool)->[f32;2]{if compact{[6.6,2.63]}else{[4.91,2.16]}}
/// Height of the lowest coarse probes and metres between their layers. On a
/// landscape they span all its ground within their square, so a slope is
/// inside from its foot to its top. Probes that this puts below higher ground
/// are lifted onto it (`relocate` in probes.wgsl).
fn coarse_layers(t:&world::Terrain,center:[f32;2],[across,layers]:[u32;2],compact:bool)->[f32;2]{
   let [size,layer]=coarse_step(compact);
   if t.landscape.is_none(){return [0.,layer]}
   const STEPS:i32=16;
   let half=0.5*(across-1)as f32*size;
   let at=|k:i32|half*(2*k-STEPS)as f32/STEPS as f32;
   let (low,high)=(0..=STEPS).flat_map(|j|(0..=STEPS).map(move|i|(i,j)))
      .map(|(i,j)|t.height(center[0]+at(i),center[1]+at(j)))
      .fold((f32::INFINITY,f32::NEG_INFINITY),|(a,b),y|(a.min(y),b.max(y)));
   let base=(low/layer).floor()*layer;
   // Four metres above the highest ground still lie between two layers.
   [base,layer.max((high+4.-base)/(layers-1)as f32)]
}
/// Height of the lowest fine probes.
fn fine_floor(t:&world::Terrain,focus:Vec3,y_step:f32)->f32{
   let layer=(focus.y/y_step).floor()*y_step;
   // Beside a hole the grid also reaches below the focus, into the room
   // there, whose lower walls would otherwise be lit by coarse probes.
   if t.hole_near(focus.x,focus.z,8.){return layer-(3./y_step).round()*y_step-0.42}
   // A landscape's grid stands on its ground instead of on height zero.
   let base=if t.landscape.is_some(){(t.height(focus.x,focus.z)/y_step).floor()*y_step}else{0.};
   if focus.y-base>3.5||focus.y-base< -1.5{layer-0.42}else{base-0.42}
}
/// Taken from the height of a sample whose metre of ground is missing. The
/// probes add it back (`floor_at` in probes.wgsl), so heights beside a hole
/// stay true and no slope appears in front of the walls below it.
const OPEN_GROUND:f32=65536.;
fn sample_terrain(t:&world::Terrain,water_y:f32,water_field:Option<&dyn world::plugin::services::WaterField>,ox:f32,oz:f32)->Vec<f32>{
   let mut terrain=Vec::with_capacity(if t.surfaces.is_some(){2*129*129}else{129*129});
   let (lo,hi)=(vec2(ox,oz)-64.,vec2(ox,oz)+64.);
   let paint=t.landscape.as_ref().filter(|l|!l.layers.is_empty()).map(|l|l.brushwork(lo,hi));
   let trails=t.landscape.as_ref().map(|_|t.trails_near(lo,hi,4.));
   // A sample also says whether the metre that starts at it lies in a hole.
   let open=|x:f32,z:f32|if t.hole(x+0.5,z+0.5){OPEN_GROUND}else{0.};
   for z in -64..=64{for x in -64..=64{
       terrain.push(if t.form==world::Landform::Void{-1000.}else{t.height(ox+x as f32,oz+z as f32)-open(ox+x as f32,oz+z as f32)});
   }}
   if t.surfaces.is_some(){
       // Additional region weights share the height index. Updating a
       // material only replaces its mean albedo in the frame uniform.
       let fallback=world::plugin::services::TerrainWaterFallback{terrain:t.clone(),water_y};
       let water:&dyn world::plugin::services::WaterField=water_field.unwrap_or(&fallback);
       for z in -64..=64{for x in -64..=64{
           let i=((z+64)*129+x+64)as usize;
           let (wx,wz)=(ox+x as f32,oz+z as f32);
           let trail=1.-world::terrain::smooth(0.05,1.08,trails.as_ref().map_or_else(||t.road(wx,wz),|near|world::terrain::road_distance(vec2(wx,wz),near))*0.79);
           let sand=water.sand_fraction(wx,wz,terrain[i],world::terrain::noise(wx*0.09,wz*0.09));
           let cliff=1.-world::terrain::smooth(0.54,0.92,t.normal(wx,wz).y);
           let patch=world::terrain::smooth(0.18,0.83,world::terrain::noise(wx*0.073,wz*0.073));
           let q=|n:f32|(n.clamp(0.,1.)*31.).round()as u32;
           terrain.push((q(trail)|(q(sand)<<5)|(q(cliff)<<10)|(q(patch)<<15))as f32);
       }}
   }
   if let Some(paint)=paint{
       for z in -64..=64{for x in -64..=64{
           let w=paint.weights(vec2(ox+x as f32,oz+z as f32)).map(|v|(v.clamp(0.,1.)*31.).round()as u32);
           terrain.push((w[0]|(w[1]<<5)|(w[2]<<10)|(w[3]<<15))as f32);
       }}
   }
   terrain
}
impl Transport{
 /// `mesh` holds the traced rows from row `rigid::ROWS`. See traced.rs.
 #[cfg(test)]
 pub fn new(d:&w::Device,manifest:&Manifest,compact:bool,t:&world::Terrain,env:&world::Environment,mesh:crate::traced::Mesh)->Self{
   Self::new_with_water(d,manifest,compact,t,env,None,mesh)
 }
 /// Construct `Transport` using a plugin-supplied static `WaterField` for GI terrain sand fraction.
 pub fn new_with_water(d:&w::Device,manifest:&Manifest,compact:bool,t:&world::Terrain,env:&world::Environment,water_field:Option<Box<dyn world::plugin::services::WaterField>>,mut mesh:crate::traced::Mesh)->Self{
   let water_y=env.water_y;
   let probe_capacity=(d.limits().max_texture_array_layers as usize/6).clamp(1,world::reflections::MAX_PROBES);
   let all_probes=env.reflection_probes.clone();
   let active_probe_indices=world::reflections::select_nearest(&all_probes,Vec3::ZERO,probe_capacity);
   let probes:Vec<_>=active_probe_indices.iter().map(|&i|all_probes[i].clone()).collect();
   // The compute producer writes six 2D array slices per probe while the forward
   // pass reads the exact same texture as a hardware-filtered cubemap array.
   let side=if probes.is_empty(){1}else{world::reflections::resolution(compact)};
   let layers=probes.len().max(1) as u32 * 6;
   let name="local radiance";
   let texture=d.create_texture(&w::TextureDescriptor{
       label:Some(name),size:w::Extent3d{width:side,height:side,depth_or_array_layers:layers},
       dimension:w::TextureDimension::D2,format:HDR,sample_count:1,mip_level_count:1,
       usage:w::TextureUsages::TEXTURE_BINDING|w::TextureUsages::STORAGE_BINDING,
       view_formats:&[],texture_binding_view_dimension:Some(w::TextureViewDimension::CubeArray)
   });
   let view=texture.create_view(&w::TextureViewDescriptor{dimension:Some(w::TextureViewDimension::CubeArray),
       usage:Some(w::TextureUsages::TEXTURE_BINDING),..Default::default()});
   let reflection_write=texture.create_view(&w::TextureViewDescriptor{dimension:Some(w::TextureViewDimension::D2Array),
       usage:Some(w::TextureUsages::STORAGE_BINDING),..Default::default()});
   let reflection_map=Image{texture,view,bytes:(side*side*layers*8) as usize,name,width:side,height:side};
   let dims=if compact{[dim(18,5),dim(14,6)]}else{[dim(24,6),dim(20,8)]};
   let count=(dims[0][3]+dims[1][3])as usize;
   let coarse_layers=coarse_layers(t,[0.,0.],[dims[0][0],dims[0][1]],compact);
   let mut terrain=sample_terrain(t,water_y,water_field.as_deref(),0.,0.);
   // Mean colours of the painted layers, see land.rs.
   if terrain.len()>2*129*129{terrain.extend([0.;16])}
   let common=B::STORAGE|B::COPY_DST;
   let size=count*PROBE_SIZE;
   let buffers=[empty(d,"irradiance A",common|B::COPY_SRC,size),empty(d,"irradiance B",common|B::COPY_SRC,size)];
   let acceleration=if mesh.rows.is_empty(){empty(d,"occluder hierarchy",common,rigid::ROWS*48)}else{
       let mut rows=vec![[0f32;12];rigid::ROWS];
       rows.extend_from_slice(&mesh.rows);
       upload(d,"occluder hierarchy and traced geometry",common,&rows)
   };
   #[cfg(not(target_arch="wasm32"))]
   let hardware=crate::ray_query::enabled(d).then(||crate::ray_query::Scene::new(d,mesh.rows.len(),&mesh));
   let traced=Traced{capacity:mesh.rows.len(),rows:mesh.rows.len(),tree:mesh.tree,albedo_cache:Default::default(),tlas_refits:0,reason:None,active:false,dirty:false,summary:{mesh.rows=vec![];mesh}};
   let lights=empty(d,"local lights",common|B::UNIFORM,clusters::MAX_LAMPS*std::mem::size_of::<Radiance>());
   // Decals keep their grid and rows after the light clusters.
   let cluster_words=empty(d,"light clusters",common,(clusters::WORDS+crate::decals::WORDS)*4);
   let tiles=empty(d,"world light assignment",common|B::UNIFORM,16*16*32);
   let heights=upload(d,"terrain heights",common,&terrain);
   let changes=empty(d,"GI dirty cells",common,count*4);
   let bytes=reflection_map.bytes+size*2+[&acceleration,&lights,&tiles,&cluster_words,&heights,&changes].iter().map(|b|b.size()as usize).sum::<usize>();
   let mut statics=Vec::new();flatten(&mut statics,&mut cover(&manifest.proxies,&traced.summary.covered),0);
   Self{rigid:rigid::Records::default(),traced,all_probes,probes,active_probe_indices,probe_capacity,probe_cursor:0,probe_initialized:false,reflection_map,reflection_write,reflection_rays:0,water_field,count,dims,buffers,acceleration,lights,tiles,cluster_words,clusters:clusters::Clusters::default(),layout:clusters::Layout::new(compact,true),cluster_focus:[0.;3],heights,changes,statics,
       nodes:Vec::with_capacity(2048),bright:vec![],last:vec![],hot:vec![],history:0,pending:vec![0;count],compact,
       changed:0,rays:0,coverage:tiles::Coverage::default(),old_center:Vec4::ZERO,tile_origin:[0.,0.],coarse_origin:[0.,0.],coarse_layers,terrain_origin:[0.,0.],bytes,
       #[cfg(not(target_arch="wasm32"))]hardware}
 }
 /// Write the traced rows of replaced models, growing `acceleration` (and native
 /// hardware BLAS/TLAS structures) by 1.5x when needed up to `TRACED_ROW_BUDGET`
 /// and `device.limits().max_storage_buffer_binding_size` while preserving
 /// static/rigid box rows in `[0..rigid::ROWS]`.
 /// Returns `true` when GPU buffer/TLAS handles were reallocated and callers
 /// must rebind steady/target bind groups.
 pub fn install_traced(&mut self,d:&w::Device,q:&w::Queue,mut mesh:crate::traced::Mesh)->bool{
    const ROW_BYTES:usize=48;
    let max_binding_bytes=(d.limits().max_storage_buffer_binding_size as u64)
        .min(d.limits().max_buffer_size) as usize;
    let max_traced_rows=(max_binding_bytes/ROW_BYTES)
        .saturating_sub(rigid::ROWS)
        .min(TRACED_ROW_BUDGET);
    let mut rebind_needed=false;
    if mesh.rows.len()>max_traced_rows{
        self.traced.reason=Some(format!("{} traced rows exceed the {} row limit",mesh.rows.len(),max_traced_rows));
        self.traced.tree=0;self.traced.rows=0;
        mesh.placed.clear();mesh.model_rows.clear();mesh.surfaces.clear();
        #[cfg(not(target_arch="wasm32"))]
        if let Some(h)=&mut self.hardware{h.install(&mesh)}
    }else{
        mesh.apply_albedo_cache(&self.traced.albedo_cache);
        if mesh.rows.len()>self.traced.capacity{
            let target=mesh.rows.len().max(self.traced.capacity);
            let new_cap=target.saturating_add(target/2).min(max_traced_rows).max(mesh.rows.len());
            let common=B::STORAGE|B::COPY_DST;
            let new_accel=empty(d,"occluder hierarchy and traced geometry",common,(rigid::ROWS+new_cap)*ROW_BYTES);
            let base_nodes=if self.nodes.is_empty(){&self.statics}else{&self.nodes};
            let keep_nodes=base_nodes.len().min(rigid::ROWS);
            if keep_nodes>0{
                q.write_buffer(&new_accel,0,bytemuck::cast_slice(&base_nodes[..keep_nodes]));
            }
            let keep_rigid=self.rigid.rows.len().min(rigid::ROWS.saturating_sub(keep_nodes));
            if keep_rigid>0{
                q.write_buffer(&new_accel,(keep_nodes*ROW_BYTES)as u64,bytemuck::cast_slice(&self.rigid.rows[..keep_rigid]));
            }
            if !mesh.rows.is_empty(){
                q.write_buffer(&new_accel,(rigid::ROWS*ROW_BYTES)as u64,bytemuck::cast_slice(&mesh.rows));
            }
            let old_bytes=self.acceleration.size()as usize;
            let new_bytes=new_accel.size()as usize;
            self.bytes=self.bytes.saturating_sub(old_bytes)+new_bytes;
            self.acceleration=new_accel;
            self.traced.capacity=new_cap;
            #[cfg(not(target_arch="wasm32"))]
            if crate::ray_query::enabled(d)&&self.hardware.as_ref().is_none_or(|h|!h.failed()){
                self.hardware=Some(crate::ray_query::Scene::new(d,new_cap,&mesh));
            }
            rebind_needed=true;
        }else{
            if !mesh.rows.is_empty(){q.write_buffer(&self.acceleration,(rigid::ROWS*ROW_BYTES)as u64,bytemuck::cast_slice(&mesh.rows));}
            #[cfg(not(target_arch="wasm32"))]
            if let Some(h)=&mut self.hardware{h.install(&mesh)}
        }
        self.traced.reason=None;self.traced.tree=mesh.tree;self.traced.rows=mesh.rows.len();
    }
    mesh.rows=vec![];
    self.traced.summary=mesh;
    self.traced.dirty=true;
    rebind_needed
 }
 /// Per-frame TLAS-only refit for moving/dynamic rigid traced instances.
 /// Updates ONLY the top-level instance rows in `acceleration` and hardware
 /// TLAS without rebuilding model BLASes or clearing GI probe history.
 pub fn refit_traced(&mut self,q:&w::Queue,updates:&[crate::traced::DynamicUpdate]){
    if updates.is_empty()||self.traced.rows==0||self.traced.reason.is_some(){return}
    let Some(top)=self.traced.summary.refit_instances(TRACE_BASE,updates) else {return};
    if !top.is_empty()&&(top.len()<=self.traced.capacity){
        q.write_buffer(&self.acceleration,(rigid::ROWS*48)as u64,bytemuck::cast_slice(&top));
    }
    #[cfg(not(target_arch="wasm32"))]
    if let Some(h)=&mut self.hardware{h.update_instances(q,&self.traced.summary);}
    self.traced.tree=self.traced.summary.tree;
    self.traced.tlas_refits+=1;
 }
 /// Ingest a coarse `MAT1` or prepared material stream into the CPU surface-albedo
 /// cache and repack textured traced triangle rows in place (zero BVH/BLAS rebuild).
 pub fn ingest_material_albedo(&mut self,q:&w::Queue,stream:&[u8])->bool{
    if self.compact||stream.is_empty(){return false}
    let updated_slots=self.traced.albedo_cache.ingest_stream(stream);
    if updated_slots.is_empty()||self.traced.rows==0||self.traced.reason.is_some(){return false}
    // Only models that use an arriving map change. All rows of a large level
    // are megabytes, once per map.
    let mesh=&mut self.traced.summary;
    let shapes=mesh.apply_albedo_slots(&self.traced.albedo_cache,&updated_slots);
    if shapes.is_empty(){return false}
    if mesh.tree_capacity as usize+mesh.model_rows.len()<=self.traced.capacity{
        for run in crate::traced::runs(&shapes){
            let (start,end)=(mesh.shapes[run.start].0,mesh.shapes[run.end-1].1);
            let base=mesh.tree_capacity as usize;
            q.write_buffer(&self.acceleration,((rigid::ROWS+start)*48)as u64,bytemuck::cast_slice(&mesh.model_rows[start-base..end-base]));
        }
    }
    #[cfg(not(target_arch="wasm32"))]
    if let Some(h)=&self.hardware{h.update_triangle_rows(q,mesh,&shapes);}
    self.traced.dirty=true;
    true
 }
 pub fn assign(&mut self,q:&w::Queue,lights:&[Radiance]){
    let lights=&lights[..lights.len().min(clusters::MAX_LAMPS)];
    // GPU extensions keep the fixed grid over the first 64 rows.
    self.coverage=tiles::Coverage::default();
    let mut cells=[[0u32;8];256];
    for (i,l) in lights.iter().take(clusters::TILE_LAMPS).enumerate(){
       if l.color_watts[3]!=0.{self.coverage.insert_at(&mut cells,i,l.pos_radius,self.tile_origin)}
    }
    q.write_buffer(&self.tiles,0,bytemuck::cast_slice(&cells));
    let reach:Vec<[f32;4]>=lights.iter().map(|l|{let [x,y,z,r]=l.pos_radius;[x,y,z,if l.color_watts[3]!=0.{r}else{0.}]}).collect();
    let y_slices=if !self.compact&&self.layout.levels>=clusters::LEVELS{clusters::Y_SLICES}else{1};
    self.clusters.build_3d(self.layout,self.cluster_focus,y_slices,&reach);
    q.write_buffer(&self.cluster_words,0,bytemuck::cast_slice(&self.clusters.words));
    // Clear stale records when the list shrinks. A gpu.scene reader is
    // authorized for this presentation, not a tail from an earlier frame.
    let prior=self.bright.len();
    self.bright.clear();
    self.bright.extend_from_slice(lights);
    if prior>lights.len(){self.bright.resize(prior,Radiance::default());}
    if !self.bright.is_empty(){q.write_buffer(&self.lights,0,bytemuck::cast_slice(&self.bright))}
    self.bright.truncate(lights.len());
 }
 #[allow(clippy::too_many_arguments)]
 pub fn update(&mut self,q:&w::Queue,f:&mut Frame,focus:Vec3,t:&world::Terrain,water_y:f32,actors:&[BoxProxy],extra:&[BoxProxy],lights:&[Radiance],invalidate:bool,high_rays:u32,(offset,planes):(usize,&[(usize,BoxProxy)]),traced:bool){
    let step=if self.compact{1.65}else{1.22};
    let y_step=if self.compact{1.36}else{1.04};
    // Unpinned camera-relative fine & coarse GI grids and 8 m-snapped light tiles.
    let center=vec3(focus.x,0.,focus.z);
    let width=self.dims[1][0]as f32;
    let mut org=((center/step).round()-Vec3::splat(width*0.5))*step;
    org.y=fine_floor(t,focus,y_step);
    let [size,_]=coarse_step(self.compact);
    let anchor_step=4.*size;
    let coarse_origin=[(focus.x/anchor_step).round()*anchor_step,(focus.z/anchor_step).round()*anchor_step];
    let coarse_shifted=coarse_origin!=self.coarse_origin;
    self.coarse_origin=coarse_origin;
    if coarse_shifted{self.coarse_layers=coarse_layers(t,coarse_origin,[self.dims[0][0],self.dims[0][1]],self.compact)}
    if (coarse_origin[0]-self.terrain_origin[0]).abs()>=32.||(coarse_origin[1]-self.terrain_origin[1]).abs()>=32.{
        self.terrain_origin=[(focus.x/16.).round()*16.,(focus.z/16.).round()*16.];
        let terrain=sample_terrain(t,water_y,self.water_field.as_deref(),self.terrain_origin[0],self.terrain_origin[1]);
        q.write_buffer(&self.heights,0,bytemuck::cast_slice(&terrain));
    }
    let tile_origin=[(focus.x/8.).round()*8.,(focus.z/8.).round()*8.];
    let focus_xz=[focus.x,focus.z];
    let y_slices=if !self.compact&&self.layout.levels>=clusters::LEVELS{clusters::Y_SLICES}else{1};
    let tiles_shifted=tile_origin!=self.tile_origin||self.layout!=self.clusters.layout||self.layout.grids(focus_xz)!=self.clusters.grids
        ||self.clusters.y_slices!=y_slices||self.layout.y_origins(focus.y,y_slices)!=self.clusters.y_origins;
    self.tile_origin=tile_origin;
    self.cluster_focus=[focus.x,focus.y,focus.z];
    f.domain=vec4(tile_origin[0],tile_origin[1],self.terrain_origin[0],self.terrain_origin[1]);
    f.grid0=vec4(coarse_origin[0]-0.5*(self.dims[0][0]-1)as f32*size,self.coarse_layers[0]-0.23,coarse_origin[1]-0.5*(self.dims[0][2]-1)as f32*size,size);
    f.grid1=org.extend(step);
    f.old_grid1=if self.old_center.w==0.{f.grid1}else{self.old_center};
    self.old_center=f.grid1;
    f.dims0=self.dims[0];f.dims1=self.dims[1];
    f.grid_params.x=self.coarse_layers[1];
    // The grid moves in steps of `anchor_step`. Within this reach of the focus
    // it always holds the ground, so a landscape can fade it out evenly.
    f.grid_params.z=if t.landscape.is_some(){0.5*(self.dims[0][0]-1)as f32*size-0.5*anchor_step}else{0.};
    f.grid_params.y=y_step;
    let mut dynamic=Vec::with_capacity(actors.len()+extra.len());
    dynamic.extend_from_slice(actors);dynamic.extend_from_slice(extra);
    // Switching the trace changes what every probe sees.
    let trace=traced&&self.traced.tree>0;
    // Taken whatever else changed, or the next frame refreshes every probe again.
    let dirty=std::mem::take(&mut self.traced.dirty);
    let changed=dynamic.len()!=self.last.len()||invalidate||coarse_shifted||trace!=self.traced.active||dirty;
    self.traced.active=trace;
    f.mesh[0]=rigid::ROWS as u32;
    f.mesh[1]=if trace{self.traced.tree}else{0};
    f.mesh[2]=if trace{TRACE_PROBES|TRACE_REFLECTIONS|TRACE_LAMPS}else{0};
    let relight=self.bright!=lights;
    if relight||changed{
        self.history=4;
        self.hot.clear();
        for lamp in lights.iter().chain(&self.bright){
            let position=Vec4::from_array(lamp.pos_radius);
            let color=Vec4::from_array(lamp.color_watts);
            if color.truncate().max_element()*color.w>28.&&!self.hot.contains(&position){
                self.hot.push(position)
            }
        }
    }
    self.pending.fill(0);
    if relight&&!changed{
        dirty_lamps(&mut self.pending,f,&self.bright,lights)
    }
    if relight||changed||tiles_shifted{self.assign(q,lights)}
    f.cluster=self.clusters.header();f.cluster_grid=self.clusters.grids;f.cluster_y=Vec4::from_array(self.clusters.y_header());
    let previous_nodes=self.nodes.len()+self.rigid.rows.len();
    self.rigid.prepare(self.statics.len(),&mut dynamic,offset,planes);
    self.nodes.clear();self.nodes.extend_from_slice(&self.statics);
    // Mark both ends of a moving proxy. A regular refresh schedule handles more distant cells.
    if !changed {
       for (old,now) in self.last.iter().zip(&dynamic){
         if mid(old).distance_squared(mid(now))<0.00036&&old.albedo==now.albedo&&old.max[3]==now.max[3]&&!self.rigid.changed(old,now){continue}
         for p in [mid(old),mid(now)]{
            for k in 0..2{
               let grid=if k==0{f.grid0}else{f.grid1};
               let spacing=vec3(grid.w,f.grid_params[k],grid.w);
               let base=((p-grid.truncate())/spacing).floor().as_ivec3();
               let [w,h,z,_]=self.dims[k];
               for j in 0..8{
                  let v=base+glam::ivec3(j&1,(j>>1)&1,j>>2);
                  if v.min_element()>=0&&v.x<w as i32&&v.y<h as i32&&v.z<z as i32{
                     let index=if k==0{0}else{self.dims[0][3]}+v.x as u32+w*(v.z as u32+v.y as u32*z);
                     self.pending[index as usize]=1
                  }
               }
            }
         }
       }
    }
    self.last.clone_from(&dynamic);
    if self.rigid.rows.len() >= 16 {
        flatten_impl::<true>(&mut self.nodes,&mut dynamic,self.rigid.rows.len());
    }else{
        flatten(&mut self.nodes,&mut dynamic,self.rigid.rows.len());
    }
    let rays=if high_rays>0{high_rays.min(192)}else if self.compact{9}else{12};
    let rate=if high_rays>0{1}else if self.compact{6}else{5};
    f.trace=[self.count as u32,rays,rate,changed as u32];
    let new_indices=world::reflections::select_nearest(&self.all_probes,focus,self.probe_capacity);
    let probes_changed=!self.probe_initialized||new_indices!=self.active_probe_indices;
    if probes_changed{
        self.active_probe_indices=new_indices;
        self.probes=self.active_probe_indices.iter().map(|&i|self.all_probes[i].clone()).collect();
        self.probe_cursor=0;
        self.probe_initialized=true;
    }
    let side=self.reflection_map.width;
    let n=self.probes.len()as u32;
    let (reflection_rays,first_layer)=if n==0||f.settings[3]==3||(f.settings[3]==2&&f.counts[3]>0){
        (0,0)
    }else if n<=4||changed||relight||probes_changed||high_rays>0||f.counts[3]==0{
        self.probe_cursor=0;
        (n*6*side*side,0)
    }else{
        let batch=if self.compact{4}else{8};
        let start=self.probe_cursor%n;
        let count=batch.min(n-start);
        self.probe_cursor=(start+count)%n;
        (count*6*side*side,start*6)
    };
    self.reflection_rays=reflection_rays;
    f.reflection_counts=[n,side,self.reflection_rays,first_layer];
    for (i,b) in f.reflections.iter_mut().enumerate() {
        if let Some(p)=self.probes.get(i){
            b.center_fade=Vec3::from(p.center).extend(p.feather());
            b.extent_gain=Vec3::from(p.half_extents).extend(p.strength);
            b.capture=p.origin().extend(0.);
        }else{
            *b=ReflectionBox::default();
        }
    }
    f.air_counts[1]=lights.iter().filter(|l|l.cone[1]>0.&&l.color_watts[3]>0.).count() as u32;
    f.counts[1]=self.nodes.len()as u32;f.counts[2]=lights.len()as u32;
    let grid_shift=glam::IVec3::from_array(((f.grid1-f.old_grid1).truncate()/step).round().as_ivec3().to_array());
    // Extra angular samples near bright sources reduce sparkle on colored bounce.
    // Use the old and new influence volumes for a few frames after a switch.
    if high_rays==0&&!self.hot.is_empty(){
        let fine=self.dims[1];let w=fine[0];let near=f.dims0[3];
        for n in 0..fine[3]{
            let pos=org+vec3((n%w)as f32*step,(n/(w*w))as f32*f.grid_params.y,((n/w)%w)as f32*step);
            if self.hot.iter().any(|v|v.truncate().distance_squared(pos)<(v.w+6.).min(13.).powi(2)){
                self.pending[(near+n)as usize]|=if self.history>0&&!relight{3}else{2}
            }
        }
    }
    if self.history>0{
        self.history-=1;
        if self.history==0{self.hot.retain(|v|lights.iter().any(|l|l.pos_radius==v.to_array()));}
    }
    self.changed=if changed{self.count as u32}else{self.pending.iter().map(|v|v&1).sum()};
    let mut refreshed=0;
    for (i,&v) in self.pending.iter().enumerate(){
        let i=i as u32;let fine=i>=self.dims[0][3];
        let interval=if fine{(rate/2).max(1)}else{rate};
        let mut fresh=changed||(v&1)!=0||(i+f.counts[3])%interval==0;
        if !fresh&&fine&&grid_shift!=glam::IVec3::ZERO{
            let local=i-self.dims[0][3];let w=self.dims[1][0];
            let x=(local%w)as i32+grid_shift.x;let z=((local/w)%w)as i32+grid_shift.z;
            fresh=x<0||x>=w as i32||z<0||z>=w as i32;
        }
        if fresh{refreshed+=if v&2!=0{rays*4}else{rays}}
    }
    self.rays=if f.settings[3]==2&&f.counts[3]>0{0}else{refreshed};
    let valid_nodes=self.nodes.len();
    self.nodes.extend_from_slice(&self.rigid.rows);
    if previous_nodes>self.nodes.len() { self.nodes.resize(previous_nodes,BoxProxy::default()); }
    if !self.nodes.is_empty(){q.write_buffer(&self.acceleration,0,bytemuck::cast_slice(&self.nodes))}
    self.nodes.truncate(valid_nodes);
    q.write_buffer(&self.changes,0,bytemuck::cast_slice(&self.pending));
 }
 pub fn summary(&self)->Value{
    let mut report=json!({"reflections":{"probes":self.probes,"totalProbes":self.all_probes.len(),"culled":self.all_probes.len().saturating_sub(self.probes.len()),
           "capacity":self.probe_capacity,"maxProbes":world::reflections::MAX_PROBES,"viewDimension":"cube-array",
           "raysScheduled":self.reflection_rays,"bytes":self.reflection_map.bytes,
           "resolution":if self.probes.is_empty(){0}else{self.reflection_map.width},"storage":[self.reflection_map.width,self.reflection_map.height,self.reflection_map.texture.depth_or_array_layers()],
           "source":"box-projected scene proxies, terrain and live lighting","timing":"included in indirect"},
        "grids":self.dims,"probeStride":PROBE_SIZE,"probes":self.count,"raysScheduled":self.rays,"dynamicBounds":self.last.len(),
        "orientedLeaves":self.rigid.rows.len(),"orientedFallbacks":self.rigid.fallbacks,"nodes":self.nodes.len(),"maskedBounds":self.nodes.iter().filter(|n|n.max[3]>0.&&n.max[3]<1.).count(),"invalidated":self.changed,"bytes":self.bytes,"lightOverflow":self.clusters.overflow,"lights":self.bright.len(),"lightClusters":self.clusters.report()});
    if self.clusters.overflow>0{
       report["partialLightSlots"]=json!(self.clusters.partial);
       report["omittedLightSlots"]=json!(self.clusters.omitted);
    }
    report
 }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn shaders_share_the_probe_lanes_and_trace_uses(){
    let probes=include_str!("shaders/probes.wgsl");
    assert!(probes.contains(&format!("const PROBE_LANES={PROBE_LANES}u;")));
    // Groups of lanes must not straddle a workgroup of 64 threads.
    assert!(64%PROBE_LANES==0&&probes.contains("@compute @workgroup_size(64) fn update_probes"));
    let walk=include_str!("shaders/trace_walk.wgsl");
    for (name,bit) in [("MESH_PROBES",TRACE_PROBES),("MESH_REFLECTIONS",TRACE_REFLECTIONS),("MESH_LAMPS",TRACE_LAMPS)]{
       assert!(walk.contains(&format!("const {name}={bit}u;")),"{name}");
    }
 }
 #[test]fn covered_proxies_stay_occluders_and_keep_their_glow(){
    // Traced probe rays skip a leaf whose glow is negative and decode the
    // glow as max(w,-1-w). Lamp visibility reads the bounds alone.
    let lit=BoxProxy::bounds(Vec3::ZERO,Vec3::ONE,Vec3::splat(0.5),7,2.5);
    let dark=BoxProxy::bounds(Vec3::splat(2.),Vec3::splat(3.),Vec3::splat(0.5),7,0.);
    let open=BoxProxy::bounds(Vec3::splat(4.),Vec3::splat(5.),Vec3::splat(0.5),9,1.5);
    let covered=[7u32].into_iter().collect();
    let mut flagged=cover(&[lit,dark,open],&covered);
    let mut out=vec![];
    flatten(&mut out,&mut flagged,0);
    let leaves:Vec<_>=out.iter().filter(|n|n.max[3]!=0.).collect();
    assert_eq!(leaves.len(),3);
    let glow=|w:f32|w.max(-1.-w);
    let find=|x:f32|leaves.iter().find(|n|n.min[0]==x).unwrap().albedo[3];
    assert!(find(0.)<0.&&find(2.)<0.&&find(4.)>=0.);
    assert_eq!([glow(find(0.)),glow(find(2.)),glow(find(4.))],[2.5,0.,1.5]);
    assert!(leaves.iter().all(|n|n.max[3]==1.&&n.max[0]==n.min[0]+1.));
    // Covered leaves are grouped under a single covered interior subtree so traced rays skip them in one jump.
    let covered_interiors:Vec<_>=out.iter().filter(|n|n.max[3]==0.&&n.albedo[3]<0.).collect();
    assert_eq!(covered_interiors.len(),1);
 }
 #[test]fn probe_inspection_preserves_all_coefficients_and_meta(){
    fn f32_to_f16(v:f32)->u16{
        let b=v.to_bits();
        let sign=((b>>16)&0x8000)as u16;
        let exp=((b>>23)&0xFF)as i32 - 127 + 15;
        let mant=(b&0x007F_FFFF)as u32;
        if exp<=0{return sign;}
        if exp>=31{return sign|0x7C00;}
        sign|((exp as u16)<<10)|((mant>>13)as u16)
    }
    let pack=|a:f32,b:f32|((f32_to_f16(b)as u32)<<16)|(f32_to_f16(a)as u32);
    let mut gpu=Vec::new();
    for i in 0..2u32{
        let base=i as f32*10.;
        let words:[u32;16]=[
            (100.25+base).to_bits(),(-4.5+base).to_bits(),(-88.75-base).to_bits(),
            1u32|((48u32+i)<<1)|((7u32+i)<<16),
            pack(0.5+base,1.0+base),pack(1.5+base,-0.25),
            pack(0.25,-0.5),pack(0.75,0.125),
            pack(-0.125,0.375),pack(0.625,-0.75),
            pack(2.0,3.0),pack(4.0,5.0),
            pack(6.0,7.0),pack(4.0,9.0),
            pack(16.0,25.0),pack(36.0,49.0),
        ];
        for w in words{gpu.extend_from_slice(&w.to_le_bytes());}
    }
    let expanded=unpack_probes(&gpu);
    assert_eq!(expanded.len(),72);
    for (i,record) in expanded.chunks_exact(36).enumerate(){
        let base=i as f32*10.;
        assert_eq!(&record[..16],&[
            0.5+base,1.0+base,1.5+base,1.,
            0.25,-0.5,0.75,0.,
            -0.125,0.375,0.625,0.,
            -0.25,0.125,-0.75,0.,
        ]);
        assert_eq!(&record[16..20],&[100.25+base,-4.5+base,-88.75-base,1.]);
        assert_eq!(&record[20..24],&[2.0,3.0,4.0,7.+i as f32]);
        assert_eq!(&record[24..28],&[5.0,6.0,7.0,48.+i as f32]);
        assert_eq!(&record[28..36],&[4.0,9.0,16.0,0.,25.0,36.0,49.0,0.]);
    }
 }
 #[test]fn moving_sources_do_not_clear_all_history(){
    let dims=dim(18,5);
    let grid=vec4(-45.,0.,-45.,5.);
    let f=Frame{dims0:dims,dims1:dims,grid0:grid,grid1:grid,grid_params:vec4(2.,2.,0.,0.),..Default::default()};
    let source=|x|Radiance{pos_radius:[x,1.,0.,6.],color_watts:[1.;4],..Default::default()};
    let mut v=vec![0;2*dims[3]as usize];
    dirty_lamps(&mut v,&f,&[source(-20.),source(40.)],&[source(20.),source(40.)]);
    for grid in v.chunks(dims[3]as usize){
        assert_eq!(grid[9*18+5],1);
        assert_eq!(grid[9*18+13],1);
        assert_eq!(grid[9*18+17],0);
        assert_eq!(grid[9*18+9],0);
        assert!(grid.iter().sum::<u32>()<dims[3]/4)
    }
 }
 #[test]fn foliage_keeps_opacity_and_emission(){
    let mut leaf=BoxProxy::bounds(Vec3::ZERO,Vec3::ONE,Vec3::ONE,8,0.37);
    leaf.albedo[3]= -0.23;
    let mut nodes=vec![];
    flatten(&mut nodes,&mut[leaf],0);
    assert_eq!((nodes[0].max[3],nodes[0].albedo[3]),(0.23,0.37));
 }
 #[test]fn tree(){
    let mut d=Dice::new(2);let mut src=vec![];
    for i in 1..=100{
       let p=vec3(d.f(-10.,10.),d.f(-2.,2.),d.f(-8.,8.));
       src.push(BoxProxy::bounds(p,p+Vec3::ONE,Vec3::ONE,i,0.))
    }
    let mut out=vec![];flatten(&mut out,&mut src[..50],0);flatten(&mut out,&mut src[50..],0);
    assert_eq!(out.len(),198);
    assert_eq!(out[0].min[3],99.);
    assert_eq!(out[99].min[3],198.);
    assert!(out.iter().enumerate().all(|(i,v)|v.min[3]as usize>i&&v.min[3]as usize<=out.len()))
 }
 #[test]
 fn fine_probes_reach_into_a_room_below_a_hole(){
    let t=serde_json::from_value::<world::Terrain>(serde_json::json!({"form":"flat","elevation":30,"landscape":{"cells":256,"spacing":2.,"holes":[{"center":[24,16],"size":[8,8]}]}})).unwrap();
    for (step,layers) in [(1.04,8.),(1.36,6.)]{
        // Whether the camera looks at the rim or the wall halfway down.
        for y in [30.,28.5,27.5]{
            let low=fine_floor(&t,vec3(24.,y,12.4),step);
            assert!(low<y-3.&&low+(layers-1.)*step>y+2.,"{y}: {low}");
        }
        assert!((fine_floor(&t,vec3(60.,30.5,16.),step)-29.58).abs()<step,"open ground");
    }
    let old=world::Terrain::default();
    assert_eq!(fine_floor(&old,vec3(0.,1.,0.),1.04),-0.42);
    assert_eq!(fine_floor(&old,vec3(0.,6.,0.),1.04),5.*1.04-0.42);
 }
 #[test]
 fn ground_samples_mark_holes_and_keep_their_heights(){
    let terrain=|holes:serde_json::Value|serde_json::from_value::<world::Terrain>(serde_json::json!({"form":"flat","elevation":30,"landscape":{"cells":256,"spacing":2.,"bands":[{"relief":8.,"wavelength":60.}],"holes":holes}})).unwrap();
    let whole=sample_terrain(&terrain(serde_json::json!([])),0.,None,0.,0.);
    let cut=sample_terrain(&terrain(serde_json::json!([{"center":[24,16],"size":[8,8]}])),0.,None,0.,0.);
    for (i,(a,b)) in whole.iter().zip(&cut).take(129*129).enumerate(){
        let (x,z)=((i%129)as i32-64,(i/129)as i32-64);
        let open=(20..28).contains(&x)&&(12..20).contains(&z);
        assert_eq!(*b< -0.5*OPEN_GROUND,open,"{x} {z}");
        assert!((a-b-if open{OPEN_GROUND}else{0.}).abs()<0.01,"{x} {z}: {a} {b}");
    }
 }
 #[test]
 fn coarse_probes_span_the_ground_of_a_landscape(){
    let terrain=|v:serde_json::Value|serde_json::from_value::<world::Terrain>(v).unwrap();
    let old=terrain(serde_json::json!({"form":"hills","elevation":40}));
    assert_eq!(coarse_layers(&old,[0.,0.],[24,6],false),[0.,2.16]);
    let ground=|relief:f32|terrain(serde_json::json!({"form":"flat","elevation":300,"landscape":{"cells":256,"spacing":2.,"bands":[{"relief":relief,"wavelength":120.}]}}));
    for (dims,compact) in [([24,6],false),([18,5],true)]{
        let [size,layer]=coarse_step(compact);
        assert_eq!(coarse_layers(&ground(0.),[0.,0.],dims,compact)[1],layer);
        let t=ground(60.);
        let [base,step]=coarse_layers(&t,[20.,-40.],dims,compact);
        let half=0.5*(dims[0]-1)as f32*size;
        for j in 0..=200{for i in 0..=200{
            let y=t.height(20.-half+half*i as f32/100.,-40.-half+half*j as f32/100.);
            assert!(y>base-0.5&&y+3.<base+step*(dims[1]-1)as f32,"{y} outside {base} by {step}");
        }}
    }
 }
 #[cfg(not(target_arch="wasm32"))]
 #[test]
 fn reflection_cubemap_array_supports_many_probes_and_culls_by_focus(){
    fn wait<T>(d:Option<&w::Device>,fut:impl std::future::Future<Output=T>)->T{
        use std::task::{Context,Poll,Wake,Waker};
        struct Nop;
        impl Wake for Nop{fn wake(self:std::sync::Arc<Self>){}}
        let waker=Waker::from(std::sync::Arc::new(Nop));
        let mut cx=Context::from_waker(&waker);
        let mut fut=std::pin::pin!(fut);
        loop{
            if let Poll::Ready(v)=fut.as_mut().poll(&mut cx){return v;}
            if let Some(d)=d{let _=d.poll(w::PollType::Poll);}
            std::thread::yield_now();
        }
    }
    let instance=w::Instance::default();
    let Ok(adapter)=wait(None,instance.request_adapter(&w::RequestAdapterOptions{
        power_preference:w::PowerPreference::HighPerformance,..Default::default()
    })) else { return; };
    let Ok((d,q))=wait(None,adapter.request_device(&w::DeviceDescriptor{
        required_limits:adapter.limits(),..Default::default()
    })) else { return; };
    let mut env=world::Environment::default();
    for i in 0..70{
        env.reflection_probes.push(world::reflections::ReflectionProbe{
            id:format!("probe_{i}"),
            center:[i as f32*20.,2.,0.],
            half_extents:[6.,4.,6.],
            capture:None,
            fade:None,
            strength:1.,
        });
    }
    let terrain=world::Terrain::default();
    let manifest=Manifest::default();
    let mut transport=Transport::new(&d,&manifest,false,&terrain,&env,crate::traced::Mesh::default());
    let expected_cap=(d.limits().max_texture_array_layers as usize/6).clamp(1,world::reflections::MAX_PROBES);
    assert!(expected_cap>=42,"cubemap array must support at least 42 probes (got {expected_cap})");
    assert_eq!(transport.probe_capacity,expected_cap);
    assert_eq!(transport.reflection_map.texture.depth_or_array_layers(),expected_cap as u32*6);
    assert_eq!(transport.reflection_map.width,world::reflections::resolution(false));

    // Frame 0 at focus=(0,2,0): keeps nearest probes starting from probe_0 and traces all active slots.
    let mut f=Frame::default();
    transport.update(&q,&mut f,vec3(0.,2.,0.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    let side=world::reflections::resolution(false);
    assert_eq!(f.reflection_counts,[expected_cap as u32,side,expected_cap as u32*6*side*side,0]);
    let report=transport.summary();
    assert_eq!(report["reflections"]["viewDimension"],"cube-array");
    assert_eq!(report["reflections"]["totalProbes"],70);
    assert_eq!(report["reflections"]["culled"],70-expected_cap);
    assert_eq!(report["reflections"]["probes"][0]["id"],"probe_0");

    // Steady-state frame 1 at same focus: round-robin updates a batch of 8 probes starting at layer 0.
    f.counts[3]=1;
    transport.update(&q,&mut f,vec3(0.,2.,0.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    assert_eq!(f.reflection_counts[2],8*6*side*side);
    assert_eq!(f.reflection_counts[3],0);
    f.counts[3]=2;
    transport.update(&q,&mut f,vec3(0.,2.,0.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    assert_eq!(f.reflection_counts[2],8*6*side*side);
    assert_eq!(f.reflection_counts[3],8*6);

    // Moving focus to the far end (x = 1380) culls probe_0, activates probe_69, and triggers a full trace.
    f.counts[3]=3;
    transport.update(&q,&mut f,vec3(1380.,2.,0.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    assert_eq!(f.reflection_counts[2],expected_cap as u32*6*side*side);
    assert_eq!(f.reflection_counts[3],0);
    let far_ids:Vec<&str>=transport.probes.iter().map(|p|p.id.as_str()).collect();
    assert!(far_ids.contains(&"probe_69")&&!far_ids.contains(&"probe_0"));

    // Real GPU verification: write a distinct color into cubemap slice (probe 35, face +X) via the
    // D2Array storage view and sample it back via the hardware texture_cube_array view.
    let probe_idx=35u32.min(expected_cap as u32 - 1);
    let shader_src=format!(r#"
@group(0) @binding(0) var dst_arr: texture_storage_2d_array<rgba16float, write>;
@compute @workgroup_size(1) fn write_probe() {{
    for (var y = 0i; y < {side}i; y++) {{
        for (var x = 0i; x < {side}i; x++) {{
            textureStore(dst_arr, vec2i(x, y), {layer}i, vec4f(0.25, 0.5, 0.75, 1.0));
        }}
    }}
}}
@group(0) @binding(0) var src_cube: texture_cube_array<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<storage, read_write> out_color: vec4f;
@compute @workgroup_size(1) fn read_probe() {{
    out_color = textureSampleLevel(src_cube, samp, vec3f(1.0, 0.0, 0.0), {probe_idx}i, 0.0);
}}
"#, layer = probe_idx * 6);
    let module=d.create_shader_module(w::ShaderModuleDescriptor{
        label:Some("cube_array_roundtrip"),
        source:w::ShaderSource::Wgsl(shader_src.into()),
    });
    let write_pipe=d.create_compute_pipeline(&w::ComputePipelineDescriptor{
        label:Some("write_probe"),layout:None,module:&module,entry_point:Some("write_probe"),
        compilation_options:Default::default(),cache:None,
    });
    let read_pipe=d.create_compute_pipeline(&w::ComputePipelineDescriptor{
        label:Some("read_probe"),layout:None,module:&module,entry_point:Some("read_probe"),
        compilation_options:Default::default(),cache:None,
    });
    let sampler=d.create_sampler(&crate::gpu::tile_sampler());
    let out_buf=empty(&d,"cube_out",B::STORAGE|B::COPY_SRC,16);
    let readback=empty(&d,"cube_readback",B::MAP_READ|B::COPY_DST,16);
    let write_bg=group(&d,&write_pipe,&[tex(0,&transport.reflection_write)]);
    let read_bg=group(&d,&read_pipe,&[tex(0,&transport.reflection_map.view),sample(1,&sampler),buf(2,&out_buf)]);
    let mut enc=d.create_command_encoder(&Default::default());
    {
        let mut pass=enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&write_pipe);pass.set_bind_group(0,&write_bg,&[]);pass.dispatch_workgroups(1,1,1);
    }
    {
        let mut pass=enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&read_pipe);pass.set_bind_group(0,&read_bg,&[]);pass.dispatch_workgroups(1,1,1);
    }
    enc.copy_buffer_to_buffer(&out_buf,0,&readback,0,16);
    q.submit([enc.finish()]);
    let slice=readback.slice(..);
    let done=std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag=done.clone();
    slice.map_async(w::MapMode::Read,move|r|{r.unwrap();flag.store(true,std::sync::atomic::Ordering::SeqCst);});
    while !done.load(std::sync::atomic::Ordering::SeqCst){let _=d.poll(w::PollType::Poll);std::thread::yield_now();}
    let data=slice.get_mapped_range().unwrap();
    let rgba:&[f32]=bytemuck::cast_slice(&data);
    assert!((rgba[0]-0.25).abs()<1e-2&&(rgba[1]-0.5).abs()<1e-2&&(rgba[2]-0.75).abs()<1e-2&&(rgba[3]-1.0).abs()<1e-2,"unexpected cubemap array sample: {rgba:?}");
 }
 /// Exact CPU mirror of `pack_hdr20` / `unpack_hdr20` and `pack_indirect_gbuf` in `global.wgsl`.
 fn pack_hdr20(c_in: Vec3) -> u32 {
    let c = c_in.clamp(Vec3::ZERO, Vec3::splat(65504.));
    let m = c.max_element();
    if m <= 1e-5 { return 0; }
    let ef = (m.log2().floor() + 1.).clamp(-15., 16.);
    let scale = (-ef).exp2();
    let r = (c.x * scale * 31.).round().min(31.) as u32;
    let g = (c.y * scale * 31.).round().min(31.) as u32;
    let b = (c.z * scale * 31.).round().min(31.) as u32;
    let e = (ef + 15.) as u32;
    r | (g << 5) | (b << 10) | (e << 15)
 }
 fn unpack_hdr20(bits: u32) -> Vec3 {
    if bits == 0 { return Vec3::ZERO; }
    let r = (bits & 31) as f32 / 31.;
    let g = ((bits >> 5) & 31) as f32 / 31.;
    let b = ((bits >> 10) & 31) as f32 / 31.;
    let e = ((bits >> 15) & 31) as f32 - 15.;
    vec3(r, g, b) * e.exp2()
 }
 fn pack_rgb11(c_in: Vec3) -> u32 {
    let s = c_in.clamp(Vec3::ZERO, Vec3::ONE);
    let r = (s.x.sqrt() * 15.).round().min(15.) as u32;
    let g = (s.y.sqrt() * 15.).round().min(15.) as u32;
    let b = (s.z.sqrt() * 7.).round().min(7.) as u32;
    r | (g << 4) | (b << 8)
 }
 fn unpack_rgb11(bits: u32) -> Vec3 {
    let s = vec3((bits & 15) as f32 / 15., ((bits >> 4) & 15) as f32 / 15., ((bits >> 8) & 7) as f32 / 7.);
    s * s
 }
 fn pack_indirect_gbuf(env_spec: Vec3, gi_fwd: Vec3, spec_weight: Vec3, diffuse_tint: Vec3, gi_ok: bool) -> [u16; 4] {
    let e0 = pack_hdr20(env_spec);
    let g0 = pack_hdr20(gi_fwd);
    let sw = pack_rgb11(spec_weight);
    let dt = pack_rgb11(diffuse_tint);
    let w0 = (e0 & 0xffff) as u16;
    let w1 = (g0 & 0xffff) as u16;
    let w2 = (((e0 >> 16) & 15) | (((g0 >> 16) & 15) << 4) | ((sw & 255) << 8)) as u16;
    let w3 = (((sw >> 8) & 7) | ((dt & 2047) << 3) | ((u32::from(gi_ok)) << 14) | 0x8000) as u16;
    [w0, w1, w2, w3]
 }
 fn unpack_indirect_gbuf(raw: [u16; 4]) -> (Vec3, Vec3, Vec3, Vec3, bool, bool) {
    let [x, y, z, w] = raw.map(u32::from);
    let valid = (w & 0x8000) != 0;
    let e0 = (x & 0xffff) | ((z & 15) << 16);
    let g0 = (y & 0xffff) | (((z >> 4) & 15) << 16);
    let sw = ((z >> 8) & 255) | ((w & 7) << 8);
    let dt = (w >> 3) & 2047;
    (unpack_hdr20(e0), unpack_hdr20(g0), unpack_rgb11(sw), unpack_rgb11(dt), (w & 0x4000) != 0, valid)
 }
 #[test]fn separated_specular_ssr_replaces_env_spec_without_darkening_diffuse_or_double_adding(){
    // Verify 20-bit shared-exponent HDR (R5G5B5E5) round-trip precision across 6 orders of magnitude.
    for sample in [vec3(0.,0.,0.), vec3(0.002, 0.005, 0.001), vec3(0.42, 0.18, 0.87), vec3(14.5, 3.2, 48.0), vec3(1200., 450., 80.)] {
        let rt = unpack_hdr20(pack_hdr20(sample));
        let scale = sample.max_element().max(1e-6);
        assert!((rt - sample).abs().max_element() / scale < 0.025, "HDR20 roundtrip failed for {sample:?} -> {rt:?}");
    }
    // Verify zero-initialized Rgba16Uint texels (sky / cleared MRT) decode as invalid.
    let (_, _, _, _, _, sky_valid) = unpack_indirect_gbuf([0, 0, 0, 0]);
    assert!(!sky_valid);

    // Forward pixel = direct + gi + brdf_spec + env_spec (where env_spec already
    // holds traced reflection + box probes + sky).
    let direct = vec3(1.2, 0.9, 0.6);
    let gi_fwd = vec3(0.25, 0.30, 0.35);
    let brdf_spec = vec3(0.4, 0.4, 0.4);
    let spec_weight = vec3(0.08, 0.08, 0.08); // smooth dielectric
    let diffuse_tint = vec3(0.75, 0.55, 0.35);
    let traced_env_ref = vec3(3.0, 0.5, 0.2); // traced reflection already in forward
    let env_spec = spec_weight * traced_env_ref;
    let c_fwd = direct + gi_fwd + brdf_spec + env_spec;

    let packed = pack_indirect_gbuf(env_spec, gi_fwd, spec_weight, diffuse_tint, true);
    let (env_unpacked, gi_unpacked, sw_unpacked, dt_unpacked, gi_ok, valid) = unpack_indirect_gbuf(packed);
    assert!(valid && gi_ok);
    assert!((gi_unpacked - gi_fwd).abs().max_element() < 0.01);
    assert!((sw_unpacked - spec_weight).abs().max_element() < 0.02);
    assert!((dt_unpacked - diffuse_tint).abs().max_element() < 0.07);
    let hit_rgb = vec3(0.2, 0.6, 2.5); // SSR hit radiance

    // On full SSR hit (swap = 1.0): env_spec is cleanly replaced by spec_weight * hit_rgb.
    // Diffuse (direct + gi_fwd) and direct highlight (brdf_spec) stay 100% intact, and
    // traced_env_ref is subtracted out rather than double-added!
    let ssr_spec = spec_weight * hit_rgb;
    let c_ssr = (c_fwd + (ssr_spec - env_unpacked) * 1.0).max(Vec3::ZERO);
    let expected = direct + gi_fwd + brdf_spec + ssr_spec;
    assert!((c_ssr - expected).abs().max_element() < 0.01, "expected {expected:?}, got {c_ssr:?}");

    // Even when SSR hits a completely black surface (hit_rgb = 0), diffuse is NEVER darkened!
    let c_black_ssr = (c_fwd + (Vec3::ZERO - env_unpacked) * 1.0).max(Vec3::ZERO);
    let expected_diffuse_intact = direct + gi_fwd + brdf_spec;
    assert!((c_black_ssr - expected_diffuse_intact).abs().max_element() < 0.01);

    // On SSR miss (swap = 0.0): forward traced reflection is preserved bit-for-bit.
    let c_miss = c_fwd + (ssr_spec - env_unpacked) * 0.0;
    assert_eq!(c_miss, c_fwd);
 }
 #[test]fn ssgi_bilateral_filter_and_ddgi_blend_conserve_energy_in_uniform_furnace(){
    // Uniform radiance furnace: every surface receives and emits L0.
    let l0 = vec3(1.8, 1.4, 0.9);
    let diffuse_tint = vec3(0.75, 0.55, 0.35);
    let gi_fwd = diffuse_tint * l0; // exact DDGI value in uniform furnace
    let gi_unpacked = unpack_hdr20(pack_hdr20(gi_fwd));

    // Simulate 9 half-res texels (3x3 depth-plane bilateral) with heterogeneous coverages.
    let coverages: Vec<f32> = (0..9).map(|i| (i as f32 * 0.137).fract()).collect();
    let weights: Vec<f32> = (0..9).map(|i| 1.0 / (1.0 + (i % 4) as f32 * 0.4)).collect();
    let w_total: f32 = weights.iter().sum();
    let mut filt_rad = Vec3::ZERO;
    let mut filt_cov = 0.0f32;
    for (&cov, &w) in coverages.iter().zip(&weights) {
        // ssgi_half stores (cov * mean_hit_rgb, cov) = (cov * L0, cov).
        filt_rad += (l0 * cov) * (w / w_total);
        filt_cov += cov * (w / w_total);
    }
    // Compose blends ssgi_fade * (diffuse_tint * filt_rad - gi_fwd * ao * filt_cov).
    // With unoccluded ao = 1.0 (open furnace), delta must be ~0 (within HDR20 quantization)!
    let ssgi_fade = 0.82;
    let gi_delta = ssgi_fade * (diffuse_tint * filt_rad - gi_unpacked * 1.0 * filt_cov);
    let rel_err = gi_delta.abs().max_element() / gi_fwd.max_element();
    assert!(rel_err < 0.02, "SSGI uniform furnace must conserve energy: delta={gi_delta:?}, rel_err={rel_err:.5}");

    // Near a bright local emitter missed by DDGI (hit_rad = 10x L0, cov = 0.4),
    // SSGI adds positive near-field bounce energy cleanly.
    let emitter_rad = vec3(10., 1., 0.5) * 0.4;
    let emitter_delta = ssgi_fade * (diffuse_tint * emitter_rad - gi_unpacked * 0.4);
    assert!(emitter_delta.x > 1.5, "near-field emitter must brighten bounce: {emitter_delta:?}");
 }
 #[cfg(not(target_arch="wasm32"))]
 #[test]
 fn install_traced_grows_acceleration_preserves_rigid_rows_and_rebuilds_hardware(){
    fn wait<T>(d:Option<&w::Device>,fut:impl std::future::Future<Output=T>)->T{
        let mut fut=std::pin::pin!(fut);
        let mut cx=std::task::Context::from_waker(std::task::Waker::noop());
        loop{
            if let std::task::Poll::Ready(v)=fut.as_mut().poll(&mut cx){return v;}
            if let Some(d)=d{let _=d.poll(w::PollType::Poll);}
            std::thread::yield_now();
        }
    }
    let instance=w::Instance::default();
    let Ok(adapter)=wait(None,instance.request_adapter(&w::RequestAdapterOptions{
        power_preference:w::PowerPreference::HighPerformance,..Default::default()
    })) else { return; };
    let mut desc=w::DeviceDescriptor{
        label:Some("install_traced growth test"),
        required_limits:adapter.limits(),
        ..Default::default()
    };
    if crate::ray_query::wanted(adapter.features()){
        desc.required_features=w::Features::EXPERIMENTAL_RAY_QUERY;
    }
    let Ok((d,q))=wait(None,crate::ray_query::request_device(&adapter,desc)) else { return; };

    let env=world::Environment::default();
    let terrain=world::Terrain::default();
    let mut manifest=Manifest::default();
    manifest.proxies.push(BoxProxy::bounds(vec3(-2.,0.,-2.),vec3(2.,4.,2.),vec3(0.4,0.5,0.6),1,0.));

    // Initial small traced scene (1 cube).
    let mut small_lib=crate::traced::Library::new(2048);
    let m0=small_lib.model(&crate::traced::cube(vec3(0.8,0.2,0.2)),None).unwrap();
    assert!(small_lib.place(m0,Mat4::from_translation(vec3(0.,1.,-4.)),Vec3::ONE,0.,2001));
    let small_mesh=crate::traced::assemble(&[&small_lib],TRACE_BASE);
    let small_rows=small_mesh.rows.len();
    assert!(small_rows>0);

    let mut transport=Transport::new(&d,&manifest,false,&terrain,&env,small_mesh);
    assert_eq!(transport.traced.capacity,small_rows);
    assert!(transport.traced.tree>0);

    // Populate live dynamic + oriented rigid rows in [0..rigid::ROWS].
    let mut f=Frame::default();
    let actor=BoxProxy::bounds(vec3(5.,0.,5.),vec3(6.,2.,6.),vec3(0.7,0.7,0.7),2,0.);
    let rigid_plane=BoxProxy{min:[1.,0.,0.,3.5],max:[0.,1.,0.,0.08],albedo:[0.,0.,1.,0.08]};
    transport.update(&q,&mut f,Vec3::ZERO,&terrain,env.water_y,&[actor],&[],&[],false,0,(0,&[(0,rigid_plane)]),true);
    let expected_node0=transport.nodes[0];
    let expected_rigid_idx=transport.nodes.len();
    assert_eq!(transport.rigid.rows.len(),1);

    // Build a much larger traced mesh (12 distinct models/placements) exceeding initial capacity.
    let mut big_lib=crate::traced::Library::new(32_768);
    for k in 0..12u32{
        let c=vec3(0.1+0.07*k as f32,0.8-0.05*k as f32,0.3);
        let mk=big_lib.model(&crate::traced::cube(c),None).unwrap();
        assert!(big_lib.place(mk,Mat4::from_translation(vec3(k as f32*2.5,1.,-5.)),Vec3::ONE,0.,2100+k));
    }
    let big_mesh=crate::traced::assemble(&[&big_lib],TRACE_BASE);
    let big_rows=big_mesh.rows.len();
    let expected_traced0=big_mesh.rows[0];
    assert!(big_rows>transport.traced.capacity);

    let bytes_before=transport.bytes;
    let accel_before=transport.acceleration.size()as usize;
    let rebind=transport.install_traced(&d,&q,big_mesh);
    assert!(rebind,"growing acceleration must request steady/target rebind");
    assert!(transport.traced.tree>0,"growing install_traced must keep mesh tracing active");
    assert!(transport.traced.reason.is_none());
    assert_eq!(transport.traced.rows,big_rows);
    assert!(transport.traced.capacity>=big_rows+big_rows/2||transport.traced.capacity==TRACED_ROW_BUDGET);
    let accel_after=transport.acceleration.size()as usize;
    assert_eq!(accel_after,(rigid::ROWS+transport.traced.capacity)*48);
    assert_eq!(transport.bytes,bytes_before-accel_before+accel_after);
    if let Some(hw)=&transport.hardware{
        assert!(hw.build(&q),"rebuilt hardware ray-query scene must build cleanly: {:?}",hw.summary());
    }

    // Read back row 0 (static/dynamic BVH), rigid plane row, and row rigid::ROWS (traced tree root) from GPU storage buffer.
    let shader_src=format!(r#"
@group(0) @binding(0) var<storage, read> accel: array<vec4f>;
@group(0) @binding(1) var<storage, read_write> out_rows: array<vec4f>;
@compute @workgroup_size(1) fn inspect() {{
    let n0 = 0u;
    let r0 = {rigid_idx}u * 3u;
    let t0 = {trace_base}u * 3u;
    out_rows[0] = accel[n0]; out_rows[1] = accel[n0 + 1u]; out_rows[2] = accel[n0 + 2u];
    out_rows[3] = accel[r0]; out_rows[4] = accel[r0 + 1u]; out_rows[5] = accel[r0 + 2u];
    out_rows[6] = accel[t0]; out_rows[7] = accel[t0 + 1u]; out_rows[8] = accel[t0 + 2u];
}}
"#, rigid_idx = expected_rigid_idx, trace_base = rigid::ROWS);
    let module=d.create_shader_module(w::ShaderModuleDescriptor{
        label:Some("inspect_grown_accel"),
        source:w::ShaderSource::Wgsl(shader_src.into()),
    });
    let pipe=d.create_compute_pipeline(&w::ComputePipelineDescriptor{
        label:Some("inspect_accel"),layout:None,module:&module,entry_point:Some("inspect"),
        compilation_options:Default::default(),cache:None,
    });
    let out_buf=empty(&d,"accel inspect out",B::STORAGE|B::COPY_SRC,9*16);
    let readback=empty(&d,"accel inspect readback",B::MAP_READ|B::COPY_DST,9*16);
    let bg=group(&d,&pipe,&[buf(0,&transport.acceleration),buf(1,&out_buf)]);
    let mut enc=d.create_command_encoder(&Default::default());
    {
        let mut pass=enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipe);pass.set_bind_group(0,&bg,&[]);pass.dispatch_workgroups(1,1,1);
    }
    enc.copy_buffer_to_buffer(&out_buf,0,&readback,0,9*16);
    q.submit([enc.finish()]);
    let slice=readback.slice(..);
    let done=std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag=done.clone();
    slice.map_async(w::MapMode::Read,move|r|{r.unwrap();flag.store(true,std::sync::atomic::Ordering::SeqCst);});
    while !done.load(std::sync::atomic::Ordering::SeqCst){let _=d.poll(w::PollType::Poll);std::thread::yield_now();}
    let raw=slice.get_mapped_range().unwrap();
    let floats:&[f32]=bytemuck::cast_slice(&raw);
    assert_eq!(&floats[0..4],&expected_node0.min,"preserved static/dynamic box node 0 min");
    assert_eq!(&floats[12..16],&rigid_plane.min,"preserved rigid plane row in [0..rigid::ROWS]");
    assert_eq!(&floats[24..36],&expected_traced0,"wrote new traced mesh root row at TRACE_BASE");
    drop(raw);
    readback.unmap();

    // A follow-up swap that fits inside the 1.5x grown capacity updates in-place with zero reallocation.
    let mut med_lib=crate::traced::Library::new(32_768);
    for k in 0..14u32{
        let mk=med_lib.model(&crate::traced::cube(vec3(0.4,0.6,0.9)),None).unwrap();
        assert!(med_lib.place(mk,Mat4::from_translation(vec3(k as f32*2.,1.,-6.)),Vec3::ONE,0.,2200+k));
    }
    let med_mesh=crate::traced::assemble(&[&med_lib],TRACE_BASE);
    assert!(med_mesh.rows.len()<=transport.traced.capacity);
    let rebind2=transport.install_traced(&d,&q,med_mesh);
    assert!(!rebind2,"swap fitting in 1.5x headroom must NOT reallocate acceleration");
    assert!(transport.traced.tree>0);

    // A map that arrives rewrites the rows of the models that use it, in both buffers.
    let mut lib=crate::traced::Library::new(32_768);
    for (k,slot) in [3,4,3,3,5].into_iter().enumerate(){
        let cube=crate::traced::cube(vec3(0.5,0.1+0.1*k as f32,0.5));
        let surface=|_|crate::traced::TriangleSurface{row:0,material_slot:Some(slot),emissive_slot:None,uvs:[[0.1,0.1],[0.9,0.1],[0.9,0.9]],
            base_albedo:Vec3::ONE,fallback_average:Vec3::splat(0.5),base_glow:Vec3::ZERO,fallback_emissive:Vec3::ONE,two_sided:false};
        let surfaces:Vec<_>=cube.iter().map(surface).collect();
        let m=lib.model_with_surfaces(&cube,&surfaces,None).unwrap();
        assert!(lib.place(m,Mat4::from_translation(vec3(k as f32*2.,1.,-6.)),Vec3::ONE,0.,2300+k as u32));
    }
    transport.install_traced(&d,&q,crate::traced::assemble(&[&lib],TRACE_BASE));
    if let Some(hw)=&transport.hardware{assert!(hw.build(&q))}
    let before=transport.traced.summary.model_rows.clone();
    let mut packet=b"MLV1".to_vec();
    for word in [3u32,256,32]{packet.extend(word.to_le_bytes())}
    for _ in 0..2{for level in 0..=8{packet.extend([200u8,40,90,255].repeat((256usize>>level).pow(2)))}}
    assert!(transport.ingest_material_albedo(&q,&packet));
    let mesh=&transport.traced.summary;
    let differs=|shape:usize|{let base=mesh.tree_capacity as usize;let (a,b)=mesh.shapes[shape];mesh.shape_slice(shape)!=&before[a-base..b-base]};
    assert_eq!([0,1,2,3,4].map(differs),[true,false,true,true,false]);
    let read=|source:&w::Buffer,first:usize,n:usize|->Vec<[f32;12]>{
        let module=d.create_shader_module(w::ShaderModuleDescriptor{label:None,source:w::ShaderSource::Wgsl(format!(
            "@group(0) @binding(0) var<storage,read> a:array<vec4f>;@group(0) @binding(1) var<storage,read_write> b:array<vec4f>;
            @compute @workgroup_size(1) fn copy(@builtin(global_invocation_id) i:vec3u){{b[i.x]=a[i.x+{}u];}}",first*3).into())});
        let pipe=d.create_compute_pipeline(&w::ComputePipelineDescriptor{label:None,layout:None,module:&module,entry_point:Some("copy"),compilation_options:Default::default(),cache:None});
        let (out,back)=(empty(&d,"rows",B::STORAGE|B::COPY_SRC,n*48),empty(&d,"rows read",B::MAP_READ|B::COPY_DST,n*48));
        let bg=group(&d,&pipe,&[buf(0,source),buf(1,&out)]);
        let mut e=d.create_command_encoder(&Default::default());
        {let mut pass=e.begin_compute_pass(&Default::default());pass.set_pipeline(&pipe);pass.set_bind_group(0,&bg,&[]);pass.dispatch_workgroups(n as u32*3,1,1);}
        e.copy_buffer_to_buffer(&out,0,&back,0,n as u64*48);
        q.submit([e.finish()]);
        back.map_async(w::MapMode::Read,..,|r|r.unwrap());
        d.poll(w::PollType::wait_indefinitely()).unwrap();
        bytemuck::cast_slice(&back.get_mapped_range(..).unwrap()).to_vec()
    };
    assert_eq!(read(&transport.acceleration,rigid::ROWS+mesh.tree_capacity as usize,mesh.model_rows.len()),mesh.model_rows);
    #[cfg(not(target_arch="wasm32"))]
    if let Some(hw)=&transport.hardware{
        let mut rows=Vec::new();
        for shape in 0..mesh.shapes.len(){
            let slice=mesh.shape_slice(shape);let mut j=0;
            while j<slice.len(){let n=slice[j][7]as usize;rows.extend_from_slice(&slice[j+1..j+1+n]);j+=1+n;}
        }
        let (buffer,first)=hw.triangle_rows();
        assert_eq!(read(buffer,first,rows.len()),rows);
    }
 }
}
