// Fullscreen live-inspector visualization and selection-outline composite.
// Kept completely separate from screen.wgsl to avoid conflicts and keep
// standalone exports untouched.
struct LivePresent{
    info:vec4u,    // x=mode, y=width, z=height, w=flags (bit0=srgbSurface, bit1=isolate, bit2=highlight, bit3=hasCost)
    params:vec4f,  // x=exposure, y=tagCount, z=0, w=0
    tags:array<vec4u,16>,
}
@group(0) @binding(0) var<uniform> cfg:LivePresent;
@group(0) @binding(1) var sight_tex:texture_2d<u32>;
@group(0) @binding(2) var shaded_tex:texture_2d<f32>;
@group(0) @binding(3) var wire_tex:texture_2d<f32>;
@group(0) @binding(4) var<storage,read> cost_buf:array<vec4u>;

struct Quad{
    @builtin(position) pos:vec4f,
    @location(0) uv:vec2f,
}
@vertex fn fullscreen(@builtin(vertex_index) i:u32)->Quad{
    let x=f32((i<<1u)&2u);
    let y=f32(i&2u);
    return Quad(vec4f(x*2.-1.,1.-y*2.,0.,1.),vec2f(x,y));
}

fn is_selected(tag:u32)->bool{
    if tag==0u{return false;}
    let n=min(u32(cfg.params.y),64u);
    for(var i=0u;i<n;i+=1u){
        if cfg.tags[i>>2u][i&3u]==tag{return true;}
    }
    return false;
}

fn srgb_encode(c:vec3f)->vec3f{
    let x=max(c,vec3f(0.));
    return select(1.055*pow(x,vec3f(1./2.4))-vec3f(.055),x*12.92,x<=vec3f(.0031308));
}

fn to_display(linear_rgb:vec3f)->vec3f{
    let clamped=clamp(linear_rgb,vec3f(0.),vec3f(1.));
    if (cfg.info.w&1u)!=0u{return clamped;}
    return srgb_encode(clamped);
}

fn tonemap_hdr(hdr:vec3f)->vec3f{
    let v=max(hdr*cfg.params.x,vec3f(0.));
    // As `film_spill` in `screen.wgsl`.
    let over=.02*max(v-vec3f(2.),vec3f(0.));
    let x=v+vec3f(.5*over.g+.3*over.b,over.r+over.b,.6*over.r+.5*over.g);
    let mapped=(x*(2.51*x+0.03))/(x*(2.43*x+0.59)+0.14);
    return to_display(clamp(mapped,vec3f(0.),vec3f(1.)));
}

fn hash_color(id:u32)->vec3f{
    if id==0u{return vec3f(.05,.06,.08);}
    var h=id*747796405u+2891336453u;
    h=((h>>((h>>28u)+4u))^h)*277803737u;
    h=(h>>22u)^h;
    let r=f32(h&255u)/255.;
    let g=f32((h>>8u)&255u)/255.;
    let b=f32((h>>16u)&255u)/255.;
    // Keep colors saturated and readable against dark UI.
    return mix(vec3f(.18,.22,.28),vec3f(.25+.75*r,.25+.75*g,.25+.75*b),.9);
}

fn heatmap(v:f32)->vec3f{
    let t=clamp(v,0.,1.);
    let c0=vec3f(.05,.07,.16);
    let c1=vec3f(.06,.45,.78);
    let c2=vec3f(.18,.84,.48);
    let c3=vec3f(.98,.85,.18);
    let c4=vec3f(.98,.18,.12);
    if t<.25{return mix(c0,c1,t*4.);}
    if t<.5{return mix(c1,c2,(t-.25)*4.);}
    if t<.75{return mix(c2,c3,(t-.5)*4.);}
    return mix(c3,c4,(t-.75)*4.);
}

fn sample_tag(p:vec2i,dims:vec2i)->u32{
    let q=clamp(p,vec2i(0),dims-vec2i(1));
    let s=textureLoad(sight_tex,q,0);
    return select(0u,s.x,s.y>0u);
}

fn outline_alpha(p:vec2i,dims:vec2i)->f32{
    if (cfg.info.w&4u)==0u||u32(cfg.params.y)==0u{return 0.;}
    let center=sample_tag(p,dims);
    let sel=is_selected(center);
    var edge=false;
    for(var dy=-2;dy<=2;dy+=1){
        for(var dx=-2;dx<=2;dx+=1){
            if dx==0&&dy==0{continue;}
            if abs(dx)+abs(dy)>3{continue;}
            let other=sample_tag(p+vec2i(dx,dy),dims);
            if sel{
                if !is_selected(other){edge=true;}
            }else if is_selected(other){
                edge=true;
            }
        }
    }
    return select(0.,select(.92,.65,sel),edge);
}

