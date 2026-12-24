//! Fields are edited in extended grapheme clusters. Bytes are used only to
//! splice strings, and UTF-16 only at the accessibility boundary. An input
//! keeps one line and scrolls sideways. A textarea wraps and scrolls down.
use super::{
    accessibility::{Chosen, Letters, Units},
    layout::Text,
    text::{Line, Paragraph},
    tree::{Box2, Node},
    *,
};
use glam::Vec2;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub caret: usize,
    /// At a soft wrap one offset has two places. Set when the caret belongs
    /// at the end of the upper visual line instead of the start of the next.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub upstream: bool,
}
impl Selection {
    pub(crate) fn at(caret: usize) -> Self {
        Self {
            anchor: caret,
            caret,
            upstream: false,
        }
    }
    pub(crate) fn clamp(self, length: usize) -> Self {
        Self {
            anchor: self.anchor.min(length),
            caret: self.caret.min(length),
            upstream: self.upstream,
        }
    }
    pub(crate) fn range(self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }
    pub(crate) fn move_to(self, caret: usize, extend: bool) -> Self {
        if extend {
            Self {
                caret,
                upstream: false,
                ..self
            }
        } else {
            Self::at(caret)
        }
    }
    pub(crate) fn navigate(self, key: &str, length: usize, extend: bool, rtl: bool) -> Self {
        let range = self.range();
        let endpoint = match key {
            "Home" | "ArrowUp" => 0,
            "End" | "ArrowDown" => length,
            "ArrowLeft" | "ArrowRight" => {
                let forward = (key == "ArrowRight") != rtl;
                if !extend && !range.is_empty() {
                    if forward { range.end } else { range.start }
                } else if forward {
                    (self.caret + 1).min(length)
                } else {
                    self.caret.saturating_sub(1)
                }
            }
            _ => {
                return Self {
                    anchor: 0,
                    caret: length,
                    upstream: false,
                };
            } // Select all
        };
        self.move_to(endpoint, extend)
    }
    pub(crate) fn delete_range(self, backward: bool, length: usize) -> Self {
        if self.anchor != self.caret {
            self
        } else if backward {
            self.move_to(self.caret.saturating_sub(1), true)
        } else {
            self.move_to((self.caret + 1).min(length), true)
        }
    }
}

