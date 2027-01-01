// Analytic and stateful GPU particles, velocity-stretched sparks, connected ribbons,
// and ground marks. Write RGB only, preserving the distance carried by the composite
// for temporal rejection and focus.
struct Sprite {pos:vec4f, color:vec4f, shape:vec4f}
// Those that are there, as particle_gather.wgsl put them together.
@group(0) @binding(1) var<storage,read> batch:array<Sprite>;
@group(0) @binding(2) var opaque:texture_depth_2d;
@group(0) @binding(3) var grain:texture_2d<f32>;
// The composed scene. Its alpha is negative on first-person meshes, which have no scene depth.
@group(0) @binding(5) var composed:texture_2d<f32>;
@group(0) @binding(4) var tile:sampler;
// What transparent surfaces hide of the picture: their mean distance in metres
// times their share of the pixel, and that share. Zero without any.
@group(0) @binding(6) var veil:texture_2d<f32>;
// Added to a sprite type whose emitter sets `sceneLight`. The sprite keeps its shape
// and takes the response of lit dust, and lamps, in place of its own brightness.
const SCENE_LIT:u32=8u;
fn is_scene_lit(shape:f32)->bool{return (u32(shape)&SCENE_LIT)!=0u;}
// A sprite type from 16 up plays a sheet.
fn plays_sheet(shape:f32)->bool{return shape>=16.;}
// Light a small matte body scatters to the eye: forward of the sun more than back.
fn dust_response(p:vec3f,wi:vec3f)->f32{
    let scatter=sat(.35+dot((p-f.eye.xyz)/max(.01,length(p-f.eye.xyz)),wi)*.68);
    return .212+.32*scatter*scatter;
}
fn dust_light(p:vec3f)->vec3f{
    return sky_light(vec3f(0.,1.,0.))*.67+sunlight()*dust_response(p,f.sun.xyz);
}
// shader_source::scene_lit_particles links particle_lamps.wgsl in place of this line.
fn dust_lamps(p:vec3f)->vec3f{return vec3f(0.);}
// particle_shader links particle_sheets.wgsl in place of these two.
fn sheet_card(a:Sprite,t:vec2f,blank:Billboard)->Billboard{return blank;}
fn sheet_color(v:Billboard)->vec4f{return vec4f(0.);}
struct Billboard{
    @builtin(position) pos:vec4f,
    @location(0) local:vec2f,
    @location(1) @interpolate(flat) rgba:vec4f,
    @location(2) @interpolate(flat) origin:vec4f,
    @location(3) @interpolate(flat) form:vec4f,
    // Sunlight on a sheet of gas.
    @location(4) @interpolate(flat) key:vec3f,
    // The air in front of it: what it leaves of the light, and what it adds.
    @location(5) @interpolate(flat) clear:vec3f,
    @location(6) @interpolate(flat) air:vec3f,
}
fn extinguish_cloud(b:Billboard)->Billboard{
    var out=b;
    if f.cloud_ctrl.x==0u||out.rgba.w<=0.{return out;}
    let p=out.origin.xyz;
    out.rgba.w*=cloud_transmittance(f.eye.xyz,p,distance(p,f.eye.xyz));
    if out.rgba.w<=1e-5{
        out.pos=vec4f(0.,0.,-1.,1.);
        out.rgba.w=0.;
    }
    return out;
}
// Fades a sprite into the sky behind it, as `atmosphere` does with surfaces.
fn through_air(b:Billboard)->Billboard{
    var out=b;
    if out.rgba.w<=0.{return out;}
    let way=out.origin.xyz-f.eye.xyz;
    let d=max(length(way),.001);
    let air=aerial_perspective(f.eye.xyz,out.origin.xyz,d);
    out.clear=air.through;
    out.air=horizon(way/d)*air.share;
    return out;
}
@vertex fn particle(@builtin(vertex_index) v:u32,@builtin(instance_index) i:u32)->Billboard{
    return through_air(billboard(v,i));
}
// Smallest half width of an airborne sprite in the layer, in pixels.
const LAYER_MIN:f32=.7;
// The same sprites for the layer that is laid over the resolved image. No later
// filter smooths them, so they leave out the camera's jitter, and one thinner
// than a pixel is widened and made fainter by the same amount.
@vertex fn particle_layer(@builtin(vertex_index) v:u32,@builtin(instance_index) i:u32)->Billboard{
    var out=through_air(billboard(v,i));
    let a=batch[i];let type_id=u32(a.shape.x)%SCENE_LIT;
    if a.pos.w<=0.||a.color.w<=0.||out.rgba.w<=0.{return out;}
    if plays_sheet(a.shape.x){
        out.pos-=vec4f(f.lens.yz*out.pos.w,0.,0.);
        return out;
    }
    let center=f.clip*vec4f(a.pos.xyz,1.);
    let radius=a.pos.w*f.lens.x/max(.001,center.w);
    if type_id==6u||type_id==7u{
        let wide=max(1.,LAYER_MIN/max(.001,radius));
        let seg=a.shape.yzw;
        let spine=f.clip*vec4f(a.pos.xyz+seg*out.local.y,1.);
        out.pos=vec4f(spine.xy+(out.pos.xy-spine.xy)*wide,out.pos.zw);
        out.rgba.w/=wide;
    }else if type_id!=1u&&type_id!=5u{
        let shape=select(vec2f(1.,a.shape.w),vec2f(a.shape.w,1.),type_id==4u);
        let wide=max(vec2f(1.),vec2f(LAYER_MIN)/max(vec2f(.001),shape*radius));
        let dir=vec2f(cos(a.shape.y),sin(a.shape.y));
        let rotation=mat2x2f(dir,vec2f(-dir.y,dir.x));
        out.pos=center+vec4f((rotation*(out.local*shape*wide))*a.pos.w*2.*f.lens.x/f.screen.xy,0.,0.);
        out.rgba.w/=wide.x*wide.y;
    }
    out.pos-=vec4f(f.lens.yz*out.pos.w,0.,0.);
    return out;
}
fn billboard(v:u32,i:u32)->Billboard{
    let corners=array<vec2f,6>(vec2f(-1.,-1.),vec2f(1.,-1.),vec2f(-1.,1.),
                               vec2f(-1.,1.),vec2f(1.,-1.),vec2f(1.,1.));
    let a=batch[i];let lit=is_scene_lit(a.shape.x);let type_id=u32(a.shape.x)%SCENE_LIT;
    let t=corners[v];
    let radius=a.pos.w;
    var out:Billboard;
    out.pos=vec4f(0.,0.,-1.,1.);
    if radius<=0.||a.color.w<=0.{return out;}
    if plays_sheet(a.shape.x){return extinguish_cloud(sheet_card(a,t,out));}
    var color=a.color.rgb;
    if type_id==1u||type_id==5u{
        let dir=vec2f(cos(a.shape.y),sin(a.shape.y));
        let rotation=mat2x2f(dir,vec2f(-dir.y,dir.x));
        let ground=transpose(rotation)*(t*vec2f(a.shape.w,1.))*radius;
        out.pos=f.clip*vec4f(a.pos.xyz+vec3f(ground.x,.013,ground.y),1.);
    }else if type_id==6u||type_id==7u{
        // World-space camera-facing ribbon segment (6) or velocity-stretched spark (7).
        // a.pos.xyz = segment midpoint, a.pos.w = half-width, a.shape.yzw = 0.5 * (p1 - p0).
        let seg=a.shape.yzw;
        let seg_len=length(seg);
        let endpoint=a.pos.xyz+seg*t.y;
        let to_eye=normalize(f.eye.xyz-endpoint);
        let tangent=select(vec3f(0.,1.,0.),seg/seg_len,seg_len>1e-5);
        var side=cross(to_eye,tangent);
        let side_len=length(side);
        if side_len>1e-5{
            side=side/side_len;
        }else{
            let up=select(vec3f(1.,0.,0.),vec3f(0.,1.,0.),abs(to_eye.y)<.9);
            side=normalize(cross(to_eye,up));
        }
        let world_p=endpoint+side*(t.x*radius);
        out.pos=f.clip*vec4f(world_p,1.);
        let d=length(a.pos.xyz-f.eye.xyz);
        let incident=dot((a.pos.xyz-f.eye.xyz)/max(.01,d),f.sun.xyz);
        let scatter=sat(.35+incident*.68);
        if lit{color*=dust_light(endpoint)+dust_lamps(endpoint);}
        else if type_id==7u{
            color*=4.5+scatter*2.5;
        }else{
            color*=sky_light(vec3f(0.,1.,0.))*.55+sunlight()*(.35+.45*scatter)+vec3f(.65);
        }
    }else{
        let dir=vec2f(cos(a.shape.y),sin(a.shape.y));
        let rotation=mat2x2f(dir,vec2f(-dir.y,dir.x));
        let center=f.clip*vec4f(a.pos.xyz,1.);
        let shape=select(vec2f(1.,a.shape.w),vec2f(a.shape.w,1.),type_id==4u);
        let uv=(rotation*(t*shape))*radius*2.*f.lens.x/f.screen.xy;
        out.pos=center+vec4f(uv,0.,0.);
        let d=length(a.pos.xyz-f.eye.xyz);
        let incident=dot((a.pos.xyz-f.eye.xyz)/max(.01,d),f.sun.xyz);
        let scatter=sat(.35+incident*.68);
        if lit{color*=dust_light(a.pos.xyz)+dust_lamps(a.pos.xyz);}
        else if type_id==0u{color*=dust_light(a.pos.xyz);}
        else if type_id==3u{color*=6.;}
        else if type_id==2u{color*=.45+scatter*3.;}
    }
    out.local=t;out.origin=a.pos;out.rgba=vec4f(color,a.color.w);out.form=a.shape;
    return extinguish_cloud(out);
}
// Distance from a sprite to the scene behind it, along the view axis, as a share of
// the depth over which it fades. Zero or less puts the sprite behind the scene.
fn clearance(space:f32,v:Billboard)->f32{return space/(.035+.55*v.origin.w);}
// Share of a sprite that smoke and glass in front of it leave in view. They are drawn
// before it. A sprite in the middle of them is half in front.
fn unveiled(v:Billboard)->f32{
    let front=textureLoad(veil,vec2i(v.pos.xy),0).xy;
    if front.y<.004{return 1.;}
    let gap=distance(v.origin.xyz,f.eye.xyz)-front.x/front.y;
    let soft=.05+.5*v.origin.w;
    return 1.-sat(front.y)*smoothstep(-soft,soft,gap);
}
@fragment fn dust(v:Billboard)->@location(0) vec4f{
    let depth=textureLoad(opaque,vec2i(v.pos.xy),0);
    let t=v.local;
    let kind=u32(v.form.x)%SCENE_LIT;
    if kind==1u||kind==5u{
        var a=v.rgba.a;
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
        return vec4f(v.rgba.rgb*v.clear+v.air,sat(a)*unveiled(v));
    }
    if depth>=v.pos.z{discard;}
    // Convert Reverse-Z depth at a fixed screen point to distance along the view axis.
    let seen=sat(clearance(camera_axial(depth)-1./v.pos.w,v));
    let c=surface(v);
    return vec4f(c.rgb,sat(c.a*seen)*unveiled(v));
}
struct Layered{
    @location(0) light:vec4f,
    // Opacity lost to things in front, whose outlines the overlay steadies over time.
    @location(1) hidden:vec4f,
}
@fragment fn dust_layer(v:Billboard)->Layered{
    // A fully transparent texel contributes to neither attachment.
    let c=surface(v);
    let a=sat(c.a)*unveiled(v);
    if a==0.{return Layered(vec4f(0.),vec4f(0.));}
    let here=vec2i(v.pos.xy);
    let mesh=textureLoad(composed,here,0).w<0.;
    // Ground that a sprite sinks into fades it and is no outline. Only what stands
    // clear in front counts as hiding it.
    if mesh{return Layered(vec4f(0.),vec4f(a));}
    let gap=clearance(camera_axial(textureLoad(opaque,here,0))-1./v.pos.w,v);
    if gap<=0.{return Layered(vec4f(0.),vec4f(a*sat(-gap-.5)));}
    // The scene moves with the jitter and the layer does not. The fade near a surface
    // blends the four texels around this point. What hides the sprite is read at one
    // texel, and the overlay undoes the jitter there, which keeps outlines narrow.
    let at=v.pos.xy+f.lens.yz*vec2f(.5,-.5)*f.screen.xy-.5;
    let base=vec2i(floor(at));let part=fract(at);let last=vec2i(f.screen.xy)-1;
    var fade=0.;var weight=0.;
    for(var n=0;n<4;n++){
        let o=vec2i(n&1,n>>1);
        let w=select(1.-part,part,o==vec2i(1));
        let contact=clearance(camera_axial(textureLoad(opaque,clamp(base+o,vec2i(0),last),0))-1./v.pos.w,v);
        if contact>0.{fade+=w.x*w.y*sat(contact);weight+=w.x*w.y;}
    }
    return Layered(vec4f(c.rgb,a*select(sat(gap),fade/weight,weight>.01)),vec4f(0.));
}
// Colour and opacity of an airborne sprite before the scene hides any of it.
fn surface(v:Billboard)->vec4f{
    let own=body(v);
    return vec4f(own.rgb*v.clear+v.air,own.a);
}
fn body(v:Billboard)->vec4f{
    if plays_sheet(v.form.x){return sheet_color(v);}
    let t=v.local;
    let q=dot(t,t);
    let lit=is_scene_lit(v.form.x);
    let kind=u32(v.form.x)%SCENE_LIT;
    let seed=v.form.z;
    var a=v.rgba.a;
    var c=v.rgba.rgb;
    if kind==0u{
        let g=textureSampleLevel(grain,tile,t*.067+vec2f(seed,.7*seed),.78);
        let h=textureSampleLevel(grain,tile,t*.21+vec2f(.36,seed),1.05);
        let clumps=g.r*.35+g.b*.393+h.r*.257;
        let d=q+.611*(clumps-.5);
        a*=(1.-smoothstep(.003,.989,d))*(.62+.75*h.g);
        c*=.86+.27*g.r;
    }else if kind==4u{
        a*=(1.-smoothstep(.06,.98,abs(t.y)))*(1.-t.x*t.x);
    }else if kind==6u{
        // Connected ribbon segment: smooth anti-aliased cross-section, seamless along t.y.
        let across=1.-smoothstep(.15,1.,abs(t.x));
        a*=across*across;
        if !lit{c*=1.+.6*exp(-3.5*t.x*t.x);}
    }else if kind==7u{
        // Velocity-stretched spark: hot core + smooth tapered streak along t.y.
        let across=1.-smoothstep(.05,1.,abs(t.x));
        let along=1.-smoothstep(.35,1.,abs(t.y));
        a*=across*across*along;
        if !lit{c*=1.+1.5*exp(-4.*t.x*t.x);}
    }else{
        a*=exp(-3.6*q)*sat(1.-q);
    }
    return vec4f(c,a);
}
