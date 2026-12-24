//! Shared Unicode layout. Rustybuzz supplies advances and positioned glyphs.
//! Bidi runs and line-breaking are computed before any rendering occurs.
use super::{Map, Result, Set, layout::Text};
use rustybuzz::{Direction, Face, GlyphBuffer, Language, Script, ShapePlan, UnicodeBuffer};
use std::{ops::Range, rc::Rc};
use unicode_bidi::{BidiInfo, Level};
use unicode_segmentation::UnicodeSegmentation;
mod atlas;
mod rich;
pub use rich::{OBJECT, Run, Style};
pub use atlas::Raster;
#[cfg(feature = "compiler")]
pub use atlas::bake;

pub const MAX_FONT_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_FACES: usize = crate::package::MAX_FONTS + 1;
pub const MAX_CACHE_ENTRIES: usize = 8192;
pub const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
pub struct Font {
    pub name: String,
    bytes: Vec<u8>,
    pub raster: Raster,
}
/// Shapes the pieces of one paragraph. To read a face and to plan for a script
/// takes far longer than to shape a word, and an ideograph is a word.
struct Shapes<'a> {
    fonts: &'a [Font],
    faces: Vec<Option<Face<'a>>>,
    plans: Vec<(usize, Direction, Script, Option<Language>, ShapePlan)>,
}
impl<'a> Shapes<'a> {
    fn new(fonts: &'a [Font]) -> Self {
        Self { fonts, faces: vec![None; fonts.len()], plans: vec![] }
    }
    fn face(&mut self, font: usize) -> &Face<'a> {
        self.faces[font].get_or_insert_with(|| Face::from_slice(&self.fonts[font].bytes, 0).unwrap())
    }
    fn shape(&mut self, font: usize, text: &str, rtl: bool, lang: &str) -> GlyphBuffer {
        let direction = if rtl { Direction::RightToLeft } else { Direction::LeftToRight };
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.set_direction(direction);
        if let Ok(lang) = lang.parse() {
            buffer.set_language(lang)
        }
        buffer.guess_segment_properties();
        let (script, lang) = (buffer.script(), buffer.language());
        let known = self.plans.iter().position(|p| (p.0, p.1, p.2) == (font, direction, script) && p.3 == lang);
        let at = known.unwrap_or_else(|| {
            let named = (script != rustybuzz::script::UNKNOWN).then_some(script);
            let plan = ShapePlan::new(self.face(font), direction, named, lang.as_ref(), &[]);
            self.plans.push((font, direction, script, lang, plan));
            self.plans.len() - 1
        });
        rustybuzz::shape_with_plan(self.faces[font].as_ref().unwrap(), &self.plans[at].4, buffer)
    }
}
#[derive(Clone, Default, Debug)]
pub struct Glyph {
    pub font: usize,
    pub index: u16,
    /// Index into the paragraph's inline styles. Plain text uses zero.
    pub run: u16,
    pub pos: [f32; 2],
}
#[derive(Clone, Default, Debug)]
pub struct Line {
    pub width: f32,
    pub height: f32,
    pub glyphs: Vec<Glyph>,
    /// Inline images of a rich paragraph, positioned like glyphs.
    pub icons: Vec<Icon>,
    /// Logical UTF-8 offsets with visual pen coordinates. Only editable
    /// lines retain this data. The leading edge is on the right in RTL runs.
    /// Offsets are absolute within the paragraph.
    pub(crate) clusters: Vec<Cluster>,
    /// Source bytes this visual line owns, without its hard line break. A
    /// soft wrap keeps the hanging spaces after `shaped` in the range.
    pub(crate) range: Range<usize>,
    pub(crate) shaped: usize,
}
#[derive(Clone, Debug)]
pub struct Icon {
    pub run: u16,
    pub pos: [f32; 2],
    pub size: [f32; 2],
}
#[derive(Clone, Debug)]
pub(crate) struct Cluster {
    pub byte: usize,
    pub from: f32,
    pub to: f32,
}
#[derive(Clone, Default, Debug)]
pub struct Paragraph {
    pub size: [f32; 2],
    pub lines: Vec<Line>,
    pub missing: Set<char>,
    /// Per-run paint for rich text. Empty for a single-style paragraph.
    pub styles: Vec<Style>,
}
#[derive(Clone)]
struct ParaKey {
    text: String,
    size_bits: u32,
    line_bits: u32,
    letter_bits: u32,
    family: String,
    weight: u16,
    wrap: bool,
    editable: bool,
    rtl: bool,
    align: String,
    lang: String,
    w_centi: i64,
}
impl ParaKey {
    fn hash_parts(text: &str, style: &Text, w_centi: i64) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        style.size.to_bits().hash(&mut h);
        style.line.to_bits().hash(&mut h);
        style.letter.to_bits().hash(&mut h);
        style.family.hash(&mut h);
        style.weight.hash(&mut h);
        style.wrap.hash(&mut h);
        style.editable.hash(&mut h);
        style.rtl.hash(&mut h);
        style.align.hash(&mut h);
        style.lang.hash(&mut h);
        w_centi.hash(&mut h);
        h.finish()
    }
    fn matches(&self, text: &str, style: &Text, w_centi: i64) -> bool {
        self.w_centi == w_centi
            && self.size_bits == style.size.to_bits()
            && self.line_bits == style.line.to_bits()
            && self.letter_bits == style.letter.to_bits()
            && self.weight == style.weight
            && self.wrap == style.wrap
            && self.editable == style.editable
            && self.rtl == style.rtl
            && self.text == text
            && self.family == style.family
            && self.align == style.align
            && self.lang == style.lang
    }
    fn from_parts(text: &str, style: &Text, w_centi: i64) -> Self {
        Self {
            text: text.to_owned(),
            size_bits: style.size.to_bits(),
            line_bits: style.line.to_bits(),
            letter_bits: style.letter.to_bits(),
            family: style.family.clone(),
            weight: style.weight,
            wrap: style.wrap,
            editable: style.editable,
            rtl: style.rtl,
            align: style.align.clone(),
            lang: style.lang.clone(),
            w_centi,
        }
    }
}
struct CachedPara {
    key: ParaKey,
    para: Rc<Paragraph>,
    bytes: usize,
    used: u64,
}
struct CachedRich {
    para: Rc<Paragraph>,
    bytes: usize,
    used: u64,
}
#[derive(Default)]
pub struct Fonts {
    pub faces: Vec<Font>,
    cache: std::collections::HashMap<u64, Vec<CachedPara>>,
    rich_cache: Map<String, CachedRich>,
    entries: usize,
    count: usize,
    stamp: u64,
}
impl Fonts {
    #[cfg(all(test, feature = "compiler"))]
    pub(crate) fn cache_entries(&self) -> usize {
        self.entries + self.rich_cache.len()
    }
    /// Evict the oldest half / least-recently-used entries when the shaping
    /// cache approaches its entry or byte budget instead of wiping the whole
    /// cache and causing a frame hitch.
    fn trim_cache(&mut self, incoming_bytes: usize) {
        let total_entries = self.entries + self.rich_cache.len();
        if total_entries < MAX_CACHE_ENTRIES
            && self.count.saturating_add(incoming_bytes) <= MAX_CACHE_BYTES
        {
            return;
        }
        let mut items: Vec<(u64, usize)> = Vec::with_capacity(total_entries);
        for bucket in self.cache.values() {
            for entry in bucket {
                items.push((entry.used, entry.bytes));
            }
        }
        for entry in self.rich_cache.values() {
            items.push((entry.used, entry.bytes));
        }
        if items.is_empty() {
            self.entries = 0;
            self.count = 0;
            return;
        }
        items.sort_unstable_by_key(|&(used, _)| used);
        let entry_target = if total_entries >= MAX_CACHE_ENTRIES {
            MAX_CACHE_ENTRIES / 2
        } else {
            total_entries
        };
        let byte_target = MAX_CACHE_BYTES
            .saturating_sub(incoming_bytes)
            .min(MAX_CACHE_BYTES / 2);
        let mut remaining_entries = items.len();
        let mut remaining_bytes = self.count;
        let mut evict = 0usize;
        while evict < items.len()
            && (remaining_entries > entry_target || remaining_bytes > byte_target)
        {
            remaining_entries -= 1;
            remaining_bytes = remaining_bytes.saturating_sub(items[evict].1);
            evict += 1;
        }
        if evict == 0 {
            return;
        }
        let cutoff = items[evict - 1].0;
        let mut removed_plain = 0usize;
        let mut removed_bytes = 0usize;
        self.cache.retain(|_, bucket| {
            bucket.retain(|entry| {
                if entry.used <= cutoff {
                    removed_plain += 1;
                    removed_bytes += entry.bytes;
                    false
                } else {
                    true
                }
            });
            !bucket.is_empty()
        });
        self.rich_cache.retain(|_, entry| {
            if entry.used <= cutoff {
                removed_bytes += entry.bytes;
                false
            } else {
                true
            }
        });
        self.entries = self.entries.saturating_sub(removed_plain);
        self.count = self.count.saturating_sub(removed_bytes);
    }
    /// The same portable face used when compiling a UI package. Host-side
    /// review sheets can shape labels without depending on system fonts.
    #[cfg(feature = "compiler")]
    pub fn portable() -> Result<Self> {
        let mut fonts = Self::default();
        fonts.add("system", epaint_default_fonts::UBUNTU_LIGHT.into())?;
        Ok(fonts)
    }
    pub fn add(&mut self, name: &str, bytes: Vec<u8>) -> Result<()> {
        if bytes.len() > MAX_FONT_BYTES
            || self.faces.len() >= MAX_FACES
            || self.faces.iter().any(|f| f.name == name)
            || name.is_empty()
            || name.len() > 256
        {
            return Err(format!("invalid or duplicate font {name}"));
        }
        let (bytes, raster) = Raster::load(bytes, name)?;
        self.faces.push(Font {
            name: name.into(),
            bytes,
            raster,
        });
        self.cache.clear();
        self.rich_cache.clear();
        self.entries = 0;
        self.count = 0;
        self.stamp = 0;
        Ok(())
    }
    pub fn paragraph(&mut self, text: &str, style: &Text, width: f32) -> Rc<Paragraph> {
        let w = if !style.wrap {
            f32::INFINITY
        } else {
            width.max(0.)
        };
        let w_centi = if w.is_finite() {
            (w * 100.0).round() as i64
        } else {
            i64::MAX
        };
        let hash = ParaKey::hash_parts(text, style, w_centi);
        if let Some(bucket) = self.cache.get_mut(&hash)
            && let Some(entry) = bucket
                .iter_mut()
                .find(|e| e.key.matches(text, style, w_centi))
        {
            self.stamp += 1;
            entry.used = self.stamp;
            return entry.para.clone();
        }
        let mut result = Paragraph::default();
        let preferred = style
            .family
            .split(',')
            .filter_map(|name| {
                self.faces
                    .iter()
                    .position(|f| f.name == name.trim().trim_matches(['\'', '"']))
            })
            .collect::<Vec<_>>();
        let fc = |ch: char| {
            preferred
                .iter()
                .copied()
                .chain(0..self.faces.len())
                .find(|i| self.faces[*i].raster.lookup_glyph_index(ch) != 0)
        };
        let mut missing = Set::new();
        let mut shapes = Shapes::new(&self.faces);
        let mut shape = |text: &str| -> Line {
            let mut line = Line::default();
            if text.is_empty() || self.faces.is_empty() {
                return line;
            }
            let bidi = BidiInfo::new(
                text,
                Some(if style.rtl {
                    Level::rtl()
                } else {
                    Level::ltr()
                }),
            );
            for para in &bidi.paragraphs {
                let (levels, runs) = bidi.visual_runs(para, para.range.clone());
                for run in runs {
                    if run.is_empty() {
                        continue;
                    }
                    let rtl = levels[run.start].is_rtl();
                    let mut spans = Vec::<(usize, Range<usize>)>::new();
                    for (pos, ch) in text[run.clone()].char_indices() {
                        let idx = fc(ch).unwrap_or_else(|| {
                            if !ch.is_control()
                                && !matches!(ch, '\u{200d}' | '\u{200c}' | '\u{fe0f}')
                            {
                                missing.insert(ch);
                            }
                            preferred.first().copied().unwrap_or(0)
                        });
                        let offset = run.start + pos;
                        let end = offset + ch.len_utf8();
                        if let Some((base, part)) = spans.last_mut()
                            && *base == idx
                        {
                            part.end = end
                        } else {
                            spans.push((idx, offset..end))
                        }
                    }
                    if rtl {
                        spans.reverse()
                    }
                    for (idx, part) in spans {
                        let glyphs = shapes.shape(idx, &text[part.clone()], rtl, &style.lang);
                        let face = shapes.face(idx);
                        let scale = style.size / face.units_per_em() as f32;
                        let baseline = (style.line
                            + (face.ascender() as f32 + face.descender() as f32) * scale)
                            * 0.5;
                        for (g, p) in glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()) {
                            let start = line.width;
                            let px = line.width + p.x_offset as f32 * scale;
                            let py = baseline - p.y_offset as f32 * scale;
                            line.glyphs.push(Glyph {
                                font: idx,
                                index: g.glyph_id as u16,
                                run: 0,
                                pos: [px, py],
                            });
                            if p.x_advance != 0 {
                                line.width += p.x_advance as f32 * scale + style.letter
                            }
                            if style.editable {
                                let byte = part.start + g.cluster as usize;
                                if let Some(last) =
                                    line.clusters.last_mut().filter(|c| c.byte == byte)
                                {
                                    if rtl {
                                        last.from = line.width;
                                    } else {
                                        last.to = line.width;
                                    }
                                } else {
                                    let (from, to) = if rtl {
                                        (line.width, start)
                                    } else {
                                        (start, line.width)
                                    };
                                    line.clusters.push(Cluster { byte, from, to });
                                }
                            }
                        }
                    }
                }
            }
            if !line.glyphs.is_empty() {
                line.width = (line.width - style.letter).max(0.)
            }
            if let Some(last) = line.clusters.last_mut() {
                if last.from > last.to {
                    last.from = line.width;
                } else {
                    last.to = line.width;
                }
                line.clusters.sort_unstable_by_key(|c| c.byte);
            }
            line
        };
        for hard in text.split('\n') {
            let base = hard.as_ptr() as usize - text.as_ptr() as usize;
            let mut push = |mut line: Line, part: Range<usize>, shaped: usize| {
                for c in &mut line.clusters {
                    c.byte += base + part.start
                }
                line.range = base + part.start..base + part.end;
                line.shaped = base + shaped;
                line.height = style.line;
                result.lines.push(line);
            };
            let full = shape(hard);
            if full.width <= w + 0.01 || hard.is_empty() {
                push(full, 0..hard.len(), hard.len());
                continue;
            }
            let mut start = 0;
            let mut previous = 0;
            let mut advance = 0.;
            for (i, _) in unicode_linebreak::linebreaks(hard) {
                let unit = &hard[previous..i];
                let piece = shape(unit);
                let end_space = if unit.ends_with(' ') {
                    shape(" ").width
                } else {
                    0.
                };
                if advance + piece.width - end_space > w + 0.01 && start < previous {
                    let kept = hard[start..previous].trim_end();
                    push(shape(kept), start..previous, start + kept.len());
                    start = previous;
                    advance = 0.;
                }
                if style.editable && piece.width - end_space > w + 0.01 {
                    // An editor must keep its caret in view, so one unbroken
                    // word wider than the field wraps between graphemes.
                    // Labels keep overflowing, as they always have.
                    advance = 0.;
                    for (j, g) in unit.grapheme_indices(true) {
                        let step = shape(g).width + style.letter;
                        let at = previous + j;
                        if advance + step > w + 0.01 && start < at && !g.trim_end().is_empty() {
                            push(shape(&hard[start..at]), start..at, at);
                            start = at;
                            advance = 0.;
                        }
                        advance += step;
                    }
                } else {
                    advance += piece.width;
                }
                previous = i;
            }
            if start < hard.len() {
                let kept = hard[start..].trim_end();
                push(shape(kept), start..hard.len(), start + kept.len())
            }
        }
        result.missing = missing;
        result.size = [
            result
                .lines
                .iter()
                .map(|l| l.width)
                .fold(0., f32::max)
                .ceil(),
            (result.lines.len() as f32 * style.line).ceil(),
        ];
        let result = Rc::new(result);
        if text.len() <= MAX_CACHE_BYTES {
            self.trim_cache(text.len());
            self.stamp += 1;
            self.entries += 1;
            self.count += text.len();
            self.cache.entry(hash).or_default().push(CachedPara {
                key: ParaKey::from_parts(text, style, w_centi),
                para: result.clone(),
                bytes: text.len(),
                used: self.stamp,
            });
        }
        result
    }
}
#[cfg(all(test, feature = "compiler"))]
#[test]
fn shape_wrap_and_report() {
    let mut f = Fonts::default();
    f.add("system", epaint_default_fonts::UBUNTU_LIGHT.into())
        .unwrap();
    let s = Text {
        size: 18.,
        line: 22.,
        wrap: true,
        lang: "en".into(),
        ..Default::default()
    };
    let a = f.paragraph("Carried items", &s, 500.);
    assert!(a.size[0] > 48. && a.lines.len() == 1);
    let b = f.paragraph("Carried items", &s, 60.);
    assert_eq!(b.lines.len(), 2);
    assert!(
        f.paragraph("A\u{10ffff}", &s, 64.)
            .missing
            .contains(&'\u{10ffff}')
    );
}
