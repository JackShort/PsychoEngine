// What each half brick holds, for the next step and for the report. Smoke that
// was thinned because it swells counts as before, as it fills more room now.
struct Measure{
 most:vec4f,     // smoke, heat, fuel, flame
 sums:vec4f,     // smoke after drifting and before, fuel, cells of gas
 flow:vec4f,     // highest speed along an axis, sum of squares of what still swells,
                 // rows of the brick that can be seen, 8 bits for x, y and z each,
                 // sum of squares of what swelled before the pressure
 warm:vec4f,     // heat after drifting and before, cold counting as much as warmth,
                 // sum of squares of how the speed changes over a metre in the gas, and the gas
}
@group(0) @binding(4) var<storage,read> kinds:array<u32>;
@group(0) @binding(5) var<storage,read> gas:array<vec4f>;
@group(0) @binding(6) var<storage,read> earlier:array<vec4f>;
@group(0) @binding(7) var<storage,read> flow:array<vec4f>;
@group(0) @binding(8) var<storage,read> swell:array<f32>;
@group(0) @binding(9) var<storage,read_write> measures:array<Measure>;
@group(0) @binding(10) var<storage,read> want:array<f32>;
var<workgroup> rows:array<Measure,256>;
@compute @workgroup_size(8,8,4) fn measure(id:Id,@builtin(local_invocation_index) n:u32){
 let b=brick(id);let c=spot(id);let i=b*512u+inside(c);
 let g=gas[i];let v=flow[i];
 var left=0.;
 let live=kinds[i]==GAS;
 if live{
  left=flow[cell(b,c+AXES[0])].x-v.x+flow[cell(b,c+AXES[1])].y-v.y+flow[cell(b,c+AXES[2])].z-v.z-step.h*swell[i];
 }
 // Thick enough to show over the width of a brick, or glowing.
 var seen=0.;
 if g.x>bitcast<f32>(step.counts.w)||g.w>.03{seen=f32((1u<<u32(c.x))|(256u<<u32(c.y))|(65536u<<u32(c.z)));}
 // How fast the gas pulls out of shape what drifts in it.
 let much=min(g.x+g.w,1.);var pull=0.;
 if live&&much>.02{for(var a=0u;a<3u;a++){let e=(flow[cell(b,c+AXES[a])].xyz-flow[cell(b,c-AXES[a])].xyz)/(2.*step.h);pull+=dot(e,e);}}
 let fast=max(abs(v.x),max(abs(v.y),abs(v.z)));
 rows[n]=Measure(vec4f(g.x,abs(g.y),g.z,g.w),vec4f(g.x,earlier[i].x*exp(swell[i]*step.dt),g.z,select(0.,1.,live)),vec4f(fast,left*left,seen,want[i]*want[i]),vec4f(abs(g.y),abs(earlier[i].y)*exp(swell[i]*step.dt),much*pull,much));
 workgroupBarrier();
 // Halves in turn: 256 rows become 4 in each of the first invocations.
 for(var size=128u;size>0u;size/=2u){
  if n<size{
   let o=rows[n+size];let m=rows[n];
   rows[n]=Measure(max(m.most,o.most),m.sums+o.sums,vec4f(max(m.flow.x,o.flow.x),m.flow.y+o.flow.y,f32(u32(m.flow.z)|u32(o.flow.z)),m.flow.w+o.flow.w),m.warm+o.warm);
  }
  workgroupBarrier();
 }
 if n==0u&&b>=2u{measures[(id.group.x+id.group.y*32768u)*2u+id.group.z]=rows[0];}
}
