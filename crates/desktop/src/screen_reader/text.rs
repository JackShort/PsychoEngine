//! The text of a field in the pieces a reader asks for: characters, words, lines and paragraphs. Positions
//! count the characters a player sees, as the caret of the interface does.
use super::number;
use serde_json::Value;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Character,
    Word,
    Line,
    Paragraph,
    All,
}
#[derive(Clone, PartialEq, Debug)]
struct Line {
    from: usize,
    to: usize,
    /// In physical pixels.
    bounds: [f64; 4],
    /// Where each position lies in the box, from 0 to 1.
    stops: Vec<f64>,
}
#[derive(Clone, PartialEq, Debug)]
pub struct Text {
    value: String,
    /// Where each character starts in bytes, and the end.
    offsets: Vec<usize>,
    /// The fixed end of the selection and the caret.
    pub selection: (usize, usize),
    pub multiline: bool,
    lines: Vec<Line>,
}
impl Text {
    pub(super) fn new(row: &Value, ratio: f64) -> Self {
        let value = row["value"].as_str().unwrap_or_default().to_owned();
        let offsets: Vec<usize> = value.grapheme_indices(true).map(|(i, _)| i).chain([value.len()]).collect();
        let length = offsets.len() - 1;
        let place = |v: &Value| v.as_u64().map_or(0, |v| (v as usize).min(length));
        let lines = row["lines"].as_array().into_iter().flatten().map(|line| Line {
            from: place(&line["from"]),
            to: place(&line["to"]),
            bounds: ["x", "y", "width", "height"].map(|k| number(&line["bounds"][k]).unwrap_or(0.) * ratio),
            stops: line["stops"].as_array().into_iter().flatten().filter_map(number).collect(),
        });
        let lines = lines.filter(|l| l.from <= l.to && l.stops.len() == l.to - l.from + 1).collect();
        Self { selection: (place(&row["selection"]["anchor"]), place(&row["selection"]["caret"])), multiline: row["multiline"] == true, value, offsets, lines }
    }
    pub fn value(&self) -> &str {
        &self.value
    }
    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }
    pub fn slice(&self, from: usize, to: usize) -> &str {
        let to = to.min(self.len());
        &self.value[self.offsets[from.min(to)]..self.offsets[to]]
    }
    fn position(&self, byte: usize) -> usize {
        self.offsets.partition_point(|&o| o < byte)
    }
    /// Where the pieces start, and the end of the text.
    fn starts(&self, unit: Unit) -> Vec<usize> {
        let paragraphs = || self.value.match_indices('\n').map(|(i, _)| self.position(i + 1));
        let mut out = vec![0];
        match unit {
            Unit::Character => return (0..=self.len()).collect(),
            // A word keeps the space behind it, so that moving by words lands on words.
            Unit::Word => out.extend(self.value.split_word_bound_indices().filter(|(_, part)| *part == "\n" || !part.chars().all(char::is_whitespace)).map(|(i, _)| self.position(i))),
            Unit::Line => {
                out.extend(self.lines.iter().map(|l| l.from));
                out.extend(paragraphs());
                out.sort_unstable();
            }
            Unit::Paragraph => out.extend(paragraphs()),
            Unit::All => {}
        }
        out.push(self.len());
        out.dedup();
        out
    }
    /// The piece around a position.
    pub fn around(&self, at: usize, unit: Unit) -> (usize, usize) {
        let starts = self.starts(unit);
        // Behind the last character lies the last piece, but an empty last line is a piece of its own.
        let empty_line = at >= self.len() && self.value.ends_with('\n') && matches!(unit, Unit::Line | Unit::Paragraph);
        if empty_line || starts.len() < 2 {
            return (self.len(), self.len());
        }
        let i = starts.partition_point(|&s| s <= at).clamp(1, starts.len() - 1);
        (starts[i - 1], starts[i])
    }
    /// Move a position by pieces. Returns where it is then and by how many it moved.
    pub fn step(&self, at: usize, unit: Unit, count: i32) -> (usize, i32) {
        let starts = self.starts(unit);
        let (to, moved) = if count > 0 {
            let first = starts.partition_point(|&s| s <= at);
            let n = (count as usize).min(starts.len() - first);
            (first + n, n as i32)
        } else {
            let first = starts.partition_point(|&s| s < at);
            let n = (count.unsigned_abs() as usize).min(first);
            return (if n == 0 { at } else { starts[first - n] }, -(n as i32));
        };
        (if moved == 0 { at } else { starts[to - 1] }, moved)
    }
    /// Move a range by pieces. One without length stays so. Any other becomes the piece it arrives at.
    pub fn shift(&self, from: usize, to: usize, unit: Unit, count: i32) -> ((usize, usize), i32) {
        if from == to {
            let (at, moved) = self.step(from, unit, count);
            return ((at, at), moved);
        }
        let first = self.around(from, unit).0;
        let (mut at, mut moved) = self.step(first, unit, count);
        // The end of the text is no piece, unless an empty line stands there.
        if at == self.len() && moved > 0 && self.around(at, unit).0 != at {
            at = self.around(at, unit).0;
            moved -= 1;
        }
        (self.around(at, unit), moved)
    }
    /// The boxes of a range, one for each line in sight.
    pub fn boxes(&self, from: usize, to: usize) -> Vec<[f64; 4]> {
        let mut out = vec![];
        for line in &self.lines {
            let (a, b) = (from.max(line.from), to.min(line.to));
            if a >= b {
                continue;
            }
            // Mixed directions can put later letters further left.
            let stops = &line.stops[a - line.from..=b - line.from];
            let (lo, hi) = stops.iter().fold((1f64, 0f64), |(lo, hi), &s| (lo.min(s), hi.max(s)));
            let [x, y, width, height] = line.bounds;
            out.push([x + lo * width, y, (hi - lo).max(0.) * width, height]);
        }
        out
    }
    /// The position nearest to a point in the window.
    pub fn at_point(&self, x: f64, y: f64) -> usize {
        let away = |l: &&Line| (l.bounds[1] - y).max(y - l.bounds[1] - l.bounds[3]).max(0.);
        let Some(line) = self.lines.iter().min_by(|a, b| away(a).total_cmp(&away(b))) else { return 0 };
        let along = (x - line.bounds[0]) / line.bounds[2].max(1.);
        let nearest = (0..line.stops.len()).min_by(|&a, &b| (line.stops[a] - along).abs().total_cmp(&(line.stops[b] - along).abs()));
        line.from + nearest.unwrap_or(0)
    }
    /// Where the caret stands at a position: a box without a width.
    #[cfg(target_os = "macos")]
    pub fn caret(&self, at: usize) -> Option<[f64; 4]> {
        // Where a line wraps, the caret stands at the start of the next one.
        let line = self.lines.iter().rev().find(|l| l.from <= at && at <= l.to)?;
        let [x, y, width, height] = line.bounds;
        Some([x + line.stops[at - line.from] * width, y, 0., height])
    }
    /// How many units of UTF-16 come before a position.
    #[cfg(target_os = "macos")]
    pub fn to_utf16(&self, at: usize) -> usize {
        self.slice(0, at).encode_utf16().count()
    }
    /// The character that holds a unit of UTF-16, or the end.
    #[cfg(target_os = "macos")]
    pub fn from_utf16(&self, unit: usize) -> usize {
        let mut seen = 0;
        (0..self.len()).find(|&i| {
            seen += self.slice(i, i + 1).encode_utf16().count();
            seen > unit
        })
        .unwrap_or(self.len())
    }
    /// The number of the line at a position.
    #[cfg(target_os = "macos")]
    pub fn line_at(&self, at: usize) -> usize {
        let (from, _) = self.around(at, Unit::Line);
        self.starts(Unit::Line).iter().take_while(|&&s| s < from).count()
    }
    #[cfg(target_os = "macos")]
    pub fn line(&self, number: usize) -> Option<(usize, usize)> {
        let from = *self.starts(Unit::Line).get(number)?;
        let line = self.around(from, Unit::Line);
        (line.0 == from).then_some(line)
    }
    /// The first and last position in sight.
    pub fn in_sight(&self) -> (usize, usize) {
        match (self.lines.first(), self.lines.last()) {
            (Some(a), Some(b)) => (a.from, b.to),
            _ => (0, self.len()),
        }
    }
    pub fn find(&self, needle: &str, from: usize, to: usize, backward: bool, ignore_case: bool) -> Option<(usize, usize)> {
        if needle.is_empty() {
            return None;
        }
        let length = needle.graphemes(true).count();
        let wanted = needle.to_lowercase();
        let fits = |&at: &usize| {
            let part = self.slice(at, at + length);
            part == needle || ignore_case && part.to_lowercase() == wanted
        };
        let mut places = from..(to + 1).saturating_sub(length).max(from);
        let at = if backward { places.rev().find(fits) } else { places.find(fits) }?;
        Some((at, at + length))
    }
}
