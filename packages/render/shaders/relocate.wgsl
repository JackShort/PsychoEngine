// The vertices of a page have moved. Its plain indices name their blocks, so
// each gets the same step added, where it lies after the copy.
@group(0) @binding(0) var<storage,read_write> indices:array<u32>;
// First index, how many, and the step (wrapping).
@group(0) @binding(1) var<uniform> job:vec4u;
@compute @workgroup_size(256)
fn rebase(@builtin(global_invocation_id) id:vec3u){
  if id.x<job.y{indices[job.x+id.x]+=job.z;}
}
