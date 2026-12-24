//! Errors written for an agent to act on. State what was received, what is
//! allowed and one concrete change that would work.
use serde::Serialize;
use std::borrow::Cow;

pub type Result<T> = std::result::Result<T, Box<Fault>>;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fault {
    /// Stable identifier such as `bevel_too_wide`.
    pub code: String,
    /// What went wrong, with the received value and the allowed range.
    pub message: String,
    /// One change that would work, as recipe code where possible.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fix: String,
    /// The part being built, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// Recipe line of the operation, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// What the recipe printed before it stopped.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub logs: Vec<String>,
}

impl Fault {
    pub fn new(code: &str, message: impl Into<String>) -> Box<Self> {
        Box::new(Self {
            code: code.into(),
            message: message.into(),
            ..Self::default()
        })
    }
    /// Attach one change that would work.
    pub fn fix(mut self: Box<Self>, fix: impl Into<String>) -> Box<Self> {
        self.fix = fix.into();
        self
    }
    /// The last of what the recipe printed, in a size that can be read.
    pub fn logs(mut self: Box<Self>, printed: &[String]) -> Box<Self> {
        let last = &printed[printed.len().saturating_sub(20)..];
        self.logs = last.iter().map(|l| l.chars().take(200).collect()).collect();
        self
    }
    /// Shorten whatever a recipe made too long to read, such as a name of a
    /// million letters.
    pub fn short(mut self: Box<Self>) -> Box<Self> {
        for (text, most) in [(&mut self.message, 4_000), (&mut self.fix, 1_000)] {
            if let Cow::Owned(less) = brief(text, most) {
                *text = less;
            }
        }
        if let Some(Cow::Owned(less)) = self.part.as_deref().map(|p| brief(p, 200)) {
            self.part = Some(less);
        }
        self
    }
    pub fn part(mut self: Box<Self>, name: &str) -> Box<Self> {
        self.part.get_or_insert_with(|| name.into());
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
        if !self.fix.is_empty() {
            write!(f, " Try: {}", self.fix)?;
        }
        Ok(())
    }
}
impl std::error::Error for Fault {}

/// Bytes of a word that can still be a misspelling. Comparing takes time by
/// both lengths, and a recipe may name things by text of any length.
const MAX_WORD: usize = 80;
/// Words compared with one other.
const MAX_WORDS: usize = 5_000;

/// Text of any length, short enough for a message. Leaves out the middle.
pub fn brief(text: &str, most: usize) -> Cow<'_, str> {
    if text.len() <= most {
        return text.into();
    }
    let half = most / 2;
    let head = (0..=half).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
    let tail = (text.len() - half..=text.len()).find(|&i| text.is_char_boundary(i)).unwrap_or(text.len());
    format!("{} ... {}", &text[..head], &text[tail..]).into()
}

/// The closest allowed word, for "did you mean" hints. None for a word that is
/// too long to be a slip.
pub fn nearest<'a>(word: &str, options: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    if word.len() > MAX_WORD {
        return None;
    }
    let word = word.to_ascii_lowercase();
    options
        .into_iter()
        .filter(|o| o.len() <= MAX_WORD)
        .take(MAX_WORDS)
        .map(|o| (distance(&word, &o.to_ascii_lowercase()), o))
        .filter(|(d, o)| *d <= 1 + o.len().max(word.len()) / 3)
        .min_by_key(|(d, _)| *d)
        .map(|(_, o)| o)
}
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1).min(row[j] + 1).min(diagonal + usize::from(x != *y));
            diagonal = above;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggests_only_close_words() {
        assert_eq!(nearest("cylindr", ["box", "cylinder"]), Some("cylinder"));
        assert_eq!(nearest("Bevle", ["bevel", "cut"]), Some("bevel"));
        assert_eq!(nearest("zebra", ["box", "cut"]), None);
    }
    #[test]
    fn words_of_any_length_are_answered_at_once() {
        let long = "a".repeat(3_000_000);
        let other = format!("{long}b");
        let clock = std::time::Instant::now();
        assert_eq!(nearest(&long, [other.as_str(), "aa"]), None);
        assert_eq!(nearest("bevle", [other.as_str(), "bevel"]), Some("bevel"));
        assert!(clock.elapsed().as_secs() < 5);
    }
    #[test]
    fn long_text_keeps_both_ends() {
        assert_eq!(brief("short", 20), "short");
        let text = brief("ééééééééééééééééééééé!", 11).into_owned();
        assert_eq!(text, "éé ... éé!");
        let fault = Fault::new("x", format!("`{}` is too long.", "n".repeat(99_999))).part(&"p".repeat(9_999)).short();
        assert!(fault.message.len() < 5_000 && fault.message.ends_with("too long."), "{}", fault.message.len());
        assert!(fault.part.is_some_and(|p| p.len() < 300));
    }
}
