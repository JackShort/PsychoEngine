// Principal dimensions of a block chip, a brittle shard, a wood splinter,
// dense grit, a metal flake and a crystal. In local coordinates all
// silhouettes share a three-point foot at y = -0.56 before scaling.
fn shard_dimensions(index:f32)->vec3f {
    let profile=array(vec3f(.95,.62,.8),vec3f(1.4,.13,.68),
                       vec3f(1.83,.26,.27),vec3f(.69,.61,.61),
                       vec3f(1.3,.12,1.1),vec3f(1.,1.3,.66));
    return profile[min(5u,u32(index))];
}
fn shard_rotate(q:vec4f,v:vec3f)->vec3f {
    let t=2.*cross(q.xyz,v);
    return v+q.w*t+cross(q.xyz,t);
}
fn shard_scale(style:f32,variation:f32)->vec3f {
    let r=fract(vec2f(variation*33.2,variation*71.8));
    return shard_dimensions(style)*vec3f(.71+.41*r.x,1.,.61+.55*r.y);
}

// Project a soft oblique shadow onto the selected floor. The opaque depth
// test in world metres keeps the decal off sky, slopes and taller geometry.
struct Shade {
    @builtin(position) clip:vec4f,
    @location(0) local:vec2f,
    @location(1) @interpolate(flat) values:vec3f,
}

@vertex fn vs_main(@builtin(instance_index) index:u32,@builtin(vertex_index) vertex:u32)->Shade {
    let o=index*5u;
    let p=pieces[o];
    let effect=pieces[o+4u];
    let floor_y=emitters[8u*(index/32u)+5u].x;
    let height=p.y-floor_y;
    if(p.w<=0. || height < -.5*p.w || height>3.5 || effect.y<=0.){
        return Shade(vec4f(2.,2.,2.,1.),vec2f(),vec3f());
    }
    let plane=vec2f(f32((0x32u>>vertex)&1u),f32((0x2cu>>vertex)&1u))*2.-1.;
    let elevation=max(oe.sun.y,.18);
    let shade=max(height,0.);
    let dims=shard_scale(effect.z,effect.x)*p.w;
    let footprint=max(dims.x,dims.z);
    let q=pieces[o+2u];
    let slope=oe.sun.xz/elevation;
    let x=shard_rotate(q,vec3f(dims.x,0.,0.));
    let y=shard_rotate(q,vec3f(0.,dims.y,0.));
    let z=shard_rotate(q,vec3f(0.,0.,dims.z));
    let row_x=vec3f(x.x,y.x,z.x)-slope.x*vec3f(x.y,y.y,z.y);
    let row_z=vec3f(x.z,y.z,z.z)-slope.y*vec3f(x.y,y.y,z.y);
    // Project the rotated support ellipsoid and take the positive square
    // root of its covariance. Height softens fine edges and reduces contrast.
    let a=dot(row_x,row_x);
    let b=dot(row_z,row_z);
    let c=dot(row_x,row_z);
    let blur=.012*shade+.002;
    let diagonal=blur*blur;
    let area=sqrt(max(0.,(a+diagonal)*(b+diagonal)-c*c));
    let origin=p.xz-slope*shade;
    let u=mat2x2f(a+diagonal+area,c,c,b+diagonal+area);
    let size=1.17*inverseSqrt(max(1.e-12,a+b+2.*(diagonal+area)));
    let pos=origin+(u*plane)*size;
    let contrast=sqrt(max(0.,a*b-c*c))/max(area,1.e-7);
    let opacity=.55*smoothstep(-.08,.22,oe.sun.y)*effect.y*contrast;
    return Shade(oe.clip*vec4f(pos.x,floor_y+.002,pos.y,1.),plane,
                 vec3f(floor_y,opacity,.013+footprint*.3));
}

@fragment fn fs_main(s:Shade)->OESurface{
    let depth=textureLoad(sceneZ,vec2i(s.clip.xy),0);
    let uv=s.clip.xy*oe.screen.zw;
    let h=oe.inverseClip*vec4f(2.*uv.x-1.,1.-2.*uv.y,depth,1.);
    if(depth>=1. || abs(h.w)<1.e-7){ discard; }
    let delta=abs(h.y/h.w-s.values.x);
    let ground=1.-smoothstep(.004,s.values.z,delta);
    // Opaque surfaces can already shadow the receiver. Limit the decal to
    // the remaining sunlit fraction. Keep the synthetic contact very faint
    // in overcast light and fade out as the sun sets.
    let exposed=oe_shadow_visibility(h.xyz/h.w,vec3f(0.,1.,0.));
    let sun=max(oe.direct.g,select(oe.sun.w,0.,any(oe.direct>vec4f())));
    let fraction=clamp(sun/(sun+max(.1,oe.direct.w)),0.,1.);
    let alpha=s.values.y*ground*(1.-smoothstep(.07,1.,dot(s.local,s.local)))*exposed*fraction;
    if(alpha<=.005){discard;}
    return OESurface(vec4f(.009,.012,.018,alpha),vec4f());
}
