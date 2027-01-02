// A ray that is followed across the picture to what a mirror shows: the floor and the water share it. The
// shader it is joined to says what the picture holds there (`source`) and how deep (`z_at`).
//
// Where the first step lies. The steps are wide, so where a ray starts decides what it meets. The start takes
// every place within the first step, and another one in each picture: then everything along the ray is met equally
// often, and the temporal filter shows the mean. A start that stays keeps its pattern of hits and misses as dots.
fn reflected_start(px_pos:vec2f,film:bool)->f32{
   let turn=f32(f.counts.w&63u)*.6180339887;
   let place=select(.5,fract(52.9829189*fract(dot(px_pos,vec2f(.06711056,.00583715)))+turn),any(f.lens.yz!=vec2f(0.)));
   let nearest=select(.054,.027,film);
   return mix(nearest,reflected_next(nearest,film),place);
}
fn reflected_next(offset:f32,film:bool)->f32{return select(offset*1.26+.115,offset*1.11+.055,film);}
// The light at a hit. Beside an edge the mean of four pixels holds both of its sides, and a lamp would shine out of
// the wall behind it. There the pixel that was hit counts alone.
fn reflected_light(uv:vec2f,depth:f32,thick:f32)->vec3f{
   let size=f.screen.xy;
   let own=floor(uv*size)+.5;
   let beside=own+select(vec2f(-1.),vec2f(1.),uv*size>=own);
   let a=camera_axial(z_at(vec2f(beside.x,own.y)/size));
   let b=camera_axial(z_at(vec2f(own.x,beside.y)/size));
   let c=camera_axial(z_at(beside/size));
   let edge=max(abs(a-depth),max(abs(b-depth),abs(c-depth)))>thick;
   return source(select(uv,own/size,edge));
}
// Binary-refined screen-space reflection march returning (hitRgb, confidence). Each step asks `camera_axial` how deep
// the picture lies. With the parts of its formula worked out before the loop, a browser on Windows took a quarter more
// time for the whole water.
fn reflected_hit(p:vec3f,dir:vec3f,limit:i32,px_pos:vec2f)->vec4f{
   let film=f.aux.x<0.;
   var prev_off=0.;
   var offset=reflected_start(px_pos,film);
   let steps=select(limit,limit*2,film);
   let near_z=camera_near();let far_z=camera_far();
   let min_w=max(.12,near_z);
   let clip_p=f.clip*vec4f(p,1.);
   let clip_dir=f.clip*vec4f(dir,0.);
   for(var i=0;i<steps;i++){
       let u=clip_p+clip_dir*offset;
       let v=uv_for(u);
       if u.w<=min_w||u.w>far_z||any(abs(v-.5)>vec2f(.499)){break;}
       let z=z_at(v);
       if z>0.{
           let gap=u.w-camera_axial(z);
           let thick=.145+offset*.21;
           if gap>=.0&&gap<thick{
              // 4-step binary refinement pins the exact depth crossing without banding.
              var lo=prev_off;var hi=offset;var hit_uv=v;var best_gap=gap;var hit_w=u.w;
              for(var b=0;b<4;b++){
                  let mid=.5*(lo+hi);
                  let mu=clip_p+clip_dir*mid;
                  if mu.w<=min_w{lo=mid;continue;}
                  let mv=uv_for(mu);
                  let mz=z_at(mv);
                  let mg=mu.w-camera_axial(mz);
                  if mz>0.&&mg>=.0{hi=mid;hit_uv=mv;best_gap=mg;hit_w=mu.w;}else{lo=mid;}
              }
              let edge_fade=sat((.5-max(abs(hit_uv.x-.5),abs(hit_uv.y-.5)))*9.);
              let thick_fade=1.-smoothstep(thick*.60,thick,best_gap);
              return vec4f(reflected_light(hit_uv,hit_w-best_gap,thick),edge_fade*thick_fade*.94);
           }
       }
       prev_off=offset;
       offset=reflected_next(offset,film);
   }
   return vec4f(0.);
}
