//! Shared Unicode layout. Rustybuzz supplies advances and positioned glyphs.
//! Bidi runs and line-breaking are computed before any rendering occurs.
use super::{Map, Result, Set, layout::Text};
use rustybuzz::{Direction, Face, GlyphBuffer, Language, Script, ShapePlan, UnicodeBuffer};
use std::{ops::Range, rc::Rc};
use unicode_bidi::{BidiInfo, Level};
use unicode_segmentation::UnicodeSegmentation;
mod atlas;
mod outline;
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
    bytes: Rc<Vec<u8>>,
    pub raster: Raster,
}
/// Shapes the pieces of one paragraph. To read a face and to plan for a script
/// takes far longer than to shape a word, and an ideograph is a word.
struct Shapes<'a> {
    fonts: &'a [Font],
    faces: Vec<Option<Face<'a>>>,
    /// Its memory serves the next piece. A new one costs more than a word.
    buffer: UnicodeBuffer,
    plans: Vec<(usize, Direction, Script, Option<Language>, ShapePlan)>,
}
impl<'a> Shapes<'a> {
    fn new(fonts: &'a [Font]) -> Self {
        Self { fonts, faces: vec![None; fonts.len()], buffer: UnicodeBuffer::new(), plans: vec![] }
    }
    fn face(&mut self, font: usize) -> &Face<'a> {
        self.faces[font].get_or_insert_with(|| Face::from_slice(&self.fonts[font].bytes, 0).unwrap())
    }
    /// The script that the shaper takes a text for, if its characters tell.
    fn script(&mut self, text: &str) -> Option<Script> {
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let script = buffer.script();
        buffer.clear();
        self.buffer = buffer;
        (script != rustybuzz::script::UNKNOWN).then_some(script)
    }
    /// Without a script it is the one that the text is taken for.
    fn shape(&mut self, font: usize, text: &str, rtl: bool, lang: &str, script: Option<Script>) -> GlyphBuffer {
        let direction = if rtl { Direction::RightToLeft } else { Direction::LeftToRight };
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.push_str(text);
        buffer.set_direction(direction);
        if let Ok(lang) = lang.parse() {
            buffer.set_language(lang)
        }
        if let Some(script) = script {
            buffer.set_script(script)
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
    /// Give back what `shape` returned.
    fn done(&mut self, glyphs: GlyphBuffer) {
        self.buffer = glyphs.clear();
    }
}
/// A glyph as the shaper left it, in units of its font.
struct Shaped {
    byte: usize,
    index: u16,
    advance: i32,
    offset: [i32; 2],
    /// The text before it can go without a change to this glyph or the next.
    clean: bool,
}
fn shaped(glyphs: &GlyphBuffer) -> impl Iterator<Item = Shaped> {
    glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()).map(|(g, p)| Shaped {
        byte: g.cluster as usize,
        index: g.glyph_id as u16,
        advance: p.x_advance,
        offset: [p.x_offset, p.y_offset],
        clean: !g.unsafe_to_break(),
    })
}
/// Shapes the lines of a paragraph in one style. Most lines are shaped once as
/// a whole, and their words and wrapped parts cut out of that, wherever the
/// shaper says that a cut changes nothing.
struct Plain<'a> {
    shapes: Shapes<'a>,
    style: &'a Text,
    preferred: Vec<usize>,
    missing: Set<char>,
    /// The line that `line` and `width` take their ranges from.
    text: &'a str,
    /// Its font, if there is one for all of it and it runs from left to right.
    font: Option<usize>,
    /// The line in each script that one of its parts begins with.
    whole: Vec<(Script, Vec<Shaped>)>,
}
impl<'a> Plain<'a> {
    fn face(&mut self, ch: char) -> usize {
        let fonts = self.shapes.fonts;
        let mut order = self.preferred.iter().copied().chain(0..fonts.len());
        order.find(|i| fonts[*i].raster.lookup_glyph_index(ch) != 0).unwrap_or_else(|| {
            if !ch.is_control() && !matches!(ch, '\u{200d}' | '\u{200c}' | '\u{fe0f}') {
                self.missing.insert(ch);
            }
            self.preferred.first().copied().unwrap_or(0)
        })
    }
    fn begin(&mut self, text: &'a str) {
        self.text = text;
        self.whole.clear();
        self.font = None;
        if !self.style.rtl && text.chars().all(left_to_right) && !self.shapes.fonts.is_empty() {
            let mut fonts = text.chars().map(|ch| self.face(ch)).collect::<Vec<_>>();
            fonts.dedup();
            self.font = (fonts.len() == 1).then(|| fonts[0]);
        }
    }
    /// The glyphs of a part of the line, if it can be cut out of the whole.
    fn cut(&mut self, part: &Range<usize>) -> Option<&[Shaped]> {
        let font = self.font?;
        let script = self.shapes.script(&self.text[part.clone()])?;
        let known = self.whole.iter().position(|(s, _)| *s == script);
        let at = known.unwrap_or_else(|| {
            let glyphs = self.shapes.shape(font, self.text, false, &self.style.lang, Some(script));
            self.whole.push((script, shaped(&glyphs).collect()));
            self.shapes.done(glyphs);
            self.whole.len() - 1
        });
        let glyphs = &self.whole[at].1;
        let [from, to] = [part.start, part.end].map(|byte| {
            let at = glyphs.partition_point(|g| g.byte < byte);
            let edge = byte == 0 || byte == self.text.len();
            (edge || glyphs.get(at).is_some_and(|g| g.byte == byte && g.clean)).then_some(at)
        });
        glyphs.get(from?..to?).filter(|g| !g.is_empty())
    }
    /// How wide a part of the line is on its own.
    fn width(&mut self, part: Range<usize>) -> f32 {
        let Some(font) = self.font else { return self.shape(&self.text[part]).width };
        let (scale, _) = self.scale(font);
        let letter = self.style.letter;
        let Some(glyphs) = self.cut(&part) else { return self.shape(&self.text[part]).width };
        let steps = glyphs.iter().filter(|g| g.advance != 0);
        (steps.fold(0., |width, g| width + (g.advance as f32 * scale + letter)) - letter).max(0.)
    }
    /// A part of the line as a line of its own. Its bytes count from its start.
    fn line(&mut self, part: Range<usize>) -> Line {
        let Some(font) = self.font else { return self.shape(&self.text[part]) };
        let scale = self.scale(font);
        let style = self.style;
        let Some(glyphs) = self.cut(&part) else { return self.shape(&self.text[part]) };
        let mut line = Line::default();
        line.glyphs.reserve_exact(glyphs.len());
        for g in glyphs {
            line.add(font, scale, style, false, g, g.byte - part.start);
        }
        line.finish(style);
        line
    }
    /// Pixels per unit of a font, and how far below the top its baseline sits.
    fn scale(&mut self, font: usize) -> (f32, f32) {
        let style = self.style;
        let face = self.shapes.face(font);
        let scale = style.size / face.units_per_em() as f32;
        (scale, (style.line + (face.ascender() as f32 + face.descender() as f32) * scale) * 0.5)
    }
    fn shape(&mut self, text: &str) -> Line {
        let mut line = Line::default();
        if text.is_empty() || self.shapes.fonts.is_empty() {
            return line;
        }
        for (run, rtl) in directions(text, self.style.rtl) {
            let mut spans = Vec::<(usize, Range<usize>)>::new();
            for (pos, ch) in text[run.clone()].char_indices() {
                let font = self.face(ch);
                let offset = run.start + pos;
                let end = offset + ch.len_utf8();
                if let Some((base, part)) = spans.last_mut()
                    && *base == font
                {
                    part.end = end
                } else {
                    spans.push((font, offset..end))
                }
            }
            if rtl {
                spans.reverse()
            }
            for (font, part) in spans {
                let glyphs = self.shapes.shape(font, &text[part.clone()], rtl, &self.style.lang, None);
                let scale = self.scale(font);
                for g in shaped(&glyphs) {
                    line.add(font, scale, self.style, rtl, &g, part.start + g.byte);
                }
                self.shapes.done(glyphs);
            }
        }
        line.finish(self.style);
        line
    }
}
/// Characters that run from left to right, or that follow such text. The
/// ranges hold no others, but not all of them.
fn left_to_right(ch: char) -> bool {
    match ch {
        '\n' | '\r' | '\u{1c}'..='\u{1e}' | '\u{85}' => false,
        '\0'..'\u{590}' | '\u{2010}'..='\u{2027}' | '\u{2e80}'..='\u{d7ff}' | '\u{ff00}'..='\u{ffef}' => true,
        _ => false,
    }
}
/// The parts of a text that run in one direction, from left to right as they
/// are seen, and whether each runs from right to left.
fn directions(text: &str, rtl: bool) -> Vec<(Range<usize>, bool)> {
    if !rtl && text.chars().all(left_to_right) {
        return vec![(0..text.len(), false)];
    }
    let bidi = BidiInfo::new(text, Some(if rtl { Level::rtl() } else { Level::ltr() }));
    let mut all = vec![];
    for para in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(para, para.range.clone());
        all.extend(runs.into_iter().filter(|r| !r.is_empty()).map(|r| (r.clone(), levels[r.start].is_rtl())));
    }
    all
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
impl Line {
    /// Set a glyph behind the others. `byte` is where its text begins.
    fn add(&mut self, font: usize, (scale, baseline): (f32, f32), style: &Text, rtl: bool, g: &Shaped, byte: usize) {
        let start = self.width;
        self.glyphs.push(Glyph {
            font,
            index: g.index,
            run: 0,
            pos: [start + g.offset[0] as f32 * scale, baseline - g.offset[1] as f32 * scale],
        });
        if g.advance != 0 {
            self.width += g.advance as f32 * scale + style.letter
        }
        if !style.editable {
            return;
        }
        if let Some(last) = self.clusters.last_mut().filter(|c| c.byte == byte) {
            if rtl {
                last.from = self.width;
            } else {
                last.to = self.width;
            }
        } else {
            let (from, to) = if rtl { (self.width, start) } else { (start, self.width) };
            self.clusters.push(Cluster { byte, from, to });
        }
    }
    fn finish(&mut self, style: &Text) {
        if !self.glyphs.is_empty() {
            self.width = (self.width - style.letter).max(0.)
        }
        if let Some(last) = self.clusters.last_mut() {
            if last.from > last.to {
                last.from = self.width;
            } else {
                last.to = self.width;
            }
            self.clusters.sort_unstable_by_key(|c| c.byte);
        }
    }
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
        let mut plain = Plain {
            shapes: Shapes::new(&self.faces),
            style,
            preferred,
            missing: Set::new(),
            text: "",
            font: None,
            whole: vec![],
        };
        let mut space = None;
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
            plain.begin(hard);
            let full = plain.line(0..hard.len());
            if full.width <= w + 0.01 || hard.is_empty() {
                push(full, 0..hard.len(), hard.len());
                continue;
            }
            let mut start = 0;
            let mut previous = 0;
            let mut advance = 0.;
            for (i, _) in unicode_linebreak::linebreaks(hard) {
                let unit = &hard[previous..i];
                let piece = plain.width(previous..i);
                let end_space = if unit.ends_with(' ') {
                    *space.get_or_insert_with(|| plain.shape(" ").width)
                } else {
                    0.
                };
                if advance + piece - end_space > w + 0.01 && start < previous {
                    let end = start + hard[start..previous].trim_end().len();
                    push(plain.line(start..end), start..previous, end);
                    start = previous;
                    advance = 0.;
                }
                if style.editable && piece - end_space > w + 0.01 {
                    // An editor must keep its caret in view, so one unbroken
                    // word wider than the field wraps between graphemes.
                    // Labels keep overflowing, as they always have.
                    advance = 0.;
                    for (j, g) in unit.grapheme_indices(true) {
                        let at = previous + j;
                        let step = plain.width(at..at + g.len()) + style.letter;
                        if advance + step > w + 0.01 && start < at && !g.trim_end().is_empty() {
                            push(plain.line(start..at), start..at, at);
                            start = at;
                            advance = 0.;
                        }
                        advance += step;
                    }
                } else {
                    advance += piece;
                }
                previous = i;
            }
            if start < hard.len() {
                let end = start + hard[start..].trim_end().len();
                push(plain.line(start..end), start..hard.len(), end)
            }
        }
        result.missing = plain.missing;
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
#[cfg(test)]
#[test]
fn the_short_way_agrees_with_the_direction_rules() {
    use unicode_bidi::BidiClass::*;
    for ch in ('\0'..=char::MAX).filter(|c| left_to_right(*c)) {
        let class = unicode_bidi::bidi_class(ch);
        assert!(matches!(class, L | EN | ES | ET | CS | NSM | BN | S | WS | ON), "{ch:?} {class:?}");
    }
    assert_eq!(directions("abc 12, 漢字。", false), [(0..17, false)]);
    assert_eq!(directions("ab אב", false), [(0..3, false), (3..7, true)]);
    assert_eq!(directions("אב ab", true), [(5..7, false), (0..5, true)]);
}
/// Compare every part between two places where a line may wrap, and every
/// letter, with what the shaper makes of it alone. Returns how many were cut.
#[cfg(test)]
fn compare_cuts(fonts: &[Font], text: &str, lang: &str) -> usize {
    let style = Text { size: 17., line: 21., letter: 0.3, editable: true, lang: lang.into(), ..Default::default() };
    let shapes = Shapes::new(fonts);
    let mut plain = Plain { shapes, style: &style, preferred: vec![], missing: Set::new(), text: "", font: None, whole: vec![] };
    plain.begin(text);
    let mut ends = vec![0];
    ends.extend(unicode_linebreak::linebreaks(text).map(|(i, _)| i));
    let words = ends.iter().enumerate().flat_map(|(i, from)| ends[i + 1..].iter().map(move |to| (*from, *to)));
    let kept = words.clone().map(|(from, to)| (from, from + text[from..to].trim_end().len()));
    let letters = text.grapheme_indices(true).map(|(i, g)| (i, i + g.len()));
    let mut cuts = 0;
    for (from, to) in words.chain(kept).chain(letters) {
        if from == to || plain.cut(&(from..to)).is_none() {
            continue;
        }
        let (line, width) = (plain.line(from..to), plain.width(from..to));
        let alone = plain.shape(&text[from..to]);
        assert_eq!(format!("{line:?}"), format!("{alone:?}"), "{} {:?} in {text:?}", fonts[0].name, &text[from..to]);
        assert_eq!(width, alone.width);
        cuts += 1;
    }
    cuts
}
#[cfg(test)]
const SAMPLES: [&str; 8] = [
    "AVATAR To Ty. We offer fluffy waffles, first-class: 1/2 “Quoted” fi ffl — V.A.T. 12.5% of LTd",
    "Zażółć gęślą jaźń; čeština e\u{301}a\u{308}o\u{328}\u{301} ŁĄKA\u{ad}wy x\u{200d}y",
    "Съешь же ещё этих мягких французских булок. ΑΥΤΟ Τήν Αυγή, ᾿Αθήνα",
    "漢字かな交じり文、「カギ括弧」と…です。ABCと12個 ﾊﾝｶｸ が\u{3099}",
    "中文测试，很长的一段文字。葛城\u{fe00}市 with Latin 混排 ——（完）",
    "다람쥐 헌 쳇바퀴에 타고파. \u{1112}\u{1161}\u{11ab}글 한글",
    "  spaced   out\ttabs  ,, .. !!  ",
    "https://example.com/a-long_path?query=1&b=2#part",
];
#[cfg(all(test, feature = "compiler"))]
#[test]
fn words_cut_from_a_line_are_as_if_shaped_alone() {
    for bytes in [epaint_default_fonts::UBUNTU_LIGHT, epaint_default_fonts::HACK_REGULAR] {
        let mut fonts = Fonts::default();
        fonts.add("a", bytes.to_vec()).unwrap();
        let cuts = SAMPLES.iter().map(|text| compare_cuts(&fonts.faces, text, "en")).sum::<usize>();
        assert!(cuts > 300, "{cuts}");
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
