//! A single-line field is edited in extended grapheme clusters. Bytes are
//! used only to splice strings, and UTF-16 only at the accessibility boundary.
use super::{
    layout::Text,
    text::Line,
    tree::{Box2, Node},
    *,
};
use glam::Vec2;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) const MAX_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub caret: usize,
}
impl Selection {
    pub(crate) fn at(caret: usize) -> Self {
        Self {
            anchor: caret,
            caret,
        }
    }
    pub(crate) fn clamp(self, length: usize) -> Self {
        Self {
            anchor: self.anchor.min(length),
            caret: self.caret.min(length),
        }
    }
    fn range(self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }
    pub(crate) fn move_to(self, caret: usize, extend: bool) -> Self {
        if extend {
            Self { caret, ..self }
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
    pub fn replace(&self, selection: Selection, insert: &str) -> Result<(String, Selection)> {
        let bytes = self.bytes(selection);
        if self.value.len() - bytes.len() + insert.len() > MAX_BYTES {
            return Err("text input exceeds 4 KiB".into());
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

/// Cached alongside a retained node, rebuilt from committed state and the
/// current shape, never serialized or used to determine keyboard edits.
#[derive(Clone)]
pub(crate) struct Field {
    pub selection: Selection,
    pub length: usize,
    utf16: Selection,
    preedit: Option<Range<usize>>,
    offsets: Vec<usize>,
    active: bool,
    stops: Vec<f32>,
    pub x: f32,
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
    ) -> (String, Self) {
        let content = Content::new(value, selection);
        let length = content.len();
        let selection = content.selection;
        let utf16 = |i| value[..content.offsets[i]].encode_utf16().count();
        let utf16 = Selection {
            anchor: utf16(selection.anchor),
            caret: utf16(selection.caret),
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
        if display.is_empty() {
            display = single_line(placeholder);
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
                utf16,
                preedit,
                offsets,
                active,
                stops: vec![],
                x: 0.,
                caret: None,
                bands: vec![],
            },
        )
    }
    // A shaped ligature may cover multiple graphemes. Split its advance
    // evenly. Conversely, a fallback face can split a single grapheme into
    // several clusters. Only expose its outside edges as caret stops.
    fn advances(&self, line: &Line) -> Vec<(f32, f32)> {
        let n = self.offsets.len() - 1;
        let mut spans = vec![(0., 0.); n];
        if n == 0 {
            return spans;
        }
        let mut covered = 0;
        for (i, cluster) in line.clusters.iter().enumerate() {
            let end = line.clusters.get(i + 1).map_or(self.offsets[n], |c| c.byte);
            let a = self
                .offsets
                .partition_point(|&v| v <= cluster.byte)
                .saturating_sub(1);
            let b = self.offsets.partition_point(|&v| v < end).min(n);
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
    pub fn layout(&mut self, line: &Line, text: &Text, content: Box2, height: f32) {
        let spans = self.advances(line);
        let mut stops = spans.iter().map(|s| s.0).collect::<Vec<_>>();
        stops.push(
            spans
                .last()
                .map_or(if text.rtl { line.width } else { 0. }, |s| s.1),
        );
        let index = self
            .preedit
            .as_ref()
            .map_or(self.selection.caret, |range| range.end);
        let pen = stops[index];
        let stroke = (text.size / 12.).clamp(1., 3.).min(content.width);
        let room = content.width - stroke;
        let mut origin = (content.width - line.width) * text.alignment();
        if self.active && line.width > room {
            origin = (room - pen).clamp(room - line.width, 0.);
        }
        self.x = content.x + origin;
        self.stops = stops.into_iter().map(|x| self.x + x).collect();
        if !self.active || content.area() <= 0. {
            return;
        }
        let y = content.y + ((content.height - height) * 0.5).max(0.);
        self.caret = Some(Box2 {
            x: content.x + (pen + origin).clamp(0., room),
            y,
            width: stroke,
            height: text.line.min(content.height),
        });
        let range = self
            .preedit
            .clone()
            .unwrap_or_else(|| self.selection.range());
        let mut intervals = spans[range]
            .iter()
            .map(|&(a, b)| (a.min(b), a.max(b)))
            .collect::<Vec<_>>();
        intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        for (a, b) in intervals {
            let h = text.line.min(content.height);
            let band = Box2 {
                x: self.x + a,
                y: if self.composing() {
                    y + (h - stroke).max(0.)
                } else {
                    y
                },
                width: b - a,
                height: if self.composing() { stroke } else { h },
            }
            .intersect(content);
            if band.area() == 0. {
                continue;
            }
            if let Some(prev) = self
                .bands
                .last_mut()
                .filter(|r| band.x <= r.x + r.width + 0.01)
            {
                prev.width = prev.width.max(band.x + band.width - prev.x);
            } else {
                self.bands.push(band);
            }
        }
    }
    pub fn composing(&self) -> bool {
        self.preedit.is_some()
    }
    pub fn semantics(&self) -> Value {
        json!({"anchor":self.selection.anchor,"caret":self.selection.caret,"length":self.length,
            "utf16":self.utf16,"composing":self.composing()})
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
        let mut result = self.semantics();
        result["caretBounds"] = json!(self.caret.map(project));
        result["highlights"] = json!(self.bands.iter().copied().map(project).collect::<Vec<_>>());
        result
    }
    pub fn hit(&self, node: &Node, p: Vec2) -> Option<usize> {
        if self.composing() || node.matrix.matrix2.determinant().abs() <= 1e-8 {
            return None;
        }
        let point = if let Some(surface) = &node.panel {
            surface.unproject(p)?
        } else {
            p
        };
        let x = node.matrix.inverse().transform_point2(point).x;
        self.stops
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| ((*a - x).abs()).total_cmp(&(*b - x).abs()))
            .map(|(i, _)| i)
    }
}
