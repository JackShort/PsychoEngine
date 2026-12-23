//! Runtime choice of the GPU block format for the two material arrays.
//! Builds ship one portable `MAT1` stream (JPEG plus deflate). The player
//! encodes 4x4 blocks at upload in whichever format the WebGPU device
//! exposes, or uploads RGBA8 when it exposes none. BC7, ASTC 4x4 and ETC2
//! RGBA8 all store 16 bytes per block, so byte accounting is shared.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// Uncompressed fallback, four bytes per texel.
    #[default]
    Rgba8,
    /// `texture-compression-bc`, desktop GPUs.
    Bc7,
    /// `texture-compression-astc`, most phones and Apple GPUs.
    Astc4x4,
    /// `texture-compression-etc2`, phones without ASTC.
    Etc2Rgba8,
}

impl Format {
    /// Desktop keeps BC7 whenever it is present. ASTC outranks ETC2 because
    /// its endpoints move every channel independently.
    pub fn select(bc: bool, astc: bool, etc2: bool) -> Self {
        if bc {
            Self::Bc7
        } else if astc {
            Self::Astc4x4
        } else if etc2 {
            Self::Etc2Rgba8
        } else {
            Self::Rgba8
        }
    }
    pub fn compressed(self) -> bool {
        self != Self::Rgba8
    }
    /// Report name. The two formats that predate this choice keep their
    /// spelling. The others use the WebGPU texture format name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rgba8 => "rgba8-unorm",
            Self::Bc7 => "bc7-rgba-unorm",
            Self::Astc4x4 => "astc-4x4-unorm",
            Self::Etc2Rgba8 => "etc2-rgba8unorm",
        }
    }
    /// Stored bytes of one mip level, including levels below 4x4.
    pub fn bytes(self, width: u32, height: u32) -> usize {
        if self.compressed() {
            super::bc7::encoded_bytes(width, height)
        } else {
            4 * width as usize * height as usize
        }
    }
    /// Encode RGBA8 texels, or a four-row-aligned strip of them. `None`
    /// means the caller uploads the source bytes unchanged.
    pub fn encode(self, rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
        match self {
            Self::Rgba8 => None,
            Self::Bc7 => Some(super::bc7::encode_rgba(rgba, width, height)),
            Self::Astc4x4 => Some(super::astc::encode_rgba(rgba, width, height)),
            Self::Etc2Rgba8 => Some(super::etc2::encode_rgba(rgba, width, height)),
        }
    }
}

