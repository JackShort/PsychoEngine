// One definition for both native forward lighting and the public plugin ABI.
// The native and public hosts provide read accessors and a fixed visit limit.
struct OESceneLamp { pos_radius:vec4f, color_watts:vec4f, direction:vec4f, cone:vec4f }
struct OELightTile { numbers:vec4u, more:vec4u }
struct OESceneNode { lo:vec4f,hi:vec4f,reflectance:vec4f }
struct OEVisibility { value:f32, complete:bool }
fn oe_lamp_square(v:f32)->f32{return v*v;}
fn oe_lamp_cell(p:vec3f)->u32{
    let c=vec2u(clamp(floor((p.xz+64.)/8.),vec2f(0.),vec2f(15.)));
    return c.y*16u+c.x;
}
fn oe_lamp_index(tile:OELightTile,i:u32)->u32{
    return select(tile.numbers[i%4u],tile.more[i%4u],i>=4u);
}
fn oe_source_power(light:OESceneLamp,wi:vec3f,dd:f32)->vec3f{
    var beam=1.;
    if light.cone.x>0.{
        let cosine=dot(-wi,light.direction.xyz);
        if cosine<=light.direction.w{return vec3f(0.);}
        beam=smoothstep(light.direction.w,light.cone.x,cosine);
    }
    let att=oe_lamp_square(clamp(1.-dd/oe_lamp_square(light.pos_radius.w),0.,1.))/max(dd,.125);
    return min(vec3f(60000.),beam*att*light.color_watts.w*light.color_watts.xyz);
}
fn oe_shadow_face(d:vec3f)->u32{
    let a=abs(d);
    if a.x>=a.y&&a.x>=a.z{return select(1u,0u,d.x>=0.);}
    if a.y>=a.z{return select(3u,2u,d.y>=0.);}
    return select(5u,4u,d.z>=0.);
}
// Do not count a proxy surrounding either endpoint. The escape index skips
// whole subtrees. An exhausted traversal returns an upper bound on visibility.
fn oe_proxy_visibility(a:vec3f,b:vec3f)->OEVisibility{
    var transmission=1.;
    let delta=b-a;
    let inv=1./select(vec3f(.00001),delta,abs(delta)>vec3f(.00001));
    var i=0u;
    let count=oe_occluder_count();
    for(var step=0u;step<oe_visit_limit;step++){
        if i>=count{break;}
        let node=oe_occluder(i);
        let t0=(node.lo.xyz-a)*inv;
        let t1=(node.hi.xyz-a)*inv;
        let l=min(t0,t1);let u=max(t0,t1);
        let lo=max(l.x,max(l.y,l.z));let hi=min(u.x,min(u.y,u.z));
        if lo>.997||hi<max(.005,lo){i=u32(node.lo.w);continue;}
        if node.hi.w>0.&&lo>.002&&hi<.998{
            transmission*=1.-node.hi.w;
            if transmission<=.001{return OEVisibility(0.,true);}
        }
        i++;
    }
    return OEVisibility(transmission,i>=count);
}
// Modes 0,1,2 are the native proxy, mapped and unshadowed conventions.
// Missing cubemap faces and points outside a mapped frustum fall back to proxies.
fn oe_lamp_visibility(index:u32,light:OESceneLamp,p:vec3f,n:vec3f)->OEVisibility{
    let entries=oe_face_entries(index);
    let mode=entries>>24u;
    if mode==2u{return OEVisibility(1.,true);}
    let origin=light.pos_radius.xyz;
    if oe_lamp_maps()&&mode==1u{
        let ray=p-origin;
        let face=select(oe_shadow_face(ray),0u,light.cone.x>0.);
        let layer=(entries>>(4u*face))&15u;
        if layer!=0u{
            let direction=ray*inverseSqrt(max(1e-8,dot(ray,ray)));
            let axial=select(max(abs(ray.x),max(abs(ray.y),abs(ray.z))),dot(ray,light.direction.xyz),light.cone.x>0.);
            let tangent=select(1.,sqrt(max(0.,1.-oe_lamp_square(light.direction.w)))/max(.014,light.direction.w),light.cone.x>0.);
            let pitch=oe_lamp_pitch();
            let metre=2.*max(.0,axial)*tangent*pitch.x;
            let slope=sqrt(max(0.,1.-oe_lamp_square(clamp(dot(n,-direction),0.,1.))));
            let q=p+n*(.002+metre*pitch.y*slope)-direction*(.001+metre*pitch.z);
            let pos=oe_lamp_clip(layer-1u)*vec4f(q,1.);
            let uv=pos.xy/max(pos.w,.000001)*vec2f(.5,-.5)+.5;
            if pos.w>0.&&pos.z>=0.&&pos.z<=pos.w&&all(abs(uv-.5)<=vec2f(.5)){
                return OEVisibility(oe_sample_lamp(uv,i32(layer-1u),pos.z/pos.w),true);
            }
        }
    }
    return oe_proxy_visibility(p+n*.025,origin);
}
