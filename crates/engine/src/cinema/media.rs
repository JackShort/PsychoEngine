//! The display transform, scene-linear OpenEXR channels and PCM master.
//! All transforms consume the resolved shutter in linear space.
use super::*;
use glam::Vec3;
use std::io::Cursor;

#[path = "exr_header.rs"]
mod exr_header;

pub(crate) fn wav(pcm: &[[f32; 2]]) -> Result<Vec<u8>> {
    let len = u32::try_from(pcm.len() * 4)?;
    let mut bytes = Vec::with_capacity(44 + len as usize);
    bytes.extend(b"RIFF");
    bytes.extend((len + 36).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(48000u32.to_le_bytes());
    bytes.extend(192000u32.to_le_bytes());
    bytes.extend(4u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(len.to_le_bytes());
    for v in pcm.iter().flatten() {
        let n = (*v * 32768.).round().clamp(-32768., 32767.) as i16;
        bytes.extend(n.to_le_bytes());
    }
    Ok(bytes)
}
pub(crate) fn resample_stereo_wav(
    interleaved_f32: &[f32],
    source_rate: u32,
    target_frames: u64,
) -> Result<Vec<u8>> {
    ensure!(
        (8000..=192000).contains(&source_rate),
        "unsupported audio sample rate {source_rate}"
    );
    ensure!(
        target_frames > 0 && target_frames <= 48000 * 600,
        "invalid target audio sample count"
    );
    ensure!(
        interleaved_f32.len() % 2 == 0,
        "interleaved stereo audio must have even sample count"
    );
    let src_frames = interleaved_f32.len() / 2;
    let out_len = usize::try_from(target_frames)?;
    let mut pcm = vec![[0.0f32; 2]; out_len];
    if src_frames > 0 {
        if source_rate == 48000 {
            for (dst, pair) in pcm.iter_mut().zip(interleaved_f32.chunks_exact(2)) {
                ensure!(
                    pair[0].is_finite() && pair[1].is_finite(),
                    "non-finite audio sample"
                );
                *dst = [pair[0], pair[1]];
            }
        } else {
            let ratio = source_rate as f64 / 48000.0;
            let last = src_frames - 1;
            for (i, dst) in pcm.iter_mut().enumerate() {
                let pos = i as f64 * ratio;
                let idx = pos.floor() as usize;
                if idx >= src_frames {
                    break;
                }
                let next = (idx + 1).min(last);
                let frac = (pos - idx as f64) as f32;
                let a = [interleaved_f32[idx * 2], interleaved_f32[idx * 2 + 1]];
                let b = [interleaved_f32[next * 2], interleaved_f32[next * 2 + 1]];
                ensure!(
                    a[0].is_finite() && a[1].is_finite() && b[0].is_finite() && b[1].is_finite(),
                    "non-finite audio sample"
                );
                *dst = [a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac];
            }
        }
    }
    wav(&pcm)
}
pub(crate) fn validate_wav(bytes: &[u8], samples: u64) -> Result<()> {
    ensure!(
        bytes.len() as u64 == 44 + samples * 4,
        "wrong PCM sample count"
    );
    let expected = wav(&[])?;
    ensure!(
        bytes[..4] == expected[..4]
            && bytes[8..40] == expected[8..40]
            && u32::from_le_bytes(bytes[4..8].try_into()?) as u64 == 36 + samples * 4
            && u32::from_le_bytes(bytes[40..44].try_into()?) as u64 == samples * 4,
        "bad 48 kHz stereo PCM WAV header"
    );
    Ok(())
}
pub(super) fn png_bytes(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut data, width, height);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_color(png::ColorType::Rgb);
        enc.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header()?;
        writer.write_image_data(rgb)?;
        writer.finish()?;
    }
    Ok(data)
}

use world::grading::{Grade,Transform,srgb,luma};

