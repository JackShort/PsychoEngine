@group(0) @binding(8) var material_map:texture_2d<f32>;
@group(0) @binding(9) var tile_sampler:sampler;

@group(0) @binding(10) var materials_rgb:texture_2d_array<f32>;
@group(0) @binding(11) var materials_orm:texture_2d_array<f32>;
// Match material::MAX_LAYERS, visual::RTT_SLOT_BASE and MAX_RENDER_TARGETS.
const MATERIAL_COUNT=2016u;
const MODEL_LAYER_END=64u+MATERIAL_COUNT;
const RTT_FIRST=MATERIAL_COUNT+1u;
const RTT_END=RTT_FIRST+16u;
const RTT_REACTIVE:vec2f=vec2f(.64,1.);
struct LayerTable{ layer:array<vec4f,MATERIAL_COUNT> }
@group(0) @binding(12) var<uniform> surfaces:LayerTable;
/*OE_MATERIAL_DETAIL*/
/*OE_MATERIAL_VIRTUAL*/
/*OE_RTT_DECL*/
/*OE_BAKED_DECL*/
/*OE_BINDLESS_DECL*/
fn surface_color(slot:u32,p:vec2f,lod:f32)->vec4f{
    /*OE_VIRTUAL_COLOR*/
    /*OE_DETAIL_COLOR*/
    /*OE_BINDLESS_COLOR*/
    return textureSampleLevel(materials_rgb,tile_sampler,p,i32(slot),lod);
}
struct SurfaceSample{
    base:vec3f, alpha:f32, detail:vec2f, roughness:f32, metal:f32
}
fn loaded(slot:u32)->bool{return surfaces.layer[slot].x>0.&&(u32(surfaces.layer[slot].z)&32u)==0u;}
fn baked(slot:u32,p:vec2f,span:f32)->SurfaceSample{
    /*OE_VIRTUAL_PAIR*/
    /*OE_BINDLESS_PAIR*/
    let config=surfaces.layer[slot];
    let lod=max(config.y,log2(max(.001,span*config.w))-.36);
    var tex:vec4f;
    var nrm:vec4f;
    /*OE_DETAIL_PAIR*/{
        tex=textureSampleLevel(materials_rgb,tile_sampler,p,i32(slot),lod);
        nrm=textureSampleLevel(materials_orm,tile_sampler,p,i32(slot),lod);
    }
    // 8-bit neutral tangent components are exactly 128. Treat them as zero
    // so UV seams on smooth unperturbed surfaces cannot catch the light.
    let tangent=max(vec2f(-1.),(nrm.xy*255.-128.)/127.);
    return SurfaceSample(rgb(tex.rgb),tex.a,tangent,nrm.z,nrm.w);
}
// With both screen gradients, so a virtual layer can filter anisotropically.
fn baked_grad(slot:u32,p:vec2f,ds:vec2f,dt:vec2f)->SurfaceSample{
    /*OE_VIRTUAL_GRAD*/
    return baked(slot,p,max(length(ds),length(dt)));
}
// A model's vertex tangent in the plane of the surface, and its handedness
// in w; zero w holds none. shade_surface sets it for each pixel.
var<private> vertex_frame:vec4f;
// The unit tangent and bitangent, up the image, of the vertex frame around `n`.
fn frame_axes(n:vec3f)->mat2x3f{
    let tangent=normalize(vertex_frame.xyz-n*dot(n,vertex_frame.xyz)+vec3f(1e-12,0.,0.));
    return mat2x3f(tangent,cross(n,tangent)*vertex_frame.w);
}
// Turn `n` by a normal map's `delta`, as glTF reads one: X along +U and Y
// up the image, toward -V. The vertex frame is smooth across triangles;
// without one, the frame comes from how position and texture coordinates
// change across the pixel. That frame runs along -U and -V, since dpdy
// points down the screen, so X turns over.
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
fn axis_uv(p:vec3f,n:vec3f)->vec2f{
    if abs(n.y)>.84{return p.xz;}
    return vec2f(select(p.z,p.x,abs(n.z)>abs(n.x)),-p.y);
}
/*OE_CUSTOM_MATERIAL_DECLS*/

struct Vertex{
    @location(0) pos:vec3f,
    @location(1) norm:vec4f,
    @location(2) color:vec4f,
    @location(3) props:vec4u,
    @location(4) uv:vec2f,
    @location(5) tag:u32,
}
struct Object{
    @location(6) right:vec4f,
    @location(7) up:vec4f,
    @location(8) front:vec4f,
    @location(9) center:vec4f,
    @location(10) info:vec4f,
}
struct ShadePoint{
    @builtin(position) pos:vec4f,
    @location(0) uv:vec2f,
    @location(1) @interpolate(flat) kind:u32,
    @location(2) card:vec2f,
}
fn model_matrix(obj:Object)->mat4x4f{
    return mat4x4f(obj.right,obj.up,obj.front,obj.center);
}
// Only bind-space masks widen location 8 to vec4f. The stock program
// carries a single scalar, and the motion and decal lanes never change.
alias OEMaskLane=/*OE_MASK_LANE*/f32;
fn oe_mask_lane(alpha:f32,point:vec3f)->OEMaskLane{return /*OE_MASK_PACK*/alpha;}
fn oe_mask_alpha(value:OEMaskLane)->f32{return value/*OE_MASK_READ*/;}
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
   @location(8) vertex_mask:OEMaskLane,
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
fn understory(m:u32)->bool{return (m>=29u&&m<32u)||m==44u||m==52u;}
fn blade_t(ao:f32)->f32{return sat((ao*255.-163.)*(1./92.));}
fn sway(p:vec3f,v:Vertex,t:f32)->vec3f{
    let m=v.props.z;let uv=v.uv;
    var o=p;
    let k=uv.y;let wind=f.weather.x;
    if m==2u||m==22u||understory(m){
       let wave=sin(t*2.2+p.x*1.9-p.z*.631)+.38*sin(t*4.3+p.z*.8);
       // Crops need their own root and tip, independent of the atlas row.
       let bend=select(1.-uv.y,blade_t(v.color.a),v.norm.w>.125);
       let d=wave*wind*.047*select(select(1.,bend,m>=29u),k,m==2u);
       o+=vec3f(d,-.25*abs(d),d*.407);
    }else if m==3u||m==23u||m==45u||m==51u||m==53u||m==54u{
       let x=sin(t*1.3+p.x*.49-p.z*.341+p.y*.28);
       o+=vec3f(x,x*.14,-.33*x)*wind*min(.076,max(.0,p.y)*.012);
    }else if m==9u||m==25u{
       let phase=p.x*.75+p.z*.32-t*4.2+uv.x*9.;
       o+=vec3f(-.038*sin(phase*.7),.052*cos(phase*.63)-.088,.179*sin(phase)+.052*sin(phase*1.7+uv.y*3.))*uv.x*wind;
    }
    return o;
}
// Resolve the layer once per vertex. Negative markers address a
// pre-baked spray. Keep the original kind for wind, visibility,
// material IDs, shadows and illumination. The fourth property is a
// vertex-only repeat count or a joint channel for these kinds.
fn card_layer(v:Vertex)->u32{
    if v.props.z>=29u&&v.props.z<64u{
        if v.norm.w<-.125{return u32(round(-127.*v.norm.w));}
        return fixed_layer(v.props.z);
    }
    return v.props.w;
}
fn vs_main(v:Vertex,model:mat4x4f,old:mat4x4f,dye:vec4f,state:vec4f)->Varying{
    var o:Varying;
    let p=model*vec4f(v.pos,1.);
    let prev=old*vec4f(v.pos,1.);
    o.p=sway(p.xyz,v,f.eye.w);
    o.pos=f.clip*vec4f(o.p,1.);
    o.old=f.previous*vec4f(sway(prev.xyz,v,f.view.w),1.);
    o.n=normalize((model*vec4f(v.norm.xyz,0.)).xyz);
    if v.props.z==9u||v.props.z==25u{
       let phase=p.x*.75+p.z*.32-f.eye.w*4.2+v.uv.x*9.;
       o.n=normalize(o.n-vec3f(cos(phase)*v.uv.x*.82,.12*sin(phase),0.)*f.weather.x);
    }
    o.albedo=vec4f(rgb(v.color.rgb),v.color.a);
    o.uv=v.uv;o.props=vec4u(v.props.xyz,card_layer(v));
    // Ground: the way to the nearest path (PATH_REACH in landscape.rs).
    if v.props.z==1u{o.uv.x*=4.;}
    o.dye=dye;o.data=state;
    o.vertex_mask=oe_mask_lane(v.norm.w,vec3f(0.));
    o.slab=vec4u(0u);
    o.blend_v=v.color.r;
    o.custom_mat=vec4u(0u);
    o.local_p=v.pos;
    o.local_n=v.norm.xyz;
    return o;
}
const IDENTITY=mat4x4f(1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.);
@vertex fn scenery(v:Vertex,obj:Object)->Varying{
    let model=model_matrix(obj);
    let id=select(f32(v.tag),obj.info.w,obj.info.w>0.);
    var o=vs_main(v,model,model,vec4f(1.),vec4f(id,0.,0.,0.));
    o.albedo=vec4f(o.albedo.rgb*obj.info.rgb,o.albedo.a);
    if v.props.z>=32u&&v.props.z<64u{o.uv*=f32(max(1u,v.props.w));}
    let axis=mat3x3f(obj.right.xyz,obj.up.xyz,obj.front.xyz);
    let len2=vec3f(dot(axis[0],axis[0]),dot(axis[1],axis[1]),dot(axis[2],axis[2]));
    o.n=normalize(axis*(v.norm.xyz/max(vec3f(1e-12),len2))+vec3f(1e-8));
    let rtt_tag=u32(round(id));
    if f.rtt.x!=0u&&rtt_tag!=0u&&(rtt_tag==f.rtt.z||rtt_tag==f.rtt.w){o.pos=vec4f(0.,0.,2.,1.);}
    return o;
}
fn caster(v:Vertex,model:mat4x4f,light:mat4x4f)->vec4f{
    let p=model*vec4f(v.pos,1.);
    return light*vec4f(sway(p.xyz,v,f.eye.w),1.);
}
fn terrain_shadow(v:Vertex,obj:Object,light:mat4x4f)->ShadePoint{
    return ShadePoint(caster(v,model_matrix(obj),light),v.uv*f32(max(1u,v.props.w)),
        v.props.z,vec2f(v.norm.w,v.color.a));
}
@vertex fn terrain_near(v:Vertex,obj:Object)->ShadePoint{return terrain_shadow(v,obj,f.sun_near);}
@vertex fn terrain_far(v:Vertex,obj:Object)->ShadePoint{return terrain_shadow(v,obj,f.sun_far);}
fn fixed_layer(kind:u32)->u32{
    if kind<32u{return max(1u,f.ground_layers[1][kind-28u])-1u;}
    return kind-32u;
}
fn threshold(layer:u32,footprint:f32)->f32{
   let t=smoothstep(.0038,.148,footprint);
   if layer==19u{return mix(.442,.476,t);}
   if layer==20u{return mix(.379,.09,t);}
   if layer==21u||layer==22u{return mix(.293,.148,t);}
   if layer==12u{return mix(.321,.135,t);}
   return mix(.432,.335,t);
}
// A cropped scan can end in opaque texels, even at its finest mip.
// Feather the exposed sides and stagger individual tips in card space.
// The UV phase belongs to the crop, so camera motion cannot move a cut.
fn card_alpha(alpha:f32,uv:vec2f,card:vec2f)->f32{
    if card.x<.125{return alpha;}
    let t=blade_t(card.y);
    let x=(card.x*254.-159.)*(1./95.);
    let phase=uv.x*18.+x*6.8+(x*.91+.43)*t*(1.-t)*1.9;
    let blade=abs(fract(phase)*2.-1.);
    let canopy=t+t*t*(.15*x*x+.122*blade);
    let bound=abs(x)+.151*t*t;
    return alpha*(1.-smoothstep(.91,.996,max(canopy,bound)));
}
@fragment fn cutout(v:ShadePoint){
    let span=max(length(dpdx(v.uv)),length(dpdy(v.uv)));
    if v.kind>=29u&&v.kind<64u{
        let slot=fixed_layer(v.kind);
        let config=surfaces.layer[slot];
        if (u32(config.z)&1u)!=0u{
            let lod=max(config.y,log2(max(.001,span*config.w))-.77);
            let opacity=surface_color(slot,v.uv,lod).a;
            if card_alpha(opacity,v.uv,v.card)<threshold(slot,span){discard;}
        }
    }
}

