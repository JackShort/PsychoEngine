//! Only the sky draw sees this image. Lighting, plugins and reflection
//! shaders always sample the base view, even during a replacement.
use super::Dome;
use art::backdrop::{DECODED, HEADER, HEIGHT, PIXELS, ROW, WIDTH};
use crate::shared::{Packet as Uint8Array, same};
use wgpu as w;

const ROWS: usize = 64;
const BYTES: usize = HEIGHT * ROW;

struct Upload {
    texture: w::Texture,
    packet: Uint8Array,
    next: usize,
    scratch: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Background {
    hash: [u8; 32],
    pending: Option<Upload>,
    view: Option<w::TextureView>,
}

impl Dome {
    pub fn background(&self) -> &w::TextureView {
        self.background.view.as_ref().unwrap_or(&self.view)
    }

    pub fn background_state(&self) -> serde_json::Value {
        let staged = self.background.pending.as_ref().map_or(0, |p| p.next);
        let active = self.background.view.is_some();
        serde_json::json!({
            "width":if active { WIDTH } else { self.width as usize },
            "detail":active, "uploadRows":staged,
            "detailBytes":if active || staged>0 { BYTES } else { 0 },
            "packetBytes":if staged>0 { DECODED } else { 0 }
        })
    }

    pub(super) fn reset_background(&mut self, file: &[u8]) {
        if self.background.pending.is_some() || self.background.view.is_some() {
            self.bytes -= BYTES;
        }
        self.background = Background {
            hash: *blake3::hash(file).as_bytes(),
            ..Default::default()
        };
    }
    /// Offsets count complete rows. The upload stays invisible until the
    /// last row. Replacement of the level, base or device drops its cursor.
    pub fn background_slice(
        &mut self,
        device: &w::Device,
        queue: &w::Queue,
        packet: &Uint8Array,
        offset: u32,
    ) -> Result<(u32, bool), String> {
        if !self.ready || !self.panorama || self.width != art::radiance::TOP as u32 {
            return Err("background detail requires a resident Standard panorama".into());
        }
        if packet.length() as usize != DECODED {
            return Err("invalid background transfer length".into());
        }
        if offset == 0 {
            let mut header = [0; HEADER];
            packet.subarray(0, HEADER as u32).copy_to(&mut header);
            if &header[..4] != PIXELS || header[4..] != self.background.hash {
                return Err("background does not match resident sky".into());
            }
            if self.background.view.is_some() {
                return Ok((0, false));
            }
            if self.background.pending.is_some() {
                return Err("a background upload is in progress".into());
            }
            if device.limits().max_texture_dimension_2d < WIDTH as u32 {
                return Err("background detail exceeds device texture limits".into());
            }
            let texture = device.create_texture(&w::TextureDescriptor {
                label: Some("environment background"),
                size: w::Extent3d {
                    width: WIDTH as u32,
                    height: HEIGHT as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: w::TextureFormat::Rgba8Unorm,
                usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            self.bytes += BYTES;
            self.background.pending = Some(Upload {
                texture,
                packet: packet.clone(),
                next: 0,
                scratch: vec![0; ROWS * ROW],
            });
        }
        let job = self
            .background
            .pending
            .as_mut()
            .ok_or("no pending background upload")?;
        if !same(&job.packet, packet) || job.next != offset as usize {
            return Err("stale or out-of-order background rows".into());
        }
        let rows = ROWS.min(HEIGHT - job.next);
        let src = HEADER + job.next * ROW;
        let buf = &mut job.scratch[..rows * ROW];
        packet
            .subarray(src as u32, (src + buf.len()) as u32)
            .copy_to(buf);
        queue.write_texture(
            w::TexelCopyTextureInfo {
                texture: &job.texture,
                mip_level: 0,
                origin: w::Origin3d {
                    x: 0,
                    y: offset,
                    z: 0,
                },
                aspect: w::TextureAspect::All,
            },
            buf,
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ROW as u32),
                rows_per_image: Some(rows as u32),
            },
            w::Extent3d {
                width: WIDTH as u32,
                height: rows as u32,
                depth_or_array_layers: 1,
            },
        );
        job.next += rows;
        if job.next < HEIGHT {
            return Ok((job.next as u32, false));
        }
        self.background.view = Some(job.texture.create_view(&Default::default()));
        self.background.pending = None;
        Ok((0, true))
    }
}
