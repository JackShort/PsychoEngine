// Analytic particles and ground marks. Write RGB only, preserving the distance
// carried by the composite for temporal rejection and focus.
struct Sprite {pos:vec4f, color:vec4f, shape:vec4f}
@group(0) @binding(1) var<storage,read> batch:array<Sprite>;
@group(0) @binding(2) var opaque:texture_depth_2d;
@group(0) @binding(3) var grain:texture_2d<f32>;
@group(0) @binding(4) var tile:sampler;
struct Billboard{
    @builtin(position) pos:vec4f,
    @location(0) local:vec2f,
    @location(1) @interpolate(flat) rgba:vec4f,
    @location(2) @interpolate(flat) origin:vec4f,
    @location(3) @interpolate(flat) form:vec4f,
}
@vertex fn particle(@builtin(vertex_index) v:u32,@builtin(instance_index) i:u32)->Billboard{
    let corners=array<vec2f,6>(vec2f(-1.,-1.),vec2f(1.,-1.),vec2f(-1.,1.),
                               vec2f(-1.,1.),vec2f(1.,-1.),vec2f(1.,1.));
    let a=batch[i];let type_id=u32(a.shape.x);
    let t=corners[v];let dir=vec2f(cos(a.shape.y),sin(a.shape.y));
    let rotation=mat2x2f(dir,vec2f(-dir.y,dir.x));
    let radius=a.pos.w;
    var out:Billboard;
    let center=f.clip*vec4f(a.pos.xyz,1.);
    var color=a.color.rgb;
    if type_id==1u||type_id==5u{
        let ground=transpose(rotation)*(t*vec2f(a.shape.w,1.))*radius;
        out.pos=f.clip*vec4f(a.pos.xyz+vec3f(ground.x,.013,ground.y),1.);
    }else{
        let shape=select(vec2f(1.,a.shape.w),vec2f(a.shape.w,1.),type_id==4u);
        let uv=(rotation*(t*shape))*radius*2.*f.lens.x/f.screen.xy;
        out.pos=center+vec4f(uv,0.,0.);
        let d=length(a.pos.xyz-f.eye.xyz);
        let incident=dot((a.pos.xyz-f.eye.xyz)/max(.01,d),f.sun.xyz);
        let scatter=sat(.35+incident*.68);
        if type_id==0u{
            color*=sky_light(vec3f(0.,1.,0.))*.67+sunlight()*(.212+.32*scatter*scatter);
        }else if type_id==3u{color*=6.;}
        else if type_id==2u{color*=.45+scatter*3.;}
    }
    out.local=t;out.origin=a.pos;out.rgba=vec4f(color,a.color.w);out.form=a.shape;
    return out;
}
@fragment fn dust(v:Billboard)->@location(0) vec4f{
    let depth=textureLoad(opaque,vec2i(v.pos.xy),0);
    let t=v.local;
    let q=dot(t,t);
    let kind=u32(v.form.x);
    let seed=v.form.z;
    var a=v.rgba.a;
    var c=v.rgba.rgb;
    if kind==1u||kind==5u{
        let scene=point(v.pos.xy/f.screen.xy,depth);
        let slope=abs(scene.y-v.origin.y);
        a*=1.-smoothstep(.05,.139,slope);
        if kind==1u{
            let heel=length(vec2f(t.x,(t.y+.598)*1.31));
            let toe=length(vec2f(t.x,(t.y-.246)*1.13));
            a*=1.-smoothstep(.694,1.,min(toe,heel*1.75));
        }else{
            let ring=abs(length(t)-.6);
            a*=(1.-smoothstep(.107,.34,ring))*smoothstep(-.645,-.344,t.y);
        }
    }else{
        if depth<=v.pos.z{discard;}
        // Convert depth at a fixed screen point to distance along the view axis.
        var z=.07*490./max(.07,490.-depth*(490.-.07));
        if film_depth_override(){z=film_axial(depth);}
        let space=z-1./v.pos.w;
        a*=sat(space/(.035+.55*v.origin.w));
        if kind==0u{
            let g=textureSampleLevel(grain,tile,t*.067+vec2f(seed,.7*seed),.78);
            let h=textureSampleLevel(grain,tile,t*.21+vec2f(.36,seed),1.05);
            let clumps=g.r*.35+g.b*.393+h.r*.257;
            let d=q+.611*(clumps-.5);
            a*=(1.-smoothstep(.003,.989,d))*(.62+.75*h.g);
            c*=.86+.27*g.r;
        }else if kind==4u{
            a*=(1.-smoothstep(.06,.98,abs(t.y)))*(1.-t.x*t.x);
        }else{
            a*=exp(-3.6*q)*sat(1.-q);
        }
    }
    return vec4f(c,sat(a));
}
