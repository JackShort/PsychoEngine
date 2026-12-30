// Opt-in per-vertex wind sway for imported plants (Standard or Foliage family).
// Bend weight sits in v.norm.w (0 = anchored root/trunk, 1 = flexible tip);
// amplitude, flutter and frequency pack in bits 18..32 of instance.refs.z.
fn model_wind(rest_p:vec3f,root:vec3f,norm_w:f32,refs_z:u32,flags:u32,old:bool)->vec3f{
    let fam=(refs_z>>8u)&7u;
    if fam!=0u&&fam!=6u{return vec3f(0.);}
    let amp_bits=(refs_z>>18u)&127u;
    let w=max(0.,norm_w);
    let wind=f.weather.x;
    if amp_bits==0u||w<=0.||wind==0.{return vec3f(0.);}
    let a=f32(amp_bits)/127.;
    let amp=2.*a*a;
    // Sub-centimetre flutter is packed separately when the usual 4-bit
    // value rounds to zero. Match ROW_FINE_FLUTTER in instance_rows.
    let fine=(flags>>8u)&127u;
    let flut=f32((refs_z>>25u)&15u)*(.5/15.)+f32(fine)*(1./7500.);
    let freq=.5+f32((refs_z>>29u)&7u)*.5;
    let abs_w=abs(wind);
    let w_mag=min(abs_w,3.+.25*max(0.,abs_w-3.));
    let w_eff=sign(wind)*w_mag;
    let gust_dir=vec2f(.9325048,.3611576);
    let cross_dir=vec2f(-.3611576,.9325048);
    // A delicate meadow can contain hundreds of stems in one instance.
    // Evaluate the gust in continuous world space across tile boundaries.
    let site=select(root.xz,rest_p.xz,fine!=0u);
    let phase=select(vec2f(.27,.19),vec2f(-.49,.37),fine!=0u);
    let root_phase=dot(site,phase);
    let front=dot(site,gust_dir)*.09;
    // What the origin adds comes off last, which changes no bit in a world that never moved.
    let origin=wind_origin(old);
    let root_lag=origin_phase_at(origin,vec3f(phase.x,0.,phase.y),10.);
    let front_lag=origin_phase_at(origin,vec3f(gust_dir.x,0.,gust_dir.y)*.09,10.);
    let tau_t=select(f.eye.w,f.view.w,old)*freq;
    let primary=sin(tau_t*1.45-front+root_phase-(root_lag-front_lag))+.42*sin(tau_t*2.73-front*1.6+root_phase*1.7-(root_lag*1.7-front_lag*1.6));
    let lateral=.35*sin(tau_t*1.91+root_phase*2.3+rest_p.y*.25-(root_lag*2.3+origin_phase_at(origin,vec3f(0.,.25,0.),1.)));
    let lean=.35+.65*primary;
    let xz=(gust_dir*lean+cross_dir*lateral)*(amp*w*w_eff);
    let droop=-.18*length(xz);
    let f_phase=rest_p.x*2.31+rest_p.y*1.77-rest_p.z*1.93+root_phase;
    let f_lag=origin_phase_at(origin,vec3f(2.31,1.77,-1.93),10.)+root_lag;
    let flutter=vec3f(sin(tau_t*4.6+f_phase-f_lag),.55*cos(tau_t*5.3+f_phase*1.3-f_lag*1.3),cos(tau_t*4.1-f_phase*.8+f_lag*.8))*(flut*w*w_mag);
    return vec3f(xz.x,droop,xz.y)+flutter;
}
/*OE_BEND_RESPONSE*/
// Independent volumes in each frame, including their motion heat.
fn foliage_press(at:vec3f,weight:f32,first:u32,count:u32)->vec3f{
    var p=at;
    var sweep=vec3f(0.);
    var total=0.;
    for(var i=0u;i<min(count,64u);i++){
        let b=f.bends[first+i];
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
    if total>0.{p+=sweep/total;}
    return p;
}
fn bend_local(d:vec3f,turn:vec4f)->vec3f{
    let t=-2.*cross(turn.xyz,d);
    return d+turn.w*t-cross(turn.xyz,t);
}
// How much leaves are moving where a surface lies: 1 in or close behind a
// volume that presses, rises or moves this frame, 0 elsewhere. See bends.rs.
fn bend_stir(p:vec3f)->f32{
    if f.bend.z==0u{return 0.;}
    let near=p-f.bends[select(64u,0u,f.bend.x>0u)].base.xyz;
    if dot(near,near)>bitcast<f32>(f.bend.w){return 0.;}
    let n_now=min(f.bend.x,64u);
    let n_old=min(f.bend.y,64u);
    if (n_now|n_old)==0u{return 0.;}
    var most=0.;
    for(var i=0u;i<n_now;i++){
        let b=f.bends[i];
        let heat=b.reach.w;
        if heat<=most{continue;}
        let d=p-b.base.xyz;
        if dot(d,d)>2.*b.reach.x+.2451{continue;}
        let q=bend_local(d,b.turn);
        let gap=length(max(vec3f(abs(q.x)-b.size.x,max(q.y-b.size.y,-q.y),abs(q.z)-b.size.z),vec3f(0.)));
        most=max(most,heat*(1.-smoothstep(b.size.w,b.size.w+.35,gap)));
    }
    for(var i=0u;i<n_old;i++){
        let b=f.bends[64u+i];
        let heat=b.reach.w;
        if heat<=most{continue;}
        let d=p-b.base.xyz;
        if dot(d,d)>2.*b.reach.x+.2451{continue;}
        let q=bend_local(d,b.turn);
        let gap=length(max(vec3f(abs(q.x)-b.size.x,max(q.y-b.size.y,-q.y),abs(q.z)-b.size.z),vec3f(0.)));
        most=max(most,heat*(1.-smoothstep(b.size.w,b.size.w+.35,gap)));
    }
    return most;
}
/*OE_BEND_RESPONSE_END*/
fn bend_up(q:vec4f)->vec3f{
    return vec3f(2.*(q.x*q.y-q.w*q.z),1.-2.*(q.x*q.x+q.z*q.z),2.*(q.y*q.z+q.w*q.x));
}
fn model_foliage(rest_p:vec3f,root:vec3f,norm_w:f32,refs_z:u32,flags:u32,old:bool)->vec3f{
    var p=rest_p+model_wind(rest_p,root,norm_w,refs_z,flags,old);
    let count=select(f.bend.x,f.bend.y,old);
    if count==0u||norm_w<=0.||(flags&32768u)!=0u{return p;}
    // Only pieces that carry wind settings hold bend weights in this byte.
    let fam=(refs_z>>8u)&7u;
    if (fam!=0u&&fam!=6u)||((refs_z>>18u)&127u)==0u{return p;}
    if count>=4u&&outside_pressure(p){return p;}
    let first=select(0u,64u,old);
    return foliage_press(p,norm_w,first,count);
}
