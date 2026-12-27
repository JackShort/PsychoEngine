// Particles that play a film. Linked into particles.wgsl, behind particle_sheet_table.wgsl,
// only for a scene that has one, so other scenes do not bind the surfaces.
// The same layers as in main.wgsl.
@group(0) @binding(10) var surface_colors:texture_2d_array<f32>;
@group(0) @binding(11) var surface_responses:texture_2d_array<f32>;
// Match art::material::MAX_LAYERS (2016 * 16 B = 32,256 B uniform).
struct SurfaceLayers{layer:array<vec4f,2016>}
@group(0) @binding(12) var<uniform> surface_layers:SurfaceLayers;
/*OE_SHEET_DETAIL*/
// Light on white gas that the film shows fully lit by its sun, and by its sky.
const GAS_SUN:f32=.42;
const GAS_SKY:f32=.67;
fn sheet_card(a:Sprite,t:vec2f,blank:Billboard)->Billboard{
    var out=blank;
    let code=u32(a.shape.x);
    let s=sheets.at[(code>>SHEET_SHIFT)-1u];
    if s.ids.x==0u{return out;}
    let half_size=vec2f(1.,s.form.x)*a.pos.w*sheet_width(s,a.shape.w);
    let dir=vec2f(cos(a.shape.y),sin(a.shape.y));
    let rotation=mat2x2f(dir,vec2f(-dir.y,dir.x));
    let center=f.clip*vec4f(a.pos.xyz,1.);
    let corner=rotation*((t-vec2f(0.,2.*s.form.y-1.))*half_size);
    out.pos=center+vec4f(corner*2.*f.lens.x/f.screen.xy,0.,0.);
    var flip=sheet_flag(s,SHEET_MIRROR)&&a.shape.z<.5;
    let ambient=sky_light(vec3f(0.,1.,0.))*GAS_SKY+dust_lamps(a.pos.xyz);
    if sheet_flag(s,SHEET_GAS){
        // Turn the lit side of the film to the side of the picture where the sun stands.
        let right=vec3f(f.clip[0][0],f.clip[1][0],f.clip[2][0]);
        flip=!sheet_flag(s,SHEET_ONE_SIDED)&&(dot(right,f.sun.xyz)>0.)!=sheet_flag(s,SHEET_SUN_RIGHT);
        out.key=a.color.rgb*sunlight()*GAS_SUN;
        out.rgba=vec4f(a.color.rgb*ambient,a.color.w);
    }else{
        let lit=is_scene_lit(a.shape.x);
        out.rgba=vec4f(a.color.rgb*select(vec3f(1.),dust_light(a.pos.xyz)+dust_lamps(a.pos.xyz),lit),a.color.w);
    }
    out.local=vec2f(select(t.x,-t.x,flip),t.y);
    // `clearance` reads the depth of the soft contact as a radius.
    let soft=select(.05+.12*a.pos.w,s.form.z,s.form.z>0.);
    out.origin=vec4f(a.pos.xyz,max(0.,(soft-.035)/.55));
    // The level at which one texel covers one pixel, as `baked` in main.wgsl picks it.
    let config=surface_layers.layer[s.ids.x-1u];
    let pixels=max(vec2f(1.),2.*half_size*f.lens.x/max(.001,center.w));
    let span=max(1./(s.cells.x*pixels.x),1./(s.cells.y*pixels.y));
    out.form=vec4f(a.shape.x,a.shape.w,max(config.y,log2(max(.001,span*config.w))-.36),0.);
    return out;
}
struct SheetTexel{color:vec4f,heat:f32,bright:f32,motion:vec2f}
fn sheet_texel(slot:u32,config:vec4f,uv:vec2f,lod:f32,need_response:bool)->SheetTexel{
    var color:vec4f;
    var response=vec4f(0.);
    /*OE_SHEET_DETAIL_PAIR*/{
        color=textureSampleLevel(surface_colors,tile,uv,i32(slot),lod);
        if need_response{response=textureSampleLevel(surface_responses,tile,uv,i32(slot),lod);}
    }
    return SheetTexel(vec4f(rgb(color.rgb),color.a),response.w,response.z,response.xy);
}
// `way` is a way on the frame, in shares of it, right and down.
fn sheet_picture(s:Sheet,config:vec4f,frame:f32,width:f32,p:vec2f,way:vec2f,lod:f32,need_response:bool)->SheetTexel{
    // Frames filmed through a lens that pulls back show the same place at another size.
    let foot=vec2f(0.,2.*s.form.y-1.);
    let q=foot+(p-foot)*(width/sheet_width(s,frame));
    let edge=.5*exp2(max(0.,lod))*s.cells.xy/max(1.,config.w);
    let at=clamp(vec2f(.5+.5*q.x,.5-.5*q.y)+way,min(edge,vec2f(.5)),max(1.-edge,vec2f(.5)));
    let row=floor((frame+.5)/s.cells.x);
    let cell=vec2f(round(frame-row*s.cells.x),row);
    return sheet_texel(s.ids.x-1u,config,(cell+at)/s.cells.xy,lod,need_response);
}
fn sheet_color(v:Billboard)->vec4f{
    let s=sheets.at[(u32(v.form.x)>>SHEET_SHIFT)-1u];
    let config=surface_layers.layer[s.ids.x-1u];
    // Nothing of the surface has arrived yet.
    if config.x<=0.{return vec4f(0.);}
    let last=s.cells.z-1.;
    let now=floor(v.form.y);
    let width=sheet_width(s,v.form.y);
    let part=v.form.y-now;
    let blends=sheet_flag(s,SHEET_BLEND)&&part>0.;
    // What is here at this moment comes from a little back on this frame, and goes on to a
    // little farther on the next.
    var way=vec2f(0.);
    if blends&&s.ids.y>=65536u{
        let m=sheet_picture(s,config,now,width,v.local,vec2f(0.),v.form.z,true).motion;
        way=(m*255.-128.)/127.*(f32(s.ids.y>>16u)/65535.);
    }
    // The response map carries motion (read above), heat and brightness.
    // Cold gas and ordinary colour sheets need only the colour map here.
    let fire=sheet_flag(s,SHEET_GAS)&&s.fire.w!=0.;
    var picture=sheet_picture(s,config,now,width,v.local,-part*way,v.form.z,fire);
    if blends{
        let next=select(min(now+1.,last),select(now+1.,0.,now>=last),sheet_flag(s,SHEET_LOOP));
        let on=(1.-part)*way*(sheet_width(s,now)/sheet_width(s,next));
        let other=sheet_picture(s,config,next,width,v.local,on,v.form.z,fire);
        picture=SheetTexel(mix(picture.color,other.color,part),mix(picture.heat,other.heat,part),
            mix(picture.bright,other.bright,part),vec2f(0.));
    }
    if !sheet_flag(s,SHEET_GAS){return vec4f(v.rgba.rgb*picture.color.rgb,v.rgba.a*picture.color.a);}
    let cover=picture.color.a;
    let lit=v.key*picture.color.r+v.rgba.rgb*picture.color.b;
    if !fire{return vec4f((lit*cover)/max(cover,.02),v.rgba.a*cover);}
    // Cooler gas is deeper and purer in colour, the hottest nearly white.
    let c=s.fire.rgb;
    let h=picture.heat;
    // The lowest steps are dark, as compressed blocks cannot keep air at exactly nothing.
    let step=max(0.,(picture.bright*255.-4.)/251.);
    let bright=select(1.,step*step,sheet_flag(s,SHEET_FIRE_MAP));
    let flame=bright*s.fire.w*(c*c*.09*smoothstep(.02,.25,h)+c*.36*smoothstep(.22,.52,h)
        +sqrt(c)*.62*smoothstep(.48,.78,h)+mix(sqrt(c),vec3f(1.),.8)*.62*smoothstep(.76,1.,h));
    // Fire shows against a bright scene too, so it hides what is behind it.
    let hide=max(cover,.9*sat(max(flame.r,max(flame.g,flame.b))*1.4));
    return vec4f((lit*cover+flame)/max(hide,.02),v.rgba.a*hide);
}
