// Exact inverse of BendPacking.write_group. A track shares height, edge, flex and
// splay, while even its oldest footprint keeps its original X/Z size.
fn bend_pose(slot:u32,pose:u32)->FoliageBend{
    let head=f.bends[slot];
    if pose==0u{return head;}
    let k=slot*9u+(pose-1u)*3u;
    let data=f.bend_releases[k+2u];
    return FoliageBend(f.bend_releases[k],f.bend_releases[k+1u],
        vec4f(data.x,head.size.y,data.y,head.size.w),vec4f(data.z,head.reach.yz,data.w));
}
