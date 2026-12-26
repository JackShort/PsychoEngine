//! Turn a document into a model, rebuilding only what changed. Owner: assembly.
//!
//! A node's hash covers its operation and the hashes of what it reads, never
//! its index or line, so moving code around in a recipe rebuilds nothing. Only
//! nodes that a part needs are built. Those that do not depend on each other
//! are built at the same time, and results are always taken in node order, so
//! threads cannot change the outcome.
mod build;
mod clips;
mod cuts;
mod follows;
mod hash;
mod inherit;
mod parts;
mod reaches;
mod rig;
mod store;

pub use store::Cache;

use crate::kernel::{
    check::{Finding, Level},
    doc::{self, Anchor, Doc, Op, Ref},
    fault::{Fault, Result, nearest},
    model::Model,
    place::Shape,
};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use store::{Item, Remark};

pub const MAX_NODES: usize = 50_000;
pub const MAX_PARTS: usize = 4_096;

type Hash = [u8; 32];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Nodes that some part needs.
    pub nodes: usize,
    /// Operations that actually ran.
    pub built: usize,
    /// Answered from the cache or by an equal node.
    pub reused: usize,
}

pub fn evaluate(doc: &Doc, cache: &mut Cache) -> Result<(Model, Stats)> {
    outline(doc)?;
    let plan = Plan::new(doc);
    paints(doc, &plan)?;
    cache.begin();
    let mut shapes = Shapes { hashes: hash::nodes(doc), ready: HashMap::new() };
    cache.heed(&shapes.hashes);
    let built = shapes.build(doc, &plan, cache);
    let made = built.and_then(|built| {
        let mut skeleton = doc.rig.as_ref().map(|r| rig::skeleton(r, doc)).transpose()?;
        let mut parts = parts::resolve(doc, &shapes, cache)?;
        follows::settle(doc, &mut parts)?;
        let mut clips = clips::resolve(doc, &parts, skeleton.as_ref())?;
        let nodes = plan.owner.iter().flatten().count();
        let stats = Stats { nodes, built, reused: nodes - built };
        if let (Some(r), Some(s)) = (&doc.rig, &mut skeleton) {
            rig::bind(r, s, &mut parts, cache);
        }
        reaches::settle(doc, &mut parts, &mut clips, skeleton.as_ref())?;
        let mut model = Model { parts, materials: doc.materials.clone(), clips, skeleton, finish: None, eyes: None };
        crate::kernel::eye::check(&model)?;
        crate::kernel::eye::hold(&mut model);
        Ok((model, stats))
    });
    // Work done before a fault is kept, so the corrected recipe builds quickly.
    cache.trim();
    made
}

/// Shapes that ran into themselves in an evaluated document. Pass the cache
/// that [`evaluate`] used.
pub fn notes(doc: &Doc, cache: &Cache) -> Vec<Finding> {
    let note = |(part, line, remark, op): (&str, String, &Remark, &Op)| {
        let (code, how, fix) = match (remark, op) {
            (Remark::Joined(how), _) => {
                ("shape_joined", how.clone(), "Leave it if that is meant. Otherwise move the two stretches apart.")
            }
            (Remark::Rounded(off), Op::Shell { wall, .. }) => (
                "shell_rounded",
                format!(
                    "the faces do not meet when each one moves inward by {wall} m, so the inside keeps that distance from all of them at once. The wall is even to {:.1}% of its thickness.",
                    (off / wall * 1000.).ceil() / 10.
                ),
                "Leave it if the inside is not seen up close. Hollow the shape before adding the detail for flat inner faces.",
            ),
            _ => return None,
        };
        let mut note = Finding::new(Level::Note, code, format!("{line}In `{part}`: {how}"));
        note.fix = fix.into();
        note.parts = vec![part.to_owned()];
        Some(note)
    };
    remarks(doc, cache).into_iter().filter_map(note).collect()
}
/// How wide each bevel became that `fit` made narrower than asked. The recipe
/// allowed it, so this is a measurement and not a finding.
pub fn narrowed(doc: &Doc, cache: &Cache) -> Vec<String> {
    let tell = |(part, line, remark, op): (&str, String, &Remark, &Op)| match (remark, op) {
        (Remark::Narrowed(used), Op::Bevel { width, .. }) => Some(format!("{line}`{part}` {used} m instead of {width} m")),
        _ => None,
    };
    remarks(doc, cache).into_iter().filter_map(tell).collect()
}
/// A region that was painted: its line, its part, and the triangles before and
/// after.
#[derive(Clone, Debug, PartialEq)]
pub struct Painted {
    pub line: String,
    pub part: String,
    pub triangles: [usize; 2],
}
/// Every painted region of the document, the costliest first.
pub fn painted(doc: &Doc, cache: &Cache) -> Vec<Painted> {
    let tell = |(part, line, remark, _): (&str, String, &Remark, &Op)| match remark {
        Remark::Parted(triangles) => Some(Painted { line, part: part.into(), triangles: *triangles }),
        _ => None,
    };
    let mut all: Vec<Painted> = remarks(doc, cache).into_iter().filter_map(tell).collect();
    all.sort_by_key(|p| std::cmp::Reverse(p.triangles[1].saturating_sub(p.triangles[0])));
    all
}
/// The shape whose region a node painted, if it is such a node. The recipe's
/// `paint` with a region cuts it out, paints what it cut and joins the two.
fn repainted(doc: &Doc, node: usize) -> Option<Ref> {
    let op = |r: Ref| &doc.nodes[r as usize].op;
    let Op::Union { items } = op(node as Ref) else { return None };
    let [rest, patch] = items[..] else { return None };
    let (Op::Cut { from, tools, .. }, Op::Paint { of, .. }) = (op(rest), op(patch)) else { return None };
    let Op::Intersect { items } = op(*of) else { return None };
    (tools.len() == 1 && items[..] == [*from, tools[0]]).then_some(*from)
}
/// Every remark on the document with its part and line.
fn remarks<'a>(doc: &'a Doc, cache: &'a Cache) -> Vec<(&'a str, String, &'a Remark, &'a Op)> {
    let (plan, hashes) = (Plan::new(doc), hash::nodes(doc));
    let mut out = vec![];
    for (i, node) in doc.nodes.iter().enumerate() {
        let (Some(part), Some(remark)) = (plan.owner[i], cache.remarks(&hashes[i])) else { continue };
        let line = node.line.map_or(String::new(), |l| format!("Line {l}: "));
        out.push((doc.parts[part].name.as_str(), line, remark, &node.op));
    }
    out
}

