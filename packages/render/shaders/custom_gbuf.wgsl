// Lean material-only thin G-buffer shader for Phase 3 programmable custom
// Master Materials. Linked ONLY with `global.wgsl` (+ optional detail/virtual
// tiles and deformation streams) — ZERO local lights, ZERO sun shadows, ZERO
// DDGI probes, ZERO ray-tracing/BVH code.
//
// Entry points:
//   - Vertex:   `visual`, `visual_depth`, `visual_near`, `visual_far`
//   - Fragment: `coverage`, `id_coverage`, `solid_coverage`, `solid_depth`,
//               `visual_cutout`, `custom_gbuf_surface`, `custom_gbuf_holes`

@group(0) @binding(8) var material_map:texture_2d<f32>;
@group(0) @binding(9) var tile_sampler:sampler;
@group(0) @binding(10) var materials_rgb:texture_2d_array<f32>;
@group(0) @binding(11) var materials_orm:texture_2d_array<f32>;
// Match material::MAX_LAYERS, visual::RTT_SLOT_BASE and MAX_RENDER_TARGETS.
const MATERIAL_COUNT=2016u;
const MODEL_LAYER_END=64u+MATERIAL_COUNT;
const RTT_FIRST=MATERIAL_COUNT+1u;
struct LayerTable{ layer:array<vec4f,MATERIAL_COUNT> }
@group(0) @binding(12) var<uniform> surfaces:LayerTable;
@group(0) @binding(29) var<storage,read> clusters:array<u32>;
/*OE_MATERIAL_DETAIL*/
/*OE_MATERIAL_VIRTUAL*/

fn surface_color(slot:u32,p:vec2f,lod:f32)->vec4f{
    /*OE_VIRTUAL_COLOR*/
    /*OE_DETAIL_COLOR*/
    return textureSampleLevel(materials_rgb,tile_sampler,p,i32(slot),lod);
}
struct SurfaceSample{
    base:vec3f, alpha:f32, detail:vec2f, roughness:f32, metal:f32
}
fn baked(slot:u32,p:vec2f,span:f32)->SurfaceSample{
    /*OE_VIRTUAL_PAIR*/
    let config=surfaces.layer[slot];
    let lod=max(config.y,log2(max(.001,span*config.w))-.36);
    var tex:vec4f;
    var nrm:vec4f;
    /*OE_DETAIL_PAIR*/{
        tex=textureSampleLevel(materials_rgb,tile_sampler,p,i32(slot),lod);
        nrm=textureSampleLevel(materials_orm,tile_sampler,p,i32(slot),lod);
    }
    let tangent=max(vec2f(-1.),(nrm.xy*255.-128.)/127.);
    return SurfaceSample(rgb(tex.rgb),tex.a,tangent,nrm.z,nrm.w);
}
fn baked_grad(slot:u32,p:vec2f,ds:vec2f,dt:vec2f)->SurfaceSample{
    /*OE_VIRTUAL_GRAD*/
    return baked(slot,p,max(length(ds),length(dt)));
}
fn detail_tex(p:vec2f,lod:f32)->vec4f{
    return textureSampleLevel(material_map,tile_sampler,p,lod);
}

var<private> vertex_frame:vec4f;
fn frame_axes(n:vec3f)->mat2x3f{
    let tangent=normalize(vertex_frame.xyz-n*dot(n,vertex_frame.xyz)+vec3f(1e-12,0.,0.));
    return mat2x3f(tangent,cross(n,tangent)*vertex_frame.w);
}
fn cotangent(n:vec3f,delta:vec2f,dx:vec3f,dy:vec3f,s:vec2f,t:vec2f)->vec3f{
    if vertex_frame.w!=0.{
        let axes=frame_axes(n);
        return normalize(n*sqrt(max(.035,1.-dot(delta,delta)))+axes[0]*delta.x+axes[1]*delta.y);
    }
    let a=cross(dy,n);
    let b=cross(n,dx);
    let tangent=a*s.x+b*t.x;
    let bitangent=a*s.y+b*t.y;
    let inv=inverseSqrt(max(1e-15,max(dot(tangent,tangent),dot(bitangent,bitangent))));
    return normalize(n*sqrt(max(.035,1.-dot(delta,delta)))+(bitangent*delta.y-tangent*delta.x)*inv);
}
/*OE_CUSTOM_MATERIAL_DECLS*/

struct Varying{
   @invariant @builtin(position) pos:vec4f,
   @location(0) p:vec3f,
   @location(1) n:vec3f,
   @location(2) albedo:vec4f,
   @location(3) uv:vec2f,
   @location(4) @interpolate(flat) props:vec4u,
   @location(5) @interpolate(flat) dye:vec4f,
   @location(6) @interpolate(flat) data:vec4f,
   @location(7) old:vec4f,
   @location(8) vertex_mask:f32,
   @location(9) flow:vec3f,
   @location(10) tangent:vec4f,
   @location(11) @interpolate(flat) slab:vec4u,
   @location(12) blend_v:f32,
   @location(13) @interpolate(flat) custom_mat:vec4u,
   @location(14) local_p:vec3f,
   @location(15) local_n:vec3f,
}
struct Pixel{
   @location(0) color:vec4f,
   @location(1) motion:vec4f,
   /*OE_SIGNAL_FIELDS*/
}
struct CustomGbufOut{
   @location(0) gbuf0:vec4u,
   @location(1) gbuf1:vec4u,
}

struct ModelInstance {
    mx:vec4f, my:vec4f, mz:vec4f,
    lx:vec4f, ly:vec4f, lz:vec4f,
    tint:vec4f,
    glow:vec4f,
    response:vec4f,
    refs:vec4u,
    uv_xform:vec4f,
    custom_mat:vec4u,
}
// Whether each triangle that this program draws only moves as a whole:
// `plain_model` holds for its model. notes.rs makes such a copy of the program
// that fills the screen, which leaves out what bends a vertex.
const PLAIN:bool=false;
struct ModelJoint{current:mat4x4f,old:mat4x4f}
@group(0) @binding(14) var<storage,read> model_joints:array<ModelJoint>;
@group(0) @binding(15) var<storage,read> model_instances:array<ModelInstance>;
@group(0) @binding(26) var<storage,read> model_deltas:array<u32>;
struct ShapeSample{point:vec3f,normal:vec3f,previous:vec3f,wrinkle:u32}
/*OE_STREAM_FUNCTIONS*/

