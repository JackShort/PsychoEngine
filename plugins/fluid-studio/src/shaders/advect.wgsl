// Gas and speed drift with the flow. A step there, the same step back, and the
// difference between the two halves the error (Selle, Fedkiw, Kim, Liu and
// Rossignac 2008). The result stays between the values it came from.
@group(0) @binding(4) var<storage,read> flow:array<vec4f>;
@group(0) @binding(5) var<storage,read> from_:array<vec4f>;
@group(0) @binding(6) var<storage,read> there:array<vec4f>;
@group(0) @binding(7) var<storage,read_write> to:array<vec4f>;
@group(0) @binding(8) var<storage,read> kinds:array<u32>;

// Positions are in cells from the corner of a brick.
struct Corner{base:vec3i,f:vec3f}
fn corner(p:vec3f)->Corner{let q=floor(p);return Corner(vec3i(q),p-q);}
fn weight(f:vec3f,k:i32)->f32{
 let w=select(1.-f,f,vec3<bool>((k&1)!=0,(k&2)!=0,(k&4)!=0));return w.x*w.y*w.z;
}
fn offset(k:i32)->vec3i{return vec3i(k&1,(k>>1u)&1,k>>2u);}
fn speed_of(i:u32,a:u32)->f32{return select(flow[i][a],step.wind[a],i<512u);}
fn along(b:u32,p:vec3f,a:u32)->f32{
 let q=p-select(vec3f(.5),vec3f(0.),vec3u(0u,1u,2u)==vec3u(a));
 let c=corner(q);var sum=0.;
 for(var k=0;k<8;k++){sum=fma(weight(c.f,k),speed_of(cell(b,c.base+offset(k)),a),sum);}
 return sum;
}
fn speed(b:u32,p:vec3f)->vec3f{return vec3f(along(b,p,0u),along(b,p,1u),along(b,p,2u));}
// Where what is at `p` after `way` steps was, by the midpoint rule. Steps are
// chosen so that nothing crosses a whole brick.
fn trace(b:u32,p:vec3f,own:vec3f,way:f32)->vec3f{
 let k=way*step.dt/step.h;
 let half_way=clamp(.5*k*own,vec3f(-3.5),vec3f(3.5));
 // The air outside is taken to stand still. Asked for its speed, a draught
 // would seem to come from where it is, and keep its strength for ever.
 var v=own;
 if kinds[cell(b,vec3i(floor(p-half_way)))]!=AIR{v=speed(b,p-half_way);}
 return clear_way(b,p,p-clamp(k*v,vec3f(-7.),vec3f(7.)));
}
// As far on the way from `p` to `q` as nothing solid stands in between. A wall
// may be one cell thick, and gas must not come from behind it.
fn clear_way(b:u32,p:vec3f,q:vec3f)->vec3f{
 if step.counts.y==0u{return q;}
 let way=q-p;let n=ceil(2.*max(abs(way.x),max(abs(way.y),abs(way.z))));var last=p;
 for(var k=1.;k<=n;k+=1.){
  let s=p+way*(k/n);
  if kinds[cell(b,vec3i(floor(s)))]>=SOLID{return last;}
  last=s;
 }
 return q;
}
struct Mix{value:vec4f,low:vec4f,high:vec4f}
// Solid cells hold no gas, and must not take any from their neighbors.
fn gas_at(b:u32,p:vec3f,back:bool)->Mix{
 let c=corner(p-.5);var sum=vec4f(0.);var all_of=0.;var low=vec4f(1e30);var high=vec4f(-1e30);
 for(var k=0;k<8;k++){
  let i=cell(b,c.base+offset(k));
  if kinds[i]>=SOLID{continue;}
  var v:vec4f;
  if back{v=there[i];}else{v=from_[i];}
  let w=weight(c.f,k);sum=fma(vec4f(w),v,sum);all_of+=w;
  low=min(low,v);high=max(high,v);
 }
 if all_of<1e-4{return Mix(vec4f(0.),vec4f(0.),vec4f(0.));}
 return Mix(sum/all_of,low,high);
}
fn own_speed(b:u32,c:vec3i)->vec3f{
 var v=flow[cell(b,c)].xyz;
 for(var a=0u;a<3u;a++){v[a]=.5*(v[a]+speed_of(cell(b,c+AXES[a]),a));}
 return v;
}
// Whirls smaller than a cell mix its gas with its neighbors', the more the
// faster the flow changes here (Smagorinsky 1963). The drift alone mixes along
// the way that the gas goes and not across it, so flames that rise straight up
// would part into stripes as wide as a cell. `calm` does the same for the
// speed. The square of his constant, 0.24.
const MIXING:f32=.06;
// The share of the difference to each neighbor that is gone after this step.
fn mixing(b:u32,c:vec3i)->f32{
 var s=0.;
 for(var a=0u;a<3u;a++){
  let d=speed_of(cell(b,c+AXES[a]),a)-speed_of(cell(b,c),a);s+=2.*d*d;
  let e=(a+1u)%3u;let A=AXES[a];let E=AXES[e];
  // Across two opposite edges, as differences over two cells miss what
  // changes from one to the next.
  for(var k=0;k<2;k++){
   let q=c+k*(A+E);
   let o=speed_of(cell(b,q),a)-speed_of(cell(b,q-E),a)+speed_of(cell(b,q),e)-speed_of(cell(b,q-A),e);
   s+=.5*o*o;
  }
 }
 return min(MIXING*sqrt(s)*step.dt/step.h,.125);
}
@compute @workgroup_size(8,8,4) fn gas_there(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 if kinds[i]>=SOLID{to[i]=vec4f(0.);return;}
 let p=vec3f(c)+.5;
 to[i]=gas_at(b,trace(b,p,own_speed(b,c),1.),false).value;
}
@compute @workgroup_size(8,8,4) fn gas_back(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 if kinds[i]>=SOLID{to[i]=vec4f(0.);return;}
 let p=vec3f(c)+.5;let own=own_speed(b,c);
 let came=gas_at(b,trace(b,p,own,1.),false);
 let again=gas_at(b,trace(b,p,own,-1.),true).value;
 var out=clamp(there[i]+.5*(from_[i]-again),came.low,came.high);
 let share=mixing(b,c);
 for(var a=0u;a<3u;a++){for(var k=-1;k<2;k+=2){let j=cell(b,c+k*AXES[a]);if j>=512u&&kinds[j]<SOLID{out+=share*(there[j]-there[i]);}}}
 // Diffusion uses the transported field. The correction can leave less
 // material than that flux removes. Keep temperature relative to ambient
 // signed, and let non-finite errors propagate to the solver diagnostics.
 let finite=(bitcast<vec4u>(out)&vec4u(0x7f800000u))!=vec4u(0x7f800000u);
 to[i]=select(out,vec4f(0.),finite&(out<vec4f(0.))&vec4<bool>(true,false,true,true));
}
fn flow_at(b:u32,p:vec3f,a:u32,back:bool)->vec3f{
 let q=p-select(vec3f(.5),vec3f(0.),vec3u(0u,1u,2u)==vec3u(a));
 let c=corner(q);var sum=0.;var low=1e30;var high=-1e30;
 for(var k=0;k<8;k++){
  let i=cell(b,c.base+offset(k));
  var v=step.wind[a];
  if i>=512u{if back{v=there[i][a];}else{v=from_[i][a];}}
  sum=fma(weight(c.f,k),v,sum);low=min(low,v);high=max(high,v);
 }
 return vec3f(sum,low,high);
}
// The whole speed at the middle of a low side.
fn side_speed(b:u32,c:vec3i,a:u32)->vec3f{
 var v=vec3f(0.);
 for(var k=0u;k<3u;k++){
  if k==a{v[k]=flow[cell(b,c)][k];continue;}
  let d=c-AXES[a];
  v[k]=.25*(speed_of(cell(b,c),k)+speed_of(cell(b,c+AXES[k]),k)+speed_of(cell(b,d),k)+speed_of(cell(b,d+AXES[k]),k));
 }
 return v;
}
// Waves of two cells are nothing the cells can carry: they stand as combs in
// slow gas, and the swirl feeds on them. Fourth differences single them out. A
// wave of eight cells loses a fiftieth of what one of two cells loses.
const CALM=.12;
fn calm(b:u32,c:vec3i)->vec4f{
 let m=from_[cell(b,c)].xyz;var sum=vec3f(0.);
 for(var a=0u;a<3u;a++){
  let e=AXES[a];
  let one=wind_or(cell(b,c-e))+wind_or(cell(b,c+e));
  let left=wind_or(cell(b,c-2*e));let right=wind_or(cell(b,c+2*e));
  // Fourth difference in the order used by the reference solver.
  var d=fma(vec3f(6.),m,left-4.*one)+right;
  // Along its own axis the pressure takes care of a speed.
  d[a]=0.;
  sum+=cell_terms(d);
 }
 return vec4f(CALM/16.*sum,0.);
}
fn wind_or(i:u32)->vec3f{return select(from_[i].xyz,step.wind.xyz,i<512u);}
@compute @workgroup_size(8,8,4) fn flow_there(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);var out=vec4f(0.);
 for(var a=0u;a<3u;a++){
  var p=vec3f(c)+.5;p[a]-=.5;
  out[a]=flow_at(b,trace(b,p,side_speed(b,c,a),1.),a,false).x;
 }
 to[b*512u+inside(c)]=out;
}
@compute @workgroup_size(8,8,4) fn flow_back(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);var out=vec4f(0.);
 for(var a=0u;a<3u;a++){
  var p=vec3f(c)+.5;p[a]-=.5;let own=side_speed(b,c,a);
  let came=flow_at(b,trace(b,p,own,1.),a,false);
  let again=flow_at(b,trace(b,p,own,-1.),a,true).x;
  out[a]=clamp(there[i][a]+.5*(from_[i][a]-again),came.y,came.z);
 }
 to[i]=out-calm(b,c);
}
// Marks that drift with the gas: how far it has come since they were laid, in
// metres. Gas counts far more than the air it draws in, or fresh air would tear
// the marks at the edge. `from_` and `there` hold the two sets.
@group(0) @binding(9) var<storage,read_write> also:array<vec4f>;
@group(0) @binding(10) var<storage,read> gas:array<vec4f>;
@compute @workgroup_size(8,8,4) fn carry(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 if kinds[i]>=SOLID{to[i]=vec4f(0.);also[i]=vec4f(0.);return;}
 let p=vec3f(c)+.5;let q=trace(b,p,own_speed(b,c),1.);
 let k=corner(q-.5);var one=vec3f(0.);var two=vec3f(0.);var all_of=0.;
 for(var n=0;n<8;n++){
  let j=cell(b,k.base+offset(n));
  if kinds[j]>=SOLID{continue;}
  let g=gas[j];let w=weight(k.f,n)*(1e-4+g.x+g.z+g.w);
  one=fma(vec3f(w),from_[j].xyz,one);two=fma(vec3f(w),there[j].xyz,two);all_of+=w;
 }
 let way=(p-q)*step.h;let all_=max(all_of,1e-9);
 to[i]=vec4f(step.clear.y*(one/all_+way),0.);also[i]=vec4f(step.clear.z*(two/all_+way),0.);
}
