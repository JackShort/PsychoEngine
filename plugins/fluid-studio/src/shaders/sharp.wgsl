// Cells whose gas ends as sharply as `detail` draws it, for light from afar.
// With the blurred edge a grazing sun would find gas where a picture has none.
@group(0) @binding(4) var<storage,read> list:array<vec4i>;
@group(0) @binding(5) var<storage,read> bent:array<vec4f>;
@group(0) @binding(6) var<storage,read_write> out:array<vec2u>;
struct Id{@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) local:vec3u}
@compute @workgroup_size(8,8,4) fn sharp(id:Id){
 let b=id.group.x+id.group.y*32768u;if b>=arrayLength(&list){return;}
 let c=vec3i(id.local+vec3u(0u,0u,id.group.z*4u));let i=b*512u+inside(c);let l=vec3u(c)>>vec3u(1u);
 let g=crisp(gas_of(i),bent[(b*64u+l.x+4u*(l.y+4u*l.z))*3u+2u].w);
 out[i]=vec2u(pack2x16float(g.xy),pack2x16float(g.zw));
}
