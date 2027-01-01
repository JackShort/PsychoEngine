// Lets the draws of the cluster cut name the finer triangles that a plugin
// made. See refined.blood.
struct Job{
  place:array<vec4f,3>,
  row:u32,relief:u32,flags:u32,grid:i32,
  uv:vec4f,
  height:f32,centre:f32,spread:f32,limit:f32,
  reach:f32,stretch:f32,near:f32,spare:u32,
}
struct Draw{count:u32,instances:u32,first:u32,base:i32,instance:u32}
@group(0) @binding(0) var<storage,read> jobs:array<Job>;
// How many indices a job got, and where they begin.
@group(0) @binding(1) var<storage,read> found:array<vec2u>;
@group(0) @binding(2) var<storage,read_write> draws:array<Draw>;
@compute @workgroup_size(64) fn name_refined(@builtin(global_invocation_id) id:vec3u){
  if id.x>=arrayLength(&found){return;}
  let own=found[id.x];
  let row=jobs[id.x].row;
  // The cut leaves nothing of a piece that something hides.
  if own.x==0u||row>=arrayLength(&draws)||draws[row].count==0u{return;}
  draws[row].count=own.x;
  draws[row].first=own.y;
}
