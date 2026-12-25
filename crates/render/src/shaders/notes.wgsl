// Geometry that draws once. While it writes the depth, it notes for each pixel
// which triangle of which object is there. A pass over the screen then works
// out the surface of every pixel from its note, so that nothing hidden costs a
// material, and a triangle smaller than a pixel costs one pixel and not four.
//
// Linked after `custom_gbuf.wgsl`, whose vertex stage it calls for the three
// corners. What moves or bends a vertex there therefore holds here too. See
// notes.rs, which also writes the copies of `told_surface` that end in here.
@group(1) @binding(0) var notes:texture_2d<u32>;
@group(1) @binding(1) var noted_depth:texture_depth_2d;
// Per object: where its indices start, or with the top bit the placement whose
// cut draws it.
@group(1) @binding(2) var<storage,read> note_starts:array<u32>;
@group(1) @binding(3) var<storage,read> note_indices:array<u32>;
// The cut that the depth pass drew: its indices and the draws they belong to.
@group(1) @binding(4) var<storage,read> note_cut:array<u32>;
@group(1) @binding(5) var<storage,read> note_draws:array<array<u32,5>>;
const NOTE_CUT=0x80000000u;
// A note is the object plus one, the material above it, in the top bit whether
// it is a `plain_model`, and the triangle. Match notes.rs.
const NOTE_OBJECT_BITS=22u;
const NOTE_OBJECT=0x003fffffu;

