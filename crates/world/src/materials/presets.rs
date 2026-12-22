//! Starter library of reusable WGSL `MaterialFunction`s and `MaterialAsset` presets.
//! All presets pass both structural validation (with zero external asset dependencies)
//! and full Naga WGSL compilation.

use super::{BlendMode, FnParam, MaterialAsset, MaterialFunction, ParamKind, ParamSpec, ParamValue, WgslType};
use std::collections::BTreeMap;

fn fn_param(name: &str, ty: WgslType) -> FnParam {
    FnParam {
        name: name.to_string(),
        ty,
    }
}

fn scalar_param(default: f32, min: f32, max: f32, desc: &str) -> ParamSpec {
    ParamSpec {
        kind: ParamKind::Scalar,
        default: ParamValue::Scalar(default),
        min: Some(min),
        max: Some(max),
        description: Some(desc.to_string()),
    }
}

fn vec2_param(default: [f32; 2], min: f32, max: f32, desc: &str) -> ParamSpec {
    ParamSpec {
        kind: ParamKind::Vec2,
        default: ParamValue::Vec2(default),
        min: Some(min),
        max: Some(max),
        description: Some(desc.to_string()),
    }
}

fn color_param(hex: &str, desc: &str) -> ParamSpec {
    ParamSpec {
        kind: ParamKind::Color,
        default: ParamValue::Text(hex.to_string()),
        min: None,
        max: None,
        description: Some(desc.to_string()),
    }
}

fn surface_param(desc: &str) -> ParamSpec {
    ParamSpec {
        kind: ParamKind::Surface,
        default: ParamValue::Text(String::new()),
        min: None,
        max: None,
        description: Some(desc.to_string()),
    }
}

/// Starter reusable WGSL material helper functions (`slope_mask`, `height_blend`,
/// `rain_ripples`, `edge_pulse`).
pub fn starter_functions() -> BTreeMap<String, MaterialFunction> {
    let mut out = BTreeMap::new();

    out.insert(
        "slope_mask".to_string(),
        MaterialFunction {
            params: vec![
                fn_param("n", WgslType::Vec3f),
                fn_param("bias", WgslType::F32),
                fn_param("sharpness", WgslType::F32),
            ],
            returns: WgslType::F32,
            body: r#"let edge = max(0.02, 1.0 - 0.96 * clamp(sharpness, 0.0, 1.0));
return clamp((n.y - bias) / edge + 0.5, 0.0, 1.0);"#
                .to_string(),
            description: Some(
                "World-up slope mask in [0, 1] controlled by bias and edge sharpness.".to_string(),
            ),
        },
    );

    out.insert(
        "height_blend".to_string(),
        MaterialFunction {
            params: vec![
                fn_param("mask", WgslType::F32),
                fn_param("height", WgslType::F32),
                fn_param("contrast", WgslType::F32),
            ],
            returns: WgslType::F32,
            body: r#"let c = clamp(contrast, 0.0, 1.0);
let edge = max(0.04, 1.0 - 0.96 * c);
let raw = mask + (mask - height) * (0.5 + 0.5 * c);
return clamp((raw - 0.5) / edge + 0.5, 0.0, 1.0);"#
                .to_string(),
            description: Some(
                "Height-contrast blend mask letting secondary layers fill crevices before ridges."
                    .to_string(),
            ),
        },
    );

    out.insert(
        "rain_ripples".to_string(),
        MaterialFunction {
            params: vec![
                fn_param("uv", WgslType::Vec2f),
                fn_param("seconds", WgslType::F32),
                fn_param("scale", WgslType::F32),
            ],
            returns: WgslType::F32,
            body: r#"let p = uv * max(scale, 0.1);
let cell = floor(p);
let f = fract(p);
var h = 0.0;
for (var k = 0u; k < 9u; k += 1u) {
    let g = vec2f(f32(i32(k % 3u) - 1), f32(i32(k / 3u) - 1));
    let id = cell + g;
    let rnd = oe_hash22(id);
    let phase = fract(seconds * (0.55 + 0.35 * rnd.x) + rnd.y);
    let center = g + vec2f(0.2) + 0.6 * oe_hash22(id + vec2f(19.3, 7.1));
    let d = length(center - f);
    let radius = phase * 0.72;
    let fade = (1.0 - phase) * (1.0 - phase);
    let env = fade * exp(-abs(d - radius) * 14.0);
    h += sin((d - radius) * 42.0) * env;
}
return clamp(h * 0.5 + 0.5, 0.0, 1.0);"#
                .to_string(),
            description: Some(
                "Tileable animated concentric raindrop ripple height in [0, 1].".to_string(),
            ),
        },
    );

    out.insert(
        "edge_pulse".to_string(),
        MaterialFunction {
            params: vec![
                fn_param("n", WgslType::Vec3f),
                fn_param("v", WgslType::Vec3f),
                fn_param("seconds", WgslType::F32),
                fn_param("speed", WgslType::F32),
            ],
            returns: WgslType::F32,
            body: r#"let rim = oe_fresnel(n, v, 3.0);
let wave = 0.65 + 0.35 * sin(seconds * speed * 6.2831853);
return clamp(rim * wave, 0.0, 1.0);"#
                .to_string(),
            description: Some(
                "Animated Fresnel grazing-angle pulse factor in [0, 1].".to_string(),
            ),
        },
    );

    out
}

