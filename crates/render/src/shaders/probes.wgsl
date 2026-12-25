// Stackless BVH. Interior nodes store their escape index, leaves carry material and emission.
@group(0) @binding(7) var<storage,read_write> next_field:array<Probe>;
@group(0) @binding(9) var<storage,read> floor_samples:array<f32>;
@group(0) @binding(10) var<storage,read> updates:array<u32>;
@group(0) @binding(32) var local_radiance:texture_storage_2d_array<rgba16float,write>;
// `inside` marks a ray that met the back of a closed traced surface and
// `mesh` any traced triangle hit.
struct Hit{d:f32,n:vec3f,albedo:vec3f,emission:f32,inside:bool,mesh:bool,leafy:bool}
// Near heights a metre apart, then wide ones around them, then the surface
// shares of both in the same order: see lighting/relief.rs. The ground of a
// streamed world has its colour in place of the shares.
const FLOOR_CELLS:u32=16641u;
fn floor_square(p:vec2f)->vec4f{
    let near=p-f.domain.zw;
    if all(abs(near)<vec2f(63.9)){return vec4f(near+64.,0.,1.);}
    return vec4f(clamp((p-f.terrain_wide.xy)/max(f.terrain_wide.z,.001)+64.,vec2f(0.),vec2f(127.9999)),1.,f.terrain_wide.z);
}
// A height 65536 too low starts a cell of ground that is missing.
fn floor_sample(i:u32)->f32{
    let y=floor_samples[i];
    return select(y,y+65536.,y<-32768.);
}
fn floor_at(p:vec2f)->f32{
    let s=floor_square(p);
    let u=vec2u(floor(s.xy));let w=fract(s.xy);
    let i=u.x+u.y*129u+select(0u,FLOOR_CELLS,s.z>0.);
    return mix(mix(floor_sample(i),floor_sample(i+1u),w.x),mix(floor_sample(i+129u),floor_sample(i+130u),w.x),w.y);
}
fn floor_open(p:vec2f)->bool{
    let s=floor_square(p);
    let u=vec2u(floor(s.xy));
    return floor_samples[u.x+u.y*129u+select(0u,FLOOR_CELLS,s.z>0.)]<-32768.;
}
fn floor_streamed()->bool{return f.terrain_wide.w>0.;}
fn floor_shares(xz:vec2f)->u32{
    let s=floor_square(xz);
    let u=vec2u(round(s.xy));
    return u32(floor_samples[select(2u,3u,s.z>0.)*FLOOR_CELLS+u.x+u.y*129u]);
}
// Ground without layers of its own, with its paths and the colour it has by
// the water.
fn plain_ground(p:vec3f)->vec3f{
    let path=f32(floor_shares(p.xz)&31u)/31.;
    let bank=f.ground_albedo[0];
    let low=1.-smoothstep(f.weather.w+.12,f.weather.w+.66,p.y);
    return mix(mix(f.land.rgb,f.ground_albedo[1].rgb,path),bank.rgb,bank.a*low)*(1.-.27*f.weather.z);
}
fn ground_reflectance(xz:vec2f)->vec3f{
    let packed=floor_shares(xz);
    if floor_streamed(){
        let c=vec3f((vec3u(packed)>>vec3u(0u,8u,16u))&vec3u(255u))/255.;
        return c*c;
    }
    let w=vec4f((vec4u(packed)>>vec4u(0u,5u,10u,15u))&vec4u(31u))/31.;
    let tiles=f.ground_albedo;
    var c=mix(tiles[0].rgb,tiles[2].rgb,w.w*tiles[2].a);
    c=mix(c,tiles[1].rgb,w.x*tiles[1].a);
    c=mix(c,tiles[4].rgb,w.y*tiles[4].a);
    c=mix(c,tiles[3].rgb,w.z*tiles[3].a);
    return c*(1.-.27*f.storm.z);
}
// The box around a part of a rigged model has a negative red. Its whole number
// stands for the model (BoxProxy::envelope). That around leaves has a negative green.
fn box_model(node:OESceneNode)->f32{return max(0.,floor(-node.reflectance.x));}
fn box_albedo(node:OESceneNode)->vec3f{
    let c=vec3f(node.reflectance.x,abs(node.reflectance.y),node.reflectance.z);
    return select(c,vec3f(fract(-c.x),c.yz),c.x<0.);
}
// Whether a box stands for the ground, or a branch of the tree has such a box:
// see `flatten` in boxes.rs.
fn box_ground(node:OESceneNode)->bool{return select(node.hi.w>1.&&fract(node.hi.w)>.25,node.reflectance.x>0.,node.hi.w==0.);}
// Objects count within `range`. The ground counts within `ground`, also where
// boxes stand for it, so a ray from a high floor meets the street and one along
// a valley meets the far hill rather than the sky.
// `model` is the rigged model whose box holds the origin, or zero.
fn cast_ray(o:vec3f,d:vec3f,range:f32,ground:f32,model:f32)->Hit{
    var h=Hit(range,vec3f(0.,1.,0.),vec3f(0.),0.,false,false,false);
    // Traced models replace the boxes that stand for them, which keep
    // a negative emission.
    let traced=mesh_enabled(MESH_PROBES);
    var far=ground;
    if f.trail.w<.5&&d.y<-.003{
        let t=(floor_at(o.xz)-o.y)/d.y;
        let t2=(floor_at(o.xz+d.xz*min(ground,t))-o.y)/d.y;
        if t2>.012&&t2<ground&&!floor_open(o.xz+d.xz*t2){
           far=t2;h.d=min(range,t2);h.albedo=plain_ground(o+d*t2);
           if f.ground_layers[0].x!=0u||floor_streamed(){
               let pos=o.xz+d.xz*t2;
               h.albedo=ground_reflectance(pos);
               let k=vec2f(.5,0.);
               h.n=normalize(vec3f(floor_at(pos-k.xy)-floor_at(pos+k.xy),1.,floor_at(pos-k.yx)-floor_at(pos+k.yx)));
           }
        }
    }
    let inv=1./select(vec3f(.00001),d,abs(d)>vec3f(.00001));
    // Only ever forward, whatever a row says. No limit ends this walk, and one
    // that goes in circles holds up the graphics card until the computer restarts.
    var i=0u;
    loop{
        if i>=f.counts.y{break;}
        let node=nodes[i];
        if traced&&node.reflectance.w<0.{i=max(i+1u,u32(node.lo.w));continue;}
        let a=(node.lo.xyz-o)*inv;let b=(node.hi.xyz-o)*inv;
        let c=min(a,b);let e=max(a,b);
        let entry=max(c.x,max(c.y,c.z));let exit=min(e.x,min(e.y,e.z));
        let near=select(min(h.d,range),far,box_ground(node));
        if entry>near||exit<max(.009,entry){i=max(i+1u,u32(node.lo.w));continue;}
        if node.hi.w>0.{
           // A fixed direction and proxy select the same cutout sample
           // across frames. The usual probe history integrates other rays.
           if node.hi.w<1.&&hash2(d.xy*145.1+d.z*631.7+node.lo.xz*41.3+node.hi.y)>=node.hi.w{i++;continue;}
           // From within, the box around a rigged surface is not in the way,
           // and its own plates hide the lights that the model carries.
           if node.reflectance.x<0.&&(entry<=0.||(node.reflectance.w>.02&&box_model(node)==model)){i++;continue;}
           var axis=vec3f(0.,0.,1.);
           if c.x>=max(c.y,c.z){axis=vec3f(1.,0.,0.);}
           else if c.y>=c.z{axis=vec3f(0.,1.,0.);}
           if node.hi.w>=2.{
               let hit=oe_rigid_clip(node,o,d);
               if hit.near>near||hit.far<max(.009,hit.near){i++;continue;}
               h.n=hit.normal;
               h.d=max(.001,hit.near);
           }else{
               h.n=-sign(d)*axis;
               h.d=max(.001,entry);
           }
           // Below the ground there is no light, though its boxes are open there.
           h.inside=box_ground(node)&&h.n.y<-.05;
           h.albedo=box_albedo(node);
           h.leafy=node.reflectance.y<0.;
           h.emission=max(node.reflectance.w,-1.-node.reflectance.w);
           far=h.d;
        }
        i++;
    }
    if traced{
        // Ground may be a mesh too, so traced surfaces count as far as the ground.
        let end=select(h.d,far,h.d>=range);
        let m=mesh_trace(o,d,.009,end,f.mesh.w,false);
        if m.t<end{h=Hit(max(.001,m.t),m.n,m.albedo,m.emission,!m.front,true,false);far=h.d;}
    }
    // No object lies in range: the ground beyond, or nothing.
    h.d=max(h.d,far);
    return h;
}
// A small thing beside a probe, or around it: a person, a post, a lamp. All that
// the probe sees would be that thing, yet its light goes to a whole cell. So its
// rays start where they leave the box around it. Empty where hi is below lo.
struct Husk{lo:vec3f,hi:vec3f}
const NO_HUSK=Husk(vec3f(1e9),vec3f(-1e9));
fn husk_holds(h:Husk,n:OESceneNode)->bool{return all(n.lo.xyz>=h.lo-.001)&&all(n.hi.xyz<=h.hi+.001);}
// A mesh that is open or hollow, such as a table or a tent: its own light is
// what the probes in it are for.
fn hollow(n:OESceneNode)->bool{
    if !mesh_enabled(MESH_PROBES)||n.reflectance.w>=0.{return false;}
    // Askew, as straight up it can pass between the triangles of a pole or meet
    // the surface of what stands on top.
    let m=mesh_trace(.5*(n.lo.xyz+n.hi.xyz),vec3f(.829,.21,.518),.001,1e4,f.mesh.w,false);
    return m.t>=1e4||m.front;
}
// The thing is smaller than half a cell with all that touches it sideways. One
// block of a wall is no thing by itself, and past it lies the next room.
fn husk_around(p:vec3f,step_size:f32)->Husk{
    var h=NO_HUSK;
    for(var turn=0u;turn<4u;turn++){
        let first=turn==0u;
        let lo=select(h.lo-vec3f(.02,0.,.02),p-.1*step_size,first);
        let hi=select(h.hi+vec3f(.02,0.,.02),p+.1*step_size,first);
        var grown=false;
        var i=0u;
        loop{
            if i>=f.counts.y{break;}
            let a=nodes[i];
            if any(a.lo.xyz>hi)||any(a.hi.xyz<lo){i=max(i+1u,u32(a.lo.w));continue;}
            i++;
            // Leaves, the boxes of rigged models and the ground don't count.
            if a.hi.w<.999||a.reflectance.x<0.||box_ground(a)||husk_holds(h,a){continue;}
            let small=all(a.hi.xz-a.lo.xz<vec2f(.5*step_size))&&!hollow(a);
            if first{
                if !small||max(a.reflectance.w,-1.-a.reflectance.w)>.02{continue;}
            }else{
                // A house around it all.
                if all(a.lo.xyz<h.lo)&&all(a.hi.xyz>h.hi){continue;}
                // What it stands on, or what stands on it.
                let both=min(h.hi.y,a.hi.y)-max(h.lo.y,a.lo.y);
                if both<.5*min(h.hi.y-h.lo.y,a.hi.y-a.lo.y){continue;}
                if !small{return NO_HUSK;}
            }
            h=Husk(min(h.lo,a.lo.xyz),max(h.hi,a.hi.xyz));grown=true;
        }
        if !grown{return h;}
        if any(h.hi.xz-h.lo.xz>vec2f(.5*step_size)){return NO_HUSK;}
    }
    return NO_HUSK;
}
// How far a ray goes until it has left the husk, or meets a wall in it.
fn husk_exit(h:Husk,o:vec3f,d:vec3f)->f32{
    if h.hi.x<h.lo.x{return 0.;}
    let inv=1./select(vec3f(.00001),d,abs(d)>vec3f(.00001));
    let a=(h.lo-o)*inv;let b=(h.hi-o)*inv;
    let c=min(a,b);let e=max(a,b);
    var way=min(e.x,min(e.y,e.z));
    if way<=max(0.,max(c.x,max(c.y,c.z))){return 0.;}
    var i=0u;
    loop{
        if i>=f.counts.y{break;}
        let node=nodes[i];
        let a=(node.lo.xyz-o)*inv;let b=(node.hi.xyz-o)*inv;
        let c=min(a,b);let e=max(a,b);
        let entry=max(c.x,max(c.y,c.z));
        if entry>way||min(e.x,min(e.y,e.z))<max(0.,entry){i=max(i+1u,u32(node.lo.w));continue;}
        if node.hi.w>=.999&&entry>0.&&!husk_holds(h,node){way=max(0.,entry-.01);}
        i++;
    }
    return way;
}
// Where the rays of a probe start, and in w zero for a probe that is no use,
// else one more than the rigged model whose box holds it.
fn relocate(p:vec3f,step_size:f32,husk:Husk)->vec4f{
    var q=p;
    // Right at a surface half of what a probe sees is that surface, and it
    // would hand that to a whole cell. So a probe keeps this far from what it
    // has left or stands beside, or half way to what comes next.
    let apart=.3*step_size;
    var gap=apart;var away=vec3f(0.);
    if !floor_open(p.xz){q.y=max(p.y,floor_at(p.xz)+.191);}
    var i=0u;var valid=1.;
    let traced=mesh_enabled(MESH_PROBES);
    loop{
       if i>=f.counts.y{break;}
       let a=nodes[i];
       let d0=q-a.lo.xyz;let d1=a.hi.xyz-q;
       let deep=min(d0,d1);
       if any(deep<vec3f(-gap)){i=max(i+1u,u32(a.lo.w));continue;}
       if a.hi.w>0.&&husk_holds(husk,a){i++;continue;}
       if any(deep<vec3f(0.)){
          // Something small fills too little of the view to matter.
          let large=any(a.hi.xz-a.lo.xz>vec2f(.5*step_size));
          if large&&a.hi.w>=.999&&a.reflectance.x>=0.&&!box_ground(a){
             var k=0u;
             if deep.y<deep.x{k=1u;}
             if deep.z<deep[k]{k=2u;}
             gap=-deep[k];
             away=select(vec3f(0.),vec3f(select(-1.,1.,d0[k]>d1[k])),vec3u(0u,1u,2u)==vec3u(k));
          }
          i++;continue;
       }
       // The box of a bone reaches past the surface that moves with it. The
       // probes in a large one light that surface, so they stay.
       if a.hi.w>0.&&a.reflectance.x<0.{valid=1.+box_model(a);i++;continue;}
       // A covered box stands for a traced mesh, which may be hollow. Leave
       // the probe unless a ray from it leaves the mesh through a back face.
       if traced&&a.reflectance.w<0.&&a.hi.w>=.999{
          let m=mesh_trace(q,vec3f(0.,1.,0.),.001,1e4,f.mesh.w,false);
          if m.t>=1e4||m.front{i++;continue;}
       }
       if a.hi.w>=.999{
          var way=vec3f(0.);
          if a.hi.w>=2.{
              let row=nodes[f.counts.y+u32(a.hi.w)-2u];
              let basis=oe_leaf_basis(row);
              let local=(q-.5*(a.lo.xyz+a.hi.xyz))*basis;
              let d=oe_leaf_extent(row)-abs(local);
              if any(d<vec3f(0.)){i++;continue;}
              let k=select(select(2u,1u,d.y<=d.z),0u,d.x<=min(d.y,d.z));
              way=basis[k]*(select(-1.,1.,local[k]>0.)*(d[k]+.041));
          }else{
              let d=min(d0,d1);
              var k=0u;
              if d.y<d.x{k=1u;}
              if d.z<d[k]{k=2u;}
              way=select(way,vec3f(select(-1.,1.,d0[k]>d1[k])*(d[k]+.041)),vec3u(0u,1u,2u)==vec3u(k));
          }
          q+=way;gap=0.;away=normalize(way);
          // The nearest face of what stands on the ground can be its bottom.
          // Under it a probe sees little but that, and no ground.
          let under=q.y<floor_at(q.xz)&&!floor_open(q.xz);
          // Right beside an object much smaller than the grid's step a probe
          // sees little else, and would hand its colour to a whole cell.
          let beside=abs(way.y)<.7*length(way)&&all(a.hi.xz-a.lo.xz<vec2f(.25*step_size));
          if under||beside||length(q-p)>step_size*.52{valid=0.;break;}
       }
       i++;
    }
    // Deep in a mountain the rays of a wide probe end before they meet its
    // slopes. A look straight up tells that it is buried.
    if traced&&valid>0.&&step_size>15.{
       let m=mesh_trace(q,vec3f(0.,1.,0.),.001,1e4,f.mesh.w,false);
       if m.t<1e4&&!m.front{valid=0.;}
    }
    // The way out of one box of a mountain can end in the next. Such a probe is black,
    // and past the grid nobody asks what it sees.
    if valid>0.&&step_size>15.&&any(q!=p)&&cast_ray(q,vec3f(0.,1.,0.),.01,.01,0.).d<.005{valid=0.;}
    let stands=valid>0.&&dot(away,away)>0.;
    // The box of a turned or round thing can end short of its surface.
    if stands&&gap>0.{gap=cast_ray(q,-away,apart,apart,0.).d;}
    let room=min(apart-gap,.52*step_size-length(q-p));
    if stands&&room>0.{
       q+=away*min(room,.5*cast_ray(q,away,2.*room,2.*room,0.).d);
    }
    return vec4f(q,valid);
}
fn bounce(p:vec3f,n:vec3f)->vec3f{
   // Nearest lookup in the previous, fully published field. Clamp gain at the hit.
   // The wide probes stand too far apart for that, and few rays reach them.
   if grid_weight(p,0u)<=0.{return indirect(p,n);}
   let v=grid_view(select(0u,1u,grid_weight(p,1u)>0.&&f.grid_old[1].w>0.));
   if !v.ready{return vec3f(0.);}
   let u=(p+n*min(.17,.14*v.spacing.x)-v.origin)/v.spacing;
   let cell=vec3u(clamp(round(u),vec3f(0.),vec3f(v.dims.xyz)-1.));
   var probe=field[grid_at(v,grid_wrap(cell,v.shift,v.dims))];
   // The nearest probe can stand behind the surface, on the far side of a
   // thin wall. The next one on the lit side answers for it.
   if dot(probe_pos(probe)-p,n)<0.{
      let step=n/max(abs(n.x),max(abs(n.y),abs(n.z)));
      let next=vec3u(clamp(round(u+step),vec3f(0.),vec3f(v.dims.xyz)-1.));
      probe=field[grid_at(v,grid_wrap(next,v.shift,v.dims))];
   }
   let valid=probe_valid(probe);
   if valid<=0.{return vec3f(0.);}
   return grid_dir(probe,n)*valid*observed(probe,p+n*.09-probe_pos(probe));
}
// The sun on leaves that lie every way, as seen from where a ray comes from: on the sides that
// face it, and through those that don't. `x` is the cosine between the ways to the sun and back
// along the ray. The leaf's own numbers are those of the canopy in main.wgsl.
fn sun_on_leaves(x:f32)->vec3f{
   let lit=.212+x*(.333+.121*x);
   let far=.212-x*(.333-.121*x);
   let forward=sq(sq(.5-.5*x));
   return vec3f(lit)+vec3f(.96,1.,.64)*(.52+.47*forward)*far;
}
fn ray_color(o:vec3f,d:vec3f,h:Hit,max_dist:f32)->vec3f{
    if h.d>=max_dist{return sky_light(d);}
    if h.inside{return vec3f(0.);}
    let p=o+d*h.d;
    let ndl=sat(dot(f.sun.xyz,h.n));
    var share=vec3f(ndl);
    var facing=h.n;
    if h.leafy{share=sun_on_leaves(-dot(f.sun.xyz,d));facing=f.sun.xyz;}
    var sun=vec3f(0.);
    if share.y>0.{sun=sunlight()*share*umbra(p,facing,false,vec2f(0.))*cloud_shadow(p);}
    var incident=(sun+lamps(p,h.n))*.31831;
    if f.settings.w!=1u&&f.counts.w>0u{
        // A mesh hit can lie a wall's width from probes on the far side, so
        // it reads the visibility-weighted field rather than the nearest probe.
        var field=vec3f(0.);
        if h.mesh{field=indirect(p+h.n*.05,h.n);}else{field=bounce(p,h.n);}
        // The sky and the ground shine on both sides, too.
        if h.leafy{field=(field*.64+bounce(p,-h.n)*.36)*vec3f(1.52,1.56,1.43);}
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
    let h=cast_ray(origin,d,reach,reach,0.);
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
// How far a ray looks for objects. One that finds none within reach sees the
// sky, so this has to exceed the longest view inside a closed room.
const OBJECT_REACH=80.;
// How far a downward ray looks for the ground.
const GROUND_REACH=400.;
struct ProbeSum{color:vec3f,xx:vec3f,yy:vec3f,zz:vec3f,mu:vec3f,mv:vec3f,su:vec3f,sv:vec3f,enclosed:u32,high:f32,top:vec3f,way:vec3f}
var<workgroup> probe_sums:array<ProbeSum,64>;
// Per probe of the group: where its rays start, and how many it traces
// this frame or none.
var<workgroup> probe_starts:array<vec4f,4>;
var<workgroup> probe_rays:array<u32,4>;
var<workgroup> probe_husks:array<Husk,4>;
// A probe is buried when more than this share of its rays meet a solid from within.
const BURIED=.25;
// A ray that meets a box of the ground from below counts as so many. Under a steep
// hill most rays end on the upright sides of the boxes, which tell nothing, while
// one in the open meets hardly any from below.
const BELOW=4u;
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
    grid_before=true;
    // The list holds a probe's record, a ray factor, the samples it holds
    // and its turn: see `entry` in lighting/field.rs.
    let entry=updates[min(gid.x/PROBE_LANES,max(f.trace.x,1u)-1u)];
    let id=entry&0xffffu;
    let lane=gid.x%PROBE_LANES;
    let group=local/PROBE_LANES;
    let level=select(select(0u,1u,id>=f.dims0.w),2u,id>=f.dims0.w+f.dims1.w);
    let dim=grid_dims(level);
    let step_size=grid_spacing(level);
    let index=id-grid_first(level);
    let slot=vec3u(index%dim.x,index/(dim.x*dim.z),(index/dim.x)%dim.z);
    let cell=grid_wrap(slot,dim.xyz-(f.grid_shift[level].xyz&vec3u(0xffffu)),dim);
    let loc=grid_origin(level).xyz+vec3f(cell)*step_size;
    // The distances a probe keeps for its visibility test stop a little past
    // the points that read it. Farther ones would only blur the test: the few
    // rays that miss the edge of a roof would open the whole roof.
    let limit=1.5*step_size;
    // Each update turns the rays by the next step of a sequence that fills
    // the sphere evenly, so a probe can rest on few of them. Neighbours
    // start apart.
    let turn=f32(entry>>24u);
    let azimuth=fract(turn*.5698403+f32(id)*.6180340)*TAU;
    let vertical=fract(turn*.7548777+f32(id)*.3761300);
    // The first lane places the probe.
    if lane==0u{
        var rays=0u;
        if probe_thread{
            let husk=husk_around(loc,step_size.x);
            probe_husks[group]=husk;
            probe_starts[group]=relocate(loc,step_size.x,husk);
            rays=f.trace.y;
            let factor=(entry>>16u)&3u;
            if factor==1u{rays*=4u;}
            if factor==2u{rays/=4u;}
            // A new probe that waits for its rays. Its record is another place's.
            if factor==3u{rays=0u;next_field[id].pos=vec4u(0u);}
        }
        probe_rays[group]=rays;
    }
    workgroupBarrier();
    let total=probe_rays[group];
    let pos=probe_starts[group].xyz;let model=max(0.,probe_starts[group].w-1.);
    var sum:ProbeSum;
    for(var j=lane;j<total;j+=PROBE_LANES){
       let ray=probe_ray(j,total,vertical,azimuth);
       let skip=husk_exit(probe_husks[group],pos,ray);
       let begin=pos+ray*skip;
       let hit=cast_ray(begin,ray,OBJECT_REACH,GROUND_REACH,model);
       let c=ray_color(begin,ray,hit,GROUND_REACH);
       // A ray inside a traced solid sees no light, and its short depth
       // keeps the probe from lighting points past that surface.
       let reach=min(vec3f(hit.d+skip),limit);
       let depth=select(reach,reach*.2,hit.inside);
       if hit.inside{sum.enclosed+=select(BELOW,1u,hit.mesh);}
       else if skip>0.&&hit.d<.02{sum.enclosed++;}
       let w=probe_weights(ray);
       sum.mu+=depth*w[0];sum.mv+=depth*w[1];sum.su+=depth*depth*w[0];sum.sv+=depth*depth*w[1];
       sum.color+=c;sum.xx+=c*ray.x;sum.yy+=c*ray.y;sum.zz+=c*ray.z;
       sum.high+=luma(c)*(1.5*ray.y*ray.y-.5);
       if luma(c)>luma(sum.top){sum.top=c;sum.way=ray;}
    }
    probe_sums[local]=sum;
    workgroupBarrier();
    if lane!=0u||total==0u{return;}
    var all:ProbeSum;
    for(var k=0u;k<PROBE_LANES;k++){
        let s=probe_sums[local+k];
        all.color+=s.color;all.xx+=s.xx;all.yy+=s.yy;all.zz+=s.zz;all.high+=s.high;
        all.mu+=s.mu;all.mv+=s.mv;all.su+=s.su;all.sv+=s.sv;all.enclosed+=s.enclosed;
        if luma(s.top)>luma(all.top){all.top=s.top;all.way=s.way;}
    }
    var a=vec3f(.00001);var b=a;
    for(var j=0u;j<total;j++){
       let w=probe_weights(probe_ray(j,total,vertical,azimuth));
       a+=w[0];b+=w[1];
    }
    let start=probe_starts[group];
    // The record of a probe that just entered lies elsewhere.
    let prev=field[id];
    let inv=1./f32(total);
    // Six bits have no room for the samples that a long quiet time gathers.
    let named=f32((entry>>18u)&63u);
    let held=named+select(0.,(named-56.)*21.,named>56.&&named<62.);
    let here=f.counts.w>0u&&distance(start.xyz,probe_pos(prev))<.18;
    let can_reuse=here&&(prev.pos.w&1u)!=0u;
    let fresh=select(select(4./(held+4.),.157,held==62.),.542,held==63.);
    let blend=select(1.,fresh,can_reuse);
    // One ray in a few dozen that meets the wall behind a lamp would light a whole
    // street until the mean has grown. It counts for no more than the other rays
    // together at first, and in full once the probe holds enough samples to place it.
    let most=luma(all.top);
    let others=max(0.,luma(all.color)-most);
    let known=select(0.,held,can_reuse);
    let over=select(0.,1.-min(1.,others*(1.+known*known*.06)/max(1e-6,most)),known<48.);
    all.color-=all.top*over;
    all.xx-=all.top*(all.way.x*over);all.yy-=all.top*(all.way.y*over);all.zz-=all.top*(all.way.z*over);
    all.high-=most*(1.5*all.way.y*all.way.y-.5)*over;
    let slope=PROBE_SLOPE*inv;
    let rad_n=vec4f(all.color*inv,all.zz.r*slope.x);
    let x_n=vec4f(all.xx*slope.x,all.zz.g*slope.x);
    let y_n=vec4f(all.yy*slope.y,all.zz.b*slope.x);
    let plus_n=all.mu/a;let minus_n=all.mv/b;
    let plus2_n=all.su/a;let minus2_n=all.sv/b;
    var probe:Probe;
    // An update has few rays. By those alone a buried probe would count now and then,
    // and light a hill with the dark below it. So their mean tells, which also goes on
    // while the probe is buried.
    let enclosed=mix(probe_enclosed(prev),f32(all.enclosed)*inv,select(1.,fresh,here));
    let buried=enclosed>BURIED;
    // The balance is a share of the mean, so mix the light and divide after.
    let old=luma(vec3f(unpack2x16float(prev.sh0.x),unpack2x16float(prev.sh0.y).x));
    let high=mix(old*probe_balance(prev),all.high*inv,blend);
    let balance=high/max(1e-6,mix(old,luma(rad_n.xyz),blend));
    probe.pos=probe_pack_pos(start.xyz,select(min(start.w,1.),0.,buried),enclosed,f.counts.w,balance);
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
