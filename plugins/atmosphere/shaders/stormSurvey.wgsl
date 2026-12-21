// Bounds for the view integral are clipped to real, already rendered depth.
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let size=viewport();
    if (any(gid.xy>=size)){return;}
    let uv=(vec2f(gid.xy)+.5)/vec2f(size);
    let px=vec2u(uv*oe.screen.xy);
    let depth=textureLoad(zbuffer,px,0);
    let distance=textureLoad(background,px,0).w;
    let solid=depth>0. && distance>0.;
    let far=min(60000.,select(60000.,distance,solid));
    let direction=oe_ray(uv);
    var entry=far;
    var exit=0.;
    var low=vec2f(far,0.);
    var high=vec2f(far,0.);
    // oe:repeat 8 i
    if (cloudEnabled(i)) {
        let pair=interval(oe.eye.xyz,direction,132u+i*6u);
        let limit=min(far,pair.y);
        if (pair.x<limit) {
            entry=min(entry,pair.x);
            exit=max(exit,limit);
            if (storm[132u+i*6u].w==1.) {
                low=vec2f(min(low.x,pair.x),max(low.y,limit));
            } else {
                high=vec2f(min(high.x,pair.x),max(high.y,limit));
            }
        }
    }
    // oe:end
    var mask=vec4f(0.);
    var shade=0.;
    if (solid) {
        let point=oe.eye.xyz+direction*far;
        mask=surfaceAt(point);
        shade=castShadow(point);
    }
    // Skip the empty gap between disjoint layers. Otherwise integrate
    // their union exactly once so overlapping densities remain additive.
    var spans=vec4f(entry,exit,0.,0.);
    if (low.y>low.x && high.y>high.x) {
        if (low.y<high.x){spans=vec4f(low,high);}
        if (high.y<low.x){spans=vec4f(high,low);}
    }
    textureStore(stormLayers,gid.xy,spans);
    textureStore(stormMask,gid.xy,mask);
    textureStore(stormPlan,gid.xy,vec4f(entry,exit,far,shade));
}
