// Shadow and irradiance queries are shared by the opaque pass and the probe updater.
@group(0) @binding(1) var oe_shadow_a:texture_depth_2d;
@group(0) @binding(2) var oe_shadow_b:texture_depth_2d;
@group(0) @binding(3) var oe_shadow_compare:sampler_comparison;
struct Probe {
   // The W components hold the red, green and blue coefficients of Z.
   // Eight vectors per record. All coefficients and moments stay FP32.
   radiance:vec4f, x:vec4f, y:vec4f,
   pos:vec4f, // xyz after relocation, validity
   plus:vec4f, minus:vec4f, plus2:vec4f, minus2:vec4f,
}
@group(0) @binding(6) var<storage,read> field:array<Probe>;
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
   return max(vec3f(0.),p.radiance.xyz+n.x*p.x.xyz+n.y*p.y.xyz+n.z*vec3f(p.radiance.w,p.x.w,p.y.w));
}
fn probe_visibility(probe:Probe,v:vec3f,dst:f32)->f32{
    let axis=v*v;
    let mu=dot(axis,select(probe.minus.xyz,probe.plus.xyz,v>=vec3f(0.)));
    // On the near side of the visibility mean the upper bound is one,
    // independent of the second moment. Open cells are the common case.
    let offset=dst-mu-.051;
    if offset<=0.{return 1.;}
    let second=dot(axis,select(probe.minus2.xyz,probe.plus2.xyz,v>=vec3f(0.)));
    let variance=abs(second-mu*mu)+.012;
    let weight=variance/(variance+offset*offset);
    return weight*weight*weight;
}
fn observed(probe:Probe,delta:vec3f)->f32{
    let dst=length(delta);
    return probe_visibility(probe,delta/max(.0001,dst),dst);
}
fn irradiance_tap(biased:vec3f,n:vec3f,probe:Probe,spatial:f32)->vec4f{
    let d=biased-probe.pos.xyz;
    let dd=dot(d,d);
    let inv=inverseSqrt(max(1e-8,dd));
    let direction=d*inv;
    let facing=sq(max(.0,.5-.5*dot(direction,n)))+.043;
    // In the epsilon region dst stays below the minimum visibility bias.
    let visibility=max(.00032,probe_visibility(probe,direction,dd*inv));
    let weight=spatial*probe.pos.w*facing*visibility;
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
