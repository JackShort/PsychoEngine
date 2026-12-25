//! Images of a file at half their size, as often as it takes.
use super::{Parcel, Role, index};
use crate::kernel::{
    fault::{Fault, Result},
    preview::material::{encode, linear},
};
use rayon::prelude::*;
use serde::Serialize;
use std::io::Cursor;

/// An image that was made smaller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Shrunk {
    pub name: String,
    pub from: [u32; 2],
    pub to: [u32; 2],
}

/// Eight bits for each channel.
struct Image {
    size: [usize; 2],
    kind: png::ColorType,
    bytes: Vec<u8>,
}

/// Width and height of a PNG, from its header.
pub(super) fn size(bytes: &[u8]) -> Option<[u32; 2]> {
    let word = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    (bytes.get(12..16)? == b"IHDR").then(|| Some([word(16)?, word(20)?]))?
}

impl Image {
    fn read(bytes: &[u8]) -> std::result::Result<Self, png::DecodingError> {
        let mut d = png::Decoder::new(Cursor::new(bytes));
        d.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = d.read_info()?;
        let mut out = vec![0; reader.output_buffer_size().unwrap_or(0)];
        let info = reader.next_frame(&mut out)?;
        out.truncate(info.buffer_size());
        Ok(Self { size: [info.width as usize, info.height as usize], kind: info.color_type, bytes: out })
    }
    fn write(&self, how: png::Compression) -> std::result::Result<Vec<u8>, png::EncodingError> {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, self.size[0] as u32, self.size[1] as u32);
        e.set_color(self.kind);
        e.set_depth(png::BitDepth::Eight);
        e.set_compression(how);
        e.write_header()?.write_image_data(&self.bytes)?;
        Ok(out)
    }
    /// Each texel is the mean of four, or of two at a rim that is one thick.
    /// Colours are mixed as light, and what is clear adds none. Normals keep
    /// their length.
    fn half(&self, role: Role) -> Self {
        let n = self.kind.samples();
        let size = self.size.map(|x| (x / 2).max(1));
        let solid = if matches!(n, 2 | 4) { n - 1 } else { n };
        let texel = |i: usize| -> Vec<u8> {
            let (x, y) = (i % size[0], i / size[0]);
            let mut sum = [0f32; 4];
            let mut weight = 0.;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (u, v) = ((x * 2 + dx).min(self.size[0] - 1), (y * 2 + dy).min(self.size[1] - 1));
                let t = &self.bytes[(v * self.size[0] + u) * n..][..n];
                let share = if role == Role::Color && solid < n { f32::from(t[solid]).max(1e-3) } else { 1. };
                weight += share;
                for k in 0..solid {
                    let c = f32::from(t[k]) / 255.;
                    sum[k] += share * if role == Role::Color { linear(c) } else { c };
                }
                if solid < n {
                    sum[solid] += f32::from(t[solid]) / 255.;
                }
            }
            let mut out = sum.map(|c| c / weight);
            if solid < n {
                out[solid] = sum[solid] / 4.;
            }
            if role == Role::Normal && solid == 3 {
                let v = glam::Vec3::new(out[0], out[1], out[2]) * 2. - 1.;
                let v = v.normalize_or(glam::Vec3::Z) * 0.5 + 0.5;
                out[..3].copy_from_slice(&v.to_array());
            } else if role == Role::Color {
                out[..solid].iter_mut().for_each(|c| *c = encode(*c));
            }
            out[..n].iter().map(|c| (c.clamp(0., 1.) * 255.).round() as u8).collect()
        };
        Self { size, kind: self.kind, bytes: (0..size[0] * size[1]).into_par_iter().flat_map_iter(texel).collect() }
    }
}

impl Parcel {
    /// Halve every image until neither side is longer than `most`. Answers
    /// with those that were longer.
    pub fn shrink_images(&mut self, most: u32) -> Result<Vec<Shrunk>> {
        let uses = self.uses();
        let mut out = vec![];
        for i in 0..self.list("images").len() {
            let Some(view) = index(&self.list("images")[i]["bufferView"]) else { continue };
            let Some(from) = size(&self.views[view]).filter(|s| s[0].max(s[1]) > most) else { continue };
            let bad = |e: String| Fault::new("export_failed", format!("Image {i} cannot be made smaller: {e}"));
            let mut image = Image::read(&self.views[view]).map_err(|e| bad(e.to_string()))?;
            let role = uses.iter().find(|u| u.image == i).map_or(Role::Plain, super::Use::role);
            while image.size[0].max(image.size[1]) > most as usize {
                image = image.half(role);
            }
            self.views[view] = image.write(png::Compression::Fast).map_err(|e| bad(e.to_string()))?;
            out.push(Shrunk { name: self.image_name(i, &uses), from, to: image.size.map(|x| x as u32) });
        }
        Ok(out)
    }
    /// Take the time to write every image as small as a PNG gets. Its texels
    /// stay the same, so one with sixteen bits for a channel is left alone.
    pub fn repack_images(&mut self) {
        let list: Vec<usize> = self.list("images").iter().filter_map(|i| index(&i["bufferView"])).collect();
        let small: Vec<(usize, Vec<u8>)> = list
            .into_par_iter()
            .filter(|v| self.views[*v].get(24).is_some_and(|bits| *bits <= 8))
            .filter_map(|v| {
                let new = Image::read(&self.views[v]).ok()?.write(png::Compression::High).ok()?;
                (new.len() < self.views[v].len()).then_some((v, new))
            })
            .collect();
        for (v, bytes) in small {
            self.views[v] = bytes;
        }
    }
    /// An image by the materials that show it, such as `oak baseColor`.
    pub(super) fn image_name(&self, i: usize, uses: &[super::Use]) -> String {
        let mut names: Vec<String> = vec![];
        for u in uses.iter().filter(|u| u.image == i) {
            let own = self.list("materials")[u.material]["name"].as_str().unwrap_or("material");
            let name = format!("{own} {}", u.slot);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        match names.len() {
            0 => format!("image {i}"),
            1 => names.remove(0),
            n => format!("{} and {} more", names[0], n - 1),
        }
    }
}
