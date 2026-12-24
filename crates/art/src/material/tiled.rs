//! Virtual (sparse) material sources. A map pair larger than the Standard
//! array is cooked as fixed tiles per mip, so the player keeps only the tiles
//! the camera needs in a cache whose size, not the source's, bounds memory.
//!
//! Every level finer than the 512 array is cut into 128-texel tiles. Each
//! tile carries a 4-texel border copied from its neighbours on the same
//! level, wrapping at the map's edge as the repeating sampler does, so a
//! bilinear or anisotropic footprint never reads past its own slot. The 512
//! array and its mips stay the resident low levels: a missing tile falls
//! back to them, and the conventional 64, 256 and 512 packets are cooked as
//! before, so Compact and every earlier reader see exactly what they did.
//!
//! Tiles travel in pages of up to 4 by 4 tiles of one level, one file each,
//! sealed by the build manifest like every other file. A page is a `MVP1`
//! header, a length table and per tile the same three planes as a `MAT1`
//! tile: JPEG colour, JPEG normal XY with roughness, and deflated alpha and
//! metal. The plane count is in the header, so a later layout with more
//! channels is refused by readers that do not know it.
//!
//! A relief map's pages have four planes. The fourth is the height as a
//! greyscale JPEG and takes the place of the colour map's alpha, so a 4096
//! height map costs a few megabytes rather than the twenty a lossless one
//! takes. Its third plane still carries the response alpha.
use super::{EDGES, block::Format, valid_flags};

/// Texels of content along each edge of a tile.
pub const TILE: u32 = 128;
/// Texels copied from neighbouring tiles on every side.
pub const BORDER: u32 = 4;
/// Edge of a tile with its border, as stored and as cached. A multiple of 4,
/// so every block format covers it exactly.
pub const SLOT: u32 = TILE + 2 * BORDER;
/// Tiles along each side of a page file.
pub const GROUP: u32 = 4;
/// Source edges a virtual material may have.
pub const VIRTUAL_EDGES: [u32; 4] = [1024, 2048, 4096, 8192];
/// Edge of the resident array below the virtual levels.
pub const BASE: u32 = EDGES[2];
/// Planes per tile of a colour and response pair.
pub const PLANES: u32 = 3;
/// Planes per tile of a relief map: the fourth holds height.
pub const RELIEF_PLANES: u32 = 4;
const PAGE_HEADER: usize = 32;
const PREPARED_HEADER: usize = 32;

/// Levels cut into tiles: 4096 has 4096, 2048 and 1024.
pub fn levels(edge: u32) -> u32 {
    edge.ilog2() - BASE.ilog2()
}
/// Tiles along one side of `level`.
pub fn tiles(edge: u32, level: u32) -> u32 {
    (edge >> level) / TILE
}
/// Tiles along one side of a page on `level`.
pub fn side(edge: u32, level: u32) -> u32 {
    GROUP.min(tiles(edge, level))
}
/// Every tile of a material, finest level first.
pub fn total_tiles(edge: u32) -> u32 {
    (0..levels(edge)).map(|l| tiles(edge, l).pow(2)).sum()
}
/// Index of the first tile of `level` in the order of `total_tiles`.
pub fn level_offset(edge: u32, level: u32) -> u32 {
    (0..level).map(|l| tiles(edge, l).pow(2)).sum()
}
pub fn check_edge(edge: u32) -> Result<(), String> {
    if VIRTUAL_EDGES.contains(&edge) {
        Ok(())
    } else {
        Err(format!("virtual material edge {edge} is not 1024, 2048, 4096 or 8192"))
    }
}
/// Every page of a material as (level, x, y), finest level first.
pub fn pages(edge: u32) -> impl Iterator<Item = (u32, u32, u32)> {
    (0..levels(edge)).flat_map(move |l| {
        let n = tiles(edge, l) / side(edge, l);
        (0..n).flat_map(move |y| (0..n).map(move |x| (l, x, y)))
    })
}
/// File of one page, relative to the level's folder.
pub fn page_file(slot: u32, level: u32, x: u32, y: u32) -> String {
    format!("materials/{slot}-v{level}-{x}-{y}.mat")
}

