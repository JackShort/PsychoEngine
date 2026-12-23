//! KTX2 texture containers. The base level of a two-dimensional texture is
//! decoded to RGBA8 so it can be cooked like any PNG or JPEG source. Every
//! offset, size and count comes from the file and is checked against the file
//! and the import limits before anything is allocated or handed to a decoder.
use anyhow::{Context, Result, bail, ensure};
use basisu::{DecodeFlags, SourceFormat, TargetFormat, Transcoder};
use image::RgbaImage;
use std::io::Read;

const MAGIC: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];
/// Matches the edge limit of the other image decoders (16K textures).
const MAX_EDGE: u32 = 16384;
/// A full mip chain of the largest accepted texture.
const MAX_LEVELS: usize = 15;
const HEADER: usize = 80;
const LEVEL: usize = 24;
const MAX_ENTRIES: usize = 4096;
/// Matches the allocation limit of the other image decoders (1 GiB = 16384×16384 RGBA8).
const MAX_DECODED: usize = 1024 * 1024 * 1024;

const NONE: u32 = 0;
const BASIS_LZ: u32 = 1;
const ZSTD: u32 = 2;
const ZLIB: u32 = 3;
const ETC1S: u8 = 163;
const UASTC: u8 = 166;

/// Any KTX container: version 1 shares the identifier around its version
/// digits, and is refused by name rather than left to the image sniffers.
pub fn matches(bytes: &[u8]) -> bool {
    bytes.len() >= MAGIC.len() && bytes[..5] == MAGIC[..5] && bytes[7..12] == MAGIC[7..]
}

fn word(bytes: &[u8], at: usize) -> Result<u32> {
    let raw = at
        .checked_add(4)
        .and_then(|end| bytes.get(at..end))
        .context("truncated KTX2 file")?;
    Ok(u32::from_le_bytes(raw.try_into().unwrap()))
}
fn long(bytes: &[u8], at: usize) -> Result<usize> {
    let raw = at
        .checked_add(8)
        .and_then(|end| bytes.get(at..end))
        .context("truncated KTX2 file")?;
    usize::try_from(u64::from_le_bytes(raw.try_into().unwrap()))
        .ok()
        .context("KTX2 offset out of range")
}
fn slice<'a>(bytes: &'a [u8], offset: usize, length: usize, what: &str) -> Result<&'a [u8]> {
    offset
        .checked_add(length)
        .and_then(|end| bytes.get(offset..end))
        .with_context(|| format!("KTX2 {what} lies outside the file"))
}

/// Channel layout of an uncompressed format: bytes per channel and, for each
/// stored channel, the RGBA slot it fills.
fn plain(format: u32) -> Option<(usize, &'static [usize])> {
    Some(match format {
        // R8_UNORM, R8_SRGB
        9 | 15 => (1, &[0]),
        // R8G8_UNORM, R8G8_SRGB
        16 | 22 => (1, &[0, 1]),
        // R8G8B8_UNORM, R8G8B8_SRGB
        23 | 29 => (1, &[0, 1, 2]),
        // B8G8R8_UNORM, B8G8R8_SRGB
        30 | 36 => (1, &[2, 1, 0]),
        // R8G8B8A8_UNORM, R8G8B8A8_SRGB
        37 | 43 => (1, &[0, 1, 2, 3]),
        // B8G8R8A8_UNORM, B8G8R8A8_SRGB
        44 | 50 => (1, &[2, 1, 0, 3]),
        // R16_UNORM, R16G16_UNORM, R16G16B16_UNORM, R16G16B16A16_UNORM
        70 => (2, &[0]),
        77 => (2, &[0, 1]),
        84 => (2, &[0, 1, 2]),
        91 => (2, &[0, 1, 2, 3]),
        _ => return None,
    })
}

/// Reads at most `want` bytes and fails unless the stream holds exactly that.
fn exactly(mut reader: impl Read, want: usize, scheme: &str) -> Result<Vec<u8>> {
    let mut out = vec![];
    reader
        .by_ref()
        .take(want as u64 + 1)
        .read_to_end(&mut out)
        .ok()
        .with_context(|| format!("invalid {scheme} data in KTX2 level"))?;
    ensure!(
        out.len() == want,
        "KTX2 level does not inflate to the size of the texture"
    );
    Ok(out)
}

struct Header<'a> {
    format: u32,
    width: u32,
    height: u32,
    scheme: u32,
    /// Bytes of the base level as stored, and its declared inflated size.
    base: &'a [u8],
    inflated: usize,
    model: u8,
    premultiplied: bool,
    /// Channel identifiers of the data format samples.
    channels: Vec<u8>,
    mirror: bool,
    flip: bool,
}