/// Mistakes in the document's structure, before any geometry.
fn outline(doc: &Doc) -> Result<()> {
    if doc.version > doc::VERSION {
        return Err(Fault::new("document_version", format!("This document is version {}. This engine reads up to {}.", doc.version, doc::VERSION))
            .fix("Run the recipe again, or update the engine."));
    }
    if doc.nodes.len() > MAX_NODES || doc.parts.len() > MAX_PARTS {
        return Err(Fault::new(
            "document_size",
            format!("{} operations and {} parts are over the limits of {MAX_NODES} and {MAX_PARTS}.", doc.nodes.len(), doc.parts.len()),
        )
        .fix("Use `Array` layouts for repeated shapes, and fewer separate parts."));
    }
    if doc.parts.is_empty() {
        return Err(Fault::new("no_parts", "The recipe made no parts, so there is no model.").fix("part(\"body\", box(1, 1, 1))"));
    }
    for (i, node) in doc.nodes.iter().enumerate() {
        if let Some(r) = node.op.inputs().into_iter().find(|&r| r as usize >= i) {
            return Err(Fault::new("bad_reference", format!("Operation {i} reads operation {r}, which does not come before it."))
                .line(node.line));
        }
    }
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, p) in doc.parts.iter().enumerate() {
        if p.name.is_empty() {
            return Err(Fault::new("part_name", format!("Part {} has no name.", i + 1)).fix("part(\"body\", shape)").line(line(doc, p.node)));
        }
        if seen.insert(&p.name, i).is_some() {
            return Err(Fault::new("duplicate_part", format!("Two parts are called `{}`. Names must be unique.", p.name))
                .fix(format!("`{}_2`", p.name))
                .part(&p.name)
                .line(line(doc, p.node)));
        }
        if let Some(r) = reads(p).into_iter().find(|&r| r as usize >= doc.nodes.len()) {
            return Err(Fault::new("bad_reference", format!("Part `{}` uses operation {r}, but there are only {}.", p.name, doc.nodes.len()))
                .part(&p.name));
        }
    }
    Ok(())
}
fn line(doc: &Doc, node: Ref) -> Option<u32> {
    doc.nodes.get(node as usize).and_then(|n| n.line)
}
/// Every node a part looks at, its own shape first.
fn reads(p: &doc::Part) -> Vec<Ref> {
    let anchors = p.sockets.iter().map(|s| &s.anchor).chain(p.decals.iter().map(|d| &d.anchor)).chain(p.joint.iter().map(|j| &j.pivot)).chain(p.reach.iter().flat_map(|r| [&r.from, &r.to]));
    let coats = p.coats.iter().flat_map(crate::kernel::coat::Coat::shapes);
    [p.node].into_iter().chain(coats).chain(p.colliders.iter().filter_map(|c| c.node)).chain(anchors.flat_map(Anchor::refs)).collect()
}