/// One cooked page, borrowed from a file or an asset stream.
#[derive(Debug)]
pub struct Page<'a> {
    pub edge: u32,
    pub level: u32,
    pub x: u32,
    pub y: u32,
    pub flags: u32,
    pub side: u32,
    /// Planes per tile: `PLANES`, or `RELIEF_PLANES` with height apart.
    pub layout: u32,
    /// The planes of every tile, tiles in rows.
    planes: Vec<&'a [u8]>,
    pub bytes: &'a [u8],
}

fn word(bytes: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
}

/// Read one page from the front of `bytes`. Returns it and the rest.
pub fn page(bytes: &[u8]) -> Result<(Page<'_>, &[u8]), String> {
    if bytes.len() < PAGE_HEADER || &bytes[..4] != b"MVP1" {
        return Err("invalid virtual material page".into());
    }
    let [edge, level, x, y, flags, side, planes] = std::array::from_fn(|i| word(bytes, i + 1));
    check_edge(edge)?;
    if level >= levels(edge) || side != self::side(edge, level) || !valid_flags(flags) {
        return Err("virtual material page does not match its material".into());
    }
    if planes != PLANES && planes != RELIEF_PLANES {
        return Err(format!("virtual material page has {planes} planes, this player reads {PLANES} or {RELIEF_PLANES}"));
    }
    let span = tiles(edge, level) / side;
    if x >= span || y >= span {
        return Err("virtual material page lies outside its level".into());
    }
    let count = (side * side * planes) as usize;
    let table = PAGE_HEADER + count * 4;
    if bytes.len() < table {
        return Err("truncated virtual material page".into());
    }
    let mut at = table;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let n = word(&bytes[PAGE_HEADER..], i) as usize;
        let end = at.checked_add(n).filter(|e| *e <= bytes.len()).ok_or("truncated virtual material page")?;
        out.push(&bytes[at..end]);
        at = end;
    }
    let (this, rest) = bytes.split_at(at);
    Ok((Page { edge, level, x, y, flags, side, layout: planes, planes: out, bytes: this }, rest))
}

/// Every page that follows the `MAT1` tiles of a material stream.
pub fn stream_pages(bytes: &[u8]) -> Result<Vec<Page<'_>>, String> {
    let mut rest = virtual_part(bytes);
    let mut out = vec![];
    while !rest.is_empty() {
        let (p, next) = page(rest)?;
        out.push(p);
        rest = next;
    }
    Ok(out)
}

/// The `MVP1` part of a material stream, after every `MAT1` tile. Empty for
/// every stream cooked before virtual materials.
pub fn virtual_part(mut bytes: &[u8]) -> &[u8] {
    while bytes.len() >= 28 && &bytes[..4] == b"MAT1" {
        let field = |i: usize| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
        let len = 28usize.saturating_add(field(4)).saturating_add(field(5)).saturating_add(field(6));
        if len > bytes.len() {
            return &[];
        }
        bytes = &bytes[len..];
    }
    if bytes.starts_with(b"MVP1") { bytes } else { &[] }
}

