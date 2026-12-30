// What a mesh holds, before any light: linked after diagnostics.wgsl, and only
// when a view of it is asked for (diagnostics/raster.rs). No frame draws it.
// Channel numbers match SURFACES in diagnostics.rs.
const DIAGNOSTIC_MIRRORED:u32=0x40000000u; // the placement turns the mesh inside out
// Varying in main.wgsl without its last value. A browser on a small graphics card
// passes 16 values to a fragment, and which side it shows is one of them.
struct Seen{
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
}
@fragment fn diagnostic_surface(q:Seen,@builtin(front_facing) facing:bool)->@location(0) vec4f{
    let v=Varying(q.pos,q.p,q.n,q.albedo,q.uv,q.props,q.dye,q.data,q.old,q.vertex_mask,q.flow,q.tangent,q.slab,q.blend_v,q.custom_mat,q.local_p,vec3f(0.));
    let dx=dpdx(v.p);let dy=dpdy(v.p);let s=dpdx(v.uv);let t=dpdy(v.uv);
    coverage_test(v);
    if !diagnostic_selected(v){discard;}
    let view=f.settings.z;
    if view==30u{return vec4f(v.uv,max(length(s),length(t)),1.);}
    if view==31u{return vec4f(v.p,1.);}
    let model=v.props.z>=64u;
    let n=view_unit(v.n);
    if view==32u{return vec4f(n,1.);}
    let eye=view_unit(f.eye.xyz-v.p);
    if view==33u{
        // Scenery that the engine builds has no winding of its own to check.
        var front=facing!=((v.custom_mat.z&DIAGNOSTIC_MIRRORED)!=0u);
        if !model{front=dot(n,eye)>=0.;}
        return vec4f(vec3f(select(0.,1.,front)),1.);
    }
    if view==34u{return vec4f(view_matcap(n,eye,f.inv_clip[1].xyz),1.);}
    let stored=model&&abs(v.tangent.w)>.5&&(f.shading.x&SHADE_VERTEX_TANGENTS)!=0u;
    let frame=view_frame(n,v.tangent,stored,dx,dy,s,t);
    if view==35u{return vec4f(frame.tangent,1.);}
    if view==36u{return vec4f(cross(n,frame.tangent)*frame.hand,1.);}
    return vec4f(frame.hand,frame.turn,frame.stored,1.);
}
