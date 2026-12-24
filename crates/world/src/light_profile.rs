//! Light profiles: a spot's distribution, read from an IES photometric file
//! or projected from an image. Both cook at import to one square raster that
//! the renderer samples for every lit pixel. A photometric raster is a
//! latitude-longitude map of intensity about the beam: the horizontal angle
//! across, the vertical angle from the beam axis down. A projected raster
//! fills the square that bounds the spot's cone, seen from the light.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use crate::Result;

/// Texels along each side of a cooked profile.
pub const SIZE: usize = 128;
/// Profiles one project can use at once: layers of one texture array.
pub const MAX_PROFILES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mapping {
    Photometric,
    Projected,
}
impl Mapping {
    pub fn name(self) -> &'static str {
        match self {
            Mapping::Photometric => "photometric",
            Mapping::Projected => "projected",
        }
    }
}

/// Type C photometry from an IESNA LM-63 file. Vertical angles run from the
/// beam axis (nadir for a downlight), horizontal angles about it, starting
/// from the luminaire's C0 plane and counterclockwise seen from above.
#[derive(Clone, Debug, PartialEq)]
pub struct Ies {
    pub vertical: Vec<f32>,
    pub horizontal: Vec<f32>,
    /// Candela with the file's multiplier applied, one row of vertical
    /// angles per horizontal angle.
    pub candela: Vec<f32>,
}

fn number(token: &str) -> Result<f32> {
    let v: f32 = token.parse().map_err(|_| format!("IES: expected a number, found {token:?}"))?;
    if v.is_finite() { Ok(v) } else { Err("IES: numbers must be finite".into()) }
}

/// Read an LM-63-1995 or LM-63-2002 file, or an earlier one without the
/// header line. Only type C photometry is supported. `TILT=INCLUDE` data are
/// skipped; a tilt file named elsewhere is refused.
pub fn parse_ies(text: &str) -> Result<Ies> {
    if text.len() > 4 << 20 {
        return Err("IES: file exceeds 4 MiB".into());
    }
    let mut lines = text.lines();
    let tilt = loop {
        let Some(line) = lines.next() else { return Err("IES: no TILT= line".into()) };
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("TILT=") {
            break rest.trim().to_ascii_uppercase();
        }
    };
    let rest: Vec<&str> = lines.flat_map(|l| l.split(|c: char| c.is_whitespace() || c == ',')).filter(|t| !t.is_empty()).collect();
    let mut at = 0usize;
    let mut next = || -> Result<f32> {
        let t = rest.get(at).ok_or("IES: the file ends early")?;
        at += 1;
        number(t)
    };
    match tilt.as_str() {
        "NONE" => {}
        "INCLUDE" => {
            let _geometry = next()?;
            let pairs = next()?;
            if !(0. ..=1000.).contains(&pairs) || pairs.fract() != 0. {
                return Err("IES: invalid tilt table".into());
            }
            for _ in 0..2 * pairs as usize {
                next()?;
            }
        }
        _ => return Err("IES: tilt data in another file is not supported".into()),
    }
    let _lamps = next()?;
    let _lumens = next()?;
    let multiplier = next()?;
    let nv = next()?;
    let nh = next()?;
    let kind = next()?;
    for _ in 0..4 {
        next()?; // units, width, length, height
    }
    for _ in 0..3 {
        next()?; // ballast factor, ballast-lamp factor, input watts
    }
    if kind != 1. {
        return Err("IES: only type C photometry is supported".into());
    }
    let count = |n: f32| (n.fract() == 0. && (1. ..=1024.).contains(&n)).then_some(n as usize);
    let (Some(nv), Some(nh)) = (count(nv), count(nh)) else { return Err("IES: 1 to 1024 vertical and horizontal angles".into()) };
    if !(multiplier > 0.) {
        return Err("IES: the candela multiplier must be positive".into());
    }
    let vertical = (0..nv).map(|_| next()).collect::<Result<Vec<_>>>()?;
    let horizontal = (0..nh).map(|_| next()).collect::<Result<Vec<_>>>()?;
    let candela = (0..nv * nh).map(|_| next().map(|c| c.max(0.) * multiplier)).collect::<Result<Vec<_>>>()?;
    let ascending = |a: &[f32], hi: f32| a.windows(2).all(|w| w[0] < w[1]) && a.iter().all(|&x| (0. ..=hi).contains(&x));
    if !ascending(&vertical, 180.) {
        return Err("IES: vertical angles must ascend within 0–180°".into());
    }
    if !ascending(&horizontal, 360.) || !matches!((horizontal[0], horizontal[nh - 1]), (0., 0.) | (0., 90.) | (0., 180.) | (0., 360.) | (90., 270.)) {
        return Err("IES: horizontal angles must cover 0, 0–90, 0–180, 0–360 or 90–270°".into());
    }
    if candela.iter().all(|&c| c <= 0.) {
        return Err("IES: the file emits no light".into());
    }
    Ok(Ies { vertical, horizontal, candela })
}