/// Validate a material's complete set of pages and return its edge.
pub fn check_pages(pages: &[Page<'_>], flags: u32) -> Result<Option<u32>, String> {
    let Some(first) = pages.first() else { return Ok(None) };
    let edge = first.edge;
    let expected: Vec<_> = self::pages(edge).collect();
    if pages.len() != expected.len()
        || pages
            .iter()
            .zip(&expected)
            .any(|(p, &(l, x, y))| {
                p.edge != edge || p.flags != flags || p.layout != first.layout || (p.level, p.x, p.y) != (l, x, y)
            })
    {
        return Err("virtual material pages are incomplete or out of order".into());
    }
    Ok(Some(edge))
}

/// Write one page. `tiles` holds (colour JPEG, response JPEG, deflated
/// alpha and metal) for each tile, in rows, and for a relief map also its
/// greyscale height JPEG. Every tile has the same number of planes.
pub fn write_page(edge: u32, level: u32, x: u32, y: u32, flags: u32, tiles: &[Vec<Vec<u8>>]) -> Vec<u8> {
    let side = side(edge, level);
    debug_assert_eq!(tiles.len() as u32, side * side);
    let planes = tiles.first().map_or(PLANES, |t| t.len() as u32);
    debug_assert!(tiles.iter().all(|t| t.len() as u32 == planes) && (planes == PLANES || planes == RELIEF_PLANES));
    let mut out = b"MVP1".to_vec();
    for v in [edge, level, x, y, flags, side, planes] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for tile in tiles {
        for plane in tile {
            out.extend_from_slice(&(plane.len() as u32).to_le_bytes());
        }
    }
    for tile in tiles {
        for plane in tile {
            out.extend_from_slice(plane);
        }
    }
    out
}

/// One tile window with its border from a square RGBA level, wrapping.
pub fn window(level: &[u8], n: u32, tx: u32, ty: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((SLOT * SLOT * 4) as usize);
    for py in 0..SLOT {
        let sy = (ty * TILE + py + n - BORDER) % n;
        for px in 0..SLOT {
            let sx = (tx * TILE + px + n - BORDER) % n;
            let at = ((sy * n + sx) * 4) as usize;
            out.extend_from_slice(&level[at..at + 4]);
        }
    }
    out
}

impl Page<'_> {
    pub fn count(&self) -> u32 {
        self.side * self.side
    }
    /// Decode tile `i` into colour with alpha and normal XY, roughness and
    /// metal, both `SLOT` square RGBA.
    pub fn decode(&self, i: u32) -> Result<(Vec<u8>, Vec<u8>), String> {
        if i >= self.count() {
            return Err("virtual tile outside its page".into());
        }
        let p = &self.planes[(i * self.layout) as usize..][..self.layout as usize];
        let n = (SLOT * SLOT) as usize;
        let rgb = super::jpeg(p[0], SLOT)?;
        let nrm = super::jpeg(p[1], SLOT)?;
        let extra = miniz_oxide::inflate::decompress_to_vec_with_limit(p[2], 2 * n)
            .map_err(|_| "invalid virtual tile opacity stream")?;
        if extra.len() != 2 * n {
            return Err("invalid virtual tile parameters".into());
        }
        let height = match p.get(3) {
            Some(plane) => Some(luma(plane)?),
            None => None,
        };
        let mut color = Vec::with_capacity(4 * n);
        let mut response = Vec::with_capacity(4 * n);
        for i in 0..n {
            color.extend_from_slice(&rgb[3 * i..3 * i + 3]);
            color.push(height.as_ref().map_or(extra[2 * i], |h| h[i]));
            response.extend_from_slice(&nrm[3 * i..3 * i + 3]);
            response.push(extra[2 * i + 1]);
        }
        Ok((color, response))
    }
}

/// A greyscale tile plane, `SLOT` square.
fn luma(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(zune_core::bytestream::ZCursor::new(bytes), options);
    decoder.decode_headers().map_err(|e| e.to_string())?;
    if decoder.dimensions() != Some((SLOT as usize, SLOT as usize)) {
        return Err("virtual tile height does not match its tile".into());
    }
    let data = decoder.decode().map_err(|e| e.to_string())?;
    if data.len() != (SLOT * SLOT) as usize {
        return Err("expected a greyscale virtual tile height".into());
    }
    Ok(data)
}

pub fn format_code(format: Format) -> u32 {
    match format {
        Format::Rgba8 => 0,
        Format::Bc7 => 1,
        Format::Astc4x4 => 2,
        Format::Etc2Rgba8 => 3,
    }
}
pub fn format_from(code: u32) -> Result<Format, String> {
    Ok(match code {
        0 => Format::Rgba8,
        1 => Format::Bc7,
        2 => Format::Astc4x4,
        3 => Format::Etc2Rgba8,
        _ => return Err(format!("unknown tile format {code}")),
    })
}
/// Bytes of one cached tile in one map.
pub fn tile_bytes(format: Format) -> usize {
    format.bytes(SLOT, SLOT)
}

/// Decode the tiles of a page named in `mask` and encode them for the GPU.
/// Runs in the decoder worker or a loader thread, never on the frame.
/// The result is a `MVR1` packet: a header, then per tile in mask order its
/// colour and response maps in `format`.
pub fn prepare(page_bytes: &[u8], mask: u32, format: Format) -> Result<Vec<u8>, String> {
    let (page, rest) = page(page_bytes)?;
    if !rest.is_empty() {
        return Err("expected one virtual material page".into());
    }
    let mask = mask & mask_all(page.count());
    if mask == 0 {
        return Err("no tiles requested from the virtual page".into());
    }
    let per = tile_bytes(format);
    let mut out = Vec::with_capacity(PREPARED_HEADER + mask.count_ones() as usize * 2 * per);
    out.extend_from_slice(b"MVR1");
    for v in [page.edge, page.level, page.x, page.y, format_code(format), mask, page.side] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for i in 0..page.count() {
        if mask & (1 << i) == 0 {
            continue;
        }
        let (color, response) = page.decode(i)?;
        for map in [color, response] {
            match format.encode(&map, SLOT, SLOT) {
                Some(blocks) => out.extend_from_slice(&blocks),
                None => out.extend_from_slice(&map),
            }
        }
    }
    Ok(out)
}
pub fn mask_all(count: u32) -> u32 {
    if count >= 32 { u32::MAX } else { (1 << count) - 1 }
}

