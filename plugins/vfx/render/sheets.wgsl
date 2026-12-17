// Camera-facing, axis-locked or velocity-oriented impostors. Water variation
// follows birth identity and normalized age through compaction and restore.
struct Vertex {
    @builtin(position) pos:vec4f,
    @location(0) uv:vec2f,
    @location(1) @interpolate(flat) center:vec3f,
    @location(2) @interpolate(flat) tint:vec4f,
    @location(3) @interpolate(flat) params:vec4f, // size m, phase, seed, coverage
    @location(4) @interpolate(flat) flags:u32,
    @location(5) @interpolate(flat) extent:vec2f,
    @location(6) @interpolate(flat) trail:f32,
    @location(7) @interpolate(flat) layer:u32,
    @location(8) @interpolate(flat) projection:vec4f, // decal axis, elapsed s
    @location(9) @interpolate(flat) water:vec4f, // support Y, sheet fill, meter length, lip Y
    @location(10) @interpolate(flat) lamps:vec4f, // incident radiance, directional visibility
}

fn hash32(value:u32) -> u32 {
    let x = (value ^ (value >> 16u)) * 0x7feb352du;
    let y = (x ^ (x >> 15u)) * 0x846ca68bu;
    return y ^ (y >> 16u);
}

@vertex fn vs_main(@builtin(vertex_index) v:u32, @builtin(instance_index) lane:u32) -> Vertex {
    var result:Vertex;
    result.pos = vec4f(2., 2., 2., 1.);
    let layer = select(lane / oe_params.x, 2u, oe_params.z == 64u);
    let packed = indices[lane % oe_params.x];
    let i = select(packed, packed-1u, oe_params.w != 0u);
    if (i >= oe_params.x) { return result; }
    let p = dots[i];
    let extent = footprints[i].zw;
    // Diagnostics use a dense row list instead of the ranked candidates.
    // A zero footprint is precisely a row rejected by classify.
    if (oe_params.w != 0u && extent.x == 0.) { return result; }
    let flags = bitcast<u32>(p.data.z);
    if (layer == 0u && (flags & 32u) == 0u) { return result; }
    if (layer == 1u && (flags & 8u) == 0u) { return result; }
    if (layer == 2u && ((flags & 1u) == 0u || (flags & 64u) != oe_params.z)) { return result; }
    let velocity = p.velocityLife.xyz;
    let pose = posed[i];
    let rewind = select(min(p.positionAge.w, (1. - oe.clock.w) / 60.), 0., (flags & (1u << 28u)) != 0u);
    let center = pose.xyz;
    let clip = oe.clip * vec4f(center, 1.);
    let corners = array<vec2f, 6>(vec2f(-1., -1.), vec2f(1., -1.), vec2f(1., 1.),
                                  vec2f(-1., -1.), vec2f(1., 1.), vec2f(-1., 1.));
    let uv = corners[v];
    var along = vec2f(0., 1.);
    if ((flags & 1280u) != 0u || (flags & 0xf000u) == 0x1000u) {
        let axis = select(velocity, vec3f(0.,1.,0.), (flags & 1024u) != 0u);
        let direction = oe.clip * vec4f(axis, 0.);
        let d = (direction.xy - clip.xy * (direction.w / clip.w)) * oe.screen.xy;
        if (dot(d,d) > 1e-8) { along = normalize(d); }
    }
    along = cos(pose.w) * along + sin(pose.w) * vec2f(-along.y, along.x);
    let across = vec2f(along.y,-along.x);
    let offset = across * (uv.x * extent.x) + along * (uv.y * extent.y);
    let focal = .5 * oe.screen.y * length(vec3f(oe.clip[0].y, oe.clip[1].y, oe.clip[2].y));
    let actual = p.data.x * focal / clip.w * vec2f(1., p.data.y);
    let cover = min(vec2f(1.), actual / extent);
    let seed = f32(hash32(bitcast<u32>(p.data.w)) & 65535u) / 65536.;
    result.pos = vec4f(clip.xy + offset * oe.screen.zw * clip.w, clip.zw);
    var axis = vec3f(0.,1.,0.);
    if (layer == 1u) {
        if ((flags & 256u) != 0u && dot(velocity,velocity) > .00001) { axis = normalize(velocity); }
        // The decal checks the reconstructed surface, never the billboard.
        let radius = min(max(extent.x,extent.y) * 1.25,oe.screen.y);
        result.pos = vec4f(clip.xy + uv * radius * oe.screen.zw * clip.w, 0., clip.w);
    }
    result.uv = uv;
    result.layer = layer;
    result.projection = vec4f(axis,p.positionAge.w - rewind);
    result.water = vec4f(-1e6,0.,p.data.x*p.data.y,1e6);
    if ((flags & 0xf101u) == 0x1101u) {
        let base = 6u * (((flags >> 16u) & 15u) + 16u * ((flags >> 24u) & 15u));
        let cohort = lines[base + 5u];
        if (cohort.x > 0.) {
            let source = lines[base];
            let span = max(.001, distance(source.xyz,lines[base+1u].xyz));
            let density = source.w * abs(cohort.w) / span;
            let edge = lines[base+1u].xyz - source.xyz;
            let u = clamp(dot(center - source.xyz,edge) / (span * span),0.,1.);
            let lip = select(1e6,source.y + u * edge.y,velocity.y < 0.);
            result.water = vec4f(lines[base+3u].w,smoothstep(.0,2.,density),p.data.x*p.data.y,lip);
        }
    }
    // One lighting sample per billboard vertex, independent of screen coverage.
    // Distortion, decals and unlit particles bypass light transport.
    if (layer == 2u && (flags & 128u) == 0u) {
        let facing = normalize(oe.eye.xyz - center);
        var incident = vec3f(0.);
        // oe:repeat 8 slot
        let light = oe_local_light(center,facing,slot);
        incident += light.radiance * (.30 + .40 * light.cosine * light.cosine);
        // oe:end
        result.lamps = vec4f(incident,oe_shadow_visibility(center,facing));
    }
    result.center = center;
    result.tint = p.color;
    result.flags = flags;
    result.extent = extent;
    // Truncate the upstream end of a new streak close to its origin.
    // Velocity times age bounds recent travel under simple acceleration.
    result.trail = min(1., 1.64 * max(0., p.positionAge.w - rewind) * length(velocity)
                          / max(.001, p.data.x * p.data.y));
    result.params = vec4f(p.data.x, (p.positionAge.w - rewind) / p.velocityLife.w,
                          seed, sqrt(cover.x * cover.y));
    return result;
}

