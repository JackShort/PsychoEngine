@group(0) @binding(4) var<storage,read> flow:array<vec4f>;
@group(0) @binding(5) var<storage,read_write> whirl:array<vec4f>;
// Speed along `a` at the middle of a cell.
fn at_middle(b:u32,c:vec3i,a:u32)->f32{return .5*(flow[cell(b,c)][a]+flow[cell(b,c+AXES[a])][a]);}
@compute @workgroup_size(8,8,4) fn whirl_of(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);
 var w=vec3f(0.);
 for(var a=0u;a<3u;a++){
  let u=(a+1u)%3u;let v=(a+2u)%3u;
  w[a]=at_middle(b,c+AXES[u],v)-at_middle(b,c-AXES[u],v)-at_middle(b,c+AXES[v],u)+at_middle(b,c-AXES[v],u);
 }
 w*=.5/step.h;
 whirl[b*512u+inside(c)]=vec4f(w,length(w));
}
