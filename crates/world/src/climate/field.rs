//! Versioned trilinear climate inputs from a single approved publisher.
//! A packet is checked before guest effects can reach the tick ledger.
use super::Weather;
use crate::Result;
use glam::{Vec3, Vec4};
use serde::{Deserialize, Serialize};

mod receiver;
pub use receiver::Receiver;

#[derive(Debug, Default, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct FieldHeader {
    pub version: u32,
    pub size: [u32; 3],
    pub min: [f32; 3],
    pub mask: u32,
    pub max: [f32; 3],
    pub fade: f32,
}

#[derive(Debug, Default, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct FieldCell {
    pub density: f32,
    pub extinction: f32,
    pub wind: f32,
    pub clouds: f32,
    pub rain: f32,
    pub snow: f32,
    pub direct: f32,
    pub ambient: f32,
}

pub const VERSION: u32 = 1;
pub const GRANT: &str = "atmosphere.write";
pub const LIMIT: usize = 256;
pub const HEADER: usize = 48;
pub const CELL: usize = 32;
pub const MAX_BYTES: usize = HEADER + CELL * LIMIT;
const _: () = assert!(size_of::<FieldCell>() == CELL && size_of::<FieldHeader>() == HEADER);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Provider {
    pub version: u32,
    pub channel: String,
}

#[derive(Clone, Copy, Debug)]
pub struct Field<'a> {
    header: FieldHeader,
    cells: &'a [u8],
}
fn members(c: FieldCell) -> [f32; 8] {
    [
        c.density,
        c.extinction,
        c.wind,
        c.clouds,
        c.rain,
        c.snow,
        c.direct,
        c.ambient,
    ]
}
#[derive(Clone, Copy, Debug)]
pub struct Binding<'a> {
    pub owner: &'a str,
    pub channel: &'a str,
    pub tick: Option<u32>,
    pub field: Option<Field<'a>>,
}
impl Binding<'_> {
    pub fn report(&self) -> serde_json::Value {
        let mut report = serde_json::json!({"owner":self.owner,"channel":self.channel,
            "tick":self.tick,"version":VERSION,"active":self.field.is_some()});
        if let Some(f) = self.field {
            let h = f.header;
            report["grid"] = serde_json::json!({"min":h.min,"max":h.max,"fade":h.fade,
                "size":h.size,"mask":h.mask,"bytes":HEADER+f.cells.len()});
        }
        report
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub weight: f32,
    pub density: f32,
    pub extinction: f32,
    pub wind: f32,
    pub clouds: f32,
    pub rain: f32,
    pub snow: f32,
    pub direct: f32,
    pub ambient: f32,
}
impl Sample {
    pub fn scripted(w: &Weather) -> Self {
        Self {
            weight: 0.,
            density: 1.,
            extinction: 0.,
            wind: w.wind,
            clouds: w.clouds,
            rain: w.rain,
            snow: w.snow,
            direct: 1.,
            ambient: 1.,
        }
    }
    pub fn apply(&self, w: &mut Weather) {
        w.clouds = self.clouds;
        w.wind = self.wind;
        w.rain = self.rain;
        w.snow = self.snow;
    }
}