// Continuous value field in the sprite's local frame, never screen space.
fn random(pair:vec2i) -> f32 {
    let n = bitcast<vec2u>(pair);
    return f32(hash32(n.x * 0x9e3779b9u + n.y) & 65535u) / 65536.;
}

fn noise(at:vec2f) -> f32 {
    let i = vec2i(floor(at));
    let f = fract(at);
    let t = f * f * (3. - 2. * f);
    let a = mix(random(i), random(i + vec2i(1,0)), t.x);
    let b = mix(random(i + vec2i(0,1)), random(i + vec2i(1,1)), t.x);
    return mix(a, b, t.y);
}

// Tapered, twisting ribbons of spray with thin broken glints.
// Return density, specular and transmission. Fade thin detail as the
// projected width approaches a texel.
fn stream(uv:vec2f, seed:f32, phase:f32, width:f32) -> vec3f {
    let variation = vec2f(seed * 19., seed * 73.);
    let warp = noise(variation + vec2f(uv.y * 2.4, phase * 2.2));
    let curl = noise(variation * .87 + vec2f(uv.y * 5., phase * 1.76));
    let q = uv + vec2f(.24 * (warp - .5) + .1 * (curl - .5), phase * .15);
    let body = noise(variation + q * vec2f(3.1, 4.8));
    let fibers = noise(variation + vec2f(q.x * 14., q.y * 8.));
    let detail = mix(body, fibers, smoothstep(3.,15.,width));
    let middle = abs(q.x + .12 * (curl - .5) - .22 * (warp - .5));
    let cross = 1. - smoothstep(.0,.96,middle + .31 * (.5 - body) - .03 * uv.y);
    let envelope = 1. - smoothstep(.06,.975,abs(uv.y) + .28 * (.55 - detail));
    let sheets = mix(.17,.98,smoothstep(.14,.89,.58 * detail + .42 * body));
    let sparkle = smoothstep(.52,.91,.56 * detail + .44 * body);
    let rim = smoothstep(.25,.83,abs(q.x)) * (.12 + .88 * detail);
    return vec3f(cross * envelope * sheets, .02 + .55 * sparkle + .1 * rim,
                 clamp(.53 - .36 * body - .24 * sparkle, .08, .55) * (1. - rim));
}

