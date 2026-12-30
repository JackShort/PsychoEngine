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
fn ssr_probe_dir(p:SSRProbe,n:vec3f)->vec3f{
    let r0=unpack2x16float(p.sh0.x);let r1=unpack2x16float(p.sh0.y);
    let x0=unpack2x16float(p.sh0.z);let x1=unpack2x16float(p.sh0.w);
    let y0=unpack2x16float(p.sh1.x);let y1=unpack2x16float(p.sh1.y);
    // As in grid_dir (light.wgsl).
    let balance=f32(bitcast<i32>(p.pos.w)>>20u)*(1./2047.);
    return max(vec3f(0.),vec3f(r0,r1.x)*(1.+balance*(1.875*n.y*n.y-.625*dot(n,n)))+n.x*vec3f(x0,x1.x)+n.y*vec3f(y0,y1.x)+n.z*vec3f(r1.y,x1.y,y1.y));
}
// How much a probe counts: see probe_there in light.wgsl.
fn ssr_probe_there(w:u32)->f32{return f32(w&1u)*(1.-f32((w>>1u)&1023u)*(1./1023.));}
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
    var acc=vec4f(0.);
    for(var j=0u;j<4u;j++){
        let k=(vec2u(j)&vec2u(1u,2u))!=vec2u(0u);
        let row=grid_first(level)+dims.x*(select(lo.z,hi.z,k.y)+select(lo.y,hi.y,k.x)*dims.z);
        let t=select(1.-w.yz,w.yz,k);
        let sp=t.x*t.y;
        let pa=gi_probes[row+lo.x];
        let ta=sp*(1.-w.x)*ssr_probe_there(pa.pos.w);
        if ta>0.{acc+=vec4f(ssr_probe_dir(pa,r)*ta,ta);}
        let pb=gi_probes[row+hi.x];
        let tb=sp*w.x*ssr_probe_there(pb.pos.w);
        if tb>0.{acc+=vec4f(ssr_probe_dir(pb,r)*tb,tb);}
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
// Binary-refined screen-space reflection march returning (hitRgb, confidence).
fn reflected_hit(p:vec3f,dir:vec3f,limit:i32,px_pos:vec2f)->vec4f{
   let film=f.aux.x<0.;
   let jitter=select(.5,fract(52.9829189*fract(dot(px_pos,vec2f(.06711056,.00583715)))),any(f.lens.yz!=vec2f(0.)));
   var prev_off=0.;
   var offset=select(.12,.06,film)*(.45+.55*jitter);
   let steps=select(limit,limit*2,film);
   let near_z=camera_near();let far_z=camera_far();
   for(var i=0;i<steps;i++){
       let pos=p+dir*offset;
       let u=f.clip*vec4f(pos,1.);
       let v=uv_for(u);
       if u.w<=max(.12,near_z)||u.w>far_z||any(abs(v-.5)>vec2f(.499)){break;}
       let z=z_at(v);
       if z>0.{
           let gap=u.w-camera_axial(z);
           let thick=.145+offset*.21;
           if gap>=.0&&gap<thick{
              // 4-step binary refinement pins the exact depth crossing without banding.
              var lo=prev_off;var hi=offset;var hit_uv=v;var best_gap=gap;
              for(var b=0;b<4;b++){
                  let mid=.5*(lo+hi);
                  let mu=f.clip*vec4f(p+dir*mid,1.);
                  if mu.w<=max(.12,near_z){lo=mid;continue;}
                  let mv=uv_for(mu);
                  let mz=z_at(mv);
                  let mg=mu.w-camera_axial(mz);
                  if mz>0.&&mg>=.0{hi=mid;hit_uv=mv;best_gap=mg;}else{lo=mid;}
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
// Depth-discontinuity-safe geometric normal from four neighbor taps. Each
// axis keeps the shorter of its two differences, so a silhouette cannot
// tilt the plane of the nearer surface. Zero means no stable plane.
fn depth_normal(uv:vec2f,p:vec3f)->vec3f{
   let px=1./f.screen.xy;
   let z_r=z_at(uv+vec2f(px.x,0.));
   let z_l=z_at(uv-vec2f(px.x,0.));
   let z_u=z_at(uv+vec2f(0.,px.y));
   let z_d=z_at(uv-vec2f(0.,px.y));
   let p_r=point(uv+vec2f(px.x,0.),z_r);
   let p_l=point(uv-vec2f(px.x,0.),z_l);
   let p_u=point(uv+vec2f(0.,px.y),z_u);
   let p_d=point(uv-vec2f(0.,px.y),z_d);
   let left2=dot(p-p_l,p-p_l);let right2=dot(p_r-p,p_r-p);
   let down2=dot(p-p_d,p-p_d);let up2=dot(p_u-p,p_u-p);
   let dx=select(p-p_l,p_r-p,right2<left2);
   let dy=select(p-p_d,p_u-p,up2<down2);
   let raw_n=cross(dy,dx);
   let nn=dot(raw_n,raw_n);
   // Compare sin^2 of the angle between the two steps. An absolute area
   // threshold rejects sound planes at close range and high resolutions.
   if nn<=1e-8*min(left2,right2)*min(down2,up2){return vec3f(0.);}
   return raw_n*inverseSqrt(nn);
}
// Cosine-weighted visibility of the arc between the view vector and one
// horizon at angle h, for a projected normal at angle g in the same slice.
fn occlusion_arc(h:f32,g:f32)->f32{
   return .25*(-cos(2.*h-g)+cos(g)+2.*h*sin(g));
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
   if radius<=0.||d>=f.occlusion_range.y||dot(gn,gn)<.5{return 1.;}
   let view=(f.eye.xyz-p)/d;
   // Footprint of the world radius in internal pixels. A footprint under
   // two pixels has no neighbours to gather.
   let reach=min(radius*f.lens.x/d,f.occlusion_range.z);
   if reach<2.{return 1.;}
   let slices=u32(f.occlusion.z);let steps=u32(f.occlusion.w);
   let px=1./f.screen.xy;
   // Nine pairs of a turn and a stride over 3x3 texels. contact_filter weighs
   // a pattern of that period evenly everywhere. Noise without a period left
   // soft blotches wherever thin layers such as hair lie over one another.
   // Each row and each column holds a turn and a stride of every third (two
   // Latin squares), so a narrow strand sees them all. The pattern stands
   // still: turned from frame to frame, it made whole strands flicker.
   let tile=vec2u(px_pos)%OCCLUSION_TILE;
   let third=vec2u(tile.x+tile.y,tile.x+2u*tile.y)%OCCLUSION_TILE;
   let nine=f32(OCCLUSION_TILE*OCCLUSION_TILE);
   var phase=(f32(OCCLUSION_TILE*third.x+third.y)+.5)/nine;
   var stride=(f32(OCCLUSION_TILE*third.y+third.x)+.5)/nine;
   // Film traces every pixel and has no such filter: interleaved gradient
   // noise, which turns with each sample of a frame.
   if f.aux.x<0.{
      let frame=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
      phase=fract(52.9829189*fract(dot(px_pos,vec2f(.06711056,.00583715)))+frame);
      stride=fract(52.9829189*fract(dot(px_pos+vec2f(47.,17.),vec2f(.00583715,.06711056)))+frame*1.7);
   }
   let stagger=.35+.65*stride;
   let limit=1./(radius*radius);
   var seen=0.;var open=0.;
   for(var i=0u;i<slices;i++){
      let phi=(f32(i)+phase)*PI/f32(slices);
      let dir=vec2f(cos(phi),sin(phi));
      // The screen direction in world space on the receiver's depth plane.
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
      let sg=sin(g);
      var high=vec2f(-sg,sg);
      for(var j=0u;j<steps;j++){
         let s=(f32(j)+stagger)/f32(steps);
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
      seen+=len*(occlusion_arc(h_plus,g)+occlusion_arc(h_minus,g));
      open+=len*(cos(g)+g*sg);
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
   let jitter=fract(52.9829189*fract(dot(px_pos,vec2f(.06711056,.00583715))));
   let bias=clamp(.008+d*.0015,.008,.055);
   let clip_p=f.clip*vec4f(p,1.);
   let clip_dir=f.clip*vec4f(f.sun.xyz,0.);
   let near_z=camera_near();let far_z=camera_far();
   var occ=.0;
   for(var i=0;i<steps;i++){
      let dist=(f32(i)+.35+jitter*.65)*dt;
      let u=clip_p+clip_dir*dist;
      let v=uv_for(u);
      if u.w<near_z||u.w>far_z||any(abs(v-.5)>vec2f(.498)){break;}
      let sz=z_at(v);
      if sz<=0.{continue;}
      let gap=u.w-camera_axial(sz);
      let thick=clamp(.045+dist*.32,.045,.28);
      if gap>bias&&gap<thick&&textureLoad(vectors,vec2i(v*f.screen.xy),0).w>=0.{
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
// One half-resolution texel: 8-bit ambient visibility, 8-bit sun contact
// visibility and the FP16 eye distance used by the depth-aware filters.
fn pack_contact(ao:f32,sun:f32,d:f32)->vec4u{
   let depth=pack2x16float(vec2f(min(d,65000.),0.))&0xffffu;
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
      textureStore(contact_out,vec2i(gid.xy),pack_contact(1.,1.,camera_far()));
      return;
   }
   let p=point(uv,z);
   let d=max(.001,length(p-f.eye.xyz));
   var terms=vec2f(1.);
   if d<CONTACT_REACH{
      let gn=depth_normal(uv,p);
      terms=vec2f(ambient_occlusion(uv,p,gn,d,z,vec2f(gid.xy)),sun_contact_shadow(uv,p,gn,d,vec2f(gid.xy)));
   }
   textureStore(contact_out,vec2i(gid.xy),pack_contact(terms.x,terms.y,d));
}
// Slope-aware 5x5 tent over the traced texels. Its weights 1 2 3 2 1 cancel a
// pattern that repeats every OCCLUSION_TILE texels. Each neighbour is compared
// with the centre's own depth plane, so a wall seen at a grazing angle is
// filtered as one surface while a silhouette still stops the kernel.
@compute @workgroup_size(8,8)
fn contact_filter(@builtin(global_invocation_id) gid:vec3u){
   let cdim=textureDimensions(contact_out);
   if gid.x>=cdim.x||gid.y>=cdim.y{return;}
   let cmax=vec2i(cdim)-vec2i(1);
   let at=vec2i(gid.xy);
   // Well behind the last traced texel there is nothing to filter.
   let own=textureLoad(contact_map,at,0).x;
   if unpack_contact(own).z>CONTACT_REACH*1.1{textureStore(contact_out,at,vec4u(own));return;}
   var taps:array<vec3f,25>;
   for(var i=0;i<25;i++){
      taps[i]=unpack_contact(textureLoad(contact_map,clamp(at+vec2i(i%5-2,i/5-2),vec2i(0),cmax),0).x);
   }
   let mid=taps[12];
   // The smaller one-sided difference on each axis follows the surface
   // that the centre texel belongs to.
   let east=taps[13].z-mid.z;let west=mid.z-taps[11].z;
   let south=taps[17].z-mid.z;let north=mid.z-taps[7].z;
   let slope=vec2f(select(west,east,abs(east)<abs(west)),select(north,south,abs(south)<abs(north)));
   let inv_d=24./max(mid.z,.35);
   var sum=vec2f(0.);var weight=0.;
   for(var i=0;i<25;i++){
      let o=vec2i(i%5-2,i/5-2);
      let plane=mid.z+dot(slope,vec2f(o));
      let w=f32((3-abs(o.x))*(3-abs(o.y)))/(1.+abs(taps[i].z-plane)*inv_d);
      sum+=taps[i].xy*w;weight+=w;
   }
   let v=sum/max(weight,1e-5);
   textureStore(contact_out,at,pack_contact(v.x,v.y,mid.z));
}
fn sample_contact_bilateral(uv:vec2f,d:f32)->vec2f{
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
   let bw00=w00/(1.+abs(d-s00.z)*inv_d);
   let bw10=w10/(1.+abs(d-s10.z)*inv_d);
   let bw01=w01/(1.+abs(d-s01.z)*inv_d);
   let bw11=w11/(1.+abs(d-s11.z)*inv_d);
   let wsum=bw00+bw10+bw01+bw11;
   return (s00.xy*bw00+s10.xy*bw10+s01.xy*bw01+s11.xy*bw11)/max(1e-5,wsum);
}
// Ambient visibility and sun contact visibility for one composed pixel.
fn contact_terms(uv:vec2f,p:vec3f,d:f32,z:f32,px_pos:vec2f)->vec2f{
   if f.aux.x<0.{
      let gn=depth_normal(uv,p);
      return vec2f(ambient_occlusion(uv,p,gn,d,z,px_pos),sun_contact_shadow(uv,p,gn,d,px_pos));
   }
   return sample_contact_bilateral(uv,d);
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
   // Each texel stands for one pixel of the last frame, which has to show this place.
   let uv=(vec2f(px)+.5)/f.screen.xy-textureLoad(vectors,px,0).xy;
   let size=vec2i(textureDimensions(ssgi_in));
   let full=vec2f(textureDimensions(history));
   let at=(uv*f.screen.xy-.5)*.5;
   let base=vec2i(floor(at));
   let frac=at-floor(at);
   let was=length(p-f.prev_eye.xyz);
   var sum=vec4f(0.);var total=0.;
   for(var k=0;k<4;k++){
      let o=vec2i(k&1,k>>1u);
      let q=base+o;
      if any(q<vec2i(0))||any(q>=size){continue;}
      let shown=((vec2f(q)*2.+.5)/f.screen.xy-f.aux.zw*vec2f(.5,-.5))*full;
      let there=textureLoad(history,clamp(vec2i(floor(shown)),vec2i(0),vec2i(full)-1),0).w;
      if abs(there-was)>.03+.02*d{continue;}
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
   let p=point(uv,z);
   let d=max(.001,length(p-f.eye.xyz));
   if d>=42.{
      textureStore(ssgi_out,at,vec4f(0.));
      return;
   }
   let gn=depth_normal(uv,p);
   if dot(gn,gn)<.5{
      textureStore(ssgi_out,at,vec4f(0.));
      return;
   }
   let up=select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(gn.y)>.9);
   let t=normalize(cross(up,gn));
   let b=cross(gn,t);
   let film=f.aux.x<0.;
   let rays=select(4u,8u,film);
   let steps=select(6u,10u,film);
   let reach=clamp(2.8+d*.08,2.8,7.5);
   let use_hist=!film&&f.settings.y==0u;
   let near_z=camera_near();let far_z=camera_far();
   let temporal_phase=select(0.,f32(f.counts.w&63u)*.6180339887,!film&&any(f.lens.yz!=vec2f(0.)));
   let p_xy=vec2f(gid.xy);
   let h0=fract(52.9829189*fract(dot(p_xy,vec2f(.06711056,.00583715)))+temporal_phase);
   let h1=fract(52.9829189*fract(dot(p_xy+vec2f(31.,19.),vec2f(.00583715,.06711056)))+temporal_phase*1.32471796);
   let rad_lim=select(12.,24.,film);
   var rad_sum=vec3f(0.);
   var cov_sum=0.;
   for(var r=0u;r<rays;r++){
      let u1=fract((f32(r)+h0)/f32(rays));
      let u2=fract(f32(r)*.6180339887+h1);
      let phi=TAU*u2;
      let rad_xy=sqrt(u1);
      let wi=normalize(t*(rad_xy*cos(phi))+b*(rad_xy*sin(phi))+gn*sqrt(max(.01,1.-u1)));
      let step_jitter=fract(h1+f32(r)*.38196601);
      let origin=p+gn*.035;
      for(var k=0u;k<steps;k++){
         let s=(f32(k)+.35+.65*step_jitter)/f32(steps);
         let off=reach*(.04+.96*s*s);
         let q=origin+wi*off;
         let u=f.clip*vec4f(q,1.);
         let suv=uv_for(u);
         if u.w<=max(.12,near_z)||u.w>far_z||any(abs(suv-.5)>vec2f(.496)){break;}
         let sz=z_at(suv);
         if sz<=0.{continue;}
         let gap=u.w-camera_axial(sz);
         let thick=clamp(.14+off*.24,.14,1.4);
         if gap>=.015&&gap<thick{
            // Horizon / thickness / backface rejection prevents thin-wall leaks.
            let hit_p=point(suv,sz);
            let hit_n=depth_normal(suv,hit_p);
            if dot(hit_n,hit_n)>.5&&dot(hit_n,wi)>.35{continue;}
            let edge_fade=sat((.5-max(abs(suv.x-.5),abs(suv.y-.5)))*10.);
            let thick_fade=1.-smoothstep(thick*.5,thick,gap);
            let range_fade=1.-smoothstep(reach*.65,reach,off);
            let w=edge_fade*thick_fade*range_fade;
            if w<=1e-3{continue;}
            var sample_rgb=vec3f(0.);
            if use_hist{
               let vel=textureSampleLevel(vectors,interpolate_color,suv,0.).xy;
               let prev_uv=suv-vel-f.aux.zw*vec2f(.5,-.5);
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
   let inv_r=1./f32(rays);
   var light=vec4f(rad_sum*inv_r,sat(cov_sum*inv_r));
   if use_hist{
      let earlier=ssgi_earlier(px_i,p,d);
      if earlier.a>=0.{light=mix(earlier,light,max(SSGI_SHARE,f.motion_ctrl.w));}
   }
   textureStore(ssgi_out,at,light);
}
// Slope-aware 3x3 depth-plane bilateral filter over half-resolution SSGI.
// Filtering (cov * mean_hit_rgb, cov) with the same normalized kernel keeps
// uniform radiance exact while minimizing register pressure on tiled GPUs.
fn ssgi_depth(at:vec2i,o:vec2i,smax:vec2i,fmax:vec2i)->f32{
   let z=textureLoad(depth_map,min(clamp(at+o,vec2i(0),smax)*2,fmax),0);
   return select(camera_far(),camera_axial(z),z>0.);
}
@compute @workgroup_size(8,8)
fn ssgi_filter(@builtin(global_invocation_id) gid:vec3u){
   let sdim=textureDimensions(ssgi_out);
   if gid.x>=sdim.x||gid.y>=sdim.y{return;}
   let at=vec2i(gid.xy);
   let smax=vec2i(sdim)-vec2i(1);
   let fmax=vec2i(f.screen.xy)-vec2i(1);
   let cz=textureLoad(depth_map,min(at*2,fmax),0);
   if cz<=0.{
      textureStore(ssgi_out,at,vec4f(0.));
      return;
   }
   let mid_d=camera_axial(cz);
   let east=ssgi_depth(at,vec2i(1,0),smax,fmax)-mid_d;
   let west=mid_d-ssgi_depth(at,vec2i(-1,0),smax,fmax);
   let south=ssgi_depth(at,vec2i(0,1),smax,fmax)-mid_d;
   let north=mid_d-ssgi_depth(at,vec2i(0,-1),smax,fmax);
   let slope=vec2f(select(west,east,abs(east)<abs(west)),select(north,south,abs(south)<abs(north)));
   let inv_d=18./max(mid_d,.35);
   var sum=vec4f(0.);var weight=0.;
   for(var oy=-1;oy<=1;oy++){
      for(var ox=-1;ox<=1;ox++){
         let o=vec2i(ox,oy);
         let c=clamp(at+o,vec2i(0),smax);
         let sd=ssgi_depth(at,o,smax,fmax);
         let plane=mid_d+dot(slope,vec2f(o));
         let kw=f32((2-abs(ox))*(2-abs(oy)));
         let w=kw/(1.+abs(sd-plane)*inv_d);
         sum+=textureLoad(ssgi_in,c,0)*w;weight+=w;
      }
   }
   textureStore(ssgi_out,at,sum/max(weight,1e-5));
}
fn sample_ssgi_bilateral(uv:vec2f,d:f32)->vec4f{
   let smax=vec2i(textureDimensions(ssgi_map))-vec2i(1);
   let fmax=vec2i(f.screen.xy)-vec2i(1);
   let pos=uv*f.screen.xy*.5-vec2f(.25);
   let base=vec2i(floor(pos));
   let frac=fract(pos);
   var ws=array<f32,4>((1.-frac.x)*(1.-frac.y),frac.x*(1.-frac.y),(1.-frac.x)*frac.y,frac.x*frac.y);
   var offs=array<vec2i,4>(vec2i(0,0),vec2i(1,0),vec2i(0,1),vec2i(1,1));
   let inv_d=6./max(d,.35);
   var sum=vec4f(0.);var wsum=0.;
   for(var k=0;k<4;k++){
      let c=clamp(base+offs[k],vec2i(0),smax);
      let s=textureLoad(ssgi_map,c,0);
      let z=textureLoad(depth_map,min(c*2,fmax),0);
      let sd=select(camera_far(),camera_axial(z),z>0.);
      let bw=ws[k]/(1.+abs(d-sd)*inv_d);
      sum+=s*bw;wsum+=bw;
   }
   return sum/max(1e-5,wsum);
}
// Compose opaque surfaces: separated specular SSR replacement (subtracting
// forward env_spec and adding spec_weight * hit_rgb so diffuse is never
// darkened and traced reflections are never double-added), horizon AO +
// sun contact shadow, and energy-preserving near-field SSGI blend.
// `seen` is the share of the pixel that no transparent surface hides. All
// three belong to the opaque surface and stop at what is in front of it.
fn compose_solid(c_in:vec3f,opaque_a:f32,uv:vec2f,ipx:vec2i,p:vec3f,ray:vec3f,d:f32,z:f32,px_pos:vec2f,occ_limit:f32,seen:f32)->vec3f{
   // Reflections, contact shadows and SSGI have all faded at this range.
   // Distant surfaces keep their forward lighting, clouds and aerial perspective.
   if d>=max(72.,occ_limit){return c_in;}
   var c=c_in;
   let ind=unpack_indirect_gbuf(load_indirect_gbuf(ipx));
   var spec_delta=vec3f(0.);
   if d<72.{
      let shine=reflection_strength(textureLoad(vectors,ipx,0).w);
      if shine>.16{
         let n=depth_normal(uv,p);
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
   var terms=vec2f(1.,1.);
   if d<occ_limit{
      terms=contact_terms(uv,p,d,z,px_pos);
      // The light of the surfaces in front keeps clear of the sun's contact
      // shadow behind them.
      c=occlude(c,share,vec2f(terms.x,mix(1.,terms.y,seen)));
   }
   if f.settings.x==0u&&ind.valid&&ind.gi_ok&&d<42.{
      let ssgi=sample_ssgi_bilateral(uv,d);
      let cov=sat(ssgi.a);
      if cov>1e-3{
         let ssgi_fade=(1.-smoothstep(28.,42.,d))*.82*seen;
         let gi_delta=ssgi_fade*(ind.diffuse_tint*ssgi.rgb-ind.gi_fwd*terms.x*cov);
         c=max(vec3f(0.),c+gi_delta);
      }
   }
   return c;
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
   let reference=.07*490./(.07+(1.-.99984)*(490.-.07));
   let n=camera_near();let far=camera_far();
   let skyDepth=select(0.,max(0.,(n*(far-reference))/(reference*(far-n))),far>reference);
   for(var i=0;i<samples;i++){
      ray+=select(0.,1.,z_at(at)<=skyDepth);at+=step_dir;
   }
   let haze=sat((f.aerial.w+.5*f.aerial.x)*510.);
   return sunlight()*cloud_shadow(f.eye.xyz)*(.032/f32(samples))*ray*exp(-distance(q,uv)*1.63)*haze;
}
struct CloudSample{color:vec4f,log_depth:f32}
// Depth-aware bilateral upsample of the half-resolution volumetric cloud buffer.
// Hard-rejects sky vs solid silhouette mismatches to eliminate silhouette haloing,
// and preserves opacity-weighted log cloud depth for camera-to-effect extinction.
fn sample_clouds_bilateral(uv:vec2f,solid:bool,d:f32)->CloudSample{
   // Check the full-resolution depth before the bilateral gather. A thin
   // foreground surface may have no representative in the half-size image.
   if solid&&below_clouds(d){return CloudSample(vec4f(0.,0.,0.,1.),0.);}
   let full_log_d=select(20.,log2(1.+d),solid);
   let cdim=textureDimensions(cloud_color);
   let cmax=vec2i(cdim)-vec2i(1);
   let pos=uv*vec2f(cdim)-vec2f(.5);
   let base=vec2i(floor(pos));
   let frac=fract(pos);
   var ws=array<f32,4>(
      (1.-frac.x)*(1.-frac.y),
      frac.x*(1.-frac.y),
      (1.-frac.x)*frac.y,
      frac.x*frac.y,
   );
   var offs=array<vec2i,4>(vec2i(0,0),vec2i(1,0),vec2i(0,1),vec2i(1,1));
   var sum=vec4f(0.);
   var wsum=0.;
   var dsum=0.;
   var dwsum=0.;
   var best_c=vec4f(0.,0.,0.,1.);
   var best_d=0.;
   var best_gap=1e9;
   for(var k=0;k<4;k++){
      let p=clamp(base+offs[k],vec2i(0),cmax);
      let c=textureLoad(cloud_color,p,0);
      let m=textureLoad(cloud_meta,p,0);
      let tap_sky=m.x>19.;
      let gap=abs(full_log_d-m.x);
      if gap<best_gap{best_gap=gap;best_c=c;best_d=m.y;}
      var bw=ws[k];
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
fn compose_legacy_solid(c_in:vec3f,opaque_a:f32,uv:vec2f,ipx:vec2i,p:vec3f,ray:vec3f,d:f32,z:f32,px_pos:vec2f,occ_limit:f32)->vec3f{
   var c=c_in;
   if d<72.{
      let shine=reflection_strength(textureLoad(vectors,ipx,0).w);
      if shine>.16{
         let n=depth_normal(uv,p);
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
fn air_before(c:vec3f,uv:vec2f,ray:vec3f,d:f32,px_pos:vec2f)->vec3f{
   if f.air_counts.w!=0u{return resolve_medium(c,uv,d);}
   if f.air_counts.x>0u{return integrate_air(c,ray,d,px_pos);}
   return c;
}
// Clouds and air lie in front of the opaque scene at distance `d`. The share
// `veil.y` of the pixel shows transparent surfaces at `veil.x/veil.y` metres
// instead, which receive only the foreground clouds and air up to that distance.
fn compose_atmosphere(c_in:vec3f,uv:vec2f,ray:vec3f,d:f32,solid:bool,px_pos:vec2f,veil:vec2f)->vec4f{
   var c=c_in;
   let hidden=sat(veil.y);
   let veil_d=select(d,min(d,veil.x/veil.y),hidden>.002);
   // The flash behind the clouds belongs to the sky. Lit surfaces and
   // participating media already receive the storm in their own passes.
   // Compose it before extinction so walls and clouds can occlude it.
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
   let shaft_mu=dot(ray,f.sun.xyz);
   if shaft_mu>.42{c+=shafts(uv)*smoothstep(.42,.65,shaft_mu);}
   let lit=c;
   c=air_before(lit,uv,ray,d,px_pos);
   if hidden>.002{c=mix(c,air_before(lit,uv,ray,veil_d,px_pos),hidden);}
   return vec4f(max(vec3f(0.),c),d);
}
// Standalone @group(0)-only compose entry point (no indirect G-buffer / SSGI).
@fragment fn compose(v:Quad)->@location(0) vec4f{
   let uv=v.uv;
   let ipx=vec2i(v.pos.xy);
   let z=textureLoad(depth_map,ipx,0);
   let direction=camera_ray(uv)*camera_axial(z);
   let p=f.eye.xyz+direction;
   let d=max(.001,length(direction));
   let ray=direction/d;
   let opaque=textureLoad(image,ipx,0);
   var c=max(opaque.rgb,vec3f(0.));
   if f.settings.z!=0u{return vec4f(c,d);}
   let solid=z>0.;
   if solid{
      c=compose_legacy_solid(c,opaque.a,uv,ipx,p,ray,d,z,v.pos.xy,112.);
   }
   return compose_atmosphere(c,uv,ray,d,solid,v.pos.xy,vec2f(0.));
}
// Main renderer compose entry point: binds @group(0) (identical to `compose`)
// plus @group(1): `indirect_gbuf` and `ssgi_map` for clean separated specular
// SSR replacement and energy-preserving short-range SSGI, and `veil_map`.
@fragment fn compose_lit(v:Quad)->@location(0) vec4f{
   let uv=v.uv;
   let ipx=vec2i(v.pos.xy);
   let z=textureLoad(depth_map,ipx,0);
   let direction=camera_ray(uv)*camera_axial(z);
   let p=f.eye.xyz+direction;
   let d=max(.001,length(direction));
   let ray=direction/d;
   let opaque=textureLoad(image,ipx,0);
   // Refraction blends a difference of two scene samples over whatever
   // lies behind the glass, which can dip below zero behind stacked panes.
   var c=max(opaque.rgb,vec3f(0.));
   if f.settings.z!=0u{return vec4f(c,d);}
   let veil=textureLoad(veil_map,ipx,0).xy;
   let solid=z>0.;
   if solid{
      c=compose_solid(c,opaque.a,uv,ipx,p,ray,d,z,v.pos.xy,112.,1.-sat(veil.y));
   }
   return compose_atmosphere(c,uv,ray,d,solid,v.pos.xy,veil);
}
// W12-WIRE-1 Live Lighting & GI Composite entry point: consumes MegaLights resolved surface
// radiance (`w12_megalights_tex`), ReSTIR GI/PT resolved indirect bounce (`w12_restir_gi_tex`),
// and MegaLights volumetric froxel scattering (`integrated_medium` via `w12_compose_u.z > 0.5`).
fn air_before_w12(c:vec3f,uv:vec2f,ray:vec3f,d:f32,px_pos:vec2f,force_medium:bool)->vec3f{
   if f.air_counts.w!=0u||force_medium{return resolve_medium(c,uv,d);}
   if f.air_counts.x>0u{return integrate_air(c,ray,d,px_pos);}
   return c;
}
fn compose_atmosphere_w12(c_in:vec3f,uv:vec2f,ray:vec3f,d:f32,solid:bool,px_pos:vec2f,veil:vec2f,force_medium:bool)->vec4f{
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
   let shaft_mu=dot(ray,f.sun.xyz);
   if shaft_mu>.42{c+=shafts(uv)*smoothstep(.42,.65,shaft_mu);}
   let lit=c;
   c=air_before_w12(lit,uv,ray,d,px_pos,force_medium);
   if hidden>.002{c=mix(c,air_before_w12(lit,uv,ray,veil_d,px_pos,force_medium),hidden);}
   return vec4f(max(vec3f(0.),c),d);
}
@fragment fn compose_lit_w12(v:Quad)->@location(0) vec4f{
   let uv=v.uv;
   let ipx=vec2i(v.pos.xy);
   let z=textureLoad(depth_map,ipx,0);
   let direction=camera_ray(uv)*camera_axial(z);
   let p=f.eye.xyz+direction;
   let d=max(.001,length(direction));
   let ray=direction/d;
   let opaque=textureLoad(image,ipx,0);
   var c=max(opaque.rgb,vec3f(0.));
   if f.settings.z!=0u{return vec4f(c,d);}
   let veil=textureLoad(veil_map,ipx,0).xy;
   let seen=1.-sat(veil.y);
   let solid=z>0.;
   if solid{
      c=compose_solid(c,opaque.a,uv,ipx,p,ray,d,z,v.pos.xy,112.,seen);
      if (w12_compose_u.x>0.)||(w12_compose_u.y>0.){
         // Pre-fog attenuation: MegaLights & ReSTIR GI evaluate un-fogged surface radiance,
         // so attenuate by aerial_transmittance so distant fogged surfaces never glow through fog,
         // and preserve top-layer clearcoat dielectric Fresnel energy conservation.
         let through=aerial_transmittance(f.eye.xyz,p,d);
         let ind=unpack_indirect_gbuf(load_indirect_gbuf(ipx));
         var coat_trans=vec3f(1.);
         if ind.valid{
            let inv_t=1./max(through,1e-4);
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
   return compose_atmosphere_w12(c,uv,ray,d,solid,v.pos.xy,veil,w12_compose_u.z>.5);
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
var<private> taa_gain:f32=1.;
fn auto_gain()->f32{return select(1.,clamp(exposure_read.state.x,.01,64.),f.display[4].z>.5);}
fn shown_gain()->f32{
    let balance=max(f.display[0].r,max(f.display[0].g,f.display[0].b));
    return clamp(f.grade.y*select(1.,balance,balance>0.)*auto_gain(),.01,256.);
}
fn taa_tonemap(c:vec3f)->vec3f{
    let p=max(vec3f(0.),c)*taa_gain;
    let m=max(p.r,max(p.g,p.b));
    return p/(1.+m);
}
fn taa_untonemap(c:vec3f)->vec3f{
    let m=max(c.r,max(c.g,c.b));
    return c/(max(1e-4,1.-m)*taa_gain);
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
@fragment fn spatial_resolve(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    // The signed distance separates first-person meshes from the world.
    // Never blur it or interpolate between the two depth conventions.
    let pos=clamp(vec2i(uv*f.screen.xy),vec2i(0),vec2i(f.screen.xy)-vec2i(1));
    var center=textureLoad(image,pos,0);
    if any(f.screen.xy!=f.screen.zw){center=vec4f(spatial_rgb(uv),center.w);}
    if (f.shading.x&SHADE_FXAA)==0u{return center;}
    let px=1./f.screen.xy;
    let nw=fxaa_luma(spatial_rgb(uv-px));
    let ne=fxaa_luma(spatial_rgb(uv+vec2f(px.x,-px.y)));
    let sw=fxaa_luma(spatial_rgb(uv+vec2f(-px.x,px.y)));
    let se=fxaa_luma(spatial_rgb(uv+px));
    let mid=fxaa_luma(center.rgb);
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
    return vec4f(select(wide,near,y<lo||y>hi),center.w);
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
// How far the surface at an input texel moved by itself since the last frame,
// in input pixels. What the camera alone would have moved it does not count.
fn own_motion(at:vec2f)->f32{
    let texel=vec2i(at*f.screen.xy);
    let ray=camera_ray(at);
    let p=f.eye.xyz+ray*(abs(textureLoad(image,texel,0).w)/max(1e-6,length(ray)));
    let still=at-uv_for(f.previous*vec4f(p,1.));
    return length((textureLoad(vectors,texel,0).xy-still)*f.screen.xy);
}
// How far a still thing at this distance on the ray of a pixel has slipped past what
// the pixel shows now since the last frame, in input pixels.
fn slip(at:vec2f,d:f32,old:vec2f)->f32{
    let ray=camera_ray(at);
    let p=f.eye.xyz+ray*(d/max(1e-6,length(ray)));
    return length((uv_for(f.previous*vec4f(p,1.))-old)*f.screen.xy);
}
// The lowest bits of the half-float depth in the history hold what the last
// frames told of a pixel. LEFT: its colour cannot stand for a still detail, as
// something moving by itself was there, two things slid past each other there, or
// all it held was replaced. LEARNING and LASTING tell a fine detail that stays,
// such as a grille, from the rim of something that passes: it had contrast at one
// check, or at two in a row.
// From FRESH on they count the frames in a colour that started anew: 1, 2, about 4
// and about 8. The depth is off by .4% at most, less than the smallest difference
// the tests below act on.
const LEFT:u32=1u;
const LEARNING:u32=2u;
const LASTING:u32=3u;
const FRESH:u32=4u;
const STATE:u32=7u;
// Checks are this many frames apart: longer than a rim takes to pass, and never
// in step with the 8 or 16 jitter phases.
const DETAIL_CHECK:u32=7u;
fn with_state(d:f32,state:u32)->f32{
    // The closest depth that ends in the bits of the state.
    let bits=pack2x16float(vec2f(clamp(d,-65000.,65000.),0.));
    let low=bits&STATE;
    var near=(bits&(0xffffu^STATE))|state;
    if low>state+STATE/2u+1u{near+=STATE+1u;}
    else if state>low+STATE/2u+1u&&(bits&0x7fffu)>STATE{near-=STATE+1u;}
    return unpack2x16float(near).x;
}
fn state_of(d:f32)->u32{return pack2x16float(vec2f(d,0.))&STATE;}
fn marks(d:vec4f)->u32{
    let s=vec4u(state_of(d.x),state_of(d.y),state_of(d.z),state_of(d.w));
    return dot(select(vec4u(0u),vec4u(1u),(s==vec4u(LEFT))|(s==vec4u(FRESH))),vec4u(1u));
}
// How much of a difference in tone-mapped colour the display shows at this luma.
fn shown_scale(y:f32)->f32{return clamp(1.6*sqrt(max(y,0.)),.2,1.);}
// Whether `temporal` makes a finer picture or one as fine as its input, and whether
// something is held before the eye. The programs have it as a constant, as each of
// these jobs leaves out much that another one needs.
override upscaling:bool=true;
override holding:bool=true;
// Where the block of texels around a pixel lies, and what each one weighs in it.
struct Block{
    uv:vec2f,px:vec2f,middle:vec2i,last:vec2i,
    held:bool,         // the texel in the middle shows what is held
    c_y:vec3f,         // its colour, tone-mapped YCoCg
    bx:hp3,by:hp3,     // Blackman-Harris along each axis
    lx:hp3,ly:hp3,     // Lanczos-2
}
// What is found there. Colours are tone-mapped and as a rule taken off that of the
// middle, so that half precision holds small differences between bright ones.
struct Around{
    m1:hp3,m2:hp3,lo:hp3,hi:hp3,
    hit_lo:hp3,hit_hi:hp3,
    bh:hp4,l2:hp4,tm_min:hp3,tm_max:hp3,
    cross_x:vec3f,cross_y:vec3f,cross_lo:vec3f,cross_hi:vec3f,
    min_d:f32,max_d:f32,best_uv:vec2f,far_uv:vec2f,
    west:f32,east:f32,north:f32,south:f32,
    luma:f32,count:f32,
    // Of the layer that the middle shows, and of what is held.
    has_held:bool,both:bool,near_d:f32,far_d:f32,near_uv:vec2f,held_d:f32,held_uv:vec2f,
}
fn look(a:ptr<function,Around>,b:Block,ox:i32,oy:i32){
    let texel=clamp(b.middle+vec2i(ox,oy),vec2i(0),b.last);
    let there=textureLoad(image,texel,0);
    let rgb=max(vec3f(0.),there.rgb);
    let held=holding&&there.w<0.;
    let same=held==b.held;
    let middle_uv=(vec2f(texel)+.5)*b.px;
    let tap_uv=clamp(b.uv+vec2f(f32(ox),f32(oy))*b.px,b.px*.5,vec2f(1.)-b.px*.5);
    let from_uv=select(tap_uv,middle_uv,upscaling);
    if holding{
        (*a).has_held|=held;
        (*a).both|=!same;
        if held&&-there.w<(*a).held_d{(*a).held_d=-there.w;(*a).held_uv=middle_uv;}
    }
    let shown=hp3(taa_tonemap(rgb));
    if same{
        let d=abs(there.w);
        if holding{
            if d<(*a).near_d{(*a).near_d=d;(*a).near_uv=from_uv;}
            (*a).far_d=max((*a).far_d,d);
        }
        if ox==1&&oy==0{(*a).east=d;}
        else if ox==-1&&oy==0{(*a).west=d;}
        else if ox==0&&oy==1{(*a).south=d;}
        else if ox==0&&oy==-1{(*a).north=d;}
        if upscaling{
            let y=luma(rgb);
            (*a).luma+=y;(*a).count+=1.;
            (*a).tm_min=min((*a).tm_min,shown);(*a).tm_max=max((*a).tm_max,shown);
            (*a).bh+=hp4(shown,1.)*(b.bx[ox+1]*b.by[oy+1]*hp(1./(1.+y)));
            (*a).l2+=hp4(shown,1.)*(b.lx[ox+1]*b.ly[oy+1]);
        }
    }
    var y=hp3(rgb_to_ycocg(vec3f(shown))-b.c_y);
    var d=there.w;
    if !upscaling{
        (*a).hit_lo=min((*a).hit_lo,y);(*a).hit_hi=max((*a).hit_hi,y);
        let s=textureSampleLevel(image,interpolate_color,tap_uv,0.);
        if oy==0{(*a).cross_x+=s.rgb;}
        if ox==0{(*a).cross_y+=s.rgb;}
        if oy==0||ox==0{(*a).cross_lo=min((*a).cross_lo,s.rgb);(*a).cross_hi=max((*a).cross_hi,s.rgb);}
        y=hp3(rgb_to_ycocg(taa_tonemap(s.rgb))-b.c_y);
        d=s.w;
    }
    (*a).m1+=y;(*a).m2+=y*y;
    (*a).lo=min((*a).lo,y);(*a).hi=max((*a).hi,y);
    if d<(*a).min_d{(*a).min_d=d;(*a).best_uv=from_uv;}
    if d>(*a).max_d{(*a).max_d=d;(*a).far_uv=from_uv;}
}
@fragment fn temporal(v:Quad)->@location(0) vec4f{
    taa_gain=shown_gain();
    let px=1./f.screen.xy;
    let half_in=px*.5;
    let uv=v.uv+f.lens.yz*vec2f(.5,-.5);
    let scale=clamp(select(f.screen.x/max(1.,f.screen.z),f.lens.w,f.lens.w>.01),.25,1.);
    let upscale_t=sat((1.-scale)*2.);
    let current=textureSampleLevel(image,interpolate_color,uv,0.);
    // Exact texel depth avoids bilinear sign cancellation across viewmodel (w<0) / world (w>0) boundaries.
    let img_max=vec2i(f.screen.xy)-vec2i(1);
    let in_pos=uv*f.screen.xy;
    let cur_px=clamp(vec2i(floor(in_pos)),vec2i(0),img_max);
    let exact_center=textureLoad(image,cur_px,0);
    let exact_w=exact_center.w;
    let exact_rgb=max(vec3f(0.),exact_center.rgb);
    let cur_vm=holding&&exact_w<0.;
    // While upscaling, motion is read at whole texels. Between them it would mix
    // two surfaces, and one would carry copies of the other along.
    let center_uv=select(uv,(vec2f(cur_px)+.5)*px,upscaling);
    // 3x3 neighborhood stats in tone-mapped YCoCg, sub-pixel Lanczos-2 / Blackman-Harris
    // spatial reconstruction for TSR upscaling, and closest-depth velocity dilation.
    // At native scale the stats are filtered around the output pixel. Whole texels
    // would move the clamp in steps as the jitter picks another centre, and
    // flicker wherever a thin detail enters or leaves the block. While upscaling,
    // filtering would narrow the clamp until it cuts into swaying grass, which
    // flickers more than those steps do.
    let c_tm=hp3(taa_tonemap(exact_rgb));
    let c_y=rgb_to_ycocg(select(taa_tonemap(max(vec3f(0.),current.rgb)),vec3f(c_tm),upscaling));
    let center_d=select(current.w,exact_w,upscaling);
    let bh_sigma=mix(.85,.62,upscale_t);
    let l2_tight=mix(1.,1.35,upscale_t);
    // Beside the border of the picture, the last texel stands for those beyond.
    let c_din=(vec2f(cur_px)+.5)-in_pos;
    let low_in=max(c_din-1.,.5-in_pos);
    let high_in=min(c_din+1.,vec2f(img_max)+.5-in_pos);
    let along_x=vec3f(low_in.x,c_din.x,high_in.x);let along_y=vec3f(low_in.y,c_din.y,high_in.y);
    let block=Block(uv,px,cur_px,img_max,cur_vm,c_y,
        hp3(exp(along_x*along_x*(-2.29/(bh_sigma*bh_sigma)))),hp3(exp(along_y*along_y*(-2.29/(bh_sigma*bh_sigma)))),
        hp3(tsr_lanczos2(along_x*l2_tight)),hp3(tsr_lanczos2(along_y*l2_tight)));
    let exact_y=hp3(rgb_to_ycocg(vec3f(c_tm))-c_y);
    let exact_d=abs(exact_w);
    var around=Around(hp3(),hp3(),hp3(),hp3(),exact_y,exact_y,
        hp4(c_tm,1.)*(block.bx.y*block.by.y*hp(1./(1.+luma(exact_rgb)))),hp4(c_tm,1.)*(block.lx.y*block.ly.y),c_tm,c_tm,
        vec3f(0.),vec3f(0.),current.rgb,current.rgb,
        center_d,center_d,center_uv,center_uv,exact_d,exact_d,exact_d,exact_d,0.,0.,
        cur_vm,false,exact_d,exact_d,center_uv,select(1e9,exact_d,cur_vm),(vec2f(cur_px)+.5)*px);
    look(&around,block,-1,-1);look(&around,block,0,-1);look(&around,block,1,-1);
    look(&around,block,-1,0);look(&around,block,1,0);
    look(&around,block,-1,1);look(&around,block,0,1);look(&around,block,1,1);
    let min_d=around.min_d;let max_d=around.max_d;
    let lo_y=c_y+vec3f(around.lo);let hi_y=c_y+vec3f(around.hi);
    // The same range without filtering: what the samples of this frame really hit.
    let hit_lo=select(c_y+vec3f(around.hit_lo),lo_y,upscaling);
    let hit_hi=select(c_y+vec3f(around.hit_hi),hi_y,upscaling);
    let has_vm=holding&&around.has_held;
    let vm_has_both=holding&&around.both;
    let vm_min_d=around.near_d;let vm_max_d=around.far_d;
    let far_uv=around.far_uv;
    var best_uv=around.best_uv;
    let out_w=select(center_d,exact_w,has_vm);
    // The nearest texel of a viewmodel, whichever layer the centre shows.
    if has_vm{best_uv=select(around.near_uv,around.held_uv,vm_has_both);}
    let movement_center=textureSampleLevel(vectors,interpolate_color,uv,0.);
    var movement_near=movement_center;
    if any(best_uv!=uv){
        movement_near=textureSampleLevel(vectors,interpolate_color,best_uv,0.);
    }
    let velocity=movement_near.xy;
    let reactive=sat(max(movement_center.z,movement_near.z*.5));
    let own=own_motion(best_uv);
    let moves=own>.05;
    var cur_rgb=max(vec3f(0.),current.rgb);
    let tm_min=vec3f(around.tm_min);let tm_max=vec3f(around.tm_max);
    if upscaling{
        let bh_tm=select(vec3f(c_tm),vec3f(around.bh.rgb)/max(1e-4,f32(around.bh.w)),f32(around.bh.w)>1e-4);
        let l2_tm=select(bh_tm,clamp(vec3f(around.l2.rgb)/max(1e-4,f32(around.l2.w)),tm_min,tm_max),f32(around.l2.w)>1e-4);
        let rec_tm=mix(bh_tm,l2_tm,mix(.88,.40,reactive));
        cur_rgb=clamp(taa_untonemap(clamp(rec_tm,vec3f(0.),vec3f(.9999))),vec3f(0.),vec3f(65504.));
    }
    let old=uv-velocity-f.aux.zw*vec2f(.5,-.5);
    // A scale transition resets the depth and visibility buffers while
    // retaining the display-sized history and its previous camera.
    let cut_history=(f.settings.y&1u)!=0u;
    if any(abs(old-.5)>vec2f(.5))||cut_history{
        // What comes into view starts anew. After a cut, motion_ctrl.w counts for all.
        return vec4f(cur_rgb,with_state(out_w,select(select(FRESH,0u,cut_history),LEFT,moves)));
    }
    // Precompute Catmull-Rom coordinates and reuse the center tap's depth channel.
    let dim=f.screen.zw;
    let inv=1./dim;
    let pos=old*dim;
    let tc1=floor(pos-.5)+.5;
    let t=pos-tc1;
    // Slightly crisper than Catmull-Rom (.5), which returns the detail that the
    // longer memory of a pan loses to resampling. Upscaling loses more, and
    // limits the overshoot below.
    let a=select(.53,.66,upscaling);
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
    let hist_px=clamp(vec2i(old*dim),vec2i(0),vec2i(dim)-vec2i(1));
    let exact_hw=textureLoad(history,hist_px,0).w;
    let hist_vm=holding&&exact_hw<0.;
    let state=state_of(exact_hw);
    let lasting=state==LASTING;
    let learnt=state==LEARNING||lasting;
    // For history that is dropped below. Between the bars of a grille the depth
    // jumps with the jitter, and nothing has left.
    let gone=select(FRESH,state,learnt&&!moves);
    let vm_case=has_vm||hist_vm;
    let cur_d_abs=abs(out_w);
    // One-sided depth-plane slope prevents false disocclusion on oblique planes
    // while immediately flagging hard foreground-to-background reveals.
    let s_ex=around.east-cur_d_abs;let s_wx=cur_d_abs-around.west;
    let s_sy=around.south-cur_d_abs;let s_ny=cur_d_abs-around.north;
    let d_slope=vec2f(select(s_wx,s_ex,abs(s_ex)<abs(s_wx)),select(s_ny,s_sy,abs(s_sy)<abs(s_ny)));
    let sub_off_in=in_pos-(vec2f(cur_px)+.5);
    let plane_d=max(.01,cur_d_abs+dot(d_slope,sub_off_in));
    let tolerance=select(max(.32,cur_d_abs*.046),max(.05,cur_d_abs*.05),cur_vm);
    let world_hd=center_h.w;
    let world_err=min(abs(cur_d_abs-world_hd),abs(plane_d-world_hd));
    var stale=world_err>tolerance;
    var edge=max_d-min_d>tolerance;
    let margin=tolerance+(max_d-min_d)*.7*(1.-smoothstep(.012,.32,screen_motion));
    var support=world_hd>=min_d-margin&&world_hd<=max_d+margin;
    var hard_disocc=false;
    let bg_reveal=!vm_case&&world_hd<min_d-tolerance;
    if bg_reveal{
        stale=true;
        support=false;
    }
    if vm_case{
        let layer_match=cur_vm==hist_vm;
        let hist_d=abs(exact_hw);
        let vm_err=min(abs(cur_d_abs-hist_d),abs(plane_d-hist_d));
        stale=!layer_match||vm_err>tolerance;
        edge=vm_has_both||(vm_max_d-vm_min_d)>tolerance;
        let vm_margin=tolerance+(vm_max_d-vm_min_d)*.7*(1.-smoothstep(.012,.32,screen_motion));
        support=layer_match&&hist_d>=vm_min_d-vm_margin&&hist_d<=vm_max_d+vm_margin;
        if !layer_match||hist_d<vm_min_d-tolerance{
            stale=true;
            support=false;
            hard_disocc=true;
        }
        // Along the outline of what is held, the jitter shows it in one frame and
        // the world in the next, which uncovers nothing. The history moves with
        // the outline there, and the clamp judges it by the colours of both.
        if vm_has_both{
            stale=false;edge=true;support=true;hard_disocc=false;
        }
    }
    let jittered=any(f.lens.yz!=vec2f(0.));
    // A pan can move both sides of a depth edge together. Distinguish it
    // from disocclusion by measuring relative motion divergence in input pixels.
    var mismatch=length((movement_center.xy-velocity)*f.screen.xy);
    if ((edge&&(support||screen_motion<.20)&&jittered)||upscaling)&&any(far_uv!=uv)&&!vm_case{
        let far_motion=textureSampleLevel(vectors,interpolate_color,far_uv,0.).xy;
        mismatch=max(mismatch,length((far_motion-velocity)*f.screen.xy));
    }
    let vel_div_reject=smoothstep(.45,1.35,mismatch);
    // Where two layers move apart, neither can borrow the other's history.
    // A sharp Lanczos tap alone magnifies isolated sub-pixel hits there. Integrate
    // the linear reconstruction over one jitter cell instead. On either axis the
    // adjacent texels weigh (0.5 +/- offset)^2 / 2. Four bilinear reads give the
    // separable product without crossing the 3x3 neighbourhood.
    if upscaling&&edge&&jittered&&!vm_case&&vel_div_reject>0.{
        let left=.5-sub_off_in;let right=.5+sub_off_in;
        let lo=center_uv-px*left*left;
        let hi=center_uv+px*right*right;
        let sum=textureSampleLevel(image,interpolate_color,lo,0.).rgb
            +textureSampleLevel(image,interpolate_color,vec2f(hi.x,lo.y),0.).rgb
            +textureSampleLevel(image,interpolate_color,vec2f(lo.x,hi.y),0.).rgb
            +textureSampleLevel(image,interpolate_color,hi,0.).rgb;
        cur_rgb=mix(cur_rgb,max(vec3f(0.),sum*.25),vel_div_reject);
    }
    let adjacent=select(0.,(1.-smoothstep(.25,1.45,screen_motion))*(1.-vel_div_reject*select(0.,.85,stale)),edge&&support&&jittered&&!hard_disocc);
    let base_cap=mix(.89,.938,upscale_t);
    let reactive_drop=mix(.55,.68,upscale_t);
    let base=max(0.,base_cap-reactive*reactive_drop)*(.42+.58*exp(-.078*screen_motion));
    let stable=select(0.,(1.-smoothstep(.012,.3,screen_motion))*
        (1.-smoothstep(.62,.91,reactive)),jittered);
    let still=stable*(1.-sat(reactive));
    let stable_target=mix(.885,.938,upscale_t);
    // Motion scrambles the order of the jitter phases. A coherent pan needs a
    // longer memory than a still view to average the same thin detail.
    let pan_target=select(.94,.95,upscaling);
    let hold_target=mix(.936,.948,upscale_t);
    // Something that moves by itself is no pan. It would leave copies on what it
    // passes, and hold on to grass that has swayed away.
    let pan=(1.-smoothstep(.05,.25,own))*select(0.,smoothstep(.03,.48,screen_motion)*
        (1.-smoothstep(.18,1.5,mismatch))*(1.-smoothstep(.1,.65,reactive)),jittered&&support&&(edge||!stale)&&!hard_disocc);
    // The centre sample changes layer with the jitter along a silhouette, and
    // its depth with it. While the layers slip less than the 3x3 footprint,
    // the clamp can still judge both, so a depth jump alone keeps history.
    let layered=select(0.,(1.-smoothstep(1.,2.,mismatch))*(1.-smoothstep(.1,.65,reactive)),edge&&support&&jittered);
    let normal_weight=mix(select(mix(base,stable_target,stable),base*layered,stale),mix(mix(.915,.935,upscale_t)-.14*reactive,mix(.86,.915,upscale_t),stable),adjacent);
    let weight=mix(normal_weight,pan_target,pan);
    let parked=jittered&&screen_motion<.20&&mismatch<.44&&reactive<.64&&!vm_case&&!hard_disocc;
    if weight<=0.&&!(parked&&(support||edge)){return vec4f(cur_rgb,with_state(out_w,gone));}

    let north=textureSampleLevel(history,interpolate_color,vec2f(tc12.x,tc0.y),0.);
    let west=textureSampleLevel(history,interpolate_color,vec2f(tc0.x,tc12.y),0.);
    let east=textureSampleLevel(history,interpolate_color,vec2f(tc3.x,tc12.y),0.);
    let south=textureSampleLevel(history,interpolate_color,vec2f(tc12.x,tc3.y),0.);
    var r=center_h.rgb*(w12.x*w12.y);
    r+=north.rgb*(w12.x*w0.y);
    r+=west.rgb*(w0.x*w12.y);
    r+=east.rgb*(w3.x*w12.y);
    r+=south.rgb*(w12.x*w3.y);
    let norm=w12.x*w0.y+w0.x*w12.y+w12.x*w12.y+w3.x*w12.y+w12.x*w3.y;
    var hist_rgb=clamp(r/max(1e-5,norm),vec3f(0.),vec3f(65504.));
    if upscaling{
        // Sharpen no further than this frame confirms: a thin line may regain its
        // contrast, but the ground beside it must not turn into an outline.
        let seen_lo=min(center_h.rgb,min(min(north.rgb,south.rgb),min(east.rgb,west.rgb)));
        let seen_hi=max(center_h.rgb,max(max(north.rgb,south.rgb),max(east.rgb,west.rgb)));
        hist_rgb=clamp(hist_rgb,min(seen_lo,taa_untonemap(tm_min)),max(seen_hi,taa_untonemap(tm_max)));
    }

    // Variance clipping in tone-mapped YCoCg space (Karis-weighted).
    let shift=vec3f(around.m1)*(1./9.);
    let mean=c_y+shift;
    let sigma=sqrt(max(vec3f(0.),vec3f(around.m2)*(1./9.)-shift*shift));
    let moving=smoothstep(.05,1.7,screen_motion);
    let confidence=max(still,pan);
    let gamma=mix(mix(1.25,2.35,confidence),.90,max(moving*(1.-pan),reactive*.75));
    let relax=vec3f(.003+confidence*.007,.0015+confidence*.0035,.0015+confidence*.0035)+confidence*.04*(hi_y-lo_y);
    // Sub-pixel lines shift contrast across jitter phases; give coherent pans
    // small latitude on the variance bound so thin features stay rock-steady.
    let footprint=pan*(vec3f(.004,.002,.002)+.082*(hi_y-lo_y));
    let box_lo=max(lo_y-relax,mean-gamma*sigma)-footprint;
    let box_hi=min(hi_y+relax,mean+gamma*sigma)+footprint;
    let hist_y=rgb_to_ycocg(taa_tonemap(hist_rgb));
    // Spatial variance ratio check flags stale history on disoccluded edges.
    let var_ratio=abs(hist_y.x-mean.x)/max(sigma.x+.01,.015);
    let var_disocc=select(0.,smoothstep(3.,6.,var_ratio),(stale||mismatch>.35)&&!parked);
    let old_near=min(min(north.w,south.w),min(east.w,west.w));
    let old_far=max(max(north.w,south.w),max(east.w,west.w));
    let shared_edge=edge&&old_far>=min_d-tolerance&&old_near<=max_d+tolerance
        &&old_far>=world_hd-margin&&old_near<=world_hd+margin;
    if bg_reveal&&!(parked&&shared_edge){return vec4f(cur_rgb,with_state(out_w,gone));}
    // The tolerance above is wide enough to take a pack for the ground under
    // it. Where whatever was here last frame stood nearer than anything here
    // now, and its colour is gone too, it moved off this surface: its history
    // would leave a copy. Receding surfaces keep theirs, as their colour stays.
    // On a still pixel all the taps have to agree, so that a thin detail which
    // only some jitter phases catch is not taken for something that left.
    let slope=abs(d_slope.x)+abs(d_slope.y);
    let near_gap=max(.015,cur_d_abs*.005)+slope+distance(f.eye.xyz,f.prev_eye.xyz);
    // Depth that bends or jumps within a pixel shows a detail with a shape, like a
    // slat. Light and paint do not bend it, and neither does the ground, however
    // steep. At the border of the picture the tap beyond it is missing.
    let inner=vec2f((cur_px>vec2i(0))&(cur_px<img_max));
    let solid=max(abs(s_ex-s_wx)*inner.x,abs(s_sy-s_ny)*inner.y)>max(.015,cur_d_abs*.005);
    let still_edge=parked&&solid;
    // On a still grille, jitter can expose the gaps between slats. Only
    // discard the old foreground here if the new surface is continuous, and never
    // where a detail is known to last.
    let flat_reveal=old_far<min_d-near_gap&&!lasting&&(!parked||upscaling||max_d-min_d<near_gap);
    // In a pan the samples step over thin things as well. A still one that has not
    // slipped off the pixel is still there, and only this phase missed it.
    let passed=!jittered||state==LEFT||moves||slip(v.uv,world_hd,uv-velocity)>.75;
    if !vm_case&&world_hd<min_d-near_gap&&((screen_motion>.5&&passed)||flat_reveal){
        let missing=max(lo_y-hist_y,hist_y-hi_y);
        if max(missing.x,max(missing.y,missing.z))>.012{return vec4f(cur_rgb,with_state(out_w,gone));}
    }
    var prev_lo=hist_y;var prev_hi=hist_y;
    var previous_luma=hist_y.x;
    var hold=0.;
    var replaced=false;
    var shifted=false;
    if (parked&&(support||shared_edge))||pan>0.{
        let n=rgb_to_ycocg(taa_tonemap(north.rgb));
        let s=rgb_to_ycocg(taa_tonemap(south.rgb));
        let e=rgb_to_ycocg(taa_tonemap(east.rgb));
        let w=rgb_to_ycocg(taa_tonemap(west.rgb));
        prev_lo=min(min(n,s),min(e,w));
        prev_hi=max(max(n,s),max(e,w));
        let disjoint=max(prev_lo-hi_y,lo_y-prev_hi)-min(vec3f(.08),.55*(prev_hi-prev_lo));
        // Judged as the display shows it, or shadows on dim ground pass for equal.
        let spread=max(disjoint.x,max(disjoint.y,disjoint.z));
        let gap=spread/shown_scale(max(hi_y.x,prev_hi.x));
        replaced=gap>.04&&!lasting;
        // Light that changes on textured ground stays within the clamp for long. The
        // mean of the neighbourhood tells it, once it is off by more than the
        // detail there explains. A slat that falls between samples shifts it too.
        let usual=.2*(hist_y.x+n.x+s.x+e.x+w.x);
        previous_luma=.125*(4.*hist_y.x+n.x+s.x+e.x+w.x);
        shifted=parked&&!solid&&abs(mean.x-usual)>.01+max(1.25*sigma.x,.625*(prev_hi.x-prev_lo.x));
        let carry=.65*pan*smoothstep(.005,.04,hi_y.x-lo_y.x);
        // On a still depth edge a bright slat can fall between samples. A
        // darker phase must not magnify that difference and lose the slat.
        hold=(1.-smoothstep(.025,.10,select(gap,spread,still_edge||lasting)))*max(carry,1.-smoothstep(.015,.20,screen_motion))*
            (1.-smoothstep(.10,.44,mismatch))*(1.-smoothstep(.20,.64,reactive))*(1.-var_disocc);
        // Holding is for a detail that this jitter phase missed. The rim of an
        // object or shadow that has left looks the same, and would stay behind as
        // an outline. The state tells them apart: the object marked the rim
        // while it was there, and a shadow leaves replaced history right beside
        // it. Look only where the clamp would change anything.
        let beyond=max(lo_y-hist_y,hist_y-hi_y);
        let off_by=max(beyond.x,max(beyond.y,beyond.z));
        if hold>0.&&!moves&&off_by>.002{
            let held=hold;
            let o=inv*max(1.5,1.5/scale);
            // One missed slat can mark a single tap. A moving edge or
            // receding shadow leaves several marks in the same footprint.
            let changed=marks(textureGather(3,history,interpolate_color,old-o))
                +marks(textureGather(3,history,interpolate_color,old+o))
                +marks(textureGather(3,history,interpolate_color,old+vec2f(o.x,-o.y)))
                +marks(textureGather(3,history,interpolate_color,old+vec2f(-o.x,o.y)));
            if changed>=select(2u,3u,still_edge)||(state>=FRESH&&!solid){hold=0.;}
            else if !still_edge&&!lasting{
                // A shadow with thin limbs never replaces a whole neighbourhood, so
                // nothing marks its rim. But a missed detail falls back to what is
                // there now on both sides, and a rim on one side only.
                // The bars of a grille have other bars there, and last instead.
                let side=inv*(1.+1./scale);
                let out=hist_y-clamp(hist_y,lo_y,hi_y);
                let per=1./max(1e-9,dot(out,out));
                var both=0.;
                for(var i=0;i<4;i++){
                    let to=side*array(vec2f(1.,0.),vec2f(0.,1.),vec2f(.71,.71),vec2f(.71,-.71))[i];
                    let one=rgb_to_ycocg(taa_tonemap(textureSampleLevel(history,interpolate_color,old+to,0.).rgb));
                    let two=rgb_to_ycocg(taa_tonemap(textureSampleLevel(history,interpolate_color,old-to,0.).rgb));
                    both=max(both,min(dot(hist_y-one,out),dot(hist_y-two,out))*per);
                }
                hold*=smoothstep(.6,.9,both);
            }
            // Gradual, or light that changes on a smooth wall shows where it passed the limit.
            hold=mix(held,hold,smoothstep(.002,.008,off_by));
        }
    }
    // A detail that this jitter phase missed is missing from the depth too. Where the
    // edge is still there and yet nothing here comes near the old colour, the light on
    // it has changed, and holding it would leave a lit outline behind a lamp.
    // The margin leaves room for a glint much thinner than the slat that carries it.
    let step_seen=shown_scale(max(hist_y.x,hi_y.x));
    let off=max(hit_lo-hist_y,hist_y-hit_hi)/step_seen;
    let span=(hit_hi-hit_lo)/step_seen;
    let relit=still_edge&&!moves&&world_hd>=min_d-near_gap&&max(off.x,max(off.y,off.z))>max(.04,2.*max(span.x,max(span.y,span.z)));
    if relit{hold=0.;}
    var k=mix(weight,max(weight,hold_target),hold)*(1.-var_disocc*.85);
    // Twice the jitter phases need a longer memory. In motion every sample gets
    // the same share, or thin details would follow each one that lands on the
    // pixel in turn. At rest those can count for more, which is sharper. Over a
    // pixel dot(offset,offset) averages 1/6, so the memory stays as long.
    if upscaling&&!stale&&!vm_case&&!moves&&!replaced&&!shifted&&reactive<.30&&mismatch<.35{
        let landing=1.+2.8*stable*(1./6.-dot(sub_off_in,sub_off_in));
        k=1.-(1.-max(k,.95-reactive))*landing;
    }
    // Where something moves past something else, one can hold copies of the
    // other. Forget those sooner. The camera moving past both leaves none, and
    // slow movement is left alone, because swaying grass would flicker.
    if upscaling&&mismatch>.25&&!vm_case{
        k*=1.-.08*smoothstep(.25,1.,min(mismatch,max(own,own_motion(far_uv))));
    }
    // The motion vector on a road follows the road, never a passing shadow.
    // Compare footprint means, which stay much steadier than a single jittered
    // tap. A coherent change at both the centre and the footprint is light
    // travelling over the surface. Depth edges keep their separate treatment.
    if !vm_case&&jittered{
        let delta=mean.x-previous_luma;
        let observed=(c_y.x-hist_y.x)*sign(delta);
        let signal=min(abs(delta)-.46*sigma.x,observed);
        let lighting=select(smoothstep(.016,.065,signal/step_seen),0.,edge||solid||moves);
        let outside=max(off.x,max(off.y,off.z));
        let changed_light=max(lighting,select(0.,smoothstep(.012,.055,outside),!solid&&(replaced||shifted)));
        // The nearest motion tap can belong to the other side of a silhouette.
        // It must not drag a moving sleeve or a spinning spoke onto the ground.
        let separates=smoothstep(.6,2.4,mismatch)*smoothstep(.2,1.4,own);
        let conflict=smoothstep(.014,.085,length(hist_y-c_y)/step_seen);
        let reject=max(changed_light,.84*separates*conflict);
        hold*=1.-reject;
        k=min(k,mix(1.,.115,reject));
    }
    // After a cut, average the frames there are instead of trusting the first.
    k=min(k,1.-f.motion_ctrl.w);
    // The same where something has uncovered a surface. Its first sample would
    // otherwise keep most of the weight, and its grain take long to settle.
    let young=state>=FRESH;
    if young{k=min(k,array(.5,.667,.8,.9)[state-FRESH]);}
    if k<=0.{return vec4f(cur_rgb,with_state(out_w,select(0u,LEFT,moves)));}
    let clipped_y=mix(clip_aabb(box_lo,box_hi,hist_y),hist_y,hold);

    var fresh=cur_rgb;
    if upscaling{
        // High-frequency specular firefly damping without clipping reactive effects.
        if reactive<.5{
            let cur_luma=luma(fresh);
            let nb_luma=around.luma/max(1.,around.count);
            let spike=smoothstep(3.,9.,cur_luma/max(nb_luma,.2))*smoothstep(2.,6.,cur_luma);
            if spike>1e-3{
                let cap_luma=mix(cur_luma,max(nb_luma*3.,2.),spike*.55*(1.-reactive*2.));
                fresh*=cap_luma/max(cur_luma,1e-4);
            }
        }
    }else{
        // Fractional-phase compensation at native scale.
        let phase=fract(uv*f.screen.xy-.5);
        let gain=phase*(1.-phase);
        let correction=(2.*current.rgb-around.cross_x)*gain.x+(2.*current.rgb-around.cross_y)*gain.y;
        let reach=min(current.rgb*.24+vec3f(.002),(around.cross_hi-around.cross_lo)*.22);
        let delta=clamp(correction*mix(.42,.45,moving),-reach,reach);
        let corrected=select(current.rgb,max(vec3f(0.),current.rgb+delta),!cut_history&&jittered);
        fresh=mix(corrected,current.rgb,stable*.94*(1.-k));
    }
    let fresh_y=rgb_to_ycocg(taa_tonemap(fresh));
    // A camera that travels moves the outline of a near thing across what lies
    // behind it. The sky stands still meanwhile, and an outline taken for a detail
    // that lasts would stay on it as lines. The motion on both sides tells them
    // apart. It has fewer digits the faster it is.
    let slides=mismatch>.05+.003*screen_motion;
    var next=select(0u,LEFT,moves||replaced||slides);
    // History that the clamp or the light has just changed is young again. It must not
    // be held as a detail, which is how thin shadows left specks.
    let cut=abs(clipped_y-hist_y)/step_seen;
    if parked&&!moves&&state<LEARNING&&(shifted||max(cut.x,max(cut.y,cut.z))>.06){next=FRESH+2u;}
    if young{
        // The third step stays for about 4 frames, and the last for about 8.
        let on=state<FRESH+2u||(f.counts.w&select(3u,7u,state==STATE))==0u;
        next=select(state,select(state+1u,next,state==STATE),on);
    }
    if !moves{
        // A check looks at the contrast in this frame alone, as old shade in the
        // history would confirm itself. A detail with a shape needs less contrast,
        // and the next frame that shows it can confirm it, as some phases miss it.
        // Where something has just uncovered it, it need not wait for a check either.
        let top=max(hi_y,max(hist_y,prev_hi));
        let shown=1./shown_scale(top.x);
        let here=(hi_y-lo_y)*shown;
        let whole=(top-min(lo_y,min(hist_y,prev_lo)))*shown;
        let since=f.counts.w%DETAIL_CHECK;
        let check=since==0u;
        var kept=select(0u,state,learnt);
        if max(whole.x,max(whole.y,whole.z))<.04{
            // Only when both are flat is it forgotten. At native scale few phases
            // miss a detail, so one that is still being learnt is gone at once.
            if check{kept=select(0u,LEARNING,lasting);}
            else if !lasting&&!upscaling{kept=0u;}
        }else if max(here.x,max(here.y,here.z))>select(select(.15,.25,upscaling),.07,solid){
            if learnt&&(check||solid){kept=LASTING;}
            else if !learnt&&(!young||state>FRESH)&&(check||(solid&&(young||since==1u))){kept=LEARNING;}
        }
        next=select(select(next,kept,kept>=LEARNING&&!slides),FRESH,relit);
    }
    // The outline of what is held is no detail of the world behind it.
    if vm_has_both&&next<FRESH{next=LEFT;}
    let resolved=taa_untonemap(ycocg_to_rgb(mix(fresh_y,clipped_y,k)));
    return vec4f(clamp(resolved,vec3f(0.),vec3f(65504.)),with_state(out_w,next));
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
// Three rows of three taps, whole steps apart, and two rows of two between them.
struct BloomTaps{wide:array<hp3,9>,near:array<hp3,4>}
fn bloom_step()->vec2f{return 1./vec2f((textureDimensions(image)+vec2u(1u))/vec2u(2u));}
fn bloom_wide(at:vec2f,i:u32)->vec2f{return at+vec2f(f32(i%3u)-1.,f32(i/3u)-1.)*bloom_step();}
fn bloom_near(at:vec2f,i:u32)->vec2f{return at+vec2f(f32(i&1u)-.5,f32(i>>1u)-.5)*bloom_step();}
fn bloom_bright(t:BloomTaps)->vec4f{
    let q0=bloom_threshold_color((t.near[0]+t.near[1]+t.near[2]+t.near[3])*hp(.25));
    let q1=bloom_threshold_color((t.wide[0]+t.wide[1]+t.wide[3]+t.wide[4])*hp(.25));
    let q2=bloom_threshold_color((t.wide[1]+t.wide[2]+t.wide[4]+t.wide[5])*hp(.25));
    let q3=bloom_threshold_color((t.wide[3]+t.wide[4]+t.wide[6]+t.wide[7])*hp(.25));
    let q4=bloom_threshold_color((t.wide[4]+t.wide[5]+t.wide[7]+t.wide[8])*hp(.25));
    let w0=bloom_karis_weight(q0)*hp(.5);
    let w1=bloom_karis_weight(q1)*hp(.125);
    let w2=bloom_karis_weight(q2)*hp(.125);
    let w3=bloom_karis_weight(q3)*hp(.125);
    let w4=bloom_karis_weight(q4)*hp(.125);
    return vec4f(vec3f((q0*w0+q1*w1+q2*w2+q3*w3+q4*w4)/max(hp(1e-4),w0+w1+w2+w3+w4)),1.);
}
@fragment fn bloom_prefilter(v:Quad)->@location(0) vec4f{
    let at=(floor(v.pos.xy)+.5)*bloom_step();
    var t:BloomTaps;
    for(var i=0u;i<9u;i++){t.wide[i]=bloom_source(bloom_wide(at,i));}
    for(var i=0u;i<4u;i++){t.near[i]=bloom_source(bloom_near(at,i));}
    return bloom_bright(t);
}
// The same of the picture before this one, `image`, moved to where things are now, with
// the particles that lay over it, unless there were none. See bloom.rs.
fn bloom_over(uv:vec2f,bare:bool)->hp3{
    let light=max(source(uv),vec3f(0.));
    if bare{return hp3(min(light,vec3f(1024.)));}
    let layer=textureSampleLevel(particle_layer,interpolate_color,uv,0.);
    return hp3(min(light*layer.w+layer.rgb,vec3f(1024.)));
}
@fragment fn bloom_before(v:Quad)->@location(0) vec4f{
    // Motion runs from this frame's jittered position to the last one's.
    let here=(floor(v.pos.xy)+.5)*bloom_step()+f.lens.yz*vec2f(.5,-.5);
    let texel=clamp(vec2i(here*f.screen.xy),vec2i(0),vec2i(f.screen.xy)-1);
    let at=here-textureLoad(vectors,texel,0).xy-f.aux.zw*vec2f(.5,-.5);
    let bare=textureDimensions(particle_layer).x==1u;
    var t:BloomTaps;
    for(var i=0u;i<9u;i++){t.wide[i]=bloom_over(bloom_wide(at,i),bare);}
    for(var i=0u;i<4u;i++){t.near[i]=bloom_over(bloom_near(at,i),bare);}
    return bloom_bright(t);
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
    // Constant-hue analytical Rec.709 gamut boundary projection toward neutral (y_ts).
    let mn=min(out_raw.r,min(out_raw.g,out_raw.b));
    let mx=max(out_raw.r,max(out_raw.g,out_raw.b));
    var t_scale=1.;
    if mn<0.&&y_ts>0.{t_scale=min(t_scale,y_ts/max(y_ts-mn,1e-6));}
    if mx>peak&&y_ts<peak{t_scale=min(t_scale,(peak-y_ts)/max(mx-y_ts,1e-6));}
    return clamp(vec3f(y_ts)+(out_raw-vec3f(y_ts))*t_scale,vec3f(0.),vec3f(peak));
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
        mapped=sat3((v*(2.51*v+.03))/(v*(2.43*v+.59)+.14));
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
    if contrast!=1.{mapped=(mapped-.18)*contrast+.18;}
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
        let e=max(v-vec3f(.48),vec3f(0.));
        let t=e/(e+.5*headroom);
        mapped=min((v*(2.51*v+.03))/(v*(2.43*v+.59)+.14),vec3f(1.))+(headroom-1.)*t*t;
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
    if contrast!=1.{mapped=(mapped-.18)*contrast+.18;}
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
    let center=textureSampleLevel(image,interpolate_color,uv,0.);
    let img_max=vec2i(textureDimensions(image))-vec2i(1);
    let center_w=textureLoad(image,clamp(vec2i(v.pos.xy),vec2i(0),img_max),0).w;
    let shutter=f.motion_ctrl.x;
    let max_r=f.motion_ctrl.y;
    if shutter<=.001||max_r<.5{return vec4f(center.rgb,center_w);}
    let td=vec2i(textureDimensions(vel_tiles));
    let tile_xy=clamp(vec2i(v.pos.xy)/16,vec2i(0),td-1);
    let tile_v=textureLoad(vel_tiles,tile_xy,0).xy;
    let tile_len=length(tile_v);
    let center_v=clamp_vel_px(textureSampleLevel(vectors,interpolate_color,uv,0.).xy*(.5*shutter)*f.screen.zw,max_r);
    let center_len=length(center_v);
    if tile_len<.5&&center_len<.5{return vec4f(center.rgb,center_w);}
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
        let sy_w=textureLoad(image,clamp(vec2i(tc*f.screen.zw),vec2i(0),img_max),0).w;
        let vy=clamp_vel_px(textureSampleLevel(vectors,interpolate_color,tc,0.).xy*(.5*shutter)*f.screen.zw,max_r);
        let speed_y=length(vy);
        let fg=mb_soft_depth(sy_w,center_w);
        let bg=mb_soft_depth(center_w,sy_w);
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
        return vec4f(max(vec3f(0.),mix(center.rgb,fg_rgb,cov)),center_w);
    }
    let w_center=1./max(.5,center_len);
    let total=bg_sum+center.rgb*w_center;
    let norm=bg_w+w_center;
    return vec4f(max(vec3f(0.),total/max(1e-5,norm)),center_w);
}
// Half-resolution DoF prefilter: Karis-weighted HDR color + signed CoC (neg=near, pos=far).
// Viewmodel pixels (negative distance tag) produce zero CoC so held equipment
// never emits near-field bokeh blur onto the world or itself.
@fragment fn dof_prefilter(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    let px=.5/f.screen.zw;
    let s0=textureSampleLevel(image,interpolate_color,uv+vec2f(-px.x,-px.y),0.);
    let s1=textureSampleLevel(image,interpolate_color,uv+vec2f(px.x,-px.y),0.);
    let s2=textureSampleLevel(image,interpolate_color,uv+vec2f(-px.x,px.y),0.);
    let s3=textureSampleLevel(image,interpolate_color,uv+vec2f(px.x,px.y),0.);
    let dim=vec2i(textureDimensions(image))-vec2i(1);
    let b=vec2i(v.pos.xy)*2;
    let d0=textureLoad(image,clamp(b,vec2i(0),dim),0).w;
    let d1=textureLoad(image,clamp(b+vec2i(1,0),vec2i(0),dim),0).w;
    let d2=textureLoad(image,clamp(b+vec2i(0,1),vec2i(0),dim),0).w;
    let d3=textureLoad(image,clamp(b+vec2i(1,1),vec2i(0),dim),0).w;
    let c0=select(signed_confusion(axial_depth(uv+vec2f(-px.x,-px.y),s0.w)),0.,d0<0.);
    let c1=select(signed_confusion(axial_depth(uv+vec2f(px.x,-px.y),s1.w)),0.,d1<0.);
    let c2=select(signed_confusion(axial_depth(uv+vec2f(-px.x,px.y),s2.w)),0.,d2<0.);
    let c3=select(signed_confusion(axial_depth(uv+vec2f(px.x,px.y),s3.w)),0.,d3<0.);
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
    let grain=(hash2(pos)-.5)*(f.display[4].x/255.);
    return vec4f(grained(display_rgb(hdr*auto_gain(),r),grain),1.);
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
    let img_dim=textureDimensions(image);
    let raw_w=textureLoad(image,clamp(vec2i(uv*vec2f(img_dim)),vec2i(0),vec2i(img_dim)-vec2i(1)),0).w;
    var c=pixel.rgb;
    if opt.x>0.{c=sample_chromatic_hdr(uv,opt.x);}
    let sharp=sharpened(uv,c);
    let px=1./f.screen.zw;
    let distance_to_focus=distance(f.eye.xyz,f.view.xyz);
    let blur=f.aux.x*smoothstep(.36,1.82,abs(pixel.w-distance_to_focus)/max(.1,distance_to_focus));
    var focused=sharp;
    // Viewmodel pixels carry a negative distance tag and stay sharp even when
    // the world camera focuses far away with shallow depth of field.
    if raw_w>=0.{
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
