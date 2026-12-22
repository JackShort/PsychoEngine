// Loose particles drawn as small lit drops. Each region instance covers half
// of the pool, and particles inside the bulk collapse to nothing.
struct Drop {
    @builtin(position) clip:vec4f,
    @location(0) uv:vec2f,
    @location(1) @interpolate(flat) color:vec4f,
    @location(2) world:vec3f,
    @location(3) prior:vec3f
}
@vertex fn vs_main(@builtin(vertex_index) v:u32,@builtin(instance_index) copy:u32) -> Drop {
    var out:Drop;
    out.clip=vec4f(2.,2.,2.,1.);
    let i=v/6u+65536u*copy;
    let s=slotOf(i);
    if (!s.ok){return out;}
    let a=bodies[2u*i];
    if (a.w<=0.){return out;}
    let motion=bodies[2u*i+1u];
    let g=gridOf(s.r);
    let b=80u*s.r;
    let field=surfaceAt(g,a.xyz/g.d);
    // Inside or just under the surface the smooth mesh already covers it.
    let loose=1.-smoothstep(.1,.32,field);
    if (loose<=0.){return out;}
    let q=spec[b+2u];
    let world=spec[b+1u].xyz+turn(q,a.xyz-.5*spec[b+3u].xyz);
    let velocity=turn(q,motion.xyz);
    let grain=random3(i*13u+5u);
    let unit=min(g.d.x,min(g.d.y,g.d.z));
    let murky=smoothstep(1.,2.8,dot(spec[b+14u].rgb,vec3f(.3333))+spec[b+13u].w);
    // A particle stands for an eighth of a cell. Clear liquid breaks into a
    // few small drops, thick liquid stays in clods.
    let radius=unit*mix(.035+.085*grain.x*grain.x,.24+.16*grain.x,murky)*(.5+.5*loose);
    let away=world-oe.eye.xyz;
    let ray=normalize(away);
    // Stretch along the motion a camera shutter would see.
    let streak=velocity/60.*.45;
    let flat0=streak-ray*dot(streak,ray);
    let long0=length(flat0);
    let side=select(normalize(cross(ray,vec3f(.13,1.,.07))),flat0/max(1e-6,long0),long0>1e-5);
    let up=cross(ray,side);
    let corner=array(vec2f(-1.,-1.),vec2f(1.,-1.),vec2f(-1.,1.),vec2f(-1.,1.),vec2f(1.,-1.),vec2f(1.,1.))[v%6u];
    let p=world+side*corner.x*(radius+long0)+up*corner.y*radius;
    out.clip=oe.clip*vec4f(p,1.);
    out.uv=corner;
    out.color=vec4f(mix(vec3f(.8,.88,.92),spec[b+13u].rgb,murky),mix(.2+.6*motion.w,1.,murky)*loose);
    out.world=p;
    out.prior=p-velocity*f32(min(oe.ids.y,3u))/60.;
    return out;
}
@fragment fn fs_main(in:Drop) -> OESurface {
    let d=dot(in.uv,in.uv);
    if (d>1.){discard;}
    let bulge=sqrt(1.-d);
    let ray=normalize(in.world-oe.eye.xyz);
    let sun=max(vec3f(0.),oe.direct.rgb)*oe_shadow_visibility(in.world,oe.sun.xyz);
    let sky=oe_sample_sky(dome,tile,vec3f(0.,1.,0.),5.)*oe.sky.z;
    let ahead=pow(max(0.,dot(ray,oe.sun.xyz)),6.);
    // Opaque clods shade like a ball. Clear drops glow at the rim.
    let solid=smoothstep(.85,1.,in.color.a);
    let clear=sky*.7+sun*(.12+.05*bulge+.4*ahead);
    let light=mix(clear,sky*(.35+.3*bulge)+sun*.31831*(.25+.75*bulge),solid);
    var out=oe_surface(in.color.rgb*light,in.world,in.prior,.6*in.color.a);
    // Alpha blending keeps the scene's distance and motion.
    out.color.a=in.color.a*mix(smoothstep(1.,.35,d),smoothstep(1.,.85,d),solid);
    return out;
}
