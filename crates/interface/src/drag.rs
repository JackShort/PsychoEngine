//! Drag and drop. A pointer or touch drag starts once the contact has moved
//! past a small threshold. A keyboard or controller picks the focused item
//! up, carries it with the focus and drops it where the focus stands. Both
//! paths raise the same events, so a game handles one kind of drop.
use super::{
    input::Router,
    tree::{Node, Tree},
    *,
};
use glam::Vec2;

impl Node {
    pub(crate) fn drop_target(&self) -> bool {
        self.flag("dropTarget") || self.props.get("onDrop").is_some()
    }
    /// Whether this drop target takes what `source` carries. A target
    /// without `accepts` takes anything.
    pub(crate) fn accepts(&self, source: &Node) -> bool {
        let kind = source.attr("dragKind");
        match &self.props["accepts"] {
            Value::String(want) => kind == Some(want.as_str()),
            Value::Array(list) => list.iter().any(|v| v.as_str().is_some() && v.as_str() == kind),
            _ => true,
        }
    }
    /// A screen point as a 0..1 position inside this element.
    fn fraction(&self, p: Vec2, is_local: bool) -> Option<[f32; 2]> {
        let point = if is_local {
            p
        } else if let Some(panel) = &self.panel {
            panel.unproject(p)?
        } else {
            p
        };
        let local = self.matrix.inverse().transform_point2(point) - self.local.lo();
        let f = [local.x / self.local.width, local.y / self.local.height];
        f.iter()
            .all(|v| v.is_finite())
            .then(|| f.map(|v| v.clamp(0., 1.)))
    }
    /// Enter and Accept pick this element up when pressing it would do
    /// nothing else. Controls with their own press use the Grab key.
    fn lifts_on_press(&self) -> bool {
        !["onPress", "action", "onChange", "optionOf", "tabOf"]
            .iter()
            .any(|k| self.props.get(*k).is_some())
            && self.select.is_none()
            && !self.editable()
    }
}
impl Tree {
    /// The element being dragged or carried, for styles and semantics.
    pub(crate) fn dragged<'a>(&'a self, input: &tree::Interaction) -> Option<&'a Node> {
        let id = if input.carry.is_empty() {
            &input
                .contacts
                .values()
                .find(|c| c.drag && c.moved)?
                .target
        } else {
            &input.carry
        };
        self.get(id)
    }
    /// The nearest element at or above `at` that takes a drop from `source`.
    /// An element never receives itself.
    fn drop_at<'a>(&'a self, source: &str, at: &str) -> Option<&'a Node> {
        let from = self.get(source)?;
        let found = self
            .ancestors(at)
            .into_iter()
            .map(|i| &self.nodes[i])
            .find(|n| !n.disabled && n.visible && n.drop_target() && n.accepts(from))?;
        (found.id != source && self.in_scope(found)).then_some(found)
    }
}
fn means(e: &Value) -> &'static str {
    if let Some(dev) = e["device"].as_str()
        && dev.starts_with("xr-")
    {
        return "xr";
    }
    match e["type"].as_str().unwrap_or("") {
        "gamepad" => "gamepad",
        "key" | "keydown" => "keyboard",
        k if k.starts_with("touch") => "touch",
        _ => "pointer",
    }
}
impl Router {
    fn drag_detail(&self, t: &Tree, e: &Value, from: &str, to: Option<&Node>, p: Vec2, is_local: bool) -> Value {
        let source = t.get(from);
        let data = source.map_or(Value::Null, |n| {
            n.props.get("dragData").unwrap_or(&n.props["value"]).clone()
        });
        json!({"from":from,"to":to.map(|n| &n.id),"kind":source.and_then(|n| n.attr("dragKind")),"data":data,
            "point":p.to_array(),"fraction":to.and_then(|n| n.fraction(p, is_local)),"input":means(e),
            "pointer":e["id"],"surface":e["surface"],"world":e["world"]})
    }
    fn hover_drop(&mut self, t: &Tree, e: &Value, from: &str, over: Option<&Node>, p: Vec2, is_local: bool) {
        let id = over.map_or("", |n| n.id.as_str());
        if self.input.over == id {
            return;
        }
        let old = std::mem::replace(&mut self.input.over, id.to_owned());
        if t.get(&old).is_some() {
            self.send(t, &old, "dragleave", e, self.drag_detail(t, e, from, None, p, is_local))
        }
        if let Some(n) = over {
            self.send(t, &n.id, "dragenter", e, self.drag_detail(t, e, from, Some(n), p, is_local))
        }
    }
    /// A contact on a draggable moved or lifted at `p`. Starts the drag once
    /// it has travelled far enough and tracks what lies under it.
    pub(crate) fn drag_move(&mut self, t: &Tree, e: &Value, contact: &str, p: Vec2, hit: &str, is_local: bool) {
        let Some(c) = self.input.contacts.get_mut(contact).filter(|c| c.drag) else {
            return;
        };
        let from = c.target.clone();
        if !c.moved {
            // A finger wanders more than a mouse before it means to drag.
            let slop = if means(e) == "touch" { 10. } else { 4. };
            if Vec2::from(c.origin).distance(p) < slop {
                return;
            }
            c.moved = true;
            if !self.input.carry.is_empty() {
                // A pointer drag replaces a carried item.
                let carried = std::mem::take(&mut self.input.carry);
                self.send(t, &carried, "dragend", e, json!({"from":carried,"dropped":false,"input":means(e)}));
            }
            self.send(t, &from, "dragstart", e, self.drag_detail(t, e, &from, None, p, is_local));
        }
        self.hover_drop(t, e, &from, t.drop_at(&from, hit), p, is_local)
    }
    /// The contact that dragged `from` lifted over `hit`.
    pub(crate) fn drag_release(&mut self, t: &Tree, e: &Value, from: &str, p: Vec2, hit: &str, is_local: bool) {
        let dest = t.drop_at(from, hit);
        self.finish(t, e, from, dest, p, is_local)
    }
    fn finish(&mut self, t: &Tree, e: &Value, from: &str, dest: Option<&Node>, p: Vec2, is_local: bool) {
        self.input.over.clear();
        let detail = self.drag_detail(t, e, from, dest, p, is_local);
        if let Some(n) = dest {
            self.send(t, &n.id, "drop", e, detail)
        } else {
            self.send(t, from, "cancel", e, detail)
        }
        self.send(
            t,
            from,
            "dragend",
            e,
            json!({"from":from,"to":dest.map(|n| &n.id),"dropped":dest.is_some(),"input":means(e)}),
        )
    }
    /// A contact was cancelled. If it was dragging, the drag ends undropped.
    pub(crate) fn drag_abandon(&mut self, t: &Tree, e: &Value, c: &tree::Contact) {
        if c.drag && c.moved {
            self.input.over.clear();
            self.send(
                t,
                &c.target,
                "dragend",
                e,
                json!({"from":c.target,"dropped":false,"input":"pointer"}),
            )
        }
    }
    /// Puts down a carried item without dropping it.
    pub(crate) fn carry_cancel(&mut self, t: &Tree, e: &Value) {
        if self.input.carry.is_empty() {
            return;
        }
        let from = std::mem::take(&mut self.input.carry);
        self.input.over.clear();
        self.primary("");
        if t.get(&from).is_some() {
            self.send(t, &from, "dragend", e, json!({"from":from,"dropped":false,"input":means(e)}))
        }
    }
    /// Focus moved while an item is carried: the drop candidate follows it.
    pub(crate) fn carry_focus(&mut self, t: &Tree, e: &Value) {
        if self.input.carry.is_empty() {
            return;
        }
        let from = self.input.carry.clone();
        let over = t.drop_at(&from, &self.input.focus);
        let p = t
            .get(&self.input.focus)
            .map_or(Vec2::ZERO, |n| n.bounds.intersect(n.clip).center());
        self.hover_drop(t, e, &from, over, p, false)
    }
    /// Keys that pick up, drop and cancel. `None` leaves the key alone, so
    /// focus moves as usual while an item is carried.
    pub(crate) fn carry_key(&mut self, t: &Tree, e: &Value, key: &str) -> Option<bool> {
        let accept = matches!(key, "Enter" | "Space" | " " | "Accept");
        let grab = key == "Grab" || (accept && key != "Accept" && e["shift"] == true);
        if !self.input.carry.is_empty() {
            match key {
                "Escape" | "Back" => self.carry_cancel(t, e),
                _ if accept || grab => {
                    let from = self.input.carry.clone();
                    let focus = self.input.focus.clone();
                    let dest = t.drop_at(&from, &focus);
                    if dest.is_some() {
                        let p = t
                            .get(&focus)
                            .map_or(Vec2::ZERO, |n| n.bounds.intersect(n.clip).center());
                        self.input.carry.clear();
                        self.primary("");
                        self.finish(t, e, &from, dest, p, false)
                    } else if focus == from {
                        // Pressing the item where it came from puts it back.
                        self.carry_cancel(t, e)
                    }
                    // Anywhere else nothing takes it. It stays in hand.
                }
                _ => return None,
            }
            return Some(true);
        }
        let n = t.get(&self.input.focus)?;
        if !n.flag("draggable") || n.disabled || !(grab || accept && n.lifts_on_press()) {
            return None;
        }
        let from = n.id.clone();
        let contacts = std::mem::take(&mut self.input.contacts);
        for (id, c) in contacts {
            self.send(t, &c.target, "cancel", e, json!({"pointer":id}))
        }
        self.input.carry = from.clone();
        self.primary("");
        let p = n.bounds.intersect(n.clip).center();
        self.send(t, &from, "dragstart", e, self.drag_detail(t, e, &from, None, p, false));
        Some(true)
    }
    pub(crate) fn drag_reconcile(&mut self, tree: &Tree) {
        let alive = |id: &str| {
            tree.get(id)
                .is_some_and(|n| n.visible && !n.disabled && tree.in_scope(n))
        };
        if !self.input.carry.is_empty()
            && !(alive(&self.input.carry) && tree.get(&self.input.carry).unwrap().flag("draggable"))
        {
            self.input.carry.clear()
        }
        if !self.input.over.is_empty()
            && !(alive(&self.input.over) && tree.dragged(&self.input).is_some())
        {
            self.input.over.clear()
        }
    }
}
