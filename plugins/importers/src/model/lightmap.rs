//! Blender/glTF import uses the authored lightmap atlas as the runtime UV.
//! Reproject repeating UV0 channels before texture packing, keeping the
//! original UV1 lighting, indices, skin and morph streams intact.
use super::*;
use glam::Affine2;
use gltf::{Material, texture::Info};
use image::{Rgba, RgbaImage};
use std::collections::VecDeque;

pub(super) fn requested(settings: &Value) -> Result<bool> {
    let mut enabled = false;
    for config in std::iter::once(settings).chain(
        settings["materials"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values()),
    ) {
        if let Some(v) = config.get("lightmap") {
            enabled |= v.as_bool().context("lightmap must be a boolean")?;
        }
    }
    Ok(enabled)
}

pub(super) fn check_import(settings: &Value, report: &[Value]) -> Result<()> {
    for (name, options) in settings["materials"].as_object().into_iter().flatten() {
        if options.flag("lightmap") {
            ensure!(
                report.iter().any(|r| r["material"] == *name),
                "missing lightmap on {name}. Use an emissive or occlusion texture on TEXCOORD_1"
            );
        }
    }
    ensure!(
        !report.is_empty(),
        "lightmap requires an emissive or occlusion texture on TEXCOORD_1"
    );
    Ok(())
}

fn set(info: &Info) -> u32 {
    info.texture_transform()
        .and_then(|t| t.tex_coord())
        .unwrap_or_else(|| info.tex_coord())
}
fn transform(info: Option<Info>) -> Result<Affine2> {
    let Some(t) = info.and_then(|i| i.texture_transform()) else {
        return Ok(Affine2::IDENTITY);
    };
    let transform =
        Affine2::from_scale_angle_translation(t.scale().into(), t.rotation(), t.offset().into());
    ensure!(transform.is_finite(), "invalid texture transform");
    Ok(transform)
}

pub(super) struct Layout {
    pub(super) emissive: bool,
    ao: bool,
    color: Affine2,
    orm: Affine2,
    emission: Affine2,
}

impl Layout {
    pub fn selected(m: &Material, settings: &Value, name: &str) -> Result<Option<Self>> {
        let named = &settings["materials"][name];
        if !named["lightmap"]
            .as_bool()
            .unwrap_or_else(|| settings.flag("lightmap"))
        {
            return Ok(None);
        }
        let enabled = |channel: &str| {
            named
                .get(channel)
                .or_else(|| settings["maps"].get(channel))
                .is_none_or(|v| !v.is_null())
        };
        let light = m.emissive_texture().filter(|_| enabled("emissive"));
        let occ = m.occlusion_texture().filter(|_| enabled("occlusion"));
        let emissive = light.as_ref().is_some_and(|t| set(t) == 1);
        let ao = occ.as_ref().is_some_and(|t| t.tex_coord() == 1);
        if !emissive && !ao {
            return Ok(None);
        }
        let pbr = m.pbr_metallic_roughness();
        let color = pbr.base_color_texture();
        let orm = pbr.metallic_roughness_texture();
        let normal = m.normal_texture();
        ensure!(
            color.iter().chain(orm.iter()).all(|t| set(t) == 0)
                && normal.as_ref().is_none_or(|t| t.tex_coord() == 0)
                && light.as_ref().is_none_or(|t| set(t) <= 1)
                && occ.as_ref().is_none_or(|t| t.tex_coord() <= 1),
            "{name} requires TEXCOORD_0 for base, normal and metallic-roughness maps and TEXCOORD_0 or 1 for emission and occlusion"
        );
        let emission = transform(light)?;
        ensure!(
            (!emissive || emission == Affine2::IDENTITY)
                && occ
                    .as_ref()
                    .is_none_or(|t| t.extension_value("KHR_texture_transform").is_none())
                && normal
                    .as_ref()
                    .is_none_or(|t| t.extension_value("KHR_texture_transform").is_none()),
            "apply lightmap, normal and occlusion transforms in Blender before export"
        );
        Ok(Some(Self {
            emissive,
            ao,
            color: transform(color)?,
            orm: transform(orm)?,
            emission,
        }))
    }

