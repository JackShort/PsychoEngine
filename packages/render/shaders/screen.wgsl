// Opaque HDR inputs are never bound as attachments in the water and compositing pass.
@group(0) @binding(1) var image:texture_2d<f32>;
@group(0) @binding(2) var vectors:texture_2d<f32>;
@group(0) @binding(3) var depth_map:texture_depth_2d;
@group(0) @binding(4) var interpolate_color:sampler;
@group(0) @binding(5) var history:texture_2d<f32>;
@group(0) @binding(6) var bloom:texture_2d<f32>;
@group(0) @binding(7) var contact_map:texture_2d<u32>;
// The near and far sun cascades as layers 0 and 1 (sun_pair.rs).
@group(0) @binding(8) var sun_shadows:texture_depth_2d_array;
@group(0) @binding(9) var contact_out:texture_storage_2d<r32uint,write>;
@group(0) @binding(10) var bloom_in_a:texture_2d<f32>;
@group(0) @binding(12) var bloom_in_b:texture_2d<f32>;
struct ExposureState { bins:array<atomic<u32>,64>, state:vec4f }
struct ExposureRead { bins:array<u32,64>, state:vec4f }
@group(0) @binding(14) var<storage,read_write> exposure_buf:ExposureState;
@group(0) @binding(15) var<storage,read> exposure_read:ExposureRead;
// Optional 32^3 3D Color Grading LUT (`present_lut` only; 6/16 sampled textures,
// preserving `present` and `present_aloft` bind group layouts bit-identically).
@group(0) @binding(16) var color_lut:texture_3d<f32>;
struct SSRProbe { pos:vec4u, sh0:vec4u, sh1:vec4u, vis:vec4u }
@group(0) @binding(18) var vel_tiles:texture_2d<f32>;
@group(0) @binding(19) var dof_near_tex:texture_2d<f32>;
@group(0) @binding(20) var dof_far_tex:texture_2d<f32>;
@group(0) @binding(21) var dof_tile_out:texture_storage_2d<r32float,write>;
@group(0) @binding(24) var dof_tile_in:texture_2d<f32>;
@group(0) @binding(26) var<storage,read> gi_probes:array<SSRProbe>;
@group(0) @binding(35) var vel_out:texture_storage_2d<rgba16float,write>;
@group(0) @binding(48) var cloud_color:texture_2d<f32>;
@group(0) @binding(49) var cloud_meta:texture_2d<f32>;
@group(0) @binding(50) var ssgi_in:texture_2d<f32>;
@group(0) @binding(51) var ssgi_out:texture_storage_2d<rgba16float,write>;
@group(0) @binding(52) var ssgi_gbuf:texture_2d<u32>;
// The airborne particles at render scale: their light, and in alpha the share of the
// scene that shows through. `particle_hidden` is the opacity that things in front hide.
@group(0) @binding(54) var particle_layer:texture_2d<f32>;
@group(0) @binding(55) var particle_hidden:texture_2d<f32>;
@group(1) @binding(0) var indirect_gbuf:texture_2d<u32>;
@group(1) @binding(1) var ssgi_map:texture_2d<f32>;
// What the transparent pass drew over the opaque scene: its mean distance
// times the share of the pixel it hides, and that share.
@group(1) @binding(2) var veil_map:texture_2d<f32>;
// W12-WIRE-1 opt-in live MegaLights direct radiance + ReSTIR GI/PT indirect radiance
// textures and compose control uniform (`compose_lit_w12` ONLY — `compose_lit` keeps
// its exact 3-entry `@group(1)` layout for `target_pass.blood` and all existing callers).
@group(1) @binding(3) var w12_megalights_tex:texture_2d<f32>;
@group(1) @binding(4) var w12_restir_gi_tex:texture_2d<f32>;
@group(1) @binding(5) var<uniform> w12_compose_u:vec4f;
var<workgroup> hist_local:array<atomic<u32>,64>;
var<workgroup> hist_bins:array<u32,64>;
var<workgroup> tile_vel:array<vec4f,256>;

