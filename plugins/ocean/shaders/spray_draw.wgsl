// Depth-tested, camera-facing drops and entrained sheets of mist. The renderer
// preserves scene distance/motion when the pass uses straight alpha.
struct Plume {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) radiance: vec4f,
    @location(2) @interpolate(flat) shape: vec3f,
    @location(3) @interpolate(flat) centre: vec3f,
    @location(4) @interpolate(flat) beam: vec3f,
}

@vertex fn vs_main(@builtin(vertex_index) corner: u32,
                    @builtin(instance_index) index: u32) -> Plume {
    let spray = drops[index];
    let dt = min(spray.positionAge.w, (1. - oe.clock.w) / 60.);
    let velocity = spray.velocityLife.xyz;
    let world = spray.positionAge.xyz - dt * velocity;
    let centre = oe.clip * vec4f(world, 1.);
    if (spray.velocityLife.w <= 0. || centre.w < .08 || centre.z < 0. ||
        any(abs(centre.xy) > vec2f(centre.w * 1.5))) {
        return Plume(vec4f(2., 2., 2., 1.), vec2f(), vec4f(), vec3f(), vec3f(), vec3f());
    }
    let mist = spray.data.y > .5;
    let seed = spray.data.z;
    let intensity = spray.data.w;
    let age = max(0., spray.positionAge.w - dt);
    let phase = age / spray.velocityLife.w;
    let uv = array(vec2f(-1.,-1.), vec2f(1.,-1.), vec2f(-1.,1.),
                   vec2f(-1.,1.), vec2f(1.,-1.), vec2f(1.,1.))[corner];

    // Project the world tangent with the homogeneous divide included. Scale in
    // pixels so fast droplets streak along their velocity at any aspect ratio.
    let clipV = oe.clip * vec4f(velocity, 0.);
    let pxV = .5 * oe.screen.xy * (clipV.xy - centre.xy * (clipV.w / centre.w)) / centre.w;
    let speed = length(pxV);
    let axis = select(vec2f(0., 1.), pxV / max(.001, speed), speed > .001);
    let across = vec2f(-axis.y, axis.x);
    let mToPx = .5 * oe.screen.y * length(vec3f(oe.clip[0].y, oe.clip[1].y, oe.clip[2].y)) / centre.w;
    // Hull impacts represent unresolved packets of entrained droplets.
    // Expand dense plumes with impact strength, preserving the calibrated
    // offshore and rock footprint and the individual ballistic trajectories.
    let packet = select(0.,smoothstep(.05,.95,intensity),spray.data.x>1.5);
    let dropRadius = (.0024 + .0071 * seed * seed)*(1.+.33*packet);
    let mistRadius = (.019 + .042 * seed) * (.61 + 1.39 * phase)*(1.+.62*packet);
    let radius = select(dropRadius, mistRadius, mist) * mToPx;
    let width = clamp(radius, .65, select(6., 35., mist));
    let stretch = select(.0055, .013, mist) * speed;
    let halfLength = width * select(1., 2.03, mist) + min(3.7 * width, stretch);
    let offset = 2. * oe.screen.zw * (uv.x * across * width + uv.y * axis * halfLength);
    let projected = centre + vec4f(offset * centre.w, 0., 0.);

    // Conserve coverage for subpixel drops and give blowing spindrift a
    // sunward scattering lobe. Exposure, aerial extinction and time of day
    // come from the same frame as the surface.
    let view = world - oe.eye.xyz;
    let distanceM = max(.001, length(view));
    let alignment = max(0., dot(oe.sun.xyz, view / distanceM));
    let forward = alignment * alignment * alignment;
    let flash = smoothstep(.86, 1., seed) * (1. - phase);
    let scatter = .285 + .35 * forward * forward + select(.26 * flash, .07, mist);
    // Simple daylight skies can leave the atmosphere packet unset.
    let physical = any(oe.direct > vec4f());
    let daylight = smoothstep(-.07, .23, oe.sun.y);
    let ambient = select((.055 + .73 * daylight) * oe.tint.xyz,
                         vec3f(oe.direct.w), physical) * vec3f(.46, .565, .635);
    let fallbackSun = vec3f(1., .985, .953) * oe.sun.w * daylight;
    let sun = select(fallbackSun, oe.direct.xyz, physical);
    // Resolve a narrow sunward glint on ballistic droplets. Preserve
    // the diffuse core of a mist sheet even in warm backlight.
    let flashWeight = (1.-phase)*smoothstep(.35,1.,seed);
    let glint = select(.88*flashWeight+.21*forward, .0, mist);
    let light = ambient + .42*ambient*packet;
    let fade = (1. - smoothstep(.34, 1., phase)) * smoothstep(.16, .87, distanceM);
    let coverage = min(radius / width, 1.);
    let opacity = select(.65+.12*packet, .038+.078*packet, mist) * (.65 + .35 * intensity) * coverage * fade
                * oe_aerial_transmittance(oe.eye.xyz, world);
    return Plume(projected, uv, vec4f(light, opacity), vec3f(spray.data.y, seed, phase),world,sun*(scatter+glint));
}

@fragment fn fs_main(v: Plume) -> OESurface {
    var p = v.uv;
    var density = 1.;
    if (v.shape.x > .5) {
        // A seed fixed to each sheet prevents screen-space crawling. The
        // profile stretches into filaments as the cloud unrolls in flight.
        let angle = v.shape.y * 31.41 + v.shape.z * 2.3;
        let bend = sin(3.2 * p.y + angle);
        p.x += .19 * bend * (1. - p.x*p.x);
        let plume = sin(5.6 * p.x + 1.8 * p.y + angle);
        let curl = cos(11. * p.x - 3.5 * p.y + 3. * angle + bend);
        let envelope = max(0., 1. - dot(p,p));
        density = (.74 + .22 * plume + .19 * curl) * envelope * envelope;
    } else {
        p.x *= 1. - .31 * p.y;
        density = (.84 + .15 * p.y) * (1. - smoothstep(.09, 1., dot(p,p)));
    }
    let luminous = select(1.+.32*smoothstep(.27,.92,abs(p.x)),1.,v.shape.x>.5);
    let n=normalize(oe.eye.xyz-v.centre);
    let key=oe_shadow_visibility(v.centre,n)*v.beam;
    var diffuse=vec3f();
    if (v.radiance.a*density>.0005) {
        // oe:repeat 8 i
        let beam=oe_local_light(v.centre,n,i);
        diffuse+=beam.cosine*beam.radiance;
        // oe:end
    }
    let light=v.radiance.rgb+key+.24*diffuse;
    return OESurface(vec4f(light*luminous,v.radiance.a*density),vec4f());
}
