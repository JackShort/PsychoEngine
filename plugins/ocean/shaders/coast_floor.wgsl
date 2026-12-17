// The GPU terrain is static for a loaded level. Tide and registered rock
// caps can change on each committed tick. Store signed *still* depth.
@compute @workgroup_size(8,8)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let cell = gid.xy;
    let p = vec2f(cell)*.5-64.;
    let level = sea[0].x;
    var bottom = bed[cell.y*256u+cell.x];
    let flags = u32(sea[4].y);
    if ((flags & 256u) != 0u || sea[4].z <= 0.) {
        // The rock cap radius is measured at the waterline. A tapered skirt
        // avoids an abrupt deep-to-dry jump over one grid cell.
        // oe:repeat 8 i
        if (f32(i) < sea[5].z) {
            let rock = sea[30u+i];
            let d = distance(rock.xy,p) / max(.12,rock.z);
            let rise = max(rock.w-level,.12);
            let cap = rock.w - rise*d*d;
            bottom = max(bottom,mix(cap,bottom,smoothstep(1.,1.42,d)));
        }
        // oe:end
    } else {
        bottom = level - 12.;
    }
    let depth = clamp(level-bottom,-50.,1000.);
    // Slowness relative to deep propagation, smoothly saturated above the
    // swash solver. The forcing ray integrates this over its upwave path.
    let rel = sqrt(clamp(depth/5.,.105,1.));
    let delay = (1./rel - 1.) * smoothstep(-.05,.48,depth);
    textureStore(coastBase,cell,vec4f(depth,delay,rel,0.));
}
