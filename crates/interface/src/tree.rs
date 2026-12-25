//! Retained layout, paint and semantic tree. The same transforms and clip
//! rectangles feed hit testing, diagnostics, accessibility and the GPU pass.
use super::{
    css::{Cascade, Motion, Target},
    layout::{Paint, Text},
    package::Package,
    text::Paragraph,
    *,
};
pub use crate::editing::Selection;
use glam::{Affine2, Mat4, Vec2, Vec3};
use std::rc::Rc;
use taffy::prelude::*;
use world::Piece;

pub const MAX_NODES: usize = 65_536;
pub const MAX_DEPTH: usize = 128;
pub const MAX_ID_LEN: usize = 2048;
pub const MAX_TEXT_BYTES: usize = editing::MAX_BYTES;

#[derive(Clone, Copy, Default, Debug, Serialize, PartialEq)]
pub struct Box2 {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Box2 {
    pub fn from_min(a: Vec2, b: Vec2) -> Self {
        Self {
            x: a.x,
            y: a.y,
            width: (b.x - a.x).max(0.),
            height: (b.y - a.y).max(0.),
        }
    }
    pub fn lo(self) -> Vec2 {
        Vec2::new(self.x, self.y)
    }
    pub fn hi(self) -> Vec2 {
        self.lo() + self.size()
    }
    pub fn size(self) -> Vec2 {
        Vec2::new(self.width, self.height)
    }
    pub fn center(self) -> Vec2 {
        self.lo() + self.size() * 0.5
    }
    pub fn area(self) -> f32 {
        self.width * self.height
    }
    pub fn coords(self) -> [f32; 4] {
        [self.x, self.y, self.width, self.height]
    }
    pub fn scale(self, s: f32) -> Self {
        Self {
            x: self.x * s,
            y: self.y * s,
            width: self.width * s,
            height: self.height * s,
        }
    }
    pub fn contains(self, p: Vec2) -> bool {
        self.lo().cmple(p).all() && p.cmplt(self.hi()).all()
    }
    pub fn intersect(self, b: Self) -> Self {
        Self::from_min(self.lo().max(b.lo()), self.hi().min(b.hi()))
    }
    pub fn transformed(self, m: Affine2) -> Self {
        let mut lo = Vec2::splat(f32::INFINITY);
        let mut hi = -lo;
        for pt in [
            self.lo(),
            self.hi(),
            Vec2::new(self.x, self.hi().y),
            Vec2::new(self.hi().x, self.y),
        ] {
            let q = m.transform_point2(pt);
            lo = lo.min(q);
            hi = hi.max(q);
        }
        Self::from_min(lo, hi)
    }
}
#[derive(Clone, Debug, PartialEq)]
enum Measure {
    Text(String, Text),
    Rich(Vec<crate::text::Run>, Text),
    Image([u32; 2]),
}
#[derive(Clone)]
pub struct Node {
    pub id: String,
    pub tag: String,
    pub role: String,
    pub text: String,
    pub edit_value: Option<String>,
    pub(crate) field: Option<Box<editing::Field>>,
    pub(crate) select: Option<Box<crate::choice::Select>>,
    pub(crate) tabs: Option<Box<crate::tabs::TabList>>,
    pub semantic_hidden: bool,
    pub props: Rc<Value>,
    pub parent: Option<usize>,
    pub path: String,
    pub style: Rc<Fields>,
    pub paint: Rc<Paint>,
    pub focusable: bool,
    pub disabled: bool,
    pub scope: usize,
    pub visible: bool,
    pub alpha: f32,
    pub picking: bool,
    pub layer: i32,
    pub tab: i32,
    pub content: Box2,
    pub bounds: Box2,
    pub clip: Box2,
    pub local: Box2,
    pub matrix: Affine2,
    pub panel: Option<Rc<crate::panel::Panel>>,
    pub panel_clip: Box2,
    pub world_anchor: Option<[f32; 3]>,
    pub world_root: bool,
    pub(crate) layout_pos: Vec2,
    pub depth: Option<f32>,
    pub scroll: f32,
    pub scroll_limit: f32,
    /// Layout owns this node's scroll offset to keep a caret or option in view.
    pub(crate) follows: bool,
    pub paragraph: Option<Rc<Paragraph>>,
    /// Inline runs of a text element with spans or icons. Empty otherwise.
    pub(crate) rich: Vec<crate::text::Run>,
    pub handle: NodeId,
    kept: Remains,
}
/// What the next run needs to know to keep an element with all it holds.
#[derive(Clone)]
struct Remains {
    piece: Rc<Piece>,
    /// How many nodes this one and those in it are.
    size: usize,
    /// From when on nothing in it changes its style by itself.
    calm: f32,
    /// A tab or its panel is in it, which the list of the tabs decides about.
    tabs: bool,
    /// The box it was placed with.
    layout: Layout,
    /// Made in this run.
    new: bool,
    /// Lies where it did after the last run, and looks the same.
    still: bool,
}
/// What an element does something with, whatever the value.
pub(crate) const ACTS: [&str; 8] = [
    "action",
    "onPointerDown",
    "onPointerUp",
    "onDrag",
    "onPress",
    "onDrop",
    "optionOf",
    "listOf",
];
impl Node {
    pub fn flag(&self, k: &str) -> bool {
        self.props[k].as_bool().unwrap_or(false)
    }
    pub fn attr(&self, k: &str) -> Option<&str> {
        self.props[k].as_str()
    }
    pub fn hit(&self, p: Vec2) -> bool {
        if !self.visible
            || !self.picking
            || !self.bounds.contains(p)
            || !self.clip.contains(p)
            || self.matrix.matrix2.determinant().abs() <= 1e-8
        {
            return false;
        }
        let point = if let Some(surface) = &self.panel {
            let Some(local) = surface.unproject(p) else {
                return false;
            };
            if !self.panel_clip.contains(local) {
                return false;
            }
            local
        } else {
            p
        };
        self.local
            .contains(self.matrix.inverse().transform_point2(point))
    }
    /// Hit test directly in panel-local coordinates (for 3D laser-pointer ray picking).
    pub fn hit_local(&self, local: Vec2) -> bool {
        if !self.visible
            || !self.picking
            || !self.panel_clip.contains(local)
            || self.matrix.matrix2.determinant().abs() <= 1e-8
        {
            return false;
        }
        self.local
            .contains(self.matrix.inverse().transform_point2(local))
    }
    pub fn action(&self) -> bool {
        self.focusable
            || self.flag("draggable")
            || self.flag("dropTarget")
            || ACTS.iter().any(|key| self.props.get(key).is_some())
    }
    pub fn editable(&self) -> bool {
        self.field.is_some()
    }
    pub fn multiline(&self) -> bool {
        self.field.as_ref().is_some_and(|f| f.multiline)
    }
    pub fn label(&self) -> &str {
        self.attr("aria-label")
            .or_else(|| self.attr("label"))
            .unwrap_or(&self.text)
    }
}
struct Kept {
    handle: NodeId,
    measure: Option<Measure>,
    children: Vec<NodeId>,
    motion: Motion,
    styled: Option<Styled>,
}
/// The style of an element and what it was worked out from, apart from the
/// viewport: a new one drops them all. Most elements of an interface that
/// changes in every frame keep theirs. While an element has a transition or an
/// animation under way, `Motion::settled` keeps it from being used again.
struct Styled {
    cascade: Rc<Cascade>,
    inline: Value,
    place: Place,
    style: Rc<Fields>,
    paint: Rc<Paint>,
}
/// What decides about the box of an element besides its style.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    hidden: bool,
    world: bool,
    surface: bool,
    root: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Contact {
    pub target: String,
    pub drag: bool,
    /// Where the contact went down, and whether it has since travelled far
    /// enough from there to be a drag.
    #[serde(default, skip_serializing_if = "rest")]
    pub origin: [f32; 2],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
}
fn rest(v: &[f32; 2]) -> bool {
    *v == [0.; 2]
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RayHit {
    pub panel: String,
    pub local: [f32; 2],
    pub uv: [f32; 2],
    pub point: [f32; 3],
    pub distance: f32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hand: String,
}
#[derive(Default, Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Interaction {
    pub focus: String,
    pub hover: String,
    pub active: String,
    pub capture: String,
    pub drag: String,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub contacts: Map<String, Contact>,
    pub text: Fields,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub selections: Map<String, Selection>,
    pub scroll: Map<String, f32>,
    pub pointer: [f32; 2],
    pub composing: String,
    /// Horizontal position that Up and Down aim for in a wrapped field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<f32>,
    /// A wheel moved a field or list away from its caret or highlight. The
    /// next caret or highlight movement follows it again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// The select whose list is open, and the option its highlight is on.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub popup: String,
    #[serde(skip_serializing_if = "zero")]
    pub highlight: usize,
    /// Type-ahead letters and the presentation time of the last one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub typed: String,
    #[serde(skip_serializing_if = "still")]
    pub typed_at: f32,
    /// The item a keyboard or controller picked up and is carrying.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub carry: String,
    /// The drop target under the dragged or carried item.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub over: String,
    /// Active 3D laser-pointer hit on a world or diegetic UI surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ray_hit: Option<RayHit>,
}
fn zero(v: &usize) -> bool {
    *v == 0
}
fn still(v: &f32) -> bool {
    *v == 0.
}
pub struct ViewNode {
    pub visible: bool,
    pub matrix: Affine2,
    pub clip: Box2,
    pub depth: Option<f32>,
}
pub struct ViewProjection {
    pub panels: Vec<Rc<crate::panel::Panel>>,
    pub diegetic_bands: Vec<[f32; 2]>,
    pub nodes: Vec<ViewNode>,
    pub viewport: [f32; 2],
}
/// What the last run saw besides the view, for the next one to compare.
struct Seen {
    input: Interaction,
    strings: Rc<Fields>,
    /// The elements at the top, each with its place in what the view returned.
    roots: Vec<(usize, usize)>,
    /// Nothing in it has a place in the world.
    flat: bool,
}
/// The nodes of the last run that no new one has replaced yet.
#[derive(Default)]
struct Old {
    nodes: std::vec::IntoIter<Node>,
    /// How many are gone already.
    first: usize,
    /// Those that the player's input reaches, in order.
    touched: Vec<usize>,
    dropped: Vec<String>,
}
impl Old {
    fn get(&self, i: usize) -> &Node {
        &self.nodes.as_slice()[i - self.first]
    }
    fn next(&mut self) -> Option<Node> {
        self.first += 1;
        self.nodes.next()
    }
    /// Pass over all before `i`.
    fn drop_to(&mut self, i: usize) {
        while self.first < i {
            let gone = self.next().unwrap();
            self.dropped.push(gone.id);
        }
    }
    /// Whether an element is in it as `piece` says, and would become the same again.
    fn holds(&self, i: usize, piece: &Rc<Piece>, time: f32) -> bool {
        let Remains { piece: old, size, calm, tabs, .. } = &self.get(i).kept;
        Rc::ptr_eq(old, piece)
            && !tabs
            && *calm <= time
            && self.touched.get(self.touched.partition_point(|t| *t < i)).is_none_or(|t| *t >= i + size)
    }
}
impl Seen {
    /// The elements that show a difference in the input, but for what they scrolled.
    fn touched<'a>(&'a self, now: &'a Interaction) -> Vec<&'a str> {
        let last = &self.input;
        let mut out = vec![];
        let mut pair = |a: &'a String, b: &'a String| if a != b { out.extend([a.as_str(), b.as_str()]) };
        pair(&last.focus, &now.focus);
        pair(&last.hover, &now.hover);
        pair(&last.active, &now.active);
        pair(&last.carry, &now.carry);
        pair(&last.over, &now.over);
        if last.contacts != now.contacts {
            out.extend([last, now].iter().flat_map(|i| i.contacts.values()).map(|c| c.target.as_str()));
        }
        if last.composing != now.composing {
            out.push(&now.focus);
        }
        if (&last.popup, last.highlight) != (&now.popup, now.highlight) {
            out.extend([last.popup.as_str(), &now.popup]);
        }
        fn differ<'a, T: PartialEq>(a: &'a Map<String, T>, b: &'a Map<String, T>) -> impl Iterator<Item = &'a str> {
            let one = |a: &'a Map<String, T>, b: &'a Map<String, T>| {
                a.iter().filter(|(k, v)| b.get(*k) != Some(*v)).map(|(k, _)| k.as_str())
            };
            one(a, b).chain(one(b, a))
        }
        out.extend(differ(&last.text, &now.text));
        out.extend(differ(&last.selections, &now.selections));
        out
    }
}
pub struct Tree {
    pub nodes: Vec<Node>,
    pub(crate) panels: Vec<Rc<crate::panel::Panel>>,
    pub(crate) diegetic: Option<crate::panel::DiegeticSurface>,
    pub lookup: Map<String, usize>,
    pub stack: Vec<usize>,
    pub modal: Option<usize>,
    pub order: Vec<usize>,
    /// The dragged or carried element and the drop target under it, as the
    /// last resolve saw them.
    pub(crate) drag: [String; 2],
    layout: TaffyTree<Measure>,
    root: NodeId,
    retained: Map<String, Kept>,
    seen: Option<Seen>,
    pub updated: usize,
    pub viewport: Viewport,
    pub dirty: bool,
    pub time: f32,
    pub version: u64,
    #[cfg(test)]
    twin: bool,
}
impl Default for Tree {
    fn default() -> Self {
        let mut layout = TaffyTree::new();
        let root = layout.new_leaf(Style::default()).unwrap();
        Self {
            nodes: vec![],
            panels: vec![],
            diegetic: None,
            stack: vec![],
            modal: None,
            order: vec![],
            drag: Default::default(),
            lookup: Map::new(),
            layout,
            root,
            retained: Map::new(),
            seen: None,
            viewport: Viewport::default(),
            updated: 0,
            dirty: true,
            time: 0.,
            version: 0,
            #[cfg(test)]
            twin: false,
        }
    }
}
struct MountedNode {
    ix: usize,
    id: String,
    handle: NodeId,
    updated: bool,
    is_tabs: bool,
    replaced: Option<Vec<Rc<Piece>>>,
    /// Hands down what it did in the last run.
    alike: bool,
}
struct Context<'a> {
    package: &'a Package,
    input: &'a Interaction,
    strings: &'a Fields,
    time: f32,
    ancestors: Vec<Rc<Cascade>>,
    /// Open tab lists as (owner node, ordinal of its next tab).
    tablists: Vec<(usize, usize)>,
    old: Old,
}
pub(crate) fn inline(props: &Value) -> Result<Fields> {
    let Some(style) = props.get("style") else {
        return Ok(Fields::new());
    };
    if let Some(s) = style.as_str() {
        return css::declarations(s, 1);
    }
    let mut out = Fields::new();
    for (k, v) in style
        .as_object()
        .ok_or("style needs a record or declaration list")?
    {
        if v.is_null() {
            continue;
        }
        let mut key = String::new();
        for c in k.chars() {
            if c.is_ascii_uppercase() {
                key.push('-')
            }
            key.push(c.to_ascii_lowercase())
        }
        if !css::property(&key) {
            return Err(format!("unknown inline style {k}"));
        }
        out.insert(
            key,
            if let Some(s) = v.as_str() {
                s.into()
            } else if v.is_number() {
                v.to_string()
            } else {
                return Err(format!("invalid inline style {k}"));
            },
        );
    }
    Ok(out)
}
fn role(tag: &str) -> &str {
    match tag {
        "button" => "button",
        "screen" => "region",
        "text" => "text",
        "heading" => "heading",
        "input" | "textarea" => "textbox",
        "image" => "img",
        "list" => "list",
        "item" => "listitem",
        "dialog" => "dialog",
        "meter" => "meter",
        "label" => "label",
        "status" => "status",
        "slider" => "slider",
        "checkbox" => "checkbox",
        "switch" => "switch",
        "radio" => "radio",
        "select" => "combobox",
        "option" => "option",
        "listbox" => "listbox",
        "value" => "text",
        "tabs" => "tablist",
        "tab" => "tab",
        "tabpanel" => "tabpanel",
        _ => "group",
    }
}
fn failure(e: taffy::TaffyError) -> String {
    e.to_string()
}
/// The style of an element from the beginning, with the box and paint it gives.
fn work_out(
    ctx: &Context,
    view: &Viewport,
    motion: &mut Motion,
    target: &Target,
    up: Option<&Cascade>,
    props: &Value,
    place: Place,
) -> Result<(Fields, Style, Paint)> {
    let plain = css::Sheet::default();
    let sheet = if crate::opening::owns(&target.id) { &plain } else { &ctx.package.sheet };
    let mut base = sheet.resolve(target, up, &inline(props)?, view)?;
    for (k, v) in crate::choice::defaults(&target.tag) {
        base.entry((*k).into()).or_insert_with(|| (*v).into());
    }
    let style = motion.sample(sheet, base, ctx.time, view.reduced_motion)?;
    let (mut box_style, mut paint) = layout::compute(&style, view, &target.tag)?;
    if place.hidden {
        // Panels of unselected tabs keep their place in the source and
        // take none on the screen.
        box_style.display = Display::None;
        paint.visible = false;
    }
    if place.world || place.surface {
        if place.surface && (place.world || ctx.package.config.plane.is_some()) {
            return Err("use a surface in a spatial view without a billboard anchor".into());
        }
        // Treat projected labels as independent boxes with intrinsic size.
        // A flex parent must never stretch a label across the viewport.
        box_style.position = Position::Absolute;
        box_style.align_self = Some(AlignItems::Start);
        box_style.justify_self = Some(AlignItems::Start);
    } else if place.root {
        // A fragment may contribute absolutely positioned siblings of
        // the screen. Keep their intrinsic dimensions so an anchored
        // label or button does not become another full-screen layer.
        let overlay = target.tag != "screen" && box_style.position == Position::Absolute;
        box_style.position = Position::Absolute;
        if !overlay && !style.contains_key("width") {
            box_style.size.width = percent(1_f32)
        }
        if !overlay && !style.contains_key("height") {
            box_style.size.height = percent(1_f32)
        }
    }
    Ok((style, box_style, paint))
}
impl Tree {
    pub fn get(&self, id: &str) -> Option<&Node> {
        self.lookup.get(id).map(|i| &self.nodes[*i])
    }
    pub fn ancestors(&self, id: &str) -> Vec<usize> {
        let mut v = vec![];
        let mut curr = self.lookup.get(id).copied();
        while let Some(i) = curr {
            v.push(i);
            curr = self.nodes[i].parent
        }
        v
    }
    pub fn in_scope(&self, n: &Node) -> bool {
        self.modal.is_none_or(|k| n.scope == k)
    }
    pub fn target(&self, point: Vec2) -> Option<&Node> {
        for &i in self.order.iter().rev() {
            let n = &self.nodes[i];
            if !self.in_scope(n) || !n.hit(point) {
                continue;
            }
            for j in self.ancestors(&n.id) {
                let a = &self.nodes[j];
                if a.action() {
                    return Some(a);
                }
            }
            if n.flag("block")
                || n.paint.bg[3] > 0.01
                || n.paint.gradient.is_some_and(|g| g.end[3] > 0.01)
            {
                return Some(n);
            }
        }
        None
    }
    /// Resolve the topmost interactive or blocking node at `local` on a named
    /// 3D panel (`surface={...}` or diegetic headset panel).
    pub fn target_on_panel(&self, panel_id: &str, local: Vec2) -> Option<&Node> {
        for &i in self.order.iter().rev() {
            let n = &self.nodes[i];
            if !self.in_scope(n)
                || !n.panel.as_ref().is_some_and(|p| p.id == panel_id)
                || !n.hit_local(local)
            {
                continue;
            }
            for j in self.ancestors(&n.id) {
                let a = &self.nodes[j];
                if a.action() {
                    return Some(a);
                }
            }
            if n.flag("block")
                || n.paint.bg[3] > 0.01
                || n.paint.gradient.is_some_and(|g| g.end[3] > 0.01)
            {
                return Some(n);
            }
        }
        None
    }
    /// Find the topmost scrollable node under `local` on a 3D panel.
    pub fn scrollable_on_panel(&self, panel_id: &str, local: Vec2) -> Option<&Node> {
        self.order
            .iter()
            .rev()
            .map(|&i| &self.nodes[i])
            .find(|n| {
                n.paint.scrollable
                    && self.in_scope(n)
                    && n.panel.as_ref().is_some_and(|p| p.id == panel_id)
                    && n.hit_local(local)
            })
    }
    /// Find the topmost `onWheel` handler under `local` on a 3D panel.
    pub fn wheel_on_panel(&self, panel_id: &str, local: Vec2) -> Option<&Node> {
        self.order
            .iter()
            .rev()
            .map(|&i| &self.nodes[i])
            .find(|n| {
                n.props.get("onWheel").is_some()
                    && self.in_scope(n)
                    && n.panel.as_ref().is_some_and(|p| p.id == panel_id)
                    && n.hit_local(local)
            })
    }
    /// Resolve an interactive node inside a `world={[x,y,z]}` billboard subtree
    /// at root-local coordinates `local`.
    pub fn target_in_world_node(&self, root_id: &str, local: Vec2) -> Option<&Node> {
        let root_idx = *self.lookup.get(root_id)?;
        let root = &self.nodes[root_idx];
        let root_inv = root.matrix.inverse();
        for &i in self.order.iter().rev() {
            let n = &self.nodes[i];
            if !self.in_scope(n) || !n.visible || !n.picking {
                continue;
            }
            if !self.ancestors(&n.id).contains(&root_idx) {
                continue;
            }
            let rel = root_inv * n.matrix;
            if rel.matrix2.determinant().abs() <= 1e-8 {
                continue;
            }
            if !n.local.contains(rel.inverse().transform_point2(local)) {
                continue;
            }
            for j in self.ancestors(&n.id) {
                let a = &self.nodes[j];
                if a.action() {
                    return Some(a);
                }
            }
            if n.flag("block")
                || n.paint.bg[3] > 0.01
                || n.paint.gradient.is_some_and(|g| g.end[3] > 0.01)
            {
                return Some(n);
            }
        }
        None
    }
    /// Whether this tree contains any world-space (`world` / `surface`) or diegetic nodes.
    pub fn has_spatial(&self) -> bool {
        !self.panels.is_empty() || self.nodes.iter().any(|n| n.world_anchor.is_some())
    }
    /// Returns true if advancing presentation time to `next_time` can change
    /// any currently active CSS animation or transition on any node.
    pub fn has_active_motion(&self, next_time: f32) -> bool {
        let reduced = self.viewport.reduced_motion;
        if reduced {
            return false;
        }
        for n in &self.nodes {
            if !n.style.contains_key("animation") && !n.style.contains_key("transition") {
                continue;
            }
            let Some(kept) = self.retained.get(&n.id) else {
                return true;
            };
            if kept.motion.is_active(&n.style, self.time, next_time, reduced) {
                return true;
            }
        }
        false
    }
    /// Reproject panels (including curved diegetic strips) and `world={[x,y,z]}`
    /// subtrees for a specific stereo eye or multi-view camera without mutating
    /// layout or running scripts.
    pub fn reproject_for_view(&self, vp: [f32; 16], view_logical: [f32; 2]) -> ViewProjection {
        let [vw, vh] = view_logical;
        let outer = Box2 {
            x: 0.,
            y: 0.,
            width: vw,
            height: vh,
        };
        let panels: Vec<Rc<crate::panel::Panel>> = self
            .panels
            .iter()
            .map(|p| Rc::new(p.reproject(view_logical, outer, Some(vp))))
            .collect();
        let diegetic_bands = self
            .diegetic
            .as_ref()
            .map(|d| d.bands.clone())
            .unwrap_or_default();
        let diegetic_visible = !diegetic_bands.is_empty()
            && (0..diegetic_bands.len()).any(|k| panels.get(k).is_some_and(|p| p.hidden.is_none()));
        let mat = Mat4::from_cols_array(&vp);
        let mut nodes: Vec<ViewNode> = Vec::with_capacity(self.nodes.len());
        for n in &self.nodes {
            let parent_view = n.parent.map(|pi| &nodes[pi]);
            if let Some(panel) = &n.panel {
                let panel_vis = if panel.diegetic {
                    diegetic_visible
                } else {
                    panels
                        .get(panel.index)
                        .is_some_and(|p| p.hidden.is_none())
                };
                let visible = panel_vis
                    && n.paint.visible
                    && n.alpha > 0.001
                    && parent_view.is_none_or(|p| p.visible);
                let depth = panels
                    .get(panel.index)
                    .and_then(|p| p.depth);
                nodes.push(ViewNode {
                    visible,
                    matrix: n.matrix,
                    clip: outer,
                    depth,
                });
            } else if let Some(anchor) = n.world_anchor {
                let p = mat * Vec3::from_array(anchor).extend(1.);
                let projected = p.is_finite()
                    && p.w > f32::EPSILON
                    && p.z >= 0.
                    && p.z <= p.w
                    && p.x.abs() <= p.w * 1024.
                    && p.y.abs() <= p.w * 1024.;
                let ndc = if projected {
                    p.truncate() / p.w
                } else {
                    Vec3::ZERO
                };
                let depth = if n.attr("depth") != Some("always") {
                    Some(ndc.z)
                } else {
                    None
                };
                let size = n.local.size();
                let base = Vec2::new((0.5 + ndc.x * 0.5) * vw, (0.5 - ndc.y * 0.5) * vh);
                let scale = if let Some(m) = n.props["meters"].as_f64().filter(|_| projected) {
                    let dx = (mat.row(0).truncate().length() * vw * 0.5 * m as f32
                        / p.w.max(0.01))
                        / size.x.max(1.);
                    dx.clamp(0.01, 100.)
                } else {
                    1.
                };
                let tr = n.paint.transform;
                let pivot = Vec2::from_array(tr.pivot) * size;
                let mut translate = -size * 0.5;
                for (j, (v, relative)) in tr.translate.into_iter().enumerate() {
                    translate[j] += if relative { v * size[j] } else { v }
                }
                let parent_matrix =
                    Affine2::from_scale_angle_translation(Vec2::splat(scale), 0., base);
                let matrix = parent_matrix
                    * Affine2::from_scale_angle_translation(
                        Vec2::from_array(tr.scale),
                        tr.radians,
                        translate + pivot,
                    )
                    * Affine2::from_translation(-pivot);
                let bounds = n.local.transformed(matrix);
                let visible = projected
                    && n.paint.visible
                    && n.alpha > 0.001
                    && parent_view.is_none_or(|pv| pv.visible)
                    && bounds.intersect(outer).area() > 0.;
                nodes.push(ViewNode {
                    visible,
                    matrix,
                    clip: outer,
                    depth,
                });
            } else if n.world_root {
                let p_idx = n.parent.unwrap();
                let p_node = &self.nodes[p_idx];
                let pv = &nodes[p_idx];
                let parent_matrix =
                    pv.matrix * Affine2::from_translation(Vec2::new(0., -p_node.scroll));
                let size = n.local.size();
                let tr = n.paint.transform;
                let pivot = Vec2::from_array(tr.pivot) * size;
                let mut translate = n.layout_pos;
                for (j, (v, relative)) in tr.translate.into_iter().enumerate() {
                    translate[j] += if relative { v * size[j] } else { v }
                }
                let matrix = parent_matrix
                    * Affine2::from_scale_angle_translation(
                        Vec2::from_array(tr.scale),
                        tr.radians,
                        translate + pivot,
                    )
                    * Affine2::from_translation(-pivot);
                let clip = if p_node.paint.clip {
                    pv.clip.intersect(p_node.local.transformed(pv.matrix))
                } else {
                    pv.clip
                };
                let bounds = n.local.transformed(matrix);
                let visible = pv.visible
                    && n.paint.visible
                    && n.alpha > 0.001
                    && bounds.intersect(clip).area() > 0.;
                nodes.push(ViewNode {
                    visible,
                    matrix,
                    clip,
                    depth: pv.depth,
                });
            } else {
                nodes.push(ViewNode {
                    visible: n.visible,
                    matrix: n.matrix,
                    clip: n.clip,
                    depth: n.depth,
                });
            }
        }
        ViewProjection {
            panels,
            diegetic_bands,
            nodes,
            viewport: view_logical,
        }
    }
    /// What Tab stops at, in its order, and is in sight.
    pub fn tabs(&self) -> Vec<&Node> {
        self.tab_order(&self.shown(false))
    }
    /// What Tab stops at, in its order, with all that scrolling brings into sight.
    pub fn stops(&self) -> Vec<&Node> {
        let mut nodes = self.tab_order(&self.shown(true));
        nodes.retain(|n| n.visible || self.reveal(&n.id).is_some());
        nodes
    }
    fn tab_order(&self, shown: &[bool]) -> Vec<&Node> {
        let mut nodes = self
            .nodes
            .iter()
            .zip(shown)
            .filter(|(n, shown)| self.in_scope(n) && n.focusable && !n.disabled && **shown && n.tab >= 0)
            .map(|(n, _)| n)
            .collect::<Vec<_>>();
        nodes.sort_by_key(|n| if n.tab == 0 { i32::MAX } else { n.tab });
        nodes
    }
    /// The boxes that have to scroll to show a node, each with its new offset.
    /// `None` if the node stays out of sight all the same.
    pub(crate) fn reveal(&self, id: &str) -> Option<Vec<(usize, f32)>> {
        let chain = self.ancestors(id);
        let mut inner = &self.nodes[*chain.first()?];
        let mut moves = vec![];
        // Where the node lies once the boxes inside the present one have scrolled.
        let mut place = inner.local.transformed(inner.matrix);
        for &i in &chain[1..] {
            // These have a place of their own, whatever holds them.
            if inner.world_root || ["surface", "listOf"].iter().any(|key| inner.props.get(*key).is_some()) {
                break;
            }
            let n = &self.nodes[i];
            if n.paint.clip {
                if n.paint.scrollable && n.matrix.matrix2.determinant().abs() > 1e-8 {
                    let row = place.transformed(n.matrix.inverse());
                    let (above, below) = (row.y - n.content.y, row.hi().y - n.content.hi().y);
                    let by = if above < 0. || row.height > n.content.height { above } else { below.max(0.) };
                    let to = (n.scroll + by).clamp(0., n.scroll_limit);
                    if (to - n.scroll).abs() > 0.01 {
                        let step = n.matrix.transform_vector2(Vec2::new(0., n.scroll - to));
                        place.x += step.x;
                        place.y += step.y;
                        moves.push((i, to));
                    }
                }
                if place.intersect(n.local.transformed(n.matrix)).area() <= 0. {
                    return None;
                }
            }
            inner = n;
        }
        let rest = if inner.panel.is_some() { inner.panel_clip } else { inner.clip };
        (place.intersect(rest).area() > 0.).then_some(moves)
    }
    #[inline(never)]
    fn mount_self(
        &mut self,
        value: &Rc<Piece>,
        parent: Option<usize>,
        index: usize,
        ctx: &mut Context,
    ) -> Result<MountedNode> {
        if self.nodes.len() >= MAX_NODES || ctx.ancestors.len() > MAX_DEPTH {
            return Err(format!(
                "interface tree exceeds {MAX_NODES} nodes or {MAX_DEPTH} levels"
            ));
        }
        let tag = value.tag.as_deref().ok_or("view should return JSX elements")?;
        let derived = crate::tabs::derive(self, tag, &value.props, &mut ctx.tablists);
        let props = derived.map_or_else(|| value.props.clone(), Rc::new);
        let props = &props;
        let path = value.source.as_deref().unwrap_or("injected");
        let key = props["key"]
            .as_str()
            .map(str::to_string)
            .or_else(|| props["key"].as_i64().map(|n| n.to_string()))
            .unwrap_or_else(|| format!("{tag}{index}"));
        let id = props["id"].as_str().map(str::to_string).unwrap_or_else(|| {
            format!(
                "{}/{}",
                parent.map(|j| &*self.nodes[j].id).unwrap_or("root"),
                key
            )
        });
        let ix = self.nodes.len();
        if id.is_empty()
            || id.len() > MAX_ID_LEN
            || id.chars().any(char::is_control)
            // The index can be one from the last run.
            || self.lookup.insert(id.clone(), ix).is_some_and(|i| i < ix && self.nodes[i].id == id)
        {
            return Err(format!("{path} invalid or duplicate node id {id}"));
        }
        let disabled = props["disabled"] == true
            || props["aria-disabled"] == true
            || props["aria-disabled"] == "true"
            || parent.is_some_and(|i| self.nodes[i].disabled);
        let semantic_hidden = props["aria-hidden"] == true
            || props["aria-hidden"] == "true"
            || parent.is_some_and(|i| self.nodes[i].semantic_hidden);
        let target = Target {
            tag: tag.into(),
            id: id.clone(),
            class: props["class"].as_str().unwrap_or("").into(),
            focus: ctx.input.focus == id || props["active"] == true,
            hover: ctx.input.hover == id,
            active: ctx.input.active == id || ctx.input.contacts.values().any(|c| c.target == id),
            disabled,
            selected: props["selected"] == true,
            dragging: ctx.input.carry == id
                || ctx.input.contacts.values().any(|c| c.target == id && c.drag && c.moved),
            dragover: ctx.input.over == id,
        };
        let kept = self.retained.entry(id.clone()).or_insert_with(|| Kept {
            handle: self.layout.new_leaf(Style::default()).unwrap(),
            measure: None,
            children: vec![],
            motion: Motion::new(ctx.time),
            styled: None,
        });
        let handle = kept.handle;
        let mut updated = false;
        let up = ctx.ancestors.last();
        let place = Place {
            hidden: props["panelHidden"] == true,
            world: props.get("world").is_some(),
            surface: props.get("surface").is_some(),
            root: parent.is_none(),
        };
        let make = |motion: &mut Motion| {
            work_out(ctx, &self.viewport, motion, &target, up.map(|c| &**c), props, place)
                .map_err(|e| format!("{path} {id} {e}"))
        };
        // Taken out, so that an error below leaves no half of it behind.
        let last = kept.styled.take();
        let handed = last.as_ref().map(|s| s.cascade.clone());
        let same_target = last.as_ref().is_some_and(|s| {
            s.cascade.target == target
                && match (&s.cascade.up, up) {
                    (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
        });
        let styled = match last {
            Some(s)
                if same_target
                    && s.place == place
                    && s.inline == props["style"]
                    && kept.motion.settled(ctx.time) =>
            {
                #[cfg(test)]
                {
                    let (style, box_style, paint) = make(&mut kept.motion.clone())?;
                    assert_eq!(style, *s.style, "{id}");
                    assert_eq!(&box_style, self.layout.style(handle).unwrap(), "{id}");
                    assert_eq!(format!("{paint:?}"), format!("{:?}", s.paint), "{id}");
                }
                s
            }
            last => {
                let (style, box_style, paint) = make(&mut kept.motion)?;
                if self.layout.style(handle).map_err(failure)? != &box_style {
                    self.layout.set_style(handle, box_style).map_err(failure)?;
                    updated = true
                }
                let cascade = Cascade::new(target, &style, up.cloned());
                Styled {
                    // Children keep their styles when they inherit the same.
                    cascade: last
                        .map(|s| s.cascade)
                        .filter(|c| same_target && c.passed == cascade.passed)
                        .unwrap_or_else(|| Rc::new(cascade)),
                    inline: props["style"].clone(),
                    place,
                    style: Rc::new(style),
                    paint: Rc::new(paint),
                }
            }
        };
        let (style, paint) = (styled.style.clone(), styled.paint.clone());
        let cascade = styled.cascade.clone();
        let alike = handed.is_some_and(|c| Rc::ptr_eq(&c, &cascade));
        let calm = kept.motion.calm();
        kept.styled = Some(styled);
        let mut text = value.text.clone();
        if let Some(key) = props["stringKey"].as_str() {
            text = ctx.strings.get(key).cloned().unwrap_or_else(|| {
                if text.is_empty() {
                    key.to_owned()
                } else {
                    text
                }
            })
        }
        let transform = style.get("text-transform").map(String::as_str);
        let mut edit_value = None;
        let mut field = None;
        if tag == "input" || tag == "textarea" {
            let multiline = tag == "textarea";
            let value = editing::clean(
                props["value"]
                    .as_str()
                    .or_else(|| ctx.input.text.get(&id).map(String::as_str))
                    .unwrap_or(""),
                multiline,
            );
            if value.len() > editing::MAX_BYTES {
                return Err(format!(
                    "{path} {id} text input exceeds {} KiB",
                    editing::MAX_BYTES / 1024
                ));
            }
            let (display, editor) = editing::Field::build(
                &value,
                ctx.input.selections.get(&id).copied(),
                ctx.input.focus == id,
                &ctx.input.composing,
                props["placeholder"].as_str().unwrap_or_default(),
                transform,
                multiline,
            );
            text = display;
            edit_value = Some(value);
            field = Some(Box::new(editor));
        } else {
            match transform {
                Some("uppercase") => text = text.to_uppercase(),
                Some("lowercase") => text = text.to_lowercase(),
                _ => {}
            }
        }
        let mut rich = vec![];
        if let Some(list) = value.runs.as_array().filter(|_| field.is_none()) {
            let mut spans = crate::spans::Inline {
                sheet: &ctx.package.sheet,
                images: &ctx.package.images,
                strings: ctx.strings,
                view: &self.viewport,
                runs: vec![],
                plain: String::new(),
            };
            let own = crate::text::Style {
                text: paint.text.clone(),
                color: paint.color,
                icon: None,
                tint: false,
            };
            spans
                .flatten(list, &id, &style, &own, &cascade, 0)
                .map_err(|e| format!("{path} {id} {e}"))?;
            text = spans.plain;
            rich = spans.runs;
        }
        if field.is_none() && text.len() > MAX_TEXT_BYTES {
            return Err(format!("{path} {id} text exceeds {MAX_TEXT_BYTES} bytes"));
        }
        let measure = if let Some(src) = props["src"].as_str() {
            Some(Measure::Image(
                ctx.package
                    .images
                    .get(src)
                    .ok_or_else(|| format!("{path} unknown image {src}"))?
                    .size,
            ))
        } else if !rich.is_empty() {
            Some(Measure::Rich(rich.clone(), paint.text.clone()))
        } else if !text.is_empty() || field.is_some() {
            Some(Measure::Text(text.clone(), paint.text.clone()))
        } else {
            None
        };
        if measure != kept.measure {
            self.layout
                .set_node_context(handle, measure.clone())
                .map_err(failure)?;
            kept.measure = measure;
            updated = true
        }
        let tab = props["tabIndex"].as_i64().unwrap_or(0).clamp(-1, 65535) as i32;
        let role = props["role"].as_str().unwrap_or_else(|| role(tag));
        crate::widgets::check(role, props).map_err(|e| format!("{path} {id} {e}"))?;
        let focusable = !semantic_hidden
            && props["focusable"].as_bool().unwrap_or(
                matches!(
                    role,
                    "button"
                        | "textbox"
                        | "combobox"
                        | "slider"
                        | "link"
                        | "option"
                        | "checkbox"
                        | "tab"
                        | "radio"
                        | "switch"
                        | "menuitem"
                ) || props.get("tabIndex").is_some(),
            );
        let scope = if parent.is_none() || props["modal"] == true || tag == "dialog" {
            self.stack.push(ix);
            if props["modal"] == true || tag == "dialog" {
                self.modal = Some(ix)
            }
            ix
        } else {
            self.nodes[parent.unwrap()].scope
        };
        let layer = paint
            .layer
            .saturating_add(parent.map_or(0, |p| self.nodes[p].layer));
        let mut replaced = None;
        let mut select = None;
        if tag == "select" {
            let (control, kids) = crate::choice::Select::read(&id, value, ctx.input, ctx.strings)
                .map_err(|e| format!("{path} {id} {e}"))?;
            select = Some(Box::new(control));
            replaced = Some(kids);
        }
        let tabs = if tag == "tabs" {
            ctx.tablists.push((ix, 0));
            Some(Box::new(
                crate::tabs::TabList::read(value, ctx.strings)
                    .map_err(|e| format!("{path} {id} {e}"))?,
            ))
        } else {
            None
        };
        self.nodes.push(Node {
            id: id.clone(),
            tag: tag.into(),
            role: role.into(),
            text,
            edit_value,
            field,
            select,
            tabs,
            semantic_hidden,
            props: props.clone(),
            parent,
            path: path.into(),
            style,
            paint,
            focusable,
            disabled,
            scope,
            tab,
            visible: false,
            picking: false,
            alpha: 1.,
            layer,
            content: Box2::default(),
            bounds: Box2::default(),
            clip: Box2::default(),
            local: Box2::default(),
            matrix: Affine2::IDENTITY,
            panel: None,
            panel_clip: Box2::default(),
            world_anchor: None,
            world_root: false,
            layout_pos: Vec2::ZERO,
            depth: None,
            scroll: ctx.input.scroll.get(&id).copied().unwrap_or(0.),
            scroll_limit: 0.,
            follows: false,
            paragraph: None,
            rich,
            handle,
            kept: Remains {
                piece: value.clone(),
                size: 1,
                calm,
                tabs: matches!(tag, "tab" | "tabpanel"),
                layout: Layout::new(),
                new: true,
                still: false,
            },
        });
        ctx.ancestors.push(cascade);
        Ok(MountedNode {
            ix,
            id,
            handle,
            updated,
            is_tabs: tag == "tabs",
            replaced,
            alike,
        })
    }
    /// `old` is the node that had this place in the last run.
    fn mount(
        &mut self,
        value: &Rc<Piece>,
        parent: Option<usize>,
        index: usize,
        ctx: &mut Context,
        old: Option<usize>,
    ) -> Result<NodeId> {
        if let Some(i) = old.filter(|i| ctx.old.holds(*i, value, ctx.time))
            && self.nodes.len() + ctx.old.get(i).kept.size <= MAX_NODES
        {
            return Ok(self.keep(i, parent, &mut ctx.old));
        }
        let mut node = self.mount_self(value, parent, index, ctx)?;
        // Those in it can stay if they inherit the same.
        let mut inside = old.and_then(|i| {
            let (n, was) = (&self.nodes[node.ix], ctx.old.get(i));
            let alike = node.alike
                && n.id == was.id
                && (n.disabled, n.semantic_hidden, n.layer) == (was.disabled, was.semantic_hidden, was.layer);
            alike.then_some(i + 1..i + was.kept.size)
        });
        let mut children = vec![];
        let (mut calm, mut tabs) = (self.nodes[node.ix].kept.calm, self.nodes[node.ix].kept.tabs);
        for (i, child) in node.replaced.as_ref().unwrap_or(&value.children).iter().enumerate() {
            let was = inside.as_mut().filter(|r| r.start < r.end).map(|r| {
                let first = r.start;
                r.start += ctx.old.get(first).kept.size;
                first
            });
            let ix = self.nodes.len();
            children.push(self.mount(child, Some(node.ix), i, ctx, was)?);
            calm = calm.max(self.nodes[ix].kept.calm);
            tabs |= self.nodes[ix].kept.tabs;
        }
        let size = self.nodes.len() - node.ix;
        let remains = &mut self.nodes[node.ix].kept;
        (remains.size, remains.calm, remains.tabs) = (size, calm, tabs);
        ctx.ancestors.pop();
        if node.is_tabs {
            ctx.tablists.pop();
        }
        let kept = self.retained.get_mut(&node.id).unwrap();
        if kept.children != children {
            self.layout
                .set_children(node.handle, &children)
                .map_err(failure)?;
            kept.children = children;
            node.updated = true
        }
        if node.updated {
            self.updated += 1
        }
        Ok(node.handle)
    }
    /// Take over a node of the last run with all that it holds.
    fn keep(&mut self, i: usize, parent: Option<usize>, old: &mut Old) -> NodeId {
        old.drop_to(i);
        let ix = self.nodes.len();
        let scope = parent.map(|p| self.nodes[p].scope);
        for at in ix..ix + old.get(i).kept.size {
            let mut n = old.next().unwrap();
            n.parent = if at == ix { parent } else { n.parent.map(|p| p - i + ix) };
            n.scope = if n.scope >= i { n.scope - i + ix } else { scope.unwrap() };
            if n.scope == at {
                self.stack.push(at);
                if n.tag == "dialog" || n.flag("modal") {
                    self.modal = Some(at)
                }
            }
            if ix != i {
                self.lookup.insert(n.id.clone(), at);
            }
            n.kept.new = false;
            self.nodes.push(n);
        }
        self.nodes[ix].handle
    }
    /// The elements of a view as JSON, and no headset.
    pub fn resolve(
        &mut self,
        package: &mut Package,
        tree: &Value,
        input: &Interaction,
        strings: &Fields,
        view: Viewport,
        time: f32,
        matrix: Option<[f32; 16]>,
    ) -> Result<()> {
        let screens = tree.as_array().ok_or("expected a list of screens")?;
        let screens = screens.iter().map(|v| Rc::new(Piece::of(v))).collect::<Vec<_>>();
        self.resolve_with_diegetic(package, &screens, input, &Rc::new(strings.clone()), view, time, matrix, None)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_with_diegetic(
        &mut self,
        package: &mut Package,
        tree: &[Rc<Piece>],
        input: &Interaction,
        strings: &Rc<Fields>,
        view: Viewport,
        time: f32,
        matrix: Option<[f32; 16]>,
        diegetic: Option<&crate::panel::Diegetic>,
    ) -> Result<()> {
        #[cfg(test)]
        let twin = self.twin();
        let known = self.seen.is_some();
        let mut result = self.run(package, tree, input, strings, view.clone(), time, matrix, diegetic);
        if known && result.is_err() {
            // From the beginning it says what is wrong with the whole, and holds nothing old.
            result = self.run(package, tree, input, strings, view.clone(), time, matrix, diegetic);
        }
        #[cfg(test)]
        if let Some(mut twin) = twin {
            let expected = twin.run(package, tree, input, strings, view, time, matrix, diegetic);
            assert_eq!(result, expected);
            if result.is_ok() {
                self.assert_like(&twin);
            }
        }
        result
    }
    /// Work out all that is not known from the last run.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        package: &mut Package,
        tree: &[Rc<Piece>],
        input: &Interaction,
        strings: &Rc<Fields>,
        view: Viewport,
        time: f32,
        matrix: Option<[f32; 16]>,
        diegetic: Option<&crate::panel::Diegetic>,
    ) -> Result<()> {
        self.panels.clear();
        self.diegetic = None;
        self.stack.clear();
        self.order.clear();
        self.modal = None;
        self.updated = 0;
        self.time = time;
        self.drag = [
            input
                .contacts
                .values()
                .find(|c| c.drag && c.moved)
                .map_or(&input.carry, |c| &c.target)
                .clone(),
            input.over.clone(),
        ];
        view.validate()?;
        let [width, height] = view.logical();
        let safe = view.safe_area.map(|v| v / view.scale);
        let content = Size {
            width: (width - safe[1] - safe[3]).max(1.),
            height: (height - safe[0] - safe[2]).max(1.),
        };
        let mut seen = self.seen.take();
        if self.viewport != view {
            self.retained.values_mut().for_each(|kept| kept.styled = None);
            seen = None;
        }
        let nodes = std::mem::take(&mut self.nodes);
        let seen = seen.filter(|seen| Rc::ptr_eq(&seen.strings, strings));
        let mut old = Old::default();
        if let Some(seen) = &seen {
            self.nodes.reserve(nodes.len());
            old.nodes = nodes.into_iter();
            old.touched = seen.touched(input).iter().filter_map(|id| self.lookup.get(*id).copied()).collect();
            old.touched.sort_unstable();
        } else {
            self.lookup.clear();
        }
        self.viewport = view.clone();
        let mut context = Context {
            package,
            input,
            strings,
            time,
            ancestors: vec![],
            tablists: vec![],
            old,
        };
        let mut screens = vec![];
        let mut roots = vec![];
        for (idx, v) in tree.iter().enumerate().filter(|(_, v)| !v.nothing) {
            let was = seen.as_ref().and_then(|s| s.roots.iter().find(|r| r.0 == idx)).map(|r| r.1);
            roots.push((idx, self.nodes.len()));
            screens.push(self.mount(v, None, idx, &mut context, was)?);
        }
        let mut old = context.old;
        old.drop_to(old.first + old.nodes.len());
        let root_style = Style {
            size: Size {
                width: length(content.width),
                height: length(content.height),
            },
            ..Default::default()
        };
        if self.layout.style(self.root).map_err(failure)? != &root_style {
            self.layout
                .set_style(self.root, root_style)
                .map_err(failure)?
        }
        if self.layout.children(self.root).map_err(failure)? != screens {
            self.layout
                .set_children(self.root, &screens)
                .map_err(failure)?
        }
        if seen.is_none() {
            self.retained.retain(|k, v| {
                if self.lookup.contains_key(k) {
                    return true;
                }
                let _ = self.layout.remove(v.handle);
                false
            });
        }
        for id in old.dropped {
            if self.lookup.get(&id).and_then(|i| self.nodes.get(*i)).is_some_and(|n| n.id == id) {
                continue;
            }
            self.lookup.remove(&id);
            if let Some(kept) = self.retained.remove(&id) {
                let _ = self.layout.remove(kept.handle);
            }
        }
        if self.lookup.len() != self.nodes.len() {
            return Err("two elements have the same name, one of them from the last run".into());
        }
        self.layout
            .compute_layout_with_measure(
                self.root,
                Size {
                    width: length(content.width),
                    height: length(content.height),
                },
                |known, available, _, ctx, _| {
                    let cap = match available.width {
                        AvailableSpace::Definite(w) => w,
                        AvailableSpace::MinContent => 0.,
                        AvailableSpace::MaxContent => f32::INFINITY,
                    };
                    let [w, h] = match ctx {
                        Some(Measure::Text(text, style)) => {
                            package
                                .fonts
                                .paragraph(text, style, known.width.unwrap_or(cap))
                                .size
                        }
                        Some(Measure::Rich(runs, style)) => {
                            package
                                .fonts
                                .rich(runs, style, known.width.unwrap_or(cap))
                                .size
                        }
                        Some(Measure::Image([w, h])) => {
                            let ar = *w as f32 / *h as f32;
                            let w = known
                                .width
                                .or_else(|| known.height.map(|v| v * ar))
                                .unwrap_or(*w as f32)
                                .min(if cap > 0. { cap } else { f32::INFINITY });
                            [w, w / ar]
                        }
                        None => [0., 0.],
                    };
                    Size {
                        width: known.width.unwrap_or(w),
                        height: known.height.unwrap_or(h),
                    }
                },
            )
            .map_err(failure)?;
        let screen = Box2 {
            x: 0.,
            y: 0.,
            width,
            height,
        };
        if let Some(spec) = diegetic {
            let surface = spec.build_surface(Vec2::new(width, height), screen, [width, height], matrix)?;
            for strip in &surface.strips {
                self.panels.push(strip.clone());
            }
            self.diegetic = Some(surface);
        }
        let root = Affine2::from_translation(Vec2::new(safe[3], safe[0]));
        let flat = diegetic.is_none() && seen.is_some_and(|s| s.flat);
        for i in 0..self.nodes.len() {
            let (before, after) = self.nodes.split_at_mut(i);
            let n = &mut after[0];
            let parent = n.parent.map(|i| &before[i]);
            let b = self.layout.layout(n.handle).map_err(failure)?;
            let scrolled = input.scroll.get(&n.id).copied().unwrap_or(0.);
            // An open list follows its highlight, and a field its caret.
            n.kept.still = flat
                && !n.kept.new
                && !n.follows
                && n.field.is_none()
                && parent.is_none_or(|p| p.kept.still)
                && n.kept.layout == *b
                && n.scroll == scrolled.clamp(0., n.scroll_limit);
            if n.kept.still {
                self.order.push(i);
                continue;
            }
            let popup = n.props.get("listOf").is_some();
            n.kept.layout = *b;
            n.scroll = scrolled;
            (n.panel, n.panel_clip, n.world_anchor, n.world_root) = (None, Box2::default(), None, false);
            let wrapped = n.content.width;
            let size = Vec2::new(b.size.width, b.size.height);
            let pos = Vec2::new(b.location.x, b.location.y);
            n.layout_pos = pos;
            n.local = Box2::from_min(Vec2::ZERO, size);
            let mut parent_matrix = parent.map_or(root, |p| {
                p.matrix * Affine2::from_translation(Vec2::new(0., -p.scroll))
            });
            n.alpha = parent.map_or(1., |p| p.alpha) * n.paint.alpha;
            n.picking = n.paint.interactive && parent.is_none_or(|p| p.picking);
            // An open list is drawn over everything, so the overflow of the
            // containers around its select never cuts it off.
            n.clip = parent.filter(|_| !popup).map_or(screen, |p| {
                if p.paint.clip {
                    p.clip.intersect(p.bounds)
                } else {
                    p.clip
                }
            });
            let tr = n.paint.transform;
            let pivot = Vec2::from_array(tr.pivot) * size;
            let mut translate = pos;
            for (j, (v, relative)) in tr.translate.into_iter().enumerate() {
                translate[j] += if relative { v * size[j] } else { v }
            }
            let mut projected = true;
            n.depth = parent.and_then(|p| p.depth);
            let parent_authored_surface =
                parent.is_some_and(|p| p.panel.as_ref().is_some_and(|s| !s.diegetic));
            if (n.props.get("surface").is_some() || n.props.get("world").is_some())
                && parent_authored_surface
            {
                return Err(format!(
                    "{} {} nested world anchors are unavailable on a surface",
                    n.path, n.id
                ));
            }
            if n.props.get("surface").is_some() {
                let panel = Rc::new(
                    crate::panel::Panel::build(
                        &n.id,
                        self.panels.len(),
                        &n.props,
                        n.local,
                        n.clip,
                        [width, height],
                        matrix,
                    )
                    .map_err(|e| format!("{} {} {e}", n.path, n.id))?,
                );
                projected = panel.hidden.is_none();
                n.depth = panel.depth;
                n.panel_clip = n.local;
                n.panel = Some(panel.clone());
                self.panels.push(panel);
                translate -= pos;
                parent_matrix = Affine2::IDENTITY;
            } else if let Some(world) = n.props.get("world") {
                let anchor: [f32; 3] = serde_json::from_value(world.clone())
                    .map_err(|_| "world anchors need three coordinates")?;
                n.world_anchor = Some(anchor);
                n.world_root = true;
                if let Some(matrix) = matrix {
                    let vp = Mat4::from_cols_array(&matrix);
                    let p = vp * Vec3::from_array(anchor).extend(1.);
                    // Reject behind-camera anchors before the perspective
                    // divide. Their x/y may be arbitrarily far from the view
                    // when the camera crosses the anchor plane. Invisible
                    // subtrees still need a finite layout for inspection.
                    projected = p.is_finite()
                        && p.w > f32::EPSILON
                        && p.z >= 0.
                        && p.z <= p.w
                        && p.x.abs() <= p.w * 1024.
                        && p.y.abs() <= p.w * 1024.;
                    let ndc = if projected {
                        p.truncate() / p.w
                    } else {
                        Vec3::ZERO
                    };
                    if n.attr("depth") != Some("always") {
                        n.depth = Some(ndc.z)
                    } else {
                        n.depth = None
                    }
                    let base = Vec2::new((0.5 + ndc.x * 0.5) * width, (0.5 - ndc.y * 0.5) * height);
                    let scale = if let Some(m) = n.props["meters"].as_f64().filter(|_| projected) {
                        let dx = (vp.row(0).truncate().length() * width * 0.5 * m as f32
                            / p.w.max(0.01))
                            / size.x.max(1.);
                        dx.clamp(0.01, 100.)
                    } else {
                        1.
                    };
                    parent_matrix =
                        Affine2::from_scale_angle_translation(Vec2::splat(scale), 0., base);
                    translate -= pos + size * 0.5;
                } else {
                    projected = false
                }
            } else if let Some(p) = parent.filter(|p| p.panel.is_some()) {
                n.panel = p.panel.clone();
                n.panel_clip = if popup {
                    p.panel.as_ref().map_or(p.panel_clip, |s| s.extent())
                } else if p.paint.clip {
                    p.panel_clip.intersect(p.local.transformed(p.matrix))
                } else {
                    p.panel_clip
                };
            } else if parent.is_none()
                && let Some(d) = &self.diegetic
            {
                let primary = d.primary();
                projected = d.any_visible() || matrix.is_none();
                n.depth = primary.depth;
                n.panel_clip = screen;
                n.panel = Some(primary);
            } else if parent.is_some_and(|p| p.world_root) {
                n.world_root = true;
            }
            if let Some(p) = parent.filter(|_| {
                popup && n.style.get("top").is_some_and(|v| v == "100%")
                    && !n.style.contains_key("bottom")
            }) {
                // Open upwards when the list would leave its screen or
                // surface below the select and there is room above it.
                let floor = p.panel.as_ref().map_or(height, |s| s.extent().height);
                let top = p.matrix.transform_point2(Vec2::ZERO).y;
                let bottom = p.matrix.transform_point2(p.local.size()).y;
                if bottom + size.y > floor && top - size.y >= 0. {
                    translate.y -= p.local.height + size.y
                }
            }
            n.matrix = parent_matrix
                * Affine2::from_scale_angle_translation(
                    Vec2::from_array(tr.scale),
                    tr.radians,
                    translate + pivot,
                )
                * Affine2::from_translation(-pivot);
            if n.matrix.matrix2 == glam::Mat2::IDENTITY {
                let scale = self.viewport.pixel_ratio * self.viewport.scale;
                n.matrix.translation = (n.matrix.translation * scale).round() / scale;
            }
            n.bounds = if let Some(panel) = &n.panel {
                if panel.diegetic && matrix.is_none() {
                    n.local.transformed(n.matrix)
                } else if panel.diegetic
                    && let Some(d) = &self.diegetic
                    && d.strips.len() > 1
                {
                    let cx = n.matrix.transform_point2(n.local.center()).x;
                    let strip = d
                        .bands
                        .iter()
                        .position(|b| cx >= b[0] && cx <= b[1])
                        .and_then(|k| d.strips.get(k))
                        .filter(|s| s.hidden.is_none())
                        .or_else(|| d.strips.iter().find(|s| s.hidden.is_none()))
                        .unwrap_or(panel);
                    strip.bounds(n.local, n.matrix)
                } else {
                    n.clip = n
                        .clip
                        .intersect(panel.bounds(n.panel_clip, Affine2::IDENTITY));
                    panel.bounds(n.local, n.matrix)
                }
            } else {
                n.local.transformed(n.matrix)
            };
            if !n
                .bounds
                .coords()
                .iter()
                .all(|v| v.is_finite() && v.abs() <= 1e10)
            {
                return Err(format!("invalid transform for {}", n.id));
            }
            n.visible = projected
                && n.paint.visible
                && n.alpha > 0.001
                && parent.is_none_or(|p| p.visible)
                && n.bounds.intersect(n.clip).area() > 0.;
            let l = b.padding.left + b.border.left;
            let t = b.padding.top + b.border.top;
            n.content = Box2::from_min(
                Vec2::new(l, t),
                size - Vec2::new(
                    b.padding.right + b.border.right,
                    b.padding.bottom + b.border.bottom,
                ),
            );
            n.scroll_limit = (b.content_size.height - b.size.height + b.border.bottom).max(0.);
            n.scroll = n.scroll.clamp(0., n.scroll_limit);
            if popup {
                // Keyboard and controller movement keeps the highlighted
                // option inside a scrolling list.
                n.follows = true;
                let kids = self.layout.children(n.handle).map_err(failure)?;
                if let Some(kid) = n.props["highlight"]
                    .as_u64()
                    .and_then(|i| kids.get(i as usize))
                    .filter(|_| !input.pinned)
                {
                    let item = self.layout.layout(*kid).map_err(failure)?;
                    let above = item.location.y - (b.padding.top + b.border.top);
                    let below = item.location.y + item.size.height
                        - (b.size.height - b.padding.bottom - b.border.bottom);
                    if above < n.scroll {
                        n.scroll = above
                    } else if below > n.scroll {
                        n.scroll = below
                    }
                    n.scroll = n.scroll.clamp(0., n.scroll_limit);
                }
            }
            let same = n.paragraph.take().filter(|_| !n.kept.new && n.content.width == wrapped);
            if !n.rich.is_empty() {
                let rich = || package.fonts.rich(&n.rich, &n.paint.text, n.content.width);
                n.paragraph = Some(same.unwrap_or_else(rich));
            } else if !n.text.is_empty() || n.field.is_some() {
                let plain = || package.fonts.paragraph(&n.text, &n.paint.text, n.content.width);
                let paragraph = same.unwrap_or_else(plain);
                if let Some(field) = &mut n.field {
                    let follow = !input.pinned && input.focus == n.id;
                    let (scroll, limit) =
                        field.layout(&paragraph, &n.paint.text, n.content, n.scroll, follow);
                    if field.multiline {
                        n.scroll = scroll;
                        n.scroll_limit = limit;
                        n.follows = true;
                    }
                }
                n.paragraph = Some(paragraph);
            }
            self.order.push(i);
        }
        if self.modal.is_some_and(|i| !self.nodes[i].visible) {
            self.modal = self.stack.iter().rev().copied().find(|i| {
                self.nodes[*i].visible
                    && (self.nodes[*i].tag == "dialog" || self.nodes[*i].flag("modal"))
            })
        }
        self.order.sort_by_key(|i| {
            (
                self.modal == Some(self.nodes[*i].scope),
                self.nodes[*i].layer,
            )
        });
        let flat = self.diegetic.is_none() && !self.has_spatial();
        self.seen = Some(Seen { input: input.clone(), strings: strings.clone(), roots, flat });
        self.dirty = false;
        self.version = self.version.wrapping_add(1);
        Ok(())
    }
    /// The elements for a screen reader as pages and tools read them.
    pub fn semantics(&self) -> Vec<Value> {
        self.elements(&Default::default()).iter().map(|e| json!(e)).collect()
    }
    fn hit_point(&self, n: &Node) -> Option<[f32; 2]> {
        if !n.visible || n.disabled || !n.action() || !self.in_scope(n) {
            return None;
        }
        let b = n.bounds.intersect(n.clip);
        for (x, y) in [
            (0.5, 0.5),
            (0.25, 0.5),
            (0.75, 0.5),
            (0.5, 0.25),
            (0.5, 0.75),
            (0.25, 0.25),
            (0.75, 0.75),
            (0.75, 0.25),
            (0.25, 0.75),
        ] {
            let point = b.lo() + b.size() * Vec2::new(x, y);
            if self.target(point).is_some_and(|r| r.id == n.id) {
                return Some(point.to_array());
            }
        }
        None
    }
    pub fn inspect(&self, input: &Interaction, start: usize, limit: usize, hidden: bool) -> Value {
        let elements = self.elements(&Default::default());
        let read = elements
            .iter()
            .enumerate()
            .map(|(i, e)| (&*e.id, (i, e)))
            .collect::<Map<_, _>>();
        let nodes = self
            .nodes
            .iter()
            .filter(|n| n.visible || hidden)
            .collect::<Vec<_>>();
        let mut rows = vec![];
        for n in nodes.iter().skip(start).take(limit) {
            let id = &n.id;
            let reading = read.get(id.as_str());
            let picked = self.target(n.bounds.center());
            let clipped = n.clip.intersect(n.bounds);
            let overlaps = self
                .nodes
                .iter()
                .filter(|r| {
                    r.visible
                        && r.parent == n.parent
                        && r.id != *id
                        && clipped.intersect(r.bounds.intersect(r.clip)).area() > 0.
                })
                .take(12)
                .map(|r| &r.id)
                .collect::<Vec<_>>();
            let mut backdrop = None;
            for k in self.ancestors(&n.id) {
                let a = &self.nodes[k];
                if a.attr("src").is_some()
                    || a.paint.gradient.is_some()
                    || a.alpha < 0.999
                    || a.paint.bg[3] > 0. && a.paint.bg[3] < 0.999
                {
                    break;
                }
                if a.paint.bg[3] >= 0.999 {
                    backdrop = Some(a.paint.bg);
                    break;
                }
            }
            let contrast=backdrop.filter(|_|n.paint.color[3]>=0.999).map_or_else(||json!({"ratio":null,"reason":"game pixels, image, gradient or alpha blending"}),|bg|{
            let lum=|c:Color|c[..3].iter().zip([0.2126,0.7152,0.0722]).map(|(&v,k)|k*if v<=0.04045{v/12.92}else{((v+0.055)/1.055).powf(2.4)}).sum::<f32>();
            let a=lum(n.paint.color);let b=lum(bg);
            json!({"ratio":(a.max(b)+0.05)/(a.min(b)+0.05),"source":"sRGB foreground and opaque ancestor"})
        });
            let text = n.paragraph.as_ref();
            let mut row = json!({"id":id,"role":n.role,"tag":n.tag,"source":n.path,"text":n.text,"stringKey":n.props["stringKey"],
            "parent":n.parent.map(|i|&self.nodes[i].id),"command":n.props.get("action").or_else(||n.props.get("onPress")),
            "props":&*n.props,"style":*n.style,"textStyle":n.paint.text,"fontMissing":text.map(|t|&t.missing),"textSize":text.map(|t|t.size),
            "overflow":text.is_some_and(|t|t.size[0]>n.content.width+1.||t.size[1]>n.content.height+1.),
            "visible":n.visible,"alpha":n.alpha,"depth":n.depth,"focus":input.focus==*id,"focusable":n.focusable,
            "surface":n.panel.as_ref().map(|p|p.inspect(n.local,n.matrix)),
            "tabIndex":n.tab,"disabled":n.disabled,"screen":self.nodes[n.scope].id,"hit":picked.map(|v|v.id.as_str()),
            "hitPoint":self.hit_point(n),"accessibleName":reading.map(|(_,e)|&e.name),"readingIndex":reading.map(|(i,_)|i),
            "bounds":n.bounds,"physical":n.bounds.scale(self.viewport.scale*self.viewport.pixel_ratio),"clip":clipped,
            "clipped":clipped.area()+0.5<n.bounds.area(),"overlaps":overlaps,"contrast":contrast,"scroll":n.scroll,"scrollMax":n.scroll_limit});
            if let Some(field) = &n.field {
                row["value"] = json!(n.edit_value);
                row["selection"] = field.inspect(n);
            }
            if !n.rich.is_empty() {
                row["runs"] = n
                    .rich
                    .iter()
                    .map(|r| {
                        json!({"id":r.id,"text":if r.style.icon.is_some() { "" } else { r.text.as_str() },
                            "icon":r.style.icon,"color":r.style.color,"size":r.style.text.size,
                            "weight":r.style.text.weight,"family":r.style.text.family})
                    })
                    .collect();
                row["lines"] = json!(text.map(|t| t.lines.iter().map(|l| [l.width, l.height]).collect::<Vec<_>>()));
            }
            rows.push(row);
        }
        json!({"backend":"rust-taffy","viewport":self.viewport,"stack":self.stack.iter().filter(|i|self.nodes[**i].visible).map(|i|&self.nodes[*i].id).collect::<Vec<_>>(),
        "focus":input.focus,"capture":input.capture,"contacts":input.contacts,"hover":input.hover,"drag":input.drag,"rayHit":input.ray_hit,
        "diegetic":self.diegetic.as_ref().map(|d|json!({"center":d.spec.center,"orientation":d.spec.orientation,"width":d.spec.width,"height":d.spec.height,"curvatureRadius":d.radius,"segments":d.strips.len(),"depth":d.spec.depth})),
        "total":nodes.len(),"rows":rows,"start":start,
        "next":(nodes.len()>start+limit).then_some(start+limit),"tabOrder":self.stops().iter().map(|n|&n.id).collect::<Vec<_>>(),
        "readingOrder":elements.iter().map(|e|&e.id).collect::<Vec<_>>(),"changedBoxes":self.updated,"timeMs":self.time})
    }
}
/// Every run in a test is compared with one that knows nothing but the motions under way.
#[cfg(test)]
impl Tree {
    fn twin(&self) -> Option<Self> {
        let mut twin = Self { twin: true, ..Default::default() };
        for (id, kept) in &self.retained {
            let handle = twin.layout.new_leaf(Style::default()).unwrap();
            let kept = Kept { handle, measure: None, children: vec![], motion: kept.motion.clone(), styled: None };
            twin.retained.insert(id.clone(), kept);
        }
        (!self.twin).then_some(twin)
    }
    fn assert_like(&self, twin: &Self) {
        assert_eq!((&self.order, &self.stack, self.modal), (&twin.order, &twin.stack, twin.modal));
        assert_eq!((&self.lookup, &self.drag), (&twin.lookup, &twin.drag));
        assert_eq!(self.retained.keys().collect::<Vec<_>>(), twin.retained.keys().collect::<Vec<_>>());
        assert_eq!(format!("{:?} {:?}", self.panels, self.diegetic), format!("{:?} {:?}", twin.panels, twin.diegetic));
        assert_eq!(self.nodes.len(), twin.nodes.len());
        for (a, b) in self.nodes.iter().zip(&twin.nodes) {
            let facts = |n: &Node| {
                let made = format!("{:?}", (&n.id, &n.tag, &n.role, &n.text, &n.edit_value, &n.field, &n.select, &n.tabs, n.semantic_hidden, &n.props, n.parent));
                let look = format!("{:?}", (&n.path, &n.style, &n.paint, n.focusable, n.disabled, n.scope, n.visible, n.alpha, n.picking, n.layer, n.tab));
                let place = format!("{:?}", (n.content, n.bounds, n.clip, n.local, n.matrix, &n.panel, n.panel_clip, n.world_anchor, n.world_root, n.layout_pos));
                let rest = format!("{:?}", (n.depth, n.scroll, n.scroll_limit, n.follows, &n.paragraph, &n.rich, n.kept.size, n.kept.tabs));
                [made, look, place, rest]
            };
            assert_eq!(facts(a), facts(b), "{}", a.id);
        }
    }
}
