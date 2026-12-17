//! One routing path for physical devices, recorded input and explicitly
//! labelled test interventions. No selectors, browser events or game genres.
use super::{
    editing::{Content, Selection},
    tree::{Contact, Interaction, Node, Tree},
    *,
};
use glam::Vec2;
#[derive(Clone, Default)]
pub struct Router {
    pub input: Interaction,
    pub events: Vec<Value>,
    pub trace: std::collections::VecDeque<Value>,
    pub serial: u64,
    pub(crate) saved_focus: Map<String, String>,
    pub(crate) scope: String,
}
fn key<'a>(e: &'a Value, k: &str) -> &'a str {
    e[k].as_str().unwrap_or("")
}
fn coord(e: &Value, k: &str) -> Result<f32> {
    e[k].as_f64()
        .filter(|v| v.abs() <= 1.0e6)
        .map(|v| v as f32)
        .ok_or_else(|| format!("input requires a finite {k}"))
}
impl Router {
    // A device may submit multiple text edits between rendered frames. Use
    // that device's pending value until view() supplies the next controlled
    // value, including an explicit rejection or normalization by the author.
    fn editing_value(&self, tree: &Tree, id: &str) -> String {
        self.events
            .iter()
            .rev()
            .find(|e| e["kind"] == "input" && e["id"] == id)
            .and_then(|e| e["detail"]["text"].as_str())
            .or_else(|| tree.get(id).and_then(|n| n.edit_value.as_deref()))
            .unwrap_or_default()
            .to_owned()
    }
    fn select(&mut self, t: &Tree, e: &Value, id: &str, selection: Selection) {
        self.input.composing.clear();
        self.input.selections.insert(id.into(), selection);
        self.send(t, id, "selection", e, json!(selection));
    }
    fn place(&mut self, t: &Tree, e: &Value, n: &Node, p: Vec2, extend: bool) {
        let Some(field) = &n.field else { return };
        if n.id != self.input.focus || n.flag("draggable") {
            return;
        }
        if let Some(caret) = field.hit(n, p) {
            let current = self
                .input
                .selections
                .get(&n.id)
                .copied()
                .unwrap_or(field.selection);
            let next = current.clamp(field.length).move_to(caret, extend);
            if next != current {
                self.select(t, e, &n.id, next);
            }
        }
    }
    fn edit(&mut self, t: &Tree, e: &Value, id: &str, key: &str) -> Result<()> {
        let text = self.editing_value(t, id);
        let content = Content::new(&text, self.input.selections.get(id).copied());
        let selected = content.selection;
        let length = content.len();
        let (range, insert) = match key {
            "selection" => {
                let offset = |name: &str| {
                    e[name]
                        .as_u64()
                        .filter(|&i| i <= length as u64)
                        .map(|i| i as usize)
                        .ok_or_else(|| {
                            format!("selection {name} must be a grapheme offset in 0..={length}")
                        })
                };
                self.select(
                    t,
                    e,
                    id,
                    Selection {
                        anchor: offset("anchor")?,
                        caret: offset("caret")?,
                    },
                );
                return Ok(());
            }
            "Backspace" | "Delete" => {
                let range = selected.delete_range(key == "Backspace", length);
                if range.anchor == range.caret {
                    return Ok(());
                }
                (range, String::new())
            }
            "text" | "composition" | "compositionend" => {
                let value = e["text"].as_str().ok_or("expected text input")?;
                if value.len() > editing::MAX_BYTES {
                    return Err("text event exceeds 4 KiB".into());
                }
                let value = editing::single_line(value);
                if key == "composition" {
                    content.replace(selected, &value)?;
                    self.input.composing = value.clone();
                    self.send(
                        t,
                        id,
                        "composition",
                        e,
                        json!({"text":value,"selection":selected}),
                    );
                    return Ok(());
                }
                self.input.composing.clear();
                if value.is_empty() {
                    return Ok(());
                } // Cancelled IME preserves the selection.
                (selected, value)
            }
            _ => {
                let rtl = t.get(id).is_some_and(|node| node.paint.text.rtl);
                let next = selected.navigate(key, length, e["shift"] == true, rtl);
                if next != selected {
                    self.select(t, e, id, next);
                }
                return Ok(());
            }
        };
        let (text, selection) = content.replace(range, &insert)?;
        self.input.selections.insert(id.into(), selection);
        self.input.text.insert(id.into(), text.clone());
        self.send(
            t,
            id,
            "input",
            e,
            json!({"text":text,"selection":selection}),
        );
        Ok(())
    }
    fn pointer(e: &Value) -> Result<String> {
        let id = e.get("id").or_else(|| e.get("pointerId"));
        match id {
            None | Some(Value::Null) => Ok("0".into()),
            Some(Value::String(v)) if !v.is_empty() && v.len() <= 48 => Ok(v.clone()),
            Some(v) if v.is_i64() => Ok(v.to_string()),
            _ => Err("use an integer or short string pointer id".into()),
        }
    }
    fn primary(&mut self, preferred: &str) {
        let pad = self
            .input
            .contacts
            .get(preferred)
            .or_else(|| self.input.contacts.values().next());
        self.input.capture = pad.map(|p| p.target.clone()).unwrap_or_default();
        self.input.active = self.input.capture.clone();
        self.input.drag = pad
            .filter(|p| p.drag)
            .map(|p| p.target.clone())
            .unwrap_or_default();
    }
    fn send(&mut self, tree: &Tree, id: &str, kind: &str, original: &Value, detail: Value) {
        let route = tree.ancestors(id);
        let handler = match kind {
            "press" => "onPress",
            "drop" => "onDrop",
            "drag" => "onDrag",
            "input" => "onInput",
            "selection" => "onSelect",
            "change" => "onChange",
            "focus" => "onFocus",
            "blur" => "onBlur",
            "key" => "onKey",
            "pointerDown" => "onPointerDown",
            "pointerUp" => "onPointerUp",
            "scroll" => "onScroll",
            "wheel" => "onWheel",
            "cancel" => "onCancel",
            "submit" => "onSubmit",
            "composition" => "onComposition",
            "hover" => "onHover",
            _ => "onEvent",
        };
        let mut path = vec![];
        let mut handlers = vec![];
        let mut handled = false;
        let source = original["source"].as_str().unwrap_or("device");
        for (depth, &i) in route.iter().enumerate() {
            let node = &tree.nodes[i];
            path.push(node.id.clone());
            let action = node.props.get(handler).or_else(|| {
                if kind == "press" {
                    node.props.get("action")
                } else {
                    None
                }
            });
            if let Some(action) = action {
                handled = true;
                handlers.push(json!({"id":node.id,"action":action,"source":node.path}));
                self.events.push(json!({"kind":kind,"id":id,"current":node.id,"action":action,"detail":detail,"value":node.props["value"],
                "serial":self.serial,"source":source,"phase":if depth==0{"target"}else{"bubble"}}));
            }
            if node.flag("stopPropagation") {
                break;
            }
        }
        if !handled {
            self.events.push(json!({"kind":kind,"id":id,"current":id,"detail":detail,"serial":self.serial,"source":source,"phase":"target"}))
        }
        self.trace.push_back(
            json!({"serial":self.serial,"kind":kind,"target":id,"path":path,"detail":detail,
       "source":source,"handled":handled,"handlers":handlers,"focus":self.input.focus,"timeMs":tree.time}),
        );
        while self.trace.len() > 128 {
            self.trace.pop_front();
        }
    }
    pub fn reconcile(&mut self, tree: &Tree) {
        let scope = tree
            .modal
            .map(|i| tree.nodes[i].id.clone())
            .unwrap_or_default();
        let changed = scope != self.scope;
        if changed {
            if !self.input.focus.is_empty() {
                self.saved_focus
                    .insert(self.scope.clone(), self.input.focus.clone());
            }
            self.scope = scope;
            self.input.focus = self.saved_focus.remove(&self.scope).unwrap_or_default();
            self.input.composing.clear();
            self.input.drag.clear();
            self.input.capture.clear();
            self.input.active.clear()
        }
        if !tree
            .get(&self.input.focus)
            .is_some_and(|n| n.visible && n.focusable && tree.in_scope(n) && !n.disabled)
        {
            self.input.composing.clear();
            let tabs = tree.tabs();
            self.input.focus = tabs
                .iter()
                .find(|n| n.flag("autofocus"))
                .or_else(|| tabs.first())
                .map_or(String::new(), |n| n.id.clone())
        }
        if !tree
            .get(&self.input.focus)
            .is_some_and(|n| n.field.is_some())
        {
            self.input.composing.clear();
        }
        self.input.selections.retain(|id, selection| {
            if let Some(field) = tree.get(id).and_then(|n| n.field.as_ref()) {
                *selection = field.selection;
                true
            } else {
                false
            }
        });
        let lost = self
            .input
            .contacts
            .iter()
            .filter(|(_, p)| {
                !tree
                    .get(&p.target)
                    .is_some_and(|n| n.visible && !n.disabled && tree.in_scope(n))
            })
            .map(|(id, p)| (id.clone(), p.target.clone()))
            .collect::<Vec<_>>();
        for (id, target) in lost {
            self.input.contacts.remove(&id);
            if tree.get(&target).is_some() {
                self.send(
                    tree,
                    &target,
                    "cancel",
                    &json!({"source":"scope change"}),
                    json!({"pointer":id}),
                );
            }
        }
        self.primary("");
        for key in [
            &mut self.input.active,
            &mut self.input.hover,
            &mut self.input.capture,
            &mut self.input.drag,
        ] {
            if !tree
                .get(key)
                .is_some_and(|n| n.visible && !n.disabled && tree.in_scope(n))
            {
                key.clear()
            }
        }
        self.input.scroll.retain(|id, v| {
            if let Some(node) = tree.get(id) {
                *v = node.scroll;
                true
            } else {
                false
            }
        });
        if self.saved_focus.len() > 64 {
            self.saved_focus.clear()
        }
    }
    fn focus(&mut self, t: &Tree, id: &str, e: &Value) -> Result<()> {
        if !t
            .get(id)
            .is_some_and(|n| n.focusable && !n.disabled && n.visible && t.in_scope(n))
        {
            return Err(format!("unfocusable node {id}"));
        }
        if id != self.input.focus {
            self.input.composing.clear();
            let prev = std::mem::replace(&mut self.input.focus, id.into());
            if !prev.is_empty() {
                self.send(t, &prev, "blur", e, json!({"next":id}))
            }
            self.send(t, id, "focus", e, json!({"previous":prev}))
        }
        Ok(())
    }
    fn traverse(&mut self, t: &Tree, e: &Value, back: bool) -> Result<()> {
        let tabs = t.tabs();
        if tabs.is_empty() {
            return Ok(());
        }
        let len = tabs.len();
        let i = tabs.iter().position(|n| n.id == self.input.focus).map_or(
            if back { len - 1 } else { 0 },
            |i| {
                if back {
                    (i + len - 1) % len
                } else {
                    (i + 1) % len
                }
            },
        );
        self.focus(t, &tabs[i].id, e)
    }
    fn press(&mut self, t: &Tree, id: &str, e: &Value) -> Result<()> {
        let n = t.get(id).ok_or_else(|| format!("unknown node {id}"))?;
        if !n.visible || n.disabled || !n.action() || !t.in_scope(n) {
            return Err(format!("cannot activate {id}"));
        }
        if n.focusable {
            self.focus(t, id, e)?
        }
        if let Some(change) = n.toggled() {
            self.send(t, id, "change", e, change)
        }
        self.send(
            t,
            id,
            "press",
            e,
            json!({"button":e["button"],"pointer":self.input.pointer,"pointerId":e["id"],"device":e["device"],"world":e["world"],"surface":e["surface"],"ray":e["ray"],"shift":e["shift"],"control":e["control"]}),
        );
        Ok(())
    }
    pub fn route(&mut self, t: &Tree, e: &Value, hot: &Fields) -> Result<bool> {
        if self.events.len() > 256 {
            return Err("too many pending UI events".into());
        }
        self.serial = self.serial.saturating_add(1);
        let kind = key(e, "type");
        let node = key(e, "node");
        let focused = self.input.focus.clone();
        // An IME callback from a field which just blurred must not leak
        // into a different editor, even within one input batch.
        if matches!(
            kind,
            "text" | "composition" | "compositionend" | "selection" | "key" | "keydown"
        ) && !node.is_empty()
            && node != focused
        {
            return Ok(false);
        }
        let mut consumed = true;
        if matches!(kind, "pointerdown" | "touchstart" | "wheel") && e["terrainBlocked"] == true {
            self.trace
                .push_back(json!({"kind":"obstructed","serial":self.serial,
                "target":e["blocker"]["surface"],"detail":e["blocker"]["hit"],
                "source":e["source"],"timeMs":t.time,"handled":false}));
            while self.trace.len() > 128 {
                self.trace.pop_front();
            }
        }
        match kind {
            "activate" => self.press(t, node, e)?,
            "focus" => self.focus(t, node, e)?,
            "tab" => self.traverse(t, e, e["reverse"] == true)?,
            "key" | "keydown" | "gamepad" => {
                let key = match key(e, "key") {
                    "Back"
                        if kind == "gamepad"
                            && !hot.contains_key("Back")
                            && hot.contains_key("Escape") =>
                    {
                        "Escape"
                    }
                    s => s,
                };
                let target = t.get(&focused);
                if let Some(change) = target.and_then(|n| n.range_key(key)) {
                    self.send(t, &focused, "change", e, change);
                    return Ok(true);
                }
                let editing = target.is_some_and(|n| n.tag == "input");
                if editing
                    && !self.input.composing.is_empty()
                    && matches!(
                        key,
                        "Backspace"
                            | "Delete"
                            | "ArrowLeft"
                            | "ArrowRight"
                            | "ArrowUp"
                            | "ArrowDown"
                            | "Home"
                            | "End"
                            | "Enter"
                            | "Escape"
                    )
                {
                    if key == "Escape" {
                        self.input.composing.clear();
                    }
                    return Ok(true);
                }
                let mut key_handler = false;
                for i in t.ancestors(&focused) {
                    let n = &t.nodes[i];
                    if n.props.get("onKey").is_some() {
                        key_handler = true;
                        break;
                    }
                    if n.flag("stopPropagation") {
                        break;
                    }
                }
                match key {
                    "Tab" | "Next" | "DPadDown" | "DPadRight" => {
                        self.traverse(t, e, e["shift"] == true)?
                    }
                    "Previous" | "DPadUp" | "DPadLeft" => self.traverse(t, e, true)?,
                    "Enter" if editing => self.send(
                        t,
                        &focused,
                        "submit",
                        e,
                        json!({"text":self.editing_value(t,&focused)}),
                    ),
                    "Enter" | "Space" | "Accept" | " " if !editing && !focused.is_empty() => {
                        self.press(t, &focused, e)?
                    }
                    "Escape" | "Back" if !self.input.capture.is_empty() => self.cancel(t, e),
                    "Backspace" | "Delete" if editing => self.edit(t, e, &focused, key)?,
                    "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Home" | "End"
                        if editing =>
                    {
                        self.edit(t, e, &focused, key)?;
                        if key_handler {
                            self.send(
                                t,
                                &focused,
                                "key",
                                e,
                                json!({"key":key,"shift":e["shift"]==true}),
                            );
                        }
                    }
                    "KeyA" | "A" | "a"
                        if editing && (e["control"] == true || e["meta"] == true) =>
                    {
                        self.edit(t, e, &focused, "SelectAll")?;
                    }
                    s if hot.contains_key(s) && (!editing || s == "Escape") => {
                        let name = hot.get(s).unwrap();
                        self.events.push(json!({"kind":"key","id":focused,"action":name,"detail":{"key":s},"serial":self.serial,"source":e["source"]}));
                        self.trace.push_back(json!({"kind":"key","target":focused,"action":name,"key":s,"serial":self.serial,"timeMs":t.time,"source":e["source"],"handled":true}));
                        if self.trace.len() > 128 {
                            self.trace.pop_front();
                        }
                    }
                    "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight"
                        if !editing && !key_handler =>
                    {
                        let back = key == "ArrowUp"
                            || key
                                == if t.viewport.rtl() {
                                    "ArrowRight"
                                } else {
                                    "ArrowLeft"
                                };
                        self.traverse(t, e, back)?
                    }
                    s => {
                        consumed = editing || key_handler || t.modal.is_some();
                        self.send(t, &focused, "key", e, json!({"key":s}))
                    }
                }
            }
            "text" | "composition" | "compositionend" | "selection" => {
                if !t.get(&focused).is_some_and(|n| n.tag == "input") {
                    return Ok(false);
                }
                self.edit(t, e, &focused, kind)?;
            }
            "wheel" | "scroll" => {
                if e["terrainBlocked"] == true {
                    return Ok(false);
                }
                let id = if !node.is_empty() {
                    node.to_string()
                } else {
                    let p = Vec2::new(coord(e, "x")?, coord(e, "y")?) / t.viewport.scale;
                    t.order
                        .iter()
                        .rev()
                        .map(|i| &t.nodes[*i])
                        .find(|n| n.paint.scrollable && n.hit(p) && t.in_scope(n))
                        .map(|n| n.id.clone())
                        .unwrap_or_default()
                };
                let Some(n) = t.get(&id).filter(|n| n.paint.scrollable && t.in_scope(n)) else {
                    let p = Vec2::new(coord(e, "x")?, coord(e, "y")?) / t.viewport.scale;
                    let Some(hit) =
                        t.order.iter().rev().map(|&i| &t.nodes[i]).find(|n| {
                            n.props.get("onWheel").is_some() && n.hit(p) && t.in_scope(n)
                        })
                    else {
                        return Ok(false);
                    };
                    self.send(t,&hit.id,"wheel",e,json!({"point":p.to_array(),"delta":coord(e,"delta")?,"world":e["world"],"surface":e["surface"],"ray":e["ray"]}));
                    return Ok(true);
                };
                let delta = coord(e, "delta")?;
                let value = (self.input.scroll.get(&id).copied().unwrap_or(0.)
                    + delta / t.viewport.scale)
                    .clamp(0., n.scroll_limit);
                self.input.scroll.insert(id.clone(), value);
                self.send(t, &id, "scroll", e, json!({"offset":value,"delta":delta}))
            }
            "pointerdown" | "pointerup" | "pointermove" | "touchstart" | "touchend"
            | "touchmove" => {
                let contact = Self::pointer(e)?;
                let p = Vec2::new(coord(e, "x")?, coord(e, "y")?) / t.viewport.scale;
                self.input.pointer = p.to_array();
                let target = if e["terrainBlocked"] == true {
                    None
                } else {
                    t.target(p)
                };
                let id = target.map_or("", |n| n.id.as_str());
                consumed = target.is_some_and(|n| n.action() || n.flag("block"))
                    || self.input.contacts.contains_key(&contact)
                    || t.modal.is_some();
                if self.input.hover != id {
                    self.input.hover = id.to_string();
                    self.send(t, id, "hover", e, json!({"point":p.to_array()}))
                }
                let point = json!({"point":p.to_array(),"hit":id,"button":e["button"],"world":e["world"],"surface":e["surface"],"ray":e["ray"],
                    "shift":e["shift"],"control":e["control"],"device":e["device"],"pointer":e["id"]});
                if matches!(kind, "pointerdown" | "touchstart") {
                    if let Some(old) = self.input.contacts.remove(&contact) {
                        self.primary("");
                        self.send(t, &old.target, "cancel", e, json!({"pointer":contact}))
                    }
                    if let Some(n) = target.filter(|n| !n.disabled && n.action()) {
                        if self.input.contacts.len() >= 16 {
                            return Err("at most 16 simultaneous UI contacts".into());
                        }
                        if n.focusable {
                            self.focus(t, id, e)?;
                            self.place(t, e, n, p, e["shift"] == true);
                        }
                        self.input.contacts.insert(
                            contact.clone(),
                            Contact {
                                target: id.to_owned(),
                                drag: n.flag("draggable"),
                            },
                        );
                        self.primary(&contact);
                        if let Some(change) = n.range_at(p) {
                            self.send(t, id, "change", e, change)
                        }
                        self.send(t, id, "pointerDown", e, point)
                    }
                } else if matches!(kind, "pointerup" | "touchend") {
                    if let Some(Contact { target: from, drag }) =
                        self.input.contacts.remove(&contact)
                    {
                        self.primary("");
                        self.send(t, &from, "pointerUp", e, point.clone());
                        if from == id {
                            self.press(t, id, e)?
                        } else if drag {
                            let dest = t.ancestors(id).into_iter().map(|i| &t.nodes[i]).find(|n| {
                                !n.disabled
                                    && (n.flag("dropTarget") || n.props.get("onDrop").is_some())
                            });
                            if let Some(n) = dest {
                                self.send(
                                    t,
                                    &n.id,
                                    "drop",
                                    e,
                                    json!({"from":from,"to":n.id,"point":p.to_array(),"pointer":e["id"],"surface":e["surface"],"world":e["world"]}),
                                )
                            } else {
                                self.send(t, &from, "cancel", e, point)
                            }
                        }
                    }
                } else if let Some(source) = self.input.contacts.get(&contact) {
                    let id = source.target.clone();
                    self.primary(&contact);
                    if let Some(n) = t.get(&id) {
                        self.place(t, e, n, p, true);
                    }
                    if let Some(change) = t.get(&id).and_then(|n| n.range_at(p)) {
                        self.send(t, &id, "change", e, change)
                    }
                    self.send(t, &id, "drag", e, point)
                }
            }
            "pointercancel" | "touchcancel" => {
                let id = Self::pointer(e)?;
                if let Some(c) = self.input.contacts.remove(&id) {
                    self.primary("");
                    self.send(t, &c.target, "cancel", e, json!({"pointer":id}))
                } else {
                    consumed = false
                }
            }
            "cancel" => self.cancel(t, e),
            _ => return Err(format!("unknown UI event {kind}")),
        }
        Ok(consumed)
    }
    fn cancel(&mut self, t: &Tree, e: &Value) {
        let contacts = std::mem::take(&mut self.input.contacts);
        self.primary("");
        self.input.composing.clear();
        for (id, c) in contacts {
            self.send(t, &c.target, "cancel", e, json!({"pointer":id}))
        }
    }
}