// Local model instances share a geometry page. A zero joint base selects the
// rigid path. Previous and current joint palettes use the exact same indices.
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
struct ModelJoint{current:mat4x4f,old:mat4x4f}
@group(0) @binding(14) var<storage,read> model_joints:array<ModelJoint>;
@group(0) @binding(15) var<storage,read> model_instances:array<ModelInstance>;
// The upper 24 bits hold a 1-based row offset in the dynamic prefix.
// Displacements are signed normalized 16-bit pairs, shared across instances.
@group(0) @binding(26) var<storage,read> model_deltas:array<u32>;
// `wrinkle` is skin's four wrinkle region weights as signed bytes, from the
// last word of the morph row's header; zero with no row.
struct ShapeSample{point:vec3f,normal:vec3f,previous:vec3f,wrinkle:u32/*OE_COORD_FIELDS*/}
/*OE_STREAM_FUNCTIONS*/
// A dense row contains the first word directly. A sparse one sets bit 31
// and starts with one (prefix offset, low mask, high mask) per 64 vertices.
// Offsets count 12-byte units, including the table. Address zero belongs
// to the row prefix and cannot be a displacement.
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
    var result=ShapeSample(v.pos,v.norm.xyz,v.pos,0u/*OE_COORD_INIT*/);
    /*OE_COORD_BEGIN*/
    var row=refs>>8u;
    /*OE_STREAM_MORPH*/
    if row==0u {return result;}
    let head=(row-1u)*4u;
    let vertex=index-model_deltas[head];
    let count=model_deltas[head+1u];
    result.wrinkle=model_deltas[head+3u];
    /*OE_TARGET_GROUP*/
    for(var i=0u;i<count;i++){
        /*OE_TARGET_NEXT*/
        let base=head+(i+1u)*4u;
        let first=morph_address(model_deltas[base],vertex);
        if first==0u {continue;}
        let tagged_scale=bitcast<f32>(model_deltas[base+1u]);
        let scale=/*OE_COORD_SCALE*/(tagged_scale);
        let weight=bitcast<f32>(model_deltas[base+2u]);
        let prior=bitcast<f32>(model_deltas[base+3u]);
        let xy=unpack2x16snorm(model_deltas[first]);
        let zx=unpack2x16snorm(model_deltas[first+1u]);
        let yz=unpack2x16snorm(model_deltas[first+2u]);
        let delta=vec3f(xy,zx.x)*scale;
        /*OE_COORD_STEP*/
        result.point+=delta*weight;
        result.previous+=delta*prior;
        result.normal+=vec3f(zx.y,yz)*(weight*2.);
    }
    if dot(result.normal,result.normal)<1e-12 {result.normal=vec3f(0.,1.,0.);}
    /*OE_COORD_FINISH*/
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
    /*OE_TARGET_GROUP*/
    for(var i=0u;i<count;i++){
        /*OE_TARGET_NEXT*/
        let base=head+(i+1u)*4u;
        // The row can be active solely for the preceding pose.
        let weight=bitcast<f32>(model_deltas[base+2u]);
        if weight==0.{continue;}
        let first=morph_address(model_deltas[base],vertex);
        if first==0u {continue;}
        let scale=/*OE_COORD_SCALE*/(bitcast<f32>(model_deltas[base+1u]));
        let xy=unpack2x16snorm(model_deltas[first]);
        let zx=unpack2x16snorm(model_deltas[first+1u]);
        let delta=vec3f(xy,zx.x)*scale;
        point+=delta*weight;
    }
    return point;
}
// Composable Substrate slab descriptor packed in `model_deltas` via bit 31 of
// the morph header's word 2. Zero when unused (zero extra reads or bindings).
const SLAB_FLAG:u32=0x80000000u;
fn slab_for(refs:u32)->vec4u{
    var row=refs>>8u;
    /*OE_STREAM_MORPH*/
    if row==0u{return vec4u(0u);}
    let head=(row-1u)*4u;
    let tag=model_deltas[head+2u];
    if (tag&SLAB_FLAG)==0u{return vec4u(0u);}
    let s=((tag&0x7fffffffu)-1u)*4u;
    return vec4u(model_deltas[s],model_deltas[s+1u],model_deltas[s+2u],model_deltas[s+3u]);
}
fn unpack_slab_rgb5(bits:u32)->vec3f{
    let s=vec3f(f32(bits&31u),f32((bits>>5u)&31u),f32((bits>>10u)&31u))*(1./31.);
    return s*s;
}
// Opt-in normal-aligned micro-displacement shared identically across `visual`,
// `visual_depth`, `visual_near`, and `visual_far` so silhouettes and shadow
// cascades match bit-for-bit without cracks across UV seams.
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
// The upper 24 bits of the texture reference travel in the flat
// properties varying, separate from the morph row and emissive layer.
struct Coating { family:u32, weight:f32, rough:f32, reflectance:f32 }
// The matte light of the part of the glass that is not clear, once shaded.
var<private> pane_body:vec3f=vec3f(0.);
fn coating(bits:u32)->Coating{
    let ior=1.+1.5*f32(bits>>25u)/127.;
    return Coating((bits>>8u)&7u,f32((bits>>11u)&127u)/127.,f32((bits>>18u)&127u)/127.,sq((ior-1.)/(ior+1.)));
}
// Light that meets a rough face from within, too flat to leave, comes back out
// in front as matte light. This is the share per face, fitted to rays through
// panes with two rough faces, and the same light is missing from the view.
fn pane_haze(rough:f32,nov:f32)->f32{let x=sq(sq(rough)/max(nov,.2));return .22*x/(x+.28);}
fn pane_share(layer:Coating,nov:f32,lost:f32)->f32{
    let fresnel=layer.reflectance+(1.-layer.reflectance)*pow(1.-sat(nov),5.);
    return 1.-layer.weight*(1.-fresnel)*(1.-lost);
}
// How opaque one face is: what it reflects, and the haze of rough glass.
fn pane_alpha(layer:Coating,nov:f32)->f32{return pane_share(layer,nov,pane_haze(layer.rough,nov));}
// The share of its own glow that a face shows, for lit bulbs and signs.
fn pane_glow(layer:Coating,nov:f32)->f32{return pane_share(layer,nov,.055+.19*layer.rough);}
// Root to tip direction of a fibre: an angle around the stored normal, from
// a reference that depends on the normal alone. Zero holds no direction.
// The cooker's art::visual::flow writes the byte with the same frame.
fn fibre_flow(norm:vec4f)->vec3f{
    let step=round(norm.w*127.);
    if step==0.{return vec3f(0.);}
    let n=normalize(norm.xyz);
    let side=normalize(cross(n,select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(norm.y)*127.>114.5)));
    let angle=(step-.5*sign(step))*.024736950;
    return side*cos(angle)+cross(n,side)*sin(angle);
}
// A strand is stored as a ribbon lying flat on the card it grew from, half
// its width to each side along normal × direction. Turn it to face the eye.
// A strand thinner than STRAND_PIXELS keeps that width on screen and covers
// that much less of it, so a hair never falls between pixels.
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
// Which share of its strands a pixel keeps. The pattern moves with the
// view's jitter, so the temporal resolve averages it into cover.
// `own` differs from strand to strand, so strands that cross in a pixel are
// kept or dropped apart and their cover adds up.
fn strand_dither(p:vec2f,own:f32)->f32{
    let phase=fract(dot(f.lens.yz*f.screen.xy,vec2f(.754877669,.569840296)));
    return fract(52.9829189*fract(dot(floor(p),vec2f(.06711056,.00583715)))+phase+own*97.618034);
}
/*OE_FOLIAGE*/
// Rotate the authored normal along the deflected stem, preserving the
// petal's own shading. The rooted basis and the current and previous
// vertex positions use the same wind and contact solution.
fn plant_normal(n:vec3f,delta:vec3f,height:f32)->vec3f{
    let axis=normalize(vec3f(delta.x*1.4,max(.015,height+delta.y),delta.z*1.4));
    let twist=vec3f(axis.z,0.,-axis.x);
    let change=cross(twist,n);
    return n+change+cross(twist,change)/(1.+axis.y);
}
// 12-bit material and glow/RTT slot packing across ModelInstance.refs / custom_mat.z
// and Varying.props. Matches visual::pack_material_slots.
fn instance_primary_slot(instance:ModelInstance)->u32{
    return (instance.refs.z&255u)|(((instance.custom_mat.z>>16u)&15u)<<8u);
}
fn instance_glow_slot(instance:ModelInstance)->u32{
    return (instance.refs.w&255u)|(((instance.custom_mat.z>>20u)&15u)<<8u);
}
fn varying_glow_slot(props:vec4u)->u32{
    return (props.w&255u)|(((props.y>>16u)&15u)<<8u);
}
// The high glow slot starts at bit 16. Bit 9 is local to this varying.
const RECEIVER_MOTION:u32=512u;
// Metallic in the low byte. Bit 8 marks a glowing piece that is changing,
// which the CPU stores as an offset of two: see GlowWatch in visual.rs.
fn metal_and_glow(y:f32)->u32{
    let live=y>1.5;
    return u32(round(sat(y-select(0.,2.,live))*255.))|select(0u,256u,live);
}
// What every vertex of a piece has alike. Both stages can read it from its row.
fn piece_fields(o:ptr<function,Varying>,instance:ModelInstance){
    (*o).custom_mat=instance.custom_mat;
    (*o).dye=instance.glow;
    let rough_u8=u32(round((1.-sat(instance.response.x))*255.));
    let primary_slot=instance_primary_slot(instance);
    let glow_slot=instance_glow_slot(instance);
    (*o).props=vec4u(rough_u8|((instance.refs.y>>20u)<<8u)|((instance.custom_mat.z&ROW_REAL_RELIEF)>>10u),metal_and_glow(instance.response.y)|(((glow_slot>>8u)&15u)<<16u),64u+primary_slot,(glow_slot&255u)|(instance.refs.z&0xffffff00u));
    let wetness_scale=1.-f32(instance.refs.x>>24u)/255.;
    (*o).data=vec4f(f32(instance.refs.x&0x00ffffffu),instance.response.w,wetness_scale,select(0.,instance.tint.a,(instance.custom_mat.z&SOLID_FADE)!=0u));
}
// A piece that joints, shapes or cloth move and that several passes draw is moved once, before all of them,
// by `move_vertices`. Its row then has ROW_MOVED, and custom_mat.w says where its vertices lie, counted from
// the number that each has among all vertices. See moved_vertices.blood.
const ROW_MOVED:u32=8u;
// `back` leads from where the vertex was in the last picture, `scale` is how much its piece is enlarged.
struct MovedVertex{p:vec3f,back:u32,back_scale:u32,n:u32,tangent:u32,flow:u32}
@group(0) @binding(69) var<storage,read> moved_vertices:array<MovedVertex>;
// The code of a game's own material has bits of its own in this word.
fn row_moved(instance:ModelInstance)->bool{return (instance.custom_mat.z&ROW_MOVED)!=0u&&instance.custom_mat.x==0u;}
fn moved_at(instance:ModelInstance,corner:u32)->u32{return instance.custom_mat.w+model_vertex_number(corner);}
// A direction in 30 bits, a bit that says that there is one, and one that is free.
fn moved_axis(v:vec3f)->u32{
    if dot(v,v)<1e-24{return 0u;}
    let q=vec2u(vec2i(round(oct_encode(v)*16383.))+vec2i(16384));
    return q.x|(q.y<<15u)|0x40000000u;
}
fn moved_axis_read(bits:u32)->vec3f{
    if (bits&0x40000000u)==0u{return vec3f(0.);}
    return vis_oct_decode(vec2f(vec2i(vec2u(bits,bits>>15u)&vec2u(32767u))-vec2i(16384))/16383.);
}
// What only `move_vertices` asks `visual_point` for: where the vertex was, and the scale of its piece.
var<private> moved_from:vec3f;
var<private> moved_scale:f32;
@vertex fn visual(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->Varying{return visual_point(inst,corner);}
// The same in the view of a lamp, for what it shines through. See pane_tint.
@vertex fn visual_pane(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->Varying{
    var v=visual_point(inst,corner);
    v.pos=f.sun_near*vec4f(v.p,1.);
    return v;
}
// Skin stores thickness in the byte of the direction and needs none. Its wrinkle weights ride in the rest,
// two bytes to a whole number, which every pixel of the piece reads back exactly.
fn skin_flow(v:ModelVertex,shape:ShapeSample,scale:f32)->vec3f{
    return vec3f(skin_depth(v.norm.w)*scale,f32(shape.wrinkle&65535u),f32(shape.wrinkle>>16u));
}
fn visual_point(inst:u32,corner:u32)->Varying{
    return visual_vertex(inst,corner,row_moved(model_instances[inst]));
}
// `moved` if the vertex is read from where `move_vertices` has put it.
fn visual_vertex(inst:u32,corner:u32,moved:bool)->Varying{
    let instance=model_instances[inst];
    let v=model_decode(corner,true,true,!moved,!moved&&(instance.refs.y&JOINT_MASK)!=0u);
    let index=model_effect_index(corner,instance.refs,instance.custom_mat.z);
    var o:Varying;
    var shape=morph_vertex(v,instance.refs.w,index);
    // Material charts and caster masks follow the same pre-skin fit.
    // The streamed surface supplies only the moving geometry below.
    o.local_p=/*OE_COORD_POSITION*/shape.point;
    o.local_n=/*OE_COORD_NORMAL*/shape.normal;
    let slab=slab_for(instance.refs.w);
    o.uv=v.uv*instance.response.z*instance.uv_xform.xy+instance.uv_xform.zw;
    let family=(instance.refs.z>>8u)&7u;
    // Motion relative to the shadow map, independent of camera travel
    // and procedural wind. Current and previous poses already include skin.
    var travel:vec3f;
    var scale:f32;
    if moved{
        let at=moved_vertices[moved_at(instance,corner)];
        let back=unpack2x16float(at.back_scale);
        travel=vec3f(unpack2x16float(at.back),back.x);
        scale=back.y;
        o.p=at.p;
        o.pos=f.clip*vec4f(o.p,1.);
        o.old=f.previous*vec4f(o.p-travel,1.);
        o.n=vis_oct_decode(unpack2x16snorm(at.n));
        let turned=(at.tangent&0x40000000u)!=0u;
        o.tangent=vec4f(moved_axis_read(at.tangent)*scale,select(0.,select(1.,-1.,(at.tangent>>31u)!=0u),turned));
        if family==3u{o.flow=skin_flow(v,shape,scale);}
        else if family==4u||instance.glow.w<0.{o.flow=moved_axis_read(at.flow)*scale;}
    }else{
        let m=deform(v,instance,false);
        let old=deform(v,instance,true);
        var tangent=v.tangent;
        var disp_base_n=v.norm.xyz;
        /*OE_STREAM_SKIN_VERTEX*/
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
        travel=rest_p-rest_old;
        scale=length(m[0].xyz);
        // The tangent turns with the surface; a mirroring transform turns its
        // handedness over. Shading keeps it in the plane of the final normal,
        // which morphs and deformation may have moved.
        let mirrored=dot(m[0].xyz,cross(m[1].xyz,m[2].xyz))<0.;
        o.tangent=vec4f((m*vec4f(tangent.xyz,0.)).xyz,select(tangent.w,-tangent.w,mirrored));
        if family==3u{
            o.flow=skin_flow(v,shape,scale);
        }else if family==4u||instance.glow.w<0.||instance.custom_mat.x!=0u{
            o.flow=(m*vec4f(fibre_flow(v.norm),0.)).xyz;
        }
        /*OE_STREAM_VISUAL*/
        /*OE_CUSTOM_MATERIAL_VERTEX_VISUAL*/
        moved_from=old_p;
        moved_scale=scale;
    }
    let mask=instance.glow.w>0.&&instance.response.w<.5;
    o.slab=slab;
    o.blend_v=v.color.r;
    piece_fields(&o,instance);
    let vertex_blend_r=((slab.z&SLAB_FLAG)!=0u)&&((slab.z&7u)==4u);
    let v_rgb=select(rgb(v.color.rgb),vec3f(1.),vertex_blend_r);
    o.albedo=instance.tint*vec4f(v_rgb,select(v.color.a,1.,mask));
    o.props.y|=select(0u,RECEIVER_MOTION,dot(travel,travel)>sq(4.*f.soft.w));
    if glass_pane(instance.response.w){
        // Where on the pane this is, from -1 to 1. The rim is plain glass.
        let axis=u32(instance.response.z);
        if abs(v.norm[axis])>PANE_SIDE{
            o.uv=vec2f(v.pos[(axis+1u)%3u],v.pos[(axis+2u)%3u])*instance.uv_xform.xy+instance.uv_xform.zw;
        }else{o.data.y-=.375;}
    }
    o.vertex_mask=oe_mask_lane(select(1.,v.color.a,mask),v.pos);
    // A negative test level marks a strand and holds how far it has faded in.
    if instance.glow.w<0.{
        let strand=strand_face(o.p,o.n,o.flow,v.uv.x*scale);
        o.p+=strand.shift;
        o.pos=f.clip*vec4f(o.p,1.);
        o.old+=f.previous*vec4f(strand.shift,0.);
        o.vertex_mask=oe_mask_lane(strand.cover*-instance.glow.w,v.pos);
        o.albedo.a=instance.tint.a;
        o.data.w=v.color.a;
    }
    let rtt_tag=instance.refs.x&0x00ffffffu;
    if f.rtt.x!=0u&&rtt_tag!=0u&&(rtt_tag==f.rtt.z||rtt_tag==f.rtt.w){o.pos=vec4f(0.,0.,2.,1.);}
    return o;
}
// What a model hands to its pixels. A crowd has about a triangle for each pixel, and a card that draws in tiles
// keeps all of this for every vertex until the picture is done. So what is alike for the whole piece stays in
// its row, and the pixels read it there.
struct ModelLane{
   @invariant @builtin(position) pos:vec4f,
   @location(0) p:vec3f,
   @location(1) n:vec3f,
   @location(2) albedo:vec4f,
   @location(3) uv:vec2f,
   // The row in the low 22 bits, then LANE_MOVES, LANE_RIM and a byte for how far a strand has faded in
   @location(4) @interpolate(flat) piece:u32,
   // Without the depth, which nobody asks for
   @location(5) old:vec3f,
   @location(6) vertex_mask:OEMaskLane,
   @location(7) flow:vec3f,
   @location(8) tangent:vec4f,
   @location(9) local_p:vec3f,
   @location(10) local_n:vec3f,
   @location(12) blend_v:f32,
   /*OE_BAKED_LANE*/
}
// The same for the depth of a piece with holes
struct HoleLane{
   @invariant @builtin(position) pos:vec4f,
   @location(0) uv:vec2f,
   @location(1) @interpolate(flat) piece:u32,
   @location(2) alpha:f32,
   @location(3) vertex_mask:OEMaskLane,
}
const LANE_ROW:u32=0x3fffffu;
const LANE_MOVES:u32=0x400000u;
const LANE_RIM:u32=0x800000u;
fn lane_piece(inst:u32,v:Varying)->u32{
    let instance=model_instances[inst];
    return inst|select(0u,LANE_MOVES,(v.props.y&RECEIVER_MOTION)!=0u)|select(0u,LANE_RIM,v.data.y!=instance.response.w)
        |select(0u,u32(round(sat(v.data.w)*255.))<<24u,instance.glow.w<0.);
}
fn lane_fields(v:ptr<function,Varying>,piece:u32){
    let instance=model_instances[piece&LANE_ROW];
    piece_fields(v,instance);
    if (piece&LANE_MOVES)!=0u{(*v).props.y|=RECEIVER_MOTION;}
    if (piece&LANE_RIM)!=0u{(*v).data.y-=.375;}
    if instance.glow.w<0.{(*v).data.w=f32(piece>>24u)/255.;}
}
fn lane_of(inst:u32,v:Varying)->ModelLane{
    var o:ModelLane;
    o.pos=v.pos;o.p=v.p;o.n=v.n;o.albedo=v.albedo;o.uv=v.uv;
    o.piece=lane_piece(inst,v);
    o.old=v.old.xyw;o.vertex_mask=v.vertex_mask;o.flow=v.flow;o.tangent=v.tangent;
    o.local_p=v.local_p;o.local_n=v.local_n;o.blend_v=v.blend_v;
    /*OE_BAKED_SEND*/
    return o;
}
fn lane_surface(at:ModelLane)->Varying{
    var v:Varying;
    lane_fields(&v,at.piece);
    v.slab=slab_for(model_instances[at.piece&LANE_ROW].refs.w);
    v.pos=at.pos;v.p=at.p;v.n=at.n;v.albedo=at.albedo;v.uv=at.uv;
    v.old=vec4f(at.old.xy,0.,at.old.z);v.vertex_mask=at.vertex_mask;v.flow=at.flow;v.tangent=at.tangent;
    v.local_p=at.local_p;v.local_n=at.local_n;v.blend_v=at.blend_v;
    /*OE_BAKED_TAKE*/
    return v;
}
@vertex fn visual_lane(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->ModelLane{return lane_of(inst,visual_point(inst,corner));}
@vertex fn visual_holes(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->HoleLane{
    let v=visual_point(inst,corner);
    return HoleLane(v.pos,v.uv,lane_piece(inst,v),v.albedo.a,v.vertex_mask);
}
struct DepthPoint{
    @invariant @builtin(position) pos:vec4f,
}
// Depth-only vertex path for opaque model pieces that cannot discard.
// Uses the same position algebra as `visual` so `Equal` depth tests match
// without computing or exporting shading varyings.
@vertex fn visual_depth(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->DepthPoint{
    let instance=model_instances[inst];
    let rtt_tag=instance.refs.x&0x00ffffffu;
    if f.rtt.x!=0u&&rtt_tag!=0u&&(rtt_tag==f.rtt.z||rtt_tag==f.rtt.w){return DepthPoint(vec4f(0.,0.,2.,1.));}
    if row_moved(instance){return DepthPoint(f.clip*vec4f(moved_vertices[moved_at(instance,corner)].p,1.));}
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
    return DepthPoint(f.clip*vec4f(p,1.));
}
// The fitted variant uses exactly the camera's morph sample, once. With
// other masters only the original position-only loop is reachable.
struct MaskShape{point:vec3f,local_p:vec3f}
fn fitted_mask_shape(v:ModelVertex,refs:u32,index:u32)->MaskShape{
    let shape=morph_vertex(v,refs,index);
    return MaskShape(shape.point,/*OE_COORD_POSITION*/shape.point);
}
fn bind_mask_shape(v:ModelVertex,refs:u32,index:u32)->MaskShape{
    return MaskShape(morph_point(v,refs,index),v.pos);
}
fn mask_shape(v:ModelVertex,refs:u32,index:u32)->MaskShape{
    return /*OE_MASK_SHAPE*/bind_mask_shape(v,refs,index);
}
struct ModelShadow {
    @builtin(position) pos:vec4f,
    @location(0) uv:vec2f,
    @location(1) @interpolate(flat) kind:u32,
    @location(2) opacity:vec4f,
    @location(3) @interpolate(flat) custom_mat:vec4u,
    @location(4) p:vec3f,
    /*OE_MASK_SHADOW_FIELD*/
}
// Both shadow paths project precisely the same geometry, including
// skinned, morphed, wind-driven and streamed surfaces.
struct CasterPoint{projected:vec4f,swayed:vec3f,local_p:vec3f}
fn caster_point(corner:u32,v:ModelVertex,instance:ModelInstance,light:mat4x4f,slab:vec4u)->CasterPoint{
    let index=model_effect_index(corner,instance.refs,instance.custom_mat.z);
    let shape=mask_shape(v,instance.refs.w,index);
    if row_moved(instance){
        let p=moved_vertices[moved_at(instance,corner)].p;
        return CasterPoint(light*vec4f(p,1.),p,shape.local_p);
    }
    let m=deform(v,instance,false);
    var point=shape.point;
    var disp_base_n=v.norm.xyz;
    /*OE_STREAM_SKIN_POINT*/
    var disp_n:vec3f;
    if (slab.w&2047u)!=0u||(instance.custom_mat.z&16u)!=0u{disp_n=transform_normal(m,disp_base_n);}
    let rest_p=(m*vec4f(point,1.)).xyz+slab_displacement(point,disp_n,slab);
    var swayed=model_foliage(rest_p,m[3].xyz,v.norm.w,instance.refs.z,instance.custom_mat.z,false);
    /*OE_STREAM_SHADOW_ANCHOR*/
    /*OE_CUSTOM_MATERIAL_VERTEX_SHADOW*/
    var projected=light*vec4f(swayed,1.);
    /*OE_STREAM_CASTER*/
    return CasterPoint(projected,swayed,shape.local_p);
}
fn solid_caster(corner:u32,instance:ModelInstance,light:mat4x4f)->vec4f{
    if row_moved(instance){return light*vec4f(moved_vertices[moved_at(instance,corner)].p,1.);}
    let slab=slab_for(instance.refs.w);
    let v=projected_vertex(corner,instance.refs,instance.custom_mat.z,false,slab.w);
    return caster_point(corner,v,instance,light,slab).projected;
}
@vertex fn solid_near(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->@builtin(position) vec4f{
    return solid_caster(corner,model_instances[inst],f.sun_near);
}
@vertex fn solid_far(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->@builtin(position) vec4f{
    return solid_caster(corner,model_instances[inst],f.sun_far);
}
fn model_shadow(corner:u32,instance:ModelInstance,light:mat4x4f)->ModelShadow{
    let slab=slab_for(instance.refs.w);
    var v:ModelVertex;
    if row_moved(instance){v=model_decode(corner,true,false,false,false);}
    else{v=projected_vertex(corner,instance.refs,instance.custom_mat.z,true,slab.w);}
    let clip=caster_point(corner,v,instance,light,slab);
    let mask=instance.glow.w>0.&&instance.response.w<.5;
    // The planner has put the share of light that glass blocks into its
    // opacity. The sign tells visual_cutout that it is glass.
    let tint_alpha=instance.tint.a*select(1.,-1.,coating(instance.refs.z).family==2u);
    // On an opaque draw, vertex alpha can carry material data. Camera
    // coverage rejects only values below .005. Interpolate the vertex
    // channel separately so the same test happens per shadow texel.
    let solid=tint_alpha>=.9999&&instance.response.w<.5&&instance.glow.w==0.;
    let separate=mask||solid;
    return ModelShadow(clip.projected,v.uv*instance.response.z*instance.uv_xform.xy+instance.uv_xform.zw,64u+instance_primary_slot(instance),
        vec4f(tint_alpha*select(v.color.a,1.,separate),instance.glow.w,instance.response.w,select(1.,v.color.a,separate)),
        instance.custom_mat,clip.swayed/*OE_MASK_SHADOW_POINT*/);
}
@vertex fn visual_near(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->ModelShadow{return model_shadow(corner,model_instances[inst],f.sun_near);}
@vertex fn visual_far(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->ModelShadow{return model_shadow(corner,model_instances[inst],f.sun_far);}
// For each 64 vertices the row of their piece, and the first of them as a triangle would name it. No 64 lie
// in two groups of the packed vertices. What they give lies at the same place in moved_out.
@group(0) @binding(70) var<storage,read_write> moved_out:array<MovedVertex>;
@group(0) @binding(71) var<storage,read> moved_runs:array<vec2u>;
@compute @workgroup_size(64) fn move_vertices(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) lane:u32){
    let run=moved_runs[group.x];
    let corner=run.y+lane;
    // How many there are in the group
    if (corner&1023u)>=(model_words[(corner>>10u)*64u+15u]&65535u){return;}
    let o=visual_vertex(run.x,corner,false);
    let back=o.p-moved_from;
    var axis=moved_axis(o.tangent.xyz);
    if o.tangent.w==0.{axis=0u;}else if o.tangent.w<0.{axis|=0x80000000u;}
    moved_out[group.x*64u+lane]=MovedVertex(o.p,pack2x16float(back.xy),pack2x16float(vec2f(back.z,moved_scale)),
        pack2x16snorm(oct_encode(o.n)),axis,moved_axis(o.flow));
}
// A card seen edge on stretches one screen axis across many texels. One
// sample at the mip that axis asks for blurs the mask across the whole card
// and thin shapes fail the test together. Up to four samples along the long
// axis, each at the mip of a quarter of it, keep the mask's detail across it.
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

fn symbol(p:vec2f,emblem:u32)->f32{
    let q=abs(p);let r=length(p);
    if emblem==0u{
       let outline=.193+.053*cos((p.y+.02)*32.)-.348*pow(q.y,1.13);
       let leaf=1.-smoothstep(outline,outline+.014,q.x);
       let small=1.-smoothstep(.0,.018,abs(fract((p.y+q.x*.64)*5.)-.5));
       let vein=1.-smoothstep(.006,.017,abs(p.x-p.y*.022));
       return sat(leaf*(1.-smoothstep(.257,.331,q.y))*(1.-vein*.81-small*.45)+vein*step(.194,p.y)*step(p.y,.433));
    }
    if emblem==1u{
       let angle=atan2(p.y,p.x);
       return max(1.-smoothstep(.183,.198,r),step(.223,r)*(1.-smoothstep(.252,.289,r-.082*cos(angle*12.))));
    }
    if emblem==2u{
        let v=p.y+.068*sin(p.x*10.);
        return (1.-smoothstep(.038,.054,min(abs(v),abs(abs(v)-.149))))*(1.-smoothstep(.28,.34,q.x));
    }
    let diamond=q.x*1.19+q.y;
    return (1.-smoothstep(.357,.383,diamond))*smoothstep(.124,.148,diamond);
}
fn heraldry(uv:vec2f,tint:vec3f,emblem:u32,banner:bool)->vec3f{
    let p=uv-vec2f(.5);
    let edge=min(.5-abs(p.x),.5-abs(p.y));
    let rim=(1.-smoothstep(.026,.034,edge))+step(.067,edge)*(1.-step(.078,edge));
    let gold=vec3f(.997,.635,.196);
    let detail=symbol((p+select(vec2f(0.,.056),vec2f(.05,0.),banner))*select(vec2f(1.08,1.13),vec2f(1.312,1.),banner),emblem);
    let accent=select(vec3f(1.,.885,.622),vec3f(.239,.052,.008),emblem==1u);
    return mix(mix(tint,gold,sat(rim)),accent,detail);
}
fn paths(q:vec2f)->f32{
    let x=q.x;let z=q.y;
    let a=abs(x*.81-z*.69+1.65*sin(z*.09)-1.);
    let b=abs(x*.65+z*.75+2.15*sin(x*.074)+.8);
    let c=abs(z+4.+1.6*sin(x*.155))+max(.0,17.-x);
    return min(min(a,b),min(c,abs(length(q)-4.2)+.2));
}
fn detail_tex(p:vec2f,lod:f32)->vec4f{
    return textureSampleLevel(material_map,tile_sampler,p,lod);
}
fn triplanar(p:vec3f,n:vec3f,lod:f32)->vec4f{
   let a=n*n;let b=a*a;
   let w=b/max(.001,b.x+b.y+b.z);
   return detail_tex(p.yz,lod)*w.x+detail_tex(p.xz,lod)*w.y+detail_tex(p.xy,lod)*w.z;
}
fn fur(seed:f32)->vec3f{
    if seed<.16{return vec3f(.746,.642,.477);}
    if seed<.41{return vec3f(.307,.102,.052);}
    if seed<.66{return vec3f(.175,.084,.046);}
    if seed<.83{return vec3f(.082,.062,.051);}
    return vec3f(.454,.151,.054);
}
// Turquin (2019) single-to-multi-scattering GGX energy compensation factor,
// matching `path_trace.wgsl::pt_gain`: gain = 1 + F0 * (1 / max(E_ss, 0.05) - 1).
// Recovers microfacet inter-reflection energy lost by single-scatter GGX on rough
// conductors and dielectrics with virtually zero ALU overhead.
fn multiscatter_gain(f0:vec3f,ess:f32)->vec3f{
   return vec3f(1.)+f0*((1.-ess)/max(ess,.05));
}
// Analytic single-scatter GGX directional albedo E_ss(N.V, roughness) from the
// pre-fitted height-correlated Smith integral `lobe_albedo(..., F0=1)` (zero
// texture reads, short-circuits to 1.0 on smooth surfaces).
fn ggx_ess(nv:f32,rough:f32)->f32{
   if rough<.15{return 1.;}
   return clamp(lobe_albedo(nv,rough,vec3f(1.)).x,.05,1.);
}
// Dual-tap prefiltered BRDF LUT read returning (scale_a, bias_b) so indirect IBL
// specular derives both `F0 * a + b` and `E_ss = a + b` with zero extra taps.
fn environment_brdf_ab(nv:f32,r:f32)->vec2f{
   let p=(clamp(vec2f(nv,r),vec2f(0.),vec2f(1.))*63.+.5)/vec2f(128.,64.);
   let lod=4.-f32(f.settings.x);
   return vec2f(
      textureSampleLevel(sky_image,sky_sampler,p,lod).a,
      textureSampleLevel(sky_image,sky_sampler,p+vec2f(.5,0.),lod).a,
   );
}
// Belcour & Barla (SIGGRAPH 2017) spectral thin-film interference (`KHR_materials_iridescence`).
// Packed into `slab.y` bit 31 (`SLAB_IRID_FLAG`) + `slab.z` bits 0..30 when no blend mask
// uses `slab.z`, with zero ALU cost when disabled (`irid_slab.x == 0.0`).
const SLAB_IRID_FLAG:u32=0x80000000u;
var<private> irid_slab:vec4f;
// CIE Illuminant E -> D65 Rec.709 linear RGB (column-major), white-preserving at OPD=0.
const IRID_XYZ_TO_RGB=mat3x3f(
   vec3f( 3.0799545,-0.9212582, 0.0528874),
   vec3f(-1.5371385, 1.8760108,-0.2040259),
   vec3f(-0.5428160, 0.0452474, 1.1511385),
);
fn eval_irid_sensitivity(opd:f32,shift:vec3f)->vec3f{
   let phase=TAU*opd*1e-9;
   let val=vec3f(5.4856e-13,4.4201e-13,5.2481e-13);
   let pos=vec3f(1.6810e6,1.7953e6,2.2084e6);
   let v=vec3f(4.3278e9,9.3046e9,6.6121e9);
   var xyz=val*sqrt(TAU*v)*cos(pos*phase+shift)*exp(-phase*phase*v);
   xyz.x+=9.7470e-14*sqrt(TAU*4.5282e9)*cos(2.2399e6*phase+shift.x)*exp(-4.5282e9*phase*phase);
   return IRID_XYZ_TO_RGB*(xyz*(1./1.0685e-7));
}
fn pow5(x:f32)->f32{let u=x*x;return u*u*x;}
fn eval_iridescence(outside_ior:f32,eta2:f32,cos_theta1:f32,thickness_nm:f32,base_f0:vec3f)->vec3f{
   let irid_ior=mix(outside_ior,eta2,smoothstep(0.,30.,thickness_nm));
   let sin2_t2=sq(outside_ior/max(irid_ior,1e-4))*(1.-sq(cos_theta1));
   let cos2_t2=1.-sin2_t2;
   if cos2_t2<0.{return vec3f(1.);}
   let cos_t2=sqrt(cos2_t2);
   // Top interface (outside medium -> thin film)
   let r0=sq((outside_ior-irid_ior)/(outside_ior+irid_ior));
   let r12=r0+(1.-r0)*pow5(1.-sat(cos_theta1));
   let t121=1.-r12;
   let phi12=select(0.,PI,irid_ior<outside_ior);
   let phi21=PI-phi12;
   // Bottom interface (thin film -> base material via F0 -> IOR)
   let sf=sqrt(clamp(base_f0,vec3f(0.),vec3f(.9999)));
   let base_ior=(vec3f(1.)+sf)/max(vec3f(1.)-sf,vec3f(1e-5));
   let r1_k=(vec3f(irid_ior)-base_ior)/(vec3f(irid_ior)+base_ior);
   let r1=r1_k*r1_k;
   let r23=clamp(r1+(vec3f(1.)-r1)*pow5(1.-cos_t2),vec3f(0.),vec3f(.9999));
   let phi23=select(vec3f(0.),vec3f(PI),base_ior<vec3f(irid_ior));
   // Fabry-Perot Airy summation (DC + m = 1, 2 Fourier harmonics)
   let opd=2.*irid_ior*thickness_nm*cos_t2;
   let phi=vec3f(phi21)+phi23;
   let r123=clamp(r12*r23,vec3f(0.),vec3f(.9999));
   let sr123=sqrt(r123);
   let rs=(t121*t121)*r23/max(vec3f(1.)-r123,vec3f(1e-5));
   var irid=vec3f(r12)+rs;
   var cm=rs-vec3f(t121);
   for(var m=1;m<=2;m++){
      cm*=sr123;
      let fm=f32(m);
      irid+=cm*(2.*eval_irid_sensitivity(fm*opd,fm*phi));
   }
   return clamp(irid,vec3f(0.),vec3f(1.));
}
fn ggx_ms_k(nv:f32,rough:f32)->f32{
   let e=ggx_ess(nv,rough);
   return (1.-e)/max(e,.05);
}
fn specular_mk(n:vec3f,v:vec3f,l:vec3f,f0:vec3f,rough:f32,ms_k:f32,has_irid:bool)->vec3f{
   let nl=sat(dot(n,l));
   if nl<=0.{return vec3f(0.);}
   let h=(v+l)*inverseSqrt(max(.000001,dot(v+l,v+l)));
   let nh=sat(dot(n,h));let nv=sat(dot(n,v));
   let a=max(.034,rough*rough);
   let a2=a*a;
   let distribution=a2/max(.0001,PI*sq(nh*nh*(a2-1.)+1.));
   let k=(rough+1.)*(rough+1.)*.125;
   let geom=.25/max(.001,(nv*(1.-k)+k)*(nl*(1.-k)+k));
   let vh=sat(dot(v,h));
   var fresnel=f0+(1.-f0)*pow5(1.-vh);
   if has_irid{
      if irid_slab.x>0.{
         fresnel=mix(fresnel,eval_iridescence(irid_slab.w,irid_slab.y,vh,irid_slab.z,f0),irid_slab.x);
      }
   }
   return min(vec3f(4.),fresnel*(vec3f(1.)+f0*ms_k)*distribution*geom*nl);
}
fn specular(n:vec3f,v:vec3f,l:vec3f,f0:vec3f,rough:f32)->vec3f{
   return specular_mk(n,v,l,f0,rough,ggx_ms_k(sat(dot(n,v)),rough),true);
}
// An anisotropic highlight stretches along `lobe_axis`, a world direction
// with the strength in w, after KHR_materials_anisotropy. Only the program
// for detailed surfaces sets it, for standard and clearcoat base layers.
var<private> lobe_axis:vec4f;
fn lobe_tangent(n:vec3f)->vec3f{return normalize(lobe_axis.xyz-n*dot(lobe_axis.xyz,n)+vec3f(1e-12,0.,0.));}
fn gloss_lobe_mk(n:vec3f,v:vec3f,l:vec3f,f0:vec3f,rough:f32,ms_k:f32,aniso:bool,has_irid:bool)->vec3f{
   if !aniso||lobe_axis.w<=0.{return specular_mk(n,v,l,f0,rough,ms_k,has_irid);}
   let nl=sat(dot(n,l));
   if nl<=0.{return vec3f(0.);}
   let h=(v+l)*inverseSqrt(max(.000001,dot(v+l,v+l)));
   let t=lobe_tangent(n);
   let nh=sat(dot(n,h));let nv=sat(dot(n,v));
   let a=max(.034,rough*rough);
   let along=mix(a,1.,lobe_axis.w*lobe_axis.w);
   let w=vec3f(dot(t,h)/along,dot(cross(n,t),h)/a,nh);
   let distribution=1./max(.0001,PI*along*a*sq(dot(w,w)));
   let k=(rough+1.)*(rough+1.)*.125;
   let geom=.25/max(.001,(nv*(1.-k)+k)*(nl*(1.-k)+k));
   let vh=sat(dot(v,h));
   var fresnel=f0+(1.-f0)*pow5(1.-vh);
   if has_irid&&irid_slab.x>0.{
      fresnel=mix(fresnel,eval_iridescence(irid_slab.w,irid_slab.y,vh,irid_slab.z,f0),irid_slab.x);
   }
   return min(vec3f(4.),fresnel*(vec3f(1.)+f0*ms_k)*distribution*geom*nl);
}
fn gloss_lobe(n:vec3f,v:vec3f,l:vec3f,f0:vec3f,rough:f32)->vec3f{
   let a=max(.034,rough*rough);
   let eff_r=select(rough,sqrt(sqrt(mix(a,1.,lobe_axis.w*lobe_axis.w)*a)),lobe_axis.w>0.);
   return gloss_lobe_mk(n,v,l,f0,rough,ggx_ms_k(sat(dot(n,v)),eff_r),true,true);
}
// The environment seen in an anisotropic surface: reflect about a normal
// bent towards the stretch, as the glTF sample viewer does.
fn lobe_normal(n:vec3f,v:vec3f,rough:f32)->vec3f{return lobe_normal_about(n,v,rough,lobe_axis);}
fn lobe_normal_about(n:vec3f,v:vec3f,rough:f32,axis:vec4f)->vec3f{
   let t=normalize(axis.xyz-n*dot(axis.xyz,n)+vec3f(1e-12,0.,0.));
   let bent=cross(cross(t,v),t);
   let k=1.-axis.w*(1.-rough);
   return normalize(mix(bent,n,k*k*k*k)+vec3f(1e-12,0.,0.));
}
struct Reflections { diffuse:vec3f, glossy:vec3f }
// Hair. `axis` runs from root to tip. Inclinations are sines against the
// plane normal to the fibre and `azimuth` is the cosine of the angle between
// light and view around it. Three paths after Marschner et al. 2003: light
// reflected at the surface (R), transmitted through (TT), and reflected once
// inside (TRT). Cuticle scales lean towards the root, so R moves to the root
// and the two coloured paths move to the tip.
struct Fibre { front:vec3f, through:vec3f, body:f32 }
// Normal distribution of the summed inclinations. Its deviation is twice the
// half-angle width, which keeps the reflected energy bounded.
fn fibre_lobe(x:f32,width:f32)->f32{return exp(-x*x/(8.*width*width))/(5.01326*width);}
// Von Mises ring around the fibre, normalized for a narrow lobe.
fn fibre_ring(kappa:f32,c:f32)->f32{return exp(kappa*(c-1.))*sqrt(kappa*.159155);}
fn fibre(axis:vec3f,v:vec3f,l:vec3f,pigment:vec3f,f0:f32,rough:f32,thin:f32)->Fibre{
    let si=dot(axis,l);let so=dot(axis,v);
    let ci=sqrt(max(0.,1.-si*si));let co=sqrt(max(0.,1.-so*so));
    let cd=sqrt(sat(.5+.5*(ci*co+si*so)));
    let azimuth=clamp((dot(l,v)-si*so)/max(.0001,ci*co),-1.,1.);
    let mid=sqrt(.5+.5*azimuth);
    let s=si+so;
    // Half-angle deviation of the surface highlight, 3.4 to 12.6 degrees.
    // Authored roughness keeps the width it had with the earlier lobes.
    let width=mix(.06,.22,rough*rough);
    let tilt=.07;
    let dye=max(pigment,vec3f(.0001));
    let depth=1./max(.25,cd);
    let fr=f0+(1.-f0)*pow5(1.-cd*mid);
    var front=vec3f(fibre_lobe(s+2.*tilt,width)*.25*mid*fr);
    let fi=f0+(1.-f0)*pow5(1.-.5*cd);
    front+=fibre_lobe(s-3.*tilt,2.*width)*fibre_ring(mix(18.,5.,rough),azimuth)*sq(1.-fi)*fi*pow(dye,vec3f(.8*depth));
    let ft=f0+(1.-f0)*pow5(1.-cd);
    let through=fibre_lobe(s-tilt,.5*width)*fibre_ring(mix(6.,2.5,rough),-azimuth)*sq(1.-ft)*thin*pow(dye,vec3f(.5*depth));
    let spread=ci/max(.09,cd*cd);
    return Fibre(front*spread,through*spread,ci);
}
// Hair behind the lit side of a lock sits in that lock's own shade. Both
// reflected paths fade across the terminator as a surface's cosine would,
// which also keeps the edge of a shadow map out of the highlight.
fn fibre_side(facing:f32)->f32{return smoothstep(-.2,.3,facing);}
// The sun that hair at `p` still gets, for each colour. The shadow map says
// how far behind the first surface the hair lies, and the light fades over
// that distance. Pale hair passes light on that dark hair swallows. The last
// number is the share of this in the light. The ordinary shadow holds the rest,
// where the texels are too wide to measure a lock.
const HAIR_STOP:f32=300.; // black hair lets 1/e of the light through 1/300 of a metre
fn hair_takes(dye:vec3f)->vec3f{return HAIR_STOP*(vec3f(1.)-.75*sqrt(clamp(dye,vec3f(0.),vec3f(1.))));}
fn hair_sun(p:vec3f,n:vec3f,plane:vec3f,dye:vec3f,px:vec2f)->vec4f{
    // The finest cascade that holds the point, like umbra().
    var i=SUN_DETAIL;var edge=1.;var next=f.cascade_pitch[0];
    if f.cascade.w>0u{edge=sun_edge(i,p);}
    if edge>=.985{
        for(var k=0u;k<min(f.cascade.x,2u);k++){
            i=k;edge=sun_edge(k,p);next=f.cascade_pitch[k+1u];
            if edge<.985{break;}
        }
    }
    if edge>=.985{return vec4f(0.);}
    let pitch=sun_pitch(i);
    // The next cascade takes over with the same share.
    let known=1.-smoothstep(vec2f(.012),vec2f(.03),vec2f(pitch,next));
    let share=mix(known.x,known.y,smoothstep(.88,.985,edge));
    if share<=0.{return vec4f(0.);}
    let q=p+(n*(.68-.44*sat(dot(n,f.sun.xyz)))+f.sun.xyz*.34)*pitch;
    let clip=sun_clip(i);
    let c=clip*vec4f(q,1.);
    let uv=c.xy/max(c.w,.000001)*vec2f(.5,-.5)+.5;
    if any(uv<vec2f(.002))||any(uv>vec2f(.998))||c.z<0.||c.z>1.{return vec4f(0.);}
    let span=sun_span(i);
    // Light spreads between the fibres, so what arrives is a mean over a disk. In a small one
    // the rim of each layer of cards would draw an edge of its own.
    let count=select(4u,8u,!oe_compact());
    let reach=max(HAIR_SPREAD,1.5*pitch)/(pitch*sun_side(i));
    // The slope of the surface without its relief and the turn of the pattern, as in sun_soft.
    let ax=vec3f(clip[0].x,clip[1].x,clip[2].x);
    let ay=vec3f(clip[0].y,clip[1].y,clip[2].y);
    let az=vec3f(clip[0].z,clip[1].z,clip[2].z);
    let cx=cross(ay,plane);let cy=cross(plane,ax);let det=dot(ax,cx);
    var slope=vec2f(0.);
    if abs(det)>1e-9{slope=vec2f(dot(az,cx),dot(az,cy))/det*vec2f(2.,-2.);}
    let phase=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
    let spin=TAU*fract(52.9829189*fract(dot(px,vec2f(.06711056,.00583715)))+phase);
    let stop=hair_takes(dye);
    var through=vec3f(0.);
    var turn=vec2f(cos(spin),sin(spin));
    let per=1./f32(count);
    for(var k=0u;k<count;k++){
        let o=turn*(disk_reach(k,per)*reach);
        turn=golden_turn(turn);
        let rise=clamp(dot(slope,o)*span,-2.*HAIR_SPREAD,2.*HAIR_SPREAD);
        let behind=(c.z-sun_depth(i,uv+o))*span+rise;
        // The depth in a texel is only as good as the texel is wide.
        through+=exp(-stop*max(0.,behind-pitch));
    }
    return vec4f(through*per,share);
}
// Root to tip direction on the surface. A stored direction comes first. The
// rest take the world direction of increasing V: dividing by the UV Jacobian
// keeps root to tip on mirrored islands and back faces, where the bare cross
// term changes sign. Tests compare against the size of their own inputs, so a
// distant card and a close one take the same branch.
fn fibre_axis(n:vec3f,gn:vec3f,stored:vec3f,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f)->vec3f{
    let det=ds.x*dt.y-ds.y*dt.x;
    let span=dot(ds,ds)*dot(dt,dt);
    var along=stored;
    if dot(stored,stored)<=0.{
        along=(dy*ds.x-dx*dt.x)*select(-1.,1.,det>=0.);
        if det*det<=1e-6*span{
            // Collapsed to a line in UV: follow the gradient of V on the surface.
            let side=select(-1.,1.,dot(dx,cross(dy,gn))>=0.);
            along=(cross(dy,gn)*ds.y+cross(gn,dx)*dt.y)*side;
        }
    }
    var flat=along-gn*dot(gn,along);
    if dot(flat,flat)<=1e-6*dot(along,along)||dot(along,along)<1e-30{
        // No usable UV direction. Hair hangs: take the fall line of the
        // skinned surface, which does not depend on the pixel footprint.
        let fall=select(vec3f(0.,-1.,0.),vec3f(1.,0.,0.),abs(gn.y)>.999);
        flat=fall-gn*dot(gn,fall);
    }
    flat=normalize(flat);
    // The unit direction then turns into the plane of the shading normal.
    // Triangles of one lock agree along their shared edges, and the detail
    // normal tilts the fibre, which moves the highlights along it.
    let bent=flat-n*dot(n,flat);
    return select(flat,normalize(bent),dot(bent,bent)>.06);
}
// Skin. One diffusion profile serves three ranges, after Christensen and
// Burley 2015: the screen filter in skin.wgsl up close, its integral over the
// local curvature where it spans under a pixel, and the share that crosses
// thin parts. art::visual::skin holds the same numbers and checks them.
const SKIN_SHAPE=vec3f(.00045,.00009,.000072);
// Mean red radius in pixels where the screen filter starts and where it
// carries all of the scattering. skin.wgsl reads the same pair.
const SKIN_NEAR=vec2f(.75,2.);
// Metres of body under a vertex from the fourth normal byte. Zero is unmeasured.
fn skin_depth(w:f32)->f32{
    let step=round(w*127.);
    return select(1.,.0005*exp2((step-1.)/18.),step>0.);
}
// Share of the scattering left to the screen filter for a profile whose red
// shape spans `px` pixels.
fn skin_near(px:f32)->f32{
    return select(0.,smoothstep(SKIN_NEAR.x,SKIN_NEAR.y,2.5*px),(f.shading.y&1u)!=0u);
}
// Diffuse response at the cosine `x` on a surface curving once per `1/k`
// shapes: Lambert with the terminator softened by the profile, same total.
fn skin_wrap(x:vec3f,k:vec3f)->vec3f{
    let w=1.65*k*inverseSqrt(1.+4.4*k*k)+1e-5;
    let w2=w*w;
    return .5*(x+sqrt(x*x+w2))/(sqrt(1.+w2)+w2*asinh(1./w));
}
fn skin_through(metres:f32,shape:vec3f)->vec3f{
    return .25*exp(-metres/shape)+.75*exp(-metres/(3.*shape));
}
// What the screen filter needs beside the light: the profile's scale in
// sevenths, the albedo's brightness to restore detail after filtering, and
// one bit of identity so two bodies in contact do not share light.
fn skin_pack(level:f32,albedo:f32,odd:bool)->f32{
    return (level+sat(albedo)*.996)*select(1.,-1.,odd);
}
// Fine relief in texture space: xy bends the highlight normal, z dims it in
// pores and w is the roughness that relief becomes once it is too small to
// draw. One tile of the noise spans about 21 mm of skin whatever the
// unwrap, on the nearer of two octaves so that stretch cannot slide it.
fn skin_pores(uv:vec2f,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f)->vec4f{
    let span=max(1e-20,dot(ds,ds)+dot(dt,dt));
    let level=log2(max(1e-3,sqrt((dot(dx,dx)+dot(dy,dy))/span)/.021));
    let low=floor(level);
    let rate=exp2(low);
    let lod=log2(max(1e-6,256.*rate*sqrt(.5*span)));
    let fine=mix(detail_tex(uv*rate,lod),detail_tex(uv*rate*2.,lod+1.),smoothstep(.35,.65,level-low));
    let lost=sat(lod*.4);
    return vec4f((fine.rg-.5)*.18,mix(.7+.3*smoothstep(.28,.52,fine.a),.92,lost),.004*lost);
}
// Skin as each light meets it. Red travels farthest under the surface, so
// it sees the smoothest normal and the widest terminator.
struct Flesh { red:vec3f, green:vec3f, blue:vec3f, k:vec3f, thin:vec3f, back:vec3f, depth:f32 }
fn flesh_diffuse(s:Flesh,l:vec3f)->vec3f{
    return skin_wrap(vec3f(dot(s.red,l),dot(s.green,l),dot(s.blue,l)),s.k);
}
// Light entering the far side of a thin part.
fn flesh_through(s:Flesh,l:vec3f)->vec3f{return s.thin*sat((.3-dot(s.back,l))/1.3);}
// Two lobes share the highlight: a tight one and a broad haze around it.
fn gloss_pair(n:vec3f,v:vec3f,l:vec3f,f0:vec3f,tight:f32,broad:f32)->vec3f{
    return mix(specular(n,v,l,f0,broad),specular(n,v,l,f0,tight),.85);
}
struct Tress { surface:Reflections, gloss:vec3f, body:vec3f, coat:vec3f }
// A lamp's highlight. Rectangles and tubes integrate the lobe over their
// shape; spheres move it to their point nearest the reflected ray and
// widen it by their size (area.wgsl). Takes scalar `ms_k` hoisted outside the
// lamp loop (1 VGPR instead of 3, avoiding register pressure across shadow calls).
fn lamp_gloss_mk(lamp:u32,sample:Incident,p:vec3f,n:vec3f,v:vec3f,f0:vec3f,rough:f32,plain:bool,ms_k:f32,aniso:bool,has_irid:bool)->vec3f{
   if sample.kind==0u{return sample.radiance*gloss_lobe_mk(n,v,sample.wi,f0,rough,ms_k,aniso,has_irid);}
   if sample.kind<3u{
      let ax=select(vec4f(0.),lobe_axis,aniso);
      return sample.radiance*area_gloss(lights[lamp],p,n,v,f0,rough,ax,plain)*(vec3f(1.)+f0*ms_k);
   }
   // A stretched lobe gathers more of a sphere along its stretch.
   var stretch=0.;
   if aniso&&lobe_axis.w>0.{stretch=mix(max(.034,rough*rough),1.,lobe_axis.w*lobe_axis.w);}
   let g=area_glint(lights[lamp],p,reflect(-v,n),rough,stretch);
   return sample.radiance*gloss_lobe_mk(n,v,g.l,f0,rough,ms_k,aniso,has_irid)*g.scale;
}
fn lamp_gloss(lamp:u32,sample:Incident,p:vec3f,n:vec3f,v:vec3f,f0:vec3f,rough:f32,plain:bool)->vec3f{
   let a=max(.034,rough*rough);
   let eff_r=select(rough,sqrt(sqrt(mix(a,1.,lobe_axis.w*lobe_axis.w)*a)),lobe_axis.w>0.&&sample.kind!=1u&&sample.kind!=2u);
   return lamp_gloss_mk(lamp,sample,p,n,v,f0,rough,plain,ggx_ms_k(sat(dot(n,v)),eff_r),true,true);
}
// Lean lamp loop for standard opaque surfaces (`surface` / `model_surface`):
// zero Flesh (19 floats), zero hair/fibre, zero clearcoat, zero anisotropy,
// and zero iridescence on scenery, keeping register count and Metal occupancy optimal.
fn lamp_light_plain(p:vec3f,n:vec3f,gn:vec3f,v:vec3f,f0:vec3f,rough:f32,floor_irrad:f32,has_irid:bool,allow_mega:bool)->Reflections{
   var lit:Reflections;
   if !oe_has(oe_lamps)||f.counts.z==0u{return lit;}
   let list=lamp_list(p);
   if list.count==0u{return lit;}
   let mega_flag=select(0u,LAMP_ALLOW_MEGA,allow_mega);
   let ms_k=ggx_ms_k(sat(dot(n,v)),rough);
   let crowded=f.settings.z==0u&&!oe_compact()&&f.aux.x>=0.&&list.count>2u&&!(allow_mega&&((f.shading.x&SHADE_MEGA_LIGHTS)!=0u)&&(!on_glass));
   var walk=lamp_walk(list.count,crowded);
   var run_floor=floor_irrad;
   let rough_scale=select(0.,sat(rough*2.),f.settings.z==0u);
   loop{
      run_floor=max(floor_irrad,(luma(lit.diffuse)-walk.left)*rough_scale);
      if !lamp_next(&walk,list,p,gn,run_floor,rough_scale){break;}
      let lamp=walk.lamp;
      let sample=lamp_sample_at(lamp,p,n,gn,walk.mode|mega_flag,run_floor);
      lamp_told(&walk,sample,gn);
      if all(sample.radiance<=vec3f(0.)){continue;}
      if sample.cosine>0.{
         lit.diffuse+=sample.radiance*(sample.cosine*walk.share);
         lit.glossy+=lamp_gloss_mk(lamp,sample,p,n,v,f0,rough,true,ms_k,false,has_irid)*walk.share;
      }
   }
   lit.diffuse=max(lit.diffuse,vec3f(0.));lit.glossy=max(lit.glossy,vec3f(0.));
   return lit;
}
struct CoatLamps { surface:Reflections, coat:vec3f }
// Lean single-pass lamp loop for coated opaque models (`coat_surface` & `custom_lamps`):
// evaluates base + clearcoat specular in one lamp/shadow walk with zero Flesh/hair/aniso overhead.
fn lamp_light_coated(p:vec3f,n:vec3f,gn:vec3f,v:vec3f,f0:vec3f,rough:f32,floor_irrad:f32,has_coat:bool,coat_n:vec3f,coat_r:f32,coat_f0:f32,allow_mega:bool)->CoatLamps{
   var lit:CoatLamps;
   if !oe_has(oe_lamps)||f.counts.z==0u{return lit;}
   let list=lamp_list(p);
   if list.count==0u{return lit;}
   let mega_flag=select(0u,LAMP_ALLOW_MEGA,allow_mega);
   let ms_k=ggx_ms_k(sat(dot(n,v)),rough);
   var coat_ms_k=0.;
   if has_coat{coat_ms_k=ggx_ms_k(sat(dot(coat_n,v)),coat_r);}
   let crowded=f.settings.z==0u&&!oe_compact()&&f.aux.x>=0.&&list.count>2u&&!(allow_mega&&((f.shading.x&SHADE_MEGA_LIGHTS)!=0u)&&(!on_glass));
   var walk=lamp_walk(list.count,crowded);
   var run_floor=floor_irrad;
   let eff_floor_r=select(rough,min(rough,coat_r),has_coat);
   let rough_scale=select(0.,sat(eff_floor_r*2.),f.settings.z==0u);
   loop{
      run_floor=max(floor_irrad,(luma(lit.surface.diffuse)-walk.left)*rough_scale);
      if !lamp_next(&walk,list,p,gn,run_floor,rough_scale){break;}
      let lamp=walk.lamp;
      let sample=lamp_sample_at(lamp,p,n,gn,walk.mode|mega_flag,run_floor);
      lamp_told(&walk,sample,gn);
      if all(sample.radiance<=vec3f(0.)){continue;}
      if sample.cosine>0.{
         lit.surface.diffuse+=sample.radiance*(sample.cosine*walk.share);
         lit.surface.glossy+=lamp_gloss_mk(lamp,sample,p,n,v,f0,rough,true,ms_k,false,true)*walk.share;
      }
      if has_coat&&dot(sample.wi,coat_n)>0.{
         lit.coat+=lamp_gloss_mk(lamp,sample,p,coat_n,v,vec3f(coat_f0),coat_r,true,coat_ms_k,false,false)*walk.share;
      }
   }
   lit.surface.diffuse=max(lit.surface.diffuse,vec3f(0.));lit.surface.glossy=max(lit.surface.glossy,vec3f(0.));lit.coat=max(lit.coat,vec3f(0.));
   return lit;
}
// Light from the lamps around a point, for every family (and optional top
// clearcoat) in one walk. The shadow lookup is the larger part of a surface
// shader, and each place that asks for it is compiled in again, which slows
// surfaces that never go there. `family` 3 is skin, shaded through `s`,
// `tight` and `broad`. 4 is hair along `axis`, which also fills `gloss` and
// `body`. Anything else is a plain surface.
fn lamp_light(p:vec3f,n:vec3f,gn:vec3f,v:vec3f,f0:vec3f,rough:f32,family:u32,s:Flesh,tight:f32,broad:f32,axis:vec3f,pigment:vec3f,layer:Coating,thin:f32,floor_irrad:f32,has_coat:bool,coat_n:vec3f,coat_r:f32,coat_f0:f32,allow_mega:bool)->Tress{
   var lit:Tress;
   if !oe_has(oe_lamps)||f.counts.z==0u{return lit;}
   let list=lamp_list(p);
   if list.count==0u{return lit;}
   let mega_flag=select(0u,LAMP_ALLOW_MEGA,allow_mega);
   let flesh=family==3u;
   let hair=family==4u;
   // Hoist only the scalar multiscatter coefficient (1 VGPR) outside the lamp
   // loop so `lobe_albedo` is evaluated once without spilling registers.
   var ms_k:f32;
   {
      let nv0=sat(dot(n,v));
      let a0=max(.034,rough*rough);
      let eff_r=select(rough,sqrt(sqrt(mix(a0,1.,lobe_axis.w*lobe_axis.w)*a0)),lobe_axis.w>0.);
      ms_k=ggx_ms_k(nv0,eff_r);
   }
   var ms_k_tight=ms_k;
   var ms_k_broad=ms_k;
   if flesh{
      let nv0=sat(dot(n,v));
      ms_k_tight=ggx_ms_k(nv0,tight);
      ms_k_broad=ggx_ms_k(nv0,broad);
   }
   var coat_ms_k=0.;
   if has_coat{
      coat_ms_k=ggx_ms_k(sat(dot(coat_n,v)),coat_r);
   }
   // Compact and mobile compare once for each lamp, as for other surfaces.
   if hair&&!oe_compact(){hair_stop=hair_takes(pigment);}
   let mode=select(select(0u,1u,hair),2u,flesh);
   // Diagnostic views (lampIrradiance), offline film, Compact, skin and hair
   // look for the shadow of each lamp as they come to it.
   let crowded=f.settings.z==0u&&!oe_compact()&&f.aux.x>=0.&&!flesh&&!hair&&list.count>2u&&!(allow_mega&&((f.shading.x&SHADE_MEGA_LIGHTS)!=0u)&&(!on_glass));
   // Only thin skin pays for a second look at each lamp, from its far side.
   let looks=select(1u,2u,flesh&&s.thin.x>.004);
   var walk=lamp_walk(list.count*looks,crowded);
   var run_floor=floor_irrad;
   let eff_floor_r=select(rough,min(rough,coat_r),has_coat);
   let rough_scale=select(0.,sat(eff_floor_r*2.),f.settings.z==0u);
   loop{
      if walk.at<=list.count{run_floor=max(floor_irrad,(luma(lit.surface.diffuse)-walk.left)*rough_scale);}
      if !lamp_next(&walk,list,p,gn,run_floor,rough_scale){break;}
      let lamp=walk.lamp;
      let behind=walk.at>list.count;
      let origin=select(p,p-s.back*s.depth,behind);
      if behind{
         // flesh_through is zero whenever dot(s.back, wi) >= 0.3.
         let td=lights[lamp].pos_radius.xyz-origin;
         let tdn=dot(td,s.back);
         if tdn>0.&&tdn*tdn>=.09*dot(td,td){continue;}
      }
      if hair{hair_tint=vec3f(1.);}
      var sample=lamp_sample_at(lamp,origin,n,select(gn,-gn,behind),mode|walk.mode|mega_flag,run_floor);
      lamp_told(&walk,sample,gn);
      if all(sample.radiance<=vec3f(0.)){continue;}
      if hair{sample.radiance*=hair_tint;}
      if behind{
         lit.surface.diffuse+=sample.radiance*flesh_through(s,sample.wi);
         continue;
      }
      if flesh{
         lit.surface.diffuse+=sample.radiance*flesh_diffuse(s,sample.wi);
         if dot(sample.wi,n)>0.{lit.surface.glossy+=mix(lamp_gloss_mk(lamp,sample,p,n,v,f0,broad,false,ms_k_broad,false,true),lamp_gloss_mk(lamp,sample,p,n,v,f0,tight,false,ms_k_tight,false,true),.85);}
         if has_coat&&dot(sample.wi,coat_n)>0.{
            lit.coat+=lamp_gloss_mk(lamp,sample,p,coat_n,v,vec3f(coat_f0),coat_r,true,coat_ms_k,false,false);
         }
         continue;
      }
      let facing=select(sample.cosine,dot(sample.wi,n),hair);
      if facing>0.{
         lit.surface.diffuse+=sample.radiance*(facing*walk.share);
         lit.surface.glossy+=lamp_gloss_mk(lamp,sample,p,n,v,f0,rough,!hair,ms_k,true,true)*walk.share;
      }
      if has_coat&&dot(sample.wi,coat_n)>0.{
         lit.coat+=lamp_gloss_mk(lamp,sample,p,coat_n,v,vec3f(coat_f0),coat_r,true,coat_ms_k,false,false)*walk.share;
      }
      if hair{
         let strand=fibre(axis,v,sample.wi,pigment,layer.reflectance,layer.rough,thin);
         lit.gloss+=sample.radiance*(strand.front*fibre_side(facing)+strand.through);
         lit.body+=sample.radiance*strand.body*sat((facing+.35)/1.35);
      }
   }
   lit.surface.diffuse=max(lit.surface.diffuse,vec3f(0.));lit.surface.glossy=max(lit.surface.glossy,vec3f(0.));lit.coat=max(lit.coat,vec3f(0.));
   hair_stop=vec3f(0.);
   return lit;
}
fn encode_id(i:u32)->vec3f{
    return vec3f(f32(i&255u),f32((i>>8u)&255u),f32((i>>16u)&255u))/255.;
}

// Evaluate opacity exactly once before expensive lighting.
// Using the same vertex entry points keeps depth invariant on both passes.
fn coverage_test(v:Varying){
   let kind=v.props.z;
   let ux=dpdx(v.uv);let uy=dpdy(v.uv);
   let span=max(length(ux),length(uy));
   if kind>=64u{
       let coverage=model_alpha(kind,v.uv,ux,uy)*oe_mask_alpha(v.vertex_mask);
       if v.dye.w<0.{
           // A strand: its cover is the share of the pixel it fills.
           if coverage<=strand_dither(v.pos.xy,v.data.w)*.9999{discard;}
       } else if coverage<v.dye.w||v.albedo.a*select(1.,coverage,v.data.y>.5)<.005{discard;}
       // One grain for all of its layers, so that nothing shows its inside.
       if (v.custom_mat.z&SOLID_FADE)!=0u&&v.data.w<=strand_dither(v.pos.xy,0.)*.9999{discard;}
       /*OE_CUSTOM_MATERIAL_MASK*/
   }
   if kind>=29u&&kind<64u{
       let slot=fixed_layer(kind);
       let config=surfaces.layer[slot];
       if (u32(config.z)&1u)!=0u{
           let lod=max(config.y,log2(max(.001,span*config.w))-.36);
           let alpha=surface_color(slot,v.uv,lod).a;
           let coverage=card_alpha(alpha,v.uv,vec2f(oe_mask_alpha(v.vertex_mask),v.albedo.a));
           if coverage<threshold(slot,span){discard;}
       }
   }
}
// Whether a view of the numbers that asks for some objects alone shows this one.
// It stays out of the shading: with this test in one function with a whole lit
// surface, the compiler of an Apple card stops at a scene that lacks most lights.
fn id_wanted(v:Varying)->bool{
   if f.settings.z!=4u||f.mask.x==0u{return true;}
   let tag=u32(v.data.x);
   return tag>=f.mask.x&&tag<=f.mask.y&&(f.mask.z!=1u||v.props.z==9u||v.props.z==25u);
}
// What a built-in surface lets through of the light of a lamp, and how far along
// the axis of the lamp's view it lies, as pane_reach says. See lamp_panes.blood:
// the frame of this pass has the lamp in `f.eye`, its view in `f.sun_near` and one
// over its range in `f.sun.w`, or the sun far away and zero.
@fragment fn pane_tint(v:Varying)->@location(0) vec4f{
    let ds=dpdx(v.uv);let dt=dpdy(v.uv);
    let bent=pane_round(v.p,v.n);
    let coverage=model_alpha(v.props.z,v.uv,ds,dt)*oe_mask_alpha(v.vertex_mask);
    var tone=v.albedo.rgb;
    let slot=v.props.z-64u;
    if v.props.z>=64u&&v.props.z<MODEL_LAYER_END&&loaded(slot)&&!glass_pane(v.data.y){
        let config=surfaces.layer[slot];
        tone*=rgb(surface_color(slot,v.uv,max(config.y,log2(max(.001,max(length(ds),length(dt))*config.w))-.36)).rgb);
    }
    let opacity=sat(v.albedo.a*select(1.,coverage,v.data.y>.5));
    let layer=coating(v.props.w);
    var passed=vec3f(1.-opacity);
    if layer.family==2u{passed=pane_passes(v.p,v.n,bent,tone,opacity,layer.weight,layer.reflectance,(v.custom_mat.z&CLOSED_PIECE)!=0u);}
    if coverage<v.dye.w{discard;}
    return vec4f(passed,pane_reach(v.p));
}
// A discarded fragment that has exactly the same depth as another object must
// never inherit its ID. Resolve the diagnostic ID inside the visibility pass.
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
// `coverage` for the lane of `visual_holes`, where no target asks for an ID
@fragment fn hole_coverage(at:HoleLane){
   var v:Varying;
   lane_fields(&v,at.piece);
   v.pos=at.pos;v.uv=at.uv;v.albedo=vec4f(0.,0.,0.,at.alpha);v.vertex_mask=at.vertex_mask;
   coverage_test(v);
}
// Non-discarding coverage prepass entry points for opaque model pieces
// without alpha cutoff, hair strands, or low-alpha vertex colours, keeping
// hardware Early-Z and tile-based HSR active.
@fragment fn solid_coverage(v:Varying)->Pixel{
   var o:Pixel;
   /*OE_COVERAGE_ID*/
   return o;
}
@fragment fn solid_depth(){}
fn mix_ground(a:SurfaceSample,b:SurfaceSample,t:f32)->SurfaceSample{
   return SurfaceSample(mix(a.base,b.base,t),1.,mix(a.detail,b.detail,t),mix(a.roughness,b.roughness,t),mix(a.metal,b.metal,t));
}
@group(0) @binding(32) var local_radiance:texture_cube_array<f32>;
fn local_tap(index:u32,ray:vec3f)->vec4f{
    return textureSampleLevel(local_radiance,sky_sampler,ray,i32(index),0.);
}
// Rough lobes cross cube faces in direction space. Misses contribute zero
// radiance and zero coverage, preserving the distant lighting term.
fn local_lobe(index:u32,ray:vec3f,r:f32)->vec4f{
    /*OE_BAKED_MIRROR*/
    if r<.18{return local_tap(index,ray);}
    let axis=select(vec3f(0.,1.,0.),vec3f(0.,0.,1.),abs(ray.y)>.95);
    let u=normalize(cross(axis,ray))*(r*r*.61);
    let v=cross(ray,u);
    return (local_tap(index,ray+u)+local_tap(index,ray-u)+local_tap(index,ray+v)+local_tap(index,ray-v))*.25;
}
fn local_environment(p:vec3f,reflected:vec3f,r:f32)->vec4f{
    if !oe_has(oe_reflection_boxes)||f.reflection_counts.x==0u||r>=.68||f.settings.w==3u{return vec4f(0.);}
    var result=vec4f(0.);
    var total=0.;
    for(var j=0u;j<f.reflection_counts.x;j++){
        let b=f.reflections[j];
        let border=b.extent_gain.xyz-abs(p-b.center_fade.xyz);
        let wall=min(border.x,min(border.y,border.z));
        if wall<=0.||b.extent_gain.w<=0.{continue;}
        let w=smoothstep(0.,b.center_fade.w,wall)*b.extent_gain.w;
        let dist=reflection_exit(b,p,reflected);
        let ray=normalize(p+dist*reflected-b.capture.xyz);
        result+=local_lobe(j,ray,r)*w;
        total+=w;
    }
    return result*((1.-smoothstep(.32,.68,r))/max(1.,total));
}
// Set in custom_mat.z of a piece no decal may paint. Match visual.rs.
const NO_DECALS=16777216u;
// Set in custom_mat.z of a solid piece that thins out in a grain. data.w is the
// share of its pixels that stay. Match instance_rows.
const SOLID_FADE=536870912u;
const STRAIGHT_GLASS=268435456u;
// The heights of the piece move its surface: a bit of its row, and of props.x.
const ROW_REAL_RELIEF=1073741824u;
const REAL_RELIEF=1048576u;
// The air does not tint this material (`noFog`).
const NO_FOG=128u;
// Set in custom_mat.z of glass that draws its far or its near faces only.
const FAR_FACES=33554432u;
const NEAR_FACES=67108864u;
// Projected decals. Rows and their grid follow the light clusters in the
// same buffer. See decals.rs for the layout.
// One bit per candidate in scene order. The same twenty exclusion masks
// contain indices for the bind and world spaces. Their domains are
// disjoint because a free projector can never carry a recipient.
fn decal_selection(at:u32,c:vec2u,tag:u32,p:vec3f,local_p:vec3f)->u32{
    let child=c&vec2u(7u);
    let ground=decal_world_bins(p)+vec3u(16u,24u,28u);
    let skin=decal_bind_bins(local_p)+vec3u(16u,22u,30u);
    let reach=clusters[at+child.x]&clusters[at+8u+child.y];
    let match_tag=clusters[at+36u+((tag+(tag>>5u))&31u)];
    let miss_ground=clusters[at+ground.x]|clusters[at+ground.y]|clusters[at+ground.z];
    let miss_skin=clusters[at+skin.x]|clusters[at+skin.y]|clusters[at+skin.z];
    return (reach&~miss_ground)|(match_tag&~miss_skin);
}
fn decal_word(i:u32)->f32{return bitcast<f32>(clusters[i]);}
fn decal_row(i:u32)->vec4f{return vec4f(decal_word(i),decal_word(i+1u),decal_word(i+2u),decal_word(i+3u));}
// Bit 26 only has meaning in a packed shape. The old float 1 (disc)
// also sets that bit. Positive faces look toward the projector's +Y.
fn decal_facing(raw_shape:u32,sn:vec3f,along:vec3f)->f32{
    let cosine=dot(sn,normalize(along));
    return select(abs(cosine),cosine,(raw_shape&0x84000000u)==0x84000000u);
}
// Words per row and rows kept. Match ROW_WORDS and MAX in decals.rs.
const DECAL_ROW_WORDS=24u;
const DECAL_ROWS=4096u;
// Columns along a side of the grid, and the low bits of a header that hold
// the length of its list. Match SIDE and COUNT_BITS in decals.rs.
const DECAL_SIDE=64u;
const DECAL_COUNT_BITS=12u;
// `metal` adds to the surface's metalness after `cover` takes its share,
// so flat decals leave it as they always did. `glow` is light they emit.
struct Paint{base:vec3f,rough:f32,cover:f32,normal:vec3f,metal:f32,glow:vec3f}
// `n` is the surface's own normal and `mapped` the normal its maps give.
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
    var world_only=false;
    var groups_start=0u;
    if (cell&0x80000000u)!=0u{
        let paint_start=f.decal.y+((cell&0x1fffffffu)>>DECAL_COUNT_BITS);
        let owners=clusters[paint_start];
        if (cell&0x40000000u)!=0u{
            let rel=frag_tag-owners;
            cell=clusters[paint_start+select(1u,2u+(rel&7u),rel<8u)];
        }else{
            let possible=frag_tag!=0u&&(owners&(1u<<((frag_tag+(frag_tag>>5u))&31u)))!=0u;
            if possible&&(cell&0x20000000u)!=0u{groups_start=f.decal.y+clusters[paint_start+3u];}
            cell=clusters[paint_start+select(1u,2u,possible)];
        }
        world_only=cell==clusters[paint_start+1u];
    }
    let first=f.decal.y+(cell>>DECAL_COUNT_BITS);
    let excluded=decal_bin_bits(p,local_p,world_only);
    // Scene order: a later decal paints over an earlier one.
    var candidates=0u;
    for(var k=0u;k<extractBits(cell,0u,DECAL_COUNT_BITS);k++){
        if groups_start!=0u{
            if (k&31u)==0u{candidates=decal_selection(groups_start+68u*(k>>5u),c,frag_tag,p,local_p);}
            if candidates==0u{k|=31u;continue;}
            k=(k&~31u)+firstTrailingBit(candidates);
            candidates&=candidates-1u;
        }
        let owner_word=clusters[first+k];
        if (owner_word&excluded)!=0u{continue;}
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
        // Fade toward the ends of the projection and on a surface that
        // runs along it, where the footprint would smear.
        var a=tint.a*(1.-smoothstep(1.-max(form.y,.001),1.,rim))*(1.-smoothstep(.8,1.,abs(q.y)))
            *smoothstep(.15,.45,facing);
        var color=tint.rgb;
        var paint_rough=form.z;
        var paint_metal=more.w;
        var light=color;
        let is_fluid=tagged&&(raw_shape&0x08000000u)!=0u;
        var wet_normal=mapped;
        if form.w>0.{
            // An imported surface across the box: its top edge toward -Z and
            // its left toward -X. Its footprint comes from how the box's own
            // coordinates change across the pixel, which runs on past the
            // decal's edge, so mips do not jump there.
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
                // Up the image runs toward the box's -Z, against `ahead`.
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
/*OE_STAIN_DECL*/
// Material features in shading.x. Match quality.rs.
const SHADE_OCCLUSION_MAPS=65536u;
const SHADE_PARALLAX=131072u;
const SHADE_ANISOTROPY=262144u;
const SHADE_EYES=1048576u;
const SHADE_LAYER_BLEND=2097152u;
const SHADE_SKIN_MAPS=4194304u;
const SHADE_VERTEX_TANGENTS=8388608u;
const SHADE_WRINKLES=16777216u;
// Bit 1 of f.shading.y marks the dedicated first-person viewmodel pass (lighting::VIEWMODEL_PASS).
const SHADE_VIEWMODEL=2u;
// Parallax search steps, fewest and most, then steps towards the sun, and
// the least relief on screen worth a search. Match quality.rs.
const PARALLAX_STEPS=vec3f(8.,32.,8.);
const PARALLAX_PIXELS=.5;
// A slot's 2-word relief/layer/wrinkle link after the decal rows:
// word 0 = (relief+1) | ((second_or_compressed+1) << 16);
// word 1 = non-skin: height_steps | (edge_height<<8) | (edge_sharpness<<12),
//          skin: (stretched+1) | 0x80000000. See decals.rs and art::material::relief::link.
const HEIGHT_STEP_M=.00025;
fn relief_link(slot:u32)->vec2u{
    let base=f.decal.z+DECAL_ROWS*DECAL_ROW_WORDS+2u*slot;
    return vec2u(clusters[base],clusters[base+1u]);
}
// What a detailed surface changes before it is shaded.
struct Detail{
    uv:vec2f,       // where the surface's maps are read
    occlusion:f32,  // of indirect light, from the relief map
    shadow:f32,     // of sunlight, by the relief itself
    axis:vec4f,     // anisotropy: world direction and strength
    iris:f32,       // eye: share of the iris under the cornea
    cornea:f32,     // eye: weight of the cornea's coat
    limbus:f32,     // eye: darkening at the rim of the iris
    forward:vec3f,  // eye: the iris plane's normal
    blend:f32,      // share of the second layer over the first
    layer:u32,      // the second layer's slot
}
// Height is 1 at the top of the relief. Steep POM linear march followed by
// 4-step binary bisection refines steep cliffs without stair-step banding.
fn parallax_search(slot:u32,uv:vec2f,shift:vec2f,lod:f32,steps:f32)->vec3f{
    let step=1./steps;
    var depth=0.;
    var gap=1.-surface_color(slot,uv,lod).a;
    var last_depth=0.;
    var last_gap=gap;
    for(var i=0.;i<steps&&gap>depth;i+=1.){
        last_depth=depth;
        last_gap=gap-depth;
        depth+=step;
        gap=1.-surface_color(slot,uv+shift*depth,lod).a;
    }
    var lo=last_depth;
    var hi=min(depth,1.);
    if gap<=depth&&hi>lo{
        for(var b=0;b<4;b++){
            let mid=.5*(lo+hi);
            let h=1.-surface_color(slot,uv+shift*mid,lod).a;
            if h>mid{lo=mid;}else{hi=mid;}
        }
        let t=.5*(lo+hi);
        return vec3f(uv+shift*t,t);
    }
    let after=gap-depth;
    let t=mix(last_depth,depth,sat(last_gap/max(1e-5,last_gap-after)));
    return vec3f(uv+shift*t,t);
}
// Self-shadowed steep POM: horizon occlusion along the dominant light tangent
// vector with proximity-weighted soft penumbra and grazing terminator fade.
fn parallax_shadow(slot:u32,uv:vec2f,rise:vec2f,depth:f32,lod:f32,toward:f32)->f32{
    var over=0.;
    let n_steps=PARALLAX_STEPS.z;
    for(var k=1.;k<=n_steps;k+=1.){
        let s=depth*k/n_steps;
        let ray=1.-depth+s;
        let sample_h=surface_color(slot,uv+rise*s,lod).a;
        let diff=max(0.,sample_h-ray);
        let horizon=diff/max(s,.12);
        let penumbra=1.-k/(n_steps+1.);
        over=max(over,max(diff*4.,horizon*.55)*penumbra);
    }
    let grazing=smoothstep(.02,.18,toward);
    return 1.-sat(over)*grazing;
}
// Procedural and height-aware blend mask matching `world::shading::BlendMask::evaluate`.
fn eval_blend_mask(slab_z:u32,mask_map:f32,h:f32,ny:f32,vertex_r:f32,world_p:vec3f,blend_byte:u32,blend_weight_mode:bool)->f32{
    let mode=slab_z&7u;
    let contrast=f32((slab_z>>3u)&127u)*(1./127.);
    let slope_bias=f32((slab_z>>10u)&127u)*(2./127.)-1.;
    let slope_sharp=f32((slab_z>>17u)&127u)*(1./127.);
    let height_bias=f32((slab_z>>24u)&127u)*(2./127.)-1.;
    let edge=max(.04,1.-.96*contrast);
    let slope_edge=max(.02,1.-.96*slope_sharp);
    let has_ov=blend_byte!=0u;
    let ov_weight=select(1.,f32(blend_byte-1u)/254.,has_ov&&blend_weight_mode);
    let ov_offset=select(0.,(f32(blend_byte)-128.)/127.,has_ov&&!blend_weight_mode);
    if mode==0u{
        if has_ov&&blend_weight_mode{return ov_weight;}
        let m=sat(mask_map+ov_offset);
        return sat((m+height_bias*.5-.5)/edge+.5);
    }
    if mode==1u{
        let drive=select(sat(mask_map+ov_offset),ov_weight,has_ov&&blend_weight_mode);
        let raw=drive+height_bias*.5+(drive-h)*(.5+.5*contrast);
        return sat((raw-.5)/edge+.5);
    }
    if mode==2u{
        let sf=sat((ny-slope_bias)/slope_edge+.5);
        let raw=select(sat(sf+ov_offset),sf*ov_weight,has_ov&&blend_weight_mode);
        return sat((raw-.5)/edge+.5);
    }
    if mode==3u{
        let sf=sat((ny-slope_bias)/slope_edge+.5);
        let cov=select(sat(.5+height_bias*.5+ov_offset),ov_weight,has_ov&&blend_weight_mode);
        let raw=cov+(cov-h)*(.5+.5*contrast);
        return sat((raw-.5)/edge+.5)*sf;
    }
    if mode==4u{
        let drive=select(sat(vertex_r+ov_offset),sat(vertex_r)*ov_weight,has_ov&&blend_weight_mode);
        let raw=drive+height_bias*.5+(drive-h)*(.5*contrast);
        return sat((raw-.5)/edge+.5);
    }
    let np=world_p*.75;
    let no=f.origin.xyz*.75;
    let n0=anchored_noise(np.xz+vec2f(np.y*.37,-np.y*.29),no.xz+vec2f(no.y*.37,-no.y*.29));
    let n1=anchored_noise(np.xz*2.13+vec2f(17.3+np.y*.81,9.7-np.y*.63),no.xz*2.13+vec2f(no.y*.81,-no.y*.63));
    let mn=sat(n0*.65+n1*.35);
    let drive=select(sat(mn+ov_offset),sat(mn+(ov_weight-.5)*2.),has_ov&&blend_weight_mode);
    let raw=drive+height_bias*.5+(drive-h)*(.35*contrast);
    return sat((raw-.5)/edge+.5);
}
// `gn` is the surface's own normal, `bend_x` and `bend_y` how it turns
// across the pixel, and `px` the reciprocal clip W.
fn surface_detail(slot:u32,layer:Coating,uv0:vec2f,gn:vec3f,V:vec3f,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f,bend_x:vec3f,bend_y:vec3f,px:f32,blend_byte:u32,blend_weight_mode:bool,world_p:vec3f,vertex_r:f32,slab_z:u32,real:bool)->Detail{
    var out=Detail(uv0,1.,1.,vec4f(0.),0.,0.,0.,gn,0.,0u);
    let features=f.shading.x;
    // How u and v change along the surface, in units per metre.
    let det=dot(gn,cross(dx,dy));
    if abs(det)<1e-24{return out;}
    let a=cross(dy,gn);let b=cross(gn,dx);
    let gu=(a*ds.x+b*dt.x)/det;
    let gv=(a*ds.y+b*dt.y)/det;
    let span=max(length(ds),length(dt));
    if layer.family==7u&&(features&SHADE_EYES)!=0u{
        // The view refracts at the cornea and travels down to an iris that
        // lies deepest at its centre: depth h(r)=D(1-(r/R)^2) under a cornea
        // of radius R in texture units. Two refinements find where it lands.
        let radius=layer.weight*.5;
        let c=uv0-.5;
        let r0=length(c);
        // The eye looks along the normal at the iris centre, found from how
        // the normal turns with the texture.
        let m=ds.x*dt.y-ds.y*dt.x;
        if abs(m)>1e-14{
            let along_u=(bend_x*dt.y-bend_y*ds.y)/m;
            let along_v=(bend_y*ds.x-bend_x*dt.x)/m;
            out.forward=normalize(gn-along_u*c.x-along_v*c.y+vec3f(1e-12,0.,0.));
        }
        // The iris is mapped across the plane facing `forward`, so lift the
        // gradients off the cornea's tilted tangent plane onto that one.
        let lift=1./max(dot(gn,out.forward),.2);
        let pu=gu-gn*(dot(gu,out.forward)*lift);
        let pv=gv-gn*(dot(gv,out.forward)*lift);
        let metres=2./max(1e-6,length(pu)+length(pv));
        let deepest=layer.rough*radius*metres;
        let k=sqrt(layer.reflectance);
        let ray=refract(-V,gn,(1.-k)/(1.+k));
        let down=max(dot(ray,-out.forward),.1);
        var e=uv0;
        for(var i=0;i<2;i++){
            let r=length(e-.5)/max(radius,1e-4);
            let lateral=ray*(deepest*max(0.,1.-r*r)/down);
            e=uv0+vec2f(dot(pu,lateral),dot(pv,lateral));
        }
        out.iris=1.-smoothstep(radius*.94,radius*1.02,r0);
        out.uv=mix(uv0,e,out.iris);
        out.cornea=1.-smoothstep(radius*1.04,radius*1.22,r0);
        out.limbus=smoothstep(radius*.72,radius,r0)*(1.-smoothstep(radius,radius*1.16,r0));
    }
    let link=relief_link(slot);
    let relief_1=link.x&0xffffu;
    if relief_1==0u{return out;}
    let relief=relief_1-1u;
    let config=surfaces.layer[relief];
    if config.x<=0.{return out;}
    let lod=max(config.y,log2(max(.001,span*config.w))-.36);
    let is_skin=(link.y&0x80000000u)!=0u;
    let height=select(f32(link.y&255u)*HEIGHT_STEP_M,0.,is_skin);
    let nv=dot(V,gn);
    if height>0.&&nv>0.&&!real&&(features&SHADE_PARALLAX)!=0u&&layer.family!=7u{
        // Grazing-angle horizon fade prevents stretching/swimming near silhouettes.
        let horizon_fade=smoothstep(.06,.32,nv);
        let eff_height=height*horizon_fade;
        let tilt=max(nv,.22);
        let reach=sqrt(max(0.,1.-nv*nv))/tilt*eff_height*f.lens.x*px;
        var hit_depth=-1.;
        if reach>=PARALLAX_PIXELS&&eff_height>0.{
            let reach_fade=smoothstep(PARALLAX_PIXELS,PARALLAX_PIXELS*2.5,reach);
            let shift=-vec2f(dot(gu,V),dot(gv,V))*(eff_height*reach_fade)/tilt;
            if !oe_has(oe_standard)||f.settings.x==1u{
                // Compact: one step, limited to the relief's own height.
                out.uv=uv0+shift*tilt*(1.-surface_color(relief,uv0,lod).a);
            }else{
                let steps=clamp(min(mix(PARALLAX_STEPS.x,PARALLAX_STEPS.y,1.-nv),reach),PARALLAX_STEPS.x,PARALLAX_STEPS.y);
                let hit=parallax_search(relief,uv0,shift,lod,round(steps));
                out.uv=hit.xy;
                hit_depth=hit.z;
            }
        }
        // Self-shadowed steep POM along the dominant light tangent vector:
        // evaluates both for view-shifted POM hits and straight-on closeups
        // where view shift is tiny yet an oblique sun still casts relief shadows.
        if oe_has(oe_standard)&&f.settings.x!=1u&&eff_height>0.{
            let toward=dot(f.sun.xyz,gn);
            if toward>0.{
                let sun_tilt=max(toward,.16);
                let sun_reach=sqrt(max(0.,1.-toward*toward))/sun_tilt*eff_height*f.lens.x*px;
                if sun_reach>=PARALLAX_PIXELS{
                    let depth=select(1.-surface_color(relief,out.uv,lod).a,hit_depth,hit_depth>=0.);
                    if depth>0.{
                        let s_fade=smoothstep(PARALLAX_PIXELS,PARALLAX_PIXELS*2.5,sun_reach);
                        let rise=vec2f(dot(gu,f.sun.xyz),dot(gv,f.sun.xyz))*(eff_height*s_fade)/sun_tilt;
                        out.shadow=parallax_shadow(relief,out.uv,rise,depth,lod,toward);
                    }
                }
            }
        }
    }
    let held=baked(relief,out.uv,span);
    if (features&SHADE_OCCLUSION_MAPS)!=0u{out.occlusion=held.base.r;}
    if (features&SHADE_ANISOTROPY)!=0u&&held.roughness>.004&&layer.family<=1u{
        // The direction is in the texture's frame, as a normal map's is: X
        // along +U and Y up the image.
        var t=normalize(gu+vec3f(1e-20,0.,0.))*held.detail.x-normalize(gv+vec3f(1e-20,0.,0.))*held.detail.y;
        if vertex_frame.w!=0.{t=frame_axes(gn)*held.detail.xy;}
        out.axis=vec4f(normalize(t-gn*dot(t,gn)+vec3f(1e-12,0.,0.)),held.roughness);
    }
    let second=select(link.x>>16u,0u,is_skin);
    if second>0u&&(features&SHADE_LAYER_BLEND)!=0u&&surfaces.layer[second-1u].x>0.{
        if (slab_z&SLAB_FLAG)!=0u{
            out.blend=eval_blend_mask(slab_z,held.base.g,held.alpha,gn.y,vertex_r,world_p,blend_byte,blend_weight_mode);
        }else if blend_byte!=0u&&blend_weight_mode{
            out.blend=f32(blend_byte-1u)/254.;
        }else{
            // Legacy mask path: reaches into hollows before ridges as far as `follow` says.
            let follow=f32((link.y>>8u)&15u)/15.;
            let edge=1.-.98*f32((link.y>>12u)&15u)/15.;
            var mask=held.base.g;
            if blend_byte!=0u{
                mask=sat(mask+(f32(blend_byte)-128.)/127.);
            }
            out.blend=sat((mask+follow*(mask-held.alpha)-.5)/edge+.5);
        }
        out.layer=second-1u;
        out.axis.w*=1.-out.blend;
    }
    return out;
}
// Skin's wrinkle maps are its normal map with the face stretched and with it
// compressed, at the 16-bit slots its 2-word link entry names. Four regions
// in its relief map lay them over the face, each as far as its signed weight
// asks: stretched above zero, compressed below. See relief::regions.
fn wrinkled(slot:u32,uv:vec2f,ds:vec2f,dt:vec2f,bump:vec2f,packed:vec2f)->vec2f{
    let weights=unpack4x8snorm(u32(round(packed.x))|(u32(round(packed.y))<<16u));
    let link=relief_link(slot);
    let relief_1=link.x&0xffffu;
    if relief_1==0u||all(weights==vec4f(0.)){return bump;}
    let held=baked(relief_1-1u,uv,max(length(ds),length(dt)));
    let regions=vec4f(held.base.rg,held.alpha,held.roughness);
    let stretch=sat(dot(regions,max(weights,vec4f(0.))));
    let squeeze=sat(dot(regions,max(-weights,vec4f(0.))));
    let is_skin=(link.y&0x80000000u)!=0u;
    let stretched=select(0u,link.y&0xffffu,is_skin);
    let compressed=select(0u,link.x>>16u,is_skin);
    var out=bump;
    if stretch>0.&&stretched>0u&&surfaces.layer[stretched-1u].x>0.{out=mix(out,baked_grad(stretched-1u,uv,ds,dt).detail,stretch);}
    if squeeze>0.&&compressed>0u&&surfaces.layer[compressed-1u].x>0.{out=mix(out,baked_grad(compressed-1u,uv,ds,dt).detail,squeeze);}
    return out;
}
// The mesh format is a pipeline constant. Scenery and cast use packed
// classes 0..63, while visual() supplies a 64-based material index.
// Only visual instances carry coating bits. Both paths use the same light
// field and retain the fabric response of procedural cloth.
// `skin` and `hair` (`strands` further in) say whether the surface may be
// one. Each entry point passes constants, and a compiler drops their lighting
// from the program of one that passes false. That program then shades every other surface as
// fast as it did before skin and hair grew. `deep` likewise holds relief
// maps, anisotropy and eyes: surface_detail() and what it changes. `coated`
// holds the clear layer over car paint and lacquer. It reflects the lamps and
// the surroundings a second time, and a program that could do so ran 3 ms of a
// 17 ms frame longer on an M2 Max, without a coat in sight.
// A material program can set a coat, so its plain surfaces keep the layer.
// `over` stands for a see-through piece over the finished picture: no later
// pass finds its reflection.
const PLAIN_COAT:bool=false/*OE_CUSTOM_MATERIAL_COAT*/;
struct SurfaceState{
   V:vec3f, dist:f32, kind:u32,
   n:vec3f, gn:vec3f, macro_n:vec3f,
   base:vec3f, ao:f32, rough:f32, metal:f32, wetness:f32,
   allow_light:bool, layer:Coating,
   canopy:bool, organic:bool, cloth:bool, body:bool, fibre_strand:bool, flesh:bool,
   unlit:bool,
   veil:f32, detail:Detail,
   custom_emission:vec3f, repaint:vec3f, painted_glow:vec3f,
   cavity:f32, relief:f32, skin_reach:f32,
   custom_alpha:f32, custom_coat:vec2f, custom_sheen:vec2f,
}
fn eval_surface_material(v:Varying,model_slot:bool,skin:bool,deep:bool,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f,bend_x:vec3f,bend_y:vec3f,ldx:vec3f,ldy:vec3f)->SurfaceState{
   let dir=v.p-f.eye.xyz;let dist=length(dir);let V=-dir/max(.001,dist);
   let kind=v.props.z;
   // The engine's own surfaces have kinds under 64 and models have none of
   // them. Said through `model_slot`, which is a constant in each program, a
   // model's program leaves their code out.
   let built=select(kind,0u,model_slot);
   vertex_frame=vec4f(0.);
   if model_slot&&abs(v.tangent.w)>.5&&(f.shading.x&SHADE_VERTEX_TANGENTS)!=0u{
       let gn=normalize(v.n+vec3f(1e-15));
       let along=v.tangent.xyz-gn*dot(gn,v.tangent.xyz);
       if dot(along,along)>1e-12{vertex_frame=vec4f(normalize(along),sign(v.tangent.w));}
   }
   let body=!model_slot&&((v.data.x>0.&&v.data.x<1000.)||v.data.x>=10000.);
   var n=normalize(v.n+vec3f(.000001));
   var base=v.albedo.xyz;
   let mat_flags=select(0u,v.props.x>>8u,model_slot);
   let rough_ov=(mat_flags&256u)!=0u;
   let metal_ov=(mat_flags&512u)!=0u;
   let wet_direct=(mat_flags&1024u)!=0u;
   let blend_weight_mode=(mat_flags&2048u)!=0u;
   let blend_byte=mat_flags&255u;
   var ao=select(v.albedo.a,1.,model_slot);
   let rough_base=1.-f32(v.props.x&255u)/255.;
   let metal_base=f32(v.props.y&255u)/255.;
   var rough=rough_base;var metal=metal_base;
   var wetness=select(f.storm.z*select(1.,v.data.z,model_slot),v.data.z,model_slot&&wet_direct);
   let lod=clamp(log2(max(.0001,dist*31./f.lens.x)),.0,7.);
   let allow_light=built!=17u&&v.data.x!=1001.;
   var layer=coating(select(0u,v.props.w,model_slot&&oe_has(oe_lit)));
   if built==20u{layer=Coating(5u,.69,.74,.04);}
   var canopy=layer.family==6u;
   var organic=built==2u||built==3u||built==22u||built==23u||canopy;
   let flag=built==9u||built==25u;
   let cloth=built==7u||built==8u||flag||built==10u||built==20u;
   let badge=u32(v.dye.w);
   let tiled_ground=built==1u&&oe_has(oe_ground_tiles)&&f.ground_layers[0].x>0u;
   if built==1u {
       let p=v.p.xz;
       let fine=detail_tex(p*.159,lod);
       let pool=select(.0,1.-smoothstep(f.weather.w+.05,f.weather.w+.42,v.p.y),f.lake.w>.5);
       wetness=sat(max(pool,f.storm.z*(.5+fine.g)));
       ao*=.962+.119*(fine.a-.5);
       if !tiled_ground{
           let shape=detail_tex(p*.023,lod-1.);
           let speck=detail_tex(p*.524,lod+1.8);
           let rd=select(v.uv.x*.69,paths(p+shape.rg*.48-.24),f.land.w>.5);
           let path=1.-smoothstep(.12,.937,rd+(shape.b-.5)*.86+(fine.a-.5)*.43);
           let edges=smoothstep(.26,.49,rd)*(1.-smoothstep(.51,.65,rd));
           let clearing=(1.-smoothstep(1.9,4.92,length(p)+.64*(fine.r-.5)))*.67;
           let soil=max(path,clearing*f.land.w);
           let dirt=select(f.trail.rgb*(.67+.86*fine.a),mix(vec3f(.365,.221,.103),vec3f(.669,.492,.255),fine.a),f.land.w>.5);
           let variation=(.76+.413*fine.b+.182*speck.a)*(.782+.388*shape.r);
           base=mix(base*(.81+.311*shape.g),dirt*(1.-.162*edges),soil)*variation;
           base=mix(base,vec3f(.173,.157,.088)*(.5+fine.a),pool*.83);
           n=normalize(n+vec3f(speck.r-.5,.0,speck.g-.5)*.186+vec3f(fine.r-.5,.0,fine.g-.5)*.209);
       }
   }else if built==4u||built==16u||built==5u{
       let stone=triplanar(v.p*.26,n,lod+.94);
       var blend=.776+.434*stone.z+.122*(stone.w-.5);
       if built==4u{
          let wall=vec2f(select(v.p.z,v.p.x,abs(n.z)>abs(n.x)),v.p.y);
          let y=wall.y*2.06+stone.g*.064;
          let x=wall.x*.91+floor(y)*.461+stone.r*.074;
          let brick=vec2f(x,y);
          let edge=min(abs(fract(x)-.5),abs(fract(y)-.5));
          let g=.5-max(abs(fract(x)-.5),abs(fract(y)-.5));
          let face=step(abs(n.y),.65)*(.67+edge*.47);
          blend*=1.+face*(.17*(hash2(floor(brick))-.5)-(1.-smoothstep(.0,.047,g))*.44);
          let moss=smoothstep(.614,.872,stone.b)*sat(n.y+.44);
          base=mix(base,vec3f(.18,.242,.053),moss*.73);
       }
       if built==5u{blend*=.96+.109*sin((v.p.x+v.p.z)*44.+stone.b*7.);}
       n=normalize(n+(stone.rgb-.5)*.122);
       base*=blend;
   }else if built==8u||built==20u{
       base*=v.dye.rgb;
       if built==20u{
          let edge=min(1.-v.uv.y,.5-abs(v.uv.x-.5));
          let blur=clamp(.58*max(length(ds),length(dt)),.001,.026);
          let band=1.-smoothstep(.018-blur,.018+blur,edge);
          let piping=1.-smoothstep(.005-blur,.005+blur,abs(edge-.038));
          let stitching=symbol((v.uv-.5)*1.38,badge);
          let thread=max(max(band,.91*piping),stitching*.84);
          base=mix(base*vec3f(.445,.411,.381),vec3f(.477,.294,.089),thread);
          base*=.72+.28*ao;
       }
   }else if built==9u||built==10u{
       base=heraldry(v.uv,v.dye.xyz,badge,flag);
   }else if built==13u{
       base*=fur(v.data.y);
   }else if built==11u{
       base*=vec3f(1.,.969,.904)*(.55+.51*hash1(v.data.y*63.));
   }else if built==12u{
       base*=.46+1.08*hash1(v.data.y*18.553);
   }
   if tiled_ground{
       let layer=f.ground_layers[0];let scale=f.ground_rates[0];
       let p=v.p.xz;
       let broad=detail_tex((p+vec2f(11.,9.))*.013,0.);
       let medium=detail_tex(p*.074,lod);
       let footprint=max(length(dx.xz),length(dy.xz));
       let warp=(broad.xy-.5)*.171;
       var ground=baked(layer.x-1u,p*scale.x+warp,footprint*scale.x);
       if layer.z>0u{
           let amount=smoothstep(.23,.82,broad.a*.68+medium.b*.36);
           if amount>0.{
               var variant_tile=baked(layer.z-1u,vec2f(p.y,-p.x)*scale.z+warp.yx,footprint*scale.z);
               // Its +U runs along +Z and up its image along +X: in the
               // ground's frame, X along +X and Y along -Z.
               variant_tile.detail=vec2f(variant_tile.detail.y,-variant_tile.detail.x);
               ground=mix_ground(ground,variant_tile,amount);
           }
       }
       if layer.y>0u{
           let path=select(v.uv.x*.79,paths(p+(broad.rg-.5)*.61),f.land.w>.5);
           let weight=1.-smoothstep(.05,1.08,path+(broad.r-.5)*.65+(medium.a-.5)*.47);
           if weight>0.{
               let trail=baked(layer.y-1u,p*scale.y+warp*.56,footprint*scale.y);
               ground=mix_ground(ground,trail,weight);
           }
       }
       if f.ground_layers[1].x>0u&&v.uv.y>0.{
           let rate=f.ground_rates[1].x;
           let coast=baked(f.ground_layers[1].x-1u,p*rate+warp.yx,footprint*rate);
           ground=mix_ground(ground,coast,smoothstep(.0,1.,v.uv.y));
       }
       // A ground tile's +U runs along +X and up its image along -Z.
       var detail=vec3f(ground.detail.x,0.,-ground.detail.y);
       if layer.w>0u&&v.n.y<.92{
           let steep=1.-smoothstep(.54,.92,v.n.y+(medium.r-.5)*.19);
           if steep>0.{
               let projection=select(v.p.xy,v.p.zy,abs(v.n.x)>abs(v.n.z));
               let cliff=baked(layer.w-1u,projection*scale.w,max(length(dx),length(dy))*scale.w);
               // +U along +X or +Z, and +V up the world, so up the image is down.
               let projected=select(vec3f(cliff.detail.x,-cliff.detail.y,0.),vec3f(0.,-cliff.detail.y,cliff.detail.x),abs(v.n.x)>abs(v.n.z));
               detail=mix(detail,projected,steep);
               ground=mix_ground(ground,cliff,steep);
           }
       }
       base=ground.base*(.74+broad.b*.38+medium.b*.14);
       n=normalize(v.n+detail*.89);rough=max(.04,ground.roughness);metal=ground.metal;
       ao*=.91+broad.b*.15;
   }else if built==1u&&loaded(0u)&&loaded(1u){
       let p=v.p.xz;
       let broad_noise=detail_tex((p+vec2f(11.,9.))*.013,0.);
       let path=select(v.uv.x*.79,paths(p+(broad_noise.rg-.5)*.61),f.land.w>.5);
       let ring=1.-smoothstep(1.45,6.1,length(p)+1.1*(broad_noise.g-.5));
       let footprint=max(length(dx.xz),length(dy.xz));
       let warp=(detail_tex(p*.009,0.).xy-.5)*.147;
       let meadow=baked(0u,p*.34+warp,footprint*.34);
       let trail=baked(1u,p*.274+warp,footprint*.274);
       let dry=baked(select(0u,7u,loaded(7u)),vec2f(p.y,-p.x)*.201+warp*.71,footprint*.201);
       let coverage_mix=smoothstep(.19,.815,broad_noise.a*.68+broad_noise.b*.32+dry.base.r*.48);
       let soil=max(1.-smoothstep(.06,1.13,path+(broad_noise.r-.5)*.8+(meadow.base.g-.14)*1.312),ring*.53*f.land.w);
       let broad=mix(vec3f(.71,.68,.54),vec3f(1.37,1.24,1.02),broad_noise.b);
       let blend=mix(meadow.base,dry.base,coverage_mix*.68);
       let turf=blend*mix(vec3f(1.024,1.037,1.05),base*2.92,vec3f(.203));
       let trodden=trail.base*vec3f(1.09,1.034,.982);
       base=mix(turf,trodden,soil)*broad*1.19;
       let low=1.-smoothstep(f.weather.w+.12,f.weather.w+.66,v.p.y);
       base=mix(base,trail.base*vec3f(.69,.734,.61),low*.83);
       let perturb=mix(mix(meadow.detail,vec2f(dry.detail.y,-dry.detail.x),coverage_mix*.61),trail.detail,soil);
       n=normalize(v.n+vec3f(perturb.x,.0,-perturb.y)*.895);
       rough=max(.66,mix(meadow.roughness,trail.roughness,soil));
       ao*=.9+broad_noise.b*.166;
   }else if built==28u&&loaded(9u){
       let leather=baked(9u,v.uv*.46,max(length(ds),length(dt))*.46);
       base*=.334+3.28*leather.base;
       n=cotangent(v.n,clamp(leather.detail*3.2,vec2f(-.42),vec2f(.42)),dx,dy,ds,dt);
       rough=clamp(.43+2.68*(leather.roughness-.677),.28,.8);
   }else if built==4u||built==5u||built==16u||built==27u{
       var layer=2u;
       var rate=.332;
       if built==5u{layer=3u;rate=.423;}
       if built==27u{layer=6u;rate=.211;}
       if built==16u{layer=select(4u,5u,base.r>base.b*1.47);rate=.51;}
       if loaded(layer){
           let coord=axis_uv(v.p,v.n)*rate;
           let s=axis_uv(dx,v.n)*rate;
           let t=axis_uv(dy,v.n)*rate;
           let tile=baked(layer,coord,max(length(s),length(t)));
           let weight=select(.865,.913,built==4u);
           var tone=mix(vec3f(.56),v.albedo.rgb*1.38,.55);
           if built==5u{tone=vec3f(.294,.251,.209)+v.albedo.rgb*3.15;}
           if built==27u{tone=vec3f(1.396,1.112,.826);}
           if built==16u{tone=vec3f(.73)+v.albedo.rgb*1.16;}
           base=mix(base*.57,tile.base*tone*1.33,weight);
           n=cotangent(v.n,tile.detail*.9,dx,dy,s,t);
           rough=mix(rough,tile.roughness,.9);
       }
   }else if built>=29u&&!model_slot{
       let slot=fixed_layer(kind);
       if loaded(slot)||(built<32u&&surfaces.layer[slot].x>0.){
           let sample=baked(v.props.w,v.uv,max(length(ds),length(dt)));
           let flags=u32(surfaces.layer[slot].z);
           n=cotangent(v.n,sample.detail*.93,dx,dy,ds,dt);
           base*=sample.base;
           rough=sample.roughness;
           metal=sample.metal;
           if (flags&2u)!=0u{
               organic=true;
               canopy=!understory(kind);
               n=normalize(mix(v.n,n,select(.36,.48,canopy)));
               if canopy{
                   // Tree crowns encode a linear multiplier over the
                   // scan. Undo the RGB conversion on this factor.
                   base=sample.base*sqrt(max(vec3f(0.),v.albedo.rgb));
               }else{
                   base*=vec3f(1.03,1.02,.943);
               }
               rough=max(.56,rough);metal=0.;
           }
           if built>=32u&&(slot==10u||slot==11u){
              let stone=baked(2u,axis_uv(v.p,v.n)*.64,max(length(dx),length(dy))*.64);
              n=cotangent(n,stone.detail*.44,dx,dy,axis_uv(dx,v.n)*.64,axis_uv(dy,v.n)*.64);
              base*=vec3f(1.81,1.94,2.18)*(.79+stone.base*1.74);
              rough=max(rough,.68);
           }
           if built>=32u&&slot==23u{
               let dye=v.albedo.rgb;
               let canvas=mix(vec3f(.863,.816,.67),dye*1.22,smoothstep(.022,.134,abs(sample.base.r-sample.base.b)));
               base=canvas*max(.042,luma(sample.base))*(1.203+smoothstep(.04,.33,luma(sample.base)));
               rough=max(.58,rough);
           }
           if (flags&8u)!=0u{
               let coat=fur(v.data.y);
               base*=mix(vec3f(.88,.949,.98),coat*2.41,.574);
               let value=max(.0,luma(sample.base));
               if v.data.y<.176 {base=mix(base,vec3f(.836,.795,.726)*sqrt(value)*1.34,.84);}
               if v.data.y>.81 {base=mix(base,vec3f(.866,.79,.73)*value,.56);}
               rough=mix(.61,rough,.51);
           }
       }
   }
   var veil=1.;
   var detail=Detail(v.uv,1.,1.,vec4f(0.),0.,0.,0.,v.n,0.,0u);
   if deep&&model_slot&&kind<MODEL_LAYER_END{
       detail=surface_detail(kind-64u,layer,v.uv,normalize(v.n+vec3f(1e-15)),V,dx,dy,ds,dt,bend_x,bend_y,v.pos.w,blend_byte,blend_weight_mode,v.p,v.blend_v,v.slab.z,(v.props.x&REAL_RELIEF)!=0u);
       ao*=detail.occlusion;
   }
   let uv=detail.uv;
   if model_slot&&kind<MODEL_LAYER_END{
       let slot=kind-64u;
       if surfaces.layer[slot].x>0.{
           let sample=baked_grad(slot,uv,ds,dt);
           veil=sample.alpha;
           base*=sample.base;
           var bump=sample.detail;
           if skin&&layer.family==3u&&(f.shading.x&SHADE_WRINKLES)!=0u{bump=wrinkled(slot,uv,ds,dt,bump,v.flow.yz);}
           rough=select(rough*sample.roughness,rough_base,rough_ov);
           metal=select(metal*sample.metal,metal_base,metal_ov);
           if detail.blend>0.{
               // The second layer keeps its own colour and response; the
               // piece's colour factor and tint stay with the first.
               let over=baked_grad(detail.layer,uv,ds,dt);
               base=mix(base,over.base,detail.blend);
               bump=mix(bump,over.detail,detail.blend);
               rough=mix(rough,over.roughness,detail.blend);
               metal=mix(metal,over.metal,detail.blend);
           }
           n=cotangent(n,bump,dx,dy,ds,dt);
           if (u32(surfaces.layer[slot].z)&2u)!=0u{
               // Thin foliage cards use the same two-sided diffuse and
               // transmission as terrain foliage. Face the visible side.
               organic=true;
               canopy=true;
               n=normalize(mix(v.n,n,.58)+vec3f(0.,.0001,0.));
               n=select(n,-n,dot(n,V)<0.);
               metal=0.;
               rough=max(.51,rough);
           }
       }
       if detail.cornea>0.{
           // The iris rim darkens, and the iris is lit as the plane it is.
           base*=1.-.55*detail.limbus;
           n=normalize(mix(n,detail.forward,.8*detail.iris));
       }
   }
   if built==17u{
       let crag=detail_tex(vec2f(v.p.x+v.p.z*.478,v.p.y)*vec2f(.008,.0046),.54);
       let rock=triplanar(v.p*vec3f(.023,.013,.023),v.n,1.21);
       let snow=smoothstep(38.,56.,v.p.y+16.*(crag.r-.5))*smoothstep(.16,.72,v.n.y+.58*(rock.b-.5));
       base=mix(base*(.541+.8*crag.g)*(.6+.677*rock.r),vec3f(.667,.713,.744),snow);
       n=normalize(v.n+(rock.rgb-.5)*.58);
       rough=.826;
   }
   if built==10u&&loaded(9u){
       let grain=baked(9u,v.uv*1.4,max(length(ds),length(dt))*1.4);
       let wear=detail_tex(vec2f(v.uv.x*1.63,v.uv.y*.37)+v.data.y,lod);
       let varnish=vec3f(.274,.236,.204)+grain.base*.71;
       base*=varnish*(.89+wear.b*.24);
       base=mix(base,vec3f(.078,.048,.021),.52*smoothstep(.561,.797,wear.r));
       n=cotangent(v.n,grain.detail*.83,dx,dy,ds,dt);
       rough=grain.roughness;
   }
   if built==6u&&v.data.x<1000.{
       base*=.684;
       metal=max(metal,.83);
   }
   if cloth&&loaded(8u)&&dist<22.{
       let panel=built==20u;
       let rate=select(3.,.93,panel);
       let textile=baked(8u,v.uv*rate,max(length(ds),length(dt))*rate);
       n=cotangent(n,clamp(textile.detail*select(.41,4.13,panel),vec2f(-.49),vec2f(.49)),dx,dy,ds,dt);
       rough=select(.83,clamp(.31+textile.roughness*.62,.59,.94),panel);
       base*=select(.65+.58*textile.base,clamp(1.+(textile.base-.708)*3.2,vec3f(.62),vec3f(1.3)),panel);
   }
   if organic{
       let fleck=detail_tex(v.p.xz*.32+v.p.y*.087-fract(f.origin.xz*.32+f.origin.y*.087),lod+.9);
       base*=.72+.36*fleck.b+.22*fleck.a;
       if canopy&&!model_slot{
           let warmth=smoothstep(.35,.894,.61*fleck.r+.31*fleck.a+.291*v.albedo.r);
           base*=mix(vec3f(.83,.88,1.23),vec3f(1.30,.99,.78),warmth);
       }
       if built==3u||built==23u{
           let streak=detail_tex((v.p.xz+v.p.y)*.86,lod+1.83);
           n=normalize(n+(streak.rgb-.5)*.52);
           base*=.86+.34*smoothstep(.351,.639,streak.a);
       }
   }
   if cloth&&dist<12.{
       let uv=select(v.p.xy*1.514,v.uv*.896+vec2f(v.data.y,.0),built==20u);
       let span=max(length(ds),length(dt));
       let weave=detail_tex(uv,select(lod+2.6,log2(max(1.,span*214.)),built==20u));
       base*=select(.944+.121*weave.a,.648+.31*weave.a+.39*weave.b,built==20u);
   }
   var custom_alpha=-1.;
   var custom_coat=vec2f(-1.);
   var custom_sheen=vec2f(-1.);
   var custom_emission=vec3f(0.);
   var custom_unlit=false;
   // authored surface evaluation
   /*OE_CUSTOM_MATERIAL_SURFACE*/
   let takes_light=oe_has(oe_lit)&&!custom_unlit;
   if takes_light&&f.storm.w>.0001{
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
   // A strand is a fibre over its card. The card's normal is the lit side of
   // its lock from any view. Turned to the eye, as a card's is, the sunlit rim
   // of a head would shade as its far side.
   let fibre_strand=layer.family==4u&&v.dye.w<0.;
   if layer.family==2u||layer.family==4u||layer.family==5u||layer.family==6u{
       n=select(n,-n,!fibre_strand&&dot(n,V)<0.);
       gn=select(gn,-gn,!fibre_strand&&dot(gn,V)<0.);
   }
   if v.custom_mat.x!=0u&&(v.custom_mat.z&1u)!=0u{
       gn=select(gn,-gn,dot(gn,V)<0.);
   }
   if takes_light{
       if layer.family==2u{
           rough=mix(rough,layer.rough,layer.weight);
           metal*=1.-layer.weight;
       }
       if layer.family==6u{
           metal*=1.-layer.weight;
           rough=max(rough,.51*layer.weight);
       }
   }
   // Decals paint the surface before any light reaches it. Baked indirect
   // light holds the unpainted colour, so it takes the same change. A lamp
   // mesh keeps its own glow.
   var repaint=vec3f(1.);
   var painted_glow=vec3f(0.);
   if takes_light&&allow_light&&built!=15u&&layer.family!=2u&&f.decal.w!=0u&&(v.custom_mat.z&NO_DECALS)==0u{
       // On a two-sided sheet use the same side in bind space as in the world.
       let bind_n=(v.local_n+vec3f(1e-12,0.,0.))*select(1.,-1.,dot(gn,v.n)<0.);
       let paint=decals(v.p,gn,n,base,rough,dx,dy,v.local_p,bind_n,ldx,ldy,u32(round(v.data.x)));
       repaint=paint.base/max(base,vec3f(.02));
       base=paint.base;rough=paint.rough;metal=metal*(1.-paint.cover)+paint.metal;
       n=paint.normal;painted_glow=paint.glow;
   }
   /*OE_STAINS*/
   if takes_light{
       base*=1.-.19*wetness;
       rough=mix(rough,max(.118,rough*.384),wetness);
   }
   // Tokuyoshi-Kaplanyan geometric specular anti-aliasing: widen effective
   // specular roughness by screen-space normal variance while keeping `rough`
   // exact for material diagnostics.
   // Skin keeps the mapped normal for diffuse light. Pores bend only the
   // highlights, and widen them once they are too small to draw.
   let flesh=skin&&layer.family==3u;
   let macro_n=n;
   var cavity=1.;
   var relief=0.;
   var skin_reach=1.;
   if flesh{
       let pores=skin_pores(v.uv,dx,dy,ds,dt);
       n=cotangent(n,pores.xy,dx,dy,ds,dt);
       cavity=pores.z;
       relief=pores.w;
       // A relief map on skin holds how far light scatters under the texel,
       // as a share of the family's distance, and the cavity of pores and
       // creases, which dims the highlight further.
       // Only a textured piece has a link: select() would read past the
       // table for an untextured one.
       var link=vec2u(0u);
       if model_slot&&kind<MODEL_LAYER_END&&(f.shading.x&SHADE_SKIN_MAPS)!=0u{link=relief_link(kind-64u);}
       let relief_1=link.x&0xffffu;
       if relief_1>0u{
           let held=baked(relief_1-1u,v.uv,max(length(ds),length(dt)));
           skin_reach=held.base.b;
           cavity*=held.metal;
       }
   }
   return SurfaceState(V,dist,kind,n,gn,macro_n,base,ao,rough,metal,wetness,allow_light,layer,canopy,organic,cloth,body,fibre_strand,flesh,!takes_light,veil,detail,custom_emission,repaint,painted_glow,cavity,relief,skin_reach,custom_alpha,custom_coat,custom_sheen);
}
// Estevez & Kulla (2017) Charlie micro-fibre sheen NDF + smooth visibility
// and analytic directional albedo matching `world::shading::SheenSlab`.
fn sheen_albedo(nv:f32,r:f32)->f32{
    let x=1.-sat(nv);
    let rc=sat(r);
    let p=1.5+3.5*(1.-rc);
    let base=.02+.18*rc*rc;
    let edge=.35+.38*rc;
    return clamp(base+(edge-base)*pow(max(x,1e-5),p),0.,.95);
}
fn charlie_brdf(n:vec3f,v:vec3f,l:vec3f,rough:f32)->f32{
    let nl=sat(dot(n,l));
    if nl<=0.{return 0.;}
    let nv=sat(dot(n,v));
    let h=(v+l)*inverseSqrt(max(1e-6,dot(v+l,v+l)));
    let nh=sat(dot(n,h));
    let r=sat(rough);
    let alpha=max(.02,r*r);
    let inv_r=1./alpha;
    let sin2_h=max(1.-nh*nh,.0078125);
    let d=(2.+inv_r)*pow(sin2_h,.5*inv_r)/(2.*PI);
    let vis=.25/max(.05,nv+nl-nv*nl);
    return min(4.,d*vis*nl);
}
// Material-texture-free lighting inputs shared between forward shading
// (`finish_surface_lighting`) and deferred custom-material resolve
// (`custom_resolve`). Keeping all material-table, tile-cache, instance, and
// RTT reads outside `shade_lit_surface` guarantees `custom_resolve` binds
// strictly 4 storage buffers (5 with `+rays`), 13 sampled textures, 3 samplers,
// and 3 uniforms.
struct LitInput{
   pos_xy:vec2f, pos_w:f32,
   p:vec3f, V:vec3f, dist:f32,
   n:vec3f, gn:vec3f, macro_n:vec3f,
   base:vec3f, ao:f32, rough:f32, metal:f32, wetness:f32, spec_var:f32,
   kind:u32, allow_light:bool, unlit:bool, no_fog:bool, canopy:bool, organic:bool, cloth:bool,
   body:bool, fibre_strand:bool, flesh:bool, layer:Coating,
   emission:vec3f, lightmapped:bool, baked_indirect:vec3f, rtt_screen:bool,
   sheen_w:f32, sheen_r:f32, sheen_col:vec3f,
   has_coat:bool, coat_w:f32, coat_r_base:f32, coat_f0:f32, coat_tint:vec3f,
   coat_n:vec3f, coat_var:f32, coat_is_cornea:bool,
   irid:vec4f,
   vel:vec2f, reactive:f32, moving:bool,
   shadow_factor:f32, detail_axis:vec4f, detail_iris:f32,
   cavity:f32, relief:f32, skin_reach:f32,
   flow:vec3f, veil:f32, dye_w:f32, entity_odd:bool,
   body_dye:vec3f, body_data:vec2f,
   dx:vec3f, dy:vec3f, ds:vec2f, dt:vec2f, bend_x:vec3f, bend_y:vec3f,
}
// Whether this program only shades pixels of the thin G-buffer, whose light
// passes of their own have found out about. A constant of the pipeline, so that
// the program leaves out how the others light a surface, and what the thin
// G-buffer has no room for: skin, hair, glass, eyes, baked light and screens.
override TOLD:bool=false;
struct ToldLight{shade:f32,bounce:vec3f,toward:vec3f,diffuse:vec3f,glossy:vec3f,coat:vec3f}
var<private> told_light:ToldLight;
const PLAIN_BOUNCE:vec3f=vec3f(.296,.321,.351);
// Folds I(n) + t I(-n) into (1+t) I(n (1-t)/(1+t)) for first-order probe
// irradiance. This also broadens tap selection on thin foliage, with one
// gather for both sides.
const THIN_BOTH:f32=(1.-.56)/(1.+.56);
// The roughness of a highlight, wider by how much the normals of a pixel vary.
fn lobe_rough(rough:f32,varies:f32,relief:f32)->f32{return sqrt(clamp(rough*rough+min(varies,.18)+relief,.0016,1.));}
// The lobe's dominant direction, which leans from the mirror towards the
// normal as the lobe widens (Lagarde and de Rousiers 2014).
fn gather_normal(n:vec3f,lobe_n:vec3f,V:vec3f,spec_rough:f32)->vec3f{
   let alpha=spec_rough*spec_rough;
   return normalize(mix(n,reflect(-V,lobe_n),(1.-alpha)*(sqrt(1.-alpha)+alpha)));
}
fn surface_f0(base:vec3f,metal:f32,wetness:f32)->vec3f{return mix(vec3f(.039+.039*wetness),base,metal);}
// The share of the sun's light that a matte surface takes up. Reflection and
// transmission integrate opposite hemispheres. Approximate the broad lobe with
// wrapped cosines and a narrow forward-scatter peak.
fn sun_wrap(n:vec3f,V:vec3f,trans:f32,canopy:bool)->vec3f{
   let ndl=dot(n,f.sun.xyz);
   if !canopy{return vec3f(sat(ndl)+trans*sat(-ndl));}
   let facing=smoothstep(-.49,.49,dot(n,V));
   let front=sat((.19+ndl)*(1./1.19));
   let back=sat((.19-ndl)*(1./1.19));
   let forward=sq(sq(sat(.5-.5*dot(f.sun.xyz,V))));
   let through=vec3f(.96,1.,.64)*(.52+.47*forward);
   return vec3f(mix(back,front,facing))+through*mix(front,back,facing);
}
// What reaches the eye of a surface that brings its own light: that light through the
// air between them. Debug views show what the surface is made of.
fn unlit_light(p:vec3f,V:vec3f,dist:f32,pos_w:f32,n:vec3f,base:vec3f,emission:vec3f,rough:f32,metal:f32,ao:f32,no_fog:bool)->vec3f{
   let is_viewmodel=(f.shading.y&SHADE_VIEWMODEL)!=0u;
   var c:vec3f;
   var air=Air(vec3f(1.),vec3f(0.));
   if !(is_viewmodel||no_fog){air=aerial_perspective(f.eye.xyz,p,dist);}
   c=emission;
   if f.settings.z==0u{
       c=clamp(c*air.through+horizon(-V)*air.share,vec3f(0.),vec3f(65000.));
   }else{
       switch f.settings.z{
           case 1u,2u,3u,6u,8u,17u,19u,20u,21u,24u:{c=vec3f(0.);}
           case 5u:{c=.5+.5*n;}
           case 7u:{c=base;}
           case 9u:{c=p+vec3f(96.);}
           case 10u:{c=emission;}
           case 11u:{c=vec3f(pos_w); if pos_w>0.{c=vec3f(1./pos_w);}}
           case 13u:{c=atmosphere(p,vec3f(0.),-V,dist);}
           case 14u:{c=n;}
           case 15u:{c=vec3f(rough,metal,ao);}
           case 18u:{c=vec3f(1.,cloud_shadow(p),aerial_transmittance(f.eye.xyz,p,dist));}
           case 22u:{c=vec3f(.04);}
           case 23u:{c=vec3f(rough,metal,0.);}
           default:{}
       }
       c=min(c,vec3f(65000.));
   }
   return c;
}
fn shade_lit_surface(s:LitInput,of_model:bool,of_strands:bool,of_deep:bool,coated:bool,over:bool)->Pixel{
   let model_slot=of_model||TOLD;let strands=of_strands&&!TOLD;let deep=of_deep&&!TOLD;
   let lightmapped=s.lightmapped&&!TOLD;
   let p=s.p;let V=s.V;let kind=s.kind;
   let built=select(kind,0u,model_slot);
   let n=s.n;let gn=s.gn;let macro_n=s.macro_n;
   let base=s.base;let ao=s.ao;let rough=s.rough;let metal=s.metal;let wetness=s.wetness;
   let allow_light=s.allow_light;let layer=s.layer;
   let canopy=s.canopy;let organic=s.organic;let cloth=s.cloth&&!TOLD;let body=s.body&&!TOLD;
   let fibre_strand=s.fibre_strand&&!TOLD;let flesh=s.flesh&&!TOLD;
   let is_viewmodel=(f.shading.y&SHADE_VIEWMODEL)!=0u;
   var c:vec3f;
   var color_alpha:f32;
   var reflection=0.;
   var scatter=vec4f(0.);
   var indirect_packed=vec4u(0u);
   var glossy_note=0u;
   if s.unlit||!oe_has(oe_lit){
       // True unlit short-circuit: skip sun, local lamps, DDGI, IBL, traced
       // environment, clearcoat, sheen, and SSAO ambient share.
       let dist=length(p-f.eye.xyz);
       c=unlit_light(p,V,dist,s.pos_w,n,base,s.emission,rough,metal,ao,s.no_fog);
       color_alpha=select(0.,-max(.001,dist),is_viewmodel);
   }else{
       let spread=min(2.*s.spec_var,.18)+s.relief;
       let spec_rough=lobe_rough(rough,2.*s.spec_var,s.relief);
       // Gather first so sun, shadow and local light results need not stay
       // live across the eight probe taps.
       var bounce=PLAIN_BOUNCE;
       let diffuse_n=select(macro_n,n*THIN_BOTH,canopy);
       // The probe light a glossy lobe gathers comes from the same taps.
       // An anisotropic lobe reflects about a normal bent toward its stretch.
       let lobe_n=select(n,lobe_normal_about(n,V,spec_rough,s.detail_axis),deep&&s.detail_axis.w>0.);
       let gather_n=gather_normal(n,lobe_n,V,spec_rough);
       var toward=bounce;
       if lightmapped{
           bounce=s.baked_indirect/max(base*(1.-metal*.698),vec3f(.05));
           toward=bounce;
       }/*OE_BAKED_BOUNCE*/else if TOLD{
           bounce=told_light.bounce;
           toward=told_light.toward;
       }else if allow_light{
           // Beyond the probe grids this is the directional sky.
           let pair=indirect_pair(p,diffuse_n,gather_n);
           bounce=pair.n;
           toward=pair.r;
       }
       let hair=strands&&layer.family==4u;
       let ndl=dot(n,f.sun.xyz);
       let sun=scene_sun(p)*sun_glass(p);
       let shadow_n=select(macro_n,n*clamp(ndl*5.,-1.,1.),canopy||hair);
       var skin:Flesh;
       var near=0.;
       var skin_level=0.;
       var skin_px=0.;
       if flesh{
           skin_level=max(1.,round(layer.weight*s.skin_reach*7.));
           let shape=SKIN_SHAPE*(skin_level/7.);
           skin_px=shape.x*f.lens.x*s.pos_w;
           near=skin_near(skin_px);
           // The rest of the scattering is shaded here: the profile over the
           // radius the surface curves at, on normals smoothed as far as each
           // colour travels.
           let far=1.-near;
           let curve=sqrt((dot(s.bend_x,s.bend_x)+dot(s.bend_y,s.bend_y))/max(1e-12,dot(s.dx,s.dx)+dot(s.dy,s.dy)));
           let soft=vec3f(.85,.35,.25)*far;
           skin.red=normalize(mix(macro_n,gn,soft.x));
           skin.green=normalize(mix(macro_n,gn,soft.y));
           skin.blue=normalize(mix(macro_n,gn,soft.z));
           skin.k=min(shape*curve,vec3f(1.))*far;
           skin.depth=s.flow.x;
           skin.thin=skin_through(skin.depth,shape);
           skin.back=gn;
       }
       let trans=select(0.,.29,organic||cloth||built==11u);
       let leaf_dot=dot(n,V);
       var lambert=sun_wrap(n,V,trans,canopy);
       // The sun reaches the far side of an ear unless something else shades
       // that side. The near side's own shadow says nothing of it, so thin skin
       // asks twice, through the one lookup the shader holds.
       var crossing=vec3f(0.);
       if flesh{
           lambert=flesh_diffuse(skin,f.sun.xyz);
           crossing=flesh_through(skin,f.sun.xyz);
       }
       let lit_behind=crossing.x>.002;
       let has_coat=coated&&s.has_coat;
       let sun_active=any(sun>vec3f(0.));
       let sun_needed=f.settings.z!=0u||(sun_active&&(ndl>0.||canopy||flesh||hair||trans>0.||layer.family==5u||s.sheen_w>0.||(has_coat&&dot(s.coat_n,f.sun.xyz)>0.)));
       var shades=vec2f(select(0.,1.,sun_needed||!allow_light));
       var fade=vec4f(0.);
       if hair&&allow_light&&sun_needed{
           fade=hair_sun(p,shadow_n,gn,base,s.pos_xy);
           shades.x=dot(fade.xyz,vec3f(1./3.));
       }
       if TOLD{shades.x=told_light.shade;}
       else if allow_light&&sun_needed&&fade.w<1.{
           let sides=select(1u,2u,lit_behind);
           for(var side=0u;side<sides;side++){
               let far=side==1u;
               let got=surface_umbra(select(p,p-gn*skin.depth,far),select(shadow_n,-gn,far),gn,!far,s.pos_xy,s.moving);
               // By name: on Vulkan a store to `shades[side]` got lost, and skin and hair stood in no shadow.
               if far{shades.y=got;}else{shades.x=got;}
           }
       }
       let shade=shades.x*s.shadow_factor;
       let backlit=select(vec3f(0.),crossing*shades.y,lit_behind);
       var f0=surface_f0(base,metal,wetness);
       if layer.family==2u||layer.family==3u||layer.family==4u{
           f0=mix(f0,vec3f(layer.reflectance),layer.weight);
       }
       var tight=spec_rough;
       var broad=spec_rough;
       var strand=vec3f(0.,1.,0.);
       var thin=1.;
       if hair{
           strand=fibre_axis(n,gn,s.flow,s.dx,s.dy,s.ds,s.dt);
           // Wisps and the rim let light through. A dense card facing the viewer holds it.
           // Small mips keep alpha within one test level of the test, so measure
           // density on that span and every mip reads alike.
           let dense=sat((s.veil-s.dye_w)/max(.02,min(s.dye_w,1.-s.dye_w)));
           thin=sat(.2+.8*max(1.-dense*dense*(3.-2.*dense),sq(1.-sat(dot(gn,V)))));
           // A strand always faces the eye and has no painted density.
           if s.dye_w<0.{thin=.55;}
       }else if flesh{
           tight=sqrt(clamp(sq(.75*rough)+spread,.0016,1.));
           broad=sqrt(clamp(sq(1.3*rough)+spread,.0016,1.));
       }
       if deep{lobe_axis=s.detail_axis;}
       let sun_diff=sun*(shade*lambert+backlit);
       let base_irrad=luma(sun_diff)+luma(bounce*ao)*PI;
       let cornea=deep&&s.coat_is_cornea;
       let coat_w=s.coat_w;
       let coat_r_base=s.coat_r_base;
       let coat_f0=s.coat_f0;
       let coat_tint=s.coat_tint;
       let coat_n=s.coat_n;
       let coat_r=lobe_rough(coat_r_base,2.*s.coat_var,0.);
       var tress:Tress;
       var coat_lamps=vec3f(0.);
       irid_slab=s.irid;
       let allow_mega=over||on_glass;
       if TOLD{
           tress.surface.diffuse=told_light.diffuse;
           tress.surface.glossy=told_light.glossy;
           coat_lamps=told_light.coat;
       }else if !coated&&!strands&&!deep&&!flesh{
           tress.surface=lamp_light_plain(p,n,gn,V,f0,spec_rough,select(0.,base_irrad*sat(spec_rough*2.),f.settings.z==0u),model_slot,allow_mega);
       }else if !strands&&!deep&&!flesh{
           let floor_r=select(spec_rough,min(spec_rough,coat_r),has_coat);
           let got=lamp_light_coated(p,n,gn,V,f0,spec_rough,select(0.,base_irrad*sat(floor_r*2.),f.settings.z==0u),has_coat,coat_n,coat_r,coat_f0,allow_mega);
           tress.surface=got.surface;
           coat_lamps=got.coat;
       }else{
           let floor_r=select(spec_rough,min(spec_rough,coat_r),has_coat);
           tress=lamp_light(p,n,gn,V,f0,spec_rough,select(0u,layer.family,flesh||hair),
               skin,tight,broad,strand,base,layer,thin,
               select(0.,base_irrad*sat(floor_r*2.),f.settings.z==0u),
               has_coat,coat_n,coat_r,coat_f0,allow_mega);
           coat_lamps=tress.coat;
       }
       let local=tress.surface;
       // A full metal keeps some matte light, so that it reads without much to
       // reflect. A conductor keeps none (world::shading::Shading::conductor).
       let conducts=model_slot&&layer.family==0u&&layer.weight>0.;
       let diffuse=base*(1.-metal*select(.698,1.,conducts));
       var direct=diffuse*(sun_diff+local.diffuse)*.31831;
       var gi=select(diffuse*bounce*ao,s.baked_indirect,lightmapped);
       var diffuse_tint=diffuse*ao;
       if canopy{gi*=vec3f(1.)+vec3f(.52,.56,.43);diffuse_tint*=vec3f(1.)+vec3f(.52,.56,.43);}
       // A fibre mirrors the view into a cone around itself, not across a surface.
       // The cone's direction nearest the normal stands for the part a card sees.
       let slope=dot(V,strand);
       let mirror=select(reflect(-V,n),n*sqrt(max(0.,1.-slope*slope))-strand*slope,hair);
       let reflected=select(mirror,reflect(-V,lobe_normal(n,V,spec_rough)),deep&&lobe_axis.w>0.);
       let nv=sat(select(leaf_dot,abs(leaf_dot),canopy||fibre_strand));
       var distant=vec3f(0.);
       if f.sky.x>.5{distant=environment_lobe(reflected,spec_rough);}
       else{distant=sky_light(reflected);}
       // Without the prefiltered sky the probes stand for all of the
       // environment: they hold the sky they see. With it, its sharper detail
       // shows where the sky is open.
       let sky_visibility=select(sat(.18+reflected.y*.897),1.,f.trail.w>.5&&f.sky.w>.5);
       var env_ref=toward;
       var split=lobe_albedo(nv,spec_rough,f0);
       var ess=ggx_ess(nv,spec_rough);
       if f.sky.w>.5{
           env_ref=mix(toward,distant,sky_visibility);
           let ab=environment_brdf_ab(nv,spec_rough);
           split=f0*ab.x+ab.y;
           ess=clamp(ab.x+ab.y,.05,1.);
       }
       // Turquin (2019) multiscatter energy compensation for indirect IBL specular.
       split=min(vec3f(1.),split*multiscatter_gain(f0,ess));
       // Belcour & Barla (2017) thin-film iridescence on indirect IBL + energy-conserving diffuse attenuation.
       if model_slot&&irid_slab.x>0.{
           let irid_f_nv=eval_iridescence(irid_slab.w,irid_slab.y,nv,irid_slab.z,f0);
           let irid_split=min(vec3f(1.),irid_f_nv*ess*multiscatter_gain(irid_f_nv,ess));
           split=mix(split,irid_split,irid_slab.x);
           let max_irid=max(irid_f_nv.r,max(irid_f_nv.g,irid_f_nv.b));
           let max_f0=max(f0.r,max(f0.g,f0.b));
           let diff_keep=mix(1.,(1.-max_irid)/max(1.-max_f0,.04),irid_slab.x*(1.-metal));
           direct*=diff_keep;
           gi*=diff_keep;
           diffuse_tint*=diff_keep;
       }
       // A traced hit replaces the box-projected probes. A miss keeps them, and
       // sees the sky or the ground where there are none.
       // An iris drops this reflection for its cornea's, so it traces no ray.
       var trace_rough=spec_rough;
       if deep&&lobe_axis.w>0.{trace_rough=sqrt(mix(max(.034,spec_rough*spec_rough),1.,lobe_axis.w*lobe_axis.w));}
       let coat_nv=sat(dot(coat_n,V));
       let coat_mirror=reflect(-V,coat_n);
       let coat_f=coat_f0+(1.-coat_f0)*pow5(1.-coat_nv);
       // glossy.wgsl finds this pixel's reflection instead of a ray here.
       /*OE_GLOSSY_HELD*/
       // The coat reflects the room again, through the same lookup.
       var local_env=vec4f(0.);
       var coat_env=vec4f(0.);
       for(var slab=0u;slab<select(1u,2u,has_coat);slab++){
           let top=slab==1u;
           let toward_env=select(reflected,coat_mirror,top);
           let share=select(max(split.x,max(split.y,split.z))*(1.-s.detail_iris),select(coat_f*coat_w,1.,cornea),top);
           let boxes=local_environment(p,toward_env,select(spec_rough,coat_r,top));
           var hit=vec4f(0.);
           if glossy_note==0u{hit=traced_environment(p,gn,toward_env,select(trace_rough,coat_r,top),s.pos_xy,share,toward,boxes);}
           let got=hit+boxes*(1.-hit.a);
           if top{coat_env=got;}else{local_env=got;}
       }
       let far_env=env_ref;
       env_ref=env_ref*(1.-local_env.a)+local_env.rgb;
       var sunlit_gloss=vec3f(0.);
       if sun_active&&(hair||(shade>0.&&ndl>0.)){
           if flesh{sunlit_gloss=gloss_pair(n,V,f.sun.xyz,f0,tight,broad);}
           else{
               let a_s=max(.034,spec_rough*spec_rough);
               let eff_rs=select(spec_rough,sqrt(sqrt(mix(a_s,1.,lobe_axis.w*lobe_axis.w)*a_s)),deep&&lobe_axis.w>0.);
               sunlit_gloss=gloss_lobe_mk(n,V,f.sun.xyz,f0,spec_rough,ggx_ms_k(nv,eff_rs),deep,model_slot);
           }
       }
       let brdf=local.glossy+sunlit_gloss*sun*shade;
       let spec_scale=select(1.,.244+wetness*.648,built==1u||organic);
       // Reflected sky, probe, and traced environment light, kept apart from
       // lamp and sun highlights so the composite can cleanly replace specular
       // on SSR hits without darkening diffuse or double-adding traced light.
       var spec_weight=split*ao*spec_scale;
       var ambient_spec=spec_weight*env_ref;
       var spec=brdf*spec_scale+ambient_spec;
       // Composable Substrate vertical slab composition:
       //   Stage 1: Base slab family (Glass, Skin, Hair, legacy Fabric, Standard/Foliage)
       //   Stage 2: Optional fuzz / sheen slab (`SheenSlab`) attenuating base energy-conservingly
       //   Stage 3: Optional top clearcoat slab (`CoatSlab`, Eye cornea, or legacy Clearcoat)
       //            attenuating (base + sheen) by `(1 - w * F_coat) * mix(1, tint, w)`
       var glow=s.emission;
       if model_slot&&layer.family==2u&&!TOLD{
           // The transparent pipeline uses straight alpha. Preserve the
           // reflected lobe as the destination shows through at grazing angles.
           let across=abs(dot(gn,V));
           let pane=pane_alpha(layer,across);
           // That alpha also stands for what the faces reflect. Glass scatters
           // light where it is not clear, and as much as its haze holds back.
           glow*=pane_glow(layer,across)/max(.035,pane);
           let held=(1.-layer.weight)/max(.035,pane);
           let haze=layer.weight*pane_haze(layer.rough,across)/max(.035,pane);
           let sunk=(1.-.86*layer.weight)*held;
           let dim=(1.-.76*layer.weight)*held;
           pane_body=direct*sunk+gi*dim;
           direct*=sunk+haze;
           gi*=dim+haze;
           diffuse_tint*=dim+haze;
           spec/=max(.035,pane);
           ambient_spec/=max(.035,pane);
           spec_weight/=max(.035,pane);
       }else if flesh{
           // Skin uses the surface roughness for both lobes. The layer's width
           // slot holds their strength, including the sky and local probes.
           let reflection_k=s.cavity*layer.rough;
           spec*=reflection_k;
           ambient_spec*=reflection_k;
           spec_weight*=reflection_k;
       }
       if hair{
           // Every light gets its own highlights, shadow and falloff. The share
           // of the layer weight replaces the surface response with the fibre.
           let lit=fibre(strand,V,f.sun.xyz,base,layer.reflectance,layer.rough,thin);
           let through=mix(vec3f(shades.x),fade.xyz,fade.w)*s.shadow_factor;
           let sunlit=sun*through;
           // The surface below the fibres stands in the same light.
           direct+=diffuse*sun*(through-shade)*lambert*.31831;
           spec+=sunlit_gloss*sun*(through-shade)*spec_scale;
           let body_lit=base*.31831*(sunlit*lit.body*sat((ndl+.35)/1.35)+tress.body);
           // The ring of mirror directions is wide, so the environment lobe that
           // the surface path already gathered stands in for it.
           let across=sqrt(max(0.,1.-sq(dot(V,strand))));
           let grazing=layer.reflectance+(1.-layer.reflectance)*pow5(1.-across);
           let inner=.065*pow(max(base,vec3f(.0001)),vec3f(.8));
           let around_weight=ao*(vec3f(grazing)+inner);
           let around=env_ref*around_weight;
           direct=mix(direct,body_lit,layer.weight);
           spec=mix(spec,sunlit*(lit.front*fibre_side(ndl)+lit.through)+tress.gloss+around,layer.weight);
           ambient_spec=mix(ambient_spec,around,layer.weight);
           spec_weight=mix(spec_weight,around_weight,layer.weight);
       }else if layer.family==5u{
           // Grazing-angle fabric sheen and a soft diffuse terminator.
           let om=1.-nv;
           let sheen=sqrt(max(vec3f(0.),base))*(om*om*om)*(.12+.31*layer.rough);
           spec=spec*(1.-.5*layer.weight)+layer.weight*sheen*(bounce+sun*shade*sat(ndl)+local.diffuse);
           ambient_spec=ambient_spec*(1.-.5*layer.weight)+layer.weight*sheen*bounce;
           spec_weight=spec_weight*(1.-.5*layer.weight);
           direct+=layer.weight*diffuse*sun*shade*.31831*(sat((ndl+.19)/1.19)-sat(ndl));
       }
       // Stage 2: Composable Charlie fuzz / sheen slab (`SheenSlab`).
       let sheen_w=s.sheen_w;
       let sheen_r=s.sheen_r;
       let sheen_col=s.sheen_col;
       if sheen_w>0.{
           let e_sheen=sheen_albedo(nv,sheen_r);
           let max_sc=max(sheen_col.r,max(sheen_col.g,sheen_col.b));
           let sheen_t=sat(1.-sheen_w*max_sc*e_sheen);
           direct*=sheen_t;
           gi*=sheen_t;
           diffuse_tint*=sheen_t;
           spec*=sheen_t;
           ambient_spec*=sheen_t;
           spec_weight*=sheen_t;
           let charlie_sun=charlie_brdf(n,V,f.sun.xyz,sheen_r)*sun*shade;
           let local_sheen=local.diffuse*(e_sheen*.31831);
           let sheen_gi_w=sheen_col*(sheen_w*e_sheen*ao);
           spec+=sheen_col*(sheen_w*(charlie_sun+local_sheen));
           gi+=sheen_gi_w*bounce;
           diffuse_tint+=sheen_gi_w;
       }
       // Stage 3: Composable top dielectric clearcoat slab (Eye cornea, explicit
       // `CoatSlab` over any base family, or legacy `Family::Clearcoat`).
       if cornea{
           spec*=1.-s.detail_iris;
           ambient_spec*=1.-s.detail_iris;
           spec_weight*=1.-s.detail_iris;
       }
       if has_coat{
           lobe_axis.w=0.;
           irid_slab.x=0.;
           let beneath=(1.-coat_w*coat_f)*mix(vec3f(1.),coat_tint,coat_w);
           var sky_coat=far_env;
           if f.sky.x>.5{sky_coat=environment_lobe(coat_mirror,coat_r);}
           sky_coat=sky_coat*(1.-coat_env.a)+coat_env.rgb;
           var coat_weight=lobe_albedo(coat_nv,coat_r,vec3f(coat_f0));
           var coat_ess=ggx_ess(coat_nv,coat_r);
           if f.sky.w>.5{
               let cab=environment_brdf_ab(coat_nv,coat_r);
               coat_weight=vec3f(coat_f0)*cab.x+cab.y;
               coat_ess=clamp(cab.x+cab.y,.05,1.);
           }
           coat_weight=min(vec3f(1.),coat_weight*multiscatter_gain(vec3f(coat_f0),coat_ess));
           var highlight=vec3f(0.);
           if shade>0.&&sun_active&&dot(coat_n,f.sun.xyz)>0.{
               highlight=specular(coat_n,V,f.sun.xyz,vec3f(coat_f0),coat_r)*sun*shade;
           }
           let coat_env_spec=coat_w*sky_coat*coat_weight*ao;
           direct*=beneath;
           gi*=beneath;
           diffuse_tint*=beneath;
           spec=spec*beneath+coat_w*(highlight+coat_lamps)+coat_env_spec;
           ambient_spec=ambient_spec*beneath+coat_env_spec;
           spec_weight=spec_weight*beneath+coat_w*coat_weight*ao;
       }
       if s.rtt_screen&&!TOLD{
           direct=vec3f(0.);
           gi=vec3f(0.);
       }
       c=direct+gi+spec+glow;
       let dist=length(p-f.eye.xyz);
       if body{
          let rim=sq(1.-nv);
          c+=base*.049+s.body_dye*(.014+s.body_data.x*rim*.327*smoothstep(5.,14.,dist));
          c+=s.body_data.y*(.1+.9*rim)*vec3f(.088,.043,.014);
       }
       if organic&&!canopy{c+=base*sun*.032*sat(dot(-f.sun.xyz,V));}
       // Same blend as atmosphere(). The transmittance also scales the share
       // of the final pixel that screen-space ambient occlusion may darken.
       // Viewmodels draw after world composition and skip world aerial fog washout.
       var air=Air(vec3f(1.),vec3f(0.));
       if !(is_viewmodel||s.no_fog){air=aerial_perspective(f.eye.xyz,p,dist);}
       let through=air.through;
       c=c*through+horizon(-V)*air.share;
       pane_body*=through;
       var ambient_share=1.;
       if f.settings.z==0u{ambient_share=sat(luma(through*(gi/*OE_BAKED_SHARE*/+ambient_spec))/max(1e-6,luma(c)));}
       switch f.settings.z{
          case 1u:{c=direct;}
          case 2u:{c=gi;}
          case 3u:{c=spec;}
          case 5u:{c=.5+.5*n;}
          case 6u:{c=vec3f(shade);}
          case 7u:{c=base;}
          case 8u:{c=bounce;}
          case 9u:{c=p+vec3f(96.);}
          case 10u:{c=s.emission;}
          case 11u:{c=vec3f(s.pos_w); if s.pos_w>0.{c=vec3f(1./s.pos_w);}}
          case 13u:{c=atmosphere(p,vec3f(0.),-V,dist);}
          case 14u:{c=n;}
          case 15u:{c=vec3f(rough,metal,ao);}
          case 17u:{c=local_env.rgb;}
          case 18u:{c=vec3f(shade,cloud_shadow(p),aerial_transmittance(f.eye.xyz,p,dist));}
          // Skin alone: how thin the body is under it, the share of its
          // scattering the screen filter would take, and how far that reaches.
          case 19u:{
             c=vec3f(0.);
             if flesh{c=vec3f(sat(1.-log2(max(skin.depth,.0005)/.0005)/7.),smoothstep(SKIN_NEAR.x,SKIN_NEAR.y,2.5*skin_px),sat(2.5*skin_px/8.));}
          }
          // For the path-traced reference (diagnostics/reference.rs): reflected
          // sky, probe and traced light before occlusion, lamp irradiance, and
          // the reflectance and lobe it traces from.
          case 20u:{c=split*env_ref;}
          case 21u:{c=local.diffuse;}
          case 22u:{c=f0;}
          case 23u:{c=vec3f(spec_rough,select(metal,metal/.698,conducts),0.);}
          // One where the reference's surface model holds: no coat, glass,
          // skin, hair, sheen, foliage, bake or scaled reflection. Then the
          // share of the reflection that traced hits and box probes replace.
          case 24u:{
             let layered=has_coat||sheen_w>0.||s.irid.x>0.||layer.family==2u||layer.family==5u||flesh||hair;
             let modelled=!(layered||canopy||organic||body||lightmapped||spec_scale!=1.||built==15u);
             c=vec3f(select(0.,1.,modelled),local_env.a,0.);
          }
          default:{}
       }
       // Diffuse light on skin near enough to filter, as the filter will see it
       // through the air. Everything else leaves the mark of no skin.
       if near>0.&&f.settings.z==0u{
           scatter=vec4f((direct+gi)*through,skin_pack(skin_level,luma(diffuse),s.entity_odd));
       }
       let ceiling=select(select(36.,256.,f.settings.z==9u),65504.,f.aux.x<0.||f.settings.z>=20u);
       // In the viewmodel pass, write negative camera distance into alpha so TAA
       // velocity dilation, motion blur, and world DoF cleanly separate held
       // equipment from world geometry without touching the world depth buffer.
       color_alpha=select(ambient_share,-max(.001,dist),is_viewmodel);
       c=min(c,vec3f(ceiling));
       // Screen reflections are sharp. Rough models use the prefiltered sky.
       reflection=select(.0,sat(.71-rough)+metal*.24,built==1u||built==6u||built==19u);
       if model_slot{reflection=(1.-smoothstep(.065,.285,rough))*(.38+.59*metal);}
       if has_coat{reflection=max(reflection,.44*coat_w*(1.-smoothstep(.075,.29,coat_r_base)));}
       if flesh{reflection*=layer.rough;}
       if glossy_note!=0u{reflection=0.;}
       let gi_ok=allow_light&&!lightmapped/*OE_BAKED_ALONE*/&&f.settings.w!=3u&&layer.family!=2u&&built!=15u;
       /*OE_GLOSSY_DITHER*/
       indirect_packed=select(vec4u(0u),pack_indirect_gbuf(ambient_spec*through,gi/*OE_BAKED_SHARE*/*through,spec_weight*through,diffuse_tint*through,gi_ok),f.settings.z==0u&&(!is_viewmodel||glossy_note!=0u));
   }
   var o:Pixel;
   o.color=vec4f(c,color_alpha);
   o.motion=vec4f(s.vel,s.reactive,reflection);
   /*OE_NORMAL_OUT*/
   /*OE_SCATTER_OUT*/
   /*OE_GLOSSY_OUT*/
   /*OE_INDIRECT_OUT*/
   return o;
}
struct ModelGlow{light:vec3f,baked:vec3f,change:f32,lightmapped:bool,screen:bool}
// What the glow of a model's piece gives: its colour times its map, a picture that
// another camera drew, or light that was baked into it.
fn model_glow(v:Varying,model_slot:bool,repaint:vec3f,ds:vec2f,dt:vec2f)->ModelGlow{
   // Static UV2 lightmaps carry baked indirect diffuse light in the emissive slot
   // (flag bit 128). Skip redundant live diffuse probe GI so static lightmaps and
   // dynamic GI probes compose without double-lighting.
   let glow_slot=varying_glow_slot(v.props);
   let lightmapped=model_slot&&glow_slot<MATERIAL_COUNT&&surfaces.layer[glow_slot].x>0.
       &&(u32(surfaces.layer[glow_slot].z)&128u)!=0u;
   var baked_indirect=vec3f(0.);
   if lightmapped{
       baked_indirect=v.dye.xyz*baked(glow_slot,v.uv,max(length(ds),length(dt))).base*repaint;
   }
   var glow=vec3f(0.);
   var picture_change=0.;
   var direct=vec3f(1.);
   var gi=vec3f(1.);
   if model_slot&&!lightmapped{
       if glow_slot<RTT_FIRST{
           glow=v.dye.xyz;
           if glow_slot<MATERIAL_COUNT&&surfaces.layer[glow_slot].x>0.{
               glow*=baked(glow_slot,v.uv,max(length(ds),length(dt))).base;
           }
       }
       /*OE_RTT_SAMPLE*/
   }
   return ModelGlow(glow,baked_indirect,picture_change,lightmapped,direct.x<.5);
}
fn finish_surface_lighting(v:Varying,s:SurfaceState,model_slot:bool,strands:bool,deep:bool,coated:bool,over:bool,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f,bend_x:vec3f,bend_y:vec3f,spec_var:f32)->Pixel{
   let built=select(s.kind,0u,model_slot);
   let own=model_glow(v,model_slot,s.repaint,ds,dt);
   let glow_slot=varying_glow_slot(v.props);
   let lightmapped=own.lightmapped;let baked_indirect=own.baked;let picture_change=own.change;
   var glow=own.light;
   let rtt_screen=own.screen;
   if built==15u{
       var power=1.;
       if v.props.w!=0u{
           power=0.;
           if v.props.w<=f.counts.z{power=sat(lights[v.props.w-1u].color_watts.w);}
       }
       glow=s.base*3.61*power;
   }
   let glow_base=glow+s.painted_glow;
   let emission=glow_base+s.custom_emission;
   let slab_sheen_w=select(0.,f32(v.slab.y&255u)*(1./255.),model_slot);
   var sheen_w=slab_sheen_w;
   var sheen_r=select(.5,f32((v.slab.y>>8u)&255u)*(1./255.),slab_sheen_w>0.);
   let sheen_col=select(vec3f(1.),unpack_slab_rgb5(v.slab.w>>17u),slab_sheen_w>0.);
   if s.custom_sheen.x>=0.{sheen_w=sat(s.custom_sheen.x);}
   if s.custom_sheen.y>=0.{sheen_r=sat(s.custom_sheen.y);}
   var has_coat=false;
   var coat_w=0.;
   var coat_r_base=.18;
   var coat_f0=.04;
   var coat_ior_val=1.5;
   var coat_tint=vec3f(1.);
   var coat_n=s.n;
   var coat_var=spec_var;
   let coat_is_cornea=deep&&s.detail.cornea>0.;
   if coat_is_cornea{
       has_coat=true;
       coat_var=.25*(dot(bend_x,bend_x)+dot(bend_y,bend_y));
       coat_w=s.detail.cornea;
       coat_r_base=.02;
       coat_f0=s.layer.reflectance;
       coat_n=s.gn;
   }else if coated&&model_slot&&((v.slab.x&255u)>0u){
       has_coat=true;
       coat_w=f32(v.slab.x&255u)*(1./255.);
       coat_r_base=f32((v.slab.x>>8u)&255u)*(1./255.);
       coat_ior_val=1.+1.5*f32((v.slab.x>>16u)&255u)*(1./255.);
       coat_f0=sq((coat_ior_val-1.)/(coat_ior_val+1.));
       let n_scale=f32((v.slab.x>>24u)&255u)*(1./255.);
       coat_tint=unpack_slab_rgb5(v.slab.y>>16u);
       coat_n=normalize(mix(s.gn,s.n,n_scale)+vec3f(1e-20));
       coat_var=mix(.25*(dot(bend_x,bend_x)+dot(bend_y,bend_y)),spec_var,n_scale);
   }else if coated&&model_slot&&s.layer.family==1u{
       has_coat=true;
       coat_w=s.layer.weight;
       coat_r_base=s.layer.rough;
       coat_f0=s.layer.reflectance;
   }
   if coated&&s.custom_coat.x>=0.{
       coat_w=sat(s.custom_coat.x);
       has_coat=coat_w>.001;
   }
   if s.custom_coat.y>=0.{
       coat_r_base=sat(s.custom_coat.y);
   }
   var irid=vec4f(0.);
   if model_slot&&(v.slab.y&SLAB_IRID_FLAG)!=0u&&(v.slab.z&SLAB_FLAG)==0u{
       let irid_f=f32(v.slab.z&255u)*(1./255.);
       let irid_ior=1.+1.5*f32((v.slab.z>>8u)&255u)*(1./255.);
       let irid_thick=f32((v.slab.z>>16u)&4095u)*(1200./4095.);
       let irid_out=select(1.,coat_ior_val,has_coat);
       if irid_f>0.{irid=vec4f(irid_f,irid_ior,irid_thick,irid_out);}
   }
   let velocity=v.pos.xy/f.screen.xy-uv_for(v.old);
   let is_viewmodel=(f.shading.y&SHADE_VIEWMODEL)!=0u;
   // A steady light keeps its history like any other surface. Only one that
   // is changing, a camera feed or a glowing decal has to follow at once. The
   // motion of a feed's surface says nothing of the picture on it, so where the
   // picture has just changed, almost all of the history goes.
   let live_glow=((v.props.y&256u)!=0u&&luma(glow_base)>.25)||luma(s.painted_glow)>.25;
   let reactive=max(max(select(.0,.64,s.organic||s.cloth||built==15u||(model_slot&&live_glow)),select(bend_stir(v.p),0.,is_viewmodel)),
      select(0.,mix(RTT_REACTIVE.x,RTT_REACTIVE.y,picture_change),model_slot&&glow_slot>=RTT_FIRST&&glow_slot<RTT_END));
   let lit=LitInput(
       v.pos.xy, v.pos.w,
       v.p, s.V, s.dist,
       s.n, s.gn, s.macro_n,
       s.base, s.ao, s.rough, s.metal, s.wetness, spec_var,
       s.kind, s.allow_light, s.unlit, (v.custom_mat.z&NO_FOG)!=0u, s.canopy, s.organic, s.cloth,
       s.body, s.fibre_strand, s.flesh, s.layer,
       emission, lightmapped, baked_indirect, rtt_screen,
       sheen_w, sheen_r, sheen_col,
       has_coat, coat_w, coat_r_base, coat_f0, coat_tint,
       coat_n, coat_var, coat_is_cornea,
       irid,
       velocity, reactive, model_slot&&(v.props.y&RECEIVER_MOTION)!=0u,
       s.detail.shadow, s.detail.axis, s.detail.iris,
       s.cavity, s.relief, s.skin_reach,
       v.flow, s.veil, v.dye.w, (u32(v.data.x)&1u)==1u,
       v.dye.rgb, v.data.zw,
       dx, dy, ds, dt, bend_x, bend_y,
   );
   return without_shadow(shade_lit_surface(lit,model_slot,strands,deep,coated,over),model_slot&&v.data.y<0.);
}
// The sign of the reflection's strength says that a model casts no shadow, for
// the short sun shadow that is found in the depth of the picture.
fn without_shadow(shaded:Pixel,yes:bool)->Pixel{
   var o=shaded;
   if yes{o.motion.w=-1.-o.motion.w;}
   return o;
}
fn shade_surface_d(v:Varying,model_slot:bool,skin:bool,hair:bool,deep:bool,coated:bool,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f,ldx:vec3f,ldy:vec3f,bend_x:vec3f,bend_y:vec3f)->Pixel{
   let state=eval_surface_material(v,model_slot,skin,deep,dx,dy,ds,dt,bend_x,bend_y,ldx,ldy);
   let dndu=dpdx(state.n);
   let dndv=dpdy(state.n);
   let spec_var=.25*(dot(dndu,dndu)+dot(dndv,dndv));
   return finish_surface_lighting(v,state,model_slot,hair,deep,coated,false,dx,dy,ds,dt,bend_x,bend_y,spec_var);
}
fn shade_surface(v:Varying,model_slot:bool,skin:bool,hair:bool,deep:bool,coated:bool)->Pixel{
   let dx=dpdx(v.p);let dy=dpdy(v.p);let ds=dpdx(v.uv);let dt=dpdy(v.uv);
   let ldx=dpdx(v.local_p);let ldy=dpdy(v.local_p);
   let vn=normalize(v.n+vec3f(1e-15));
   let bend_x=dpdx(vn);let bend_y=dpdy(vn);
   return shade_surface_d(v,model_slot,skin,hair,deep,coated,dx,dy,ds,dt,ldx,ldy,bend_x,bend_y);
}
fn shade_vis_surface(v:Varying,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f)->Pixel{
   let zero=vec3f(0.);
   let state=eval_surface_material(v,true,false,false,dx,dy,ds,dt,zero,zero,dx,dy);
   return finish_surface_lighting(v,state,true,false,false,false,false,dx,dy,ds,dt,zero,zero,0.);
}
@fragment fn surface(v:Varying)->Pixel{
   let dx=dpdx(v.p);let dy=dpdy(v.p);let ds=dpdx(v.uv);let dt=dpdy(v.uv);
   var bend_x=vec3f(0.);var bend_y=vec3f(0.);
   if PLAIN_COAT{let vn=normalize(v.n+vec3f(1e-15));bend_x=dpdx(vn);bend_y=dpdy(vn);}
   return shade_surface_d(v,false,false,false,false,PLAIN_COAT,dx,dy,ds,dt,dx,dy,bend_x,bend_y);
}
@fragment fn model_surface(at:ModelLane)->Pixel{
   let v=lane_surface(at);
   /*OE_BAKED_READ*/
   let dx=dpdx(v.p);let dy=dpdy(v.p);let ds=dpdx(v.uv);let dt=dpdy(v.uv);
   let ldx=dpdx(v.local_p);let ldy=dpdy(v.local_p);
   var bend_x=vec3f(0.);var bend_y=vec3f(0.);
   if PLAIN_COAT{let vn=normalize(v.n+vec3f(1e-15));bend_x=dpdx(vn);bend_y=dpdy(vn);}
   return shade_surface_d(v,true,false,false,false,PLAIN_COAT,dx,dy,ds,dt,ldx,ldy,bend_x,bend_y);
}
@fragment fn coat_surface(at:ModelLane)->Pixel{let v=lane_surface(at);/*OE_BAKED_READ*/return shade_surface(v,true,false,false,false,true);}
@fragment fn deep_surface(at:ModelLane)->Pixel{let v=lane_surface(at);/*OE_BAKED_READ*/return shade_surface(v,true,false,false,true,true);}
@fragment fn living_surface(at:ModelLane)->Pixel{let v=lane_surface(at);/*OE_BAKED_READ*/return shade_surface(v,true,true,false,false,true);}
@fragment fn hair_surface(at:ModelLane)->Pixel{let v=lane_surface(at);/*OE_BAKED_READ*/return shade_surface(v,true,false,true,false,true);}

// Visibility buffer G-buffer textures unpacked by `vis_raster.wgsl::vis_unpack`.
// Resolved inside `Pass::Forward` with Reverse-Z `Greater` depth test and
// `@builtin(frag_depth)` so sub-pixel SW-rasterized clusters composite cleanly
// with hardware geometry, motion vectors, and every forward shading/signal path.
@group(0) @binding(50) var vis_gbuf0:texture_2d<u32>;
@group(0) @binding(51) var vis_gbuf1:texture_2d<u32>;
// Phase 3 thin G-buffer deferred resolve for opaque/masked programmable custom
// materials. Reuses `vis_gbuf0`/`vis_gbuf1` (@50/@51) and calls the shared
// `shade_lit_surface(...)` lighting path with zero material-texture or RTT
// bindings.
// Layers that lie on surfaces, gathered by `custom_gbuf.wgsl::custom_layer_model`:
// colour (encoded as sRGB), normal, and roughness, metal and wetness, each times
// its opacity, with what still shows through in alpha. A single texel stands in
// where there are none.
@group(0) @binding(54) var surface_layers:texture_2d_array<f32>;
@group(0) @binding(55) var surface_glow:texture_2d<f32>;
fn layer_linear(c:vec3f)->vec3f{
   return select(pow((c+.055)/1.055,vec3f(2.4)),c/12.92,c<=vec3f(.04045));
}
// What the thin G-buffer holds of a pixel, with the layers that lie on it.
struct ThinPixel{
   p:vec3f, V:vec3f, dist:f32, axial:f32, n:vec3f, gn:vec3f,
   base:vec3f, ao:f32, rough:f32, metal:f32, wetness:f32, spec_var:f32,
   vel:vec2f, reactive:f32, emission:vec3f,
   flags:u32, coat_w:f32, coat_r:f32, sheen_w:f32, sheen_r:f32, layer:Coating,
}
fn thin_pixel(q:Quad)->ThinPixel{
   let px=vec2i(q.pos.xy);
   let g0=textureLoad(vis_gbuf0,px,0);
   let g1=textureLoad(vis_gbuf1,px,0);
   var t:ThinPixel;
   // The free sign of the depth marks a model that casts no shadow.
   t.axial=camera_axial(bitcast<f32>(g0.x&0x7fffffffu));
   let dir=camera_ray(q.uv)*t.axial;
   t.p=f.eye.xyz+dir;
   t.dist=length(dir);
   t.V=-dir/max(.001,t.dist);
   t.n=vis_oct_decode(unpack2x16snorm(g0.y));
   let base_ao=unpack4x8unorm(g0.z);
   t.base=base_ao.rgb*base_ao.rgb;
   t.ao=base_ao.a;
   let rmvw=unpack4x8unorm(g0.w);
   t.rough=rmvw.x;
   t.metal=rmvw.y;
   t.spec_var=rmvw.z*.09;
   t.wetness=rmvw.w;
   t.vel=unpack2x16float(g1.x);
   t.emission=unpack_rgb9e5(g1.y);
   let cs=unpack4x8unorm(g1.z);
   t.gn=unpack_oct2x8(g1.w&0xffffu);
   t.reactive=f32((g1.w>>16u)&255u)*(1./255.);
   t.flags=g1.w>>24u;
   let has_sheen=(t.flags&CGBUF_HAS_SHEEN)!=0u;
   t.coat_w=select(0.,cs.x,(t.flags&CGBUF_HAS_COAT)!=0u);
   t.coat_r=cs.y;
   t.sheen_w=select(0.,cs.z,has_sheen);
   t.sheen_r=select(.5,cs.w,has_sheen);
   let fabric=vec2f(select(cs.z,1.,has_sheen),select(cs.w,t.rough,has_sheen));
   if (t.flags&CGBUF_UNLIT)==0u&&textureDimensions(surface_layers).x>1u&&(f.shading.y&SHADE_VIEWMODEL)==0u{
       let over=textureLoad(surface_layers,px,0,0);
       let left=over.a;
       if left<1.{
           let bent=textureLoad(surface_layers,px,1,0).xyz*2.-(1.-left);
           let told=textureLoad(surface_layers,px,2,0).xyz;
           t.base=t.base*left+layer_linear(over.rgb);
           t.n=normalize(t.n*left+bent+vec3f(0.,1e-6,0.));
           t.rough=t.rough*left+told.x;t.metal=t.metal*left+told.y;t.wetness=t.wetness*left+told.z;
           t.emission=t.emission*left+textureLoad(surface_glow,px,0).rgb;
           t.spec_var*=left;t.coat_w*=left;t.sheen_w*=left;
       }
   }
   t.layer=Coating(0u,0.,0.,.04);
   if (t.flags&CGBUF_FABRIC)!=0u{t.layer=Coating(5u,fabric.x,fabric.y,.04);}
   else if (t.flags&CGBUF_CONDUCTOR)!=0u{t.layer.weight=1./127.;}
   return t;
}
// The light on the pixels of the thin G-buffer comes in three passes before
// `custom_resolve`: the sun's shadow, the light of the probes, and the lamps.
// A large program keeps few pixels at work at once, so a shadow lookup costs
// several times as much inside it as in a program of its own.
@group(0) @binding(56) var told_shade:texture_2d<f32>;
// 0 and 1 hold the probes' light about the normal and about the mirror
// direction. 2 to 4 hold the lamps: diffuse, highlights, and those of a coat.
@group(0) @binding(57) var told_words:texture_2d_array<u32>;
fn thin_lit(q:Quad)->bool{
   return textureLoad(vis_gbuf0,vec2i(q.pos.xy),0).x!=0u&&((textureLoad(vis_gbuf1,vec2i(q.pos.xy),0).w>>24u)&CGBUF_UNLIT)==0u;
}
@fragment fn custom_shade(q:Quad)->@location(0) vec4f{
   if !thin_lit(q){return vec4f(1.);}
   let t=thin_pixel(q);
   if (t.flags&CGBUF_ALLOW_LIGHT)==0u{return vec4f(1.);}
   let ndl=dot(t.n,f.sun.xyz);
   // What faces away from the sun needs no shadow, unless light wraps around
   // it or shines through.
   let wraps=CGBUF_CANOPY|CGBUF_ORGANIC|CGBUF_FABRIC|CGBUF_HAS_COAT|CGBUF_HAS_SHEEN;
   if ndl<=0.&&(t.flags&wraps)==0u&&f.settings.z==0u{return vec4f(0.);}
   let n=select(t.n,t.n*clamp(ndl*5.,-1.,1.),(t.flags&CGBUF_CANOPY)!=0u);
   return vec4f(umbra_on(t.p,n,n,true,q.pos.xy));
}
struct BounceOut{@location(0) n:u32,@location(1) r:u32}
@fragment fn custom_bounce(q:Quad)->BounceOut{
   if !thin_lit(q){return BounceOut(0u,0u);}
   let t=thin_pixel(q);
   if (t.flags&CGBUF_ALLOW_LIGHT)==0u{let plain=pack_rgb9e5(PLAIN_BOUNCE);return BounceOut(plain,plain);}
   let pair=indirect_pair(t.p,select(t.n,t.n*THIN_BOTH,(t.flags&CGBUF_CANOPY)!=0u),gather_normal(t.n,t.n,t.V,lobe_rough(t.rough,2.*t.spec_var,0.)));
   return BounceOut(pack_rgb9e5(pair.n),pack_rgb9e5(pair.r));
}
struct LampsOut{@location(0) diffuse:u32,@location(1) glossy:u32,@location(2) coat:u32}
@fragment fn custom_lamps(q:Quad)->LampsOut{
   if f.counts.z==0u||!thin_lit(q){return LampsOut(0u,0u,0u);}
   let t=thin_pixel(q);
   let px=vec2i(q.pos.xy);
   let canopy=(t.flags&CGBUF_CANOPY)!=0u;
   let organic=(t.flags&CGBUF_ORGANIC)!=0u;
   let sunlit=scene_sun(t.p)*textureLoad(told_shade,px,0).x*sun_wrap(t.n,t.V,select(0.,.29,organic),canopy);
   let floor_irrad=luma(sunlit)+luma(unpack_rgb9e5(textureLoad(told_words,px,0,0).x)*t.ao)*PI;
   let skin=Flesh();
   let has_coat=(t.flags&CGBUF_HAS_COAT)!=0u;
   let rough=lobe_rough(t.rough,2.*t.spec_var,0.);
   let coat_r=lobe_rough(t.coat_r,2.*t.spec_var,0.);
   let floor_r=select(rough,min(rough,coat_r),has_coat);
   let got=lamp_light_coated(t.p,t.n,t.gn,t.V,surface_f0(t.base,t.metal,t.wetness),rough,
       select(0.,floor_irrad*sat(floor_r*2.),f.settings.z==0u),
       has_coat,t.n,coat_r,.04,false);
   var out:LampsOut;
   out.diffuse=pack_rgb9e5(got.surface.diffuse);
   out.glossy=pack_rgb9e5(got.surface.glossy);
   if has_coat{out.coat=pack_rgb9e5(got.coat);}
   return out;
}
@fragment fn custom_resolve(q:Quad)->Pixel{
   let px=vec2i(q.pos.xy);
   let word=textureLoad(vis_gbuf0,px,0).x;
   if word==0u{discard;}
   let t=thin_pixel(q);
   told_light=ToldLight(textureLoad(told_shade,px,0).x,
       unpack_rgb9e5(textureLoad(told_words,px,0,0).x),unpack_rgb9e5(textureLoad(told_words,px,1,0).x),
       unpack_rgb9e5(textureLoad(told_words,px,2,0).x),unpack_rgb9e5(textureLoad(told_words,px,3,0).x),unpack_rgb9e5(textureLoad(told_words,px,4,0).x));
   let lit=LitInput(
       q.pos.xy, 1./max(t.axial,1e-5),
       t.p, t.V, t.dist,
       t.n, t.gn, t.n,
       t.base, t.ao, t.rough, t.metal, t.wetness, t.spec_var,
       64u, (t.flags&CGBUF_ALLOW_LIGHT)!=0u, (t.flags&CGBUF_UNLIT)!=0u, false, (t.flags&CGBUF_CANOPY)!=0u, (t.flags&CGBUF_ORGANIC)!=0u, false,
       false, false, false, t.layer,
       t.emission, false, vec3f(0.), false,
       t.sheen_w, t.sheen_r, vec3f(1.),
       (t.flags&CGBUF_HAS_COAT)!=0u, t.coat_w, t.coat_r, .04, vec3f(1.),
       t.n, t.spec_var, false,
       vec4f(0.),
       t.vel, t.reactive, false,
       1., vec4f(0.), 0.,
       1., 0., 1.,
       vec3f(0.), 1., 0., false,
       vec3f(0.), vec2f(0.),
       vec3f(0.), vec3f(0.), vec2f(0.), vec2f(0.), vec3f(0.), vec3f(0.),
   );
   return without_shadow(shade_lit_surface(lit,true,false,false,true,false),(word>>31u)!=0u);
}
struct VisPixel{
   @location(0) color:vec4f,
   @location(1) motion:vec4f,
   /*OE_SIGNAL_FIELDS*/
   @builtin(frag_depth) depth:f32,
}
@fragment fn vis_resolve(q:Quad)->VisPixel{
   let px=vec2i(q.pos.xy);
   let g0=textureLoad(vis_gbuf0,px,0);
   if g0.x==0u{discard;}
   let z=bitcast<f32>(g0.x);
   let g1=textureLoad(vis_gbuf1,px,0);
   let inst=g0.y&0x7fffffu;
   let instance=model_instances[inst];
   let span=exp2((f32((g0.y>>23u)&255u)-128.)/12.);
   let uv=vec2f(bitcast<f32>(g0.z),bitcast<f32>(g0.w));
   let n=vis_oct_decode(unpack2x16snorm(g1.x));
   let vel=unpack2x16float(g1.y);
   let vcol=unpack4x8unorm(g1.z);
   let tangent=select(vec4f(0.),unpack4x8snorm(g1.w),(g0.y&0x80000000u)!=0u);

   let axial=camera_axial(z);
   let ray=camera_ray(q.uv);
   let p=f.eye.xyz+ray*axial;
   let inv_res=vec2f(1.)/max(f.screen.xy,vec2f(1.));
   let rx=camera_ray(q.uv+vec2f(inv_res.x,0.));
   let ry=camera_ray(q.uv+vec2f(0.,inv_res.y));
   let dc=dot(ray,n);
   let drx=dot(rx,n);
   let dry=dot(ry,n);
   let dx=select((rx-ray)*axial,rx*(axial*dc/drx)-ray*axial,abs(drx)>1e-4&&abs(dc)>1e-4);
   let dy=select((ry-ray)*axial,ry*(axial*dc/dry)-ray*axial,abs(dry)>1e-4&&abs(dc)>1e-4);
   let ds=vec2f(span,0.);
   let dt=vec2f(0.,span);

   var v:Varying;
   v.pos=vec4f(q.pos.xy,z,1./max(axial,1e-5));
   v.p=p;
   v.n=n;
   v.albedo=instance.tint*vec4f(rgb(vcol.rgb),vcol.a);
   v.uv=uv;
   let rough_u8=u32(round((1.-sat(instance.response.x))*255.));
   let primary_slot=instance_primary_slot(instance);
   let glow_slot=instance_glow_slot(instance);
   v.props=vec4u(rough_u8|((instance.refs.y>>20u)<<8u),metal_and_glow(instance.response.y)|(((glow_slot>>8u)&15u)<<16u),64u+primary_slot,(glow_slot&255u)|(instance.refs.z&0xffffff00u));
   v.dye=instance.glow;
   let wetness_scale=1.-f32(instance.refs.x>>24u)/255.;
   v.data=vec4f(f32(instance.refs.x&0x00ffffffu),instance.response.w,wetness_scale,0.);
   v.old=vec4f(0.,0.,0.,1.);
   v.vertex_mask=oe_mask_lane(1.,vec3f(0.));
   v.flow=vec3f(0.);
   v.tangent=tangent;
   v.slab=vec4u(0u);
   v.blend_v=vcol.r;
   v.custom_mat=instance.custom_mat;
   // Not known here. An actor whose decals ask for it takes another way: see
   // local_decals() in visual.rs.
   v.local_p=p;
   v.local_n=n;

   let shaded=shade_vis_surface(v,dx,dy,ds,dt);
   var out:VisPixel;
   out.color=shaded.color;
   out.motion=vec4f(vel,shaded.motion.z,shaded.motion.w);
   out.depth=z;
   /*OE_VIS_SIGNALS*/
   return out;
}
// The opaque scene behind the transparent pass. Only the transparent
// pipelines have this group. Without glass in view its colour is one texel,
// and held equipment gets one texel of depth.
@group(1) @binding(0) var scene_color:texture_2d<f32>;
@group(1) @binding(1) var scene_depth:texture_depth_2d;
@group(1) @binding(2) var scene_filter:sampler;
// What a piece's blend entry holds beside its flag at one: how deep its glass
// is, a quarter for a metre, and from 3/8 on that it is a thin pane.
const PANE_SIDE:f32=.9;
fn glass_entry(y:f32)->f32{return y-select(0.,1.,y>.5);}
fn glass_pane(y:f32)->bool{return glass_entry(y)>=.375;}
fn glass_extent(y:f32)->f32{let e=glass_entry(y);return 4.*(e-select(0.,.375,e>=.375));}
fn scene_z(uv:vec2f)->f32{
    let size=vec2f(textureDimensions(scene_depth));
    return textureLoad(scene_depth,vec2i(clamp(uv*size,vec2f(0.),size-1.)),0);
}
// A bent view from `here` to `uv` that stays in the frame, since nothing is known
// beyond it. The shift takes at most half of the way to the border. So what lies
// behind keeps its order there and is drawn at most twice as wide. A shift that
// ended within a few pixels would fold the image over itself, and one that went up
// to the border would pull its last pixels into long streaks.
fn held_uv(here:vec2f,uv:vec2f)->vec2f{
   let shift=clamp(uv-here,vec2f(-4.),vec2f(4.));
   let room=max(select(here,1.-here,shift>vec2f(0.)),vec2f(.0001));
   let r=sq2(2.*shift/room);
   return here+shift*inverseSqrt(sqrt(1.+r*r));
}
fn sq2(v:vec2f)->vec2f{return v*v;}
// Where the view ray bent into glass and followed for `thickness` metres
// meets the frame.
fn bent_uv(v:Varying,inside:vec3f,eye:vec3f,thickness:f32,here:vec2f)->vec2f{
   let uv=uv_for(f.clip*vec4f(v.p+(inside+eye)*thickness,1.));
   return held_uv(here,uv);
}
// What a glass pixel lets through of the light behind it.
struct Through{
   // The opaque scene along the bent ray, less what the glass absorbs on the
   // way, minus the share of the same scene that the blend keeps.
   light:vec3f,
   // That share: the least of what the three channels keep. The blend scales
   // all channels alike, so blended surfaces farther back stay in place and
   // panes behind each other darken without a channel falling below zero.
   share:f32,
   // How far the glass blurs what is behind it, from 0 to 1, and how many times
   // as far away as the glass that is.
   soft:f32,
   away:f32,
}
// The opaque scene around `uv` under a bell of `sigma` pixels, times `share`,
// from a ring of `n` reads that touch each other. Its alpha is the part of the
// share that found the scene behind the glass at depth `front`.
fn scene_bell(uv:vec2f,sigma:f32,share:f32,n:u32,turn:f32,front:f32)->vec4f{
    let size=vec2f(textureDimensions(scene_color));
    // How wide their ring is in texels, and how wide that makes a texel. Many
    // reads of a finer level are rounder than one of a coarse level, which
    // shows its square texels around anything bright. `own` is how far a level
    // is already spread, squared, in its own texels.
    let ring=select(min(1.35,.25+.17*f32(n)),0.,n==1u);
    let own=clamp(.62*log2(max(sigma,1.))-.68,.1,.98);
    let texel=sigma*inverseSqrt(.3+own+.5*ring*ring);
    let level=clamp(log2(max(texel,1.)),0.,f32(textureNumLevels(scene_color)-1u));
    var sum=vec4f(0.);
    for(var k=0u;k<n;k++){
        let a=TAU*f32(k)/f32(n)+turn;
        let tap=clamp(uv+ring*texel*vec2f(cos(a),sin(a))/size,vec2f(0.),vec2f(1.));
        if scene_z(tap)<=front{sum+=vec4f(textureSampleLevel(scene_color,scene_filter,tap,level).rgb,1.);}
    }
    return sum*(share/f32(n));
}
// How far the scene lies behind the depth `front`, as a share of its distance
// from the eye: the mean within about `reach` pixels of `uv`.
fn scene_beyond(uv:vec2f,reach:f32,front:f32)->f32{
    let level=min(max(1.,log2(max(1.5*reach,1.))),f32(textureNumLevels(scene_color)-1u));
    let z=textureSampleLevel(scene_color,scene_filter,uv,level).a;
    // One over the distance goes straight with the depth.
    let n=camera_near();let span=camera_far()-n;
    return sat(1.-(n+z*span)/(n+front*span));
}
// `extent` is how deep the glass is in metres. Behind a flat face it is a
// sheet that deep, which shifts the image sideways. Behind a curved face it
// is the width of a solid, crossed fully at its middle and not at all at its
// rim. `bump` is the normal that the maps and the code of the material give the
// face: ripples and cast glass bend the image, and the depth goes by the face.
fn refraction(v:Varying,layer:Coating,extent:f32,curved:f32,tint:vec3f,bump:vec3f)->Through{
   let size=vec2f(textureDimensions(scene_color));
   let at=vec2i(v.pos.xy);
   let straight=textureLoad(scene_color,at,0).rgb;
   let eye=normalize(f.eye.xyz-v.p+vec3f(1e-15));
   let n=normalize(v.n+vec3f(1e-15));
   let root=sqrt(layer.reflectance);
   let ior=(1.+root)/max(.01,1.-root);
   let inside=refract(-eye,bump,1./ior);
   let sheet=extent/max(.2,-dot(inside,n));
   let crossing=mix(sheet,extent*dot(n,eye),curved);
   let thickness=clamp(crossing,f.refraction.y,f.refraction.w)*layer.weight;
   let here=v.pos.xy/size;
   let uv=bent_uv(v,inside,eye,thickness,here);
   // Coloured glass absorbs what crosses it. Its colour is what passes
   // a flat piece head on. A slanted path through a flat piece is longer
   // and absorbs more; the rim of a curved piece is thinner and absorbs less.
   let path=select(1.,crossing/max(extent,.0001),extent>.0001);
   let kept=pow(clamp(tint,vec3f(.05),vec3f(.995)),vec3f(mix(.18,.43,layer.weight)*min(path,3.)));
   let share=min(kept.r,min(kept.g,kept.b));
   // Rough glass spreads the ray, and the spread covers more of the frame
   // the farther the scene lies behind the surface.
   // Half of the rays leave two rough faces within a slope. `middle` is where
   // that is, in pixels, first for a scene without end. How far the scene is
   // comes from as wide around as the blur reaches. The depth of the pixel
   // alone would leave outlines of what the glass blurs.
   let grain=sq(layer.rough);
   let widest=.835*grain/(1.+.85*grain*grain)*f.lens.x;
   var middle=widest;
   var beyond=0.;
   if widest>.4{
       for(var k=0;k<3;k++){beyond=scene_beyond(uv,middle,v.pos.z);middle=widest*beyond;}
       middle=min(middle,f.refraction.z*size.y);
   }
   if middle<=.4{
       // A single tap parts colours slightly: red bends least and blue
       // most. Where a channel lands on a surface in front of the glass,
       // that channel keeps the straight view.
       let split=.024*layer.weight*(1.-layer.rough);
       let red=bent_uv(v,refract(-eye,bump,1./max(1.01,ior-split)),eye,thickness,here);
       let blue=bent_uv(v,refract(-eye,bump,1./max(1.01,ior+split)),eye,thickness,here);
       let near=vec3f(scene_z(red),scene_z(uv),scene_z(blue))>vec3f(v.pos.z);
       let found=vec3f(textureSampleLevel(scene_color,scene_filter,red,0.).r,
           textureSampleLevel(scene_color,scene_filter,uv,0.).g,
           textureSampleLevel(scene_color,scene_filter,blue,0.).b);
       return Through(select(found,straight,near)*kept-straight*share,share,0.,1.);
   }
   // Two bells come within 1.2 percent of how the rays spread. Their reads
   // stand still: glass keeps next to no history, so a pattern that turned from
   // pixel to pixel would stay as grain. Reads that land on a surface in front
   // of the glass don't count.
   let reads=u32(f.refraction.x);
   let wide=clamp((5u*reads+7u)/8u,4u,8u);
   let sum=scene_bell(uv,.65*middle,.65,max(1u,reads-wide),.4,v.pos.z)+scene_bell(uv,1.8*middle,.35,wide,3.54,v.pos.z);
   return Through(select(straight,sum.rgb/max(sum.a,.01),sum.a>.01)*kept-straight*share,share,smoothstep(.4,3.,middle),1./max(.002,1.-beyond));
}
// The opaque scene reflected in smooth glass: a march along the
// reflected ray through the scene depth, refined by bisection at the
// first crossing. A ray that only passes behind something thin goes on.
// Alpha is the confidence of the hit. `scale` shortens the
// steps and the depth given to what they meet, so that a lantern close by is
// searched as finely as a window across the room.
fn glass_ssr(origin:vec3f,dir:vec3f,px_pos:vec2f,scale:f32)->vec4f{
    let film=f.aux.x<0.;
    let steps=select(select(24,12,oe_compact()),40,film);
    // Glass keeps next to no history, so noise from pixel to pixel would stay
    // as a screen of dots. A film averages many of these for each frame.
    let phase=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
    let jitter=select(.5,fract(52.9829189*fract(dot(px_pos,vec2f(.06711056,.00583715)))+phase),film);
    var prev_off=0.;
    var offset=select(.10,.05,film)*(.45+.55*jitter);
    let near_z=camera_near();let far_z=camera_far();
    for(var i=0;i<steps;i++){
        let pos=origin+dir*offset*scale;
        let u=f.clip*vec4f(pos,1.);
        let v=uv_for(u);
        if u.w<=max(.12,near_z)||u.w>far_z||any(abs(v-.5)>vec2f(.498)){break;}
        let z=scene_z(v);
        if z>0.{
            let gap=u.w-camera_axial(z);
            let thick=(.14+offset*.22)*scale;
            if gap>=.0&&gap<thick{
                // Where the ray went behind it: right at its surface, or far
                // behind its edge.
                var lo=prev_off;var hi=offset;var hit_uv=v;var best_gap=gap;
                for(var b=0;b<4;b++){
                    let mid=.5*(lo+hi);
                    let mu=f.clip*vec4f(origin+dir*mid*scale,1.);
                    if mu.w<=max(.12,near_z){lo=mid;continue;}
                    let mv=uv_for(mu);
                    let mz=scene_z(mv);
                    let mg=mu.w-camera_axial(mz);
                    if mz>0.&&mg>=.0{hi=mid;hit_uv=mv;best_gap=mg;}else{lo=mid;}
                }
                let fade=sat((.5-max(abs(hit_uv.x-.5),abs(hit_uv.y-.5)))*10.);
                let solid=1.-smoothstep(.4,1.,best_gap/((.04+offset*.05)*scale));
                if solid>0.{return vec4f(textureSampleLevel(scene_color,scene_filter,hit_uv,0.).rgb,fade*solid*.92);}
            }
        }
        prev_off=offset;
        offset=select(offset*1.16+.045,offset*1.09+.03,film);
    }
    return vec4f(0.);
}
// What a surface that lets light through writes.
struct Veiled{
   @location(0) color:vec4f,
   @location(1) motion:vec4f,
   // Its distance in metres, and one. The blend over what lies behind leaves
   // the mean distance times the share of the pixel that all such surfaces
   // hide, and that share. `compose` gives the pixel the air in front of them.
   @location(2) veil:vec4f,
}
// Held equipment draws over the finished picture, which needs no veil.
struct Held{
   @location(0) color:vec4f,
   @location(1) motion:vec4f,
}
@fragment fn transparent(v:Varying)->Veiled{return see_through(v,true);}
// Glass and faded pieces without skin, hair, a relief map, an eye or a coat. The
// material of a game can still give its surface a coat of its own.
@fragment fn transparent_plain(v:Varying)->Veiled{return see_through(v,false);}
@fragment fn transparent_held(v:Varying)->Held{let o=see_through(v,true);return Held(o.color,o.motion);}

// Ordinary built-in surfaces fading in front of an opaque scene never bend
// it. Keep the full material, lights and atmospheric veil while omitting the
// scene-copy reads, glass ray march and refraction state from this pipeline.
@fragment fn transparent_fade(v:Varying)->Veiled{
   let ux=dpdx(v.uv);let uy=dpdy(v.uv);
   let facing=normalize(v.n+vec3f(1e-15));
   let nx=dpdx(facing);let ny=dpdy(facing);let px=dpdx(v.p);let py=dpdy(v.p);
   let lpx=dpdx(v.local_p);let lpy=dpdy(v.local_p);
   // With no cutout and no blend flag the mask is one, the texture
   // cannot reject the fragment and the vertex already carries opacity.
   var coverage=1.;
   if v.dye.w!=0.||v.data.y>.5{
       coverage=model_alpha(v.props.z,v.uv,ux,uy)*oe_mask_alpha(v.vertex_mask);
   }
   on_glass=false;
   let state=eval_surface_material(v,true,false,false,px,py,ux,uy,nx,ny,lpx,lpy);
   let dndu=dpdx(state.n);
   let dndv=dpdy(state.n);
   let spec_var=.25*(dot(dndu,dndu)+dot(dndv,dndv));
   var alpha=sat(v.albedo.a*select(1.,coverage,v.data.y>.5));
   if state.custom_alpha>=0.{alpha=sat(state.custom_alpha);}
   if coverage<v.dye.w||alpha<.005{discard;return Veiled();}
   let out=finish_surface_lighting(v,state,true,false,false,PLAIN_COAT,true,px,py,ux,uy,nx,ny,spec_var);
   return Veiled(vec4f(out.color.rgb,alpha),vec4f(out.motion.xy,.93,alpha),vec4f(length(f.eye.xyz-v.p),1.,0.,alpha));
}
const MOST_BEND=.15; // tangent of the largest angle by which a surface shifts what is behind it
// The scene behind a surface that shifts it by `bend` metres.
fn bent_view(v:Varying,bend:vec2f)->vec3f{
   let size=vec2f(textureDimensions(scene_color));
   let here=v.pos.xy/size;
   // The shift is in metres where the surface is. Close to the lens that would be
   // any angle at all and throw the whole picture about for one frame.
   let turn=bend*v.pos.w;
   let held=turn/sqrt(1.+dot(turn,turn)/(MOST_BEND*MOST_BEND));
   let uv=here+vec2f(held.x,-held.y)*f.lens.x/size;
   let bent=held_uv(here,uv);
   let straight=textureLoad(scene_color,vec2i(v.pos.xy),0).rgb;
   // A surface in front of this one is not behind it.
   return select(textureSampleLevel(scene_color,scene_filter,bent,0.).rgb,straight,scene_z(bent)>v.pos.z);
}
// What a model gives to the material of a surface that brings its own light.
struct Shown{base:vec3f,n:vec3f,uv:vec2f,V:vec3f,dist:f32,rough:f32,metal:f32,ao:f32,veil:f32,wetness:f32}
fn shown_model(v:Varying,facing:vec3f,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f,bend_x:vec3f,bend_y:vec3f)->Shown{
   let away=v.p-f.eye.xyz;let dist=length(away);
   let flags=v.props.x>>8u;
   var o=Shown(v.albedo.rgb,facing,v.uv,-away/max(.001,dist),dist,1.-f32(v.props.x&255u)/255.,f32(v.props.y&255u)/255.,1.,1.,
       select(f.storm.z*v.data.z,v.data.z,(flags&1024u)!=0u));
   vertex_frame=vec4f(0.);
   if abs(v.tangent.w)>.5&&(f.shading.x&SHADE_VERTEX_TANGENTS)!=0u{
       let along=v.tangent.xyz-facing*dot(facing,v.tangent.xyz);
       if dot(along,along)>1e-12{vertex_frame=vec4f(normalize(along),sign(v.tangent.w));}
   }
   if v.props.z>=MODEL_LAYER_END{return o;}
   let slot=v.props.z-64u;
   let detail=surface_detail(slot,Coating(0u,0.,0.,.04),v.uv,facing,o.V,dx,dy,ds,dt,bend_x,bend_y,v.pos.w,flags&255u,(flags&2048u)!=0u,v.p,v.blend_v,v.slab.z,(v.props.x&REAL_RELIEF)!=0u);
   o.ao=detail.occlusion;o.uv=detail.uv;
   if surfaces.layer[slot].x<=0.{return o;}
   let sample=baked_grad(slot,o.uv,ds,dt);
   o.veil=sample.alpha;o.base*=sample.base;
   var bump=sample.detail;
   if (flags&256u)==0u{o.rough*=sample.roughness;}
   if (flags&512u)==0u{o.metal*=sample.metal;}
   if detail.blend>0.{
       let over=baked_grad(detail.layer,o.uv,ds,dt);
       o.base=mix(o.base,over.base,detail.blend);
       bump=mix(bump,over.detail,detail.blend);
       o.rough=mix(o.rough,over.roughness,detail.blend);
       o.metal=mix(o.metal,over.metal,detail.blend);
   }
   o.n=cotangent(o.n,bump,dx,dy,ds,dt);
   if (u32(surfaces.layer[slot].z)&2u)!=0u{
       // Foliage, as in eval_surface_material.
       let n=normalize(mix(v.n,o.n,.58)+vec3f(0.,.0001,0.));
       o.n=select(n,-n,dot(n,o.V)<0.);
       o.metal=0.;o.rough=max(.51,o.rough);
       let lod=clamp(log2(max(.0001,dist*31./f.lens.x)),.0,7.);
       let fleck=detail_tex(v.p.xz*.32+v.p.y*.087-fract(f.origin.xz*.32+f.origin.y*.087),lod+.9);
       o.base*=.72+.36*fleck.b+.22*fleck.a;
   }
   return o;
}
// See-through surfaces that bring their own light, such as smoke and fire, lie over
// each other more than any others. So their programs end here and leave out all that a
// lit surface or glass needs: the less one has to keep at hand, the more pixels the
// graphics card works on at once. `light` and `alpha` come from the material.
fn shining(v:Varying,shown:Shown,n:vec3f,light:vec3f,alpha:f32,ao:f32,coverage:f32,bend:vec2f,ds:vec2f,dt:vec2f)->Veiled{
   let bends=any(bend!=vec2f(0.))&&f.refraction.x>0.&&f.settings.z==0u&&textureDimensions(scene_color).x>1u;
   if coverage<v.dye.w||(alpha<.005&&!bends){discard;return Veiled();}
   let glow=model_glow(v,true,vec3f(1.),ds,dt).light;
   var c=unlit_light(v.p,shown.V,shown.dist,v.pos.w,n,vec3f(0.),glow+light,1.,0.,ao,(v.custom_mat.z&NO_FOG)!=0u);
   var blend=alpha;
   if bends{
       blend=1.;
       c=clamp(c*alpha+bent_view(v,bend)*(1.-alpha),vec3f(0.),vec3f(65504.));
   }
   return Veiled(vec4f(c,blend),vec4f(v.pos.xy/f.screen.xy-uv_for(v.old),.93,alpha),vec4f(shown.dist,1.,0.,alpha));
}
// `any_kind` is a constant like those of shade_surface().
fn see_through(v:Varying,any_kind:bool)->Veiled{
   let ux=dpdx(v.uv);let uy=dpdy(v.uv);
   let span=max(length(ux),length(uy));
   // Whether the interpolated surface curves, for refraction through
   // glass. Vertex normals are too coarse to size a solid from, so the
   // curvature in 1/m only tells a flat face from a round one.
   let facing=normalize(v.n+vec3f(1e-15));
   let nx=dpdx(facing);let ny=dpdy(facing);let px=dpdx(v.p);let py=dpdy(v.p);
   let lpx=dpdx(v.local_p);let lpy=dpdy(v.local_p);
   let curved=smoothstep(.05,.4,sqrt((dot(nx,nx)+dot(ny,ny))/max(dot(px,px)+dot(py,py),1e-12)));
   // A closed piece of glass comes twice, first with the faces that look away
   // from the eye and then with those over them.
   let faces=v.custom_mat.z&(FAR_FACES|NEAR_FACES);
   let skip_face=faces!=0u&&(dot(facing,f.eye.xyz-v.p)>0.)!=(faces==NEAR_FACES);
   if skip_face{discard;}
   // Both broad sides of a thin pane get the same light, since the normal of
   // the far one is turned to the eye. Where the view passes through both, the
   // near one draws both. Where it passes the rim, each side draws itself.
   var thin=oe_has(oe_lit)&&glass_pane(v.data.y);
   var skip_pane=false;
   if thin{
       let away=v.p-f.eye.xyz;
       let far_side=dot(away,v.n)>0.;
       // The step along the view to the plane of the other side, and how far
       // that is across the pane in pixels.
       let step=away*(glass_extent(v.data.y)*length(v.n)/max(abs(dot(away,v.n)),1e-9))*select(1.,-1.,far_side);
       let plane=cross(px,py);let area=max(dot(plane,plane),1e-30);
       let other=v.uv+ux*(dot(cross(step,py),plane)/area)+uy*(dot(cross(px,step),plane)/area);
       thin=all(abs(other)<vec2f(1.));
       skip_pane=thin&&far_side;
       if skip_pane{discard;}
   }
   let coverage=model_alpha(v.props.z,v.uv,ux,uy)*oe_mask_alpha(v.vertex_mask);
   /*OE_CUSTOM_BLEND_MASK*/
   /*OE_CUSTOM_MATERIAL_SCENE_GAP*/
   /*OE_CUSTOM_MATERIAL_UNLIT*/
   let lit=oe_has(oe_lit);
   on_glass=lit&&coating(v.props.w).family==2u;
   let state=eval_surface_material(v,true,any_kind&&lit,any_kind,px,py,ux,uy,nx,ny,lpx,lpy);
   // How far a programmable surface shifts the scene behind it, in metres
   // to the right and up in the view.
   var bend=vec2f(0.);
   /*OE_CUSTOM_MATERIAL_SCENE_BEND*/
   let bends=any(bend!=vec2f(0.))&&f.refraction.x>0.&&f.settings.z==0u&&textureDimensions(scene_color).x>1u;
   let dndu=dpdx(state.n);
   let dndv=dpdy(state.n);
   let spec_var=.25*(dot(dndu,dndu)+dot(dndv,dndv));
   // A discarded fragment can continue executing as a helper. Keep its
   // contribution to the normal derivatives, then leave before lighting,
   // mesh tracing and refraction. Coverage accounts for the back of glass.
   if skip_face||skip_pane{return Veiled();}
   // What brings its light with it is no pane of glass.
   let layer=coating(select(0u,v.props.w,lit));
   var alpha=sat(v.albedo.a*select(1.,coverage,v.data.y>.5));
   if state.custom_alpha>=0.{alpha=sat(state.custom_alpha);}
   var pane=1.;
   // Light leaves a piece of glass through its other side. What is not clear in
   // it has caught its light and held back the scene on the way in, so that
   // side only reflects.
   var other_alpha=alpha;
   var back_side=false;
   if layer.family==2u{
       let eye=normalize(f.eye.xyz-v.p+vec3f(1e-15));
       let nov=abs(dot(facing,eye));
       pane=pane_alpha(layer,nov);
       let open=alpha;
       alpha*=pane;
       other_alpha=alpha;
       if f.settings.z==0u{
           other_alpha=open*pane_alpha(Coating(2u,1.,layer.rough,layer.reflectance),nov);
           back_side=!thin&&glass_extent(v.data.y)>0.&&dot(facing,f.eye.xyz-v.p)<=0.;
       }
   }
   if coverage<v.dye.w||(select(alpha,other_alpha,back_side)<.005&&!bends){discard;return Veiled();}
   var out=finish_surface_lighting(v,state,true,any_kind&&lit,any_kind,any_kind||PLAIN_COAT,true,px,py,ux,uy,nx,ny,spec_var);
   var other_light=out.color.rgb;
   if layer.family==2u&&f.settings.z==0u{
       other_light=max(vec3f(0.),other_light-pane_body)*(alpha/max(other_alpha,1e-6));
       if back_side{
           alpha=other_alpha;
           out.color=vec4f(other_light,out.color.a);
       }
   }
   // Only the face toward the eye bends the view. The far side of a solid
   // would add the same difference a second time. Debug views show the
   // surface alone.
   let toward=f.eye.xyz-v.p;
   var blend=alpha;
   var soft=0.;
   var away=1.;
   // How deep the glass is in metres.
   let extent=glass_extent(v.data.y);
   let refracts=layer.family==2u&&f.refraction.x>0.&&f.settings.z==0u&&(v.custom_mat.z&STRAIGHT_GLASS)==0u;
   let near=thin||dot(facing,toward)>0.;
   // The light of the far side, and how much of the scene it hides.
   let back=other_light*other_alpha;
   let closed=extent>0.;
   let hides=select(alpha,other_alpha,closed);
   if refracts&&!near{
       // The near side of a closed piece takes the scene straight behind it
       // away in full. What the far side has hidden of it by then would be
       // missing, a dark ghost of anything bright. So the far side adds its
       // light and hides next to nothing. The near side then also takes the
       // share off this light that it takes off the scene for this side.
       blend=hides*select(1.,.01,closed);
       let ahead=select(1.,1./max(.2,1.-hides),closed);
       out.color=vec4f(out.color.rgb*(alpha/blend*ahead),out.color.a);
   }
   if refracts&&near{
       // Smooth glass reflects the opaque scene where a march along the
       // reflected ray finds it, in place of part of its lit surface.
       // shade_surface divided the reflection by the pane's share, so the
       // hit is divided the same way.
       let dist=length(toward);
       let V=toward/max(dist,.001);
       // The normal of the material, held on the side of the eye.
       let leaning=normalize(state.n+facing*max(0.,.02-dot(state.n,V))/max(.05,dot(facing,V)));
       let bump=select(facing,leaning,dot(state.n,facing)>0.);
       let nv=sat(dot(bump,V));
       if layer.rough<.35&&dist<64.{
           let mirrored=reflect(-V,bump);
           let ahead=smoothstep(-.15,.35,dot(mirrored,-V));
           if ahead>.01{
               // Steps follow the height of what the lens shows at that
               // distance: a long lens sees a lantern far away as large as a
               // wide one sees it close by.
               let scale=clamp(.27*dist*f.screen.y/f.lens.x,.02,1.);
               let hit=glass_ssr(v.p+facing*.035*scale,mirrored,v.pos.xy,scale);
               if hit.a>0.{
                   let fresnel=layer.reflectance+(1.-layer.reflectance)*pow(1.-nv,5.);
                   let share=hit.a*ahead*(1.-smoothstep(.08,.35,layer.rough))*(1.-smoothstep(44.,64.,dist))*.85;
                   out.color=vec4f(mix(out.color.rgb,hit.rgb*fresnel/max(.035,pane),share),out.color.a);
               }
           }
       }
       var tint=v.albedo.rgb;
       if v.props.z>=64u&&v.props.z<MODEL_LAYER_END&&loaded(v.props.z-64u){tint*=baked(v.props.z-64u,v.uv,span).base;}
       let through=refraction(v,layer,extent,curved,tint,bump);
       soft=through.soft;
       away=through.away;
       // The blend multiplies by its alpha and adds the rest of what is
       // behind, so divide by it first.
       blend=1.-(1.-alpha)*through.share;
       // What the far side holds back is the bent and blurred scene, so this
       // side takes it away. Out of the straight one it would leave a sharp
       // outline.
       let beyond=select(0.,hides,closed);
       var light=out.color.rgb*alpha+through.light*(1.-alpha)*(1.-beyond);
       // The far side draws first, and the near one lets this much through.
       if thin{light+=(1.-blend)*back;}
       blend=1.-(1.-blend)*(1.-beyond);
       light/=max(blend,.02);
       out.color=vec4f(clamp(light,vec3f(-65504.),vec3f(65504.)),out.color.a);
   }
   if bends&&layer.family!=2u{
       let found=bent_view(v,bend);
       // The copy was taken right before this surface and holds the smoke and
       // glass behind it. The shifted view replaces the picture. A difference
       // from the straight view would show as a ghost where two sides of one
       // surface lie over each other, since both read the same copy.
       blend=1.;
       let light=out.color.rgb*alpha+found*(1.-alpha);
       out.color=vec4f(clamp(light,vec3f(0.),vec3f(65504.)),out.color.a);
   }
   var cover=alpha;
   if thin{
       cover=1.-(1.-alpha)*(1.-other_alpha);
       if !refracts{
           blend=cover;
           out.color=vec4f((out.color.rgb*alpha+(1.-alpha)*back)/max(cover,1e-6),out.color.a);
       }
   }
   // `compose` adds the finest shade, bounced light and mirror images of the
   // surface behind. Glass that blurs that surface hides them, or they would
   // show its outline. Beyond the glass the air reaches to the blurred scene.
   if soft>0.&&scene_z(v.pos.xy/vec2f(textureDimensions(scene_depth)))<=0.{soft=0.;}
   let hidden=mix(cover,1.,soft);
   let mean=length(toward)*mix(1.,away,soft*(1.-cover)/max(hidden,1e-6));
   return Veiled(vec4f(out.color.rgb,blend),vec4f(out.motion.xy,.93,cover),vec4f(mean,1.,0.,hidden));
}
fn scene_sun(p:vec3f)->vec3f{return sunlight()*cloud_shadow(p);}
fn painted_sky(d:vec3f)->vec3f{
   if f.sky.x>1.5{return panorama_lookup(d,0.,1./f32(textureDimensions(sky_image,0).x));}
   if f.sky.x>.5{return f.zenith.xyz;}
   var sky=integrated_sky(d);
   let aa=.61/max(1.,f.lens.x);
   let r=.00465;
   // Angular source disks. Clip the display radiance of the sun (never
   // its incident energy) to keep subpixel highlights stable under TAA.
   if f.solar.w>0.&&dot(f.sun.xyz,f.solar.xyz)>.999{
       let disk=1.-smoothstep(r-aa,r+aa,length(d-f.solar.xyz));
       sky+=min(f.direct.rgb*24.,vec3f(160.))*disk;
   }
   if f.lunar.y> -r&&dot(d,f.lunar.xyz)>.9998&&f.lunar.w>.0001{
       let t=(d-f.lunar.xyz)/r;
       let normal=t-f.lunar.xyz*sqrt(sat(1.-dot(t,t)));
       let reflected=max(0.,dot(normal,f.solar.xyz));
       let disk=1.-smoothstep(1.-aa/r,1.+aa/r,length(t));
       let power=select(vec3f(.32),min(vec3f(4.),f.direct.rgb*34./max(.12,f.lunar.w)),dot(f.sun.xyz,f.lunar.xyz)>.999);
       sky+=disk*reflected*power;
   }
   return sky;
}
@fragment fn sky(v:Quad)->Pixel{
   let d=normalize(camera_ray(v.uv));
   let c=painted_sky(d);
   let sky_dist=select(480.,camera_far(),camera_far()>490.);
   var o:Pixel;
   o.color=vec4f(select(c,vec3f(0.),f.settings.z>0u&&f.settings.z!=13u),1.);
   o.motion=vec4f(v.uv-uv_for(f.previous*vec4f(f.eye.xyz+d*sky_dist,1.)),.236,0.);
   return o;
}
