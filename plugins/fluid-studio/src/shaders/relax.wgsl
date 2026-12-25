@group(0) @binding(4) var<storage,read_write> pressure:array<f32>;
@group(0) @binding(5) var<storage,read> want:array<f32>;
@group(0) @binding(6) var<storage,read_write> rest:array<f32>;
@compute @workgroup_size(8,8,4) fn relax(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);
 if ((c.x+c.y+c.z)&1)!=i32(level.color){return;}
 let i=b*512u+inside(c);
 if kinds[i]!=GAS{return;}
 var sum=0.;var n=0.;
 for(var k=0;k<6;k++){
  let j=cell(b,c+SIDES[k]);
  if kinds[j]<SOLID{sum+=pressure[j];n+=1.;}
 }
 if n>0.{pressure[i]=(sum-want[i])/n;}
}
@compute @workgroup_size(8,8,4) fn missing(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 if kinds[i]!=GAS{rest[i]=0.;return;}
 var sum=0.;let p=pressure[i];
 for(var k=0;k<6;k++){
  let j=cell(b,c+SIDES[k]);
  if kinds[j]<SOLID{sum+=pressure[j]-p;}
 }
 rest[i]=want[i]-sum;
}