fn load_ssgi_gbuf(ipx:vec2i)->vec4u{
   let dim=vec2i(textureDimensions(ssgi_gbuf));
   if dim.x<=1&&dim.y<=1{return vec4u(0u);}
   return textureLoad(ssgi_gbuf,clamp(ipx,vec2i(0),dim-vec2i(1)),0);
}
fn load_indirect_gbuf(ipx:vec2i)->vec4u{
   let dim=vec2i(textureDimensions(indirect_gbuf));
   if dim.x<=1&&dim.y<=1{return vec4u(0u);}
   return textureLoad(indirect_gbuf,clamp(ipx,vec2i(0),dim-vec2i(1)),0);
}
fn source(uv:vec2f)->vec3f{return textureSampleLevel(image,interpolate_color,uv,0.).rgb;}
fn z_at(uv:vec2f)->f32{
    let p=vec2i(clamp(uv*f.screen.xy,vec2f(0.),f.screen.xy-1.));
    return textureLoad(depth_map,p,0);
}
fn ssr_probe_dir(pos_w:u32,sh0:vec4u,sh1_xy:vec2u,n:vec3f)->vec3f{
    let r0=unpack2x16float(sh0.x);let r1=unpack2x16float(sh0.y);
    let x0=unpack2x16float(sh0.z);let x1=unpack2x16float(sh0.w);
    let y0=unpack2x16float(sh1_xy.x);let y1=unpack2x16float(sh1_xy.y);
    // As probe_light in light.wgsl.
    let balance=vec3f(bitcast<vec3i>(vec3u(pos_w<<18u,pos_w<<9u,pos_w))>>vec3u(23u))*(1./255.);
    let x=vec3f(x0,x1.x);let y=vec3f(y0,y1.x);let z=vec3f(r1.y,x1.y,y1.y);
    let all=vec3f(r0,r1.x)*(1.+dot(balance,n*n));
    let s=n*abs(n);
    return max(vec3f(0.),max(all+n.x*x+n.y*y+n.z*z,.6*(all+s.x*x+s.y*y+s.z*z)));
}
// How much a probe counts: see probe_there in light.wgsl.
fn ssr_probe_there(w:u32)->f32{return f32(w&1u)*(1.-f32((w>>1u)&15u)*(1./15.));}
// Evaluate the 64-byte FP16 GI probe field as an indoor/local reflection fallback
// whenever a screen-space reflection ray misses or exits the viewport.
fn ssr_probe_gather(p:vec3f,r:vec3f,level:u32)->vec4f{
    let share=grid_weight(p,level);
    if share<=.001{return vec4f(0.);}
    let dims=grid_dims(level);
    let origin=grid_origin(level);
    let shift=f.grid_shift[level].xyz&vec3u(0xffffu);
    let u=(p+r*min(.25,.2*origin.w)-origin.xyz)/grid_spacing(level);
    let b=clamp(u,vec3f(0.),vec3f(dims.xyz)-1.001);
    let w=fract(b);
    let lo=grid_wrap(vec3u(floor(b)),shift,dims);
    let hi=grid_wrap(vec3u(floor(b))+1u,shift,dims);
    let first=grid_first(level);
    var acc=vec4f(0.);
    for(var j=0u;j<8u;j++){
        let k=(vec3u(j)&vec3u(1u,2u,4u))!=vec3u(0u);
        let t=select(1.-w,w,k);
        let slot=select(lo,hi,k);
        let idx=first+slot.x+dims.x*(slot.z+slot.y*dims.z);
        let pos_w=gi_probes[idx].pos.w;
        let tap=t.x*t.y*t.z*ssr_probe_there(pos_w);
        if tap>0.{acc+=vec4f(ssr_probe_dir(pos_w,gi_probes[idx].sh0,gi_probes[idx].sh1.xy,r)*tap,tap);}
    }
    if acc.w<.001{return vec4f(0.);}
    return vec4f(acc.xyz/acc.w,share*sat(acc.w*2.));
}
fn ssr_fallback(p:vec3f,r:vec3f,sky:vec3f)->vec3f{
    if f.settings.w==3u{return sky;}
    // Fine, coarse and wide probes in turn, as in `indirect`.
    var probe=vec4f(0.);
    for(var i=0u;i<3u&&probe.w<.999;i++){
        let next=ssr_probe_gather(p,r,select(1u-i,2u,i==2u));
        let t=(1.-probe.w)*next.w;
        probe=vec4f(probe.rgb+next.rgb*t,probe.w+t);
    }
    probe=vec4f(probe.rgb/max(probe.w,.001),probe.w);
    if probe.w<=.001{return sky;}
    let sky_vis=sat(.18+r.y*.85);
    let combined=mix(probe.rgb,sky,sky_vis*.55);
    return mix(sky,combined,probe.w);
}
// Depth-discontinuity-safe geometric normal from four neighbor taps. Each
// axis keeps the shorter of its two differences, so a silhouette cannot
// tilt the plane of the nearer surface. Zero means no stable plane.
fn depth_normal_fast(ipx:vec2i,cam_ray:vec3f,axial_c:f32)->vec3f{
   let px=1./f.screen.xy;
   let max_i=vec2i(f.screen.xy)-vec2i(1);
   let n=camera_near();let far=camera_far();
   let nf=n*far;let fmn=far-n;
   let p_rel=cam_ray*axial_c;
   let z_r=textureLoad(depth_map,vec2i(min(ipx.x+1,max_i.x),ipx.y),0);
   let z_l=textureLoad(depth_map,vec2i(max(ipx.x-1,0),ipx.y),0);
   let dx_ray=f.inv_clip[0].xyz*(2.*px.x);
   let dr=(cam_ray+dx_ray)*(nf/max(1e-7,n+z_r*fmn))-p_rel;
   let dl=p_rel-(cam_ray-dx_ray)*(nf/max(1e-7,n+z_l*fmn));
   let left2=dot(dl,dl);let right2=dot(dr,dr);
   let dx=select(dl,dr,right2<left2);
   let min_x2=min(left2,right2);
   let z_u=textureLoad(depth_map,vec2i(ipx.x,min(ipx.y+1,max_i.y)),0);
   let z_d=textureLoad(depth_map,vec2i(ipx.x,max(ipx.y-1,0)),0);
   let dy_ray=f.inv_clip[1].xyz*(-2.*px.y);
   let du=(cam_ray+dy_ray)*(nf/max(1e-7,n+z_u*fmn))-p_rel;
   let dd=p_rel-(cam_ray-dy_ray)*(nf/max(1e-7,n+z_d*fmn));
   let down2=dot(dd,dd);let up2=dot(du,du);
   let dy=select(dd,du,up2<down2);
   let raw_n=cross(dy,dx);
   let nn=dot(raw_n,raw_n);
   if nn<=1e-8*min_x2*min(down2,up2){return vec3f(0.);}
   return raw_n*inverseSqrt(nn);
}
fn depth_normal(uv:vec2f,p:vec3f)->vec3f{
   let ipx=vec2i(clamp(uv*f.screen.xy,vec2f(0.),f.screen.xy-1.));
   let cam_ray=camera_ray(uv);
   let axial_c=camera_axial(textureLoad(depth_map,ipx,0));
   return depth_normal_fast(ipx,cam_ray,axial_c);
}
// Cosine-weighted visibility of the arc between the view vector and one
// horizon at angle h, for a projected normal at angle g in the same slice.
fn occlusion_arc_cs(h:f32,g:f32,cg:f32,sg:f32)->f32{
   return .25*(-cos(2.*h-g)+cg+2.*h*sg);
}
// Period of the occlusion pattern in texels: the tent of contact_filter is two
// boxes of this width, one after the other.
const OCCLUSION_TILE:u32=3u;
// Horizon-based ambient occlusion in world units (Jimenez et al. 2016).
// Every slice is a plane through the view vector. Both horizons start at
// the tangent plane and only rise for depth samples inside the radius.
// The result is the visible share of the cosine lobe: visible arcs over
// the same slices' unoccluded arcs, so an open plane returns exactly one
// at any slope and any slice count.
fn ambient_occlusion(uv:vec2f,p:vec3f,gn:vec3f,d:f32,z:f32,px_pos:vec2f)->f32{
   let radius=f.occlusion.x;
   if radius<=0.||f.occlusion.y<=0.||d>=f.occlusion_range.y||dot(gn,gn)<.5{return 1.;}
   let view=(f.eye.xyz-p)/d;
   let reach=min(radius*f.lens.x/d,f.occlusion_range.z);
   if reach<2.{return 1.;}
   // Honor the configured quality-tier slice count directly (Standard=3, Low=2,
   // offline film=configured). Avoiding hoisted ray vectors keeps live VGPRs low
   // for high Apple Silicon occupancy in both contact_half & compose_lit.
   let film_ao=f.aux.x<0.;
   let slices=u32(f.occlusion.z);
   let steps=u32(f.occlusion.w);
   if slices==0u||steps==0u{return 1.;}
   let px=1./f.screen.xy;
   let tile=vec2u(px_pos)%OCCLUSION_TILE;
   let third=vec2u(tile.x+tile.y,tile.x+2u*tile.y)%OCCLUSION_TILE;
   let nine=f32(OCCLUSION_TILE*OCCLUSION_TILE);
   var phase=(f32(OCCLUSION_TILE*third.x+third.y)+.5)/nine;
   var stride=(f32(OCCLUSION_TILE*third.y+third.x)+.5)/nine;
   if film_ao{
      let frame=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
      phase=fract(52.9829189*fract(dot(px_pos,vec2f(.06711056,.00583715)))+frame);
      stride=fract(52.9829189*fract(dot(px_pos+vec2f(47.,17.),vec2f(.00583715,.06711056)))+frame*1.7);
   }
   let stagger=.35+.65*stride;
   let limit=1./(radius*radius);
   let inv_slices=PI/f32(slices);
   let inv_steps=1./f32(steps);
   var seen=0.;var open=0.;
   for(var i=0u;i<slices;i++){
      let phi=(f32(i)+phase)*inv_slices;
      let dir=vec2f(cos(phi),sin(phi));
      let ahead=point(uv+dir*px*4.,z)-p;
      let across=ahead-view*dot(ahead,view);
      let aa=dot(across,across);
      if aa<1e-14{continue;}
      let tangent=across*inverseSqrt(aa);
      let axis=cross(tangent,view);
      let flat_n=gn-axis*dot(gn,axis);
      let len=length(flat_n);
      if len<1e-4{continue;}
      let g=clamp(atan2(dot(flat_n,tangent),dot(flat_n,view)),-1.52,1.52);
      let sg=sin(g);let cg=cos(g);
      var high=vec2f(-sg,sg);
      for(var j=0u;j<steps;j++){
         let s=(f32(j)+stagger)*inv_steps;
         let offset=dir*px*max(1.,reach*s*s);
         for(var k=0u;k<2u;k++){
            let suv=uv+select(offset,-offset,k==1u);
            if any(abs(suv-.5)>=vec2f(.5)){continue;}
            let sz=z_at(suv);
            if sz<=0.{continue;}
            let h=point(suv,sz)-p;
            let hh=dot(h,h);
            let rise=dot(h,view)*inverseSqrt(max(hh,1e-10))-.03;
            let near=sat(1.-hh*limit);
            high[k]=max(high[k],mix(select(-sg,sg,k==1u),rise,near*near));
         }
      }
      let h_plus=min(acos(clamp(high.x,-1.,1.)),g+1.5707963);
      let h_minus=max(-acos(clamp(high.y,-1.,1.)),g-1.5707963);
      seen+=len*(occlusion_arc_cs(h_plus,g,cg,sg)+occlusion_arc_cs(h_minus,g,cg,sg));
      open+=len*(cg+g*sg);
   }
   if open<1e-5{return 1.;}
   let fade=(1.-smoothstep(f.occlusion_range.x,f.occlusion_range.y,d))*smoothstep(2.,4.,reach);
   return 1.-f.occlusion.y*fade*(1.-sat(seen/open));
}
// How strongly a pixel reflects the screen. Below zero it also says that its
// model casts no shadow.
fn reflection_strength(w:f32)->f32{return select(w,-1.-w,w<0.);}
// Directional screen-space contact shadow: closes shadow-map bias gaps on
// sun-lit ground contacts without darkening already-shadowed interiors.
fn sun_contact_shadow(uv:vec2f,p:vec3f,gn:vec3f,d:f32,px_pos:vec2f)->f32{
   if f.sun.w<=.01||f.sun.y<=.04||d>=48.||dot(gn,gn)<.5{return 1.;}
   let ndl=dot(gn,f.sun.xyz);
   if ndl<=.05{return 1.;}
   // Skip surfaces already occluded by the sun shadow map (e.g. indoor rooms).
   let sc=f.sun_near*vec4f(p+gn*(.55*f.grade.z)+f.sun.xyz*(.35*f.grade.z),1.);
   let suv=sc.xy/max(sc.w,.000001)*vec2f(.5,-.5)+.5;
   if all(suv>vec2f(.005))&&all(suv<vec2f(.995))&&sc.z>=0.&&sc.z<=1.{
      if textureSampleCompareLevel(sun_shadows,local_filter,suv,0,sc.z)<.18{return 1.;}
   }
   let steps=select(8,5,f.settings.x!=0u);
   let reach=clamp(d*.032,.16,.58);
   let dt=reach/f32(steps);
   let inv_reach=1./reach;
   let jitter=fract(52.9829189*fract(dot(px_pos,vec2f(.06711056,.00583715))));
   let bias=clamp(.008+d*.0015,.008,.055);
   let clip_p=f.clip*vec4f(p,1.);
   let clip_dir=f.clip*vec4f(f.sun.xyz,0.);
   let clip_step=clip_dir*dt;
   let near_z=camera_near();let far_z=camera_far();
   let nf=near_z*far_z;let fmn=far_z-near_z;
   let fmax=f.screen.xy-1.;
   var dist=(.35+jitter*.65)*dt;
   var u=clip_p+clip_dir*dist;
   var occ=.0;
   for(var i=0;i<steps;i++){
      let v=uv_for(u);
      if u.w<near_z||u.w>far_z||any(abs(v-.5)>vec2f(.498)){break;}
      let vp=vec2i(clamp(v*f.screen.xy,vec2f(0.),fmax));
      let sz=textureLoad(depth_map,vp,0);
      if sz>0.{
         let gap=u.w-nf/max(1e-7,near_z+sz*fmn);
         let thick=clamp(.045+dist*.32,.045,.28);
         if gap>bias&&gap<thick&&textureLoad(vectors,vp,0).w>=0.{
            let edge_fade=sat((.5-max(abs(v.x-.5),abs(v.y-.5)))*16.);
            let depth_fade=1.-smoothstep(thick*.62,thick,gap);
            let ray_fade=1.-smoothstep(.58,1.,dist*inv_reach);
            occ=max(occ,edge_fade*depth_fade*ray_fade);
            if occ>.95{break;}
         }
      }
      dist+=dt;
      u+=clip_step;
   }
   if occ<=0.{return 1.;}
   let sun_l=luma(sunlight())*ndl;
   let amb_l=luma(sky_ambient())+.18;
   let share=sat(sun_l/(sun_l+amb_l));
   let dist_fade=1.-smoothstep(34.,48.,d);
   return 1.-occ*share*.78*dist_fade;
}
// Max finite FP16 sentinel written to `contact_map` for sky (`z <= 0`) so
// half-res depth-aware filters and `shafts` recognize sky at any `camera_far()`.
const CONTACT_SKY_DEPTH:f32=65504.;
// One half-resolution texel: 8-bit ambient visibility, 8-bit sun contact
// visibility and the FP16 eye distance used by the depth-aware filters.
fn pack_contact(ao:f32,sun:f32,d:f32)->vec4u{
   let depth=pack2x16float(vec2f(min(d,CONTACT_SKY_DEPTH),0.))&0xffffu;
   return vec4u(u32(round(sat(ao)*255.))|(u32(round(sat(sun)*255.))<<8u)|(depth<<16u),0u,0u,0u);
}
fn unpack_contact(bits:u32)->vec3f{
   return vec3f(f32(bits&255u)*(1./255.),f32((bits>>8u)&255u)*(1./255.),unpack2x16float(bits>>16u).x);
}
// Metres from the eye up to which surfaces keep light and sky from each other.
const CONTACT_REACH=112.;
// Half-resolution ambient occlusion + directional contact shadow prepass
// (4x fewer pixels than the composition pass that consumes them).
@compute @workgroup_size(8,8)
fn contact_half(@builtin(global_invocation_id) gid:vec3u){
   let cdim=textureDimensions(contact_out);
   if gid.x>=cdim.x||gid.y>=cdim.y{return;}
   let fdim=vec2i(f.screen.xy);
   let px_i=min(vec2i(gid.xy*2u),fdim-vec2i(1));
   let uv=(vec2f(px_i)+.5)/f.screen.xy;
   let z=textureLoad(depth_map,px_i,0);
   if z<=0.{
      textureStore(contact_out,vec2i(gid.xy),pack_contact(1.,1.,CONTACT_SKY_DEPTH));
      return;
   }
   let cam_ray=camera_ray(uv);
   let axial=camera_axial(z);
   let p_rel=cam_ray*axial;
   let p=f.eye.xyz+p_rel;
   let d=max(.001,length(p_rel));
   var terms=vec2f(1.);
   if d<CONTACT_REACH{
      let gn=depth_normal_fast(px_i,cam_ray,axial);
      terms=vec2f(ambient_occlusion(uv,p,gn,d,z,vec2f(gid.xy)),sun_contact_shadow(uv,p,gn,d,vec2f(gid.xy)));
   }
   textureStore(contact_out,vec2i(gid.xy),pack_contact(terms.x,terms.y,min(d,65000.)));
}
// Slope-aware 5x5 tent over the traced texels. Its weights 1 2 3 2 1 cancel a
// pattern that repeats every OCCLUSION_TILE texels. Zero-stack, zero-barrier
// L1-cached streaming preserves sky/far early-out without workgroup sync stalls.
@compute @workgroup_size(8,8)
fn contact_filter(@builtin(global_invocation_id) gid:vec3u){
   let cdim=textureDimensions(contact_out);
   if gid.x>=cdim.x||gid.y>=cdim.y{return;}
   let at=vec2i(gid.xy);
   let own=textureLoad(contact_map,at,0).x;
   let mid=unpack_contact(own);
   if mid.z>CONTACT_REACH*1.1{textureStore(contact_out,at,vec4u(own));return;}
   let cmax=vec2i(cdim)-vec2i(1);
   let east=unpack2x16float(textureLoad(contact_map,vec2i(min(at.x+1,cmax.x),at.y),0).x>>16u).x-mid.z;
   let west=mid.z-unpack2x16float(textureLoad(contact_map,vec2i(max(at.x-1,0),at.y),0).x>>16u).x;
   let south=unpack2x16float(textureLoad(contact_map,vec2i(at.x,min(at.y+1,cmax.y)),0).x>>16u).x-mid.z;
   let north=mid.z-unpack2x16float(textureLoad(contact_map,vec2i(at.x,max(at.y-1,0)),0).x>>16u).x;
   let slope=vec2f(select(west,east,abs(east)<abs(west)),select(north,south,abs(south)<abs(north)));
   let inv_d=24./max(mid.z,.35);
   var sum=vec2f(0.);var weight=0.;
   for(var oy=-2;oy<=2;oy++){
      let wy=f32(3-abs(oy));
      let ty=clamp(at.y+oy,0,cmax.y);
      let plane_y=mid.z+slope.y*f32(oy);
      for(var ox=-2;ox<=2;ox++){
         let tap=unpack_contact(textureLoad(contact_map,vec2i(clamp(at.x+ox,0,cmax.x),ty),0).x);
         let plane=plane_y+slope.x*f32(ox);
         let w=(f32(3-abs(ox))*wy)/(1.+abs(tap.z-plane)*inv_d);
         sum+=tap.xy*w;weight+=w;
      }
   }
   let v=sum/max(weight,1e-5);
   textureStore(contact_out,at,pack_contact(v.x,v.y,mid.z));
}
struct ContactSample{
   terms:vec2f,
   base:vec2i,
   bw:vec4f,
   cmax:vec2i,
   valid_w:bool,
   smooth_d:bool,
}
fn sample_contact_bilateral_full(uv:vec2f,d:f32)->ContactSample{
   let cmax=vec2i(textureDimensions(contact_map))-vec2i(1);
   let pos=uv*f.screen.xy*.5-vec2f(.25);
   let base=vec2i(floor(pos));
   let frac=fract(pos);
   let w00=(1.-frac.x)*(1.-frac.y);
   let w10=frac.x*(1.-frac.y);
   let w01=(1.-frac.x)*frac.y;
   let w11=frac.x*frac.y;
   let s00=unpack_contact(textureLoad(contact_map,clamp(base,vec2i(0),cmax),0).x);
   let s10=unpack_contact(textureLoad(contact_map,clamp(base+vec2i(1,0),vec2i(0),cmax),0).x);
   let s01=unpack_contact(textureLoad(contact_map,clamp(base+vec2i(0,1),vec2i(0),cmax),0).x);
   let s11=unpack_contact(textureLoad(contact_map,clamp(base+vec2i(1,1),vec2i(0),cmax),0).x);
   let inv_d=6./max(d,.35);
   let e00=abs(d-s00.z);let e10=abs(d-s10.z);
   let e01=abs(d-s01.z);let e11=abs(d-s11.z);
   let bw00=w00/(1.+e00*inv_d);
   let bw10=w10/(1.+e10*inv_d);
   let bw01=w01/(1.+e01*inv_d);
   let bw11=w11/(1.+e11*inv_d);
   let inv_wsum=1./max(1e-5,bw00+bw10+bw01+bw11);
   let terms=(s00.xy*bw00+s10.xy*bw10+s01.xy*bw01+s11.xy*bw11)*inv_wsum;
   let smooth_d=max(max(e00,e10),max(e01,e11))*inv_d<.12;
   return ContactSample(terms,base,vec4f(bw00,bw10,bw01,bw11)*inv_wsum,cmax,true,smooth_d);
}
fn sample_contact_bilateral(uv:vec2f,d:f32)->vec2f{
   return sample_contact_bilateral_full(uv,d).terms;
}
// Ambient visibility and sun contact visibility for one composed pixel.
fn contact_terms_full(uv:vec2f,p:vec3f,d:f32,z:f32,px_pos:vec2f)->ContactSample{
   if f.aux.x<0.{
      let gn=depth_normal(uv,p);
      return ContactSample(vec2f(ambient_occlusion(uv,p,gn,d,z,px_pos),sun_contact_shadow(uv,p,gn,d,px_pos)),vec2i(0),vec4f(0.),vec2i(0),false,false);
   }
   return sample_contact_bilateral_full(uv,d);
}
fn contact_terms(uv:vec2f,p:vec3f,d:f32,z:f32,px_pos:vec2f)->vec2f{
   return contact_terms_full(uv,p,d,z,px_pos).terms;
}
// The forward pass stores the share of each opaque pixel that arrived as
// ambient light. Only that share is occluded, so a crease stays dark in
// shade without dimming direct sun or lamp light on the same surface.
fn occlude(c:vec3f,share:f32,terms:vec2f)->vec3f{
   return c*(terms.y*(1.-sat(share)*(1.-terms.x)));
}
// Short-range screen-space near-field final gather (SSGI): marches cosine-
// weighted hemisphere rays through the depth buffer against the previous
// frame's resolved HDR history (falling back to current opaque radiance on
// disocclusion, resets, or offline film). Stores (coverage * mean_hit_rgb, coverage)
// so bilateral filtering and the DDGI blend preserve uniform-furnace energy.
// `ssgi_in` holds what the filter made of the last frame. Four rays a frame are too few
// alone: beside a bright doorway they left specks that temporal() could not smooth out.
const SSGI_SHARE:f32=.08;
fn ssgi_earlier(px:vec2i,p:vec3f,d:f32)->vec4f{
   let inv_sc=1./f.screen.xy;
   let uv=(vec2f(px)+.5)*inv_sc-textureLoad(vectors,px,0).xy;
   let size=vec2i(textureDimensions(ssgi_in));
   let full=vec2f(textureDimensions(history));
   let full_max=vec2i(full)-1;
   let hist_scale=2.*inv_sc*full;
   let hist_bias=(.5*inv_sc-f.aux.zw*vec2f(.5,-.5))*full;
   let at=(uv*f.screen.xy-.5)*.5;
   let base=vec2i(floor(at));
   let frac=at-floor(at);
   let was=length(p-f.prev_eye.xyz);
   let tol=.03+.02*d;
   var sum=vec4f(0.);var total=0.;
   for(var k=0;k<4;k++){
      let o=vec2i(k&1,k>>1u);
      let q=base+o;
      if any(q<vec2i(0))||any(q>=size){continue;}
      let shown=vec2f(q)*hist_scale+hist_bias;
      let there=textureLoad(history,clamp(vec2i(floor(shown)),vec2i(0),full_max),0).w;
      if abs(there-was)>tol{continue;}
      let side=mix(1.-frac,frac,vec2f(o));
      let w=side.x*side.y;
      sum+=textureLoad(ssgi_in,q,0)*w;total+=w;
   }
   return select(vec4f(-1.),sum/max(total,1e-5),total>.05);
}
@compute @workgroup_size(8,8)
fn ssgi_half(@builtin(global_invocation_id) gid:vec3u){
   let sdim=textureDimensions(ssgi_out);
   if gid.x>=sdim.x||gid.y>=sdim.y{return;}
   let at=vec2i(gid.xy);
   if f.settings.x!=0u||f.settings.w==3u||f.settings.z!=0u{
      textureStore(ssgi_out,at,vec4f(0.));
      return;
   }
   let fdim=vec2i(f.screen.xy);
   let px_i=min(vec2i(gid.xy*2u),fdim-vec2i(1));
   let z=textureLoad(depth_map,px_i,0);
   if z<=0.{
      textureStore(ssgi_out,at,vec4f(0.));
      return;
   }
   let ind=unpack_indirect_gbuf(load_ssgi_gbuf(px_i));
   if !ind.valid||!ind.gi_ok{
      textureStore(ssgi_out,at,vec4f(0.));
      return;
   }
   let uv=(vec2f(px_i)+.5)/f.screen.xy;
   let cam_ray=camera_ray(uv);
   let axial=camera_axial(z);
   let p_rel=cam_ray*axial;
   let p=f.eye.xyz+p_rel;
   let d=max(.001,length(p_rel));
   if d>=42.{
      textureStore(ssgi_out,at,vec4f(0.));
      return;
   }
   let gn=depth_normal_fast(px_i,cam_ray,axial);
   if dot(gn,gn)<.5{
      textureStore(ssgi_out,at,vec4f(0.));
      return;
   }
   let up=select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(gn.y)>.9);
   let t=normalize(cross(up,gn));
   let b=cross(gn,t);
   let film=f.aux.x<0.;
   // Realtime accumulates 12.5 frames temporally (SSGI_SHARE=0.08) + 3x3 bilateral
   // filter + 8-frame TAA, so 2 golden-rotated rays x 5 steps reconstructs 225+ rays/px
   // while cutting half-res SSGI GPU time in half; offline film keeps full 8x10.
   let rays=select(2u,8u,film);
   let steps=select(5u,10u,film);
   let inv_steps=1./f32(steps);
   let reach=clamp(2.8+d*.08,2.8,7.5);
   let use_hist=!film&&f.settings.y==0u;
   let near_z=camera_near();let far_z=camera_far();
   let nf=near_z*far_z;let fmn=far_z-near_z;
   let min_w=max(.12,near_z);
   let fmax=f.screen.xy-1.;
   let prev_jitter=f.aux.zw*vec2f(.5,-.5);
   // Three numbers that stay apart from picture to picture (as in probes.wgsl). When two of them move nearly in
   // step, a pixel keeps to a few directions, and the ones it lacks draw stripes across a wall.
   let turn=select(vec3f(0.),f32(f.counts.w&63u)*vec3f(.8191725,.6710436,.5497005),!film&&any(f.lens.yz!=vec2f(0.)));
   let p_xy=vec2f(gid.xy);
   let h0=fract(52.9829189*fract(dot(p_xy,vec2f(.06711056,.00583715)))+turn.x);
   let h1=fract(52.9829189*fract(dot(p_xy+vec2f(31.,19.),vec2f(.00583715,.06711056)))+turn.y);
   let h2=fract(52.9829189*fract(dot(p_xy+vec2f(17.,71.),vec2f(.06711056,.00583715)))+turn.z);
   let rad_lim=select(12.,24.,film);
   let origin=p+gn*.035;
   let clip_origin=f.clip*vec4f(origin,1.);
   let inv_r=1./f32(rays);
   var rad_sum=vec3f(0.);
   var cov_sum=0.;
   for(var r=0u;r<rays;r++){
      let u1=fract((f32(r)+h0)*inv_r);
      let u2=fract(f32(r)*.6180339887+h1);
      let phi=TAU*u2;
      let rad_xy=sqrt(u1);
      let wi=normalize(t*(rad_xy*cos(phi))+b*(rad_xy*sin(phi))+gn*sqrt(max(.01,1.-u1)));
      let clip_wi=f.clip*vec4f(wi,0.);
      let step_jitter=fract(h2+f32(r)*.38196601);
      for(var k=0u;k<steps;k++){
         let s=(f32(k)+.35+.65*step_jitter)*inv_steps;
         let off=reach*(.04+.96*s*s);
         let u=clip_origin+clip_wi*off;
         let suv=uv_for(u);
         if u.w<=min_w||u.w>far_z||any(abs(suv-.5)>vec2f(.496)){break;}
         let sipx=vec2i(clamp(suv*f.screen.xy,vec2f(0.),fmax));
         let sz=textureLoad(depth_map,sipx,0);
         if sz<=0.{continue;}
         let sz_ax=nf/max(1e-7,near_z+sz*fmn);
         let gap=u.w-sz_ax;
         let thick=clamp(.14+off*.24,.14,1.4);
         if gap>=.015&&gap<thick{
            // Discontinuity-safe 4-neighbor (min-diff) backface check prevents
            // thin-wall leaks on all four silhouette edges (including right/bottom).
            let z_r=textureLoad(depth_map,vec2i(min(sipx.x+1,fdim.x-1),sipx.y),0);
            let z_l=textureLoad(depth_map,vec2i(max(sipx.x-1,0),sipx.y),0);
            let z_u=textureLoad(depth_map,vec2i(sipx.x,min(sipx.y+1,fdim.y-1)),0);
            let z_d=textureLoad(depth_map,vec2i(sipx.x,max(sipx.y-1,0)),0);
            let use_r=(sipx.x<fdim.x-1)&&(sipx.x==0||abs(z_r-sz)<abs(sz-z_l));
            let use_u=(sipx.y<fdim.y-1)&&(sipx.y==0||abs(z_u-sz)<abs(sz-z_d));
            let sx=select(-1.,1.,use_r);
            let sy=select(-1.,1.,use_u);
            let z_x=select(z_l,z_r,use_r);
            let z_y=select(z_d,z_u,use_u);
            let hit_uv=(vec2f(sipx)+.5)/f.screen.xy;
            let cr_h=camera_ray(hit_uv);let pr_h=cr_h*sz_ax;
            let dx_h=((cr_h+f.inv_clip[0].xyz*(sx*(2./f.screen.x)))*(nf/max(1e-7,near_z+z_x*fmn))-pr_h)*sx;
            let dy_h=((cr_h+f.inv_clip[1].xyz*(sy*(-2./f.screen.y)))*(nf/max(1e-7,near_z+z_y*fmn))-pr_h)*sy;
            let rn_h=cross(dy_h,dx_h);let nn_h=dot(rn_h,rn_h);
            let hit_n=select(vec3f(0.),rn_h*inverseSqrt(max(nn_h,1e-12)),nn_h>1e-8*dot(dx_h,dx_h)*dot(dy_h,dy_h));
            if dot(hit_n,hit_n)>.5&&dot(hit_n,wi)>.35{continue;}
            let edge_fade=sat((.5-max(abs(suv.x-.5),abs(suv.y-.5)))*10.);
            let thick_fade=1.-smoothstep(thick*.5,thick,gap);
            let range_fade=1.-smoothstep(reach*.65,reach,off);
            let w=edge_fade*thick_fade*range_fade;
            if w<=1e-3{continue;}
            var sample_rgb=vec3f(0.);
            if use_hist{
               let vel=textureSampleLevel(vectors,interpolate_color,suv,0.).xy;
               let prev_uv=suv-vel-prev_jitter;
               if all(abs(prev_uv-.5)<vec2f(.498)){
                  sample_rgb=textureSampleLevel(history,interpolate_color,prev_uv,0.).rgb;
               }else{
                  sample_rgb=source(suv);
               }
            }else{
               sample_rgb=source(suv);
            }
            sample_rgb=max(vec3f(0.),sample_rgb);
            let lm=luma(sample_rgb);
            if lm>rad_lim{sample_rgb*=rad_lim/lm;}
            rad_sum+=sample_rgb*w;
            cov_sum+=w;
            break;
         }
      }
   }
   var light=vec4f(rad_sum*inv_r,sat(cov_sum*inv_r));
   if use_hist&&f.motion_ctrl.w<1.{
      let earlier=ssgi_earlier(px_i,p,d);
      if earlier.a>=0.{light=mix(earlier,light,max(SSGI_SHARE,f.motion_ctrl.w));}
   }
   textureStore(ssgi_out,at,light);
}
// Zero-barrier L1-cached 3x3 depth-plane bilateral filter over half-resolution SSGI:
// preserves sky and beyond-44m early-out while loading each cardinal depth once.
@compute @workgroup_size(8,8)
fn ssgi_filter(@builtin(global_invocation_id) gid:vec3u){
   let sdim=textureDimensions(ssgi_out);
   if gid.x>=sdim.x||gid.y>=sdim.y{return;}
   let at=vec2i(gid.xy);
   let fmax=vec2i(f.screen.xy)-vec2i(1);
   let cz=textureLoad(depth_map,min(at*2,fmax),0);
   if cz<=0.{textureStore(ssgi_out,at,vec4f(0.));return;}
   let near_z=camera_near();let far_z=camera_far();
   let nf=near_z*far_z;let fmn=far_z-near_z;
   let mid_d=nf/max(1e-7,near_z+cz*fmn);
   if mid_d>=44.{textureStore(ssgi_out,at,vec4f(0.));return;}
   let smax=vec2i(sdim)-vec2i(1);
   let xm=max(at.x-1,0);let xp=min(at.x+1,smax.x);
   let ym=max(at.y-1,0);let yp=min(at.y+1,smax.y);
   let ze=textureLoad(depth_map,min(vec2i(xp,at.y)*2,fmax),0);
   let zw=textureLoad(depth_map,min(vec2i(xm,at.y)*2,fmax),0);
   let zs=textureLoad(depth_map,min(vec2i(at.x,yp)*2,fmax),0);
   let zn=textureLoad(depth_map,min(vec2i(at.x,ym)*2,fmax),0);
   let de=select(far_z,nf/max(1e-7,near_z+ze*fmn),ze>0.);
   let dw=select(far_z,nf/max(1e-7,near_z+zw*fmn),zw>0.);
   let ds=select(far_z,nf/max(1e-7,near_z+zs*fmn),zs>0.);
   let dn=select(far_z,nf/max(1e-7,near_z+zn*fmn),zn>0.);
   let east=de-mid_d;let west=mid_d-dw;
   let south=ds-mid_d;let north=mid_d-dn;
   let slope=vec2f(select(west,east,abs(east)<abs(west)),select(north,south,abs(south)<abs(north)));
   let inv_d=18./max(mid_d,.35);
   var sum=textureLoad(ssgi_in,at,0)*4.;var weight=4.;
   let we=2./(1.+abs(de-(mid_d+slope.x))*inv_d);
   let ww=2./(1.+abs(dw-(mid_d-slope.x))*inv_d);
   let ws=2./(1.+abs(ds-(mid_d+slope.y))*inv_d);
   let wn=2./(1.+abs(dn-(mid_d-slope.y))*inv_d);
   sum+=textureLoad(ssgi_in,vec2i(xp,at.y),0)*we+textureLoad(ssgi_in,vec2i(xm,at.y),0)*ww
      +textureLoad(ssgi_in,vec2i(at.x,yp),0)*ws+textureLoad(ssgi_in,vec2i(at.x,ym),0)*wn;
   weight+=we+ww+ws+wn;
   for(var k=0;k<4;k++){
      let sx=select(-1,1,(k&1)!=0);
      let sy=select(-1,1,(k&2)!=0);
      let c=vec2i(select(xm,xp,(k&1)!=0),select(ym,yp,(k&2)!=0));
      let kz=textureLoad(depth_map,min(c*2,fmax),0);
      let kd=select(far_z,nf/max(1e-7,near_z+kz*fmn),kz>0.);
      let plane=mid_d+slope.x*f32(sx)+slope.y*f32(sy);
      let w=1./(1.+abs(kd-plane)*inv_d);
      sum+=textureLoad(ssgi_in,c,0)*w;weight+=w;
   }
   textureStore(ssgi_out,at,sum/max(weight,1e-5));
}
fn sample_ssgi_bilateral_with_contact(uv:vec2f,d:f32,cs:ContactSample)->vec4f{
   let sdim=vec2i(textureDimensions(ssgi_map));
   if sdim.x<=1&&sdim.y<=1{return vec4f(0.);}
   let smax=sdim-vec2i(1);
   if cs.valid_w&&all(smax==cs.cmax){
      if cs.smooth_d{
         return textureSampleLevel(ssgi_map,interpolate_color,(uv*f.screen.xy*.5+vec2f(.25))/vec2f(sdim),0.);
      }
      let b=cs.base;
      let s00=textureLoad(ssgi_map,clamp(b,vec2i(0),smax),0);
      let s10=textureLoad(ssgi_map,clamp(b+vec2i(1,0),vec2i(0),smax),0);
      let s01=textureLoad(ssgi_map,clamp(b+vec2i(0,1),vec2i(0),smax),0);
      let s11=textureLoad(ssgi_map,clamp(b+vec2i(1,1),vec2i(0),smax),0);
      return s00*cs.bw.x+s10*cs.bw.y+s01*cs.bw.z+s11*cs.bw.w;
   }
   let fmax=vec2i(f.screen.xy)-vec2i(1);
   let pos=uv*f.screen.xy*.5-vec2f(.25);
   let base=vec2i(floor(pos));
   let frac=fract(pos);
   let near_z=camera_near();let far_z=camera_far();
   let nf=near_z*far_z;let fmn=far_z-near_z;
   let inv_d=6./max(d,.35);
   let c00=clamp(base,vec2i(0),smax);
   let c10=clamp(base+vec2i(1,0),vec2i(0),smax);
   let c01=clamp(base+vec2i(0,1),vec2i(0),smax);
   let c11=clamp(base+vec2i(1,1),vec2i(0),smax);
   let z00=textureLoad(depth_map,min(c00*2,fmax),0);
   let z10=textureLoad(depth_map,min(c10*2,fmax),0);
   let z01=textureLoad(depth_map,min(c01*2,fmax),0);
   let z11=textureLoad(depth_map,min(c11*2,fmax),0);
   let sd00=select(far_z,nf/max(1e-7,near_z+z00*fmn),z00>0.);
   let sd10=select(far_z,nf/max(1e-7,near_z+z10*fmn),z10>0.);
   let sd01=select(far_z,nf/max(1e-7,near_z+z01*fmn),z01>0.);
   let sd11=select(far_z,nf/max(1e-7,near_z+z11*fmn),z11>0.);
   let bw00=((1.-frac.x)*(1.-frac.y))/(1.+abs(d-sd00)*inv_d);
   let bw10=(frac.x*(1.-frac.y))/(1.+abs(d-sd10)*inv_d);
   let bw01=((1.-frac.x)*frac.y)/(1.+abs(d-sd01)*inv_d);
   let bw11=(frac.x*frac.y)/(1.+abs(d-sd11)*inv_d);
   let sum=textureLoad(ssgi_map,c00,0)*bw00+textureLoad(ssgi_map,c10,0)*bw10+textureLoad(ssgi_map,c01,0)*bw01+textureLoad(ssgi_map,c11,0)*bw11;
   return sum/max(1e-5,bw00+bw10+bw01+bw11);
}
// Compose opaque surfaces: separated specular SSR replacement, horizon AO +
// sun contact shadow, and energy-preserving near-field SSGI blend.
fn compose_solid_ind(c_in:vec3f,opaque_a:f32,uv:vec2f,ipx:vec2i,p:vec3f,cam_ray:vec3f,axial:f32,ray:vec3f,d:f32,z:f32,px_pos:vec2f,occ_limit:f32,seen:f32,ind:IndirectSample)->vec3f{
   if d>=max(72.,occ_limit){return c_in;}
   var c=c_in;
   var spec_delta=vec3f(0.);
   if d<72.{
      let shine=reflection_strength(textureLoad(vectors,ipx,0).w);
      if shine>.16{
         let n=depth_normal_fast(ipx,cam_ray,axial);
         if dot(n,n)>.5{
            let r=reflect(ray,n);
            let dist_fade=1.-smoothstep(50.,72.,d);
            let hit=reflected_hit(p+n*.048,r,select(22,10,f.settings.x!=0u),px_pos);
            if ind.valid{
               if hit.a>0.{
                  let ssr_spec=ind.spec_weight*hit.rgb;
                  let swap=hit.a*smoothstep(.16,.30,shine)*dist_fade;
                  spec_delta=(ssr_spec-ind.env_spec)*swap;
                  c=max(vec3f(0.),c+spec_delta*seen);
               }
            }else{
               let nv=sat(dot(-ray,n));
               let fres=.16+.84*pow(1.-nv,4.);
               var fallback=c;
               if f.mesh.y==0u||(f.mesh.z&2u)==0u{fallback=ssr_fallback(p+n*.048,r,sky_light(r));}
               let refl_rgb=mix(fallback,hit.rgb,hit.a);
               let strength=shine*mix(.34,.68,fres)*dist_fade*mix(.35,1.,hit.a)*seen;
               c=mix(c,refl_rgb,strength);
            }
         }
      }
   }
   var share=min(opaque_a,seen);
   if ind.valid{
      let spec_now=max(vec3f(0.),ind.env_spec+spec_delta);
      share=sat((luma(ind.gi_fwd)+luma(spec_now))*seen/max(1e-6,luma(c)));
   }
   var cs=ContactSample(vec2f(1.,1.),vec2i(0),vec4f(0.),vec2i(0),false,false);
   if d<occ_limit{
      cs=contact_terms_full(uv,p,d,z,px_pos);
      c=occlude(c,share,vec2f(cs.terms.x,mix(1.,cs.terms.y,seen)));
   }
   if f.settings.x==0u&&ind.valid&&ind.gi_ok&&d<42.{
      let ssgi=sample_ssgi_bilateral_with_contact(uv,d,cs);
      let cov=sat(ssgi.a);
      if cov>1e-3{
         let ssgi_fade=(1.-smoothstep(28.,42.,d))*.82*seen;
         let gi_delta=ssgi_fade*(ind.diffuse_tint*ssgi.rgb-ind.gi_fwd*cs.terms.x*cov);
         c=max(vec3f(0.),c+gi_delta);
      }
   }
   return c;
}
// Uniform-hoistable eye cloud shadow for shafts: avoids repeating the air-cell loop
// when f.air_counts.x == 0u so Apple Metal's uniform preamble lifts it out of pixels.
fn eye_cloud_shadow()->f32{
   if f.air_counts.x>0u{return cloud_shadow(f.eye.xyz);}
   var cs_val=1.-f.weather.z*.24;
   if f.cloud_ctrl.y!=0u&&f.sun.y>.015{
      let p=f.eye.xyz;
      let uv=vec2f(dot(f.cloud_shadow_u,vec4f(p,1.)),dot(f.cloud_shadow_v,vec4f(p,1.)));
      let margin=min(min(uv.x,1.-uv.x),min(uv.y,1.-uv.y));
      if margin>0.{
         let whole=vec2f(textureDimensions(cloud_shadow_map,0));
         let dim=select(whole,vec2f(f.haze_ctrl.z),f.haze_ctrl.y>0.);
         let place=clamp(uv*dim,vec2f(.5),max(vec2f(.5),dim-.5))+vec2f(f.haze_ctrl.y,0.);
         let s=textureSampleLevel(cloud_shadow_map,sky_sampler,place/whole,0.);
         let alt=planet_altitude(p);
         let col_t=select(select(s.x,mix(1.,s.x,sat((s.z-alt)/(s.z-s.y))),alt>s.y&&s.z>s.y+1.),1.,alt>=s.z);
         cs_val*=mix(1.,col_t,smoothstep(0.,.10,margin));
      }
   }
   cs_val=max(.10,cs_val);
   if f.haze_ctrl.x>0.{cs_val*=haze_shadow(f.eye.xyz);}
   return cs_val;
}
fn shafts(uv:vec2f,haze:f32,eye_cs:f32)->vec3f{
   let sun_ndc=f.clip*vec4f(f.eye.xyz+f.sun.xyz*252.,1.);
   if sun_ndc.w<=0.{return vec3f(0.);}
   let q=uv_for(sun_ndc);
   let atten=exp(-distance(q,uv)*1.63);
   if atten<.008{return vec3f(0.);}
   let samples=select(6,24,f.aux.x<0.);
   let inv_samples=1./f32(samples);
   let step_dir=(q-uv)*(.186*inv_samples);
   var at=uv+step_dir*hash2(uv*f.screen.xy);
   var ray=.0;
   // Preserve the same sky visibility distance when clip planes animate.
   let reference=.07*490./(.07+(1.-.99984)*(490.-.07));
   let far=camera_far();
   let cdim=textureDimensions(contact_map);
   if f.aux.x>=0.&&cdim.x>1u{
      let cf=vec2f(cdim);let cmax=cf-1.;
      // Sky stores CONTACT_SKY_DEPTH (65504.0) while solid clamps <= 65000.0.
      // When far <= reference, only sky passes (matching depth_map skyDepth=0);
      // when far > reference, sky and distant geometry beyond reference pass.
      let ref_d=select(CONTACT_SKY_DEPTH,reference,far>reference);
      let ref_h=pack2x16float(vec2f(ref_d,0.))&0xffffu;
      for(var i=0;i<samples;i++){
         let bits=textureLoad(contact_map,vec2i(clamp(at*cf,vec2f(0.),cmax)),0).x;
         ray+=select(0.,1.,(bits>>16u)>=ref_h);at+=step_dir;
      }
   }else{
      let n=camera_near();
      let skyDepth=select(0.,max(0.,(n*(far-reference))/(reference*(far-n))),far>reference);
      let fmax=f.screen.xy-1.;
      for(var i=0;i<samples;i++){
         let z=textureLoad(depth_map,vec2i(clamp(at*f.screen.xy,vec2f(0.),fmax)),0);
         ray+=select(0.,1.,z<=skyDepth);at+=step_dir;
      }
   }
   if ray<=0.{return vec3f(0.);}
   return sunlight()*(eye_cs*.032*inv_samples*atten*ray*haze);
}
struct CloudSample{color:vec4f,log_depth:f32}
// Depth-aware bilateral upsample of the half-resolution volumetric cloud buffer.
fn sample_clouds_bilateral(uv:vec2f,solid:bool,d:f32)->CloudSample{
   if solid&&below_clouds(d){return CloudSample(vec4f(0.,0.,0.,1.),0.);}
   if !solid{
      let m0=textureGather(0,cloud_meta,interpolate_color,uv);
      if all(m0>vec4f(19.)){
         return CloudSample(textureSampleLevel(cloud_color,interpolate_color,uv,0.),0.);
      }
   }
   let full_log_d=select(20.,log2(1.+d),solid);
   let cdim=textureDimensions(cloud_color);
   let cmax=vec2i(cdim)-vec2i(1);
   let pos=uv*vec2f(cdim)-vec2f(.5);
   let base=vec2i(floor(pos));
   let frac=fract(pos);
   let w0=(1.-frac.x)*(1.-frac.y);
   let w1=frac.x*(1.-frac.y);
   let w2=(1.-frac.x)*frac.y;
   let w3=frac.x*frac.y;
   var sum=vec4f(0.);
   var wsum=0.;
   var dsum=0.;
   var dwsum=0.;
   var best_c=vec4f(0.,0.,0.,1.);
   var best_d=0.;
   var best_gap=1e9;
   for(var k=0;k<4;k++){
      let ox=k&1;let oy=k>>1u;
      let p=clamp(base+vec2i(ox,oy),vec2i(0),cmax);
      let c=textureLoad(cloud_color,p,0);
      let m=textureLoad(cloud_meta,p,0);
      let tap_sky=m.x>19.;
      let gap=abs(full_log_d-m.x);
      if gap<best_gap{best_gap=gap;best_c=c;best_d=m.y;}
      var bw=select(select(w0,w1,ox==1),select(w2,w3,ox==1),oy==1);
      if solid==tap_sky{
         bw*=1e-6;
      }else if solid{
         bw*=exp(-gap*12.);
      }
      sum+=c*bw;
      wsum+=bw;
      if m.y>.05{
         let dw=bw*max(1e-4,1.-sat(c.a));
         dsum+=m.y*dw;
         dwsum+=dw;
      }
   }
   if wsum>1e-4{return CloudSample(sum/wsum,select(0.,dsum/dwsum,dwsum>1e-6));}
   return CloudSample(best_c,best_d);
}
// Legacy @group(0)-only opaque composition used by standalone `compose` callers
// without a forward indirect G-buffer or SSGI pass.
fn compose_legacy_solid(c_in:vec3f,opaque_a:f32,uv:vec2f,ipx:vec2i,p:vec3f,cam_ray:vec3f,axial:f32,ray:vec3f,d:f32,z:f32,px_pos:vec2f,occ_limit:f32)->vec3f{
   var c=c_in;
   if d<72.{
      let shine=reflection_strength(textureLoad(vectors,ipx,0).w);
      if shine>.16{
         let n=depth_normal_fast(ipx,cam_ray,axial);
         if dot(n,n)>.5{
            let r=reflect(ray,n);
            let dist_fade=1.-smoothstep(50.,72.,d);
            let hit=reflected_hit(p+n*.048,r,select(22,10,f.settings.x!=0u),px_pos);
            let nv=sat(dot(-ray,n));
            let fres=.16+.84*pow(1.-nv,4.);
            var fallback=c;
            if f.mesh.y==0u||(f.mesh.z&2u)==0u{fallback=ssr_fallback(p+n*.048,r,sky_light(r));}
            let refl_rgb=mix(fallback,hit.rgb,hit.a);
            let strength=shine*mix(.34,.68,fres)*dist_fade*mix(.35,1.,hit.a);
            c=mix(c,refl_rgb,strength);
         }
      }
   }
   if d<occ_limit{
      c=occlude(c,opaque_a,contact_terms(uv,p,d,z,px_pos));
   }
   return c;
}
// Stack-free streaming authored air volume integration (zero 1 KB private stack arrays,
// preventing Apple Silicon register spill and occupancy collapse in compose_lit while
// remaining mathematically identical to air.wgsl::integrate_air).
fn integrate_air_stream(base:vec3f,ray:vec3f,limit:f32,px:vec2f)->vec3f{
   let first=near_along(ray);
   let vol_count=min(f.air_counts.x,64u);
   var hit_mask=vec2u(0u,0u);
   var t_min=limit;
   var t_max=first;
   for(var i=0u;i<vol_count;i++){
      let c=f.air[i];
      let o=(f.eye.xyz-c.center.xyz)/c.radius.xyz;
      let u=ray/c.radius.xyz;
      let a=dot(u,u);let b=dot(o,u);
      let q=b*b-a*(dot(o,o)-1.);
      if q<=0.{continue;}
      let sqq=sqrt(q);
      let t0=max(first,(-b-sqq)/a);
      let t1=min(limit,(-b+sqq)/a);
      if t1<=t0{continue;}
      if i<32u{hit_mask.x|=1u<<i;}else{hit_mask.y|=1u<<(i-32u);}
      t_min=min(t_min,t0);
      t_max=max(t_max,t1);
   }
   if (hit_mask.x|hit_mask.y)==0u||t_max<=t_min{return base;}
   let jitter=.14+.72*hash2(floor(px)+vec2f(f.lens.y,-f.lens.z)*f.screen.xy);
   let mu=dot(ray,f.sun.xyz);
   let phase=mix(medium_phase(mu,.52),medium_phase(mu,-.18),.29);
   let illumination=sunlight()*(phase+.068);
   let ambient=sky_ambient()*(.68+.48*sat(ray.y+.35))+vec3f(.66,.81,1.29)*f.storm.y;
   let ceiling=select(select(13u,7u,f.settings.x==1u),22u,f.aux.x<0.);
   let sky=horizon(ray);
   var throughput=1.;
   var radiance=vec3f(0.);
   var t_cur=t_min;
   for(var iter=0u;iter<128u;iter++){
      if t_cur>=t_max-1e-4{break;}
      var t_next=t_max;
      for(var word=0u;word<2u;word++){
         var m=select(hit_mask.y,hit_mask.x,word==0u);
         let base_idx=word*32u;
         while m!=0u{
            let i=base_idx+firstTrailingBit(m);
            m&=m-1u;
            let c=f.air[i];
            let o=(f.eye.xyz-c.center.xyz)/c.radius.xyz;
            let u=ray/c.radius.xyz;
            let a=dot(u,u);let b=dot(o,u);
            let sqq=sqrt(max(0.,b*b-a*(dot(o,o)-1.)));
            let t0=max(first,(-b-sqq)/a);
            let t1=min(limit,(-b+sqq)/a);
            if t0>t_cur+1e-4{t_next=min(t_next,t0);}
            if t1>t_cur+1e-4{t_next=min(t_next,t1);}
         }
      }
      let width=t_next-t_cur;
      if width>=.001{
         let mid_t=.5*(t_cur+t_next);
         var media=vec2u(0u,0u);
         for(var word=0u;word<2u;word++){
            var m=select(hit_mask.y,hit_mask.x,word==0u);
            let base_idx=word*32u;
            while m!=0u{
               let bit=firstTrailingBit(m);
               m&=m-1u;
               let i=base_idx+bit;
               let c=f.air[i];
               let o=(f.eye.xyz-c.center.xyz)/c.radius.xyz;
               let u=ray/c.radius.xyz;
               let a=dot(u,u);let b=dot(o,u);
               let sqq=sqrt(max(0.,b*b-a*(dot(o,o)-1.)));
               let t0=max(first,(-b-sqq)/a);
               let t1=min(limit,(-b+sqq)/a);
               if mid_t>=t0&&mid_t<=t1{
                  if word==0u{media.x|=1u<<bit;}else{media.y|=1u<<bit;}
               }
            }
         }
         if (media.x|media.y)!=0u{
            let steps=clamp(u32(ceil(width*.82)),3u,ceiling);
            let stride=width/f32(steps);
            for(var j=0u;j<steps;j++){
               let distance_along=t_cur+(f32(j)+jitter)*stride;
               let p=f.eye.xyz+distance_along*ray;
               let sun_vis=air_sun(p);
               var extinction=0.;
               var scatter=vec3f(0.);
               var weight=vec3f(0.);
               for(var word=0u;word<2u;word++){
                  var active_media=select(media.y,media.x,word==0u);
                  let base_idx=word*32u;
                  while active_media!=0u{
                     let index=base_idx+firstTrailingBit(active_media);
                     active_media&=active_media-1u;
                     let volume=f.air[index];
                     let sigma=air_density(volume,p);
                     if sigma<=0.00001{continue;}
                     let reach=volume.center.w*.57;
                     let sun_point=p+f.sun.xyz*reach;
                     let shade=exp(-reach*(.54*air_density(volume,sun_point)+sigma*.25));
                     let powder=1.-exp(-sigma*reach*2.);
                     let lighting=ambient+illumination*sun_vis*(.1+.9*shade)*(.84+powder*.45);
                     scatter+=sigma*lighting*volume.albedo.xyz;
                     weight+=sigma*volume.albedo.xyz;
                     extinction+=sigma;
                  }
               }
               if extinction>0.&&f.air_counts.y>0u{
                  scatter+=weight*air_lamps(p,ray,extinction);
               }
               let trans=exp(-stride*extinction);
               radiance+=throughput*medium_seen((1.-trans)*scatter/max(extinction,.00001),1.-trans,p,distance_along,sky);
               throughput*=trans;
               if throughput<.009{return radiance+throughput*base;}
            }
         }
      }
      t_cur=t_next;
   }
   return radiance+throughput*base;
}
fn apply_air(lit:vec3f,uv:vec2f,ray:vec3f,d:f32,veil_d:f32,hidden:f32,px_pos:vec2f,force_medium:bool)->vec3f{
   if f.air_counts.w!=0u||force_medium{
      let bg=resolve_medium(lit,uv,d);
      if hidden>.002{return mix(bg,resolve_medium(lit,uv,veil_d),hidden);}
      return bg;
   }
   if f.air_counts.x>0u{
      var bg=lit;
      var fg=lit;
      let count=select(1u,2u,hidden>.002);
      for(var pass_i=0u;pass_i<count;pass_i++){
         let dist_lim=select(d,veil_d,pass_i==1u);
         let res=integrate_air_stream(lit,ray,dist_lim,px_pos);
         if pass_i==0u{bg=res;}else{fg=res;}
      }
      return select(bg,mix(bg,fg,hidden),hidden>.002);
   }
   return lit;
}
// Clouds and air lie in front of the opaque scene at distance `d`. The share
// `veil.y` of the pixel shows transparent surfaces at `veil.x/veil.y` metres
// instead, which receive only the foreground clouds and air up to that distance.
fn compose_atmosphere_core(c_in:vec3f,uv:vec2f,ray:vec3f,d:f32,solid:bool,px_pos:vec2f,veil:vec2f,force_medium:bool)->vec4f{
   let haze=haze_shafts();
   let eye_cs=select(1.,eye_cloud_shadow(),haze>1e-4&&f.sun.w>1e-4);
   var c=c_in;
   let hidden=sat(veil.y);
   let veil_d=select(d,min(d,veil.x/veil.y),hidden>.002);
   if f.storm.y>0. && !solid {
      c+=vec3f(.41,.69,1.31)*f.storm.y*(1.-hidden);
   }
   if f.cloud_ctrl.x!=0u{
      let cl_s=sample_clouds_bilateral(uv,solid,d);
      let cl=cl_s.color;
      let bg_c=c*cl.a+cl.rgb;
      if hidden>.002{
         let cl_v=cloud_layer_to(cl,cl_s.log_depth,f.eye.xyz,ray,near_along(ray),d,solid,veil_d);
         c=mix(bg_c,c*cl_v.a+cl_v.rgb,hidden);
      }else{
         c=bg_c;
      }
   }
   if haze>1e-4&&f.sun.w>1e-4{
      let shaft_mu=dot(ray,f.sun.xyz);
      if shaft_mu>.42{c+=shafts(uv,haze,eye_cs)*smoothstep(.42,.65,shaft_mu);}
   }
   c=apply_air(c,uv,ray,d,veil_d,hidden,px_pos,force_medium);
   return vec4f(max(vec3f(0.),c),d);
}
// Standalone @group(0)-only compose entry point (no indirect G-buffer / SSGI).
@fragment fn compose(v:Quad)->@location(0) vec4f{
   let uv=v.uv;
   let ipx=vec2i(v.pos.xy);
   let z=textureLoad(depth_map,ipx,0);
   let cam_ray=camera_ray(uv);
   let axial=camera_axial(z);
   let direction=cam_ray*axial;
   let p=f.eye.xyz+direction;
   let d=max(.001,length(direction));
   let ray=direction/d;
   let opaque=textureLoad(image,ipx,0);
   var c=max(opaque.rgb,vec3f(0.));
   if f.settings.z!=0u{return vec4f(c,d);}
   let solid=z>0.;
   if solid{
      c=compose_legacy_solid(c,opaque.a,uv,ipx,p,cam_ray,axial,ray,d,z,v.pos.xy,112.);
   }
   return compose_atmosphere_core(c,uv,ray,d,solid,v.pos.xy,vec2f(0.),false);
}
// Main renderer compose entry point: binds @group(0) (identical to `compose`)
// plus @group(1): `indirect_gbuf` and `ssgi_map` for clean separated specular
// SSR replacement and energy-preserving short-range SSGI, and `veil_map`.
@fragment fn compose_lit(v:Quad)->@location(0) vec4f{
   let uv=v.uv;
   let ipx=vec2i(v.pos.xy);
   let z=textureLoad(depth_map,ipx,0);
   let cam_ray=camera_ray(uv);
   let axial=camera_axial(z);
   let direction=cam_ray*axial;
   let p=f.eye.xyz+direction;
   let d=max(.001,length(direction));
   let ray=direction/d;
   let opaque=textureLoad(image,ipx,0);
   var c=max(opaque.rgb,vec3f(0.));
   if f.settings.z!=0u{return vec4f(c,d);}
   var veil=vec2f(0.);
   let vdim=textureDimensions(veil_map);
   if vdim.x>1u||vdim.y>1u{veil=textureLoad(veil_map,ipx,0).xy;}
   let solid=z>0.;
   if solid&&d<112.{
      let ind=unpack_indirect_gbuf(load_indirect_gbuf(ipx));
      c=compose_solid_ind(c,opaque.a,uv,ipx,p,cam_ray,axial,ray,d,z,v.pos.xy,112.,1.-sat(veil.y),ind);
   }
   return compose_atmosphere_core(c,uv,ray,d,solid,v.pos.xy,veil,false);
}
// W12-WIRE-1 Live Lighting & GI Composite entry point: consumes MegaLights resolved surface
// radiance (`w12_megalights_tex`), ReSTIR GI/PT resolved indirect bounce (`w12_restir_gi_tex`),
// and MegaLights volumetric froxel scattering (`integrated_medium` via `w12_compose_u.z > 0.5`).
@fragment fn compose_lit_w12(v:Quad)->@location(0) vec4f{
   let uv=v.uv;
   let ipx=vec2i(v.pos.xy);
   let z=textureLoad(depth_map,ipx,0);
   let cam_ray=camera_ray(uv);
   let axial=camera_axial(z);
   let direction=cam_ray*axial;
   let p=f.eye.xyz+direction;
   let d=max(.001,length(direction));
   let ray=direction/d;
   let opaque=textureLoad(image,ipx,0);
   var c=max(opaque.rgb,vec3f(0.));
   if f.settings.z!=0u{return vec4f(c,d);}
   var veil=vec2f(0.);
   let vdim=textureDimensions(veil_map);
   if vdim.x>1u||vdim.y>1u{veil=textureLoad(veil_map,ipx,0).xy;}
   let seen=1.-sat(veil.y);
   let solid=z>0.;
   let w12_on=(w12_compose_u.x>0.)||(w12_compose_u.y>0.);
   if solid&&(d<112.||w12_on){
      let ind=unpack_indirect_gbuf(load_indirect_gbuf(ipx));
      if d<112.{
         c=compose_solid_ind(c,opaque.a,uv,ipx,p,cam_ray,axial,ray,d,z,v.pos.xy,112.,seen,ind);
      }
      if w12_on{
         let through=aerial_perspective(f.eye.xyz,p,d).through;
         var coat_trans=vec3f(1.);
         if ind.valid{
            let inv_t=1./max(through,vec3f(1e-4));
            let un_dt=clamp(ind.diffuse_tint*inv_t,vec3f(0.),vec3f(1.));
            let un_sw=clamp(ind.spec_weight*inv_t,vec3f(0.),vec3f(.96));
            let dielec_share=sat(luma(un_dt)*4.);
            let coat_f=clamp(un_sw-vec3f(.04),vec3f(0.),vec3f(.92))*dielec_share;
            coat_trans=clamp(vec3f(1.)-coat_f,vec3f(.04),vec3f(1.));
         }
         if w12_compose_u.x>0.{
            let ml=max(textureSampleLevel(w12_megalights_tex,interpolate_color,uv,0.).rgb,vec3f(0.));
            c+=ml*coat_trans*(w12_compose_u.x*seen*through);
         }
         if w12_compose_u.y>0.{
            let gi=max(textureSampleLevel(w12_restir_gi_tex,interpolate_color,uv,0.).rgb,vec3f(0.));
            if ind.valid&&ind.gi_ok&&(w12_compose_u.w>0.){
               c=max(vec3f(0.),c-ind.gi_fwd*(w12_compose_u.w*seen));
            }
            c+=gi*coat_trans*(w12_compose_u.y*seen*through);
         }
      }
   }
   return compose_atmosphere_core(c,uv,ray,d,solid,v.pos.xy,veil,w12_compose_u.z>.5);
}
fn rgb_to_ycocg(c:vec3f)->vec3f{
    return vec3f(.25*c.r+.5*c.g+.25*c.b, .5*c.r-.5*c.b, -.25*c.r+.5*c.g-.25*c.b);
}
fn ycocg_to_rgb(c:vec3f)->vec3f{
    let t=c.x-c.z;
    return max(vec3f(0.),vec3f(t+c.y,c.x+c.z,t-c.y));
}
// What the display multiplies a colour by. temporal() compares colours as they will be
// shown: its tolerances are shares of display white, and in a night scene that is
// brightened six times they would otherwise hide half the light of a wall.
fn auto_gain()->f32{return select(1.,clamp(exposure_read.state.x,.01,64.),f.display[4].z>.5);}
fn shown_gain()->f32{
    let balance=max(f.display[0].r,max(f.display[0].g,f.display[0].b));
    return clamp(f.grade.y*select(1.,balance,balance>0.)*auto_gain(),.01,256.);
}
fn taa_tonemap_g(c:vec3f,gain:f32)->vec3f{
    let p=max(vec3f(0.),c)*gain;
    let m=max(p.r,max(p.g,p.b));
    return p/(1.+m);
}
fn taa_untonemap_g(c:vec3f,inv_gain:f32)->vec3f{
    let m=max(c.r,max(c.g,c.b));
    return c*(inv_gain/max(1e-4,1.-m));
}
fn taa_tonemap(c:vec3f)->vec3f{
    let p=max(vec3f(0.),c);
    let m=max(p.r,max(p.g,p.b));
    return p/(1.+m);
}
fn taa_untonemap(c:vec3f)->vec3f{
    let m=max(c.r,max(c.g,c.b));
    return c/max(1e-4,1.-m);
}
fn clip_aabb(aabb_min:vec3f,aabb_max:vec3f,q:vec3f)->vec3f{
    let center=.5*(aabb_max+aabb_min);
    let extent=max(.5*(aabb_max-aabb_min),vec3f(1e-4));
    let v_clip=q-center;
    let v_unit=v_clip/extent;
    let a_unit=abs(v_unit);
    let ma=max(a_unit.x,max(a_unit.y,a_unit.z));
    if ma>1.{return center+v_clip/ma;}
    return q;
}
// Fragment TAA resolve preserves hardware framebuffer compression (DCC/TBDR)
// on history targets, reuses the center Catmull-Rom tap for depth rejection
// (5 history fetches instead of 6), and skips redundant velocity fetches.
// Half of a picture's size. Four bilinear taps three quarters of a texel out
// weigh a 4 x 4 block as 1 3 3 1 each way.
fn half_scene(uv:vec2f)->vec4f{
    let o=.75/vec2f(textureDimensions(image));
    return .25*(textureSampleLevel(image,interpolate_color,uv+o*vec2f(-1.,-1.),0.)
        +textureSampleLevel(image,interpolate_color,uv+o*vec2f(1.,-1.),0.)
        +textureSampleLevel(image,interpolate_color,uv+o*vec2f(-1.,1.),0.)
        +textureSampleLevel(image,interpolate_color,uv+o,0.));
}
@fragment fn scene_mip(v:Quad)->@location(0) vec4f{return half_scene(v.uv);}
// The scene behind rough glass at half its size, from the level above it: a
// ring of eight reads and a little of its middle. Level after level that comes
// close to a bell, so a bright point stays round as the glass spreads it, down
// to its faint rim. A square block of texels leaves lumps in a wide blur.
@fragment fn scene_level(v:Quad)->@location(0) vec4f{
    let texel=1./vec2f(textureDimensions(image));
    var sum=.15*textureSampleLevel(image,interpolate_color,v.uv,0.);
    for(var k=0;k<8;k++){
        let a=.785398*f32(k)+.2;
        sum+=.10625*textureSampleLevel(image,interpolate_color,v.uv+2.6*texel*vec2f(cos(a),sin(a)),0.);
    }
    return sum;
}
// The first of these levels takes the mean depth along as its alpha. From it,
// rough glass knows how far what it blurs lies behind it.
@fragment fn scene_first(v:Quad)->@location(0) vec4f{
    let last=vec2i(textureDimensions(depth_map))-1;
    let at=vec2i(floor(v.uv*vec2f(last+1)-.5));
    var z=0.;
    for(var k=0;k<4;k++){z+=textureLoad(depth_map,clamp(at+vec2i(k&1,k>>1u),vec2i(0),last),0);}
    return vec4f(half_scene(v.uv).rgb,.25*z);
}
// Blit an RTT view's composed/resolved HDR image into its rtt_targets layer mip 0.
// f.grade.y holds the RTT camera exposure multiplier; f.display[0].w selects mode:
// 0 = Optical (scene-linear HDR pass-through for scopes/mirrors),
// 1 = Monitor (independent exposure + soft Neutral highlight shoulder compressing
// bright highlights without double-crushing blacks under the display grade).
// Alpha tells the views that show the picture where it has just changed.
fn rtt_picture(uv:vec2f)->vec3f{
    let raw=max(vec3f(0.),textureSampleLevel(image,interpolate_color,uv,0.).rgb);
    var c=raw*max(0.,f.grade.y);
    if f.display[0].w>.5{
        let peak=max(c.r,max(c.g,c.b));
        if peak>.72{
            let cap=1.-.0784/(peak-.44);
            let over=peak-cap;
            c=mix(c*(cap/peak),vec3f(cap),over/(over+3.));
        }
    }
    return min(c,vec3f(65504.));
}
const RTT_CHANGE:vec2f=vec2f(.008,.03);
@fragment fn rtt_blit(v:Quad)->@location(0) vec4f{
    // While level 0 is drawn, level 1 (`history` here) still holds the picture
    // before this one. Reduce the new one as scene_mip will and compare the two
    // as the display shows them. Moving cameras, objects, particles and lights
    // all count, and a still picture compares equal.
    let half_size=vec2f(textureDimensions(history));
    let at=(floor(v.uv*half_size)+.5)/half_size;
    let o=.5/half_size;
    let now=.25*(rtt_picture(at-o)+rtt_picture(at+o)+rtt_picture(at+vec2f(o.x,-o.y))+rtt_picture(at+vec2f(-o.x,o.y)));
    let last=textureSampleLevel(history,interpolate_color,at,0.).rgb;
    let moved=abs(sqrt(taa_tonemap(now))-sqrt(taa_tonemap(last)));
    return vec4f(rtt_picture(v.uv),smoothstep(RTT_CHANGE.x,RTT_CHANGE.y,max(moved.x,max(moved.y,moved.z))));
}
// This pipeline only binds the current HDR image. Use bounded perceptual
// luma to locate edges, keeping the filtered result in scene-linear light
// for the lens, bloom and display passes that follow.
const SHADE_FXAA:u32=67108864u;
fn fxaa_luma(rgb:vec3f)->f32{
    let y=max(0.,luma(rgb));
    return sqrt(y/(1.+y));
}
fn spatial_rgb(uv:vec2f)->vec3f{
    return max(vec3f(0.),textureSampleLevel(image,interpolate_color,uv,0.).rgb);
}
// One colour of the picture of now, smoothed along the edge that goes through it.
fn along_edge(uv:vec2f,center:vec3f)->vec3f{
    let px=1./f.screen.xy;
    let nw=fxaa_luma(spatial_rgb(uv-px));
    let ne=fxaa_luma(spatial_rgb(uv+vec2f(px.x,-px.y)));
    let sw=fxaa_luma(spatial_rgb(uv+vec2f(-px.x,px.y)));
    let se=fxaa_luma(spatial_rgb(uv+px));
    let mid=fxaa_luma(center);
    let lo=min(mid,min(min(nw,ne),min(sw,se)));
    let hi=max(mid,max(max(nw,ne),max(sw,se)));
    if hi-lo<max(.03125,hi*.125){return center;}

    // FXAA directional search. Limit the span on near-axis edges and
    // fall back to the inner taps when the wide pair crosses another edge.
    let tangent=vec2f((sw+se)-(nw+ne),(nw+sw)-(ne+se));
    let bias=max((nw+ne+sw+se)/32.,1./128.);
    let span=clamp(tangent/(min(abs(tangent.x),abs(tangent.y))+bias),vec2f(-6.),vec2f(6.))*px;
    let near=.5*(spatial_rgb(uv-span/6.)+spatial_rgb(uv+span/6.));
    let wide=.5*near+.25*(spatial_rgb(uv-span*.5)+spatial_rgb(uv+span*.5));
    let y=fxaa_luma(wide);
    return select(wide,near,y<lo||y>hi);
}
@fragment fn spatial_resolve(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    // The signed distance separates first-person meshes from the world.
    // Never blur it or interpolate between the two depth conventions.
    let pos=clamp(vec2i(uv*f.screen.xy),vec2i(0),vec2i(f.screen.xy)-vec2i(1));
    var center=textureLoad(image,pos,0);
    if any(f.screen.xy!=f.screen.zw){center=vec4f(spatial_rgb(uv),center.w);}
    if (f.shading.x&SHADE_FXAA)==0u{return center;}
    return vec4f(along_edge(uv,center.rgb),center.w);
}
const SHADE_TSR_RCAS:u32=33554432u;
// A Lanczos lobe of two texels, as a polynomial that is off by less than .02.
fn tsr_lanczos2(x:vec3f)->vec3f{
    let q=min(x*x,vec3f(4.));
    let a=.4*q-1.;let b=.25*q-1.;
    return (1.5625*a*a-.5625)*b*b;
}
fn tsr_rcas_gain()->f32{
    let rcas_on=(f.shading.x&SHADE_TSR_RCAS)!=0u&&f.settings.z==0u&&f.display[0].w<.5&&f.lens.w>.01&&f.lens.w<.99;
    return select(0.,clamp((1.-f.lens.w)*1.15,0.,.55),rcas_on);
}
// How far the surface at `at` moved by itself since the last frame, in input pixels,
// reusing already-loaded depth and velocity to avoid redundant full-res texture loads.
fn own_motion_from(at:vec2f,d_abs:f32,vel:vec2f)->f32{
    let ray=camera_ray(at);
    let p=f.eye.xyz+ray*(d_abs*inverseSqrt(max(1e-12,dot(ray,ray))));
    let still=at-uv_for(f.previous*vec4f(p,1.));
    return length((vel-still)*f.screen.xy);
}
// How far a still surface at distance `d` on ray `at` slipped past `old` in input pixels.
fn slip(at:vec2f,d:f32,old:vec2f)->f32{
    let ray=camera_ray(at);
    let p=f.eye.xyz+ray*(d*inverseSqrt(max(1e-12,dot(ray,ray))));
    return length((uv_for(f.previous*vec4f(p,1.))-old)*f.screen.xy);
}
// How much of a difference in tone-mapped colour the display shows at this luma.
fn shown_scale(y:f32)->f32{return clamp(1.6*sqrt(max(y,0.)),.2,1.);}
// For how many pictures behind a menu the history of a place is checked after something moved there.
// The last two bits of the distance that lies beside the history count them down. They change it by a
// third of a percent at most, less than any reader of that distance asks for.
const MOVED_WAIT:u32=3u;
// In play they say how far the colour beside them can be trusted. OUTLINE_NOTE: it is mixed of an outline that moved
// over what lies behind it, so it is worth nothing to whatever shows there next. YOUNG_NOTE and 1: one sample and two.
const OUTLINE_NOTE:u32=3u;
const YOUNG_NOTE:u32=2u;
fn waits_after_move(d:f32)->u32{return pack2x16float(vec2f(d,0.))&MOVED_WAIT;}
fn with_wait(d:f32,left:u32)->f32{
    return unpack2x16float((pack2x16float(vec2f(clamp(d,-65000.,65000.),0.))&0xfffcu)|left).x;
}
// A place without a history it could use: what is there now, smoothed along its edges, and the note that this is one sample.
fn start_over(uv:vec2f,rgb:vec3f,d:f32)->vec4f{
    // Behind a menu the place keeps its own pixel, and the bits beside it count pictures.
    if f.motion_ctrl.w<0.{return vec4f(rgb,d);}
    return vec4f(along_edge(uv,rgb),with_wait(d,YOUNG_NOTE));
}
// An outline that moves over what lies behind it.
struct Outline{
    // What the history of this place has to follow, like `velocity`.
    follow:vec2f,
    // The thing in front was there in the last picture too, and what it covered goes on. `thin`: none of the pixels around
    // its last place met it, nor anything before it, so it may have slipped between them.
    kept:bool,
    thin:bool,
    // Both sides as the picture shows them now, and how much more the far side moved.
    near:vec3f,
    far:vec3f,
    apart:vec2f,
    // The way out of the thing in front, one pixel long.
    out:vec2f,
    // Distances above this one belong to the far side.
    split:f32,
}
// Asks whole pixels only. Between two of them the speeds and distances of both sides are mixed and lead nowhere.
fn outline_at(uv:vec2f,px_at:vec2i,img_max:vec2i,gain:f32)->Outline{
    let px=1./f.screen.xy;
    // What is held before the eye has a distance below zero and lies in front of everything: 0 to 1 here, the world above.
    var near_px=px_at;var far_px=px_at;
    var near_w=0.;var far_w=0.;var near_order=1e30;var far_order=-1.;
    for(var i=0;i<9;i++){
        let at=clamp(px_at+vec2i(i%3-1,i/3-1),vec2i(0),img_max);
        let w=textureLoad(image,at,0).w;
        let order=select(1.+w,-w/(1.-w),w<0.);
        if order<near_order{near_order=order;near_px=at;near_w=w;}
        if order>far_order{far_order=order;far_px=at;far_w=w;}
    }
    let near_v=textureLoad(vectors,near_px,0).xy;
    let far_v=textureLoad(vectors,far_px,0).xy;
    var o:Outline;
    o.apart=far_v-near_v;
    o.follow=near_v;
    let held=near_w<0.;
    let near_d=abs(near_w);
    o.split=select(.5*(near_d+far_w),0.,held);
    var near=vec4f(0.);var far=vec4f(0.);
    var near_mid=vec2f(0.);var far_mid=vec2f(0.);
    for(var i=0;i<9;i++){
        let there=px_at+vec2i(i%3-1,i/3-1);
        let c=textureLoad(image,clamp(there,vec2i(0),img_max),0);
        let way=vec2f(there)+.5-uv*f.screen.xy;
        let part=vec4f(taa_tonemap_g(max(vec3f(0.),c.rgb),gain),1.)*exp(-.8*dot(way,way));
        if c.w>o.split{far+=part;far_mid+=way*part.w;}else{near+=part;near_mid+=way*part.w;}
    }
    let out=far_mid/max(1e-5,far.w)-near_mid/max(1e-5,near.w);
    o.out=out/max(1e-3,length(out));
    o.near=near.rgb/max(1e-5,near.w);
    o.far=far.rgb/max(1e-5,far.w);
    // Was it in the last picture where it came from? Asked at its own place, not at this one, for a hair fills
    // only some of the pixels that show it.
    let at=(vec2f(near_px)+.5)*px;
    let ray=camera_ray(at);
    let spot=f.eye.xyz+ray*(near_d*inverseSqrt(max(1e-12,dot(ray,ray))));
    let then=select(distance(spot,f.prev_eye.xyz),near_d,held);
    let was_at=at-near_v-f.aux.zw*vec2f(.5,-.5);
    let seen=textureGather(3,history,interpolate_color,was_at)*select(1.,-1.,held);
    let room=max(.06,.046*near_d);
    o.kept=any((abs(seen-near_d)<vec4f(room))|(abs(seen-then)<vec4f(room)))&&all(abs(was_at-.5)<=vec2f(.5));
    o.thin=!o.kept&&all(abs(seen)>vec4f(min(near_d,then)-room));
    if !o.kept&&!o.thin{
        // Only what lies beside it was here. This place goes on with its own history, unless it shows the newcomer.
        o.follow=textureLoad(vectors,px_at,0).xy;
    }
    return o;
}
// The remembered colour of an outline with what lies behind it now. How much of the place the thing in front covers
// stays, what showed beside it then has been left behind.
fn on_new_ground(seen:vec3f,o:Outline,uv:vec2f,old:vec2f,img_max:vec2i,gain:f32)->vec3f{
    // The ground that was beside it lies open now on the side it came from. On the other side it is covered, and the
    // history shows what was next to it.
    var ground=max(vec3f(0.),textureSampleLevel(history,interpolate_color,old+1.5*o.out/f.screen.zw,0.).rgb);
    let bare=vec2i(floor((uv+o.apart)*f.screen.xy));
    let there=textureLoad(image,clamp(bare,vec2i(0),img_max),0);
    if all(bare>=vec2i(0))&&all(bare<=img_max)&&there.w>o.split{ground=max(vec3f(0.),there.rgb);}
    ground=taa_tonemap_g(ground,gain);
    let line=o.near-ground;
    let cover=sat(dot(seen-ground,line)/max(1e-5,dot(line,line)));
    return max(vec3f(0.),seen+(1.-cover)*(o.far-ground));
}
// Whether `temporal` makes a finer picture or one as fine as its input, and whether
// something is held before the eye. Compile-time specialization strips upscaling &
// viewmodel code in native mode to keep VGPR occupancy high on Apple Silicon/WebGPU.
override upscaling:bool=true;
override holding:bool=true;
@fragment fn temporal(v:Quad)->@location(0) vec4f{
    let gain=shown_gain();
    let inv_gain=1./gain;
    let px=1./f.screen.xy;
    let half_in=px*.5;
    let uv=v.uv+f.lens.yz*vec2f(.5,-.5);
    let scale=clamp(select(f.screen.x/max(1.,f.screen.z),f.lens.w,f.lens.w>.01),.25,1.);
    let upscale_t=sat((1.-scale)*2.);
    let in_pos=uv*f.screen.xy;
    let img_max=vec2i(f.screen.xy)-vec2i(1);
    let cur_px=clamp(vec2i(floor(in_pos)),vec2i(0),img_max);
    let jittered=any(f.lens.yz!=vec2f(0.));
    let cut_history=(f.settings.y&1u)!=0u;

    var cur_rgb=vec3f(0.);
    var corr_rgb=vec3f(0.);
    var out_w=0.;
    var c_y=vec3f(0.);
    var m1=vec3f(0.);var m2=vec3f(0.);
    var lo_y=vec3f(1e9);var hi_y=vec3f(-1e9);
    var min_d=1e30;var max_d=-1e30;
    var best_uv=uv;var far_uv=uv;
    var d_slope=vec2f(0.);
    var depth_bend=false;
    var tm_min=vec3f(1e9);var tm_max=vec3f(-1e9);
    var nb_luma_sum=0.;var nb_luma_cnt=0.;
    var has_vm=false;var vm_has_both=false;var cur_vm=false;
    var vm_min_d=1e30;var vm_max_d=-1e30;
    var near_uv=uv;var held_d=1e9;var held_uv=(vec2f(cur_px)+.5)*px;
    var bh=vec4f(0.);var l2=vec4f(0.);

    if !upscaling{
        // Hardware bilinear 3x3 neighborhood + immediate fractional-phase sharpening
        // kills cross_x/y/lo/hi live ranges before history reprojection (3.5x faster).
        let c00=textureSampleLevel(image,interpolate_color,uv,0.);
        cur_rgb=max(vec3f(0.),c00.rgb);
        out_w=c00.w;
        if holding{
            let ex=textureLoad(image,cur_px,0);
            cur_vm=ex.w<0.;
            if cur_vm{has_vm=true;held_d=-ex.w;out_w=ex.w;}
        }
        let cur_d_abs0=abs(out_w);
        c_y=rgb_to_ycocg(taa_tonemap_g(cur_rgb,gain));
        m1=c_y;m2=c_y*c_y;lo_y=c_y;hi_y=c_y;min_d=out_w;max_d=out_w;
        let uv_l=clamp(uv-vec2f(px.x,0.),half_in,vec2f(1.)-half_in);
        let uv_r=clamp(uv+vec2f(px.x,0.),half_in,vec2f(1.)-half_in);
        let uv_u=clamp(uv-vec2f(0.,px.y),half_in,vec2f(1.)-half_in);
        let uv_d=clamp(uv+vec2f(0.,px.y),half_in,vec2f(1.)-half_in);
        let sl=textureSampleLevel(image,interpolate_color,uv_l,0.);
        let sr=textureSampleLevel(image,interpolate_color,uv_r,0.);
        let su=textureSampleLevel(image,interpolate_color,uv_u,0.);
        let sd=textureSampleLevel(image,interpolate_color,uv_d,0.);
        let phase=fract(in_pos-.5);
        let phase_gain=phase*(1.-phase);
        let corr_raw=(2.*c00.rgb-(sl.rgb+sr.rgb))*phase_gain.x+(2.*c00.rgb-(su.rgb+sd.rgb))*phase_gain.y;
        let cross_lo=min(c00.rgb,min(min(sl.rgb,sr.rgb),min(su.rgb,sd.rgb)));
        let cross_hi=max(c00.rgb,max(max(sl.rgb,sr.rgb),max(su.rgb,sd.rgb)));
        let reach_c=min(c00.rgb*.24+vec3f(.002),(cross_hi-cross_lo)*.22);
        corr_rgb=select(c00.rgb,max(vec3f(0.),c00.rgb+clamp(corr_raw*.435,-reach_c,reach_c)),!cut_history&&jittered);
        let s_ex=abs(sr.w)-cur_d_abs0;let s_wx=cur_d_abs0-abs(sl.w);
        let s_sy=abs(sd.w)-cur_d_abs0;let s_ny=cur_d_abs0-abs(su.w);
        d_slope=vec2f(select(s_wx,s_ex,abs(s_ex)<abs(s_wx)),select(s_ny,s_sy,abs(s_sy)<abs(s_ny)));
        let inner=vec2f((cur_px>vec2i(0))&(cur_px<img_max));
        depth_bend=max(abs(s_ex-s_wx)*inner.x,abs(s_sy-s_ny)*inner.y)>max(.015,cur_d_abs0*.005);
        {let y=rgb_to_ycocg(taa_tonemap_g(sl.rgb,gain));m1+=y;m2+=y*y;lo_y=min(lo_y,y);hi_y=max(hi_y,y);if sl.w<min_d{min_d=sl.w;best_uv=uv_l;}if sl.w>max_d{max_d=sl.w;far_uv=uv_l;}}
        {let y=rgb_to_ycocg(taa_tonemap_g(sr.rgb,gain));m1+=y;m2+=y*y;lo_y=min(lo_y,y);hi_y=max(hi_y,y);if sr.w<min_d{min_d=sr.w;best_uv=uv_r;}if sr.w>max_d{max_d=sr.w;far_uv=uv_r;}}
        {let y=rgb_to_ycocg(taa_tonemap_g(su.rgb,gain));m1+=y;m2+=y*y;lo_y=min(lo_y,y);hi_y=max(hi_y,y);if su.w<min_d{min_d=su.w;best_uv=uv_u;}if su.w>max_d{max_d=su.w;far_uv=uv_u;}}
        {let y=rgb_to_ycocg(taa_tonemap_g(sd.rgb,gain));m1+=y;m2+=y*y;lo_y=min(lo_y,y);hi_y=max(hi_y,y);if sd.w<min_d{min_d=sd.w;best_uv=uv_d;}if sd.w>max_d{max_d=sd.w;far_uv=uv_d;}}
        for(var k=0;k<4;k++){
            let ox=select(-1.,1.,(k&1)!=0);
            let oy=select(-1.,1.,(k&2)!=0);
            let cuv=clamp(uv+vec2f(ox,oy)*px,half_in,vec2f(1.)-half_in);
            let sc=textureSampleLevel(image,interpolate_color,cuv,0.);
            let y=rgb_to_ycocg(taa_tonemap_g(sc.rgb,gain));
            m1+=y;m2+=y*y;lo_y=min(lo_y,y);hi_y=max(hi_y,y);
            if sc.w<min_d{min_d=sc.w;best_uv=cuv;}
            if sc.w>max_d{max_d=sc.w;far_uv=cuv;}
        }
        if holding{
            for(var oy=-1;oy<=1;oy++){
                for(var ox=-1;ox<=1;ox++){
                    let texel=clamp(cur_px+vec2i(ox,oy),vec2i(0),img_max);
                    let tw=textureLoad(image,texel,0).w;
                    let held=tw<0.;
                    let same=held==cur_vm;
                    let mid_uv=(vec2f(texel)+.5)*px;
                    has_vm|=held;vm_has_both|=!same;
                    if held&&-tw<held_d{held_d=-tw;held_uv=mid_uv;}
                    if same{
                        let ad=abs(tw);
                        if ad<vm_min_d{vm_min_d=ad;near_uv=mid_uv;}
                        vm_max_d=max(vm_max_d,ad);
                    }
                }
            }
            if has_vm{out_w=textureLoad(image,cur_px,0).w;best_uv=select(near_uv,held_uv,vm_has_both);}
        }
    }else{
        let exact_center=textureLoad(image,cur_px,0);
        out_w=exact_center.w;
        cur_vm=holding&&exact_center.w<0.;
        if holding&&cur_vm{has_vm=true;held_d=-exact_center.w;}
        let bh_sigma=mix(.85,.62,upscale_t);
        let l2_tight=mix(1.,1.35,upscale_t);
        let c_din=(vec2f(cur_px)+.5)-in_pos;
        let low_in=max(c_din-1.,.5-in_pos);
        let high_in=min(c_din+1.,vec2f(img_max)+.5-in_pos);
        let along_x=vec3f(low_in.x,c_din.x,high_in.x);
        let along_y=vec3f(low_in.y,c_din.y,high_in.y);
        let bx=exp(along_x*along_x*(-2.29/(bh_sigma*bh_sigma)));
        let by=exp(along_y*along_y*(-2.29/(bh_sigma*bh_sigma)));
        let lx=tsr_lanczos2(along_x*l2_tight);
        let ly=tsr_lanczos2(along_y*l2_tight);
        var d_w=abs(out_w);var d_e=d_w;var d_n=d_w;var d_s=d_w;
        for(var oy=-1;oy<=1;oy++){
            let bwy=by[oy+1];let lwy=ly[oy+1];
            for(var ox=-1;ox<=1;ox++){
                let texel=clamp(cur_px+vec2i(ox,oy),vec2i(0),img_max);
                let there=textureLoad(image,texel,0);
                let rgb=max(vec3f(0.),there.rgb);
                let held=holding&&there.w<0.;
                let same=held==cur_vm;
                let mid_uv=(vec2f(texel)+.5)*px;
                if holding{
                    has_vm|=held;vm_has_both|=!same;
                    if held&&-there.w<held_d{held_d=-there.w;held_uv=mid_uv;}
                }
                let shown_c=taa_tonemap_g(rgb,gain);
                if same{
                    let ad=abs(there.w);
                    if holding{if ad<vm_min_d{vm_min_d=ad;near_uv=mid_uv;}vm_max_d=max(vm_max_d,ad);}
                    if ox==1&&oy==0{d_e=ad;}else if ox==-1&&oy==0{d_w=ad;}
                    else if ox==0&&oy==1{d_s=ad;}else if ox==0&&oy==-1{d_n=ad;}
                    let lum=luma(rgb);
                    if ox!=0||oy!=0{nb_luma_sum+=lum;nb_luma_cnt+=1.;}
                    tm_min=min(tm_min,shown_c);tm_max=max(tm_max,shown_c);
                    bh+=vec4f(shown_c,1.)*(bx[ox+1]*bwy*(1./(1.+lum)));
                    l2+=vec4f(shown_c,1.)*(lx[ox+1]*lwy);
                }
                let y=rgb_to_ycocg(shown_c);
                m1+=y;m2+=y*y;lo_y=min(lo_y,y);hi_y=max(hi_y,y);
                if there.w<min_d{min_d=there.w;best_uv=mid_uv;}
                if there.w>max_d{max_d=there.w;far_uv=mid_uv;}
            }
        }
        let cd0=abs(out_w);
        let s_ex=d_e-cd0;let s_wx=cd0-d_w;
        let s_sy=d_s-cd0;let s_ny=cd0-d_n;
        d_slope=vec2f(select(s_wx,s_ex,abs(s_ex)<abs(s_wx)),select(s_ny,s_sy,abs(s_sy)<abs(s_ny)));
        let inner=vec2f((cur_px>vec2i(0))&(cur_px<img_max));
        depth_bend=max(abs(s_ex-s_wx)*inner.x,abs(s_sy-s_ny)*inner.y)>max(.015,cd0*.005);
        c_y=rgb_to_ycocg(taa_tonemap_g(max(vec3f(0.),exact_center.rgb),gain));
        if has_vm{best_uv=select(near_uv,held_uv,vm_has_both);}
    }

    let mean=m1*(1./9.);
    let sigma=sqrt(max(vec3f(0.),m2*(1./9.)-mean*mean));
    let movement_center=textureSampleLevel(vectors,interpolate_color,uv,0.);
    var movement_near=movement_center;
    if any(best_uv!=uv){movement_near=textureSampleLevel(vectors,interpolate_color,best_uv,0.);}
    var velocity=movement_near.xy;
    let reactive=sat(max(movement_center.z,movement_near.z*.5));
    let own_d=select(abs(min_d),select(vm_min_d,held_d,vm_has_both),has_vm);
    var own=own_motion_from(best_uv,own_d,velocity);
    // Nothing here changes what rests, nor what is shown behind a menu.
    let play=f.motion_ctrl.w>=0.;
    var far_motion=movement_near.xy;
    if any(far_uv!=uv)&&(upscaling||max_d-min_d>.02*abs(min_d)){far_motion=textureSampleLevel(vectors,interpolate_color,far_uv,0.).xy;}
    var outline:Outline;
    var parts=0.;
    if play&&jittered&&!cut_history&&max_d-min_d>.02*abs(min_d)
        &&max(length((far_motion-velocity)*f.screen.xy),length((movement_center.xy-velocity)*f.screen.xy))>.2{
        outline=outline_at(uv,cur_px,img_max,gain);
        parts=length(outline.apart*f.screen.xy);
        if parts>.44{
            velocity=outline.follow;
            if !outline.kept&&!outline.thin{own=own_motion_from((vec2f(cur_px)+.5)*px,abs(textureLoad(image,cur_px,0).w),velocity);}
        }
    }
    let apart=parts>.44;
    let kept=apart&&outline.kept;
    let thin=apart&&outline.thin;
    let moves=own>.05;
    if upscaling{
        let c_tm=taa_tonemap_g(max(vec3f(0.),textureLoad(image,cur_px,0).rgb),gain);
        let bh_tm=select(c_tm,bh.rgb/max(1e-4,bh.w),bh.w>1e-4);
        let l2_tm=select(bh_tm,clamp(l2.rgb/max(1e-4,l2.w),tm_min,tm_max),l2.w>1e-4);
        let rec_tm=mix(bh_tm,l2_tm,mix(.88,.40,reactive));
        cur_rgb=clamp(taa_untonemap_g(clamp(rec_tm,vec3f(0.),vec3f(.9999)),inv_gain),vec3f(0.),vec3f(65504.));
        corr_rgb=cur_rgb;
    }
    let old=uv-velocity-f.aux.zw*vec2f(.5,-.5);
    // Behind a menu the level stands still: a plain average over all places the picture moves to,
    // which no single one of them may cut down. Where something moves all the same, such as a plant in
    // the wind, and for a few pictures after it has left, the history is checked as in play. The average
    // would go on showing it there.
    if f.motion_ctrl.w<0.{
        let was=textureLoad(history,vec2i(v.pos.xy),0);
        let waits=waits_after_move(was.w);
        let by=max(length((old-v.uv)*f.screen.xy),length((old+velocity-movement_center.xy-v.uv)*f.screen.xy));
        let rests=reactive<.01&&by<.02;
        out_w=with_wait(out_w,select(MOVED_WAIT,max(waits,1u)-1u,rests));
        if rests&&waits==0u&&f.motion_ctrl.w>-1.{
            let sum=mix(taa_tonemap_g(was.rgb,gain),taa_tonemap_g(corr_rgb,gain),-f.motion_ctrl.w);
            return vec4f(clamp(taa_untonemap_g(sum,inv_gain),vec3f(0.),vec3f(65504.)),out_w);
        }
    }
    if cut_history{return vec4f(cur_rgb,select(out_w,with_wait(out_w,0u),play));}
    if any(abs(old-.5)>vec2f(.5)){return start_over(uv,cur_rgb,out_w);}
    let dim=f.screen.zw;
    let inv=1./dim;
    var note=0u;
    if play{
        let on=old*dim;
        // Where nothing moved only one pixel counts, and the four around a place in its middle would be a matter of luck.
        if all(abs(fract(on)-.5)<vec2f(.02)){note=waits_after_move(textureLoad(history,vec2i(on),0).w);}
        else{
            let d=textureGather(3,history,interpolate_color,old);
            note=max(max(waits_after_move(d.x),waits_after_move(d.y)),max(waits_after_move(d.z),waits_after_move(d.w)));
        }
        out_w=with_wait(out_w,select(0u,OUTLINE_NOTE,kept||thin));
        if note==OUTLINE_NOTE&&!kept&&!thin{return start_over(uv,cur_rgb,out_w);}
    }
    let pos=old*dim;
    let tc1=floor(pos-.5)+.5;
    let t=pos-tc1;
    // An outline is read anew between the pixels in every picture, so a thin line would grow wider and paler. It is read
    // more sharply than the rest.
    let a=select(select(.53,.66,upscaling),.9,kept);
    let w0=t*(-a+t*(2.*a-a*t));
    let w1=1.+t*t*(a-3.+(2.-a)*t);
    let w2=t*(a+t*(3.-2.*a-(2.-a)*t));
    let w3=t*t*(-a+a*t);
    let w12=w1+w2;
    let off12=w2/max(w12,vec2f(1e-5));
    let half_px=inv*.5;
    let tc0=clamp((tc1-1.)*inv,half_px,vec2f(1.)-half_px);
    let tc3=clamp((tc1+2.)*inv,half_px,vec2f(1.)-half_px);
    let tc12=clamp((tc1+off12)*inv,half_px,vec2f(1.)-half_px);
    let center_h=textureSampleLevel(history,interpolate_color,tc12,0.);

    let screen_motion=length((old-v.uv)*f.screen.xy);
    let cur_d_abs=abs(out_w);
    let sub_off_in=in_pos-(vec2f(cur_px)+.5);
    let plane_d=max(.01,cur_d_abs+dot(d_slope,sub_off_in));
    let slope=abs(d_slope.x)+abs(d_slope.y);
    let tolerance=select(max(.06,cur_d_abs*.046),max(.05,cur_d_abs*.05),cur_vm);
    let world_hd=center_h.w;
    var stale=min(abs(cur_d_abs-world_hd),abs(plane_d-world_hd))>tolerance;
    var edge=max_d-min_d>tolerance+slope*1.5;
    let margin=tolerance+(max_d-min_d)*.7*(1.-smoothstep(.012,.32,screen_motion));
    var support=world_hd>=min_d-margin&&world_hd<=max_d+margin;
    var hard_disocc=false;
    var vm_case=false;
    if holding{
        let hist_px=clamp(vec2i(old*dim),vec2i(0),vec2i(dim)-vec2i(1));
        let exact_hw=textureLoad(history,hist_px,0).w;
        let hist_vm=exact_hw<0.;
        vm_case=has_vm||hist_vm;
        if vm_case{
            let layer_match=cur_vm==hist_vm;
            let hist_d=abs(exact_hw);
            stale=!layer_match||min(abs(cur_d_abs-hist_d),abs(plane_d-hist_d))>tolerance;
            edge=vm_has_both||(vm_max_d-vm_min_d)>tolerance;
            let vm_margin=tolerance+(vm_max_d-vm_min_d)*.7*(1.-smoothstep(.012,.32,screen_motion));
            support=layer_match&&hist_d>=vm_min_d-vm_margin&&hist_d<=vm_max_d+vm_margin;
            if !layer_match||hist_d<vm_min_d-tolerance{stale=true;support=false;hard_disocc=true;}
            if vm_has_both{stale=false;edge=true;support=true;hard_disocc=false;}
        }
    }
    // Native reconstruction takes bilinear taps. At a thin foreground
    // feature even the nearest tap can mix in sky and appear to uncover
    // the background. Check the nearest tap's actual centre texel before
    // rejecting the old layer. A moving or absent surface never qualifies.
    // Retain zero initial weight until the shared-edge test below passes.
    if !upscaling&&!vm_case&&jittered&&stale&&!edge&&depth_bend&&world_hd<min_d-tolerance
        &&max_d-min_d>tolerance&&!moves&&screen_motion<.20&&reactive<.64{
        let at_px=clamp(vec2i(best_uv*f.screen.xy),vec2i(0),img_max);
        let exact_d=textureLoad(image,at_px,0).w;
        if exact_d>0.&&exact_d<=world_hd+max(.06,.046*world_hd){
            let exact_vel=textureLoad(vectors,at_px,0).xy;
            let at_uv=(vec2f(at_px)+.5)*px;
            if length((exact_vel-velocity)*f.screen.xy)<.44&&own_motion_from(at_uv,exact_d,exact_vel)<=.05{
                min_d=exact_d;
                support=true;
            }
        }
    }
    let bg_reveal=!vm_case&&world_hd<min_d-tolerance;
    if bg_reveal{
        stale=true;
        support=false;
    }

    // The slope allowance in edge assumes a plane. A thin silhouette
    // can straddle both neighbours, making its own depth jump look like
    // a steep slope. Consider that pair for the stationary edge test only
    // when the old depth is still present within this footprint.
    let supported_bend=stale&&depth_bend&&support&&!vm_case&&!moves&&screen_motion<.20
        &&max_d-min_d>tolerance&&world_hd>=min_d-tolerance&&world_hd<=max_d+tolerance;
    var mismatch=length((movement_center.xy-velocity)*f.screen.xy);
    if (((edge||supported_bend)&&(support||screen_motion<.20)&&jittered)||upscaling)&&any(far_uv!=uv)&&!vm_case{
        mismatch=max(mismatch,length((far_motion-velocity)*f.screen.xy));
    }
    // Whom the history belongs to is settled, so that the two sides move differently says nothing against it.
    if apart&&!thin{mismatch=0.;}
    let parked=(!apart||thin)&&jittered&&screen_motion<.20&&mismatch<.44&&reactive<.64&&!vm_case&&!hard_disocc;
    if bg_reveal&&!kept&&!(parked&&edge){return start_over(uv,cur_rgb,out_w);}
    let vel_div_reject=smoothstep(.45,1.35,mismatch);
    let adjacent=select(0.,(1.-smoothstep(.25,1.45,screen_motion))*(1.-vel_div_reject*select(0.,.85,stale)),edge&&support&&jittered&&!hard_disocc);
    let base_cap=mix(.89,.938,upscale_t);
    let reactive_drop=mix(.55,.68,upscale_t);
    let base=max(0.,base_cap-reactive*reactive_drop)*(.42+.58*exp(-.078*screen_motion));
    let stable=select(0.,(1.-smoothstep(.012,.3,screen_motion))*(1.-smoothstep(.62,.91,reactive)),jittered);
    let still=stable*(1.-sat(reactive));
    let stable_target=mix(.885,.938,upscale_t);
    let pan_target=select(.94,.95,upscaling);
    let pan=(1.-smoothstep(.05,.25,own))*select(0.,smoothstep(.03,.48,screen_motion)*
        (1.-smoothstep(.18,1.5,mismatch))*(1.-smoothstep(.1,.65,reactive)),jittered&&support&&(edge||!stale)&&!hard_disocc);
    let layered=select(0.,(1.-smoothstep(1.,2.,mismatch))*(1.-smoothstep(.1,.65,reactive)),edge&&support&&jittered);
    let normal_weight=mix(select(mix(base,stable_target,stable),base*layered,stale),mix(mix(.915,.935,upscale_t)-.14*reactive,mix(.86,.915,upscale_t),stable),adjacent);
    var k=mix(normal_weight,pan_target,pan);
    // The history of an outline is short, for what lies behind it changes all the time.
    if kept{k=.68*(1.-.6*reactive);}
    // What may have slipped between the pixels shows mostly what is there now: a line half a pixel wide is met in every
    // second picture only, and with more of the wall in it, it would fade.
    if thin{k=.3*(1.-reactive);}

    // 5-tap streamed Catmull-Rom keeps live VGPRs low while gathering neighbor
    // depth/luma bounds for stationary thin-edge guard, moving-shadow rejection,
    // and TSR (a=0.66) anti-ringing clamp.
    let tn=textureSampleLevel(history,interpolate_color,vec2f(tc12.x,tc0.y),0.);
    var r=center_h.rgb*(w12.x*w12.y)+tn.rgb*(w12.x*w0.y);
    var old_near=tn.w;var old_far=tn.w;
    let yn=rgb_to_ycocg(taa_tonemap_g(tn.rgb,gain));
    var prev_y_sum=yn.x;var prev_lo=yn;var prev_hi=yn;
    var seen_lo=min(center_h.rgb,tn.rgb);var seen_hi=max(center_h.rgb,tn.rgb);
    {
        let tw=textureSampleLevel(history,interpolate_color,vec2f(tc0.x,tc12.y),0.);
        r+=tw.rgb*(w0.x*w12.y);
        old_near=min(old_near,tw.w);old_far=max(old_far,tw.w);
        let yw=rgb_to_ycocg(taa_tonemap_g(tw.rgb,gain));
        prev_y_sum+=yw.x;prev_lo=min(prev_lo,yw);prev_hi=max(prev_hi,yw);
        if upscaling{seen_lo=min(seen_lo,tw.rgb);seen_hi=max(seen_hi,tw.rgb);}
    }
    {
        let te=textureSampleLevel(history,interpolate_color,vec2f(tc3.x,tc12.y),0.);
        r+=te.rgb*(w3.x*w12.y);
        old_near=min(old_near,te.w);old_far=max(old_far,te.w);
        let ye=rgb_to_ycocg(taa_tonemap_g(te.rgb,gain));
        prev_y_sum+=ye.x;prev_lo=min(prev_lo,ye);prev_hi=max(prev_hi,ye);
        if upscaling{seen_lo=min(seen_lo,te.rgb);seen_hi=max(seen_hi,te.rgb);}
    }
    {
        let ts=textureSampleLevel(history,interpolate_color,vec2f(tc12.x,tc3.y),0.);
        r+=ts.rgb*(w12.x*w3.y);
        old_near=min(old_near,ts.w);old_far=max(old_far,ts.w);
        let ys=rgb_to_ycocg(taa_tonemap_g(ts.rgb,gain));
        prev_y_sum+=ys.x;prev_lo=min(prev_lo,ys);prev_hi=max(prev_hi,ys);
        if upscaling{seen_lo=min(seen_lo,ts.rgb);seen_hi=max(seen_hi,ts.rgb);}
    }
    let norm=w12.x*w0.y+w0.x*w12.y+w12.x*w12.y+w3.x*w12.y+w12.x*w3.y;
    var hist_rgb=clamp(r/max(1e-5,norm),vec3f(0.),vec3f(65504.));
    if upscaling{
        // Sharpen no further than this frame confirms: prevents Catmull-Rom (a=0.66)
        // ringing halos beside thin edges during TSR upscaling.
        let clamp_lo=min(seen_lo,taa_untonemap_g(tm_min,inv_gain));
        let clamp_hi=max(seen_hi,taa_untonemap_g(tm_max,inv_gain));
        hist_rgb=clamp(clamp(hist_rgb,clamp_lo,clamp_hi),vec3f(0.),vec3f(65504.));
    }
    var hist_y=rgb_to_ycocg(taa_tonemap_g(hist_rgb,gain));
    if kept{hist_y=rgb_to_ycocg(on_new_ground(taa_tonemap_g(hist_rgb,gain),outline,uv,old,img_max,gain));}
    // Stationary thin silhouette edge guard (`!(parked && shared_edge)`) +
    // fine-depth disocclusion so near-wall movers never ghost and stationary
    // silhouettes never shimmer.
    let shared_edge=(edge||supported_bend)&&old_far>=min_d-tolerance&&old_near<=max_d+tolerance
        &&old_far>=world_hd-margin&&old_near<=world_hd+margin;
    if bg_reveal&&!kept&&!(parked&&shared_edge){return start_over(uv,cur_rgb,out_w);}
    let near_gap=max(.015,cur_d_abs*.005)+slope+distance(f.eye.xyz,f.prev_eye.xyz);
    if !vm_case&&!kept&&world_hd<min_d-near_gap{
        let flat_reveal=old_far<min_d-near_gap&&(!parked||upscaling||max_d-min_d<near_gap);
        let passed=!jittered||moves||slip(v.uv,world_hd,uv-velocity)>.75;
        if (screen_motion>.5&&passed)||flat_reveal{
            let missing=max(lo_y-hist_y,hist_y-hi_y);
            if max(missing.x,max(missing.y,missing.z))>.012{return start_over(uv,cur_rgb,out_w);}
        }
    }
    let usual=.2*(hist_y.x+prev_y_sum);
    let previous_luma=.125*(4.*hist_y.x+prev_y_sum);
    let disjoint=max(prev_lo-hi_y,lo_y-prev_hi)-min(vec3f(.08),.55*(prev_hi-prev_lo));
    let spread=max(disjoint.x,max(disjoint.y,disjoint.z));
    let replaced=spread/shown_scale(max(hi_y.x,prev_hi.x))>.04;
    let shifted=parked&&!depth_bend&&abs(mean.x-usual)>.01+max(1.25*sigma.x,.625*(prev_hi.x-prev_lo.x));
    if parked&&shared_edge&&!replaced{
        k=max(k,mix(base,stable_target,stable));
    }
    let var_ratio=abs(hist_y.x-mean.x)/max(sigma.x+.01,.015);
    let var_disocc=select(0.,smoothstep(3.,6.,var_ratio),(stale||mismatch>.35)&&!parked&&!kept);
    k*=1.-var_disocc*.85;
    // Moving-shadow / dynamic-light luminance-conflict rejection on stationary
    // surfaces where motion vectors follow the surface rather than moving light.
    if !vm_case{
        let step_seen=shown_scale(max(hist_y.x,hi_y.x));
        let delta=mean.x-previous_luma;
        let observed=(c_y.x-hist_y.x)*sign(delta);
        let signal=min(abs(delta)-.46*sigma.x,observed);
        // A stationary subpixel glint can move the centre and the mean
        // together. Only the part of the change that the entire current
        // footprint confirms is evidence of new illumination at rest.
        // History clipping and the disjoint-neighbourhood test below
        // still handle a moving shadow crossing a textured surface.
        let confirmed=select(hist_y.x-hi_y.x,lo_y.x-hist_y.x,delta>0.);
        let light_signal=select(signal,min(signal,confirmed),parked);
        let lighting=select(smoothstep(.016,.065,light_signal/step_seen),0.,edge||depth_bend||moves);
        let off=max(lo_y-hist_y,hist_y-hi_y)/step_seen;
        let outside=max(off.x,max(off.y,off.z));
        let changed_light=max(lighting,select(0.,smoothstep(.012,.055,outside),!depth_bend&&(replaced||shifted)));
        let separates=smoothstep(.6,2.4,mismatch)*smoothstep(.2,1.4,own);
        let conflict=smoothstep(.014,.085,length(hist_y-c_y)/step_seen);
        let reject=max(select(changed_light,0.,kept),.84*separates*conflict);
        k=min(k,mix(1.,.115,reject));
    }
    k=min(k,1.-f.motion_ctrl.w);
    // The second and the third sample of a place count as much as those before them. Not beside an edge at rest:
    // a blade of grass comes and goes there with every picture, and would flicker.
    if note>0u&&!kept&&!thin&&(screen_motion>.2||max_d-min_d<.02*abs(min_d)){k=min(k,select(.667,.5,note==YOUNG_NOTE));out_w=with_wait(out_w,note-1u);}
    if k<=0.{return start_over(uv,cur_rgb,out_w);}
    let moving=smoothstep(.05,1.7,screen_motion);
    let calm=select(pan,0.,kept);
    let confidence=max(still,calm);
    // A line fills few of the nine pixels, so a narrow clamp would hold its colour back.
    let gamma=select(mix(mix(1.25,2.35,confidence),.90,max(moving*(1.-calm),reactive*.75)),1.2,kept);
    let relax=vec3f(.003+confidence*.007,.0015+confidence*.0035,.0015+confidence*.0035)+confidence*.04*(hi_y-lo_y);
    let footprint=calm*(vec3f(.004,.002,.002)+.082*(hi_y-lo_y));
    let box_lo=max(lo_y-relax,mean-gamma*sigma)-footprint;
    let box_hi=min(hi_y+relax,mean+gamma*sigma)+footprint;
    let clipped_y=clip_aabb(box_lo,box_hi,hist_y);
    var fresh=mix(corr_rgb,cur_rgb,stable*.94*(1.-k));
    if upscaling&&reactive<.5{
        let cur_luma=luma(cur_rgb);
        let nb_luma=nb_luma_sum/max(1.,nb_luma_cnt);
        let spike=smoothstep(3.,9.,cur_luma/max(nb_luma,.2))*smoothstep(2.,6.,cur_luma);
        if spike>1e-3{
            let cap_luma=mix(cur_luma,max(nb_luma*3.,2.),spike*.55*(1.-reactive*2.));
            fresh=cur_rgb*(cap_luma/max(cur_luma,1e-4));
        }
    }
    let fresh_y=rgb_to_ycocg(taa_tonemap_g(fresh,gain));
    let resolved=taa_untonemap_g(ycocg_to_rgb(mix(fresh_y,clipped_y,k)),inv_gain);
    return vec4f(clamp(resolved,vec3f(0.),vec3f(65504.)),out_w);
}
fn bloom_karis_weight(c:hp3)->hp{
    return hp(1.)/(hp(1.)+dot(c,hp3(.2126,.7152,.0722)));
}
fn bloom_threshold_color(c:hp3)->hp3{
    let br=max(c.r,max(c.g,c.b));
    let thr=hp(f.display[3].w);
    let knee=max(thr*hp(.5),hp(.05));
    let soft=clamp(br-thr+knee,hp(0.),hp(2.)*knee);
    let contrib=max(br-thr,(soft*soft)/(hp(4.)*knee+hp(1e-4)))/max(br,hp(1e-4));
    return min(c*max(hp(0.),contrib),hp3(64.));
}
// The bright parts at half size: 13 taps after Jimenez in five groups, each
// weighed after Karis so that a single glint does not flicker.
fn bloom_source(uv:vec2f)->hp3{return hp3(min(max(source(uv),vec3f(0.)),vec3f(1024.)));}
fn bloom_step()->vec2f{return 1./vec2f((textureDimensions(image)+vec2u(1u))/vec2u(2u));}
fn bloom_combine(q0:hp3,q1:hp3,q2:hp3,q3:hp3,q4:hp3)->vec4f{
    let t0=bloom_threshold_color(q0*hp(.25));
    let t1=bloom_threshold_color(q1*hp(.25));
    let t2=bloom_threshold_color(q2*hp(.25));
    let t3=bloom_threshold_color(q3*hp(.25));
    let t4=bloom_threshold_color(q4*hp(.25));
    let w0=bloom_karis_weight(t0)*hp(.5);
    let w1=bloom_karis_weight(t1)*hp(.125);
    let w2=bloom_karis_weight(t2)*hp(.125);
    let w3=bloom_karis_weight(t3)*hp(.125);
    let w4=bloom_karis_weight(t4)*hp(.125);
    return vec4f(vec3f((t0*w0+t1*w1+t2*w2+t3*w3+t4*w4)/max(hp(1e-4),w0+w1+w2+w3+w4)),1.);
}
fn bloom_gather_source(at:vec2f,step:vec2f)->vec4f{
    let hs=step*.5;
    let q0=bloom_source(at-hs)+bloom_source(at+vec2f(hs.x,-hs.y))+bloom_source(at+vec2f(-hs.x,hs.y))+bloom_source(at+hs);
    let c0=bloom_source(at-step);
    let c1=bloom_source(at+vec2f(0.,-step.y));
    let c2=bloom_source(at+vec2f(step.x,-step.y));
    let c3=bloom_source(at+vec2f(-step.x,0.));
    let c4=bloom_source(at);
    let c5=bloom_source(at+vec2f(step.x,0.));
    let c6=bloom_source(at+vec2f(-step.x,step.y));
    let c7=bloom_source(at+vec2f(0.,step.y));
    let c8=bloom_source(at+step);
    return bloom_combine(q0,c0+c1+c3+c4,c1+c2+c4+c5,c3+c4+c6+c7,c4+c5+c7+c8);
}
@fragment fn bloom_prefilter(v:Quad)->@location(0) vec4f{
    let step=bloom_step();
    let at=(floor(v.pos.xy)+.5)*step;
    return bloom_gather_source(at,step);
}
// The same of the picture before this one, `image`, moved to where things are now, with the
// particles of this picture over it, unless there are none. Those lie where they are drawn: the
// motion of what is behind them says nothing about them.
fn bloom_over_layer(uv:vec2f,moved:vec2f)->hp3{
    let light=max(source(uv),vec3f(0.));
    let layer=textureSampleLevel(particle_layer,interpolate_color,uv+moved,0.);
    return hp3(min(light*layer.w+layer.rgb,vec3f(1024.)));
}
@fragment fn bloom_before(v:Quad)->@location(0) vec4f{
    let step=bloom_step();
    let here=(floor(v.pos.xy)+.5)*step+f.lens.yz*vec2f(.5,-.5);
    let texel=clamp(vec2i(here*f.screen.xy),vec2i(0),vec2i(f.screen.xy)-1);
    let at=here-textureLoad(vectors,texel,0).xy-f.aux.zw*vec2f(.5,-.5);
    if textureDimensions(particle_layer).x==1u{
        return bloom_gather_source(at,step);
    }
    let moved=here-at;
    let hs=step*.5;
    let q0=bloom_over_layer(at-hs,moved)+bloom_over_layer(at+vec2f(hs.x,-hs.y),moved)+bloom_over_layer(at+vec2f(-hs.x,hs.y),moved)+bloom_over_layer(at+hs,moved);
    let c0=bloom_over_layer(at-step,moved);
    let c1=bloom_over_layer(at+vec2f(0.,-step.y),moved);
    let c2=bloom_over_layer(at+vec2f(step.x,-step.y),moved);
    let c3=bloom_over_layer(at+vec2f(-step.x,0.),moved);
    let c4=bloom_over_layer(at,moved);
    let c5=bloom_over_layer(at+vec2f(step.x,0.),moved);
    let c6=bloom_over_layer(at+vec2f(-step.x,step.y),moved);
    let c7=bloom_over_layer(at+vec2f(0.,step.y),moved);
    let c8=bloom_over_layer(at+step,moved);
    return bloom_combine(q0,c0+c1+c3+c4,c1+c2+c4+c5,c3+c4+c6+c7,c4+c5+c7+c8);
}
// A texel of the level that is an eighth as large as the picture, blurred: 0.5*tap +
// 0.5*tent of a level that is a quarter as large. That one is never made. Each of its
// texels is the mean of four in `bloom`, and so is a tap between four texels here.
@fragment fn bloom_eighth(v:Quad)->@location(0) vec4f{
    let px=1./vec2f(textureDimensions(bloom));
    var sum=hp3(0.);
    for(var y=-3;y<=3;y+=2){
        for(var x=-3;x<=3;x+=2){
            let weight=select(hp(.03125),hp(.15625),abs(x)==1&&abs(y)==1);
            sum+=weight*hp3(textureSampleLevel(bloom,interpolate_color,v.uv+vec2f(f32(x),f32(y))*px,0.).rgb);
        }
    }
    return vec4f(vec3f(sum),1.);
}
// The levels that are a sixteenth and a thirty-second as large lie side by side in one
// image. Each texel is the mean of two by two of the level above, so both can be made
// from the eighth at once: a tap between four texels of that is their mean.
fn bloom_sizes(eighth:vec2u)->array<vec2u,2>{
    let a=(eighth+1u)/2u;
    return array(a,(a+1u)/2u);
}
@fragment fn bloom_small(v:Quad)->@location(0) vec4f{
    let above=textureDimensions(bloom);
    let sizes=bloom_sizes(above);
    var at=vec2u(v.pos.xy);
    let last=at.x>=sizes[0].x;
    if last{at.x-=sizes[0].x;}
    if any(at>=select(sizes[0],sizes[1],last)){return vec4f(0.);}
    let px=1./vec2f(above);
    // Beyond an odd edge the last texel stands twice.
    let most=vec2f(above)-.5;
    var sum=vec3f(0.);
    if !last{sum=textureSampleLevel(bloom,interpolate_color,min(vec2f(at)*2.+1.,most)*px,0.).rgb;}
    else{for(var i=0u;i<4u;i++){
        sum+=.25*textureSampleLevel(bloom,interpolate_color,min(vec2f(at)*4.+vec2f(1.)+2.*vec2f(vec2u(i&1u,i>>1u)),most)*px,0.).rgb;
    }}
    return vec4f(sum,1.);
}
fn bloom_tent(level:texture_2d<f32>,uv:vec2f,at:vec2u,size:vec2u)->vec3f{
    let whole=1./vec2f(textureDimensions(level));
    var sum=vec3f(0.);
    for(var i=0u;i<4u;i++){
        let by=select(vec2f(-.65),vec2f(.65),vec2<bool>((i&1u)!=0u,(i&2u)!=0u));
        // Stay within the level, as at the border of an image.
        let texel=clamp(uv*vec2f(size)+by,vec2f(.5),vec2f(size)-.5);
        sum+=textureSampleLevel(level,interpolate_color,(vec2f(at)+texel)*whole,0.).rgb;
    }
    return sum*.25;
}
// All but the largest level at a quarter of the size of the picture. `present` takes
// the mean of this and the largest, so the five weigh [0.5, 0.25, 0.125, 0.0625, 0.0625].
@fragment fn bloom_join(v:Quad)->@location(0) vec4f{
    let eighth=textureDimensions(bloom_in_a);
    let sizes=bloom_sizes(eighth);
    // The second level is a tap between four texels of the largest.
    var sum=.5*textureSampleLevel(bloom,interpolate_color,(floor(v.pos.xy)*2.+1.)/vec2f(textureDimensions(bloom)),0.).rgb;
    sum+=.25*bloom_tent(bloom_in_a,v.uv,vec2u(0u),eighth);
    sum+=.125*bloom_tent(bloom_in_b,v.uv,vec2u(0u),sizes[0]);
    sum+=.125*bloom_tent(bloom_in_b,v.uv,vec2u(sizes[0].x,0u),sizes[1]);
    return vec4f(sum,1.);
}
// Academy ACES 2.0 Output Transform (Hellwig 2022 JMh perceptual CAM + Michaelis-Menten
// tonescale + hue-preserving chroma compression + constant-hue Rec.709 gamut projection).
// Column-major Rec.709 -> D65-adapted CAT16 LMS and its exact inverse.
const ACES2_RGB_TO_LMS=mat3x3f(
    vec3f(0.3103371, 0.1512899, 0.0257851),
    vec3f(0.6174493, 0.7647279, 0.1362905),
    vec3f(0.0722136, 0.0839823, 0.8379245),
);
const ACES2_LMS_TO_RGB=mat3x3f(
    vec3f( 5.3137690,-1.0520842, 0.0076059),
    vec3f(-4.2853236, 2.1798976,-0.2226954),
    vec3f(-0.0284454,-0.1278134, 1.2150895),
);
// Hellwig 2022 achromatic A and opponent chroma (a, b) transforms (column-major).
const ACES2_LMS_TO_AAB=mat3x3f(
    vec3f(0.6557377, 1.0000000, 0.1111111),
    vec3f(0.3278689,-1.0909091, 0.1111111),
    vec3f(0.0163934, 0.0909091,-0.2222222),
);
const ACES2_AAB_TO_LMS=mat3x3f(
    vec3f(1.0000000, 1.0000000, 1.0000000),
    vec3f(0.3214540,-0.6350677,-0.1568068),
    vec3f(0.2052744,-0.1860299,-4.4903778),
);
const ACES2_K_CAM:f32=6.472;
fn aces2_cam_fwd1(x:f32)->f32{
    let p=pow(max(x,0.),.42);
    return (1.+ACES2_K_CAM)*p/(ACES2_K_CAM+p);
}
fn aces2_cam_fwd3(x:vec3f)->vec3f{
    let p=pow(max(x,vec3f(0.)),vec3f(.42));
    return (1.+ACES2_K_CAM)*p/(vec3f(ACES2_K_CAM)+p);
}
fn aces2_cam_inv1(y:f32)->f32{
    let yc=clamp(y,0.,(1.+ACES2_K_CAM)*.9999);
    let p=ACES2_K_CAM*yc/max((1.+ACES2_K_CAM)-yc,1e-5);
    return pow(p,1./.42);
}
fn aces2_cam_inv3(y:vec3f)->vec3f{
    let yc=clamp(y,vec3f(0.),vec3f((1.+ACES2_K_CAM)*.9999));
    let p=ACES2_K_CAM*yc/max(vec3f(1.+ACES2_K_CAM)-yc,vec3f(1e-5));
    return pow(p,vec3f(1./.42));
}
// ACES 2.0 Michaelis-Menten + toe tone scale (g=1.15, t1=0.04, mid-gray 0.18 -> 0.18).
fn aces2_tonescale(y_in:f32,peak:f32)->f32{
    let y=max(y_in,0.);
    let t1=.04;
    let m2=.5*(peak+sqrt(peak*(peak+4.*t1)));
    let s2=.18*(pow(m2/.213646,1./1.15)-1.);
    let r=m2*pow(y/max(y+s2,1e-6),1.15);
    return (r*r)/(r+t1);
}
fn aces2_tonemap(rgb:vec3f,peak:f32)->vec3f{
    let c=max(rgb,vec3f(0.));
    let lms_a=aces2_cam_fwd3(ACES2_RGB_TO_LMS*c);
    let aab=ACES2_LMS_TO_AAB*lms_a;
    if aab.x<=1e-6{return vec3f(0.);}
    let y_scene=aces2_cam_inv1(aab.x);
    let y_ts=aces2_tonescale(y_scene,peak);
    let a_ts=aces2_cam_fwd1(y_ts);
    // Hue-preserving chroma compression: scaling (a, b) identically locks perceptual hue h.
    let j_ratio=a_ts/max(aab.x,1e-6);
    let m_chroma=length(aab.yz);
    let hi_t=sat(y_ts/max(peak,1e-4));
    let hi_desat=1.-.85*pow(hi_t,2.4);
    let m_comp=1./(1.+.12*m_chroma*(1.+2.*hi_t));
    let ab_scale=j_ratio*hi_desat*m_comp;
    let lms_a_out=ACES2_AAB_TO_LMS*vec3f(a_ts,aab.y*ab_scale,aab.z*ab_scale);
    let out_raw=ACES2_LMS_TO_RGB*aces2_cam_inv3(max(lms_a_out,vec3f(0.)));
    // Too strong for the display: toward neutral (y_ts) until no channel is below zero.
    let mn=min(out_raw.r,min(out_raw.g,out_raw.b));
    var t_scale=1.;
    if mn<0.&&y_ts>0.{t_scale=y_ts/max(y_ts-mn,1e-6);}
    let fit=max(vec3f(y_ts)+(out_raw-vec3f(y_ts))*t_scale,vec3f(0.));
    let mx=max(fit.r,max(fit.g,fit.b));
    if mx<=peak{return fit;}
    // Too bright for the display: the strongest channel stays full and the others catch up with
    // it, the stronger ones first. So fire runs through orange and yellow to white, and not
    // through pink. `room` is 1 where the colour just fits and 0 where only white is left.
    let room=clamp((peak-y_ts)/max(mx-y_ts,1e-6),1e-5,1.);
    let missing=max(vec3f(1.)-fit/mx,vec3f(0.));
    return peak*(vec3f(1.)-pow(missing,vec3f(pow(room,-.6))));
}
// Troy Sobotka / Blender 4.0 AgX tone mapper (column-major inset & outset matrices +
// 6th-order polynomial contrast sigmoid + optional Punchy ASC-CDL look).
const AGX_INSET=mat3x3f(
    vec3f(0.84247906,0.04232824,0.04237565),
    vec3f(0.07843360,0.87846864,0.07843360),
    vec3f(0.07922375,0.07916613,0.87914297),
);
const AGX_OUTSET=mat3x3f(
    vec3f( 1.19687901,-0.05289685,-0.05297164),
    vec3f(-0.09802088, 1.15190313,-0.09804345),
    vec3f(-0.09902974,-0.09896118, 1.15107367),
);
fn agx_contrast(x:vec3f)->vec3f{
    let x2=x*x;
    let x4=x2*x2;
    return 15.5*x4*x2-40.14*x4*x+31.96*x4-6.868*x2*x+.4298*x2+.1191*x-.00232;
}
fn agx_tonemap(rgb:vec3f,punchy:bool)->vec3f{
    var v=AGX_INSET*max(rgb,vec3f(0.));
    v=clamp((log2(max(v,vec3f(1e-10)))+12.47393)*(1./16.5),vec3f(0.),vec3f(1.));
    v=sat3(agx_contrast(v));
    if punchy{
        v=pow(v,vec3f(1.35));
        let l=luma(v);
        v=max(vec3f(0.),vec3f(l)+1.4*(v-vec3f(l)));
    }
    v=sat3(AGX_OUTSET*v);
    // Linearize back from AgX ~2.2 display encoding before engine sRGB OETF / grading.
    return pow(v,vec3f(2.2));
}
// Optional physical lens optics & 3D LUT blend packed into `f.air_reach.z` with
// IEEE-754 finite-normal tag bit `0x20000000u` (strictly 0.0 when disabled).
// Returns (chromatic_aberration, lens_distortion_k1, bloom_streak, lut_strength).
fn lens_optics()->vec4f{
    let bits=bitcast<u32>(f.air_reach.z);
    if (bits&0x20000000u)==0u{return vec4f(0.);}
    let ca=f32(bits&127u)*(.04/127.);
    let dist_q=(bits>>7u)&255u;
    let k1=select(0.,(f32(dist_q)-128.)*(.40/127.),dist_q!=0u);
    let streak=f32((bits>>15u)&127u)*(1./127.);
    let lut_w=f32((bits>>22u)&127u)*(1./127.);
    return vec4f(ca,k1,streak,lut_w);
}
// Brown-Conrady radial barrel (k1 < 0) / pincushion (k1 > 0) lens distortion.
// Normalized by max(aspect, 1) so circles stay circular and mapping stays strictly
// monotonic (zero fold-over) at every aspect ratio from 1:1 through 32:9 ultrawide.
fn lens_distort_uv(uv:vec2f,k1:f32)->vec2f{
    let aspect=f.screen.z/max(f.screen.w,1.);
    let d=uv-vec2f(.5);
    let da=d*vec2f(min(1.,aspect),min(1.,1./max(aspect,1e-4)));
    let r2=dot(da,da);
    let scale=1.+k1*r2+(.25*k1*k1)*r2*r2;
    return vec2f(.5)+d*scale;
}
// Radial lateral chromatic aberration (longer wavelengths refract less than blue).
fn sample_chromatic_hdr(uv:vec2f,ca:f32)->vec3f{
    let px=.5/max(f.screen.zw,vec2f(1.));
    let d=uv-vec2f(.5);
    let shift=d*(ca*(.35+1.3*dot(d,d)));
    let uv_r=clamp(uv+shift,px,vec2f(1.)-px);
    let uv_b=clamp(uv-shift,px,vec2f(1.)-px);
    let r=textureSampleLevel(image,interpolate_color,uv_r,0.).r;
    let g=textureSampleLevel(image,interpolate_color,uv,0.).g;
    let b=textureSampleLevel(image,interpolate_color,uv_b,0.).b;
    return vec3f(r,g,b);
}
// Exact 6-simplex tetrahedral interpolation on a 32^3 (or N^3) 3D color grading LUT.
fn sample_lut_3d_tetrahedral(rgb:vec3f)->vec3f{
    let dims=vec3i(textureDimensions(color_lut,0));
    let max_i=dims-vec3i(1);
    let scaled=sat3(rgb)*vec3f(max_i);
    let base=vec3i(floor(scaled));
    let frac=scaled-vec3f(base);
    let c000=textureLoad(color_lut,clamp(base,vec3i(0),max_i),0).rgb;
    let c111=textureLoad(color_lut,clamp(base+vec3i(1,1,1),vec3i(0),max_i),0).rgb;
    var o1:vec3i;var o2:vec3i;
    var w0:f32;var w1:f32;var w2:f32;var w3:f32;
    if frac.r>=frac.g{
        if frac.g>=frac.b{
            o1=vec3i(1,0,0);o2=vec3i(1,1,0);
            w0=1.-frac.r;w1=frac.r-frac.g;w2=frac.g-frac.b;w3=frac.b;
        }else if frac.r>=frac.b{
            o1=vec3i(1,0,0);o2=vec3i(1,0,1);
            w0=1.-frac.r;w1=frac.r-frac.b;w2=frac.b-frac.g;w3=frac.g;
        }else{
            o1=vec3i(0,0,1);o2=vec3i(1,0,1);
            w0=1.-frac.b;w1=frac.b-frac.r;w2=frac.r-frac.g;w3=frac.g;
        }
    }else{
        if frac.b>=frac.g{
            o1=vec3i(0,0,1);o2=vec3i(0,1,1);
            w0=1.-frac.b;w1=frac.b-frac.g;w2=frac.g-frac.r;w3=frac.r;
        }else if frac.b>=frac.r{
            o1=vec3i(0,1,0);o2=vec3i(0,1,1);
            w0=1.-frac.g;w1=frac.g-frac.b;w2=frac.b-frac.r;w3=frac.r;
        }else{
            o1=vec3i(0,1,0);o2=vec3i(1,1,0);
            w0=1.-frac.g;w1=frac.g-frac.r;w2=frac.r-frac.b;w3=frac.b;
        }
    }
    let c1=textureLoad(color_lut,clamp(base+o1,vec3i(0),max_i),0).rgb;
    let c2=textureLoad(color_lut,clamp(base+o2,vec3i(0),max_i),0).rgb;
    return c000*w0+c1*w1+c2*w2+c111*w3;
}
// Contrast round mid grey. Shadows are counted in stops from there, and highlights the same way from white downward,
// so neither end is cut off. In plain light it takes the same amount away from every shadow: a contrast of 1.06 then
// turns all that is darker than 26 of 255 into black, and one of 1.25 all above 235 into white. `white` is the brightest the
// display goes.
fn even_contrast(c:vec3f,contrast:f32,white:f32)->vec3f{
    let dark=.18*pow(max(c,vec3f(1e-7))*(1./.18),vec3f(contrast));
    let room=white-.18;
    let light=white-room*pow(max(vec3f(white)-c,vec3f(1e-7))*(1./room),vec3f(contrast));
    return select(select(light,c,c>=vec3f(white)),dark,c<=vec3f(.18));
}
// Film has a layer for each colour. One that has all the light it can take passes the rest on to
// the others, so that a bright pure colour becomes white too. `white` is the brightest the display goes.
fn film_spill(v:vec3f,white:f32)->vec3f{
    let over=.02*max(v-vec3f(2.*white),vec3f(0.));
    return v+vec3f(.5*over.g+.3*over.b,over.r+over.b,.6*over.r+.5*over.g);
}
fn display_rgb(input_rgb:vec3f,r2:f32)->vec3f{
    let balance=f.display[0];
    let gain=f.display[1];
    let lift=f.display[2];
    let vignette=1.-f.display[3].x*(.654*r2*r2+.11*r2);
    let v=max(vec3f(0.),input_rgb*(f.grade.y*vignette)*balance.rgb);
    // Zero for SDR, else the multiple of SDR white an HDR surface reaches.
    // world::grading::Transform::apply is the reference for both.
    let headroom=f.display[4].w;
    if headroom>1.{return hdr_display_rgb(v,headroom);}
    var mapped=v;
    if balance.w==0.{
        let w=film_spill(v,1.);
        mapped=sat3((w*(2.51*w+.03))/(w*(2.43*w+.59)+.14));
    }else if balance.w==1.{
        let peak=max(v.r,max(v.g,v.b));
        if peak>.72{
            let cap=1.-.0784/(peak-.44);
            let over=peak-cap;
            mapped=mix(v*(cap/peak),vec3f(cap),over/(over+3.));
        }
    }else if balance.w==3.{
        mapped=aces2_tonemap(v,1.);
    }else if balance.w==4.{
        mapped=agx_tonemap(v,false);
    }else if balance.w==5.{
        mapped=agx_tonemap(v,true);
    }
    let contrast=f.display[4].y;
    if contrast!=1.{mapped=even_contrast(mapped,contrast,1.);}
    let tinted=max(vec3f(0.),mix(vec3f(luma(mapped)),mapped,gain.w)*gain.rgb+lift.rgb);
    if lift.w==1.{return sat3(tinted);}
    return pow(sat3(tinted),vec3f(lift.w));
}
fn hdr_display_rgb(v:vec3f,headroom:f32)->vec3f{
    let gain=f.display[1];
    let lift=f.display[2];
    var mapped=v;
    if f.display[0].w==0.{
        // Film below 0.48 as in SDR, then a highlight share toward the peak.
        let w=film_spill(v,headroom);
        let e=max(w-vec3f(.48),vec3f(0.));
        let t=e/(e+.5*headroom);
        mapped=min((w*(2.51*w+.03))/(w*(2.43*w+.59)+.14),vec3f(1.))+(headroom-1.)*t*t;
    }else if f.display[0].w==1.{
        let peak=max(v.r,max(v.g,v.b));
        if peak>.72{
            let room=headroom-.72;
            let cap=headroom-room*room/(peak-(1.44-headroom));
            let over=peak-cap;
            mapped=mix(v*(cap/peak),vec3f(cap),over/(over+3.));
        }
    }else if f.display[0].w==3.{
        mapped=aces2_tonemap(v,headroom);
    }else if f.display[0].w==4.||f.display[0].w==5.{
        let sdr=agx_tonemap(v,f.display[0].w==5.);
        let e=max(v-vec3f(.48),vec3f(0.));
        let t=e/(e+.5*headroom);
        mapped=sdr+(headroom-1.)*t*t;
    }
    let contrast=f.display[4].y;
    if contrast!=1.{mapped=even_contrast(mapped,contrast,headroom);}
    let tinted=clamp(mix(vec3f(luma(mapped)),mapped,gain.w)*gain.rgb+lift.rgb,vec3f(0.),vec3f(headroom));
    if lift.w==1.{return tinted;}
    return select(pow(tinted,vec3f(lift.w)),tinted,tinted>vec3f(1.));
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
    if (za<0.)!=(zb<0.){return select(0.,1.,za<0.);}
    let a=abs(za);let b=abs(zb);
    let ext=max(.08,.04*min(a,b));
    return sat(1.-(a-b)/ext);
}
fn mb_cone(dist:f32,speed:f32)->f32{
    return sat(1.-dist/max(.5,speed));
}
fn mb_cyl(dist:f32,speed:f32)->f32{
    return 1.-smoothstep(.95*speed,1.05*speed+.001,dist);
}
// Stage 3: depth-aware per-object + camera reconstruction motion blur.
struct Overlaid{@location(0) color:vec4f,@location(1) open:vec4f}
// What of the airborne particles lies over a pixel, like `particle_layer`, and how open
// the view of them is, for the next frame. Theirs is `history`.
struct Aloft{layer:vec4f,open:f32}
const NOTHING_ALOFT=Aloft(vec4f(0.,0.,0.,1.),0.);
fn aloft(uv:vec2f)->Aloft{
    // What hides the particles moved with the jitter; the particles did not.
    let at=uv+f.lens.yz*vec2f(.5,-.5);
    let last=vec2i(f.screen.xy)-1;
    let spot=at*f.screen.xy;
    let here=clamp(vec2i(spot),vec2i(0),last);
    // Most places have nothing in front of their particles, and there nothing needs a mean.
    let size=f.screen.xy;
    var covered=0.;var clear=1.;
    for(var k=0;k<4;k++){
        let corner=(vec2f(here)+vec2f(f32(k&1),f32(k>>1)))/size;
        let hidden=textureGather(0,particle_hidden,interpolate_color,corner);
        let through=textureGather(3,particle_layer,interpolate_color,corner);
        covered=max(covered,max(max(hidden.x,hidden.y),max(hidden.z,hidden.w)));
        clear=min(clear,min(min(through.x,through.y),min(through.z,through.w)));
    }
    var layer=textureSampleLevel(particle_layer,interpolate_color,uv,0.);
    // A flame can emit light without carrying soot. No opacity to divide by.
    if 1.-layer.a<.004&&any(layer.rgb>vec3f(.004)){return Aloft(layer,1.);}
    if covered==0.&&1.-clear<.004{return NOTHING_ALOFT;}
    if covered==0.{return Aloft(layer,1.);}
    // Means over three by three texels, whose weights reach zero where those change.
    // The one most open texel instead showed as squares when upscaled.
    var weight=0.;var mean=0.;var square=0.;
    var bare=vec4f(0.);var share=0.;var motion=vec3f(0.);
    for(var y=-1;y<=1;y++){
        for(var x=-1;x<=1;x++){
            let p=clamp(here+vec2i(x,y),vec2i(0),last);
            let hidden=textureLoad(particle_hidden,p,0).r;
            let near=textureLoad(particle_layer,p,0);
            let shown=1.-near.w;
            let sum=shown+hidden;
            if sum<.004{continue;}
            let open=shown/sum;
            let off=vec2f(here+vec2i(x,y))+.5-spot;
            let wide=max((1.-off.x*off.x/2.25)*(1.-off.y*off.y/2.25),1e-4);
            weight+=wide;mean+=wide*open;square+=wide*open*open;
            // The colour comes from the nearest four, and from the rest where those are hidden.
            let close=max(vec2f(0.),1.-abs(off));
            // A trace of opacity is stored too coarsely to divide by.
            let w=(close.x*close.y+.05*wide)*min(shown*50.,1.);
            bare+=w*vec4f(near.rgb,shown);share+=w*open;
            if open<.99{
                let covers=(1.-open)*(1.-open);
                motion+=wide*covers*covers*vec3f(textureLoad(vectors,p,0).xy,1.);
            }
        }
    }
    // Zero marks a place with no particles, so that an outline starts afresh there.
    if weight<=0.{return NOTHING_ALOFT;}
    mean/=weight;
    let spread=sqrt(max(0.,square/weight-mean*mean));
    let outline=smoothstep(.05,.25,2.*spread)*smoothstep(0.,.01,share);
    var open=mean;
    if outline>0.{
        // An outline in front of particles shifts with the jitter. Hold how open it
        // is, never its colour. What is held stays close to what surrounds it now, or
        // it would trail behind something that moves.
        let hidden=textureSampleLevel(particle_hidden,interpolate_color,at,0.).r;
        let shown=1.-textureSampleLevel(particle_layer,interpolate_color,at,0.).w;
        open=sat(shown/max(.004,shown+hidden));
        // Follow what hides them, or its old outline stays on the ground it leaves.
        // Motion runs from this frame's jittered position to the last one's.
        let was=at-motion.xy/max(motion.z,1e-9)-f.aux.zw*vec2f(.5,-.5);
        if f.settings.y==0u&&all(was>=vec2f(0.))&&all(was<=vec2f(1.)){
            let held=textureSampleLevel(history,interpolate_color,was,0.).r;
            let kept=clamp(held,mean-.6*spread,mean+.6*spread);
            if held>0.{open=mix(open,kept,.92);}
        }
        // The particles as they would be with nothing in front, then as open as here.
        let whole=bare*(open/max(share,1e-4));
        layer=mix(layer,vec4f(min(whole.rgb,vec3f(65000.)),1.-sat(whole.a)),outline);
    }
    return Aloft(layer,max(open,.004));
}
// Lays the airborne particles over the resolved image, which itself stays free of
// them so the next frame cannot repeat them. `present_aloft` does it on the display.
@fragment fn particle_overlay(v:Quad)->Overlaid{
    let scene=textureLoad(image,vec2i(v.pos.xy),0);
    let on=aloft(v.uv);
    return Overlaid(vec4f(scene.rgb*on.layer.w+on.layer.rgb,scene.w),vec4f(on.open));
}
@fragment fn motion_blur(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    let img_max=vec2i(textureDimensions(image))-vec2i(1);
    let center=textureLoad(image,clamp(vec2i(v.pos.xy),vec2i(0),img_max),0);
    let center_w=center.w;
    let shutter=f.motion_ctrl.x;
    let max_r=f.motion_ctrl.y;
    if shutter<=.001||max_r<.5{return vec4f(center.rgb,center_w);}
    let td=vec2i(textureDimensions(vel_tiles));
    let tile_xy=clamp(vec2i(v.pos.xy)/16,vec2i(0),td-1);
    let tile_v=textureLoad(vel_tiles,tile_xy,0).xy;
    let tile_len=length(tile_v);
    let vel_scale=(.5*shutter)*f.screen.zw;
    let center_v=clamp_vel_px(textureSampleLevel(vectors,interpolate_color,uv,0.).xy*vel_scale,max_r);
    let center_len=length(center_v);
    if tile_len<.5&&center_len<.5{return vec4f(center.rgb,center_w);}
    let inv_res=1./f.screen.zw;
    let samples=select(15,9,f.settings.x!=0u);
    let inv_samples=1./f32(samples);
    let jitter_seed=select(v.pos.xy,v.pos.xy+vec2f(f32(f.counts.w&31u)*13.7,f32(f.counts.w&15u)*7.3),any(f.lens.yz!=vec2f(0.)));
    let jitter=fract(52.9829189*fract(dot(jitter_seed,vec2f(.06711056,.00583715))))-.5;
    var fg_sum=vec3f(0.);
    var fg_cov=0.;
    var bg_sum=vec3f(0.);
    var bg_w=0.;
    for(var i=0;i<samples;i++){
        let t=((f32(i)+.5+jitter*.65)*inv_samples)*2.-1.;
        let use_center=(i&1)==1&&center_len>.5;
        let dir_v=select(tile_v,center_v,use_center);
        let off_px=dir_v*t;
        let dist_px=length(off_px);
        if dist_px<.15{continue;}
        let tc=clamp(uv+off_px*inv_res,inv_res*.5,vec2f(1.)-inv_res*.5);
        let sy=textureSampleLevel(image,interpolate_color,tc,0.);
        let sy_w=textureLoad(image,clamp(vec2i(tc*f.screen.zw),vec2i(0),img_max),0).w;
        let vy=clamp_vel_px(textureSampleLevel(vectors,interpolate_color,tc,0.).xy*vel_scale,max_r);
        let speed_y=length(vy);
        let fg=mb_soft_depth(sy_w,center_w);
        let bg=mb_soft_depth(center_w,sy_w);
        let a=fg*mb_cone(dist_px,speed_y);
        let b=bg*mb_cone(dist_px,center_len);
        let c_w=mb_cyl(dist_px,speed_y)*mb_cyl(dist_px,center_len);
        if center_len<.5{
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
        return vec4f(max(vec3f(0.),mix(center.rgb,fg_rgb,cov)),center_w);
    }
    let w_center=1./max(.5,center_len);
    let total=bg_sum+center.rgb*w_center;
    let norm=bg_w+w_center;
    return vec4f(max(vec3f(0.),total/max(1e-5,norm)),center_w);
}
// Half-resolution DoF prefilter: Karis-weighted HDR color + signed CoC (neg=near, pos=far).
// Uses 4 direct texel loads (half the bandwidth of 4 bilinear + 4 point loads) while keeping
// exact signed viewmodel separation.
@fragment fn dof_prefilter(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    let px=.5/f.screen.zw;
    let dim=vec2i(textureDimensions(image))-vec2i(1);
    let b=vec2i(v.pos.xy)*2;
    let s0=textureLoad(image,clamp(b,vec2i(0),dim),0);
    let s1=textureLoad(image,clamp(b+vec2i(1,0),vec2i(0),dim),0);
    let s2=textureLoad(image,clamp(b+vec2i(0,1),vec2i(0),dim),0);
    let s3=textureLoad(image,clamp(b+vec2i(1,1),vec2i(0),dim),0);
    let c0=select(signed_confusion(axial_depth(uv+vec2f(-px.x,-px.y),s0.w)),0.,s0.w<0.);
    let c1=select(signed_confusion(axial_depth(uv+vec2f(px.x,-px.y),s1.w)),0.,s1.w<0.);
    let c2=select(signed_confusion(axial_depth(uv+vec2f(-px.x,px.y),s2.w)),0.,s2.w<0.);
    let c3=select(signed_confusion(axial_depth(uv+vec2f(px.x,px.y),s3.w)),0.,s3.w<0.);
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
    let inv_n=1./f32(n);
    let half_inv=inv*.5;
    let uv_hi=vec2f(1.)-half_inv;
    var far_sum=select(vec3f(0.),c0.rgb,far_r>=.35);
    var far_w=select(0.,1.,far_r>=.35);
    var near_sum=vec3f(0.);
    var near_w=0.;
    var near_hits=0.;
    var dir=vec2f(1.,0.);
    for(var i=0u;i<n;i++){
        let ang=f32(i)*2.3999632;
        let radial=sqrt((f32(i)+.5)*inv_n)*aperture_scale(ang,blades);
        if far_r>=.35{
            let d_out=far_r*radial;
            let tc=clamp(uv+dir*(d_out*half_inv),half_inv,uv_hi);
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
            let tc=clamp(uv+dir*(d_out*half_inv),half_inv,uv_hi);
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
        dir=golden_turn(dir);
    }
    let far_rgb=select(c0.rgb,far_sum/max(1e-5,far_w),far_w>1e-4);
    let far_alpha=smoothstep(.35,1.8,far_r);
    let near_rgb=select(vec3f(0.),near_sum/max(1e-5,near_w),near_w>1e-4);
    let near_alpha=sat((near_hits/f32(n))*1.65)*smoothstep(.35,1.8,near_r);
    return DofOut(vec4f(max(vec3f(0.),near_rgb),near_alpha),vec4f(max(vec3f(0.),far_rgb),far_alpha));
}
// grid_params.w: 0 encodes for the surface, otherwise it takes linear
// values and this is SDR white on it (output::shader_white).
fn transfer(c:vec3f)->vec3f{
    if f.grid_params.w>0.{return c*f.grid_params.w;}
    return select(12.92*c,1.055*pow(c,vec3f(1./2.4))-.055,c>vec3f(.0031308));
}
// Grain is a share of an encoded step: a linear surface takes it through
// the encoding and back, so it is as fine in the shadows as on any other.
fn grained(c:vec3f,grain:f32)->vec3f{
    if f.grid_params.w<=0.{return transfer(c)+grain;}
    let e=max(select(12.92*c,1.055*pow(c,vec3f(1./2.4))-.055,c>vec3f(.0031308))+grain,vec3f(0.));
    return select(e/12.92,pow((e+.055)/1.055,vec3f(2.4)),e>vec3f(.04045))*f.grid_params.w;
}
fn soft_bloom(uv:vec2f)->vec3f{
    // The largest level and the others together: see `bloom_join`.
    let m0=hp3(min(max(textureSampleLevel(bloom,interpolate_color,uv,0.).rgb,vec3f(0.)),vec3f(64.)));
    let up1=hp3(min(max(textureSampleLevel(bloom_in_a,interpolate_color,uv,0.).rgb,vec3f(0.)),vec3f(64.)));
    var out=vec3f(m0*hp(.5)+up1*hp(.5));
    let streak_w=lens_optics().z;
    if streak_w>0.{
        let bx=1./max(f32(textureDimensions(bloom).x),1.);
        let s1=min(max(textureSampleLevel(bloom,interpolate_color,vec2f(sat(uv.x-2.*bx),uv.y),0.).rgb,vec3f(0.)),vec3f(64.))
              +min(max(textureSampleLevel(bloom,interpolate_color,vec2f(sat(uv.x+2.*bx),uv.y),0.).rgb,vec3f(0.)),vec3f(64.));
        let s2=min(max(textureSampleLevel(bloom_in_a,interpolate_color,vec2f(sat(uv.x-5.*bx),uv.y),0.).rgb,vec3f(0.)),vec3f(64.))
              +min(max(textureSampleLevel(bloom_in_a,interpolate_color,vec2f(sat(uv.x+5.*bx),uv.y),0.).rgb,vec3f(0.)),vec3f(64.));
        let anamorphic=(s1*.30+s2*.20)*vec3f(.88,.96,1.12);
        out=mix(out,out*.65+anamorphic,streak_w);
    }
    return out;
}
fn sharpened(uv:vec2f,c:vec3f)->vec3f{
    let px=1./f.screen.zw;
    let rcas_gain=tsr_rcas_gain();
    var sharp=c;
    if f.display[3].y>1e-4||rcas_gain>1e-4{
        let a=source(uv+vec2f(px.x,0.));let b=source(uv-vec2f(px.x,0.));
        let h=source(uv+vec2f(0.,px.y));let e=source(uv-vec2f(0.,px.y));
        if f.display[3].y>1e-4{
            let avg=(a+b+h+e)*.25;
            let limit=max(vec3f(.014),c*.16);
            let grade_w=f.display[3].y*(1.-rcas_gain*.5);
            sharp=c+clamp((c-avg)*grade_w,-limit,limit);
        }
        if rcas_gain>1e-4{
            // Bounded AMD-style RCAS in Karis tone-mapped space (active only during
            // TSR upscaling with Film output; strictly zero at scale >= 0.99 or bypass).
            let mc=taa_tonemap(sharp);
            let ma=taa_tonemap(a);let mb=taa_tonemap(b);
            let mh=taa_tonemap(h);let me=taa_tonemap(e);
            let lc=luma(mc);let la=luma(ma);let lb=luma(mb);let lh=luma(mh);let le=luma(me);
            let mn4=min(min(la,lb),min(lh,le));
            let mx4=max(max(la,lb),max(lh,le));
            let mn=min(mn4,lc);
            let mx=max(mx4,lc);
            let cap_lo=mn/max(4.*mx4,1e-4);
            let cap_hi=(1.-mx)/max(4.*(1.-mn4),1e-4);
            let max_lobe=min(.1875,min(cap_lo,cap_hi));
            let w_rcas=-rcas_gain*max_lobe*smoothstep(.002,.015,mx-mn);
            let rcas_tm=(mc+w_rcas*(ma+mb+mh+me))/(1.+4.*w_rcas);
            sharp=clamp(taa_untonemap(clamp(rcas_tm,vec3f(0.),vec3f(.9999))),vec3f(0.),vec3f(65504.));
        }
    }
    return sharp;
}
fn graded(c:vec3f,uv:vec2f,pos:vec2f)->vec4f{
    var hdr=c;
    if f.display[3].z>0.{hdr+=f.display[3].z*soft_bloom(uv);}
    let r=dot(uv-.5,uv-.5);
    let disp=display_rgb(hdr*auto_gain(),r);
    if f.display[4].x<=0.{return vec4f(transfer(disp),1.);}
    let grain=(hash2(pos)-.5)*(f.display[4].x/255.);
    return vec4f(grained(disp,grain),1.);
}
struct PresentSample{hdr:vec3f,uv:vec2f,inside:bool}
fn present_focused_hdr(v:Quad)->PresentSample{
    let opt=lens_optics();
    var uv=v.uv;
    if opt.y!=0.{
        uv=lens_distort_uv(uv,opt.y);
        if any(uv<vec2f(0.))||any(uv>vec2f(1.)){
            return PresentSample(vec3f(0.),clamp(uv,vec2f(0.),vec2f(1.)),false);
        }
    }
    let pixel=textureSampleLevel(image,interpolate_color,uv,0.);
    var c=pixel.rgb;
    if opt.x>0.{c=sample_chromatic_hdr(uv,opt.x);}
    let sharp=sharpened(uv,c);
    var focused=sharp;
    let dof_on=f.optics.x>0.&&f.optics.y>0.&&f.optics.z>=.35;
    if dof_on||f.aux.x>0.{
        let img_dim=textureDimensions(image);
        let raw_w=textureLoad(image,clamp(vec2i(uv*vec2f(img_dim)),vec2i(0),vec2i(img_dim)-vec2i(1)),0).w;
        // Viewmodel pixels carry a negative distance tag and stay sharp even when
        // the world camera focuses far away with shallow depth of field.
        if raw_w>=0.{
            if dof_on{
               let coc=signed_confusion(axial_depth(uv,pixel.w));
               let far_dof=textureSampleLevel(dof_far_tex,interpolate_color,uv,0.);
               let near_dof=textureSampleLevel(dof_near_tex,interpolate_color,uv,0.);
               focused=mix(sharp,far_dof.rgb,smoothstep(.35,1.8,coc)*far_dof.a);
               focused=mix(focused,near_dof.rgb,near_dof.a);
            }else{
               let distance_to_focus=distance(f.eye.xyz,f.view.xyz);
               let blur=f.aux.x*smoothstep(.36,1.82,abs(pixel.w-distance_to_focus)/max(.1,distance_to_focus));
               if blur>.004{
                  let px=1./f.screen.zw;
                  var total=vec3f(0.);
                  var dir=vec2f(1.,0.);
                  for(var i=0;i<10;i++){
                      let d=px*dir*(1.73+f32(i)*.64);
                      total+=source(uv+d*blur);
                      dir=golden_turn(dir);
                  }
                  focused=mix(sharp,total*.1,min(.921,blur));
               }
            }
        }
    }
    return PresentSample(focused,uv,true);
}
@fragment fn present(v:Quad)->@location(0) vec4f{
    let uv0=v.uv;
    if f.settings.z==4u{return vec4f(textureLoad(image,vec2i(uv0*vec2f(textureDimensions(image))),0).rgb,1.);}
    if f.settings.z!=0u{return vec4f(transfer(sat3(source(uv0)*f.grade.y)),1.);}
    let s=present_focused_hdr(v);
    if !s.inside{return vec4f(0.,0.,0.,1.);}
    return graded(s.hdr,s.uv,v.pos.xy);
}
// Display transfer with 32^3 3D Color Grading LUT tetrahedral lookup (`@binding(16)`,
// 6/16 sampled textures, zero impact on `present`/`present_aloft` bind group layouts).
@fragment fn present_lut(v:Quad)->@location(0) vec4f{
    let uv0=v.uv;
    if f.settings.z==4u{return vec4f(textureLoad(image,vec2i(uv0*vec2f(textureDimensions(image))),0).rgb,1.);}
    if f.settings.z!=0u{return vec4f(transfer(sat3(source(uv0)*f.grade.y)),1.);}
    let s=present_focused_hdr(v);
    if !s.inside{return vec4f(0.,0.,0.,1.);}
    var hdr=s.hdr;
    if f.display[3].z>0.{hdr+=f.display[3].z*soft_bloom(s.uv);}
    let r=dot(s.uv-.5,s.uv-.5);
    var disp=display_rgb(hdr*auto_gain(),r);
    let lut_w=lens_optics().w;
    if lut_w>0.{
        let peak=max(disp.r,max(disp.g,disp.b));
        if peak>1.{
            let base01=disp/peak;
            let srgb_in=select(12.92*base01,1.055*pow(base01,vec3f(1./2.4))-.055,base01>vec3f(.0031308));
            let srgb_lut=sample_lut_3d_tetrahedral(srgb_in);
            let lin_lut=select(srgb_lut/12.92,pow((srgb_lut+.055)/1.055,vec3f(2.4)),srgb_lut>vec3f(.04045));
            disp=mix(disp,lin_lut*peak,lut_w);
        }else{
            let c01=sat3(disp);
            let srgb_in=select(12.92*c01,1.055*pow(c01,vec3f(1./2.4))-.055,c01>vec3f(.0031308));
            let srgb_lut=sample_lut_3d_tetrahedral(srgb_in);
            let lin_lut=select(srgb_lut/12.92,pow((srgb_lut+.055)/1.055,vec3f(2.4)),srgb_lut>vec3f(.04045));
            disp=mix(disp,lin_lut,lut_w);
        }
    }
    if f.display[4].x<=0.{return vec4f(transfer(disp),1.);}
    let grain=(hash2(v.pos.xy)-.5)*(f.display[4].x/255.);
    return vec4f(grained(disp,grain),1.);
}
// `present` for a picture without a lens, with the airborne particles on it.
@fragment fn present_aloft(v:Quad)->Overlaid{
    let on=aloft(v.uv);
    let c=sharpened(v.uv,source(v.uv));
    return Overlaid(graded(c*on.layer.w+on.layer.rgb,v.uv,v.pos.xy),vec4f(on.open));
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
    let has_prev=exposure_buf.state.w>.5&&(f.settings.y&1u)==0u;
    let adapted=select(goal,mix(exposure_buf.state.x,goal,rate),has_prev);
    exposure_buf.state=vec4f(adapted,goal,avg_lum,1.);
}
fn sat3(c:vec3f)->vec3f{return clamp(c,vec3f(0.),vec3f(1.));}