/// Starter programmable `MaterialAsset` presets (`procedural_brick`, `mossy_rock`,
/// `triplanar_weathered`, `animated_puddles`, `hologram_energy`, `foliage_cutout`).
pub fn starter_materials() -> BTreeMap<String, MaterialAsset> {
    let mut out = BTreeMap::new();

    // 1. Static tileable procedural brick (ideal for baking to a static surface asset).
    {
        let mut params = BTreeMap::new();
        params.insert(
            "brick_color".to_string(),
            color_param("#9b4432", "Base clay brick albedo color."),
        );
        params.insert(
            "mortar_color".to_string(),
            color_param("#9a9389", "Recessed mortar joint albedo color."),
        );
        params.insert(
            "tiling".to_string(),
            vec2_param([4.0, 8.0], 1.0, 64.0, "Brick columns and rows per UV tile."),
        );
        params.insert(
            "mortar_width".to_string(),
            scalar_param(0.07, 0.01, 0.3, "Normalized mortar joint thickness."),
        );
        params.insert(
            "bump_strength".to_string(),
            scalar_param(0.15, 0.0, 2.0, "Tangent-space relief bump strength."),
        );
        params.insert(
            "color_variation".to_string(),
            scalar_param(0.22, 0.0, 1.0, "Per-brick tone variation intensity."),
        );
        out.insert(
            "procedural_brick".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                roughness: Some(0.78),
                metallic: Some(0.0),
                params,
                surface: Some(
                    r#"var o = oe_surface(p);
let br = oe_brick(p.uv, params.tiling, params.mortar_width);
let mask = br.x;
let h_id = br.z;
let grain = oe_fbm2(p.uv * 24.0 + vec2f(h_id * 11.0, br.y * 3.7), 4u);
let grit = oe_noise2(p.uv * 48.0);
let tone = 1.0 + (h_id - 0.5) * 2.0 * params.color_variation;
let clay = params.brick_color * clamp(tone * (0.86 + 0.28 * grain), 0.3, 1.5);
let mortar = params.mortar_color * (0.88 + 0.24 * grit);
let height = mask * (0.78 + 0.22 * grain) + (1.0 - mask) * (0.18 * grit);
o.base = clamp(mix(mortar, clay, mask), vec3f(0.0), vec3f(1.0));
o.roughness = mix(0.92, clamp(0.64 + 0.24 * (1.0 - grain), 0.25, 0.96), mask);
o.metallic = 0.0;
o.ao = mix(0.68, 0.92 + 0.08 * grain, mask);
o.normal_tangent = oe_bump_height(height, p.uv, params.bump_strength);
return o;"#
                        .to_string(),
                ),
                description: Some(
                    "Static tileable clay brick with mortar recess bump, AO, and roughness variation."
                        .to_string(),
                ),
                ..Default::default()
            },
        );
    }

    // 2. World-space mossy rock using slope_mask + height_blend + 3D FBM + velvety sheen.
    {
        let mut params = BTreeMap::new();
        params.insert(
            "rock_color".to_string(),
            color_param("#5f6368", "Exposed stone albedo."),
        );
        params.insert(
            "moss_color".to_string(),
            color_param("#3f5e2a", "Top-facing moss albedo."),
        );
        params.insert(
            "moss_amount".to_string(),
            scalar_param(0.55, 0.0, 1.0, "Overall moss coverage weight."),
        );
        params.insert(
            "slope_bias".to_string(),
            scalar_param(0.45, -1.0, 1.0, "World-up normal threshold for moss growth."),
        );
        params.insert(
            "noise_scale".to_string(),
            scalar_param(1.6, 0.1, 32.0, "World-space procedural noise frequency."),
        );
        params.insert(
            "bump_strength".to_string(),
            scalar_param(0.25, 0.0, 2.0, "Procedural relief bump strength."),
        );
        out.insert(
            "mossy_rock".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                roughness: Some(0.84),
                metallic: Some(0.0),
                params,
                functions: vec!["slope_mask".to_string(), "height_blend".to_string()],
                surface: Some(
                    r#"var o = oe_surface(p);
let wp = p.position * params.noise_scale;
let strata = oe_fbm3(wp, 4u);
let ridge = oe_ridged_fbm2(wp.xz * 1.35 + vec2f(wp.y * 0.4, -wp.y * 0.3), 3u);
let rock_h = clamp(strata * 0.65 + ridge * 0.35, 0.0, 1.0);
let slope = slope_mask(p.geo_normal, params.slope_bias, 0.65);
let moss_patch = oe_fbm3(wp * 0.7 + vec3f(7.3, 2.1, 11.7), 3u);
let drive = clamp(slope * params.moss_amount * 1.35 + (moss_patch - 0.5) * 0.4, 0.0, 1.0);
let moss = height_blend(drive, rock_h, 0.72) * slope;
let stone_col = params.rock_color * (0.72 + 0.52 * rock_h);
let moss_col = params.moss_color * (0.78 + 0.44 * moss_patch);
let height = mix(rock_h, 0.7 + 0.3 * moss_patch, moss);
o.base = clamp(mix(stone_col, moss_col, moss), vec3f(0.0), vec3f(1.0));
o.roughness = mix(clamp(0.76 + 0.2 * (1.0 - rock_h), 0.25, 0.96), 0.92, moss);
o.metallic = 0.0;
o.ao = mix(0.72 + 0.28 * rock_h, 0.85, moss);
o.sheen_weight = moss * 0.45;
o.sheen_roughness = 0.75;
o.normal_tangent = oe_bump_height(height, p.uv, params.bump_strength);
return o;"#
                        .to_string(),
                ),
                description: Some(
                    "World-space stone with slope- and crevice-aware moss accumulation and velvet sheen."
                        .to_string(),
                ),
                ..Default::default()
            },
        );
    }

    // 3. Triplanar weathered surface with height grime and detail normal blending.
    {
        let mut params = BTreeMap::new();
        params.insert(
            "albedo_surface".to_string(),
            surface_param("Optional imported surface asset projected triplanarly."),
        );
        params.insert(
            "grime_color".to_string(),
            color_param("#38332c", "Weathering dirt and grime color."),
        );
        params.insert(
            "scale".to_string(),
            scalar_param(0.5, 0.05, 16.0, "Triplanar world-space projection frequency."),
        );
        params.insert(
            "sharpness".to_string(),
            scalar_param(4.0, 1.0, 16.0, "Triplanar blend transition sharpness."),
        );
        params.insert(
            "grime_amount".to_string(),
            scalar_param(0.35, 0.0, 1.0, "Weathering grime accumulation strength."),
        );
        params.insert(
            "bump_strength".to_string(),
            scalar_param(0.2, 0.0, 2.0, "Micro-weathering detail bump strength."),
        );
        out.insert(
            "triplanar_weathered".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                roughness: Some(0.72),
                metallic: Some(0.0),
                params,
                functions: vec!["slope_mask".to_string(), "height_blend".to_string()],
                surface: Some(
                    r#"var o = oe_surface(p);
let tri = oe_triplanar(params.albedo_surface, p.position, p.geo_normal, params.scale, params.sharpness);
let weather = oe_fbm3(p.position * (params.scale * 2.2), 4u);
let streak = oe_fbm2(vec2f(p.position.x + p.position.z, p.position.y * 0.35) * params.scale * 2.5, 3u);
let crevice = 1.0 - slope_mask(p.geo_normal, 0.25, 0.5);
let drive = clamp(params.grime_amount * (0.55 + 0.45 * crevice) + (streak - 0.5) * 0.35, 0.0, 1.0);
let grime = height_blend(drive, weather, 0.65);
let base_col = p.base * tri.base * (0.85 + 0.3 * weather);
o.base = clamp(mix(base_col, params.grime_color * (0.8 + 0.4 * weather), grime), vec3f(0.0), vec3f(1.0));
o.roughness = clamp(mix(p.roughness * tri.roughness, 0.92, grime), 0.08, 0.98);
o.metallic = clamp(p.metallic * tri.metallic * (1.0 - grime), 0.0, 1.0);
o.ao = clamp(p.ao * mix(1.0, 0.74, grime), 0.2, 1.0);
let micro_n = oe_bump_height(weather * 0.7 + streak * 0.3, p.uv, params.bump_strength);
o.normal_tangent = oe_blend_normals(tri.normal_tangent, micro_n);
return o;"#
                        .to_string(),
                ),
                description: Some(
                    "Triplanar-projected surface with world-space grime streaks and RNM detail bump."
                        .to_string(),
                ),
                ..Default::default()
            },
        );
    }

    // 4. Dynamic rain-rippled clearcoat puddles.
    {
        let mut params = BTreeMap::new();
        params.insert(
            "puddle_level".to_string(),
            scalar_param(0.55, 0.0, 1.0, "Puddle coverage threshold on flat ground."),
        );
        params.insert(
            "ripple_scale".to_string(),
            scalar_param(6.0, 0.5, 32.0, "Raindrop ripple cell density per metre."),
        );
        params.insert(
            "ripple_strength".to_string(),
            scalar_param(0.18, 0.0, 2.0, "Ripple surface normal perturbation strength."),
        );
        params.insert(
            "puddle_tint".to_string(),
            color_param("#2b3438", "Submerged wet surface darkening tint."),
        );
        out.insert(
            "animated_puddles".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                roughness: Some(0.75),
                metallic: Some(0.0),
                params,
                functions: vec!["slope_mask".to_string(), "rain_ripples".to_string()],
                surface: Some(
                    r#"var o = oe_surface(p);
let flat = slope_mask(p.geo_normal, 0.72, 0.85);
let basin = oe_fbm2(p.position.xz * 0.45, 4u);
let wet_drive = clamp(params.puddle_level * max(0.35, p.wetness + 0.35), 0.0, 1.0);
let thresh = 1.0 - wet_drive;
let puddle = smoothstep(thresh - 0.08, thresh + 0.1, basin) * flat;
let damp = smoothstep(thresh - 0.24, thresh + 0.04, basin) * flat;
let ripples = rain_ripples(p.position.xz, p.seconds, params.ripple_scale);
let rip_n = oe_bump_height(ripples, p.uv, params.ripple_strength * puddle);
o.base = clamp(mix(p.base, p.base * (0.45 + 0.55 * params.puddle_tint), damp * 0.65), vec3f(0.0), vec3f(1.0));
o.roughness = mix(mix(p.roughness, max(0.18, p.roughness * 0.5), damp), 0.05, puddle);
o.coat_weight = puddle;
o.coat_roughness = mix(0.18, 0.02, puddle);
o.normal_tangent = rip_n;
return o;"#
                        .to_string(),
                ),
                description: Some(
                    "Dynamic world-space puddles with animated raindrop ripples and glossy clearcoat."
                        .to_string(),
                ),
                ..Default::default()
            },
        );
    }

    // 5. Translucent unlit hologram energy field.
    {
        let mut params = BTreeMap::new();
        params.insert(
            "glow_color".to_string(),
            color_param("#22d3ee", "Primary holographic energy color."),
        );
        params.insert(
            "core_color".to_string(),
            color_param("#a5f3fc", "Grazing-angle Fresnel rim highlight color."),
        );
        params.insert(
            "intensity".to_string(),
            scalar_param(2.5, 0.0, 32.0, "Emissive HDR intensity multiplier."),
        );
        params.insert(
            "scan_density".to_string(),
            scalar_param(48.0, 1.0, 256.0, "Horizontal scanlines per vertical metre."),
        );
        params.insert(
            "pulse_speed".to_string(),
            scalar_param(1.2, 0.0, 16.0, "Rim pulse oscillation frequency in Hz."),
        );
        params.insert(
            "base_opacity".to_string(),
            scalar_param(0.22, 0.0, 1.0, "Interior translucency floor."),
        );
        out.insert(
            "hologram_energy".to_string(),
            MaterialAsset {
                blend: BlendMode::Translucent,
                two_sided: true,
                unlit: true,
                opacity: Some(0.5),
                params,
                functions: vec!["edge_pulse".to_string()],
                surface: Some(
                    r#"var o = oe_surface(p);
let rim = edge_pulse(p.normal, p.view_dir, p.seconds, params.pulse_speed);
let scan = oe_stripes(p.position.y * params.scan_density - p.seconds * 3.0, 0.45, 0.25);
let flicker = oe_noise2(vec2f(p.seconds * 4.5, floor(p.position.y * 8.0)));
let col = mix(params.glow_color, params.core_color, rim);
let gain = params.intensity * (0.45 + 0.55 * scan) * (0.35 + 1.15 * rim) * (0.85 + 0.15 * flicker);
o.base = vec3f(0.0);
o.roughness = 0.25;
o.metallic = 0.0;
o.emission = col * gain;
o.opacity = clamp(params.base_opacity + rim * 0.72 + scan * 0.12, 0.05, 0.98);
return o;"#
                        .to_string(),
                ),
                description: Some(
                    "Translucent unlit hologram with pulsing Fresnel edges and scrolling scanlines."
                        .to_string(),
                ),
                ..Default::default()
            },
        );
    }

    // 6. Masked procedural foliage cutout with fast shadow/coverage mask and leaf surface.
    {
        let mut params = BTreeMap::new();
        params.insert(
            "leaf_color".to_string(),
            color_param("#3a6b28", "Mid-blade foliage albedo."),
        );
        params.insert(
            "tip_color".to_string(),
            color_param("#78a832", "Sunlit leaf tip albedo."),
        );
        params.insert(
            "vein_color".to_string(),
            color_param("#56822c", "Central midrib and vein tint."),
        );
        params.insert(
            "leaf_scale".to_string(),
            scalar_param(2.0, 0.25, 16.0, "Leaf tile repetition frequency."),
        );
        params.insert(
            "bump_strength".to_string(),
            scalar_param(0.22, 0.0, 2.0, "Leaf blade vein relief strength."),
        );
        out.insert(
            "foliage_cutout".to_string(),
            MaterialAsset {
                blend: BlendMode::Masked,
                cutoff: Some(0.5),
                two_sided: true,
                shading: Some(crate::shading::Shading {
                    family: crate::shading::Family::Foliage,
                    ..Default::default()
                }),
                roughness: Some(0.58),
                metallic: Some(0.0),
                params,
                mask: Some(
                    r#"let q = fract(p.uv * params.leaf_scale) - vec2f(0.5);
let y = clamp(q.y + 0.45, 0.0, 0.9) / 0.9;
let profile = sin(y * 3.14159265) * (0.38 - 0.12 * y);
let serrate = 0.025 * sin(y * 28.0);
let blade = 1.0 - smoothstep(profile + serrate - 0.03, profile + serrate + 0.03, abs(q.x));
let stem = (1.0 - smoothstep(0.018, 0.032, abs(q.x))) * step(q.y, -0.3) * step(-0.5, q.y);
return clamp(max(blade * step(-0.45, q.y) * step(q.y, 0.45), stem), 0.0, 1.0);"#
                        .to_string(),
                ),
                surface: Some(
                    r#"var o = oe_surface(p);
let tiled = p.uv * params.leaf_scale;
let cell = floor(tiled);
let q = fract(tiled) - vec2f(0.5);
let y = clamp(q.y + 0.45, 0.0, 0.9) / 0.9;
let profile = sin(y * 3.14159265) * (0.38 - 0.12 * y);
let serrate = 0.025 * sin(y * 28.0);
let blade = 1.0 - smoothstep(profile + serrate - 0.03, profile + serrate + 0.03, abs(q.x));
let stem = (1.0 - smoothstep(0.018, 0.032, abs(q.x))) * step(q.y, -0.3) * step(-0.5, q.y);
let alpha = clamp(max(blade * step(-0.45, q.y) * step(q.y, 0.45), stem), 0.0, 1.0);
let midrib = 1.0 - smoothstep(0.008, 0.028, abs(q.x));
let lateral = 1.0 - smoothstep(0.0, 0.12, abs(fract((y - abs(q.x) * 1.1) * 7.0) - 0.5));
let vein = clamp(max(midrib, lateral * 0.45), 0.0, 1.0);
let mottle = oe_fbm2(tiled * 4.0 + oe_hash22(cell) * 13.0, 3u);
let leaf_tint = mix(params.leaf_color, params.tip_color, y * 0.85 + (mottle - 0.5) * 0.25);
o.base = clamp(mix(leaf_tint, params.vein_color, vein * 0.55) * (0.88 + 0.24 * mottle), vec3f(0.0), vec3f(1.0));
o.roughness = clamp(0.52 + 0.18 * (1.0 - mottle) - 0.08 * vein, 0.25, 0.9);
o.metallic = 0.0;
o.opacity = alpha;
let h = (1.0 - abs(q.x) * 2.0) * 0.5 + vein * 0.35 + mottle * 0.15;
o.normal_tangent = oe_bump_height(h, p.uv, params.bump_strength);
return o;"#
                        .to_string(),
                ),
                description: Some(
                    "Two-sided masked procedural foliage blade with serrated cutout, veins, and relief."
                        .to_string(),
                ),
                ..Default::default()
            },
        );
    }

    out
}
