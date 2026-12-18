// Surface positions, displacements, flow and wake envelopes come from
// world::water. Capillary normals, foam breakup and caustics are cosmetic.
fn water_ripples(uv:vec2f)->vec3f{
    let x=noise(uv*2.7);
    let y=noise(uv.yx*vec2f(4.22,9.16)+vec2f(31.2,17.8));
    let z=noise(uv*8.+14.27);
    return vec3f(x,y,z);
}
fn stream_noise(uv:vec2f,flow:vec2f)->vec3f{
    // Crossfade two continuously advected tiles to keep the field bounded.
    let phase=fract(.31*f.eye.w+noise(uv*.17));
    let offset=fract(phase+.5);
    let a=water_ripples(uv-flow*phase*2.2);
    let b=water_ripples(uv-flow*offset*2.2+9.37);
    return mix(a,b,abs(2.*phase-1.));
}
// Dual-layer counter-drifting interference caustics projected onto 3D submerged
// world coordinates along the sun ray (sticks to seabed/props instead of screen).
fn caustic_layer(p:vec2f,t:f32)->f32{
    let q=p+vec2f(sin(p.y*1.7+t*.9),cos(p.x*1.5-t*.75))*.42;
    let a=abs(sin(q.x*2.3+t*.85)+cos(q.y*2.1-t*.72));
    let b=abs(sin((q.x*.866-q.y*.5)*2.7-t*.68)+cos((q.x*.5+q.y*.866)*2.5+t*.91));
    let ridge=1.-sat(min(a,b)*.65);
    return ridge*ridge*ridge;
}
fn water_caustics(world_p:vec3f,water_y:f32,t:f32,dist_filter:f32)->f32{
    let col_depth=max(0.,water_y-world_p.y);
    if col_depth<=.005||f.sun.y<=.04||dist_filter<=.01{return 0.;}
    let proj=world_p.xz-f.sun.xyz.xz*(col_depth/max(.22,f.sun.y));
    let c0=caustic_layer(proj*1.35+vec2f(t*.18,-t*.13),t);
    let c1=caustic_layer(proj*1.92*mat2x2f(.8,-.6,.6,.8)+vec2f(-t*.15,t*.21)+7.3,t*1.17);
    let net=sat((c0+c1)*.62+c0*c1*1.4);
    let shallow_ramp=smoothstep(.02,.28,col_depth)*exp(-.22*col_depth);
    return net*shallow_ramp*dist_filter;
}
// Multi-scale cellular foam pattern for shorelines, wakes and wave crests.
fn foam_cells(q:vec2f,flow:vec2f)->f32{
    let n0=stream_noise(q*1.6,flow);
    let n1=noise(q*5.8-flow*f.eye.w*.7+vec2f(n0.x,n0.y)*1.3);
    let lace=smoothstep(.34,.82,n0.z*.55+n0.y*.25+n1*.45);
    return lace;
}
fn submerged_medium(c:vec3f,dir:vec3f,depth:f32,immersion:f32)->vec3f{
    // Beer-Lambert wavelength-dependent underwater extinction & volumetric shafts.
    let sigma=vec3f(.34,.115,.082);
    let attenuation=exp(-sigma*depth);
    let sky=exp(-.072*immersion)*(.44+.56*sat(dir.y+.22))*sky_factor();
    let tint=max(vec3f(.016,.086,.106),f.lake.rgb);
    let sun_dot=sat(dot(dir,f.sun.xyz));
    let shafts=pow(sun_dot,10.)*.24+pow(sun_dot,3.)*.06;
    let at=f.eye.xyz+dir*min(depth,22.);
    let surface_y=f.eye.y+immersion;
    let caustic=water_caustics(at,surface_y,f.eye.w,exp(-.0035*depth*depth))*cloud_shadow(at);
    let filaments=noise(at.xz*1.4+vec2f(.3,.48)*f.eye.w);
    let lit_c=c*(vec3f(1.)+sunlight()*(caustic*.55));
    return lit_c*attenuation*(1.+.09*filaments)+
        (1.-attenuation)*sky*(tint+shafts*vec3f(.24,.82,1.)*(.55+filaments));
}
fn shade_water(hit:HydroHit,dir:vec3f,d:f32,opaque:vec3f,uv:vec2f,immersion:f32)->vec3f{
    let sheet=hit.kind==4u;
    let submerged=immersion>0.&&!sheet;
    let pos=hit.position;
    let tilt=normalize(hit.normal*vec3f(hit.coherence,1.,hit.coherence));
    let face=select(tilt,-tilt,dot(tilt,dir)>0.);
    let tangent=normalize(cross(select(vec3f(0.,0.,1.),vec3f(0.,1.,0.),sheet),face));
    let bitangent=cross(tangent,face);
    let q=select(pos.xz,vec2f(dot(pos,tangent),pos.y*.24),sheet);
    let flow=select(hit.velocity.xz+vec2f(.046,.086)*f.weather.x,
        vec2f(.01,hit.velocity.y*.19),sheet);
    // Average the three capillary noise bands over the projected pixel.
    // A smoothed value lattice has most energy near pi/2 radians per cell.
    // The lower-frequency, directional waves have their own analytic filter.
    let cosine=select(abs(dir.y),abs(dot(face,dir)),sheet||hit.kind==3u);
    let pixel=hit.distance/(max(f.lens.x,1.)*max(.001,cosine));
    let weight=exp(-vec3f(1.5,10.5,13.2)*pixel*pixel);
    var ripple=vec3f(.5);
    if pixel<2.5{ripple+=weight*(stream_noise(q,flow)-.5);}
    let power=select(.086,.28,sheet)+.074*hit.wake+.133*f.weather.z;
    // Residual slope power widens the highlight instead of letting
    // undersampled specular glints appear and disappear with camera jitter.
    let variance=hit.variance+.05*power*power*(2.-dot(weight.xy,weight.xy));
    let n=normalize(face+power*((ripple.x-.5)*tangent+(ripple.y-.5)*bitangent));
    let view=sat(dot(-dir,n));
    // A reflection ray below the ocean horizon can hit the submerged
    // terrain in screen space. Fade those facets to the horizon lobe.
    let open=hit.kind==1u&&!submerged;
    let bounce=reflect(dir,n);
    let clear=select(1.,smoothstep(0.,.055,bounce.y),open);
    var reflection=bounce;
    if open&&bounce.y<0.{reflection=normalize(vec3f(bounce.x,1e-5,bounce.z));}
    var remote=sky_light(reflection);
    if f.sky.x>.5{
        let level=clamp(6.*sqrt(sqrt(variance)),1.3,6.);
        remote=panorama(reflection,level)*f.sky.z;
    }
    if submerged{remote=vec3f(.024,.066,.1);}
    var reflected_light=remote;
    if clear>0. {
        let env_fb=select(ssr_fallback(pos+n*.034,reflection,remote),remote,open);
        let local=reflected(pos+n*.034,reflection,env_fb,select(22,9,f.settings.x!=0u),uv*f.screen.xy);
        reflected_light=mix(remote,local,clear);
    }
    var fresnel=.02037+.97963*pow(1.-view,5.);
    if open{
        let horizon_fresnel=.02037+.97963*pow(1.-sat(-dir.y),5.);
        fresnel=mix(horizon_fresnel,fresnel,clear);
    }
    // Snell's window total internal reflection ring when looking up from underwater.
    if submerged{fresnel=mix(1.,fresnel,smoothstep(.655,.688,view));}
    let length_inside=select(max(0.,d-hit.distance),.18,sheet);
    // True Snell's Law ray-bent refraction with foreground occlusion guard.
    let eta=select(1./1.333,1.333,submerged);
    let t_ray=refract(dir,n,eta);
    let refr_dir=select(dir,normalize(t_ray),dot(t_ray,t_ray)>1e-6);
    let bend_dist=min(length_inside,select(1.85,.32,sheet));
    let proj_uv=uv_for(f.clip*vec4f(pos+refr_dir*bend_dist,1.));
    let raw_bend=mix(uv,proj_uv,sat(length_inside*2.8)*select(1.,.45,open));
    let bend=clamp(raw_bend,vec2f(.002),vec2f(.998));
    let cand_z=z_at(bend);
    let candidate=point(bend,cand_z);
    let valid_refract=distance(candidate,f.eye.xyz)>hit.distance+.018;
    var transmitted=select(opaque,source(bend),valid_refract);
    // Subtle chromatic dispersion in clear shallow water.
    if !submerged&&valid_refract&&length_inside<4.5&&pixel<.8{
        let shift=(bend-uv)*.08;
        let uv_r=clamp(bend+shift,vec2f(.002),vec2f(.998));
        let uv_b=clamp(bend-shift,vec2f(.002),vec2f(.998));
        let ok_r=distance(point(uv_r,z_at(uv_r)),f.eye.xyz)>hit.distance+.018;
        let ok_b=distance(point(uv_b,z_at(uv_b)),f.eye.xyz)>hit.distance+.018;
        transmitted=vec3f(select(transmitted.r,source(uv_r).r,ok_r),transmitted.g,select(transmitted.b,source(uv_b).b,ok_b));
    }
    let bed_pos=select(point(uv,z_at(uv)),candidate,valid_refract);
    let col_depth=select(max(0.,pos.y-bed_pos.y),.18,sheet);
    let tint=max(vec3f(.008,.031,.037),f.lake.rgb);
    let sun=sunlight()*cloud_shadow(pos);
    // Physically grounded Beer-Lambert spectral extinction + 3D world-space caustics.
    let sigma_w=mix(vec3f(.62,.24,.16),vec3f(.82,.35,.24),sat(1.-luma(tint)*5.));
    let absorption=exp(-sigma_w*length_inside);
    let caustic_dist=exp(-.0018*hit.distance*hit.distance)*weight.z;
    let caustic=water_caustics(bed_pos,pos.y,f.eye.w,caustic_dist)*cloud_shadow(bed_pos);
    // Wave-crest subsurface turquoise scattering when backlit by sun.
    let crest=sat(1.-face.y)*2.4+sat(length(hit.velocity)*.25);
    let sss_phase=pow(sat(dot(dir,f.sun.xyz)),4.)*.65+.18*sat(dot(face,f.sun.xyz));
    let sss=sun*vec3f(.04,.34,.36)*sss_phase*sat(crest)*(1.-fresnel)*select(1.,0.,sheet||submerged);
    let lit_bed=transmitted*(vec3f(1.)+sun*(caustic*.75));
    var medium=mix(tint*sky_factor()+sss,lit_bed,absorption)+sss*.35;
    if submerged{medium=transmitted;}
    // Shoreline & contact foam: surging shallow foam ribbons + cellular lace breakup,
    // preserving simulation wake, foam envelope and waterfall sheets.
    let shallows=1.-smoothstep(.02,.48,min(col_depth,length_inside));
    let motion=length(hit.velocity)+2.6*length(tilt.xz);
    let activity=max(hit.wake,select(smoothstep(.22,1.3,motion),1.,sheet));
    let cells=foam_cells(q,flow);
    let surge=smoothstep(.25,.92,sin(col_depth*13.-f.eye.w*2.3+cells*4.2)*.5+.5);
    let shore_foam=shallows*(.45+.55*surge)*smoothstep(.15,.72,cells+.28*shallows)*select(1.,0.,open&&pixel>1.2);
    let turbulence=max(hit.foam,select(shallows*.76,.55,sheet));
    let trail=smoothstep(.46,1.22,turbulence*activity+cells*.68);
    let white=sat(max(trail*sqrt(activity),shore_foam*.82));
    let focus=select(460.,74.,sheet);
    let spread=1./(1.+2.*variance*focus);
    let bright=spread*pow(sat(dot(reflection,f.sun.xyz)),focus*spread);
    let spec=mix(medium,reflected_light,fresnel)+sun*bright*mix(.25,1.3,fresnel);
    let foam_lit=vec3f(.62,.68,.71)*sky_factor()+sun*.16;
    let film=mix(spec,foam_lit,white*.82);
    if submerged{return film;}
    return atmosphere(pos,film,dir,hit.distance);
}
