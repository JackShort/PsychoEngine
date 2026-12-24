//! Deterministic environment lighting. The high-resolution backdrop stays
//! unchanged. Precompute directional reflection lobes at lower resolutions.
use anyhow::{Context, Result, ensure};
use art::radiance::{self as map, LEVELS, LUT_BYTES, LUT_WIDTH, TOP};
use glam::{DVec3, Vec3, Vec4, vec3};
use image::codecs::jpeg::JpegEncoder;
use serde_json::{Value, json};
use std::{f32::consts::TAU, path::Path, sync::OnceLock};

#[derive(Clone)]
struct Radiance {
    width: usize,
    data: Vec<Vec3>,
}
fn checked(data: &[u8]) -> Result<map::SkyData<'_>> {
    let source = map::read(data).map_err(anyhow::Error::msg)?;
    // Validate dimensions before passing any image to the pixel decoder.
    for (level, chunk) in source.levels.iter().enumerate() {
        let w = (TOP >> level) as u32;
        let size =
            image::ImageReader::with_format(std::io::Cursor::new(chunk), image::ImageFormat::Jpeg)
                .into_dimensions()?;
        ensure!(
            size == (w, w / 2),
            "invalid sky dimensions at level {level}"
        )
    }
    Ok(source)
}
fn decode(bytes: &[u8]) -> Result<Radiance> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)?.into_rgb8();
    let lut: [f32; 256] = std::array::from_fn(|i| ((i as f32 * 15. / 255.).exp2() - 1.) / 512.);
    let data = image
        .pixels()
        .map(|p| {
            vec3(
                lut[p.0[0] as usize],
                lut[p.0[1] as usize],
                lut[p.0[2] as usize],
            )
        })
        .collect();
    Ok(Radiance {
        width: image.width() as usize,
        data,
    })
}
impl Radiance {
    fn encoded(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(self.data.len() * 3);
        for c in &self.data {
            for channel in c.to_array() {
                let encoded = (1. + channel.max(0.) * 512.).log2() / 15.;
                bytes.push((encoded.clamp(0., 1.) * 255.).round() as u8)
            }
        }
        let mut data = vec![];
        let w = self.width as u32;
        JpegEncoder::new_with_quality(&mut data, 98).encode(
            &bytes,
            w,
            w / 2,
            image::ExtendedColorType::Rgb8,
        )?;
        Ok(data)
    }
    fn sample(&self, d: Vec3) -> Vec3 {
        let [u, v] = map::uv(d);
        let w = self.width;
        let x = u * w as f32 - 0.5;
        let y = (v * (w / 2) as f32 - 0.5).clamp(0., (w / 2 - 1) as f32);
        let a = (x.floor() as isize).rem_euclid(w as isize) as usize;
        let b = (a + 1) % w;
        let c = (y as usize) * w;
        let e = (c + w).min(self.data.len() - w);
        let row = |o: usize| self.data[o + a].lerp(self.data[o + b], x - x.floor());
        row(c).lerp(row(e), y.fract())
    }
    /// Project the whole sphere with exact row solid angle weights. The
    /// clamped cosine kernel scales bands 0, 1 and 2 by 1, 2/3 and 1/4
    /// after division by π. Fold the basis norms in here once.
    fn diffuse(&self) -> [Vec4; 9] {
        let mut sums = [DVec3::ZERO; 9];
        let w = self.width;
        let h = w / 2;
        let mut total = 0.;
        for y in 0..h {
            let angle = std::f64::consts::PI / h as f64;
            let weight = (angle * y as f64).cos() - (angle * (y + 1) as f64).cos();
            total += weight * w as f64;
            for x in 0..w {
                let n = direction(w, x, y);
                let color = self.data[y * w + x].as_dvec3() * weight;
                for (s, k) in sums.iter_mut().zip(map::basis(n)) {
                    *s += color * k as f64;
                }
            }
        }
        let norms = [1., 2., 2., 2., 3.75, 3.75, 3.75, 0.3125, 0.9375];
        std::array::from_fn(|i| (sums[i] * (norms[i] / total)).as_vec3().extend(0.))
    }
    fn filtered(&self, width: usize, r: f32, count: u32) -> Self {
        // GGX half vectors use N=V for the prefilter. Mirror the incident
        // ray, reject the lower hemisphere and renormalize by N·L. Averaging
        // azimuthal pairs reduces orientation changes across the poles.
        let mut taps = Vec::new();
        let mut total = 0.;
        for i in 0..count / 2 {
            let h = half_vector(i, count / 2, r);
            let l = 2. * h.z * h - Vec3::Z;
            if l.z > 0. {
                taps.push(l);
                total += 2. * l.z;
            }
        }
        let mut data = Vec::with_capacity(width * width / 2);
        for y in 0..width / 2 {
            for x in 0..width {
                let n = direction(width, x, y);
                let tangent = vec3(-n.z, 0., n.x).normalize();
                let bitangent = n.cross(tangent);
                let mut color = Vec3::ZERO;
                for l in &taps {
                    let offset = tangent * l.x + bitangent * l.y;
                    let axial = n * l.z;
                    color += (self.sample(axial + offset) + self.sample(axial - offset)) * l.z;
                }
                data.push(color / total);
            }
        }
        Self { data, width }
    }
}
fn direction(w: usize, x: usize, y: usize) -> Vec3 {
    map::direction(
        (x as f32 + 0.5) / w as f32,
        (y as f32 + 0.5) * 2. / w as f32,
    )
}
/// One point of a stratified low-discrepancy GGX half vector sequence.
fn half_vector(i: u32, count: u32, r: f32) -> Vec3 {
    let alpha = r * r;
    let u = (i as f32 + 0.5) / count as f32;
    let azimuth = i.reverse_bits() as f32 / 4294967296.;
    let cos = ((1. - u) / (1. - u + alpha * alpha * u)).sqrt();
    let sin = (1. - cos * cos).max(0.).sqrt();
    let (y, x) = (azimuth * TAU).sin_cos();
    vec3(x * sin, y * sin, cos)
}
fn brdf(nv: f32, r: f32, count: u32) -> [f32; 2] {
    let nv = nv.clamp(0.002, 1.);
    let v = vec3((1. - nv * nv).sqrt(), 0., nv);
    let a2 = r.powi(4);
    let root = |x: f32| (a2 + (1. - a2) * x * x).sqrt();
    let lambda_v = root(nv);
    let mut factors = [0.; 2];
    for i in 0..count {
        let h = half_vector(i, count, r);
        let vh = v.dot(h);
        let nl = 2. * vh * h.z - nv;
        if nl <= 0. {
            continue;
        }
        let smith = 2. * nv * nl / (nl * lambda_v + nv * root(nl));
        let weighted = smith * vh / (nv * h.z);
        let fresnel = (1. - vh.clamp(0., 1.)).powi(5);
        factors[0] += weighted * (1. - fresnel);
        factors[1] += weighted * fresnel;
    }
    factors.map(|v| (v / count as f32).clamp(0., 1.))
}
/// Both terms share the otherwise unused alpha channel of the 128×64 mip.
fn brdf_lut() -> &'static [u8] {
    static LUT: OnceLock<Vec<u8>> = OnceLock::new();
    LUT.get_or_init(|| {
        let side = LUT_WIDTH / 2;
        let mut data = vec![0; LUT_BYTES];
        for y in 0..side {
            for x in 0..side {
                let f = brdf(
                    x as f32 / (side - 1) as f32,
                    y as f32 / (side - 1) as f32,
                    512,
                );
                for i in 0..2 {
                    data[y * LUT_WIDTH + i * side + x] = (f[i] * 255.).round() as u8;
                }
            }
        }
        data
    })
}
/// Split an authored panorama into a launch asset and an optional layer
/// sampled exclusively by the background pass. Existing DME1/2 assets keep
/// their original reflection and irradiance cooking path.
pub fn package(data: &[u8], filter: Option<world::SkyFilter>) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
    use art::backdrop::{DETAIL, HEADER, SOURCE};
    if !data.starts_with(SOURCE) {
        return Ok((cook(data, filter)?, None));
    }
    ensure!((9..=map::LIMIT).contains(&data.len()), "invalid background source length");
    let size = u32::from_le_bytes(data[4..8].try_into()?) as usize;
    let (raw, photo) = data[8..].split_at_checked(size).context("incomplete base panorama")?;
    ensure!(raw.starts_with(map::BOX), "expected an unfiltered background source");
    let base = cook(raw, filter)?;
    let mut packet = Vec::with_capacity(HEADER + photo.len());
    packet.extend(DETAIL);
    packet.extend(blake3::hash(&base).as_bytes());
    packet.extend(photo);
    // Exercise the same decoder as the browser before sealing the build.
    art::backdrop::decode(&packet).map_err(anyhow::Error::msg)?;
    Ok((base, Some(packet)))
}

