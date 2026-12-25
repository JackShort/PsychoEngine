// What a mesh holds, before any light: linked after diagnostics.wgsl, and only
// when a view of it is asked for (diagnostics/raster.rs). No frame draws it.
// Channel numbers match SURFACES in diagnostics.rs.
const DIAGNOSTIC_MIRRORED:u32=0x40000000u; // the placement turns the mesh inside out
@fragment fn diagnostic_surface(v:Varying,@builtin(front_facing) facing:bool)->@location(0) vec4f{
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
    let q=view_frame(n,v.tangent,stored,dx,dy,s,t);
    if view==35u{return vec4f(q.tangent,1.);}
    if view==36u{return vec4f(cross(n,q.tangent)*q.hand,1.);}
    return vec4f(q.hand,q.turn,q.stored,1.);
}
