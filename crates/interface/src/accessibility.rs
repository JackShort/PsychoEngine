//! The engine owns accessible names and reading order. Platform mirrors only
//! translate this list to their platform's equivalent roles and notifications.
use super::{
    Value, json,
    tree::{Node, Tree},
};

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
    fn semantic_name(&self) -> &str {
        self.attr("aria-label")
            .or_else(|| self.attr("label"))
            .or_else(|| self.attr("alt"))
            .unwrap_or_else(|| {
                if self.editable() {
                    self.attr("placeholder").unwrap_or("")
                } else {
                    &self.text
                }
            })
    }
    fn state(&self, field: &str, aria: &str) -> Option<bool> {
        let v = self.props.get(aria).unwrap_or(&self.props[field]);
        v.as_bool().or_else(|| match v.as_str() {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => None,
        })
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
    pub(super) fn accessibility(&self) -> Vec<Value> {
        // Only a screen reader's own adapter wants the last three things: what is scrolled out of
        // sight, which row holds which, and where the letters of a field are.
        let reader = self.viewport.screen_reader;
        let shown = self.shown(reader);
        let mut holders: Vec<Option<usize>> = Vec::with_capacity(self.nodes.len());
        let mut rows = Vec::new();
        let mut covered = Vec::with_capacity(self.nodes.len());
        for (index, n) in self.nodes.iter().enumerate() {
            let fold = n.parent.is_some_and(|j| covered[j]);
            covered.push(fold || n.text_control());
            let holder = n.parent.and_then(|j| holders[j]);
            holders.push(holder);
            let scrolls = reader && n.paint.scrollable && n.scroll_limit > 0.5;
            if !shown[index]
                || n.semantic_hidden
                || !self.in_scope(n)
                || (fold && !n.action() && n.attr("aria-live").is_none())
                || (!n.action()
                    && !scrolls
                    && n.role == "group"
                    && n.semantic_name().is_empty()
                    && n.attr("aria-live").is_none())
            {
                continue;
            }
            let mut name = n.semantic_name().to_string();
            if n.text_control() && n.attr("aria-label").is_none() && n.attr("label").is_none() {
                // Descendants of a text button jointly name one control. They
                // never add a second focus target to the accessibility layer.
                for (at, child) in self.nodes.iter().enumerate().skip(index + 1) {
                    if child.parent.is_none_or(|p| p < index) {
                        break;
                    }
                    if !shown[at] || child.semantic_hidden || child.action() {
                        continue;
                    }
                    let part = child.semantic_name().trim();
                    if !part.is_empty() && name.len() + part.len() < 65_536 {
                        if !name.is_empty() {
                            name.push(' ')
                        }
                        name.push_str(part);
                    }
                }
            }
            let live = n.attr("aria-live").or(match n.role.as_str() {
                "status" => Some("polite"),
                "alert" => Some("assertive"),
                _ => None,
            });
            let mut row = json!({"id":n.id,"role":n.role,"name":name,"disabled":n.disabled,
                "selected":n.state("selected","aria-selected").unwrap_or(false),"checked":n.state("checked","aria-checked"),
                "interactive":n.action(),"live":live,"bounds":n.bounds.intersect(n.clip).scale(self.viewport.scale)});
            if n.paint.text.rtl {
                row["rtl"] = json!(true)
            }
            if reader {
                holders[index] = Some(index);
                row["focusable"] = json!(n.focusable);
                if let Some(holder) = holder {
                    row["parent"] = json!(self.nodes[holder].id)
                }
                if !n.visible {
                    row["outside"] = json!(true);
                    row["bounds"] = json!(n.bounds.scale(self.viewport.scale));
                }
                if scrolls {
                    let scale = self.viewport.scale;
                    row["scroll"] = json!({"offset":n.scroll*scale,"limit":n.scroll_limit*scale})
                }
                if let Some(field) = &n.field {
                    row["lines"] = field.lines(n, self.viewport.scale)
                }
            }
            if n.flag("modal") || n.tag == "dialog" {
                row["modal"] = json!(true)
            }
            if let Some(v) = n.state("pressed", "aria-pressed").or_else(|| {
                if n.role == "button" {
                    n.state("selected", "aria-selected")
                } else {
                    None
                }
            }) {
                row["pressed"] = json!(v)
            }
            if let Some(v) = n.state("expanded", "aria-expanded") {
                row["expanded"] = json!(v)
            }
            if let Some(v) = n.attr("aria-description") {
                row["description"] = json!(v)
            }
            if let Some(v) = n.attr("xr") {
                row["xr"] = json!(v)
            } else if n.attr("onPress") == Some("xr") || n.attr("action") == Some("xr") {
                row["xr"] = json!("enter")
            }
            if let Some(v) = &n.edit_value {
                row["value"] = json!(v)
            }
            if let Some(field) = &n.field {
                row["selection"] = field.semantics();
                if field.multiline {
                    row["multiline"] = json!(true)
                }
            }
            if n.role == "heading" {
                row["level"] = json!(n.props["level"].as_u64().unwrap_or(2).clamp(1, 6))
            }
            if let Some(select) = &n.select {
                select.semantics(n, &mut row)
            }
            if let Some(index) = n.props["optionIndex"].as_u64() {
                row["position"] = json!(index + 1);
                row["setSize"] = n.props["optionCount"].clone();
            }
            if n.flag("draggable") {
                row["draggable"] = json!(true);
                row["grabbed"] = json!(self.drag[0] == n.id);
            }
            if n.drop_target() {
                row["dropTarget"] = json!(true);
                if let Some(source) = self.get(&self.drag[0]).filter(|s| s.id != n.id) {
                    row["dropEffect"] = json!(if n.accepts(source) { "move" } else { "none" });
                    row["dragOver"] = json!(self.drag[1] == n.id);
                }
            }
            if n.tabs.is_some() {
                row["orientation"] = json!(n.attr("orientation").unwrap_or("horizontal"));
                row["owns"] = json!(
                    self.nodes
                        .iter()
                        .filter(|c| c.attr("tabOf") == Some(n.id.as_str()) && c.visible)
                        .map(|c| &c.id)
                        .collect::<Vec<_>>()
                );
            }
            if let (Some(owner), Some(at)) = (n.attr("tabOf"), n.props["tabPosition"].as_u64()) {
                row["position"] = json!(at + 1);
                row["setSize"] = n.props["tabCount"].clone();
                row["controls"] = json!(self.tab_links(owner, at).1.map(|p| &p.id));
            }
            if let (Some(owner), Some(at)) = (n.attr("panelOf"), n.props["panelTab"].as_u64()) {
                row["labelledBy"] = json!(self.tab_links(owner, at).0.map(|p| &p.id));
                if name.is_empty() {
                    row["name"] = n.props["panelLabel"].clone()
                }
            }
            if n.props.get("listOf").is_some() {
                row["owns"] = json!(
                    self.nodes[index + 1..]
                        .iter()
                        .filter(|c| c.parent == Some(index))
                        .map(|c| &c.id)
                        .collect::<Vec<_>>()
                );
            }
            if let Some(index) = n.props["virtualIndex"].as_u64() {
                row["position"] = json!(index + 1);
                row["setSize"] = n.props["virtualCount"].clone();
            }
            if matches!(
                n.role.as_str(),
                "meter" | "progressbar" | "slider" | "spinbutton"
            ) {
                for (source, key) in [
                    ("min", "min"),
                    ("max", "max"),
                    ("value", "value"),
                    ("aria-valuetext", "valueText"),
                ] {
                    if let Some(v) = n.props.get(source) {
                        row[key] = v.clone()
                    }
                }
            }
            if matches!(n.role.as_str(), "checkbox" | "switch" | "radio")
                && row["checked"].is_null()
            {
                row["checked"] = json!(false)
            }
            n.range_semantics(&mut row);
            rows.push(row)
        }
        rows
    }
}
