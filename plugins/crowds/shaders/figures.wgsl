// Articulated low-poly figures for the medium visual tier. Body axes are +Y up, +Z forward.
struct Vertex {
 @builtin(position) p:vec4f,
 @location(0) world:vec3f,
 @location(1) previous:vec3f,
 @location(2) color:vec3f,
 @location(3) normal:vec3f,
 @location(4) gloss:f32,
}
struct Segment { a:vec3f, b:vec3f, radii:vec2f, pigment:vec3f, gloss:f32 }
fn piece(a:vec3f,b:vec3f,start:f32,end:f32,tint:vec3f)->Segment{
 return Segment(a,b,vec2f(start,end),tint,.05);
}
fn mixSeed(x:f32)->f32{return fract(x*0.61803399+.37);}
fn person(i:u32,style:u32,shirt:vec3f,seed:f32,stride:f32,moving:f32)->Segment{
 let direction=select(1.,-1.,(i%2u)==0u);
 let side=direction*.113;
 let time=stride*6.283185;
 let phase=sin(time)*direction;
 let lift=max(0.,cos(time)*direction);
 let rise=.026*moving*abs(cos(time));
 let uniform=style==1u;
 let sitting=style==7u;
 let coat=shirt*mix(.75,1.26,mixSeed(seed*1.51));
 let skin=mix(vec3f(.22,.083,.047),vec3f(.89,.53,.33),mixSeed(seed*.96));
 let shoes=vec3f(.038,.022,.021);
 let dark=vec3f(.033,.047,.065)+coat*.045;
 let cloth=select(dark,coat*.28,uniform);
 let stripe=select(mix(coat,vec3f(.86,.8,.69),.72),vec3f(.82,.395,.066),uniform);
 let metal=vec3f(.23,.289,.34);
 let hair=vec3f(.048,.022,.013)*(1.+mixSeed(seed)*1.9);
 let y=rise-select(0.,.39,sitting);
 let hip=vec3f(side,y-.064,0.);
 let ankle=select(vec3f(side,-.817+.128*lift*moving,phase*.28*moving),
                 vec3f(side,-.817,.37),sitting);
 let knee=select((hip+ankle)*.5+vec3f(0.,.024,.04+.11*lift*moving),vec3f(side,y-.095,.35),sitting);
 let shoulder=vec3f(direction*.221,y+.424,.029);
 let elbow=shoulder+vec3f(direction*.038,-.238,-.056-phase*.128*moving);
 let hand=elbow+vec3f(-direction*.023,-.189,.126-phase*.065*moving);
 if(i<2u){return piece(hip,knee,.102,.080,cloth);}
 if(i<4u){return piece(knee,ankle,.081,.055,select(cloth,shoes,uniform));}
 if(i<6u){return piece(ankle+vec3f(0.,-.019,-.064),ankle+vec3f(0.,-.019,.131),.081,.055,shoes);}
 if(i<8u){return piece(shoulder,elbow,.098,.073,coat);}
 if(i<10u){return piece(elbow,hand,.076,.049,select(skin,cloth,uniform));}
 if(i<12u){return piece(hand+vec3f(0.,.027,-.02),hand+vec3f(0.,-.073,.043),.053,.045,skin);}
 if(i==12u){return piece(vec3f(0.,y-.14,0.),vec3f(0.,y+.10,0.),.222,.182,coat*.62);}
 if(i==13u){return piece(vec3f(0.,y+.08,0.),vec3f(0.,y+.467,.028),.177,.239,coat);}
 if(i==14u){return piece(vec3f(0.,y+.043,0.),vec3f(0.,y+.113,0.),.2,.193,select(dark,stripe,uniform));}
 if(i==15u){return piece(vec3f(0.,y+.433,.03),vec3f(0.,y+.565,.033),.241,.108,select(coat*.86,metal,uniform));}
 if(i==16u){return piece(vec3f(0.,y+.506,.038),vec3f(0.,y+.61,.038),.088,.095,skin*.73);}
 if(i==17u){return piece(vec3f(0.,y+.573,.048),vec3f(0.,y+.765,.033),.102,.146,skin);}
 if(i==18u){return piece(vec3f(0.,y+.691,.151),vec3f(0.,y+.654,.184),.018,.014,skin);}
 if(i==19u){return piece(vec3f(0.,y+.734,.018),vec3f(0.,y+.858,.008),.149,.09,select(hair,metal,uniform));}
 if(i==20u){return piece(vec3f(0.,y+.717,.018),vec3f(0.,y+.754,.018),select(.147,.174,uniform),.151,select(hair,stripe,uniform));}
 if(i==21u){return piece(vec3f(-.146,y+.426,.215),vec3f(.127,y+.107,.172),.027,.023,stripe);}
 if(i==22u){return piece(vec3f(0.,y+.12,-.192),vec3f(0.,y+.457,-.221),.096,.072,cloth*.81);}
 if(i==23u){return piece(vec3f(-.015,y+.276,.252),vec3f(-.015,y+.34,.252),.039,.039,stripe);}
 if(i<26u){return piece(vec3f(.045*direction,y+.678,.153),vec3f(.045*direction,y+.699,.155),.011,.009,shoes);}
 if(i<28u){return piece(vec3f(.029*direction,y+.706,.157),vec3f(.062*direction,y+.703,.146),.007,.006,hair);}
 if(i==28u){return piece(vec3f(-.034,y+.624,.151),vec3f(.034,y+.624,.151),.005,.005,skin*.36);}
 if(i==29u){return piece(vec3f(0.,y+.72,-.069),vec3f(0.,y+.621,-.07),.104,.082,select(hair,metal*.47,uniform));}
 if(i==30u){return piece(vec3f(0.,y+.855,.01),vec3f(0.,y+.9,.01),.057,.017,select(hair,stripe,uniform));}
 return piece(vec3f(-.076,y+.05,.185),vec3f(-.076,y+.112,.185),.026,.031,stripe);
}
fn animal(i:u32,bird:bool,tint:vec3f,seed:f32,gait:f32)->Segment{
 let s=select(1.,-1.,i%2u==0u);
 let wing=sin(gait*9.+seed+oe.clock.x*3.15);
 let shadow=tint*.29+vec3f(.018,.025,.03);
 let stripe=mix(tint,vec3f(.96,.88,.69),.79);
 let detail=vec3f(.79,.26,.04);
 if(i==0u){return piece(vec3f(0.,0.,-.11),vec3f(0.,.018,.2),.112,.075,tint);}
 if(i==1u){return piece(vec3f(0.,0.,-.31),vec3f(0.,0.,-.10),.023,.113,shadow);}
 if(i==2u){return piece(vec3f(0.,-.036,-.09),vec3f(0.,-.036,.145),.092,.072,stripe);}
 if(i==3u){return piece(vec3f(0.,.011,.129),vec3f(0.,select(.021,.095,bird),.242),.094,.059,shadow);}
 if(i==4u){return piece(vec3f(0.,select(.008,.084,bird),.213),vec3f(0.,select(.02,.073,bird),select(.277,.359,bird)),.044,.005,select(tint,detail,bird));}
 if(i<7u){return piece(vec3f(s*.058,select(.051,.088,bird),.217),vec3f(s*.069,select(.051,.088,bird),.22),.014,.015,vec3f(.006));}
 if(bird){
  let elbow=vec3f(.34*s,.11+.206*wing,.072);
  let tip=vec3f(.691*s,.076+.351*wing,-.07-.05*wing);
  if(i<9u){return piece(vec3f(.054*s,.053,.062),elbow,.086,.036,tint);}
  if(i<11u){return piece(elbow,tip,.046,.005,shadow);}
  if(i<13u){return piece(vec3f(.081*s,.044,-.043),elbow-vec3f(0.,.012,.067),.081,.049,shadow);}
  if(i<15u){return piece(elbow-vec3f(0.,.012,.067),tip-vec3f(.11*s,.001,.088),.051,.002,tint);}
  if(i<17u){return piece(vec3f(0.,.018,-.205),vec3f(.084*s,.011,-.414),.041,.049,shadow);}
 }else{
  let tail=vec3f(.082*wing,0.,-.45);
  if(i<9u){return piece(vec3f(0.,0.,-.237),tail+vec3f(0.,.137*s,0.),.046,.016,detail);}
  if(i<11u){return piece(vec3f(.08*s,-.029,.094),vec3f(.178*s,-.07-.05*wing,-.031),.043,.008,tint);}
  if(i==11u){return piece(vec3f(0.,.074,-.012),vec3f(0.,.186,-.146),.042,.003,detail);}
 }
 return piece(vec3f(0.),vec3f(0.,.001,0.),0.,0.,shadow);
}
@vertex fn vs_main(@builtin(vertex_index) vi:u32,@builtin(instance_index) ii:u32)->Vertex{
 var out:Vertex;
 if(ii>=u32(records[0].x)){
  out.p=vec4f(4.,4.,4.,1.);return out;
 }
 let k=ii*4u+1u;
 let first=records[k];let gait=records[k+1u];let color=records[k+2u];let delta=records[k+3u];
 let style=u32(first.w);
 let seed=delta.w;
 let medium=levels[u32(seed)-1u].x>1.;
 let stride=gait.w;
 let facing=normalize(gait.xyz);
 let sx=normalize(cross(select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(facing.y)>.985),facing));
 let sy=cross(facing,sx);
 let frame=mat3x3f(sx,sy,facing);
 let id=vi/96u;
 let sector=(vi/12u)%8u;
 if(medium&&(sector>=4u||id>20u)){out.p=vec4f(4.,4.,4.,1.);return out;}
 if((style==3u||style==4u)&&id>16u){out.p=vec4f(4.,4.,4.,1.);return out;}
 var seg:Segment;
 if(style==3u||style==4u){
  seg=animal(id,style==3u,color.xyz,seed,stride);
 }else{
  seg=person(id,style,color.xyz,seed,stride,clamp(length(delta.xyz)*43.,0.,1.));
 }
 let axis=normalize(seg.b-seg.a);
 let t=normalize(cross(axis,select(vec3f(0.,0.,1.),vec3f(0.,1.,0.),abs(axis.z)>.94)));
 let s=cross(axis,t);
 let j=vi%12u;
 let upper=j==1u||j==2u||j==4u||j>=9u;
 let center=j==6u||j==9u;
 let end=j==2u||j==4u||j==5u||j==8u||j==11u;
 let angle=(f32(sector)+select(0.,1.,end))*select(.7853981634,1.570796327,medium);
 let radial=cos(angle)*t+sin(angle)*s;
 let offset=select(seg.a,seg.b,upper)+radial*select(select(seg.radii.x,seg.radii.y,upper),0.,center);
 let radialNormal=normalize(radial+axis*(seg.radii.x-seg.radii.y)/max(.01,length(seg.b-seg.a)));
 let normal=select(radialNormal,select(-axis,axis,upper),j>=6u);
 let root=first.xyz-delta.xyz*(1.-oe.clock.w);
 out.world=root+frame*offset*color.w;
 out.previous=out.world-delta.xyz;
 out.p=oe.clip*vec4f(out.world,1.);
 out.normal=frame*normal;
 out.color=seg.pigment*mix(.7,1.,smoothstep(-.93,.05,offset.y));
 out.gloss=seg.gloss;
 return out;
}
@fragment fn fs_main(in:Vertex)->OESurface{
 let n=normalize(in.normal);
 let l=normalize(oe.sun.xyz);
 let eye=normalize(oe.eye.xyz-in.world);
 let sky=vec3f(.37,.44,.59)*(.78+.35*n.y)*oe.direct.w;
 let sun=oe_shadow_visibility(in.world,n);
 let lamp=max(0.,dot(n,l))*oe.direct.rgb*.32*sun;
 var nearby=vec3f(0.);
 // oe:repeat 8 lampIndex
 let sample=oe_local_light(in.world,n,lampIndex);
 nearby+=sample.radiance*sample.cosine;
 // oe:end
 let gleam=pow(max(0.,dot(normalize(l+eye),n)),24.)*in.gloss*sun*clamp(dot(oe.direct.rgb,vec3f(.1063,.3576,.0361)),0.,1.);
 let rim=pow(1.-abs(dot(eye,n)),3.)*.056;
 let lit=in.color*(sky+lamp*.79+vec3f(.125,.091,.071)*min(oe.direct.w,1.)+nearby*.318309886)+vec3f(gleam+rim);
 return oe_surface(lit,in.world,in.previous,.15);
}