/// Index below `x` in ascending `a`, and the weight towards the next.
fn bracket(a: &[f32], x: f32) -> (usize, usize, f32) {
    if a.len() == 1 || x <= a[0] {
        return (0, 0, 0.);
    }
    let n = a.len() - 1;
    if x >= a[n] {
        return (n, n, 0.);
    }
    let i = a.partition_point(|&v| v <= x) - 1;
    (i, i + 1, (x - a[i]) / (a[i + 1] - a[i]))
}

impl Ies {
    /// The horizontal angle the file holds for `phi`, by its symmetry.
    fn fold(&self, phi: f32) -> f32 {
        let h = &self.horizontal;
        let p = phi.rem_euclid(360.);
        match (h[0], h[h.len() - 1]) {
            (_, 0.) => 0.,
            (0., 90.) => {
                let q = if p > 180. { 360. - p } else { p };
                if q > 90. { 180. - q } else { q }
            }
            (0., 180.) => if p > 180. { 360. - p } else { p },
            (90., 270.) => if (90. ..=270.).contains(&p) { p } else { (180. - p).rem_euclid(360.) },
            _ => p,
        }
    }
    /// Candela towards `theta` degrees from the axis and `phi` degrees about
    /// it, interpolated linearly. Zero beyond the measured vertical range.
    pub fn intensity(&self, theta: f32, phi: f32) -> f32 {
        let v = &self.vertical;
        if theta < v[0] - 1e-4 || theta > v[v.len() - 1] + 1e-4 {
            return 0.;
        }
        let (v0, v1, tv) = bracket(v, theta);
        let (h0, h1, th) = bracket(&self.horizontal, self.fold(phi));
        let at = |h: usize, i: usize| self.candela[h * v.len() + i];
        let row = |h: usize| at(h, v0) + (at(h, v1) - at(h, v0)) * tv;
        row(h0) + (row(h1) - row(h0)) * th
    }
    /// The luminaire's flux in lumens: intensity integrated over the sphere.
    pub fn lumens(&self) -> f32 {
        let (n, m) = (720, 360);
        let mut total = 0f64;
        for j in 0..m {
            let theta = (j as f64 + 0.5) * 180. / m as f64;
            let ring = theta.to_radians().sin() * (std::f64::consts::PI / m as f64) * (std::f64::consts::TAU / n as f64);
            for i in 0..n {
                total += self.intensity(theta as f32, (i as f32 + 0.5) * 360. / n as f32) as f64 * ring;
            }
        }
        total as f32
    }
}

/// A cooked profile. `texels` holds sRGB-encoded rows of `SIZE` texels,
/// one or three channels each.
#[derive(Clone, Debug, PartialEq)]
pub struct Raster {
    pub mapping: Mapping,
    pub channels: usize,
    pub texels: Vec<u8>,
    /// Photometric: the raster's values, peak 1, integrated over the sphere
    /// in steradians. The renderer scales the light by 4π over this so the
    /// profile sends the light's lumens. Zero for a projected profile.
    pub solid_angle: f32,
    /// Photometric: the file's largest intensity and its flux.
    pub peak_candela: f32,
    pub lumens: f32,
}

pub fn to_srgb(x: f32) -> u8 {
    let x = x.clamp(0., 1.);
    let s = if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1. / 2.4) - 0.055 };
    (s * 255. + 0.5) as u8
}
pub fn from_srgb(v: u8) -> f32 {
    let s = v as f32 / 255.;
    if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
}
/// Vertical angle in degrees at the centre of photometric row `j`, and the
/// horizontal angle at the centre of column `i`.
pub fn angles(i: usize, j: usize) -> (f32, f32) {
    ((j as f32 + 0.5) * 180. / SIZE as f32, (i as f32 + 0.5) * 360. / SIZE as f32)
}