/// Walk an image in 4x4 blocks, clamping edge texels of smaller levels.
pub(super) fn blocks(
    rgba: &[u8],
    width: u32,
    height: u32,
    encode: impl Fn(&[[u8; 4]; 16]) -> [u8; 16],
) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    debug_assert_eq!(rgba.len(), w * h * 4);
    let (bx, by) = (w.div_ceil(4), h.div_ceil(4));
    let mut out = Vec::with_capacity(bx * by * 16);
    let mut block = [[0u8; 4]; 16];
    for ty in 0..by {
        for tx in 0..bx {
            for py in 0..4 {
                let row = (ty * 4 + py).min(h - 1) * w;
                for px in 0..4 {
                    let at = (row + (tx * 4 + px).min(w - 1)) * 4;
                    block[py * 4 + px] = [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]];
                }
            }
            out.extend_from_slice(&encode(&block));
        }
    }
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Smooth opaque colour ramp, the same image the BC7 test uses.
    pub fn gradient() -> Vec<u8> {
        let mut out = vec![0u8; 16 * 16 * 4];
        for y in 0..16u32 {
            for x in 0..16u32 {
                let i = ((y * 16 + x) * 4) as usize;
                out[i] = (40 + x * 12) as u8;
                out[i + 1] = (40 + x * 8 + y * 4) as u8;
                out[i + 2] = (128 + x * 6) as u8;
                out[i + 3] = 255;
            }
        }
        out
    }
    /// Hard alpha edge crossing a shaded ramp.
    pub fn cutout() -> Vec<u8> {
        let mut out = vec![0u8; 16 * 16 * 4];
        for y in 0..16u32 {
            for x in 0..16u32 {
                let i = ((y * 16 + x) * 4) as usize;
                let shade = (40 + x * 9 + y * 5) as u8;
                out[i] = shade;
                out[i + 1] = shade.saturating_add(24);
                out[i + 2] = shade / 2 + 20;
                out[i + 3] = if x + y > 14 { 255 } else { 0 };
            }
        }
        out
    }
    pub fn decode(
        encoded: &[u8],
        width: usize,
        height: usize,
        block: impl Fn(&[u8]) -> [[u8; 4]; 16],
    ) -> Vec<u8> {
        let mut out = vec![0u8; width * height * 4];
        for (n, bytes) in encoded.chunks_exact(16).enumerate() {
            let (tx, ty) = (n % width.div_ceil(4), n / width.div_ceil(4));
            let texels = block(bytes);
            for k in 0..16 {
                let (x, y) = (tx * 4 + k % 4, ty * 4 + k / 4);
                if x < width && y < height {
                    out[(y * width + x) * 4..][..4].copy_from_slice(&texels[k]);
                }
            }
        }
        out
    }
    pub fn psnr(a: &[u8], b: &[u8]) -> f64 {
        let mse = a
            .iter()
            .zip(b)
            .map(|(&x, &y)| (x as f64 - y as f64).powi(2))
            .sum::<f64>()
            / a.len() as f64;
        if mse <= 1e-12 {
            99.
        } else {
            10. * (255. * 255. / mse).log10()
        }
    }

    /// Compare the reference decoders with a GPU's own decode, texel for
    /// texel. The folder holds KEY-NAME.source, .blocks and .hardware files of
    /// 256 x 256 images, written by a page that reads its GPU back. ASTC
    /// hardware may round its 16-bit result either way.
    #[test]
    #[ignore = "needs TEXTURE_DUMP, a folder with a GPU's own decode"]
    fn hardware_dump_matches_reference_decoders() {
        let dir = std::path::PathBuf::from(std::env::var("TEXTURE_DUMP").expect("TEXTURE_DUMP"));
        let mut seen = 0;
        for (format, key, slack) in [
            (Format::Bc7, "bc7", 0u8),
            (Format::Astc4x4, "astc", 1),
            (Format::Etc2Rgba8, "etc2", 0),
        ] {
            let block: fn(&[u8]) -> [[u8; 4]; 16] = match format {
                Format::Bc7 => super::super::bc7::tests::decode_block,
                Format::Astc4x4 => super::super::astc::decode_block,
                _ => super::super::etc2::decode_block,
            };
            for name in ["albedo", "response", "cutout", "noise"] {
                let read = |kind: &str| std::fs::read(dir.join(format!("{key}-{name}.{kind}")));
                // A device without the feature leaves no files for it.
                let (Ok(source), Ok(blocks), Ok(hardware)) =
                    (read("source"), read("blocks"), read("hardware"))
                else {
                    continue;
                };
                seen += 1;
                let native = format.encode(&source, 256, 256).unwrap();
                assert!(native == blocks, "{key} {name}: native and Wasm blocks differ");
                let reference = decode(&blocks, 256, 256, block);
                let worst = reference
                    .iter()
                    .zip(&hardware)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                assert!(worst <= slack, "{key} {name}: GPU differs by {worst}");
                println!("{key} {name}: psnr {:.2} dB, GPU within {worst}", psnr(&source, &hardware));
            }
        }
        assert!(seen > 0, "no dump files in {}", dir.display());
    }

    #[test]
    fn selection_prefers_desktop_then_astc_then_etc2() {
        assert_eq!(Format::select(true, true, true), Format::Bc7);
        assert_eq!(Format::select(false, true, true), Format::Astc4x4);
        assert_eq!(Format::select(false, false, true), Format::Etc2Rgba8);
        assert_eq!(Format::select(false, false, false), Format::Rgba8);
    }

    #[test]
    fn every_block_format_stores_one_byte_per_texel() {
        let image = gradient();
        for format in [Format::Bc7, Format::Astc4x4, Format::Etc2Rgba8] {
            assert_eq!(format.bytes(16, 16), 256);
            assert_eq!(format.bytes(2, 2), 16);
            assert_eq!(format.encode(&image, 16, 16).unwrap().len(), 256);
            assert_eq!(format.encode(&image[..16], 2, 2).unwrap().len(), 16);
        }
        assert_eq!(Format::Rgba8.bytes(16, 16), 1024);
        assert!(Format::Rgba8.encode(&image, 16, 16).is_none());
    }
}
