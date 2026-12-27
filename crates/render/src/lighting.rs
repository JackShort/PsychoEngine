use art::{*,scene::{BoxProxy,Radiance,Manifest},trace::boxes::{flatten,BoxTree,Model}};
use wgpu::{self as w,Buffer,BufferUsages as B};
use super::gpu::*;
use bytemuck::{Pod,Zeroable};
use serde_json::{json,Value};
use std::ops::Range;
use super::visual::boxes::News;
mod tiles;
pub(crate) mod clusters;
mod rigid;
mod field;
mod relief;
mod stands;
pub(crate) use relief::Cells;
#[cfg(test)]
mod visibility_tests;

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
    pub grid0:Vec4,pub grid1:Vec4,pub grid2:Vec4,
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
    /// Soft shadows of see-through pieces: rows to the share of the map and to the depth, then
    /// whether it is drawn, its edge and that of the clouds beside it in texels, and the least spread.
    pub haze_u:Vec4,pub haze_v:Vec4,pub haze_z:Vec4,pub haze_ctrl:Vec4,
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
    /// Probe grids: size of the wide one, then per level where cell 0 is
    /// stored (now, and the frame before in the high half), the frame
    /// before's origin with whether it left records, and the smooth centre.
    pub dims2:[u32;4],pub grid_shift:[[u32;4];3],pub grid_old:[Vec4;3],pub grid_reach:[Vec4;3],
    /// Origin x and z of the wide terrain samples and metres between them, and 1
    /// where both squares hold the ground of a streamed world with its colour.
    pub terrain_wide:Vec4,
    /// How far the origin of a streamed world has moved since the level opened, in metres. See `lens::settle`.
    pub origin:Vec4,
    /// Overflow local shadow book in `clusters`: [faces_word_offset, views_word_offset, active_views, 0].
    pub shadow_book:[u32;4],
    /// Where the grid of the air begins, in metres from the eye, now and in the frame before. It
    /// ends at `air_counts[2]`. Then nothing, and how near the closest lamp that lights the air
    /// comes to the eye. See `medium::Grid::setup`.
    pub air_reach:Vec4,
}
impl Default for Frame{
    fn default()->Self{Self::zeroed()}
}
pub(crate) fn frustum_planes(clip:Mat4)->Option<[Vec4;6]>{
    if clip==Mat4::ZERO{return None;}
    let (r0,r1,r2,r3)=(clip.row(0),clip.row(1),clip.row(2),clip.row(3));
    let norm=|p:Vec4|{
        let len=p.truncate().length();
        if len>1e-6{p/len}else{Vec4::ZERO}
    };
    Some([
        norm(r3+r0),
        norm(r3-r0),
        norm(r3+r1),
        norm(r3-r1),
        norm(r2),
        norm(r3-r2),
    ])
}
impl Frame{
    pub fn atmosphere(&mut self,env:&world::Environment,weather:&world::climate::Weather){
        self.storm=vec4(weather.snow,weather.lightning,
             weather.wetness.unwrap_or(self.weather.z),weather.snow_cover.unwrap_or(weather.snow));
        self.air_counts[0]=0;
        if let Some(s)=&env.atmosphere{
            let cap=self.air.len();
            let write_vol=|target:&mut AirCell,v:&world::climate::Volume,center:Vec3,density:f32|{
                target.center=center.extend(v.scale);
                target.radius=Vec3::from_array(v.radii).extend(density);
                target.albedo=Vec3::from_array(v.albedo).extend(v.erosion);
                target.style=[v.seed,(v.kind==world::climate::Medium::Mist) as u32,0,0];
            };
            if s.volumes.len()<=cap{
                for (target,v) in self.air.iter_mut().zip(&s.volumes){
                    write_vol(target,v,v.origin(self.eye.w),v.density);
                    self.air_counts[0]+=1;
                }
            }else{
                // Rank volumes into the 64-slot uniform window by camera containment,
                // frustum visibility, and angular radius * optical depth instead of
                // declaration-order truncation.
                let origin=self.origin.truncate();
                let eye_local=self.eye.truncate()-origin;
                let planes=frustum_planes(self.clip);
                let mut ranked:Vec<(usize,u8,f32,Vec3,f32)>=s.volumes.iter().enumerate().map(|(i,v)|{
                    let center=v.origin(self.eye.w);
                    let density=v.density.max(0.);
                    let radii=Vec3::from_array(v.radii);
                    let max_r=radii.max_element().max(0.1);
                    let rel=(eye_local-center)/radii.max(Vec3::splat(1e-3));
                    let inside=rel.length_squared()<=1.;
                    let in_frustum=inside||planes.is_none_or(|ps|{
                        let w=center+origin;
                        ps.iter().all(|p|p.truncate().dot(w)+p.w>=-max_r)
                    });
                    let dist=((eye_local-center).length()-max_r).max(0.);
                    let tier=if density<=0.{0}else if inside{3}else if in_frustum{2}else{1};
                    let score=if density<=0.{0.}else{(max_r/(dist+1.))*(density*max_r).min(4.)};
                    (i,tier,score,center,density)
                }).collect();
                let cmp=|a:&(usize,u8,f32,Vec3,f32),b:&(usize,u8,f32,Vec3,f32)|{
                    b.1.cmp(&a.1).then_with(||b.2.total_cmp(&a.2)).then_with(||a.0.cmp(&b.0))
                };
                ranked.select_nth_unstable_by(cap,cmp);
                ranked.truncate(cap);
                ranked.sort_unstable_by_key(|r|r.0);
                for (target,(i,_,_,center,density)) in self.air.iter_mut().zip(ranked){
                    write_vol(target,&s.volumes[i],center,density);
                    self.air_counts[0]+=1;
                }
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
/// `now` is the frame that drew last. A record keeps the frame it was traced in.
pub(crate) fn unpack_probes(bytes:&[u8],now:u32)->Vec<f32>{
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
        let rays=((meta>>1)&0x3FF)as f32;
        let age=(now.wrapping_sub(meta>>11)&0x1FF)as f32;
        let balance=(meta as i32>>20)as f32/2047.;
        let [r0,r1]=f16_pair(4);let [r2,zr]=f16_pair(5);
        let [x0,x1]=f16_pair(6);let [x2,zg]=f16_pair(7);
        let [y0,y1]=f16_pair(8);let [y2,zb]=f16_pair(9);
        let [p0,p1]=f16_pair(10);let [p2,m0]=f16_pair(11);
        let [m1,m2]=f16_pair(12);let [p20,p21]=f16_pair(13);
        let [p22,m20]=f16_pair(14);let [m21,m22]=f16_pair(15);
        out.extend_from_slice(&[
            r0,r1,r2,1.,
            x0,x1,x2,balance,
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
pub fn shadow_matrix(center:Vec3,sun:Vec3,width:f32,res:u32)->Mat4{
    crate::cascades::matrix(center,sun,width,res,118.)
}
/// Half-metre strips for finding a lamp in a long list. Hash collisions only
/// add candidates. Exact matching still decides whether to wake a probe.
struct LampStrips{last:[usize;256],prior:Vec<usize>}
impl LampStrips{
    fn new(n:usize)->Self{Self{last:[usize::MAX;256],prior:Vec::with_capacity(n)}}
    fn key(x:f32)->u8{(x*2.) as i32 as u8}
    fn push(&mut self,x:f32){
        let last=&mut self.last[Self::key(x)as usize];
        self.prior.push(std::mem::replace(last,self.prior.len()));
    }
    fn strip(&self,key:u8)->impl Iterator<Item=usize>+'_{
        let mut i=self.last[key as usize];
        std::iter::from_fn(move||{
            let next=*self.prior.get(i)?;
            Some(std::mem::replace(&mut i,next))
        })
    }
}
/// Lamps that only one of two lists has. A list in another order has the same.
/// Beside each lamp of `now` goes the one of `old` that it is the same as.
/// The third result splits the changed lamps into those that went and those that came.
fn apart<'a>(old:&'a [Radiance],now:&'a [Radiance],same:impl Fn(&Radiance,&Radiance)->bool)->(Vec<&'a Radiance>,Vec<Option<usize>>,usize){
    let mut left=vec![true;old.len()];
    let index=old.len()>=96&&old.iter().all(|l|l.pos_radius[0].is_finite());
    let mut strips=None;
    // Lamps that came or went shift all those behind them by as much.
    let mut offset=0isize;
    let found=now.iter().enumerate().map(|(i,l)|{
        let near=i.wrapping_add_signed(offset);
        let k=if old.get(near).is_some_and(|o|same(o,l)){Some(near)}
        else if index&&l.pos_radius[0].is_finite(){
            let all=strips.get_or_insert_with(||{
                let mut all=LampStrips::new(old.len());
                // A shared dispatch list can contain hundreds of identical
                // blank slots. Keep their original indices for the near-row
                // test, but only the first copy can win a fallback search.
                for o in old{
                    let x=o.pos_radius[0];
                    let prev=all.last[LampStrips::key(x)as usize];
                    if prev!=usize::MAX&&*o==old[prev]{all.prior.push(usize::MAX);}
                    else{all.push(x);}
                }
                all
            });
            // Both equality and alike require positions within 5 cm. The
            // first match in the original list wins even across a boundary.
            let b=LampStrips::key(l.pos_radius[0]);
            [b.wrapping_sub(1),b,b.wrapping_add(1)].into_iter()
                .flat_map(|key|all.strip(key)).filter(|&k|same(&old[k],l)).min()
        }else{old.iter().position(|o|same(o,l))};
        if let Some(k)=k{offset=k as isize-i as isize;left[k]=false;}
        k
    }).collect::<Vec<_>>();
    let gone=old.iter().zip(&left).filter(|(_,left)|**left).map(|v|v.0);
    let came=now.iter().zip(&found).filter(|(_,k)|k.is_none()).map(|v|v.0);
    let mut lamps=gone.filter(|l|l.color_watts[3]!=0.).collect::<Vec<_>>();
    let leaving=lamps.len();
    lamps.extend(came.filter(|l|l.color_watts[3]!=0.));
    (lamps,found,leaving)
}
/// Whether nobody would see bounced light change from one lamp to the other.
fn alike(a:&Radiance,b:&Radiance)->bool{same_light(a,b,0.03)}
/// Whether two lamps shine from one place the same way, up to a part of their light.
fn same_light(a:&Radiance,b:&Radiance,part:f32)->bool{
    let (p,q)=(Vec4::from_array(a.pos_radius),Vec4::from_array(b.pos_radius));
    let light=|r:&Radiance|{let c=Vec4::from_array(r.color_watts);c.truncate()*c.w};
    if p.distance_squared(q)>=0.0025{return false}
    let (c,d)=(light(a),light(b));
    (c-d).abs().max_element()<=part*c.max_element().max(d.max_element())
        &&Vec4::from_array(a.direction).distance_squared(Vec4::from_array(b.direction))<1e-4
        &&Vec4::from_array(a.cone).distance_squared(Vec4::from_array(b.cone))<1e-4
}
/// Metres past a lamp's own reach where its bounced light still matters, per level.
const LAMP_BOUNCE:[f32;3]=[9.,6.,20.];
/// The most that a lamp in one place may change for the probes to follow without starting again.
/// So few rays as a restart takes would show more than such a step.
const LAMP_FADE:f32=0.25;
fn bright_positions(hot:&mut Vec<Vec4>,lights:&[Radiance],changed:&[&Radiance]){
    hot.clear();
    let mut strips=LampStrips::new(lights.len()+changed.len());
    for lamp in lights.iter().chain(changed.iter().copied()){
        let p=Vec4::from_array(lamp.pos_radius);
        let c=Vec4::from_array(lamp.color_watts);
        if c.truncate().max_element()*c.w>28.&&!strips.strip(LampStrips::key(p.x)).any(|i|hot[i]==p){
            strips.push(p.x);
            hot.push(p);
        }
    }
}
// A substantial change of local incident light warrants immediate samples.
// Measure the difference for a fade, so a bright steady lamp or its slight
// flicker cannot repeatedly jump ahead of the rest of the scene.
const FLASH_STEP:f32=96.;
fn wake_lamps(field:&mut field::Field,lamps:&[&Radiance],leaving:usize){
    // Pair only nearby lamps. Use metre-wide strips for this half-metre
    // test so a rounded distance at a strip boundary cannot lose a pair.
    // The unindexed path handles small lists and nonfinite inputs.
    let strips=(lamps.len()>=32&&lamps.iter().all(|l|l.pos_radius[0].is_finite())).then(||{
        let mut index=LampStrips::new(lamps.len());
        for l in lamps{index.push(0.5*l.pos_radius[0]);}
        index
    });
    let mut done=Vec::with_capacity(lamps.len());
    let strength=|l:&Radiance|{let c=Vec4::from_array(l.color_watts);c.truncate()*c.w};
    for (i,lamp) in lamps.iter().enumerate(){
        let src=Vec4::from_array(lamp.pos_radius);
        let power=strength(lamp);
        let mut flash=power.max_element()>=FLASH_STEP;
        let mut samples=field::CHANGED;
        let mut previous=u8::MAX;
        let mut visit=|k:usize|{
            if k==i{return false}
            let l=lamps[k];
            let p=Vec4::from_array(l.pos_radius);
            if k<i&&src==p{previous=previous.min(done[k]);}
            let d=src.distance_squared(p);
            if d>0.25{return false}
            let fade=d<0.0025&&same_light(l,lamp,LAMP_FADE);
            if fade{samples=field::DRIFT;}
            // Ordinary flame sway still wakes the grid. Reserve the urgent
            // slots for actual steps, comparing only old against new lamps.
            if flash&&(k<leaving)!=(i<leaving)
                &&(fade||(lamp.pos_radius[3]==l.pos_radius[3]&&lamp.direction==l.direction
                    &&lamp.cone==l.cone&&lamp.color_watts[..3]==l.color_watts[..3]))
                &&(power-strength(l)).abs().max_element()<FLASH_STEP{
                flash=false;
            }
            !flash&&samples==field::DRIFT&&previous<=samples
        };
        if let Some(index)=&strips{
            let b=LampStrips::key(0.5*src.x);
            for strip in [b,b.wrapping_sub(1),b.wrapping_add(1)]{
                if index.strip(strip).any(&mut visit){break}
            }
        }else{(0..lamps.len()).any(visit);}
        if flash{field.flash(src.truncate());}
        // A lamp that fades is here as it was and as it is. Its probes wake once.
        done.push(samples);
        if previous<=samples{continue}
        let p=src.truncate();
        for (k,bounce) in LAMP_BOUNCE.into_iter().enumerate(){field.wake(k,p,p,src.w+bounce,samples)}
    }
}
/// Wide wakes of one grid in a frame above which they become one.
const REGIONS:usize=8;
/// Restart the probes near boxes that came, went or moved. A person changes
/// the light within a step. A large object also changes what a room or a
/// street receives, and the ground its shadow falls on. Many of those wake
/// nearly every probe around them, so then one region around them all does.
fn wake_boxes(field:&mut field::Field,boxes:&[[Vec3;2]],[near,around]:[u8;2],sun:Vec3,floor:impl Fn(f32,f32)->f32){
    let mut regions:[Vec<(Vec3,Vec3,f32)>;3]=Default::default();
    for &[lo,hi] in boxes{
        let half=(hi-lo).length()*0.5;
        let across=|f:&field::Field,k:usize|f.levels[k].step.x;
        for (k,least) in [0.4,0.,2.].into_iter().enumerate(){
            if half>=least{let m=across(field,k);field.wake(k,lo,hi,m,near);}
        }
        if half<1.2{continue}
        let mut far=|k:usize,lo,hi,m|if field.reaches(k,lo,hi,m){regions[k].push((lo,hi,m))};
        far(1,lo,hi,12.);
        far(0,lo,hi,4.*half+10.);
        if half>4.{far(2,lo,hi,2.*half+across(field,2));}
        if sun.y>0.05{
            let c=(lo+hi)*0.5;
            let length=((c.y-floor(c.x,c.z))/sun.y).clamp(0.,60.);
            let steps=(length/half.max(2.)).ceil().min(8.);
            for i in 1..=steps as u32{
                let p=c-sun*length*i as f32/steps;
                for k in 0..2{far(k,p,p,half+across(field,k));}
            }
        }
    }
    for (k,list) in regions.iter().enumerate(){
        if list.len()>REGIONS{
            let (lo,hi)=list.iter().fold((Vec3::MAX,Vec3::MIN),|(a,b),&(lo,hi,m)|(a.min(lo-m),b.max(hi+m)));
            field.wake(k,lo,hi,0.,around);
        }else{for &(lo,hi,m) in list{field.wake(k,lo,hi,m,around);}}
    }
}
/// Samples that probes go back to beside a box and farther off, when it comes,
/// goes, jumps or stops, and while it moves.
const PLACED:[u8;2]=[field::NEAR,field::AROUND];
const MOVING:[u8;2]=[field::BESIDE,field::PASSING];
/// Boxes on the move, with the frames since their last step.
#[derive(Default)]
struct Going(Vec<(usize,u8)>);
impl Going{
    /// Frames without a step after which a box has stopped. A slow one does
    /// not take a step that counts in every frame.
    const STOP:u8=8;
    /// `steps` are the boxes that moved a short way, in order. `now` gives a
    /// box's index in this frame, if it is still there and did not jump.
    /// Answers with those that stopped.
    fn step(&mut self,steps:&[usize],now:impl Fn(usize)->Option<usize>)->Vec<usize>{
        let mut stopped=vec![];
        let before=std::mem::replace(&mut self.0,steps.iter().map(|i|(*i,0)).collect());
        for (k,still) in before{
            let Some(i)=now(k) else{continue};
            if steps.binary_search(&i).is_ok(){continue}
            if still+1>=Self::STOP{stopped.push(i)}else{self.0.push((i,still+1))}
        }
        stopped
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
/// Minimum dynamic box proxies always reserved for moving actors/visuals so
/// dense static scenery never starves moving-actor GI to zero.
pub const MIN_DYNAMIC_PROXIES:usize=2_048;
/// Maximum static proxies admitted into the static prefix of the occluder
/// partition while preserving at least `MIN_DYNAMIC_PROXIES * 2` dynamic rows.
const MAX_STATIC_PROXIES:usize=(rigid::ROWS-MIN_DYNAMIC_PROXIES*2)/2;
/// Models stand in the bounce light as several boxes a piece until there are
/// this many. What is left of the budget takes the others, with one box each.
pub(crate) const SPLIT_PROXIES:usize=40_960;
/// Dynamic proxy budget available to `Visuals::update` given static proxy
/// count and per-frame extra boxes. Never drops below `MIN_DYNAMIC_PROXIES`.
pub fn dynamic_proxy_budget(static_proxies:usize,extra_boxes:usize)->usize{
    let static_rows=if static_proxies==0{
        0
    }else{
        static_proxies
            .saturating_mul(2)
            .saturating_sub(1)
            .min(rigid::ROWS-MIN_DYNAMIC_PROXIES*2)
    };
    let avail_proxies=(rigid::ROWS.saturating_sub(static_rows)+1)/2;
    avail_proxies.saturating_sub(extra_boxes).max(MIN_DYNAMIC_PROXIES)
}
/// Select up to `limit` highest-priority box proxies around `focus` by solid
/// angle (radius / distance) and emission boost, returning kept indices in
/// ascending original order for deterministic BVH construction and diffing.
fn prioritize_proxies(proxies:&[BoxProxy],focus:Vec3,limit:usize)->Vec<usize>{
    if limit==0||proxies.is_empty(){return Vec::new();}
    if proxies.len()<=limit{return (0..proxies.len()).collect();}
    let mut ranked:Vec<(usize,f32)>=proxies.iter().enumerate().map(|(i,p)|{
        let lo=Vec3::from_slice(&p.min);
        let hi=Vec3::from_slice(&p.max);
        let center=(lo+hi)*0.5;
        let half=(hi-lo).abs()*0.5;
        let outside=((focus-center).abs()-half).max(Vec3::ZERO);
        let dist=outside.length();
        let radius=half.length().max(0.05);
        let emit=p.max[3].max(-1.-p.max[3]).max(0.);
        let score=(radius/(dist+0.5))*(1.+emit.min(16.)*0.25);
        (i,if score.is_finite(){score}else{0.})
    }).collect();
    ranked.select_nth_unstable_by(limit,|a,b|b.1.total_cmp(&a.1).then_with(||a.0.cmp(&b.0)));
    ranked.truncate(limit);
    let mut out:Vec<usize>=ranked.into_iter().map(|r|r.0).collect();
    out.sort_unstable();
    out
}
/// The moving boxes that are traced, when there are more of them than rows.
#[derive(Default)]
struct Chosen{
    all:bool,
    kept:Vec<usize>,
    /// Place of each box among the traced ones now and in the frame before,
    /// `NONE` for one left out. Empty if all of them are in.
    place:Vec<u32>,before:Vec<u32>,
    focus:Vec3,limit:usize,
}
impl Chosen{
    const NONE:u32=u32::MAX;
    /// Metres that the focus moves before the boxes are ranked again. The rows are
    /// for thousands of boxes, so the ones that would change places are far or tiny.
    const STEP:f32=4.;
    fn follow(&mut self,list:&[BoxProxy],focus:Vec3,limit:usize){
        self.all=list.len()<=limit;
        if self.all{self.kept.clear();self.place.clear();return}
        if self.place.len()==list.len()&&self.limit==limit&&self.focus.distance(focus)<=Self::STEP{return}
        self.kept=prioritize_proxies(list,focus,limit);
        self.place.clear();self.place.resize(list.len(),Self::NONE);
        for (to,from) in self.kept.iter().enumerate(){self.place[*from]=to as u32}
        (self.focus,self.limit)=(focus,limit);
    }
    fn pick(&self,list:&[BoxProxy])->Vec<BoxProxy>{
        if self.all{list.to_vec()}else{self.kept.iter().map(|i|list[*i]).collect()}
    }
    fn at(place:&[u32],i:usize)->Option<usize>{
        if place.is_empty(){Some(i)}else{place.get(i).filter(|v|**v!=Self::NONE).map(|v|*v as usize)}
    }
    fn place(&self,i:usize)->Option<usize>{Self::at(&self.place,i)}
    /// Its place in the frame before and in this one, if it is traced in both.
    fn both(&self,i:usize)->Option<(usize,usize)>{Self::at(&self.before,i).zip(self.place(i))}
    fn any(&self,i:usize)->bool{self.place(i).is_some()||Self::at(&self.before,i).is_some()}
    /// Rank the boxes in the next `follow`, however near the last focus was.
    fn forget(&mut self){self.place.clear()}
    /// The end of a frame.
    fn keep(&mut self){self.before.clone_from(&self.place)}
}
/// The owners of boxes, which are the runs of the same tag.
/// The tree of boxes and what it is made of, while a spare thread has them.
struct Growing{
    tree:BoxTree,nodes:Vec<BoxProxy>,statics:Vec<BoxProxy>,boxes:Vec<BoxProxy>,
    /// The rows that changed.
    written:Vec<std::ops::Range<usize>>,
    /// How many rows there were, without and with those of the planes.
    had:[usize;2],
}
fn owners(boxes:&[BoxProxy])->Vec<Model>{
    boxes.chunk_by(|a,b|a.min[3]==b.min[3]).map(|v|Model{key:v[0].min[3]as i32 as u32,boxes:v.len()as u32}).collect()
}
/// Keep the last position that woke the probes until motion adds up to another wake.
/// On insertion or removal the common prefix can stay put. Slide the shared tail
/// before filling the gap so overlapping moves keep the previous positions too.
fn remember(seen:&mut Vec<BoxProxy>,raw:&[BoxProxy],head:usize,tail:usize,moved:&[(usize,usize)]){
    let (old,now)=(seen.len(),raw.len());
    if old!=now{
        if old<now{seen.extend_from_slice(&raw[old..]);}
        seen.copy_within(old-tail..old,now-tail);
        seen.truncate(now);
        let end=old.min(now-tail);
        seen[head..end].copy_from_slice(&raw[head..end]);
    }
    for &(_,i) in moved{seen[i]=raw[i];}
}
/// The boxes that only one of two lists has. Things that come and go at several
/// places of a list leave everything between them as it was.
fn came_or_went(old:&[BoxProxy],now:&[BoxProxy])->Vec<BoxProxy>{
    if old.is_empty()||now.is_empty(){return [old,now].concat()}
    let key=|b:&BoxProxy|bytemuck::cast::<BoxProxy,[u32;12]>(*b);
    // Changes at opposite ends can enclose a whole city. When the owners are
    // ordered, omit complete identical runs before counting. No other run
    // can hold the same box, so duplicate counts and result order stay exact.
    let owner=|b:&BoxProxy|b.min[3].to_bits();
    let together=|a:&BoxProxy,b:&BoxProxy|owner(a)==owner(b);
    let (mut before,mut after)=(Vec::new(),Vec::new());
    let (old,now)=if old.len().min(now.len())>=512&&old.is_sorted_by_key(owner)&&now.is_sorted_by_key(owner){
        let mut a=old.chunk_by(together).peekable();
        let mut b=now.chunk_by(together).peekable();
        while let (Some(x),Some(y))=(a.peek(),b.peek()){
            let order=owner(&x[0]).cmp(&owner(&y[0]));
            let same=order.is_eq()&&x.len()==y.len()&&x.iter().zip(*y).all(|(a,b)|rigid::identical(a,b));
            if !order.is_gt(){if !same{before.extend_from_slice(x)}a.next();}
            if !order.is_lt(){if !same{after.extend_from_slice(y)}b.next();}
        }
        for block in a{before.extend_from_slice(block)}
        for block in b{after.extend_from_slice(block)}
        (&before[..],&after[..])
    }else{(old,now)};
    let mut left=std::collections::HashMap::<_,isize>::with_capacity(old.len());
    for b in old{*left.entry(key(b)).or_default()+=1}
    let mut out=vec![];
    for b in now{
        match left.get_mut(&key(b)){Some(n) if *n>0=>*n-=1,_=>out.push(*b)}
    }
    for b in old{
        let n=left.get_mut(&key(b)).unwrap();
        if *n>0{*n-=1;out.push(*b)}
    }
    out
}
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
/// Quiet frames before the reflection volumes rest, and how often one of them
/// is then traced.
const REFLECTION_SETTLE:u32=120;
const REFLECTION_REST:u32=16;
const GLOW:u32=30;
/// More boxes than this that come and go at once are a change of scene.
const CROWD:usize=200;
/// What lights the whole field, each value with the smallest change that
/// matters. Colours count relative to themselves, so dusk is as smooth as noon.
fn drift(f:&Frame)->Vec<(f32,f32)>{
    let mut out=Vec::with_capacity(96);
    let color=|out:&mut Vec<(f32,f32)>,v:Vec4,n:usize|{
        let least=0.01*v.truncate().abs().max_element().max(0.02);
        out.extend(v.to_array()[..n].iter().map(|x|(*x,least)));
    };
    out.extend(f.sun.truncate().to_array().map(|v|(v,0.002)));
    out.push((f.sun.w,0.01*f.sun.w.abs().max(0.02)));
    color(&mut out,f.direct,3);color(&mut out,f.zenith,3);color(&mut out,f.land,3);
    out.extend([(f.weather.y,0.01),(f.weather.z,0.01),(f.weather.w,0.05),(f.sky.x,0.1),(f.sky.y,0.002),(f.sky.z,0.01*f.sky.z.abs().max(0.02)),(f.sky.w,0.1)]);
    out.extend(f.storm.to_array().map(|v|(v,0.01)));
    for v in f.ground_albedo{color(&mut out,v,3)}
    let sky=0.01*f.sky_diffuse[0].truncate().abs().max_element().max(0.02);
    for v in f.sky_diffuse{out.extend(v.truncate().to_array().map(|x|(x,sky)))}
    out.extend(f.cloud_shape.to_array().map(|v|(v,0.01)));
    out.extend([(f.cloud_ctrl[0]as f32,0.1),(f.cloud_ctrl[1]as f32,0.1),(f.cloud_light.z,0.01)]);
    out
}
/// Whether the light of the whole scene is another one than in the last frame.
/// A clock changes the sky a little in every frame, which is up to `drift`.
pub(crate) fn jumped(f:&Frame,last:&Frame)->bool{
    let apart=|a:Vec4,b:Vec4,by:f32|(a-b).abs().max_element()>by;
    let switches=|f:&Frame|[f.cloud_ctrl[0],f.cloud_ctrl[1],f.cloud_ctrl[3]&2];
    f.air.iter().zip(&last.air).any(|(a,b)|(a.radius.w-b.radius.w).abs()>0.035)
        ||apart(f.sun,last.sun,0.012)||apart(f.direct,last.direct,0.02)
        ||apart(f.weather-Vec4::W*(f.origin.y-last.origin.y),last.weather,0.12)
        ||apart(f.cloud_shape,last.cloud_shape,0.04)||switches(f)!=switches(last)
        ||apart(f.sky,last.sky,0.015)||apart(f.zenith,last.zenith,0.015)
}
/// Metres that the wind has carried the clouds, whose shadows then fall elsewhere.
fn cloud_travel(f:&Frame)->Vec2{
    if f.cloud_ctrl[0]==0||f.cloud_ctrl[1]==0{return Vec2::ZERO}
    vec2(f.cloud_motion.x,f.cloud_motion.y)*f.weather.x*f.eye.w
}
/// Cloud shadows that jump farther than this in a frame lie on other ground.
const LEAP:f32=80.;
/// Threads that share one probe's rays in update_probes (probes.wgsl).
pub const PROBE_LANES:u32=16;
pub struct Transport{
 rigid:rigid::Records,pub traced:Traced,
 /// Records of every probe: those the frame reads, and those the update
 /// writes, which `publish` copies over the first.
 field:field::Field,relief:relief::Relief,
 /// On the compact profile, which casts no rays.
 stands:Option<stands::Stands>,
 /// The ground of a streamed world, which has no terrain of its own.
 pub(crate) cells:Option<Cells>,drift:field::Drift,pub count:usize,pub buffers:[Buffer;2],
 /// Set when a frame could not run its update, so its list has to come again.
 pub skipped:std::sync::atomic::AtomicBool,
 /// Origin of a streamed world in the last update, and the pass that moves
 /// the records along with it, with this frame's move.
 origin:Vec3,carry:(w::ComputePipeline,w::BindGroup,Buffer),carried:bool,
 /// Frames since anything woke a probe, which decides when reflections rest.
 quiet:u32,
 /// Where the wind has carried the cloud shadows.
 clouds:Vec2,
 reach_tables:Option<usize>,
 /// Frames left of the extra rays around a lamp that went out.
 glow:u32,
 /// What the owner of the moving boxes knows of them, for the next `update`.
 pub(crate) news:News,
 /// The turn of the last news and how many boxes there were with it.
 heard:(u32,usize),
 seen:Vec<BoxProxy>,chosen:Chosen,going:Going,seen_lamps:Vec<Radiance>,pub acceleration:Buffer,
 pub lights:Buffer,pub tiles:Buffer,pub cluster_words:Buffer,pub clusters:clusters::Clusters,pub layout:clusters::Layout,pub cluster_focus:[f32;3],pub changes:Buffer,
 pub statics:Vec<BoxProxy>,statics_all:Vec<BoxProxy>,statics_focus:Vec3,pub nodes:Vec<BoxProxy>,tree:BoxTree,growing:Option<world::parallel::Errand<Growing>>,pub bright:Vec<Radiance>,pub last:Vec<BoxProxy>,
 pub hot:Vec<Vec4>,pub compact:bool,pub changed:u32,pub rays:u32,pub coverage:tiles::Coverage,
 pub tile_origin:[f32;2],pub bytes:usize,
 pub reflection_map:Image,pub reflection_write:w::TextureView,baked_reflections:Option<w::TextureView>,all_probes:Vec<world::reflections::ReflectionProbe>,probes:Vec<world::reflections::ReflectionProbe>,active_probe_indices:Vec<usize>,dirty_probe_slots:Vec<u32>,probe_capacity:usize,probe_cursor:u32,probe_initialized:bool,pub reflection_rays:u32,
 water_field:Option<Box<dyn world::plugin::services::WaterField>>,
 /// The traced rows as ray-query structures, where the device traces in hardware.
 #[cfg(not(target_arch="wasm32"))]pub hardware:Option<crate::ray_query::Scene>,
}
impl Transport{
 /// `mesh` holds the traced rows from row `rigid::ROWS`. See traced.rs.
 #[cfg(test)]
 pub fn new(d:&w::Device,manifest:&Manifest,compact:bool,t:&world::Terrain,env:&world::Environment,mesh:crate::traced::Mesh)->Self{
   Self::new_with_water(d,manifest,compact,t,env,None,mesh)
 }
 /// Construct `Transport` using a plugin-supplied static `WaterField` for GI terrain sand fraction.
 pub fn new_with_water(d:&w::Device,manifest:&Manifest,compact:bool,t:&world::Terrain,env:&world::Environment,water_field:Option<Box<dyn world::plugin::services::WaterField>>,mesh:crate::traced::Mesh)->Self{
   let tier=if compact{crate::tier::Tier::Compact}else{crate::tier::Tier::Standard};
   Self::new_for_tier(d,manifest,tier,t,env,water_field,mesh)
 }
 /// Make room for the tables of the lamps in cells that are not live, if this game
 /// streams cells. Before anything binds the light list.
 pub fn with_reach_tables(mut self,d:&w::Device,project:&world::Project)->Self{
   if world::levels::config(project).is_some_and(|c|c.cells.as_ref().is_some_and(|c|c.stream.is_some())){
       let before=self.cluster_words.size();
       self.reach_tables=Some(before as usize/4);
       self.cluster_words=empty(d,"light clusters",B::STORAGE|B::COPY_DST,before as usize+crate::lamps::reach::MOST*crate::lamps::reach::WORDS*4);
       self.bytes+=(self.cluster_words.size()-before)as usize;
       self.relief.forget();
       if let Some(s)=&mut self.stands{s.forget()}
   }
   self
 }
 /// The first word of those tables in the light list.
 pub fn reach_tables(&self)->Option<usize>{self.reach_tables}
 /// Construct `Transport` with tier-aware reflection probe resolution (8 px Mobile/Compact,
 /// 18 px Standard, 64 px High/Ultra).
 pub fn new_for_tier(d:&w::Device,manifest:&Manifest,tier:crate::tier::Tier,t:&world::Terrain,env:&world::Environment,water_field:Option<Box<dyn world::plugin::services::WaterField>>,mut mesh:crate::traced::Mesh)->Self{
   let compact=tier.compact();
   let world_tier=match tier{
       crate::tier::Tier::Mobile=>world::RenderTier::Mobile,
       crate::tier::Tier::Compact=>world::RenderTier::Compact,
       crate::tier::Tier::Standard=>world::RenderTier::Standard,
       crate::tier::Tier::High=>world::RenderTier::High,
       crate::tier::Tier::Ultra=>world::RenderTier::Ultra,
   };
   let water_y=env.water_y;
   let probe_capacity=(d.limits().max_texture_array_layers as usize/6).clamp(1,world::reflections::MAX_PROBES);
   let all_probes=env.reflection_probes.clone();
   let active_probe_indices=world::reflections::select_nearest(&all_probes,Vec3::ZERO,probe_capacity);
   let probes:Vec<_>=active_probe_indices.iter().map(|&i|all_probes[i].clone()).collect();
   // The compute producer writes six 2D array slices per probe while the forward
   // pass reads the exact same texture as a hardware-filtered cubemap array.
   let side=if probes.is_empty(){1}else{world::reflections::resolution_for_tier(world_tier)};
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
   let field=field::Field::new(compact);
   let count=field.count();
   let (relief,terrain)=relief::Relief::new(relief::Ground{terrain:t,water_y,water:water_field.as_deref(),cells:None});
   let common=B::STORAGE|B::COPY_DST;
   let size=count*PROBE_SIZE;
   let buffers=[empty(d,"irradiance",common|B::COPY_SRC,size),empty(d,"updated irradiance",common|B::COPY_SRC,size)];
   let acceleration=if mesh.rows.is_empty(){empty(d,"occluder hierarchy",common,rigid::ROWS*48)}else{
       let mut rows=vec![[0f32;12];rigid::ROWS];
       rows.extend_from_slice(&mesh.rows);
       upload(d,"occluder hierarchy and traced geometry",common,&rows)
   };
   #[cfg(not(target_arch="wasm32"))]
   let hardware=crate::ray_query::enabled(d).then(||crate::ray_query::Scene::new(d,mesh.rows.len(),&mesh));
   let traced=Traced{capacity:mesh.rows.len(),rows:mesh.rows.len(),tree:mesh.tree,albedo_cache:Default::default(),tlas_refits:0,reason:None,active:false,dirty:false,summary:{mesh.rows=vec![];mesh}};
   let lights=empty(d,"local lights",common|B::UNIFORM,clusters::MAX_LAMPS*std::mem::size_of::<Radiance>());
   // Decals keep their grid, rows, and relief links after the light clusters,
   // followed by the overflow local shadow book for lamps 256..1024 and views 512..2048,
   // and by the ground around the camera and what stands on it.
   let mut words=vec![0f32;relief::FIRST];
   words.extend(terrain);
   if compact{words.resize(stands::FIRST+stands::WORDS,0.)}
   let cluster_words=upload(d,"light clusters",common,&words);
   let tiles=empty(d,"world light assignment",common|B::UNIFORM,16*16*32);
   let changes=empty(d,"probes to update",common,count*4);
   let bytes=reflection_map.bytes+size*2+[&acceleration,&lights,&tiles,&cluster_words,&changes].iter().map(|b|b.size()as usize).sum::<usize>();
   let covered_statics=cover(&manifest.proxies,&traced.summary.covered);
   let (statics,statics_all)=if covered_statics.len()<=MAX_STATIC_PROXIES{
       let mut statics=Vec::new();
       flatten(&mut statics,&covered_statics,0);
       (statics,Vec::new())
   }else{
       let kept=prioritize_proxies(&covered_statics,Vec3::ZERO,MAX_STATIC_PROXIES);
       let subset:Vec<BoxProxy>=kept.into_iter().map(|i|covered_statics[i]).collect();
       let mut statics=Vec::new();
       flatten(&mut statics,&subset,0);
       (statics,covered_statics)
   };
   let carry={
       let pipeline=cs(d,&module(d,"moved origin",world::wgsl!("shaders/probe_carry.wgsl").into()),"carry_probes");
       let by=empty(d,"moved origin",B::UNIFORM|B::COPY_DST,16);
       let bind=group(d,&pipeline,&[buf(0,&buffers[0]),buf(1,&buffers[1]),buf(2,&by)]);
       (pipeline,bind,by)
   };
   Self{origin:Vec3::ZERO,carry,carried:false,baked_reflections:None,rigid:rigid::Records::default(),going:Going::default(),chosen:Chosen::default(),traced,all_probes,probes,active_probe_indices,dirty_probe_slots:Vec::new(),probe_capacity,probe_cursor:0,probe_initialized:false,reflection_map,reflection_write,reflection_rays:0,water_field,field,stands:compact.then(stands::Stands::new),relief,cells:None,drift:Default::default(),skipped:false.into(),quiet:0,clouds:Vec2::ZERO,reach_tables:None,glow:0,news:Default::default(),heard:(0,0),seen:vec![],seen_lamps:vec![],count,buffers,acceleration,lights,tiles,cluster_words,clusters:clusters::Clusters::default(),layout:clusters::Layout::new(compact,true),cluster_focus:[0.;3],changes,statics,statics_all,statics_focus:Vec3::ZERO,
       nodes:Vec::with_capacity(2048),tree:BoxTree::default(),growing:None,bright:vec![],last:vec![],hot:vec![],compact,
       changed:0,rays:0,coverage:tiles::Coverage::default(),tile_origin:[0.,0.],bytes,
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
 pub fn refit_traced(&mut self,q:&dyn crate::post::Mail,updates:&[crate::traced::DynamicUpdate]){
    if updates.is_empty()||self.traced.rows==0||self.traced.reason.is_some(){return}
    let Some(top)=self.traced.summary.refit_instances(TRACE_BASE,updates) else {return};
    if !top.is_empty()&&top.len()<=self.traced.capacity{
        q.write_late(&self.acceleration,(rigid::ROWS*48)as u64,bytemuck::cast_slice(top));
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
 pub fn assign(&mut self,q:&dyn crate::post::Mail,lights:&[Radiance]){
    let lights=&lights[..lights.len().min(clusters::MAX_LAMPS)];
    // GPU extensions keep the fixed grid over the first 64 rows.
    self.coverage=tiles::Coverage::default();
    let mut cells=[[0u32;8];256];
    for (i,l) in lights.iter().take(clusters::TILE_LAMPS).enumerate(){
       if l.color_watts[3]!=0.{self.coverage.insert_at(&mut cells,i,l.pos_radius,self.tile_origin)}
    }
    q.write(&self.tiles,0,bytemuck::cast_slice(&cells));
    let reach:Vec<[f32;4]>=lights.iter().map(|l|{let [x,y,z,r]=l.pos_radius;[x,y,z,if l.color_watts[3]!=0.{r}else{0.}]}).collect();
    let powers:Vec<f32>=lights.iter().map(clusters::light_power).collect();
    let y_slices=self.layout.height_slices();
    self.clusters.build_3d_weighted(self.layout,self.cluster_focus,y_slices,&reach,&powers);
    q.write_late(&self.cluster_words,0,bytemuck::cast_slice(&self.clusters.words));
    // Clear stale records when the list shrinks. A gpu.scene reader is
    // authorized for this presentation, not a tail from an earlier frame.
    let prior=self.bright.len();
    self.bright.clear();
    self.bright.extend_from_slice(lights);
    if prior>lights.len(){self.bright.resize(prior,Radiance::default());}
    if !self.bright.is_empty(){q.write_late(&self.lights,0,bytemuck::cast_slice(&self.bright))}
    self.bright.truncate(lights.len());
 }
 /// Take over where the boxes are now, for what particles hit between two pictures. The light
 /// waits for the next one.
 #[allow(clippy::too_many_arguments)]
 pub fn follow_boxes(&mut self,q:&w::Queue,f:&mut Frame,focus:Vec3,t:&world::Terrain,water_y:f32,actors:&[BoxProxy],extra:&[BoxProxy],planes:&[(usize,BoxProxy)]){
    f.settings[3]=2;
    let (lights,traced,skipped)=(self.bright.clone(),self.traced.active,*self.skipped.get_mut());
    self.update(q,f,focus,t,water_y,actors,extra,&lights,false,0,(0,planes),traced);
    *self.skipped.get_mut()=skipped;
 }
 /// What reflection volumes show: the live pictures, or those of a bake.
 pub fn reflections(&self)->&w::TextureView{self.baked_reflections.as_ref().unwrap_or(&self.reflection_map.view)}
 pub fn volumes(&self)->&[world::reflections::ReflectionProbe]{&self.all_probes}
 /// Returns whether bindings must follow. The live pictures start afresh.
 pub fn show_baked(&mut self,view:Option<w::TextureView>)->bool{
    if view.is_some()==self.baked_reflections.is_some(){return false}
    self.baked_reflections=view;
    self.probe_initialized=false;
    true
 }
 #[allow(clippy::too_many_arguments)]
 pub fn update(&mut self,q:&dyn crate::post::Mail,f:&mut Frame,focus:Vec3,t:&world::Terrain,water_y:f32,actors:&[BoxProxy],extra:&[BoxProxy],lights:&[Radiance],invalidate:bool,high_rays:u32,planes:(usize,&[(usize,BoxProxy)]),traced:bool){
    self.begin(q,f,focus,None,t,water_y,actors,extra,lights,invalidate,high_rays,planes,traced);
    self.settle(q);
 }
 /// `update`, but for what `settle` does.
 #[allow(clippy::too_many_arguments)]
 pub(crate) fn begin(&mut self,q:&dyn crate::post::Mail,f:&mut Frame,focus:Vec3,receiver:Option<Vec3>,t:&world::Terrain,water_y:f32,actors:&[BoxProxy],extra:&[BoxProxy],lights:&[Radiance],invalidate:bool,high_rays:u32,(offset,planes):(usize,&[(usize,BoxProxy)]),traced:bool){
    self.settle(q);
    let film=high_rays>0;
    // The scrolling field and its continuous blend weights must agree.
    // Visibility, lamp clusters and shadows still serve the camera.
    let probes_at=receiver.unwrap_or(focus);
    let again=std::mem::take(self.skipped.get_mut());
    self.probe_initialized&=!again;
    if again||f.counts[3]==0{self.field.clear()}
    self.carried=self.origin!=f.origin.truncate();
    if self.carried{self.shift(q,f.origin.truncate())}
    self.field.follow(probes_at);
    let cells=self.cells.as_ref();
    // Under another layer's ground, no probe sees what it saw.
    let invalidate=self.relief.settle(cells)||invalidate;
    for part in self.relief.follow(focus,relief::Ground{terrain:t,water_y,water:self.water_field.as_deref(),cells},film||f.counts[3]==0){
        q.write(&self.cluster_words,(relief::FIRST+part.offset)as u64*4,bytemuck::cast_slice(&part.values));
    }
    let tile_origin=[(focus.x/8.).round()*8.,(focus.z/8.).round()*8.];
    let y_slices=self.layout.height_slices();
    let tiles_shifted=tile_origin!=self.tile_origin||!self.clusters.fits(self.layout,[focus.x,focus.y,focus.z],y_slices);
    self.tile_origin=tile_origin;
    self.cluster_focus=[focus.x,focus.y,focus.z];
    f.domain=vec4(tile_origin[0],tile_origin[1],self.relief.near[0],self.relief.near[1]);
    f.terrain_wide=vec4(self.relief.wide[0],self.relief.wide[1],relief::WIDE_STEP,self.cells.is_some()as u32 as f32);
    self.place(f,probes_at);
    // The nearest boxes in place of ones that are far for their size. Both are too
    // small to see in the light, so the probes keep what they hold.
    let renewed=!self.statics_all.is_empty()&&self.statics_focus.distance(focus)>if film{0.}else{8.};
    if renewed{
        let kept=prioritize_proxies(&self.statics_all,focus,MAX_STATIC_PROXIES);
        let subset:Vec<BoxProxy>=kept.into_iter().map(|i|self.statics_all[i]).collect();
        self.statics.clear();
        flatten(&mut self.statics,&subset,0);
        self.statics_focus=focus;
    }
    // The usual game camera adds nothing. Its actor slice is already complete.
    let joined;
    let raw=if extra.is_empty(){actors}else if actors.is_empty(){extra}else{
        joined=[actors,extra].concat();
        &joined[..]
    };
    // Prioritize dynamic proxies by camera solid angle if static + dynamic ever
    // exceeds the rigid-proxy partition so traced rows at TRACE_BASE can never be overwritten.
    let max_dynamic=(rigid::ROWS.saturating_sub(self.statics.len())+1)/2;
    // A picture of a film depends on nothing before it.
    if film{self.chosen.forget();self.tree.forget()}
    if film&&invalidate{self.forget()}
    self.chosen.follow(raw,focus,max_dynamic);
    let mut dynamic=self.chosen.pick(raw);
    let mut remapped_planes:Vec<(usize,BoxProxy)>=Vec::new();
    let (plane_offset,plane_slice):(usize,&[(usize,BoxProxy)])=if self.chosen.all{(offset,planes)}else{
        remapped_planes.extend(planes.iter().filter_map(|&(idx,row)|Some((self.chosen.place(offset.checked_add(idx)?)?,row))));
        (0,&remapped_planes)
    };
    // Switching the trace changes what every probe sees.
    let trace=traced&&self.traced.tree>0;
    // Taken whatever else changed, or the next frame refreshes every probe again.
    let dirty=std::mem::take(&mut self.traced.dirty);
    let changed=invalidate||trace!=self.traced.active||dirty;
    self.traced.active=trace;
    f.mesh[0]=rigid::ROWS as u32;
    f.mesh[1]=if trace{self.traced.tree}else{0};
    f.mesh[2]=if trace{TRACE_PROBES|TRACE_REFLECTIONS|TRACE_LAMPS}else{0};
    let relight=self.bright!=lights;
    let lit=if relight{self.lit_volumes(lights)}else{None};
    if relight||changed||tiles_shifted{self.assign(q,lights)}
    f.cluster=self.clusters.header();f.cluster_grid=self.clusters.grids;f.cluster_y=Vec4::from_array(self.clusters.y_header());
    // A box names its owner until the planes take that place.
    let models=owners(&dynamic);
    let had=[self.nodes.len(),self.nodes.len()+self.rigid.rows.len()];
    let prior=(!film&&self.chosen.all).then_some((&self.last[..],&self.seen[..],raw));
    let slots=self.rigid.prepare(self.statics.len(),&mut dynamic,plane_offset,plane_slice,prior);
    // Boxes that are the same as in the last frame are not looked at again.
    let news=std::mem::take(&mut self.news);
    let follows=news.turn==self.heard.0.wrapping_add(1)&&self.heard.1==actors.len()&&self.seen.len()==raw.len();
    self.heard=(news.turn,actors.len());
    let told=news.places.filter(|_|follows&&self.chosen.all&&!renewed&&!self.carried);
    let known=told.is_some();
    let mut fresh=told.unwrap_or_else(||vec![0..actors.len()]);
    fresh.push(actors.len()..raw.len());
    // What moves is left out, or it would jump from square to square.
    let alike=self.seen.len()==raw.len();
    if let Some(s)=self.stands.as_mut().filter(|_|alike||film||f.counts[3]==0){
        let still=|i:usize,b:&BoxProxy|{
            if !alike||i<self.statics.len(){return true}
            let was=&self.seen[i-self.statics.len()];
            (was.min,was.max)==(b.min,b.max)
        };
        for (at,words) in s.follow(self.relief.near,focus.y,self.statics.iter().chain(raw),film||f.counts[3]==0,still){
            q.write_buffer(&self.cluster_words,(stands::FIRST+at)as u64*4,bytemuck::cast_slice(&words));
        }
    }
    self.rigid.compare(&dynamic,(known&&slots).then_some(&fresh));
    let moved=self.wake(f,t,lights,raw,&dynamic,&fresh,changed,relight);
    // As many rows as there will be: a tree has one less than twice its boxes.
    let nodes=self.statics.len()+(2*dynamic.len()).saturating_sub(1);
    let mut kept=Growing{tree:std::mem::take(&mut self.tree),nodes:std::mem::take(&mut self.nodes),statics:std::mem::take(&mut self.statics),boxes:dynamic,written:vec![],had};
    let planes=self.rigid.rows.len();
    self.growing=Some(world::parallel::errand(move||{
        kept.written=kept.tree.follow(&mut kept.nodes,&kept.statics,renewed,&kept.boxes,planes,&models);
        kept
    }));
    self.chosen.keep();
    let rays=if high_rays>0{high_rays.min(192)}else if self.compact{9}else{12};
    // Extra angular samples near bright sources reduce sparkle on colored bounce.
    if self.glow>0{
        self.glow-=1;
        if self.glow==0{self.hot.retain(|v|lights.iter().any(|l|l.pos_radius==v.to_array()))}
    }
    if f.settings[3]==3{
        // Without bounce light nothing reads the field, which is then out of date.
        self.field.hold();self.field.clear();
    }else if f.settings[3]==2&&f.counts[3]>0{self.field.hold()}
    else{
        let bright=self.hot.iter().map(|v|v.truncate().extend((v.w+6.).min(13.))).collect::<Vec<_>>();
        self.field.schedule(f.counts[3],rays,film,&bright);
    }
    self.rays=self.field.scheduled;
    self.changed=self.field.woken;
    f.trace=[self.field.list.len()as u32,rays,self.count as u32,changed as u32];
    // The volumes stand where the level opened.
    let origin=self.origin;
    let wanted=world::reflections::select_nearest(&self.all_probes,focus-origin,self.probe_capacity);
    let first_probes=!self.probe_initialized;
    let mut probes_changed=false;
    if first_probes{
        self.active_probe_indices=wanted;
        self.probes=self.active_probe_indices.iter().map(|&i|self.all_probes[i].clone()).collect();
        self.dirty_probe_slots.clear();
        self.probe_cursor=0;
        self.probe_initialized=true;
        probes_changed=true;
    }else{
        // Preserve stable cubemap layer slots across frames for unchanged probes;
        // recycle only departed slots for newly admitted probes and trace only
        // dirty slots instead of retracing all active probes in one frame.
        let mut free_slots=Vec::new();
        for (slot,&idx) in self.active_probe_indices.iter().enumerate(){
            if wanted.binary_search(&idx).is_err(){free_slots.push(slot);}
        }
        let mut entering=Vec::new();
        for &idx in &wanted{
            if !self.active_probe_indices.contains(&idx){entering.push(idx);}
        }
        if !free_slots.is_empty()||!entering.is_empty(){
            probes_changed=true;
            let mut free_iter=free_slots.into_iter();
            for idx in entering{
                if let Some(slot)=free_iter.next(){
                    self.active_probe_indices[slot]=idx;
                    self.probes[slot]=self.all_probes[idx].clone();
                    if !self.dirty_probe_slots.contains(&(slot as u32)){
                        self.dirty_probe_slots.push(slot as u32);
                    }
                }else if self.active_probe_indices.len()<self.probe_capacity{
                    let slot=self.active_probe_indices.len();
                    self.active_probe_indices.push(idx);
                    self.probes.push(self.all_probes[idx].clone());
                    if !self.dirty_probe_slots.contains(&(slot as u32)){
                        self.dirty_probe_slots.push(slot as u32);
                    }
                }
            }
            let leftover:Vec<usize>=free_iter.collect();
            for &slot in leftover.iter().rev(){
                self.active_probe_indices.remove(slot);
                self.probes.remove(slot);
            }
            self.dirty_probe_slots.retain(|&s|(s as usize)<self.probes.len());
            self.dirty_probe_slots.sort_unstable();
            self.dirty_probe_slots.dedup();
        }
    }
    self.quiet=if changed||lit.is_some()||moved||film||self.field.woken>0||probes_changed||!self.dirty_probe_slots.is_empty(){0}else{self.quiet.saturating_add(1)};
    let side=self.reflection_map.width;
    let n=self.probes.len()as u32;
    let batch=if self.compact{4u32}else{8u32};
    let (reflection_rays,first_layer)=if self.baked_reflections.is_some()||n==0||f.settings[3]==3||(f.settings[3]==2&&f.counts[3]>0){
        (0,0)
    }else if changed||high_rays>0||f.counts[3]==0||first_probes||(n<=4&&self.quiet<=REFLECTION_SETTLE){
        self.probe_cursor=0;
        self.dirty_probe_slots.clear();
        (n*6*side*side,0)
    }else if let Some([first,last])=lit{
        let (mut first,mut last)=(first,last.min(n-1));
        // A lamp that flickers must not keep the others waiting.
        if f.counts[3]%4==0{
            let (start,end)=(self.probe_cursor%n,(self.probe_cursor%n+batch).min(n));
            self.probe_cursor=end%n;
            for slot in self.dirty_probe_slots.drain(..).chain([start,end-1]){
                first=first.min(slot);
                last=last.max(slot);
            }
        }
        ((last+1-first)*6*side*side,first*6)
    }else if !self.dirty_probe_slots.is_empty(){
        let start=self.dirty_probe_slots[0];
        let mut count=1u32;
        while (count as usize)<self.dirty_probe_slots.len()
            && count<batch
            && self.dirty_probe_slots[count as usize]==start+count
        {
            count+=1;
        }
        self.dirty_probe_slots.drain(..count as usize);
        (count*6*side*side,start*6)
    }else if self.quiet>REFLECTION_SETTLE&&f.counts[3]%REFLECTION_REST!=0{
        // The probes have settled, so the volumes only need an occasional look.
        (0,self.probe_cursor%n*6)
    }else{
        let step=if self.quiet>REFLECTION_SETTLE{1}else{batch};
        let start=self.probe_cursor%n;
        let count=step.min(n-start);
        self.probe_cursor=(start+count)%n;
        (count*6*side*side,start*6)
    };
    self.reflection_rays=reflection_rays;
    f.reflection_counts=[n,side,self.reflection_rays,first_layer];
    for (i,b) in f.reflections.iter_mut().enumerate() {
        if let Some(p)=self.probes.get(i){
            b.center_fade=(Vec3::from(p.center)+origin).extend(p.feather());
            b.extent_gain=Vec3::from(p.half_extents).extend(p.strength);
            b.capture=(p.origin()+origin).extend(0.);
        }else{
            *b=ReflectionBox::default();
        }
    }
    f.air_counts[1]=0;f.air_reach.w=f32::MAX;
    for l in lights.iter().filter(|l|l.cone[1]>0.&&l.color_watts[3]>0.){
        let [x,y,z,reach]=l.pos_radius;
        f.air_counts[1]+=1;
        f.air_reach.w=f.air_reach.w.min(f.eye.truncate().distance(vec3(x,y,z))-reach);
    }
    f.counts[1]=nodes as u32;f.counts[2]=lights.len()as u32;
    if !self.field.list.is_empty(){q.write(&self.changes,0,bytemuck::cast_slice(&self.field.list))}
 }
 /// Take the tree of boxes that `begin` left to a spare thread, and send what changed in it. Nothing
 /// but the shaders reads it, so it has time until the picture is submitted.
 pub(crate) fn settle(&mut self,q:&dyn crate::post::Mail){
    let Some(growing)=self.growing.take()else{return};
    let Growing{tree,nodes,statics,boxes,mut written,had:[had_nodes,had_rows]}=growing.wait();
    (self.tree,self.nodes,self.statics,self.last)=(tree,nodes,statics,boxes);
    let valid_nodes=self.nodes.len();
    self.nodes.extend_from_slice(&self.rigid.rows);
    debug_assert!(self.nodes.len()<=rigid::ROWS);
    // What is no longer in use becomes empty.
    if had_rows>self.nodes.len(){self.nodes.resize(had_rows,BoxProxy::default());}
    if had_nodes!=valid_nodes||self.rigid.renewed(){written.push(valid_nodes..self.nodes.len())}
    for rows in written.into_iter().filter(|r|!r.is_empty()){
        q.write_late(&self.acceleration,rows.start as u64*48,bytemuck::cast_slice(&self.nodes[rows]));
    }
    self.nodes.truncate(valid_nodes);
 }
 /// The grids' places for the shaders.
 fn place(&self,f:&mut Frame,focus:Vec3){
    let field=&self.field;
    let origin=|k:usize,cell|{let l=&field.levels[k];l.place(cell).extend(l.step.x)};
    f.grid0=origin(0,field.first[0]);f.grid1=origin(1,field.first[1]);f.grid2=origin(2,field.first[2]);
    [f.dims0,f.dims1,f.dims2]=std::array::from_fn(|k|field.levels[k].dims);
    for (k,l) in field.levels.iter().enumerate(){
        f.grid_params[k]=l.step.y;
        let size=glam::ivec3(l.dims[0]as i32,l.dims[1]as i32,l.dims[2]as i32);
        let (now,old)=(field.first[k].rem_euclid(size),field.before[k].rem_euclid(size));
        f.grid_shift[k]=[now.x|old.x<<16,now.y|old.y<<16,now.z|old.z<<16,0].map(|v|v as u32);
        f.grid_old[k]=l.place(field.before[k]).extend(field.ready[k]as u32 as f32);
        f.grid_reach[k]=l.centre(focus).extend(l.fade);
    }
 }
 /// Forget what last woke probes. Else a box or lamp that moved in the picture before, or a
 /// slow change that added up over several, would wake probes in the middle of the next one.
 fn forget(&mut self){
    self.seen.clear();self.seen_lamps.clear();self.hot.clear();
    self.going=Going::default();self.drift=Default::default();
 }
 /// Restart the probes that this frame's changes reach. Answers whether an
 /// object moved. While as many boxes stand as before, only the `fresh` ones can have.
 #[allow(clippy::too_many_arguments)]
 fn wake(&mut self,f:&Frame,t:&world::Terrain,lights:&[Radiance],raw:&[BoxProxy],dynamic:&[BoxProxy],fresh:&[Range<usize>],changed:bool,relight:bool)->bool{
    let clouds=cloud_travel(f);
    let before=std::mem::replace(&mut self.clouds,clouds);
    let slid=if f.counts[3]==0{0.}else{clouds.distance(before)};
    self.field.slide(slid);
    let slow=self.drift.check(&drift(f));
    if changed||slid>LEAP{self.field.wake_all(field::CHANGED)}
    else if let Some(n)=slow{self.field.wake_all(n)}
    if relight||changed{
        let (lamps,found,leaving)=apart(&self.seen_lamps,lights,alike);
        if !lamps.is_empty()||changed{
            wake_lamps(&mut self.field,&lamps,leaving);
            // Extra rays go near a bright source, and near one that just went out.
            self.glow=GLOW;
            bright_positions(&mut self.hot,lights,&lamps);
        }
        // The others keep the light they last woke probes with, so a slow change adds up.
        self.seen_lamps=lights.iter().zip(found).map(|(l,k)|k.map_or(*l,|k|self.seen_lamps[k])).collect();
    }
    // Pair the boxes before and after the ones that came or went.
    let (old,now)=(self.seen.len(),raw.len());
    let alike=|a:&BoxProxy,b:&BoxProxy|a.min[3]==b.min[3]&&a.albedo==b.albedo;
    let (head,tail)=if old==now{(now,0)}else{
        let head=self.seen.iter().zip(raw).take_while(|(a,b)|alike(a,b)).count();
        (head,self.seen[head..].iter().rev().zip(raw[head..].iter().rev()).take_while(|(a,b)|alike(a,b)).count())
    };
    let cells=self.cells.as_ref();
    let floor=|x:f32,z:f32|if let Some(cells)=cells{cells.height(x,z)}else if t.form==world::Landform::Void{f32::MIN}else{t.height(x,z)};
    let sun=f.sun.truncate();
    let ends=|b:&BoxProxy|[&b.min,&b.max].map(|v|Vec4::from_array(*v).truncate());
    let mut moved=vec![];
    let (mut boxes,mut passing,mut steps)=(vec![],vec![],vec![]);
    let offset=now as isize-old as isize;
    let every=[0..head,now-tail..now];
    for i in if old==now{fresh}else{&every[..]}.iter().cloned().flatten(){
        let k=if i<head{i}else{(i as isize-offset)as usize};
        let (a,b)=(&self.seen[k],&raw[i]);
        // The prefix and suffix already matched by owner and colour.
        // After an insertion a steady box needs no distance or plane test.
        if old!=now&&rigid::identical(a,b){continue}
        let far=|x:&[f32;4],y:&[f32;4]|Vec3::from_slice(x).distance_squared(Vec3::from_slice(y))>=0.00036;
        // A plane that turned keeps its box. Its rows compare with last frame's.
        let turned=old==now&&match self.chosen.both(i){
            Some((was,is))=>self.last.get(was).is_some_and(|v|self.rigid.changed(v,&dynamic[is])),
            None=>false,
        };
        if far(&a.min,&b.min)||far(&a.max,&b.max)||a.albedo!=b.albedo||a.max[3]!=b.max[3]||turned{
            let ([lo,hi],[to_lo,to_hi])=(ends(a),ends(b));
            // Nothing is traced against a box that was left out, wherever it goes.
            if !self.chosen.any(i){moved.push((k,i));continue}
            // A short way counts as one box around both places.
            if (lo-to_lo).abs().max((hi-to_hi).abs()).max_element()<1.{
                passing.push([lo.min(to_lo),hi.max(to_hi)]);steps.push(i);
            }
            else{boxes.extend([[lo,hi],[to_lo,to_hi]])}
            moved.push((k,i));
        }
    }
    let replaced=came_or_went(&self.seen[head..old-tail],&raw[head..now-tail]);
    boxes.extend(replaced.iter().map(ends));
    let stopped=self.going.step(&steps,|k|{
        let i=if k<head{k}else if k>=old-tail{(k as isize+offset)as usize}else{return None};
        (steps.binary_search(&i).is_ok()||moved.binary_search_by_key(&i,|m|m.1).is_err()).then_some(i)
    });
    boxes.extend(stopped.iter().map(|i|ends(&raw[*i])));
    if !changed{
        if replaced.len()>CROWD{self.field.wake_all(field::CHANGED)}
        else{
            wake_boxes(&mut self.field,&boxes,PLACED,sun,floor);
            wake_boxes(&mut self.field,&passing,MOVING,sun,floor);
        }
    }
    remember(&mut self.seen,raw,head,tail,&moved);
    !boxes.is_empty()||!passing.is_empty()
 }
 /// The first and last reflection volume whose picture this frame's lamps change. It ends at the
 /// volume's own box, so a lamp that does not reach the box is not in it.
 fn lit_volumes(&self,lights:&[Radiance])->Option<[u32;2]>{
    if self.probes.is_empty(){return None}
    let (lamps,_,_)=apart(&self.bright,lights,|a,b|a==b);
    let reached=|p:&world::reflections::ReflectionProbe|{
        let (centre,half)=(Vec3::from(p.center)+self.origin,Vec3::from(p.half_extents)+0.1);
        lamps.iter().any(|l|{
            let l=Vec4::from_array(l.pos_radius);
            let away=((l.truncate()-centre).abs()-half).max(Vec3::ZERO);
            away.length_squared()<=l.w*l.w
        })
    };
    let first=self.probes.iter().position(&reached)?;
    let last=self.probes.iter().rposition(&reached)?;
    Some([first as u32,last as u32])
 }
 /// A streamed world has moved its origin. What the last frame left moves
 /// along, so that no probe loses its light and nothing seems to have moved.
 fn shift(&mut self,q:&w::Queue,origin:Vec3){
    let by=(origin-self.origin).extend(0.);
    self.origin=origin;
    self.field.shift(origin);
    q.write_buffer(&self.carry.2,0,bytemuck::bytes_of(&by));
    let add=|v:&mut [f32;4]|*v=(Vec4::from_array(*v)+by).to_array();
    for b in &mut self.seen{add(&mut b.min);add(&mut b.max)}
    for l in &mut self.seen_lamps{add(&mut l.pos_radius)}
    for v in &mut self.hot{*v+=by}
 }
 /// Move the records on the card along with the origin, before the update reads them.
 pub fn carry(&self,e:&mut w::CommandEncoder){
    if self.carried{dispatch(e,"moved origin",&self.carry.0,&self.carry.1,(self.count as u32).div_ceil(64),1,None)}
 }
 /// Probes and reflection texels of this frame's update, in threads.
 /// Whether the frames that follow may take longer for the bounce light, as a still's may.
 pub fn hurry(&mut self,on:bool){self.field.hurry=on}
 /// Whether such a frame should be drawn again, because the light has not come to rest.
 pub fn settling(&self)->bool{self.field.settling()}
 pub fn threads(&self)->u32{self.field.list.len()as u32*PROBE_LANES+self.reflection_rays}
 /// Give the frame the records its update wrote.
 pub fn publish(&self,e:&mut w::CommandEncoder){
    if !self.field.list.is_empty(){e.copy_buffer_to_buffer(&self.buffers[1],0,&self.buffers[0],0,self.buffers[0].size())}
 }
 pub fn summary(&self)->Value{
    let mut report=json!({"reflections":{"probes":self.probes,"totalProbes":self.all_probes.len(),"culled":self.all_probes.len().saturating_sub(self.probes.len()),
           "capacity":self.probe_capacity,"maxProbes":world::reflections::MAX_PROBES,"viewDimension":"cube-array",
           "raysScheduled":self.reflection_rays,"baked":self.baked_reflections.is_some(),"bytes":self.reflection_map.bytes,
           "resolution":if self.probes.is_empty(){0}else{self.reflection_map.width},"storage":[self.reflection_map.width,self.reflection_map.height,self.reflection_map.texture.depth_or_array_layers()],
           "source":"box-projected scene proxies, terrain and live lighting","timing":"included in indirect"},
        "grids":self.field.levels.each_ref().map(|l|l.dims),"probesUpdated":self.field.list.len(),"probesAwake":self.field.awake(),"probeStride":PROBE_SIZE,"probes":self.count,"raysScheduled":self.rays,"dynamicBounds":self.last.len(),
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
 #[test]fn slow_motion_survives_insertions_and_removals_among_the_boxes(){
    let row=|i:usize|BoxProxy{min:[i as f32;4],..BoxProxy::default()};
    for old in 0..9{
        for now in 0..9{
            let raw:Vec<_>=(20..20+now).map(row).collect();
            for head in 0..=old.min(now){
                for tail in 0..=old.min(now)-head{
                    if old==now&&(head,tail)!=(now,0){continue}
                    let mut seen:Vec<_>=(0..old).map(row).collect();
                    let mut expected=raw.clone();
                    let mut moved=vec![];
                    for i in (0..head).chain(now-tail..now){
                        let k=if i<head{i}else{old-(now-i)};
                        if i%3==1{moved.push((k,i))}else{expected[i]=seen[k]}
                    }
                    remember(&mut seen,&raw,head,tail,&moved);
                    assert_eq!(bytemuck::cast_slice::<_,u32>(&seen),bytemuck::cast_slice::<_,u32>(&expected));
                }
            }
        }
    }
 }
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
    let flagged=cover(&[lit,dark,open],&covered);
    let mut out=vec![];
    flatten(&mut out,&flagged,0);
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
            // Traced seven and eight frames ago, before the count wrapped.
            1u32|((48u32+i)<<1)|((507u32-i)<<11)|(([1023i32,-512][i as usize]as u32)<<20),
            pack(0.5+base,1.0+base),pack(1.5+base,-0.25),
            pack(0.25,-0.5),pack(0.75,0.125),
            pack(-0.125,0.375),pack(0.625,-0.75),
            pack(2.0,3.0),pack(4.0,5.0),
            pack(6.0,7.0),pack(4.0,9.0),
            pack(16.0,25.0),pack(36.0,49.0),
        ];
        for w in words{gpu.extend_from_slice(&w.to_le_bytes());}
    }
    let expanded=unpack_probes(&gpu,512+2);
    assert_eq!(expanded.len(),72);
    for (i,record) in expanded.chunks_exact(36).enumerate(){
        let base=i as f32*10.;
        assert_eq!(&record[..16],&[
            0.5+base,1.0+base,1.5+base,1.,
            0.25,-0.5,0.75,[1023.,-512.][i]/2047.,
            -0.125,0.375,0.625,0.,
            -0.25,0.125,-0.75,0.,
        ]);
        assert_eq!(&record[16..20],&[100.25+base,-4.5+base,-88.75-base,1.]);
        assert_eq!(&record[20..24],&[2.0,3.0,4.0,7.+i as f32]);
        assert_eq!(&record[24..28],&[5.0,6.0,7.0,48.+i as f32]);
        assert_eq!(&record[28..36],&[4.0,9.0,16.0,0.,25.0,36.0,49.0,0.]);
    }
 }
 #[test]fn many_large_boxes_wake_at_least_what_each_one_does(){
    let rested=||{
        let mut f=field::Field::new(false);
        for i in 0..1200{f.follow(Vec3::Y);f.schedule(i,12,false,&[]);}
        f.follow(Vec3::Y);f
    };
    let sun=vec3(0.4,0.8,0.3).normalize();
    for n in [1,20,100]{
        let boxes=(0..n).map(|i|{
            let (sin,cos)=(i as f32*2.4).sin_cos();
            let c=vec3(cos,0.,sin)*(3.+i as f32*0.11)+Vec3::Y;
            [c-vec3(1.,1.,2.2),c+vec3(1.,1.,2.2)]
        }).collect::<Vec<_>>();
        let (mut each,mut all)=(rested(),rested());
        for b in &boxes{wake_boxes(&mut each,&[*b],PLACED,sun,|_,_|0.);}
        wake_boxes(&mut all,&boxes,PLACED,sun,|_,_|0.);
        assert!(each.awake()>0&&all.awake()>=each.awake(),"{n}");
        assert!(all.samples.iter().zip(&each.samples).all(|(a,b)|a<=b),"{n}");
        if n==1{assert_eq!(all.samples,each.samples);}
    }
 }
 #[test]fn a_box_that_stops_settles_fast_and_a_slow_one_never_stops(){
    let mut going=Going::default();
    let same=|k:usize|Some(k);
    assert!(going.step(&[2,5],same).is_empty());
    // Box 5 takes a step that counts in every third frame, box 2 none.
    let ends=(1..30).map(|i|going.step(if i%3==0{&[5]}else{&[]},same)).collect::<Vec<_>>();
    assert!(ends.iter().enumerate().all(|(i,s)|if i+1==Going::STOP as usize{s==&[2]}else{s.is_empty()}),"{ends:?}");
    // A box that went is forgotten, and one behind it keeps its count.
    let mut going=Going::default();
    going.step(&[2,5],same);
    let first=going.step(&[],|k|if k==2{None}else{Some(k-1)});
    let rest=(0..10).flat_map(|_|going.step(&[],same)).collect::<Vec<_>>();
    assert!(first.is_empty()&&rest==[4],"{rest:?}");
 }
 #[test]fn lamp_strips_keep_the_first_match_and_bright_position_order(){
    let source=|x|Radiance{pos_radius:[x,1.,0.,6.],color_watts:[1.,1.,1.,40.],..Default::default()};
    let mut old:Vec<_>=(0..900).map(|i|source((i as f32-360.)*0.47)).collect();
    old[3]=source(127.99);
    old[4]=source(128.01);
    old[5]=source(-0.);
    let mut now=old.clone();
    now.rotate_left(315);
    now[0]=source(128.);
    now[1]=source(0.);
    for l in now.iter_mut().skip(5).step_by(13){l.pos_radius[0]+=0.023}
    let (changed,found,_)=apart(&old,&now,alike);
    let mut offset=0isize;
    for (i,lamp) in now.iter().enumerate(){
        let near=i.wrapping_add_signed(offset);
        let hit=if old.get(near).is_some_and(|l|alike(l,lamp)){Some(near)}else{old.iter().position(|l|alike(l,lamp))};
        assert_eq!(found[i],hit);
        if let Some(k)=hit{offset=k as isize-i as isize;}
    }
    let (mut hot,mut expected)=(vec![],vec![]);
    bright_positions(&mut hot,&now,&changed);
    for lamp in now.iter().chain(changed){
        let p=Vec4::from_array(lamp.pos_radius);
        if !expected.contains(&p){expected.push(p);}
    }
    assert_eq!(hot,expected);
 }
 #[test]fn lamp_strip_boundaries_keep_immediate_flash_and_fade_order(){
    let src=|x,watts|Radiance{pos_radius:[x,1.,0.,5.],color_watts:[1.,0.2,0.1,watts],..Default::default()};
    // Rounding makes the first and fourth positions differ by 0.5.
    let a=[src(0.49999997,140.),src(-0.05,201.),src(2.,150.),src(1.,148.),
        src(-0.04,198.),src(2.,143.),src(2.,143.),src(-4.,240.)];
    let mut b=a.to_vec();
    b.extend((0..130).map(|i|src(1024.+i as f32*256.,140.)));
    let [mut small,mut packed]=[0;2].map(|_|field::Field::new(true));
    for (f,v) in [(&mut small,&a[..]),(&mut packed,&b[..])]{
        f.follow(Vec3::ZERO);
        f.samples.fill(48);
        wake_lamps(f,&v.iter().collect::<Vec<_>>(),3);
    }
    assert_eq!((small.woken,&small.samples),(packed.woken,&packed.samples));
    for i in 0..12{
        for f in [&mut small,&mut packed]{f.follow(Vec3::ZERO);f.schedule(i,9,false,&[]);}
        assert_eq!((&small.list,&small.samples),(&packed.list,&packed.samples));
    }
    let old=vec![Radiance::default();256];
    let now=[src(30.,50.),Radiance::default()];
    assert_eq!(apart(&old,&now,alike).1,[None,Some(1)]);
    let now=[src(30.,50.);256];
    let mut more=now.to_vec();more.push(Radiance::default());
    assert_eq!(apart(&old,&more,alike).1[256],Some(0));
 }
 #[test]fn a_moved_lamp_wakes_both_places_and_a_new_order_none(){
    let source=|x|Radiance{pos_radius:[x,1.,0.,6.],color_watts:[1.;4],..Default::default()};
    let (old,now)=([source(-20.),source(40.)],[source(20.),source(40.)]);
    let (changed,found,leaving)=apart(&old,&now,alike);
    assert_eq!(found,[None,Some(1)]);
    assert_eq!(changed.iter().map(|l|l.pos_radius[0]).collect::<Vec<_>>(),[-20.,20.]);
    assert!(apart(&old,&[old[1],old[0]],alike).0.is_empty());
    // A flicker below three percent is not worth new rays.
    let mut dim=old;dim[0].color_watts[3]=0.98;
    assert!(apart(&old,&dim,alike).0.is_empty());
    assert_eq!(apart(&old,&dim,|a,b|a==b).0.len(),2);
    let mut field=field::Field::new(false);
    for i in 0..1200{field.follow(Vec3::ZERO);field.schedule(i,12,false,&[]);}
    assert_eq!(field.awake(),0);
    field.follow(Vec3::ZERO);
    wake_lamps(&mut field,&changed,leaving);
    assert!(field.awake()>50&&field.awake()<field.count()/3,"{}",field.awake());
    // Where the lamp only fades a little the probes go on from what they have.
    let least=|field:&field::Field|*field.samples.iter().min().unwrap();
    let mut field=field::Field::new(false);
    for i in 0..1200{field.follow(Vec3::ZERO);field.schedule(i,12,false,&[]);}
    wake_lamps(&mut field,&apart(&[source(20.)],&[Radiance{color_watts:[1.,1.,1.,0.9],..source(20.)}],alike).0,1);
    assert!(field.awake()>50&&least(&field)>=field::DRIFT);
    wake_lamps(&mut field,&apart(&[source(20.)],&[],alike).0,1);
    assert_eq!(least(&field),field::CHANGED);
 }
 #[test]fn a_lamp_wakes_the_same_probes_once_as_twice(){
    let source=|x:f32,light|Radiance{pos_radius:[x,1.,0.,6.],color_watts:[1.,1.,1.,light],..Default::default()};
    let [mut once,mut each]=[0;2].map(|_|{
        let mut field=field::Field::new(false);
        for i in 0..1200{field.follow(Vec3::ZERO);field.schedule(i,12,false,&[]);}
        field
    });
    let rested=once.samples.clone();
    // It fades, moves, is new, goes out, and jumps in strength. Then all at once, two of them in one place.
    let cases:[(&[Radiance],&[Radiance]);6]=[(&[source(20.,1.)],&[source(20.,0.9)]),(&[source(20.,1.)],&[source(23.,1.)]),(&[],&[source(20.,1.)]),
        (&[source(20.,1.)],&[]),(&[source(20.,1.)],&[source(20.,0.2)]),
        (&[source(20.,1.),source(-9.,1.),source(0.,1.),source(0.,9.)],&[source(20.,0.9),source(-5.,1.),source(0.,0.9),source(0.,2.),source(40.,1.)])];
    for (n,(old,now)) in cases.into_iter().enumerate(){
        let (lamps,_,leaving)=apart(old,now,alike);
        assert!(!lamps.is_empty());
        for field in [&mut once,&mut each]{field.samples.clone_from(&rested);field.woken=0;}
        wake_lamps(&mut once,&lamps,leaving);
        for (i,lamp) in lamps.iter().enumerate(){
            let fades=lamps.iter().enumerate().any(|(k,l)|k!=i&&same_light(l,lamp,LAMP_FADE));
            let [x,y,z,reach]=lamp.pos_radius;
            for (k,bounce) in LAMP_BOUNCE.into_iter().enumerate(){
                each.wake(k,vec3(x,y,z),vec3(x,y,z),reach+bounce,if fades{field::DRIFT}else{field::CHANGED});
            }
        }
        assert!(once.samples==each.samples&&once.woken==each.woken&&once.woken>50,"case {n}");
    }
 }
 #[test]fn a_clock_that_moves_the_sky_never_throws_the_light_away(){
    // Six degrees of the sun in 20 seconds, under clouds that take its colour.
    let at=|frame:u32|{
        let seconds=frame as f32/60.;
        let (z,x)=(0.005*seconds).sin_cos();
        Frame{sun:vec4(0.88*x,0.47,0.88*z,3.),sky_diffuse:[Vec4::splat(0.39+0.0001*seconds);9],..Default::default()}
    };
    let (mut last,mut seen)=(at(0),field::Drift::default());
    assert_eq!(seen.check(&drift(&last)),Some(field::CHANGED));
    let mut woken=0;
    for i in 1..1200{
        let f=at(i);
        assert!(f.sky_diffuse!=last.sky_diffuse&&!jumped(&f,&last),"{i}");
        if let Some(n)=seen.check(&drift(&f)){assert_eq!(n,field::DRIFT);woken+=1;}
        last=f;
    }
    assert!(woken>20,"{woken}");
    // Another sky at once still counts, and so does another sun.
    assert_eq!(seen.check(&drift(&Frame{sky_diffuse:[Vec4::splat(0.2);9],..last})),Some(field::CHANGED));
    assert!(jumped(&Frame{sun:vec4(0.47,0.88,0.,3.),..last},&last));
 }
 #[test]fn boxes_that_are_left_out_change_no_light(){
    // A street of small things, more than the rows can hold.
    let all=(0..600).map(|i|{let p=vec3(i as f32*0.5,0.,0.);BoxProxy::bounds(p,p+Vec3::splat(0.4),Vec3::ONE,i+1,0.)}).collect::<Vec<_>>();
    let mut chosen=Chosen::default();
    chosen.follow(&all,Vec3::ZERO,200);chosen.keep();
    assert_eq!(chosen.pick(&all).len(),200);
    assert_eq!((chosen.both(3),chosen.any(599)),(Some((3,3)),false));
    // A short way keeps the choice, and a longer one takes the boxes that are near now.
    let before=chosen.kept.clone();
    chosen.follow(&all,vec3(3.,0.,0.),200);
    assert_eq!(chosen.kept,before);
    chosen.follow(&all,vec3(75.,0.,0.),200);
    let (was,is)=chosen.both(150).unwrap();
    assert!(is<was&&chosen.pick(&all)[is].min==all[150].min);
    // A picture of a film chooses as if it were the first.
    let (kept,near)=(chosen.kept.clone(),vec3(78.,0.,0.));
    chosen.follow(&all,near,200);
    assert_eq!(chosen.kept,kept);
    chosen.forget();chosen.follow(&all,near,200);
    assert_eq!(chosen.kept,prioritize_proxies(&all,near,200));
    assert_ne!(chosen.kept,kept);
    assert!(chosen.any(0)&&chosen.place(0).is_none()&&chosen.both(0).is_none());
    // All of them fit again.
    chosen.keep();chosen.follow(&all,Vec3::ZERO,600);
    assert!(chosen.all&&chosen.pick(&all).len()==600&&chosen.place(599)==Some(599));
 }
 #[test]fn a_glowing_box_is_chosen_before_a_dark_one(){
    // Of the same size, and the dark one is nearer.
    let at=|x:f32,power:f32|BoxProxy::bounds(vec3(x,0.,0.),vec3(x+1.,1.,1.),Vec3::ONE,1,power);
    let mut covered=at(9.,80.);
    covered.max[3]=-1.-covered.max[3];
    for bright in [at(9.,80.),covered]{assert_eq!(prioritize_proxies(&[at(6.,0.),bright],Vec3::ZERO,1),[1])}
    assert_eq!(prioritize_proxies(&[at(6.,0.),at(9.,0.)],Vec3::ZERO,1),[0]);
 }
 #[test]fn boxes_between_two_that_come_or_go_stay(){
    let all=(0..400).map(|i|BoxProxy::bounds(Vec3::splat(i as f32),Vec3::splat(i as f32+1.),Vec3::ONE,i+1,0.)).collect::<Vec<_>>();
    // One goes at the front and another comes at the end.
    let gone=came_or_went(&all[..399],&all[1..]);
    assert_eq!(gone.iter().map(|b|b.min[0]).collect::<Vec<_>>(),[399.,0.]);
    // Two of a kind count twice.
    let twice=[all[0],all[0]];
    assert_eq!(came_or_went(&twice,&all[..1]).len(),1);
    assert_eq!(came_or_went(&all[..1],&twice).len(),1);
    assert!(came_or_went(&all,&all).is_empty());
 }
 #[test]fn unchanged_owner_runs_do_not_hide_duplicates_or_reorder_changes(){
    let mut old=(0..1200).map(|i|BoxProxy::bounds(Vec3::splat(i as f32),Vec3::ONE,Vec3::ONE,i/4,0.)).collect::<Vec<_>>();
    old[301]=old[300];
    let mut now=old[1..].to_vec();
    now.remove(300);
    now.insert(699,old[701]);
    now.push(old[1199]);
    let places=|items:Vec<BoxProxy>|items.iter().map(|p|p.min[0]as usize).collect::<Vec<_>>();
    assert_eq!(places(came_or_went(&old,&now)),[701,1199,0,300]);
    now.swap(40,70);
    assert_eq!(places(came_or_went(&old,&now)),[701,1199,0,300]);
 }
 #[test]fn foliage_keeps_opacity_and_emission(){
    let mut leaf=BoxProxy::bounds(Vec3::ZERO,Vec3::ONE,Vec3::ONE,8,0.37);
    leaf.albedo[3]= -0.23;
    let mut nodes=vec![];
    flatten(&mut nodes,&[leaf],0);
    assert_eq!((nodes[0].max[3],nodes[0].albedo[3]),(0.23,0.37));
 }
 #[test]fn tree(){
    let mut d=Dice::new(2);let mut src=vec![];
    for i in 1..=100{
       let p=vec3(d.f(-10.,10.),d.f(-2.,2.),d.f(-8.,8.));
       src.push(BoxProxy::bounds(p,p+Vec3::ONE,Vec3::ONE,i,0.))
    }
    let mut out=vec![];flatten(&mut out,&src[..50],0);flatten(&mut out,&src[50..],0);
    assert_eq!(out.len(),198);
    assert_eq!(out[0].min[3],99.);
    assert_eq!(out[99].min[3],198.);
    assert!(out.iter().enumerate().all(|(i,v)|v.min[3]as usize>i&&v.min[3]as usize<=out.len()))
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
    let Some((d,q))=crate::test_card::open(|a|a.limits()) else { return; };
    let mut env=world::Environment::default();
    let total_probes=world::reflections::MAX_PROBES+10;
    for i in 0..total_probes{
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
    assert_eq!(report["reflections"]["totalProbes"],total_probes);
    assert_eq!(report["reflections"]["culled"],total_probes-expected_cap);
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

    // Moving focus to the far end culls probe_0, activates the last probe, and triggers a full trace.
    // Once nothing changes for a while, one volume every 16 frames remains.
    let mut rested=0;
    for i in 3..163{
        f.counts[3]=i;
        transport.update(&q,&mut f,vec3(0.,2.,0.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
        if i>=131{rested+=transport.reflection_rays;}
    }
    assert_eq!(rested,2*6*side*side);

    // A volume is lit again when a lamp reaches its box, and none when no box is reached. A lamp
    // that fades slowly beside one that flickers counts once it has changed by enough.
    let lamp=|x,watts|Radiance{pos_radius:[x,2.,0.,5.],color_watts:[1.,1.,1.,watts],..Default::default()};
    let mut frame=163;
    let mut show=|transport:&mut Transport,lamps:&[Radiance]|{
        f.counts[3]=frame;frame+=1;
        transport.update(&q,&mut f,vec3(0.,2.,0.),&terrain,env.water_y,&[],&[],lamps,false,0,(0,&[]),false);
        f.reflection_counts[3]/6..(f.reflection_counts[3]+f.reflection_counts[2]/(side*side))/6
    };
    assert_eq!(show(&mut transport,&[lamp(190.5,9.)]),9..11);
    assert_eq!(transport.lit_volumes(&[]),Some([9,10]));
    assert_eq!(transport.lit_volumes(&[lamp(190.5,9.),lamp(-12.,9.)]),None);
    assert!(show(&mut transport,&[lamp(190.5,9.),lamp(-12.,9.)]).len()<=8);
    let steps=(1..=8).map(|i|{
        show(&mut transport,&[lamp(190.5,9.+(i%2)as f32),lamp(-12.,9.-0.1*i as f32)]);
        transport.seen_lamps[1].color_watts[3]
    }).collect::<Vec<_>>();
    assert_eq!(steps,[9.,9.,8.7,8.7,8.7,8.4,8.4,8.4]);
    for i in 0..200{
        let rays=show(&mut transport,&[lamp(190.5,9.),lamp(-12.,9.+0.001*i as f32)]);
        assert!(i<=REFLECTION_SETTLE+20||rays.len()<=1,"{i} {rays:?}");
    }
    show(&mut transport,&[]);

    // Shifting focus by 10 probes evicts only the 10 departing probes from slots 0..10,
    // keeps all unchanged probes in their exact cached cubemap slots, and retraces only
    // the 10 dirty slots in bounded batches (8 + 2) instead of retracing all active probes.
    let kept_slot_10_before=transport.probes[10].id.clone();
    let shift_x=(expected_cap as f32+19.)*10.;
    f.counts[3]=163;
    transport.update(&q,&mut f,vec3(shift_x,2.,0.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    assert_eq!(transport.probes[10].id,kept_slot_10_before,"unchanged probe must retain its cached cubemap slot");
    assert_eq!(f.reflection_counts[2],8*6*side*side,"only a bounded dirty batch (8) traces on the swap frame");
    assert_eq!(f.reflection_counts[3],0);
    f.counts[3]=164;
    transport.update(&q,&mut f,vec3(shift_x,2.,0.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    assert_eq!(f.reflection_counts[2],2*6*side*side,"remaining 2 dirty slots drain on the next frame");
    assert_eq!(f.reflection_counts[3],8*6);
    // Moving to the far end activates the last probe and drops probe_0, and vertical
    // focus above 256 m or below -128 m flows unclamped into cluster_focus.
    let far_x=(total_probes-1)as f32*20.;
    f.counts[3]=165;
    transport.update(&q,&mut f,vec3(far_x,1500.,0.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    assert_eq!(transport.cluster_focus[1],1500.);
    let far_ids:Vec<&str>=transport.probes.iter().map(|p|p.id.as_str()).collect();
    let last_id=format!("probe_{}",total_probes-1);
    assert!(far_ids.contains(&last_id.as_str())&&!far_ids.contains(&"probe_0"));
    f.counts[3]=166;
    transport.update(&q,&mut f,vec3(far_x,-600.,0.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    assert_eq!(transport.cluster_focus[1],-600.);
    let focus=vec3(far_x,-600.,0.);
    let receiver=vec3(far_x+2.,7.,-16.);
    transport.begin(&q,&mut f,focus,Some(receiver),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    transport.settle(&q);
    assert_eq!(transport.cluster_focus[1],focus.y);
    for (k,level) in transport.field.levels.iter().enumerate(){
        assert_eq!(f.grid_reach[k].truncate(),level.centre(receiver));
    }
    transport.update(&q,&mut f,focus,&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    assert_eq!(f.grid_reach[0].truncate(),transport.field.levels[0].centre(focus));
    // A streamed world that moves its origin takes the volumes along.
    let far_ids:Vec<String>=transport.probes.iter().map(|p|p.id.clone()).collect();
    let before=f.reflections;
    f.counts[3]=167;f.origin=vec4(-1280.,0.,64.,0.);
    transport.update(&q,&mut f,vec3(far_x-1280.,-600.,64.),&terrain,env.water_y,&[],&[],&[],false,0,(0,&[]),false);
    assert_eq!(transport.probes.iter().map(|p|p.id.as_str()).collect::<Vec<_>>(),far_ids);
    for (old,new) in before.iter().zip(&f.reflections).take(expected_cap){
        assert_eq!((new.center_fade,new.capture),(old.center_fade+f.origin,old.capture+f.origin));
    }

    // Real GPU verification: write a distinct color into cubemap slice (high slot past old 64 cap on 2048-layer GPUs)
    // via the D2Array storage view and sample it back via the hardware texture_cube_array view.
    let probe_idx=(expected_cap as u32 - 1).min(300);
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
 fn a_picture_of_a_film_wakes_the_same_probes_whatever_came_before(){
    let Some((d,q))=crate::test_card::open(|a|a.limits()) else { return; };
    let (env,terrain)=(world::Environment::default(),world::Terrain::default());
    let lamp=|x:f32,watts:f32|Radiance{pos_radius:[x,2.,0.,6.],color_watts:[1.,1.,1.,watts],..Default::default()};
    let actor=|x:f32|BoxProxy::bounds(vec3(x,0.,2.),vec3(x+1.,2.,3.),Vec3::splat(0.7),2,0.);
    // What each draw of a picture traces and wakes. Nothing moves within one.
    let picture=|t:&mut Transport,x:f32,watts:f32,sun:f32|(0..12).map(|i|{
        let mut f=Frame::default();
        f.counts[3]=i;f.sun=vec4(0.,1.,0.,sun);
        t.update(&q,&mut f,Vec3::Y,&terrain,env.water_y,&[actor(x)],&[],&[lamp(x,watts)],i==0,64,(0,&[]),false);
        (t.changed,t.field.list.clone(),t.hot.clone())
    }).collect::<Vec<_>>();
    let new=||Transport::new(&d,&Manifest::default(),false,&terrain,&env,crate::traced::Mesh::default());
    let alone=picture(&mut new(),1.,40.,1.);
    assert!(alone[1..].iter().all(|v|v.0==0),"nothing moves within the picture");
    // A step that counts, one too short to count, another lamp and a slightly different sun.
    for (x,watts,sun) in [(0.7,40.,1.),(0.99,40.,1.),(1.,60.,1.),(1.,40.,0.995)]{
        let mut t=new();
        // The step has to come within a picture as well as between two.
        picture(&mut t,x-0.3,watts,sun);picture(&mut t,x,watts,sun);
        assert!(picture(&mut t,1.,40.,1.)==alone,"after {x} {watts} {sun}");
    }
 }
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
    let Some(adapter)=crate::test_card::adapter() else { return; };
    let mut desc=w::DeviceDescriptor{
        label:Some("install_traced growth test"),
        required_limits:adapter.limits(),
        ..Default::default()
    };
    // Also where the player would pass them over.
    if adapter.features().contains(w::Features::EXPERIMENTAL_RAY_QUERY){
        desc.required_features=w::Features::EXPERIMENTAL_RAY_QUERY;
    }
    let (d,q)=wait(None,crate::ray_query::request_device(&adapter,desc)).unwrap_or_else(|e|panic!("the graphics card did not open: {e}"));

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
 #[test]fn frame_uniform_size_stays_within_webgpu_budget(){
    let bytes=std::mem::size_of::<Frame>();
    assert_eq!(bytes,38_848);
    assert!(bytes<49_152,"Frame uniform exceeds 49,152 B headroom: {bytes} B");
    assert!(bytes<=65_536,"Frame uniform exceeds 64 KiB WebGPU limit: {bytes} B");
 }
 #[test]fn dynamic_proxy_budget_never_starves_actors_and_prioritizes_by_solid_angle(){
    // At 32,768 static proxies, dynamic actor GI keeps >8,000 slots; even at
    // full mega-city art::scene::MAX_PROXIES (262,144) or extreme extra box
    // counts, MIN_DYNAMIC_PROXIES is always reserved for moving actors.
    assert!(dynamic_proxy_budget(32_768,0)>=8_192);
    assert_eq!(dynamic_proxy_budget(art::scene::MAX_PROXIES,0),MIN_DYNAMIC_PROXIES);
    assert_eq!(dynamic_proxy_budget(art::scene::MAX_PROXIES,50_000),MIN_DYNAMIC_PROXIES);
    let mut boxes=Vec::new();
    for i in 0..100{
        // Far tiny boxes at indices 0..90, large close boxes at 90..100.
        let p=if i<90{vec3(500.+i as f32*5.,0.,0.)}else{vec3((i-90)as f32,0.,0.)};
        let half=if i<90{Vec3::splat(0.2)}else{Vec3::splat(4.)};
        boxes.push(BoxProxy::bounds(p-half,p+half,Vec3::ONE,i as u32,0.));
    }
    let kept=prioritize_proxies(&boxes,Vec3::ZERO,10);
    assert_eq!(kept,(90..100).collect::<Vec<_>>());
 }
 #[test]fn atmosphere_ranks_fog_volumes_by_camera_containment_and_importance(){
    let mut env=world::Environment::default();
    let mut atmo=world::climate::Atmosphere::default();
    // 80 distant tiny volumes followed by a nearby large cloud (index 80) and a
    // mist volume containing the eye (index 81).
    for i in 0..80{
        atmo.volumes.push(world::climate::Volume{
            id:format!("far_{i}"),
            center:[500.+i as f32*10.,20.,0.],
            radii:[2.,2.,2.],
            density:0.2,
            seed:i as u32,
            ..Default::default()
        });
    }
    atmo.volumes.push(world::climate::Volume{
        id:"near_hero".into(),
        center:[0.,4.,-12.],
        radii:[8.,6.,8.],
        density:0.8,
        seed:8001,
        ..Default::default()
    });
    atmo.volumes.push(world::climate::Volume{
        id:"eye_mist".into(),
        kind:world::climate::Medium::Mist,
        center:[0.,2.,0.],
        radii:[10.,5.,10.],
        density:0.5,
        seed:8002,
        ..Default::default()
    });
    env.atmosphere=Some(atmo);
    let mut f=Frame::default();
    let eye=vec3(0.,2.,0.);
    f.eye=eye.extend(0.);
    let proj=crate::lens::perspective_reverse_z(60f32.to_radians(),16./9.,0.1,1000.);
    let view=Mat4::look_to_rh(eye,Vec3::NEG_Z,Vec3::Y);
    f.clip=proj*view;
    let weather=world::climate::Weather::from(&env);
    f.atmosphere(&env,&weather);
    assert_eq!(f.air_counts[0]as usize,world::climate::MAX_VOLUMES);
    let seeds:Vec<u32>=f.air[..f.air_counts[0]as usize].iter().map(|c|c.style[0]).collect();
    assert!(seeds.contains(&8001),"nearby in-frustum fog volume past index 63 must be admitted");
    assert!(seeds.contains(&8002),"fog volume containing the camera eye must be admitted");
 }
}
