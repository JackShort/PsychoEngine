// All recurrent fields are advanced on the committed simulation clock. The
// draw stages can inspect any number of cameras without advancing histories.
@compute @workgroup_size(8,8)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let cell = gid.xy;
    let d = textureLoad(coastDrive,cell,0);
    let src = textureLoad(coastPressure,cell,0);
    let prior = textureLoad(coastMemory,cell,0);
    let swash = textureLoad(coastSurfA,cell,0);
    let pulse = textureLoad(coastWaveA,cell,0);
    let dt = oe.clock.y;
    let lifetime = clamp(sea[4].w,.2,8.);
    let flags = u32(sea[4].y);
    let depth = max(0.,d.z+swash.x);
    let pressure = pulse.x*smoothstep(.0,.24,depth);
    let exposed = smoothstep(.0,1.,pulse.z);
    let wakeHeight = pressure*exposed;
    let film = max(0.,depth+wakeHeight);
    let wet = smoothstep(.003,.030,film);
    // Dry cells lie below the bed. The taper prevents a second patch of
    // FFT-only water showing through the retreating front on triangle edges.
    let total = mix(min(src.w,-d.z-.060),swash.x+wakeHeight,wet);
    let correction = total-src.w;
    let splash = max(d.y,swash.w);
    let breaking = max(splash,d.w)*wet;

    // Entrainment fills only the unoccupied fraction. Source-off frames
    // advect and decay remaining bubbles instead of clearing their history.
    let oldProp = prior.z*exp(-dt/4.1);
    let prop = 1.-(1.-oldProp)*exp(-src.y*dt);
    let capRate = select(0.,4.8*d.w,(flags & 1u)!=0u);
    let surfRate = select(0.,1.85*splash,(flags & 2u)!=0u);
    let rate = wet*(capRate+surfRate+src.y);
    let left = prior.x*exp(-dt*(1./(2.8*lifetime)+1.65*(1.-wet)));
    let foam = 1.-(1.-left)*exp(-rate*dt);
    let dryTime = 8. + 6.*clamp(sea[5].w,0.,1.);
    let sand = max(wet,prior.y*exp(-dt/dryTime));
    textureStore(coast,cell,vec4f(correction,breaking,foam,sand));
    // The submerged pressure field persists independently of the moving
    // boundary. Reclaim the idle substep buffer for next update's history.
    textureStore(headHistory,cell,vec4f(pressure,pulse.y,prop,film));
    textureStore(wake,cell,vec4f(wakeHeight,pulse.y*exposed,prop,film));
}
