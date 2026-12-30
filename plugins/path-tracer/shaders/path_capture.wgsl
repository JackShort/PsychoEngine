// The path tracer's copy of the committed frame's triangles. Linked after
// main.wgsl, whose vertex functions it calls as they are, so skinning,
// morphs, streams, wind and bend volumes match the raster picture exactly.
// path_tracer.rs lists the triangles in chunks of one placement each.
// Positions go back to the CPU for the hierarchy; everything the material
// code interpolates stays on the GPU. Match path_surface.wgsl.
// They stand at the end of pt_out: the parameters of a material that moves
// vertices take the last storage buffer that WebGPU promises a stage.
struct PathChunk{
    first:u32,     // first index
    triangles:u32, // at most 64
    placement:u32, // model instance or prop placement
    out:u32,       // first triangle written
    page:u32,      // where a page of packed triangles starts, plus one; first counts from there
}
@group(1) @binding(0) var<storage,read> pt_vertices:array<u32>;
@group(1) @binding(1) var<storage,read> pt_indices:array<u32>;
// Ten words a triangle: three positions and the packed flat properties.
@group(1) @binding(3) var<storage,read_write> pt_points:array<u32>;
// PT_TRIANGLE words a triangle, then the flat rows of placements and the chunks.
@group(1) @binding(4) var<storage,read_write> pt_out:array<u32>;
struct PathProp{model:mat4x4f,info:vec4f}
@group(1) @binding(5) var<storage,read> pt_props:array<PathProp>;
// phase: what makes a place in the frame one of the world. own: the first word
// of the corners in the actors' own space, or 0 while no decal asks for them.
// list: the first word of this pass's chunks.
struct PathCapture{chunks:u32,rows:u32,phase:vec2f,own:u32,list:u32}
@group(1) @binding(6) var<uniform> pt_capture:PathCapture;
const PT_VERTEX:u32=9u;
const PT_TRIANGLE:u32=29u;
const PT_OWN:u32=4u; // words of a corner in its actor's own space
const PT_INLINE:u32=0x80000000u;
const PT_FIELD:u32=0x40000000u; // from the streamed field: the low bits say what of it
fn pt_oct(v:vec3f)->vec2f{
    let s=abs(v.x)+abs(v.y)+abs(v.z);
    if s<1e-20{return vec2f(0.);}
    let p=v.xy/s;
    if v.z>=0.{return p;}
    return (1.-abs(p.yx))*select(vec2f(-1.),vec2f(1.),p>=vec2f(0.));
}
fn pt_oct15(v:vec3f,w:f32)->u32{
    let q=vec2u(round((pt_oct(v)*.5+.5)*32767.));
    return q.x|(q.y<<15u)|(u32(round(clamp(w,-1.,1.))+1.)<<30u);
}
fn pt_write(o:Varying,tri:u32,corner:u32,skin:bool){
    let p=tri*10u+corner*3u;
    pt_points[p]=bitcast<u32>(o.p.x);
    pt_points[p+1u]=bitcast<u32>(o.p.y);
    pt_points[p+2u]=bitcast<u32>(o.p.z);
    let a=tri*PT_TRIANGLE+corner*PT_VERTEX;
    pt_out[a]=pack2x16snorm(pt_oct(o.n));
    pt_out[a+1u]=bitcast<u32>(o.uv.x);
    pt_out[a+2u]=bitcast<u32>(o.uv.y);
    pt_out[a+3u]=pack2x16float(o.albedo.xy);
    pt_out[a+4u]=pack2x16float(o.albedo.zw);
    pt_out[a+5u]=pack2x16float(vec2f(oe_mask_alpha(o.vertex_mask),o.blend_v));
    let tangent=o.tangent.xyz;
    pt_out[a+6u]=pt_oct15(tangent,select(0.,sign(o.tangent.w),abs(o.tangent.w)>.5));
    if skin{
        // Thickness in metres, then the wrinkle weights as they came.
        pt_out[a+7u]=bitcast<u32>(o.flow.x);
        pt_out[a+8u]=u32(o.flow.y)|(u32(o.flow.z)<<16u);
    }else{
        pt_out[a+7u]=pack2x16snorm(pt_oct(o.flow));
        pt_out[a+8u]=bitcast<u32>(length(o.flow));
    }
    if pt_capture.own!=0u{
        let b=pt_capture.own+(tri*3u+corner)*PT_OWN;
        pt_out[b]=bitcast<u32>(o.local_p.x);
        pt_out[b+1u]=bitcast<u32>(o.local_p.y);
        pt_out[b+2u]=bitcast<u32>(o.local_p.z);
        pt_out[b+3u]=pack2x16snorm(pt_oct(o.local_n));
    }
}
fn pt_flat(tri:u32,row:u32,props:u32){
    pt_points[tri*10u+9u]=props;
    pt_out[tri*PT_TRIANGLE+27u]=row;
    pt_out[tri*PT_TRIANGLE+28u]=props;
}
fn pt_row(o:Varying,row:u32){
    let a=pt_capture.rows+row*20u;
    pt_out[a]=o.props.x;pt_out[a+1u]=o.props.y;pt_out[a+2u]=o.props.z;pt_out[a+3u]=o.props.w;
    let dye=bitcast<vec4u>(o.dye);let data=bitcast<vec4u>(o.data);
    pt_out[a+4u]=dye.x;pt_out[a+5u]=dye.y;pt_out[a+6u]=dye.z;pt_out[a+7u]=dye.w;
    pt_out[a+8u]=data.x;pt_out[a+9u]=data.y;pt_out[a+10u]=data.z;pt_out[a+11u]=data.w;
    pt_out[a+12u]=o.slab.x;pt_out[a+13u]=o.slab.y;pt_out[a+14u]=o.slab.z;pt_out[a+15u]=o.slab.w;
    pt_out[a+16u]=o.custom_mat.x;pt_out[a+17u]=o.custom_mat.y;pt_out[a+18u]=o.custom_mat.z;pt_out[a+19u]=o.custom_mat.w;
}
fn pt_chunk(group:vec3u)->u32{return group.x+group.y*65535u;}
fn pt_chunk_at(c:u32)->PathChunk{
    let a=pt_capture.list+c*5u;
    return PathChunk(pt_out[a],pt_out[a+1u],pt_out[a+2u],pt_out[a+3u],pt_out[a+4u]);
}
// The number that a draw would give the vertex stage. Match pack_cut in
// refinement.wgsl: the vertex group of every 256 triangles of a page stands
// before them, last first.
fn pt_model_corner(chunk:PathChunk,lane:u32,k:u32)->u32{
    let at=chunk.first+lane*3u+k;
    if chunk.page==0u{return pt_indices[at];}
    let t=at/3u;
    let local=(pt_indices[chunk.page-1u+t]>>(k*10u))&1023u;
    return (pt_indices[chunk.page-2u-(t>>8u)]<<10u)|local;
}
fn pt_scene_vertex(i:u32)->Vertex{
    let a=i*8u;
    var v:Vertex;
    v.pos=vec3f(bitcast<f32>(pt_vertices[a]),bitcast<f32>(pt_vertices[a+1u]),bitcast<f32>(pt_vertices[a+2u]));
    v.norm=unpack4x8snorm(pt_vertices[a+3u]);
    v.color=unpack4x8unorm(pt_vertices[a+4u]);
    v.props=unpack4xU8(pt_vertices[a+5u]);
    v.uv=unpack2x16unorm(pt_vertices[a+6u]);
    v.tag=pt_vertices[a+7u];
    return v;
}
fn pt_pack_props(p:vec4u)->u32{return (p.x&255u)|((p.y&255u)<<8u)|((p.z&255u)<<16u)|((p.w&255u)<<24u);}
@compute @workgroup_size(64)
fn capture_models(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) lane:u32){
    let c=pt_chunk(group);
    if c>=pt_capture.chunks{return;}
    let chunk=pt_chunk_at(c);
    if lane>=chunk.triangles{return;}
    let tri=chunk.out+lane;
    let skin=coating(model_instances[chunk.placement].refs.z).family==3u;
    var o:Varying;
    for(var k=0u;k<3u;k++){
        o=visual(chunk.placement,pt_model_corner(chunk,lane,k));
        pt_write(o,tri,k,skin);
    }
    pt_flat(tri,chunk.placement,o.props.z);
    if lane==0u{pt_row(o,chunk.placement);}
}
@compute @workgroup_size(64)
fn capture_props(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) lane:u32){
    let c=pt_chunk(group);
    if c>=pt_capture.chunks{return;}
    let chunk=pt_chunk_at(c);
    if lane>=chunk.triangles{return;}
    let tri=chunk.out+lane;
    let at=pt_props[chunk.placement];
    let obj=Object(at.model[0],at.model[1],at.model[2],at.model[3],at.info);
    var first:Varying;
    for(var k=0u;k<3u;k++){
        let o=scenery(pt_scene_vertex(pt_indices[chunk.first+lane*3u+k]),obj);
        if k==0u{first=o;}
        pt_write(o,tri,k,false);
    }
    // The raster's flat values are the first vertex's.
    pt_flat(tri,PT_INLINE|(u32(max(0.,first.data.x))&0xffffffu),pt_pack_props(first.props));
}