/// Retain the two sharp image levels byte for byte. Compact starts with
/// the second image and maps its own mip zero back to logical mip one.
pub fn cook(data: &[u8], filter: Option<world::SkyFilter>) -> Result<Vec<u8>> {
    let source = checked(data)?;
    let box_only = matches!(filter, Some(world::SkyFilter::Box));
    if source.brdf.is_some() {
        ensure!(
            !box_only,
            "cannot undo a reflection convolution. Use the original sky asset."
        );
        return Ok(data.to_vec());
    }
    if box_only {
        return Ok(data.to_vec());
    }
    let mut bytes = Vec::from(&map::GGX[..]);
    let sharp = decode(source.levels[1])?;
    let soft = decode(source.levels[3])?;
    for band in sharp.diffuse() {
        for c in band.truncate().to_array() {
            bytes.extend(c.to_le_bytes())
        }
    }
    bytes.extend(brdf_lut());
    let append = |dst: &mut Vec<u8>, part: &[u8]| {
        dst.extend((part.len() as u32).to_le_bytes());
        dst.extend(part)
    };
    append(&mut bytes, source.levels[0]);
    append(&mut bytes, source.levels[1]);
    for (level, count) in [(2, 32), (3, 96), (4, 256), (5, 512), (6, 1024)] {
        let input = if level <= 2 { &sharp } else { &soft };
        let mip = input.filtered(TOP >> level, map::roughness(level), count);
        append(&mut bytes, &mip.encoded()?);
    }
    checked(&bytes)?;
    Ok(bytes)
}
fn samples(a: &Value) -> Result<Vec<Vec3>> {
    let Some(input) = a.get("directions") else {
        return Ok(vec![
            Vec3::Y,
            Vec3::X,
            Vec3::Z,
            Vec3::NEG_X,
            Vec3::NEG_Z,
            Vec3::NEG_Y,
        ]);
    };
    let data = input.as_array().context("directions must be an array")?;
    ensure!(
        (1..=128).contains(&data.len()),
        "supply one to 128 sky directions"
    );
    data.iter()
        .map(|v| {
            let xyz: [f32; 3] = serde_json::from_value(v.clone())?;
            Vec3::from(xyz)
                .try_normalize()
                .context("expected a nonzero, finite direction")
        })
        .collect()
}
#[path="atmosphere.rs"]
mod atmosphere;
pub fn inspect(root: &Path, p: &world::Project, rev: &str, a: &Value) -> Result<Value> {
    let project = crate::levels::scope(p, a)?;
    let sky = project.game.environment.sky.as_ref();
    let directions = samples(a)?;
    let r = match a.get("roughness") {
        Some(n) => n.as_f64().context("roughness must be numeric")?,
        None => 0.5,
    };
    ensure!((0.0..=1.).contains(&r), "roughness should be in [0,1]");
    let Some((sky, id)) = sky.and_then(|s| s.asset.as_ref().map(|id| (s, id))) else {
        return atmosphere::inspect(&project,rev,a,&directions,r as f32);
    };
    let asset = project.assets.get(id).context("sky asset missing")?;
    let bytes = crate::assets::bytes(root, asset)?;
    let (data, detail) = package(&bytes, sky.filter)?;
    let background = detail.as_ref().map(|file| {
        let bg_w = asset.settings["backgroundWidth"]
            .as_u64()
            .filter(|&w| w >= 4096)
            .unwrap_or(art::backdrop::WIDTH as u64) as usize;
        let bg_h = bg_w / 2;
        json!({
            "width":bg_w,"height":bg_h,"bytes":file.len(),
            "sha256":crate::pack::sha(file),"path":"background.sky","startup":false,
            "gpuBytes":bg_w * 4 * bg_h,
            "scope":"Standard background only. Lighting and Compact retain the base levels."
        })
    });
    let mapped = checked(&data)?;
    let version = mapped.brdf.is_some();
    let tint = art::linear(art::to_rgb(&sky.tint)) * sky.brightness;
    let level = if version {
        map::lod(r as f32)
    } else {
        (r * r * 5.8) as f32
    };
    let lo = level.floor() as usize;
    let hi = (lo + 1).min(LEVELS - 1);
    let a = decode(mapped.levels[lo])?;
    let b = decode(mapped.levels[hi])?;
    let rows=directions.iter().map(|n|{
        let direction=map::rotated(*n,sky.yaw);
        let radiance=a.sample(direction).lerp(b.sample(direction),level.fract());
        let diffuse=version.then(||(map::diffuse(&mapped.bands,direction)*tint*sky.ambient).to_array());
        json!({"direction":n.to_array(),"diffuse":diffuse,"radiance":(radiance*tint*sky.ambient).to_array()})
    }).collect::<Vec<_>>();
    let mips = (0..LEVELS)
        .map(|i| {
            json!({"width":TOP>>i,"bytes":mapped.levels[i].len(),
       "roughness":if version{map::roughness(i)}else{(i as f32/5.8).sqrt().min(1.)}})
        })
        .collect::<Vec<_>>();
    let unavailable = if version {
        vec![]
    } else {
        vec!["Box filtered skies have no diffuse coefficients."]
    };
    Ok(
        json!({"revision":rev,"mode":if version{"ggx"}else{"box"},"asset":id,
        "backgroundDetail":background,"sourceDigest":asset.digest,"packageSha256":crate::pack::sha(&data),"bytes":data.len(),
        "yaw":sky.yaw,"brightness":sky.brightness,"ambient":sky.ambient,"tint":sky.tint,
        "roughness":r,"mip":level,"levels":mips,"rows":rows,"unavailable":unavailable,
        "units":"linear RGB, pre-exposure. Diffuse is irradiance divided by pi. No scene visibility or direct lighting.",
        "sampling":"CPU. Standard mip levels, decoded RGB, linear bilinear sampling. The GPU interpolates the logarithmic encoding."}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn make(w: usize, eval: impl Fn(Vec3) -> Vec3) -> Radiance {
        let data = (0..w * w / 2)
            .map(|i| eval(direction(w, i % w, i / w)))
            .collect();
        Radiance { width: w, data }
    }
    #[test]
    fn diffuse_constant_linear_and_yaw() {
        let field = make(128, |d| Vec3::splat(2.) + d);
        let bands = field.diffuse();
        for d in [
            Vec3::X,
            Vec3::Y,
            Vec3::Z,
            Vec3::NEG_Y,
            vec3(-1., 3., 2.).normalize(),
        ] {
            let expected = Vec3::splat(2.) + d * (2. / 3.);
            assert!((map::diffuse(&bands, d) - expected).length() < 0.001);
            assert!((field.sample(d) - (Vec3::splat(2.) + d)).length() < 0.026);
        }
        let east = map::rotated(Vec3::X, TAU * 0.25);
        assert!(map::diffuse(&bands, east).z > 2.66);
    }
    #[test]
    fn white_furnace_and_highlight_width() {
        let white = make(64, |_| Vec3::ONE);
        let bright = make(128, |d| Vec3::splat((d.z.max(0.)).powi(128) * 24.));
        let mut prev = 25.;
        for r in [0.11, 0.4, 0.68, 1.] {
            let test = white.filtered(16, r, 256);
            assert!(test.data.iter().all(|v| (*v - Vec3::ONE).length() < 1e-4));
            let peak = bright.filtered(32, r, 512).sample(Vec3::Z).x;
            assert!(peak > 0.02 && peak < prev, "peak {peak} previous {prev}");
            prev = peak;
        }
        for nv in [0.02, 0.15, 0.5, 1.] {
            let [a, b] = brdf(nv, 0., 2048);
            assert!((a + b - 1.).abs() < 0.0002);
            assert!((b - (1. - nv).powi(5)).abs() < 0.0002)
        }
        let rough = brdf(1., 1., 8192);
        assert!((rough[0] + rough[1] - 0.30685).abs() < 0.002);
    }
    #[test]
    fn seams_conserve_energy_and_bad_inputs_fail() {
        let img = make(256, |n| Vec3::splat(0.5) + n * 0.42);
        let decoded = decode(&img.encoded().unwrap()).unwrap();
        let a = decoded.sample(vec3(-1., 0., 1e-6));
        let b = decoded.sample(vec3(-1., 0., -1e-6));
        assert!((a - b).length() < 1e-4);
        assert!((a - vec3(0.08, 0.5, 0.5)).length() < 0.04);
        assert!(samples(&json!({"directions":[[0,0,0]]})).is_err());
        assert!(samples(&json!({"directions":[[0,0,5]]})).unwrap()[0] == Vec3::Z);
        assert!(cook(b"DME1", None).is_err());
    }
}
/// Return geometric weights before ray coverage. Pixel colors require a live
/// frame since the occupancy and shading of a probe may change every tick.
pub fn reflection_inspect(p: &world::Project, rev: &str, a: &Value) -> Result<Value> {
    let project = crate::levels::scope(p, a)?;
    let probes = &project.game.environment.reflection_probes;
    let profile = a
        .get("profile")
        .map(|v| v.as_str().context("expected a profile name"))
        .transpose()?
        .unwrap_or("standard");
    ensure!(
        matches!(profile, "standard" | "compact"),
        "expected standard or compact"
    );
    let resolution = world::reflections::resolution(profile == "compact");
    let active = probes.len().min(world::reflections::MAX_PROBES) as u32;
    let rays = active * 6 * resolution * resolution;
    let mut rows = Vec::new();
    if let Some(query) = a.get("samples") {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Sample {
            point: [f32; 3],
            direction: [f32; 3],
            roughness: f32,
        }
        let samples = query.as_array().context("expected samples array")?;
        ensure!(
            (1..=128).contains(&samples.len()),
            "supply one to 128 reflection samples"
        );
        for v in samples {
            let s: Sample = serde_json::from_value(v.clone())?;
            let point = Vec3::from(s.point);
            let dir = Vec3::from(s.direction)
                .try_normalize()
                .context("expected a nonzero, finite reflected direction")?;
            ensure!(
                point.is_finite() && (0.0..=1.).contains(&s.roughness),
                "expected a finite point and roughness in [0,1]"
            );
            let weights = world::reflections::weights(probes, point, s.roughness);
            let volumes=probes.iter().zip(&weights).filter(|(_,w)|**w>0.).map(|(probe,w)|
                json!({"id":probe.id,"weight":w,"direction":probe.project(point,dir).to_array()})
            ).collect::<Vec<_>>();
            rows.push(json!({"sample":v,"local":volumes,"background":(1.-weights.iter().sum::<f32>()).max(0.)}));
        }
    }
    Ok(
        json!({"revision":rev,"probes":probes,"rows":rows,"profile":profile,"resolution":if probes.is_empty(){0}else{resolution},
        "maxActiveProbes":world::reflections::MAX_PROBES,"viewDimension":"cube-array",
        "captureRays":rays,"facesPerProbe":6,"textureBytes":rays.max(6)*8,"units":"world metres. Geometric weights before ray visibility, shading, screen-space reflections and exposure.",
        "unavailable":["Occlusion and measured radiance require a rendered frame. Missed rays return their weight to the background."]}),
    )
}
