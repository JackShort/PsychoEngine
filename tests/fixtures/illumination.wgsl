// Render lit ceramic studs on the same panel as the native shadow fixture.
// A thin readout along the top returns linear measurements in known pixels.
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    let corners=array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.));
    return vec4f(corners[i],0.,1.);
}
@fragment fn fs_main(@builtin(position) pixel:vec4f)->OESurface{
    let reference=vec3f(0.,1.5,-.99);
    var p=reference;
    var n=vec3f(0.,0.,1.);
    let probe=pixel.y<3.&&pixel.x<12.;
    let column=u32(pixel.x);
    if !probe{
        let ray=oe_ray(pixel.xy*oe.screen.zw);
        let t=(reference.z-oe.eye.z)/ray.z;
        let hit=oe.eye.xyz+t*ray;
        let offset=hit.xy-reference.xy;
        let center=round(offset/.45)*.45;
        let q=offset-center;
        let r=.143;
        if dot(q,q)>r*r||abs(center.x)>3.2||abs(center.y)>1.45{discard;}
        let h=sqrt(max(0.,r*r-dot(q,q)));
        p=hit+vec3f(0.,0.,h);
        n=vec3f(q,h)/r;
        if distance(oe.eye.xyz,p)>textureLoad(scene,vec2i(pixel.xy),0).w+.01{discard;}
    }
    let sun=oe_shadow_visibility(p,n);
    var total=vec3f(0.);
    var selected:OELightSample;
    var last:OELightSample;
    // Readout columns 5, 6, 10 and 11 put their own question to the last
    // slot: another slot, the reversed normal or a point 100 m up. Nine
    // queries would exceed the statement budget, so the draw asks eight.
    let ask=probe&&(column==5u||column==6u||column>=10u);
    let slot=select(select(0u,8u,column==5u),0xffffffffu,column==10u);
    let at=select(p,p+vec3f(0.,100.,0.),column==11u);
    let facing=select(n,-n,column==6u);
    // oe:repeat 8 k
    let mine=ask&&k==7u;
    let lamp=oe_local_light(select(p,at,mine),select(n,facing,mine),select(k,slot,mine));
    total+=lamp.radiance*lamp.cosine;
    if k==0u{selected=lamp;}
    if k==7u{last=lamp;}
    // oe:end
    if probe {
        var value=total;
        if column==1u{value=vec3f(sun,selected.visibility,selected.cosine);}
        if column==2u{value=selected.position;}
        if column==3u{value=vec3f(f32(selected.source),selected.range,select(0.,1.,selected.complete));}
        if column==4u{value=last.radiance;}
        if ask{value=last.radiance;}
        if column==7u{value=selected.radiance;}
        if column==8u{value=selected.wi;}
        if column==9u{value=vec3f(oe_shadow_visibility(vec3f(500.,10.,900.),n));}

        return OESurface(vec4f(value,1.),vec4f(0.));
    }
    let irradiance=total+oe.direct.rgb*max(0.,dot(oe.sun.xyz,n))*sun;
    let color=vec3f(.65,.5,.28)*(.022+irradiance*.318309886);
    return oe_surface(color,p,p,0.);
}