/// A prepared `MVR1` packet, validated and borrowed.
pub struct Prepared<'a> {
    pub edge: u32,
    pub level: u32,
    pub x: u32,
    pub y: u32,
    pub format: Format,
    pub mask: u32,
    pub side: u32,
    data: &'a [u8],
}
pub fn prepared(bytes: &[u8]) -> Result<Prepared<'_>, String> {
    if bytes.len() < PREPARED_HEADER || &bytes[..4] != b"MVR1" {
        return Err("invalid prepared virtual page".into());
    }
    let [edge, level, x, y, code, mask, side] = std::array::from_fn(|i| word(bytes, i + 1));
    check_edge(edge)?;
    let format = format_from(code)?;
    if level >= levels(edge) || side != self::side(edge, level) || mask & !mask_all(side * side) != 0 {
        return Err("prepared virtual page does not match its material".into());
    }
    let span = tiles(edge, level) / side;
    if x >= span || y >= span {
        return Err("prepared virtual page lies outside its level".into());
    }
    let data = &bytes[PREPARED_HEADER..];
    if data.len() != mask.count_ones() as usize * 2 * tile_bytes(format) {
        return Err("bad prepared virtual page size".into());
    }
    Ok(Prepared { edge, level, x, y, format, mask, side, data })
}
impl<'a> Prepared<'a> {
    /// Each tile present: its tile coordinates on the level and its colour
    /// and response bytes.
    pub fn tiles(&self) -> impl Iterator<Item = (u32, u32, &'a [u8], &'a [u8])> + '_ {
        let per = tile_bytes(self.format);
        let data = self.data;
        (0..self.side * self.side).filter(move |i| self.mask & (1 << i) != 0).enumerate().map(move |(k, i)| {
            let at = k * 2 * per;
            (self.x * self.side + i % self.side, self.y * self.side + i / self.side, &data[at..at + per], &data[at + per..at + 2 * per])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_page(edge: u32, level: u32, x: u32, y: u32) -> Vec<u8> {
        let side = side(edge, level);
        let tiles: Vec<Vec<Vec<u8>>> = (0..side * side).map(|i| vec![vec![i as u8; 3], vec![1; 2], vec![]]).collect();
        write_page(edge, level, x, y, 32, &tiles)
    }
    fn relief_page(edge: u32, level: u32, x: u32, y: u32) -> Vec<u8> {
        let side = side(edge, level);
        let tiles: Vec<Vec<Vec<u8>>> = (0..side * side).map(|i| vec![vec![i as u8; 3], vec![1; 2], vec![], vec![5; 4]]).collect();
        write_page(edge, level, x, y, 32, &tiles)
    }

    #[test]
    fn layout_counts_levels_tiles_and_pages() {
        assert_eq!(levels(8192), 4);
        assert_eq!(levels(4096), 3);
        assert_eq!(levels(1024), 1);
        assert_eq!([tiles(8192, 0), tiles(8192, 1), tiles(8192, 2), tiles(8192, 3)], [64, 32, 16, 8]);
        assert_eq!(total_tiles(8192), 4096 + 1024 + 256 + 64);
        assert_eq!(level_offset(8192, 3), 4096 + 1024 + 256);
        assert_eq!(pages(8192).count(), 256 + 64 + 16 + 4);
        assert!(check_edge(8192).is_ok());
        let p8k = fake_page(8192, 0, 15, 15);
        assert!(page(&p8k).is_ok());
        assert_eq!([tiles(4096, 0), tiles(4096, 1), tiles(4096, 2)], [32, 16, 8]);
        assert_eq!(total_tiles(4096), 1024 + 256 + 64);
        assert_eq!(level_offset(4096, 2), 1280);
        assert_eq!(pages(4096).count(), 64 + 16 + 4);
        assert_eq!(pages(1024).collect::<Vec<_>>(), [(0, 0, 0), (0, 1, 0), (0, 0, 1), (0, 1, 1)]);
        assert_eq!(SLOT % 4, 0);
        assert_eq!(page_file(7, 1, 2, 3), "materials/7-v1-2-3.mat");
    }

    #[test]
    fn border_wraps_like_the_repeating_sampler() {
        let n = 256;
        let mut level = vec![0u8; (n * n * 4) as usize];
        for y in 0..n {
            for x in 0..n {
                let at = ((y * n + x) * 4) as usize;
                level[at..at + 4].copy_from_slice(&[x as u8, y as u8, 7, 255]);
            }
        }
        let w = window(&level, n, 0, 0);
        let at = |x: u32, y: u32| &w[((y * SLOT + x) * 4) as usize..][..2];
        // Top-left border texel reads the far corner of the level.
        assert_eq!(at(0, 0), [252, 252]);
        assert_eq!(at(BORDER, BORDER), [0, 0]);
        // The right border of tile 0 is the first column of tile 1.
        assert_eq!(at(BORDER + TILE, BORDER), [128, 0]);
        let right = window(&level, n, 1, 0);
        assert_eq!(&right[((BORDER * SLOT + SLOT - 1) * 4) as usize..][..2], [3, 0]);
    }

    #[test]
    fn pages_follow_mat1_tiles_and_validate() {
        let mut stream = b"MAT1".to_vec();
        for v in [0u32, 64, 32, 1, 1, 0] {
            stream.extend_from_slice(&v.to_le_bytes());
        }
        stream.extend([9, 9]);
        let mut all = vec![];
        for (l, x, y) in pages(1024) {
            all.extend(fake_page(1024, l, x, y));
        }
        stream.extend(&all);
        assert_eq!(virtual_part(&stream), &all[..]);
        assert!(virtual_part(&stream[..30]).is_empty());
        let pages = stream_pages(&stream).unwrap();
        assert_eq!(check_pages(&pages, 32).unwrap(), Some(1024));
        assert!(check_pages(&pages[1..], 32).is_err());
        assert!(check_pages(&pages, 0).is_err());
        assert_eq!(pages[3].planes[3 * PLANES as usize], &[3, 3, 3]);
        // The MAT1 reader stops before the pages.
        assert_eq!(super::super::parse(&stream).unwrap().len(), 1);
    }

    #[test]
    fn page_rejects_unknown_layouts_and_truncation() {
        let good = fake_page(2048, 1, 0, 0);
        assert!(page(&good).is_ok());
        let mut planes = good.clone();
        planes[28..32].copy_from_slice(&5u32.to_le_bytes());
        assert!(page(&planes).unwrap_err().contains("planes"));
        assert!(page(&good[..good.len() - 1]).is_err());
        let mut outside = good.clone();
        outside[12..16].copy_from_slice(&4u32.to_le_bytes());
        assert!(page(&outside).is_err());
        let mut level = good;
        level[8..12].copy_from_slice(&2u32.to_le_bytes());
        assert!(page(&level).is_err());
    }

    #[test]
    fn relief_pages_carry_a_fourth_plane_and_never_mix_with_pairs() {
        let bytes = relief_page(1024, 0, 1, 0);
        let (relief, rest) = page(&bytes).unwrap();
        assert!(rest.is_empty());
        assert_eq!(relief.layout, RELIEF_PLANES);
        assert_eq!(relief.planes[RELIEF_PLANES as usize + 3], &[5; 4]);
        let mut mixed = vec![];
        for (n, (l, x, y)) in pages(1024).enumerate() {
            mixed.extend(if n == 2 { fake_page(1024, l, x, y) } else { relief_page(1024, l, x, y) });
        }
        assert!(check_pages(&stream_pages_raw(&mixed), 32).is_err());
        let whole: Vec<u8> = pages(1024).flat_map(|(l, x, y)| relief_page(1024, l, x, y)).collect();
        assert_eq!(check_pages(&stream_pages_raw(&whole), 32).unwrap(), Some(1024));
    }
    fn stream_pages_raw(mut bytes: &[u8]) -> Vec<Page<'_>> {
        let mut out = vec![];
        while !bytes.is_empty() {
            let (p, rest) = page(bytes).unwrap();
            out.push(p);
            bytes = rest;
        }
        out
    }
}
