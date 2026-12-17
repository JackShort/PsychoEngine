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
fn submerged_medium(c:vec3f,dir:vec3f,depth:f32,immersion:f32)->vec3f{
    let attenuation=exp(-vec3f(.334,.109,.083)*depth);
    let sky=exp(-.077*immersion)*(.43+.58*sat(dir.y+.2))*sky_factor();
    let tint=max(vec3f(.016,.086,.106),f.lake.rgb);
    let shafts=pow(sat(dot(dir,f.sun.xyz)),12.)*.18;
    let at=f.eye.xyz+dir*min(depth,18.);
    let filaments=noise(at.xz*1.4+vec2f(.3,.48)*f.eye.w);
    return c*attenuation*(1.+.11*filaments)+
        (1.-attenuation)*sky*(tint+shafts*vec3f(.22,.79,1.)*(.5+filaments));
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
        let local=reflected(pos+n*.034,reflection,remote,select(16,7,f.settings.x!=0u));
        reflected_light=mix(remote,local,clear);
    }
    var fresnel=.02037+.97963*pow(1.-view,5.);
    if open{
        let horizon_fresnel=.02037+.97963*pow(1.-sat(-dir.y),5.);
        fresnel=mix(horizon_fresnel,fresnel,clear);
    }
    if submerged{fresnel=mix(1.,fresnel,smoothstep(.65,.687,view));}
    let length_inside=select(max(0.,d-hit.distance),.18,sheet);
    let bend=clamp(uv+(ripple.xy-.5)*.026*sat(length_inside*3.),vec2f(.001),vec2f(.999));
    let candidate=point(bend,z_at(bend));
    // Screen refraction must not pull a nearer object through the surface.
    let transmitted=select(opaque,source(bend),distance(candidate,f.eye.xyz)>hit.distance+.018);
    let tint=max(vec3f(.008,.031,.037),f.lake.rgb);
    let absorption=exp(-vec3f(.76,.31,.216)*length_inside);
    let caustic=weight.z*pow(sat(1.-abs(ripple.x-ripple.z)*5.),3.);
    var medium=mix(tint*sky_factor(),transmitted*(1.+.12*caustic),absorption);
    if submerged{medium=transmitted;}
    // Contact alone does not produce whitewater. Require moving water,
    // steepening wave faces, a wake or a sheet, then break the foam into
    // patches. Preserve the simulation's shared surface and foam envelope.
    let shallows=1.-smoothstep(.018,.36,length_inside);
    let motion=length(hit.velocity)+2.6*length(tilt.xz);
    let activity=max(hit.wake,select(smoothstep(.24,1.35,motion),1.,sheet));
    let turbulence=max(hit.foam,select(shallows*.73,.55,sheet));
    let cells=.55*ripple.z+.45*ripple.y;
    let trail=smoothstep(.49,1.27,turbulence*activity+cells*.69);
    let white=trail*sqrt(activity);
    let focus=select(460.,74.,sheet);
    let spread=1./(1.+2.*variance*focus);
    let bright=spread*pow(sat(dot(reflection,f.sun.xyz)),focus*spread);
    let sun=sunlight()*cloud_shadow(pos);
    let spec=mix(medium,reflected_light,fresnel)+sun*bright*mix(.25,1.3,fresnel);
    let film=mix(spec,vec3f(.54,.61,.63)*sky_factor()+sun*.09,white*.79);
    if submerged{return film;}
    return atmosphere(pos,film,dir,hit.distance);
}