@fragment fn live_outline(v:Quad)->@location(0) vec4f{
    let dims=vec2i(textureDimensions(sight_tex));
    let p=clamp(vec2i(v.uv*vec2f(dims)),vec2i(0),dims-vec2i(1));
    let a=outline_alpha(p,dims);
    if a<=0.{discard;}
    return vec4f(.22,.91,1.,a);
}

@fragment fn live_present(v:Quad)->@location(0) vec4f{
    let dims=vec2i(textureDimensions(sight_tex));
    let p=clamp(vec2i(v.uv*vec2f(dims)),vec2i(0),dims-vec2i(1));
    let sight=textureLoad(sight_tex,p,0);
    let hit=sight.y>0u;
    let mode=cfg.info.x;
    let bg=to_display(vec3f(.045,.052,.068));
    var out=bg;

    if mode==0u||mode==1u{
        // presented (isolated) or linear color
        let sh=textureLoad(shaded_tex,p,0);
        out=select(bg,tonemap_hdr(sh.rgb),hit);
    }else if mode==2u{
        // albedo
        let sh=textureLoad(shaded_tex,p,0);
        out=select(bg,to_display(sh.rgb),hit);
    }else if mode==3u{
        // normals (world space -1..1 -> 0..1)
        let sh=textureLoad(shaded_tex,p,0);
        out=select(bg,clamp(sh.rgb*.5+.5,vec3f(0.),vec3f(1.)),hit);
    }else if mode==4u{
        // material (roughness, metal, ao)
        let sh=textureLoad(shaded_tex,p,0);
        out=select(bg,clamp(sh.rgb,vec3f(0.),vec3f(1.)),hit);
    }else if mode==9u{
        // shadow
        let sh=textureLoad(shaded_tex,p,0);
        out=select(bg,vec3f(clamp(sh.r,0.,1.)),hit);
    }else if mode==13u{
        // airVisibility
        let sh=textureLoad(shaded_tex,p,0);
        out=select(bg,clamp(sh.rgb,vec3f(0.),vec3f(1.)),hit);
    }else if mode==14u{
        // depth (axial meters log-mapped)
        let d=bitcast<f32>(sight.z);
        let g=clamp(1.-log2(1.+max(d,0.))/9.,0.,1.);
        out=select(vec3f(0.),vec3f(g),hit);
    }else if mode==15u{
        // velocity (pixel motion)
        let sh=textureLoad(shaded_tex,p,0);
        let vel=sh.xy;
        out=select(bg,vec3f(clamp(vel.x*.08+.5,0.,1.),clamp(vel.y*.08+.5,0.,1.),clamp(length(vel)*.15,0.,1.)),hit);
    }else if mode==16u{
        // ids
        out=select(bg,hash_color(sight.x),hit);
    }else if mode==17u{
        // materialIds
        out=select(bg,hash_color(sight.y),hit);
    }else if mode==18u{
        // wireframe over dimmed shaded base
        let sh=textureLoad(shaded_tex,p,0);
        let w=textureLoad(wire_tex,p,0);
        let base=select(bg,tonemap_hdr(sh.rgb)*.28,hit);
        out=mix(base,w.rgb,w.a);
    }else if mode==19u{
        // overdraw cost heatmap
        let idx=u32(p.y)*cfg.info.y+u32(p.x);
        let c=cost_buf[idx];
        let overdraw=f32(c.x);
        out=select(bg,heatmap(log2(1.+overdraw)/4.5),overdraw>0.);
    }else if mode==20u{
        // volumetric cloud diagnostic: (radiance luma, transmittance, depthKm, opacity)
        let sh=textureLoad(shaded_tex,p,0);
        let rad=tonemap_hdr(vec3f(sh.r));
        let depth_heat=heatmap(clamp(log2(1.+max(sh.b,0.))/5.5,0.,1.));
        let cloud_vis=mix(depth_heat*.35+rad*.65,rad,.55);
        let sky_bg=to_display(vec3f(.04,.07,.14));
        out=mix(select(sky_bg,bg*.75,hit),cloud_vis,clamp(sh.a,0.,1.));
    }else{
        // direct (5), indirect (6), bounce (7), specular (8), fog (10), emission (11), localRadiance (12)
        let sh=textureLoad(shaded_tex,p,0);
        out=select(bg,tonemap_hdr(sh.rgb),hit);
    }

    let oa=outline_alpha(p,dims);
    if oa>0.{
        out=mix(out,vec3f(.22,.91,1.),oa);
    }
    return vec4f(out,1.);
}
