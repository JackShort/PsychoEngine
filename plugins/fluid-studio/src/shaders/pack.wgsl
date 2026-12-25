// The finished cells of the bricks in `list`, close together and in half
// precision: gas, then speed and turning at the middle of each cell.
@group(0) @binding(4) var<storage,read> gas:array<vec4f>;
@group(0) @binding(5) var<storage,read> flow:array<vec4f>;
@group(0) @binding(6) var<storage,read> whirl:array<vec4f>;
@group(0) @binding(7) var<storage,read_write> out:array<vec4u>;
@compute @workgroup_size(8,8,4) fn pack(id:Id){
 let b=brick(id);if b<2u{return;}
 let c=spot(id);let i=b*512u+inside(c);
 // The last step still waits for its correction.
 let g=gas[i]*vec4f(step.more.z,step.more.w,1.,1.);var v=flow[i].xyz;
 for(var a=0u;a<3u;a++){v[a]=.5*(v[a]+flow[cell(b,c+AXES[a])][a]);}
 let n=id.group.x+id.group.y*32768u;
 out[n*512u+inside(c)]=vec4u(pack2x16float(g.xy),pack2x16float(g.zw),pack2x16float(v.xy),pack2x16float(vec2f(v.z,whirl[i].w)));
}
