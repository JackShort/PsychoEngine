@group(0) @binding(4) var<storage,read> children:array<u32>;
@group(0) @binding(5) var<storage,read> fine:array<u32>;
@group(0) @binding(6) var<storage,read_write> own:array<u32>;
fn child(b:u32,c:vec3i,k:u32)->u32{
 let q=c*2+vec3i(vec3u(k&1u,(k>>1u)&1u,k>>2u));let o=q>>vec3u(3u);
 return children[b*8u+u32(o.x+2*o.y+4*o.z)]*512u+inside(q&vec3i(7));
}
@compute @workgroup_size(8,8,4) fn gather_kinds(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);
 var air=false;var gas=false;
 for(var k=0u;k<8u;k++){
  let v=fine[child(b,c,k)];let kind=select(kind_of(v),v,level.first==1u);
  air=air||kind==AIR;gas=gas||kind==GAS;
 }
 var out=select(select(SOLID,GAS,gas),AIR,air);
 for(var a=0u;a<3u;a++){
  var way=vec3i(0);way[a]=1;
  let at=cell(b,c-way);let n=at/512u;let d=vec3i(vec3u(at%8u,(at/8u)%8u,(at/64u)%8u));
  var sum=0.;
  for(var k=0u;k<8u;k++){
   if ((k>>a)&1u)==1u{continue;}
   let i=child(b,c,k);
   if level.first==1u{sum+=select(0.,1.,fine[i]<SOLID&&fine[child(n,d,k|(1u<<a))]<SOLID);}
   else{sum+=open_of(fine[i],a);}
  }
  // A small opening is not the same as none.
  out|=u32(ceil(sum*.25*255.-.01))<<(8u+8u*a);
 }
 own[b*512u+inside(c)]=out;
}