/// A dissolve integrates the scene in linear space first. Blend the two
/// display transforms in display-linear space before the sRGB transfer.
#[derive(Clone,Copy)]
pub(super) struct Look{
    exposure: f32,
    grade: Grade,
    base: Transform,
    other: Option<(Transform,f32)>,
}
impl Look {
    pub fn from_sample(sample:&Value)->Result<Self>{
        let views=sample["views"].as_array().context("missing frame views")?;
        ensure!((1..=2).contains(&views.len()),"expected one or two views");
        let mut grades=[Grade::default();2];
        let mut exposure=0.;
        let mut sum=0.;
        let mut mix=0.;
        for (i,view) in views.iter().enumerate(){
            let camera=&view["camera"];
            let weight=view["weight"].as_f64().context("missing view weight")?;
            let level=camera["exposure"].as_f64().context("missing exposure")?;
            ensure!((0.0..=1.0).contains(&weight)&&(0.001..=64.).contains(&level),"invalid view");
            exposure+=weight*level;
            sum+=weight;
            mix=weight as f32;
            if let Some(grade)=camera.get("grade"){
                grades[i]=serde_json::from_value(grade.clone())?;
                grades[i].validate().map_err(anyhow::Error::msg)?;
            }
        }
        ensure!((sum-1.0).abs()<1e-6,"incomplete view weights");
        let [a,b]=grades;
        let other=if views.len()==2 && a!=b{Some((b.compile(),mix))}else{None};
        let grade=if other.is_some(){
            a.blend(Grade{curve:a.curve,..b},mix)
        }else{a};
        Ok(Self{exposure:exposure as f32,grade,base:a.compile(),other})
    }
    fn apply(self,hdr:Vec3,radius:f32)->Vec3{
        let first=self.base.apply(hdr,self.exposure,radius);
        match self.other {
            None=>first,
            Some((next,w))=>first.lerp(next.apply(hdr,self.exposure,radius),w),
        }
    }
}
fn color(data: &[[f32; 4]], i: usize) -> Vec3 {
    Vec3::from_slice(&data[i][..3])
}
/// Bloom is filtered once across readback stripes. The view curve and
/// color grade match those of the WebGPU player.
pub(super) fn display(
    width: u32,
    height: u32,
    data: &[[f32; 4]],
    look: Look,
    interface: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    ensure!(w * h == data.len(), "unexpected linear image extent");
    let bx = w.div_ceil(4);
    let by = h.div_ceil(4);
    let mut glow = vec![Vec3::ZERO; bx * by];
    for y in 0..h {
        for x in 0..w {
            let rgb = color(data, x + y * w);
            glow[x / 4 + y / 4 * bx] += rgb * ((luma(rgb) - look.grade.bloom_threshold) * 0.883).clamp(0., 1.) / 16.;
        }
    }
    let mut tmp = glow.clone();
    for axis in [0, 1] {
        for y in 0..by {
            for x in 0..bx {
                let mut c = Vec3::ZERO;
                let mut sum = 0.;
                for k in -5isize..=5 {
                    let i = if axis == 0 {
                        x.saturating_add_signed(k).min(bx - 1)
                    } else {
                        x
                    };
                    let j = if axis == 1 {
                        y.saturating_add_signed(k).min(by - 1)
                    } else {
                        y
                    };
                    let weight = (6 - k.abs()) as f32;
                    c += glow[i + j * bx] * weight;
                    sum += weight;
                }
                tmp[x + y * bx] = c / sum;
            }
        }
        std::mem::swap(&mut glow, &mut tmp);
    }
    let mut output = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        let v = ((y as f32 + 0.5) * 0.25 - 0.5).max(0.);
        let j = v as usize;
        let n = (j + 1).min(by - 1);
        let dy = (y as f32 + 0.5) / h as f32 - 0.5;
        for x in 0..w {
            let u = ((x as f32 + 0.5) * 0.25 - 0.5).max(0.);
            let i = u as usize;
            let k = (i + 1).min(bx - 1);
            let bloom = glow[i + j * bx].lerp(glow[k + j * bx], u.fract()).lerp(
                glow[i + n * bx].lerp(glow[k + n * bx], u.fract()),
                v.fract(),
            );
            let idx = x + y * w;
            let c = color(data, idx);
            let avg = (color(data, idx - usize::from(x > 0))
                + color(data, idx + usize::from(x + 1 < w))
                + color(data, idx - usize::from(y > 0) * w)
                + color(data, idx + usize::from(y + 1 < h) * w))
                * 0.25;
            let limit = (c * 0.16).max(Vec3::splat(0.014));
            let hdr = c + ((c - avg) * look.grade.sharpen).clamp(-limit, limit) + bloom * look.grade.bloom;
            let dx = (x as f32 + 0.5) / w as f32 - 0.5;
            let radius = dx * dx + dy * dy;
            let grade=look.apply(hdr,radius);
            let dither=(world::mix(idx as u32) as f32 / 4294967296. - 0.5)*look.grade.grain;
            output.extend(
                grade
                    .to_array()
                    .map(|v| (srgb(v) * 255. + dither).round() as u8),
            );
        }
    }
    if let Some(layer) = interface {
        crate::interface_layer::blend(&mut output, layer)?;
    }
    png_bytes(width, height, &output)
}

