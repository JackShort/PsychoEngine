@group(0) @binding(4) var<storage,read_write> pressure:array<f32>;
@group(0) @binding(5) var<storage,read> want:array<f32>;
@group(0) @binding(6) var<storage,read_write> rest:array<f32>;
fn is_gas(v:u32)->bool{return select(kind_of(v),v,level.first==1u)==GAS;}
// How much a cell has to do with its neighbor `j` on side `k`.
fn open_to(i:u32,j:u32,k:i32)->f32{
 if level.first==1u{return select(0.,1.,kinds[j]<SOLID);}
 return open_of(kinds[select(j,i,(k&1)==0)],u32(k)/2u);
}
@compute @workgroup_size(8,8,4) fn relax(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);
 if ((c.x+c.y+c.z)&1)!=i32(level.color){return;}
 let i=b*512u+inside(c);
 if !is_gas(kinds[i]){return;}
 var sum=0.;var n=0.;
 for(var k=0;k<6;k++){
  let j=cell(b,c+SIDES[k]);let o=open_to(i,j,k);
  if o>0.{sum+=o*pressure[j];n+=o;}
 }
 if n>0.{pressure[i]=(sum-want[i])/n;}
}
@compute @workgroup_size(8,8,4) fn missing(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 if !is_gas(kinds[i]){rest[i]=0.;return;}
 var sum=0.;let p=pressure[i];
 for(var k=0;k<6;k++){
  let j=cell(b,c+SIDES[k]);let o=open_to(i,j,k);
  if o>0.{sum+=o*(pressure[j]-p);}
 }
 rest[i]=want[i]-sum;
}