fn spray(uv:vec2f, seed:f32, phase:f32, width:f32) -> vec3f {
    let drag = smoothstep(.0,.92,phase);
    let ageScale = mix(vec2f(.79,.68),vec2f(.97,.96),drag);
    let q = uv / ageScale;
    let shift = vec2f(seed * 31., seed * 17.) + vec2f(.3, -.9) * phase;
    let a = noise(shift + q * 2.2);
    let b = noise(shift + q * 5.2);
    let n = mix(a, b, .52 * smoothstep(5., 24., width));
    let dome = 1. - smoothstep(.0, 1., length(q));
    let cloud = noise(shift * 1.93 + q * 12.3);
    let breakup = smoothstep(.28,.85,.42 * cloud + .41 * n + .17 * b);
    let aerated = (1. - drag) * (.55 + .68 * seed);
    let haze = dome * (.071 + .45 * n + .64 * breakup * aerated) * (.74 + .34 * seed);
    let cell = q * 4.8 + shift;
    let offsets = vec2f(random(vec2i(floor(cell))), random(vec2i(floor(cell))+vec2i(1,3)));
    let d = length(fract(cell) - .22 - .56 * offsets);
    let aa = clamp(7. / width, .04, .48);
    let beads = (1. - smoothstep(.04, .16 + aa, d)) * smoothstep(.35,.95,b);
    let gleam = beads * smoothstep(8.,28.,width) * (.4 + .6 * seed);
    let core = 1. - smoothstep(.03,.13, length(q + (shift - floor(shift) - .5) * .25));
    let crest = aerated * smoothstep(.48,.84, .54 * b + .46 * cloud);
    let bead = 1. - smoothstep(.12,.47,length(vec2f(q.x * 3.8 - .23,q.y * 1.3 - .34)));
    return vec3f(min(1.,haze + (.34 * core + 1.66 * gleam + .45 * bead + .54 * crest) * dome),
                 .061 * n + .135 * core + .98 * gleam + .21 * crest + .29 * bead, .03);
}

fn scatteredLight(center:vec3f, tint:vec3f, glint:f32, lamps:vec4f) -> vec3f {
    let day = smoothstep(-.08,.2,oe.sun.y);
    let authored = any(oe.direct > vec4f(0.));
    let main = select(vec3f(oe.sun.w * day),oe.direct.rgb,authored) * lamps.w;
    let sky = select(.06 + .94 * day,oe.direct.w,authored);
    let hemisphere = mix(vec3f(.44,.59,.77),oe.tint.rgb,.45) * sky;
    let direction = normalize(center - oe.eye.xyz);
    let forward = max(0.,dot(oe.sun.xyz,direction));
    let scatter = .33 + .40 * forward * forward;
    let highlights = (hemisphere * .5 + main * .62 + lamps.rgb) * glint;
    return tint * (hemisphere * .93 + main * scatter + lamps.rgb) + highlights;
}

