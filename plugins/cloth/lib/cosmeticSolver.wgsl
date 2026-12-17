// Presentation only. A new take, missing history or cut to a different
// garment initializes a complete rack from its root snapshots.
fn rotateWardrobe(v:vec3f,q:vec4f)->vec3f {
    let a=2.*cross(q.xyz,v);
    return v+q.w*a+cross(q.xyz,a);
}
fn poseWardrobe(base:u32,u:f32,v:f32,t:f32,prior:bool)->vec3f {
    let profile=rack[base+8u];
    let column=u-.5;
    let top=rack[base+4u].w;
    let lengthY=rack[base+5u].w;
    let air=rack[base+6u];
    let drift=air.xyz-(rack[base].xyz-rack[base+2u].xyz)*60.;
    let phase=profile.y+t*3.5+6.28*u-v*4.;
    let curl=v*(.016*sin(phase)+.012*cos(5.*phase));
    let hem=mix(top,profile.x,v);
    let geometry=vec3f(column*hem,-lengthY*v,
        air.w*v*v+curl-.095*top*column*column+.025*sin(18.85*u));
    let offset=select(0u,2u,prior);
    return rack[base+offset].xyz+rotateWardrobe(geometry,rack[base+offset+1u])
        +v*v*drift*min(.022,.4*lengthY/max(1.,length(drift)));
}
var<workgroup> nodeGrid:array<vec3f,49>;
fn correction(j:u32,p:vec3f,len:f32)->vec3f {
    let d=nodeGrid[j]-p;
    return d*(1.-len/max(.0001,length(d)));
}
@compute @workgroup_size(7,7,1)
fn cs_main(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) xy:vec3u){
    let actor=group.x;
    let base=actor*9u;
    let start=actor*100u;
    let state=drape[start];
    let root=rack[base];
    let marks=rack[base+7u];
    let distanceToEye=distance(root.xyz,oe.eye.xyz);
    let last=drape[start+1u];
    let keep=state.x>.5 && rack[base+8u].w>.5 && last.x==rack[base+2u].w && last.w==rack[base+8u].z
        && state.x<=root.w && root.w-state.x<8. && (oe.ids.w&1u)==0u;
    let near=marks.x*select(.88,1.13,state.y<.5);
    let far=marks.y*select(.88,1.13,state.y<1.5);
    var tier=select(select(2u,1u,distanceToEye<far),0u,distanceToEye<near);
    if(!keep){tier=select(select(2u,1u,distanceToEye<marks.y),0u,distanceToEye<marks.x);}
    let refresh=root.w>.5 && (!keep || root.w!=state.x);
    let step=select(select(3u,2u,tier==1u),1u,tier==0u);
    let j=xy.y*7u+xy.x;
    let now=start+2u+j;
    let prev=start+51u+j;
    let dt=clamp((root.w-state.x)/60.,1./60.,.05);
    let t=root.w/60.;
    // Store presentation origins in the otherwise unused fourth coordinate
    // of the first four points. A draw can span multiple fixed steps, so the
    // previous *presented* root need not equal the prior simulation root.
    let lastOrigin=vec3f(drape[start+2u].w,drape[start+3u].w,drape[start+4u].w);
    let older=vec3f(drape[start+51u].w,drape[start+52u].w,drape[start+53u].w);
    let oldDt=max(1./60.,drape[start+5u].w);
    let previousOrigin=select(rack[base+2u].xyz,lastOrigin,keep);
    let shift=root.xyz-previousOrigin;
    let priorShift=lastOrigin-older;
    let height=rack[base+5u].w;
    let change=state.y!=f32(tier);
    let fade=select(1.,min(1.,select(state.z,0.,change)+dt*5.),keep);
    let u=f32(xy.x)/6.;
    let v=f32(xy.y)/6.;
    let live=xy.x%step==0u && xy.y%step==0u && refresh;
    var before=drape[now].xyz;
    var point=before;
    if(live){
        let rest=poseWardrobe(base,u,v,t,false);
        if(!keep){before=poseWardrobe(base,u,v,t-dt,true);}
        point=rest;
        if(keep && xy.y>0u){
            if(tier<2u){
                let drag=clamp(.087*length(rack[base+6u].xyz),.15,1.2);
                let pull=vec3f(0.,-9.81,0.)+rack[base+6u].xyz*drag;
                let originStep=priorShift*dt/oldDt;
                let carry=clamp(originStep-shift,vec3f(-.035),vec3f(.035));
                let localStep=(before-drape[prev].xyz-priorShift)*dt/oldDt;
                let moving=clamp(localStep+.40*carry,vec3f(-.075),vec3f(.075));
                let predicted=before+shift+moving*pow(.86,60.*dt)+pull*dt*dt;
                point=mix(predicted,rest,clamp(dt*(3.9+2.*(1.-v)),0.,1.));
            }
            point=mix(before+shift,point,fade);
        }
    }
    nodeGrid[j]=point;
    let vertical=length(vec2f(height,rack[base+6u].w))*f32(step)/6.;
    let back=rotateWardrobe(vec3f(0.,0.,1.),rack[base+1u]);
    let center=root.xyz+rotateWardrobe(vec3f(0.,-.32*height,-.2*height),rack[base+1u]);
    let width=mix(rack[base+4u].w,rack[base+8u].x,v)*f32(step)/6.;
// oe:repeat 3 sweep
    workgroupBarrier();
    if(live && tier<2u && xy.y>0u && sweep+tier<3u){
        var delta=correction(j-step*7u,point,vertical)*select(1.,1.75,xy.y==step);
        if(xy.y<6u){delta+=correction(j+step*7u,point,vertical);}
        if(xy.x>0u){delta+=correction(j-step,point,width);}
        if(xy.x<6u){delta+=correction(j+step,point,width);}
        point+=delta*.28;
        let rel=point-center;
        let sideways=rel-back*dot(rel,back);
        let radius=.218*height;
        let distanceZ=sqrt(max(0.,radius*radius-dot(sideways,sideways)));
        let depth=max(0.,distanceZ-dot(rel,back));
        point+=depth*back;
    }
    workgroupBarrier();
    nodeGrid[j]=point;
// oe:end
    workgroupBarrier();
    storageBarrier();
    if(refresh){
        if(!live) {
            let i=(xy.y/step)*step*7u+(xy.x/step)*step;
            let dx=select(step,0u,xy.x==6u);
            let dy=select(7u*step,0u,xy.y==6u);
            let frac=vec2f(xy.xy%vec2u(step))/f32(step);
            let a=mix(nodeGrid[i],nodeGrid[i+dx],frac.x);
            let b=mix(nodeGrid[i+dy],nodeGrid[i+dy+dx],frac.x);
            let coarse=mix(a,b,frac.y);
            if(!keep){before=coarse;}
            point=mix(before+shift,coarse,fade);
        }
        let historyIndex=min(j,3u);
        drape[now]=vec4f(point,vec4f(root.xyz,dt)[historyIndex]);
        drape[prev]=vec4f(before,vec4f(previousOrigin,oldDt)[historyIndex]);
        if(j==0u){
            drape[start]=vec4f(root.w,f32(tier),fade,distanceToEye);
            drape[start+1u]=vec4f(rack[base+2u].w,f32(step),marks.w,rack[base+8u].z);
        }
    }else if(j==0u && root.w<.5){drape[start]=vec4f(0.);}
}