fn morph_address(tag:u32,vertex:u32)->u32{
    if (tag & 0x80000000u)==0u {return tag+vertex*3u;}
    let first=tag & 0x7fffffffu;
    let table=first+(vertex>>6u)*3u;
    let high=(vertex & 32u)!=0u;
    let bit=1u<<(vertex & 31u);
    let lo=model_deltas[table+1u];
    let mask=select(lo,model_deltas[table+2u],high);
    if (mask & bit)==0u {return 0u;}
    let rank=countOneBits(mask & (bit-1u))+select(0u,countOneBits(lo),high);
    return first+(model_deltas[table]+rank)*3u;
}
fn morph_vertex(v:ModelVertex,refs:u32,index:u32)->ShapeSample{
    var result=ShapeSample(v.pos,v.norm.xyz,v.pos,0u);
    var row=refs>>8u;
    /*OE_STREAM_MORPH*/
    if row==0u {return result;}
    let head=(row-1u)*4u;
    let vertex=index-model_deltas[head];
    let count=model_deltas[head+1u];
    result.wrinkle=model_deltas[head+3u];
    for(var i=0u;i<count;i++){
        let base=head+(i+1u)*4u;
        let first=morph_address(model_deltas[base],vertex);
        if first==0u {continue;}
        let scale=bitcast<f32>(model_deltas[base+1u]);
        let weight=bitcast<f32>(model_deltas[base+2u]);
        let prior=bitcast<f32>(model_deltas[base+3u]);
        let xy=unpack2x16snorm(model_deltas[first]);
        let zx=unpack2x16snorm(model_deltas[first+1u]);
        let yz=unpack2x16snorm(model_deltas[first+2u]);
        let delta=vec3f(xy,zx.x)*scale;
        result.point+=delta*weight;
        result.previous+=delta*prior;
        result.normal+=vec3f(zx.y,yz)*(weight*2.);
    }
    if dot(result.normal,result.normal)<1e-12 {result.normal=vec3f(0.,1.,0.);}
    return result;
}
fn morph_point(v:ModelVertex,refs:u32,index:u32)->vec3f{
    var point=v.pos;
    var row=refs>>8u;
    /*OE_STREAM_MORPH*/
    if row==0u {return point;}
    let head=(row-1u)*4u;
    let vertex=index-model_deltas[head];
    let count=model_deltas[head+1u];
    for(var i=0u;i<count;i++){
        let base=head+(i+1u)*4u;
        // The row can be active solely for the preceding pose.
        let weight=bitcast<f32>(model_deltas[base+2u]);
        if weight==0.{continue;}
        let first=morph_address(model_deltas[base],vertex);
        if first==0u {continue;}
        let scale=bitcast<f32>(model_deltas[base+1u]);
        let xy=unpack2x16snorm(model_deltas[first]);
        let zx=unpack2x16snorm(model_deltas[first+1u]);
        let delta=vec3f(xy,zx.x)*scale;
        point+=delta*weight;
    }
    return point;
}
const SLAB_FLAG:u32=0x80000000u;
fn slab_for(refs:u32)->vec4u{
    var row=refs>>8u;
    /*OE_STREAM_MORPH*/
    if PLAIN||row==0u{return vec4u(0u);}
    let head=(row-1u)*4u;
    let tag=model_deltas[head+2u];
    if (tag&SLAB_FLAG)==0u{return vec4u(0u);}
    let s=((tag&0x7fffffffu)-1u)*4u;
    return vec4u(model_deltas[s],model_deltas[s+1u],model_deltas[s+2u],model_deltas[s+3u]);
}
fn slab_displacement(local_p:vec3f,world_n:vec3f,slab:vec4u)->vec3f{
    let scale_bits=slab.w&2047u;
    if scale_bits==0u{return vec3f(0.);}
    let scale=f32(scale_bits)*(.25/2047.);
    let freq=f32(((slab.w>>11u)&63u)+1u)*.5;
    let q=local_p*freq;
    let w0=sin(q.x*TAU)*cos(q.z*TAU)+.5*sin((q.y*1.31+q.x*.73)*TAU);
    let w1=.35*sin((q.x*2.17-q.z*1.83)*TAU)*cos((q.y*1.91+q.z*1.47)*TAU);
    let h=sat(.5+.33*(w0+w1));
    return normalize(world_n+vec3f(1e-20))*(h*scale);
}
fn affine(x:vec4f,y:vec4f,z:vec4f)->mat4x4f{
    return transpose(mat4x4f(x,y,z,vec4f(0.,0.,0.,1.)));
}
fn model_joint(index:u32,previous:bool)->mat4x4f{
    if previous{return model_joints[index].old;}
    return model_joints[index].current;
}
const JOINT_MASK=0x000fffffu;
fn deform(v:ModelVertex,instance:ModelInstance,previous:bool)->mat4x4f{
    var m=affine(instance.mx,instance.my,instance.mz);
    if previous{m=affine(instance.lx,instance.ly,instance.lz);}
    /*OE_STREAM_SKIN_BYPASS*/
    let joint_base=instance.refs.y&JOINT_MASK;
    if joint_base==0u{return m;}
    let joint=v.joints+vec4u(joint_base-1u);
    let weights=v.weights;
    var skin=model_joint(joint.x,previous)*weights.x;
    if weights.y>0.{skin+=model_joint(joint.y,previous)*weights.y;}
    if weights.z>0.{skin+=model_joint(joint.z,previous)*weights.z;}
    if weights.w>0.{skin+=model_joint(joint.w,previous)*weights.w;}
    return m*skin;
}
fn transform_normal(m:mat4x4f,n:vec3f)->vec3f{
    let x=m[0].xyz;let y=m[1].xyz;let z=m[2].xyz;
    let right=cross(y,z);
    let normal=mat3x3f(right,cross(z,x),cross(x,y))*n;
    let sign_det=select(1.,-1.,dot(x,right)<0.);
    return normalize(normal*sign_det+vec3f(1e-20));
}
struct Coating { family:u32, weight:f32, rough:f32, reflectance:f32 }
// Set in custom_mat.z of a skinned piece when one joint alone carries each of
// its triangles, as with the parts of a building that breaks. Match visual.rs.
const ONE_JOINT=134217728u;
// Set in custom_mat.z of a solid piece that thins out in a grain. data.w is the
// share of its pixels that stay. Match instance_rows.
const SOLID_FADE=536870912u;
// Nothing streams or morphs it, neither joints, wind nor its material bend its
// triangles, it has no slab and no strands, and its surface is the ordinary one.
fn plain_model(instance:ModelInstance)->bool{
    return ((instance.refs.y&JOINT_MASK)==0u||(instance.custom_mat.z&ONE_JOINT)!=0u)&&(instance.custom_mat.z&16u)==0u&&(instance.refs.w>>8u)==0u&&(instance.refs.z&0x1fc0700u)==0u&&instance.glow.w>=0.;
}
fn coating(bits:u32)->Coating{
    let ior=1.+1.5*f32(bits>>25u)/127.;
    if PLAIN{return Coating(0u,f32((bits>>11u)&127u)/127.,0.,sq((ior-1.)/(ior+1.)));}
    return Coating((bits>>8u)&7u,f32((bits>>11u)&127u)/127.,f32((bits>>18u)&127u)/127.,sq((ior-1.)/(ior+1.)));
}
fn fibre_flow(norm:vec4f)->vec3f{
    let step=round(norm.w*127.);
    if step==0.{return vec3f(0.);}
    let n=normalize(norm.xyz);
    let side=normalize(cross(n,select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(norm.y)*127.>114.5)));
    let angle=(step-.5*sign(step))*.024736950;
    return side*cos(angle)+cross(n,side)*sin(angle);
}
fn skin_depth(w:f32)->f32{
    let step=round(w*127.);
    return select(1.,.0005*exp2((step-1.)/18.),step>0.);
}
const STRAND_PIXELS=1.;
struct Strand{shift:vec3f,cover:f32}
fn strand_face(p:vec3f,n:vec3f,along:vec3f,half:f32)->Strand{
    let t=normalize(along+vec3f(0.,1e-12,0.));
    let flat=normalize(cross(normalize(n+vec3f(0.,1e-12,0.)),t)+vec3f(1e-12,0.,0.));
    let centre=p-flat*half;
    let side=normalize(cross(f.eye.xyz-centre,t)+vec3f(1e-12,0.,0.));
    let least=.5*STRAND_PIXELS*max((f.clip*vec4f(centre,1.)).w,0.)/f.lens.x;
    let wide=max(abs(half),least);
    return Strand(centre+side*(sign(half)*wide)-p,sat(abs(half)/max(wide,1e-12)));
}
fn strand_dither(p:vec2f,own:f32)->f32{
    let phase=fract(dot(f.lens.yz*f.screen.xy,vec2f(.754877669,.569840296)));
    return fract(52.9829189*fract(dot(floor(p),vec2f(.06711056,.00583715)))+phase+own*97.618034);
}
fn model_wind(rest_p:vec3f,root:vec3f,norm_w:f32,refs_z:u32,flags:u32,t:f32)->vec3f{
    let fam=(refs_z>>8u)&7u;
    if fam!=0u&&fam!=6u{return vec3f(0.);}
    let amp_bits=(refs_z>>18u)&127u;
    let w=max(0.,norm_w);
    let wind=f.weather.x;
    if amp_bits==0u||w<=0.||wind==0.{return vec3f(0.);}
    let a=f32(amp_bits)/127.;
    let amp=2.*a*a;
    // Sub-centimetre flutter is packed separately when the usual 4-bit
    // value rounds to zero. Match ROW_FINE_FLUTTER in instance_rows.
    let fine=(flags>>8u)&127u;
    let flut=f32((refs_z>>25u)&15u)*(.5/15.)+f32(fine)*(1./7500.);
    let freq=.5+f32((refs_z>>29u)&7u)*.5;
    let abs_w=abs(wind);
    let w_mag=min(abs_w,3.+.25*max(0.,abs_w-3.));
    let w_eff=sign(wind)*w_mag;
    let gust_dir=vec2f(.9325048,.3611576);
    let cross_dir=vec2f(-.3611576,.9325048);
    // A delicate meadow can contain hundreds of stems in one instance.
    // Evaluate the gust in continuous world space across tile boundaries.
    let site=select(root.xz,rest_p.xz,fine!=0u);
    let phase=select(vec2f(.27,.19),vec2f(-.49,.37),fine!=0u);
    let root_phase=dot(site,phase);
    let front=dot(site,gust_dir)*.09;
    // What the origin adds comes off last, which changes no bit in a world that never moved.
    let root_lag=origin_phase(vec3f(phase.x,0.,phase.y),10.);
    let front_lag=origin_phase(vec3f(gust_dir.x,0.,gust_dir.y)*.09,10.);
    let tau_t=t*freq;
    let primary=sin(tau_t*1.45-front+root_phase-(root_lag-front_lag))+.42*sin(tau_t*2.73-front*1.6+root_phase*1.7-(root_lag*1.7-front_lag*1.6));
    let lateral=.35*sin(tau_t*1.91+root_phase*2.3+rest_p.y*.25-(root_lag*2.3+origin_phase(vec3f(0.,.25,0.),1.)));
    let lean=.35+.65*primary;
    let xz=(gust_dir*lean+cross_dir*lateral)*(amp*w*w_eff);
    let droop=-.18*length(xz);
    let f_phase=rest_p.x*2.31+rest_p.y*1.77-rest_p.z*1.93+root_phase;
    let f_lag=origin_phase(vec3f(2.31,1.77,-1.93),10.)+root_lag;
    let flutter=vec3f(sin(tau_t*4.6+f_phase-f_lag),.55*cos(tau_t*5.3+f_phase*1.3-f_lag*1.3),cos(tau_t*4.1-f_phase*.8+f_lag*.8))*(flut*w*w_mag);
    return vec3f(xz.x,droop,xz.y)+flutter;
}
// Positive clearance keeps the original straight press. A negative
// value instead gives the lateral sweep, with no drop below the sole.
// Evaluate each sweep at the original swayed point. Blending by pressure
// prevents overlapping release samples from flattening the stem repeatedly.
fn foliage_press(at:vec3f,weight:f32,first:u32,count:u32)->vec3f{
    var p=at;
    var sweep=vec3f(0.);
    var total=0.;
    for(var i=0u;i<min(count,64u);i++){
        let b=f.bends[first+i];
        let outward=b.reach.z<0.;
        let d=select(p,at,outward)-b.base.xyz;
        if dot(d,d)>b.reach.x{continue;}
        let q=bend_local(d,b.turn);
        let drop=q.y+max(0.,b.reach.z);
        if drop<=0.{continue;}
        let outside=max(vec3f(abs(q.x)-b.size.x,q.y-b.size.y,abs(q.z)-b.size.z),vec3f(0.));
        if dot(outside,outside)>=b.size.w*b.size.w{continue;}
        let press=b.base.w*(1.-smoothstep(0.,b.size.w,length(outside)))*min(1.,weight*b.reach.y);
        let up=bend_up(b.turn);
        let distance=drop*press;
        if !outward{p-=up*distance;continue;}
        let radial=d-up*q.y;
        // A rounded centre prevents a leaf from snapping through 180
        // degrees as the foot passes. Tips yield more than the lower stem.
        let soft=.32*min(b.size.x,b.size.z);
        let side=radial*inverseSqrt(dot(radial,radial)+soft*soft);
        let curve=(-b.reach.z)*(.43+.57*sqrt(weight));
        let influence=distance*distance;
        sweep+=(side*curve-up)*(distance*influence);
        total+=influence;
    }
    if total>0.{p+=sweep/total;}
    return p;
}
fn bend_local(d:vec3f,turn:vec4f)->vec3f{
    let t=-2.*cross(turn.xyz,d);
    return d+turn.w*t-cross(turn.xyz,t);
}
fn bend_stir(p:vec3f)->f32{
    if f.bend.z==0u{return 0.;}
    let near=p-f.bends[select(64u,0u,f.bend.x>0u)].base.xyz;
    if dot(near,near)>bitcast<f32>(f.bend.w){return 0.;}
    let n_now=min(f.bend.x,64u);
    let n_old=min(f.bend.y,64u);
    if (n_now|n_old)==0u{return 0.;}
    var most=0.;
    for(var i=0u;i<n_now;i++){
        let b=f.bends[i];
        let heat=b.reach.w;
        if heat<=most{continue;}
        let d=p-b.base.xyz;
        if dot(d,d)>2.*b.reach.x+.2451{continue;}
        let q=bend_local(d,b.turn);
        let gap=length(max(vec3f(abs(q.x)-b.size.x,max(q.y-b.size.y,-q.y),abs(q.z)-b.size.z),vec3f(0.)));
        most=max(most,heat*(1.-smoothstep(b.size.w,b.size.w+.35,gap)));
    }
    for(var i=0u;i<n_old;i++){
        let b=f.bends[64u+i];
        let heat=b.reach.w;
        if heat<=most{continue;}
        let d=p-b.base.xyz;
        if dot(d,d)>2.*b.reach.x+.2451{continue;}
        let q=bend_local(d,b.turn);
        let gap=length(max(vec3f(abs(q.x)-b.size.x,max(q.y-b.size.y,-q.y),abs(q.z)-b.size.z),vec3f(0.)));
        most=max(most,heat*(1.-smoothstep(b.size.w,b.size.w+.35,gap)));
    }
    return most;
}
fn bend_up(q:vec4f)->vec3f{
    return vec3f(2.*(q.x*q.y-q.w*q.z),1.-2.*(q.x*q.x+q.z*q.z),2.*(q.y*q.z+q.w*q.x));
}
fn model_foliage(rest_p:vec3f,root:vec3f,norm_w:f32,refs_z:u32,flags:u32,old:bool)->vec3f{
    if PLAIN{return rest_p;}
    var p=rest_p+model_wind(rest_p,root,norm_w,refs_z,flags,select(f.eye.w,f.view.w,old));
    let count=select(f.bend.x,f.bend.y,old);
    if count==0u||norm_w<=0.||(flags&32768u)!=0u{return p;}
    let fam=(refs_z>>8u)&7u;
    if (fam!=0u&&fam!=6u)||((refs_z>>18u)&127u)==0u{return p;}
    if count>=4u&&outside_pressure(p){return p;}
    let first=select(0u,64u,old);
    return foliage_press(p,norm_w,first,count);
}
// Rotate the authored normal along the deflected stem, preserving the
// petal's own shading. The rooted basis and the current and previous
// vertex positions use the same wind and contact solution.
fn plant_normal(n:vec3f,delta:vec3f,height:f32)->vec3f{
    let axis=normalize(vec3f(delta.x*1.4,max(.015,height+delta.y),delta.z*1.4));
    let twist=vec3f(axis.z,0.,-axis.x);
    let change=cross(twist,n);
    return n+change+cross(twist,change)/(1.+axis.y);
}
fn instance_primary_slot(instance:ModelInstance)->u32{
    return (instance.refs.z&255u)|(((instance.custom_mat.z>>16u)&15u)<<8u);
}
fn instance_glow_slot(instance:ModelInstance)->u32{
    return (instance.refs.w&255u)|(((instance.custom_mat.z>>20u)&15u)<<8u);
}
fn varying_glow_slot(props:vec4u)->u32{
    return (props.w&255u)|(((props.y>>16u)&15u)<<8u);
}
fn metal_and_glow(y:f32)->u32{
    let live=y>1.5;
    return u32(round(sat(y-select(0.,2.,live))*255.))|select(0u,256u,live);
}

