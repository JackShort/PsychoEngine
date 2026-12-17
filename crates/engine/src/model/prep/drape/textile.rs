//! Weave and facing are in garment UVs. Produce the ordinary PBR material
//! pyramid so every pass and profile can share the same sampler and LODs.
use super::*;
use world::shading::{Family, Shading};

fn bytes(color: &str) -> [f32; 3] {
    let rgb = art::to_rgb(color);
    [16, 8, 0].map(|n| ((rgb >> n) & 255) as f32)
}
fn byte(x: f32) -> u8 {
    x.round().clamp(0., 255.) as u8
}

pub(super) fn finish(spec: &Drape, source: &mut Source) -> Result<()> {
    let (rough, sheen, pile) = match spec.fabric {
        Fabric::Silk => (0.37, 0.94, 0.24),
        Fabric::Linen => (0.73, 0.63, 0.63),
        Fabric::Wool => (0.88, 0.95, 0.94),
        Fabric::Leather => (0.54, 0.18, 0.32),
    };
    let original = source.pieces[0].material.texture;
    let mat = &mut source.pieces[0].material;
    mat.shading = Some(Shading {
        family: Family::Fabric,
        weight: sheen,
        roughness: pile,
        ..Default::default()
    });
    mat.color = art::linear(art::to_rgb(&spec.color)).extend(1.).to_array();
    mat.roughness = rough;
    if original.is_some() && spec.trim.is_none() {
        mat.roughness = 1.;
        return Ok(());
    }
    if let Some(slot) = original {
        ensure!(
            material::parse(&source.maps[slot as usize])
                .map_err(anyhow::Error::msg)?
                .iter()
                .all(|t| t.flags & material::ALPHA == 0),
            "facing requires opaque cloth"
        );
    }
    let mut map = Vec::new();
    let base = bytes(&spec.color);
    let facing = spec
        .trim
        .as_ref()
        .map(|trim| (bytes(&trim.color), trim.width));
    for n in material::EDGES {
        let input = pixels::Maps::read(&source.maps, n)?;
        let count = (n * n) as usize;
        let mut rgb = Vec::with_capacity(3 * count);
        let mut orm = Vec::with_capacity(3 * count);
        let mut extra = Vec::with_capacity(2 * count);
        let mut sequence = art::Dice::new(98751);
        let seam = spec.width.max(spec.hem).max(spec.length) / n as f32;
        let detail = (n as f32 / 512.).sqrt();
        for j in 0..n {
            let v = (j as f32 + 0.5) / n as f32;
            let span = spec.width + (spec.hem - spec.width) * v * (1.27 - 0.27 * v);
            for i in 0..n {
                let u = (i as f32 + 0.5) / n as f32;
                let (albedo, response) = input.sample(original, Vec2::new(u, v));
                let grain = sequence.f(-1., 1.) * detail;
                let warp = ((i as i32 % 4) / 2 * 2 - 1) as f32;
                let weft = ((j as i32 % 4) / 2 * 2 - 1) as f32;
                let mut bump = [response[0] as f32, response[1] as f32];
                let mut r = response[2] as f32;
                let mut metal = response[3] as f32;
                let mut shade = 1.;
                if original.is_none() {
                    // Adjacent threads pass alternately over and under.
                    let relief = pile * detail * 10.;
                    bump[0] += relief * (weft * warp + 0.93 * grain);
                    bump[1] += relief * (-weft * warp + sequence.f(-1., 1.));
                    shade = 0.975 + 0.061 * grain + 0.024 * weft * warp * detail;
                    r = 255. * rough + 10. * grain;
                    metal = 0.;
                }
                let mut color =
                    std::array::from_fn::<_, 3, _>(|k| base[k] * albedo[k] as f32 * (shade / 255.));
                if let Some((trim, width)) = facing {
                    // A raised facing, narrow inset welt and alternating
                    // stitches. Width and stitch pitch are specified in m.
                    let x = span * u.min(1. - u);
                    let y = (1. - v) * spec.length;
                    let edge = x.min(y);
                    let pitch = if x < y { v * spec.length } else { u * span };
                    let line = |offset: f32, half: f32| {
                        1. - art::landscape::smooth(
                            half - seam * 0.5,
                            half + seam * 0.5,
                            (edge - offset).abs(),
                        )
                    };
                    let band = line(width * 0.34, width * 0.24);
                    let welt = line(width * 0.81, width * 0.049);
                    let stitch = line(width * 0.30, width * 0.052)
                        * (0.5 + 0.5 * (pitch * art::TAU / 0.014).cos())
                        * detail;
                    let w = band.max(welt);
                    let ridge = if edge < width {
                        (edge * art::TAU / width).sin() * w
                    } else {
                        0.
                    };
                    let thread = 0.88 + 0.07 * grain + 0.21 * stitch + 0.07 * ridge;
                    for k in 0..3 {
                        color[k] += (trim[k] * thread - color[k]) * w;
                    }
                    let normal = if x < y { 0 } else { 1 };
                    bump[normal] += ridge * 21. * if normal == 0 && u < 0.5 { -1. } else { 1. };
                    r += w * (135. - r - 39. * stitch);
                    metal += w * (44. - metal);
                }
                rgb.extend(color.map(byte));
                orm.extend([byte(bump[0]), byte(bump[1]), byte(r)]);
                extra.extend([255, byte(metal)]);
            }
        }
        map.extend(surfaces::encode(
            n,
            0,
            material::MODEL | material::FABRIC,
            &rgb,
            &orm,
            &extra,
        )?);
    }
    source.maps.clear();
    let slot = source.texture(map)?;
    let mat = &mut source.pieces[0].material;
    mat.color = [1.; 4];
    mat.texture = Some(slot);
    mat.average = pixels::Maps::read(&source.maps, 64)?.average(slot);
    mat.roughness = 1.;
    mat.metallic = 1.;
    Ok(())
}
