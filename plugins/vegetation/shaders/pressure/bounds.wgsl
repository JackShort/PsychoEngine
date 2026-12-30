// A swaying placement's box, grown by as far as the bend volumes can press
// anything inside it. For culling only: detail is still chosen by the box at
// rest, so a volume never changes which clusters draw. Match pad in bends.rs.
fn pressed_box(box:Box,place:Placement)->Box{
  if f.bend.x==0u||(place.control.y&2u)==0u{return box;}
  var low=box.mid-box.extent;
  var high=box.mid+box.extent;
  var sweep=0.;
  for(var i=0u;i<min(f.bend.x,64u);i++){
    let bounds=f.bend_bounds[i];
    let outer=clamp(bounds.xyz,low,high)-bounds.xyz;
    if dot(outer,outer)>abs(bounds.w){continue;}
    let n=min(4u,u32(f.bend_info[i].y));
    for(var j=0u;j<n;j++){
      let b=bend_pose(i,j);
      // Each volume acts on what the ones before it left, as in the vertex shader.
      let gap=clamp(b.base.xyz,low,high)-b.base.xyz;
      if dot(gap,gap)>b.reach.x{continue;}
      let q=b.turn;
      let up=vec3f(2.*(q.x*q.y-q.w*q.z),1.-2.*(q.x*q.x+q.z*q.z),2.*(q.y*q.z+q.w*q.x));
      if b.reach.z<0.{
        // All samples of a pressure trail share the unpressed position.
        // Match sweep_radius in bend_rows.blood.
        let top=dot(box.mid-b.base.xyz,up)+dot(abs(up),box.extent);
        let distance=clamp(top,0.,b.size.y+b.size.w)*b.base.w;
        sweep=max(sweep,distance*sqrt(1.+b.reach.z*b.reach.z));
        continue;
      }
      let top=dot(.5*(low+high)-b.base.xyz,up)+dot(abs(up),.5*(high-low));
      let drop=min(top,b.size.y+b.size.w)+b.reach.z;
      if drop<=0.{continue;}
      let shift=-up*(drop*b.base.w);
      low+=min(shift,vec3f(0.));
      high+=max(shift,vec3f(0.));
    }
  }
  return Box(.5*(low+high),.5*(high-low)+vec3f(sweep));
}
