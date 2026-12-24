// New bricks begin as still air.
@group(0) @binding(4) var<storage,read_write> gas:array<vec4f>;
@group(0) @binding(5) var<storage,read_write> flow:array<vec4f>;
@group(0) @binding(6) var<storage,read_write> pressure:array<f32>;
@compute @workgroup_size(8,8,4) fn fresh(id:Id){
 let b=brick(id);if b<2u{return;}
 let i=b*512u+inside(spot(id));
 gas[i]=vec4f(0.);flow[i]=vec4f(step.wind.xyz,0.);pressure[i]=0.;
}
