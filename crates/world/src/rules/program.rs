//! Program text assembled from several source files, with a record of where
//! each part came from. A refused name is reported where its author wrote it,
//! not where it ended up in the linked program.

use std::ops::{Deref, Range};

/// What `cook_rules` accepts: plain script text, or a linked `Program`.
pub trait Source: Sync {
    fn text(&self) -> &str;
    /// `file:line:column` of a byte of the text, unless the engine added it.
    fn locate(&self, at: usize) -> Option<String>;
    /// Whether the author wrote the string that starts here as text to show,
    /// between interface tags, and not as a value.
    fn shown(&self, _at: usize) -> bool {
        false
    }
    /// Plain text may already contain the calls that linking adds.
    fn linked(&self) -> bool {
        false
    }
    /// The view of actors that a world script without the SDK is given.
    fn actor_view(&self) -> Option<&crate::sdk::ActorView> {
        None
    }
}
impl Source for str {
    fn text(&self) -> &str {
        self
    }
    fn locate(&self, at: usize) -> Option<String> {
        Some(format!("line {}", position(self, at)))
    }
}
impl Source for String {
    fn text(&self) -> &str {
        self
    }
    fn locate(&self, at: usize) -> Option<String> {
        self.as_str().locate(at)
    }
}
impl<T: Source + ?Sized> Source for &T {
    fn text(&self) -> &str {
        (**self).text()
    }
    fn locate(&self, at: usize) -> Option<String> {
        (**self).locate(at)
    }
    fn shown(&self, at: usize) -> bool {
        (**self).shown(at)
    }
    fn linked(&self) -> bool {
        (**self).linked()
    }
    fn actor_view(&self) -> Option<&crate::sdk::ActorView> {
        (**self).actor_view()
    }
}
impl Source for Program {
    fn text(&self) -> &str {
        &self.text
    }
    fn locate(&self, at: usize) -> Option<String> {
        let piece = &self.pieces[self.pieces.partition_point(|p| p.text.start <= at).checked_sub(1)?];
        let (file, source) = &self.files[piece.file];
        (at <= piece.text.end)
            .then(|| format!("{file}:{}", position(source, piece.from + at - piece.text.start)))
    }
    fn shown(&self, at: usize) -> bool {
        self.shown.binary_search(&at).is_ok()
    }
    fn linked(&self) -> bool {
        true
    }
    fn actor_view(&self) -> Option<&crate::sdk::ActorView> {
        self.actor_view.as_ref()
    }
}

/// The one-based line and column, in characters, of a byte.
fn position(source: &str, at: usize) -> String {
    let before = &source[..source.floor_char_boundary(at)];
    let line = before.rfind('\n').map_or(0, |i| i + 1);
    format!("{}:{}", before.matches('\n').count() + 1, before[line..].chars().count() + 1)
}

#[derive(Debug, Default, Clone)]
pub struct Program {
    text: String,
    files: Vec<(String, String)>,
    /// In text order.
    pieces: Vec<Piece>,
    /// Where each string of shown text starts, in order.
    shown: Vec<usize>,
    pub(crate) actor_view: Option<crate::sdk::ActorView>,
}
#[derive(Debug, Clone)]
struct Piece {
    text: Range<usize>,
    file: usize,
    from: usize,
}
impl Deref for Program {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}
impl std::fmt::Display for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}
impl Program {
    /// Start with one whole source file.
    pub fn script(file: &str, source: &str) -> Self {
        let mut out = Self::default();
        out.push_script(file, source);
        out
    }
    /// Add text that no author wrote.
    pub fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }
    pub fn push_script(&mut self, file: &str, source: &str) {
        self.open(file, source);
        self.copy(source, 0);
    }
    /// Name the file that the following `copy` calls read.
    pub fn open(&mut self, file: &str, source: &str) {
        self.files.push((file.into(), source.into()));
    }
    /// Add text that stands for the open file from byte `from`.
    pub fn copy(&mut self, text: &str, from: usize) {
        let start = self.text.len();
        self.text.push_str(text);
        self.pieces.push(Piece { text: start..self.text.len(), file: self.files.len() - 1, from });
    }
    /// Add a string literal that stands for text the interface shows.
    pub fn copy_shown(&mut self, literal: &str, from: usize) {
        self.shown.push(self.text.len());
        self.copy(literal, from);
    }
    pub fn append(&mut self, other: Self) {
        let (start, files) = (self.text.len(), self.files.len());
        self.text.push_str(&other.text);
        self.files.extend(other.files);
        self.shown.extend(other.shown.into_iter().map(|at| at + start));
        self.pieces.extend(other.pieces.into_iter().map(|p| Piece {
            text: p.text.start + start..p.text.end + start,
            file: p.file + files,
            from: p.from,
        }));
    }
    pub fn truncate(&mut self, len: usize) {
        self.text.truncate(len);
        self.pieces.retain(|p| p.text.end <= len);
        self.shown.retain(|at| *at < len);
    }
}