    pub fn report(&self, name: &str, mesh: usize, primitive: usize) -> Value {
        json!({"material":name,"mesh":mesh,"primitive":primitive,"texCoord":1,
               "emissive":self.emissive,"occlusion":self.ao,"mode":"reproject"})
    }
}

pub(super) struct Atlas<'a> {
    pub layout: Layout,
    pub positions: &'a [Vec3],
    pub indices: &'a [u32],
    pub uv0: Option<&'a [Vec2]>,
    pub uv1: &'a [Vec2],
}

// Shared by all primitives and by detail and fallback passes in one import.
#[derive(Default)]
pub(super) struct Budget {
    bounds: u64,
    pixels: u64,
    pairs: u64,
}

impl Atlas<'_> {
    pub fn validate(&self, budget: &mut Budget) -> Result<()> {
        ensure!(
            self.uv1.len() == self.positions.len()
                && self
                    .uv1
                    .iter()
                    .all(|v| v.cmpge(Vec2::ZERO).all() && v.cmple(Vec2::ONE).all()),
            "TEXCOORD_1 lightmap UVs must be finite and within [0,1]"
        );
        if let Some(uv) = self.uv0 {
            ensure!(
                uv.len() == self.positions.len()
                    && uv
                        .iter()
                        .all(|v| v.abs().max_element() <= 1e10 && v.is_finite()),
                "invalid TEXCOORD_0"
            );
        }
        // Test geometric interiors, including islands smaller than one pixel.
        // A legal shared edge never depends on rasterization order.
        let mut faces = Vec::with_capacity(self.indices.len() / 3);
        for t in self.indices.chunks_exact(3) {
            let tri @ [a, b, c] = [0, 1, 2].map(|i| self.uv1[t[i] as usize]);
            ensure!(
                (b - a).perp_dot(c - a).abs() > 1e-12,
                "degenerate TEXCOORD_1 lightmap triangle"
            );
            faces.push((a.min(b).min(c), a.max(b).max(c), tri));
        }
        faces.sort_unstable_by(|a, b| a.0.x.total_cmp(&b.0.x));
        for (i, &(lo, hi, tri)) in faces.iter().enumerate() {
            for &(l, h, other) in &faces[i + 1..] {
                if l.x >= hi.x {
                    break;
                }
                budget.pairs += 1;
                ensure!(
                    budget.pairs <= 32_000_000,
                    "lightmap overlap test exceeds budget. Split the mesh"
                );
                ensure!(
                    l.y >= hi.y || h.y <= lo.y || !prep::intersect(tri, other),
                    "overlapping TEXCOORD_1 lightmap triangles"
                );
            }
        }
        Ok(())
    }

    pub fn bake(
        &self,
        maps: &mut maps::Textures,
        edge: u32,
        flip: bool,
        budget: &mut Budget,
    ) -> Result<()> {
        let m = &mut maps.data;
        let layout = &self.layout;
        let mut channels = vec![
            (&mut m.color, layout.color, false),
            (&mut m.orm, layout.orm, false),
            (&mut m.normal, Affine2::IDENTITY, true),
            (&mut m.roughness, Affine2::IDENTITY, false),
            (&mut m.metallic, Affine2::IDENTITY, false),
            (&mut m.alpha, Affine2::IDENTITY, false),
        ];
        if !layout.ao {
            channels.push((&mut m.ao, Affine2::IDENTITY, false));
        }
        if !layout.emissive {
            channels.push((&mut maps.emissive, layout.emission, false));
        }
        channels.retain(|(map, _, _)| map.is_some());
        if channels.is_empty() {
            return Ok(());
        }
        let uv0 = self
            .uv0
            .context("missing TEXCOORD_0 for lightmapped surface channels")?;
        budget.pixels += u64::from(edge).pow(2) * channels.len() as u64;
        ensure!(
            budget.pixels <= 128_000_000,
            "lightmap channels exceed bake budget. Reduce textureEdge or split the model"
        );
        let mut outputs: Vec<_> = channels
            .iter()
            .map(|_| RgbaImage::new(edge, edge))
            .collect();
        let mut valid = vec![false; (edge * edge) as usize];
        let mut active = VecDeque::new();
        let n = edge as f32;
        let normals = channels.iter().any(|(_, _, normal)| *normal);
        for t in self.indices.chunks_exact(3) {
            let ids = [0, 1, 2].map(|i| t[i] as usize);
            let from = ids.map(|i| uv0[i]);
            let to = ids.map(|i| self.uv1[i]);
            let rotation = if normals {
                prep::reorient(ids.map(|i| self.positions[i]), from, to)
                    .context("degenerate tangent frame on lightmapped normal texture")?
            } else {
                glam::Mat2::IDENTITY
            };
            let [a, b, c] = to.map(|v| v * n);
            let lo = a.min(b).min(c).floor().as_uvec2();
            let hi = a.max(b).max(c).ceil().as_uvec2();
            budget.bounds += u64::from((hi.x - lo.x) * (hi.y - lo.y));
            ensure!(
                budget.bounds <= 256_000_000,
                "lightmap rasterization exceeds budget"
            );
            let det = (b - a).perp_dot(c - a);
            for y in lo.y..hi.y {
                for x in lo.x..hi.x {
                    let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a;
                    let u = p.perp_dot(c - a) / det;
                    let v = (b - a).perp_dot(p) / det;
                    let i = (y * edge + x) as usize;
                    if u < -1e-6 || v < -1e-6 || u + v > 1.000001 || valid[i] {
                        continue;
                    }
                    valid[i] = true;
                    active.push_back(i);
                    let uv = from[0] * (1. - u - v) + from[1] * u + from[2] * v;
                    for ((channel, transform, normal), output) in channels.iter().zip(&mut outputs)
                    {
                        let mut pixel =
                            sample(channel.as_ref().unwrap(), transform.transform_point2(uv))?;
                        if *normal {
                            let y = if flip { 255 - pixel[1] } else { pixel[1] };
                            let xy = ((Vec2::new(pixel[0] as f32, y as f32) - Vec2::splat(128.))
                                / 127.)
                                .max(Vec2::NEG_ONE);
                            let delta = (rotation * xy)
                                .extend((1. - xy.length_squared()).max(0.035).sqrt())
                                .normalize_or(Vec3::Z);
                            pixel[0] = (delta.x * 127. + 128.).round() as u8;
                            pixel[1] = (delta.y * 127. + 128.).round() as u8;
                            if flip {
                                pixel[1] = 255 - pixel[1];
                            }
                        }
                        output.put_pixel(x, y, pixel);
                    }
                }
            }
        }
        ensure!(
            !active.is_empty(),
            "no lightmap texel coverage. Increase chart size or textureEdge"
        );
        // Fill margins from the nearest covered chart before building mip levels.
        let n = edge as usize;
        while let Some(i) = active.pop_front() {
            for j in [
                if i >= n { i - n } else { i },
                i + n,
                if i % n > 0 { i - 1 } else { i },
                if i % n + 1 < n { i + 1 } else { i },
            ] {
                if j >= valid.len() || valid[j] {
                    continue;
                }
                valid[j] = true;
                for output in &mut outputs {
                    output.as_mut().copy_within(4 * i..4 * i + 4, 4 * j);
                }
                active.push_back(j);
            }
        }
        for ((channel, _, _), output) in channels.into_iter().zip(outputs) {
            *channel = Some(output);
        }
        Ok(())
    }
}

// Linear filtering with repeat addressing, including the half-texel seam.
fn sample(image: &RgbaImage, uv: Vec2) -> Result<Rgba<u8>> {
    ensure!(uv.is_finite(), "invalid transformed surface UV");
    let size = Vec2::new(image.width() as f32, image.height() as f32);
    let p = (uv - uv.floor()) * size - Vec2::splat(0.5);
    let f = p - p.floor();
    let x = p.x.floor() as i32;
    let y = p.y.floor() as i32;
    let at = |i: i32, j: i32| {
        image.get_pixel(
            i.rem_euclid(image.width() as i32) as u32,
            j.rem_euclid(image.height() as i32) as u32,
        )
    };
    let [a, b, c, d] = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
    Ok(Rgba(std::array::from_fn(|i| {
        let upper = a[i] as f32 * (1. - f.x) + b[i] as f32 * f.x;
        let lower = c[i] as f32 * (1. - f.x) + d[i] as f32 * f.x;
        (upper * (1. - f.y) + lower * f.y).round() as u8
    })))
}
