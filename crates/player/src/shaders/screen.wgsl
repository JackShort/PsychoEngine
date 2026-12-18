// Opaque HDR inputs are never bound as attachments in the water and compositing pass.
@group(0) @binding(1) var image:texture_2d<f32>;
@group(0) @binding(2) var vectors:texture_2d<f32>;
@group(0) @binding(3) var depth_map:texture_depth_2d;
@group(0) @binding(4) var interpolate_color:sampler;
@group(0) @binding(5) var history:texture_2d<f32>;
@group(0) @binding(6) var bloom:texture_2d<f32>;
@group(0) @binding(8) var sun_shadow_near:texture_depth_2d;
@group(0) @binding(9) var sun_shadow_far:texture_depth_2d;
struct ExposureState { bins:array<atomic<u32>,64>, state:vec4f }
struct ExposureRead { bins:array<u32,64>, state:vec4f }
@group(0) @binding(14) var<storage,read_write> exposure_buf:ExposureState;
@group(0) @binding(15) var<storage,read> exposure_read:ExposureRead;
struct SSRProbe { pos:vec4u, sh0:vec4u, sh1:vec4u, vis:vec4u }
@group(0) @binding(16) var<storage,read> gi_probes:array<SSRProbe>;
@group(0) @binding(17) var vel_out:texture_storage_2d<rgba16float,write>;
@group(0) @binding(18) var vel_tiles:texture_2d<f32>;
@group(0) @binding(19) var dof_near_tex:texture_2d<f32>;
@group(0) @binding(20) var dof_far_tex:texture_2d<f32>;
@group(0) @binding(21) var dof_tile_out:texture_storage_2d<r32float,write>;
@group(0) @binding(24) var dof_tile_in:texture_2d<f32>;
var<workgroup> hist_local:array<atomic<u32>,64>;
var<workgroup> hist_bins:array<u32,64>;
var<workgroup> tile_vel:array<vec4f,256>;

