//! A portable indexed-indirect cut. The CPU uploads placements and verified
//! page offsets only. GPU workgroups decide the cut, compact the selected
//! triangle indices and populate demand counters for asynchronous streaming.
use art::{Mat4, Vec3, refinement::{BLOCK,Group,Limits,MAX_APEX}};
use crate::gpu::*;
use bytemuck::{Pod,Zeroable};
use wgpu::{self as w,Buffer,BufferUsages as B,Device,Queue,BindGroup};
use serde_json::{json,Value};
use std::{cell::RefCell,collections::{BTreeMap,BTreeSet},sync::{Arc,Mutex}};
#[path="cut_rows.rs"]
pub(crate) mod rows;
#[path="cut_tables.rs"]
mod tables;
#[path="cut_casters.rs"]
mod casters;
#[path="cut_kept.rs"]
mod kept;
#[path="cut_clumps.rs"]
pub(crate) mod clumps;
#[path="cut_walk.rs"]
pub(crate) mod walk;
pub(crate) use casters::{Cast,for_camera};

/// Counters before the request keys, as `FIELDS` in refinement.wgsl.
/// 16 apex draws, 17 floors drawn for lack of room, 18 indices wanted by
/// every placement together before hidden ones go, 19 distance buckets served whole,
/// 20 swClusters, 21 swIndices, 22 hwClusters, 23 foliageDenseClusters, 24 indices
/// that clumps in sight want, 25 those they drew.
pub(crate) const FIELDS:usize=26;
/// The first of the two counters that tell what a frame asked of the output.
const ASKED:usize=18;
/// What clumps in sight want of their part of it.
const CLUMPED:usize=24;
/// Bytes of one per-placement grant: wanted, least, first, mode, floor
/// source index, first node, instance index, and SW index count.
pub(crate) const GRANT:usize=32;
pub(crate) const APEX:u32=1;
pub(crate) const SHED:u32=2;
pub(crate) const KEPT:u32=128;
/// The priority of a page that comes only while there is free room for it.
pub(crate) const SPARE:u32=1;
/// Selection flags written by `refinement.wgsl::assess`.
pub(crate) const ACTIVE:u32=32;
pub(crate) const SW_RASTER:u32=64;
pub(crate) const FOLIAGE_DENSE:u32=128;
const PIPELINE_DEPTH:usize=3;
pub(crate) const COMMAND:usize=20;
const SW_QUEUE_HEADER:usize=16;
const SW_CLUSTER_BYTES:usize=16;

