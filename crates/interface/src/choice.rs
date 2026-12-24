//! A select owns one popup list. The engine opens it, moves its highlight
//! and reports the choice. The author still owns the value and the paint.
use super::{
    accessibility::{About, Datum},
    input::Router,
    tree::{Interaction, Node, Tree},
    *,
};
use std::rc::Rc;
use world::Piece;

pub(crate) const MAX_CHOICES: usize = 4096;

#[derive(Clone, Debug)]
pub(crate) struct Choice {
    pub id: String,
    pub value: Value,
    pub label: String,
    pub disabled: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct Select {
    pub choices: Vec<Choice>,
    pub selected: Option<usize>,
    pub open: bool,
    pub highlight: usize,
}
/// The visible name of an option or tab before it is mounted: an explicit
/// label, a localized string, its own text, or the text of what it contains.
pub(crate) fn caption(element: &Piece, strings: &Fields) -> String {
    let props = &element.props;
    if let Some(label) = props["aria-label"].as_str().or_else(|| props["label"].as_str()) {
        return label.to_owned();
    }
    if let Some(found) = props["stringKey"].as_str().and_then(|key| strings.get(key)) {
        return found.clone();
    }
    let mut text = element.text.clone();
    if props["aria-hidden"] == true {
        return String::new();
    }
    for child in &element.children {
        let part = caption(child, strings);
        if !part.is_empty() && text.len() + part.len() < 8192 {
            if !text.is_empty() {
                text.push(' ')
            }
            text.push_str(&part)
        }
    }
    text
}
impl Select {
    /// Read the options of a select and return the children that are
    /// mounted in their place: its face and, only while open, its list.
    pub fn read(
        id: &str,
        element: &Piece,
        input: &Interaction,
        strings: &Fields,
    ) -> Result<(Self, Vec<Rc<Piece>>)> {
        let props = &element.props;
        let source = &element.source;
        let mut choices = vec![];
        let mut options = vec![];
        let mut face = vec![];
        for child in &element.children {
            if child.tag.as_deref() != Some("option") {
                face.push(child.clone());
                continue;
            }
            if choices.len() >= MAX_CHOICES {
                return Err(format!("select holds at most {MAX_CHOICES} options"));
            }
            let label = caption(child, strings);
            let index = choices.len();
            choices.push(Choice {
                id: child.props["id"]
                    .as_str()
                    .map_or_else(|| format!("{id}/option{index}"), str::to_owned),
                value: child.props.get("value").cloned().unwrap_or(json!(label)),
                disabled: child.props["disabled"] == true,
                label,
            });
            options.push(Piece::clone(child));
        }
        let selected = props
            .get("value")
            .and_then(|v| choices.iter().position(|c| &c.value == v));
        let open = input.popup == id && !choices.is_empty();
        let highlight = if open { input.highlight.min(choices.len() - 1) } else { 0 };
        if face.is_empty() {
            let shown = selected.map_or_else(
                || props["placeholder"].as_str().unwrap_or(""),
                |i| &choices[i].label,
            );
            face.push(Rc::new(Piece {
                tag: Some("value".into()),
                props: Rc::new(json!({"id":format!("{id}/value"),"aria-hidden":true})),
                text: shown.to_owned(),
                source: source.clone(),
                ..Default::default()
            }));
        }
        if open {
            let count = options.len();
            for (i, option) in options.iter_mut().enumerate() {
                let p = Rc::make_mut(&mut option.props);
                if !p.is_object() {
                    *p = json!({})
                }
                p["id"] = json!(choices[i].id);
                p["optionOf"] = json!(id);
                p["optionIndex"] = json!(i);
                p["optionCount"] = json!(count);
                p["selected"] = json!(selected == Some(i));
                p["active"] = json!(highlight == i);
                p["focusable"] = json!(false);
            }
            face.push(Rc::new(Piece {
                tag: Some("listbox".into()),
                props: Rc::new(json!({"id":format!("{id}/list"),"listOf":id,
                    "highlight":highlight,"aria-label":props["aria-label"].as_str().or_else(||props["label"].as_str())})),
                children: options.into_iter().map(Rc::new).collect(),
                source: source.clone(),
                ..Default::default()
            }));
        }
        Ok((
            Self {
                choices,
                selected,
                open,
                highlight,
            },
            face,
        ))
    }
    fn step(&self, from: Option<usize>, forward: bool) -> Option<usize> {
        let n = self.choices.len();
        let mut i = from;
        for _ in 0..n {
            let next = match (i, forward) {
                (None, true) => 0,
                (None, false) => n - 1,
                (Some(k), true) if k + 1 < n => k + 1,
                (Some(k), false) if k > 0 => k - 1,
                _ => return None,
            };
            if !self.choices[next].disabled {
                return Some(next);
            }
            i = Some(next);
        }
        None
    }
    fn edge(&self, last: bool) -> Option<usize> {
        let mut usable = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.disabled)
            .map(|(i, _)| i);
        if last { usable.last() } else { usable.next() }
    }
    // Repeating one letter walks through the options that start with it.
    // Any other buffer matches as a prefix, starting from the current one.
    fn find(&self, typed: &str, from: Option<usize>) -> Option<usize> {
        let n = self.choices.len();
        let mut letters = typed.chars();
        let first = letters.next()?;
        let cycle = letters.all(|c| c == first);
        let query = if cycle {
            first.to_string()
        } else {
            typed.to_owned()
        };
        let start = match from {
            Some(i) if cycle => i + 1,
            Some(i) => i,
            None => 0,
        };
        (0..n).map(|k| (start + k) % n).find(|&i| {
            let c = &self.choices[i];
            !c.disabled && c.label.to_lowercase().starts_with(&query)
        })
    }
    pub fn describe<'a>(&'a self, node: &Node, about: &mut About<'a>) {
        about.expanded = Some(self.open);
        about.popup = true;
        about.value_text = Some(Datum::text(self.selected.map(|i| self.choices[i].label.as_str())));
        if self.open {
            about.controls = Some(Some(format!("{}/list", node.id).into()));
            about.active_descendant = Some(self.choices[self.highlight].id.as_str().into());
        }
    }
}
/// Styles a tag starts from. Any author rule for the property replaces it.
pub(crate) fn defaults(tag: &str) -> &'static [(&'static str, &'static str)] {
    match tag {
        "listbox" => &[
            ("position", "absolute"),
            ("top", "100%"),
            ("left", "0"),
            ("min-width", "100%"),
            ("flex-direction", "column"),
            ("z-index", "1000"),
        ],
        _ => &[],
    }
}
fn letter(e: &Value, key: &str) -> Option<String> {
    let typed = e["text"].as_str().map(str::to_owned).or_else(|| {
        key.strip_prefix("Key")
            .or_else(|| key.strip_prefix("Digit"))
            .filter(|rest| rest.len() == 1)
            .map(str::to_owned)
    })?;
    let mut chars = typed.chars();
    let c = chars.next()?;
    (chars.next().is_none() && !c.is_control() && !c.is_whitespace())
        .then(|| c.to_lowercase().collect())
}
impl Router {
    pub(crate) fn close_popup(&mut self) {
        self.input.popup.clear();
        self.input.highlight = 0;
        self.input.typed.clear();
    }
    fn open_popup(&mut self, n: &Node, select: &Select) {
        self.input.popup = n.id.clone();
        self.input.highlight = select
            .selected
            .filter(|&i| !select.choices[i].disabled)
            .or_else(|| select.edge(false))
            .unwrap_or(0);
        self.input.pinned = false;
        self.input.typed.clear();
    }
    fn choose(&mut self, t: &Tree, e: &Value, n: &Node, select: &Select, index: usize) {
        let Some(choice) = select.choices.get(index).filter(|c| !c.disabled) else {
            return;
        };
        if select.selected != Some(index) {
            let previous = select.selected.map(|i| &select.choices[i].value);
            self.send(
                t,
                &n.id,
                "change",
                e,
                json!({"value":choice.value,"previous":previous,"index":index,"label":choice.label}),
            );
        }
    }
    /// A press on a select, on one of its options or on its list.
    pub(crate) fn choose_press(&mut self, t: &Tree, e: &Value, n: &Node) -> bool {
        if let Some(select) = &n.select {
            if select.open {
                self.close_popup()
            } else {
                self.open_popup(n, select)
            }
            return true;
        }
        if n.props.get("listOf").is_some() {
            return true;
        }
        let Some(owner) = n.attr("optionOf").and_then(|id| t.get(id)) else {
            return false;
        };
        if let (Some(select), Some(index)) = (&owner.select, n.props["optionIndex"].as_u64()) {
            self.choose(t, e, owner, select, index as usize);
            self.close_popup();
        }
        true
    }
    /// Whether a node belongs to the open popup or is the select that owns it.
    pub(crate) fn in_popup(&self, n: &Node) -> bool {
        let id = Some(self.input.popup.as_str());
        n.id == self.input.popup || n.attr("optionOf") == id || n.attr("listOf") == id
    }
    pub(crate) fn choose_hover(&mut self, n: &Node) {
        if n.attr("optionOf") == Some(self.input.popup.as_str())
            && !n.disabled
            && let Some(i) = n.props["optionIndex"].as_u64()
            && self.input.highlight != i as usize
        {
            self.input.highlight = i as usize;
            // A pointer never scrolls the list under itself.
            self.input.pinned = true;
        }
    }
    /// Keys for the focused select. `None` leaves the key to normal routing.
    pub(crate) fn choose_key(&mut self, t: &Tree, e: &Value, key: &str) -> Option<bool> {
        let n = t.get(&self.input.focus)?;
        let select = n.select.as_ref()?;
        if select.choices.is_empty() || n.disabled {
            return None;
        }
        // Presentation time is the only clock here, and it is recorded.
        if !(0.0..=800.).contains(&(t.time - self.input.typed_at)) {
            self.input.typed.clear()
        }
        let typed = letter(e, key).or_else(|| {
            (matches!(key, "Space" | " ") && !self.input.typed.is_empty()).then(|| " ".into())
        });
        if let Some(c) = typed {
            let mut buffer = self.input.typed.clone();
            buffer.push_str(&c);
            let from = if select.open {
                Some(select.highlight)
            } else {
                select.selected
            };
            let Some(found) = select.find(&buffer, from) else {
                return select.open.then_some(true);
            };
            self.input.typed = buffer;
            self.input.typed_at = t.time;
            if select.open {
                self.input.highlight = found;
                self.input.pinned = false;
            } else {
                self.choose(t, e, n, select, found);
            }
            return Some(true);
        }
        if select.open {
            let at = Some(select.highlight);
            let moved = match key {
                "ArrowDown" | "DPadDown" => select.step(at, true),
                "ArrowUp" | "DPadUp" => select.step(at, false),
                "PageDown" => (0..5).fold(at, |i, _| select.step(i, true).or(i)),
                "PageUp" => (0..5).fold(at, |i, _| select.step(i, false).or(i)),
                "Home" => select.edge(false),
                "End" => select.edge(true),
                "Enter" | "Space" | " " | "Accept" => {
                    self.choose(t, e, n, select, select.highlight);
                    self.close_popup();
                    return Some(true);
                }
                "Tab" | "Next" | "Previous" => {
                    // Leaving the field keeps what was highlighted.
                    self.choose(t, e, n, select, select.highlight);
                    self.close_popup();
                    return None;
                }
                "Escape" | "Back" => {
                    self.close_popup();
                    return Some(true);
                }
                _ => return Some(true),
            };
            if let Some(i) = moved {
                self.input.highlight = i;
                self.input.pinned = false;
            }
            return Some(true);
        }
        let next = match key {
            "Enter" | "Space" | " " | "Accept" => {
                self.open_popup(n, select);
                return Some(true);
            }
            "ArrowDown" | "ArrowUp" if e["alt"] == true => {
                self.open_popup(n, select);
                return Some(true);
            }
            "ArrowDown" => select.step(select.selected, true),
            "ArrowUp" => select.step(select.selected, false),
            "Home" => select.edge(false),
            "End" => select.edge(true),
            _ => return None,
        };
        if let Some(i) = next {
            self.choose(t, e, n, select, i)
        }
        Some(true)
    }
}
