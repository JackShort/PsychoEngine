//! Turns the inline children of a text element into styled runs. A span
//! takes part in the CSS cascade like an element, but only its text paint
//! survives: colour, size, weight, family, spacing and case.
use super::{
    css::{Sheet, Target},
    layout,
    package::Image,
    text::{OBJECT, Run, Style},
    *,
};

const MAX_RUNS: usize = 4096;
const MAX_SPAN_DEPTH: usize = 64;

pub(crate) struct Inline<'a> {
    pub sheet: &'a Sheet,
    pub images: &'a Map<String, Image>,
    pub strings: &'a Fields,
    pub view: &'a Viewport,
    pub parents: Vec<Target>,
    pub runs: Vec<Run>,
    /// What a screen reader hears: the text, with each icon's `alt`.
    pub plain: String,
}
impl Inline<'_> {
    fn push(&mut self, id: &str, text: &str, fields: &Fields, style: &Style) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        if self.runs.len() >= MAX_RUNS {
            return Err(format!("text holds at most {MAX_RUNS} inline runs"));
        }
        let text = match fields.get("text-transform").map(String::as_str) {
            Some("uppercase") => text.to_uppercase(),
            Some("lowercase") => text.to_lowercase(),
            _ => text.to_owned(),
        };
        self.plain.push_str(&text);
        self.runs.push(Run {
            id: id.to_owned(),
            text,
            style: style.clone(),
            image: [0; 2],
        });
        Ok(())
    }
    /// `fields` and `style` are those of the element or span that owns `list`.
    pub fn flatten(
        &mut self,
        list: &[Value],
        id: &str,
        fields: &Fields,
        style: &Style,
        depth: usize,
    ) -> Result<()> {
        if depth > MAX_SPAN_DEPTH {
            return Err(format!("spans nest at most {MAX_SPAN_DEPTH} deep"));
        }
        for item in list {
            if let Some(text) = item.as_str() {
                self.push(id, text, fields, style)?;
                continue;
            }
            let tag = item["tag"].as_str().unwrap_or("");
            if tag == "br" {
                self.push(id, "\n", fields, style)?;
                continue;
            }
            let props = &item["props"];
            let own = props["id"].as_str().unwrap_or(id);
            let target = Target {
                tag: tag.into(),
                id: props["id"].as_str().unwrap_or("").into(),
                class: props["class"].as_str().unwrap_or("").into(),
                ..Default::default()
            };
            let resolved = self.sheet.resolve(
                &target,
                &self.parents,
                fields,
                &crate::tree::inline(props)?,
                self.view,
            )?;
            let (_, paint) = layout::compute(&resolved, self.view, "span")?;
            let mut color = paint.color;
            color[3] *= paint.alpha;
            let mut inner = Style {
                text: paint.text,
                color,
                icon: None,
                tint: false,
            };
            match tag {
                "icon" => {
                    let src = props["src"].as_str().ok_or("icon needs src")?;
                    let image = self
                        .images
                        .get(src)
                        .ok_or_else(|| format!("unknown image {src}"))?;
                    if self.runs.len() >= MAX_RUNS {
                        return Err(format!("text holds at most {MAX_RUNS} inline runs"));
                    }
                    inner.icon = Some(src.to_owned());
                    inner.tint = props["tint"] == true;
                    self.plain.push_str(
                        props["alt"]
                            .as_str()
                            .or_else(|| props["aria-label"].as_str())
                            .unwrap_or(""),
                    );
                    self.runs.push(Run {
                        id: own.to_owned(),
                        text: OBJECT.into(),
                        style: inner,
                        image: image.size,
                    })
                }
                "span" => {
                    if let Some(nested) = item["runs"].as_array() {
                        self.parents.push(target);
                        let done = self.flatten(nested, own, &resolved, &inner, depth + 1);
                        self.parents.pop();
                        done?
                    } else {
                        let text = item["text"].as_str().unwrap_or("");
                        let text = props["stringKey"]
                            .as_str()
                            .and_then(|key| self.strings.get(key))
                            .map_or(text, String::as_str);
                        self.push(own, text, &resolved, &inner)?
                    }
                }
                other => return Err(format!("{other} cannot sit inside text")),
            }
        }
        Ok(())
    }
}
