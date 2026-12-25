// New bricks begin with marks where they are.
@group(0) @binding(4) var<storage,read_write> one:array<vec4f>;
@group(0) @binding(5) var<storage,read_write> two:array<vec4f>;
@compute @workgroup_size(8,8,4) fn unmarked(id:Id){
 let b=brick(id);if b<2u{return;}
 let i=b*512u+inside(spot(id));one[i]=vec4f(0.);two[i]=vec4f(0.);
}
