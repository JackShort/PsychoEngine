//! Cuts that follow one another run together where they can.
//!
//! Every cut costs time for the whole solid, so cuts whose tools stay clear of
//! each other's run as one group. What a cut gives must follow from its own
//! chain of cuts alone, never from what happens to be cached or from who else
//! reads it. So groups are always formed from the first cut of the chain on,
//! each as long as it can be, and where one ends depends only on the cuts up
//! to there. That makes the shape at the end of a full group the very shape
//! that this cut has by itself, and a safe place to go on from.
use super::{Shapes, build, inherit};
use crate::kernel::{
    csg,
    doc::{Doc, Op, Ref},
    fault::{Fault, Result},
    place::Shape,
};
use std::{collections::HashMap, sync::Arc};

/// The cuts from the first of its chain up to this one, or nothing for any
/// other operation.
pub(super) fn chain(doc: &Doc, last: usize, same: &impl Fn(Ref) -> usize) -> Vec<usize> {
    let mut out = vec![];
    let mut at = last;
    while let Op::Cut { from, .. } = &doc.nodes[at].op {
        out.push(at);
        at = same(*from);
    }
    out.reverse();
    out
}
/// What a chain reads from outside: all the first cut's inputs, then the tools
/// of the others.
pub(super) fn reads(doc: &Doc, chain: &[usize]) -> Vec<Ref> {
    let inputs = |i: usize| doc.nodes[i].op.inputs();
    chain.iter().enumerate().flat_map(|(k, &i)| inputs(i).split_off(usize::from(k > 0))).collect()
}

pub(super) struct Done {
    /// The shape after each group that ran, by the node of its last cut.
    pub shapes: Vec<(usize, Arc<Shape>)>,
    /// The nodes that ran.
    pub ran: Vec<usize>,
}
/// Run a chain. `known` has shapes from before by node. The fault comes with
/// the node it belongs to.
pub(super) fn run(
    doc: &Doc, chain: &[usize], shapes: &Shapes, known: &HashMap<usize, Arc<Shape>>,
) -> std::result::Result<Done, (usize, Box<Fault>)> {
    let tools: Vec<Vec<&Shape>> = chain
        .iter()
        .map(|&i| doc.nodes[i].op.inputs().into_iter().skip(1).map(|r| shapes.get(r).as_ref()).collect())
        .collect();
    let mut state = shapes.get(doc.nodes[chain[0]].op.inputs()[0]).clone();
    let mut done = Done { shapes: vec![], ran: vec![] };
    let mut at = 0;
    while at < chain.len() {
        let end = (at + 1..chain.len()).find(|&next| !joins(&state, &tools[at..next], &tools[next])).unwrap_or(chain.len());
        let last = chain[end - 1];
        if let Some(shape) = known.get(&last) {
            state = shape.clone();
        } else {
            let ops: Vec<&Op> = chain[at..end].iter().map(|&i| &doc.nodes[i].op).collect();
            state = Arc::new(group(&ops, &state, &tools[at..end]).map_err(|(k, e)| (chain[at + k], e))?);
            done.shapes.push((last, state.clone()));
            done.ran.extend(&chain[at..end]);
        }
        at = end;
    }
    Ok(done)
}

/// Whether a cut can join the group before it.
fn joins(from: &Shape, before: &[Vec<&Shape>], next: &[&Shape]) -> bool {
    let all = || before.iter().flatten().chain(next).map(|s| &s.solid);
    let clear = |a: &&Shape| next.iter().all(|b| csg::clear(&a.solid, &b.solid));
    !next.is_empty() && !before.iter().any(Vec::is_empty) && before.iter().flatten().all(clear) && inherit::any_order(&from.solid, all())
}

fn group(ops: &[&Op], from: &Shape, tools: &[Vec<&Shape>]) -> std::result::Result<Shape, (usize, Box<Fault>)> {
    let mut read = None;
    if ops.len() > 1
        && let Some(shape) = together(ops, from, tools, &mut read)
    {
        return Ok(shape);
    }
    // One at a time, so that a fault is about the cut it belongs to.
    let mut state: Option<Shape> = None;
    for (i, op) in ops.iter().enumerate() {
        let next = one(op, state.as_ref().unwrap_or(from), &tools[i], &read).map_err(|e| (i, e))?;
        state = Some(next);
    }
    Ok(state.unwrap_or_else(|| from.clone()))
}
fn one(op: &Op, from: &Shape, tools: &[&Shape], read: &Option<csg::Read>) -> Result<Shape> {
    build::run_again(op, &[&[from], tools].concat(), read).map(|(shape, _)| shape)
}
/// None when anything is unusual enough that the order might matter.
fn together(ops: &[&Op], from: &Shape, tools: &[Vec<&Shape>], read: &mut Option<csg::Read>) -> Option<Shape> {
    let label = |op: &Op| if let Op::Cut { label, .. } = op { label.clone() } else { None };
    let labels: Vec<Option<String>> = ops.iter().map(|op| label(op)).collect();
    let mut marks = from.marks.clone();
    let mut opened = vec![];
    for (own, label) in tools.iter().zip(&labels) {
        for (name, frame) in build::marks(own, label.as_deref()) {
            marks.entry(name).or_insert(frame);
        }
        opened.extend(own.iter().map(|t| (inherit::open(&from.solid, &t.solid), label.as_deref())));
    }
    let list: Vec<_> = opened.iter().map(|(t, label)| (t.as_ref(), *label)).collect();
    let mut solid = csg::cut_together(&from.solid, &list, read)?;
    inherit::close(&mut solid);
    build::trust(ops[ops.len() - 1], &solid).ok()?;
    Some(Shape { solid, marks })
}
