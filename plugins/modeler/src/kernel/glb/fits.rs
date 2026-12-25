//! Colliders already fitted. An edit changes a few parts, and fitting the
//! rest again would take longer than everything else in a build.
use super::{Fit, fit};
use crate::kernel::{check::body, doc::ColliderKind, model::Model, solid::Solid};
use rayon::prelude::*;
use serde_json::Value;
use std::collections::HashMap;

/// Builds after which an unused fit is forgotten.
const KEPT: u32 = 6;
/// Raise this when `fit` changes what it makes, so that stored fits are made
/// again.
const VERSION: u32 = 1;
/// The solid by its content, and the kind of collider.
type Key = ([u8; 32], u8);

type Wanted<'a> = Vec<Vec<(&'a Solid, ColliderKind)>>;
fn wanted(model: &Model) -> (Wanted<'_>, Vec<Vec<Key>>) {
    let wanted: Wanted = model
        .parts
        .iter()
        .map(|p| match &p.colliders[..] {
            [] => vec![(&*p.solid, ColliderKind::Auto)],
            list => list.iter().map(|c| (&**c.solid.as_ref().unwrap_or(&p.solid), c.kind)).collect(),
        })
        .collect();
    let keys = wanted.par_iter().map(|list| list.iter().map(|(s, kind)| (body::key(s), *kind as u8)).collect()).collect();
    (wanted, keys)
}
fn mark(keys: &[Key]) -> String {
    let mut h = blake3::Hasher::new();
    h.update(format!("{} {VERSION}", env!("CARGO_PKG_VERSION")).as_bytes());
    keys.iter().for_each(|(solid, kind)| {
        h.update(solid);
        h.update(&[*kind]);
    });
    h.finalize().to_hex()[..16].to_owned()
}
/// For each part, what its colliders are fitted to. Equal marks give equal
/// colliders, so a table of them can be stored and used again.
pub fn marks(model: &Model) -> Vec<String> {
    wanted(model).1.iter().map(|k| mark(k)).collect()
}

#[derive(Default)]
pub struct Fits {
    known: HashMap<Key, (Vec<Fit>, u32)>,
    round: u32,
    /// Rows of `metadata` from an earlier build, by mark.
    earlier: HashMap<String, Value>,
    reused: usize,
}
impl Fits {
    /// Use the colliders of an earlier build wherever the marks agree.
    pub fn recall(&mut self, rows: impl IntoIterator<Item = (String, Value)>) {
        self.earlier = rows.into_iter().collect();
    }
    /// How many parts of the last model needed no fitting.
    pub fn reused(&self) -> usize {
        self.reused
    }
    /// The colliders of every part, in order.
    pub(super) fn of(&mut self, model: &Model) -> Vec<Value> {
        self.round += 1;
        let (wanted, keys) = wanted(model);
        let ready: Vec<Option<Value>> = keys.iter().map(|k| self.earlier.get(&mark(k)).cloned()).collect();
        self.reused = keys.iter().zip(&ready).filter(|(k, r)| r.is_some() || k.iter().all(|k| self.known.contains_key(k))).count();
        let mut fresh: HashMap<Key, (&Solid, ColliderKind)> = HashMap::new();
        let open = keys.iter().zip(&wanted).zip(&ready).filter(|(_, r)| r.is_none());
        for (key, want) in open.flat_map(|((k, w), _)| k.iter().zip(w)) {
            if !self.known.contains_key(key) {
                fresh.insert(*key, *want);
            }
        }
        let made: Vec<(Key, Vec<Fit>)> = fresh.into_par_iter().map(|(k, (solid, kind))| (k, fit(solid, kind))).collect();
        self.known.extend(made.into_iter().map(|(k, f)| (k, (f, 0))));
        let round = self.round;
        let mut take = |k: &Key| {
            self.known.get_mut(k).map_or_else(Vec::new, |(fits, used)| {
                *used = round;
                fits.clone()
            })
        };
        let out = keys
            .iter()
            .zip(ready)
            .map(|(list, ready)| ready.unwrap_or_else(|| list.iter().flat_map(&mut take).map(|f| f.json()).collect()))
            .collect();
        self.known.retain(|_, (_, used)| *used + KEPT > round);
        out
    }
}
