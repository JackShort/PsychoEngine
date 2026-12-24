//! Tab lists, their panels and directional focus inside a marked group.
//! Selection belongs to the author. The engine moves focus, asks for the
//! change and hides the panels of the tabs that are not selected.
use super::{
    input::Router,
    tree::{Node, Tree},
    *,
};
use glam::Vec2;
use world::Piece;

const MAX_TABS: usize = 512;

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub value: Value,
    pub label: String,
}
#[derive(Clone, Debug)]
pub(crate) struct TabList {
    pub entries: Vec<Entry>,
    pub selected: Option<usize>,
}
impl TabList {
    pub fn read(element: &Piece, strings: &Fields) -> Result<Self> {
        fn collect(element: &Piece, strings: &Fields, out: &mut Vec<Entry>) {
            for child in &element.children {
                if child.tag.as_deref() == Some("tab") {
                    let label = crate::choice::caption(child, strings);
                    out.push(Entry {
                        value: child.props.get("value").cloned().unwrap_or(json!(label)),
                        label,
                    });
                } else if child.tag.as_deref() != Some("tabs") {
                    collect(child, strings, out)
                }
            }
        }
        let mut entries = vec![];
        collect(element, strings, &mut entries);
        if entries.len() > MAX_TABS {
            return Err(format!("tabs holds at most {MAX_TABS} tabs"));
        }
        let selected = element
            .props
            .get("value")
            .and_then(|v| entries.iter().position(|e| &e.value == v));
        Ok(Self { entries, selected })
    }
}
/// Props the engine adds to a tab or a tab panel from the list that owns it.
pub(crate) fn derive(
    tree: &Tree,
    tag: &str,
    props: &Value,
    scopes: &mut [(usize, usize)],
) -> Option<Value> {
    if !matches!(tag, "tab" | "tabpanel") {
        return None;
    }
    let mut out = props.clone();
    if !out.is_object() {
        out = json!({})
    }
    match tag {
        "tab" => {
            let (owner, next) = scopes.last_mut()?;
            let node = &tree.nodes[*owner];
            let list = node.tabs.as_ref()?;
            let index = *next;
            *next += 1;
            let entry = list.entries.get(index)?;
            let selected = list.selected == Some(index);
            out["value"] = entry.value.clone();
            out["tabOf"] = json!(node.id);
            out["tabPosition"] = json!(index);
            out["tabCount"] = json!(list.entries.len());
            out["selected"] = json!(selected);
            // One tab stop per list: the selected tab, or the first without one.
            if !selected && !(list.selected.is_none() && index == 0) {
                out["tabIndex"] = json!(-1)
            }
        }
        "tabpanel" => {
            let node = tree.get(props["tabs"].as_str()?)?;
            let list = node.tabs.as_ref()?;
            let index = list.entries.iter().position(|e| e.value == props["value"])?;
            out["panelOf"] = json!(node.id);
            out["panelTab"] = json!(index);
            out["panelLabel"] = json!(list.entries[index].label);
            out["panelHidden"] = json!(list.selected != Some(index));
        }
        _ => return None,
    }
    Some(out)
}
impl Tree {
    fn tabs_of<'a>(&'a self, owner: &str) -> impl Iterator<Item = &'a Node> + use<'a> {
        let owner = owner.to_owned();
        self.nodes
            .iter()
            .filter(move |n| n.attr("tabOf") == Some(owner.as_str()))
    }
    /// The tab element at an ordinal of a list, and the panel it shows.
    pub(crate) fn tab_links<'a>(
        &'a self,
        owner: &str,
        index: u64,
    ) -> (Option<&'a Node>, Option<&'a Node>) {
        (
            self.tabs_of(owner)
                .find(|n| n.props["tabPosition"] == index),
            self.nodes.iter().find(|n| {
                n.attr("panelOf") == Some(owner) && n.props["panelTab"] == index && n.visible
            }),
        )
    }
}
impl Router {
    fn tab_select(&mut self, t: &Tree, e: &Value, tab: &Node) {
        let Some(owner) = tab.attr("tabOf").and_then(|id| t.get(id)) else {
            return;
        };
        if tab.flag("selected") {
            return;
        }
        self.send(
            t,
            &owner.id,
            "change",
            e,
            json!({"value":tab.props["value"],"previous":owner.props["value"],
                "index":tab.props["tabPosition"],"tab":tab.id}),
        );
    }
    pub(crate) fn tab_press(&mut self, t: &Tree, e: &Value, n: &Node) {
        if n.props.get("tabOf").is_some() {
            self.tab_select(t, e, n)
        }
    }
    /// Arrow, D-pad and shoulder keys for tab lists. `None` leaves the key
    /// to ordinary focus traversal.
    pub(crate) fn tab_key(&mut self, t: &Tree, e: &Value, key: &str) -> Result<Option<bool>> {
        let focus = t.get(&self.input.focus);
        let shoulder = matches!(key, "TabNext" | "TabPrevious");
        let owner = if shoulder {
            // The list around the focus, else the first one on the screen.
            focus
                .and_then(|n| {
                    t.ancestors(&n.id).into_iter().find_map(|i| {
                        let a = &t.nodes[i];
                        a.attr("tabOf").or_else(|| a.attr("panelOf"))
                    })
                })
                .and_then(|id| t.get(id))
                .or_else(|| {
                    t.nodes
                        .iter()
                        .find(|n| n.tabs.is_some() && n.visible && t.in_scope(n))
                })
        } else {
            focus.and_then(|n| n.attr("tabOf")).and_then(|id| t.get(id))
        };
        let Some(owner) = owner.filter(|n| !n.disabled) else {
            return Ok(None);
        };
        let vertical = owner.attr("orientation") == Some("vertical");
        let rtl = owner.paint.text.rtl && !vertical;
        // Arrows wrap around the list. The D-pad stops at its ends so the
        // same press can leave the list for whatever lies beyond it.
        enum TabMove {
            Step { delta: isize, wrap: bool },
            First,
            Last,
        }
        let movement = match (key, vertical) {
            ("TabNext", _) => TabMove::Step {
                delta: 1,
                wrap: true,
            },
            ("TabPrevious", _) => TabMove::Step {
                delta: -1,
                wrap: true,
            },
            ("ArrowRight", false) | ("ArrowDown", true) => TabMove::Step {
                delta: 1,
                wrap: true,
            },
            ("ArrowLeft", false) | ("ArrowUp", true) => TabMove::Step {
                delta: -1,
                wrap: true,
            },
            ("DPadRight", false) | ("DPadDown", true) => TabMove::Step {
                delta: 1,
                wrap: false,
            },
            ("DPadLeft", false) | ("DPadUp", true) => TabMove::Step {
                delta: -1,
                wrap: false,
            },
            ("Home", _) => TabMove::First,
            ("End", _) => TabMove::Last,
            _ => return Ok(None),
        };
        let list = t
            .tabs_of(&owner.id)
            .filter(|n| n.visible && !n.disabled && t.in_scope(n))
            .collect::<Vec<_>>();
        if list.is_empty() {
            return Ok(None);
        }
        let next = match movement {
            TabMove::First => 0,
            TabMove::Last => list.len() - 1,
            TabMove::Step { delta, wrap } => {
                let step = if rtl && !shoulder { -delta } else { delta };
                let len = list.len() as isize;
                let current = if shoulder {
                    list.iter().position(|n| n.flag("selected"))
                } else {
                    list.iter().position(|n| n.id == self.input.focus)
                };
                let at = current.map_or(if step > 0 { -1 } else { len }, |i| i as isize);
                let mut idx = at + step;
                if wrap {
                    idx = idx.rem_euclid(len);
                } else if !(0..len).contains(&idx) {
                    return Ok(None);
                }
                idx as usize
            }
        };
        let tab = list[next];
        self.focus(t, &tab.id, e)?;
        if shoulder || owner.attr("activation") != Some("manual") {
            self.tab_select(t, e, tab)
        }
        Ok(Some(true))
    }
    /// Directional focus inside the nearest `spatial` group. Returns the
    /// node to focus, or `None` when the focus is not in such a group.
    pub(crate) fn spatial(&self, t: &Tree, key: &str) -> Option<String> {
        let direction = match key {
            "ArrowUp" | "DPadUp" => Vec2::NEG_Y,
            "ArrowDown" | "DPadDown" => Vec2::Y,
            "ArrowLeft" | "DPadLeft" => Vec2::NEG_X,
            "ArrowRight" | "DPadRight" => Vec2::X,
            _ => return None,
        };
        let from = t.get(&self.input.focus)?;
        let chain = t.ancestors(&from.id);
        let groups = chain
            .iter()
            .skip(1)
            .copied()
            .filter(|&i| t.nodes[i].flag("spatial"))
            .collect::<Vec<_>>();
        let outer = *groups.last()?;
        let origin = from.bounds.intersect(from.clip);
        let across = direction.perp().abs();
        let stops = t.stops();
        // What is out of sight counts where a box around the focus scrolls to it.
        // Elsewhere it would lie behind or beyond what the player sees.
        let near = |n: &Node| {
            n.visible || t.reveal(&n.id).is_some_and(|moves| moves.iter().all(|(i, _)| chain.contains(i)))
        };
        // Try the nearest group first, then each group that contains it.
        for group in groups {
            let mut best: Option<(f32, &Node)> = None;
            for n in stops
                .iter()
                .filter(|n| n.id != from.id && t.ancestors(&n.id).contains(&group) && near(n))
            {
                let b = if n.visible { n.bounds.intersect(n.clip) } else { n.bounds };
                let delta = b.center() - origin.center();
                let along = delta.dot(direction);
                if along < 0.5 {
                    continue;
                }
                // A control that overlaps the row or column of the origin is
                // in line with it. Anything else pays for how far aside it is.
                let lo = (origin.lo() * across)
                    .max_element()
                    .max((b.lo() * across).max_element());
                let hi = (origin.hi() * across)
                    .max_element()
                    .min((b.hi() * across).max_element());
                let aside = if hi > lo {
                    0.
                } else {
                    (delta * across).length()
                };
                let score = along + aside * 3.;
                if best.is_none_or(|(s, _)| score < s) {
                    best = Some((score, n))
                }
            }
            if let Some((_, n)) = best {
                return Some(n.id.clone());
            }
        }
        // Nothing further that way. Up and Down leave the outermost group
        // in tab order. Left and Right stay at its edge.
        if direction.y == 0. {
            return Some(from.id.clone());
        }
        let members = stops
            .iter()
            .enumerate()
            .filter(|(_, n)| t.ancestors(&n.id).contains(&outer))
            .map(|(i, _)| i);
        let beyond = if direction.y > 0. {
            members.last().and_then(|i| stops.get(i + 1))
        } else {
            members
                .min()
                .and_then(|i| i.checked_sub(1))
                .map(|i| &stops[i])
        };
        Some(beyond.map_or_else(|| from.id.clone(), |n| n.id.clone()))
    }
}
