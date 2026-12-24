//! The engine owns accessible names and reading order. Platform mirrors only
//! translate this list to their platform's equivalent roles and notifications.
//!
//! The list is made again whenever the interface moves, and hardly anything in
//! it is new then. So every element is first described in borrowed words. Only
//! one that says something else than before gets words of its own.
use super::{
    Map, Value,
    tree::{Node, Tree},
};
use std::{borrow::Cow, sync::Arc};
pub(crate) use world::elements::{About, Chosen, Datum, Letters, Units};
pub use world::elements::{Element, Elements};

/// The properties that matter here, found in one walk instead of one search for each.
macro_rules! props {
    ($($field:ident $key:literal,)*) => {
        #[derive(Clone, Copy, Default)]
        struct Props<'a> {
            acts: bool,
            $($field: Option<&'a Value>,)*
        }
        impl<'a> Props<'a> {
            fn of(node: &'a Node) -> Self {
                let mut found = Self::default();
                for (key, v) in node.props.as_object().into_iter().flatten() {
                    match key.as_str() {
                        $($key => found.$field = Some(v),)*
                        _ => {}
                    }
                    found.acts |= crate::tree::ACTS.contains(&key.as_str());
                }
                found.acts |= node.focusable || flag(found.draggable) || flag(found.drop_target);
                found
            }
        }
    };
}
props! {
    action "action",
    alt "alt",
    aria_checked "aria-checked",
    aria_expanded "aria-expanded",
    aria_label "aria-label",
    aria_live "aria-live",
    aria_pressed "aria-pressed",
    aria_selected "aria-selected",
    aria_value_text "aria-valuetext",
    checked "checked",
    description "aria-description",
    draggable "draggable",
    drop_target "dropTarget",
    expanded "expanded",
    label "label",
    level "level",
    list_of "listOf",
    max "max",
    min "min",
    modal "modal",
    on_drop "onDrop",
    on_press "onPress",
    option_count "optionCount",
    option_index "optionIndex",
    orientation "orientation",
    panel_label "panelLabel",
    panel_of "panelOf",
    panel_tab "panelTab",
    placeholder "placeholder",
    pressed "pressed",
    selected "selected",
    tab_count "tabCount",
    tab_of "tabOf",
    tab_position "tabPosition",
    value "value",
    virtual_count "virtualCount",
    virtual_index "virtualIndex",
    xr "xr",
}
fn flag(v: Option<&Value>) -> bool {
    v.and_then(Value::as_bool).unwrap_or(false)
}
fn words(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}
fn count(v: Option<&Value>) -> Option<u64> {
    v.and_then(Value::as_u64)
}
fn state(aria: Option<&Value>, plain: Option<&Value>) -> Option<bool> {
    let v = aria.or(plain)?;
    v.as_bool().or_else(|| match v.as_str() {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    })
}
impl<'a> Props<'a> {
    fn name(&self, node: &'a Node) -> &'a str {
        words(self.aria_label)
            .or_else(|| words(self.label))
            .or_else(|| words(self.alt))
            .unwrap_or_else(|| {
                if node.editable() {
                    words(self.placeholder).unwrap_or("")
                } else {
                    &node.text
                }
            })
    }
}
impl Node {
    fn text_control(&self) -> bool {
        matches!(
            self.role.as_str(),
            "button"
                | "link"
                | "tab"
                | "option"
                | "checkbox"
                | "switch"
                | "heading"
                | "radio"
                | "menuitem"
        )
    }
}
/// Finds each element in the list of the frame before. Mostly they are all in the same places.
struct Before<'a> {
    list: &'a [Element],
    next: usize,
    places: Option<Map<&'a str, usize>>,
}
impl<'a> Before<'a> {
    fn find(&mut self, id: &str) -> Option<&'a Element> {
        let list = self.list;
        if list.get(self.next).is_none_or(|e| e.id != id) {
            let places = self
                .places
                .get_or_insert_with(|| list.iter().enumerate().map(|(i, e)| (&*e.id, i)).collect());
            self.next = *places.get(id)?;
        }
        self.next += 1;
        list.get(self.next - 1)
    }
}

