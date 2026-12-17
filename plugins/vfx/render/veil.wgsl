// A moving line of water. Each patch comes from real committed emitter data,
// including the current birth rate, live cohort ages, width, tint and support
// surface. Droplets and splash events remain independent simulated particles.
struct WaterPoint {
    @builtin(position) clip:vec4f,
    @location(0) point:vec3f,
    @location(1) tangent:vec3f,
    @location(2) downstream:vec3f,
    @location(3) local:vec4f,   // along m, travel s, transverse UV, progress
    @location(4) @interpolate(flat) stream:vec4f, // time, fill, width m, contact Y
    @location(5) @interpolate(flat) tint:vec4f,
    @location(6) @interpolate(flat) limits:vec4f, // min/max ages, gain, start speed
}

fn groundTime(y:f32,vy:f32,ay:f32,level:f32,life:f32) -> f32 {
    let height = y - level;
    if (level < -999999. || height <= 0.) { return life; }
    let v = -vy;
    let g = -ay;
    let discriminant = v*v + 2. * g * height;
    if (discriminant < 0.) { return life; }
    let denom = v + sqrt(discriminant);
    if (denom <= .0001) { return life; }
    return min(life,2. * height / denom);
}

@vertex fn vs_main(@builtin(vertex_index) v:u32, @builtin(instance_index) lane:u32) -> WaterPoint {
    var out:WaterPoint;
    out.clip = vec4f(2.,2.,2.,1.);
    let offset = lane * 6u;
    let cohort = lines[offset+5u];
    if (cohort.x <= 0.) { return out; }
    let a = lines[offset];
    let b = lines[offset+1u];
    let launch = lines[offset+2u];
    let accel = lines[offset+3u];
    let edge = b.xyz - a.xyz;
    let width = length(edge);
    let diameter = abs(cohort.w);
    if (width < .001 || a.w <= 0. || diameter < .00001) { return out; }
    let quad = v / 6u;
    let corners = array<vec2f,6>(vec2f(0.,0.),vec2f(1.,0.),vec2f(1.,1.),
                                 vec2f(0.,0.),vec2f(1.,1.),vec2f(0.,1.));
    let uv = (vec2f(f32(quad % 12u), f32(quad / 12u)) + corners[v % 6u]) / vec2f(12.,16.);
    let origin = mix(a.xyz,b.xyz,uv.x);
    let rewind = select(0., (1. - oe.clock.w) / 60.,cohort.w >= 0.);
    let time = max(0.,b.w - rewind);
    let travel = groundTime(origin.y,launch.y,accel.y,accel.w,launch.w);
    let margin = min(.075, .75 / a.w + 1. / 60.);
    let lo = max(0., cohort.y - margin - rewind);
    let hi = min(travel,min(time,cohort.z + margin - rewind));
    if (hi <= lo) { return out; }
    let t = mix(lo,hi,uv.y);
    let tangent = edge / width;
    let speed = launch.xyz + accel.xyz * t;
    let direction = cross(tangent,speed);
    if (dot(direction,direction) < .000001) { return out; }
    let normal = normalize(direction);
    let progress = t / max(.001,travel);
    let x = uv.x * width;
    let q = time - t;
    let wave = sin(x * 5.3 + q * 7.2) + .53 * sin(x * 9.7 - q * 8.6);
    let wind = clamp(oe.weather.x, -8., 8.) * t * t;
    // Ballistic centerline, with shallow rippling under gravity and wind.
    let ballistic = origin + t * (launch.xyz + .5 * t * accel.xyz);
    let folds = normal * (.017 * wave + .008 * sin(x * 3.9 + t * 27.));
    let lateral = tangent * (.014 * sin(x * 4.4 - q * 5.9) + .009 * wave);
    let drift = clamp(.009 * wind,-.085,.085) * vec3f(1.,0.,.41);
    let pos = ballistic + (folds + lateral) * smoothstep(0.,.2,t) + drift;
    let expected = 1. + a.w * max(0.,cohort.z - cohort.y);
    let admitted = clamp(cohort.x / expected,0.,1.);
    let density = a.w * admitted * diameter / width;
    let fill = 1. - exp(-.145 * density);
    let gain = smoothstep(.0,.85,density) * smoothstep(0.,4.,cohort.x);
    out.point = pos;
    out.clip = oe.clip * vec4f(pos,1.);
    out.tangent = tangent;
    out.downstream = normalize(speed);
    out.local = vec4f(x,t,uv.x,progress);
    let phase = fract(f32(lane) * .61803398875) * 39.7;
    out.stream = vec4f(time + phase,fill,width,accel.w);
    out.tint = lines[offset+4u];
    out.limits = vec4f(lo,hi,gain,length(launch.xyz));
    return out;
}

