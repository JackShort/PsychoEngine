//! One routing path for physical devices, recorded input and explicitly
//! labelled test interventions. No selectors, browser events or game genres.
use super::{
    editing::{Content, Selection},
    tree::{Contact, Interaction, Node, Tree},
    *,
};
use glam::Vec2;

const MAX_PENDING_EVENTS: usize = 16_384;
const MAX_CONTACTS: usize = 128;
const MAX_POINTER_ID_LEN: usize = 256;
#[derive(Clone, Debug)]
pub enum RoutePoint {
    Screen(Vec2),
    Panel { panel_id: String, local: Vec2 },
    WorldNode { root_id: String, local: Vec2 },
    Miss,
}
#[derive(Clone, Default)]
pub struct Router {
    pub input: Interaction,
    pub events: Vec<Value>,
    pub trace: std::collections::VecDeque<Value>,
    pub serial: u64,
    pub(crate) saved_focus: Map<String, String>,
    pub(crate) scope: String,
    /// Platform commands raised by routing itself, such as a clipboard write.
    pub(crate) outbox: Vec<Value>,
}
fn key<'a>(e: &'a Value, k: &str) -> &'a str {
    e[k].as_str().unwrap_or("")
}
fn coord(e: &Value, k: &str) -> Result<f32> {
    e[k].as_f64()
        .filter(|v| v.is_finite() && v.abs() <= 1.0e9)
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
    fn pending(&self, id: &str) -> bool {
        self.events
            .iter()
            .any(|e| e["kind"] == "input" && e["id"] == id)
    }
    fn select(&mut self, t: &Tree, e: &Value, id: &str, selection: Selection) {
        self.input.composing.clear();
        self.input.column = None;
        self.input.pinned = false;
        self.input.selections.insert(id.into(), selection);
        self.send(t, id, "selection", e, json!(selection));
    }
    fn place(&mut self, t: &Tree, e: &Value, n: &Node, p: Vec2, extend: bool, is_local: bool) {
        let Some(field) = &n.field else { return };
        if n.id != self.input.focus || n.flag("draggable") {
            return;
        }
        let hit = if is_local {
            field.hit_local(n, p)
        } else {
            field.hit(n, p)
        };
        if let Some((caret, upstream)) = hit {
            let current = self
                .input
                .selections
                .get(&n.id)
                .copied()
                .unwrap_or(field.selection);
            let mut next = current.clamp(field.length).move_to(caret, extend);
            next.upstream = upstream && next.anchor == next.caret;
            // A second and third press in place widen to the word and line.
            let clicks = e["clicks"].as_u64().unwrap_or(1);
            if clicks > 1 && !extend {
                let text = self.editing_value(t, &n.id);
                let content = Content::new(&text, Some(next));
                next = if clicks == 2 {
                    content.word_at(next.caret)
                } else {
                    let (anchor, caret) = content.hard_line(next.caret);
                    Selection {
                        anchor,
                        caret,
                        upstream: false,
                    }
                };
            }
            if next != current {
                self.select(t, e, &n.id, next);
            }
        }
    }
    fn edit(&mut self, t: &Tree, e: &Value, id: &str, key: &str) -> Result<()> {
        let text = self.editing_value(t, id);
        let node = t.get(id);
        let multiline = node.is_some_and(Node::multiline);
        let content = Content::new(&text, self.input.selections.get(id).copied());
        let selected = content.selection;
        let length = content.len();
        let extend = e["shift"] == true;
        let word = e["control"] == true || e["alt"] == true || e["word"] == true;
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
                        upstream: false,
                    },
                );
                return Ok(());
            }
            "copy" | "cut" => {
                // The host owns the clipboard. Routing only names the text.
                let chosen = content.text(selected);
                if chosen.is_empty() {
                    return Ok(());
                }
                self.outbox
                    .push(json!({"kind":"platform","name":"clipboard","data":{"text":chosen}}));
                if key == "copy" {
                    return Ok(());
                }
                (selected, String::new())
            }
            "Backspace" | "Delete" => {
                let back = key == "Backspace";
                let range = if word && selected.anchor == selected.caret {
                    selected.move_to(content.word(selected.caret, !back), true)
                } else {
                    selected.delete_range(back, length)
                };
                if range.anchor == range.caret {
                    return Ok(());
                }
                (range, String::new())
            }
            "Enter" => (selected, "\n".to_owned()),
            "text" | "paste" | "composition" | "compositionend" => {
                let value = e["text"].as_str().ok_or("expected text input")?;
                if value.len() > editing::MAX_BYTES {
                    return Err(format!(
                        "text event exceeds {} MiB",
                        editing::MAX_BYTES >> 20
                    ));
                }
                let value = editing::clean(value, multiline);
                if key == "composition" {
                    content.replace(selected, &value)?;
                    self.input.composing = value.clone();
                    self.input.pinned = false;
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
                let rtl = node.is_some_and(|node| node.paint.text.rtl);
                // Wrapped lines belong to the last layout. A batch which has
                // already changed this value moves by authored lines instead.
                let fresh = !self.pending(id);
                let field = node
                    .and_then(|n| n.field.as_deref())
                    .filter(|f| multiline && fresh && f.length == length && !f.composing());
                let mut column = None;
                let next = match key {
                    "ArrowLeft" | "ArrowRight" if word => {
                        let forward = (key == "ArrowRight") != rtl;
                        selected.move_to(content.word(selected.caret, forward), extend)
                    }
                    "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" if multiline && !word => {
                        let page = field.map_or(1, |f| f.page());
                        let lines = match key {
                            "ArrowUp" => -1,
                            "ArrowDown" => 1,
                            "PageUp" => -page,
                            _ => page,
                        };
                        if let Some(f) = field {
                            let (caret, upstream, x) = f.vertical(
                                selected.caret,
                                selected.upstream,
                                lines,
                                self.input.column,
                            );
                            column = Some(x);
                            Selection {
                                upstream: upstream && !extend,
                                ..selected.move_to(caret, extend)
                            }
                        } else {
                            selected.move_to(content.line_step(selected.caret, lines), extend)
                        }
                    }
                    "Home" | "End" if multiline && !word => {
                        let end = key == "End";
                        if let Some(f) = field {
                            let (caret, upstream) = f.edge(selected.caret, selected.upstream, end);
                            Selection {
                                upstream,
                                ..selected.move_to(caret, extend)
                            }
                        } else {
                            let (a, b) = content.hard_line(selected.caret);
                            selected.move_to(if end { b } else { a }, extend)
                        }
                    }
                    "PageUp" => selected.navigate("Home", length, extend, rtl),
                    "PageDown" => selected.navigate("End", length, extend, rtl),
                    _ => selected.navigate(key, length, extend, rtl),
                };
                if next != selected {
                    self.select(t, e, id, next);
                }
                self.input.column = column;
                return Ok(());
            }
        };
        let (text, selection) = content.replace(range, &insert)?;
        self.input.column = None;
        self.input.pinned = false;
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
            Some(Value::String(v)) if !v.is_empty() && v.len() <= MAX_POINTER_ID_LEN => {
                Ok(v.clone())
            }
            Some(v) if v.is_i64() => Ok(v.to_string()),
            _ => Err("use an integer or short string pointer id".into()),
        }
    }
    pub(crate) fn primary(&mut self, preferred: &str) {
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
            .unwrap_or_else(|| self.input.carry.clone());
    }
    pub(crate) fn send(&mut self, tree: &Tree, id: &str, kind: &str, original: &Value, mut detail: Value) {
        if matches!(kind, "key" | "pointerDown" | "pointerUp" | "press" | "wheel" | "drag" | "dragstart" | "dragend" | "dragenter" | "dragleave" | "drop" | "hover") {
            input_modifiers(&mut detail, original);
        }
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
            "dismiss" => "onDismiss",
            "dragstart" => "onDragStart",
            "dragend" => "onDragEnd",
            "dragenter" => "onDragEnter",
            "dragleave" => "onDragLeave",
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
            // A dismissal belongs to the one dialog it was raised on. An
            // outer dialog must not close because an inner one did.
            // A drop likewise has one receiver: the nearest handler at or
            // above the target that accepted it.
            if node.flag("stopPropagation")
                || kind == "dismiss"
                || (handled && matches!(kind, "drop" | "dragenter" | "dragleave"))
            {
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
        while self.trace.len() > 512 {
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
            self.input.carry.clear();
            self.input.over.clear();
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
            self.input.column = None;
        }
        if !self.input.popup.is_empty() {
            let open = tree
                .get(&self.input.popup)
                .and_then(|n| n.select.as_ref().filter(|_| n.id == self.input.focus));
            match open {
                Some(select) => self.input.highlight = select.highlight,
                None => self.close_popup(),
            }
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
        self.drag_reconcile(tree);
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
        // Layout moved these to keep a caret or highlight in view. Remember
        // the offset so the next frame scrolls from here instead of the top.
        for n in &tree.nodes {
            if n.follows && n.scroll != 0. {
                self.input.scroll.insert(n.id.clone(), n.scroll);
            }
        }
        if self.saved_focus.len() > 256 {
            self.saved_focus.clear()
        }
    }
    pub(crate) fn focus(&mut self, t: &Tree, id: &str, e: &Value) -> Result<()> {
        if !t
            .get(id)
            .is_some_and(|n| n.focusable && !n.disabled && n.visible && t.in_scope(n))
        {
            return Err(format!("unfocusable node {id}"));
        }
        self.enter(t, id, e)
    }
    /// Focus a stop of [`Tree::stops`], and scroll it into sight if it isn't.
    fn visit(&mut self, t: &Tree, id: &str, e: &Value) -> Result<()> {
        for (i, to) in t.reveal(id).unwrap_or_default() {
            let n = &t.nodes[i];
            self.input.scroll.insert(n.id.clone(), to);
            let delta = (to - n.scroll) * t.viewport.scale;
            self.send(t, &n.id, "scroll", e, json!({"offset":to,"delta":delta}));
        }
        self.enter(t, id, e)
    }
    fn enter(&mut self, t: &Tree, id: &str, e: &Value) -> Result<()> {
        if id != self.input.focus {
            self.input.composing.clear();
            self.input.column = None;
            self.close_popup();
            let prev = std::mem::replace(&mut self.input.focus, id.into());
            if !prev.is_empty() {
                self.send(t, &prev, "blur", e, json!({"next":id}))
            }
            self.send(t, id, "focus", e, json!({"previous":prev}));
            self.carry_focus(t, e)
        }
        Ok(())
    }
    fn traverse(&mut self, t: &Tree, e: &Value, back: bool) -> Result<()> {
        let tabs = t.stops();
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
        self.visit(t, &tabs[i].id, e)
    }
    fn press(&mut self, t: &Tree, id: &str, e: &Value) -> Result<()> {
        let n = t.get(id).ok_or_else(|| format!("unknown node {id}"))?;
        if !n.visible || n.disabled || !n.action() || !t.in_scope(n) {
            return Err(format!("cannot activate {id}"));
        }
        if n.focusable {
            self.focus(t, id, e)?
        }
        if self.choose_press(t, e, n) {
            return Ok(());
        }
        self.tab_press(t, e, n);
        if let Some(change) = n.toggled() {
            self.send(t, id, "change", e, change)
        }
        let mut detail = json!({"button":e["button"],"pointer":self.input.pointer,"pointerId":e["id"],"device":e["device"],"world":e["world"],"surface":e["surface"],"ray":e["ray"],"shift":e["shift"],"control":e["control"]});
        if !e["hand"].is_null() {
            detail["hand"] = e["hand"].clone();
        }
        self.send(t, id, "press", e, detail);
        Ok(())
    }
    /// Give a slider a number or a field its whole text at once, as a screen reader or voice control does.
    fn assign(&mut self, t: &Tree, id: &str, e: &Value) -> Result<()> {
        let n = t.get(id).ok_or_else(|| format!("unknown node {id}"))?;
        if n.editable() {
            let text = e["value"].as_str().ok_or("a field takes text")?;
            self.focus(t, id, e)?;
            self.input.composing.clear();
            let length = Content::new(&self.editing_value(t, id), None).len();
            self.input.selections.insert(
                id.into(),
                Selection { anchor: 0, caret: length, upstream: false },
            );
            let text = editing::clean(text, n.multiline());
            return self.edit(t, &json!({"text":text,"source":e["source"]}), id, if text.is_empty() { "Delete" } else { "text" });
        }
        let value = e["value"].as_f64().filter(|v| v.is_finite()).ok_or("a slider takes a finite number")?;
        let change = n.range_set(value).ok_or_else(|| format!("{id} takes no value"))?;
        self.focus(t, id, e)?;
        self.send(t, id, "change", e, change);
        Ok(())
    }
    pub fn route(&mut self, t: &Tree, e: &Value, hot: &Fields) -> Result<bool> {
        self.route_point(t, e, hot, None)
    }
    pub fn route_point(
        &mut self,
        t: &Tree,
        e: &Value,
        hot: &Fields,
        point_override: Option<RoutePoint>,
    ) -> Result<bool> {
        if self.events.len() > MAX_PENDING_EVENTS {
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
            "text"
                | "paste"
                | "copy"
                | "cut"
                | "composition"
                | "compositionend"
                | "selection"
                | "key"
                | "keydown"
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
            "value" => self.assign(t, node, e)?,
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
                if let Some(done) = self.choose_key(t, e, key) {
                    return Ok(done);
                }
                if let Some(done) = self.carry_key(t, e, key) {
                    return Ok(done);
                }
                if let Some(done) = self.tab_key(t, e, key)? {
                    return Ok(done);
                }
                let editing = target.is_some_and(Node::editable);
                let multiline = target.is_some_and(Node::multiline);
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
                            | "PageUp"
                            | "PageDown"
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
                // A modal with a dismiss handler takes Escape and Back before
                // the game's own shortcuts. The author decides what closing means.
                let dismiss = t
                    .modal
                    .map(|i| &t.nodes[i])
                    .filter(|n| n.props.get("onDismiss").is_some());
                let directed = if key.starts_with("DPad") || (!editing && !key_handler) {
                    self.spatial(t, key)
                } else {
                    None
                };
                match key {
                    _ if directed.is_some() => {
                        let to = directed.unwrap();
                        if to != focused {
                            self.visit(t, &to, e)?
                        }
                    }
                    "Tab" | "Next" | "DPadDown" | "DPadRight" => {
                        self.traverse(t, e, e["shift"] == true)?
                    }
                    "Previous" | "DPadUp" | "DPadLeft" => self.traverse(t, e, true)?,
                    // A textarea breaks the line and submits on Control+Enter.
                    // With submit="enter" it sends, and Shift+Enter breaks.
                    "Enter"
                        if multiline
                            && if target.and_then(|n| n.attr("submit")) == Some("enter") {
                                e["shift"] == true
                            } else {
                                e["control"] != true && e["meta"] != true
                            } =>
                    {
                        self.edit(t, e, &focused, "Enter")?
                    }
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
                    "Escape" | "Back" if dismiss.is_some() => {
                        let reason = if kind == "gamepad" { "back" } else { "escape" };
                        self.send(t, &dismiss.unwrap().id, "dismiss", e, json!({"reason":reason}))
                    }
                    "Backspace" | "Delete" if editing => self.edit(t, e, &focused, key)?,
                    "PageUp" | "PageDown" if multiline => self.edit(t, e, &focused, key)?,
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
                    "KeyC" | "KeyX" if editing && (e["control"] == true || e["meta"] == true) => {
                        self.edit(t, e, &focused, if key == "KeyC" { "copy" } else { "cut" })?;
                    }
                    s if hot.contains_key(s) && (!editing || s == "Escape") => {
                        let name = hot.get(s).unwrap();
                        let mut detail = json!({"key":s});
                        input_modifiers(&mut detail, e);
                        self.events.push(json!({"kind":"key","id":focused,"action":name,"detail":detail,"serial":self.serial,"source":e["source"]}));
                        self.trace.push_back(json!({"kind":"key","target":focused,"action":name,"key":s,"serial":self.serial,"timeMs":t.time,"source":e["source"],"handled":true}));
                        if self.trace.len() > 512 {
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
            "text" | "paste" | "copy" | "cut" | "composition" | "compositionend" | "selection" => {
                if !t.get(&focused).is_some_and(Node::editable) {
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
                    match &point_override {
                        Some(RoutePoint::Panel { panel_id, local }) => t
                            .scrollable_on_panel(panel_id, *local)
                            .map(|n| n.id.clone())
                            .unwrap_or_default(),
                        Some(RoutePoint::WorldNode { .. } | RoutePoint::Miss) => String::new(),
                        Some(RoutePoint::Screen(p)) => t
                            .order
                            .iter()
                            .rev()
                            .map(|i| &t.nodes[*i])
                            .find(|n| n.paint.scrollable && n.hit(*p) && t.in_scope(n))
                            .map(|n| n.id.clone())
                            .unwrap_or_default(),
                        None => {
                            let p = Vec2::new(coord(e, "x")?, coord(e, "y")?) / t.viewport.scale;
                            t.order
                                .iter()
                                .rev()
                                .map(|i| &t.nodes[*i])
                                .find(|n| n.paint.scrollable && n.hit(p) && t.in_scope(n))
                                .map(|n| n.id.clone())
                                .unwrap_or_default()
                        }
                    }
                };
                let Some(n) = t.get(&id).filter(|n| n.paint.scrollable && t.in_scope(n)) else {
                    let (p, hit) = match &point_override {
                        Some(RoutePoint::Panel { panel_id, local }) => {
                            (*local, t.wheel_on_panel(panel_id, *local))
                        }
                        Some(RoutePoint::WorldNode { root_id, local }) => (
                            *local,
                            t.target_in_world_node(root_id, *local)
                                .filter(|n| n.props.get("onWheel").is_some()),
                        ),
                        Some(RoutePoint::Miss) => return Ok(false),
                        Some(RoutePoint::Screen(p)) => (
                            *p,
                            t.order.iter().rev().map(|&i| &t.nodes[i]).find(|n| {
                                n.props.get("onWheel").is_some() && n.hit(*p) && t.in_scope(n)
                            }),
                        ),
                        None => {
                            let p = Vec2::new(coord(e, "x")?, coord(e, "y")?) / t.viewport.scale;
                            (
                                p,
                                t.order.iter().rev().map(|&i| &t.nodes[i]).find(|n| {
                                    n.props.get("onWheel").is_some() && n.hit(p) && t.in_scope(n)
                                }),
                            )
                        }
                    };
                    let Some(hit) = hit else {
                        return Ok(false);
                    };
                    self.send(t,&hit.id,"wheel",e,json!({"point":p.to_array(),"delta":coord(e,"delta")?,"world":e["world"],"surface":e["surface"],"ray":e["ray"]}));
                    return Ok(true);
                };
                let delta = e["delta"]
                    .as_f64()
                    .filter(|v| v.is_finite() && v.abs() <= 1.0e9)
                    .ok_or_else(|| "input requires a finite delta".to_string())?;
                let value = (f64::from(self.input.scroll.get(&id).copied().unwrap_or(0.))
                    + delta / f64::from(t.viewport.scale))
                .clamp(0., f64::from(n.scroll_limit)) as f32;
                self.input.scroll.insert(id.clone(), value);
                self.input.pinned = true;
                self.send(t, &id, "scroll", e, json!({"offset":value,"delta":delta}))
            }
            "pointerdown" | "pointerup" | "pointermove" | "touchstart" | "touchend"
            | "touchmove" => {
                let contact = Self::pointer(e)?;
                let (p, resolved_target, is_local) = match &point_override {
                    Some(RoutePoint::Panel { panel_id, local }) => {
                        (*local, t.target_on_panel(panel_id, *local), true)
                    }
                    Some(RoutePoint::WorldNode { root_id, local }) => {
                        (*local, t.target_in_world_node(root_id, *local), true)
                    }
                    Some(RoutePoint::Miss) => (Vec2::ZERO, None, true),
                    Some(RoutePoint::Screen(pt)) => (*pt, t.target(*pt), false),
                    None => {
                        let pt = Vec2::new(coord(e, "x")?, coord(e, "y")?) / t.viewport.scale;
                        (pt, t.target(pt), false)
                    }
                };
                self.input.pointer = p.to_array();
                let target = if e["terrainBlocked"] == true {
                    None
                } else {
                    resolved_target
                };
                let id = target.map_or("", |n| n.id.as_str());
                consumed = target.is_some_and(|n| n.action() || n.flag("block"))
                    || self.input.contacts.contains_key(&contact)
                    || t.modal.is_some();
                if self.input.hover != id {
                    self.input.hover = id.to_string();
                    self.send(t, id, "hover", e, json!({"point":p.to_array()}))
                }
                if matches!(kind, "pointerdown" | "touchstart")
                    && self.input.popup.is_empty()
                    && let Some(modal) = t.modal.map(|i| &t.nodes[i])
                    && modal.props.get("onDismiss").is_some()
                    && target.is_none_or(|n| n.id == modal.id && modal.flag("backdrop"))
                {
                    // A press on nothing, or on a dialog that declares itself
                    // the backdrop, asks to close it and reaches nothing else.
                    self.send(t, &modal.id, "dismiss", e, json!({"reason":"backdrop","point":p.to_array()}));
                    return Ok(true);
                }
                if !self.input.popup.is_empty() {
                    // A press anywhere else only closes the open list.
                    if matches!(kind, "pointerdown" | "touchstart")
                        && !target.is_some_and(|n| self.in_popup(n))
                    {
                        self.close_popup();
                        return Ok(true);
                    }
                    if let Some(n) = target {
                        self.choose_hover(n)
                    }
                }
                let mut point = json!({"point":p.to_array(),"hit":id,"button":e["button"],"world":e["world"],"surface":e["surface"],"ray":e["ray"],
                    "shift":e["shift"],"control":e["control"],"device":e["device"],"pointer":e["id"]});
                if !e["hand"].is_null() {
                    point["hand"] = e["hand"].clone();
                }
                if matches!(kind, "pointerdown" | "touchstart") {
                    // A press takes over from the keyboard: what it carried goes back.
                    self.carry_cancel(t, e);
                    if let Some(old) = self.input.contacts.remove(&contact) {
                        self.primary("");
                        self.send(t, &old.target, "cancel", e, json!({"pointer":contact}))
                    }
                    if let Some(n) = target.filter(|n| !n.disabled && n.action()) {
                        if self.input.contacts.len() >= MAX_CONTACTS {
                            return Err(format!(
                                "at most {MAX_CONTACTS} simultaneous UI contacts"
                            ));
                        }
                        if n.focusable {
                            self.focus(t, id, e)?;
                            self.place(t, e, n, p, e["shift"] == true, is_local);
                        }
                        self.input.contacts.insert(
                            contact.clone(),
                            Contact {
                                target: id.to_owned(),
                                drag: n.flag("draggable"),
                                origin: p.to_array(),
                                moved: false,
                            },
                        );
                        self.primary(&contact);
                        let range = if is_local {
                            n.range_at_local(p)
                        } else {
                            n.range_at(p)
                        };
                        if let Some(change) = range {
                            self.send(t, id, "change", e, change)
                        }
                        self.send(t, id, "pointerDown", e, point)
                    }
                } else if matches!(kind, "pointerup" | "touchend") {
                    // A lift far from the press is a drag even with no move between.
                    self.drag_move(t, e, &contact, p, id, is_local);
                    if let Some(Contact {
                        target: from,
                        drag,
                        moved,
                        ..
                    }) = self.input.contacts.remove(&contact)
                    {
                        self.primary("");
                        self.send(t, &from, "pointerUp", e, point.clone());
                        if drag && moved {
                            // A drag never also presses what it started on.
                            self.drag_release(t, e, &from, p, id, is_local)
                        } else if from == id {
                            self.press(t, id, e)?
                        }
                    }
                } else if let Some(source) = self.input.contacts.get(&contact) {
                    let id = source.target.clone();
                    self.primary(&contact);
                    if let Some(n) = t.get(&id) {
                        self.place(t, e, n, p, true, is_local);
                    }
                    let range = t.get(&id).and_then(|n| {
                        if is_local {
                            n.range_at_local(p)
                        } else {
                            n.range_at(p)
                        }
                    });
                    if let Some(change) = range {
                        self.send(t, &id, "change", e, change)
                    }
                    let hit = point["hit"].as_str().unwrap_or("").to_owned();
                    self.drag_move(t, e, &contact, p, &hit, is_local);
                    self.send(t, &id, "drag", e, point)
                }
            }
            "pointercancel" | "touchcancel" => {
                let id = Self::pointer(e)?;
                if e["device"].as_str().is_some_and(|d| d.starts_with("xr-")) {
                    self.input.ray_hit = None;
                }
                if let Some(c) = self.input.contacts.remove(&id) {
                    self.primary("");
                    self.send(t, &c.target, "cancel", e, json!({"pointer":id}));
                    self.drag_abandon(t, e, &c)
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
        self.input.ray_hit = None;
        let contacts = std::mem::take(&mut self.input.contacts);
        self.primary("");
        self.input.composing.clear();
        self.close_popup();
        self.carry_cancel(t, e);
        for (id, c) in contacts {
            self.send(t, &c.target, "cancel", e, json!({"pointer":id}));
            self.drag_abandon(t, e, &c)
        }
    }
}

fn input_modifiers(detail: &mut Value, event: &Value) {
    // Keep the platform's existing pointer "control" flag (Control or
    // Command), and expose the physical Control and Meta independently.
    for key in ["shift", "control", "ctrl", "alt", "meta"] {
        if let Some(flag) = event[key].as_bool() {
            detail[key] = json!(flag);
        }
    }
}
