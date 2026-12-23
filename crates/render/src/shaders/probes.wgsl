// Stackless BVH. Interior nodes store their escape index, leaves carry material and emission.
@group(0) @binding(7) var<storage,read_write> next_field:array<Probe>;
@group(0) @binding(9) var<storage,read> floor_samples:array<f32>;
@group(0) @binding(10) var<storage,read> dirty:array<u32>;
@group(0) @binding(32) var local_radiance:texture_storage_2d_array<rgba16float,write>;
// `inside` marks a ray that met the back of a closed traced surface and
// `mesh` any traced triangle hit.
struct Hit{d:f32,n:vec3f,albedo:vec3f,emission:f32,inside:bool,mesh:bool}
// A sample 65536 below its height starts a metre of ground that is missing
// (OPEN_GROUND in lighting.rs).
fn floor_sample(i:u32)->f32{
    let y=floor_samples[i];
    return select(y,y+65536.,y<-32768.);
}
fn floor_at(p:vec2f)->f32{
    let uv=clamp(p-f.domain.zw+64.,vec2f(0.),vec2f(127.9999));
    let u=vec2u(floor(uv));let w=fract(uv);
    let i=u.x+u.y*129u;
    return mix(mix(floor_sample(i),floor_sample(i+1u),w.x),mix(floor_sample(i+129u),floor_sample(i+130u),w.x),w.y);
}
fn floor_open(p:vec2f)->bool{
    let u=vec2u(clamp(p-f.domain.zw+64.,vec2f(0.),vec2f(127.9999)));
    return floor_samples[u.x+u.y*129u]<-32768.;
}
fn ground_reflectance(xz:vec2f)->vec3f{
    let u=vec2u(clamp(round(xz-f.domain.zw)+64.,vec2f(0.),vec2f(128.)));
    let packed=u32(floor_samples[16641u+u.x+u.y*129u]);
    let w=vec4f((vec4u(packed)>>vec4u(0u,5u,10u,15u))&vec4u(31u))/31.;
    let tiles=f.ground_albedo;
    var c=mix(tiles[0].rgb,tiles[2].rgb,w.w*tiles[2].a);
    // A landscape's painted layers: weights, then their four mean colours.
    if arrayLength(&floor_samples)>49923u{
        let paint=u32(floor_samples[33282u+u.x+u.y*129u]);
        let part=vec4f((vec4u(paint)>>vec4u(0u,5u,10u,15u))&vec4u(31u))/31.;
        c*=max(0.,1.-dot(part,vec4f(1.)));
        for(var k=0u;k<4u;k++){
            let at=49923u+k*4u;
            c+=part[k]*vec3f(floor_samples[at],floor_samples[at+1u],floor_samples[at+2u]);
        }
    }
    c=mix(c,tiles[1].rgb,w.x*tiles[1].a);
    c=mix(c,tiles[4].rgb,w.y*tiles[4].a);
    c=mix(c,tiles[3].rgb,w.z*tiles[3].a);
    return c*(1.-.27*f.storm.z);
}
fn cast_ray(o:vec3f,d:vec3f,range:f32)->Hit{
    var h=Hit(range,vec3f(0.,1.,0.),vec3f(0.),0.,false,false);
    // Traced models replace the boxes that stand for them, which keep
    // a negative emission.
    let traced=mesh_enabled(MESH_PROBES);
    if f.trail.w<.5&&d.y<-.003{
        let t=(floor_at(o.xz)-o.y)/d.y;
        let t2=(floor_at(o.xz+d.xz*min(range,t))-o.y)/d.y;
        if t2>.012&&t2<h.d&&!floor_open(o.xz+d.xz*t2){
           h.d=t2;h.albedo=select(f.land.rgb,vec3f(.279,.375,.071),f.land.w>.5)*(1.-.27*f.weather.z);
           if f.ground_layers[0].x!=0u{
               let pos=o.xz+d.xz*t2;
               h.albedo=ground_reflectance(pos);
               let k=vec2f(.5,0.);
               h.n=normalize(vec3f(floor_at(pos-k.xy)-floor_at(pos+k.xy),1.,floor_at(pos-k.yx)-floor_at(pos+k.yx)));
           }
        }
    }
    let inv=1./select(vec3f(.00001),d,abs(d)>vec3f(.00001));
    var i=0u;
    loop{
        if i>=f.counts.y{break;}
        let node=nodes[i];
        if traced&&node.reflectance.w<0.{i=u32(node.lo.w);continue;}
        let a=(node.lo.xyz-o)*inv;let b=(node.hi.xyz-o)*inv;
        let c=min(a,b);let e=max(a,b);
        let entry=max(c.x,max(c.y,c.z));let exit=min(e.x,min(e.y,e.z));
        if entry>h.d||exit<max(.009,entry){i=u32(node.lo.w);continue;}
        if node.hi.w>0.{
           // A fixed direction and proxy select the same cutout sample
           // across frames. The usual probe history integrates other rays.
           if node.hi.w<1.&&hash2(d.xy*145.1+d.z*631.7+node.lo.xz*41.3+node.hi.y)>=node.hi.w{i++;continue;}
           var axis=vec3f(0.,0.,1.);
           if c.x>=max(c.y,c.z){axis=vec3f(1.,0.,0.);}
           else if c.y>=c.z{axis=vec3f(0.,1.,0.);}
           if node.hi.w>=2.{
               let hit=oe_rigid_clip(node,o,d);
               if hit.near>h.d||hit.far<max(.009,hit.near){i++;continue;}
               h.n=hit.normal;
               h.d=max(.001,hit.near);
           }else{
               h.n=-sign(d)*axis;
               h.d=max(.001,entry);
           }
           h.albedo=node.reflectance.xyz;
           h.emission=max(node.reflectance.w,-1.-node.reflectance.w);
        }
        i++;
    }
    if traced{
        let m=mesh_trace(o,d,.009,h.d,f.mesh.w,false);
        if m.t<h.d{h=Hit(max(.001,m.t),m.n,m.albedo,m.emission,!m.front,true);}
    }
    return h;
}
fn relocate(p:vec3f,step_size:f32)->vec4f{
    var q=p;
    if !floor_open(p.xz){q.y=max(p.y,floor_at(p.xz)+.191);}
    var i=0u;var valid=1.;
    let traced=mesh_enabled(MESH_PROBES);
    loop{
       if i>=f.counts.y{break;}
       let a=nodes[i];
       let d0=q-a.lo.xyz;let d1=a.hi.xyz-q;
       if any(min(d0,d1)<vec3f(0.)){i=u32(a.lo.w);continue;}
       // A covered box stands for a traced mesh, which may be hollow. Leave
       // the probe unless a ray from it leaves the mesh through a back face.
       if traced&&a.reflectance.w<0.&&a.hi.w>=.999{
          let m=mesh_trace(q,vec3f(0.,1.,0.),.001,1e4,f.mesh.w,false);
          if m.t>=1e4||m.front{i++;continue;}
       }
       if a.hi.w>=.999{
          if a.hi.w>=2.{
              let row=nodes[f.counts.y+u32(a.hi.w)-2u];
              let basis=oe_leaf_basis(row);
              let local=(q-.5*(a.lo.xyz+a.hi.xyz))*basis;
              let d=oe_leaf_extent(row)-abs(local);
              if any(d<vec3f(0.)){i++;continue;}
              let k=select(select(2u,1u,d.y<=d.z),0u,d.x<=min(d.y,d.z));
              q+=basis[k]*(select(-1.,1.,local[k]>0.)*(d[k]+.041));
          }else{
              let d=min(d0,d1);
              var k=0u;
              if d.y<d.x{k=1u;}
              if d.z<d[k]{k=2u;}
              q[k]+=select(-1.,1.,d0[k]>d1[k])*(d[k]+.041);
          }
          if length(q-p)>step_size*.52{valid=0.;break;}
       }
       i++;
    }
    return vec4f(q,valid);
}
fn bounce(p:vec3f,n:vec3f)->vec3f{
   // Nearest lookup in the previous, fully published field. Clamp gain at the hit.
   let u=(p+n*.17-f.old_grid1.xyz)/grid_spacing(1u);
   var id=0u;
   if all(u>=vec3f(0.))&&all(u<vec3f(f.dims1.xyz)-1.){
       id=grid_offset(vec3i(round(u)),f.dims1)+f.dims0.w;
   }else{
       let v=(p+n*.15-f.grid0.xyz)/grid_spacing(0u);
       id=grid_offset(vec3i(clamp(round(v),vec3f(0.),vec3f(f.dims0.xyz)-1.)),f.dims0);
   }
   let probe=field[id];
   let valid=probe_valid(probe);
   if valid<=0.{return vec3f(0.);}
   return grid_dir(probe,n)*valid*observed(probe,p+n*.09-probe_pos(probe));
}
fn ray_color(o:vec3f,d:vec3f,h:Hit,max_dist:f32)->vec3f{
    if h.d>=max_dist{return sky_light(d);}
    if h.inside{return vec3f(0.);}
    let p=o+d*h.d;
    let ndl=sat(dot(f.sun.xyz,h.n));
    var sun=vec3f(0.);
    if ndl>0.{sun=sunlight()*ndl*umbra(p,h.n,false,vec2f(0.))*cloud_shadow(p);}
    var incident=(sun+lamps(p,h.n))*.31831;
    if f.settings.w!=1u&&f.counts.w>0u{
        // A mesh hit can lie a wall's width from probes on the far side, so
        // it reads the visibility-weighted field rather than the nearest probe.
        var field=vec3f(0.);
        if h.mesh{field=indirect(p+h.n*.05,h.n);}else{field=bounce(p,h.n);}
        incident+=min(vec3f(3.1),field);
    }
    return min(vec3f(16.),incident*min(h.albedo,vec3f(.88))+h.albedo*h.emission);
}
// Every texel is independent. Read the previous diffuse field, current
// BVH, lamps and sun shadow. Transparent misses keep the far environment.
fn trace_local_radiance(id:u32){
    if id>=f.reflection_counts.z{return;}
    let side=f.reflection_counts.y;
    let dst=vec2u(id%side,(id/side)%side);
    let layer=f.reflection_counts.w+id/(side*side);
    let b=f.reflections[layer/6u];
    let p=(vec2f(dst)+.5)*2./f32(side)-1.;
    // WebGPU cube face order +X, -X, +Y, -Y, +Z, -Z. Texels run top down.
    var dir=vec3f(0.);
    switch layer%6u{
        case 0u:{dir=vec3f(1.,-p.y,-p.x);}
        case 1u:{dir=vec3f(-1.,-p.y,p.x);}
        case 2u:{dir=vec3f(p.x,1.,p.y);}
        case 3u:{dir=vec3f(p.x,-1.,-p.y);}
        case 4u:{dir=vec3f(p.x,-p.y,1.);}
        default:{dir=vec3f(-p.x,-p.y,-1.);}
    }
    let d=normalize(dir);
    let origin=b.capture.xyz;
    let reach=reflection_exit(b,origin,d)+.02;
    let h=cast_ray(origin,d,reach);
    var value=vec4f(0.);
    if h.d<reach&&h.d>.004{
        value=vec4f(ray_color(origin,d,h,reach),1.);
    }
    textureStore(local_radiance,vec2i(dst),i32(layer),value);
}
fn ramp2(old_packed:u32,fresh:vec2f,w:f32)->u32{
    return pack2x16float(clamp(mix(unpack2x16float(old_packed),fresh,w),vec2f(-65000.),vec2f(65000.)));
}
// Probe rays run side by side: PROBE_LANES threads share a probe and
// trace every PROBE_LANES-th of its rays, and the first thread sums them.
// One thread a probe tracing its rays in turn left the GPU waiting on each
// ray's dependent node reads. The dispatch in render.rs counts probes times
// lanes, then reflection texels.
const PROBE_LANES=16u;
struct ProbeSum{color:vec3f,xx:vec3f,yy:vec3f,zz:vec3f,mu:vec3f,mv:vec3f,su:vec3f,sv:vec3f,enclosed:u32}
var<workgroup> probe_sums:array<ProbeSum,64>;
// Per probe of the group: where its rays start, and how many it traces
// this frame or none.
var<workgroup> probe_starts:array<vec4f,4>;
var<workgroup> probe_rays:array<u32,4>;
fn probe_ray(j:u32,total:u32,vertical:f32,azimuth:f32)->vec3f{
    let y=1.-2.*((f32(j)+vertical)/f32(total));
    let t=2.39996323*f32(j)+azimuth;
    let radius=sqrt(max(.0,1.-y*y));
    return vec3f(cos(t)*radius,y,sin(t)*radius);
}
fn probe_weights(ray:vec3f)->array<vec3f,2>{
    let k=ray*ray;let coeff=k*k*k;
    let u=select(vec3f(0.),coeff,ray>vec3f(0.));
    return array<vec3f,2>(u,coeff-u);
}
@compute @workgroup_size(64) fn update_probes(@builtin(global_invocation_id) gid:vec3u,@builtin(local_invocation_index) local:u32){
    let lanes=f.trace.x*PROBE_LANES;
    let probe_thread=gid.x<lanes;
    if !probe_thread{trace_local_radiance(gid.x-lanes);}
    let id=min(gid.x/PROBE_LANES,max(f.trace.x,1u)-1u);
    let lane=gid.x%PROBE_LANES;
    let group=local/PROBE_LANES;
    let fine=id>=f.dims0.w;let level=select(0u,1u,fine);
    let dim=select(f.dims0,f.dims1,fine);
    let org=select(f.grid0,f.grid1,fine);
    let step_size=grid_spacing(level);
    let coords=grid_coord(id-select(0u,f.dims0.w,fine),dim);
    let loc=org.xyz+coords*step_size;
    let old_grid=select(f.grid0,f.old_grid1,fine);
    let old_location=vec3i(round((loc-old_grid.xyz)/step_size));
    let exists=all(old_location>=vec3i(0))&&all(old_location<vec3i(dim.xyz))&&f.counts.w>0u;
    let cache=grid_offset(clamp(old_location,vec3i(0),vec3i(dim.xyz)-1),dim)+select(0u,f.dims0.w,fine);
    let freeze=f.settings.w==2u&&f.counts.w>0u;
    let changed=(dirty[id]&1u)!=0u||f.trace.w>0u;
    let modulus=max(1u,select(f.trace.z,f.trace.z/2u,fine));
    let limit=select(22.,11.,fine);
    let seq=f32((f.counts.w*29u+id*53u)%997u);
    let azimuth=fract(seq*.61803398)*TAU;
    let vertical=fract(seq*.37613);
    // The first lane keeps or relocates the probe.
    if lane==0u{
        var rays=0u;
        if probe_thread{
            if freeze||(exists&&!changed&&(id+f.counts.w)%modulus!=0u){
                var prev=field[cache];
                let age=min((prev.pos.w>>16u)+1u,65535u);
                prev.pos.w=(prev.pos.w&0xFFFFu)|(age<<16u);
                next_field[id]=prev;
            }else{
                probe_starts[group]=relocate(loc,step_size.x);
                rays=select(f.trace.y,f.trace.y*4u,(dirty[id]&2u)!=0u);
            }
        }
        probe_rays[group]=rays;
    }
    workgroupBarrier();
    let total=probe_rays[group];
    let pos=probe_starts[group].xyz;
    var sum:ProbeSum;
    for(var j=lane;j<total;j+=PROBE_LANES){
       let ray=probe_ray(j,total,vertical,azimuth);
       let hit=cast_ray(pos,ray,limit);
       let c=ray_color(pos,ray,hit,limit);
       // A ray inside a traced solid sees no light, and its short depth
       // keeps the probe from lighting points past that surface.
       let depth=select(hit.d,hit.d*.2,hit.inside);
       sum.enclosed+=select(0u,1u,hit.inside);
       let w=probe_weights(ray);
       sum.mu+=depth*w[0];sum.mv+=depth*w[1];sum.su+=sq(depth)*w[0];sum.sv+=sq(depth)*w[1];
       sum.color+=c;sum.xx+=c*ray.x;sum.yy+=c*ray.y;sum.zz+=c*ray.z;
    }
    probe_sums[local]=sum;
    workgroupBarrier();
    if lane!=0u||total==0u{return;}
    var all:ProbeSum;
    for(var k=0u;k<PROBE_LANES;k++){
        let s=probe_sums[local+k];
        all.color+=s.color;all.xx+=s.xx;all.yy+=s.yy;all.zz+=s.zz;
        all.mu+=s.mu;all.mv+=s.mv;all.su+=s.su;all.sv+=s.sv;all.enclosed+=s.enclosed;
    }
    var a=vec3f(.00001);var b=a;
    for(var j=0u;j<total;j++){
       let w=probe_weights(probe_ray(j,total,vertical,azimuth));
       a+=w[0];b+=w[1];
    }
    let start=probe_starts[group];
    let prev=field[cache];
    let inv=1./f32(total);
    let can_reuse=exists&&distance(start.xyz,probe_pos(prev))<.18&&(prev.pos.w&1u)!=0u;
    let blend=select(1.,select(.157,.542,changed),can_reuse);
    let rad_n=vec4f(all.color*inv,all.zz.r*(1.83*inv));
    let x_n=vec4f(all.xx*(1.83*inv),all.zz.g*(1.83*inv));
    let y_n=vec4f(all.yy*(1.83*inv),all.zz.b*(1.83*inv));
    let plus_n=all.mu/a;let minus_n=all.mv/b;
    let plus2_n=all.su/a;let minus2_n=all.sv/b;
    var probe:Probe;
    // A probe whose rays mostly start inside a closed surface is buried.
    let buried=f32(all.enclosed)>.25*f32(total);
    probe.pos=probe_pack_pos(start.xyz,select(start.w,0.,buried),total,0u);
    probe.sh0=vec4u(
        ramp2(prev.sh0.x,rad_n.xy,blend),ramp2(prev.sh0.y,rad_n.zw,blend),
        ramp2(prev.sh0.z,x_n.xy,blend),ramp2(prev.sh0.w,x_n.zw,blend),
    );
    probe.sh1=vec4u(
        ramp2(prev.sh1.x,y_n.xy,blend),ramp2(prev.sh1.y,y_n.zw,blend),
        ramp2(prev.sh1.z,plus_n.xy,blend),ramp2(prev.sh1.w,vec2f(plus_n.z,minus_n.x),blend),
    );
    probe.vis=vec4u(
        ramp2(prev.vis.x,minus_n.yz,blend),ramp2(prev.vis.y,plus2_n.xy,blend),
        ramp2(prev.vis.z,vec2f(plus2_n.z,minus2_n.x),blend),ramp2(prev.vis.w,minus2_n.yz,blend),
    );
    next_field[id]=probe;
}