fn source(uv:vec2f)->vec3f{return textureSampleLevel(image,interpolate_color,uv,0.).rgb;}
fn z_at(uv:vec2f)->f32{
    let p=vec2i(clamp(uv*f.screen.xy,vec2f(0.),f.screen.xy-1.));
    return textureLoad(depth_map,p,0);
}
fn ssr_probe_dir(p:SSRProbe,n:vec3f)->vec3f{
    let r0=unpack2x16float(p.sh0.x);let r1=unpack2x16float(p.sh0.y);
    let x0=unpack2x16float(p.sh0.z);let x1=unpack2x16float(p.sh0.w);
    let y0=unpack2x16float(p.sh1.x);let y1=unpack2x16float(p.sh1.y);
    return max(vec3f(0.),vec3f(r0,r1.x)+n.x*vec3f(x0,x1.x)+n.y*vec3f(y0,y1.x)+n.z*vec3f(r1.y,x1.y,y1.y));
}
// Evaluate the 64-byte FP16 GI probe field as an indoor/local reflection fallback
// whenever a screen-space reflection ray misses or exits the viewport.
fn ssr_probe_gather(p:vec3f,r:vec3f,level:u32)->vec4f{
    let dims=select(f.dims0,f.dims1,level==1u);
    let origin=select(f.grid0,f.grid1,level==1u);
    let d=select(f.grid0.w,f.grid1.w,level==1u);
    let spacing=vec3f(d,f.grid_params[level],d);
    let u=(p+r*min(.25,.2*d)-origin.xyz)/spacing;
    let limit=vec3f(dims.xyz)-1.;
    if any(u<vec3f(-.5))||any(u>limit+vec3f(.5)){return vec4f(0.);}
    let b=clamp(u,vec3f(0.),limit-.001);
    let low=vec3u(floor(b));let w=fract(b);
    let base=low.x+dims.x*(low.z+low.y*dims.z)+select(0u,f.dims0.w,level==1u);
    let row=dims.x*dims.z;
    var acc=vec4f(0.);
    for(var j=0u;j<4u;j++){
        let k=(vec2u(j)&vec2u(1u,2u))!=vec2u(0u);
        let id=base+select(0u,row,k.x)+select(0u,dims.x,k.y);
        let t=select(1.-w.yz,w.yz,k);
        let sp=t.x*t.y;
        let pa=gi_probes[id];
        if (pa.pos.w&1u)!=0u{acc+=vec4f(ssr_probe_dir(pa,r)*sp*(1.-w.x),sp*(1.-w.x));}
        let pb=gi_probes[id+1u];
        if (pb.pos.w&1u)!=0u{acc+=vec4f(ssr_probe_dir(pb,r)*sp*w.x,sp*w.x);}
    }
    if acc.w<.001{return vec4f(0.);}
    return vec4f(acc.xyz/acc.w,sat(acc.w*2.));
}
fn ssr_fallback(p:vec3f,r:vec3f,sky:vec3f)->vec3f{
    if f.settings.w==3u{return sky;}
    var probe=ssr_probe_gather(p,r,1u);
    if probe.w<.5{
        let coarse=ssr_probe_gather(p,r,0u);
        probe=mix(coarse,probe,probe.w);
    }
    if probe.w<=.001{return sky;}
    let sky_vis=sat(.18+r.y*.85);
    let combined=mix(probe.rgb,sky,sky_vis*.55);
    return mix(sky,combined,probe.w);
}
// Binary-refined screen-space reflection march returning (hitRgb, confidence).
fn reflected_hit(p:vec3f,dir:vec3f,limit:i32,px_pos:vec2f)->vec4f{
   let film=f.aux.x<0.;
   let jitter=select(.5,fract(52.9829189*fract(dot(px_pos,vec2f(.06711056,.00583715)))),any(f.lens.yz!=vec2f(0.)));
   var prev_off=0.;
   var offset=select(.12,.06,film)*(.45+.55*jitter);
   let steps=select(limit,limit*2,film);
   let sky_z=select(.99999,1.,film_depth_override());
   for(var i=0;i<steps;i++){
       let pos=p+dir*offset;
       let u=f.clip*vec4f(pos,1.);
       let v=uv_for(u);
       if u.w<=.12||any(abs(v-.5)>vec2f(.499)){break;}
       let z=z_at(v);
       if z<sky_z{
           var gap=(u.z/u.w-z)*u.w*u.w/.07;
           if film_depth_override(){
              if u.w<f.optics.y||u.w>f.optics.z{break;}
              gap=u.w-film_axial(z);
           }
           let thick=.145+offset*.21;
           if gap>=.0&&gap<thick{
              // 4-step binary refinement pins the exact depth crossing without banding.
              var lo=prev_off;var hi=offset;var hit_uv=v;var best_gap=gap;
              for(var b=0;b<4;b++){
                  let mid=.5*(lo+hi);
                  let mu=f.clip*vec4f(p+dir*mid,1.);
                  if mu.w<=.12{lo=mid;continue;}
                  let mv=uv_for(mu);
                  let mz=z_at(mv);
                  var mg=(mu.z/mu.w-mz)*mu.w*mu.w/.07;
                  if film_depth_override(){mg=mu.w-film_axial(mz);}
                  if mz<sky_z&&mg>=.0{hi=mid;hit_uv=mv;best_gap=mg;}else{lo=mid;}
              }
              let edge_fade=sat((.5-max(abs(hit_uv.x-.5),abs(hit_uv.y-.5)))*9.);
              let thick_fade=1.-smoothstep(thick*.60,thick,best_gap);
              return vec4f(source(hit_uv),edge_fade*thick_fade*.94);
           }
       }
       prev_off=offset;
       offset=select(offset*1.26+.115,offset*1.11+.055,film);
   }
   return vec4f(0.);
}
fn reflected(p:vec3f,dir:vec3f,fallback:vec3f,limit:i32,px_pos:vec2f)->vec3f{
   let hit=reflected_hit(p,dir,limit,px_pos);
   return mix(fallback,hit.rgb,hit.a);
}
fn water(p:vec3f,dir:vec3f,surface_p:vec3f,under:vec3f,uv:vec2f)->vec3f{
   let t=f.eye.w;
   let q=surface_p.xz;
   let dist=distance(surface_p,f.eye.xyz);
   let foam_field=noise(q*1.17+vec2f(-.23,t*.42));
   let a=noise(q*.834+vec2f(.083*t,-.56*t));
   let b=noise(q*vec2f(1.56,5.28)+vec2f(-.33*t,t*.65));
   let n=normalize(vec3f((a-.5)*.22,1.,(b-.5)*.51));
   let r=reflect(dir,n);
   let bright=pow(sat(dot(f.sun.xyz,r)),356.);
   let sky_r=sky_light(r);
   let spec=reflected(surface_p+n*.023,r,ssr_fallback(surface_p+n*.023,r,sky_r),select(20,9,f.settings.x!=0u),uv*f.screen.xy);
   let water_depth=max(.0,surface_p.y-p.y);
   let fresnel=.025+.975*pow(1.-sat(dot(-dir,n)),5.);
   // Snell refraction with foreground occlusion guard.
   let t_ray=refract(dir,n,1./1.333);
   let refr_dir=select(dir,normalize(t_ray),dot(t_ray,t_ray)>1e-6);
   let raw_uv=clamp(uv_for(f.clip*vec4f(surface_p+refr_dir*min(water_depth,1.6),1.)),vec2f(.002),vec2f(.998));
   let cand=point(raw_uv,z_at(raw_uv));
   let ok=distance(cand,f.eye.xyz)>dist+.018;
   let refraction=select(under,source(raw_uv),ok);
   let bed_p=select(p,cand,ok);
   let sun=sunlight()*cloud_shadow(surface_p);
   let caustic=water_caustics(bed_p,surface_p.y,t,exp(-.0018*dist*dist))*cloud_shadow(bed_p);
   let deep=select(f.lake.rgb,vec3f(.026,.073,.064),f.land.w>.5);
   let shoal=select(f.lake.rgb*1.78+vec3f(.078,.089,.052),vec3f(.123,.182,.134),f.land.w>.5);
   let absorption=exp(-vec3f(.58,.24,.17)*water_depth);
   let color=mix(deep,shoal,exp(-water_depth*2.2)+.071*a);
   let body=mix(color,refraction*(vec3f(1.)+sun*(caustic*.7)),absorption);
   let cells=foam_cells(q,vec2f(.05,.08)*f.weather.x);
   let surge=smoothstep(.25,.9,sin(water_depth*13.-t*2.2+cells*4.)*.5+.5);
   let wave=sat((1.-smoothstep(.02,.46,water_depth))*(.45+.55*surge)*smoothstep(.18,.75,cells+.25)+sat(1.-water_depth*3.26+.193*foam_field)*smoothstep(.363,.768,b)*.45);
   let sky=mix(body,spec,fresnel)+sun*bright+wave*(sky_factor()*vec3f(.38,.44,.46)+sun*.1);
   return atmosphere(surface_p,sky,dir,dist);
}
fn contact(uv:vec2f,d:f32,z:f32)->f32{
   let radius=clamp(.252*f.lens.x/d,1.84,9.62);
   let x=vec2f(radius/f.screen.x,0.);let y=vec2f(0.,radius/f.screen.y);
   let spread=.054*d/max(f.lens.x,1.);
   var total=.0;
   for(var i=0;i<3;i++){
      let v=select(select(x,y,i==1),(x+y)*.682,i==2);
      let za=z_at(uv+v);let zb=z_at(uv-v);
      var a=(z-za)*d*d/.07;
      var b=(z-zb)*d*d/.07;
      if film_depth_override(){
         let mid=film_axial(z);
         a=mid-film_axial(za);
         b=mid-film_axial(zb);
      }
      total+=sat((a+b-spread)/(.07+.39*radius*d/f.lens.x))
                   *(1.-smoothstep(.38,1.22,max(abs(a),abs(b))));
   }
   return 1.-.138*total;
}
// Directional screen-space contact shadow: closes shadow-map bias gaps on
// sun-lit ground contacts without darkening already-shadowed interiors.
fn sun_contact_shadow(uv:vec2f,p:vec3f,d:f32,px_pos:vec2f)->f32{
   if f.sun.w<=.01||f.sun.y<=.04||d>=48.{return 1.;}
   // Depth-discontinuity-safe geometric normal from four neighbor taps.
   let px=1./f.screen.xy;
   let p_r=point(uv+vec2f(px.x,0.),z_at(uv+vec2f(px.x,0.)));
   let p_l=point(uv-vec2f(px.x,0.),z_at(uv-vec2f(px.x,0.)));
   let p_u=point(uv+vec2f(0.,px.y),z_at(uv+vec2f(0.,px.y)));
   let p_d=point(uv-vec2f(0.,px.y),z_at(uv-vec2f(0.,px.y)));
   let dx=select(p-p_l,p_r-p,dot(p_r-p,p_r-p)<dot(p-p_l,p-p_l));
   let dy=select(p-p_d,p_u-p,dot(p_u-p,p_u-p)<dot(p-p_d,p-p_d));
   let raw_n=cross(dy,dx);
   let nn=dot(raw_n,raw_n);
   if nn<1e-12{return 1.;}
   let gn=raw_n*inverseSqrt(nn);
   let ndl=dot(gn,f.sun.xyz);
   if ndl<=.05{return 1.;}
   // Skip surfaces already occluded by the sun shadow map (e.g. indoor rooms).
   let sc=f.sun_near*vec4f(p+gn*(.55*f.grade.z)+f.sun.xyz*(.35*f.grade.z),1.);
   let suv=sc.xy/max(sc.w,.000001)*vec2f(.5,-.5)+.5;
   if all(suv>vec2f(.005))&&all(suv<vec2f(.995))&&sc.z>=0.&&sc.z<=1.{
      if textureSampleCompareLevel(sun_shadow_near,local_filter,suv,sc.z)<.18{return 1.;}
   }
   let steps=select(8,5,f.settings.x!=0u);
   let reach=clamp(d*.032,.16,.58);
   let dt=reach/f32(steps);
   let jitter=fract(52.9829189*fract(dot(px_pos,vec2f(.06711056,.00583715))));
   let bias=clamp(.008+d*.0015,.008,.055);
   var occ=.0;
   for(var i=0;i<steps;i++){
      let dist=(f32(i)+.35+jitter*.65)*dt;
      let q=p+f.sun.xyz*dist;
      let u=f.clip*vec4f(q,1.);
      let v=uv_for(u);
      if u.w<=.0||any(abs(v-.5)>vec2f(.498)){break;}
      let sz=z_at(v);
      if sz>=select(.99999,1.,film_depth_override()){continue;}
      var gap=(u.z/u.w-sz)*u.w*u.w/.07;
      if film_depth_override(){
         if u.w<f.optics.y||u.w>f.optics.z{break;}
         gap=u.w-film_axial(sz);
      }
      let thick=clamp(.045+dist*.32,.045,.28);
      if gap>bias&&gap<thick{
         let edge_fade=sat((.5-max(abs(v.x-.5),abs(v.y-.5)))*16.);
         let depth_fade=1.-smoothstep(thick*.62,thick,gap);
         let ray_fade=1.-smoothstep(.58,1.,dist/reach);
         occ=max(occ,edge_fade*depth_fade*ray_fade);
         if occ>.95{break;}
      }
   }
   let sun_l=luma(sunlight())*ndl;
   let amb_l=luma(sky_ambient())+.18;
   let share=sat(sun_l/(sun_l+amb_l));
   let dist_fade=1.-smoothstep(34.,48.,d);
   return 1.-occ*share*.78*dist_fade;
}
fn shafts(uv:vec2f)->vec3f{
   let sun_ndc=f.clip*vec4f(f.eye.xyz+f.sun.xyz*252.,1.);
   if sun_ndc.w<=0.{return vec3f(0.);}
   let q=uv_for(sun_ndc);
   let samples=select(6,24,f.aux.x<0.);
   let step_dir=(q-uv)*(.186/f32(samples));
   var at=uv+step_dir*hash2(uv*f.screen.xy);
   var ray=.0;
   // Preserve the same sky visibility distance when clip planes animate.
   var skyDepth=.99984;
   if film_depth_override(){
      let reference=.07*490./(.07+(1.-.99984)*(490.-.07));
      skyDepth=sat((1.-f.optics.y/reference)/(1.-f.optics.y/f.optics.z));
   }
   for(var i=0;i<samples;i++){
      ray+=step(skyDepth,z_at(at));at+=step_dir;
   }
   let haze=sat((f.aerial.w+.5*f.aerial.x)*510.);
   return sunlight()*cloud_shadow(f.eye.xyz)*(.032/f32(samples))*ray*exp(-distance(q,uv)*1.63)*haze;
}
@fragment fn compose(v:Quad)->@location(0) vec4f{
   let uv=v.uv;
   let z=z_at(uv);let p=point(uv,z);
   var direction=p-f.eye.xyz;
   if film_depth_override(){direction=film_ray(uv)*film_axial(z);}
   let d=max(.001,length(direction));
   let ray=direction/d;
   let data=textureLoad(vectors,vec2i(v.pos.xy),0);
   var c=source(uv);
   if f.settings.z!=0u{return vec4f(c,d);}
   var air_limit=d;
   let first=film_near_along(ray);
   let solid=z<select(.99999,1.,film_depth_override());
   let under=f.lake.w>.5&&p.y<f.weather.w&&ray.y<-.001;
   if hydro_enabled(){
      let hit=hydro_trace_window(f.eye.xyz,ray,d,1./max(1.,f.lens.x),first);
      let immersed=hydro_underwater();
      if hit.kind!=0u{
          c=shade_water(hit,ray,d,c,uv,immersed);
          air_limit=hit.distance;
      }else if solid && d<105. {
          c*=contact(uv,d,z)*sun_contact_shadow(uv,p,d,v.pos.xy);
      }
      if immersed>0. {
          c=submerged_medium(c,ray,air_limit,immersed);
          air_limit=0.;
      }
   }else if under&&f.eye.y+first*ray.y>f.weather.w{
      let surface_p=f.eye.xyz+(f.weather.w-f.eye.y)/ray.y*ray;
      let channel=47.7+2.71*sin(surface_p.z*.093)+1.18*cos(surface_p.z*.15);
      if f.lake.w>1.5||(abs(surface_p.x-channel)<4.67&&abs(surface_p.z)<68.){
         c=water(p,ray,surface_p,c,uv);
         air_limit=distance(f.eye.xyz,surface_p);
      }
   }else if solid{
      if d<112.{c*=contact(uv,d,z)*sun_contact_shadow(uv,p,d,v.pos.xy);}
      if data.w>.16&&d<72. {
         // 4-neighbor depth-discontinuity-safe geometric normal prevents silhouette spikes.
         let px=1./f.screen.xy;
         let p_r=point(uv+vec2f(px.x,0.),z_at(uv+vec2f(px.x,0.)));
         let p_l=point(uv-vec2f(px.x,0.),z_at(uv-vec2f(px.x,0.)));
         let p_u=point(uv+vec2f(0.,px.y),z_at(uv+vec2f(0.,px.y)));
         let p_d=point(uv-vec2f(0.,px.y),z_at(uv-vec2f(0.,px.y)));
         let dx=select(p-p_l,p_r-p,dot(p_r-p,p_r-p)<dot(p-p_l,p-p_l));
         let dy=select(p-p_d,p_u-p,dot(p_u-p,p_u-p)<dot(p-p_d,p-p_d));
         let raw_n=cross(dy,dx);
         let nn=dot(raw_n,raw_n);
         if nn>1e-12{
            let n=raw_n*inverseSqrt(nn);
            let r=reflect(ray,n);
            let nv=sat(dot(-ray,n));
            let fres=.16+.84*pow(1.-nv,4.);
            let dist_fade=1.-smoothstep(50.,72.,d);
            let hit=reflected_hit(p+n*.048,r,select(22,10,f.settings.x!=0u),v.pos.xy);
            let fallback=ssr_fallback(p+n*.048,r,sky_light(r));
            let refl_rgb=mix(fallback,hit.rgb,hit.a);
            let strength=data.w*mix(.34,.68,fres)*dist_fade*mix(.35,1.,hit.a);
            c=mix(c,refl_rgb,strength);
         }
      }
   }
   let shaft_mu=dot(ray,f.sun.xyz);
   if shaft_mu>.42{c+=shafts(uv)*smoothstep(.42,.65,shaft_mu);}
   if f.air_counts.w!=0u{
      c=resolve_medium(c,uv,air_limit);
   }else if f.air_counts.x>0u{
      c=integrate_air(c,ray,air_limit,v.pos.xy);
   }
   if f.storm.y>0. {
      let apparent=.23+.77*sat(1.-exp(-.018*air_limit));
      c+=vec3f(.41,.69,1.31)*(f.storm.y*apparent);
   }
   return vec4f(max(vec3f(0.),c),select(d,air_limit,air_limit>.0&&hydro_enabled()));
}
fn rgb_to_ycocg(c:vec3f)->vec3f{
    return vec3f(.25*c.r+.5*c.g+.25*c.b, .5*c.r-.5*c.b, -.25*c.r+.5*c.g-.25*c.b);
}
fn ycocg_to_rgb(c:vec3f)->vec3f{
    let t=c.x-c.z;
    return max(vec3f(0.),vec3f(t+c.y,c.x+c.z,t-c.y));
}
fn taa_tonemap(c:vec3f)->vec3f{
    let m=max(c.r,max(c.g,c.b));
    return c/(1.+m);
}
fn taa_untonemap(c:vec3f)->vec3f{
    let m=max(c.r,max(c.g,c.b));
    return c/max(1e-4,1.-m);
}
fn clip_aabb(aabb_min:vec3f,aabb_max:vec3f,q:vec3f)->vec3f{
    let center=.5*(aabb_max+aabb_min);
    let extent=max(.5*(aabb_max-aabb_min),vec3f(1e-5));
    let v_clip=q-center;
    let v_unit=v_clip/extent;
    let a_unit=abs(v_unit);
    let ma=max(a_unit.x,max(a_unit.y,a_unit.z));
    if ma>1.{return center+v_clip/ma;}
    return q;
}
// 5-tap optimized Catmull-Rom bicubic history lookup (preserves edge sharpness
// across subpixel camera pans and render-scale upscaling).
fn sample_history_cr(uv:vec2f)->vec3f{
    let dim=f.screen.zw;
    let inv=1./dim;
    let pos=uv*dim;
    let tc1=floor(pos-.5)+.5;
    let t=pos-tc1;
    let w0=t*(-.5+t*(1.-.5*t));
    let w1=1.+t*t*(-2.5+1.5*t);
    let w2=t*(.5+t*(2.-1.5*t));
    let w3=t*t*(-.5+.5*t);
    let w12=w1+w2;
    let off12=w2/max(w12,vec2f(1e-5));
    let half_px=inv*.5;
    let tc0=clamp((tc1-1.)*inv,half_px,vec2f(1.)-half_px);
    let tc3=clamp((tc1+2.)*inv,half_px,vec2f(1.)-half_px);
    let tc12=clamp((tc1+off12)*inv,half_px,vec2f(1.)-half_px);
    var r=vec3f(0.);
    r+=textureSampleLevel(history,interpolate_color,vec2f(tc12.x,tc0.y),0.).rgb*(w12.x*w0.y);
    r+=textureSampleLevel(history,interpolate_color,vec2f(tc0.x,tc12.y),0.).rgb*(w0.x*w12.y);
    r+=textureSampleLevel(history,interpolate_color,vec2f(tc12.x,tc12.y),0.).rgb*(w12.x*w12.y);
    r+=textureSampleLevel(history,interpolate_color,vec2f(tc3.x,tc12.y),0.).rgb*(w3.x*w12.y);
    r+=textureSampleLevel(history,interpolate_color,vec2f(tc12.x,tc3.y),0.).rgb*(w12.x*w3.y);
    let norm=w12.x*w0.y+w0.x*w12.y+w12.x*w12.y+w3.x*w12.y+w12.x*w3.y;
    return max(vec3f(0.),r/max(1e-5,norm));
}
@fragment fn temporal(v:Quad)->@location(0) vec4f{
    let uv=v.uv+f.lens.yz*vec2f(.5,-.5);
    let px=1./f.screen.xy;
    let current=textureSampleLevel(image,interpolate_color,uv,0.);
    // 3x3 neighborhood stats in tone-mapped YCoCg + closest-depth velocity dilation.
    let c_y=rgb_to_ycocg(taa_tonemap(max(vec3f(0.),current.rgb)));
    var m1=c_y;var m2=c_y*c_y;
    var lo_y=c_y;var hi_y=c_y;
    var min_d=current.w;var max_d=current.w;
    var best_uv=uv;
    var cross_x=vec3f(0.);var cross_y=vec3f(0.);
    var cross_lo=current.rgb;var cross_hi=current.rgb;
    for(var oy=-1;oy<=1;oy++){
        for(var ox=-1;ox<=1;ox++){
            if ox==0&&oy==0{continue;}
            let su=clamp(uv+vec2f(f32(ox),f32(oy))*px,px*.5,vec2f(1.)-px*.5);
            let s=textureSampleLevel(image,interpolate_color,su,0.);
            let sy=rgb_to_ycocg(taa_tonemap(max(vec3f(0.),s.rgb)));
            m1+=sy;m2+=sy*sy;
            lo_y=min(lo_y,sy);hi_y=max(hi_y,sy);
            if s.w<min_d{min_d=s.w;best_uv=su;}
            max_d=max(max_d,s.w);
            if oy==0{cross_x+=s.rgb;cross_lo=min(cross_lo,s.rgb);cross_hi=max(cross_hi,s.rgb);}
            if ox==0{cross_y+=s.rgb;cross_lo=min(cross_lo,s.rgb);cross_hi=max(cross_hi,s.rgb);}
        }
    }
    let movement_center=textureSampleLevel(vectors,interpolate_color,uv,0.);
    let movement_near=textureSampleLevel(vectors,interpolate_color,best_uv,0.);
    let velocity=movement_near.xy;
    let reactive=max(movement_center.z,movement_near.z*.5);
    let old=uv-velocity-f.aux.zw*vec2f(.5,-.5);
    let content=textureSampleLevel(history,interpolate_color,old,0.);
    let hist_rgb=sample_history_cr(old);

    let screen_motion=length((old-v.uv)*f.screen.xy);
    let tolerance=max(.32,current.w*.046);
    let stale=abs(current.w-content.w)>tolerance;
    let edge=max_d-min_d>tolerance;
    let margin=tolerance+(max_d-min_d)*.7*(1.-smoothstep(.012,.32,screen_motion));
    let support=content.w>=min_d-margin&&content.w<=max_d+margin;
    let jittered=any(f.lens.yz!=vec2f(0.));
    let adjacent=select(0.,1.-smoothstep(.25,1.45,screen_motion),edge&&support&&jittered);
    let base=(.89-reactive*.55)*(.42+.58*exp(-.078*screen_motion));
    let stable=select(0.,(1.-smoothstep(.012,.3,screen_motion))*
        (1.-smoothstep(.62,.91,reactive)),jittered);
    let still=stable*(1.-saturate(reactive));
    let weight=mix(select(mix(base,.885,stable),0.,stale),mix(.915-.14*reactive,.86,stable),adjacent);
    let k=select(weight,0.,any(abs(old-.5)>vec2f(.5))||f.settings.y>0u);
    if k<=0.{return current;}

    // Variance clipping in tone-mapped YCoCg space (Karis-weighted).
    let mean=m1*(1./9.);
    let sigma=sqrt(max(vec3f(0.),m2*(1./9.)-mean*mean));
    let moving=smoothstep(.05,1.7,screen_motion);
    let gamma=mix(mix(1.25,2.35,still),.90,max(moving,reactive*.75));
    let relax=vec3f(.003+still*.007,.0015+still*.0035,.0015+still*.0035)+still*.04*(hi_y-lo_y);
    let box_lo=max(lo_y-relax,mean-gamma*sigma);
    let box_hi=min(hi_y+relax,mean+gamma*sigma);
    let hist_y=rgb_to_ycocg(taa_tonemap(hist_rgb));
    let clipped_y=clip_aabb(box_lo,box_hi,hist_y);

    // Mild fractional-phase reconstruction compensation for sub-native upscaling.
    let phase=fract(uv*f.screen.xy-.5);
    let gain=phase*(1.-phase);
    let correction=(2.*current.rgb-cross_x)*gain.x+(2.*current.rgb-cross_y)*gain.y;
    let reach=min(current.rgb*.24+.002,(cross_hi-cross_lo)*.22);
    let upscale_boost=select(.45,.95,f.lens.w<.99);
    let delta=clamp(correction*mix(.42,upscale_boost,moving),-reach,reach);
    let corrected=select(current.rgb,max(vec3f(0.),current.rgb+delta),f.settings.y==0u&&jittered);
    let fresh=mix(corrected,current.rgb,stable*.94*(1.-k));
    let fresh_y=rgb_to_ycocg(taa_tonemap(fresh));
    let resolved=taa_untonemap(ycocg_to_rgb(mix(fresh_y,clipped_y,k)));
    return vec4f(max(vec3f(0.),resolved),current.w);
}
fn bloom_karis_weight(c:vec3f)->f32{
    return 1./(1.+luma(c));
}
fn bloom_threshold_color(c:vec3f)->vec3f{
    let br=max(c.r,max(c.g,c.b));
    let thr=f.display[3].w;
    let knee=max(thr*.5,.05);
    let soft=clamp(br-thr+knee,0.,2.*knee);
    let contrib=max(br-thr,(soft*soft)/(4.*knee+1e-5))/max(br,1e-5);
    return min(c*max(0.,contrib),vec3f(64.));
}
// Jimenez 13-tap Karis-averaged prefilter downsample (crushes single-pixel fireflies).
@fragment fn prefilter(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    let px=1./f.screen.zw;
    let a=source(uv+vec2f(-2.,-2.)*px);let b=source(uv+vec2f(0.,-2.)*px);let c=source(uv+vec2f(2.,-2.)*px);
    let d=source(uv+vec2f(-1.,-1.)*px);let e=source(uv+vec2f(1.,-1.)*px);
    let g=source(uv+vec2f(-2.,0.)*px); let h=source(uv);                  let i=source(uv+vec2f(2.,0.)*px);
    let j=source(uv+vec2f(-1.,1.)*px); let k=source(uv+vec2f(1.,1.)*px);
    let l=source(uv+vec2f(-2.,2.)*px); let m=source(uv+vec2f(0.,2.)*px); let n=source(uv+vec2f(2.,2.)*px);
    let q0=bloom_threshold_color((d+e+j+k)*.25);
    let q1=bloom_threshold_color((a+b+g+h)*.25);
    let q2=bloom_threshold_color((b+c+h+i)*.25);
    let q3=bloom_threshold_color((g+h+l+m)*.25);
    let q4=bloom_threshold_color((h+i+m+n)*.25);
    let w0=bloom_karis_weight(q0)*.5;
    let w1=bloom_karis_weight(q1)*.125;
    let w2=bloom_karis_weight(q2)*.125;
    let w3=bloom_karis_weight(q3)*.125;
    let w4=bloom_karis_weight(q4)*.125;
    let res=(q0*w0+q1*w1+q2*w2+q3*w3+q4*w4)/max(1e-5,w0+w1+w2+w3+w4);
    return vec4f(res,1.);
}
fn bloom_tap(uv:vec2f)->vec3f{return textureSampleLevel(bloom,interpolate_color,uv,0.).rgb;}
// Jimenez 13-tap progressive mip downsample.
@fragment fn bloom_down(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    let px=1./vec2f(textureDimensions(bloom));
    let a=bloom_tap(uv+vec2f(-2.,-2.)*px);let b=bloom_tap(uv+vec2f(0.,-2.)*px);let c=bloom_tap(uv+vec2f(2.,-2.)*px);
    let d=bloom_tap(uv+vec2f(-1.,-1.)*px);let e=bloom_tap(uv+vec2f(1.,-1.)*px);
    let g=bloom_tap(uv+vec2f(-2.,0.)*px); let h=bloom_tap(uv);                  let i=bloom_tap(uv+vec2f(2.,0.)*px);
    let j=bloom_tap(uv+vec2f(-1.,1.)*px); let k=bloom_tap(uv+vec2f(1.,1.)*px);
    let l=bloom_tap(uv+vec2f(-2.,2.)*px); let m=bloom_tap(uv+vec2f(0.,2.)*px); let n=bloom_tap(uv+vec2f(2.,2.)*px);
    var res=(d+e+j+k)*.125;
    res+=(a+c+l+n)*.03125;
    res+=(b+g+i+m)*.0625;
    res+=h*.125;
    return vec4f(res,1.);
}
// 9-tap tent upsample; hardware alpha blend mixes 0.5*up + 0.5*mip energy-conservingly.
@fragment fn bloom_up(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    let px=1.15/vec2f(textureDimensions(bloom));
    var c=bloom_tap(uv)*4.;
    c+=(bloom_tap(uv+vec2f(px.x,0.))+bloom_tap(uv-vec2f(px.x,0.))+
        bloom_tap(uv+vec2f(0.,px.y))+bloom_tap(uv-vec2f(0.,px.y)))*2.;
    c+=bloom_tap(uv+px)+bloom_tap(uv-px)+bloom_tap(uv+vec2f(px.x,-px.y))+bloom_tap(uv+vec2f(-px.x,px.y));
    return vec4f(c*(1./16.),.5);
}
fn display_rgb(input_rgb:vec3f,r2:f32)->vec3f{
    let balance=f.display[0];
    let gain=f.display[1];
    let lift=f.display[2];
    let vignette=1.-f.display[3].x*(.654*r2*r2+.11*r2);
    let v=max(vec3f(0.),input_rgb*(f.grade.y*vignette)*balance.rgb);
    var mapped=v;
    if balance.w==0.{
        mapped=sat3((v*(2.51*v+.03))/(v*(2.43*v+.59)+.14));
    }else if balance.w==1.{
        let peak=max(v.r,max(v.g,v.b));
        if peak>.72{
            let cap=1.-.0784/(peak-.44);
            let over=peak-cap;
            mapped=mix(v*(cap/peak),vec3f(cap),over/(over+3.));
        }
    }
    let contrast=f.display[4].y;
    if contrast!=1.{mapped=(mapped-.18)*contrast+.18;}
    let tinted=max(vec3f(0.),mix(vec3f(luma(mapped)),mapped,gain.w)*gain.rgb+lift.rgb);
    if lift.w==1.{return sat3(tinted);}
    return pow(sat3(tinted),vec3f(lift.w));
}
fn axial_depth(uv:vec2f,ray_distance:f32)->f32{
    let sensor=(uv*2.-1.)*f.optics.w*vec2f(f.screen.z/f.screen.w,1.);
    return max(.001,ray_distance*inverseSqrt(1.+dot(sensor,sensor)));
}
fn confusion_radius(depth:f32)->f32{
    return min(f.optics.z,abs(1.-f.optics.x/depth)*f.optics.y);
}