/// The part to blame for each node: the first one made from it, or else the
/// first one that only measures from it. Unneeded nodes have none.
struct Plan {
    owner: Vec<Option<usize>>,
}
impl Plan {
    fn new(doc: &Doc) -> Self {
        let mut owner: Vec<Option<usize>> = vec![None; doc.nodes.len()];
        for all in [false, true] {
            let mut found = owner.clone();
            let mut claim = |r: Ref, part: usize| {
                let r = r as usize;
                if owner[r].is_none() {
                    found[r] = Some(found[r].map_or(part, |p: usize| p.min(part)));
                }
                found[r]
            };
            let mut part_of = vec![None; doc.nodes.len()];
            for (i, p) in doc.parts.iter().enumerate() {
                for r in if all { reads(p) } else { vec![p.node] } {
                    part_of[r as usize] = claim(r, i);
                }
            }
            for i in (0..doc.nodes.len()).rev() {
                let Some(part) = part_of[i] else { continue };
                let inputs = match &doc.nodes[i].op {
                    Op::Place { of, .. } | Op::Reach { of, .. } if !all => vec![*of],
                    op => op.inputs(),
                };
                for r in inputs {
                    part_of[r as usize] = claim(r, part);
                }
            }
            owner = found;
        }
        Self { owner }
    }
}
/// Material numbers belong to the document, so the cache cannot vouch for them.
fn paints(doc: &Doc, plan: &Plan) -> Result<()> {
    doc.materials.iter().try_for_each(doc::Material::check)?;
    for (i, node) in doc.nodes.iter().enumerate() {
        if let (Op::Paint { material, .. }, Some(part)) = (&node.op, plan.owner[i]) {
            parts::material(doc, *material).map_err(|e| e.part(&doc.parts[part].name).line(node.line))?;
        }
    }
    Ok(())
}