pub(super) fn exr_bytes(
    plan: &Plan,
    plane: &str,
    frame: u32,
    data: &[[f32; 4]],
    view: &Value,
) -> Result<Vec<u8>> {
    use exr::{
        meta::attribute::{AttributeValue, Chromaticities},
        prelude::*,
    };
    let mut attrs = LayerAttributes::named(plane);
    attrs.software_name = Some(Text::from("Engine WebGPU film"));
    let [p, q] = plan.sequence.fps;
    attrs.frames_per_second = Some((p as i32, q));
    let camera = &view["views"][0]["camera"];
    attrs.focus = camera["focusMeters"].as_f64().map(|v| v as f32);
    attrs.aperture = camera["aperture"].as_f64().map(|v| v as f32);
    attrs.exposure = camera["shutter"]
        .as_f64()
        .map(|v| (v * q as f64 / (360. * p as f64)) as f32);
    attrs
        .other
        .insert(Text::from("filmFrame"), AttributeValue::I32(frame as i32));
    attrs.other.insert(
        Text::from("displayExposure"),
        AttributeValue::F32(camera["exposure"].as_f64().unwrap_or(1.) as f32),
    );
    let mut channels = Vec::new();
    let mut half = |name: &str, index: usize| {
        channels.push(AnyChannel::new(
            name,
            FlatSamples::F16(
                data.iter()
                    .map(|v| f16::from_f32(v[index].clamp(-65504., 65504.)))
                    .collect(),
            ),
        ));
    };
    match plane {
        "objectId" | "materialId" => {
            let ids = data
                .iter()
                .map(|rgba| {
                    let byte = |i: usize| (rgba[i] * 255.).round().clamp(0., 255.) as u32;
                    byte(0) | (byte(1) << 8) | (byte(2) << 16)
                })
                .collect();
            channels.push(AnyChannel::new("ID", FlatSamples::U32(ids)));
        }
        "depth" => channels.push(AnyChannel::new(
            "Z",
            FlatSamples::F32(data.iter().map(|v| v[0]).collect()),
        )),
        "motion" => {
            half("X", 0);
            half("Y", 1);
        }
        "normal" => {
            half("X", 0);
            half("Y", 1);
            half("Z", 2);
        }
        _ => {
            half("R", 0);
            half("G", 1);
            half("B", 2);
            if plane == "beauty" {
                half("A", 3);
            }
        }
    }
    let s = &plan.settings;
    let layer = Layer::new(
        (s.width as usize, s.height as usize),
        attrs,
        Encoding::SMALL_LOSSLESS,
        AnyChannels::sort(channels.into_iter().collect()),
    );
    let mut image = Image::from_layer(layer);
    // Wavelet coding reduces disk pressure for UHD radiance without
    // quantizing samples. Direct lighting has lower ZIP residuals.
    if s.preset == "master" && matches!(plane, "beauty" | "indirect") {
        image.layer_data.encoding.compression = Compression::PIZ;
    }
    if !matches!(
        plane,
        "normal" | "depth" | "motion" | "objectId" | "materialId"
    ) {
        image.attributes.chromaticities = Some(Chromaticities {
            red: Vec2(0.64, 0.33),
            green: Vec2(0.3, 0.6),
            blue: Vec2(0.15, 0.06),
            white: Vec2(0.3127, 0.329),
        });
    }
    let mut out = Cursor::new(Vec::new());
    image.write().to_buffered(&mut out)?;
    let mut bytes = out.into_inner();
    exr_header::canonical(&mut bytes).map_err(anyhow::Error::msg)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn resample_stereo_wav_preserves_48k_and_resamples_44100() {
        let src48: Vec<f32> = (0..480)
            .flat_map(|i| {
                let s = (0.5 * (TAU * 1000.0 * i as f64 / 48000.0).sin()) as f32;
                [s, -s]
            })
            .collect();
        let wav48 = resample_stereo_wav(&src48, 48000, 480).unwrap();
        validate_wav(&wav48, 480).unwrap();
        let l1 = i16::from_le_bytes([wav48[44 + 48], wav48[45 + 48]]);
        let r1 = i16::from_le_bytes([wav48[46 + 48], wav48[47 + 48]]);
        assert_eq!(l1, -r1);
        assert!(l1.abs() > 10000);

        let src44: Vec<f32> = (0..4410)
            .flat_map(|i| {
                let s = (0.4 * (TAU * 440.0 * i as f64 / 44100.0).sin()) as f32;
                [s, s]
            })
            .collect();
        let wav44 = resample_stereo_wav(&src44, 44100, 4800).unwrap();
        validate_wav(&wav44, 4800).unwrap();
        let mut crossings = 0usize;
        let mut prev = 0i16;
        for frame in wav44[44..].chunks_exact(4) {
            let cur = i16::from_le_bytes([frame[0], frame[1]]);
            if prev <= 0 && cur > 0 {
                crossings += 1;
            }
            prev = cur;
        }
        assert!((42..=46).contains(&crossings), "expected ~44 cycles in 0.1s, got {crossings}");
        assert!(resample_stereo_wav(&[f32::NAN, 0.0], 48000, 1).is_err());
    }
}
