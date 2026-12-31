// One definition for both native forward lighting and the public plugin ABI.
// The native and public hosts provide read accessors and a fixed visit limit.
struct OESceneLamp { pos_radius:vec4f, color_watts:vec4f, direction:vec4f, cone:vec4f }
struct OELightTile { numbers:vec4u, more:vec4u }
struct OESceneNode { lo:vec4f,hi:vec4f,reflectance:vec4f }
struct OEVisibility { value:f32, complete:bool }
fn oe_lamp_square(v:f32)->f32{return v*v;}
fn oe_lamp_cell(p:vec3f)->u32{
    let c=vec2u(clamp(floor((p.xz-oe_tile_origin()+64.)/8.),vec2f(0.),vec2f(15.)));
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
// The rows of the boxes form trees that a ray walks without a stack. One that
// misses a row goes on with the row in lo.w, and so does one that has met a leaf.
// One that meets an inner row, whose hi.w is 0, goes on with the first row below
// it. Boxes keep their rows while others come and go, so the way can lead back.
// It never comes to a row twice, but a walk must not rely on that: one without an
// end holds up the graphics card until the computer restarts.
fn oe_node_after(node:OESceneNode)->u32{return u32(select(node.lo.w,node.reflectance.y,node.hi.w==0.));}
// A leaf with hi.w >= 2 has an exact second test for its transformed
// local box. Three unit plane normals and half widths fit in one row
// that hi.w names. These rows have no children or material.
struct OEInterval { near:f32, far:f32, normal:vec3f }
fn oe_leaf_basis(row:OESceneNode)->mat3x3f{
    return mat3x3f(row.lo.xyz,row.hi.xyz,row.reflectance.xyz);
}
fn oe_leaf_extent(row:OESceneNode)->vec3f{
    return vec3f(row.lo.w,row.hi.w,row.reflectance.w);
}
fn oe_rigid_clip(node:OESceneNode,o:vec3f,d:vec3f)->OEInterval{
    let row=oe_occluder(u32(node.hi.w)-2u);
    let basis=oe_leaf_basis(row);
    let radius=oe_leaf_extent(row);
    let origin=(o-.5*(node.lo.xyz+node.hi.xyz))*basis;
    let ray=d*basis;
    let inv=1./select(vec3f(1e-12),ray,abs(ray)>vec3f(1e-12));
    let a=(-radius-origin)*inv;let b=(radius-origin)*inv;
    let c=min(a,b);let e=max(a,b);
    let entry=max(c.x,max(c.y,c.z));let exit=min(e.x,min(e.y,e.z));
    let axis=select(select(2u,1u,c.y>=c.z),0u,c.x>=max(c.y,c.z));
    return OEInterval(entry,exit,-sign(ray[axis])*basis[axis]);
}

// The broad test skips whole subtrees, including rigid leaves that
// miss the segment. Skip a proxy surrounding either endpoint.
fn oe_proxy_visibility(a:vec3f,delta:vec3f,inv:vec3f)->OEVisibility{
    var transmission=1.;
    var i=0u;
    let count=oe_occluder_count();
    for(var step=0u;step<min(count,oe_visit_limit);step++){
        if i>=count{break;}
        let node=oe_occluder(i);
        let x=(node.lo.xyz-a)*inv;
        let y=(node.hi.xyz-a)*inv;
        let l=min(x,y);let u=max(x,y);
        let entry=max(l.x,max(l.y,l.z));let exit=min(u.x,min(u.y,u.z));
        if (entry>.997)|(exit<max(.005,entry)){i=u32(node.lo.w);continue;}
        i=oe_node_after(node);
        if node.hi.w>=2.{
            let row=oe_occluder(u32(node.hi.w)-2u);
            let basis=mat3x3f(row.lo.xyz,row.hi.xyz,row.reflectance.xyz);
            let ray=delta*basis;
            let inverse=1./select(vec3f(1e-12),ray,abs(ray)>vec3f(1e-12));
            let q=((.5*(node.lo.xyz+node.hi.xyz)-a)*basis)*inverse;
            let w=vec3f(row.lo.w,row.hi.w,row.reflectance.w)*abs(inverse);
            let lo=q-w;let hi=q+w;
            let near=max(lo.x,max(lo.y,lo.z));let far=min(hi.x,min(hi.y,hi.z));
            if (near>.002)&(near<=.997)&(far<.998)&(far>=max(.005,near)){return OEVisibility(0.,true);}
        }else if (entry>.002)&(exit<.998){
            transmission*=1.-min(1.,node.hi.w);
            if transmission<=.001{return OEVisibility(0.,true);}
        }
    }
    return OEVisibility(transmission,i>=count);
}
fn oe_inverse_ray(d:vec3f)->vec3f{
    return 1./select(vec3f(1e-12),d,abs(d)>vec3f(1e-12));
}
// Modes 0,1,2 are the native proxy, mapped and unshadowed conventions.
// Missing cubemap faces and points outside a mapped frustum fall back to proxies.
fn oe_lamp_visibility(index:u32,light:OESceneLamp,p:vec3f,n:vec3f)->OEVisibility{
    let entries=oe_face_entries(index);
    let mode=(entries>>24u)&7u;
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
    let start=p+n*.025;
    let delta=origin-start;
    return oe_proxy_visibility(start,delta,oe_inverse_ray(delta));
}