fn header(bytes: &[u8]) -> Result<Header<'_>> {
    ensure!(
        !bytes.starts_with(b"\xABKTX 11"),
        "KTX version 1 textures are not supported. Convert the texture to KTX2"
    );
    ensure!(bytes.starts_with(&MAGIC), "not a KTX2 file");
    ensure!(bytes.len() >= HEADER + LEVEL, "truncated KTX2 file");
    let field = |at| word(bytes, at);
    let (format, width, height) = (field(12)?, field(20)?, field(24)?);
    let (depth, layers, faces, levels) = (field(28)?, field(32)?, field(36)?, field(40)?);
    let scheme = field(44)?;
    ensure!(
        (1..=MAX_EDGE).contains(&width) && height <= MAX_EDGE,
        "KTX2 texture size {width}x{height} is outside 1 to {MAX_EDGE} per edge"
    );
    ensure!(
        height > 0 && depth == 0,
        "only two-dimensional KTX2 textures are supported"
    );
    ensure!(layers <= 1, "KTX2 array textures are not supported");
    ensure!(faces == 1, "KTX2 cube maps are not supported");
    let levels = levels.max(1) as usize;
    ensure!(
        levels <= MAX_LEVELS && levels as u32 <= 32 - width.max(height).leading_zeros(),
        "invalid KTX2 level count"
    );
    let index = HEADER + levels * LEVEL;
    ensure!(bytes.len() >= index, "truncated KTX2 level index");
    for (at, what) in [(48, "data format descriptor"), (56, "metadata")] {
        slice(bytes, field(at)? as usize, field(at + 4)? as usize, what)?;
    }
    slice(bytes, long(bytes, 64)?, long(bytes, 72)?, "global data")?;
    let mut base = None;
    for level in 0..levels {
        let at = HEADER + level * LEVEL;
        let (offset, length, inflated) = (long(bytes, at)?, long(bytes, at + 8)?, long(bytes, at + 16)?);
        ensure!(offset >= index, "KTX2 level {level} overlaps the header");
        let data = slice(bytes, offset, length, "level")?;
        if level == 0 {
            base = Some((data, inflated));
        }
    }
    let (base, inflated) = base.unwrap();

    let descriptor = slice(bytes, field(48)? as usize, field(52)? as usize, "data format descriptor")?;
    let (mut model, mut premultiplied, mut channels) = (0, false, vec![]);
    if !descriptor.is_empty() {
        ensure!(
            descriptor.len() >= 28 && word(descriptor, 0)? as usize <= descriptor.len(),
            "invalid KTX2 data format descriptor"
        );
        let size = u16::from_le_bytes([descriptor[10], descriptor[11]]) as usize;
        ensure!(
            size >= 24 && (size - 24) % 16 == 0 && 4 + size <= descriptor.len(),
            "invalid KTX2 data format descriptor"
        );
        model = descriptor[12];
        premultiplied = descriptor[15] & 1 != 0;
        channels = descriptor[28..4 + size]
            .chunks_exact(16)
            .map(|sample| sample[3] & 15)
            .collect();
    }

    let (mut mirror, mut flip) = (false, false);
    let mut metadata = slice(bytes, field(56)? as usize, field(60)? as usize, "metadata")?;
    for _ in 0..MAX_ENTRIES {
        if metadata.len() < 4 {
            break;
        }
        let length = word(metadata, 0)? as usize;
        let entry = slice(metadata, 4, length, "metadata entry")?;
        if let Some(value) = entry.strip_prefix(b"KTXorientation\0") {
            mirror = value.first() == Some(&b'l');
            flip = value.get(1) == Some(&b'u');
        }
        let next = 4 + length.next_multiple_of(4);
        metadata = metadata.get(next..).unwrap_or(&[]);
    }
    Ok(Header {
        format,
        width,
        height,
        scheme,
        base,
        inflated,
        model,
        premultiplied,
        channels,
        mirror,
        flip,
    })
}

fn uncompressed(head: &Header, bytes: usize, slots: &[usize]) -> Result<Vec<u8>> {
    let texels = head.width as usize * head.height as usize;
    let want = texels * bytes * slots.len();
    ensure!(
        want <= MAX_DECODED,
        "KTX2 texture exceeds the {} MiB decode budget",
        MAX_DECODED / (1024 * 1024)
    );
    let stored;
    let data = match head.scheme {
        NONE => head.base,
        ZSTD | ZLIB => {
            ensure!(
                head.inflated == want,
                "KTX2 level size does not match the texture"
            );
            stored = if head.scheme == ZSTD {
                let frame = ruzstd::decoding::StreamingDecoder::new(head.base)
                    .ok()
                    .context("invalid Zstandard data in KTX2 level")?;
                exactly(frame, want, "Zstandard")?
            } else {
                exactly(flate2::read::ZlibDecoder::new(head.base), want, "zlib")?
            };
            &stored
        }
        other => bail!("KTX2 supercompression scheme {other} is not supported for this format"),
    };
    ensure!(
        data.len() == want,
        "KTX2 level size does not match the texture"
    );
    let mut out = vec![255u8; texels * 4];
    for (texel, pixel) in data.chunks_exact(bytes * slots.len()).zip(out.chunks_exact_mut(4)) {
        for (channel, slot) in texel.chunks_exact(bytes).zip(slots) {
            // Little-endian words: the last byte is the most significant.
            pixel[*slot] = channel[bytes - 1];
        }
        if slots.len() == 1 {
            pixel[1] = pixel[0];
            pixel[2] = pixel[0];
        }
    }
    if slots.len() == 2 {
        normal(&mut out, 1);
    }
    Ok(out)
}