// A bounded refractive field. The sample immediately at the silhouette
// returns the unperturbed background without dragging foreground objects.
fn distortion(f:Vertex) -> OESurface {
    let pixel = vec2i(f.pos.xy);
    let scene = textureLoad(background,pixel,0);
    let age = f.projection.w;
    let shift = vec2f(37. * f.params.z,age * 1.7);
    let q = f.uv;
    let radial = length(q);
    let curl = noise(q * 2.7 + shift);
    let strength = (1. - smoothstep(.2,1.,radial));
    let turn = vec2f(-q.y,q.x);
    let field = turn * (1.3 + curl) + q * sin(9. * radial - 5. * age + curl * 4.);
    let cap = select(12.,6., (oe.ids.w & 4u) != 0u);
    let delta = field * strength * min(.1 * f.extent.x,cap);
    let offset = clamp(delta, vec2f(-cap), vec2f(cap));
    let point = pixel + vec2i(round(offset));
    var result = oe_surface(scene.rgb,f.center,f.center,1.);
    result.color.a = 0.;
    if (all(point >= vec2i(0)) && all(point < vec2i(oe.screen.xy))) {
        let warped = textureLoad(background,point,0);
        let gap = max(.065, .06 * scene.a);
        let behind = warped.a <= 0. || warped.a >= distance(oe.eye.xyz,f.center);
        if (behind && abs(scene.a - warped.a) < gap) {
            let edge = min(f.pos.xy,oe.screen.xy - f.pos.xy);
            let fade = smoothstep(0.,cap,min(edge.x,edge.y));
            result.color = vec4f(warped.rgb,clamp(f.tint.a * strength * fade,0.,1.));
        }
    }
    return result;
}

fn decal(f:Vertex) -> OESurface {
    let pixel = vec2i(f.pos.xy);
    let scene = textureLoad(background,pixel,0);
    let code = textureLoad(shade,pixel,0);
    let normal = oe_scene_normal(code);
    let world = oe.eye.xyz + scene.a * oe_ray(f.pos.xy * oe.screen.zw);
    let axis = f.projection.xyz;
    let slope = abs(dot(normal,axis));
    let d = (world - f.center) / max(f.params.x * .5,.0001);
    let plane = dot(d,axis);
    let radius = length(d - axis * plane);
    let feather = (1. - smoothstep(.72,1.,radius)) * (1. - smoothstep(.075,.23,abs(plane)));
    let contact = smoothstep(.49,.79,slope);
    // Project on covered opaque surfaces only. The slope rejects vertical
    // walls for horizontal decals and vice versa.
    let fade = 1. - smoothstep(.7,1.,f.params.y);
    let opacity = clamp(feather * f.tint.a * contact * fade,0.,1.);
    let shadeFactor = .25 + .7 * max(0.,dot(normal,oe.sun.xyz));
    let base = f.tint.rgb * select(shadeFactor,1.,(f.flags & 128u) != 0u);
    var out = oe_surface(base,world,world,.65);
    out.color.a = opacity;
    return out;
}

fn flame(uv:vec2f,seed:f32,phase:f32) -> vec4f {
    let h = .5 + .5 * uv.y;
    let age = phase * 2.87;
    let flow = vec2f(seed * 43.,-age);
    let plume = noise(flow + uv * vec2f(1.9,1.54));
    let curl = noise(flow * 1.3 + uv * vec2f(3.6,2.2));
    let x = uv.x + (.63 * plume + .37 * curl - .5) * h;
    let width = .16 + .59 * (1. - h) + (.26 * (curl - .5));
    let edge = abs(x) / max(width,.09);
    let vertical = 1. - smoothstep(.52,.955,h + .19 * (.5 - curl));
    let border = 1. - smoothstep(.73,.995,max(abs(uv.x),abs(uv.y)));
    let base = smoothstep(.0,.21,h) * vertical * border;
    let glow = exp2(-2. * edge * edge);
    let inner = (1. - smoothstep(.12,.94,edge + h)) * (.71 + .42 * plume);
    let body = .36 * glow + .75 * (1. - smoothstep(.47,1.,edge + .38 * (.5 - curl)));
    let rgb = mix(vec3f(1.28,.19,.03),vec3f(2.6,1.44,.51),clamp(inner + .5 * glow,0.,1.));
    return vec4f(rgb,base * min(1.,body));
}

fn leaf(uv:vec2f,seed:f32,phase:f32,width:f32) -> vec4f {
    let t = clamp(.5 + .5 * uv.y,0.,1.);
    let curl = sin(phase * 6. + seed * 17.);
    let sw = max(.11,.44 + .33 * curl);
    let blade = sw * pow(max(0.,sin(t * 3.14159265)),.74);
    let x = uv.x + (uv.y * uv.y - .5) * .18;
    let edge = abs(x) - blade;
    let aa = clamp(1.51 / width,.02,.34);
    let opacity = 1. - smoothstep(-aa,aa,edge);
    let midrib = 1. - smoothstep(.0, .037 + aa * .4,abs(x));
    let veins = pow(.5 + .5 * cos((t - abs(x) * .35) * 40.), 8.);
    let gain = .63 + .2 * curl + .32 * midrib + .13 * veins + .27 * seed;
    return vec4f(vec3f(1.,1.03,.85) * gain,opacity * smoothstep(0.,.08,min(t,1. - t)));
}