impl Tree {
    /// What a player sees, by node. With `reach`, also what scrolling would bring into sight.
    pub(crate) fn shown(&self, reach: bool) -> Vec<bool> {
        let mut scrolled = vec![false; self.nodes.len()];
        let mut shown = Vec::with_capacity(self.nodes.len());
        for (i, n) in self.nodes.iter().enumerate() {
            if reach && let Some(p) = n.parent {
                scrolled[i] = shown[p] && !n.world_root && (scrolled[p] || self.nodes[p].paint.scrollable);
            }
            shown.push(n.visible || scrolled[i] && n.paint.visible && n.alpha > 0.001 && n.bounds.area() > 0.);
        }
        shown
    }
    /// The elements in reading order. `last` is the list from before, which comes back itself when
    /// nothing in it changed.
    pub fn elements(&self, last: &Elements) -> Elements {
        // Only a screen reader's own adapter wants the last three things: what is scrolled out of
        // sight, which row holds which, and where the letters of a field are.
        let reader = self.viewport.screen_reader;
        let scale = self.viewport.scale;
        let shown = self.shown(reader);
        let mut holders: Vec<Option<usize>> = Vec::with_capacity(self.nodes.len());
        let mut covered = Vec::with_capacity(self.nodes.len());
        let mut before = Before { list: last, next: 0, places: None };
        let mut list = Vec::with_capacity(last.len());
        let mut same = true;
        for (index, n) in self.nodes.iter().enumerate() {
            let fold = n.parent.is_some_and(|j| covered[j]);
            covered.push(fold || n.text_control());
            let holder = n.parent.and_then(|j| holders[j]);
            holders.push(holder);
            if !shown[index] || n.semantic_hidden || !self.in_scope(n) {
                continue;
            }
            let props = Props::of(n);
            let scrolls = reader && n.paint.scrollable && n.scroll_limit > 0.5;
            let silent = !props.acts && words(props.aria_live).is_none();
            if silent && (fold || !scrolls && n.role == "group" && props.name(n).is_empty()) {
                continue;
            }
            if reader {
                holders[index] = Some(index);
            }
            let about = self.about(index, &props, &shown, holder);
            let was = before.find(&n.id);
            let element = Element {
                about: match was {
                    Some(was) if *was.about == about => was.about.clone(),
                    _ => Arc::new(about.owned()),
                },
                bounds: if reader && !n.visible { n.bounds } else { n.bounds.intersect(n.clip) }.scale(scale).coords(),
                outside: reader && !n.visible,
                scroll: scrolls.then(|| [n.scroll * scale, n.scroll_limit * scale]),
                lines: n.field.as_ref().filter(|_| reader).map(|field| {
                    let lines = field.lines(n, scale);
                    match was.and_then(|was| was.lines.as_ref()) {
                        Some(was) if **was == lines => was.clone(),
                        _ => Arc::new(lines),
                    }
                }),
            };
            same = same && last.get(list.len()) == Some(&element);
            list.push(element);
        }
        if same && list.len() == last.len() {
            return last.clone();
        }
        Arc::new(list)
    }
    fn about<'a>(&'a self, index: usize, props: &Props<'a>, shown: &[bool], holder: Option<usize>) -> About<'a> {
        let n = &self.nodes[index];
        let role = n.role.as_str();
        let mut name = Cow::Borrowed(props.name(n));
        if n.text_control() && words(props.aria_label).is_none() && words(props.label).is_none() {
            // Descendants of a text button jointly name one control. They
            // never add a second focus target to the accessibility layer.
            for (at, child) in self.nodes.iter().enumerate().skip(index + 1) {
                if child.parent.is_none_or(|p| p < index) {
                    break;
                }
                if !shown[at] || child.semantic_hidden {
                    continue;
                }
                let props = Props::of(child);
                if props.acts {
                    continue;
                }
                let part = props.name(child).trim();
                if !part.is_empty() && name.len() + part.len() < 65_536 {
                    if name.is_empty() {
                        name = Cow::Borrowed(part)
                    } else {
                        let name = name.to_mut();
                        name.push(' ');
                        name.push_str(part);
                    }
                }
            }
        }
        let id = |n: &'a Node| Cow::Borrowed(n.id.as_str());
        let given = |v: Option<&'a Value>| Datum::given(v.unwrap_or(&Value::Null));
        let selected = state(props.aria_selected, props.selected);
        let mut about = About {
            id: id(n),
            role: Cow::Borrowed(role),
            disabled: n.disabled,
            selected: selected.unwrap_or(false),
            checked: state(props.aria_checked, props.checked)
                .or(matches!(role, "checkbox" | "switch" | "radio").then_some(false)),
            interactive: props.acts,
            live: words(props.aria_live)
                .or(match role {
                    "status" => Some("polite"),
                    "alert" => Some("assertive"),
                    _ => None,
                })
                .map(Cow::Borrowed),
            rtl: n.paint.text.rtl,
            focusable: self.viewport.screen_reader.then_some(n.focusable),
            parent: holder.map(|i| id(&self.nodes[i])),
            modal: flag(props.modal) || n.tag == "dialog",
            pressed: state(props.aria_pressed, props.pressed).or(selected.filter(|_| role == "button")),
            expanded: state(props.aria_expanded, props.expanded),
            description: words(props.description).map(Cow::Borrowed),
            xr: words(props.xr)
                .or((words(props.on_press) == Some("xr") || words(props.action) == Some("xr")).then_some("enter"))
                .map(Cow::Borrowed),
            selection: n.field.as_ref().map(|field| field.chosen()),
            multiline: n.multiline(),
            level: (role == "heading").then(|| count(props.level).unwrap_or(2).clamp(1, 6)),
            grabbed: flag(props.draggable).then(|| self.drag[0] == n.id),
            drop_target: flag(props.drop_target) || props.on_drop.is_some(),
            value: n.edit_value.as_ref().map(|v| Datum::Text(Cow::Borrowed(v))),
            ..Default::default()
        };
        if let Some(select) = &n.select {
            select.describe(n, &mut about)
        }
        if let Some(index) = count(props.option_index) {
            about.position = Some(index + 1);
            about.set_size = Some(given(props.option_count));
        }
        if about.drop_target
            && let Some(source) = self.get(&self.drag[0]).filter(|s| s.id != n.id)
        {
            about.drop = Some([n.accepts(source), self.drag[1] == n.id]);
        }
        if n.tabs.is_some() {
            about.orientation = Some(Cow::Borrowed(words(props.orientation).unwrap_or("horizontal")));
            let tabs = self.nodes.iter().filter(|c| c.visible && c.attr("tabOf") == Some(&n.id));
            about.owns = Some(tabs.map(id).collect());
        }
        if let (Some(owner), Some(at)) = (words(props.tab_of), count(props.tab_position)) {
            about.position = Some(at + 1);
            about.set_size = Some(given(props.tab_count));
            about.controls = Some(self.tab_links(owner, at).1.map(id));
        }
        if let (Some(owner), Some(at)) = (words(props.panel_of), count(props.panel_tab)) {
            about.labelled_by = Some(self.tab_links(owner, at).0.map(id));
            if name.is_empty() {
                name = Cow::Borrowed(words(props.panel_label).unwrap_or(""))
            }
        }
        about.name = name;
        if props.list_of.is_some() {
            let choices = self.nodes[index + 1..].iter().filter(|c| c.parent == Some(index));
            about.owns = Some(choices.map(id).collect());
        }
        if let Some(index) = count(props.virtual_index) {
            about.position = Some(index + 1);
            about.set_size = Some(given(props.virtual_count));
        }
        if matches!(role, "meter" | "progressbar" | "slider" | "spinbutton") {
            for (source, to) in [
                (props.min, &mut about.min),
                (props.max, &mut about.max),
                (props.value, &mut about.value),
                (props.aria_value_text, &mut about.value_text),
            ] {
                if let Some(v) = source {
                    *to = Some(Datum::given(v))
                }
            }
        }
        if let Some(r) = n.scale_control() {
            [about.min, about.max, about.step, about.value] =
                [r.min, r.max, r.step, r.value].map(|v| Some(Datum::number(v)));
            about.orientation = Some(Cow::Borrowed(if r.vertical { "vertical" } else { "horizontal" }));
        }
        about
    }
}