// Cubic value field and its two analytic derivatives. Flow follows time of
// release, so equal-age striations spread apart as falling water accelerates.
fn hashPair(ab:vec2i) -> f32 {
    let pair = bitcast<vec2u>(ab);
    let n = pair.x * 0x9e3779b9u + pair.y * 0x85ebca6bu;
    let m = (n ^ (n >> 16u)) * 0x7feb352du;
    return f32((m ^ (m >> 15u)) & 65535u) / 65536.;
}

fn swell(p:vec2f) -> vec3f {
    let i = vec2i(floor(p));
    let f = fract(p);
    let t = f * f * (3. - 2. * f);
    let d = 6. * f * (1. - f);
    let a = hashPair(i);
    let b = hashPair(i+vec2i(1,0));
    let c = hashPair(i+vec2i(0,1));
    let e = hashPair(i+vec2i(1,1));
    let u = mix(a,b,t.x);
    let v = mix(c,e,t.x);
    return vec3f(mix(u,v,t.y),d.x * mix(b-a,e-c,t.y),d.y * (v-u));
}

fn transmission(pixel:vec2i,warp:vec2f,radius:f32) -> vec3f {
    let original = textureLoad(background,pixel,0);
    let q = pixel + vec2i(round(warp));
    if (any(q < vec2i(0)) || any(q >= vec2i(oe.screen.xy))) { return original.rgb; }
    let sampleColor = textureLoad(background,q,0);
    let valid = sampleColor.a <= 0. || sampleColor.a >= radius;
    let edge = abs(sampleColor.a - original.a);
    let weight = 1. - smoothstep(.1, .22 + .12 * radius,edge);
    return mix(original.rgb,sampleColor.rgb,select(0.,weight,valid));
}