#[derive(Default,Debug)]
pub(crate) struct Jobs{
    pub rows:Vec<Job>,
}
/// The pipelines that draw a placement's clusters.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(crate) struct Style{
    /// The forward program that shades it.
    pub program:u32,
    /// Its compiled material program, or 0 for the built-in ones.
    pub master:u32,
    /// Whether a material program may discard some of it.
    pub masked:bool,
    /// Whether a material program shades it from the thin G-buffer.
    pub deferred:bool,
}
impl Style{
    /// Whether a picture that notes triangles does so for these.
    pub fn noted(&self)->bool{self.deferred&&!self.masked}
}
#[derive(Debug)]
pub(crate) struct Job{
    index:usize,
    tag:u32,
    pub instance:Option<u32>,
    pub style:Style,
    matrix:Mat4,
    /// 1-based offset into `Visuals::joints` for GPU skinned cluster bounds (0 = rigid).
    joint_base:u32,
    /// Whether this placement is eligible for compute SW visbuffer rasterization.
    pub vis_eligible:bool,
    /// Whether this placement carries foliage/cutout micro-triangle density tracking.
    foliage:bool,
    /// Model-space skinning matrices (retained for CPU fallback when GPU joints are absent).
    joints:Vec<Mat4>,
    /// Whether this placement sways with weather wind and needs padded bounds.
    wind:bool,
}
impl Jobs{
    pub fn add(&mut self,index:usize,tag:u32)->usize{
        let entry=self.rows.len();
        self.rows.push(Job{index,tag,instance:None,style:Style::default(),matrix:Mat4::IDENTITY,joint_base:0,vis_eligible:false,foliage:false,joints:vec![],wind:false});
        entry
    }
    pub fn reset(&mut self){
        for row in &mut self.rows{row.instance=None;row.wind=false;row.joint_base=0;}
    }
    pub fn set_wind(&mut self,index:usize,wind:bool){
        self.rows[index].wind=wind;
    }
    /// Pose the bounds of a skinned placement that only casts a shadow this frame.
    pub fn pose(&mut self,index:usize,joint_base:u32){
        self.rows[index].joint_base=joint_base;
    }
    pub fn submit(&mut self,index:usize,instance:usize,matrix:Mat4){
        self.submit_cluster(index,instance,matrix,Style::default(),0,false,false)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn submit_cluster(&mut self,index:usize,instance:usize,matrix:Mat4,style:Style,joint_base:u32,vis_eligible:bool,foliage:bool){
        let row=&mut self.rows[index];
        row.instance=Some(instance as u32);
        row.style=style;
        row.matrix=matrix;
        row.joint_base=joint_base;
        row.vis_eligible=vis_eligible;
        row.foliage=foliage;
        row.joints.clear();
    }
    /// A skinned placement also hands over its skin's current matrices for CPU
    /// fallback, plus its 1-based `joint_base` into `model_joints` for GPU posing.
    #[allow(clippy::too_many_arguments)]
    pub fn submit_skinned(&mut self,index:usize,instance:usize,matrix:Mat4,style:Style,joint_base:u32,vis_eligible:bool,foliage:bool,joints:&[Mat4]){
        self.submit_cluster(index,instance,matrix,style,joint_base,vis_eligible,foliage);
        if joint_base==0{
            self.rows[index].joints.extend_from_slice(joints);
        }
    }
}

#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable,Default)]
pub(crate) struct Record{
    pub lower:[f32;4],
    pub upper:[f32;4],
    pub mesh:[u32;4],
    pub tree:[u32;4],
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Placement{
    row:[[f32;4];3],
    control:[u32;4],
    span:[u32;4],
}
/// The coarsest level of a placement and the apex levels to choose from,
/// as `Floor` in refinement.wgsl.
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable,Default,Debug)]
pub(crate) struct Floor{
    pub lower:[f32;4],
    pub upper:[f32;4],
    pub range:[u32;4],
    pub first:[u32;MAX_APEX],
    pub count:[u32;MAX_APEX],
    pub error:[f32;MAX_APEX],
    pub page:[u32;MAX_APEX],
}
pub(crate) struct Element{
    pub tag:u32,
    pub slot:u32,
    pub piece:u32,
    /// Indices of the largest valid cut, the leaves and their support.
    pub capacity:u32,
    /// The foundation range drawn instead of the cut: the coarsest apex
    /// level when the group has one, else every root.
    pub floor:[u32;2],
    /// Page, first index and count of each apex level, finest first.
    pub apex:Vec<[u32;3]>,
    pub nodes:[u32;2],
    pub instance:Option<u32>,
    pub style:Style,
    pub skinned:bool,
    pub roots:u32,
}
/// One joint's bind-pose box over a node of a skinned group.
#[derive(Clone,Copy,Debug)]
pub(crate) struct Posed{
    pub record:u32,
    pub joint:u16,
    pub min:Vec3,
    pub max:Vec3,
}
impl Element{
    /// What the element costs when it draws its floor, or its whole cut
    /// when that is smaller.
    pub fn least(&self)->u32{self.floor[1].min(self.capacity)}
}
/// What one domain's elements need from the shared output.
#[derive(Default,Debug,Clone,Copy,PartialEq)]
pub(crate) struct Sizing{
    /// Every element's largest cut together.
    pub whole:usize,
    /// Every element's floor together.
    pub floors:usize,
    pub largest:usize,
}
impl Sizing{
    /// Indices of the shared output: the profile's budget, but never less
    /// than every floor plus the largest cut, and never more than every
    /// cut together.
    pub fn output(&self,budget:usize)->usize{
        budget.max(self.floors+self.largest).min(self.whole)
    }
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct NodeBone{
    min_joint:[f32;4],
    max_pad:[f32;4],
}
struct SkinnedGpu{
    /// Per skinned group and node, first and count in `node_bones`.
    spans:BTreeMap<usize,Vec<[u32;2]>>,
    rest_nodes:Buffer,
    bone_ranges:Buffer,
    node_bones:Buffer,
    skin_meta:Buffer,
    pose_nodes:w::ComputePipeline,
    pose_walked:w::ComputePipeline,
    pose_floors:w::ComputePipeline,
    upload_meta:Vec<[u32;4]>,
}
impl SkinnedGpu{
    /// The joints of a group serve all its copies.
    fn new(device:&Device,groups:&[Group],used:&BTreeSet<usize>,jobs:&Jobs,records:&[Record])->Option<Self>{
        if used.iter().all(|&i|groups[i].bones.is_empty()){return None}
        let mut packed=vec![];
        let mut spans=BTreeMap::new();
        for &i in used.iter().filter(|&&i|!groups[i].bones.is_empty()){
            let mut own=groups[i].bones.iter().map(|list|{
                let start=packed.len() as u32;
                packed.extend(list.iter().map(|b|NodeBone{
                    min_joint:[b.1[0],b.1[1],b.1[2],f32::from_bits(u32::from(b.0))],
                    max_pad:[b.2[0],b.2[1],b.2[2],0.],
                }));
                [start,list.len() as u32]
            }).collect::<Vec<_>>();
            own.resize(groups[i].places(),[0;2]);
            spans.insert(i,own);
        }
        let mut ranges=jobs.rows.iter().flat_map(|j|spans.get(&j.index).cloned().unwrap_or_else(||vec![[0;2];groups[j.index].places()])).collect::<Vec<_>>();
        ranges.resize(records.len(),[0;2]);
        let kept=B::STORAGE|B::COPY_DST|B::COPY_SRC;
        let module=shader(device,"skinned cluster bounds",world::wgsl!("shaders/vis_raster.wgsl"),false);
        Some(Self{
            spans,
            rest_nodes:upload(device,"skinned rest cluster nodes",kept,records),
            bone_ranges:upload(device,"skinned cluster bone ranges",kept,&ranges),
            skin_meta:empty(device,"skinned cluster meta",B::STORAGE|B::COPY_DST,jobs.rows.len().max(1)*16),
            node_bones:upload(device,"skinned cluster node bones",B::STORAGE,&packed),
            pose_nodes:cs(device,&module,"pose_skinned_nodes"),
            pose_walked:cs(device,&module,"pose_walked_nodes"),
            pose_floors:cs(device,&module,"pose_skinned_floors"),
            upload_meta:vec![],
        })
    }
    fn bind(&self,d:&Device,joints:&Buffer,[nodes,choices,floors]:[&Buffer;3])->Poses{
        let of=|p|group(d,p,&[buf(4,choices),buf(5,joints),buf(10,nodes),buf(11,&self.rest_nodes),buf(12,&self.bone_ranges),buf(13,&self.node_bones),buf(14,&self.skin_meta)]);
        Poses{roots:of(&self.pose_nodes),walked:of(&self.pose_walked),
            floors:group(d,&self.pose_floors,&[buf(10,nodes),buf(11,&self.rest_nodes),buf(14,&self.skin_meta),buf(15,floors)])}
    }
    /// Move the roots of `rows` placements with their joints, and the box of
    /// each.
    fn pose_roots(&self,pass:&mut w::ComputePass<'_>,poses:&Poses,(x,y):(u32,u32),rows:usize){
        pass.set_pipeline(&self.pose_nodes);
        pass.set_bind_group(0,&poses.roots,&[]);
        pass.dispatch_workgroups(x,y,1);
        pass.set_pipeline(&self.pose_floors);
        pass.set_bind_group(0,&poses.floors,&[]);
        pass.dispatch_workgroups(rows as u32,1,1);
    }
    /// Move the other nodes that the walk goes through.
    fn pose_walked(&self,pass:&mut w::ComputePass<'_>,poses:&Poses,walk:&Buffer){
        pass.set_pipeline(&self.pose_walked);
        pass.set_bind_group(0,&poses.walked,&[]);
        pass.dispatch_workgroups_indirect(walk,0);
    }
}
struct Poses{
    roots:BindGroup,
    walked:BindGroup,
    floors:BindGroup,
}
struct Pipelines{
    /// Which placements need none of their nodes.
    foresee:w::ComputePipeline,
    /// Which blocks of nodes the others go through.
    sift:w::ComputePipeline,
    classify:w::ComputePipeline,
    casters:w::ComputePipeline,
    judge:w::ComputePipeline,
    rank:w::ComputePipeline,
    allocate:w::ComputePipeline,
    /// The same for the second run of a frame, which keeps what the first chose.
    rank_again:w::ComputePipeline,
    allocate_again:w::ComputePipeline,
    /// Copies the levels of placements that draw one.
    levels:w::ComputePipeline,
    compact:w::ComputePipeline,
    reject:w::ComputePipeline,
}
struct Bindings{
    depth:w::TextureView,
    foresee:BindGroup,
    sift:BindGroup,
    classify:BindGroup,
    judge:BindGroup,
    /// For the first run and the second.
    rank:[BindGroup;2],
    allocate:[BindGroup;2],
    levels:[BindGroup;2],
    compact:[BindGroup;2],
    reject:BindGroup,
    clumps:Option<clumps::Bound>,
    skinned:Option<Poses>,
}
/// Frames before a scale that crowded the pool is tried again. A step of the
/// scale can bring in one large page, and without this wait the picture would
/// step back and forth.
const REFUSED:u64=600;
/// What the last cut asked for, as shares of what there is.
struct Need{
    output:f32,
    pool:f32,
    /// Page marks from before the last change have run out. For a full pool, also
    /// those of the view before a cut, which count beside the new view until then.
    settled:bool,
    refused:f32,
}
impl Need{
    fn scale(&self,now:f32)->f32{
        let (wider,narrower)=((now*1.25).min(16.),(now/1.1).max(1.));
        if self.output>1.{return wider}
        // A page counts as needed for some frames after the cut let it go.
        if self.pool>1.{return if self.settled{wider}else{now}}
        // A step brings in a fifth more at most, so a quarter is room enough.
        if self.output>=0.75||self.pool>=0.75||narrower<=self.refused||self.pool>0.4&&!self.settled{return now}
        narrower
    }
}
/// Triangles in sight per pixel of the picture past which more of them only cost time.
const DENSE:f32=2.;
/// How far a crowded picture widens the pixel limit. Beyond it the shapes begin to show.
const DENSE_MOST:f32=2.;
/// What `Valve::follow` takes for its output when so many triangles stand in each pixel.
fn crowded(density:f32,scale:f32)->f32{
    let share=density/DENSE;
    // One more step would go too far, and a scale that something else set is not held.
    if scale>DENSE_MOST{0.}else if scale*1.25>DENSE_MOST{share.min(1.)}else{share}
}
/// A factor on the pixel limit that follows what a cut asks for.
struct Valve{
    scale:f32,
    /// The frame of the last change.
    adjusted:u64,
    /// The frame of the last reading.
    read:u64,
    /// How long the pool has been too small, in `CALM`ths of a frame.
    strain:u64,
    /// The last scale that crowded the pool, and until which frame it is
    /// not tried again.
    refused:(f32,u64),
    /// What was full when the scale last grew.
    full:Full,
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Full{Output,Pool}
/// Frames with room that make up for one without. Casters ask for their pages
/// only when a cascade is drawn, which can be 8 frames out of 32. A pool that
/// is too small each time would otherwise pass for large enough, and pages
/// would go and come back for as long as the camera rests.
const CALM:u64=8;
/// The strain that counts as lasting: two spans of `HOLD` in a row, or shorter
/// ones that keep coming back.
const LASTING:u64=2*crate::residency::HOLD*CALM;
impl Default for Valve{
    fn default()->Self{Self{scale:1.,adjusted:0,read:0,strain:0,refused:(0.,0),full:Full::Pool}}
}
impl Valve{
    /// Widen the limit while the cut wants more than the output or the page
    /// pool holds, and narrow it back while it uses well under both. Only a
    /// reading taken after the last change counts, so the lag cannot
    /// compound. `seen` is the frame of the reading.
    fn follow(&mut self,output:f32,pool:f32,seen:u64,frame:u64){
        if seen<self.adjusted{return}
        let passed=seen.saturating_sub(self.read);
        self.read=seen;
        self.strain=if pool>1.{(self.strain+passed*CALM).min(LASTING)}else{self.strain.saturating_sub(passed)};
        let lasting=pool<=1.||self.strain>=LASTING;
        let need=Need{output,pool,settled:lasting&&seen>=self.adjusted+crate::residency::HOLD,
            refused:if frame<self.refused.1{self.refused.0}else{0.}};
        let next=need.scale(self.scale);
        if next>self.scale&&pool>1.{self.refused=(self.scale,frame+REFUSED);}
        if next>self.scale{
            self.full=if output>1.{Full::Output}else{Full::Pool};
            // One more span of `HOLD` tells whether that was enough.
            self.strain=self.strain.min(LASTING/2);
        }
        if next!=self.scale{self.scale=next;self.adjusted=frame;}
    }
}
#[derive(Default)]
struct Readback{
    busy:[bool;PIPELINE_DEPTH],
    latest:Vec<u32>,
    /// Nonzero mesh requests from the latest feedback, in page order.
    /// The full feedback includes sparse holes and levels after the mesh pages.
    requests:Vec<(u32,u32)>,
    frame:u64,
    samples:u64,
    skipped:u64,
    errors:u64,
    peak:f32,
    peak_miss:f32,
    misses:u64,
    cumulative:u64,
    /// Per page ID, the last observed cut frame that drew from the page,
    /// opened a node on it or held it for prefetch.
    needed:Vec<u64>,
    /// The same for the camera's own cut, without the sun's casters.
    seen:Vec<u64>,
    /// Per page ID, the last observed cut frame that missed the page, for more
    /// than that it would be handy.
    missed:Vec<u64>,
    /// Counters of the last cut of the sun's casters, and its frame.
    casters:Vec<u32>,
    cast:u64,
}
impl Readback{
    fn note_requests(&mut self,keys:&[u32],pages:usize,frame:u64){
        let newest=frame>self.frame;
        if newest{self.requests.clear()}
        for (page,&key) in keys.iter().enumerate(){
            if key==0{continue}
            if key>SPARE{self.missed[page]=self.missed[page].max(frame)}
            if newest&&page<pages{self.requests.push((key,page as u32))}
        }
    }
    fn pending(&self,pages:&[bool],offsets:&[[u32;2]],out:&mut Vec<(u32,u32)>){
        // Residency can change after the readback, even between two requests.
        for &(key,page) in &self.requests{
            if offsets[page as usize][1]==0&&pages[page as usize]{out.push((key,page))}
        }
    }
}
pub(crate) struct Cuts{
    pub elements:Vec<Element>,
    /// Nodes in front of which every element's lie.
    pub nodes_end:usize,
    room:rows::Room,
    /// How far the tables may grow: the build's limits, the bytes that one
    /// binding holds and the profile's shared output in indices.
    pub limits:(Limits,u64,usize),
    /// A change of room on its way, and how many there were.
    moving:Option<tables::Move>,
    moves:u32,
    pub pages:BTreeSet<u32>,
    // The same address space as offsets. Membership never changes after construction.
    included:Vec<bool>,
    pub offsets:Vec<[u32;2]>,
    pub committed:Vec<[u32;2]>,
    /// Indices each page's live allocation holds, beside `offsets`. The
    /// foundation is unbounded here. Its roots are checked on load.
    pub extent:Vec<u32>,
    pub committed_extent:Vec<u32>,
    pub bytes:usize,
    pub prototype:bool,
    pub status:Buffer,
    pub commands:Buffer,
    pub feedback:Buffer,
    pub grants:Buffer,
    /// Small-cluster compute SW rasterization queue (`SwQueue`: 16-byte indirect
    /// dispatch + atomic count header followed by `SwCluster` items).
    pub sw_queue:Buffer,
    pub sizing:Sizing,
    /// Rest records and bind-pose joint boxes of the skinned groups, by slot
    /// and piece.
    rest:BTreeMap<(u32,u32),(Vec<Record>,Vec<Posed>)>,
    skinned_gpu:Option<SkinnedGpu>,
    floor_rows:Vec<Floor>,
    /// Scratch for one element's posed records.
    posed:Vec<Record>,
    /// Indices of the shared output every element draws into.
    pub output:usize,
    /// The part of it allocate may grant: all of it unless a test lowers it.
    pub cap:usize,
    limited:Option<usize>,
    /// Multiplies the profile pixel limit while the cut wants more than the
    /// shared output holds. Read back, so it lags the frame by a few.
    valve:Valve,
    /// See `Cuts::sight`.
    sight:f32,
    /// What the views need of the page pool, as a share of its budget: the
    /// camera's cut alone, then with the pages of the sun's casters.
    pub crowd:[f32;2],
    /// CPU milliseconds of the last `prepare`: placements, the error scale
    /// and skinned poses.
    pub cpu_ms:f32,
    pub compacted:Buffer,
    /// Indices and draws of the second run of a frame, while something still
    /// reads those of the first after it.
    again:Option<(Buffer,Buffer)>,
    /// Whether the last run wrote there.
    apart:std::cell::Cell<bool>,
    nodes:Buffer,blocks:Buffer,placements:Buffer,addresses:Buffer,floors:Buffer,
    pipelines:Pipelines,
    bindings:RefCell<Vec<Option<Bindings>>>,
    ring:[Buffer;PIPELINE_DEPTH],
    readback:Arc<Mutex<Readback>>,
    upload:Vec<Placement>,
    walk:walk::Walk,
    sieve:walk::Sieve,
    kept:kept::Kept,
    clumps:Option<clumps::Clumps>,
    /// For a test: decide nothing before the walk.
    #[cfg(test)]
    pub slow:bool,
    pub frame:u64,
    /// The pixel limit of the last `prepare`, negative for the profile's.
    pixels:f32,
    /// How many times a page came or moved. One that goes was not in use.
    version:u64,
    pace:casters::Pace,
    casters:Option<casters::Casters>,
}
pub(crate) fn stretch(m:Mat4)->f32{
    // Largest eigenvalue of M^T M is bounded by the maximum absolute
    // row sum. Exact for TRS and safe under a sheared parent hierarchy.
    let [a,b,c]=[m.x_axis.truncate(),m.y_axis.truncate(),m.z_axis.truncate()];
    let row=|v:Vec3|v.dot(a).abs()+v.dot(b).abs()+v.dot(c).abs();
    row(a).max(row(b)).max(row(c)).sqrt()
}

/// The coarsest apex level, or the contiguous roots, with the roots'
/// bounds and every apex level.
/// `entry` is that of its first level.
fn floor(g:&Group,entry:u32)->Floor{
    let roots=&g.nodes[..g.roots as usize];
    let min=roots.iter().fold(Vec3::INFINITY,|m,n|m.min(n.min.into()));
    let max=roots.iter().fold(Vec3::NEG_INFINITY,|m,n|m.max(n.max.into()));
    let range=g.apex.last().map_or_else(||[roots[0].geometry[1],roots.iter().map(|n|n.geometry[2]).sum()],|a|[a.first,a.count]);
    let mut floor=Floor{lower:min.extend(0.).to_array(),upper:max.extend(g.pixels).to_array(),
        range:[range[0],range[1],g.apex.len().min(MAX_APEX) as u32,entry],..Default::default()};
    for (k,a) in g.apex.iter().take(MAX_APEX).enumerate(){
        (floor.first[k],floor.count[k],floor.error[k],floor.page[k])=(a.first,a.count,a.error,a.page);
    }
    floor
}

type Flat=(Vec<Record>,Vec<Element>,Vec<Floor>,Sizing);
/// The scene's own copies, which hold the first rows.
fn flatten(groups:&[Group],jobs:&Jobs,limits:Limits)->Result<Flat,String>{
    let mut records=vec![];
    let mut elements=vec![];
    let mut floors=vec![];
    let mut sizing=Sizing::default();
    for (i,placement) in jobs.rows.iter().enumerate(){
        let g=groups.get(placement.index).ok_or("cluster group binding missing")?;
        let start=records.len();
        let element=Element::new(g,placement.tag,[start as u32,g.places()as u32]);
        let capacity=element.capacity as usize;
        sizing.whole+=capacity;
        sizing.floors+=element.least() as usize;
        sizing.largest=sizing.largest.max(capacity);
        if start+g.places()>limits.placed_nodes||i>=limits.placed_groups||sizing.floors+sizing.largest>limits.cut_indices{
            return Err(format!(
                "placed clusters exceed indirect budget (nodes {}, groups {}, floor+largest {}; limits {}, {}, {})",
                start+g.places(), i+1, sizing.floors+sizing.largest,
                limits.placed_nodes, limits.placed_groups, limits.cut_indices
            ))
        }
        elements.push(element);
        floors.push(floor(g,0));
        records.extend(tables::records(g,start as u32,i as u32));
    }
    Ok((records,elements,floors,sizing))
}
/// Every joint's box over the nodes of a skinned group, counted from its first.
fn joints(g:&Group)->Vec<Posed>{
    g.bones.iter().enumerate().flat_map(|(k,list)|list.iter().map(move|b|Posed{record:k as u32,joint:b.0,min:b.1.into(),max:b.2.into()})).collect()
}

/// The box around a matrix's image of a box.
fn transformed(m:Mat4,min:Vec3,max:Vec3)->(Vec3,Vec3){
    let center=m.transform_point3((min+max)*0.5);
    let half=(max-min)*0.5;
    let extent=Vec3::new(m.row(0).truncate().abs().dot(half),m.row(1).truncate().abs().dot(half),m.row(2).truncate().abs().dot(half));
    (center-extent,center+extent)
}
/// Pose one skinned element's records: each node's box becomes the box
/// around every joint's transform of that joint's bind-pose box, and its
/// error grows with the largest joint stretch. Returns the posed records
/// in node order, and the box of the posed roots.
fn pose(records:&[Record],bones:&[Posed],roots:u32,joints:&[Mat4],out:&mut Vec<Record>)->Option<(Vec3,Vec3)>{
    out.clear();
    out.extend(records.iter().map(|r|Record{lower:[f32::INFINITY,f32::INFINITY,f32::INFINITY,0.],upper:[f32::NEG_INFINITY,f32::NEG_INFINITY,f32::NEG_INFINITY,r.upper[3]],..*r}));
    for b in bones{
        let m=*joints.get(b.joint as usize)?;
        let (lo,hi)=transformed(m,b.min,b.max);
        let r=out.get_mut(b.record as usize)?;
        r.lower=Vec3::from_slice(&r.lower).min(lo).extend(r.lower[3].max(stretch(m))).to_array();
        r.upper=Vec3::from_slice(&r.upper).max(hi).extend(r.upper[3]).to_array();
    }
    let mut floor=(Vec3::INFINITY,Vec3::NEG_INFINITY);
    for (k,(r,rest)) in out.iter_mut().zip(records).enumerate(){
        if !(r.lower[0]<=r.upper[0]){return None}
        r.lower[3]*=rest.lower[3];
        if k<roots as usize{floor=(floor.0.min(Vec3::from_slice(&r.lower)),floor.1.max(Vec3::from_slice(&r.upper)));}
    }
    Some(floor)
}

/// Scenery stores plain u32 indices. Only the packed visual stream
/// represents a whole triangle with a single source word.
fn index_span(prototype:bool,first:u32,words:u32)->(u32,u32){
    if prototype{(first,words)}else{(first*3,words*3)}
}

#[test]
fn diagnostic_spans_count_plain_and_packed_page_indices_once(){
    // A small prototype detail page near the end of the scenery buffer.
    let (at,n)=index_span(true,557304,22620);
    assert_eq!(at..at+n,557304..579924);
    // The packed visual path still addresses three indices per word.
    assert_eq!(index_span(false,185768,7540),(at,n));
}

impl Cuts{
    /// `budget` is the profile's shared output in indices; see `Sizing::output`.
    /// `reserved` are groups that live cells place later, see `follow`.
    pub fn new(device:&Device,groups:&[Group],jobs:&Jobs,reserved:&[usize],prototype:bool,budget:usize,native:bool)->Result<Option<Self>,String>{
        if jobs.rows.is_empty()&&reserved.is_empty(){return Ok(None)}
        let limits=Limits::for_native(native);
        let (records,elements,mut floor_rows,sizing)=flatten(groups,jobs,limits)?;
        let output=sizing.output(budget);
        let used=jobs.rows.iter().map(|j|j.index).chain(reserved.iter().copied()).collect::<BTreeSet<_>>();
        let pages=used.iter().flat_map(|&i|groups[i].spans()).map(|s|s[0]).filter(|&p|p!=0).collect::<BTreeSet<_>>();
        let last=*pages.last().ok_or("cluster hierarchy requires detail pages")?;
        if last>=limits.max_page_id{
            return Err(format!("cluster page id {last} exceeds limit {}",limits.max_page_id - 1))
        }
        let device_limits=device.limits();
        let max_storage=(device_limits.max_storage_buffer_binding_size as u64).min(device_limits.max_buffer_size);
        let nodes_bytes=(records.len() as u64).saturating_mul(std::mem::size_of::<Record>() as u64);
        let compacted_bytes=(output as u64).saturating_mul(4);
        let status_bytes=walk::choices(records.len()) as u64;
        let sw_queue_bytes=SW_QUEUE_HEADER as u64+(records.len().max(1) as u64).saturating_mul(SW_CLUSTER_BYTES as u64);
        let need_storage=nodes_bytes.max(compacted_bytes).max(status_bytes).max(sw_queue_bytes);
        if need_storage>max_storage{
            return Err(format!(
                "cluster buffers ({:.1} MiB) exceed adapter storage binding limit ({:.1} MiB)",
                need_storage as f64 / 1_048_576.,
                max_storage as f64 / 1_048_576.
            ))
        }
        let mut offsets=vec![[0u32;2];last as usize+1];offsets[0][1]=1;
        let mut extent=vec![0u32;offsets.len()];extent[0]=u32::MAX;
        let module=shader(device,"static cluster refinement",world::wgsl!("shaders/refinement.wgsl"),false);
        let pipelines=Pipelines{foresee:cs(device,&module,"foresee"),sift:cs(device,&module,"sift"),classify:cs(device,&module,"assess"),casters:cs(device,&module,"assess_casters"),judge:cs(device,&module,"judge"),rank:cs(device,&module,"rank_cut"),allocate:cs(device,&module,"allocate"),
            rank_again:cs(device,&module,"rank_again"),allocate_again:cs(device,&module,"allocate_again"),levels:cs(device,&module,"copy_levels"),compact:cs(device,&module,"pack_cut"),reject:cs(device,&module,"test_depth")};
        // As much again as the output holds at most.
        let kept_levels=kept::Kept::new(device,&module,groups,&used,offsets.len(),output.min((max_storage/4) as usize-output));
        for (row,job) in floor_rows.iter_mut().zip(&jobs.rows){row.range[3]=kept_levels.entry(job.index);}
        // Notes, which they need, are of the native player alone.
        let clumps=(native&&kept_levels.len()>0).then(||clumps::Clumps::new(device,offsets.len(),kept_levels.heads()));
        // A world whose cells hold every clustered model starts with none.
        let (kept,none)=(B::STORAGE|B::COPY_DST|B::COPY_SRC,(records.is_empty(),[Record::default()],[Floor::default()]));
        let (start,lows)=if none.0{(&none.1[..],&none.2[..])}else{(&records[..],&floor_rows[..])};
        let room=rows::Room{rows:elements.len(),nodes:records.len(),output};
        let nodes=upload(device,"cluster bounds, errors and links",kept,start);
        let mut hung=elements.iter().flat_map(|e|walk::blocks(&records[e.nodes[0] as usize..][..e.nodes[1] as usize],e.nodes[0],e.skinned)).collect::<Vec<_>>();
        if none.0{hung.push(Default::default());}
        let blocks=upload(device,"cluster block bounds",kept,&hung);
        let floors=upload(device,"cluster floors",kept,lows);
        let grants=empty(device,"cluster output grants",kept,lows.len()*GRANT);
        let placements=empty(device,"cluster transforms",B::STORAGE|B::COPY_DST,lows.len()*std::mem::size_of::<Placement>());
        let mut addresses=offsets.clone();
        addresses.resize(offsets.len()+kept_levels.len(),[0;2]);
        let addresses=upload(device,"verified geometry pages",B::STORAGE|B::COPY_DST,&addresses);
        let status=empty(device,"cluster cut decisions",kept,walk::choices(start.len()));
        let commands=tables::draws(device,lows.len());
        let compacted=tables::output(device,kept_levels.room+output);
        let sw_queue=empty(device,"sw visbuffer cluster queue",B::STORAGE|B::COPY_DST,SW_QUEUE_HEADER+start.len()*SW_CLUSTER_BYTES);
        // Request keys per page, then one mark per page the cut needed. Both have
        // entries for the levels behind those of the pages.
        let feedback=empty(device,"cluster demand",B::STORAGE|B::COPY_SRC|B::COPY_DST,(FIELDS+2*(offsets.len()+kept_levels.len()))*4);
        // The camera's, then the casters'.
        let ring=std::array::from_fn(|_|empty(device,"cluster demand readback",B::MAP_READ|B::COPY_DST,2*feedback.size()as usize));
        let skinned_gpu=SkinnedGpu::new(device,groups,&used,jobs,start);
        let rest=used.iter().map(|&i|&groups[i]).filter(|g|!g.bones.is_empty()).map(|g|((g.slot,g.piece),(tables::records(g,0,0)[..g.nodes.len()].to_vec(),joints(g)))).collect();
        let mut included=vec![false;offsets.len()];
        for &id in &pages{included[id as usize]=true}
        let mut out=Self{included,prototype,bytes:0,nodes_end:records.len(),room,limits:(limits,max_storage,budget),moving:None,moves:0,elements,pages,committed:offsets.clone(),offsets,committed_extent:extent.clone(),extent,nodes,blocks,placements,addresses,floors,grants,sw_queue,
            sizing,rest,skinned_gpu,floor_rows,posed:vec![],output,cap:output,limited:None,valve:Valve::default(),sight:0.,crowd:[0.;2],cpu_ms:0.,status,commands,compacted,again:None,apart:Default::default(),feedback,
            pipelines,bindings:RefCell::new(vec![]),ring,readback:Arc::default(),upload:Vec::new(),walk:Default::default(),sieve:walk::Sieve::new(device,kept_levels.room),kept:kept_levels,clumps,#[cfg(test)]slow:false,frame:0,pixels:-1.,version:0,pace:Default::default(),casters:None};
        out.bytes=out.weigh();
        Ok(Some(out))
    }
    /// Publish a page after its vertex and index writes are queued.
    /// The GPU addresses each source in its native words. CPU replay and
    /// validation count individual indices for both kinds of geometry.
    pub fn install(&mut self,q:&Queue,page:u32,first:u32,words:u32){
        if !self.pages.contains(&page){return}
        let (start,length)=index_span(self.prototype,first,words);
        self.offsets[page as usize]=[start,1];
        self.extent[page as usize]=length;
        self.version+=1;
        self.kept.lose(q,&self.addresses,page);
        q.write_buffer(&self.addresses,u64::from(page)*8,bytemuck::cast_slice(&[first,1u32]));
    }
    /// Withdraw a page. The address write is queued ahead of the next
    /// submission, so no later cut can select it, and any later write into
    /// the freed range lands after every earlier frame finished with it.
    pub fn evict(&mut self,q:&Queue,page:u32){
        if page==0||!self.pages.contains(&page){return}
        if let Some((c,level))=self.clumps.as_mut().zip(self.kept.level(page)){c.lose(q,level);}
        self.offsets[page as usize]=[0,0];
        self.extent[page as usize]=0;
        self.kept.lose(q,&self.addresses,page);
        q.write_buffer(&self.addresses,u64::from(page)*8,bytemuck::cast_slice(&[0u32,0]));
    }
    /// Hand over what a page holds before `install`, where a level comes as one. It
    /// stays while the page moves.
    pub fn tell_clumps(&mut self,d:&Device,q:&Queue,page:u32,vertices:&[art::visual::ModelVertex],indices:&[u32]){
        let Some((c,level))=self.clumps.as_mut().zip(self.kept.level(page))else{return};
        let (skinned,closed)=self.kept.tells(level);
        if c.place(d,q,level,&clumps::clumps(vertices,indices,skinned,closed)){self.unbind();self.bytes=self.weigh();}
    }
    /// The same for all levels that lie in the foundation, which these are of.
    pub fn found_clumps(&mut self,d:&Device,q:&Queue,vertices:&[art::visual::ModelVertex],indices:&[u32]){
        let Some(c)=&mut self.clumps else{return};
        let levels=world::parallel::par_map_indexed(&self.kept.founded(),32,|_,(level,own,(skinned,closed))|
            (*level,clumps::clumps(vertices,&indices[own.clone()],*skinned,*closed)));
        c.fill(d,q,levels);
        self.unbind();
        self.bytes=self.weigh();
    }
    /// Lower the shared output a test may use, never below every floor and
    /// the largest cut, or restore all of it with `None`.
    pub fn limit(&mut self,indices:Option<usize>)->usize{
        self.limited=indices;
        // The rest of the buffer is there to grow into.
        let most=self.sizing.output(self.limits.2).min(self.output);
        self.cap=indices.map_or(most,|n|n.clamp((self.sizing.floors+self.sizing.largest).min(most),most));
        self.cap
    }
    /// Without the levels behind them.
    fn only_pages(&self,marks:&[u64])->Vec<u64>{marks[..marks.len().min(self.offsets.len())].to_vec()}
    /// What the readback ring last reported about page use.
    pub fn need(&self)->crate::residency::Demand{
        let s=self.readback.lock().unwrap();
        crate::residency::Demand{seen:s.frame,needed:self.only_pages(&s.needed)}
    }
    /// The same for the camera's cut alone.
    pub fn seen(&self)->crate::residency::Demand{
        let s=self.readback.lock().unwrap();
        crate::residency::Demand{seen:s.frame,needed:self.only_pages(&s.seen)}
    }
    /// The page pool grew: a scale it had no room for may fit now.
    #[cfg(not(target_arch="wasm32"))]
    pub fn forgive(&mut self){
        self.valve.refused=(0.,0);
        if let Some(c)=&mut self.casters{c.valve.refused=(0.,0);}
    }
    /// Start at the finest scale again, from the next frame on.
    #[cfg(not(target_arch="wasm32"))]
    pub fn afresh(&mut self){
        let start=||Valve{adjusted:self.frame+1,..Valve::default()};
        self.valve=start();
        if let Some(c)=&mut self.casters{c.valve=start();}
    }
    /// Say before a frame whether what its first run draws has to last beyond
    /// the second. Costs the bytes of the shared output once more.
    pub fn keep_first(&mut self,d:&Device,q:&Queue,keep:bool){
        self.ready_clumps(d,q,keep);
        let size=|b:&Buffer|b.size() as usize;
        let whole=self.kept.room+self.output;
        let fits=match &self.again{
            None=>!keep,
            Some((indices,draws))=>keep&&size(indices)==whole*4&&size(draws)==size(&self.commands),
        };
        if fits{return}
        self.again=keep.then(||(tables::output(d,whole),
            empty(d,"cluster indexed indirect of the second run",B::STORAGE|B::INDIRECT|B::COPY_SRC,size(&self.commands))));
        if let Some((indices,_))=&self.again{self.kept.carry(d,q,&self.compacted,indices);}
        self.bytes=self.weigh();
        self.unbind();
    }
    /// Clumps have a part of the output of their own, behind the shared one.
    fn ready_clumps(&mut self,d:&Device,q:&Queue,keep:bool){
        let Some(c)=&mut self.clumps else{return};
        let (front,rows)=(self.kept.room+self.output,self.grants.size() as usize/GRANT);
        let free=(self.limits.1 as usize/4).saturating_sub(front);
        let whole=self.sizing.whole;
        c.room=if !keep{0}else if c.held()>0{whole.min(2*self.output).min(free)}else{c.room.min(free)};
        let mut fresh=false;
        if self.compacted.size() as usize!=(front+c.room)*4{
            let next=tables::output(d,front+c.room);
            self.kept.carry(d,q,&self.compacted,&next);
            self.compacted=next;
            fresh=true;
        }
        if c.room>0{
            let drawn=self.elements.iter().zip(&self.floor_rows).filter(|(e,_)|e.instance.is_some()&&e.style.noted()).map(|(_,f)|f.range[3]);
            fresh|=c.ready(d,q,rows,drawn,self.kept.room,self.output,c.room>=whole);
        }
        if fresh{self.unbind();self.bytes=self.weigh();}
    }
    /// Say before the first run of a view whether its picture notes triangles and
    /// has a second run. Then only the clumps in sight of what `Style::noted` says
    /// are drawn, first by `draw` and after the second run by `draw_late`.
    #[cfg_attr(target_arch="wasm32",allow(dead_code))]
    pub fn by_clumps(&self,on:bool){
        if let Some(c)=&self.clumps{
            c.live.set(on&&c.room>0);
            c.habit.set(on);
        }
    }
    /// The indices and draws that the last run wrote.
    pub fn latest(&self)->(&Buffer,&Buffer){
        match &self.again{
            Some((indices,draws)) if self.apart.get()=>(indices,draws),
            _=>(&self.compacted,&self.commands),
        }
    }
    /// Buffers were replaced, so the cached bindings are stale.
    pub fn unbind(&mut self){
        self.bindings.borrow_mut().clear();
        if let Some(c)=&mut self.casters{c.unbind();}
    }
    /// The camera's error scale. See `Valve`.
    pub fn scale(&self)->f32{
        self.valve.scale
    }
    fn adapt(&mut self,pixels:f32){
        let s=self.readback.lock().unwrap();
        if pixels>=0.||s.latest.len()<FIELDS{return}
        // An output that holds every whole cut cannot fill, however small it is.
        let demand=if self.cap>=self.sizing.whole{0.}else{s.latest[ASKED] as f32};
        let share=demand/(self.cap as f32).max(1.);
        let clumps=self.clumps.as_ref().filter(|c|c.room>0&&!c.whole()).map_or(0.,|c|s.latest[CLUMPED] as f32/c.first() as f32);
        let dense=self.clumps.as_ref().filter(|c|c.room>0&&self.sight>0.).map_or(0.,|_|crowded(s.latest[CLUMPED] as f32/3./self.sight,self.valve.scale));
        self.valve.follow(share.max(clumps).max(dense),self.crowd[0],s.frame,self.frame);
        // The casters give way first. What they still hold at their own limit
        // is what the camera needs as well.
        if let Some(c)=self.casters.as_mut().filter(|c|s.cast>=c.valve.adjusted){
            let share=c.fills(&s.casters,self.cap,&self.sizing);
            c.valve.follow(share,self.crowd[1],s.frame,self.frame);
        }
    }
    /// The pixels of the picture that the camera's cut is for, before `prepare`.
    pub fn sight(&mut self,pixels:f32){self.sight=pixels;}
    pub fn prepare(&mut self,q:&Queue,jobs:&Jobs,pixels:f32,vis_enabled:bool,error_scale:f32){
        let begin=crate::timestamp();
        self.frame+=1;
        self.pixels=pixels;
        self.adapt(pixels);
        let uploaded_scale=(self.scale()*error_scale.max(1.)).min(64.);
        self.committed.clone_from(&self.offsets);
        self.committed_extent.clone_from(&self.extent);
        self.upload.clear();
        // A picture that draws whole levels needs them unpacked, so it has to say so.
        let clumps=self.clumps.as_ref().is_some_and(|c|c.room>0&&c.habit.get());
        debug_assert_eq!(self.elements.len(),jobs.rows.len());
        for (entry,job) in self.elements.iter_mut().zip(&jobs.rows){
            entry.instance=job.instance;
            entry.style=job.style;
            let transform=job.matrix.transpose();
            let inst=job.instance.unwrap_or(0)&0x00ff_ffff;
            let vis_flag=(vis_enabled&&job.vis_eligible&&!self.prototype) as u32;
            let foliage_flag=job.foliage as u32;
            let flags=job.instance.is_some()as u32
                | (((self.prototype||job.wind) as u32)<<1)
                | (vis_flag<<2)
                | (foliage_flag<<3)
                | ((clumps&&job.style.noted()) as u32)<<6
                | (inst<<8);
            self.upload.push(Placement{
                row:[transform.x_axis,transform.y_axis,transform.z_axis].map(|v|v.to_array()),
                control:[self.cap as u32,flags,stretch(job.matrix).to_bits(),pixels.to_bits()],
                span:[entry.nodes[0],entry.nodes[1],entry.capacity,uploaded_scale.to_bits()],
            });
        }
        q.write_buffer(&self.placements,0,bytemuck::cast_slice(&self.upload));
        {
            let s=self.readback.lock().unwrap();
            self.kept.follow(q,&self.addresses,&self.offsets,&s.needed,s.frame);
        }
        let places=self.places();
        self.walk.plan(self.elements.iter().zip(&jobs.rows).map(|(e,j)|(e.nodes,j.instance.is_some(),e.posed())),places);
        self.walk.write(q,&self.status,places);
        // Skinned elements pose their node and floor bounds on the GPU from
        // `model_joints` via `pose_skinned_nodes` + `pose_skinned_floors` when
        // `joint_base` is supplied; otherwise fall back to CPU posing.
        if let Some(sk)=&mut self.skinned_gpu{
            sk.upload_meta.clear();
            for (entry,job) in self.elements.iter().zip(&jobs.rows){
                let jb=if entry.skinned{job.joint_base}else{0};
                sk.upload_meta.push([jb,entry.nodes[0],entry.roots,entry.nodes[1]]);
            }
            q.write_buffer(&sk.skin_meta,0,bytemuck::cast_slice(&sk.upload_meta));
        }
        for (e,(entry,job)) in self.elements.iter().zip(&jobs.rows).enumerate(){
            if !entry.skinned||entry.instance.is_none()||job.joint_base!=0{continue}
            let Some((rest,bones))=self.rest.get(&(entry.slot,entry.piece))else{continue};
            let Some((lo,hi))=pose(rest,bones,entry.roots,&job.joints,&mut self.posed)else{continue};
            let first=entry.nodes[0];
            for r in &mut self.posed{
                if r.tree[0]!=u32::MAX{r.tree[0]+=first;}
                r.tree[1]=e as u32;
            }
            q.write_buffer(&self.nodes,u64::from(first)*64,bytemuck::cast_slice(&self.posed));
            let low=self.floor_rows[e];
            let floor=Floor{lower:lo.extend(low.lower[3]).to_array(),upper:hi.extend(low.upper[3]).to_array(),..low};
            q.write_buffer(&self.floors,(e*std::mem::size_of::<Floor>()) as u64,bytemuck::bytes_of(&floor));
        }
        self.cpu_ms=(crate::timestamp()-begin) as f32;
    }

    /// Indices in front of every output, where levels stand unpacked.
    pub(crate) fn front(&self)->usize{self.kept.room}
    /// Nodes that the table has room for.
    pub(crate) fn places(&self)->usize{self.nodes.size() as usize/std::mem::size_of::<Record>()}
    /// Unpack the levels that found a place. Before the first cut of a frame.
    pub fn unpack(&self,d:&Device,e:&mut w::CommandEncoder,indices:&Buffer){
        let outputs=[&self.compacted].into_iter().chain(self.again.iter().map(|a|&a.0)).chain(self.casters.iter().map(|c|&c.compacted)).collect::<Vec<_>>();
        self.kept.unpack(d,e,indices,&outputs);
    }
    /// Empty the counters before a run. The second run of a frame leaves what the
    /// first asked of the shared output, since the depth pass draws all of that.
    pub fn clear(&self,e:&mut w::CommandEncoder,again:bool){
        let asked=ASKED as u64*4;
        if again{
            e.clear_buffer(&self.feedback,0,Some(asked));
            e.clear_buffer(&self.feedback,asked+8,None);
        }else{
            e.clear_buffer(&self.feedback,0,None);
            self.sieve.clear(e,&self.status,self.places());
        }
        e.clear_buffer(&self.sw_queue,0,Some(16));
    }
    /// `occlusion` marks the second run of a frame. It leaves out what the depth of
    /// the first run hides, and draws the rest exactly as the first did.
    /// `view` selects which cached bindings to use, so several views with
    /// their own depth pyramids do not rebuild them every frame.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(&self,device:&Device,pass:&mut w::ComputePass<'_>,uniform:&Buffer,depth:(&w::TextureView,&w::TextureView),indices:&Buffer,joints:Option<&Buffer>,occlusion:bool,view:usize){
        let (depth,wide)=depth;
        let mut cache=self.bindings.borrow_mut();
        if cache.len()<=view{cache.resize_with(view+1,||None)}
        let cached=&mut cache[view];
        let p=&self.pipelines;
        if cached.as_ref().is_none_or(|v|v.depth!=*depth){
            let foresee=group(device,&p.foresee,&[buf(0,uniform),buf(2,&self.placements),buf(3,&self.addresses),buf(11,&self.floors),buf(12,&self.grants)]);
            let sift=self.sieve.bind(device,&p.sift,uniform,[&self.nodes,&self.blocks,&self.placements,&self.status,&self.grants,&self.floors]);
            let classify=group(device,&p.classify,&[buf(0,uniform),buf(1,&self.nodes),buf(2,&self.placements),buf(3,&self.addresses),buf(4,&self.status),buf(12,&self.grants)]);
            let judge=group(device,&p.judge,&[buf(1,&self.nodes),buf(4,&self.status)]);
            let rank=[&p.rank,&p.rank_again].map(|p|group(device,p,&[buf(0,uniform),buf(1,&self.nodes),buf(2,&self.placements),buf(3,&self.addresses),buf(4,&self.status),buf(9,&self.feedback),buf(11,&self.floors),buf(12,&self.grants)]));
            let front=self.kept.room*4;
            let first=(&self.compacted,&self.commands);
            let again=self.again.as_ref().map_or(first,|(indices,draws)|(indices,draws));
            let allocate=[(&p.allocate,first),(&p.allocate_again,again)].map(|(p,(out,draws))|group(device,p,&[buf(2,&self.placements),behind(7,out,front),buf(8,draws),buf(9,&self.feedback),buf(11,&self.floors),buf(12,&self.grants),buf(18,self.sieve.copies())]));
            let levels=[first.0,again.0].map(|out|group(device,&p.levels,&[buf(6,indices),behind(7,out,front),buf(12,&self.grants)]));
            let reject=group(device,&p.reject,&[buf(0,uniform),buf(1,&self.nodes),buf(2,&self.placements),buf(4,&self.status),tex(5,depth),tex(10,wide)]);
            let compact=[first.0,again.0].map(|out|group(device,&p.compact,&[buf(1,&self.nodes),buf(3,&self.addresses),buf(4,&self.status),
                buf(6,indices),behind(7,out,front),buf(9,&self.feedback),buf(12,&self.grants),buf(13,&self.sw_queue)]));
            let skinned=self.skinned_gpu.as_ref().zip(joints).map(|(sk,jbuf)|sk.bind(device,jbuf,[&self.nodes,&self.status,&self.floors]));
            let clumps=self.clumps.as_ref().filter(|c|c.room>0).map(|c|c.bind(device,uniform,
                [&self.placements,&self.addresses,&self.floors,&self.grants,&self.commands,&self.feedback],[indices,&self.compacted],self.kept.room,[depth,wide],
                [joints,self.skinned_gpu.as_ref().and(joints).and(self.skinned_gpu.as_ref()).map(|s|&s.skin_meta)]));
            *cached=Some(Bindings{depth:depth.clone(),foresee,sift,classify,judge,rank,allocate,levels,compact,reject,clumps,skinned});
        }
        let bindings=cached.as_ref().unwrap();
        let poses=self.skinned_gpu.as_ref().zip(bindings.skinned.as_ref()).filter(|_|!occlusion);
        if let Some((sk,poses))=poses{sk.pose_roots(pass,poses,self.walk.posed(),self.elements.len());}
        let walk=self.sieve.groups();
        let clumps=self.clumps.as_ref().zip(bindings.clumps.as_ref()).filter(|(c,_)|c.live.get());
        let rows=self.elements.len();
        if occlusion{
            if let Some((c,bound))=clumps{
                c.catch_up(pass,bound,rows);
                c.live.set(false);
            }
            pass.set_pipeline(&p.reject);
            pass.set_bind_group(0,&bindings.reject,&[]);
        }else{
            pass.set_pipeline(&p.foresee);
            pass.set_bind_group(0,&bindings.foresee,&[]);
            pass.dispatch_workgroups(self.foresight(),1,1);
            // The second run goes through the same blocks.
            pass.set_pipeline(&p.sift);
            pass.set_bind_group(0,&bindings.sift,&[]);
            let (x,y)=self.walk.groups();
            pass.dispatch_workgroups(x,y,1);
            if let Some((sk,poses))=poses{sk.pose_walked(pass,poses,walk);}
            pass.set_pipeline(&p.classify);
            pass.set_bind_group(0,&bindings.classify,&[]);
        }
        pass.dispatch_workgroups_indirect(walk,0);
        pass.set_pipeline(&p.judge);
        pass.set_bind_group(0,&bindings.judge,&[]);
        pass.dispatch_workgroups_indirect(walk,0);
        let run=usize::from(occlusion);
        self.apart.set(occlusion);
        pass.set_pipeline([&p.rank,&p.rank_again][run]);
        pass.set_bind_group(0,&bindings.rank[run],&[]);
        pass.dispatch_workgroups(self.elements.len()as u32,1,1);
        let clumps=clumps.filter(|_|!occlusion);
        if let Some((c,bound))=clumps{c.sort_out(pass,bound);}
        pass.set_pipeline([&p.allocate,&p.allocate_again][run]);
        pass.set_bind_group(0,&bindings.allocate[run],&[]);
        pass.dispatch_workgroups(1,1,1);
        if let Some((c,bound))=clumps{c.copy(pass,bound,rows);}
        pass.set_pipeline(&p.levels);
        pass.set_bind_group(0,&bindings.levels[run],&[]);
        pass.dispatch_workgroups_indirect(self.sieve.copies(),0);
        pass.set_pipeline(&p.compact);
        pass.set_bind_group(0,&bindings.compact[run],&[]);
        pass.dispatch_workgroups_indirect(walk,0);
    }

