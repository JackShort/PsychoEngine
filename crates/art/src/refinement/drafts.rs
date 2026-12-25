//! Forests of clusters that a cook keeps for the next one. Building them
//! takes most of a cook, and each depends on its own model alone.
use super::builder::Draft;
use super::*;
use crate::visual::Imported;
use crate::work::{Reader, Writer};

/// The code that makes a forest. A change to it makes them all anew.
const RECIPE: &str = concat!(include_str!("builder.rs"), include_str!("outer.rs"), include_str!("../refinement.rs"), include_str!("../../Cargo.toml"), env!("CARGO_PKG_VERSION"));

/// Names all that the forests of a model are made from.
pub(super) fn key(data: &Imported, parts: impl Iterator<Item = (usize, [u32; 2], Settings)>) -> String {
    static CODE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| world::digest(RECIPE.as_bytes()));
    let source = if data.model.detail.is_some() { &data.detail } else { &data.stream };
    let mut text = format!("clusters {} {} {}", *CODE, world::digest(bytemuck::cast_slice(&source.vertices)), world::digest(bytemuck::cast_slice(&source.indices)));
    for (coarse, range, settings) in parts {
        text += &format!("\n{coarse} {range:?} {settings:?}");
    }
    world::digest(text.as_bytes())
}

pub(super) fn write(drafts: &[Option<Draft>]) -> Vec<u8> {
    let mut w = Writer::default();
    w.number(drafts.len() as u64);
    for draft in drafts {
        w.number(draft.is_some() as u64);
        let Some(Draft { group, indices, apex, closed }) = draft else { continue };
        // Pages, support and materials come later. A new field has to be
        // written here as well.
        let Group { slot, piece, materials, roots, pixels, nodes, support, apex: placed, bones } = group;
        debug_assert!(materials.is_empty() && support.is_empty() && placed.is_empty());
        for v in [*slot, *piece, *roots] {
            w.number(v.into());
        }
        w.floats(&[*pixels]);
        w.number(nodes.len() as u64);
        for Node { min, max, error, geometry, children } in nodes {
            w.floats(min);
            w.floats(max);
            w.floats(&[*error]);
            geometry.iter().chain(children).for_each(|&v| w.number(v.into()));
        }
        w.number(bones.len() as u64);
        for row in bones {
            w.number(row.len() as u64);
            for Bone(joint, min, max) in row {
                w.number((*joint).into());
                w.floats(min);
                w.floats(max);
            }
        }
        w.number(indices.len() as u64);
        indices.iter().for_each(|ids| w.run(ids));
        w.number(apex.len() as u64);
        for ((ids, error), &closed) in apex.iter().zip(closed) {
            w.run(ids);
            w.floats(&[*error]);
            w.number(closed.into());
        }
    }
    w.0
}

/// The forests of a model with this many pieces and source vertices.
pub(super) fn read(bytes: &[u8], pieces: usize, vertices: usize) -> Option<Vec<Option<Draft>>> {
    fn list<T>(r: &mut Reader, mut one: impl FnMut(&mut Reader) -> Option<T>) -> Option<Vec<T>> {
        (0..r.count()?).map(|_| one(r)).collect()
    }
    fn short(r: &mut Reader) -> Option<u32> {
        r.number()?.try_into().ok()
    }
    let mut r = Reader(bytes);
    let out = list(&mut r, |r| {
        if r.number()? == 0 {
            return Some(None);
        }
        let group = Group {
            slot: short(r)?,
            piece: short(r)?,
            roots: short(r)?,
            pixels: r.floats::<1>()?[0],
            nodes: list(r, |r| {
                let (min, max, [error]) = (r.floats()?, r.floats()?, r.floats()?);
                Some(Node { min, max, error, geometry: [short(r)?, short(r)?, short(r)?], children: [short(r)?, short(r)?] })
            })?,
            bones: list(r, |r| list(r, |r| Some(Bone(r.number()?.try_into().ok()?, r.floats()?, r.floats()?))))?,
            ..Default::default()
        };
        let indices = list(r, |r| r.run(vertices))?;
        let (apex, closed) = list(r, |r| Some(((r.run(vertices)?, r.floats::<1>()?[0]), short(r)?)))?.into_iter().unzip();
        let nodes = group.nodes.len();
        let whole = indices.len() == nodes
            && group.roots as usize <= nodes
            && group.nodes.iter().all(|n| n.children[0] as usize + n.children[1] as usize <= nodes);
        whole.then_some(Some(Draft { group, indices, apex, closed }))
    })?;
    (out.len() == pieces && r.0.is_empty()).then_some(out)
}
