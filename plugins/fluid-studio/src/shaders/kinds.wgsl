// Which cells are open air, simulated gas or solid. A solid cell also tells
// which collider it is in: 2 is the ground, 3 the first collider.
@group(0) @binding(4) var<storage,read_write> kinds:array<u32>;
@group(0) @binding(5) var<storage,read> things:array<Thing>;
@compute @workgroup_size(8,8,4) fn kinds_of(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let at=middle(b,c);
 var kind=select(AIR,GAS,places[b].w==1);
 if at.y<step.ground{kind=SOLID;}
 for(var k=0u;k<step.counts.y;k++){
  if away(things[step.counts.x+k],at)<0.{kind=SOLID+1u+k;}
 }
 kinds[b*512u+inside(c)]=kind;
}
