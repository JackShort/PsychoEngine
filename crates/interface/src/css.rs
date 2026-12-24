//! CSS authoring subset. Parsing and cascade run without any browser APIs.
use super::{Color, Fields, Map, Result, Viewport};
use serde::{Deserialize, Serialize};
use std::rc::Rc;
pub const PROPERTIES: &str = "display visibility position top right bottom left inset width min-width max-width height min-height max-height aspect-ratio padding margin padding-left padding-right padding-top padding-bottom margin-left margin-right margin-top margin-bottom gap row-gap column-gap flex-direction flex-wrap flex flex-grow flex-shrink flex-basis align-items align-self align-content justify-content justify-items justify-self grid-template-columns grid-template-rows grid-column grid-row overflow pointer-events z-index background background-color color border border-radius border-width border-color opacity font-size font-family font-weight line-height letter-spacing text-align white-space direction text-transform text-shadow transform transform-origin transition animation";
pub const MAX_CSS_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_RULES: usize = 16_384;
pub const MAX_ANIMATIONS: usize = 1024;
const MAX_KEYFRAMES: usize = 256;
const MAX_MEDIA_DEPTH: usize = 16;
const MAX_SELECTOR_PARTS: usize = 32;
const MAX_DECL_VALUE_LEN: usize = 16_384;
const MAX_VAR_EXPANSION_LEN: usize = 32_768;
pub fn property(name: &str) -> bool {
    name.starts_with("--") || PROPERTIES.split_whitespace().any(|p| p == name)
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Sheet {
    rules: Vec<Rule>,
    frames: Map<String, Vec<(f32, Fields)>>,
    #[serde(skip)]
    index: Option<RuleIndex>,
}
/// Rightmost-selector lookup buckets preserving exact cascade order.
#[derive(Clone, Debug, Default)]
struct RuleIndex {
    by_id: std::collections::HashMap<String, Vec<usize>>,
    by_class: std::collections::HashMap<String, Vec<usize>>,
    by_tag: std::collections::HashMap<String, Vec<usize>>,
    universal: Vec<usize>,
}
fn selector_bucket(sel: &str) -> (u8, &str) {
    let mut pos = 0;
    let mut best_class: Option<&str> = None;
    let mut best_tag: Option<&str> = None;
    while pos < sel.len() {
        let seg = &sel[pos..];
        let symbol = seg.as_bytes()[0];
        let start = usize::from(matches!(symbol, b'.' | b'#' | b':'));
        let n = seg[start..]
            .find(['.', '#', ':'])
            .map(|i| i + start)
            .unwrap_or(seg.len());
        if n == 0 {
            break;
        }
        let val = &seg[start..n];
        match symbol {
            b'#' => return (1, val),
            b'.' => {
                if best_class.is_none() {
                    best_class = Some(val);
                }
            }
            b':' => {}
            _ if val != "*" => {
                if best_tag.is_none() {
                    best_tag = Some(val);
                }
            }
            _ => {}
        }
        pos += n;
    }
    if let Some(c) = best_class {
        (2, c)
    } else if let Some(tag) = best_tag {
        (3, tag)
    } else {
        (0, "")
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Rule {
    selector: Vec<String>,
    priority: usize,
    min: f32,
    max: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    height: Option<[f32; 2]>,
    /// The player preferences a media query asked for: more contrast, then
    /// reduced motion. `None` does not care.
    #[serde(default, skip_serializing_if = "indifferent")]
    prefers: [Option<bool>; 2],
    props: Fields,
    line: usize,
}
fn indifferent(v: &[Option<bool>; 2]) -> bool {
    *v == [None; 2]
}
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Target {
    pub tag: String,
    pub id: String,
    pub class: String,
    pub active: bool,
    pub focus: bool,
    pub hover: bool,
    pub disabled: bool,
    pub selected: bool,
    pub dragging: bool,
    pub dragover: bool,
}
/// What an element hands down: itself, for selectors that ask about ancestors,
/// and the values its children inherit. An element whose own share and whose
/// ancestors stay the same keeps the same one, so a child can tell by the
/// pointer that nothing above it changed.
#[derive(Debug)]
pub struct Cascade {
    pub target: Target,
    pub passed: Fields,
    pub up: Option<Rc<Cascade>>,
}
impl Cascade {
    pub fn new(target: Target, style: &Fields, up: Option<Rc<Cascade>>) -> Self {
        let passed = style.iter().filter(|(k, _)| inherited(k));
        Self { target, passed: passed.map(|(k, v)| (k.clone(), v.clone())).collect(), up }
    }
}
fn inherited(property: &str) -> bool {
    property.starts_with("--")
        || matches!(
            property,
            "font-size"
                | "line-height"
                | "color"
                | "font-family"
                | "font-weight"
                | "letter-spacing"
                | "text-align"
                | "direction"
                | "white-space"
                | "text-transform"
                | "visibility"
        )
}
fn identifier(x: &str) -> bool {
    !x.is_empty()
        && x.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
fn simple(sel: &str, t: &Target, root: bool) -> bool {
    let mut pos = 0;
    while pos < sel.len() {
        let seg = &sel[pos..];
        let symbol = seg.as_bytes()[0];
        let start = usize::from(matches!(symbol, b'.' | b'#' | b':'));
        let n = seg[start..]
            .find(['.', '#', ':'])
            .map(|i| i + start)
            .unwrap_or(seg.len());
        if n == 0 {
            return false;
        }
        let val = &seg[start..n];
        let hit = match symbol {
            b'.' => t.class.split_whitespace().any(|word| word == val),
            b'#' => t.id == val,
            b':' => match val {
                "root" => root,
                "hover" => t.hover,
                "focus" => t.focus,
                "disabled" => t.disabled,
                "active" => t.active,
                "selected" => t.selected,
                "dragging" => t.dragging,
                "dragover" => t.dragover,
                _ => false,
            },
            _ => val == "*" || val == t.tag,
        };
        if !hit {
            return false;
        }
        pos += n;
    }
    true
}
impl Rule {
    fn matches(&self, t: &Target, up: Option<&Cascade>, view: &Viewport, dims: [f32; 2]) -> bool {
        let [width, height] = dims;
        if self.prefers[0].is_some_and(|more| more != view.contrast)
            || self.prefers[1].is_some_and(|reduce| reduce != view.reduced_motion)
            || self
                .height
                .is_some_and(|[lo, hi]| height < lo || height > hi)
            || width < self.min
            || width > self.max
            || !simple(self.selector.last().unwrap(), t, up.is_none())
        {
            return false;
        }
        let mut above = up;
        for part in self.selector.iter().rev().skip(1) {
            loop {
                let Some(ancestor) = above else {
                    return false;
                };
                above = ancestor.up.as_deref();
                if simple(part, &ancestor.target, above.is_none()) {
                    break;
                }
            }
        }
        true
    }
}
fn uncomment(s: &str) -> Result<String> {
    let mut start = 0;
    let mut out = String::new();
    while let Some(i) = s[start..].find("/*") {
        let i = start + i;
        out.push_str(&s[start..i]);
        let end = i + 2 + s[i + 2..].find("*/").ok_or("unterminated comment")? + 2;
        for b in s[i..end].bytes() {
            out.push(if b == b'\n' { '\n' } else { ' ' })
        }
        start = end;
    }
    out.push_str(&s[start..]);
    Ok(out)
}
fn blocks(mut src: &str, base: usize) -> Result<Vec<(String, &str, usize, usize)>> {
    let mut items = vec![];
    let mut line = base;
    while !src.trim().is_empty() {
        let Some(i) = src.find('{') else {
            return Err(format!("line {line} expected a block"));
        };
        let header = src[..i].trim().to_string();
        let at = line
            + src[..i]
                .chars()
                .take_while(|c| c.is_whitespace())
                .filter(|c| *c == '\n')
                .count();
        line += src[..i + 1].matches('\n').count();
        src = &src[i + 1..];
        let mut depth = 1i32;
        let end = src
            .bytes()
            .position(|b| {
                depth += i32::from(b == b'{') - i32::from(b == b'}');
                depth == 0
            })
            .ok_or_else(|| format!("line {at} unclosed {header}"))?;
        items.push((header, &src[..end], at, line));
        line += src[..end].matches('\n').count();
        src = &src[end + 1..];
    }
    Ok(items)
}
pub fn declarations(text: &str, mut line: usize) -> Result<Fields> {
    let mut result = Fields::new();
    for item in text.split(';') {
        let at = line
            + item
                .chars()
                .take_while(|c| c.is_whitespace())
                .filter(|c| *c == '\n')
                .count();
        line += item.matches('\n').count();
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let (key, val) = item
            .split_once(':')
            .ok_or_else(|| format!("line {at} expected a declaration"))?;
        let (key, val) = (key.trim(), val.trim());
        if !identifier(key)
            || !property(key)
            || val.is_empty()
            || val.len() > MAX_DECL_VALUE_LEN
            || val.contains(['{', '}', '!'])
            || val.contains("url(")
        {
            return Err(format!("line {at} unsupported or invalid {key}"));
        }
        if val.matches('(').count() != val.matches(')').count() {
            return Err(format!("line {at} unmatched parentheses in {key}"));
        }
        result.insert(key.into(), val.into());
    }
    Ok(result)
}
impl Sheet {
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > MAX_CSS_BYTES {
            return Err("ui/game.css exceeds 4 MiB".into());
        }
        let mut sheet = Self::default();
        let text = uncomment(text)?;
        sheet
            .parse_at(&text, 1, 0., 1e6, None, [None; 2], 0)
            .map_err(|e| format!("ui/game.css {e}"))?;
        if sheet.rules.len() > MAX_RULES || sheet.frames.len() > MAX_ANIMATIONS {
            return Err("excessive rules or animations".into());
        }
        sheet.rules.sort_by_key(|r| r.priority);
        sheet.build_index();
        Ok(sheet)
    }
    pub fn build_index(&mut self) {
        let mut index = RuleIndex::default();
        for (idx, rule) in self.rules.iter().enumerate() {
            let Some(last) = rule.selector.last() else {
                continue;
            };
            match selector_bucket(last) {
                (1, id) => index.by_id.entry(id.to_owned()).or_default().push(idx),
                (2, cls) => index.by_class.entry(cls.to_owned()).or_default().push(idx),
                (3, tag) => index.by_tag.entry(tag.to_owned()).or_default().push(idx),
                _ => index.universal.push(idx),
            }
        }
        self.index = Some(index);
    }
    fn parse_at(
        &mut self,
        text: &str,
        base: usize,
        min: f32,
        max: f32,
        height: Option<[f32; 2]>,
        prefers: [Option<bool>; 2],
        depth: usize,
    ) -> Result<()> {
        if depth > MAX_MEDIA_DEPTH {
            return Err(format!("media nesting exceeds {MAX_MEDIA_DEPTH} levels"));
        }
        for (header, src, line, first) in blocks(text, base)? {
            if let Some(s) = header.strip_prefix("@media") {
                let s = s
                    .trim()
                    .strip_prefix('(')
                    .and_then(|v| v.strip_suffix(')'))
                    .ok_or_else(|| format!("line {line} expected media query"))?;
                let (mut lo, mut hi, mut range, mut wants) = (min, max, height, prefers);
                for clause in s.split(") and (") {
                    let (k, v) = clause
                        .split_once(':')
                        .ok_or("expected viewport constraint")?;
                    let (k, v) = (k.trim(), v.trim());
                    // The player's accessibility settings, as the platform
                    // or the game's own options screen reports them.
                    let asked = match (k, v) {
                        ("prefers-contrast", "more") => Some((0, true)),
                        ("prefers-contrast", "no-preference") => Some((0, false)),
                        ("prefers-reduced-motion", "reduce") => Some((1, true)),
                        ("prefers-reduced-motion", "no-preference") => Some((1, false)),
                        ("prefers-contrast" | "prefers-reduced-motion", _) => {
                            return Err(format!("line {line} unsupported value for {k}"));
                        }
                        _ => None,
                    };
                    if let Some((which, value)) = asked {
                        wants[which] = Some(value);
                        continue;
                    }
                    let n = number(v.trim_end_matches("px"))?;
                    let [low, high] = range.unwrap_or([0., 1e6]);
                    match k {
                        "max-width" => hi = hi.min(n),
                        "min-width" => lo = lo.max(n),
                        "max-height" => range = Some([low, high.min(n)]),
                        "min-height" => range = Some([low.max(n), high]),
                        _ => {
                            return Err(format!(
                                "line {line} expected min/max width or height, prefers-contrast or prefers-reduced-motion"
                            ));
                        }
                    }
                }
                self.parse_at(src, first, lo, hi, range, wants, depth + 1)?;
            } else if let Some(s) = header.strip_prefix("@keyframes ") {
                let mut frames = vec![];
                for (name, field, row, begin) in blocks(src, first)? {
                    let part = match name.as_str() {
                        "from" => 0.,
                        "to" => 1.,
                        s => {
                            number(
                                s.strip_suffix('%')
                                    .ok_or_else(|| format!("line {row} keyframe needs %"))?,
                            )? / 100.
                        }
                    };
                    if !(0.0..=1.0).contains(&part) {
                        return Err(format!("line {row} invalid frame time"));
                    }
                    frames.push((part, declarations(field, begin)?));
                }
                frames.sort_by(|a, b| a.0.total_cmp(&b.0));
                if frames.len() < 2 || frames.len() > MAX_KEYFRAMES || !identifier(s.trim()) {
                    return Err(format!("line {line} invalid animation"));
                }
                self.frames.insert(s.trim().into(), frames);
            } else {
                let props = declarations(src, first)?;
                for raw in header.split(',') {
                    let selector = raw.split_whitespace().map(String::from).collect::<Vec<_>>();
                    if selector.is_empty()
                        || selector.len() > MAX_SELECTOR_PARTS
                        || !raw.chars().all(|c| {
                            c.is_ascii_alphanumeric() || c.is_whitespace() || "#.-_:*".contains(c)
                        })
                    {
                        return Err(format!("line {line} unsupported selector {raw}"));
                    }
                    for v in raw.split(':').skip(1) {
                        if !matches!(
                            v.split(['.', '#', ' ', ':', '\n', '\t']).next(),
                            Some(
                                "hover"
                                    | "root"
                                    | "active"
                                    | "focus"
                                    | "selected"
                                    | "disabled"
                                    | "dragging"
                                    | "dragover"
                            )
                        ) {
                            return Err(format!("line {line} unknown state in selector {raw}"));
                        }
                    }
                    let priority = raw.matches('#').count() * 10000
                        + raw.matches(['.', ':']).count() * 100
                        + selector
                            .iter()
                            .filter(|v| !v.starts_with(['.', ':', '#', '*']))
                            .count();
                    self.rules.push(Rule {
                        selector,
                        priority,
                        min,
                        max,
                        height,
                        prefers,
                        props: props.clone(),
                        line,
                    });
                }
            }
        }
        Ok(())
    }
    pub fn len(&self) -> usize {
        self.rules.len()
    }
    pub fn resolve(
        &self,
        t: &Target,
        up: Option<&Cascade>,
        inline: &Fields,
        view: &Viewport,
    ) -> Result<Fields> {
        let mut out = up.map(|c| c.passed.clone()).unwrap_or_default();
        let dims = view.logical();
        if let Some(index) = &self.index {
            let mut candidates = Vec::with_capacity(24);
            candidates.extend_from_slice(&index.universal);
            if let Some(list) = index.by_tag.get(&t.tag) {
                candidates.extend_from_slice(list);
            }
            if !t.id.is_empty()
                && let Some(list) = index.by_id.get(&t.id)
            {
                candidates.extend_from_slice(list);
            }
            if !t.class.is_empty() {
                for word in t.class.split_whitespace() {
                    if let Some(list) = index.by_class.get(word) {
                        candidates.extend_from_slice(list);
                    }
                }
            }
            candidates.sort_unstable();
            candidates.dedup();
            for idx in candidates {
                let rule = &self.rules[idx];
                if rule.matches(t, up, view, dims) {
                    for (k, v) in &rule.props {
                        out.insert(k.clone(), v.clone());
                    }
                }
            }
        } else {
            for rule in &self.rules {
                if rule.matches(t, up, view, dims) {
                    for (k, v) in &rule.props {
                        out.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        for (k, v) in inline {
            out.insert(k.clone(), v.clone());
        }
        for (k, v) in &view.variables {
            out.insert(k.clone(), v.clone());
        }
        if out.values().any(|v| v.contains("var(")) {
            let original = out.clone();
            for (k, v) in &mut out {
                if k.starts_with("--") {
                    continue;
                }
                for _ in 0..32 {
                    let Some(i) = v.find("var(") else { break };
                    let end = i + 4 + v[i + 4..].find(')').ok_or("unterminated var")?;
                    let key = &v[i + 4..end];
                    let (key, fallback) = key
                        .split_once(',')
                        .map_or((key, None), |(a, b)| (a, Some(b.trim())));
                    let content = original
                        .get(key.trim())
                        .map(String::as_str)
                        .or(fallback)
                        .ok_or_else(|| format!("unbound CSS variable {key}"))?
                        .to_string();
                    v.replace_range(i..=end, &content);
                    if v.len() > MAX_VAR_EXPANSION_LEN {
                        return Err("CSS expansion limit".into());
                    }
                }
                if v.contains("var(") {
                    return Err("cyclic CSS variable".into());
                }
            }
        }
        Ok(out)
    }
    // Animations use the presentation clock. A deterministic capture supplies it explicitly.
    /// Returns whether the animation is over, so that a later time gives the same.
    pub fn animate(&self, props: &mut Fields, elapsed: f32, reduce: bool) -> Result<bool> {
        let Some(value) = props.get("animation").cloned() else {
            return Ok(true);
        };
        if value == "none" || reduce {
            return Ok(true);
        }
        let mut words = value.split_whitespace();
        let name = words.next().ok_or("missing animation name")?;
        let frames = self
            .frames
            .get(name)
            .ok_or_else(|| format!("unknown animation {name}"))?;
        let duration = time(words.next().ok_or("missing duration")?)?;
        let mut infinite = false;
        let mut delay = 0.;
        let mut alternate = false;
        let mut easing = "linear";
        let mut hold = false;
        for w in words {
            match w {
                "infinite" => infinite = true,
                "alternate" => alternate = true,
                "ease" | "ease-in" | "ease-out" | "ease-in-out" | "linear" => easing = w,
                "forwards" | "both" => hold = true,
                _ => delay = time(w)?,
            }
        }
        let age = (elapsed - delay).max(0.) / duration.max(0.001);
        if !infinite && age > 1. && !hold {
            return Ok(true);
        }
        let t = if infinite {
            if alternate && age.floor() as i32 % 2 == 1 {
                1. - age.fract()
            } else {
                age.fract()
            }
        } else {
            age.min(1.)
        };
        let pair = frames
            .partition_point(|(key, _)| *key < t)
            .clamp(1, frames.len() - 1);
        let ((a, from), (b, to)) = (&frames[pair - 1], &frames[pair]);
        let t = ease(easing, ((t - a) / (b - a).max(0.00001)).clamp(0., 1.));
        let base = props.clone();
        for k in from.keys().chain(to.keys()) {
            match (
                from.get(k).or_else(|| base.get(k)),
                to.get(k).or_else(|| base.get(k)),
            ) {
                (Some(x), Some(y)) => {
                    props.insert(k.to_string(), mix(x, y, t));
                }
                _ => return Err(format!("keyframe requires a value for {k}")),
            }
        }
        Ok(hold && !infinite && age >= 1.)
    }
}
pub fn time(s: &str) -> Result<f32> {
    if let Some(n) = s.strip_suffix("ms") {
        return Ok(number(n)?.max(0.));
    }
    if let Some(n) = s.strip_suffix('s') {
        return Ok(1000. * number(n)?.max(0.));
    }
    Err(format!("expected a CSS duration, got {s}"))
}
fn ease(name: &str, x: f32) -> f32 {
    match name {
        "linear" => x,
        "ease-out" => 1. - (1. - x) * (1. - x),
        "ease-in" => x * x,
        _ => x * x * (3. - 2. * x),
    }
}
pub fn number(n: &str) -> Result<f32> {
    n.parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && v.abs() <= 1e9)
        .ok_or_else(|| format!("expected a finite CSS number, got {n}"))
}
pub fn color(v: &str) -> Result<Color> {
    let hex = match v.trim() {
        "white" => "ffffff",
        "black" => "000000",
        "transparent" | "none" => "00000000",
        h => h
            .strip_prefix('#')
            .ok_or_else(|| format!("expected a hex color, got {h}"))?,
    };
    if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("invalid sRGB color {v}"));
    }
    let digits = if hex.len() <= 4 { 1 } else { 2 };
    let mut rgba = [1.; 4];
    for (i, c) in hex.as_bytes().chunks(digits).enumerate() {
        rgba[i] = u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap() as f32
            / if digits == 1 { 15. } else { 255. };
    }
    Ok(rgba)
}
/// A part of a value that a transition can blend.
enum Part {
    Number(f32),
    Color(Color),
}
/// The parts of a value that can blend, and the text around them.
fn parts(v: &str) -> Option<(Vec<&str>, Vec<Part>)> {
    let mut nums = vec![];
    let mut gaps = vec![];
    let mut start = 0;
    let mut i = 0;
    let bytes = v.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'#' {
            // The digits of a color are not numbers of their own.
            gaps.push(&v[start..i]);
            start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1
            }
            nums.push(Part::Color(color(&v[start..i]).ok()?));
            start = i;
        } else if bytes[i].is_ascii_digit() || b"-.".contains(&bytes[i]) {
            gaps.push(&v[start..i]);
            start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1
            }
            nums.push(Part::Number(number(&v[start..i]).ok()?));
            start = i;
        } else {
            i += 1
        }
    }
    gaps.push(&v[start..]);
    Some((gaps, nums))
}
fn blend(a: Color, b: Color, t: f32) -> String {
    let mut result = "#".to_string();
    for (x, y) in a.into_iter().zip(b) {
        result += &format!("{:02x}", ((x + (y - x) * t) * 255.).round() as u8);
    }
    result
}
fn mix(a: &str, b: &str, t: f32) -> String {
    if a == b || t >= 1. {
        return b.to_string();
    }
    if let (Ok(a), Ok(b)) = (color(a), color(b)) {
        return blend(a, b, t);
    }
    if let (Some((strs, x)), Some((keys, y))) = (parts(a), parts(b))
        && strs == keys
        && x.iter().zip(&y).all(|(x, y)| matches!(x, Part::Color(_)) == matches!(y, Part::Color(_)))
    {
        let mut result = strs[0].to_owned();
        for (i, (x, y)) in x.into_iter().zip(y).enumerate() {
            match (x, y) {
                (Part::Number(x), Part::Number(y)) => result += &(x + (y - x) * t).to_string(),
                (Part::Color(x), Part::Color(y)) => result += &blend(x, y, t),
                _ => unreachable!("parts of one kind"),
            }
            result += strs[i + 1];
        }
        return result;
    }
    if t < 0.5 { a } else { b }.into()
}
#[derive(Clone, Debug, Default)]
pub struct Motion {
    born: f32,
    from: Fields,
    previous: Fields,
    started: f32,
    last: Fields,
    /// When the last sample was taken, if every transition and animation in it
    /// was over.
    settled: Option<f32>,
}
impl Motion {
    pub fn new(now: f32) -> Self {
        Self {
            born: now,
            ..Self::default()
        }
    }
    /// Whether the same values would give the last sample again.
    pub fn settled(&self, now: f32) -> bool {
        self.settled.is_some_and(|then| now >= then)
    }
    /// From when on the same values give the last sample again.
    pub fn calm(&self) -> f32 {
        self.settled.unwrap_or(f32::INFINITY)
    }
    pub fn sample(
        &mut self,
        sheet: &Sheet,
        values: Fields,
        now: f32,
        reduced: bool,
    ) -> Result<Fields> {
        if self.previous != values {
            self.from = self.last.clone();
            self.started = now;
            self.previous = values.clone()
        }
        self.settled = None;
        let mut over = true;
        let mut paint = values.clone();
        if let Some(val) = values.get("transition").filter(|v| *v != "none")
            && !reduced
            && !self.from.is_empty()
        {
            for item in val.split(',') {
                let mut args = item.split_whitespace();
                let k = args.next().ok_or("transition needs a property")?;
                if k != "all" && !property(k) {
                    return Err(format!("unknown transition property {k}"));
                }
                let duration = time(args.next().ok_or("transition needs a duration")?)?;
                let ease_name = args.next().unwrap_or("ease");
                let delay = args.next().map(time).transpose()?.unwrap_or(0.);
                let age = ((now - self.started - delay) / duration.max(0.001)).clamp(0., 1.);
                over &= age >= 1.;
                let t = ease(ease_name, age);
                if t < 1. {
                    for (prop, x) in &self.from {
                        if (k == "all" || prop == k)
                            && let Some(y) = values.get(prop)
                        {
                            paint.insert(prop.clone(), mix(x, y, t));
                        }
                    }
                }
            }
        }
        self.last = paint.clone();
        over &= sheet.animate(&mut paint, (now - self.born).max(0.), reduced)?;
        self.settled = over.then_some(now);
        Ok(paint)
    }
    /// Returns true if advancing presentation time from `prev` to `next` can
    /// change any animated or transitioning property on this node.
    pub fn is_active(&self, style: &Fields, prev: f32, next: f32, reduced: bool) -> bool {
        if reduced {
            return false;
        }
        if let Some(val) = style.get("transition").filter(|v| *v != "none")
            && !self.from.is_empty()
        {
            if next < prev {
                return true;
            }
            for item in val.split(',') {
                let mut args = item.split_whitespace();
                let Some(_) = args.next() else { continue };
                let Some(duration) = args.next().and_then(|s| time(s).ok()) else {
                    return true;
                };
                let _ease = args.next();
                let delay = args.next().and_then(|s| time(s).ok()).unwrap_or(0.);
                let end = self.started + delay + duration.max(0.001);
                if prev < end {
                    return true;
                }
            }
        }
        if let Some(val) = style.get("animation").filter(|v| *v != "none") {
            if next < prev {
                return true;
            }
            let mut words = val.split_whitespace();
            let Some(_) = words.next() else { return false };
            let Some(duration) = words.next().and_then(|s| time(s).ok()) else {
                return true;
            };
            let mut delay = 0.;
            for w in words {
                match w {
                    "infinite" => return true,
                    "alternate" | "ease" | "ease-in" | "ease-out" | "ease-in-out" | "linear"
                    | "forwards" | "both" => {}
                    _ => delay = time(w).unwrap_or(0.),
                }
            }
            let end = self.born + delay + duration.max(0.001);
            if prev <= end {
                return true;
            }
        }
        false
    }
}
#[test]
fn cascade() {
    let css=Sheet::parse(":root{--tone:#ff0;} button{color:var(--tone);opacity:1;transition:opacity 100ms linear} button:hover{opacity:0} @media(max-width:600px){button{display:none}} @keyframes intro {from{opacity:0}to{opacity:1}}").unwrap();
    let t = Target {
        tag: "button".into(),
        ..Default::default()
    };
    let state = |target: &Target| {
        css.resolve(
            target,
            None,
            &Fields::new(),
            &Viewport::default(),
        )
        .unwrap()
    };
    let mut m = Motion::new(0.);
    let base = state(&t);
    assert_eq!(base["color"], "#ff0");
    assert!(!base.contains_key("display"));
    m.sample(&css, base, 0., false).unwrap();
    let over = state(&Target { hover: true, ..t });
    m.sample(&css, over.clone(), 20., false).unwrap();
    assert_eq!(m.sample(&css, over, 70., false).unwrap()["opacity"], "0.5");
    assert!(
        Sheet::parse("p {\n unknown: x;}")
            .unwrap_err()
            .contains("line 2")
    );
}
#[test]
fn colors_inside_a_value_blend_as_colors() {
    assert_eq!(mix("0 1px 2px #001122", "0 3px 8px #001122", 0.5), "0 2px 5px #001122ff");
    assert_eq!(mix("1px solid #000", "3px solid #ff000080", 0.5), "2px solid #800000c0");
    // Values of another shape change halfway.
    assert_eq!(mix("0 1px #000", "0 1px 4px #000", 0.4), "0 1px #000");
    let ends = ["linear-gradient(#000 0%,#0000 50%)", "linear-gradient(#000 40%,#fff 90%)"];
    assert_eq!([0.4, 0.6].map(|t| mix(ends[0], ends[1], t)), ends);
    assert_eq!(mix("1px #000", "1px 2", 0.6), "1px 2");
}
#[test]
fn viewport_height() {
    let css = Sheet::parse("@media(max-height:650px) and (min-width:700px){@media(min-height:480px){button{display:none}}}").unwrap();
    let t = Target {
        tag: "button".into(),
        ..Default::default()
    };
    for (size, active) in [
        ([800., 640.], true),
        ([700., 650.], true),
        ([800., 710.], false),
        ([637., 600.], false),
        ([800., 479.], false),
    ] {
        let view = Viewport {
            size,
            ..Default::default()
        };
        assert_eq!(
            css.resolve(&t, None, &Fields::new(), &view)
                .unwrap()
                .contains_key("display"),
            active
        );
    }
}