pub(crate) fn single_line(value: &str) -> String {
    value.replace(['\r', '\n', '\u{2028}', '\u{2029}'], "")
}
/// A textarea keeps line feeds and nothing else that ends a line.
pub(crate) fn clean(value: &str, multiline: bool) -> String {
    if !multiline {
        return single_line(value);
    }
    value
        .replace("\r\n", "\n")
        .replace(['\r', '\u{2028}', '\u{2029}'], "\n")
}
fn boundaries(text: &str) -> Vec<usize> {
    text.grapheme_indices(true)
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect()
}
pub(crate) struct Content<'a> {
    value: &'a str,
    offsets: Vec<usize>,
    pub selection: Selection,
}
impl<'a> Content<'a> {
    pub fn new(value: &'a str, selection: Option<Selection>) -> Self {
        let offsets = boundaries(value);
        let length = offsets.len() - 1;
        Self {
            value,
            offsets,
            selection: selection.unwrap_or(Selection::at(length)).clamp(length),
        }
    }
    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }
    fn bytes(&self, selection: Selection) -> Range<usize> {
        let range = selection.range();
        self.offsets[range.start]..self.offsets[range.end]
    }
    fn index(&self, byte: usize) -> usize {
        self.offsets.partition_point(|&o| o < byte)
    }
    pub fn text(&self, selection: Selection) -> &str {
        &self.value[self.bytes(selection)]
    }
    /// The next word edge in reading order. Forward stops after a word and
    /// backward stops before one, skipping spaces and punctuation between.
    pub fn word(&self, caret: usize, forward: bool) -> usize {
        let mut result = if forward { self.len() } else { 0 };
        for (i, part) in self.value.split_word_bound_indices() {
            if !part.chars().any(char::is_alphanumeric) {
                continue;
            }
            let (a, b) = (self.index(i), self.index(i + part.len()));
            if forward && b > caret {
                return b;
            }
            if !forward && a < caret {
                result = a
            }
        }
        result
    }
    /// The word, space run or punctuation mark under an offset.
    pub fn word_at(&self, at: usize) -> Selection {
        let byte = self.offsets[at.min(self.len())];
        let mut found = Selection::at(at.min(self.len()));
        for (i, part) in self.value.split_word_bound_indices() {
            if i > byte {
                break;
            }
            if part != "\n" {
                found = Selection {
                    anchor: self.index(i),
                    caret: self.index(i + part.len()),
                    upstream: false,
                }
            }
        }
        found
    }
    /// Offsets of the authored line around an offset, without its break.
    pub fn hard_line(&self, at: usize) -> (usize, usize) {
        let byte = self.offsets[at.min(self.len())];
        let start = self.value[..byte].rfind('\n').map_or(0, |i| i + 1);
        let end = self.value[byte..]
            .find('\n')
            .map_or(self.value.len(), |i| byte + i);
        (self.index(start), self.index(end))
    }
    /// Move by authored lines and grapheme columns. Used only while the
    /// wrapped layout is older than the value it would describe.
    pub fn line_step(&self, mut caret: usize, lines: isize) -> usize {
        for _ in 0..lines.unsigned_abs() {
            let (start, end) = self.hard_line(caret);
            let column = caret - start;
            if lines < 0 {
                if start == 0 {
                    return 0;
                }
                let (a, b) = self.hard_line(start - 1);
                caret = (a + column).min(b)
            } else {
                if end == self.len() {
                    return end;
                }
                let (a, b) = self.hard_line(end + 1);
                caret = (a + column).min(b)
            }
        }
        caret
    }
    pub fn replace(&self, selection: Selection, insert: &str) -> Result<(String, Selection)> {
        let bytes = self.bytes(selection);
        if self.value.len() - bytes.len() + insert.len() > MAX_BYTES {
            return Err(format!("text input exceeds {} MiB", MAX_BYTES >> 20));
        }
        let mut text = self.value.to_owned();
        let end = bytes.start + insert.len();
        text.replace_range(bytes, insert);
        // An inserted mark, ZWJ or regional indicator can regroup adjacent
        // graphemes on either side of the splice. Snap to the new boundary.
        let caret = boundaries(&text).partition_point(|&i| i < end);
        Ok((text, Selection::at(caret)))
    }
}

/// One visual line of a laid out field. Offsets count graphemes of the
/// displayed string and `to` is the last caret position on the line.
#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
struct Row {
    from: usize,
    to: usize,
    /// Ends at a soft wrap, so `to` is also the first offset of the next row.
    soft: bool,
    y: f32,
    stops: Vec<f32>,
    spans: Vec<(f32, f32)>,
}
impl Row {
    fn nearest(&self, x: f32) -> (usize, bool) {
        let i = self
            .stops
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| ((*a - x).abs()).total_cmp(&(*b - x).abs()))
            .map_or(0, |(i, _)| i);
        (self.from + i, self.soft && self.from + i == self.to)
    }
}

