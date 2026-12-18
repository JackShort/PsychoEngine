//! Inline styled runs inside one shaped paragraph. Spans never become layout
//! boxes. They only change the paint of the glyphs they cover.
use crate::{Color, layout::Text};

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
