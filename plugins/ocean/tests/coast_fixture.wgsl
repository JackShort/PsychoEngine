// Calibrated forcing for the public GPU conformance test. This populates
// exactly the buffers read by the production solver. No draw pass is needed.
@compute @workgroup_size(8,8)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let p = vec2f(gid.xy)*.5-64.;
    let t = oe.clock.z;
    let depth = mix(12.,.12*(p.x+22.),smoothstep(-22.,-14.,p.y));
    // A reversible underwater bar in the far north changes the bed without
    // changing the incoming spectrum, water datum, camera, or coastal transect.
    let bar = 4.8*smoothstep(2.,4.,t)*(1.-smoothstep(8.,10.,t));
    let footprint = 1.-smoothstep(3.,10.,distance(p,vec2f(36.,48.)));
    bed[gid.x+256u*gid.y] = bar*footprint-depth;
    if (gid.x!=0u || gid.y!=0u) { return; }
    let turn = clamp((t-16.)*.5,0.,1.6);
    let travel = vec2f(cos(turn),sin(turn));
    let center = vec2f(-12.,-43.) + 10.*vec2f(sin(turn),1.-cos(turn));
    let hullOn = t>=16. && t<19.2;
    let ringOn = t>=26. && t<26.334;
    let breeze = select(0.,8.,t>=32.);
    let current = select(vec2f(0.),vec2f(.7,.16),(t>=16. && t<25.) || t>=32.);
    let sources = oe_params.x & select(511u,510u,t>=35.);
    sea[0] = vec4f(0.,t,breeze,12000.);
    sea[1] = vec4f(1.,0.,current);
    sea[2] = vec4f(-.8660254,.5,.57,20.);
    sea[3] = vec4f(0.);
    sea[4] = vec4f(42.,f32(sources),1025.,1.);
    sea[5] = vec4f(select(0.,1.,hullOn),select(0.,4.,ringOn),0.,0.);
    sea[6] = vec4f(center.x,.24,center.y,2.5);
    sea[7] = vec4f(5.*travel.x,0.,5.*travel.y,.94);
    sea[8] = vec4f(travel.x,0.,travel.y,.65);
    sea[9] = vec4f(0.,1.,0.,1.);
    sea[22] = vec4f(24.,-35.,.24,.95);
    sea[23] = vec4f(30.,-35.,.24,.95);
    sea[24] = vec4f(44.,-35.,.24,.95);
    sea[25] = vec4f(44.,-51.,.24,.95);
    sea[38] = vec4f(1560.,0.,0.,0.);
    sea[39] = vec4f(1560.,0.,0.,0.);
    sea[40] = vec4f(1560.,0.,0.,0.);
    sea[41] = vec4f(1563.,0.,0.,0.);
}