fn mist(uv:vec2f,seed:f32,phase:f32) -> f32 {
    let q = uv * (1.32 - .32 * phase);
    let shift = vec2f(17. * seed,-phase * .64);
    let a = noise(q * 2.25 + shift);
    let b = noise(q * 4.75 + shift * 1.87);
    let c = noise(q * 9.5 + shift * 2.41);
    let shape = length(q) + .43 * (.5 - a);
    return (1. - smoothstep(.12,.93,shape)) * (.22 + .47 * a + .2 * b + .11 * c);
}

fn texel(id:u32,flags:u32) -> vec4f {
    let value = unpack4x8unorm(tiles[8u + id]);
    var rgb = value.rgb;
    if ((flags & 1u) != 0u) {
        rgb = select(rgb / 12.92,pow((rgb + .055) / 1.055,vec3f(2.4)),rgb > vec3f(.04045));
    }
    // Blend in premultiplied linear space to avoid bright transparent fringes.
    return vec4f(rgb * value.a,value.a);
}

fn tile(id:u32,uv:vec2f,flags:u32) -> vec4f {
    let size = vec2u(tiles[0],tiles[1]);
    let cols = tiles[2];
    let pad = tiles[5];
    let start = size * vec2u(id % cols,id / cols) + pad;
    let extent = size - (2u * pad + 1u);
    let p = clamp(uv,vec2f(0.),vec2f(1.)) * vec2f(extent);
    let x = start + vec2u(p);
    let y = min(x + 1u,start + extent);
    let stride = size.x * cols;
    let a = mix(texel(x.y * stride + x.x,flags),texel(x.y * stride + y.x,flags),fract(p.x));
    let b = mix(texel(y.y * stride + x.x,flags),texel(y.y * stride + y.x,flags),fract(p.x));
    return mix(a,b,fract(p.y));
}

fn flipbook(uv:vec2f,age:f32,phase:f32) -> vec4f {
    let count = tiles[4];
    if (count == 0u) { return vec4f(0.); }
    let rate = bitcast<f32>(tiles[6]);
    let flags = tiles[7];
    let cyclic = (flags & 2u) != 0u;
    let normalized = phase * f32(select(count - 1u,count,cyclic));
    let index = max(0.,select(normalized, age * rate, rate > 0.));
    let i = select(min(u32(index),count - 1u),u32(index) % count,cyclic);
    let st = .5 + uv * vec2f(.5,-.5);
    var c = tile(i,st,flags);
    if ((flags & 4u) != 0u && count > 1u) {
        let j = select(min(i + 1u,count - 1u),(i + 1u) % count,cyclic);
        c = mix(c, tile(j,st,flags), fract(index));
    }
    return vec4f(c.rgb / max(c.a,.0001), c.a);
}

