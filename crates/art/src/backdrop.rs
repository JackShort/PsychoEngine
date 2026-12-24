//! Optional fine panorama. The base DME file still defines all lighting, the
//! Compact background and the Standard loading fallback. The extra image is
//! display-only and is pinned to the exact base packet of the active level.
use crate::radiance::LIMIT;
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

pub const WIDTH: usize = 4096;
pub const HEIGHT: usize = WIDTH / 2;
pub const MAX_WIDTH: usize = 16384;
pub const MAX_HEIGHT: usize = MAX_WIDTH / 2;
pub const ROW: usize = WIDTH * 4;
pub const HEADER: usize = 4 + 32;
pub const DECODED: usize = HEADER + ROW * HEIGHT;
pub const SOURCE: &[u8; 4] = b"DMB1";
pub const DETAIL: &[u8; 4] = b"DMD1";
pub const PIXELS: &[u8; 4] = b"DMP1";

/// Valid display-only panorama dimensions: power-of-two 2:1 images finer than
/// the 2048x1024 base sky, from 4096x2048 up to 16384x8192.
pub fn valid_dimensions(width: usize, height: usize) -> bool {
    (WIDTH..=MAX_WIDTH).contains(&width) && width.is_power_of_two() && height == width / 2
}

/// Resolves `(width, height)` for a decoded `PIXELS` (`DMP1`) packet by byte length.
pub fn dimensions_of_pixels(packet: &[u8]) -> Option<(usize, usize)> {
    let payload = packet.len().checked_sub(HEADER)?;
    let mut w = WIDTH;
    while w <= MAX_WIDTH {
        let h = w / 2;
        if payload == w * 4 * h {
            return Some((w, h));
        }
        w *= 2;
    }
    None
}

/// A rejected or incomplete image must never replace the working sky.
pub fn decode(packet: &[u8]) -> Result<Vec<u8>, String> {
    if packet.len() > LIMIT
        || !packet.starts_with(DETAIL)
        || packet.len() <= HEADER
        || !packet.ends_with(&[0xff, 0xd9])
    {
        return Err("invalid panorama detail packet".into());
    }
    let options = DecoderOptions::default()
        .set_strict_mode(true)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut jpeg = JpegDecoder::new_with_options(ZCursor::new(&packet[HEADER..]), options);
    jpeg.decode_headers().map_err(|e| e.to_string())?;
    let Some((width, height)) = jpeg.dimensions() else {
        return Err("missing panorama dimensions".into());
    };
    let pixel_bytes = width
        .checked_mul(4)
        .and_then(|r| r.checked_mul(height))
        .ok_or("panorama byte size overflow")?;
    if !valid_dimensions(width, height) || jpeg.output_buffer_size() != Some(pixel_bytes) {
        return Err(
            "expected a power-of-two 2:1 color panorama between 4096x2048 and 16384x8192".into(),
        );
    }
    let mut out = vec![0; HEADER + pixel_bytes];
    out[..4].copy_from_slice(PIXELS);
    out[4..HEADER].copy_from_slice(&packet[4..HEADER]);
    jpeg.decode_into(&mut out[HEADER..])
        .map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_power_of_two_two_to_one_panoramas_up_to_16k() {
        assert!(valid_dimensions(4096, 2048));
        assert!(valid_dimensions(8192, 4096));
        assert!(valid_dimensions(16384, 8192));
        // Below base detail resolution or above 16K or non-POT / non-2:1 are rejected.
        assert!(!valid_dimensions(256, 128));
        assert!(!valid_dimensions(2048, 1024));
        assert!(!valid_dimensions(6000, 3000));
        assert!(!valid_dimensions(4096, 4096));
        assert!(!valid_dimensions(32768, 16384));

        assert_eq!(dimensions_of_pixels(&vec![0u8; DECODED]), Some((4096, 2048)));
        assert_eq!(
            dimensions_of_pixels(&vec![0u8; HEADER + 8192 * 4 * 4096]),
            Some((8192, 4096))
        );
        assert_eq!(dimensions_of_pixels(&vec![0u8; HEADER + 128]), None);
    }
}