/// Evaluated nodes of one document.
struct Shapes {
    hashes: Vec<Hash>,
    ready: HashMap<Hash, Arc<Shape>>,
}
impl Shapes {
    fn get(&self, node: Ref) -> &Arc<Shape> {
        &self.ready[&self.hashes[node as usize]]
    }
    /// Make every node that a part reads directly. Returns how many ran.
    fn build(&mut self, doc: &Doc, plan: &Plan, cache: &mut Cache) -> Result<usize> {
        // Equal nodes share the work of the first one.
        let mut first: HashMap<Hash, usize> = HashMap::new();
        for (i, h) in self.hashes.iter().enumerate() {
            first.entry(*h).or_insert(i);
        }
        let same = |r: Ref| first[&self.hashes[r as usize]];
        let mut wanted = vec![false; doc.nodes.len()];
        doc.parts.iter().flat_map(reads).for_each(|r| wanted[same(r)] = true);
        let readers = readers(doc, plan, &same);
        let mut missing = vec![];
        for i in (0..doc.nodes.len()).rev() {
            if !wanted[i] {
                continue;
            }
            if let Some(Item::Shape(s)) = cache.get(&self.hashes[i]) {
                self.ready.insert(self.hashes[i], s);
            } else {
                missing.push(i);
                inputs(doc, i, &readers, &same).into_iter().for_each(|r| wanted[same(r)] = true);
            }
        }
        // Waves are the same whatever is cached, so that of several faults the
        // same one is always told.
        let depth = depths(doc, &readers, &same);
        let mut waves: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        missing.iter().rev().for_each(|&i| waves.entry(depth[i]).or_default().push(i));
        let mut ran = vec![false; doc.nodes.len()];
        for wave in waves.into_values() {
            let work: Vec<Work> = wave
                .iter()
                .map(|&i| {
                    let chain = cuts::chain(doc, i, &same);
                    let known = chain.iter().filter_map(|&k| match cache.get(&self.hashes[k]) {
                        Some(Item::Shape(s)) => Some((k, s)),
                        _ => None,
                    });
                    Work { node: i, known: known.collect(), chain }
                })
                .collect();
            // A fault comes with the node it belongs to.
            type Done = std::result::Result<(cuts::Done, Option<Remark>), (usize, Box<Fault>)>;
            let done: Vec<Done> = work
                .par_iter()
                .map(|w| {
                    if !w.chain.is_empty() {
                        return cuts::run(doc, &w.chain, self, &w.known).map(|d| (d, None));
                    }
                    let op = &doc.nodes[w.node].op;
                    let inputs: Vec<&Shape> = op.inputs().into_iter().map(|r| self.get(r).as_ref()).collect();
                    let (shape, remark) = build::run(op, &inputs).map_err(|e| (w.node, e))?;
                    Ok((cuts::Done { shapes: vec![(w.node, Arc::new(shape))], ran: vec![w.node] }, remark))
                })
                .collect();
            let mut fault = None;
            for (w, result) in work.iter().zip(done) {
                match result {
                    Ok((done, remark)) => {
                        if let Some(remark) = remark {
                            cache.remark(self.hashes[w.node], remark);
                        }
                        done.ran.into_iter().for_each(|i| ran[i] = true);
                        if let Some(from) = repainted(doc, w.node).map(|r| self.hashes[r as usize]) {
                            let before = self.ready.get(&from).cloned().or_else(|| match cache.get(&from) {
                                Some(Item::Shape(s)) => Some(s),
                                _ => None,
                            });
                            if let Some(before) = before {
                                let after = done.shapes.iter().find(|s| s.0 == w.node).map_or(0, |s| s.1.solid.triangles.len());
                                cache.remark(self.hashes[w.node], Remark::Parted([before.solid.triangles.len(), after]));
                            }
                        }
                        for (i, shape) in done.shapes {
                            cache.put(self.hashes[i], Item::Shape(shape.clone()));
                            self.ready.insert(self.hashes[i], shape);
                        }
                    }
                    Err((i, e)) => {
                        let e = e.line(doc.nodes[i].line);
                        let owner = plan.owner[i].map(|p| doc.parts[p].name.as_str());
                        fault.get_or_insert(if let Some(name) = owner { e.part(name) } else { e });
                    }
                }
            }
            if let Some(e) = fault {
                return Err(e);
            }
        }
        Ok(ran.into_iter().filter(|&r| r).count())
    }
}
/// One node to make, and for a cut its chain with the shapes known along it.
struct Work {
    node: usize,
    chain: Vec<usize>,
    known: HashMap<usize, Arc<Shape>>,
}
/// How many places read each node.
fn readers(doc: &Doc, plan: &Plan, same: &impl Fn(Ref) -> usize) -> Vec<usize> {
    let mut out = vec![0; doc.nodes.len()];
    doc.parts.iter().flat_map(reads).for_each(|r| out[same(r)] += 1);
    let needed = (0..doc.nodes.len()).filter(|&i| plan.owner[i].is_some() && same(i as Ref) == i);
    needed.flat_map(|i| doc.nodes[i].op.inputs()).for_each(|r| out[same(r)] += 1);
    out
}
/// What has to be ready before a node can be made. The start of a chain of cuts
/// is among them only when something else reads it too.
fn inputs(doc: &Doc, node: usize, readers: &[usize], same: &impl Fn(Ref) -> usize) -> Vec<Ref> {
    let chain = cuts::chain(doc, node, same);
    let Some((_, start)) = chain.split_last() else { return doc.nodes[node].op.inputs() };
    let shared = start.iter().rev().find(|&&i| readers[i] > 1).map(|&i| i as Ref);
    cuts::reads(doc, &chain).into_iter().chain(shared).collect()
}
/// How many steps come before each node at least. A cut that only the next cut
/// reads takes no step of its own.
fn depths(doc: &Doc, readers: &[usize], same: &impl Fn(Ref) -> usize) -> Vec<usize> {
    let mut depth = vec![0; doc.nodes.len()];
    for i in 0..doc.nodes.len() {
        let before = |(k, r): (usize, Ref)| {
            let r = same(r);
            let joined = k == 0 && readers[r] < 2 && [r, i].iter().all(|&n| matches!(doc.nodes[n].op, Op::Cut { .. }));
            depth[r] + usize::from(!joined)
        };
        depth[i] = doc.nodes[i].op.inputs().into_iter().enumerate().map(before).max().unwrap_or(0);
    }
    depth
}

fn unknown_part(doc: &Doc, name: &str, what: &str) -> Box<Fault> {
    let names = || doc.parts.iter().map(|p| p.name.as_str());
    let mut list = names().take(16).map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
    if doc.parts.len() > 16 {
        list += &format!(" and {} more", doc.parts.len() - 16);
    }
    let fix = nearest(name, names()).map_or("Use a name from the list.".into(), |n| format!("`{n}`"));
    Fault::new("unknown_part", format!("{what} `{name}`, but there is no such part. Parts: {list}.")).fix(fix)
}

#[cfg(test)]
mod follow_tests;
#[cfg(test)]
mod clip_tests;
#[cfg(test)]
pub(in crate::kernel) mod reach_tests;
#[cfg(test)]
mod cut_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod samples;