fn sheetSurface(f:Vertex) -> OESurface {
    if (f.layer == 0u) { return distortion(f); }
    if (f.layer == 1u) { return decal(f); }
    let phase = f.params.y;
    let seed = f.params.z;
    let style = (f.flags >> 12u) & 15u;
    let soft = (f.flags & 512u) != 0u;
    var tint = f.tint.rgb;
    var profile = vec3f(1. - smoothstep(.05,1.,dot(f.uv,f.uv)), 0., 0.);
    if (style == 0u && oe_params.z != 0u) {
        let radial2 = dot(f.uv,f.uv);
        let plasma = noise(f.uv * vec2f(2.8,1.9) - vec2f(17.*seed, phase));
        let spark = exp2(-13. * radial2);
        let halo = exp2(-4. * radial2) * (.25 + .63 * plasma);
        let edge = 1. - smoothstep(.65, .98, radial2);
        profile.x = (.38 * spark + halo) * edge;
    } else if (style == 1u) {
        if ((f.flags & 256u) != 0u) {
            profile = stream(f.uv,seed,phase,f.extent.x);
            profile.x *= smoothstep(-.03,.06,f.uv.y + f.trail);
        } else {
            profile = spray(f.uv,seed,phase,f.extent.x);
        }
    } else if (style == 2u) {
        let fire = flame(f.uv,seed,phase);
        profile.x = fire.a;
        tint *= fire.rgb;
    } else if (style == 3u) {
        let body = leaf(f.uv,seed,phase,f.extent.x);
        profile.x = body.a;
        tint *= body.rgb;
    } else if (style == 4u) {
        profile.x = mist(f.uv,seed,phase);
    } else if (style == 5u) {
        let sampled = flipbook(f.uv,f.projection.w,phase);
        profile.x = sampled.a;
        tint *= sampled.rgb;
    }
    // These two blend modes write RGB only, leave motion/depth untouched
    // and use source alpha as the weight. Zero is an exact no-op.
    var alpha = profile.x * f.tint.a * f.params.w;
    if (alpha <= 0.) { discard; }
    let pixel = vec2i(f.pos.xy);
    let radial = distance(oe.eye.xyz, f.center);
    let scene = textureLoad(background, pixel, 0);
    if (style == 1u && (f.flags & 256u) != 0u) {
        let ndc = (f.pos.xy * oe.screen.zw - .5) * vec2f(2.,-2.);
        let h = oe.inverseClip * vec4f(ndc,f.pos.z,1.);
        let here = h.xyz / max(.000001,h.w);
        let height = here.y - f.water.x;
        // Meter-space fade at the actual support. The final centimetres
        // dissolve into the splash instead of ending in a clipped quad.
        let reach = clamp(.24 * f.water.z,.032,.46);
        alpha *= smoothstep(.0,reach,height + reach * .13 * (seed - .4));
        alpha *= mix(1.,.51,f.water.y) * smoothstep(.0,.043,f.water.w - here.y);
        if (scene.a > 0.) {
            alpha *= smoothstep(0.,max(.04,.97 * f.params.x),scene.a - distance(here,oe.eye.xyz));
        }
    }
    if (soft && scene.a > 0.) {
        alpha *= smoothstep(0., max(.02, .46 * f.params.x), scene.a - radial);
    }
    if (alpha <= 0.) { discard; }
    var rgb = tint;
    if ((f.flags & 128u) == 0u) {
        // A thin sheet scatters a fraction of the incident energy. Denser
        // foam has a much higher albedo. Specular lobes remain independent.
        let fraction = select(1., select(.49, .39, (f.flags & 256u) != 0u), style == 1u);
        rgb = scatteredLight(f.center,rgb * fraction,profile.y,f.lamps);
        if (style == 1u) { rgb *= vec3f(.78,1.,1.09); }
    }
    let clear = oe_aerial_transmittance(oe.eye.xyz, f.center);
    rgb = mix(select(scene.rgb, vec3f(0.), oe_params.z != 0u), rgb, clear);
    if (profile.z > .05 && oe_params.z == 0u) {
        // Refract only behind the surface. Reject foreground silhouettes,
        // distant depth discontinuities and offsets leaving the framebuffer.
        let bend = f.uv * min(4., .29 * f.extent.x) * (seed * 2. - 1.);
        let q = vec2i(round(bend)) + pixel;
        if (all(q >= vec2i(0)) && all(q < vec2i(oe.screen.xy))) {
            let thru = textureLoad(background, q, 0);
            if ((thru.a <= 0. || thru.a >= radial) &&
                 abs(thru.a - scene.a) < max(.2,.1 * radial)) {
                rgb = mix(rgb,thru.rgb * vec3f(.87,.95,1.),profile.z);
            }
        }
    }
    var out = oe_surface(rgb, f.center, f.center, .8);
    out.color.a = clamp(alpha, 0., 1.);
    return out;
}

@fragment fn fs_main(f:Vertex) -> OESurface {
    var out = sheetSurface(f);
    // Add zero RGB without changing any depth, discard or alpha decisions.
    if (oe_params.w != 0u) { out.color = vec4f(0.,0.,0.,out.color.a); }
    return out;
}
