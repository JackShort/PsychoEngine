// Build a line-list index buffer for the same triangles retained by the player.
@group(0) @binding(0) var<storage,read> triangles:array<u32>;
@group(0) @binding(1) var<storage,read_write> edges:array<u32>;
@compute @workgroup_size(64)
fn expand(@builtin(global_invocation_id) gid:vec3u){
    let i=3u*gid.x;
    let j=2u*i;
    if j+5u>=arrayLength(&edges)||i+2u>=arrayLength(&triangles){return;}
    let a=triangles[i];let b=triangles[i+1u];let c=triangles[i+2u];
    edges[j]=a;edges[j+1u]=b;
    edges[j+2u]=b;edges[j+3u]=c;
    edges[j+4u]=c;edges[j+5u]=a;
}
