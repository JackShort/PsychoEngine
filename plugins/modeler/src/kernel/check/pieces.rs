//! Whether a jointed model can be placed. A game shows its bodies one by one
//! out of a single mesh, which has room for so many pieces.
use super::{Finding, Level, text::names};
use crate::kernel::{
    doc::Doc,
    model::{Model, Target},
};
use std::collections::{BTreeMap, BTreeSet};

/// Pieces that a placed model with joints can have: one for each material of
/// each body.
pub const PIECES: usize = 32;

pub fn findings(model: &Model, doc: &Doc) -> Option<Finding> {
    let of = model.bodies();
    let bodies = of.iter().max().map_or(0, |b| b + 1);
    if bodies < 2 {
        return None;
    }
    // Fixed parts are joined to the part that carries them, unless a clip or a
    // skeleton moves them.
    let lead = |b: usize| of.iter().position(|&x| x == b);
    let moved = |t: Target| matches!(t, Target::Part(i) if lead(of[i]) != Some(i));
    let apart = model.skeleton.is_some() || model.clips.iter().flat_map(|c| &c.tracks).any(|t| moved(t.target));
    let mut used: BTreeMap<usize, BTreeSet<Option<u32>>> = BTreeMap::new();
    // All further pieces of a part that stretches share those of the second.
    let shared = |i: usize| model.parts[i].reach.as_ref().and_then(|r| r.run).is_some_and(|r| r.piece > 1);
    for (i, p) in model.parts.iter().enumerate().filter(|(i, _)| !shared(*i)) {
        let all = used.entry(if apart { i } else { of[i] }).or_default();
        all.extend(p.solid.surfaces.iter().map(|s| s.material.or(p.material)));
    }
    let total: usize = used.values().map(|m| m.len().max(1)).sum();
    if total <= PIECES {
        return None;
    }
    // The line of the recipe with the most to give. One in a loop makes many.
    let lead = |k: usize| if apart { k } else { lead(k).unwrap_or(k) };
    let line = |i: usize| {
        let node = doc.parts.iter().find(|p| p.name == model.parts[i].name)?.node;
        doc.nodes.get(node as usize)?.line
    };
    let fixed = |i: usize| model.parts[i].joint.is_none() && model.parts[i].reach.is_none();
    let mut lines: BTreeMap<Option<u32>, Vec<(usize, usize)>> = BTreeMap::new();
    for (&k, m) in used.iter().filter(|(k, _)| apart || !fixed(lead(**k))) {
        lines.entry(line(lead(k))).or_default().push((lead(k), m.len()));
    }
    let spare = |l: &[(usize, usize)]| l.iter().map(|p| p.1.saturating_sub(1)).sum::<usize>();
    let (line, worst) = lines.into_iter().max_by_key(|(line, l)| (spare(l), std::cmp::Reverse(*line)))?;
    let at = line.map_or(String::new(), |l| format!("Line {l}: "));
    let list: Vec<&str> = worst.iter().map(|p| model.parts[p.0].name.as_str()).collect();
    let most = worst.iter().map(|p| p.1).max().unwrap_or(1);
    let sum: usize = worst.iter().map(|p| p.1).sum();
    let message = format!(
        "{at}{} {} {sum} of the model's {total} pieces, and a model with joints can only be placed with {PIECES}. Each material of each moving part is a piece. Parts that do not move share theirs.",
        names(&list),
        if list.len() == 1 { "makes" } else { "make" },
    );
    let over = total - PIECES;
    let fix = if spare(&worst) >= over && most > 1 {
        let each = most.saturating_sub(over.div_ceil(list.len())).max(1);
        format!("Paint {} with {each} instead of {most} materials{}.", if list.len() == 1 { "it" } else { "each" }, if list.len() == 1 { "" } else { " here" })
    } else {
        format!("Save {over} pieces: use fewer materials on moving parts, and drop joints that nobody will use.")
    };
    Some(Finding::new(Level::Warning, "too_many_pieces", message).fix(fix).parts(list))
}
