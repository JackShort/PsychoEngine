//! Build-time glyph masks for restricted source assets. The player keeps only
//! shaping metadata and alpha masks. No raw font file or outlines are shipped.
use super::{Face, Result, outline::Outlines};
use std::rc::Rc;
const MAGIC: &[u8] = b"UIRG0001";
const MAX_CODEPOINTS: u32 = 262_144;
const MAX_MASK_EDGE: usize = 4096;
const MAX_EM: u16 = 256;

/// Where a mask lies around the pen, in whole pixels. Y goes up.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Metrics {
    pub xmin: i32,
    pub ymin: i32,
    pub width: usize,
    pub height: usize,
}
#[derive(Clone)]
struct Glyph {
    origin: [i16; 2],
    size: [u16; 2],
    offset: usize,
}
pub struct Bitmap {
    em: u16,
    glyphs: Vec<Glyph>,
    charset: Vec<(u32, u16)>,
    pixels: Vec<u8>,
}
pub enum Raster {
    Native(Outlines),
    Masks(Bitmap),
}
impl Raster {
    pub fn glyph_count(&self) -> u16 {
        match self {
            Self::Native(face) => face.count(),
            Self::Masks(face) => face.glyphs.len() as u16,
        }
    }
    pub fn lookup_glyph_index(&self, ch: char) -> u16 {
        match self {
            Self::Native(face) => face.index(ch),
            Self::Masks(face) => face
                .charset
                .binary_search_by_key(&(ch as u32), |x| x.0)
                .ok()
                .map_or(0, |i| face.charset[i].1),
        }
    }
    pub fn metrics_indexed(&self, id: u16, px: f32) -> Metrics {
        match self {
            Self::Native(face) => face.metrics(id, px),
            Self::Masks(face) => face.metrics(id, px),
        }
    }
    pub fn rasterize_indexed(&self, id: u16, px: f32) -> (Metrics, Vec<u8>) {
        match self {
            Self::Native(face) => face.mask(id, px),
            Self::Masks(face) => face.render(id, px),
        }
    }
    pub fn load(bytes: Vec<u8>, name: &str) -> Result<(Rc<Vec<u8>>, Self)> {
        if let Some(input) = bytes.strip_prefix(MAGIC) {
            let (layout, bitmap) = Bitmap::read(input)?;
            return Ok((Rc::new(layout), Self::Masks(bitmap)));
        }
        let bytes = Rc::new(bytes);
        let outlines = Outlines::new(bytes.clone(), name)?;
        Ok((bytes, Self::Native(outlines)))
    }
}
fn take<'a>(bytes: &mut &'a [u8], size: usize) -> Result<&'a [u8]> {
    let (data, rest) = bytes
        .split_at_checked(size)
        .ok_or("truncated glyph package")?;
    *bytes = rest;
    Ok(data)
}
fn short(bytes: &mut &[u8]) -> Result<u16> {
    Ok(u16::from_le_bytes(take(bytes, 2)?.try_into().unwrap()))
}
fn word(bytes: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(take(bytes, 4)?.try_into().unwrap()))
}
impl Bitmap {
    fn read(mut bytes: &[u8]) -> Result<(Vec<u8>, Self)> {
        let em = short(&mut bytes)?;
        let count = short(&mut bytes)?;
        let codes = word(&mut bytes)?;
        let size = word(&mut bytes)?;
        if !(32..=MAX_EM).contains(&em)
            || count == 0
            || codes > MAX_CODEPOINTS
        {
            return Err("invalid font mask limits".into());
        }
        let shaping = take(&mut bytes, size as usize)?.to_vec();
        let face = Face::from_slice(&shaping, 0).ok_or("unable to read glyph advances")?;
        if face.number_of_glyphs() != count || face.units_per_em() == 0 {
            return Err("shaping table mismatch".into());
        }
        let mut charset = Vec::with_capacity(codes as usize);
        let mut last = None;
        for _ in 0..codes {
            let cp = word(&mut bytes)?;
            let glyph = short(&mut bytes)?;
            if char::from_u32(cp).is_none() || last.is_some_and(|k| cp <= k) || glyph >= count {
                return Err("invalid glyph mapping".into());
            }
            charset.push((cp, glyph));
            last = Some(cp);
        }
        let mut glyphs = Vec::with_capacity(count as usize);
        let mut offset = 0;
        for _ in 0..count {
            let origin = [short(&mut bytes)? as i16, short(&mut bytes)? as i16];
            let size = [short(&mut bytes)?, short(&mut bytes)?];
            if size.iter().any(|n| usize::from(*n) > MAX_MASK_EDGE) {
                return Err("oversize glyph".into());
            }
            glyphs.push(Glyph {
                origin,
                size,
                offset,
            });
            offset += size[0] as usize * size[1] as usize;
            if offset > super::MAX_FONT_BYTES {
                return Err("mask budget exceeded".into());
            }
        }
        if bytes.len() != offset {
            return Err("glyph payload size mismatch".into());
        }
        Ok((
            shaping,
            Self {
                em,
                glyphs,
                charset,
                pixels: bytes.to_vec(),
            },
        ))
    }
    fn metrics(&self, id: u16, px: f32) -> Metrics {
        let Some(g) = self.glyphs.get(id as usize) else {
            return Metrics::default();
        };
        if g.size.contains(&0) || !(0.01..=MAX_MASK_EDGE as f32).contains(&px) {
            return Metrics::default();
        }
        let scale = px / self.em as f32;
        let [x, y] = g.origin.map(|i| i as f32 * scale);
        let [w, h] = g.size.map(|i| i as f32 * scale);
        Metrics {
            xmin: x.floor() as i32,
            ymin: y.floor() as i32,
            width: ((x + w).ceil() - x.floor()) as usize,
            height: ((y + h).ceil() - y.floor()) as usize,
        }
    }
    fn render(&self, id: u16, px: f32) -> (Metrics, Vec<u8>) {
        let m = self.metrics(id, px);
        if m.width == 0
            || m.height == 0
            || m.width > MAX_MASK_EDGE
            || m.height > MAX_MASK_EDGE
        {
            return (Metrics::default(), vec![]);
        }
        let g = &self.glyphs[id as usize];
        let [w, h] = g.size.map(usize::from);
        let step = self.em as f32 / px;
        let left = m.xmin as f32 * step - g.origin[0] as f32;
        let top = g.origin[1] as f32 + h as f32 - (m.ymin as f32 + m.height as f32) * step;
        // Integrate the coverage of all source pixels under this destination
        // pixel. Sampling at the centre only would lose stems at small sizes.
        let mut mask = Vec::with_capacity(m.width * m.height);
        for y in 0..m.height {
            let y0 = top + y as f32 * step;
            let y1 = y0 + step;
            for x in 0..m.width {
                let x0 = left + x as f32 * step;
                let x1 = x0 + step;
                let mut sum = 0.;
                for j in y0.floor() as usize..h.min(y1.ceil() as usize) {
                    let wy = y1.min((j + 1) as f32) - y0.max(j as f32);
                    for i in x0.floor() as usize..w.min(x1.ceil() as usize) {
                        let wx = x1.min((i + 1) as f32) - x0.max(i as f32);
                        sum += self.pixels[g.offset + j * w + i] as f32 * wx * wy;
                    }
                }
                mask.push((sum / (step * step)).round() as u8);
            }
        }
        (m, mask)
    }
}

