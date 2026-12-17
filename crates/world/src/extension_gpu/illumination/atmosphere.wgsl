// World-space values from the granted public weather field. The shader
// never sees a publisher's channel, masked values or residual cell data.
struct OEAirCell { a:vec4f, b:vec4f }
struct OEAirGrid {
    sizeMask:vec4u, loFade:vec4f, hi:vec4f, weather:vec4f, source:vec4f,
    cells:array<OEAirCell,256>,
}
struct OEAtmosphere {
    density:f32, extinction:f32, wind:f32, clouds:f32,
    rain:f32, snow:f32, direct:f32, ambient:f32, weight:f32,
    radiance:vec4f,
}
fn oe_air_blend(l:OEAirCell,r:OEAirCell,t:f32)->OEAirCell{
    return OEAirCell(l.a+(r.a-l.a)*t,l.b+(r.b-l.b)*t);
}
fn oe_air_row(x:vec2u,y:u32,z:u32,t:f32)->OEAirCell{
    let offset=(z*oe_air_grid.sizeMask.y+y)*oe_air_grid.sizeMask.x;
    return oe_air_blend(oe_air_grid.cells[offset+x.x],oe_air_grid.cells[offset+x.y],t);
}
fn oe_air_plane(x:vec2u,y:vec2u,z:u32,t:vec2f)->OEAirCell{
    let l=oe_air_row(x,y.x,z,t.x);
    let r=oe_air_row(x,y.y,z,t.x);
    return oe_air_blend(l,r,t.y);
}
fn oe_atmosphere(p:vec3f)->OEAtmosphere{
    let lo=oe_air_grid.loFade.xyz;
    let hi=oe_air_grid.hi.xyz;
    let mask=oe_air_grid.sizeMask.w;
    let w=oe_air_grid.weather;
    var field=OEAirCell(vec4f(1.,0.,w.xy),vec4f(w.zw,1.,1.));
    var weight=0.;
    if mask!=0u && all(p>=lo) && all(p<=hi){
        let d=min(p-lo,hi-p);
        let fade=oe_air_grid.loFade.w;
        weight=1.;
        if fade>0.{
            let t=min(1.,min(d.x,min(d.y,d.z))/fade);
            weight=t*t*(3.-2.*t);
        }
        let last=oe_air_grid.sizeMask.xyz-vec3u(1u);
        let grid=clamp((p-lo)/(hi-lo),vec3f(0.),vec3f(1.))*vec3f(last);
        let l=vec3u(grid);
        let h=min(l+vec3u(1u),last);
        let f=grid-vec3f(l);
        let x=vec2u(l.x,h.x);
        let y=vec2u(l.y,h.y);
        let a=oe_air_plane(x,y,l.z,f.xy);
        let b=oe_air_plane(x,y,h.z,f.xy);
        // Masked lanes contain the scripted fallback at every node.
        field=oe_air_blend(field,oe_air_blend(a,b,f.z),weight);
    }
    let a=field.a;
    let b=field.b;
    let source=oe_air_grid.source;
    let incident=source.xyz*b.z*(1.-.21*b.x-.14*b.y);
    let diffuse=source.w*((1.-.18*b.x-.11*b.y)*b.w);
    return OEAtmosphere(a.x,a.y,a.z,a.w,b.x,b.y,b.z,b.w,weight,vec4f(incident,diffuse));
}
