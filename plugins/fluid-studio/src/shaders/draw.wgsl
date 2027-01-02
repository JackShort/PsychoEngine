struct Lamp{at:vec4f,power:vec4f}
// First row gives the offsets of lamps, colliders, fields and motion.
@group(0) @binding(4) var<storage,read> draw_items:array<vec4u>;
fn float_row(i:u32)->vec4f{return bitcast<vec4f>(draw_items[i]);}
fn lamp_at(i:u32)->Lamp{
 let row=draw_items[0].x+2u*i;
 return Lamp(float_row(row),float_row(row+1u));
}
fn collider_at(i:u32)->Thing{
 let row=draw_items[0].y+9u*i;
 return Thing(float_row(row),float_row(row+1u),float_row(row+2u),
              float_row(row+3u),float_row(row+4u),float_row(row+5u),
              float_row(row+6u),float_row(row+7u),float_row(row+8u));
}
@group(0) @binding(5) var<storage,read> shade:array<f32>;
@group(0) @binding(6) var<storage,read> around:array<vec4f>;
@group(0) @binding(7) var<storage,read> body:array<vec4f>;
@group(0) @binding(8) var<storage,read_write> image:array<vec4f>;

fn turned(q:vec4f,v:vec3f)->vec3f{return v+2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);}
fn nearest(p:vec3f)->vec2f{
 var out=vec2f(1e30,0.);
 for(var k=0;k<view.size.w;k++){let d=away(collider_at(u32(k)),p);if d<out.x{out=vec2f(d,f32(k));}}
 return out;
}
// Distance to a collider along a ray, in metres.
fn meet(o:vec3f,d:vec3f,most_:f32)->f32{
 if view.size.w==0{return 1e30;}
 var t=0.;
 for(var n=0;n<160&&t<most_;n++){
  let r=nearest(o+d*t).x;
  if r<view.low.w*.02{return t;}
  t+=max(r,view.low.w*.02);
 }
 return 1e30;
}
fn to_cells(p:vec3f)->vec3f{return (p-view.low.xyz)/view.low.w;}
fn sun_through(p:vec3f,jitter:f32)->f32{
 let o=to_cells(p);let d=view.sun.xyz;let s=through(o,d);var t=s.from_+jitter*2.;var sum=0.;
 for(var n=0;n<300&&t<s.to;n++){
  let q=o+d*t;
  if brick_at(vec3i(floor(q/8.)))==0u{t+=brick_end(q,d);continue;}
  sum+=dim(gas_near(q))*2.*view.low.w;t+=2.;
 }
 return exp(-sum);
}
// A dull surface in the light of the sun, the sky and the fire.
fn surface(p:vec3f,n:vec3f,color:vec3f,jitter:f32)->vec3f{
 var light=vec3f(0.);
 let toward=dot(n,view.sun.xyz);
 if toward>0.{
  var s=sun_through(p,jitter);
  if meet(p+n*view.low.w*.2,view.sun.xyz,100.)<1e29{s=0.;}
  light+=view.sunlight.rgb*toward*s;
 }
 light+=3.14159*mix(.3*view.horizon.rgb,.5*(view.zenith.rgb+view.horizon.rgb),.5+.5*n.y);
 for(var k=0;k<i32(view.lines.w);k++){
  let l=lamp_at(u32(k));let d=l.at.xyz-p;let r=dot(d,d)+l.at.w*l.at.w;
  // Fire has a size, so it also reaches around an edge. A ball that stands half
  // behind one still gives 2/(3 pi) of its radius over its distance.
  light+=l.power.rgb*(max(dot(n,d),0.)+.2122*l.at.w)/(r*sqrt(r));
 }
 return color*light/3.14159;
}
fn line(x:f32,wide:f32)->f32{let f=abs(fract(x+.5)-.5);return 1.-smoothstep(wide*.5,wide,f);}
fn floor_color(p:vec3f,t:f32)->vec3f{
 let every=view.lines.x;let q=p.xz/every;let wide=max(.012,t*view.eye.w/view.lines.y*2.5/every);
 let strength=clamp(.05/wide,0.,1.)*.35;
 return vec3f(.32)*(1.-strength*max(line(q.x,wide),line(q.y,wide)));
}
fn behind(o:vec3f,d:vec3f,jitter:f32)->vec4f{
 var t=1e30;var color=vec3f(0.);
 let hit=meet(o,d,1000.);
 if view.range_high.w>0.&&d.y<-1e-4{t=(view.range_low.w-o.y)/d.y;}
 // Without a ground there is no horizon either, only a smooth backdrop.
 var haze=view.back.rgb*sky(vec3f(d.x,max(d.y,0.),d.z));
 if view.range_high.w==0.{haze=view.back.rgb*mix(view.horizon.rgb,view.zenith.rgb,smoothstep(-.7,.7,d.y))*.7;}
 if hit<t{
  let p=o+d*hit;let e=view.low.w*.1;
  let n=normalize(vec3f(nearest(p+vec3f(e,0.,0.)).x-nearest(p-vec3f(e,0.,0.)).x,nearest(p+vec3f(0.,e,0.)).x-nearest(p-vec3f(0.,e,0.)).x,nearest(p+vec3f(0.,0.,e)).x-nearest(p-vec3f(0.,0.,e)).x));
  return vec4f(surface(p,n,vec3f(.3,.22,.16),jitter),hit);
 }
 if t<1e29{
  let p=o+d*t;color=surface(p,vec3f(0.,1.,0.),floor_color(p,t),jitter);
  // The floor ends softly in the distance.
  let far=length(p.xz-.5*(view.range_low.xz+view.range_high.xz))/view.lines.z;
  return vec4f(mix(color,view.back.rgb*view.horizon.rgb,smoothstep(1.5,7.,far)),t);
 }
 return vec4f(haze,1e30);
}
fn hg(c:f32,g:f32)->f32{let q=1.+g*g-2.*g*c;return (1.-g*g)/(12.566*q*sqrt(q));}
fn around_at(p:vec3f)->vec3f{
 let q=p*.5-.5;let base=floor(q);let f=q-base;let c=vec3i(base);
 var sum=vec3f(0.);var all_of=0.;
 let taps=sample_taps(f.z);
 for(var k=0;k<taps;k++){
  let o=vec3i(k&1,(k>>1u)&1,k>>2u);let w=select(1.-f,f,o==vec3i(1));let s=c+o;
  let b=brick_at(s>>vec3u(2u));
  if b!=0u{let l=s&vec3i(3);let v=w.x*w.y*w.z;sum+=v*around[(b-1u)*64u+u32(l.x+4*(l.y+4*l.z))].rgb;all_of+=v;}
 }
 return sum/max(all_of,1e-4);
}
fn shade_at(p:vec3f)->f32{
 let q=p-.5;let base=floor(q);let f=q-base;let c=vec3i(base);
 var sum=0.;var all_of=0.;
 let taps=sample_taps(f.z);
 for(var k=0;k<taps;k++){
  let o=vec3i(k&1,(k>>1u)&1,k>>2u);let w=select(1.-f,f,o==vec3i(1));let s=c+o;
  let b=brick_at(s>>vec3u(3u));
  if b!=0u{let v=w.x*w.y*w.z;sum+=v*shade[(b-1u)*512u+inside(s&vec3i(7))];all_of+=v;}
 }
 return sum/max(all_of,1e-4);
}
fn ramp(x:f32)->vec3f{
 // Dark blue, violet, orange, pale yellow: brighter is more, also in grey.
 let t=clamp(x,0.,1.);
 let c=array<vec3f,6>(vec3f(.02,.02,.06),vec3f(.16,.05,.35),vec3f(.5,.1,.42),vec3f(.85,.28,.2),vec3f(.98,.62,.12),vec3f(1.,.97,.75));
 let i=min(u32(t*5.),4u);return mix(c[i],c[i+1u],t*5.-f32(i));
}
fn motion_near(p:vec3f)->vec4f{
 let c=vec3i(floor(p));let b=brick_at(c>>vec3u(3u));
 if b==0u{return vec4f(0.);}
 let i=(b-1u)*512u+inside(c&vec3i(7));
 let row=draw_items[draw_items[0].w+i/2u];
 let m=select(row.xy,row.zw,(i&1u)!=0u);return vec4f(unpack2x16float(m.x),unpack2x16float(m.y));
}
fn reading(channel:u32,p:vec3f)->f32{
 switch channel{
  case 1u:{return gas_at(p).x;}
  case 2u:{return gas_at(p).y;}
  case 3u:{return gas_at(p).z;}
  case 4u:{return length(motion_near(p).xyz);}
  case 5u:{return motion_near(p).w;}
  default:{return gas_at(p).w;}
 }
}
fn film(x:vec3f)->vec3f{
 let r=max(x*view.fire.w,vec3f(0.));
 // As `film_spill` in the engine's `screen.wgsl`.
 let over=.02*max(r-vec3f(2.),vec3f(0.));
 let v=r+vec3f(.5*over.g+.3*over.b,over.r+over.b,.6*over.r+.5*over.g);
 let c=clamp(v*(2.51*v+.03)/(v*(2.43*v+.59)+.14),vec3f(0.),vec3f(1.));
 return select(1.055*pow(c,vec3f(1./2.4))-.055,c*12.92,c<vec3f(.0031308));
}
@compute @workgroup_size(8,8) fn draw(@builtin(global_invocation_id) id:vec3u){
 let width=view.frame.x;let height=u32(view.lines.y);let y=id.y+view.frame.y;
 if id.x>=width||y>=height{return;}
 let r=hash(vec3u(id.x,y,view.frame.z));let s=view.frame.z;
 let sub=fract(vec2f(.5,.5)+f32(s)*vec2f(.754877669,.569840296));
 let uv=(vec2f(f32(id.x),f32(y))+sub)/vec2f(f32(width),f32(height))*2.-1.;
 let d=normalize(view.ahead.xyz+view.right.xyz*uv.x*view.eye.w*view.right.w-view.up.xyz*uv.y*view.eye.w);
 let o=view.eye.xyz;let code=u32(view.up.w);let channel=code&31u;let h=view.low.w;
 var color=vec3f(0.);var alpha=1.;
 // Bumps are finer than cells.
 let stride=select(1.,.5,view.detail.x>0.);
 let oc=to_cells(o);let span=through(oc,d);
 if channel==0u{
  let back=behind(o,d,r.y);
  let end=min(span.to,back.w/h);
  var left=vec3f(1.);var t=span.from_;
  let cosine=dot(d,view.sun.xyz);
  let ahead=.75*hg(cosine,view.sun.w)+.25*hg(cosine,-.25);
  for(var n=0;n<3000&&t<end;n++){
   let start=oc+d*t;
   if brick_at(vec3i(floor(start/8.)))==0u{t+=brick_end(start,d);continue;}
   let p=start+d*r.x*stride;let g=fine_at(p);let thick=dim(g);
   if thick>1e-4{
    let sun=sun_at(p,fract(r.z+f32(n)*.618034));
    let light=view.sunlight.rgb*ahead*exp(-sun)+round_at(p);
    let scatter=view.smoke.w*g.x*view.smoke.rgb;
    let clear=exp(-thick*h*stride);
    color+=left*(1.-clear)/thick*(scatter*light+glow(g));
    left*=clear;
    if left.x<.003{break;}
   }
   t+=stride;
  }
  color+=left*back.rgb;
  color=film(color);
 }else if channel==9u{
  var left=1.;var t=span.from_;
  for(var n=0;n<3000&&t<span.to;n++){
   let start=oc+d*t;
   if brick_at(vec3i(floor(start/8.)))==0u{t+=brick_end(start,d);continue;}
   let p=start+d*r.x*stride;let g=fine_at(p);let thick=dim(g);
   if thick>1e-4{
    let clear=exp(-thick*h*stride);
    let lit=round_at(p);
    let own=glow(g);
    color+=left*(1.-clear)/thick*(view.smoke.w*g.x*view.smoke.rgb*lit+own);
    left*=clear;
    if left<.003{break;}
   }
   t+=stride;
  }
  alpha=1.-left;
 }else if channel==7u||channel==8u{
  // What the gas throws back of either light, beside the 0.42 of the sun and
  // the 0.67 of the sky that white gas throws back where a sheet holds 1.
  var left=1.;var t=span.from_;var hot=0.;
  // What a collider hides from here, if the film is to fit one side of it.
  var end=span.to;
  if code>=32u&&t<end{let from_=max(t*h,0.);end=min(end,(from_+meet(o+d*from_,d,(end-t)*h+h))/h);}
  for(var n=0;n<3000&&t<end;n++){
   let start=oc+d*t;
   if brick_at(vec3i(floor(start/8.)))==0u{t+=brick_end(start,d);continue;}
   let p=start+d*r.x*stride;let g=fine_at(p);let thick=dim(g);
   if thick>1e-4{
    let clear=exp(-thick*h*stride);let part=left*(1.-clear);
    let light=round_at(p);
    color+=part*vec3f((exp(-sun_at(p,fract(r.z+f32(n)*.618034)))/12.566+light.r)/.42,0.,light.b/.67);
    hot+=part*clamp((g.y-300.)/1700.,0.,1.);
    left*=clear;
    if left<.003{break;}
   }
   t+=stride;
  }
  alpha=1.-left;
  color=vec3f(color.r,hot,color.b);
 }else if channel==6u{
  // A cut through the middle: smoke grey, heat in color, bricks in outline.
  let m=to_cells(.5*(view.range_low.xyz+view.range_high.xyz));
  let t=dot(m-oc,view.ahead.xyz)/dot(d,view.ahead.xyz);let p=oc+d*t;
  color=vec3f(.05,.055,.065);
  if t>0.&&brick_at(vec3i(floor(p/8.)))!=0u{
   let g=gas_at(p);
   let a=clamp(g.x/view.ahead.w,0.,1.);
   color=vec3f(.09,.1,.12)+vec3f(.6)*sqrt(a);
   color=mix(color,ramp(.25+.75*g.y/max(view.zenith.w,1.)),clamp(g.y/max(view.zenith.w,1.)*4.,0.,.85));
   color+=vec3f(.1,.35,.6)*clamp(g.z,0.,1.);
   let e=abs(fract(p/8.+.5)-.5)*8.;let n=abs(view.ahead.xyz);
   let edge=min(select(e.x,9.,n.x>.7),min(select(e.y,9.,n.y>.7),select(e.z,9.,n.z>.7)));
   color=mix(color,vec3f(.2,.5,.75),.35*(1.-smoothstep(.0,.25,edge)));
  }
 }else{
  var top=0.;var t=span.from_+r.x*stride;
  for(var n=0;n<3000&&t<span.to;n++){
   let p=oc+d*t;let b=brick_at(vec3i(floor(p/8.)));
   if b==0u{t+=brick_end(p,d);continue;}
   let v=reading(channel,p);
   if channel==1u{top+=v*h;}else{top=max(top,v);}
   t+=1.;
  }
  color=ramp(top/view.ahead.w);
 }
 image[id.x+y*width]+=vec4f(color,alpha)/f32(view.frame.w);
}
