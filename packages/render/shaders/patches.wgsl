// Puts rows that changed in a picture where they belong: see row_patches.blood.
struct Patch{row:array<vec4u,3>,place:vec4u} // the row's place, and in the first how many there are
@group(0) @binding(0) var<storage,read> patches:array<Patch>;
@group(0) @binding(1) var<storage,read_write> patched:array<array<vec4u,3>>;
@compute @workgroup_size(64) fn put_rows(@builtin(global_invocation_id) id:vec3u){
    if id.x>=patches[0].place.y{return;}
    patched[patches[id.x].place.x]=patches[id.x].row;
}