fn signed_confusion(depth:f32)->f32{
    return clamp((1.-f.optics.x/max(.001,depth))*f.optics.y,-f.optics.z,f.optics.z);
}
fn clamp_vel_px(v:vec2f,max_r:f32)->vec2f{
    let l=length(v);
    if l<=max_r||l<=1e-5{return v;}
    return v*(max_r/l);
}
// Stage 1 of McGuire/Guertin reconstruction motion blur: 16x16 TileMax reduction.
@compute @workgroup_size(16,16)
fn vel_tile_max(@builtin(global_invocation_id) gid:vec3u,@builtin(workgroup_id) wid:vec3u,@builtin(local_invocation_index) lid:u32){
    let out_dims=vec2u(f.screen.zw);
    var entry=vec4f(0.,0.,0.,1e6);
    if gid.x<out_dims.x&&gid.y<out_dims.y{
        let uv=(vec2f(gid.xy)+.5)/f.screen.zw;
        let v_coord=vec2i(clamp(uv*f.screen.xy,vec2f(0.),f.screen.xy-1.));
        let raw_v=textureLoad(vectors,v_coord,0).xy;
        // Half-shutter velocity vector in output pixels (clamped to max_radius_px).
        let v_px=clamp_vel_px(raw_v*(.5*f.motion_ctrl.x)*f.screen.zw,f.motion_ctrl.y);
        let d=textureLoad(image,vec2i(gid.xy),0).w;
        entry=vec4f(v_px,length(v_px),d);
    }
    tile_vel[lid]=entry;
    workgroupBarrier();
    for(var stride=128u;stride>0u;stride>>=1u){
        if lid<stride{
            let a=tile_vel[lid];
            let b=tile_vel[lid+stride];
            let best=select(a,b,b.z>a.z);
            tile_vel[lid]=vec4f(best.xyz,min(a.w,b.w));
        }
        workgroupBarrier();
    }
    if lid==0u{
        let td=textureDimensions(vel_out);
        if wid.x<td.x&&wid.y<td.y{
            textureStore(vel_out,vec2i(wid.xy),tile_vel[0]);
        }
    }
}
// Stage 2: 5x5 NeighborMax tile dilation (up to 32 px reach) so fast objects streak past silhouettes.
@compute @workgroup_size(8,8)
fn vel_neighbor_max(@builtin(global_invocation_id) gid:vec3u){
    let dims=textureDimensions(vel_out);
    if gid.x>=dims.x||gid.y>=dims.y{return;}
    let max_i=vec2i(dims)-1;
    var best=vec4f(0.,0.,0.,1e6);
    for(var oy=-2;oy<=2;oy++){
        for(var ox=-2;ox<=2;ox++){
            let c=clamp(vec2i(gid.xy)+vec2i(ox,oy),vec2i(0),max_i);
            let s=textureLoad(vel_tiles,c,0);
            let pick=select(best,s,s.z>best.z);
            best=vec4f(pick.xyz,min(best.w,s.w));
        }
    }
    textureStore(vel_out,vec2i(gid.xy),best);
}
fn mb_soft_depth(za:f32,zb:f32)->f32{
    let ext=max(.08,.04*min(za,zb));
    return sat(1.-(za-zb)/ext);
}
fn mb_cone(dist:f32,speed:f32)->f32{
    return sat(1.-dist/max(.5,speed));
}
fn mb_cyl(dist:f32,speed:f32)->f32{
    return 1.-smoothstep(.95*speed,1.05*speed+.001,dist);
}
// Stage 3: depth-aware per-object + camera reconstruction motion blur.
@fragment fn motion_blur(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    let center=textureSampleLevel(image,interpolate_color,uv,0.);
    let shutter=f.motion_ctrl.x;
    let max_r=f.motion_ctrl.y;
    if shutter<=.001||max_r<.5{return center;}
    let td=vec2i(textureDimensions(vel_tiles));
    let tile_xy=clamp(vec2i(v.pos.xy)/16,vec2i(0),td-1);
    let tile_v=textureLoad(vel_tiles,tile_xy,0).xy;
    let tile_len=length(tile_v);
    let center_v=clamp_vel_px(textureSampleLevel(vectors,interpolate_color,uv,0.).xy*(.5*shutter)*f.screen.zw,max_r);
    let center_len=length(center_v);
    if tile_len<.5&&center_len<.5{return center;}
    let inv_res=1./f.screen.zw;
    let samples=select(15,9,f.settings.x!=0u);
    let jitter_seed=select(v.pos.xy,v.pos.xy+vec2f(f32(f.counts.w&31u)*13.7,f32(f.counts.w&15u)*7.3),any(f.lens.yz!=vec2f(0.)));
    let jitter=fract(52.9829189*fract(dot(jitter_seed,vec2f(.06711056,.00583715))))-.5;
    var fg_sum=vec3f(0.);
    var fg_cov=0.;
    var bg_sum=vec3f(0.);
    var bg_w=0.;
    for(var i=0;i<samples;i++){
        let t=((f32(i)+.5+jitter*.65)/f32(samples))*2.-1.;
        // Alternate between dominant tile velocity and center velocity to preserve
        // fast foreground objects moving across a differently moving background.
        let use_center=(i&1)==1&&center_len>.5;
        let dir_v=select(tile_v,center_v,use_center);
        let off_px=dir_v*t;
        let dist_px=length(off_px);
        if dist_px<.15{continue;}
        let tc=clamp(uv+off_px*inv_res,inv_res*.5,vec2f(1.)-inv_res*.5);
        let sy=textureSampleLevel(image,interpolate_color,tc,0.);
        let vy=clamp_vel_px(textureSampleLevel(vectors,interpolate_color,tc,0.).xy*(.5*shutter)*f.screen.zw,max_r);
        let speed_y=length(vy);
        let fg=mb_soft_depth(sy.w,center.w);
        let bg=mb_soft_depth(center.w,sy.w);
        let a=fg*mb_cone(dist_px,speed_y);
        let b=bg*mb_cone(dist_px,center_len);
        let c_w=mb_cyl(dist_px,speed_y)*mb_cyl(dist_px,center_len);
        if center_len<.5{
            // Static pixel: accumulate moving foreground streak coverage without
            // letting background objects bleed over static foreground occluders.
            fg_sum+=sy.rgb*a;
            fg_cov+=a;
        }else{
            let w=a+b+c_w*2.;
            bg_sum+=sy.rgb*w;
            bg_w+=w;
        }
    }
    if center_len<.5{
        let cov=sat(fg_cov/(f32(samples)*.52));
        let fg_rgb=select(center.rgb,fg_sum/max(1e-5,fg_cov),fg_cov>1e-4);
        return vec4f(max(vec3f(0.),mix(center.rgb,fg_rgb,cov)),center.w);
    }
    let w_center=1./max(.5,center_len);
    let total=bg_sum+center.rgb*w_center;
    let norm=bg_w+w_center;
    return vec4f(max(vec3f(0.),total/max(1e-5,norm)),center.w);
}
// Half-resolution DoF prefilter: Karis-weighted HDR color + signed CoC (neg=near, pos=far).
@fragment fn dof_prefilter(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    let px=.5/f.screen.zw;
    let s0=textureSampleLevel(image,interpolate_color,uv+vec2f(-px.x,-px.y),0.);
    let s1=textureSampleLevel(image,interpolate_color,uv+vec2f(px.x,-px.y),0.);
    let s2=textureSampleLevel(image,interpolate_color,uv+vec2f(-px.x,px.y),0.);
    let s3=textureSampleLevel(image,interpolate_color,uv+vec2f(px.x,px.y),0.);
    let c0=signed_confusion(axial_depth(uv+vec2f(-px.x,-px.y),s0.w));
    let c1=signed_confusion(axial_depth(uv+vec2f(px.x,-px.y),s1.w));
    let c2=signed_confusion(axial_depth(uv+vec2f(-px.x,px.y),s2.w));
    let c3=signed_confusion(axial_depth(uv+vec2f(px.x,px.y),s3.w));
    let w0=1./(1.+luma(s0.rgb));
    let w1=1./(1.+luma(s1.rgb));
    let w2=1./(1.+luma(s2.rgb));
    let w3=1./(1.+luma(s3.rgb));
    let rgb=(s0.rgb*w0+s1.rgb*w1+s2.rgb*w2+s3.rgb*w3)/max(1e-5,w0+w1+w2+w3);
    let min_c=min(min(c0,c1),min(c2,c3));
    let avg_c=(c0+c1+c2+c3)*.25;
    let coc=select(avg_c,min_c,min_c<-.35);
    return vec4f(max(vec3f(0.),rgb),coc);
}
// Dilate maximum foreground (near-field) CoC over a 3x3 neighborhood of 8x8 half-res tiles
// so blurry foreground objects bleed softly across sharp in-focus silhouettes.
@compute @workgroup_size(8,8)
fn dof_near_dilate(@builtin(global_invocation_id) gid:vec3u){
    let tdims=textureDimensions(dof_tile_out);
    if gid.x>=tdims.x||gid.y>=tdims.y{return;}
    let idims=vec2i(textureDimensions(image));
    let base=vec2i(gid.xy)*8;
    var max_near=0.;
    for(var oy=-8;oy<16;oy+=2){
        for(var ox=-8;ox<16;ox+=2){
            let p=clamp(base+vec2i(ox,oy),vec2i(0),idims-1);
            let coc=textureLoad(image,p,0).a;
            max_near=max(max_near,-coc);
        }
    }
    // Exact center-tile stride-1 pass preserves thin foreground strands.
    for(var oy=0;oy<8;oy++){
        for(var ox=0;ox<8;ox++){
            let p=clamp(base+vec2i(ox,oy),vec2i(0),idims-1);
            let coc=textureLoad(image,p,0).a;
            max_near=max(max_near,-coc);
        }
    }
    textureStore(dof_tile_out,vec2i(gid.xy),vec4f(max_near,0.,0.,0.));
}
struct DofOut{
    @location(0) near:vec4f,
    @location(1) far:vec4f,
}
fn aperture_scale(angle:f32,blades:f32)->f32{
    if blades<5.{return 1.;}
    let sector=TAU/blades;
    let rel=angle-floor(angle/sector)*sector-sector*.5;
    return cos(sector*.5)/max(.35,cos(rel));
}
// Two-layer golden-angle Vogel disk bokeh gather (separated Near and Far fields).
@fragment fn dof_bokeh(v:Quad)->DofOut{
    let uv=v.uv;
    let dims=vec2f(textureDimensions(image));
    let inv=1./dims;
    let c0=textureSampleLevel(image,interpolate_color,uv,0.);
    let tdims=vec2i(textureDimensions(dof_tile_in));
    let tile_xy=clamp(vec2i(v.pos.xy)/8,vec2i(0),tdims-1);
    let tile_near=textureLoad(dof_tile_in,tile_xy,0).r;
    let far_r=max(0.,c0.a);
    let near_r=max(tile_near,max(0.,-c0.a));
    if far_r<.35&&near_r<.35{
        return DofOut(vec4f(0.),vec4f(c0.rgb,0.));
    }
    let blades=f.motion_ctrl.z;
    let n=select(32u,16u,f.settings.x!=0u);
    let max_r=max(far_r,near_r);
    // Half-res texels are 2 output pixels wide.
    let half_px_scale=.5;
    var far_sum=select(vec3f(0.),c0.rgb,far_r>=.35);
    var far_w=select(0.,1.,far_r>=.35);
    var near_sum=vec3f(0.);
    var near_w=0.;
    var near_hits=0.;
    for(var i=0u;i<n;i++){
        let ang=f32(i)*2.3999632;
        let radial=sqrt((f32(i)+.5)/f32(n))*aperture_scale(ang,blades);
        let dir=vec2f(cos(ang),sin(ang));
        if far_r>=.35{
            let d_out=far_r*radial;
            let tc=clamp(uv+dir*(d_out*half_px_scale)*inv,inv*.5,vec2f(1.)-inv*.5);
            let s=textureSampleLevel(image,interpolate_color,tc,0.);
            if s.a>.25{
                let coc_w=smoothstep(d_out-.85,d_out+.85,s.a);
                let hi_w=1.+.35*sat(luma(s.rgb)-.9);
                let w=coc_w*hi_w;
                far_sum+=s.rgb*w;
                far_w+=w;
            }
        }
        if near_r>=.35{
            let d_out=near_r*radial;
            let tc=clamp(uv+dir*(d_out*half_px_scale)*inv,inv*.5,vec2f(1.)-inv*.5);
            let s=textureSampleLevel(image,interpolate_color,tc,0.);
            let tap_near=max(0.,-s.a);
            if tap_near>.35{
                let cov=smoothstep(d_out-1.15,d_out+1.15,tap_near);
                let hi_w=1.+.35*sat(luma(s.rgb)-.9);
                near_sum+=s.rgb*cov*hi_w;
                near_w+=cov*hi_w;
                near_hits+=cov;
            }
        }
    }
    let far_rgb=select(c0.rgb,far_sum/max(1e-5,far_w),far_w>1e-4);
    let far_alpha=smoothstep(.35,1.8,far_r);
    let near_rgb=select(vec3f(0.),near_sum/max(1e-5,near_w),near_w>1e-4);
    let near_alpha=sat((near_hits/f32(n))*1.65)*smoothstep(.35,1.8,near_r);
    return DofOut(vec4f(max(vec3f(0.),near_rgb),near_alpha),vec4f(max(vec3f(0.),far_rgb),far_alpha));
}
fn transfer(c:vec3f)->vec3f{
    if f.grid_params.w>.5{return c;}
    return select(12.92*c,1.055*pow(c,vec3f(1./2.4))-.055,c>vec3f(.0031308));
}
fn soft_bloom(uv:vec2f)->vec3f{
    // Sample the pre-accumulated 5-mip bloom pyramid at mip 0 with a 4-tap half-texel tent.
    let px=.5/vec2f(textureDimensions(bloom));
    return .25*(bloom_tap(uv+px)+bloom_tap(uv-px)+bloom_tap(uv+vec2f(px.x,-px.y))+bloom_tap(uv+vec2f(-px.x,px.y)));
}
@fragment fn present(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    if f.settings.z==4u{return vec4f(textureLoad(image,vec2i(uv*vec2f(textureDimensions(image))),0).rgb,1.);}
    if f.settings.z!=0u{return vec4f(transfer(sat3(source(uv)*f.grade.y)),1.);}
    let pixel=textureSampleLevel(image,interpolate_color,uv,0.);
    let c=pixel.rgb;
    let px=1./f.screen.zw;
    let a=source(uv+vec2f(px.x,0.));let b=source(uv-vec2f(px.x,0.));
    let h=source(uv+vec2f(0.,px.y));let e=source(uv-vec2f(0.,px.y));
    let avg=(a+b+h+e)*.25;
    let limit=max(vec3f(.014),c*.16);
    let sharp=c+clamp((c-avg)*f.display[3].y,-limit,limit);
    let distance_to_focus=distance(f.eye.xyz,f.view.xyz);
    let blur=f.aux.x*smoothstep(.36,1.82,abs(pixel.w-distance_to_focus)/max(.1,distance_to_focus));
    var focused=sharp;
    if f.optics.x>0.{
       let coc=signed_confusion(axial_depth(uv,pixel.w));
       let far_dof=textureSampleLevel(dof_far_tex,interpolate_color,uv,0.);
       let near_dof=textureSampleLevel(dof_near_tex,interpolate_color,uv,0.);
       focused=mix(sharp,far_dof.rgb,smoothstep(.35,1.8,coc)*far_dof.a);
       focused=mix(focused,near_dof.rgb,near_dof.a);
    }else if blur>.004{
       var total=vec3f(0.);
       for(var i=0;i<10;i++){
           let angle=f32(i)*2.399963;
           let d=px*vec2f(cos(angle),sin(angle))*(1.73+f32(i)*.64);
           total+=source(uv+d*blur);
       }
       focused=mix(sharp,total*.1,min(.921,blur));
    }
    var hdr=focused;
    if f.display[3].z>0.{hdr+=f.display[3].z*soft_bloom(uv);}
    let auto_gain=select(1.,clamp(exposure_read.state.x,.01,64.),f.display[4].z>.5);
    let r=dot(uv-.5,uv-.5);
    let grain=(hash2(v.pos.xy)-.5)*(f.display[4].x/255.);
    let color=transfer(display_rgb(hdr*auto_gain,r))+grain;
    return vec4f(color,1.);
}
// 64-bin log2 luminance histogram ([-8, +8] EV) sampled at half resolution.
@compute @workgroup_size(16,16)
fn histogram_build(@builtin(global_invocation_id) gid:vec3u,@builtin(local_invocation_index) lid:u32){
    if lid<64u{atomicStore(&hist_local[lid],0u);}
    workgroupBarrier();
    let dims=textureDimensions(image);
    let px=gid.xy*2u;
    if px.x<dims.x&&px.y<dims.y{
        let rgb=max(vec3f(0.),textureLoad(image,vec2i(px),0).rgb);
        let y=luma(rgb);
        var bin=0u;
        if y>1e-4{
            let norm=clamp((log2(y)+8.)*(1./16.),0.,1.);
            bin=1u+min(62u,u32(norm*62.+.5));
        }
        let uv=(vec2f(px)+.5)/vec2f(dims);
        let w=select(1u,2u,length(uv-.5)<.28);
        atomicAdd(&hist_local[bin],w);
    }
    workgroupBarrier();
    if lid<64u{
        let count=atomicLoad(&hist_local[lid]);
        if count>0u{atomicAdd(&exposure_buf.bins[lid],count);}
    }
}
// Trimmed-histogram eye adaptation (ignores bottom 10% and top 15% outliers)
// and clears histogram bins atomically for the next frame.
@compute @workgroup_size(64)
fn histogram_adapt(@builtin(local_invocation_index) lid:u32){
    hist_bins[lid]=atomicExchange(&exposure_buf.bins[lid],0u);
    workgroupBarrier();
    if lid!=0u{return;}
    var total=0u;
    for(var i=0u;i<64u;i++){total+=hist_bins[i];}
    if total==0u{return;}
    let lo_cut=u32(f32(total)*.10);
    let hi_cut=u32(f32(total)*.85);
    var seen=0u;
    var weighted=0.;
    var kept=0u;
    for(var i=0u;i<64u;i++){
        let c=hist_bins[i];
        let next=seen+c;
        let a=max(seen,lo_cut);
        let b=min(next,hi_cut);
        if b>a&&i>0u{
            let n=b-a;
            let ev=-8.+(f32(i)-1.)*(16./62.);
            weighted+=ev*f32(n);
            kept+=n;
        }
        seen=next;
    }
    let avg_ev=select(-2.,weighted/f32(kept),kept>0u);
    let avg_lum=exp2(avg_ev);
    let key=max(.02,f.exposure_ctrl.x);
    let goal=clamp(key/max(avg_lum,1e-4),f.exposure_ctrl.y,f.exposure_ctrl.z);
    let dt=clamp(abs(f.eye.w-f.view.w),1./120.,.25);
    let rate=1.-exp(-dt*max(.05,f.exposure_ctrl.w));
    let has_prev=exposure_buf.state.w>.5&&f.settings.y==0u;
    let adapted=select(goal,mix(exposure_buf.state.x,goal,rate),has_prev);
    exposure_buf.state=vec4f(adapted,goal,avg_lum,1.);
}
fn sat3(c:vec3f)->vec3f{return clamp(c,vec3f(0.),vec3f(1.));}
