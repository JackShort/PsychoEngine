// Where wind and the bend volumes leave a vertex of an imported plant, now or
// in the last frame. A volume presses leaves under it down to its underside,
// in proportion to their bend weight, so roots and stiff wood stay put.
// Positive clearance keeps the original straight press. A negative
// value instead gives the lateral sweep, with no drop below the sole.
// Evaluate each sweep at the original swayed point. Blending by pressure
// prevents overlapping release samples from flattening the stem repeatedly.
fn foliage_press(at:vec3f,weight:f32,first:u32,count:u32)->vec3f{
    var p=at;
    var sweep=vec3f(0.);
    var total=0.;
    for(var i=0u;i<min(count,64u);i++){
        // The signed radius selects the same point as the whole track.
        // Sequential volumes use the result so far. Sweeps use the swayed point.
        let slot=first+i;
        let bounds=f.bend_bounds[slot];
        let delta=select(p,at,bounds.w<0.)-bounds.xyz;
        if dot(delta,delta)>abs(bounds.w){continue;}
        let n=min(4u,u32(f.bend_info[slot].y));
        for(var j=0u;j<n;j++){
            let b=bend_pose(slot,j);
            let outward=b.reach.z<0.;
            let d=select(p,at,outward)-b.base.xyz;
            if dot(d,d)>b.reach.x{continue;}
            let q=bend_local(d,b.turn);
            let drop=q.y+max(0.,b.reach.z);
            if drop<=0.{continue;}
            let outside=max(vec3f(abs(q.x)-b.size.x,q.y-b.size.y,abs(q.z)-b.size.z),vec3f(0.));
            if dot(outside,outside)>=b.size.w*b.size.w{continue;}
            let press=b.base.w*(1.-smoothstep(0.,b.size.w,length(outside)))*min(1.,weight*b.reach.y);
            let up=bend_up(b.turn);
            let distance=drop*press;
            if !outward{p-=up*distance;continue;}
            let radial=d-up*q.y;
            // A rounded centre prevents a leaf from snapping through 180
            // degrees as the foot passes. Tips yield more than the lower stem.
            let soft=.32*min(b.size.x,b.size.z);
            let side=radial*inverseSqrt(dot(radial,radial)+soft*soft);
            let curve=(-b.reach.z)*(.43+.57*sqrt(weight));
            let influence=distance*distance;
            sweep+=(side*curve-up)*(distance*influence);
            total+=influence;
        }
    }
    if total>0.{p+=sweep/total;}
    return p;
}
fn bend_local(d:vec3f,turn:vec4f)->vec3f{
    let t=-2.*cross(turn.xyz,d);
    return d+turn.w*t-cross(turn.xyz,t);
}
// A moving press and its releases can stir a fragment even after its
// current position has cleared the plant. Query both complete frames.
fn bend_heat(p:vec3f,first:u32,count:u32,start:f32)->f32{
    var most=start;
    for(var i=0u;i<min(count,64u);i++){
        let slot=first+i;
        let info=f.bend_info[slot];
        if info.z<=most{continue;}
        let delta=p-f.bend_bounds[slot].xyz;
        if dot(delta,delta)>info.x{continue;}
        let n=min(4u,u32(info.y));
        for(var j=0u;j<n;j++){
            let b=bend_pose(slot,j);
            let heat=b.reach.w;
            if heat<=most{continue;}
            let d=p-b.base.xyz;
            if dot(d,d)>2.*b.reach.x+.2451{continue;}
            let q=bend_local(d,b.turn);
            let gap=length(max(vec3f(abs(q.x)-b.size.x,max(q.y-b.size.y,-q.y),abs(q.z)-b.size.z),vec3f(0.)));
            most=max(most,heat*(1.-smoothstep(b.size.w,b.size.w+.35,gap)));
        }
    }
    return most;
}
fn bend_stir(p:vec3f)->f32{
    if f.bend.z==0u{return 0.;}
    let near=p-f.bends[select(64u,0u,f.bend.x>0u)].base.xyz;
    if dot(near,near)>bitcast<f32>(f.bend.w){return 0.;}
    let most=bend_heat(p,0u,f.bend.x,0.);
    if most>=1.{return most;}
    return bend_heat(p,64u,f.bend.y,most);
}
