// Opaque HDR inputs are never bound as attachments in the water and compositing pass.
@group(0) @binding(1) var image:texture_2d<f32>;
@group(0) @binding(2) var vectors:texture_2d<f32>;
@group(0) @binding(3) var depth_map:texture_depth_2d;
@group(0) @binding(4) var interpolate_color:sampler;
@group(0) @binding(5) var history:texture_2d<f32>;
@group(0) @binding(6) var bloom:texture_2d<f32>;

fn source(uv:vec2f)->vec3f{return textureSampleLevel(image,interpolate_color,uv,0.).rgb;}
fn z_at(uv:vec2f)->f32{
    let p=vec2i(clamp(uv*f.screen.xy,vec2f(0.),f.screen.xy-1.));
    return textureLoad(depth_map,p,0);
}
fn reflected(p:vec3f,dir:vec3f,sky:vec3f,limit:i32)->vec3f{
   let film=f.aux.x<0.;
   var offset=select(.18,.09,film);
   let steps=select(limit,limit*3,film);
   for(var i=0;i<steps;i++){
       let pos=p+dir*offset;
       let u=f.clip*vec4f(pos,1.);
       let v=uv_for(u);
       if u.w<=.0||any(abs(v-.5)>vec2f(.499)){break;}
       let z=z_at(v);
       var gap=(u.z/u.w-z)*u.w*u.w/.07;
       if film_depth_override(){
          if u.w<f.optics.y||u.w>f.optics.z{break;}
          gap=u.w-film_axial(z);
          if z>=1.{gap=-1.;}
       }
       if gap>=.0&&gap<.143+offset*.21{
          let fade=sat((.5-max(abs(v.x-.5),abs(v.y-.5)))*8.);
          return mix(sky,source(v),fade*.91);
       }
       offset=select(offset*1.37+.146,offset*1.112+.064,film);
   }
   return sky;
}
fn water(p:vec3f,dir:vec3f,surface_p:vec3f,under:vec3f,uv:vec2f)->vec3f{
   let t=f.eye.w;
   let q=surface_p.xz;
   let foam_field=noise(q*1.17+vec2f(-.23,t*.42));
   let a=noise(q*.834+vec2f(.083*t,-.56*t));
   let b=noise(q*vec2f(1.56,5.28)+vec2f(-.33*t,t*.65));
   let n=normalize(vec3f((a-.5)*.22,1.,(b-.5)*.51));
   let r=reflect(dir,n);
   let bright=pow(sat(dot(f.sun.xyz,r)),356.);
   let spec=reflected(surface_p+n*.023,r,sky_light(r),select(16,7,f.settings.x!=0u));
   let water_depth=max(.0,surface_p.y-p.y);
   let shallow=exp(-water_depth*2.62);
   let fresnel=.052+.76*pow(1.-sat(dot(-dir,n)),3.);
   let wave=sat(1.-water_depth*3.26+.193*foam_field)*smoothstep(.363,.768,b);
   let deep=select(f.lake.rgb,vec3f(.026,.073,.064),f.land.w>.5);
   let shoal=select(f.lake.rgb*1.78+vec3f(.078,.089,.052),vec3f(.123,.182,.134),f.land.w>.5);
   let color=mix(deep,shoal,shallow+.071*a);
   let refraction=mix(under,source(uv+n.xz*.038),.58);
   let body=mix(color,refraction,.52*shallow);
   let sky=mix(body,spec,fresnel)+sunlight()*cloud_shadow(surface_p)*bright+wave*sky_factor()*vec3f(.193,.237,.183);
   return atmosphere(surface_p,sky,dir,distance(surface_p,f.eye.xyz));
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
          c*=contact(uv,d,z);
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
      if d<112.{c*=contact(uv,d,z);}
      if data.w>.16&&d<41. {
         let px=1./f.screen.xy;
         let dx=uv+vec2f(px.x,0.);let dy=uv+vec2f(0.,px.y);
         let n=normalize(cross(point(dy,z_at(dy))-p,point(dx,z_at(dx))-p));
         let r=reflect(ray,n);
         c=mix(c,reflected(p+n*.052,r,c,select(9,5,f.settings.x!=0u)),data.w*.4);
      }
   }
   let shaft_mu=dot(ray,f.sun.xyz);
   if shaft_mu>.42{c+=shafts(uv)*smoothstep(.42,.65,shaft_mu);}
   if f.air_counts.x>0u {
      if f.air_counts.w!=0u{c=resolve_medium(c,uv,air_limit);}
      else{c=integrate_air(c,ray,air_limit,v.pos.xy);}
   }
   if f.storm.y>0. {
      let apparent=.23+.77*sat(1.-exp(-.018*air_limit));
      c+=vec3f(.41,.69,1.31)*(f.storm.y*apparent);
   }
   return vec4f(max(vec3f(0.),c),select(d,air_limit,air_limit>.0&&hydro_enabled()));
}
fn history_bounds(c:vec4f,uv:vec2f)->mat3x4f{
   let px=1./f.screen.xy;
   let a=textureSampleLevel(image,interpolate_color,uv+vec2f(px.x,0.),0.);
   let b=textureSampleLevel(image,interpolate_color,uv-vec2f(px.x,0.),0.);
   let e=textureSampleLevel(image,interpolate_color,uv+vec2f(0.,px.y),0.);
   let h=textureSampleLevel(image,interpolate_color,uv-vec2f(0.,px.y),0.);
   let lo=min(c,min(min(a,b),min(e,h)));let hi=max(c,max(max(a,b),max(e,h)));
   // Correct some of the bilinear reconstruction blur at fractional
   // texel phases. Keep the edge sign and constrain the compensation
   // to the actual local contrast, including thin geometry.
   let phase=fract(uv*f.screen.xy-.5);
   let gain=phase*(1.-phase);
   let correction=(2.*c-a-b)*gain.x+(2.*c-e-h)*gain.y;
   return mat3x4f(lo,hi,correction);
}
@fragment fn temporal(v:Quad)->@location(0) vec4f{
    let uv=v.uv+f.lens.yz*vec2f(.5,-.5);
    let current=textureSampleLevel(image,interpolate_color,uv,0.);
    let movement=textureSampleLevel(vectors,interpolate_color,uv,0.);
    let old=uv-movement.xy-f.aux.zw*vec2f(.5,-.5);
    let content=textureSampleLevel(history,interpolate_color,old,0.);
    let bounds=history_bounds(current,uv);
    let lo=bounds[0];let hi=bounds[1];

    let screen_motion=length((old-v.uv)*f.screen.xy);
    let tolerance=max(.32,current.w*.046);
    let stale=abs(current.w-content.w)>tolerance;
    // Geometry thinner than one pixel can alternate between two real
    // surfaces across jitter phases. Keep only history supported by the
    // current footprint, and only while the projection is nearly still.
    let edge=hi.w-lo.w>tolerance;
    // At rest the four bilinear taps can all miss the source depth of a
    // thin edge at a previous jitter phase. Expand only by the local span.
    // On a moving edge keep the original rejection threshold.
    let margin=tolerance+(hi.w-lo.w)*.7*(1.-smoothstep(.012,.32,screen_motion));
    let support=content.w>=lo.w-margin&&content.w<=hi.w+margin;
    let adjacent=select(0.,1.-smoothstep(.25,1.45,screen_motion),edge&&support&&any(f.lens.yz!=vec2f(0.)));
    let base=(.883-movement.z*.57)*(.394+.606*exp(-.083*screen_motion));
    // Reduce shimmer in a stationary footprint without prolonging the
    // history of high-reactivity, transparent or moving surfaces.
    let stable=select(0.,(1.-smoothstep(.012,.3,screen_motion))*
        (1.-smoothstep(.62,.91,movement.z)),any(f.lens.yz!=vec2f(0.)));
    let still=stable*(1.-saturate(movement.z));
    let relaxed=.006+still*(.003+.06*(hi.rgb-lo.rgb));
    let filtered=clamp(content.rgb,lo.rgb-relaxed,hi.rgb+relaxed);
    let weight=mix(select(mix(base,.87,stable),0.,stale),mix(.91-.14*movement.z,.842,stable),adjacent);
    let k=select(weight,0.,any(abs(old-.5)>vec2f(.5))||f.settings.y>0u);
    let moving=smoothstep(.05,1.7,screen_motion);
    let reach=min(current.rgb*.30+.003,(hi.rgb-lo.rgb)*.28);
    let delta=clamp(bounds[2].rgb*mix(.66,1.15,moving),-reach,reach);
    let corrected=select(current.rgb,max(vec3f(0.),current.rgb+delta),
        f.settings.y==0u&&any(f.lens.yz!=vec2f(0.)));
    // Leave rejected samples almost unsharpened near a stationary edge.
    let fresh=mix(corrected,current.rgb,stable*.94*(1.-k));
    return vec4f(mix(fresh,filtered,k),current.w);
}
@fragment fn prefilter(v:Quad)->@location(0) vec4f{
    let uv=v.uv;
    let px=1.43/f.screen.zw;
    let c=.25*(source(uv+px)+source(uv-px)+source(uv+vec2f(px.x,-px.y))+source(uv+vec2f(-px.x,px.y)));
    return vec4f(c*sat((luma(c)-f.display[3].w)*.883),1.);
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

// Approximate a circular aperture with a concentric spiral. A closer
// sample can obscure the focus plane only within its own blur radius.
fn lens_gather(uv:vec2f,pixel:vec4f,sharp:vec3f)->vec3f{
    let depth=axial_depth(uv,pixel.w);
    let radius=confusion_radius(depth);
    if radius<.38{return sharp;}
    let n=select(18u,10u,f.settings.x!=0u);
    let step=1./f.screen.zw;
    var sum=pixel.rgb;
    var weight=1.;
    for(var i=0u;i<n;i++){
        let phase=f32(i)*2.399963;
        let dist=radius*sqrt((f32(i)+.5)/f32(n));
        let tc=uv+dist*vec2f(cos(phase),sin(phase))*step;
        let sample=textureSampleLevel(image,interpolate_color,tc,0.);
        let z=axial_depth(tc,sample.w);
        var w=1.;
        if z<depth*.98{
            w=smoothstep(dist-.8,dist+.8,confusion_radius(z));
        }
        sum+=sample.rgb*w;
        weight+=w;
    }
    return mix(sharp,sum/weight,smoothstep(.38,1.5,radius));
}
fn transfer(c:vec3f)->vec3f{
    if f.grid_params.w>.5{return c;}
    return select(12.92*c,1.055*pow(c,vec3f(1./2.4))-.055,c>vec3f(.0031308));
}
fn soft_bloom(uv:vec2f)->vec3f{
    let px=1./vec2f(textureDimensions(bloom));
    var c=textureSampleLevel(bloom,interpolate_color,uv,0.).rgb*.24;
    for(var i=0;i<8;i++){
      let a=f32(i)*2.399963;
      c+=textureSampleLevel(bloom,interpolate_color,uv+vec2f(cos(a),sin(a))*px*(1.2+f32(i)*.51),0.).rgb*.095;
    }
    return c;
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
       focused=lens_gather(uv,pixel,sharp);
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
    let r=dot(uv-.5,uv-.5);
    let grain=(hash2(v.pos.xy)-.5)*(f.display[4].x/255.);
    let color=transfer(display_rgb(hdr,r))+grain;
    return vec4f(color,1.);
}
fn sat3(c:vec3f)->vec3f{return clamp(c,vec3f(0.),vec3f(1.));}