impl<'a> Field<'a> {
    pub fn header(&self) -> FieldHeader {
        self.header
    }
    fn check_header(bytes: &'a [u8]) -> Result<Option<Self>> {
        if bytes.is_empty() {
            return Ok(None);
        }
        let h: FieldHeader = bytemuck::pod_read_unaligned(
            bytes
                .get(..HEADER)
                .ok_or("weather field header requires 48 bytes")?,
        );
        if h.version != VERSION || !(1..=255).contains(&h.mask) {
            return Err("weather field expects version 1 and nonzero mask up to 255".into());
        }
        if !h.size.iter().all(|n| (1..=8).contains(n)) {
            return Err("weather field needs 1–8 samples per axis".into());
        }
        let count = h.size.iter().product::<u32>() as usize;
        if count > LIMIT || bytes.len() != HEADER + count * CELL {
            return Err("weather field requires 48 + 32*N bytes, at most 256 cells".into());
        }
        let span = (Vec3::from_array(h.max) - Vec3::from_array(h.min)).min_element();
        if !h.min.iter().chain(&h.max).all(|v| v.abs() <= 100000.)
            || span < 0.01
            || !(0.0..=0.5 * span).contains(&h.fade)
        {
            return Err(
                "weather field needs ordered finite bounds and a valid interior fade".into(),
            );
        }
        Ok(Some(Self {
            header: h,
            cells: &bytes[HEADER..],
        }))
    }
    pub fn decode(bytes: &'a [u8]) -> Result<Option<Self>> {
        let Some(field) = Self::check_header(bytes)? else {
            return Ok(None);
        };
        for (i, chunk) in field.cells.chunks_exact(CELL).enumerate() {
            let c: FieldCell = bytemuck::pod_read_unaligned(chunk);
            for (n, (v, (name, min, max))) in members(c)
                .into_iter()
                .zip([
                    ("density", 0., 4.),
                    ("extinction", 0., 1.),
                    ("wind", -10., 10.),
                    ("clouds", 0., 1.),
                    ("rain", 0., 1.),
                    ("snow", 0., 1.),
                    ("direct", 0., 4.),
                    ("ambient", 0., 4.),
                ])
                .enumerate()
            {
                if !(min..=max).contains(&v) {
                    return Err(format!(
                        "weather field cell {i} lane {n} ({name}) outside {min}..{max}"
                    ));
                }
            }
        }
        Ok(Some(field))
    }
    fn load(&self, x: u32, y: u32, z: u32) -> (Vec4, Vec4) {
        let [w, h, _] = self.header.size;
        let start = CELL * ((z * h + y) * w + x) as usize;
        let c: FieldCell = bytemuck::pod_read_unaligned(&self.cells[start..start + CELL]);
        (
            Vec4::new(c.density, c.extinction, c.wind, c.clouds),
            Vec4::new(c.rain, c.snow, c.direct, c.ambient),
        )
    }
    pub fn sample(&self, p: Vec3, w: &Weather) -> Sample {
        let mut value = Sample::scripted(w);
        let h = self.header;
        let lo = Vec3::from_array(h.min);
        let hi = Vec3::from_array(h.max);
        let distance = (p - lo).min(hi - p).min_element();
        if distance < 0. || !p.is_finite() {
            return value;
        }
        let t = if h.fade > 0. {
            (distance / h.fade).min(1.)
        } else {
            1.
        };
        let fade = t * t * (3. - 2. * t);
        let n = glam::UVec3::from_array(h.size) - glam::UVec3::ONE;
        let grid = ((p - lo) / (hi - lo)).clamp(Vec3::ZERO, Vec3::ONE) * n.as_vec3();
        let low = grid.as_uvec3();
        let high = (low + glam::UVec3::ONE).min(n);
        let f = grid - low.as_vec3();
        let lerp = |a: (Vec4, Vec4), b: (Vec4, Vec4), t: f32| {
            (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
        };
        let row = |y, z| lerp(self.load(low.x, y, z), self.load(high.x, y, z), f.x);
        let plane = |z| lerp(row(low.y, z), row(high.y, z), f.y);
        let (a, b) = lerp(plane(low.z), plane(high.z), f.z);
        value.weight = fade;
        for (i, (dst, src)) in [
            (&mut value.density, a.x),
            (&mut value.extinction, a.y),
            (&mut value.wind, a.z),
            (&mut value.clouds, a.w),
            (&mut value.rain, b.x),
            (&mut value.snow, b.y),
            (&mut value.direct, b.z),
            (&mut value.ambient, b.w),
        ]
        .into_iter()
        .enumerate()
        {
            if (h.mask >> i) & 1 == 1 {
                *dst += (src - *dst) * fade
            }
        }
        value
    }
}
pub fn resolve(field: Option<Field<'_>>, point: Vec3, weather: &Weather) -> Sample {
    field.map_or_else(|| Sample::scripted(weather), |f| f.sample(point, weather))
}