#[cfg(feature = "compiler")]
fn layout_tables(bytes: &[u8]) -> Result<Vec<u8>> {
    // Keep advances and substitutions. Do not include glyph outlines,
    // bitmaps, names, hint programs, embedded SVG, colour layers or metadata.
    let head = bytes.get(..12).ok_or("truncated font")?;
    let fields = u16::from_be_bytes([head[4], head[5]]) as usize;
    if fields > 1024 {
        return Err("font table budget exceeded".into());
    }
    let mut keep = Vec::new();
    for k in 0..fields {
        let offset = 12 + 16 * k;
        let dir = bytes
            .get(offset..offset + 16)
            .ok_or("truncated font directory")?;
        let tag: &[u8; 4] = dir[..4].try_into().unwrap();
        if !matches!(
            tag,
            b"head"
                | b"hhea"
                | b"hmtx"
                | b"maxp"
                | b"GSUB"
                | b"GPOS"
                | b"GDEF"
                | b"cmap"
                | b"kern"
                | b"OS/2"
                | b"vhea"
                | b"vmtx"
                | b"BASE"
        ) {
            continue;
        }
        let start = u32::from_be_bytes(dir[8..12].try_into().unwrap()) as usize;
        let len = u32::from_be_bytes(dir[12..16].try_into().unwrap()) as usize;
        let data = bytes
            .get(start..)
            .and_then(|r| r.get(..len))
            .ok_or("truncated font table")?;
        keep.push((dir, data));
    }
    if keep.is_empty() {
        return Err("missing font layout metadata".into());
    }
    let mut out = vec![0; 12 + keep.len() * 16];
    out[0..4].copy_from_slice(&0x00010000u32.to_be_bytes());
    let n = keep.len() as u16;
    let order = n.ilog2() as u16;
    let bytes = (1u16 << order) * 16;
    for (i, v) in [n, bytes, order, n * 16 - bytes].into_iter().enumerate() {
        out[4 + i * 2..6 + i * 2].copy_from_slice(&v.to_be_bytes())
    }
    for (j, (entry, data)) in keep.into_iter().enumerate() {
        let p = 12 + j * 16;
        let start = out.len() as u32;
        out[p..p + 16].copy_from_slice(entry);
        out[p + 8..p + 12].copy_from_slice(&start.to_be_bytes());
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0)
        }
        if out.len() > super::MAX_FONT_BYTES {
            return Err("layout tables too large".into());
        }
    }
    Ok(out)
}
/// The glyphs that a character or a substitution leads to. Many fonts hold
/// others that no text can show.
#[cfg(feature = "compiler")]
fn reachable(face: &Face, charset: &[(u32, u16)]) -> std::collections::HashSet<u16> {
    use rustybuzz::ttf_parser::{gsub::{SingleSubstitution, SubstitutionSubtable as Table}, opentype_layout::Coverage};
    let mut all: std::collections::HashSet<u16> = charset.iter().map(|(_, id)| *id).collect();
    all.insert(0);
    let lookups = face.tables().gsub.into_iter().flat_map(|gsub| gsub.lookups);
    for table in lookups.flat_map(|l| l.subtables.into_iter::<Table>()) {
        match table {
            Table::Single(SingleSubstitution::Format1 { coverage, delta }) => {
                let to = |id: u16| id.wrapping_add_signed(delta);
                match coverage {
                    Coverage::Format1 { glyphs } => all.extend(glyphs.into_iter().map(|id| to(id.0))),
                    Coverage::Format2 { records } => all.extend(records.into_iter().flat_map(|r| r.start.0..=r.end.0).map(to)),
                }
            }
            Table::Single(SingleSubstitution::Format2 { substitutes, .. }) => all.extend(substitutes.into_iter().map(|id| id.0)),
            Table::Multiple(t) => all.extend(t.sequences.into_iter().flat_map(|s| s.substitutes).map(|id| id.0)),
            Table::Alternate(t) => all.extend(t.alternate_sets.into_iter().flat_map(|s| s.alternates).map(|id| id.0)),
            Table::Ligature(t) => all.extend(t.ligature_sets.into_iter().flatten().map(|l| l.glyph.0)),
            Table::ReverseChainSingle(t) => all.extend(t.substitutes.into_iter().map(|id| id.0)),
            _ => {}
        }
    }
    all
}
#[cfg(feature = "compiler")]
pub fn bake(bytes: &[u8], em: u16) -> Result<Vec<u8>> {
    if bytes.len() > super::MAX_FONT_BYTES || !(32..=MAX_EM).contains(&em) {
        return Err(format!(
            "expected at most {} MiB and 32–{MAX_EM} pixels per em",
            super::MAX_FONT_BYTES >> 20
        ));
    }
    let layout = layout_tables(bytes)?;
    let (_, Raster::Native(font)) = Raster::load(bytes.to_vec(), "source")? else {
        return Err("expected TTF or OTF data".into());
    };
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&em.to_le_bytes());
    out.extend_from_slice(&font.count().to_le_bytes());
    let charset = ('\0'..=char::MAX)
        .map(|c| (c as u32, font.index(c)))
        .filter(|(_, id)| *id != 0)
        .collect::<Vec<_>>();
    out.extend_from_slice(&(charset.len() as u32).to_le_bytes());
    out.extend_from_slice(&(layout.len() as u32).to_le_bytes());
    out.extend_from_slice(&layout);
    for (cp, gid) in &charset {
        out.extend_from_slice(&cp.to_le_bytes());
        out.extend_from_slice(&gid.to_le_bytes());
    }
    let face = Face::from_slice(bytes, 0).ok_or("invalid font data")?;
    let shown = reachable(&face, &charset);
    let mut mask = Vec::new();
    for i in 0..font.count() {
        let m = if shown.contains(&i) { font.metrics(i, em as f32) } else { Metrics::default() };
        if m.width > MAX_MASK_EDGE
            || m.height > MAX_MASK_EDGE
            || i16::try_from(m.xmin).is_err()
            || i16::try_from(m.ymin).is_err()
        {
            return Err("oversize glyph".into());
        }
        if mask.len() + m.width * m.height + out.len() + 8 > super::MAX_FONT_BYTES {
            return Err(format!(
                "glyph package exceeds {} MiB. Reduce settings.pixelsPerEm",
                super::MAX_FONT_BYTES >> 20
            ));
        }
        for x in [
            m.xmin as u16,
            m.ymin as u16,
            m.width as u16,
            m.height as u16,
        ] {
            out.extend_from_slice(&x.to_le_bytes())
        }
        if m.width > 0 && m.height > 0 {
            mask.extend(font.mask(i, em as f32).1);
        }
    }
    out.extend(mask);
    Bitmap::read(&out[MAGIC.len()..])?;
    Ok(out)
}
#[cfg(all(test, feature = "compiler"))]
mod tests {
    use super::*;
    use crate::{layout::Text, text::Fonts};
    #[test]
    fn masks_keep_advances_and_do_not_include_glyph_outlines() {
        let raw = epaint_default_fonts::UBUNTU_LIGHT;
        let packed = bake(raw, 48).unwrap();
        let mut scalable = Fonts::default();
        scalable.add("system", raw.to_vec()).unwrap();
        let mut atlas = Fonts::default();
        atlas.add("system", packed.clone()).unwrap();
        let layout = &atlas.faces[0].bytes;
        let count = u16::from_be_bytes(layout[4..6].try_into().unwrap()) as usize;
        for chunk in layout[12..12 + 16 * count].chunks_exact(16) {
            assert!(!matches!(
                &chunk[..4],
                b"glyf" | b"loca" | b"CFF " | b"CFF2" | b"name"
            ))
        }
        let text = "À l’été, WAVE 2 — ação";
        for size in [10., 15., 26., 48., 74.] {
            let style = Text {
                size,
                line: size * 1.25,
                wrap: true,
                lang: "fr".into(),
                ..Default::default()
            };
            let a = scalable.paragraph(text, &style, 218.);
            let b = atlas.paragraph(text, &style, 218.);
            assert_eq!(a.missing, b.missing);
            assert_eq!(a.size, b.size);
            for (row, other) in a.lines.iter().zip(&b.lines) {
                assert_eq!(row.width, other.width);
                assert_eq!(row.glyphs.len(), other.glyphs.len());
                for (glyph, actual) in row.glyphs.iter().zip(&other.glyphs) {
                    assert_eq!(glyph.index, actual.index);
                    assert_eq!(glyph.pos, actual.pos);
                }
            }
            let face = &atlas.faces[0].raster;
            let id = face.lookup_glyph_index('À');
            let ink = |face: &Raster| {
                face.rasterize_indexed(id, size)
                    .1
                    .into_iter()
                    .map(f32::from)
                    .sum::<f32>()
            };
            assert!(id != 0);
            let ratio = ink(face) / ink(&scalable.faces[0].raster);
            assert!((0.93..1.07).contains(&ratio), "{ratio} at {size}");
        }
        for n in [0, 1, 7, 8, 10, 11, 18, 1024, packed.len() - 1] {
            assert!(Fonts::default().add("bad", packed[..n].to_vec()).is_err())
        }
    }
}