// ---- Streamed ground, and the shapes and plants that stand on it ----
// The vertex stages of far_field.wgsl, which has a frame of its own.
@group(1) @binding(7) var<storage,read> pt_copies:array<mat4x4f>;
fn pt_field_vector(at:u32)->vec3f{
    return vec3f(bitcast<f32>(pt_vertices[at]),bitcast<f32>(pt_vertices[at+1u]),bitcast<f32>(pt_vertices[at+2u]));
}
fn pt_field_color(c:vec3f)->vec3f{return pow(max(c,vec3f(0.)),vec3f(2.2));}
fn pt_field_turn(q:vec4f,v:vec3f)->vec3f{
    let t=2.*cross(q.xyz,v);
    return v+q.w*t+cross(q.xyz,t);
}
@compute @workgroup_size(64)
fn capture_ground(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) lane:u32){
    let c=pt_chunk(group);
    if c>=pt_capture.chunks{return;}
    let chunk=pt_chunk_at(c);
    if lane>=chunk.triangles{return;}
    let tri=chunk.out+lane;
    for(var k=0u;k<3u;k++){
        let a=pt_indices[chunk.first+lane*3u+k]*6u;
        var o:Varying;
        let n=unpack4x8snorm(pt_vertices[a+4u]);
        let color=unpack4x8unorm(pt_vertices[a+3u]);
        o.p=pt_field_vector(a);
        o.n=n.xyz;
        o.albedo=vec4f(pt_field_color(color.rgb),1.);
        o.vertex_mask=oe_mask_lane(n.w,vec3f(0.)); // how far the ground bulges
        // Metres below the edge that a skirt hangs from: grid() in far_field.rs
        // tells the foot of one by its alpha.
        o.blend_v=(1.-color.a)*(3.*255./55.);
        pt_write(o,tri,k,false);
    }
    pt_flat(tri,PT_INLINE|PT_FIELD,0u);
}
// Closed surfaces that plugins give: TracedMesh in plugin.rs says how.
@compute @workgroup_size(64)
fn capture_given(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) lane:u32){
    let c=pt_chunk(group);
    if c>=pt_capture.chunks{return;}
    let chunk=pt_chunk_at(c);
    if lane>=chunk.triangles{return;}
    let tri=chunk.out+lane;
    for(var k=0u;k<3u;k++){
        let a=(chunk.first+lane*3u+k)*12u;
        var o:Varying;
        o.p=pt_field_vector(a);
        o.n=pt_field_vector(a+4u);
        o.uv=vec2f(bitcast<f32>(pt_vertices[a+3u]),bitcast<f32>(pt_vertices[a+7u]));
        o.albedo=vec4f(pt_field_vector(a+8u),bitcast<f32>(pt_vertices[a+11u]));
        pt_write(o,tri,k,false);
    }
    pt_flat(tri,PT_INLINE|PT_FIELD|4u,0u);
}
@compute @workgroup_size(64)
fn capture_copies(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) lane:u32){
    let c=pt_chunk(group);
    if c>=pt_capture.chunks{return;}
    let chunk=pt_chunk_at(c);
    if lane>=chunk.triangles{return;}
    let tri=chunk.out+lane;
    let copy=pt_copies[chunk.placement];
    let centre=copy[0];let half=copy[2];let finish=copy[3];
    let bits=u32(half.w);
    let color=pt_field_color(vec3f(f32((bits>>16u)&255u),f32((bits>>8u)&255u),f32(bits&255u))/255.);
    let plant=centre.w>1.5;
    for(var k=0u;k<3u;k++){
        let a=pt_indices[chunk.first+lane*3u+k]*6u;
        let p=pt_field_vector(a);
        var local=p*half.xyz;
        var tip=0.;
        if plant{
            tip=clamp(p.y,0.,1.);
            let at=centre.xz+pt_capture.phase;
            let phase=at.x*.5399612+at.y*(.5399612*.75)+f.eye.w*2.15;
            local.x+=sin(phase)*.09*tip*tip;
            local.z+=cos(phase*.85)*.06*tip*tip;
        }
        var o:Varying;
        o.p=centre.xyz+pt_field_turn(copy[1],local);
        if plant{o.p=foliage_press(o.p,tip*tip,0u,f.bend.x);}
        o.n=pt_field_turn(copy[1],normalize(pt_field_vector(a+3u)/max(half.xyz,vec3f(.001))));
        o.albedo=vec4f(color,abs(finish.w));
        o.vertex_mask=oe_mask_lane(tip,vec3f(0.));
        o.blend_v=max(finish.z,0.); // how strongly it glows
        pt_write(o,tri,k,false);
    }
    pt_flat(tri,PT_INLINE|PT_FIELD|(u32(centre.w)+1u),pack4x8unorm(vec4f(finish.xy,0.,0.)));
}
