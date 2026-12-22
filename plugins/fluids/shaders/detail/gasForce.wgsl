// MacCormack correction, then sources, combustion, buoyancy, confinement and
// the slow pull towards the committed solver. Expansion goes in lane four.
fn load(source:texture_2d<f32>,g:Grid,c:vec3i) -> vec4f {
    return textureLoad(source,texelOf(g,vec3u(clamp(c,vec3i(0),vec3i(g.n)-1))),0);
}
fn sharpen(old:texture_2d<f32>,ahead:texture_2d<f32>,g:Grid,c:vec3u,back:vec3f,forth:vec3f) -> vec4f {
    let px=texelOf(g,c);
    let first=textureLoad(ahead,px,0);
    let error=textureLoad(old,px,0)-tap(ahead,g,forth);
    let base=vec3i(floor(back-.5));
    var lo=vec4f(1e9);
    var hi=vec4f(-1e9);
    // oe:repeat 8 j
    let a=load(old,g,base+vec3i(i32(j&1u),i32((j>>1u)&1u),i32(j>>2u)));
    lo=min(lo,a);
    hi=max(hi,a);
    // oe:end
    return clamp(first+.5*error,lo,hi);
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u){
    let w=id.x+32u*id.y;
    let s=siteOf(w/2u,l+vec3u(0u,0u,4u*(w&1u)));
    if (!s.ok || s.g.kind!=1u){return;}
    let g=s.g;
    let b=80u*g.r;
    let state=ctl[96u*g.r];
    let px=texelOf(g,s.c);
    let c=vec3i(s.c);
    if (state.y>.5){
        textureStore(vc,px,vec4f(textureLoad(vb,px,0).xyz,0.));
        textureStore(sc,px,textureLoad(sb,px,0));
        return;
    }
    let dt=state.z;
    let k=dt/g.d;
    let x=vec3f(s.c)+.5;
    let v0=textureLoad(va,px,0).xyz;
    let v1=tap(va,g,x-.5*k*v0).xyz;
    let back=x-k*v1;
    let forth=x+k*v1;
    let inside=all(back>vec3f(.5)) && all(back<vec3f(g.n)-.5) && all(forth>vec3f(.5)) && all(forth<vec3f(g.n)-.5);
    var v=textureLoad(vb,px,0).xyz;
    var q=textureLoad(sb,px,0);
    if (inside){
        v=sharpen(va,vb,g,s.c,back,forth).xyz;
        q=sharpen(sa,sb,g,s.c,back,forth);
    }
    let p=x*g.d;
    let time=ctl[96u*g.r+4u].z;
    let react=spec[b+9u];
    let tune=spec[b+10u];
    let loss=spec[b+8u];
    var swell=0.;
    // Sources add smoke, heat, fuel and momentum inside their boxes.
    // oe:repeat 4 j
    let f=b+17u+5u*j;
    let rate=spec[f+1u].w;
    if (rate>0. && spec[f].w!=0.){
        let edge=sourceAt(g.r,j,p);
        let soft=max(g.d.x,max(g.d.y,g.d.z));
        let cover=saturate(.5-edge/soft);
        if (cover>0.){
            let half=max(spec[f+1u].xyz,.5*g.d);
            let fill=min(30.,rate/(8.*half.x*half.y*half.z));
            if (spec[f].w<0.){q*=exp(-fill*dt*cover);swell-=min(4.,fill)*cover;}
            else{
                let heat=spec[f+3u].w;
                // Uneven fuel, in patches a few cells wide, makes separate tongues.
                let grain=x/7.+vec3f(3.1,-2.6*time,1.9*time);
                let flicker=clamp(2.6*(.65*noise(grain)+.35*noise(grain*2.1+7.))-.45,0.,1.9);
                let gain=(1.-exp(-6.*fill*dt))*cover;
                q.x+=fill*dt*spec[f+4u].z*cover*flicker;
                q.y=mix(q.y,max(q.y,heat*(.5+.5*min(1.2,flicker))),gain);
                q.z=min(3.,q.z+spec[b+16u].y*heat*fill*dt*cover*flicker);
                v=mix(v,spec[f+3u].xyz*(.7+.6*flicker),gain);
                swell+=min(3.,fill)*cover*.35;
            }
        }
    }
    // oe:end
    // Constant-rate premixed burn above the ignition level. Burning releases
    // heat and soot, expands the gas and leaves a short-lived reaction trace.
    let lit=smoothstep(tune.x,tune.x+.12,q.y);
    let burned=min(q.z,react.x*dt)*lit;
    q.z-=burned;
    q.y+=react.y*burned;
    q.x+=react.w*burned;
    q.w=max(q.w*exp(-9.*dt),burned/max(1e-5,react.x*dt));
    swell+=react.z*burned/max(dt,1e-4);
    let push=fieldsAt(g.r,p,v,time);
    q.x+=dt*push.density;
    q.y+=dt*push.heat;
    // Linear mixing plus the fourth-power radiative term of hot soot.
    let hot=q.y*q.y;
    q.y=q.y/(1.+dt*loss.w)-dt*.55*min(4.,hot*hot);
    q.x/=1.+dt*loss.z;
    q.z/=1.+dt*.35;
    var force=push.force;
    force.y+=loss.x*(q.y+.18*min(q.x,2.));
    // Fedkiw confinement returns swirl the grid smears away.
    let wx=textureLoad(vb,texelOf(g,vec3u(clamp(c+vec3i(1,0,0),vec3i(0),vec3i(g.n)-1))),0);
    let mx=load(vb,g,c-vec3i(1,0,0));
    let wy=load(vb,g,c+vec3i(0,1,0));
    let my=load(vb,g,c-vec3i(0,1,0));
    let wz=load(vb,g,c+vec3i(0,0,1));
    let mz=load(vb,g,c-vec3i(0,0,1));
    // Averaged faces cannot see a velocity that alternates from cell to cell.
    // A fourth-order filter removes that mode and leaves larger swirls alone.
    let rough=(load(vb,g,c+vec3i(2,0,0))+load(vb,g,c-vec3i(2,0,0))+load(vb,g,c+vec3i(0,2,0))+load(vb,g,c-vec3i(0,2,0))
        +load(vb,g,c+vec3i(0,0,2))+load(vb,g,c-vec3i(0,0,2))-4.*(wx+mx+wy+my+wz+mz)+18.*textureLoad(vb,px,0)).xyz;
    v-=rough*(.16/16.);
    let i=.5/g.d;
    let curl=vec3f((wy.z-my.z)*i.y-(wz.y-mz.y)*i.z,(wz.x-mz.x)*i.z-(wx.z-mx.z)*i.x,(wx.y-mx.y)*i.x-(wy.x-my.x)*i.y);
    let slope=vec3f(wx.w-mx.w,wy.w-my.w,wz.w-mz.w)*i;
    let size=pow(g.d.x*g.d.y*g.d.z,.3333333);
    let busy=saturate(4.*(q.x+q.y+q.z));
    force+=busy*loss.y*size*4.*cross(slope/(length(slope)+1e-3),curl);
    // Two bands of small eddies that ride upwards with the plume.
    if (tune.y>0. && busy>.01){
        let wide=wander(p*.9/(size*5.),time*1.1);
        let fine=wander(p*.9/(size*2.6)+19.,time*2.3);
        force+=busy*tune.y*(.65*wide+.45*fine);
    }
    let wind=spec[b+7u];
    if (wind.w>.5){force+=2.*(wind.xyz-v);}
    let guide=guideAt(g,x);
    let follow=spec[b+6u].w;
    let pull=1.-exp(-follow*dt);
    v+=pull*guide.xyz;
    q.x*=clamp(1.+pull*guide.w,.8,1.2);
    v=(v+dt*force)/(1.+dt*spec[b+15u].w);
    let block=solidAt(g.r,p);
    if (block.d<0.){v=block.v;q=vec4f(0.);swell=0.;}
    let top=spec[b+16u].w*2.;
    let speed=length(v);
    if (speed>top){v*=top/speed;}
    textureStore(vc,px,vec4f(v,clamp(swell,-20.,40.)));
    textureStore(sc,px,clamp(q,vec4f(0.),vec4f(16.,3.,3.,1.)));
}
