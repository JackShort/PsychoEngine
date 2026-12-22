// Full-resolution reconstruction of a detailed region.
struct Detailed {rgba:vec4f,range:f32,mid:f32}
fn gasDetail(r:u32,uv:vec2f,stop:f32,window:vec4f) -> Detailed {
    if (any(uv<window.xy) || any(uv>window.zw)){return Detailed(vec4f(0.),60000.,60000.);}
    let size=vec2f(raySize());
    let tex=clamp((uv-window.xy)/(window.zw-window.xy)*size-.5,vec2f(0.),size-1.);
    let base=vec2i(floor(tex))+vec2i(0,i32(288u*r));
    let f=fract(tex);
    var color=vec4f(0.);
    var sun=vec4f(0.);
    var total=0.;
    var front=60000.;
    // oe:repeat 4 i
    let o=vec2i(i32(i&1u),i32(i>>1u));
    let xy=min(base+o,vec2i(i32(size.x)-1,i32(288u*r)+i32(size.y)-1));
    let k=select(1.-f,f,o>vec2i(0));
    let m=textureLoad(ranges,xy,0);
    let miss=(m.y-stop)/max(.05,.05*stop);
    let w=k.x*k.y/(1.+min(1e6,miss*miss))+1e-6;
    color+=w*textureLoad(radiance,xy,0);
    sun+=w*textureLoad(scattering,xy,0);
    front=min(front,m.x);
    total+=w;
    // oe:end
    color/=total;
    sun/=total;
    if (color.a<.0005){return Detailed(vec4f(max(color.rgb,vec3f(0.)),color.a),front,60000.);}
    let b=80u*r;
    let ray=oe_ray(uv);
    let mid=sun.y/max(1e-5,sun.w);
    let spread=sun.z/max(1e-5,sun.w);
    var seen=0.;
    // oe:repeat 3 i
    let t=clamp(mid+(f32(i)-1.)*spread,.01,max(.01,stop-.02));
    seen+=.3333333*oe_shadow_visibility(oe.eye.xyz+t*ray,oe.sun.xyz);
    // oe:end
    let mu=dot(ray,oe.sun.xyz);
    let ahead=.36/pow(max(1e-3,1.36-1.2*mu),1.5);
    let phase=.55+.45*ahead*2.2;
    let direct=max(vec3f(0.),oe.direct.rgb)*spec[b+13u].rgb*spec[b+15u].z*sun.x*phase*seen*.34;
    return Detailed(vec4f(color.rgb+direct,color.a),front,mid);
}
