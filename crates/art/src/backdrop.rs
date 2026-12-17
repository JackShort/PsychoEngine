//! Optional fine panorama. The base DME file still defines all lighting, the
//! Compact background and the Standard loading fallback. The extra image is
//! display-only and is pinned to the exact base packet of the active level.
use crate::radiance::LIMIT;
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

pub const WIDTH: usize = 4096;
pub const HEIGHT: usize = WIDTH / 2;
pub const ROW: usize = WIDTH * 4;
pub const HEADER: usize = 4 + 32;
pub const DECODED: usize = HEADER + ROW * HEIGHT;
pub const SOURCE: &[u8; 4] = b"DMB1";
pub const DETAIL: &[u8; 4] = b"DMD1";
pub const PIXELS: &[u8; 4] = b"DMP1";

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
    if jpeg.dimensions() != Some((WIDTH, HEIGHT)) || jpeg.output_buffer_size() != Some(ROW * HEIGHT)
    {
        return Err("expected a 4096 by 2048 color panorama".into());
    }
    let mut out = vec![0; DECODED];
    out[..4].copy_from_slice(PIXELS);
    out[4..HEADER].copy_from_slice(&packet[4..HEADER]);
    jpeg.decode_into(&mut out[HEADER..])
        .map_err(|e| e.to_string())?;
    Ok(out)
}
