//! Camera-enterable gas, baked once by an authoring tool. The client has no
//! simulator, file lookup, or recipe interpreter. A clip lives in the resident
//! scene page, and all of its instances address the same RGBA8 frame data.
use serde::{Deserialize, Serialize};

pub const MAX_PACKED: usize = 24 << 20;
pub const MAX_RAW: usize = 32 << 20;
const MAGIC: &[u8; 8] = b"PEGAS001";
const HEADER_LIMIT: usize = 32 << 10;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Gas {
    pub asset: String,
    /// Read the actor's animated seconds. Otherwise use the scene clock.
    pub actor_clock: bool,
    pub offset: f32,
    pub speed: f32,
    /// Multipliers for optical thickness and radiance.
    pub density: f32,
    pub fire: f32,
    /// Sub-voxel turbulence in the local field. Zero preserves the solver samples.
    pub turbulence: f32,
    /// Fade-in and fade-out in clip seconds. Ignored on a continuous loop.
    pub fade: [f32; 2],
}
impl Default for Gas {
    fn default() -> Self {
        Self {
            asset: String::new(),
            actor_clock: false,
            offset: 0.,
            speed: 1.,
            density: 1.,
            fire: 1.,
            turbulence: 1.,
            fade: [0., 0.2],
        }
    }
}
impl Gas {
    pub fn check(&self, project: &crate::Project) -> Result<(), String> {
        if project
            .assets
            .get(&self.asset)
            .is_none_or(|a| a.format != "volume")
        {
            return Err(format!("Gas needs a volume asset, got {}", self.asset));
        }
        if !(-3600.0..=3600.).contains(&self.offset)
            || !(0.0..=256.).contains(&self.speed)
            || ![self.density, self.fire]
                .iter()
                .all(|v| (0.0..=256.).contains(v))
            || !(0.0..=1.0).contains(&self.turbulence)
            || !self.fade.iter().all(|v| (0.0..=3600.).contains(v))
        {
            return Err("check Gas offset, speed, density, fire, turbulence and fade".into());
        }
        Ok(())
    }
}

/// A frame has a one-voxel empty gutter on each face. Origin and extent
/// describe the entire cube including the gutter in authoring metres, Y up, x varying fastest.
/// R is extinction, G is optical depth / 8, B and A are orange and hot
/// emission weights. Filtering takes place in linear space.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Info {
    pub edge: u32,
    pub frames: u32,
    pub origin: [f32; 3],
    pub extent: f32,
    pub seconds: f32,
    pub ease: f32,
    pub looped: bool,
    pub extinction: f32,
    pub emission: f32,
    pub smoke: [f32; 3],
    /// Optional artist heat ramp in kelvins above ambient. In this mode
    /// the last two channels encode the first and second thermal moments
    /// multiplied by extinction, for shading after ray integration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heat: Option<[f32; 2]>,
    /// For a plume which grows, each lattice can cover a different subcube.
    /// Coordinates are (origin xyz, side), all in the clip's fixed unit cube.
    /// An empty list samples the complete cube for every frame.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crops: Vec<[f32; 4]>,
}

impl Info {
    pub fn raw_len(&self) -> Result<usize, String> {
        // Bound dimensions before multiplying, including on a 32-bit player.
        if !(4..=96).contains(&self.edge)
            || !(1..=512).contains(&self.frames)
            || (!self.crops.is_empty()
                && (self.crops.len() != self.frames as usize
                    || self.crops.iter().any(|c| {
                        !(0.25..=1.).contains(&c[3])
                            || !c[..3].iter().all(|&v| v >= 0. && v + c[3] <= 1.)
                    })))
            || !self.origin.iter().all(|v| v.abs() <= 1.0e5)
            || !(0.0001..=1.0e5).contains(&self.extent)
            || !(0.0001..=3600.).contains(&self.seconds)
            || !(1.0..=16.).contains(&self.ease)
            || (self.looped && self.ease != 1.)
            || self
                .heat
                .is_some_and(|[a, b]| !(0. <= a && a < b && b <= 65504.))
            || !self.smoke.iter().all(|v| (0.0..=1.).contains(v))
            || ![self.extinction, self.emission]
                .iter()
                .all(|v| (0.0..=65536.).contains(v))
        {
            return Err("invalid gas sequence header".into());
        }
        let len = 4 * (self.edge as usize).pow(3) * self.frames as usize;
        if len > MAX_RAW {
            return Err("gas sequence exceeds 32 MiB decoded".into());
        }
        Ok(len)
    }