// What every vertex of a model has alike.
fn visual_alike(o:ptr<function,Varying>,inst:u32){
    let instance=model_instances[inst];
    (*o).slab=slab_for(instance.refs.w);
    model_fields(o,instance);
}
fn model_fields(o:ptr<function,Varying>,instance:ModelInstance){
    (*o).custom_mat=instance.custom_mat;
    (*o).dye=instance.glow;
    let rough_u8=u32(round((1.-sat(instance.response.x))*255.));
    let primary_slot=instance_primary_slot(instance);
    let glow_slot=instance_glow_slot(instance);
    (*o).props=vec4u(rough_u8|((instance.refs.y>>20u)<<8u),metal_and_glow(instance.response.y)|(((glow_slot>>8u)&15u)<<16u),64u+primary_slot,(glow_slot&255u)|(instance.refs.z&0xffffff00u));
    let wetness_scale=1.-f32(instance.refs.x>>24u)/255.;
    (*o).data=vec4f(f32(instance.refs.x&0x00ffffffu),instance.response.w,wetness_scale,select(0.,instance.tint.a,(instance.custom_mat.z&SOLID_FADE)!=0u));
}
@vertex fn visual(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->Varying{
    return visual_point(inst,corner);
}
fn visual_point(inst:u32,corner:u32)->Varying{
    let instance=model_instances[inst];
    let v=model_decode(corner,true,true,true,(instance.refs.y&JOINT_MASK)!=0u);
    let index=model_effect_index(corner,instance.refs,instance.custom_mat.z);
    var o:Varying;
    let m=deform(v,instance,false);
    let old=deform(v,instance,true);
    var shape=morph_vertex(v,instance.refs.w,index);
    var tangent=v.tangent;
    var disp_base_n=v.norm.xyz;
    /*OE_STREAM_SKIN_VERTEX*/
    let slab=slab_for(instance.refs.w);
    var disp_n:vec3f;
    var old_disp_n:vec3f;
    if (slab.w&2047u)!=0u||(instance.custom_mat.z&16u)!=0u{
        disp_n=transform_normal(m,disp_base_n);
        old_disp_n=transform_normal(old,disp_base_n);
    }
    let rest_p=(m*vec4f(shape.point,1.)).xyz+slab_displacement(shape.point,disp_n,slab);
    let rest_old=(old*vec4f(shape.previous,1.)).xyz+slab_displacement(shape.previous,old_disp_n,slab);
    o.p=model_foliage(rest_p,m[3].xyz,v.norm.w,instance.refs.z,instance.custom_mat.z,false);
    o.pos=f.clip*vec4f(o.p,1.);
    var old_p=model_foliage(rest_old,old[3].xyz,v.norm.w,instance.refs.z,instance.custom_mat.z,true);
    o.old=f.previous*vec4f(old_p,1.);
    o.n=transform_normal(m,shape.normal);
    if (instance.custom_mat.z&32512u)!=0u&&v.norm.w>0.{
        o.n=plant_normal(o.n,o.p-rest_p,rest_p.y-m[3].y);
    }
    let mirrored=dot(m[0].xyz,cross(m[1].xyz,m[2].xyz))<0.;
    o.tangent=vec4f((m*vec4f(tangent.xyz,0.)).xyz,select(tangent.w,-tangent.w,mirrored));
    let family=(instance.refs.z>>8u)&7u;
    if family==3u{
        o.flow=vec3f(skin_depth(v.norm.w)*length(m[0].xyz),f32(shape.wrinkle&65535u),f32(shape.wrinkle>>16u));
    }else if family==4u||instance.glow.w<0.||instance.custom_mat.x!=0u{
        o.flow=(m*vec4f(fibre_flow(v.norm),0.)).xyz;
    }
    /*OE_STREAM_VISUAL*/
    o.uv=v.uv*instance.response.z*instance.uv_xform.xy+instance.uv_xform.zw;
    /*OE_CUSTOM_MATERIAL_VERTEX_VISUAL*/
    let mask=instance.glow.w>0.&&instance.response.w<.5;
    o.blend_v=v.color.r;
    visual_alike(&o,inst);
    o.local_p=shape.point;
    o.local_n=shape.normal;
    let vertex_blend_r=((slab.z&SLAB_FLAG)!=0u)&&((slab.z&7u)==4u);
    let v_rgb=select(rgb(v.color.rgb),vec3f(1.),vertex_blend_r);
    o.albedo=instance.tint*vec4f(v_rgb,select(v.color.a,1.,mask));
    o.vertex_mask=select(1.,v.color.a,mask);
    if instance.glow.w<0.{
        let strand=strand_face(o.p,o.n,o.flow,v.uv.x*length(m[0].xyz));
        o.p+=strand.shift;
        o.pos=f.clip*vec4f(o.p,1.);
        o.old+=f.previous*vec4f(strand.shift,0.);
        o.vertex_mask=strand.cover*-instance.glow.w;
        o.albedo.a=instance.tint.a;
        o.data.w=v.color.a;
    }
    let rtt_tag=instance.refs.x&0x00ffffffu;
    if f.rtt.x!=0u&&rtt_tag!=0u&&(rtt_tag==f.rtt.z||rtt_tag==f.rtt.w){o.pos=vec4f(0.,0.,2.,1.);}
    return o;
}
struct DepthPoint{
    @invariant @builtin(position) pos:vec4f,
}
@vertex fn visual_depth(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->DepthPoint{
    let instance=model_instances[inst];
    let slab=slab_for(instance.refs.w);
    let v=projected_vertex(corner,instance.refs,instance.custom_mat.z,false,slab.w);
    let index=model_effect_index(corner,instance.refs,instance.custom_mat.z);
    let m=deform(v,instance,false);
    var point=morph_point(v,instance.refs.w,index);
    var disp_base_n=v.norm.xyz;
    /*OE_STREAM_SKIN_POINT*/
    var disp_n:vec3f;
    if (slab.w&2047u)!=0u||(instance.custom_mat.z&16u)!=0u{disp_n=transform_normal(m,disp_base_n);}
    let rest_p=(m*vec4f(point,1.)).xyz+slab_displacement(point,disp_n,slab);
    var p=model_foliage(rest_p,m[3].xyz,v.norm.w,instance.refs.z,instance.custom_mat.z,false);
    /*OE_STREAM_DEPTH*/
    /*OE_CUSTOM_MATERIAL_VERTEX_DEPTH*/
    let rtt_tag=instance.refs.x&0x00ffffffu;
    if f.rtt.x!=0u&&rtt_tag!=0u&&(rtt_tag==f.rtt.z||rtt_tag==f.rtt.w){return DepthPoint(vec4f(0.,0.,2.,1.));}
    return DepthPoint(f.clip*vec4f(p,1.));
}
struct ModelShadow {
    @builtin(position) pos:vec4f,
    @location(0) uv:vec2f,
    @location(1) @interpolate(flat) kind:u32,
    @location(2) opacity:vec4f,
    @location(3) @interpolate(flat) custom_mat:vec4u,
    @location(4) p:vec3f,
}
fn model_shadow(corner:u32,instance:ModelInstance,light:mat4x4f)->ModelShadow{
    let slab=slab_for(instance.refs.w);
    let v=projected_vertex(corner,instance.refs,instance.custom_mat.z,true,slab.w);
    let index=model_effect_index(corner,instance.refs,instance.custom_mat.z);
    let m=deform(v,instance,false);
    let mask=instance.glow.w>0.&&instance.response.w<.5;
    var point=morph_point(v,instance.refs.w,index);
    var disp_base_n=v.norm.xyz;
    /*OE_STREAM_SKIN_POINT*/
    // The planner has put the share of light that glass blocks into its
    // opacity. The sign tells visual_cutout that it is glass.
    let tint_alpha=instance.tint.a*select(1.,-1.,coating(instance.refs.z).family==2u);
    // On an opaque draw, vertex alpha can carry material data. Camera
    // coverage rejects only values below .005. Interpolate the vertex
    // channel separately so the same test happens per shadow texel.
    let solid=tint_alpha>=.9999&&instance.response.w<.5&&instance.glow.w==0.;
    let separate=mask||solid;
    var disp_n:vec3f;
    if (slab.w&2047u)!=0u||(instance.custom_mat.z&16u)!=0u{disp_n=transform_normal(m,disp_base_n);}
    let rest_p=(m*vec4f(point,1.)).xyz+slab_displacement(point,disp_n,slab);
    var swayed=model_foliage(rest_p,m[3].xyz,v.norm.w,instance.refs.z,instance.custom_mat.z,false);
    /*OE_STREAM_SHADOW_ANCHOR*/
    /*OE_CUSTOM_MATERIAL_VERTEX_SHADOW*/
    var projected=light*vec4f(swayed,1.);
    /*OE_STREAM_CASTER*/
    return ModelShadow(projected,v.uv*instance.response.z*instance.uv_xform.xy+instance.uv_xform.zw,64u+instance_primary_slot(instance),
        vec4f(tint_alpha*select(v.color.a,1.,separate),instance.glow.w,instance.response.w,select(1.,v.color.a,separate)),
        instance.custom_mat,swayed);
}
@vertex fn visual_near(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->ModelShadow{return model_shadow(corner,model_instances[inst],f.sun_near);}
@vertex fn visual_far(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->ModelShadow{return model_shadow(corner,model_instances[inst],f.sun_far);}

// Into the map of soft shadows, which has no depth to test against.
@vertex fn visual_haze(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->ModelShadow{
    var v=model_shadow(corner,model_instances[inst],f.sun_far);
    let at=vec4f(v.p,1.);
    v.pos=vec4f(dot(f.haze_u,at)*2.-1.,1.-dot(f.haze_v,at)*2.,.5,1.);
    return v;
}
@fragment fn custom_haze_model(v:ModelShadow)->@location(0) vec4f{
    let coverage=model_alpha(v.kind,v.uv,dpdx(v.uv),dpdy(v.uv))*v.opacity.w;
    var alpha=abs(v.opacity.x)*select(1.,coverage,v.opacity.z>.5);
    /*OE_CUSTOM_HAZE*/
    let taken=-log(1.-clamp(alpha,0.,.98));
    if taken<.001{discard;}
    let depth=dot(f.haze_z,vec4f(v.p,1.));
    return vec4f(taken,taken*depth,taken*depth*depth,1.);
}

fn model_alpha(kind:u32,uv:vec2f,dx:vec2f,dy:vec2f)->f32{
    if kind<64u||kind>=MODEL_LAYER_END{return 1.;}
    let slot=kind-64u;
    let config=surfaces.layer[slot];
    if config.x==0.||(u32(config.z)&1u)==0u{return 1.;}
    let across=dot(dx,dx)>=dot(dy,dy);
    let sweep=select(dy,dx,across);
    let wide=length(sweep);
    let narrow=length(select(dx,dy,across));
    let steps=clamp(ceil(wide/max(narrow,1e-9)-.25),1.,4.);
    let lod=max(config.y,log2(max(.001,wide/steps*config.w))-.36);
    // Make the independent lookups visible to the texture scheduler.
    // Keep the same footprint, mip and order for every tap count.
    if steps==1.{return surface_color(slot,uv,lod).a;}
    let a=surface_color(slot,uv+sweep*(.5/steps-.5),lod).a;
    let b=surface_color(slot,uv+sweep*(1.5/steps-.5),lod).a;
    var sum=a+b;
    if steps>2.{sum+=surface_color(slot,uv+sweep*(2.5/steps-.5),lod).a;}
    if steps>3.{sum+=surface_color(slot,uv+sweep*(3.5/steps-.5),lod).a;}
    return sum/steps;
}
// The dots of tinted glass are spread evenly over each 4 by 4 texels, so that
// the soft filter finds the same share of them everywhere. Random ones show as
// speckles on glass, which the filter over time does not settle.
fn even_dots(at:vec2f)->f32{
    let p=vec2u(at);let q=p>>vec2u(1u);
    let fine=(((p.x^p.y)&1u)<<1u)|(p.y&1u);
    let wide=(((q.x^q.y)&1u)<<1u)|(q.y&1u);
    return (f32(fine*4u+wide)+.5)/16.;
}
@fragment fn visual_cutout(v:ModelShadow){
    // Opaque casters with no alpha cutoff only test vertex alpha. Keep
    // derivatives outside the branch for masked and blended neighbors.
    let dx=dpdx(v.uv);let dy=dpdy(v.uv);
    var coverage=v.opacity.w;
    if v.opacity.y!=0.||v.opacity.z>.5||(v.custom_mat.z&2u)!=0u{
        coverage=model_alpha(v.kind,v.uv,dx,dy)*v.opacity.w;
    }
    if coverage<v.opacity.y||(v.opacity.y==0.&&v.opacity.w<.005){discard;}
    let opacity=abs(v.opacity.x)*select(1.,coverage,v.opacity.z>.5);
    if opacity<1.&&opacity<select(hash2(floor(v.pos.xy)),even_dots(v.pos.xy),v.opacity.x<0.){discard;}
    /*OE_CUSTOM_SHADOW_MASK*/
}

fn encode_id(i:u32)->vec3f{
    return vec3f(f32(i&255u),f32((i>>8u)&255u),f32((i>>16u)&255u))/255.;
}
fn coverage_test(v:Varying){
    let kind=v.props.z;
    let ux=dpdx(v.uv);let uy=dpdy(v.uv);
    if kind>=64u{
        let coverage=model_alpha(kind,v.uv,ux,uy)*v.vertex_mask;
        if v.dye.w<0.{
            if coverage<=strand_dither(v.pos.xy,v.data.w)*.9999{discard;}
        }else if coverage<v.dye.w||v.albedo.a*select(1.,coverage,v.data.y>.5)<.005{discard;}
        // One grain for all of its layers, so that nothing shows its inside.
        if (v.custom_mat.z&SOLID_FADE)!=0u&&v.data.w<=strand_dither(v.pos.xy,0.)*.9999{discard;}
        /*OE_CUSTOM_MATERIAL_MASK*/
    }
}
// As in main.wgsl.
fn id_wanted(v:Varying)->bool{
    if f.settings.z!=4u||f.mask.x==0u{return true;}
    let tag=u32(v.data.x);
    return tag>=f.mask.x&&tag<=f.mask.y&&(f.mask.z!=1u||v.props.z==9u||v.props.z==25u);
}
@fragment fn id_coverage(v:Varying)->Pixel{
    coverage_test(v);
    if !id_wanted(v){discard;}
    let id=select(u32(v.data.x),v.props.z+1u,f.settings.z==12u);
    var o:Pixel;
    o.color=vec4f(encode_id(id),1.);
    return o;
}
@fragment fn coverage(v:Varying)->Pixel{
    coverage_test(v);
    var o:Pixel;
    /*OE_COVERAGE_ID*/
    return o;
}
@fragment fn solid_coverage(v:Varying)->Pixel{
    var o:Pixel;
    /*OE_COVERAGE_ID*/
    return o;
}
@fragment fn solid_depth(){}

// Projected decals & relief link table (shared `clusters` @binding(29) buffer).
const SHADE_PARALLAX=131072u;
const SHADE_VERTEX_TANGENTS=8388608u;
const SHADE_VIEWMODEL=2u;
// Set in custom_mat.z of a piece no decal may paint. Match visual.rs.
const NO_DECALS=16777216u;
const DECAL_ROW_WORDS=24u;
const DECAL_ROWS=4096u;
const DECAL_SIDE=64u;
const DECAL_COUNT_BITS=12u;
fn decal_word(i:u32)->f32{return bitcast<f32>(clusters[i]);}
fn decal_row(i:u32)->vec4f{return vec4f(decal_word(i),decal_word(i+1u),decal_word(i+2u),decal_word(i+3u));}
// Bit 26 only has meaning in a packed shape. The old float 1 (disc)
// also sets that bit. Positive faces look toward the projector's +Y.
fn decal_facing(raw_shape:u32,sn:vec3f,along:vec3f)->f32{
    let cosine=dot(sn,normalize(along));
    return select(abs(cosine),cosine,(raw_shape&0x84000000u)==0x84000000u);
}
fn relief_link(slot:u32)->vec2u{
    let base=f.decal.z+DECAL_ROWS*DECAL_ROW_WORDS+2u*slot;
    return vec2u(clusters[base],clusters[base+1u]);
}
struct Paint{base:vec3f,rough:f32,cover:f32,normal:vec3f,metal:f32,glow:vec3f}
fn decals(p:vec3f,n:vec3f,mapped:vec3f,base:vec3f,rough:f32,dx:vec3f,dy:vec3f,local_p:vec3f,local_n:vec3f,ldx:vec3f,ldy:vec3f,frag_tag:u32)->Paint{
    var out=Paint(base,rough,0.,mapped,0.,vec3f(0.));
    // Accumulate the optional fluid layer in one order-independent pass.
    // Fill gaps between thin edges, without painting the rim of each drop
    // into the interior of an already wet surface.
    var mass=0.;
    var open_area=1.;
    var fluid_tint=vec3f(0.);
    var fluid_glow=vec3f(0.);
    var fluid_normal=vec3f(0.);
    var fluid_response=vec3f(0.);
    var level=0u;
    for(;level+1u<f.decal.x;level++){
        let g=f.decal_grid[level];
        if all(abs(p.xz-g.xy)<vec2f(g.w)){break;}
    }
    let g=f.decal_grid[level];
    let c=vec2u(clamp(floor((p.xz-g.xy+g.w)/g.z),vec2f(0.),vec2f(f32(DECAL_SIDE-1u))));
    var cell=clusters[f.decal.y+(level*DECAL_SIDE+c.y)*DECAL_SIDE+c.x];
    if (cell&0x80000000u)!=0u{
        let paint_start=f.decal.y+((cell&0x3fffffffu)>>DECAL_COUNT_BITS);
        let owners=clusters[paint_start];
        if (cell&0x40000000u)!=0u{
            let rel=frag_tag-owners;
            cell=clusters[paint_start+select(1u,2u+(rel&7u),rel<8u)];
        }else{
            let possible=frag_tag!=0u&&(owners&(1u<<((frag_tag+(frag_tag>>5u))&31u)))!=0u;
            cell=clusters[paint_start+select(1u,2u,possible)];
        }
    }
    let first=f.decal.y+(cell>>DECAL_COUNT_BITS);
    let local_bin=vec3u(clamp(local_p*vec3f(8.,4.,16.)+vec3f(3.,.5,3.),vec3f(0.),vec3f(5.,7.,5.)));
    let local_bits=(1u<<(12u+local_bin.x))|(1u<<(18u+local_bin.y))|(1u<<(26u+local_bin.z));
    for(var k=0u;k<extractBits(cell,0u,DECAL_COUNT_BITS);k++){
        let owner_word=clusters[first+k];
        if (owner_word&local_bits)!=0u{continue;}
        let row=f.decal.z+(owner_word&4095u)*DECAL_ROW_WORDS;
        let raw_shape=clusters[row+16u];
        let tagged=(raw_shape&0x80000000u)!=0u;
        let target_tag=select(0u,(raw_shape>>2u)&0x00ffffffu,tagged);
        if target_tag!=0u&&target_tag!=frag_tag{continue;}
        let is_local=tagged&&(raw_shape&2u)!=0u;
        let is_disc=select(bitcast<f32>(raw_shape)>.5,(raw_shape&1u)!=0u,tagged);
        let across=decal_row(row);
        let along=decal_row(row+4u);
        let ahead=decal_row(row+8u);
        let sp=select(p,local_p,is_local);
        let sn=select(n,normalize(local_n),is_local);
        let q=vec3f(dot(across,vec4f(sp,1.)),dot(along,vec4f(sp,1.)),dot(ahead,vec4f(sp,1.)));
        if any(abs(q)>vec3f(1.)){continue;}
        let facing=decal_facing(raw_shape,sn,along.xyz);
        if facing<0.{continue;}
        let tint=decal_row(row+12u);
        let form=decal_row(row+16u);
        let more=decal_row(row+20u);
        let rim=select(max(abs(q.x),abs(q.z)),length(q.xz),is_disc);
        var a=tint.a*(1.-smoothstep(1.-max(form.y,.001),1.,rim))*(1.-smoothstep(.8,1.,abs(q.y)))
            *smoothstep(.15,.45,facing);
        var color=tint.rgb;
        var paint_rough=form.z;
        var paint_metal=more.w;
        var light=color;
        let is_fluid=tagged&&(raw_shape&0x08000000u)!=0u;
        var wet_normal=mapped;
        if form.w>0.{
            let slot=u32(form.w)-1u;
            let uv=q.xz*.5+.5;
            let sdx=select(dx,ldx,is_local);
            let sdy=select(dy,ldy,is_local);
            let dux=dot(across.xyz,sdx);
            let dvx=dot(ahead.xyz,sdx);
            let duy=dot(across.xyz,sdy);
            let dvy=dot(ahead.xyz,sdy);
            let span=.5*max(length(vec2f(dux,dvx)),length(vec2f(duy,dvy)));
            let s=baked(slot,uv,span);
            color*=s.base;
            light=color;
            a*=s.alpha;
            paint_rough=select(s.roughness,form.z,form.z>=0.);
            paint_metal=select(s.metal,more.w,more.w>=0.);
            if more.z>0.{
                let det=dux*dvy-duy*dvx;
                let sgn=select(-1.,1.,det>=0.);
                let t_dir=select(across.xyz,(dx*dvy-dy*dvx)*sgn,is_local&&abs(det)>1e-12);
                let b_dir=select(ahead.xyz,(dy*dux-dx*duy)*sgn,is_local&&abs(det)>1e-12);
                let t=normalize(t_dir-n*dot(t_dir,n)+vec3f(1e-12,0.,0.));
                let b=normalize(b_dir-n*dot(b_dir,n)+vec3f(1e-12,0.,0.));
                let d=s.detail*more.z;
                let bent=normalize(n*sqrt(max(.035,1.-dot(d,d)))+t*d.x-b*d.y);
                if is_fluid{wet_normal=bent;}
                else{out.normal=normalize(mix(out.normal,bent,a)+vec3f(1e-12,0.,0.));}
            }
            if more.x>0.{light=tint.rgb*baked(u32(more.x)-1u,uv,span).base;}
        }
        if is_fluid{
            // Contribution to coverage follows footprint, but the thin lip
            // contributes less pigment and curvature than the thicker body.
            let volume=a*(.27+.73*a);
            open_area*=1.-a;
            mass+=volume;
            fluid_tint+=volume*color;
            fluid_glow+=volume*light*more.y;
            fluid_normal+=volume*wet_normal;
            fluid_response+=volume*vec3f(max(0.,paint_rough),select(0.,1.,paint_rough>=0.),max(0.,paint_metal));
            continue;
        }
        out.base=mix(out.base,color,a);
        if paint_rough>=0.{out.rough=mix(out.rough,paint_rough,a);}
        out.metal=select(out.metal*(1.-a),mix(out.metal,paint_metal,a),paint_metal>=0.);
        out.glow=mix(out.glow,light*more.y,a);
        out.cover=max(out.cover,a);
    }
    if mass>1e-6{
        let inv=1./mass;
        let depth=mass/(mass+1.);
        let coverage=1.-open_area;
        let fill=smoothstep(.15,1.3,mass);
        // A thin film follows the substrate. The upper surface becomes
        // smoother as the level rises, with less of the dry grain visible.
        let normal_sum=fluid_normal*inv;
        let grain=clamp(dot(out.base,vec3f(.2126,.7152,.0722))*3.7,.42,1.26);
        let transmission=mix(grain,1.,.23+.58*depth);
        let c=fluid_tint*inv*transmission*(1.-.32*depth);
        let response=fluid_response*inv;
        let r=response.x+out.rough*max(0.,1.-response.y);
        let detail=mix(.29,.59,depth);
        out.normal=normalize(mix(out.normal,normal_sum,coverage*detail)+vec3f(1e-12,0.,0.));
        out.base=mix(out.base,c,coverage);
        out.rough=mix(out.rough,r,coverage*(.71+.29*fill));
        out.metal=mix(out.metal,response.z,coverage);
        out.glow=mix(out.glow,fluid_glow*inv,coverage);
        out.cover=max(out.cover,coverage);
    }
    return out;
}

// What a programmable material says of its surface, before any light.
struct Told{
    n:vec3f,gn:vec3f,base:vec3f,ao:f32,rough:f32,metal:f32,wetness:f32,veil:f32,
    glow:vec3f,painted_glow:vec3f,emission:vec3f,
    layer:Coating,canopy:bool,organic:bool,cloth:bool,allow_light:bool,unlit:bool,
    alpha:f32,coat:vec2f,sheen:vec2f,
}
// How the place, the texture coordinate and the place on the model change from
// a pixel to the next.
struct Slopes{dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f,ldx:vec3f,ldy:vec3f}
fn slopes(v:Varying)->Slopes{
    return Slopes(dpdx(v.p),dpdy(v.p),dpdx(v.uv),dpdy(v.uv),dpdx(v.local_p),dpdy(v.local_p));
}
fn told_surface(v:Varying,by:Slopes)->Told{
    let dx=by.dx;let dy=by.dy;let ds=by.ds;let dt=by.dt;
    let ldx=by.ldx;let ldy=by.ldy;
    let dir=v.p-f.eye.xyz;let dist=length(dir);let V=-dir/max(.001,dist);
    let kind=v.props.z;
    vertex_frame=vec4f(0.);
    if abs(v.tangent.w)>.5&&(f.shading.x&SHADE_VERTEX_TANGENTS)!=0u{
        let gn0=normalize(v.n+vec3f(1e-15));
        let along=v.tangent.xyz-gn0*dot(gn0,v.tangent.xyz);
        if dot(along,along)>1e-12{vertex_frame=vec4f(normalize(along),sign(v.tangent.w));}
    }
    var n=normalize(v.n+vec3f(.000001));
    var base=v.albedo.xyz;
    let mat_flags=v.props.x>>8u;
    let rough_ov=(mat_flags&256u)!=0u;
    let metal_ov=(mat_flags&512u)!=0u;
    let wet_direct=(mat_flags&1024u)!=0u;
    var ao=1.;
    let rough_base=1.-f32(v.props.x&255u)/255.;
    let metal_base=f32(v.props.y&255u)/255.;
    var rough=rough_base;var metal=metal_base;
    var wetness=select(f.storm.z*v.data.z,v.data.z,wet_direct);
    let lod=clamp(log2(max(.0001,dist*31./f.lens.x)),.0,7.);
    let allow_light=kind!=17u&&v.data.x!=1001.;
    let layer=coating(v.props.w);
    var canopy=layer.family==6u;
    var organic=canopy;
    let cloth=false;
    var veil=1.;
    let uv=v.uv;
    if kind>=64u&&kind<MODEL_LAYER_END{
        let slot=kind-64u;
        if surfaces.layer[slot].x>0.{
            let sample=baked_grad(slot,uv,ds,dt);
            veil=sample.alpha;
            base*=sample.base;
            rough=select(rough*sample.roughness,rough_base,rough_ov);
            metal=select(metal*sample.metal,metal_base,metal_ov);
            n=cotangent(n,sample.detail,dx,dy,ds,dt);
            if (u32(surfaces.layer[slot].z)&2u)!=0u{
                organic=true;
                canopy=true;
                n=normalize(mix(v.n,n,.58)+vec3f(0.,.0001,0.));
                n=select(n,-n,dot(n,V)<0.);
                metal=0.;
                rough=max(.51,rough);
            }
        }
    }
    if organic{
        let fleck=detail_tex(v.p.xz*.32+v.p.y*.087-fract(f.origin.xz*.32+f.origin.y*.087),lod+.9);
        base*=.72+.36*fleck.b+.22*fleck.a;
    }
    var custom_alpha=-1.;
    var custom_coat=vec2f(-1.);
    var custom_sheen=vec2f(-1.);
    var custom_emission=vec3f(0.);
    var custom_unlit=false;
    // authored surface evaluation
    /*OE_CUSTOM_MATERIAL_SURFACE*/
    /*OE_MATERIAL_HAS_SPOKEN*/
    if !custom_unlit&&f.storm.w>.0001{
        let grain=anchored_noise(v.p.xz*4.2+v.p.y*.92,f.origin.xz*4.2+f.origin.y*.92);
        let cling=smoothstep(.039,.78,n.y+(grain-.5)*.43);
        let coverage=smoothstep(.0,.73,cling*1.18+f.storm.w-1.03)*smoothstep(.0,.21,f.storm.w);
        base=mix(base,vec3f(.66,.75,.81)*(.89+.19*grain),coverage);
        n=normalize(mix(n,vec3f(0.,1.,0.),coverage*.41));
        rough=mix(rough,.84,coverage);
        metal*=1.-coverage;
        wetness*=1.-coverage;
    }
    var gn=normalize(v.n+vec3f(1e-15));
    let fibre_strand=layer.family==4u&&v.dye.w<0.;
    if layer.family==2u||layer.family==4u||layer.family==5u||layer.family==6u{
        n=select(n,-n,!fibre_strand&&dot(n,V)<0.);
        gn=select(gn,-gn,!fibre_strand&&dot(gn,V)<0.);
    }
    if v.custom_mat.x!=0u&&(v.custom_mat.z&1u)!=0u{
        gn=select(gn,-gn,dot(gn,V)<0.);
    }
    if !custom_unlit{
        if layer.family==2u{
            rough=mix(rough,layer.rough,layer.weight);
            metal*=1.-layer.weight;
        }
        if layer.family==6u{
            metal*=1.-layer.weight;
            rough=max(rough,.51*layer.weight);
        }
    }
    var painted_glow=vec3f(0.);
    if !custom_unlit&&allow_light&&layer.family!=2u&&f.decal.w!=0u&&(v.custom_mat.z&NO_DECALS)==0u{
        // On a two-sided sheet use the same side in bind space as in the world.
        let bind_n=(v.local_n+vec3f(1e-12,0.,0.))*select(1.,-1.,dot(gn,v.n)<0.);
        let paint=decals(v.p,gn,n,base,rough,dx,dy,v.local_p,bind_n,ldx,ldy,u32(round(v.data.x)));
        base=paint.base;rough=paint.rough;metal=metal*(1.-paint.cover)+paint.metal;
        n=paint.normal;painted_glow=paint.glow;
    }
    if !custom_unlit{
        base*=1.-.19*wetness;
        rough=mix(rough,max(.118,rough*.384),wetness);
    }
    let glow_slot=varying_glow_slot(v.props);
    let lightmapped=glow_slot<MATERIAL_COUNT&&surfaces.layer[glow_slot].x>0.
        &&(u32(surfaces.layer[glow_slot].z)&128u)!=0u;
    var glow=vec3f(0.);
    if !lightmapped&&glow_slot<RTT_FIRST{
        glow=v.dye.xyz;
        if glow_slot<MATERIAL_COUNT&&surfaces.layer[glow_slot].x>0.{
            glow*=baked(glow_slot,v.uv,max(length(ds),length(dt))).base;
        }
    }
    return Told(n,gn,base,ao,rough,metal,wetness,veil,glow,painted_glow,custom_emission+glow+painted_glow,
        layer,canopy,organic,cloth,allow_light,custom_unlit,custom_alpha,custom_coat,custom_sheen);
}

// Thin 256-bit G-buffer fragment entry point for opaque/masked programmable
// custom Master Materials. Resolved in `main.wgsl::custom_resolve`.
// The G-buffer needs fewer fields than masks and surface layers. Keep every
// varying it interpolates at the original precision. The identical parameters
// of a model come from the same instance row once a pixel survives depth.
struct SurfacePoint{
    @invariant @builtin(position) pos:vec4f,
    @location(0) p:vec3f,
    @location(1) n:vec3f,
    @location(2) albedo:vec4f,
    @location(3) uv:vec2f,
    @location(4) @interpolate(flat) model:vec3u,
    @location(5) old:vec4f,
    @location(6) tangent:vec4f,
    @location(7) local_p:vec3f,
    @location(8) local_n:vec3f,
}
@vertex fn visual_surface(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->SurfacePoint{
    let v=visual_point(inst,corner);
    return SurfacePoint(v.pos,v.p,v.n,v.albedo,v.uv,vec3u(inst,v.slab.xy),v.old,v.tangent,v.local_p,v.local_n);
}
@fragment fn custom_gbuf_surface(at:SurfacePoint)->CustomGbufOut{
    var v:Varying;
    model_fields(&v,model_instances[at.model.x]);
    v.slab=vec4u(at.model.yz,0u,0u);
    v.pos=at.pos;v.p=at.p;v.n=at.n;v.albedo=at.albedo;v.uv=at.uv;
    v.old=at.old;v.tangent=at.tangent;v.local_p=at.local_p;v.local_n=at.local_n;
    return material_words(v);
}
// A piece with holes tests them here too. The depth alone does not tell: where
// a hole lies exactly on another surface, its depth is that of the picture.
@fragment fn custom_gbuf_holes(v:Varying)->CustomGbufOut{
    coverage_test(v);
    return material_words(v);
}
fn material_words(v:Varying)->CustomGbufOut{
    let t=told_surface(v,slopes(v));
    return gbuf_words(v,t,dpdx(t.n),dpdy(t.n));
}
fn gbuf_words(v:Varying,t:Told,dndu:vec3f,dndv:vec3f)->CustomGbufOut{
    let n=t.n;let layer=t.layer;
    let custom_coat=t.coat;let custom_sheen=t.sheen;
    let spec_var=.25*(dot(dndu,dndu)+dot(dndv,dndv));
    let vel=v.pos.xy/f.screen.xy-uv_for(v.old);

    let slab_sheen_w=f32(v.slab.y&255u)*(1./255.);
    var sheen_w=slab_sheen_w;
    var sheen_r=select(.5,f32((v.slab.y>>8u)&255u)*(1./255.),slab_sheen_w>0.);
    if custom_sheen.x>=0.{sheen_w=sat(custom_sheen.x);}
    if custom_sheen.y>=0.{sheen_r=sat(custom_sheen.y);}
    let has_sheen=sheen_w>0.;

    var has_coat=false;
    var coat_w=0.;
    var coat_r=.18;
    if (v.slab.x&255u)>0u{
        has_coat=true;
        coat_w=f32(v.slab.x&255u)*(1./255.);
        coat_r=f32((v.slab.x>>8u)&255u)*(1./255.);
    }else if layer.family==1u{
        has_coat=true;
        coat_w=layer.weight;
        coat_r=layer.rough;
    }
    if custom_coat.x>=0.{
        coat_w=sat(custom_coat.x);
        has_coat=coat_w>.001;
    }
    if custom_coat.y>=0.{
        coat_r=sat(custom_coat.y);
    }

    let is_viewmodel=(f.shading.y&SHADE_VIEWMODEL)!=0u;
    let live_glow=((v.props.y&256u)!=0u&&luma(t.glow+t.painted_glow)>.25)||luma(t.painted_glow)>.25;
    let reactive=sat(max(
        select(.0,.64,t.organic||t.cloth||live_glow),
        select(bend_stir(v.p),0.,is_viewmodel),
    ));

    let is_fabric=layer.family==5u;
    let pack_sheen_w=select(select(0.,layer.weight,is_fabric),sheen_w,has_sheen);
    let pack_sheen_r=select(select(0.,layer.rough,is_fabric),sheen_r,has_sheen);
    var flags=0u;
    if t.unlit{flags|=CGBUF_UNLIT;}
    if t.canopy{flags|=CGBUF_CANOPY;}
    if t.organic{flags|=CGBUF_ORGANIC;}
    if t.allow_light{flags|=CGBUF_ALLOW_LIGHT;}
    if has_coat{flags|=CGBUF_HAS_COAT;}
    if has_sheen{flags|=CGBUF_HAS_SHEEN;}
    if is_fabric{flags|=CGBUF_FABRIC;}
    if layer.family==0u&&layer.weight>0.{flags|=CGBUF_CONDUCTOR;}

    let z_bits=max(1u,bitcast<u32>(v.pos.z))|select(0u,0x80000000u,v.data.y<0.);
    let base_enc=vec4f(sqrt(clamp(t.base,vec3f(0.),vec3f(1.))),sat(t.ao));
    let rmvw=vec4f(sat(t.rough),sat(t.metal),sat(spec_var*(1./.09)),sat(t.wetness));
    let cs=vec4f(select(0.,coat_w,has_coat),sat(coat_r),sat(pack_sheen_w),sat(pack_sheen_r));
    let g0=vec4u(
        z_bits,
        pack_s2x16(oct_encode(n)),
        pack_u4x8(base_enc),
        pack_u4x8(rmvw),
    );
    let g1=vec4u(
        pack2x16float(vel),
        pack_rgb9e5(t.emission),
        pack_u4x8(cs),
        pack_oct2x8(t.gn)|((u32(round(reactive*255.))&255u)<<16u)|((flags&255u)<<24u),
    );
    return CustomGbufOut(g0,g1);
}

// A translucent layer that lies on opaque surfaces: snow, dust, paint. It draws
// over the depth of the scene before anything is lit, and `custom_resolve`
// lays what gathers here over the surface below, which is then lit once. The
// blending gathers colour times opacity, and what still shows through in alpha.
struct LayerOut{
    @location(0) base:vec4f,
    @location(1) normal:vec4f,
    @location(2) surface:vec4f,
    @location(3) glow:vec4f,
}
@fragment fn custom_layer_model(v:Varying)->LayerOut{
    let ux=dpdx(v.uv);let uy=dpdy(v.uv);
    let coverage=model_alpha(v.props.z,v.uv,ux,uy)*v.vertex_mask;
    let t=told_surface(v,slopes(v));
    var alpha=sat(v.albedo.a*select(1.,coverage,v.data.y>.5));
    if t.alpha>=0.{alpha=sat(t.alpha);}
    if coverage<v.dye.w||alpha<.002{discard;}
    return LayerOut(vec4f(clamp(t.base,vec3f(0.),vec3f(1.)),alpha),vec4f(.5+.5*t.n,alpha),
        vec4f(sat(t.rough),sat(t.metal),sat(t.wetness),alpha),vec4f(t.emission,alpha));
}