struct NotePoint{
    @invariant @builtin(position) pos:vec4f,
    @location(0) @interpolate(flat) note:u32,
}
@vertex fn visual_note(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->NotePoint{
    let told=(model_instances[inst].custom_mat.x<<NOTE_OBJECT_BITS)|select(0u,0x80000000u,plain_model(model_instances[inst]));
    return NotePoint(visual_depth(inst,corner).pos,(inst+1u)|told);
}
@fragment fn note(at:NotePoint,@builtin(primitive_index) triangle:u32)->@location(0) vec2u{
    return vec2u(at.note,triangle);
}

// Covers the screen at the depth of one material, which `sort_notes` has given
// every pixel that shows it. The plain models of a material come 512 further.
@vertex fn screen_note(@builtin(vertex_index) i:u32,@builtin(instance_index) master:u32)->@builtin(position) vec4f{
    let at=vec2f(f32((i<<1u)&2u),f32(i&2u))*2.-1.;
    return vec4f(at,f32(master)/1024.,1.);
}

fn note_corners(object:u32,triangle:u32)->vec3u{
    let start=note_starts[object];
    let at=triangle*3u;
    if (start&NOTE_CUT)!=0u{
        let first=note_draws[start&~NOTE_CUT][2]+at;
        return vec3u(note_cut[first],note_cut[first+1u],note_cut[first+2u]);
    }
    return vec3u(note_indices[start+at],note_indices[start+at+1u],note_indices[start+at+2u]);
}

fn note_cross(a:vec2f,b:vec2f)->f32{return a.x*b.y-a.y*b.x;}
// The share of each corner at a place on the screen, given the corners seen
// from there: clip position less place times w. This is the area each corner
// spans with the eye's ray, so it also holds for corners behind the eye, and
// small triangles far away keep their digits.
fn note_shares(a:vec2f,b:vec2f,c:vec2f)->vec3f{
    let s=vec3f(note_cross(b,c),note_cross(c,a),note_cross(a,b));
    let sum=s.x+s.y+s.z;
    return select(s/sum,vec3f(1./3.),sum==0.);
}
fn note_mix2(s:vec3f,a:vec2f,b:vec2f,c:vec2f)->vec2f{return a+(b-a)*s.y+(c-a)*s.z;}
fn note_mix3(s:vec3f,a:vec3f,b:vec3f,c:vec3f)->vec3f{return a+(b-a)*s.y+(c-a)*s.z;}
fn note_mix4(s:vec3f,a:vec4f,b:vec4f,c:vec4f)->vec4f{return a+(b-a)*s.y+(c-a)*s.z;}
// What the rasterizer hands the fragment stage for these shares.
fn note_varying(s:vec3f,pos:vec4f,a:Varying,b:Varying,c:Varying)->Varying{
    var v=a;
    v.pos=pos;
    v.p=note_mix3(s,a.p,b.p,c.p);
    v.n=note_mix3(s,a.n,b.n,c.n);
    v.albedo=note_mix4(s,a.albedo,b.albedo,c.albedo);
    v.uv=note_mix2(s,a.uv,b.uv,c.uv);
    v.old=note_mix4(s,a.old,b.old,c.old);
    v.vertex_mask=a.vertex_mask+(b.vertex_mask-a.vertex_mask)*s.y+(c.vertex_mask-a.vertex_mask)*s.z;
    v.flow=note_mix3(s,a.flow,b.flow,c.flow);
    v.tangent=note_mix4(s,a.tangent,b.tangent,c.tangent);
    v.blend_v=a.blend_v+(b.blend_v-a.blend_v)*s.y+(c.blend_v-a.blend_v)*s.z;
    v.local_p=note_mix3(s,a.local_p,b.local_p,c.local_p);
    v.local_n=note_mix3(s,a.local_n,b.local_n,c.local_n);
    return v;
}

struct NotedOut{
    @location(0) gbuf0:vec4u,
    @location(1) gbuf1:vec4u,
    /*OE_NOTE_FIELDS*/
}
@fragment fn custom_gbuf_noted(@builtin(position) at:vec4f)->NotedOut{
    let px=vec2i(at.xy);
    let note=textureLoad(notes,px,0).xy;
    // A pixel beside the material's edge runs along for its neighbour, and may
    // show nothing at all.
    let object=max(note.x&NOTE_OBJECT,1u)-1u;
    let k=note_corners(object,note.y);
    let a=visual(object,k.x);let b=visual(object,k.y);let c=visual(object,k.z);
    let ndc=vec2f(at.x/f.screen.x*2.-1.,1.-at.y/f.screen.y*2.);
    let qa=a.pos.xy-ndc*a.pos.w;let qb=b.pos.xy-ndc*b.pos.w;let qc=c.pos.xy-ndc*c.pos.w;
    // The other pixels of the block of two by two, on the plane of this triangle.
    note_side=vec2f(1.)-2.*vec2f(px&vec2i(1));
    let hx=vec2f(note_side.x*2./f.screen.x,0.);let hy=vec2f(0.,-note_side.y*2./f.screen.y);
    let s=note_shares(qa,qb,qc);
    let sx=note_shares(qa-hx*a.pos.w,qb-hx*b.pos.w,qc-hx*c.pos.w);
    let sy=note_shares(qa-hy*a.pos.w,qb-hy*b.pos.w,qc-hy*c.pos.w);
    let w=vec3f(a.pos.w,b.pos.w,c.pos.w);
    let pos=vec4f(at.xy,textureLoad(noted_depth,px,0),1./dot(s,w));
    let v=note_varying(s,pos,a,b,c);
    let vx=note_varying(sx,pos,a,b,c);
    let vy=note_varying(sy,pos,a,b,c);
    let by=Slopes((vx.p-v.p)*note_side.x,(vy.p-v.p)*note_side.y,(vx.uv-v.uv)*note_side.x,(vy.uv-v.uv)*note_side.y,
        (vx.local_p-v.local_p)*note_side.x,(vy.local_p-v.local_p)*note_side.y);
    // The material runs for both neighbours up to where it speaks, which
    // leaves what it takes a slope of. Of such a run only that remains once compiled.
    told_surface_x(0u,vx,by);
    told_surface_y(0u,vy,by);
    let t=told_surface_noted(0u,v,by);
    // How rough the normals make a pixel comes from the pixels beside it where
    // the surface goes on there, and else from the bend of the triangle.
    let off_x=dpdxFine(v.p)-by.dx;let off_y=dpdyFine(v.p)-by.dy;
    let on_x=dpdxFine(f32(object))==0.&&dot(off_x,off_x)<=.0625*dot(by.dx,by.dx);
    let on_y=dpdyFine(f32(object))==0.&&dot(off_y,off_y)<=.0625*dot(by.dy,by.dy);
    let n0=normalize(v.n+vec3f(1e-15));
    let dndu=select((normalize(vx.n+vec3f(1e-15))-n0)*note_side.x,dpdxFine(t.n),on_x);
    let dndv=select((normalize(vy.n+vec3f(1e-15))-n0)*note_side.y,dpdyFine(t.n),on_y);
    let g=gbuf_words(v,t,dndu,dndv);
    var out:NotedOut;
    out.gbuf0=g.gbuf0;
    out.gbuf1=g.gbuf1;
    /*OE_NOTE_OUT*/
    return out;
}
