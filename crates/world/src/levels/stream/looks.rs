//! What the cells of a world can draw: every distinct mesh, set of materials and clip
//! their visuals name, and how many copies of each mesh can be live at once.
//! The cooker packs each mesh once and the player reserves room for the
//! copies. Both are pure functions of the catalogue.
use super::live::MAX_VISITORS;
use super::*;
use crate::{Components, Light, Visual};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Looks {
    /// One bare part for every distinct mesh, set of materials and clip.
    pub visuals: Vec<Visual>,
    /// By `Visual::geometry_key`, the most copies that can be live together.
    pub places: Map<String, u32>,
}
#[derive(Clone, Copy, Default)]
struct Count {
    still: u64,
    mobile: u64,
}

/// Cells that can be live around every focus, at most `maxLive`. A live cell
/// lies within `release` of a focus somewhere in its own cell.
fn live_cells(w: &World) -> usize {
    let size = f64::from(w.size());
    let release = w.stream.release(w.size());
    let reach = (release / size).ceil() as i64 + 1;
    let gap = |d: i64| ((d.abs() - 1).max(0) as f64 * size).powi(2);
    let mut around = 0usize;
    for y in -reach..=reach {
        for z in -reach..=reach {
            around += (-reach..=reach).filter(|&x| gap(x) + gap(y) + gap(z) <= release * release).count();
        }
    }
    let shown = if w.sequences.is_empty() { 0 } else { crate::arcade::MAX_PLACES };
    around.saturating_mul(1 + w.stream.focus.len() + shown).min(w.stream.budget.max_live as usize)
}

/// The most copies of a stamp that can be live together.
fn stamped(w: &World, s: &Stamp) -> u64 {
    s.cells.as_ref().map_or(w.count(), Extent::volume).min(live_cells(w) as u64) * u64::from(s.count)
}

impl Looks {
    pub fn new(w: &World) -> Self {
        let p = &w.project;
        let limit = live_cells(w);
        let mut seen = Map::<(String, Option<String>, Map<String, String>, Option<String>), Visual>::new();
        let mut most = Map::<String, u64>::new();
        let mut count = |c: &Components, mobile: bool, into: &mut Map<String, Count>| {
            let mut own = Map::<String, u64>::new();
            if let Some(v) = &c.visual {
                v.drawable(&mut |part| {
                    let key = part.geometry_key();
                    let n = into.entry(key.clone()).or_default();
                    n.still += 1;
                    n.mobile += u64::from(mobile);
                    *own.entry(key.clone()).or_default() += 1;
                    seen.entry((key, part.material.clone(), part.materials.clone(), part.clip.clone())).or_insert_with(|| bare(part));
                });
            }
            for (key, n) in own {
                let best = most.entry(key).or_default();
                *best = (*best).max(n);
            }
        };
        let mut places = Map::<String, u64>::new();
        let mut cells = Map::<String, Vec<u64>>::new();
        let mut movers = Map::<String, u64>::new();
        for roots in w.authored_cells() {
            let mut here = Map::<String, Count>::new();
            for tree in roots {
                let mobile = super::world::mobile(&p.scene.entities[tree[0]].components);
                for &i in tree {
                    count(&p.scene.entities[i].components, mobile, &mut here);
                }
            }
            for (key, n) in here {
                *movers.entry(key.clone()).or_default() += n.mobile;
                cells.entry(key).or_default().push(n.still);
            }
        }
        for (key, mut list) in cells {
            list.sort_unstable_by(|a, b| b.cmp(a));
            // An actor away from its home cell is drawn beside a full live set.
            let away = movers.get(&key).copied().unwrap_or(0).min(MAX_VISITORS as u64);
            *places.entry(key).or_default() += list.iter().take(limit).sum::<u64>() + away;
        }
        for s in &w.stream.stamps {
            let nodes = nodes(p, &s.prefab);
            let Some(root) = nodes.first() else { continue };
            let mobile = super::world::mobile(root);
            let mut one = Map::new();
            for c in &nodes {
                count(c, mobile, &mut one);
            }
            let copies = stamped(w, s);
            for (key, n) in one {
                *places.entry(key).or_default() += n.still * copies + (n.mobile * copies).min(MAX_VISITORS as u64);
            }
        }
        // No live set holds more entities than its budget and its visitors.
        let entities = u64::from(w.stream.budget.max_entities) + MAX_VISITORS as u64;
        Self {
            visuals: seen.into_values().collect(),
            places: places
                .into_iter()
                .map(|(key, n)| {
                    let n = n.min(most.get(&key).copied().unwrap_or(1) * entities);
                    (key, n.min(u64::from(u32::MAX)) as u32)
                })
                .collect(),
        }
    }
}

/// Everything one stamped prefab places, its root first.
fn nodes(p: &Project, prefab: &str) -> Vec<Components> {
    if p.scene.is_tree_prefab(prefab) {
        return p.scene.expand_prefab(prefab).unwrap_or_default().into_iter().map(|n| n.components).collect();
    }
    p.scene.prefabs.get(prefab).cloned().into_iter().collect()
}

/// The lamps that cells hold, each with the most copies that can be live together.
/// The scene that the renderer opens with has only the shared ones.
pub fn cell_lights(w: &World) -> Vec<(Light, u64)> {
    let p = &w.project;
    let authored = w.authored_cells().flatten().flatten().map(|&i| &p.scene.entities[i].components);
    let mut out = authored.filter_map(|c| Some((c.light.clone()?, 1))).collect::<Vec<_>>();
    for s in &w.stream.stamps {
        let copies = stamped(w, s);
        out.extend(nodes(p, &s.prefab).into_iter().filter_map(|c| Some((c.light?, copies))));
    }
    out
}

/// The visuals that a streamed world's stamps place, with their prefab. No
/// entity in the project holds them.
pub fn stamped_visuals(p: &Project) -> Vec<(&str, Visual)> {
    let stamps = config(p).and_then(|c| c.cells.as_ref()?.stream.as_ref()).map_or(&[][..], |s| &s.stamps);
    let prefabs = stamps.iter().map(|s| s.prefab.as_str()).collect::<Set<_>>();
    let visuals = |k: &str| nodes(p, k).into_iter().filter_map(|c| c.visual).collect::<Vec<_>>();
    prefabs.into_iter().flat_map(|k| visuals(k).into_iter().map(move |v| (k, v))).collect()
}

/// The mesh, material and clip of one part, without its placement.
fn bare(v: &Visual) -> Visual {
    Visual {
        translation: [0.; 3],
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
        opacity: 1.,
        visible: true,
        render_target: None,
        parts: vec![],
        ..v.clone()
    }
}
