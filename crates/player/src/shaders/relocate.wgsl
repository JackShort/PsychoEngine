// Rebase one relocated cluster page's indices. The page's index range was
// copied to scratch first, so the source and the window never alias, even
// when the destination overlaps where the page used to be.
@group(0) @binding(0) var<storage,read> moved:array<u32>;
@group(0) @binding(1) var<storage,read_write> window:array<u32>;
// Index count, vertex shift (wrapping), first word inside the window.
@group(0) @binding(2) var<uniform> job:vec4u;
@compute @workgroup_size(64)
fn rebase(@builtin(global_invocation_id) id:vec3u){
  let i=id.x;
  if i>=job.x{return;}
  window[job.z+i]=moved[i]+job.y;
}
