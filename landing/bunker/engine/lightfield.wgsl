// Static room. Reproject the entrance light transfer onto opaque scene surfaces.
// The optical push changes the lens, preserving the original sample directions.
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3))[i],0.,1.);
}
@fragment fn fs_main(@builtin(position) pixel:vec4f)->@location(0) vec4f {
    let src=textureLoad(scene,vec2i(pixel.xy),0);
    let uv=pixel.xy*oe.screen.zw;
    let anchor=vec3f(-.204,1.518,2.605);
    let forward=normalize(vec3f(-.23,-.025,-3.6)-anchor);
    let right=normalize(cross(forward,vec3f(0,1,0)));
    let up=cross(right,forward);
    let p=oe.eye.xyz+oe_ray(uv)*src.w;
    let dir=p-anchor;
    let proj=.5+vec2f(dot(dir,right)*.5625,-dot(dir,up))*(.5/tan(radians(31.74)))/max(.01,dot(dir,forward));
    let edge=1./f32(textureDimensions(gains,0).x);
    let at=clamp(proj,vec2f(edge),vec2f(1.-edge))*vec2f(1.,.5);
    let diffuse=textureSampleLevel(gains,bilinear,at,0.).rgb;
    let delta=textureSampleLevel(gains,bilinear,at+vec2f(0.,.5),0.).rgb;
    let pulse=pow(.5+.5*cos(6.283185*oe.eye.w),5.);
    let response=sqrt(.025+clamp(src.rgb,vec3f(0.),vec3f(.34)));
    let color=5.*diffuse*diffuse*response+delta*delta*pulse;
    return vec4f(color,src.a);
}
