// Move the light probes along when a streamed world moves its origin. A record
// keeps the place of its probe in its first three words: see Probe in light.wgsl.
// Both copies hold the same between two frames.
struct Record{pos:vec4u,light:array<vec4u,3>}
@group(0) @binding(0) var<storage,read_write> field:array<Record>;
@group(0) @binding(1) var<storage,read_write> next_field:array<Record>;
@group(0) @binding(2) var<uniform> by:vec4f;
@compute @workgroup_size(64) fn carry_probes(@builtin(global_invocation_id) id:vec3u){
    if id.x>=arrayLength(&field){return;}
    let old=field[id.x].pos;
    let pos=vec4u(bitcast<vec3u>(bitcast<vec3f>(old.xyz)+by.xyz),old.w);
    field[id.x].pos=pos;
    next_field[id.x].pos=pos;
}
