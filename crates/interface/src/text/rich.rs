//! Inline styled runs inside one shaped paragraph. Spans never become layout
//! boxes. They only change the paint of the glyphs they cover.
use super::{Font, Fonts, Glyph, Icon, Line, Paragraph};
use crate::{Color, Set, layout::Text};
use rustybuzz::{Direction, Face, UnicodeBuffer};
use std::{ops::Range, rc::Rc};
use unicode_bidi::{BidiInfo, Level};

/// The character an inline icon occupies in the paragraph's text.
pub const OBJECT: &str = "\u{fffc}";

/// Paint for one inline run. An icon run draws a packaged image instead of
/// glyphs and occupies one object replacement character in the paragraph.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub text: Text,
    pub color: Color,
    pub icon: Option<String>,
    pub tint: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub id: String,
    pub text: String,
    pub style: Style,
    /// Natural pixel size of the packaged image for an icon run.
    pub image: [u32; 2],
}
struct Shaper<'a> {
    faces: &'a [Font],
    text: &'a str,
    runs: &'a [Run],
    spans: Vec<Range<usize>>,
    preferred: Vec<Vec<usize>>,
    rtl: bool,
    missing: Set<char>,
}
impl Shaper<'_> {
    fn run_at(&self, byte: usize) -> usize {
        self.spans
            .iter()
            .position(|s| s.contains(&byte))
            .unwrap_or_else(|| {
                // An empty line takes the style of the run that ends there.
                self.spans
                    .iter()
                    .rposition(|s| s.end <= byte && !s.is_empty())
                    .unwrap_or(0)
            })
    }
    fn face(&mut self, run: usize, ch: char) -> usize {
        let preferred = &self.preferred[run];
        preferred
            .iter()
            .copied()
            .chain(0..self.faces.len())
            .find(|i| self.faces[*i].raster.lookup_glyph_index(ch) != 0)
            .unwrap_or_else(|| {
                if !ch.is_control() && !matches!(ch, '\u{200d}' | '\u{200c}' | '\u{fe0f}') {
                    self.missing.insert(ch);
                }
                preferred.first().copied().unwrap_or(0)
            })
    }
    /// The line box of one style on one face: its height and how far below
    /// its top the baseline sits.
    fn metrics(&self, run: usize, font: usize) -> (f32, f32) {
        let style = &self.runs[run].style.text;
        let face = Face::from_slice(&self.faces[font].bytes, 0).unwrap();
        let scale = style.size / face.units_per_em() as f32;
        (
            style.line,
            (style.line + (face.ascender() as f32 + face.descender() as f32) * scale) * 0.5,
        )
    }
    fn shape(&mut self, range: Range<usize>) -> Line {
        let mut line = Line::default();
        if self.faces.is_empty() {
            return line;
        }
        let piece = &self.text[range.clone()];
        // Every inline box sits on one baseline. The line is as tall as the
        // boxes reach above and below it.
        let (mut above, mut below) = (0_f32, 0_f32);
        if piece.is_empty() {
            let run = self.run_at(range.start);
            line.height = self.metrics(run, self.preferred[run].first().copied().unwrap_or(0)).0;
            return line;
        }
        let mut tail = 0.;
        let level = if self.rtl { Level::rtl() } else { Level::ltr() };
        let bidi = BidiInfo::new(piece, Some(level));
        for para in &bidi.paragraphs {
            let (levels, visual) = bidi.visual_runs(para, para.range.clone());
            for part in visual {
                if part.is_empty() {
                    continue;
                }
                let rtl = levels[part.start].is_rtl();
                // Split the direction run where the style or the face changes.
                let mut pieces = Vec::<(usize, Option<usize>, Range<usize>)>::new();
                for (pos, ch) in piece[part.clone()].char_indices() {
                    let at = range.start + part.start + pos;
                    let run = self.run_at(at);
                    let font = if self.runs[run].style.icon.is_some() {
                        None
                    } else {
                        Some(self.face(run, ch))
                    };
                    let end = at + ch.len_utf8();
                    if let Some(last) = pieces.last_mut()
                        && last.0 == run
                        && last.1 == font
                    {
                        last.2.end = end
                    } else {
                        pieces.push((run, font, at..end))
                    }
                }
                if rtl {
                    pieces.reverse()
                }
                for (run, font, bytes) in pieces {
                    let style = &self.runs[run].style.text;
                    let Some(font) = font else {
                        // An icon is one em tall and centred on the line box
                        // its own style would make.
                        let first = self.preferred[run].first().copied().unwrap_or(0);
                        let (own, base) = self.metrics(run, first);
                        let [w, h] = self.runs[run].image;
                        let height = style.size;
                        let width = height * w as f32 / h.max(1) as f32;
                        let tall = own.max(height);
                        let base = base + (tall - own) * 0.5;
                        for _ in self.text[bytes].chars() {
                            above = above.max(base);
                            below = below.max(tall - base);
                            line.icons.push(Icon {
                                run: run as u16,
                                pos: [line.width, (tall - height) * 0.5 - base],
                                size: [width, height],
                            });
                            line.width += width + style.letter;
                            tail = style.letter;
                        }
                        continue;
                    };
                    let face = Face::from_slice(&self.faces[font].bytes, 0).unwrap();
                    let mut buf = UnicodeBuffer::new();
                    buf.push_str(&self.text[bytes]);
                    buf.set_direction(if rtl {
                        Direction::RightToLeft
                    } else {
                        Direction::LeftToRight
                    });
                    if let Ok(lang) = style.lang.parse() {
                        buf.set_language(lang)
                    }
                    buf.guess_segment_properties();
                    let glyphs = rustybuzz::shape(&face, &[], buf);
                    let scale = style.size / face.units_per_em() as f32;
                    let base = (style.line
                        + (face.ascender() as f32 + face.descender() as f32) * scale)
                        * 0.5;
                    above = above.max(base);
                    below = below.max(style.line - base);
                    for (g, p) in glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()) {
                        line.glyphs.push(Glyph {
                            font,
                            index: g.glyph_id as u16,
                            run: run as u16,
                            pos: [
                                line.width + p.x_offset as f32 * scale,
                                -(p.y_offset as f32) * scale,
                            ],
                        });
                        if p.x_advance != 0 {
                            line.width += p.x_advance as f32 * scale + style.letter;
                            tail = style.letter;
                        }
                    }
                }
            }
        }
        if !line.glyphs.is_empty() || !line.icons.is_empty() {
            line.width = (line.width - tail).max(0.)
        }
        for g in &mut line.glyphs {
            g.pos[1] += above
        }
        for i in &mut line.icons {
            i.pos[1] += above
        }
        line.height = above + below;
        line
    }
}
impl Fonts {
    /// Shapes and wraps runs of differently styled text as one paragraph.
    /// `base` supplies the direction, wrapping and alignment of the whole.
    pub fn rich(&mut self, runs: &[Run], base: &Text, width: f32) -> Rc<Paragraph> {
        let w = if base.wrap {
            width.max(0.)
        } else {
            f32::INFINITY
        };
        let key = format!("rich|{runs:?}|{base:?}|{w:.2}");
        if let Some(entry) = self.rich_cache.get_mut(&key) {
            self.stamp += 1;
            entry.used = self.stamp;
            return entry.para.clone();
        }
        let mut text = String::new();
        let mut spans = vec![];
        for run in runs {
            let from = text.len();
            text.push_str(&run.text);
            spans.push(from..text.len());
        }
        let preferred = runs
            .iter()
            .map(|run| {
                run.style
                    .text
                    .family
                    .split(',')
                    .filter_map(|name| {
                        self.faces
                            .iter()
                            .position(|f| f.name == name.trim().trim_matches(['\'', '"']))
                    })
                    .collect()
            })
            .collect();
        let mut shaper = Shaper {
            faces: &self.faces,
            text: &text,
            runs,
            spans,
            preferred,
            rtl: base.rtl,
            missing: Set::new(),
        };
        let mut result = Paragraph::default();
        let mut offset = 0;
        for hard in text.split('\n') {
            let at = offset;
            offset += hard.len() + 1;
            let full = shaper.shape(at..at + hard.len());
            if full.width <= w + 0.01 || hard.is_empty() {
                result.lines.push(full);
                continue;
            }
            let mut start = 0;
            let mut previous = 0;
            let mut advance = 0.;
            for (i, _) in unicode_linebreak::linebreaks(hard) {
                let piece = shaper.shape(at + previous..at + i).width;
                let end_space = if hard[previous..i].ends_with(' ') {
                    shaper.shape(at + i - 1..at + i).width
                } else {
                    0.
                };
                if advance + piece - end_space > w + 0.01 && start < previous {
                    let kept = hard[start..previous].trim_end().len();
                    result
                        .lines
                        .push(shaper.shape(at + start..at + start + kept));
                    start = previous;
                    advance = 0.;
                }
                advance += piece;
                previous = i;
            }
            if start < hard.len() {
                let kept = hard[start..].trim_end().len();
                result
                    .lines
                    .push(shaper.shape(at + start..at + start + kept))
            }
        }
        result.missing = shaper.missing;
        result.styles = runs.iter().map(|r| r.style.clone()).collect();
        result.size = [
            result
                .lines
                .iter()
                .map(|l| l.width)
                .fold(0., f32::max)
                .ceil(),
            result.lines.iter().map(|l| l.height).sum::<f32>().ceil(),
        ];
        let result = Rc::new(result);
        if text.len() <= super::MAX_CACHE_BYTES {
            self.trim_cache(text.len());
            self.stamp += 1;
            self.count += text.len();
            self.rich_cache.insert(
                key,
                super::CachedRich {
                    para: result.clone(),
                    bytes: text.len(),
                    used: self.stamp,
                },
            );
        }
        result
    }
}
