//! Findings kept under a name, so that a later look tells only what changed.
use super::Finding;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A thing that was given another name but stands within this of where it
/// stood is still the same one, in metres.
const NEAR: f64 = 0.05;
/// Deeper by this share and by a millimetre is worse.
const WORSE: f64 = 1.1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Who {
    pub id: String,
    /// Its asset, or the kind of primitive.
    pub what: String,
    pub at: [f64; 3],
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub kind: String,
    pub who: Vec<Who>,
    pub mm: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Baseline {
    pub revision: String,
    /// The kinds that were looked for. Nothing can be said of others.
    pub kinds: Vec<String>,
    pub findings: Vec<Kept>,
}
#[derive(Debug, Default, PartialEq)]
pub struct Change {
    pub new: Vec<usize>,
    /// With the depth it had.
    pub worse: Vec<(usize, f64)>,
    pub same: usize,
    /// Both things are still there and nothing is wrong between them.
    pub solved: Vec<Kept>,
    /// One of the things is no longer in the scene.
    pub gone: Vec<Kept>,
}

pub fn keep(findings: &[Finding]) -> Vec<Kept> {
    findings.iter().map(|f| Kept { kind: f.kind.name().into(), who: f.who.clone(), mm: f.mm }).collect()
}
fn alike(a: &Who, b: &Who, ids: &BTreeSet<&str>) -> bool {
    let near = || a.at.iter().zip(&b.at).map(|(x, y)| (x - y).powi(2)).sum::<f64>().sqrt() <= NEAR;
    a.id == b.id || (!ids.contains(a.id.as_str()) && a.what == b.what && near())
}
/// `here` are the names of all things in the scene as it is now.
pub fn compare(old: &Baseline, now: &[Finding], kinds: &[String], here: &BTreeSet<&str>) -> Change {
    let mut out = Change::default();
    let mut left: Vec<&Kept> = old.findings.iter().filter(|k| kinds.contains(&k.kind)).collect();
    for (i, f) in now.iter().enumerate() {
        let fits = |k: &&Kept| {
            let [a, b] = [&k.who, &f.who];
            k.kind == f.kind.name()
                && a.len() == b.len()
                && (a.iter().zip(b).all(|(a, b)| alike(a, b, here)) || a.iter().rev().zip(b).all(|(a, b)| alike(a, b, here)))
        };
        // One with the same names goes before one that merely stands there.
        let exact = left.iter().position(|k| fits(k) && k.who.iter().all(|w| f.who.iter().any(|v| v.id == w.id)));
        let Some(at) = exact.or_else(|| left.iter().position(fits)) else {
            if old.kinds.iter().any(|k| k == f.kind.name()) {
                out.new.push(i);
            }
            continue;
        };
        let was = left.remove(at).mm;
        if f.mm > was * WORSE && f.mm > was + 1. {
            out.worse.push((i, was));
        } else {
            out.same += 1;
        }
    }
    for k in left {
        let there = k.who.iter().all(|w| here.contains(w.id.as_str()));
        if there { out.solved.push(k.clone()) } else { out.gone.push(k.clone()) }
    }
    out
}
