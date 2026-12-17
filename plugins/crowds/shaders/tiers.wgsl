// Presentation-only hysteresis. Stable member identity indexes the table, never the compact draw index.
@compute @workgroup_size(64,1,1)
fn cs_main(@builtin(global_invocation_id) gid:vec3u){
 let i=gid.x;
 if(i>=u32(records[0].x)){return;}
 let k=i*4u+1u;
 let member=u32(records[k+3u].w)-1u;
 let current=levels[member];
 let scaledDistance=length(records[k].xyz-oe.eye.xyz)/max(.02,records[k+2u].w);
 let offline=(oe.ids.w&2u)!=0u;
 let startup=(oe.ids.w&1u)!=0u||current.x==0.||current.z+1.<f32(oe.ids.z);
 let enter=select(14.,10.,(oe.ids.w&4u)!=0u);
 let leave=enter+4.;
 // An offline camera is self-contained. Realtime maintains history and updates
 // one of eight stable cohorts on each draw, at most 32 transitions.
 var tier=current.x;
 if(offline){tier=1.;}
 else if(startup){tier=select(1.,2.,scaledDistance>enter+2.);}
 else if(member%8u==oe.ids.z%8u){
  if(scaledDistance>leave){tier=2.;}
  if(scaledDistance<enter){tier=1.;}
 }
 levels[member]=vec4f(tier,scaledDistance,f32(oe.ids.z),f32(member+1u));
}
