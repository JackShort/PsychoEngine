//! A line for the player to read, in one language or in several.
use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_BYTES: usize = 640;
const MAX_LANGUAGES: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Caption {
    One(String),
    /// By language, such as `en` or `pt-BR`.
    Many(BTreeMap<String, String>),
}
impl Caption {
    /// The line in the language of the reader: in just that one, in the same without the region, in
    /// English, or in whichever there is.
    pub fn read(&self, locale: &str) -> &str {
        match self {
            Self::One(text) => text,
            Self::Many(all) => {
                let base = locale.split('-').next().unwrap_or("");
                [locale, base, "en"].iter().find_map(|key| all.get(*key)).or_else(|| all.values().next()).map_or("", String::as_str)
            }
        }
    }
    pub fn validate(&self) -> Result<()> {
        let fits = |text: &String| text.len() <= MAX_BYTES;
        let tag = |key: &String| (2..=35).contains(&key.len()) && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
        match self {
            Self::One(text) if fits(text) => Ok(()),
            Self::Many(all) if (1..=MAX_LANGUAGES).contains(&all.len()) && all.keys().all(tag) && all.values().all(fits) => Ok(()),
            _ => Err(format!("a caption is a text of up to {MAX_BYTES} bytes, or one for each language, such as {{\"en\":\"Yes\",\"de\":\"Ja\"}}")),
        }
    }
}