@fragment fn fs_main(f:WaterPoint) -> OESurface {
    let t = f.local.y;
    let x = f.local.x;
    let progress = f.local.w;
    let time = f.stream.x;
    let fill = f.stream.y;
    let age = time - t;
    let distanceM = distance(oe.eye.xyz,f.point);
    let pixelsPerM = oe.screen.y / max(.01,distanceM);
    let broad = swell(vec2f(2.2 * x,1.45 * age));
    let swirl = swell(vec2f(5.3 * x - .77 * broad.x, 2.4 * age + .22 * x));
    let s = x + .031 * broad.y + .027 * (swirl.x - .5);
    let spine = swell(vec2f(12.1*s + .55 * swirl.x, 3.21*age));
    let bands = swell(vec2f(27.9*s - .26 * spine.y, 7.73*age - .43 * spine.x));
    let fine = swell(vec2f(68.*s, 17.2*age + .41 * bands.z));
    let ripple = swell(vec2f(9.3*s, 24.*age - 1.87 * swirl.x));
    let fineGain = smoothstep(53.,176.,pixelsPerM);
    let bandGain = smoothstep(16.,76.,pixelsPerM);
    let micro = mix(bands,fine,.49 * fineGain);
    let streak = mix(spine,micro,.72 * bandGain);
    let eddy = swell(vec2f(93.*s + fine.z - .8 * swirl.x, 16.1*age + .37 * fine.y));
    let detail = mix(spine.x, .38 * bands.x + .34 * fine.x + .28 * eddy.x, fineGain);
    let froth = smoothstep(.26,.76,detail + .09 * ripple.z);
    let shear = smoothstep(.16,.9,progress);
    let fold = .26 * broad.x + .31 * swirl.x + .25 * spine.x + .18 * streak.x;
    // Large connected lanes narrow under acceleration. The thinnest folds
    // break first. A continuous film survives near the source.
    let stretch = smoothstep(.02,.9,progress);
    let stress = .13 * progress + .17 * (1. - fill);
    let lanes = smoothstep(.115 + stress,.315 + stress,fold + .051 * bands.z);
    let filaments = .43 + .46 * froth + .15 * smoothstep(.0,.85,abs(streak.y));
    let coverage = mix(1.,lanes, .41 + .54 * stretch) * mix(.84,filaments,.59 + .41 * shear);
    let edgeDistance = f.stream.z * min(f.local.z,1. - f.local.z);
    let edge = smoothstep(.0,.077,edgeDistance + (.033 + .047 * progress) * (swirl.x - .72));
    let end = smoothstep(.0,.041, f.limits.y - t);
    let start = select(smoothstep(.0,.033,t - f.limits.x),1.,f.limits.x < .001);
    let height = f.point.y - f.stream.w;
    let impact = 1. - smoothstep(.02,.22,height);
    let spray = smoothstep(.28,.85,.31 * streak.x + .38 * ripple.x + .31 * detail);
    let foam = clamp((.16 + .5 * stretch + .56 * impact) * spray,0.,1.);
    let face = normalize(cross(f.tangent,f.downstream));
    let view = normalize(oe.eye.xyz - f.point);
    let base = select(-face,face,dot(face,view) > 0.);
    let slopes = vec2f(.19*swirl.y + .23*spine.y + .19*streak.y,
                       .23*spine.z + .21*ripple.z + .17*streak.z);
    let normal = normalize(base - f.tangent * slopes.x - f.downstream * slopes.y);
    let reflected = reflect(-view,normal);
    let ndv = clamp(dot(normal,view),0.,1.);
    let fresnel = .021 + .979 * pow(1. - ndv,5.);
    let warp = (oe.clip * vec4f(normal - base,0.)).xy;
    let offset = clamp(warp * vec2f(1.,-1.) * min(12.,pixelsPerM * .068), vec2f(-9.),vec2f(9.));
    let pixel = vec2i(f.clip.xy);
    let reflectedScene = transmission(pixel,offset,distanceM);
    let ambient = max(.015,oe.direct.w);
    let sky = mix(vec3f(.42,.62,.8),oe.tint.rgb,.51) * ambient;
    let sun = select(vec3f(oe.sun.w * smoothstep(-.08,.2,oe.sun.y)),oe.direct.rgb,
                     any(oe.direct > vec4f(0.))) * oe_shadow_visibility(f.point,normal);
    var lamps = vec3f(0.);
    var highlights = vec3f(0.);
    // oe:repeat 8 slot
    let lamp = oe_local_light(f.point,normal,slot);
    if (lamp.cosine > 0.) {
        lamps += lamp.radiance * lamp.cosine;
        highlights += lamp.radiance * pow(max(0.,dot(reflected,lamp.wi)),117.);
    }
    // oe:end
    let gleam = pow(max(0.,dot(reflected,oe.sun.xyz)), 117.);
    let caustic = abs(.56 * streak.y + .34 * ripple.z + .43 * fineGain * eddy.y);
    let focusing = smoothstep(.18,.9,caustic) * (.26 + .79 * froth);
    let transport = reflectedScene * mix(vec3f(.92,.96,.98),f.tint.rgb,.31);
    let scatter = f.tint.rgb * (sky * .84 + .20 * lamps + sun * (.12 + .08 * max(0.,dot(normal,oe.sun.xyz))));
    let white = (sky + .28 * (sun + lamps)) * mix(vec3f(.95,1.,1.), f.tint.rgb, .26);
    let reflection = sky * (.26 + 1.1 * max(0.,reflected.y)) + 1.2 * (sun * gleam + highlights);
    let opacity = clamp(.04 + .26 * fold + .16 * fill + .11 * stretch,0.,1.);
    let light = mix(mix(transport,scatter,opacity), reflection, fresnel);
    let color = mix(light,white,.45 * foam) + (.17 * sky + .13 * (sun + lamps)) * focusing;
    let fog = oe_aerial_transmittance(oe.eye.xyz,f.point);
    let scene = textureLoad(background,pixel,0);
    let depth = select(smoothstep(0.,.075,scene.a - distanceM),1.,scene.a <= 0.);
    let fade = edge * start * end * depth * f.limits.z;
    let body = (.28 + .67 * fill) * (.53 + .43 * fold + .24 * spray + .25 * froth);
    var result = oe_surface(mix(scene.rgb,color,fog),f.point,f.point,.97);
    result.color.a = clamp(fade * coverage * body * f.tint.a,0.,1.);
    return result;
}
