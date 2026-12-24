//! What the interface tells screen readers, pages and tools about its elements. It is here and not with
//! the interface, because the desktop player also reads it when it is built without one.
use serde::{Serialize, Serializer, ser::SerializeMap};
use serde_json::Value;
use std::{borrow::Cow, collections::BTreeMap as Map, sync::Arc};

/// Shared between the lists of two frames, except for what changed.
pub type Elements = Arc<Vec<Element>>;

/// An element of the interface as it is now: what it says, and where it is.
#[derive(Clone, PartialEq, Debug)]
pub struct Element {
    pub about: Arc<About<'static>>,
    /// Left, top, width and height in logical pixels of the window. What is out of sight is not cut off.
    pub bounds: [f32; 4],
    pub outside: bool,
    /// How far the content is scrolled, and how far it can be.
    pub scroll: Option<[f32; 2]>,
    /// The lines of a field that are in sight.
    pub lines: Option<Arc<Vec<Letters>>>,
}
impl std::ops::Deref for Element {
    type Target = About<'static>;
    fn deref(&self) -> &Self::Target {
        &self.about
    }
}
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct Letters {
    /// The first and last caret position.
    pub from: usize,
    pub to: usize,
    #[serde(serialize_with = "place")]
    pub bounds: [f32; 4],
    /// Where each position lies in the box, from 0 to 1.
    pub stops: Vec<f64>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub struct Chosen {
    pub anchor: usize,
    pub caret: usize,
    pub length: usize,
    pub utf16: Units,
    pub composing: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub struct Units {
    pub anchor: usize,
    pub caret: usize,
}
/// A property that can be anything in the markup, or a text that the interface found itself.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(untagged)]
pub enum Datum<'a> {
    Text(Cow<'a, str>),
    Given(Cow<'a, Value>),
}
impl<'a> Datum<'a> {
    pub fn given(v: &'a Value) -> Self {
        match v {
            Value::String(s) => Self::Text(Cow::Borrowed(s)),
            _ => Self::Given(Cow::Borrowed(v)),
        }
    }
    pub fn number(v: f64) -> Self {
        Self::Given(Cow::Owned(v.into()))
    }
    /// Null without one.
    pub fn text(v: Option<&'a str>) -> Self {
        v.map_or(Self::Given(Cow::Owned(Value::Null)), |v| Self::Text(Cow::Borrowed(v)))
    }
    pub fn as_str(&self) -> Option<&str> {
        if let Self::Text(s) = self { Some(s) } else { None }
    }
    pub fn as_f64(&self) -> Option<f64> {
        if let Self::Given(v) = self { v.as_f64() } else { None }
    }
    fn owned(self) -> Datum<'static> {
        match self {
            Self::Text(s) => Datum::Text(own(s)),
            Self::Given(v) => Datum::Given(Cow::Owned(v.into_owned())),
        }
    }
}
fn own(s: Cow<str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}
/// What an element says of itself, wherever it is. With `Eq`, two pointers to the same one are
/// equal without a look at it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct About<'a> {
    pub id: Cow<'a, str>,
    pub role: Cow<'a, str>,
    pub name: Cow<'a, str>,
    pub disabled: bool,
    pub selected: bool,
    pub checked: Option<bool>,
    pub interactive: bool,
    pub live: Option<Cow<'a, str>>,
    pub rtl: bool,
    /// This and the next one are only there for a screen reader's own adapter.
    pub focusable: Option<bool>,
    pub parent: Option<Cow<'a, str>>,
    pub modal: bool,
    pub pressed: Option<bool>,
    pub expanded: Option<bool>,
    pub description: Option<Cow<'a, str>>,
    pub xr: Option<Cow<'a, str>>,
    pub selection: Option<Chosen>,
    pub multiline: bool,
    pub level: Option<u64>,
    pub position: Option<u64>,
    pub set_size: Option<Datum<'a>>,
    /// Of something that can be dragged.
    pub grabbed: Option<bool>,
    pub drop_target: bool,
    /// While something is dragged: whether it may drop here, and whether it is over this.
    pub drop: Option<[bool; 2]>,
    pub orientation: Option<Cow<'a, str>>,
    pub owns: Option<Vec<Cow<'a, str>>>,
    /// Without a name where the tab has no panel.
    pub controls: Option<Option<Cow<'a, str>>>,
    pub labelled_by: Option<Option<Cow<'a, str>>>,
    pub min: Option<Datum<'a>>,
    pub max: Option<Datum<'a>>,
    pub step: Option<Datum<'a>>,
    pub value: Option<Datum<'a>>,
    pub value_text: Option<Datum<'a>>,
    /// A closed or open list of choices.
    pub popup: bool,
    pub active_descendant: Option<Cow<'a, str>>,
}
impl About<'_> {
    pub fn owned(self) -> About<'static> {
        About {
            id: own(self.id),
            role: own(self.role),
            name: own(self.name),
            disabled: self.disabled,
            selected: self.selected,
            checked: self.checked,
            interactive: self.interactive,
            live: self.live.map(own),
            rtl: self.rtl,
            focusable: self.focusable,
            parent: self.parent.map(own),
            modal: self.modal,
            pressed: self.pressed,
            expanded: self.expanded,
            description: self.description.map(own),
            xr: self.xr.map(own),
            selection: self.selection,
            multiline: self.multiline,
            level: self.level,
            position: self.position,
            set_size: self.set_size.map(Datum::owned),
            grabbed: self.grabbed,
            drop_target: self.drop_target,
            drop: self.drop,
            orientation: self.orientation.map(own),
            owns: self.owns.map(|ids| ids.into_iter().map(own).collect()),
            controls: self.controls.map(|id| id.map(own)),
            labelled_by: self.labelled_by.map(|id| id.map(own)),
            min: self.min.map(Datum::owned),
            max: self.max.map(Datum::owned),
            step: self.step.map(Datum::owned),
            value: self.value.map(Datum::owned),
            value_text: self.value_text.map(Datum::owned),
            popup: self.popup,
            active_descendant: self.active_descendant.map(own),
        }
    }
}
/// The row that pages, tools and tests read.
impl Serialize for Element {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let mut row = to.serialize_map(None)?;
        macro_rules! put {
            ($key:literal: $value:expr) => {
                row.serialize_entry($key, &$value)?
            };
            ($key:literal? $value:expr) => {
                if let Some(v) = &$value {
                    row.serialize_entry($key, v)?
                }
            };
            ($key:literal! $value:expr) => {
                if $value {
                    row.serialize_entry($key, &true)?
                }
            };
        }
        put!("id": self.id);
        put!("role": self.role);
        put!("name": self.name);
        put!("disabled": self.disabled);
        put!("selected": self.selected);
        put!("checked": self.checked);
        put!("interactive": self.interactive);
        put!("live": self.live);
        put!("bounds": Place(self.bounds));
        put!("rtl"! self.rtl);
        put!("focusable"? self.focusable);
        put!("parent"? self.parent);
        put!("outside"! self.outside);
        put!("scroll"? self.scroll.map(|[offset, limit]| Map::from([("offset", f64::from(offset)), ("limit", f64::from(limit))])));
        put!("lines"? self.lines.as_deref());
        put!("modal"! self.modal);
        put!("pressed"? self.pressed);
        put!("expanded"? self.expanded);
        put!("description"? self.description);
        put!("xr"? self.xr);
        put!("value"? self.value);
        put!("selection"? self.selection);
        put!("multiline"! self.multiline);
        put!("level"? self.level);
        put!("popup"? self.popup.then_some("listbox"));
        put!("valueText"? self.value_text);
        put!("position"? self.position);
        put!("setSize"? self.set_size);
        put!("draggable"! self.grabbed.is_some());
        put!("grabbed"? self.grabbed);
        put!("dropTarget"! self.drop_target);
        put!("dropEffect"? self.drop.map(|d| if d[0] { "move" } else { "none" }));
        put!("dragOver"? self.drop.map(|d| d[1]));
        put!("orientation"? self.orientation);
        put!("owns"? self.owns);
        put!("controls"? self.controls);
        put!("activeDescendant"? self.active_descendant);
        put!("labelledBy"? self.labelled_by);
        put!("min"? self.min);
        put!("max"? self.max);
        put!("step"? self.step);
        row.end()
    }
}
struct Place([f32; 4]);
impl Serialize for Place {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        place(&self.0, to)
    }
}
/// With the digits of the wider number, as everything else that reaches a page has them.
fn place<S: Serializer>(&[x, y, width, height]: &[f32; 4], to: S) -> Result<S::Ok, S::Error> {
    let mut row = to.serialize_map(Some(4))?;
    for (key, v) in [("x", x), ("y", y), ("width", width), ("height", height)] {
        row.serialize_entry(key, &f64::from(v))?;
    }
    row.end()
}
