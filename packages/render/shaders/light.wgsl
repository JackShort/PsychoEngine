// Shadow and irradiance queries are shared by the opaque pass and the probe updater.
@group(0) @binding(1) var oe_shadow_a:texture_depth_2d;
@group(0) @binding(2) var oe_shadow_b:texture_depth_2d;
@group(0) @binding(3) var oe_shadow_compare:sampler_comparison;
@group(0) @binding(37) var sun_distant:texture_depth_2d_array;
// The near and far cascades as layers 0 and 1 (sun_pair.rs). Plugins read
// them as oe_shadow_a and oe_shadow_b, which native passes leave unbound.
@group(0) @binding(39) var sun_pair:texture_depth_2d_array;
const SHADE_MEGA_LIGHTS:u32=1u<<28u;
const LAMP_ALLOW_MEGA:u32=64u;
/*OE_VSM_BINDINGS*/
struct Probe {
   // Exact FP32 world position in .xyz; .w bit-packs:
   // bit 0 = valid, bits 1..4 = how much of it has faded (see probe_there),
   // bits 5..31 = its balance (see probe_balance). What the rays wrote is packed
   // a little differently until glide_probes in probe_carry.wgsl hands it on.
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
// How much a probe of the live grids counts, from its last word: 1, or less while it fades
// (glide_probes in probe_carry.wgsl).
fn probe_there(w:u32)->f32{return f32(w&1u)*(1.-f32((w>>1u)&15u)*(1./15.));}
// How much more of a probe's light comes along each axis, from either end, than
// across it: the mean of 2|d|-1 over its light, from the directions `d`. From -1
// to 1, and 0 where light comes from everywhere alike. With the mean and the
// linear terms it tells the light of a floor, a ceiling and a wall along the axes
// exactly, however narrow the beam: light from the side such a surface faces adds
// what it should, and light from behind it adds nothing. With the mean and the
// linear terms alone, light from behind would take some of the rest away, and a
// lamp close to the floor would darken the floor around it.
fn probe_balance(w:u32)->vec3f{
   return vec3f(bitcast<vec3i>(vec3u(w<<18u,w<<9u,w))>>vec3u(23u))*(1./255.);
}
// The light of a probe, or of several, on its way to a surface: what each axis adds, and the
// even part with what the balance adds for one that faces `n` and for one that faces `r`.
struct ProbeLight{n:vec3f,r:vec3f,x:vec3f,y:vec3f,z:vec3f}
// Adds a share `w` of a probe. Shorter `n` and `r` get less of all but the mean. Their squares
// are not handed in: numbers kept over a loop cost the forward pass more than working them out.
fn add_probe(sum:ptr<function,ProbeLight>,pos_w:u32,sh0:vec4u,sh1_xy:vec2u,n:vec3f,r:vec3f,w:f32){
   let r0=unpack2x16float(sh0.x);let r1=unpack2x16float(sh0.y);
   let x0=unpack2x16float(sh0.z);let x1=unpack2x16float(sh0.w);
   let y0=unpack2x16float(sh1_xy.x);let y1=unpack2x16float(sh1_xy.y);
   let mean=vec3f(r0,r1.x)*w;
   let balance=probe_balance(pos_w);
   (*sum).n+=mean*(1.+dot(balance*n,n));
   (*sum).r+=mean*(1.+dot(balance*r,r));
   (*sum).x+=vec3f(x0,x1.x)*w;
   (*sum).y+=vec3f(y0,y1.x)*w;
   (*sum).z+=vec3f(r1.y,x1.y,y1.y)*w;
}
// Light on a surface facing `n`, where `even` is the part of `sum` for that direction. Light
// adds up, so the probes around a point count together, and all this is needed only once.
//
// Between the axes the linear terms take too much from a surface that turns away
// from a bright spot: each bump of a floor beside a lamp would have a black side.
// What the axes that it faces get, each by its share, is never too little there.
const PROBE_LEAST:f32=.6;
// The balance is one number for all colours, and the light of a fire beside moonlight on stone
// comes from fewer sides than the rest. So its red has more of a balance than that number says:
// a wall that turns away loses more red than ever reached it and goes green, and one that faces
// the fire gets too little. What is known is how far each colour leans to one side. A quarter of
// what it leans more than the whole does goes back to it, and then no colour of a surface has
// less than a part of what it has in the light from all sides. The brightness stays as it is.
const PROBE_LEAN:f32=.25;
const PROBE_TINT:f32=.45;
fn probe_light(even:vec3f,sum:ProbeLight,n:vec3f)->vec3f{
   let s=n*abs(n);
   let along=even+n.x*sum.x+n.y*sum.y+n.z*sum.z;
   let least=PROBE_LEAST*(even+s.x*sum.x+s.y*sum.y+s.z*sum.z);
   let all=max(along,least);
   let share=luma(all)/max(1e-9,luma(even));
   let whole=even*max(0.,share);
   let leaning=all+(PROBE_LEAN*clamp(2.5*(share-1.),-1.,1.))*(all-even*share);
   let short=max(vec3f(0.),PROBE_TINT*whole-leaning)/max(vec3f(1e-9),whole-leaning);
   return max(vec3f(0.),mix(leaning,whole,min(1.,max(short.x,max(short.y,short.z)))));
}
// Light on a surface facing `n` from a probe that a bake left. Those are kept in files with a
// single balance, in the upper twelve bits of the last word: how much more comes from above and
// below than from the horizon, the mean of (3y*y-1)/2 over the light.
fn baked_dir(p:Probe,n:vec3f)->vec3f{
   let r0=unpack2x16float(p.sh0.x);let r1=unpack2x16float(p.sh0.y);
   let x0=unpack2x16float(p.sh0.z);let x1=unpack2x16float(p.sh0.w);
   let y0=unpack2x16float(p.sh1.x);let y1=unpack2x16float(p.sh1.y);
   let balance=f32(bitcast<i32>(p.pos.w)>>20u)*(1./2047.);
   let all=vec3f(r0,r1.x)*(1.+balance*(1.875*n.y*n.y-.625*dot(n,n)));
   return max(vec3f(0.),all+n.x*vec3f(x0,x1.x)+n.y*vec3f(y0,y1.x)+n.z*vec3f(r1.y,x1.y,y1.y));
}
// `kind` is the lamp's packed shape when it shades as one (area.wgsl), or
// zero for a point.
struct Incident{
    wi:vec3f, radiance:vec3f, cosine:f32, kind:u32,
}
// Light from one lamp. Every caller shares this one body, so the shadow
// lookup is compiled into a shader once. `mode` 0 is a surface lit on the
// side `n` faces, with the lookup leaning along `side`. 1 is a fibre or a
// thin card, lit from either side, the lookup leaning towards the lamp. 2 is
// the side `side` names, whichever way the surface turns to the lamp. Modes
// 1 and 2 keep the sign of the cosine against `side`. Adding 8 asks for the
// plain shadow comparison, for probe updates. Adding 16 skips mesh tracing
// (far/gas). Adding 64 (`LAMP_ALLOW_MEGA`) keeps clustered lamps active under
// `SHADE_MEGA_LIGHTS` for translucent, water, and plugin surfaces. A rectangle
// or tube returns the direction and radiance that reproduce its irradiance.
// Adding `LAMP_SEEN` leaves the shadow out, which `lamp_next` looks for.
const LAMP_SEEN:u32=128u;
fn lamp_sample_at(index:u32,p:vec3f,n:vec3f,side:vec3f,mode:u32,floor_irrad:f32)->Incident{
    var result:Incident;
    if (((f.shading.x&SHADE_MEGA_LIGHTS)!=0u)&&((mode&(8u|16u|LAMP_ALLOW_MEGA))==0u)&&(!on_glass)){return result;}
    let light=lights[index];
    if light.color_watts.w<=0.{return result;}
    let d=light.pos_radius.xyz-p;let dd=dot(d,d);
    let r2=sq(light.pos_radius.w);
    if dd>=r2||dd<.000001{return result;}
    let shape=(mode&3u);
    let plain=shape==0u;
    let kind=select(0u,lamp_kind(light),oe_has(oe_lamp_shapes)&&(f.shading.x&AREA_BIT)!=0u);
    var wi=vec3f(0.);
    var flux=vec3f(0.);
    if kind==1u||kind==2u{
        let area=area_light(lamp_area(light),p,n,plain);
        if area.w<=0.{return result;}
        wi=area.xyz;
        flux=min(vec3f(60000.),light.color_watts.w*light.color_watts.xyz*sq(sat(1.-dd/r2))*area.w);
    }else{
        if plain&&dot(d,n)<=0.{return result;}
        wi=d*inverseSqrt(dd);
        flux=source_power(light,wi,dd);
    }
    let ndl=sat(dot(wi,n));
    let peak=max(flux.x,max(flux.y,flux.z));
    let irrad=select(peak,peak*ndl,plain);
    if irrad<=1e-4{return result;}
    let facing=dot(wi,side);
    let entry=oe_face_entries(index);
    let mapping=lamp_entry_mode(entry);
    let force_mesh=(mode&32u)!=0u;
    var transmittance=1.;
    var tint=vec3f(1.);
    if (mode&LAMP_SEEN)!=0u{
        if lamp_enclosed(entry){transmittance=lamp_reach(entry&0xffffu,p+side*.05-light.pos_radius.xyz,light.pos_radius.w);}
    }else if mapping!=2u||lamp_enclosed(entry){
        // Skip expensive proxy/triangle tracing for dim edge-of-radius
        // contributions that cannot visibly change the shaded pixel, and
        // engage triangle tracing (MESH_LAMPS) only when bright enough to
        // matter over box proxies. Adding 32 traces triangles however dim it is.
        let proxy_path=mapping==0u||mapping==3u;
        let trace_floor=select(max(.004,.025*floor_irrad),0.,force_mesh);
        if !(proxy_path&&irrad<trace_floor){
            let mesh_floor=select(max(.02,.08*floor_irrad),0.,force_mesh);
            let allow_mesh=(mode&16u)==0u&&(force_mesh||mapping!=3u)&&irrad>=mesh_floor;
            transmittance=lamp_visibility(index,light,p,select(side,-side,shape==1u&&facing<0.),(mode&8u)==0u,allow_mesh);
            if transmittance<=0.{return result;}
            tint=lamp_tint;
        }
    }
    return Incident(wi,flux*transmittance*tint,select(facing,ndl,plain),kind);
}
// The lamps around a point, one after another. Where they are many, those that no depth map serves shine at
// first as if nothing were in their way. Then the strongest of them look for what is, against the triangles,
// and the light that does not arrive is taken back. Once those that are left send less than `CROWD_REST` of
// the light that the point surely has, their shadows would hardly show, and nobody looks for them. Up to
// twice that share a shadow fades in, so that no edge tells where the looking ends.
const CROWD:u32=8u;
const CROWD_REST:f32=.2;
struct LampWalk{
    // The lamp to shade next, how much of its light to add, and the mode for `lamp_sample_at`
    lamp:u32,share:f32,mode:u32,
    crowded:bool,
    at:u32,steps:u32,
    // The crowd: how many it has, how many have their shadow, and one it has no room for, counted from 1
    count:u32,next:u32,spare:u32,
    // The light of those that have no shadow yet
    left:f32,
    // Its lamps, the strongest first: the light of each as a half float above its number
    held:array<u32,CROWD>,
}
fn lamp_walk(steps:u32,crowded:bool)->LampWalk{
    var w:LampWalk;
    w.steps=steps;w.crowded=crowded;
    return w;
}
// Moves on to the next lamp, or tells that there is none. `lit` is the light that the point surely has, and
// `scale` the share of a lamp's light that counts for it.
fn lamp_next(w:ptr<function,LampWalk>,list:LampList,p:vec3f,gn:vec3f,lit:f32,scale:f32)->bool{
    var sure=lit;
    loop{
        var depth=1.;
        var held=0u;
        let spare=(*w).spare!=0u;
        if spare{
            (*w).lamp=(*w).spare-1u;(*w).spare=0u;
        }else if (*w).at<(*w).steps{
            let i=(*w).at;
            (*w).at=i+1u;
            (*w).lamp=lamp_at(list,select(i,i-list.count,i>=list.count));
            (*w).share=1.;(*w).mode=0u;
            if (*w).crowded{
                let mapping=lamp_mode((*w).lamp);
                if mapping==0u||mapping==3u{(*w).mode=LAMP_SEEN;}
            }
            return true;
        }else{
            let rest=CROWD_REST*sure;
            if (*w).next>=(*w).count||(*w).left<=rest{break;}
            depth=min(1.,(*w).left/max(rest,1e-9)-1.);
            held=(*w).held[(*w).next];
            (*w).lamp=held&0xffffu;
        }
        // Lamps whose light arrives need no second look, so they pass in here.
        let start=p+gn*.025;
        (*w).share=depth*(traced_proxy_visibility(start,lights[(*w).lamp].pos_radius.xyz-start,!spare)-1.);
        (*w).mode=LAMP_SEEN;
        if !spare{
            let light=unpack2x16float(held>>16u).x;
            (*w).next++;
            (*w).left=max(0.,(*w).left-light);
            sure+=light*(1.+(*w).share)*scale;
        }
        if (*w).share<0.{return true;}
    }
    return false;
}
// Tells the walk what the lamp it came to sends. One whose shadow is still to come finds its place in the
// crowd. If that is full, the weakest leaves it and makes do with the boxes. The surface without its relief
// counts too, so that pixels that are shaded together mostly follow the same ray at the same time.
fn lamp_told(w:ptr<function,LampWalk>,sample:Incident,gn:vec3f){
    if (*w).mode!=LAMP_SEEN||(*w).share<=0.{return;}
    let half=pack2x16float(vec2f(min(60000.,luma(sample.radiance)*max(sample.cosine,dot(sample.wi,gn))),0.));
    if half==0u{return;}
    let mine=(half<<16u)|(*w).lamp;
    (*w).left+=unpack2x16float(half).x;
    var at=(*w).count;
    if at==CROWD{
        at--;
        let last=(*w).held[at];
        let out=min(mine,last);
        (*w).spare=(out&0xffffu)+1u;
        (*w).left-=unpack2x16float(out>>16u).x;
        if out==mine{return;}
    }else{(*w).count=at+1u;}
    for(;at>0u&&(*w).held[at-1u]<mine;at--){(*w).held[at]=(*w).held[at-1u];}
    (*w).held[at]=mine;
}
fn lamp_sample(index:u32,p:vec3f,n:vec3f,side:vec3f,mode:u32)->Incident{return lamp_sample_at(index,p,n,side,mode,0.);}
// Water, storm particles, and plugin surfaces are never shaded by opaque MegaLights,
// so `local_light` passes `LAMP_ALLOW_MEGA` to keep full clustered lamp illumination.
fn local_light(index:u32,p:vec3f,n:vec3f,gn:vec3f)->Incident{return lamp_sample(index,p,n,gn,LAMP_ALLOW_MEGA);}
// Opt-in MegaLights / Spatiotemporal ReSTIR DI reservoir sampling hook for `OESceneLamp` scenes.
// Pure helper takes resolved reservoir fields (`light_id`, unbiased weight `W`, and flags) so
// existing `Painter` pipelines keep zero extra `@group(0)` bindings and 100% bit-exact default lighting.
const RESTIR_DI_INVALID_ID:u32=0xffffffffu;
fn restir_di_unpack_sample_uv(packed:u32)->vec2f{
   return vec2f(f32(packed&0xffffu)*(1./65535.),f32((packed>>16u)&0xffffu)*(1./65535.));
}
fn restir_di_lamp_incident(light_id:u32,weight_w:f32,p:vec3f,n:vec3f,gn:vec3f,mode:u32)->Incident{
   var empty:Incident;
   if (light_id==RESTIR_DI_INVALID_ID)||(light_id>=f.counts.z)||!(weight_w>0.){return empty;}
   var inc=lamp_sample_at(light_id,p,n,gn,mode|32u|LAMP_ALLOW_MEGA,0.);
   if all(inc.radiance<=vec3f(0.)){return empty;}
   inc.radiance*=weight_w;
   return inc;
}
// Probe updates take the plain comparison: they average many directions.
fn lamps(p:vec3f,n:vec3f)->vec3f{
   if !oe_has(oe_lamps)||f.counts.z==0u{return vec3f(0.);}
   var total=vec3f(0.);
   let list=lamp_list(p);
   for(var i=0u;i<list.count;i++){
      let sample=lamp_sample(lamp_at(list,i),p,n,n,8u);
      total+=sample.radiance*sample.cosine;
   }
   return total;
}
// Sun cascades. The near and far pair keep the textures and sampling
// that GPU extensions share. Wider cascades are layers of one array, and
// its last layer holds cascade 4: the detail cascade, a small square over
// the near part of the view, drawn every frame (distant_shadow.rs).
const SUN_DETAIL:u32=4u;
fn sun_clip(i:u32)->mat4x4f{
   if i==0u{return f.sun_near;}
   if i==1u{return f.sun_far;}
   return f.sun_wide[i-2u];
}
fn sun_side(i:u32)->f32{
   if i<2u{return f32(textureDimensions(sun_pair).x);}
   return f32(textureDimensions(sun_distant).x);
}
// Texel size, clip depth span and centre depth of a cascade. The detail
// cascade shares the near cascade's depth reach.
fn sun_pitch(i:u32)->f32{
   if i==SUN_DETAIL{return f.soft.w;}
   return f.cascade_pitch[i];
}
fn sun_span(i:u32)->f32{return f.cascade_depth[select(i,0u,i==SUN_DETAIL)];}
fn sun_mid(i:u32)->f32{return f.cascade_mid[select(i,0u,i==SUN_DETAIL)];}
fn sun_compare(i:u32,uv:vec2f,z:f32)->f32{
   if i<2u{return textureSampleCompareLevel(sun_pair,oe_shadow_compare,uv,i32(i),z);}
   return textureSampleCompareLevel(sun_distant,oe_shadow_compare,uv,i32(i)-2,z);
}
fn sun_depth(i:u32,uv:vec2f)->f32{
   let side=sun_side(i);
   let at=clamp(vec2i(uv*side),vec2i(0),vec2i(i32(side)-1));
   if i<2u{return textureLoad(sun_pair,at,i32(i),0);}
   return textureLoad(sun_distant,at,i32(i)-2,0);
}
fn sun_four(i:u32,uv:vec2f,z:f32)->f32{
   let r=1.15/sun_side(i);
   let d0=vec2f(.3827,-.9239)*r;let d1=vec2f(.9239,.3827)*r;
   return .25*(sun_compare(i,uv+d0,z)+sun_compare(i,uv-d0,z)+sun_compare(i,uv+d1,z)+sun_compare(i,uv-d1,z));
}
// Percentage-closer soft shadow. A search finds the mean blocker depth,
// which sets the disk that the comparison taps cover: a contact stays
// sharp and a shadow widens with distance from its caster. Each tap
// follows the receiver's own plane so a wide disk does not shade a slope.
// `n` is the normal of that plane. The relief of a texture would tilt the
// disk of every pixel its own way and break the soft edge into streaks.
fn sun_soft(i:u32,p:vec3f,uv:vec2f,z:f32,n:vec3f,px:vec2f,moving:bool)->f32{
   var slope=vec2f(0.);
   {
      let clip=sun_clip(i);
      let ax=vec3f(clip[0].x,clip[1].x,clip[2].x);
      let ay=vec3f(clip[0].y,clip[1].y,clip[2].y);
      let az=vec3f(clip[0].z,clip[1].z,clip[2].z);
      let cx=cross(ay,n);let cy=cross(n,ax);
      let det=dot(ax,cx);
      if abs(det)>1e-9{slope=vec2f(dot(az,cx),dot(az,cy))/det*vec2f(2.,-2.);}
   }
   let metres=sun_pitch(i);
   let side=sun_side(i);
   let texel=1./side;
   let span=sun_span(i);
   let limit=1.5/span;
   // The pattern turns with the temporal jitter and is fixed without it.
   let phase=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
   let spin=TAU*fract(52.9829189*fract(dot(px,vec2f(.06711056,.00583715)))+phase);
   // The detail cascade searches as far in metres as the near one, and a larger map
   // as one of 2048, so a wide penumbra keeps its width across borders and on any card.
   let widest=24.*select(metres,f.cascade_pitch[0],i==SUN_DETAIL)*max(1.,side*(1./2048.));
   let reach=clamp(f.soft.z,1.5*metres,widest)/metres*texel;
   let bias=(.5*metres+.02)/span;
   let start=vec2f(cos(spin),sin(spin));
   let seen=soft_share(f.soft.y,p);
   // Temporal history trails a fast receiver crossing fine shadows.
   // Spend more taps in this frame, only inside the detail cascade.
   // Probe updates and backlighting bypass the filtered lookup.
   let refine=moving&&i==SUN_DETAIL;
   let search=soft_taps(select(f.cascade.y,max(64u,f.cascade.y),refine),seen);
   var near=0.;var found=0.;
   var turn=start;
   let per_search=1./f32(search);
   for(var k=0u;k<search;k+=4u){
      let o0=turn*(disk_reach(k,per_search)*reach);
      turn=golden_turn(turn);
      let o1=turn*(disk_reach(k+1u,per_search)*reach);
      turn=golden_turn(turn);
      let o2=turn*(disk_reach(k+2u,per_search)*reach);
      turn=golden_turn(turn);
      let o3=turn*(disk_reach(k+3u,per_search)*reach);
      turn=golden_turn(turn);
      let d0=sun_depth(i,uv+o0);
      let d1=sun_depth(i,uv+o1);
      let d2=sun_depth(i,uv+o2);
      let d3=sun_depth(i,uv+o3);
      if d0<z+clamp(dot(slope,o0),-limit,limit)-bias{near+=d0;found+=1.;}
      if k+1u<search&&d1<z+clamp(dot(slope,o1),-limit,limit)-bias{near+=d1;found+=1.;}
      if k+2u<search&&d2<z+clamp(dot(slope,o2),-limit,limit)-bias{near+=d2;found+=1.;}
      if k+3u<search&&d3<z+clamp(dot(slope,o3),-limit,limit)-bias{near+=d3;found+=1.;}
   }
   // The search passes over blockers within its own bias, and a small one can
   // stand between its taps. A small fixed filter settles both. Without it the
   // turned pattern decides, and a contact shadow breaks into dots.
   if found==0.{return sun_four(i,uv,z);}
   // The comparison disk never leaves the searched one, so a search that is all
   // blocked already is the answer.
   if found==f32(search){return 0.;}
   let gap=max(0.,z-near/found)*span;
   let radius=min(reach,clamp(gap*f.soft.x,1.15*metres,f.soft.y)/metres*texel);
   var lit=0.;
   turn=start;
   let taps=soft_taps(select(f.cascade.z,max(96u,f.cascade.z),refine),seen);
   let per_tap=1./f32(taps);
   for(var k=0u;k<taps;k+=4u){
      let o0=turn*(disk_reach(k,per_tap)*radius);
      turn=golden_turn(turn);
      let o1=turn*(disk_reach(k+1u,per_tap)*radius);
      turn=golden_turn(turn);
      let o2=turn*(disk_reach(k+2u,per_tap)*radius);
      turn=golden_turn(turn);
      let o3=turn*(disk_reach(k+3u,per_tap)*radius);
      turn=golden_turn(turn);
      let d0=sun_compare(i,uv+o0,z+clamp(dot(slope,o0),-limit,limit));
      let d1=sun_compare(i,uv+o1,z+clamp(dot(slope,o1),-limit,limit));
      let d2=sun_compare(i,uv+o2,z+clamp(dot(slope,o2),-limit,limit));
      let d3=sun_compare(i,uv+o3,z+clamp(dot(slope,o3),-limit,limit));
      lit+=d0;
      if k+1u<taps{lit+=d1;}
      if k+2u<taps{lit+=d2;}
      if k+3u<taps{lit+=d3;}
   }
   return lit*per_tap;
}
// oe_sun_cascade_sample in sun.wgsl, step for step, on the native pair.
fn sun_pair_sample(i:u32,p:vec3f,n:vec3f,sun:vec3f,wide:bool,clip:mat4x4f,spacing:f32)->f32{
    let ndl=clamp(dot(n,sun),0.,1.);
    let q=p+n*(.68-.44*ndl)*spacing+sun*spacing*.34;
    let coord=clip*vec4f(q,1.);
    let uv=coord.xy/max(coord.w,.000001)*vec2f(.5,-.5)+.5;
    if any(uv<vec2f(.002))||any(uv>vec2f(.998))||coord.z<0.||coord.z>1.{return 1.;}
    if !wide{return sun_compare(i,uv,coord.z);}
    let inv=vec2f(1.)/vec2f(textureDimensions(sun_pair));
    let r=1.15*inv;
    let d0=vec2f(.3827,-.9239)*r;
    let d1=vec2f(.9239,.3827)*r;
    let a=sun_compare(i,uv+d0,coord.z);
    let b=sun_compare(i,uv-d0,coord.z);
    let c=sun_compare(i,uv+d1,coord.z);
    let e=sun_compare(i,uv-d1,coord.z);
    return (a+b+c+e)*.25;
}
// `wide` asks for the filtered lookup: a disk of taps, or four. One alone shows
// the texels of the map as steps along an edge. Probe updates pass false.
fn sun_cascade(i:u32,p:vec3f,n:vec3f,plane:vec3f,wide:bool,px:vec2f,moving:bool)->f32{
   let soft=wide&&f.cascade.z>0u;
   if i<2u&&!soft{
      return sun_pair_sample(i,p,n,f.sun.xyz,wide,sun_clip(i),f.cascade_pitch[i]);
   }
   let spacing=sun_pitch(i);
   let ndl=sat(dot(n,f.sun.xyz));
   let q=p+n*(.68-.44*ndl)*spacing+f.sun.xyz*spacing*.34;
   let coord=sun_clip(i)*vec4f(q,1.);
   let uv=coord.xy/max(coord.w,.000001)*vec2f(.5,-.5)+.5;
   if any(uv<vec2f(.002))||any(uv>vec2f(.998))||coord.z<0.||coord.z>1.{return 1.;}
   if soft{return sun_soft(i,p,uv,coord.z,plane,px,moving);}
   if !wide{return sun_compare(i,uv,coord.z);}
   return sun_four(i,uv,coord.z);
}
// How far `p` is toward the border of cascade `i`, where one is the border.
// The near and far pair alone keep their square. With distant cascades each
// one holds a sphere around its centre instead: a low sun stretches the
// square's footprint along the ground past the casters the cascade drew.
fn sun_edge(i:u32,p:vec3f)->f32{
   let c=sun_clip(i)*vec4f(p,1.);
   // The detail square lies well inside the near cascade's depth reach.
   if f.cascade.x<=2u||i==SUN_DETAIL{return max(abs(c.x),abs(c.y));}
   let half=.5*sun_pitch(i)*sun_side(i);
   return length(vec3f(c.xy*half,(c.z-sun_mid(i))*sun_span(i)))/half;
}
// Surfaces inside the detail cascade read it first and blend into the
// cascades beyond across its border. Probes and the far side of skin ask
// for no filtered lookup and skip it.
//
// The walk goes outward to the first cascade that holds the point and blends
// into the next one across its border. Beyond the last cascade the sun is
// open. One call reads every cascade: the lookup is large, and each call is
// compiled in again.
//
// Tinted glass before the sun makes it darker by what it keeps of all colours
// together. Who wants the colours asks umbra_on and sun_glass.
fn umbra(p:vec3f,n:vec3f,wide:bool,px:vec2f)->f32{
   return umbra_on(p,n,n,wide,px)*dot(sun_glass_near(sun_pair,p),vec3f(.2126,.7152,.0722));
}
// The colour that the sun has at `p` behind tinted glass, blurred with the
// distance from it by the disk of sun_soft. The near map alone holds colours:
// the maps beyond show such glass in grey, and its border fades to them.
fn sun_glass(p:vec3f)->vec3f{
   if textureNumLayers(sun_pair)<3u{return vec3f(1.);}
   let edge=sun_edge(0u,p);
   if edge>=.985{return vec3f(1.);}
   var through=vec3f(0.);
   let at=f.sun_near*vec4f(p,1.);
   let uv=at.xy*vec2f(.5,-.5)+.5;
   let side=f32(textureDimensions(sun_pair).x);
   let metres=f.cascade_pitch[0];
   var disk=0.;
   let most=min(f.soft.y,24.*metres*max(1.,side*(1./2048.)));
   let s=f.clip*vec4f(p,1.);
   let px=(s.xy/max(s.w,1e-6)*vec2f(.5,-.5)+.5)*f.screen.xy;
   let phase=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
   let spin=TAU*fract(52.9829189*fract(dot(px,vec2f(.06711056,.00583715)))+phase);
   let start=vec2f(cos(spin),sin(spin));
   var turn=start;
   if f.cascade.z>0u{
      // How far the glass is that the disk sees from here.
      var near=0.;var found=0.;
      for(var k=0u;k<8u;k++){
         let far=disk_reach(k,.125)*most/metres;
         let pane=sun_pane(uv+turn*(far/side),side);
         turn=golden_turn(turn);
         if at.z>pane.a+sun_pane_near(far){near+=pane.a;found+=1.;}
      }
      if found>0.{disk=min(most,(at.z-near/found)*f.cascade_depth.x*f.soft.x);}
   }
   if disk>metres{
      let taps=soft_taps(u32(f32(max(f.cascade.z,12u))*clamp(disk/(8.*metres),1.,2.)),soft_share(most,p));
      let per=1./f32(taps);
      turn=start;
      for(var k=0u;k<taps;k++){
         let far=disk_reach(k,per)*disk/metres;
         let pane=sun_pane(uv+turn*(far/side),side);
         turn=golden_turn(turn);
         through+=select(vec3f(1.),pane.rgb,at.z>pane.a+sun_pane_near(far));
      }
      through*=per;
   }else{through=sun_glass_near(sun_pair,p);}
   return mix(through,vec3f(1.),smoothstep(.88,.985,edge));
}
fn sun_pane(uv:vec2f,side:f32)->vec4f{
   return sun_pane_unpack(textureLoad(sun_pair,vec2i(clamp(uv,vec2f(0.),vec2f(1.))*(side-1.)),2,0));
}
// The same for a surface whose normal `n` holds a relief that its own plane,
// with the normal `plane`, does not have.
fn umbra_on(p:vec3f,n:vec3f,plane:vec3f,wide:bool,px:vec2f)->f32{
   return surface_umbra(p,n,plane,wide,px,false);
}
fn surface_umbra(p:vec3f,n:vec3f,plane:vec3f,wide:bool,px:vec2f,moving:bool)->f32{
   /*OE_VSM_UMBRA*/
   let count=f.cascade.x;
   var lit=0.;var share=1.;
   var i=SUN_DETAIL;var edge=1.;
   if wide&&f.cascade.w>0u{edge=sun_edge(SUN_DETAIL,p);}
   // 0 reads the detail cascade, 1 the first that holds the point, 2 the next.
   var stage=select(1u,0u,edge<.985);
   loop{
      if stage==1u{
         i=0u;edge=0.;
         for(;i<count;i++){
            edge=sun_edge(i,p);
            if edge<.985||i+1u==count{break;}
         }
      }
      let a=sun_cascade(i,p,n,plane,wide,px,moving);
      if edge<=.88||stage==2u{lit+=share*a;break;}
      let fade=smoothstep(.88,.985,edge);
      // The last sphere fades to open sun. The pair alone ends at its square.
      if stage==1u&&i+1u>=count{lit+=share*select(a,mix(a,1.,fade),count>2u);break;}
      lit+=share*a*(1.-fade);
      share*=fade;
      if stage==0u{stage=1u;}else{stage=2u;i+=1u;}
   }
   return lit;
}
// Opt-in Virtual Shadow Map (VSM) seamless cross-page sampling helpers shared with vsm.wgsl.
// Pure helpers take the physical pool + decoded page entries so existing CSM pipelines keep
// zero extra bindings and 100% backwards compatibility.
const VSM_SUN_VIRTUAL_RES:f32=16384.;
const VSM_SUN_PAGE_SIZE:f32=128.;
const VSM_SUN_PAGE_MASK:u32=127u;
const VSM_SUN_FLAG_MAPPED:u32=0x00020000u;
fn vsm_sun_toroidal_page(local_page:vec2u,origin_pages:vec2i)->vec2u{
   return vec2u(
      bitcast<u32>(i32(local_page.x)+origin_pages.x)&VSM_SUN_PAGE_MASK,
      bitcast<u32>(i32(local_page.y)+origin_pages.y)&VSM_SUN_PAGE_MASK
   );
}
fn vsm_sun_select_level(p:vec3f,base_texel_m:f32,lod_bias:f32,level_count:u32)->u32{
   if level_count<=1u{return 0u;}
   let view_d=length(p-f.eye.xyz);
   let pixel_m=view_d/max(f.lens.x,1.);
   let ratio=max(pixel_m/max(base_texel_m,1e-6),1.);
   return u32(clamp(ceil(log2(ratio)+lod_bias),0.,f32(level_count-1u)));
}
fn vsm_sun_pool_uv(entry:u32,in_page:vec2f,pool_texels:vec2f)->vec2f{
   let phys=vec2f(f32((entry&63u)<<7u),f32(((entry>>6u)&63u)<<7u));
   return (phys+clamp(in_page,vec2f(.5),vec2f(VSM_SUN_PAGE_SIZE-.5)))/max(pool_texels,vec2f(1.));
}
// Seamless cross-page comparison given the 2x2 page entries covering floor(vtex - 0.5) .. +1.
fn vsm_sun_compare_quad(
   pool:texture_depth_2d_array,cmp:sampler_comparison,pool_texels:vec2f,
   vtex:vec2f,ref_z:f32,entries:vec4u
)->f32{
   let clamped=clamp(vtex,vec2f(.5),vec2f(VSM_SUN_VIRTUAL_RES-.5));
   let vpage=vec2u(floor(clamped))>>vec2u(7u);
   let in_page=clamped-vec2f(vpage<<vec2u(7u));
   if all(in_page>=vec2f(.5))&&all(in_page<=vec2f(VSM_SUN_PAGE_SIZE-.5)){
      if (entries.x&VSM_SUN_FLAG_MAPPED)==0u{return 1.;}
      let uv=vsm_sun_pool_uv(entries.x,in_page,pool_texels);
      return textureSampleCompareLevel(pool,cmp,uv,0,ref_z);
   }
   let shifted=clamped-vec2f(.5);
   let t0=vec2u(floor(shifted));
   let fr=shifted-vec2f(t0);
   let p00=t0;let p10=min(t0+vec2u(1u,0u),vec2u(16383u));
   let p01=min(t0+vec2u(0u,1u),vec2u(16383u));let p11=min(t0+vec2u(1u,1u),vec2u(16383u));
   let e00=entries.x;let e10=entries.y;let e01=entries.z;let e11=entries.w;
   let m00=select(0.,1.,(e00&VSM_SUN_FLAG_MAPPED)!=0u);
   let m10=select(0.,1.,(e10&VSM_SUN_FLAG_MAPPED)!=0u);
   let m01=select(0.,1.,(e01&VSM_SUN_FLAG_MAPPED)!=0u);
   let m11=select(0.,1.,(e11&VSM_SUN_FLAG_MAPPED)!=0u);
   let w00=(1.-fr.x)*(1.-fr.y)*m00;
   let w10=fr.x*(1.-fr.y)*m10;
   let w01=(1.-fr.x)*fr.y*m01;
   let w11=fr.x*fr.y*m11;
   let wsum=w00+w10+w01+w11;
   if wsum<=1e-6{return 1.;}
   let d00=select(1.,textureLoad(pool,vec2i(vec2u((e00&63u)<<7u,((e00>>6u)&63u)<<7u)+(p00&vec2u(127u))),0,0),m00>.5);
   let d10=select(1.,textureLoad(pool,vec2i(vec2u((e10&63u)<<7u,((e10>>6u)&63u)<<7u)+(p10&vec2u(127u))),0,0),m10>.5);
   let d01=select(1.,textureLoad(pool,vec2i(vec2u((e01&63u)<<7u,((e01>>6u)&63u)<<7u)+(p01&vec2u(127u))),0,0),m01>.5);
   let d11=select(1.,textureLoad(pool,vec2i(vec2u((e11&63u)<<7u,((e11>>6u)&63u)<<7u)+(p11&vec2u(127u))),0,0),m11>.5);
   let c00=select(0.,1.,ref_z<=d00);let c10=select(0.,1.,ref_z<=d10);
   let c01=select(0.,1.,ref_z<=d01);let c11=select(0.,1.,ref_z<=d11);
   return ((c00*w00)+(c10*w10)+(c01*w01)+(c11*w11))/wsum;
}
// The probe update reads the frame before's records, whose grids may have
// stood elsewhere. Every other pass reads this frame's.
var<private> grid_before:bool=false;
// Where a level's cells lie and are stored, for lookups in `field`.
struct GridView{dims:vec4u,origin:vec3f,spacing:vec3f,shift:vec3u,first:u32,ready:bool}
fn grid_view(level:u32)->GridView{
   let shift=f.grid_shift[level].xyz;
   var v=GridView(grid_dims(level),grid_origin(level).xyz,grid_spacing(level),shift&vec3u(0xffffu),grid_first(level),true);
   if grid_before{
      v.origin=f.grid_old[level].xyz;v.shift=shift>>vec3u(16u);v.ready=f.grid_old[level].w>0.;
   }
   return v;
}
fn grid_at(v:GridView,slot:vec3u)->u32{return v.first+slot.x+v.dims.x*(slot.z+slot.y*v.dims.z);}
fn grid_dir(p:Probe,n:vec3f)->vec3f{
   var sum:ProbeLight;
   add_probe(&sum,p.pos.w,p.sh0,p.sh1.xy,n,n,1.);
   return probe_light(sum.n,sum,n);
}
// How much of the light at a probe counts `dst` away along `v`. A probe keeps
// the mean distance to what surrounds it along each half axis, and the mean
// square. Each axis is tested alone, as a wall across it: a point is hidden
// once it lies past the wall. A blend of the axes would let a probe just
// under a floor see through it at a slant, along the open room it stands in.
fn probe_visibility(probe:Probe,v:vec3f,dst:f32)->f32{
    let p_xy=unpack2x16float(probe.sh1.z);
    let pm=unpack2x16float(probe.sh1.w);
    let m_yz=unpack2x16float(probe.vis.x);
    let ahead=v>=vec3f(0.);
    let mean=select(vec3f(pm.y,m_yz),vec3f(p_xy,pm.x),ahead);
    // Both mean and lookup are projected onto the same three axes.
    // Points in front of every wall need no second moment.
    let past=max(vec3f(0.),abs(v)*dst-mean-.046);
    if all(past<=vec3f(0.)){return 1.;}
    let p2_xy=unpack2x16float(probe.vis.y);
    let pm2=unpack2x16float(probe.vis.z);
    let m2_yz=unpack2x16float(probe.vis.w);
    let second=select(vec3f(pm2.y,m2_yz),vec3f(p2_xy,pm2.x),ahead);
    // The spread now measures actual variation at corners or edges.
    // Keep the floor on variance for bias and half precision storage.
    let variance=max(vec3f(0.),second-mean*mean)+.012;
    let bound=variance/(variance+past*past);
    let weight=min(bound.x,min(bound.y,bound.z));
    return weight*weight*weight;
}
fn observed(probe:Probe,delta:vec3f)->f32{
    let dst=length(delta);
    return probe_visibility(probe,delta/max(.0001,dst),dst);
}
fn tap_weight(biased:vec3f,n:vec3f,probe:Probe,spatial:f32)->f32{
    let valid=probe_valid(probe);
    if valid<=0.||spatial<=0.{return 0.;}
    let d=biased-probe_pos(probe);
    let dd=dot(d,d);
    let inv=inverseSqrt(max(1e-8,dd));
    let direction=d*inv;
    // A probe behind the surface counts only where none is in front.
    let facing=sq(max(.0,.5-.5*dot(direction,n)))+.0005;
    // In the epsilon region dst stays below the minimum visibility bias.
    let visibility=max(.00032,probe_visibility(probe,direction,dd*inv));
    return spatial*valid*facing*visibility;
}
fn irradiance_tap(biased:vec3f,n:vec3f,probe:Probe,spatial:f32)->vec4f{
    let weight=tap_weight(biased,n,probe,spatial);
    if weight<=0.{return vec4f(0.);}
    return vec4f(grid_dir(probe,n)*weight,weight);
}
// The share of the last gather's probes that hold light at all. One that has just
// entered its grid, or that lies inside something solid, holds none.
var<private> grid_held:f32=0.;
// How much of a level's answer counts. A point that none of its probes sees is
// dark. Where they hold no light, that is not known, so the next level answers.
fn grid_trust(weight:f32,level:u32)->f32{
   let sees=sat(weight*1000.);
   return select(max(sees,grid_held),sees,level==1u);
}
// The eight probes around a point: slots of the lower and the upper corner,
// and the place between them.
struct GridCorners{lo:vec3u,hi:vec3u,w:vec3f}
fn grid_corners(p:vec3f,v:GridView)->GridCorners{
   let u=(p-v.origin)/v.spacing;
   let b=clamp(u,vec3f(0.),vec3f(v.dims.xyz)-1.001);
   let low=vec3u(floor(b));
   return GridCorners(grid_wrap(low,v.shift,v.dims),grid_wrap(low+1u,v.shift,v.dims),fract(b));
}
fn field_tap_weight(idx:u32,pos_u:vec4u,biased:vec3f,n:vec3f,spatial:f32,sh1_zw:vec2u)->f32{
   let d=biased-vec3f(bitcast<f32>(pos_u.x),bitcast<f32>(pos_u.y),bitcast<f32>(pos_u.z));
   let dd=dot(d,d);
   let inv=inverseSqrt(max(1e-8,dd));
   let direction=d*inv;
   let facing=sq(max(.0,.5-.5*dot(direction,n)))+.0005;
   let p_xy=unpack2x16float(sh1_zw.x);
   let pm=unpack2x16float(sh1_zw.y);
   let m_yz=unpack2x16float(field[idx].vis.x);
   let ahead=direction>=vec3f(0.);
   let mean=select(vec3f(pm.y,m_yz),vec3f(p_xy,pm.x),ahead);
   let past=max(vec3f(0.),abs(direction)*(dd*inv)-mean-.046);
   var vis=1.;
   if any(past>vec3f(0.)){
      let p2_xy=unpack2x16float(field[idx].vis.y);
      let pm2=unpack2x16float(field[idx].vis.z);
      let m2_yz=unpack2x16float(field[idx].vis.w);
      let second=select(vec3f(pm2.y,m2_yz),vec3f(p2_xy,pm2.x),ahead);
      let variance=max(vec3f(0.),second-mean*mean)+.012;
      let bound=variance/(variance+past*past);
      let weight=min(bound.x,min(bound.y,bound.z));
      vis=max(.00032,weight*weight*weight);
   }
   return spatial*facing*vis;
}
fn grid_gather(p:vec3f,n:vec3f,level:u32)->vec4f{
   var c:GridCorners;
   var biased:vec3f;
   var first=0u;var dx=0u;var dz=0u;
   {
      let v=grid_view(level);
      // An unavailable grid holds nothing. A previous ray in this same
      // invocation may have gathered a different, still resident level.
      grid_held=0.;
      if !v.ready{return vec4f(0.);}
      biased=p+n*min(.179,.118*v.spacing.x);
      c=grid_corners(biased,v);
      first=v.first;dx=v.dims.x;dz=v.dims.z;
   }
   // Single-direction gather (probe bounces & glossy reflections): accumulate `along` and `least`
   // directly (7 live floats instead of 16 in `ProbeLight`), algebraically identical to `probe_light`.
   var sa=vec4f(0.);var sl=vec3f(0.);
   for(var j=0u;j<8u;j++){
      let k=(vec3u(j)&vec3u(1u,2u,4u))!=vec3u(0u);
      let t=select(1.-c.w,c.w,k);
      let part=t.x*t.y*t.z;
      if part<=0.{continue;}
      let slot=select(c.lo,c.hi,k);
      let idx=first+slot.x+dx*(slot.z+slot.y*dz);
      let pos_u=field[idx].pos;
      let sp=part*probe_there(pos_u.w);
      if sp<=0.{continue;}
      grid_held+=sp;
      let sh1=field[idx].sh1;
      let w=field_tap_weight(idx,pos_u,biased,n,sp,sh1.zw);
      if w>0.{
         let sh0=field[idx].sh0;
         let r0=unpack2x16float(sh0.x);let r1=unpack2x16float(sh0.y);
         let x0=unpack2x16float(sh0.z);let x1=unpack2x16float(sh0.w);
         let y0=unpack2x16float(sh1.x);let y1=unpack2x16float(sh1.y);
         let bal=probe_balance(pos_u.w);
         let en=vec3f(r0,r1.x)*(1.+dot(bal*n,n));
         let cx=vec3f(x0,x1.x);let cy=vec3f(y0,y1.x);let cz=vec3f(r1.y,x1.y,y1.y);
         let sn=n*abs(n);
         sa+=vec4f((en+n.x*cx+n.y*cy+n.z*cz)*w,w);
         sl+=(en+sn.x*cx+sn.y*cy+sn.z*cz)*w;
      }
   }
   return vec4f(max(vec3f(0.),max(sa.xyz,PROBE_LEAST*sl))/max(.0001,sa.w),sa.w);
}
// Probe light about two directions from the same taps: `n` places and
// weighs them as for diffuse light, and `r` is read from them too, such as
// the direction a glossy lobe gathers from. Both are cosine-weighted
// radiance, irradiance over pi.
struct LightPair{n:vec3f,r:vec3f,weight:f32}
// A moving surface can pass almost exactly through a probe. With a linear
// footprint that one noisy probe then supplies the whole surface. Near the
// receiver broaden the quadratic B-spline at cell centres: transfer equal
// weight to each neighbour, preserving constant and linear irradiance.
// The shift and its slope vanish at cell boundaries. No extra grid taps.
fn probe_kernel(t:f32,amount:f32)->vec3f{
   let tent=vec3f(max(0.,.5-t),1.-abs(t-.5),max(0.,t-.5));
   let quadratic=vec3f(.5*sq(1.-t),.75-sq(t-.5),.5*sq(t));
   let d=.8*sq(t*(1.-t));
   return mix(tent,quadratic+vec3f(d,-2.*d,d),amount);
}
fn grid_near_pair(v:GridView,biased:vec3f,n:vec3f,r:vec3f,amount:f32)->LightPair{
   let coord=(biased-v.origin)/v.spacing+vec3f(.5);
   let low=vec3u(floor(coord))-1u;
   let t=fract(coord);
   let wx=probe_kernel(t.x,amount);
   let wy=probe_kernel(t.y,amount);
   let wz=probe_kernel(t.z,amount);
   var sum:ProbeLight;var total=0.;
   for(var j=0u;j<27u;j++){
      let rel=vec3u(j%3u,j/9u,(j/3u)%3u);
      let part=wx[rel.x]*wy[rel.y]*wz[rel.z];
      if part<=0.{continue;}
      let idx=grid_at(v,grid_wrap(low+rel,v.shift,v.dims));
      let pos_u=field[idx].pos;
      let sp=part*probe_there(pos_u.w);
      if sp<=0.{continue;}
      grid_held+=sp;
      let sh1=field[idx].sh1;
      let w=field_tap_weight(idx,pos_u,biased,n,sp,sh1.zw);
      if w>0.{add_probe(&sum,pos_u.w,field[idx].sh0,sh1.xy,n,r,w);total+=w;}
   }
   let inv=1./max(.0001,total);
   return LightPair(probe_light(sum.n,sum,n)*inv,probe_light(sum.r,sum,r)*inv,total);
}
fn grid_gather_pair(p:vec3f,n:vec3f,r:vec3f,level:u32)->LightPair{
   var c:GridCorners;
   var biased:vec3f;
   var first=0u;var dx=0u;var dz=0u;
   {
      let v=grid_view(level);
      grid_held=0.;
      if !v.ready{return LightPair(vec3f(0.),vec3f(0.),0.);}
      biased=p+n*min(.179,.118*v.spacing.x);
      if level==1u&&!grid_before&&!oe_compact()&&f.aux.x>=0.{
         let amount=1.-smoothstep(2.4,3.6,distance(p,f.grid_reach[1].xyz));
         let cell=(biased-v.origin)/v.spacing;
         if amount>0.&&all(cell>=vec3f(.5))&&all(cell<vec3f(v.dims.xyz)-1.5){
            return grid_near_pair(v,biased,n,r,amount);
         }
      }
      c=grid_corners(biased,v);
      first=v.first;dx=v.dims.x;dz=v.dims.z;
   }
   var sum:ProbeLight;var total=0.;
   for(var j=0u;j<8u;j++){
      let k=(vec3u(j)&vec3u(1u,2u,4u))!=vec3u(0u);
      let t=select(1.-c.w,c.w,k);
      let part=t.x*t.y*t.z;
      if part<=0.{continue;}
      let slot=select(c.lo,c.hi,k);
      let idx=first+slot.x+dx*(slot.z+slot.y*dz);
      let pos_u=field[idx].pos;
      let sp=part*probe_there(pos_u.w);
      if sp<=0.{continue;}
      grid_held+=sp;
      let sh1=field[idx].sh1;
      let w=field_tap_weight(idx,pos_u,biased,n,sp,sh1.zw);
      if w>0.{add_probe(&sum,pos_u.w,field[idx].sh0,sh1.xy,n,r,w);total+=w;}
   }
   let inv=1./max(.0001,total);
   return LightPair(probe_light(sum.n,sum,n)*inv,probe_light(sum.r,sum,r)*inv,total);
}
// How much each side of the wide grid, +x, -x, +z and -z, lends to a place past
// it. From where the grid begins to fade only the sides that the place lies
// towards count, and over its middle all four alike.
fn far_sides(at:vec2f)->vec4f{
   let u=at/max(1.,length(at));
   let q=u*u;
   let ahead=select(vec2f(0.),q,u>vec2f(0.));
   return vec4f(ahead.x,q.x-ahead.x,ahead.y,q.y-ahead.y)+max(0.,.9999-q.x-q.y)*.25;
}
// Light past the wide grid, about two directions: the mean of the probes along
// its sides, which `far_light` in probes.wgsl keeps behind the last probe. The
// nearest probe alone would hand the light of one flash or of one dark yard to
// all the ground beyond it. Match far_fill in far_field.wgsl.
struct LightEdge{n:vec3f,r:vec3f}
fn grid_edge(p:vec3f,n:vec3f,r:vec3f)->LightEdge{
   let v=grid_view(2u);
   var sum:ProbeLight;var total=0.;
   if v.ready{
      let reach=f.grid_reach[2];
      let half=(.5*(vec2f(v.dims.xz)-1.)-1.-reach.w)*v.spacing.xz;
      let sides=far_sides((p.xz-reach.xz)/half);
      for(var i=0u;i<4u;i++){
         if sides[i]<=0.{continue;}
         let idx=v.first+v.dims.w+i;
         let pos_w=field[idx].pos.w;
         if (pos_w&1u)==0u{continue;}
         add_probe(&sum,pos_w,field[idx].sh0,field[idx].sh1.xy,n,r,sides[i]);total+=sides[i];
      }
   }
   if total>.001{return LightEdge(probe_light(sum.n,sum,n)/total,probe_light(sum.r,sum,r)/total);}
   return LightEdge(environment_diffuse(n),environment_diffuse(r));
}
// Fine, coarse and wide probes in turn, each as far as it reaches, then the
// mean along the edge of the wide ones. Most points read one level. A point whose fine probes are
// all buried or hidden takes the next level, which keeps its confidence. The
// wide probes stand so far apart that a cellar can lie between them, all of
// them outside. There the coarse probes that see the point answer, even at
// the edge of their grid.
// Probes that a point cannot see still weigh .00032 together: see tap_weight.
// Buried ones weigh nothing, and the next level answers for all eight.
fn wide_hidden(seen:f32,weight:f32)->f32{return sat(seen*10.)*(1.-sat(weight*1000.-.33));}
fn indirect_pair(p:vec3f,n:vec3f,r:vec3f)->LightPair{
    var sum=LightPair(vec3f(0.),vec3f(0.),0.);
    if f.settings.w==3u{return sum;}
    var rest=1.;
    /*OE_BAKED_AIR_PAIR*/
    var seen=0.;
    for(var i=0u;i<3u&&rest>.001;i++){
        let level=select(1u-i,2u,i==2u);
        let share=grid_weight(p,level);
        if share<=.001{continue;}
        let g=grid_gather_pair(p,n,r,level);
        if i==2u{
            let keep=wide_hidden(seen,g.weight);
            let more=1.+rest*keep/max(.001,1.-rest);
            sum.n*=more;sum.r*=more;rest*=1.-keep;
        }
        let t=rest*share*grid_trust(g.weight,level);
        seen+=t*sat(g.weight*1000.);
        sum.n+=g.n*t;sum.r+=g.r*t;sum.weight=max(sum.weight,g.weight);
        rest-=t;
    }
    if rest>.001{let far=grid_edge(p,n,r);sum.n+=far.n*rest;sum.r+=far.r*rest;}
    return sum;
}
fn indirect(p:vec3f,n:vec3f)->vec3f{
    if f.settings.w==3u{return vec3f(0.);}
    var sum=vec3f(0.);
    var rest=1.;
    /*OE_BAKED_AIR*/
    var seen=0.;
    for(var i=0u;i<3u&&rest>.001;i++){
        let level=select(1u-i,2u,i==2u);
        let share=grid_weight(p,level);
        if share<=.001{continue;}
        let g=grid_gather(p,n,level);
        if i==2u{
            let keep=wide_hidden(seen,g.w);
            sum*=1.+rest*keep/max(.001,1.-rest);rest*=1.-keep;
        }
        let t=rest*share*grid_trust(g.w,level);
        seen+=t*sat(g.w*1000.);
        sum+=g.xyz*t;
        rest-=t;
    }
    if rest>.001{sum+=grid_edge(p,n,n).n*rest;}
    return sum;
}
