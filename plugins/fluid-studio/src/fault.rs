//! Errors written for an agent to act on: what was received, what is allowed
//! and one change that would work.
use serde::Serialize;

pub type Result<T> = std::result::Result<T, Box<Fault>>;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fault {
    /// Stable identifier such as `unknown_option`.
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fix: String,
    /// Recipe line, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}
impl Fault {
    pub fn new(code: &str, message: impl Into<String>) -> Box<Self> {
        Box::new(Self { code: code.into(), message: message.into(), ..Self::default() })
    }
    pub fn fix(mut self: Box<Self>, fix: impl Into<String>) -> Box<Self> {
        self.fix = fix.into();
        self
    }
    pub fn line(mut self: Box<Self>, line: Option<u32>) -> Box<Self> {
        self.line = self.line.or(line);
        self
    }
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)?;
        if let Some(line) = self.line {
            write!(f, " Line {line}.")?;
        }
        if !self.fix.is_empty() {
            write!(f, " Try: {}", self.fix)?;
        }
        Ok(())
    }
}
impl std::error::Error for Fault {}

/// A name that nobody knows, with the closest one that exists.
pub fn unknown(what: &str, name: &str, known: &[&str]) -> Box<Fault> {
    let name: String = name.chars().take(60).collect();
    let fault = Fault::new(&format!("unknown_{}", what.replace(' ', "_")), format!("There is no {what} `{name}`. There is {}.", known.join(", ")));
    match nearest(&name, known) {
        Some(best) => fault.fix(best),
        None => fault,
    }
}
pub fn nearest<'a>(word: &str, known: &[&'a str]) -> Option<&'a str> {
    let word: Vec<char> = word.to_ascii_lowercase().chars().collect();
    known
        .iter()
        .map(|k| (distance(&word, &k.to_ascii_lowercase().chars().collect::<Vec<_>>()), *k))
        .filter(|(d, k)| *d <= 1 + k.len().max(word.len()) / 3)
        .min_by_key(|(d, _)| *d)
        .map(|(_, k)| k)
}
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let next = (corner + usize::from(x != y)).min(row[j] + 1).min(row[j + 1] + 1);
            corner = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}