/// Sample the photometry at every texel centre, peak 1.
pub fn photometric(ies: &Ies) -> Raster {
    let peak = ies.candela.iter().cloned().fold(0., f32::max);
    let mut texels = Vec::with_capacity(SIZE * SIZE);
    let mut solid = 0f64;
    let cell = (std::f64::consts::PI / SIZE as f64) * (std::f64::consts::TAU / SIZE as f64);
    for j in 0..SIZE {
        for i in 0..SIZE {
            let (theta, phi) = angles(i, j);
            let value = ies.intensity(theta, phi) / peak;
            let code = to_srgb(value);
            solid += from_srgb(code) as f64 * (theta as f64).to_radians().sin() * cell;
            texels.push(code);
        }
    }
    Raster { mapping: Mapping::Photometric, channels: 1, texels, solid_angle: solid as f32, peak_candela: peak, lumens: ies.lumens() }
}

/// Resample an sRGB image of `width` × `height` RGBA pixels to the profile's
/// square by averaging linear light, one channel when it has no colour.
pub fn projected(rgba: &[u8], width: usize, height: usize) -> Result<Raster> {
    if width == 0 || height == 0 || width > 8192 || height > 8192 || rgba.len() != width * height * 4 {
        return Err("a projected profile needs an image of 1 to 8192 pixels a side".into());
    }
    let mut linear = vec![[0f32; 3]; SIZE * SIZE];
    for (j, row) in linear.chunks_mut(SIZE).enumerate() {
        let (y0, y1) = (j * height / SIZE, ((j + 1) * height).div_ceil(SIZE).max(j * height / SIZE + 1));
        for (i, out) in row.iter_mut().enumerate() {
            let (x0, x1) = (i * width / SIZE, ((i + 1) * width).div_ceil(SIZE).max(i * width / SIZE + 1));
            let mut sum = [0f32; 3];
            for y in y0..y1.min(height) {
                for x in x0..x1.min(width) {
                    let p = &rgba[(y * width + x) * 4..][..4];
                    let alpha = p[3] as f32 / 255.;
                    for c in 0..3 {
                        sum[c] += from_srgb(p[c]) * alpha;
                    }
                }
            }
            let n = ((y1.min(height) - y0) * (x1.min(width) - x0)) as f32;
            *out = sum.map(|s| s / n);
        }
    }
    let grey = linear.iter().all(|c| (c[0] - c[1]).abs() < 1e-3 && (c[1] - c[2]).abs() < 1e-3);
    let channels = if grey { 1 } else { 3 };
    let texels = linear.iter().flat_map(|c| c[..channels].iter().map(|&v| to_srgb(v)).collect::<Vec<_>>()).collect();
    Ok(Raster { mapping: Mapping::Projected, channels, texels, solid_angle: 0., peak_candela: 0., lumens: 0. })
}

