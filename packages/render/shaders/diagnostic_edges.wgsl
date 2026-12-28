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

// DrawIndexedIndirect stores index count, instance count, first index,
// base vertex and first instance. Each edge list has six indices per face.
@compute @workgroup_size(64)
fn line_commands(@builtin(global_invocation_id) gid:vec3u) {
    let i = 5u*gid.x;
    if i+4u>=arrayLength(&edges) || i+4u>=arrayLength(&triangles) { return; }
    edges[i] = triangles[i]*2u;
    edges[i+1u] = triangles[i+1u];
    edges[i+2u] = triangles[i+2u]*2u;
    edges[i+3u] = triangles[i+3u];
    edges[i+4u] = triangles[i+4u];
}
