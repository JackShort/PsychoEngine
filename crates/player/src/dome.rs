//! Environment radiance. Native cooking has already filtered lower mips in
//! linear light. Preserve the log encoding in the texture and unpack in WGSL.
use art::radiance::{self as map, LUT_WIDTH, TOP};
use glam::Vec4;
use wgpu as w;
mod solver;
mod background;
use world::climate::light::Quality;

pub struct Dome {
    background: background::Background,
    texture: w::Texture,
    pub view: w::TextureView,
    pub panorama: bool,
    solution: solver::Solution,
    pub bytes: usize,
    pub width: u32,
    pub ready: bool,
    pub filtered: bool,
    pub diffuse: [Vec4; 9],
}
impl Dome {
    pub fn new(device: &w::Device, game: &world::Game, compact: bool) -> Self {
        let sky = game
            .environment
            .sky
            .as_ref()
            .is_some_and(|s| s.asset.is_some());
        let quality = if compact {
            Quality::Compact
        } else {
            Quality::Standard
        };
        let procedural = game.environment.sky.is_none();
        let [columns, rows] = quality.size();
        let width: u32 = if procedural {
            columns
        } else if !sky {
            2
        } else if compact {
            1024
        } else {
            2048
        };
        let levels = if sky { width.ilog2() - 4 } else { 1 };
        let texture = device.create_texture(&w::TextureDescriptor {
            label: Some("environment radiance"),
            size: w::Extent3d {
                width,
                height: if procedural { rows } else { width / 2 },
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: if procedural {
                w::TextureFormat::Rgba16Float
            } else {
                w::TextureFormat::Rgba8Unorm
            },
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        let bytes = (0..levels).map(|k| 2 * (width >> k).pow(2)).sum::<u32>() as usize;
        Self {
            texture,
            view,
            width,
            panorama: sky,
            solution: solver::Solution::new(quality),
            bytes: if procedural {
                (width * rows * 8) as usize
            } else {
                bytes
            },
            ready: false,
            filtered: false,
            diffuse: [Vec4::ZERO; 9],
            background: Default::default(),
        }
    }
    pub fn install(&mut self, q: &w::Queue, file: &[u8]) -> Result<(), String> {
        let data = map::read(file)?;
        if !self.panorama {
            return Err("sky was not declared in this world".into());
        }
        // Validate the entire replacement before writing any retained mip.
        let mut images = Vec::with_capacity(data.levels.len());
        for (i, chunk) in data.levels.into_iter().enumerate() {
            let n = (TOP >> i) as u32;
            if n > self.width {
                continue;
            }
            let level = self.width.ilog2() - n.ilog2();
            let mut decoder =
                zune_jpeg::JpegDecoder::new(zune_core::bytestream::ZCursor::new(chunk));
            decoder.decode_headers().map_err(|e| e.to_string())?;
            if decoder.dimensions() != Some((n as usize, n as usize / 2)) {
                return Err("unexpected sky resolution".into());
            }
            let rgb = decoder.decode().map_err(|e| e.to_string())?;
            if rgb.len() != (n * n * 3 / 2) as usize {
                return Err("sky is not RGB".into());
            }
            let mut pixels = Vec::with_capacity((n * n * 2) as usize);
            for c in rgb.chunks_exact(3) {
                pixels.extend([c[0], c[1], c[2], 255]);
            }
            if let Some(lut) = data.brdf.filter(|_| n as usize == LUT_WIDTH) {
                for (rgba, weight) in pixels.chunks_exact_mut(4).zip(lut) {
                    rgba[3] = *weight
                }
            }
            images.push((level, n, pixels));
        }
        for (level, n, pixels) in images {
            q.write_texture(
                w::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: level,
                    origin: w::Origin3d::ZERO,
                    aspect: w::TextureAspect::All,
                },
                &pixels,
                w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(n * 4),
                    rows_per_image: Some(n / 2),
                },
                w::Extent3d {
                    width: n,
                    height: n / 2,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.diffuse = data.bands;
        self.filtered = data.brdf.is_some();
        self.ready = true;
        self.reset_background(file);
        Ok(())
    }
}
