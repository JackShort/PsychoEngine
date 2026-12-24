// One ray per texel of a detailed region's screen-space window.
@group(1) @binding(0) var<uniform> fu: FluidsUniform;
@group(1) @binding(1) var<storage, read> spec: array<vec4f>;
@group(1) @binding(2) var<storage, read> ctl: array<vec4f>;
@group(1) @binding(3) var sa: texture_2d<f32>;
@group(1) @binding(4) var sb: texture_2d<f32>;
@group(1) @binding(5) var sheet: texture_2d<f32>;
@group(1) @binding(6) var glow: texture_2d<f32>;
@group(1) @binding(7) var sunmap: texture_2d<f32>;
@group(1) @binding(8) var linearClamp: sampler;
@group(1) @binding(9) var scene: texture_2d<f32>;
@group(1) @binding(10) var radiance: texture_storage_2d<rgba16float, write>;
@group(1) @binding(11) var ranges: texture_storage_2d<rgba16float, write>;
@group(1) @binding(12) var scattering: texture_storage_2d<rgba16float, write>;

fn sceneStop(uv: vec2f) -> f32 {
    let px = clamp(vec2i(uv * f.screen.xy), vec2i(0), vec2i(f.screen.xy) - 1);
    return min(textureLoad(scene, px, 0).w, 60000.0);
}

struct March { color: vec3f, through: f32, sun: f32, front: f32, mean: f32, square: f32 }

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) id: vec3u) {
    let r = id.z;
    if (r >= detailSlots()) { return; }
    let g = gridOf(r);
    let size = raySize();
    if (g.kind == 0u || any(id.xy >= size)) { return; }
    let b = 80u * r;
    let window = windowOf(r);
    let uv = mix(window.xy, window.zw, (vec2f(id.xy) + 0.5) / vec2f(size));
    let pixel = id.xy + detailTileOrigin(r, textureDimensions(radiance));
    let stop = sceneStop(uv);
    let ray = fluid_ray(uv);
    let q = spec[b + 2u];
    let eye = regionPoint(r, f.eye.xyz);
    let dir = turn(vec4f(-q.xyz, q.w), ray);
    let inv = 1.0 / select(dir, vec3f(1e-6), abs(dir) < vec3f(1e-6));
    let a = -eye * inv;
    let z = (spec[b + 3u].xyz - eye) * inv;
    let lo = min(a, z);
    let hi = max(a, z);
    var near = max(max(lo.x, lo.y), max(0.001, lo.z));
    var far = min(min(hi.x, hi.y), min(stop, hi.z));
    var m = March(vec3f(0.0), 1.0, 0.0, 60000.0, 0.0, 0.0);
    if (g.kind == 1u && far > near) {
        let part = (far - near) / 24.0;
        var first = far;
        var last = near;
        for (var i = 0u; i < 24u; i++) {
            let t = near + (f32(i) + 0.5) * part;
            if (glowAt(g, (eye + t * dir) / g.d).z > 0.004) {
                first = min(first, t - 1.5 * part);
                last = max(last, t + 1.5 * part);
            }
        }
        near = max(near, first);
        far = min(far, last);
    }
    if (g.kind == 1u && far > near) {
        let step = (far - near) / 64.0;
        let sky = 0.22 * (
            fluid_sky(vec3f(0.0, 1.0, 0.0), 4.0) * 2.0
            + fluid_sky(normalize(vec3f(0.8, 0.35, 0.2)), 4.0)
            + fluid_sky(normalize(vec3f(-0.7, 0.35, 0.3)), 4.0)
            + fluid_sky(normalize(vec3f(0.1, 0.35, -0.8)), 4.0)
        );
        for (var i = 0u; i < 64u; i++) {
            if (m.through > 0.004) {
                let t = near + (f32(i) + 0.5) * step;
                m = gasStep(m, g, (eye + t * dir) / g.d, f.eye.xyz + t * ray, t, step, sky);
            }
        }
    }
    if (g.kind == 2u) {
        let hit = wetRay(g, eye, dir, near, far);
        textureStore(radiance, pixel, vec4f(hit.foam, hit.peak, 0.0, hit.cover));
        textureStore(ranges, pixel, vec4f(hit.front, stop, hit.path, hit.back));
        textureStore(scattering, pixel, vec4f(0.0));
        return;
    }
    let cover = 1.0 - m.through;
    textureStore(radiance, pixel, vec4f(clamp(m.color, vec3f(0.0), vec3f(60000.0)), cover));
    let front = select(60000.0, min(m.front, stop), cover > 1e-5);
    textureStore(ranges, pixel, vec4f(front, stop, select(0.0, 64.0, far > near), -log(max(m.through, 1e-4))));
    let w = max(cover, 1e-5);
    let mid = m.mean / w;
    textureStore(scattering, pixel, vec4f(m.sun, mid * cover, sqrt(max(0.0, m.square / w - mid * mid)) * cover, cover));
}