/// Two-channel textures carry a tangent-space normal. Z is rebuilt from X in
/// red and Y in channel `second`, so every reader sees an RGB normal map.
fn normal(pixels: &mut [u8], second: usize) {
    for pixel in pixels.chunks_exact_mut(4) {
        let axis = |v: u8| f32::from(v) / 127.5 - 1.;
        let (x, y) = (axis(pixel[0]), axis(pixel[second]));
        let z = (1. - x * x - y * y).max(0.).sqrt();
        pixel[1] = pixel[second];
        pixel[2] = ((z * 0.5 + 0.5) * 255.).round() as u8;
        pixel[3] = 255;
    }
}

/// Basis Universal payloads as `KHR_texture_basisu` defines them: ETC1S with
/// BasisLZ, or UASTC with optional Zstandard.
fn basis(bytes: &[u8], head: &Header) -> Result<Vec<u8>> {
    let (kind, blocks) = (head.model, head.width.div_ceil(4) as usize * head.height.div_ceil(4) as usize);
    match (kind, head.scheme) {
        (ETC1S, BASIS_LZ) => {}
        (UASTC, NONE) => ensure!(
            head.base.len() == blocks * 16,
            "KTX2 level size does not match the texture"
        ),
        (UASTC, ZSTD) => ensure!(
            head.inflated == blocks * 16,
            "KTX2 level size does not match the texture"
        ),
        (ETC1S | UASTC, scheme) => {
            bail!("KTX2 supercompression scheme {scheme} is not valid for Basis Universal data")
        }
        (model, _) => bail!(
            "unsupported KTX2 texture: only 8-bit and 16-bit unsigned RGBA formats and Basis Universal ETC1S or UASTC are read (colour model {model})"
        ),
    }
    let failed = |e: basisu::Error| anyhow::anyhow!("invalid Basis Universal texture: {e:?}");
    let transcoder = Transcoder::new(bytes).map_err(failed)?;
    let expected = if kind == ETC1S { SourceFormat::Etc1s } else { SourceFormat::UastcLdr };
    ensure!(
        transcoder.source_format() == expected
            && !transcoder.is_video()
            && transcoder.base_dimensions() == (head.width, head.height),
        "inconsistent Basis Universal texture"
    );
    let mut out = transcoder
        .transcode(0, TargetFormat::Rgba32, DecodeFlags::NONE)
        .map_err(failed)?;
    ensure!(
        out.len() == head.width as usize * head.height as usize * 4,
        "inconsistent Basis Universal texture"
    );
    // Red-green layouts keep the second channel in alpha (ETC1S RRR+GGG and
    // UASTC RRRG) or in green (UASTC RG).
    match (kind, head.channels.as_slice()) {
        (ETC1S, [3, 4]) | (UASTC, [5]) => normal(&mut out, 3),
        (UASTC, [6]) => normal(&mut out, 1),
        _ => {}
    }
    Ok(out)
}

/// The base level as straight-alpha RGBA8 with the first row at the top.
/// Colour values keep the encoding they were stored with, as with PNG.
pub fn rgba(bytes: &[u8]) -> Result<RgbaImage> {
    let head = header(bytes)?;
    let mut pixels = match (head.format, plain(head.format)) {
        (_, Some((width, slots))) => uncompressed(&head, width, slots)?,
        (0, _) => basis(bytes, &head)?,
        (format, _) => bail!(
            "unsupported KTX2 texture: only 8-bit and 16-bit unsigned RGBA formats and Basis Universal ETC1S or UASTC are read (vkFormat {format})"
        ),
    };
    if head.premultiplied {
        for pixel in pixels.chunks_exact_mut(4) {
            let alpha = u32::from(pixel[3]);
            if alpha > 0 && alpha < 255 {
                for value in &mut pixel[..3] {
                    *value = ((u32::from(*value) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
    }
    let mut image = RgbaImage::from_raw(head.width, head.height, pixels)
        .context("inconsistent KTX2 texture size")?;
    if head.mirror {
        image::imageops::flip_horizontal_in_place(&mut image);
    }
    if head.flip {
        image::imageops::flip_vertical_in_place(&mut image);
    }
    Ok(image)
}

#[cfg(test)]
#[path = "ktx_tests.rs"]
mod tests;
