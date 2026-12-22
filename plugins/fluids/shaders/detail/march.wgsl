// One ray per texel of a region's window. Gas integrates scattering and
// emission front to back. Direct sun is kept apart, because only the full
// resolution pass can read the scene's shadow maps. Sampling is not jittered,
// because a plugin cannot tell the temporal filter that its pixels change.
fn sceneStop(uv:vec2f) -> f32 {
    let px=clamp(vec2i(uv*oe.screen.xy),vec2i(0),vec2i(oe.screen.xy)-1);
    return min(textureLoad(scene,px,0).w,60000.);
}
struct March {color:vec3f,through:f32,sun:f32,front:f32,mean:f32,square:f32}
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) id:vec3u){
    let r=id.z;
    let g=gridOf(r);
    let size=raySize();
    if (g.kind==0u || any(id.xy>=size)){return;}
    let b=80u*r;
    let window=windowOf(r);
    let uv=mix(window.xy,window.zw,(vec2f(id.xy)+.5)/vec2f(size));
    let pixel=id.xy+vec2u(0u,288u*r);
    let stop=sceneStop(uv);
    let ray=oe_ray(uv);
    let q=spec[b+2u];
    let eye=regionPoint(r,oe.eye.xyz);
    let dir=turn(vec4f(-q.xyz,q.w),ray);
    let inv=1./select(dir,vec3f(1e-6),abs(dir)<vec3f(1e-6));
    let a=-eye*inv;
    let z=(spec[b+3u].xyz-eye)*inv;
    let lo=min(a,z);
    let hi=max(a,z);
    var near=max(max(lo.x,lo.y),max(.001,lo.z));
    var far=min(min(hi.x,hi.y),min(stop,hi.z));
    var m=March(vec3f(0.),1.,0.,60000.,0.,0.);
    if (g.kind==1u && far>near){
        // Skip empty bricks at both ends before spending fine steps.
        let part=(far-near)/24.;
        var first=far;
        var last=near;
        // oe:repeat 24 i
        let t=near+(f32(i)+.5)*part;
        if (glowAt(g,(eye+t*dir)/g.d).z>.004){
            first=min(first,t-1.5*part);
            last=max(last,t+1.5*part);
        }
        // oe:end
        near=max(near,first);
        far=min(far,last);
    }
    if (g.kind==1u && far>near){
        let step=(far-near)/64.;
        let sky=.22*(oe_sample_sky(dome,tile,vec3f(0.,1.,0.),4.)*2.
            +oe_sample_sky(dome,tile,vec3f(.8,.35,.2),4.)+oe_sample_sky(dome,tile,vec3f(-.7,.35,.3),4.)
            +oe_sample_sky(dome,tile,vec3f(.1,.35,-.8),4.))*oe.sky.z;
        // oe:repeat 64 i
        if (m.through>.004){
            let t=near+(f32(i)+.5)*step;
            m=gasStep(m,g,(eye+t*dir)/g.d,oe.eye.xyz+t*ray,t,step,sky);
        }
        // oe:end
    }
    if (g.kind==2u){
        let hit=wetRay(g,eye,dir,near,far);
        textureStore(radiance,pixel,vec4f(hit.foam,hit.peak,0.,hit.cover));
        textureStore(ranges,pixel,vec4f(hit.front,stop,hit.path,hit.back));
        textureStore(scattering,pixel,vec4f(0.));
        return;
    }
    let cover=1.-m.through;
    textureStore(radiance,pixel,vec4f(clamp(m.color,vec3f(0.),vec3f(60000.)),cover));
    // Haze too thin to have a front is recorded at the surface behind it.
    let front=select(60000.,min(m.front,stop),cover>1e-5);
    textureStore(ranges,pixel,vec4f(front,stop,select(0.,64.,far>near),-log(max(m.through,1e-4))));
    let w=max(cover,1e-5);
    let mid=m.mean/w;
    textureStore(scattering,pixel,vec4f(m.sun,mid*cover,sqrt(max(0.,m.square/w-mid*mid))*cover,cover));
}