    /// Workgroups that look at the placements before the walk.
    fn foresight(&self)->u32{
        #[cfg(test)]
        if self.slow{return 0}
        (self.elements.len() as u32).div_ceil(BLOCK as u32)
    }
    pub fn schedule(&self,encoder:&mut w::CommandEncoder){
        // At most three outstanding maps. Never poll or stall the player.
        // A late completion cannot replace a newer request list.
        let mut s=self.readback.lock().unwrap();
        let Some(slot)=s.busy.iter().position(|b|!*b)else{s.skipped+=1;return};
        s.busy[slot]=true;
        drop(s);
        let shared=self.readback.clone();
        let reader=self.ring[slot].clone();
        let frame=self.frame;
        // The levels lie behind the pages.
        let pages=self.offsets.len();
        let count=pages+self.kept.len();
        encoder.copy_buffer_to_buffer(&self.feedback,0,&reader,0,self.feedback.size());
        let cast=self.casters.as_ref().map(|c|c.made);
        if let Some(c)=&self.casters{encoder.copy_buffer_to_buffer(&c.feedback,0,&reader,self.feedback.size(),c.feedback.size());}
        encoder.map_buffer_on_submit(&self.ring[slot],w::MapMode::Read,..,move|ok|{
            let result=if ok.is_ok(){
                let values=reader.slice(..).get_mapped_range().ok().map(|v|words(&v));
                reader.unmap();
                values
            }else{None};
            let mut s=shared.lock().unwrap();
            s.busy[slot]=false;
            if let Some(mut v)=result{
                let casters=v.split_off(v.len()/2);
                s.peak=s.peak.max(f32::from_bits(v[8]));
                s.peak_miss=s.peak_miss.max(f32::from_bits(v[9]));
                s.misses+=u64::from(v[2]);
                s.samples+=1;
                s.cumulative+=u64::from(v[7]);
                // Every sample counts toward page use, not only the newest.
                if s.needed.len()<count{s.needed.resize(count,0);s.seen.resize(count,0);s.missed.resize(count,0);}
                for (page,&mark) in v.iter().skip(FIELDS+count).take(count).enumerate(){
                    if mark!=0{s.needed[page]=s.needed[page].max(frame);s.seen[page]=s.seen[page].max(frame);}
                }
                if cast.is_some(){
                    for (page,&mark) in casters.iter().skip(FIELDS+count).take(count).enumerate(){
                        if mark!=0{s.needed[page]=s.needed[page].max(frame);}
                    }
                    casters::ask(&mut v,&casters,count);
                }
                s.note_requests(&v[FIELDS..FIELDS+count],pages,frame);
                if frame>s.frame{
                    s.frame=frame;s.latest=v;
                    s.cast=cast.unwrap_or(0);
                    s.casters=if cast.is_some(){casters[..FIELDS].to_vec()}else{vec![]};
                }
            }else{s.errors+=1}
        });
    }
    /// Draw every submitted placement, or only those of one style.
    pub fn draw(&self,p:&mut w::RenderPass<'_>,instances:&Buffer,stride:u64,style:Option<Style>){
        let (indices,draws)=self.latest();
        p.set_index_buffer(indices.slice(..),w::IndexFormat::Uint32);
        for(i,item)in self.elements.iter().enumerate(){
            let Some(instance)=item.instance else{continue};
            if style.is_some_and(|k|k!=item.style){continue}
            let offset=stride*u64::from(instance);
            p.set_vertex_buffer(0,instances.slice(offset..offset+stride));
            p.draw_indexed_indirect(draws,(i*COMMAND)as u64);
        }
    }
    /// Whether a page is only handy: a cut says so, or the caller's `ahead`
    /// where no cut asks for it, and none missed it lately. Split views report
    /// in turn, and one may need what the other does not.
    pub fn handy(&self,page:u32,ahead:bool)->bool{
        let s=self.readback.lock().unwrap();
        let (Some(&key),Some(&missed))=(s.latest.get(FIELDS+page as usize),s.missed.get(page as usize))else{return false};
        (key==SPARE||key==0&&ahead)&&(missed==0||missed+crate::residency::HOLD<=s.frame)
    }
    /// Draw the clumps that the second run found in sight after all, of one style.
    #[cfg_attr(target_arch="wasm32",allow(dead_code))]
    pub fn draw_late(&self,p:&mut w::RenderPass<'_>,instances:&Buffer,stride:u64,style:Style){
        p.set_index_buffer(self.compacted.slice(..),w::IndexFormat::Uint32);
        // They stand behind the draws of the first run.
        let rows=self.commands.size()/2;
        for(i,item)in self.elements.iter().enumerate(){
            let Some(instance)=item.instance.filter(|_|item.style==style&&!item.apex.is_empty())else{continue};
            let offset=stride*u64::from(instance);
            p.set_vertex_buffer(0,instances.slice(offset..offset+stride));
            p.draw_indexed_indirect(&self.commands,rows+(i*COMMAND)as u64);
        }
    }
    fn append_demand(&self,out:&mut Vec<(u32,u32)>){
        self.readback.lock().unwrap().pending(&self.included,&self.offsets,out);
    }
    pub fn demand(&self)->Vec<(u32,u32)>{
        let mut out=Vec::new();
        self.append_demand(&mut out);
        out
    }
    pub fn triangles(&self)->usize{
        let s=self.readback.lock().unwrap();
        let hw=s.latest.get(10).copied().unwrap_or(0) as usize;
        let sw=s.latest.get(21).copied().unwrap_or(0) as usize;
        (hw+sw)/3
    }
    /// Latest readback `(sw_clusters, sw_indices, hw_clusters, foliage_dense_clusters)`.
    pub fn sw_stats(&self)->(u32,u32,u32,u32){
        let s=self.readback.lock().unwrap();
        if s.latest.len()<FIELDS{return (0,0,0,0)}
        (s.latest[20],s.latest[21],s.latest[22],s.latest[23])
    }
    pub fn stats(&self,v:&[u32])->Value{
        if v.len()<FIELDS{return Value::Null}
        let mut pages=BTreeSet::new();
        let mut wanted=0;
        let mut needed=0;
        for &page in &self.pages{
            if let Some(&key)=v.get(FIELDS+page as usize){
                if key!=0{pages.insert(page);}
                if key>=0x80000000{wanted+=1;}
            }
            needed+=usize::from(v.get(FIELDS+self.offsets.len()+self.kept.len()+page as usize).is_some_and(|&m|m!=0));
        }
        json!({"selected":v[0],"refined":v[1],"substitutions":v[2],
            "frustum":v[3],"occluded":v[4],"descendants":v[5],
            "inactive":self.elements.iter().filter(|e|e.instance.is_none()).map(|e|e.nodes[1]).sum::<u32>(),"invalidRanges":v[7],
            "projectedError":f32::from_bits(v[8]),"missingError":f32::from_bits(v[9]),"indices":v[10]+v[21],"hwIndices":v[10],
            "pageMisses":wanted,"requested":pages,"neededPages":needed,"pageReferences":v[11],"leafDraws":v[12],"nonemptyCommands":v[13],
            "maxDepth":v[14],"levels":(0..=art::refinement::MAX_DEPTH).filter(|i|v[15]&(1<<i)!=0).collect::<Vec<_>>(),
            "apexDraws":v[16],"shedDraws":v[17],"demand":v[18],"servedBuckets":v[19],
            "swClusters":v[20],"swIndices":v[21],"hwClusters":v[22],"foliageDenseClusters":v[23],"clumpDemand":v[CLUMPED],"clumpIndices":v[CLUMPED+1]})
    }
    pub fn report(&self)->Value{
        let casters=self.casters_report();
        let s=self.readback.lock().unwrap();
        json!({"mode":"gpu-indexed-indirect","nodes":self.nodes_end,"placements":self.elements.len(),"room":[self.room.rows,self.room.nodes,self.room.output],"moves":self.moves,"moving":self.moving.is_some(),
            "pages":self.pages.len(),"resident":self.pages.iter().filter(|&&p|self.offsets[p as usize][1]!=0).count(),
            "frame":self.frame,"feedbackFrame":s.frame,"latest":self.stats(&s.latest),
            "peakError":s.peak,"peakMissingError":s.peak_miss,"substitutions":s.misses,"invalidRanges":s.cumulative,
            "feedbackSamples":s.samples,"skipped":s.skipped,"failed":s.errors,"bufferBytes":self.bytes,
            "commands":self.elements.iter().filter(|e|e.instance.is_some()).count(),"indexCapacity":self.output,"outputLimit":self.cap,
            "wholeCut":self.sizing.whole,"floors":self.sizing.floors,"apexes":self.elements.iter().filter(|e|!e.apex.is_empty()).count(),"errorScale":self.scale(),
            "errorScaleCause":(self.scale()>1.).then(||match self.valve.full{Full::Output=>"output",Full::Pool=>"pool"}),
            "keptLevels":self.kept.held().0,"keptIndices":self.kept.held().1,"keptRoom":self.kept.room,
            "clumps":self.clumps.as_ref().map_or(0,|c|c.held()),"clumpRoom":self.clumps.as_ref().map_or(0,|c|c.room),
            "skinned":self.elements.iter().filter(|e|e.skinned).count(),"skinnedGpu":self.skinned_gpu.is_some(),"casters":casters,"cpuMs":self.cpu_ms})
    }
}

/// Advice on clusters for the report, never a decision: the cooker clusters
/// a model only when its settings ask. Each model says whether it is
/// clustered because it was asked for. A conventional model the author
/// could still turn on also says whether the guidance measured on one Mac
/// in docs/clustered-geometry.md suggests clusters would likely pay, and why.
pub(crate) fn advice(catalog:&art::visual::Catalog)->Value{
    use art::refinement::{ADVICE_MODEL_TRIANGLES as MODEL,ADVICE_SCENE_TRIANGLES as SCENE};
    let n=catalog.models.len();
    let clustered=|i:usize|catalog.hierarchy.iter().any(|g|g.slot as usize==i);
    let reason=|i:usize|catalog.conventional.get(&(i as u32)).map_or("",String::as_str);
    let placements=|i:usize|catalog.slots.iter().filter(|&&s|s as usize==i).count();
    // The finest level the conventional path draws near the camera, or a
    // hierarchy's leaves.
    let triangles=|i:usize|->usize{
        let m=&catalog.models[i];
        if clustered(i){
            catalog.hierarchy.iter().filter(|g|g.slot as usize==i)
                .flat_map(|g|g.nodes.iter().filter(|n|n.child_range().is_empty()))
                .map(|n|n.geometry[2] as usize).sum::<usize>()/3
        }else if let Some(d)=&m.detail{
            d.ranges.iter().map(|r|r[1] as usize).sum::<usize>()/3
        }else{
            m.pieces.iter().map(|p|p.count as usize).sum::<usize>()/3
        }
    };
    // Off unless asked, or turned off: either way the author's to switch on.
    let open=|i:usize|matches!(reason(i),"not requested"|"disabled");
    let dense=(0..n).filter(|&i|(clustered(i)||open(i))&&triangles(i)>=MODEL)
        .map(|i|triangles(i)*placements(i)).sum::<usize>();
    // Built-in shapes have neither: they are not the author's to cluster.
    let models=(0..n).filter(|&i|clustered(i)||!reason(i).is_empty()).map(|i|{
        let (t,copies)=(triangles(i),placements(i));
        let mut entry=json!({"slot":i,"source":catalog.models[i].source,"placements":copies,"sourceTriangles":t,
            "clustered":clustered(i),"asked":clustered(i)||!open(i)});
        if clustered(i){
            entry["reason"]=json!("asked for");
        }else if open(i){
            let (pays,why)=if t<MODEL{
                (false,format!("{t} source triangles, below about {MODEL}: clusters seldom pay at this size"))
            }else if dense<SCENE{
                (false,format!("{dense} source triangles across the placements of the scene's dense models, below about {SCENE}: a light scene"))
            }else{
                (true,format!("{t} source triangles and {dense} across the placements of the scene's dense models: likely to pay where these copies are seen near the camera"))
            };
            entry["reason"]=json!(reason(i));
            entry["likelyPays"]=json!(pays);
            entry["advice"]=json!(why);
        }else{
            // Asked for, but the cooker could not honour the request.
            entry["reason"]=json!(reason(i));
        }
        entry
    }).collect::<Vec<_>>();
    json!({"guidance":{"modelTriangles":MODEL,"sceneTriangles":SCENE,"measuredOn":"one Mac","details":"docs/clustered-geometry.md"},
        "denseTriangles":dense,"models":models})
}

pub(crate) fn words(raw:&[u8])->Vec<u32>{
    raw.chunks_exact(4).map(|v|u32::from_le_bytes(v.try_into().unwrap())).collect()
}

#[cfg(test)]
mod tests{
    #[test]
    fn sparse_requests_follow_the_newest_cut_and_live_residency(){
        let mut read=super::Readback{missed:vec![0;8],..Default::default()};
        let pages=[false,true,false,true,false,true,true];
        let mut offsets=[[0;2];7];
        let keys=[0,super::SPARE,100,0,0,124,143,200];
        read.note_requests(&keys,7,10);
        read.frame=10;
        // An older read can inform residency but cannot replace newer requests.
        read.note_requests(&[0,0,0,245,0,0,0,0],7,8);
        assert_eq!(read.missed[3],8);
        assert_eq!(read.missed[7],10);
        let mut pending=vec![];
        offsets[5][1]=1;
        read.pending(&pages,&offsets,&mut pending);
        assert_eq!(pending,[(super::SPARE,1),(143,6)]);
        offsets[5][1]=0;
        pending.clear();
        read.pending(&pages,&offsets,&mut pending);
        assert_eq!(pending,[(super::SPARE,1),(124,5),(143,6)]);
        read.note_requests(&[0;8],7,11);
        assert!(read.requests.is_empty());
    }
    use super::*;
    use art::refinement::Node;
    #[test]
    fn advice_says_why_for_each_model_and_decides_nothing(){
        use art::visual::{Catalog,Model,Piece};
        let model=|source:&str,triangles:u32|Model{source:source.into(),
            pieces:vec![Piece{count:triangles*3,..Default::default()}],..Default::default()};
        let mut catalog=Catalog{models:vec![model("asked",0),model("dense",70_000),model("small",3_000),model("walker",90_000),model("box",12)],
            ..Default::default()};
        let leaf=Node{min:[0.;3],max:[1.;3],geometry:[0,0,300],children:[0;2],error:0.};
        catalog.hierarchy.push(art::refinement::Group{slot:0,roots:1,nodes:vec![leaf],..Default::default()});
        catalog.conventional=[(1,"not requested"),(2,"not requested"),(3,"animated")].into_iter().map(|(k,v)|(k,v.to_string())).collect();
        catalog.slots=vec![0,1,1,1,1,2,3,4];
        let a=advice(&catalog);
        let m=a["models"].as_array().unwrap();
        // The built-in box is not the author's to cluster.
        assert_eq!(m.iter().map(|m|m["source"].as_str().unwrap()).collect::<Vec<_>>(),["asked","dense","small","walker"]);
        assert_eq!((m[0]["clustered"].clone(),m[0]["reason"].clone()),(json!(true),json!("asked for")));
        assert!(m[0].get("likelyPays").is_none());
        assert_eq!(a["denseTriangles"],280_000);
        assert_eq!((m[1]["likelyPays"].clone(),m[1]["asked"].clone()),(json!(true),json!(false)));
        assert_eq!(m[2]["likelyPays"],false);
        // A request the cooker could not honour says why, with no guess.
        assert_eq!((m[3]["asked"].clone(),m[3]["reason"].clone()),(json!(true),json!("animated")));
        assert!(m[3].get("likelyPays").is_none());
        // Two copies make a light scene.
        catalog.slots=vec![0,1,1,2,3,4];
        let a=advice(&catalog);
        assert_eq!(a["models"][1]["likelyPays"],false);
        assert!(a["models"][1]["advice"].as_str().unwrap().contains("light scene"));
    }
    #[test]
    fn repeated_placements_have_independent_cuts_and_share_page_addresses(){
        use art::refinement::{MAX_CUT_INDICES, MAX_PLACED_GROUPS};
        let root=Node{min:[-1.;3],max:[1.;3],geometry:[0,9,3],children:[1,2],error:0.12};
        let first=Node{geometry:[32,0,6],children:[0;2],error:0.,..root};
        let second=Node{geometry:[32,6,9],..first};
        let mut group=Group{nodes:vec![root,first,second],slot:5,piece:1,roots:1,pixels:1.25,..Default::default()};
        let mut jobs=Jobs::default();
        for tag in [2000,2100]{jobs.add(0,tag);}
        let (records,draws,floors,sizing)=flatten(std::slice::from_ref(&group),&jobs,Limits::PORTABLE).unwrap();
        // Each copy starts a block. Its nodes lead, and nothing else is there.
        assert_eq!((records.len(),records.iter().filter(|r|r.mesh[2]!=0).count()),(2*BLOCK,6));
        assert_eq!(sizing,Sizing{whole:30,floors:6,largest:15});
        assert_eq!(floors[0].range,[9,3,0,0]);
        assert_eq!(records[0].mesh,[0,9,3,32]);
        assert_eq!(records[1].mesh,records[BLOCK+1].mesh);
        assert_eq!(records[BLOCK].tree,[u32::MAX,1,0,0]);
        assert_eq!(records[BLOCK+1].tree,[BLOCK as u32,1,0,1]);
        assert_eq!((draws[1].floor,draws[1].tag,draws[1].nodes),([9,3],2100,[BLOCK as u32;2]));
        group.support=vec![[12,6]];
        let (rows,_,_,again)=flatten(std::slice::from_ref(&group),&jobs,Limits::PORTABLE).unwrap();
        assert_eq!(again,sizing);
        assert_eq!(rows[BLOCK].tree,[u32::MAX,1,12,6<<8]);
        assert_eq!(rows[BLOCK+1].tree,[BLOCK as u32,1,0,1]);
        // The coarsest apex level replaces the roots as the floor, and the
        // cut may choose any level.
        group.apex=vec![art::refinement::Apex{page:0,first:18,count:6,error:0.2,closed:0},art::refinement::Apex{page:0,first:24,count:3,error:0.5,closed:0}];
        let (_,draws,floors,_)=flatten(std::slice::from_ref(&group),&jobs,Limits::PORTABLE).unwrap();
        assert_eq!((draws[0].floor,&draws[0].apex[..]),([24,3],&[[0,18,6],[0,24,3]][..]));
        assert_eq!((floors[0].range,floors[0].first,floors[0].count,floors[0].error),([24,3,2,0],[18,24,0,0,0,0,0,0],[6,3,0,0,0,0,0,0],[0.2,0.5,0.,0.,0.,0.,0.,0.]));
        group.nodes[2].geometry[2]=MAX_CUT_INDICES as u32;
        assert!(flatten(std::slice::from_ref(&group),&jobs,Limits::PORTABLE).is_err());
        // Desktop-native builds accept cut indices past the portable 16M cap.
        assert!(flatten(std::slice::from_ref(&group),&jobs,Limits::NATIVE).is_ok());
        // Thousands of copies fit while their floors do: the limit is on
        // the shared output, no longer on every full cut together.
        group.nodes[2].geometry[2]=6000;
        let mut crowd=Jobs::default();
        for tag in 0..MAX_PLACED_GROUPS as u32{crowd.add(0,tag);}
        let (_,_,_,sizing)=flatten(std::slice::from_ref(&group),&crowd,Limits::PORTABLE).unwrap();
        assert!(sizing.whole>MAX_CUT_INDICES&&sizing.floors+sizing.largest<=MAX_CUT_INDICES);
        crowd.add(0,0);
        assert!(flatten(std::slice::from_ref(&group),&crowd,Limits::PORTABLE).is_err());
        // Desktop-native builds accept placements past the portable 16,384 cap.
        assert!(flatten(&[group],&crowd,Limits::NATIVE).is_ok());
        jobs.submit(1,5,Mat4::IDENTITY);
        assert_eq!(jobs.rows[1].instance,Some(5));
        jobs.reset();
        assert!(jobs.rows.iter().all(|v|v.instance.is_none()));
    }
    #[test]
    fn posed_skinned_bounds_follow_each_joint_and_enclose_every_child(){
        use art::refinement::Bone;
        // A root over two leaves. Joint 0 weights the left leaf, joint 1
        // the right one; the root holds both.
        let root=Node{min:[-1.,0.,0.],max:[1.,1.,0.],geometry:[0,0,3],children:[1,2],error:0.1};
        let left=Node{min:[-1.,0.,0.],max:[0.,1.,0.],geometry:[32,0,3],children:[0;2],error:0.};
        let right=Node{min:[0.,0.,0.],max:[1.,1.,0.],geometry:[32,3,3],..left};
        let l=Bone(0,[-1.,0.,0.],[0.,1.,0.]);
        let r=Bone(1,[0.,0.,0.],[1.,1.,0.]);
        let group=Group{nodes:vec![root,left,right],roots:1,pixels:1.,bones:vec![vec![l,r],vec![l],vec![r]],..Default::default()};
        let mut jobs=Jobs::default();
        jobs.add(0,7);
        let (mut records,elements,_,_)=flatten(std::slice::from_ref(&group),&jobs,Limits::PORTABLE).unwrap();
        records.truncate(3);
        let bones=joints(&group);
        assert_eq!((elements[0].skinned,elements[0].roots,bones.len()),(true,1,4));
        // Joint 1 turns the right leaf up a quarter turn about the origin
        // and doubles it: the posed root reaches above its rest box.
        let lift=Mat4::from_rotation_z(art::FRAC_PI_2)*Mat4::from_scale(Vec3::splat(2.));
        let mut out=vec![];
        let (lo,hi)=pose(&records,&bones,1,&[Mat4::IDENTITY,lift],&mut out).unwrap();
        assert_eq!(out[1].lower,[-1.,0.,0.,0.]);
        let close=|a:[f32;4],b:[f32;4]|a.iter().zip(b).all(|(x,y)|(x-y).abs()<1e-5);
        assert!(close(out[2].lower,[-2.,0.,0.,0.])&&close(out[2].upper,[0.,2.,0.,1.]));
        assert!(close(out[0].lower,[-2.,0.,0.,0.2])&&close(out[0].upper,[0.,2.,0.,1.]));
        assert!((lo-Vec3::new(-2.,0.,0.)).length()<1e-5&&(hi-Vec3::new(0.,2.,0.)).length()<1e-5);
        // The posed parent holds both posed children.
        for c in [1,2]{
            assert!((0..3).all(|k|out[0].lower[k]<=out[c].lower[k]&&out[c].upper[k]<=out[0].upper[k]));
        }
        // A joint the pose lacks leaves the rest bounds alone.
        assert!(pose(&records,&bones,1,&[Mat4::IDENTITY],&mut out).is_none());
    }
    #[test]
    fn the_shared_output_holds_every_floor_and_never_exceeds_every_cut(){
        let s=Sizing{whole:900,floors:120,largest:300};
        assert_eq!(s.output(500),500);
        assert_eq!(s.output(100),420);
        assert_eq!(s.output(5000),900);
    }
    #[test]
    fn transformed_error_is_conservative_under_nonuniform_parent_scales(){
        let a=Mat4::from_scale(art::vec3(1.,4.,0.5));
        assert_eq!(stretch(a),4.);
        let matrix=a*Mat4::from_rotation_z(0.83)*Mat4::from_scale(art::vec3(2.,0.2,3.));
        for i in 0..128{
            let t=i as f32*art::TAU/128.;
            let v=art::vec3(t.cos(),t.sin(),(7.*t).cos()).normalize();
            assert!(stretch(matrix)>=matrix.transform_vector3(v).length());
        }
        assert_eq!(std::mem::size_of::<Record>(),64);
        assert_eq!(std::mem::size_of::<Placement>(),80);
        assert_eq!(std::mem::size_of::<Floor>(),176);
        assert_eq!(words(&[1,2,3,4]),[0x04030201]);
    }
    #[test]
    fn a_picture_full_of_triangles_draws_coarser_but_only_so_far(){
        let mut valve=Valve::default();
        // The city from afar: twice the error takes a fifth of the triangles.
        let density=|scale:f32|5.*scale.powf(-0.3);
        for frame in 1..200{valve.follow(crowded(density(valve.scale),valve.scale),0.,frame,frame)}
        assert!(valve.scale>1.5&&valve.scale<=DENSE_MOST,"{}",valve.scale);
        let held=valve.scale;
        // As little as this could be drawn finer, and is once there is less to see.
        for frame in 200..220{valve.follow(crowded(1.6,valve.scale),0.,frame,frame)}
        assert_eq!(valve.scale,held);
        for frame in 220..300{valve.follow(crowded(0.5,valve.scale),0.,frame,frame)}
        assert_eq!(valve.scale,1.);
        // A full pool may go further, and this does not hold it there.
        assert_eq!(crowded(5.,2.4),0.);
    }
    #[test]
    fn the_error_scale_widens_for_a_full_pool_and_does_not_swing(){
        let need=|output,pool,settled,refused|Need{output,pool,settled,refused};
        // A full output acts on every reading, a full pool once old marks end.
        assert_eq!(need(1.2,0.,false,0.).scale(1.),1.25);
        assert_eq!(need(0.1,1.2,false,0.).scale(1.),1.);
        assert_eq!(need(0.1,1.2,true,0.).scale(1.),1.25);
        assert_eq!(need(0.1,3.,true,0.).scale(15.),16.);
        // Back to the full picture, with room in both.
        assert_eq!(need(0.1,0.1,false,0.).scale(1.05),1.);
        assert_eq!(need(0.8,0.1,true,0.).scale(1.5),1.5);
        assert!(need(0.7,0.1,true,0.).scale(1.5)<1.5);
        assert_eq!(need(0.1,0.8,true,0.).scale(1.5),1.5);
        assert_eq!(need(0.1,0.5,false,0.).scale(1.5),1.5);
        assert!(need(0.1,0.5,true,0.).scale(1.5)<1.5);
        // Not back to a scale that crowded the pool.
        assert_eq!(need(0.1,0.5,true,1.2).scale(1.25),1.25);
        assert!(need(0.1,0.5,true,1.).scale(1.25)<1.25);
    }
    #[test]
    fn a_pool_that_is_too_small_again_and_again_widens_the_error_scale(){
        // Frames until the scale widens when the pool is too small for the
        // first `full` out of every `period` frames, and the scale at the end.
        let run=|full:u64,period:u64,enough:f32|{
            let (mut v,mut first)=(Valve::default(),None);
            for f in 1..4000u64{
                let pool=if f>40&&(f-41)%period<full&&v.scale<enough{1.08}else{0.94};
                v.follow(0.,pool,f,f+2);
                if v.scale>1.&&first.is_none(){first=Some(f-40)}
            }
            (first,v.scale)
        };
        // In a row it takes two spans of `HOLD`, and one more for each step.
        assert_eq!(run(4000,4000,1.2),(Some(16),1.25));
        let mut v=Valve::default();
        let steps=(1..60u64).filter(|&f|{let was=v.scale;v.follow(0.,if f>20{1.5}else{0.5},f,f);v.scale>was}).collect::<Vec<_>>();
        assert_eq!(steps[..3],[36,44,52]);
        // A far cascade is drawn for 8 frames out of 32. The third time does it.
        assert_eq!(run(8,32,1.2),(Some(70),1.25));
        assert_eq!(run(8,32,1.5).1,1.25*1.25);
        // A short crowding that hardly ever comes back changes nothing.
        assert_eq!(run(15,4000,9.),(None,1.));
        assert_eq!(run(8,128,9.),(None,1.));
    }
}

impl crate::stream::Resources{
    pub(crate) fn cuts(&self)->impl Iterator<Item=(&Cuts,&Buffer)>{
        self.instances.cuts.iter().map(|v|(v,&self.source)).chain(
            self.visuals.iter().flat_map(|model|model.cuts.iter().map(|v|(v,&model.indices))))
    }
    pub(crate) fn cuts_with_joints(&self)->impl Iterator<Item=(&Cuts,&Buffer,Option<&Buffer>)>{
        self.instances.cuts.iter().map(|v|(v,&self.source,None)).chain(
            self.visuals.iter().flat_map(|model|model.cuts.iter().map(|v|(v,&model.indices,Some(&model.joints)))))
    }
    /// `local` are the tags of actors that `Visuals::local_decals` found.
    /// `sight` is how many pixels the picture has.
    pub(crate) fn prepare_cuts(&mut self,q:&Queue,sight:f32,pixels:f32,vis_enabled:bool,local:&[u32],error_scale:f32){
        if let Some(c)=self.visuals.as_mut().and_then(|v|v.cuts.as_mut()){c.sight(sight);}
        self.instances.prepare_cut(q,pixels,error_scale);
        if let Some(v)=&mut self.visuals{v.prepare_cut(q,pixels,vis_enabled,local,error_scale);}
        self.release();
    }
    /// Let the page pool follow its budget. True when its buffers changed.
    #[cfg(not(target_arch="wasm32"))]
    pub(crate) fn fit_pool(&mut self,q:&Queue)->bool{
        self.visuals.as_mut().is_some_and(|v|v.fit_pool(q))
    }
    pub(crate) fn pending_pages(&self)->Vec<u32>{
        let mut requested=Vec::new();
        for (cut,_) in self.cuts(){cut.append_demand(&mut requested)}
        let [models,later]=self.visuals.as_ref().map(|v|v.missing_models()).unwrap_or_default();
        let handy=self.visuals.iter().flat_map(|v|v.handy()).collect::<Vec<_>>();
        if requested.is_empty()&&models.is_empty()&&later.is_empty()&&handy.is_empty(){return self.requests.clone()}
        requested.sort_unstable_by_key(|&(priority,page)|(std::cmp::Reverse(priority),page));
        let mut out=Vec::with_capacity(requested.len()+self.requests.len());
        // A large feedback set may mention each page several times. Seed a
        // bounded direct index for the common case. Sparse IDs fall back to
        // ordinary set membership so no untrusted ID controls allocation.
        let count = if requested.len()+self.requests.len()+handy.len()>96 {
            self.manifest.pages.last().map_or(0,|p|p.id.min(65535)as usize+1)
        }else{0};
        let mut touched=vec![false;count];
        if count>0{
            for &id in &self.resident{
                if let Some(t)=touched.get_mut(id as usize){*t=true}
            }
        }
        let mut seen=BTreeSet::new();
        // The pages wanted most share the room there is. The others wait until
        // the cut lets a resident page go, instead of being fetched and refused.
        // A visible breakable can replace idle pages before the first
        // frame of a hit. Other speculative detail uses only free runs.
        // Pages outside the pool always have room.
        let mut pool=self.visuals.as_ref().and_then(|v|v.vacancy());
        enum Priority{Draw,Replacement,Spare}
        use Priority::*;
        let mut add=|id,priority|{
            if let Some(t)=touched.get_mut(id as usize){
                if std::mem::replace(t,true){return}
            }else if self.resident.contains(&id)||!seen.insert(id){return}
            if let Some((r,[vacancy,staged,free]))=&mut pool&&let Some(&size)=r.sizes.get(&id){
                let fits=match priority{
                    Draw=>vacancy.holds(size),
                    Replacement=>staged.holds(size),
                    Spare=>free.holds(size)&&r.open(size),
                };
                if !fits{return}
                vacancy.take(size);
                staged.take(size);
                free.take(size);
            }
            out.push(id)
        };
        for &(_,id) in requested.iter().filter(|v|v.0>=0x80000000){add(id,Draw)}
        for id in models{add(id,Draw)}
        for &id in &self.requests{add(id,Draw)}
        for &(_,id) in requested.iter().filter(|v|v.0>SPARE){add(id,Draw)}
        for id in later{add(id,Draw)}
        for id in handy{add(id,Replacement)}
        for &(_,id) in requested.iter().filter(|v|v.0==SPARE){add(id,Spare)}
        out
    }
}
