// Pictures of a volume. Light goes from the sun and the sky through the smoke,
// fire glows as a black body, and what smoke scatters lights other smoke.
struct View{
 eye:vec4f,       // place; w: half the height of the picture at distance 1
 right:vec4f,     // w: width over height
 up:vec4f,        // w: channel
 ahead:vec4f,     // w: most on the scale of the channel
 low:vec4f,       // first brick of the table, in metres; w: cell
 size:vec4i,      // bricks of the table; w: colliders
 range_low:vec4f, // where there is any gas; w: floor
 range_high:vec4f,// w: whether there is a floor
 sun:vec4f,       // toward it; w: sideways lean of the phase
 sunlight:vec4f,
 zenith:vec4f,
 horizon:vec4f,
 smoke:vec4f,     // share scattered; w: optical depth of a metre of smoke 1
 fire:vec4f,      // brightness, added kelvin, air in kelvin, exposure
 frame:vec4u,     // width, first row, sample, samples
 lines:vec4f,     // metres between lines of the floor, height of the picture, round, lamps
 sky:vec4f,       // light from below; w: how much of it the ground throws back
 back:vec4f,      // how bright the sky is behind the stage; w: share of light that spreads as if it went on straight
 detail:vec4f,    // width of the largest bumps in metres, how deep they go in cells, how much finer ones count, how sharp the edge is
 turns:vec4f,     // how much either set of marks counts
 flames:vec4f,    // how far flames are drawn out into streaks, how much cooler a crease is
}
@group(0) @binding(0) var<uniform> view:View;
@group(0) @binding(1) var<storage,read> table:array<u32>;
@group(0) @binding(2) var<storage,read> most:array<vec4f>;
@group(0) @binding(3) var<storage,read> gas:array<vec2u>;

fn hash(v:vec3u)->vec3f{
 var x=v*1664525u+1013904223u;
 x.x+=x.y*x.z;x.y+=x.z*x.x;x.z+=x.x*x.y;x^=x>>vec3u(16u);
 x.x+=x.y*x.z;x.y+=x.z*x.x;x.z+=x.x*x.y;
 return vec3f(x>>vec3u(8u))/16777216.;
}
// The number of the brick at a position in bricks, plus one. 0 is none.
fn brick_at(p:vec3i)->u32{
 if any(p<vec3i(0))||any(p>=view.size.xyz){return 0u;}
 return table[u32(p.x+view.size.x*(p.y+view.size.y*p.z))];
}
fn inside(c:vec3i)->u32{return u32(c.x+8*(c.y+8*c.z));}
fn gas_of(i:u32)->vec4f{let g=gas[i];return vec4f(unpack2x16float(g.x),unpack2x16float(g.y));}
// Positions from here on are in cells of the table.
fn gas_near(p:vec3f)->vec4f{
 let c=vec3i(floor(p));let b=brick_at(c>>vec3u(3u));
 if b==0u{return vec4f(0.);}
 return gas_of((b-1u)*512u+inside(c&vec3i(7)));
}
// Trilinear taps 4..7 belong to the next z plane. On an exact
// slice they all have weight zero. Keep the contributing samples in
// x-first order so the painter rounds them in the same sequence.
fn sample_taps(z:f32)->i32{return select(8,4,z==0.);}
fn gas_at(p:vec3f)->vec4f{
 let q=p-.5;let base=floor(q);let f=q-base;let c=vec3i(base);let l=c&vec3i(7);
 var sum=vec4f(0.);
 let own=brick_at(c>>vec3u(3u));let whole=all(l<vec3i(7));
 if whole&&own==0u{return sum;}
 let taps=sample_taps(f.z);
 for(var k=0;k<taps;k++){
  let o=vec3i(k&1,(k>>1u)&1,k>>2u);
  let w=select(1.-f,f,o==vec3i(1));
  var b=own;if !whole{b=brick_at((c+o)>>vec3u(3u));}
  if b!=0u{sum+=w.x*w.y*w.z*gas_of((b-1u)*512u+inside((c+o)&vec3i(7)));}
 }
 return sum;
}
// Cells blur the end of the gas over three or four of them. It lies where the gas
// is half as thick as it gets around here. No place gets thicker than that.
fn crisp(g:vec4f,most:f32)->vec4f{
 let thick=g.x+g.w;
 if view.detail.w<=0.||thick<1e-4||most<1e-4{return g;}
 let wide=mix(.5,.1,view.detail.w);
 let k=most/thick*smoothstep(.5-wide,.5+wide,thick/most);
 return vec4f(g.x*k,g.y,g.zw*k);
}
struct Span{from_:f32,to:f32}
fn through(o:vec3f,d:vec3f)->Span{
 let far=vec3f(view.size.xyz*8);let e=1./select(d,vec3f(1e-9),abs(d)<vec3f(1e-9));
 let a=-o*e;let b=(far-o)*e;let lo=min(a,b);let hi=max(a,b);
 return Span(max(max(lo.x,lo.y),max(lo.z,0.)),min(hi.x,min(hi.y,hi.z)));
}
// How far it is to the end of the brick at p.
fn brick_end(p:vec3f,d:vec3f)->f32{
 let low=floor(p/8.)*8.;let e=1./select(d,vec3f(1e-9),abs(d)<vec3f(1e-9));
 let t=max((low-p)*e,(low+8.-p)*e);
 return max(min(t.x,min(t.y,t.z)),0.)+.01;
}
fn dim(g:vec4f)->f32{return view.smoke.w*(g.x+g.w);}
fn sky(d:vec3f)->vec3f{return mix(view.horizon.rgb,view.zenith.rgb,smoothstep(-.1,.7,d.y));}