    /// Frame pair, interpolation fraction, alpha. A loop interpolates across
    /// its last boundary. A one-shot never wraps back to the initial flash.
    pub fn sample(&self, gas: &Gas, clock: f32) -> Option<(u32, u32, f32, f32)> {
        let t = clock * gas.speed + gas.offset;
        if !t.is_finite() || t < 0. {
            return None;
        }
        let (fraction, fade) = if self.looped {
            ((t / self.seconds).fract(), 1.)
        } else {
            if t >= self.seconds {
                return None;
            }
            let [start, end] = gas.fade;
            let mut alpha = 1.0f32;
            if start > 0. {
                alpha = alpha.min(t / start)
            }
            if end > 0. {
                alpha = alpha.min((self.seconds - t) / end)
            }
            (1. - (1. - t / self.seconds).powf(self.ease), alpha)
        };
        let k = fraction * (self.frames - u32::from(!self.looped)) as f32;
        let i = (k as u32).min(self.frames - 1);
        let j = if i + 1 < self.frames {
            i + 1
        } else if self.looped {
            0
        } else {
            i
        };
        Some((i, j, k.fract(), fade))
    }
}
#[derive(Debug)]
pub struct Clip {
    pub info: Info,
    pub voxels: Vec<u8>,
}
impl Clip {
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        if self.voxels.len() != self.info.raw_len()? {
            return Err("gas voxel count does not match header".into());
        }
        let header = serde_json::to_vec(&self.info).map_err(|e| e.to_string())?;
        if header.len() > HEADER_LIMIT {
            return Err("gas header too large".into());
        }
        let payload = miniz_oxide::deflate::compress_to_vec_zlib(&self.voxels, 6);
        let mut data = MAGIC.to_vec();
        data.extend_from_slice(&(header.len() as u32).to_le_bytes());
        data.extend_from_slice(&header);
        data.extend_from_slice(&payload);
        if data.len() > MAX_PACKED {
            return Err("gas sequence exceeds 24 MiB, reduce resolution or frame count".into());
        }
        Ok(data)
    }
    fn parse(data: &[u8]) -> Result<(Info, usize), String> {
        if data.len() < 12 || data.len() > MAX_PACKED || !data.starts_with(MAGIC) {
            return Err("invalid gas sequence".into());
        }
        let n = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
        if n > HEADER_LIMIT || data.len() <= 12 + n {
            return Err("truncated gas header".into());
        }
        let info: Info = serde_json::from_slice(&data[12..12 + n]).map_err(|e| e.to_string())?;
        info.raw_len()?;
        Ok((info, n))
    }
    pub fn header(data: &[u8]) -> Result<Info, String> {
        Self::parse(data).map(|(info, _)| info)
    }
    pub fn decode(data: &[u8]) -> Result<Self, String> {
        let (info, n) = Self::parse(data)?;
        let size = info.raw_len()?;
        let voxels = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data[12 + n..], size)
            .map_err(|_| "invalid compressed gas frame data".to_owned())?;
        if voxels.len() != size {
            return Err("truncated gas frame data".into());
        }
        Ok(Self { info, voxels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn clip() -> Clip {
        let info = Info {
            edge: 8,
            frames: 4,
            origin: [-1., 0., -1.],
            extent: 2.,
            seconds: 2.,
            ease: 1.,
            looped: false,
            extinction: 5.,
            emission: 1.,
            smoke: [0.2; 3],
            heat: None,
            crops: vec![],
        };
        let mut voxels = vec![0; info.raw_len().unwrap()];
        for (k, f) in voxels.chunks_mut(4 * 512).enumerate() {
            f[(128 + 8 + 2) * 4] = 70 * k as u8;
        }
        Clip { info, voxels }
    }
    #[test]
    fn framed_gas_requires_an_in_bounds_subcube_per_sample() {
        let mut c = clip();
        c.info.crops = vec![[0., 0.25, 0.75, 0.25]; 4];
        c.info.heat = Some([480., 1600.]);
        assert_eq!(Clip::decode(&c.encode().unwrap()).unwrap().info, c.info);
        for bad in [
            [0., 0., 0., 0.],
            [0., 0., 0., 0.125],
            [0., 0., 0.76, 0.25],
            [-1., 0., 0., 0.5],
            [0., f32::NAN, 0., 0.5],
        ] {
            c.info.crops[2] = bad;
            assert!(c.encode().is_err());
        }
        c.info.crops.truncate(2);
        assert!(c.encode().is_err());
    }
    #[test]
    fn bounded_playback_survives_round_trip_and_rejects_corrupt_sizes() {
        let mut a = clip();
        let data = a.encode().unwrap();
        let b = Clip::decode(&data).unwrap();
        assert_eq!(a.info, b.info);
        assert_eq!(a.voxels, b.voxels);
        for n in 0..data.len() {
            assert!(Clip::decode(&data[..n]).is_err())
        }
        a.voxels.pop();
        assert!(a.encode().is_err());
        a.info.frames = u32::MAX;
        assert!(a.info.raw_len().is_err());
        a.info.frames = 512;
        a.info.edge = 96;
        assert!(a.info.raw_len().is_err());
        a.info.edge = 0;
        assert!(a.info.raw_len().is_err());
    }
    #[test]
    fn smoke_remains_continuous_across_the_loop_and_a_fireball_does_not_restart() {
        let mut c = clip().info;
        let g = Gas {
            fade: [0., 0.5],
            ..Default::default()
        };
        assert_eq!(c.sample(&g, 1.75), Some((2, 3, 0.625, 0.5)));
        assert_eq!(c.sample(&g, 2.), None);
        assert_eq!(c.sample(&g, -1.), None);
        c.looped = true;
        assert_eq!(c.sample(&g, 1.75), Some((3, 0, 0.5, 1.)));
        assert_eq!(c.sample(&g, 2.25), Some((0, 1, 0.5, 1.)));
        c.ease = 2.;
        assert!(c.raw_len().is_err());
        c.looped = false;
        assert_eq!(c.sample(&g, 1.), Some((2, 3, 0.25, 1.)));
    }
}
