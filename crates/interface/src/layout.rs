//! Resolve layout and paint independently. Taffy owns all box computation.
use super::{
    Color, Fields, Result, Viewport,
    css::{color, number},
};
use std::f32::consts::PI;
use taffy::{prelude::*, style::Overflow};
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Text {
    pub size: f32,
    pub line: f32,
    pub letter: f32,
    pub family: String,
    pub weight: u16,
    pub wrap: bool,
    #[serde(skip)]
    pub editable: bool,
    pub rtl: bool,
    pub align: String,
    pub lang: String,
}
impl Text {
    pub(crate) fn alignment(&self) -> f32 {
        match self.align.as_str() {
            "center" => 0.5,
            "right" => 1.,
            "left" => 0.,
            "end" => {
                if self.rtl {
                    0.
                } else {
                    1.
                }
            }
            _ => {
                if self.rtl {
                    1.
                } else {
                    0.
                }
            }
        }
    }
}
/// A straight blend of two colors across a box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    pub degrees: f32,
    /// The second color. The first is the background color.
    pub end: Color,
    /// Where each color sits, from 0 at the start of the box to 1 at its end.
    pub stops: [f32; 2],
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub offset: [f32; 2],
    /// Twice the standard deviation of the blur, as in CSS.
    pub blur: f32,
    pub color: Color,
}
#[derive(Clone, Debug)]
pub struct Paint {
    pub text: Text,
    pub color: Color,
    pub bg: Color,
    pub gradient: Option<Gradient>,
    pub border: Color,
    pub border_width: f32,
    pub radius: f32,
    pub alpha: f32,
    pub transform: Transform,
    pub visible: bool,
    pub interactive: bool,
    pub layer: i32,
    pub shadow: Option<Shadow>,
    pub clip: bool,
    pub scrollable: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Transform {
    pub translate: [(f32, bool); 2],
    pub pivot: [f32; 2],
    pub scale: [f32; 2],
    pub radians: f32,
}
impl Default for Transform {
    fn default() -> Self {
        Self {
            translate: [(0., false); 2],
            pivot: [0.5; 2],
            scale: [1.; 2],
            radians: 0.,
        }
    }
}
fn align(v: &str) -> Result<Option<AlignItems>> {
    Ok(match v {
        "center" => Some(AlignItems::Center),
        "stretch" => Some(AlignItems::Stretch),
        "start" | "flex-start" => Some(AlignItems::Start),
        "end" | "flex-end" => Some(AlignItems::End),
        "baseline" => Some(AlignItems::Baseline),
        "auto" => None,
        _ => return Err(format!("invalid item alignment {v}")),
    })
}
fn distribute(v: &str) -> Result<Option<AlignContent>> {
    Ok(match v {
        "center" => Some(AlignContent::Center),
        "stretch" => Some(AlignContent::Stretch),
        "start" | "flex-start" => Some(AlignContent::FlexStart),
        "end" | "flex-end" => Some(AlignContent::FlexEnd),
        "space-between" => Some(AlignContent::SpaceBetween),
        "space-around" => Some(AlignContent::SpaceAround),
        "space-evenly" => Some(AlignContent::SpaceEvenly),
        "normal" => None,
        _ => return Err(format!("invalid content alignment {v}")),
    })
}
fn grid_line(v: &str) -> Result<Line<GridPlacement>> {
    if v == "auto" {
        return Ok(auto());
    }
    if let Some(s) = v.strip_prefix("span ") {
        return Ok(span(
            s.trim()
                .parse::<u16>()
                .ok()
                .filter(|n| (1..=256).contains(n))
                .ok_or("expected span 1..256")?,
        ));
    }
    Ok(line(
        v.parse::<i16>()
            .ok()
            .filter(|n| *n != 0 && n.unsigned_abs() <= 256)
            .ok_or("expected grid line -256..256")?,
    ))
}
/// A gradient color and its position along the box.
fn stop(v: &str, place: f32) -> Result<(Color, f32)> {
    let Some((tone, at)) = v.split_once(char::is_whitespace) else {
        return Ok((color(v)?, place));
    };
    let at = at
        .trim()
        .strip_suffix('%')
        .and_then(|n| number(n).ok())
        .filter(|n| (0. ..=100.).contains(n))
        .ok_or_else(|| format!("Place a gradient color from 0% to 100%, got {}", at.trim()))?;
    Ok((color(tone)?, at / 100.))
}
struct Units {
    size: [f32; 2],
    em: f32,
}
impl Units {
    fn px(&self, v: &str) -> Result<f32> {
        for (unit, base) in [
            ("px", 1.),
            ("vw", self.size[0] / 100.),
            ("vh", self.size[1] / 100.),
            ("rem", 16.),
            ("em", self.em),
        ] {
            if let Some(s) = v.strip_suffix(unit) {
                return Ok((number(s)? * base).clamp(-100000., 100000.));
            }
        }
        number(v)
    }
    fn val(&self, v: &str) -> Result<(f32, bool)> {
        if let Some(s) = v.strip_suffix('%') {
            Ok((number(s)? / 100., true))
        } else {
            Ok((self.px(v)?, false))
        }
    }
    fn len<T: FromLength + FromPercent>(&self, v: &str) -> Result<T> {
        let (x, p) = self.val(v)?;
        Ok(if p { percent(x) } else { length(x) })
    }
    fn dim<T: FromLength + FromPercent + TaffyAuto>(&self, v: &str) -> Result<T> {
        if v == "auto" { Ok(auto()) } else { self.len(v) }
    }
    fn tracks(&self, v: &str) -> Result<Vec<GridTemplateComponent<String>>> {
        let (n, s) = if let Some(rep) = v.strip_prefix("repeat(").and_then(|s| s.strip_suffix(')'))
        {
            let (n, tracks) = rep
                .split_once(',')
                .ok_or("expected repeat(count, tracks)")?;
            (
                n.trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|v| (1..=1024).contains(v))
                    .ok_or("repeat needs 1 to 1024 tracks")?,
                tracks,
            )
        } else {
            (1, v)
        };
        let mut tracks = vec![];
        for _ in 0..n {
            for token in s.split_whitespace() {
                if tracks.len() >= 1024 {
                    return Err("grid track limit".into());
                }
                tracks.push(if let Some(rel) = token.strip_suffix("fr") {
                    fr(number(rel)?.max(0.))
                } else {
                    self.dim(token)?
                });
            }
        }
        if tracks.is_empty() {
            return Err("empty grid tracks".into());
        }
        Ok(tracks)
    }
    fn transform(&self, src: &str, origin: &str) -> Result<Transform> {
        let mut tr = Transform::default();
        for (i, w) in origin.split_whitespace().enumerate() {
            if i > 1 {
                return Err("expected x y pivot".into());
            }
            tr.pivot[i] = match w {
                "left" | "top" => 0.,
                "center" => 0.5,
                "bottom" | "right" => 1.,
                s => number(s.strip_suffix('%').ok_or("pivot expects percentages")?)? / 100.,
            };
        }
        if src == "none" {
            return Ok(tr);
        }
        for item in src.split(')').filter(|s| !s.trim().is_empty()) {
            let (key, args) = item
                .trim()
                .split_once('(')
                .ok_or("expected transform function")?;
            let mut values = args.split(',').map(str::trim);
            let x = values.next().unwrap_or("");
            match key {
                "translateX" => tr.translate[0] = self.val(x)?,
                "translateY" => tr.translate[1] = self.val(x)?,
                "translate" => {
                    tr.translate = [self.val(x)?, self.val(values.next().unwrap_or("0"))?]
                }
                "scale" => {
                    tr.scale = [
                        number(x)?.clamp(0., 64.),
                        number(values.next().unwrap_or(x))?.clamp(0., 64.),
                    ]
                }
                "rotate" => {
                    tr.radians = number(x.strip_suffix("deg").ok_or("expected angle in degrees")?)?
                        * PI
                        / 180.
                }
                _ => return Err(format!("unsupported transform {key}")),
            }
        }
        Ok(tr)
    }
}
fn rect<'a, T: Copy>(
    values: &'a Fields,
    key: &str,
    default: &'a str,
    parse: impl Fn(&str) -> Result<T>,
) -> Result<Rect<T>> {
    let mut v = values
        .get(key)
        .map(|s| s.split_whitespace().collect::<Vec<_>>())
        .unwrap_or_else(|| vec![default]);
    v = match v.as_slice() {
        [a] => vec![a, a, a, a],
        [a, b] => vec![a, b, a, b],
        [a, b, c] => vec![a, b, c, b],
        [_, _, _, _] => v,
        _ => return Err(format!("expected 1 to 4 lengths in {key}")),
    };
    for (i, dir) in ["top", "right", "bottom", "left"].into_iter().enumerate() {
        if let Some(value) = values.get(&if key == "inset" {
            dir.to_string()
        } else {
            format!("{key}-{dir}")
        }) {
            v[i] = value
        }
    }
    Ok(Rect {
        top: parse(v[0])?,
        right: parse(v[1])?,
        bottom: parse(v[2])?,
        left: parse(v[3])?,
    })
}
pub fn compute(props: &Fields, v: &Viewport, tag: &str) -> Result<(Style, Paint)> {
    let get = |k: &str| props.get(k).map(String::as_str);
    macro_rules! val {
        ($name:expr,$fallback:expr) => {
            get($name).unwrap_or($fallback)
        };
    }
    let mut u = Units {
        size: v.logical(),
        em: 16.,
    };
    let size = (u.px(val!("font-size", "16px"))? * v.text_scale).clamp(3., 1024.);
    u.em = size;
    let line = match val!("line-height", "1.3") {
        n if n.ends_with("px") || n.ends_with("em") => u.px(n)?,
        n => number(n)? * size,
    };
    let rtl = match val!("direction", "auto") {
        "auto" => v.rtl(),
        "ltr" => false,
        "rtl" => true,
        _ => return Err("direction accepts auto, ltr or rtl".into()),
    };
    let text = Text {
        size,
        line: line.clamp(1., 2048.),
        letter: u.px(val!("letter-spacing", "0"))?,
        family: val!("font-family", "system")
            .trim_matches(['\'', '"'])
            .to_string(),
        weight: match val!("font-weight", "400") {
            "bold" => 700,
            "normal" => 400,
            n => n.parse().map_err(|_| "expected font weight")?,
        },
        wrap: tag != "input" && val!("white-space", "normal") != "nowrap",
        editable: tag == "input" || tag == "textarea",
        rtl,
        align: val!(
            "text-align",
            if tag == "button" { "center" } else { "start" }
        )
        .into(),
        lang: v.locale.clone(),
    };
    let mut s = Style::default();
    s.display = match val!("display", "flex") {
        "flex" => Display::Flex,
        "grid" => Display::Grid,
        "block" => Display::Block,
        "none" => Display::None,
        k => return Err(format!("unsupported display {k}")),
    };
    s.position = match val!("position", "relative") {
        "relative" => Position::Relative,
        "absolute" => Position::Absolute,
        k => return Err(format!("unsupported position {k}")),
    };
    s.inset = rect(props, "inset", "auto", |x| u.dim(x))?;
    s.margin = rect(props, "margin", "0", |x| u.dim(x))?;
    s.padding = rect(props, "padding", "0", |x| u.len(x))?;
    s.size = Size {
        width: u.dim(val!("width", "auto"))?,
        height: u.dim(val!("height", "auto"))?,
    };
    s.min_size = Size {
        width: u.dim(val!("min-width", "auto"))?,
        height: u.dim(val!("min-height", "auto"))?,
    };
    s.max_size = Size {
        width: u.dim(val!("max-width", "auto"))?,
        height: u.dim(val!("max-height", "auto"))?,
    };
    s.aspect_ratio = get("aspect-ratio")
        .map(number)
        .transpose()?
        .map(|n| n.max(0.0001));
    let mut gap = val!("gap", "0").split_whitespace();
    let row = gap.next().unwrap_or("0");
    let col = gap.next().unwrap_or(row);
    s.gap = Size {
        width: u.len(val!("column-gap", col))?,
        height: u.len(val!("row-gap", row))?,
    };
    s.flex_direction = match val!("flex-direction", "row") {
        "row" => {
            if rtl {
                FlexDirection::RowReverse
            } else {
                FlexDirection::Row
            }
        }
        "row-reverse" => {
            if rtl {
                FlexDirection::Row
            } else {
                FlexDirection::RowReverse
            }
        }
        "column" => FlexDirection::Column,
        "column-reverse" => FlexDirection::ColumnReverse,
        k => return Err(format!("unsupported flex direction {k}")),
    };
    s.flex_wrap = match val!("flex-wrap", "nowrap") {
        "wrap" => FlexWrap::Wrap,
        "wrap-reverse" => FlexWrap::WrapReverse,
        "nowrap" => FlexWrap::NoWrap,
        _ => return Err("invalid flex-wrap".into()),
    };
    if let Some(flex) = get("flex") {
        match flex {
            "auto" => s.flex_grow = 1.,
            "none" => s.flex_shrink = 0.,
            v => {
                let mut it = v.split_whitespace();
                s.flex_grow = number(it.next().ok_or("invalid flex")?)?.max(0.);
                s.flex_shrink = number(it.next().unwrap_or("1"))?.max(0.);
                s.flex_basis = u.dim(it.next().unwrap_or("0%"))?;
            }
        }
    }
    if let Some(g) = get("flex-grow") {
        s.flex_grow = number(g)?.max(0.)
    }
    if let Some(g) = get("flex-shrink") {
        s.flex_shrink = number(g)?.max(0.)
    }
    if let Some(g) = get("flex-basis") {
        s.flex_basis = u.dim(g)?
    }
    s.align_items = align(val!("align-items", "auto"))?;
    s.align_self = align(val!("align-self", "auto"))?;
    s.justify_items = align(val!("justify-items", "auto"))?;
    s.justify_self = align(val!("justify-self", "auto"))?;
    s.align_content = distribute(val!("align-content", "normal"))?;
    s.justify_content = distribute(val!("justify-content", "normal"))?;
    if let Some(t) = get("grid-template-rows") {
        s.grid_template_rows = u.tracks(t)?
    }
    if let Some(t) = get("grid-template-columns") {
        s.grid_template_columns = u.tracks(t)?
    }
    s.grid_row = grid_line(val!("grid-row", "auto"))?;
    s.grid_column = grid_line(val!("grid-column", "auto"))?;
    // A textarea is its own scroll owner unless the author says otherwise.
    let overflow = match val!(
        "overflow",
        if tag == "textarea" { "auto" } else { "visible" }
    ) {
        "hidden" | "clip" => Overflow::Hidden,
        "visible" => Overflow::Visible,
        "auto" | "scroll" => Overflow::Scroll,
        _ => return Err("invalid overflow".into()),
    };
    s.overflow.x = overflow;
    s.overflow.y = overflow;
    let mut border = val!("border", "0 solid transparent").split_whitespace();
    let width = border.next().unwrap_or("0");
    let border_width = u
        .px(val!(
            "border-width",
            if width == "none" { "0" } else { width }
        ))?
        .max(0.);
    let color_tag = border.next().unwrap_or("transparent");
    let border_color = if color_tag == "solid" {
        border.next().unwrap_or("transparent")
    } else {
        color_tag
    };
    s.border = Rect {
        top: length(border_width),
        bottom: length(border_width),
        left: length(border_width),
        right: length(border_width),
    };
    let shadow = if let Some(x) = get("text-shadow").filter(|s| *s != "none") {
        let args = x.split_whitespace().collect::<Vec<_>>();
        let (x, y, blur, tone) = match args[..] {
            [x, y, tone] => (x, y, "0", tone),
            [x, y, blur, tone] => (x, y, blur, tone),
            _ => return Err("Expected text-shadow: x y color, or x y blur color".into()),
        };
        let blur = u.px(blur)?;
        if blur < 0. {
            return Err("The blur of a text shadow cannot be negative".into());
        }
        Some(Shadow { offset: [u.px(x)?, u.px(y)?], blur, color: color(tone)? })
    } else {
        None
    };
    let background = val!("background-color", val!("background", "transparent"));
    let (bg, gradient) = if let Some(parts) = background
        .strip_prefix("linear-gradient(")
        .and_then(|v| v.strip_suffix(')'))
    {
        let fields = parts.split(',').map(str::trim).collect::<Vec<_>>();
        let (degrees, ends) = match &fields[..] {
            [_, _] => (180., &fields[..]),
            [angle, _, _] => (
                match *angle {
                    "to top" => 0.,
                    "to right" => 90.,
                    "to bottom" => 180.,
                    "to left" => 270.,
                    v => number(
                        v.strip_suffix("deg")
                            .ok_or("Use a side or an angle in degrees for a linear gradient")?,
                    )?,
                },
                &fields[1..],
            ),
            _ => {
                return Err("Expected linear-gradient(direction, color, color) with two colors, each with an optional position such as 40%".into());
            }
        };
        let (start, from) = stop(ends[0], 0.)?;
        let (end, to) = stop(ends[1], 1.)?;
        // As in CSS, a color never sits before the one ahead of it.
        let stops = [from, to.max(from)];
        (start, Some(Gradient { degrees: degrees.rem_euclid(360.), end, stops }))
    } else {
        (color(background)?, None)
    };
    let paint = Paint {
        text,
        color: color(val!("color", "white"))?,
        bg,
        gradient,
        border: color(val!("border-color", border_color))?,
        border_width,
        radius: u.px(val!("border-radius", "0"))?.max(0.),
        transform: u.transform(
            val!("transform", "none"),
            val!("transform-origin", "50% 50%"),
        )?,
        alpha: number(val!("opacity", "1"))?.clamp(0., 1.),
        visible: s.display != Display::None && val!("visibility", "visible") != "hidden",
        interactive: val!("pointer-events", "auto") != "none",
        layer: number(val!("z-index", "0"))? as i32,
        clip: overflow != Overflow::Visible,
        scrollable: overflow == Overflow::Scroll,
        shadow,
    };
    Ok((s, paint))
}
