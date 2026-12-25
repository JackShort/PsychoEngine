// Lead the gas toward an earlier state, for a loop without a seam.
struct Lead{share:f32,unused_a:f32,unused_b:f32,unused_c:f32}
@group(0) @binding(4) var<uniform> lead:Lead;
@group(0) @binding(5) var<storage,read> goal:array<vec4f>;
@group(0) @binding(6) var<storage,read_write> now:array<vec4f>;
@compute @workgroup_size(8,8,4) fn lead_to(id:Id){
 let b=brick(id);if b<2u{return;}
 let i=b*512u+inside(spot(id));
 // Exactly the goal at the end, not almost.
 if lead.share>=1.{now[i]=goal[i];}else{now[i]=mix(now[i],goal[i],lead.share);}
}
