// Shadow and irradiance queries are shared by the opaque pass and the probe updater.
@group(0) @binding(1) var oe_shadow_a:texture_depth_2d;
@group(0) @binding(2) var oe_shadow_b:texture_depth_2d;
@group(0) @binding(3) var oe_shadow_compare:sampler_comparison;
struct Probe {
   // Exact FP32 world position in .xyz; .w bit-packs:
   // bit 0 = valid, bits 1..15 = ray count, bits 16..31 = age frames.
   // Remaining 48 bytes pack 12 SH irradiance + 12 visibility floats as FP16
   // so every probe fits in one 64-byte GPU cache line (2x lower bandwidth).
   pos:vec4u,
   sh0:vec4u, // rad.xy, rad.zw, x.xy, x.zw
   sh1:vec4u, // y.xy, y.zw, plus.xy, (plus.z, minus.x)
   vis:vec4u, // minus.yz, plus2.xy, (plus2.z, minus2.x), minus2.yz
}
@group(0) @binding(6) var<storage,read> field:array<Probe>;
fn probe_pos(p:Probe)->vec3f{
   return vec3f(bitcast<f32>(p.pos.x),bitcast<f32>(p.pos.y),bitcast<f32>(p.pos.z));
}
fn probe_valid(p:Probe)->f32{return f32(p.pos.w&1u);}
fn probe_pack_pos(pos:vec3f,valid:f32,rays:u32,age:u32)->vec4u{
   let packed=select(0u,1u,valid>.5)|((rays&0x7FFFu)<<1u)|(min(age,65535u)<<16u);
   return vec4u(bitcast<u32>(pos.x),bitcast<u32>(pos.y),bitcast<u32>(pos.z),packed);
}
struct Incident{
    wi:vec3f, radiance:vec3f, cosine:f32,
}
fn local_light(index:u32,p:vec3f,n:vec3f,gn:vec3f)->Incident{
    let light=lights[index];
    var result:Incident;
    let d=light.pos_radius.xyz-p;let dd=dot(d,d);
    if dd>=sq(light.pos_radius.w)||dot(d,n)<=0.||dd<.000001{return result;}
    let wi=d*inverseSqrt(dd);
    let flux=source_power(light,wi,dd);
    if all(flux<=vec3f(0.)){return result;}
    let transmittance=local_visibility(index,light,p,gn);
    if transmittance<=0.{return result;}
    return Incident(wi,flux*transmittance,sat(dot(wi,n)));
}
fn lamps(p:vec3f,n:vec3f)->vec3f{
   if f.counts.z==0u{return vec3f(0.);}
   var total=vec3f(0.);
   let tile=light_tile(p);
   for(var i=0u;i<8u;i++){
      let key=tile_index(tile,i);
      if key==0u{break;}
      let sample=local_light(key-1u,p,n,n);
      total+=sample.radiance*sample.cosine;
   }
   return total;
}
fn umbra(p:vec3f,n:vec3f,wide:bool)->f32{
   return oe_cascade_visibility(p,n,f.sun.xyz,wide&&f.settings.x==0u,f.sun_near,f.sun_far,f.grade.zw);
}
fn grid_offset(coord:vec3i,dims:vec4u)->u32{
   let c=vec3u(coord);
   return c.x+dims.x*(c.z+c.y*dims.z);
}
fn grid_coord(index:u32,dims:vec4u)->vec3f{
   return vec3f(vec3u(index%dims.x,index/(dims.x*dims.z),(index/dims.x)%dims.z));
}
fn grid_spacing(level:u32)->vec3f{
   let d=select(f.grid0.w,f.grid1.w,level>0u);
   return vec3f(d,f.grid_params[level],d);
}
fn grid_dir(p:Probe,n:vec3f)->vec3f{
   let r0=unpack2x16float(p.sh0.x);let r1=unpack2x16float(p.sh0.y);
   let x0=unpack2x16float(p.sh0.z);let x1=unpack2x16float(p.sh0.w);
   let y0=unpack2x16float(p.sh1.x);let y1=unpack2x16float(p.sh1.y);
   return max(vec3f(0.),vec3f(r0,r1.x)+n.x*vec3f(x0,x1.x)+n.y*vec3f(y0,y1.x)+n.z*vec3f(r1.y,x1.y,y1.y));
}
fn probe_visibility(probe:Probe,v:vec3f,dst:f32)->f32{
    let axis=v*v;
    let p_xy=unpack2x16float(probe.sh1.z);
    let pm=unpack2x16float(probe.sh1.w);
    let m_yz=unpack2x16float(probe.vis.x);
    let plus=vec3f(p_xy,pm.x);
    let minus=vec3f(pm.y,m_yz);
    let mu=dot(axis,select(minus,plus,v>=vec3f(0.)));
    // On the near side of the visibility mean the upper bound is one,
    // independent of the second moment. Open cells are the common case.
    let offset=dst-mu-.046;
    if offset<=0.{return 1.;}
    let p2_xy=unpack2x16float(probe.vis.y);
    let pm2=unpack2x16float(probe.vis.z);
    let m2_yz=unpack2x16float(probe.vis.w);
    let second=dot(axis,select(vec3f(pm2.y,m2_yz),vec3f(p2_xy,pm2.x),v>=vec3f(0.)));
    let variance=abs(second-mu*mu)+.012;
    let weight=variance/(variance+offset*offset);
    return weight*weight*weight;
}
fn observed(probe:Probe,delta:vec3f)->f32{
    let dst=length(delta);
    return probe_visibility(probe,delta/max(.0001,dst),dst);
}
fn irradiance_tap(biased:vec3f,n:vec3f,probe:Probe,spatial:f32)->vec4f{
    let valid=probe_valid(probe);
    if valid<=0.||spatial<=0.{return vec4f(0.);}
    let d=biased-probe_pos(probe);
    let dd=dot(d,d);
    let inv=inverseSqrt(max(1e-8,dd));
    let direction=d*inv;
    let facing=sq(max(.0,.5-.5*dot(direction,n)))+.032;
    // In the epsilon region dst stays below the minimum visibility bias.
    let visibility=max(.00032,probe_visibility(probe,direction,dd*inv));
    let weight=spatial*valid*facing*visibility;
    return vec4f(grid_dir(probe,n)*weight,weight);
}
fn grid_gather(p:vec3f,n:vec3f,level:u32)->vec4f{
   let dims=select(f.dims0,f.dims1,level==1u);
   let origin=select(f.grid0,f.grid1,level==1u);
   let spacing=grid_spacing(level);
   let bias=n*min(.179,.118*spacing.x);
   let u=(p+bias-origin.xyz)/spacing;
   let limit=vec3f(dims.xyz)-1.;
   let b=clamp(u,vec3f(0.),limit-.001);
   let low=vec3i(floor(b));let w=fract(b);
   let base=grid_offset(low,dims)+select(0u,f.dims0.w,level==1u);
   let row=dims.x*dims.z;
   var total=vec4f(0.);
   // Each X pair shares row and plane weights. Read each probe at its
   // tap so both records need not stay live at the same time.
   for(var j=0u;j<4u;j++){
      let k=(vec2u(j)&vec2u(1u,2u))!=vec2u(0u);
      let id=base+select(0u,row,k.x)+select(0u,dims.x,k.y);
      let t=select(1.-w.yz,w.yz,k);
      let spatial=t.x*t.y;
      total+=irradiance_tap(p+bias,n,field[id],spatial*(1.-w.x));
      total+=irradiance_tap(p+bias,n,field[id+1u],spatial*w.x);
   }
   return vec4f(total.xyz/max(.0001,total.w),total.w);
}
fn indirect(p:vec3f,n:vec3f)->vec3f{
    if f.settings.w==3u{return vec3f(0.);}
    let s=(p-f.grid1.xyz)/grid_spacing(1u);
    let margin=min(s,vec3f(f.dims1.xyz)-1.-s);
    let blend=sat(min(margin.x,min(margin.z,margin.y+.95)));
    // Keep a single coherent eight-neighbour loop on either side of
    // the border. Only the transition and invalid fine cells read both.
    let fine=blend>.001;
    let detail=grid_gather(p,n,select(0u,1u,fine));
    // The fast path must agree with the blend at the confidence
    // threshold. At .0001 the fine field still has only 10% weight.
    if !fine||(blend>.999&&detail.w>=.001){return detail.xyz;}
    let coarse=grid_gather(p,n,0u).xyz;
    return mix(coarse,detail.xyz,blend*sat(detail.w*1000.));
}