/// Cached alongside a retained node, rebuilt from committed state and the
/// current shape, never serialized or used to determine keyboard edits.
#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Field {
    pub selection: Selection,
    pub length: usize,
    pub multiline: bool,
    utf16: Selection,
    preedit: Option<Range<usize>>,
    offsets: Vec<usize>,
    active: bool,
    placeholder: bool,
    rows: Vec<Row>,
    origins: Vec<[f32; 2]>,
    line: f32,
    page: isize,
    pub caret: Option<Box2>,
    pub bands: Vec<Box2>,
}
impl Field {
    pub fn build(
        value: &str,
        selection: Option<Selection>,
        active: bool,
        composition: &str,
        placeholder: &str,
        transform: Option<&str>,
        multiline: bool,
    ) -> (String, Self) {
        let content = Content::new(value, selection);
        let length = content.len();
        let selection = content.selection;
        let utf16 = |i| value[..content.offsets[i]].encode_utf16().count();
        let utf16 = Selection {
            anchor: utf16(selection.anchor),
            caret: utf16(selection.caret),
            upstream: false,
        };
        let mut display = value.to_owned();
        let composing = active && !composition.is_empty();
        let mut preedit = None;
        let mut offsets = if composing {
            let bytes = content.bytes(selection);
            let start = bytes.start;
            display.replace_range(bytes, composition);
            let offsets = boundaries(&display);
            let a = offsets.partition_point(|&i| i <= start).saturating_sub(1);
            let b = offsets.partition_point(|&i| i < start + composition.len());
            preedit = Some(a..b);
            offsets
        } else {
            content.offsets
        };
        // Case mapping may expand one editable grapheme to several glyphs.
        // Preserve the original insertion boundaries even in that case.
        if matches!(transform, Some("uppercase" | "lowercase")) {
            let mut shaped = String::new();
            for i in 0..offsets.len() - 1 {
                let unit = &display[offsets[i]..offsets[i + 1]];
                offsets[i] = shaped.len();
                if transform == Some("uppercase") {
                    shaped.extend(unit.chars().flat_map(char::to_uppercase));
                } else {
                    shaped.extend(unit.chars().flat_map(char::to_lowercase));
                }
            }
            *offsets.last_mut().unwrap() = shaped.len();
            display = shaped;
        }
        let empty = display.is_empty();
        if empty {
            display = clean(placeholder, multiline);
            display = match transform {
                Some("uppercase") => display.to_uppercase(),
                Some("lowercase") => display.to_lowercase(),
                _ => display,
            };
        }
        (
            display,
            Self {
                selection,
                length,
                multiline,
                utf16,
                preedit,
                offsets,
                active,
                placeholder: empty,
                rows: vec![],
                origins: vec![],
                line: 0.,
                page: 1,
                caret: None,
                bands: vec![],
            },
        )
    }
    // A shaped ligature may cover multiple graphemes. Split its advance
    // evenly. Conversely, a fallback face can split a single grapheme into
    // several clusters. Only expose its outside edges as caret stops. The
    // spaces a soft wrap leaves hanging sit on the end edge of their line.
    fn advances(&self, line: &Line, from: usize, to: usize, rtl: bool) -> Vec<(f32, f32)> {
        let n = to - from;
        let edge = if rtl { 0. } else { line.width };
        let mut spans = vec![(edge, edge); n];
        if n == 0 {
            return spans;
        }
        let offsets = &self.offsets[from..=to];
        let mut covered = 0;
        for (i, cluster) in line.clusters.iter().enumerate() {
            let end = line.clusters.get(i + 1).map_or(line.shaped, |c| c.byte);
            let a = offsets
                .partition_point(|&v| v <= cluster.byte)
                .saturating_sub(1);
            let b = offsets.partition_point(|&v| v < end).min(n);
            if a >= b {
                continue;
            }
            let width = (cluster.to - cluster.from) / (b - a) as f32;
            for (j, span) in spans[a..b].iter_mut().enumerate() {
                if a + j >= covered {
                    span.0 = cluster.from + width * j as f32;
                }
                span.1 = cluster.from + width * (j + 1) as f32;
            }
            covered = b;
        }
        spans
    }
    fn locate(&self, offset: usize, upstream: bool) -> usize {
        let i = self
            .rows
            .partition_point(|r| r.from <= offset)
            .saturating_sub(1);
        if upstream && i > 0 && self.rows[i].from == offset && self.rows[i - 1].soft {
            i - 1
        } else {
            i
        }
    }
    /// Place every line, the caret and the highlights. A focused textarea
    /// scrolls just far enough to show its caret while `follow` is set.
    /// Returns the vertical scroll offset and its limit.
    pub fn layout(
        &mut self,
        para: &Paragraph,
        text: &Text,
        content: Box2,
        scroll: f32,
        follow: bool,
    ) -> (f32, f32) {
        let n = self.offsets.len() - 1;
        let index = |byte: usize| self.offsets.partition_point(|&o| o < byte).min(n);
        let mut rows = vec![];
        for (k, line) in para.lines.iter().enumerate() {
            if self.placeholder && k > 0 {
                break;
            }
            let (from, to) = if self.placeholder {
                (0, 0)
            } else {
                (index(line.range.start), index(line.range.end))
            };
            let spans = self.advances(line, from, to, text.rtl);
            let mut stops = spans.iter().map(|s| s.0).collect::<Vec<_>>();
            stops.push(
                spans
                    .last()
                    .map_or(if text.rtl { line.width } else { 0. }, |s| s.1),
            );
            let soft = !self.placeholder
                && para
                    .lines
                    .get(k + 1)
                    .is_some_and(|next| next.range.start == line.range.end);
            rows.push(Row {
                from,
                to,
                soft,
                y: 0.,
                stops,
                spans,
            });
        }
        self.rows = rows;
        self.origins.clear();
        self.bands.clear();
        self.caret = None;
        self.line = text.line;
        self.page = ((content.height / text.line.max(1.)).floor() as isize - 1).max(1);
        if self.rows.is_empty() {
            return (0., 0.);
        }
        let caret = self
            .preedit
            .as_ref()
            .map_or(self.selection.caret, |range| range.end)
            .min(n);
        let k = self.locate(caret, self.preedit.is_none() && self.selection.upstream);
        let pen = self.rows[k].stops[caret - self.rows[k].from];
        let stroke = (text.size / 12.).clamp(1., 3.).min(content.width);
        let room = content.width - stroke;
        let limit = if self.multiline {
            (para.lines.len() as f32 * text.line - content.height).max(0.)
        } else {
            0.
        };
        let mut scroll = if self.multiline {
            scroll.clamp(0., limit)
        } else {
            scroll
        };
        if self.multiline && self.active && follow {
            let top = k as f32 * text.line;
            if top < scroll {
                scroll = top
            } else if top + text.line > scroll + content.height {
                scroll = top + text.line - content.height
            }
            scroll = scroll.clamp(0., limit)
        }
        let top = if self.multiline {
            content.y - scroll
        } else {
            content.y + ((content.height - para.size[1]) * 0.5).max(0.)
        };
        let height = if self.multiline {
            text.line
        } else {
            text.line.min(content.height)
        };
        for (i, line) in para.lines.iter().enumerate() {
            let mut origin = (content.width - line.width) * text.alignment();
            if !self.multiline && self.active && line.width > room {
                origin = (room - pen).clamp(room - line.width, 0.);
            }
            let x = content.x + origin;
            let y = top + i as f32 * text.line;
            self.origins.push([x, y]);
            if let Some(row) = self.rows.get_mut(i) {
                row.y = y;
                for stop in &mut row.stops {
                    *stop += x
                }
                for span in &mut row.spans {
                    span.0 += x;
                    span.1 += x
                }
            }
        }
        if !self.active || content.area() <= 0. {
            return (scroll, limit);
        }
        let row = &self.rows[k];
        let bar = Box2 {
            x: row.stops[caret - row.from].clamp(content.x, content.x + room),
            y: row.y,
            width: stroke,
            height,
        };
        self.caret = if self.multiline {
            Some(bar.intersect(content)).filter(|b| b.area() > 0.)
        } else {
            Some(bar)
        };
        let range = self
            .preedit
            .clone()
            .unwrap_or_else(|| self.selection.range());
        let composing = self.composing();
        for row in &self.rows {
            let (a, b) = (range.start.max(row.from), range.end.min(row.to));
            let mut intervals = if a < b {
                row.spans[a - row.from..b - row.from]
                    .iter()
                    .map(|&(a, b)| (a.min(b), a.max(b)))
                    .collect::<Vec<_>>()
            } else {
                vec![]
            };
            // A selected line break shows as a short tail past its line.
            if !composing && !row.soft && range.start <= row.to && range.end > row.to {
                let end = *row.stops.last().unwrap();
                let tail = text.size * 0.3;
                intervals.push(if text.rtl {
                    (end - tail, end)
                } else {
                    (end, end + tail)
                });
            }
            intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let first = self.bands.len();
            for (a, b) in intervals {
                let band = Box2 {
                    x: a,
                    y: if composing {
                        row.y + (height - stroke).max(0.)
                    } else {
                        row.y
                    },
                    width: b - a,
                    height: if composing { stroke } else { height },
                }
                .intersect(content);
                if band.area() == 0. {
                    continue;
                }
                if let Some(prev) = self.bands[first..]
                    .last_mut()
                    .filter(|r| band.x <= r.x + r.width + 0.01)
                {
                    prev.width = prev.width.max(band.x + band.width - prev.x);
                } else {
                    self.bands.push(band);
                }
            }
        }
        (scroll, limit)
    }
    /// Where the glyphs of one paragraph line start in node coordinates.
    pub fn origin(&self, line: usize) -> Option<[f32; 2]> {
        self.origins.get(line).copied()
    }
    pub fn composing(&self) -> bool {
        self.preedit.is_some()
    }
    /// Move across visual lines towards a remembered horizontal position.
    /// Returns the offset, its wrap affinity and that position.
    pub fn vertical(
        &self,
        caret: usize,
        upstream: bool,
        lines: isize,
        goal: Option<f32>,
    ) -> (usize, bool, f32) {
        let k = self.locate(caret, upstream);
        let Some(row) = self.rows.get(k) else {
            return (caret, false, goal.unwrap_or(0.));
        };
        let x = goal.unwrap_or(row.stops[(caret - row.from).min(row.stops.len() - 1)]);
        let target = k as isize + lines;
        if target < 0 {
            return (0, false, x);
        }
        let Some(row) = self.rows.get(target as usize) else {
            return (self.length, false, x);
        };
        let (offset, upstream) = row.nearest(x);
        (offset, upstream, x)
    }
    /// The first or last caret position of the visual line holding an offset.
    pub fn edge(&self, caret: usize, upstream: bool, end: bool) -> (usize, bool) {
        match self.rows.get(self.locate(caret, upstream)) {
            Some(row) if end => (row.to, row.soft),
            Some(row) => (row.from, false),
            None => (caret, false),
        }
    }
    pub fn page(&self) -> isize {
        self.page
    }
    pub fn chosen(&self) -> Chosen {
        Chosen {
            anchor: self.selection.anchor,
            caret: self.selection.caret,
            length: self.length,
            utf16: Units { anchor: self.utf16.anchor, caret: self.utf16.caret },
            composing: self.composing(),
        }
    }
    /// The lines in sight, for a program that points at the text: the first and last caret position, the
    /// box on the screen and where in it each position lies, from 0 to 1. A preview that is being composed
    /// has none, because its letters are not in the value yet.
    pub fn lines(&self, node: &Node, scale: f32) -> Vec<Letters> {
        if self.composing() {
            return vec![];
        }
        let mut out = vec![];
        for row in &self.rows {
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for &x in &row.stops {
                lo = lo.min(x);
                hi = hi.max(x);
            }
            let line = Box2 { x: lo, y: row.y, width: (hi - lo).max(1.), height: self.line };
            if line.intersect(node.content).area() <= 0. {
                continue;
            }
            let bounds = match &node.panel {
                Some(p) => p.bounds(line, node.matrix),
                None => line.transformed(node.matrix),
            };
            // Four digits place a letter within a tenth of a pixel on the widest screens.
            let stops = row.stops.iter().map(|x| f64::from(((x - lo) / line.width * 1e4).round() / 1e4)).collect();
            out.push(Letters { from: row.from, to: row.to, bounds: bounds.scale(scale).coords(), stops });
        }
        out
    }
    pub fn inspect(&self, node: &Node) -> Value {
        let project = |b: Box2| {
            if let Some(p) = &node.panel {
                p.bounds(b, node.matrix)
            } else {
                b.transformed(node.matrix)
            }
            .intersect(node.clip)
        };
        let mut result = json!(self.chosen());
        result["caretBounds"] = json!(self.caret.map(project));
        result["highlights"] = json!(self.bands.iter().copied().map(project).collect::<Vec<_>>());
        if self.multiline {
            let caret = self
                .preedit
                .as_ref()
                .map_or(self.selection.caret, |r| r.end);
            result["lines"] = json!(self.rows.len());
            result["line"] =
                json!(self.locate(caret, self.preedit.is_none() && self.selection.upstream));
            result["upstream"] = json!(self.selection.upstream);
        }
        result
    }
    /// The caret offset nearest a point, and whether it sits before a wrap.
    pub fn hit(&self, node: &Node, p: Vec2) -> Option<(usize, bool)> {
        if self.composing() || node.matrix.matrix2.determinant().abs() <= 1e-8 {
            return None;
        }
        let point = if let Some(surface) = &node.panel {
            surface.unproject(p)?
        } else {
            p
        };
        self.hit_local(node, point)
    }
    pub fn hit_local(&self, node: &Node, point: Vec2) -> Option<(usize, bool)> {
        if self.composing() || node.matrix.matrix2.determinant().abs() <= 1e-8 {
            return None;
        }
        let local = node.matrix.inverse().transform_point2(point);
        let k = if self.multiline {
            self.rows.iter().rposition(|r| r.y <= local.y).unwrap_or(0)
        } else {
            0
        };
        self.rows.get(k).map(|row| row.nearest(local.x))
    }
}