impl Raster {
    /// Asset settings member `profile`, kept with the project so the
    /// renderer needs no separate download.
    pub fn settings(&self) -> Value {
        json!({"mapping":self.mapping.name(),"size":SIZE,"channels":self.channels,"solidAngle":self.solid_angle,
            "peakCandela":self.peak_candela,"lumens":self.lumens,"data":STANDARD.encode(&self.texels)})
    }
    pub fn from_settings(v: &Value) -> Result<Self> {
        let mapping = match v["mapping"].as_str() {
            Some("photometric") => Mapping::Photometric,
            Some("projected") => Mapping::Projected,
            _ => return Err("profile mapping must be photometric or projected".into()),
        };
        let channels = v["channels"].as_u64().unwrap_or(0) as usize;
        let texels = STANDARD.decode(v["data"].as_str().unwrap_or("")).map_err(|_| "profile data must be base64")?;
        let solid_angle = v["solidAngle"].as_f64().unwrap_or(0.) as f32;
        if v["size"].as_u64() != Some(SIZE as u64) || !matches!(channels, 1 | 3) || texels.len() != SIZE * SIZE * channels {
            return Err(format!("profile data must be {SIZE} × {SIZE} texels of one or three channels").into());
        }
        if mapping == Mapping::Photometric && !(solid_angle > 0. && solid_angle <= 4. * std::f32::consts::PI + 0.01) {
            return Err("a photometric profile needs a solid angle in (0, 4π]".into());
        }
        let num = |k: &str| v[k].as_f64().unwrap_or(0.) as f32;
        Ok(Self { mapping, channels, texels, solid_angle, peak_candela: num("peakCandela"), lumens: num("lumens") })
    }
    /// Linear value of texel (`i`, `j`), first channel.
    pub fn value(&self, i: usize, j: usize) -> f32 {
        from_srgb(self.texels[(j * SIZE + i) * self.channels])
    }
    /// RGBA8 sRGB rows at `edge` texels a side, averaging linear light.
    pub fn rgba(&self, edge: usize) -> Vec<u8> {
        let step = (SIZE / edge.clamp(1, SIZE)).max(1);
        let edge = SIZE / step;
        let mut out = Vec::with_capacity(edge * edge * 4);
        for j in 0..edge {
            for i in 0..edge {
                let mut sum = [0f32; 3];
                for y in j * step..(j + 1) * step {
                    for x in i * step..(i + 1) * step {
                        let at = (y * SIZE + x) * self.channels;
                        for (c, s) in sum.iter_mut().enumerate() {
                            *s += from_srgb(self.texels[at + c.min(self.channels - 1)]);
                        }
                    }
                }
                out.extend(sum.map(|s| to_srgb(s / (step * step) as f32)));
                out.push(255);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A file in the LM-63-2002 layout: 0–90° vertical, 0–180° horizontal,
    /// brighter towards C90 than C0, with a tilt table to skip.
    pub const BATWING: &str = "IESNA:LM-63-2002\n[TEST] fixture\n[MANUFAC] engine\nTILT=INCLUDE\n1\n2\n0 90\n1 1\n\
1 1000 2 4 3 1 2 0.5 1.2 0.1\n1.0 1.0 40\n0 30 60 90\n0 90 180\n\
100 120 60 0\n100 200 150 0\n100 120 60 0\n";

    #[test]
    fn reads_type_c_files_and_unfolds_their_symmetry() {
        let ies = parse_ies(BATWING).unwrap();
        assert_eq!((ies.vertical.len(), ies.horizontal.len()), (4, 3));
        // The multiplier of 2 applies to every value.
        assert_eq!(ies.intensity(0., 0.), 200.);
        assert_eq!(ies.intensity(30., 90.), 400.);
        // Bilateral: 270° mirrors 90°, 200° mirrors 160°.
        assert_eq!(ies.intensity(30., 270.), 400.);
        assert!((ies.intensity(30., 200.) - ies.intensity(30., 160.)).abs() < 1e-3);
        // Linear between angles, and nothing beyond 90° from the axis.
        assert!((ies.intensity(45., 90.) - 350.).abs() < 1e-3);
        assert!((ies.intensity(30., 45.) - 320.).abs() < 1e-3);
        assert_eq!(ies.intensity(120., 0.), 0.);
        // Rotational symmetry needs one horizontal angle.
        let round = parse_ies("TILT=NONE\n1 -1 1 3 1 1 2 0 0 0\n1 1 10\n0 45 90\n0\n50 25 0\n").unwrap();
        assert_eq!(round.intensity(45., 123.), 25.);
        for bad in ["TILT=lamp.tlt\n", "TILT=NONE\n1 -1 1 3 1 2 2 0 0 0\n1 1 10\n0 45 90\n0\n50 25 0\n", "TILT=NONE\n1 -1 1 3 1 1 2 0 0 0\n1 1 10\n0 90 45\n0\n50 25 0\n",
            "TILT=NONE\n1 -1 1 3 2 1 2 0 0 0\n1 1 10\n0 45 90\n0 45\n50 25 0 50 25 0\n", "TILT=NONE\n1 -1 1 3 1 1 2 0 0 0\n1 1 10\n0 45 90\n0\n50 25\n"] {
            assert!(parse_ies(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn a_photometric_raster_keeps_the_distribution_and_its_flux() {
        let ies = parse_ies(BATWING).unwrap();
        let r = photometric(&ies);
        assert_eq!((r.peak_candela, r.texels.len()), (400., SIZE * SIZE));
        // Every texel holds the file's intensity at its centre to the
        // nearest 8-bit sRGB step: within 1.5 percent above a tenth of the
        // peak, where a step is 2.3 percent.
        for j in 0..SIZE {
            for i in 0..SIZE {
                let (theta, phi) = angles(i, j);
                let want = ies.intensity(theta, phi) / 400.;
                assert_eq!(r.texels[j * SIZE + i], to_srgb(want), "{theta} {phi}");
                assert!(want < 0.1 || (r.value(i, j) / want - 1.).abs() < 0.015, "{theta} {phi}");
            }
        }
        // 4π over the raster's solid angle turns its peak back into candela:
        // the peak over the file's flux, per lumen.
        let per_lumen = 1. / r.solid_angle;
        assert!((per_lumen - r.peak_candela / r.lumens).abs() < 0.01 * per_lumen, "{per_lumen} {}", r.peak_candela / r.lumens);
        let back = Raster::from_settings(&r.settings()).unwrap();
        assert_eq!(back, r);
    }
    #[test]
    fn a_profile_needs_a_spot_and_an_imported_profile_asset() {
        let mut p = crate::fixtures::example();
        let raster = photometric(&parse_ies(BATWING).unwrap());
        p.assets.insert("batwing".into(), crate::Asset { digest: "0".repeat(64), format: "profile".into(), source: String::new(), license: "test".into(),
            author: "test".into(), distribute: false, bytes: 1, settings: json!({"profile": raster.settings()}) });
        p.assets.insert("mesh".into(), crate::Asset { format: "glb".into(), ..p.assets["batwing"].clone() });
        let entity = p.scene.entities.iter().position(|e| e.components.light.is_some()).unwrap_or_else(|| {
            let mut e = p.scene.entities[0].clone();
            e.id = "lamp".into();
            p.scene.entities.push(e);
            p.scene.entities.len() - 1
        });
        let issues = |p: &crate::Project| p.issues().into_iter().filter(|i| i.rule == "light.profile").count();
        let mut set = |light: Value| p.scene.entities[entity].components.light = Some(serde_json::from_value(light).unwrap());
        let spot = json!({"inner": 10, "outer": 40, "direction": [0, -1, 0]});
        set(json!({"color": "#ffffff", "lumens": 800, "radius": 8, "spot": spot, "profile": {"asset": "batwing", "roll": 15}}));
        assert_eq!(issues(&p), 0);
        for light in [json!({"color": "#ffffff", "lumens": 800, "radius": 8, "profile": {"asset": "batwing"}}),
            json!({"color": "#ffffff", "lumens": 800, "radius": 8, "spot": spot, "profile": {"asset": "mesh"}}),
            json!({"color": "#ffffff", "lumens": 800, "radius": 8, "spot": spot, "profile": {"asset": "missing"}}),
            json!({"color": "#ffffff", "lumens": 800, "radius": 8, "spot": spot, "profile": {"asset": "batwing", "roll": 400}})] {
            let mut q = p.clone();
            q.scene.entities[entity].components.light = Some(serde_json::from_value(light.clone()).unwrap());
            assert_eq!(issues(&q), 1, "{light}");
        }
        // Gameplay state never carries the profile, so replays keep their hashes.
        assert!(p.scene.entities[entity].components.light.as_ref().unwrap().runtime().profile.is_none());
    }
    #[test]
    fn a_projected_raster_averages_the_image_into_its_square() {
        // A 256-pixel checker of 4 × 4 squares, white and black.
        let n = 256;
        let rgba: Vec<u8> = (0..n * n).flat_map(|k| { let (x, y) = (k % n, k / n); let w = if (x / 64 + y / 64) % 2 == 0 { 255 } else { 0 }; [w, w, w, 255] }).collect();
        let r = projected(&rgba, n, n).unwrap();
        assert_eq!((r.channels, r.mapping), (1, Mapping::Projected));
        assert_eq!((r.value(5, 5), r.value(40, 5), r.value(40, 40)), (1., 0., 1.));
        let tinted: Vec<u8> = (0..16).flat_map(|_| [255, 0, 0, 255]).collect();
        let red = projected(&tinted, 4, 4).unwrap();
        assert_eq!((red.channels, red.texels[0], red.texels[1]), (3, 255, 0));
        assert_eq!(red.rgba(64)[..4], [255, 0, 0, 255]);
        assert!(projected(&rgba, n, n + 1).is_err());
        assert_eq!(MAX_PROFILES, 256);
    }
}
