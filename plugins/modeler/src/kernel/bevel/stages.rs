//! Bevel in two steps where an outer and an inner edge end at one corner and
//! a third edge there stays sharp. No single patch looks right in that place.
//! So one kind goes first, and the other then runs on along the new bend.
use super::net::Net;
use crate::kernel::{
    edges::{Chain, Edge, features},
    solid::{Solid, SurfaceKind},
};
use glam::DVec3;
use std::collections::BTreeSet;

/// The chosen edges in the order they are beveled.
pub struct Stages {
    pub first: Vec<Chain>,
    later: Vec<[DVec3; 2]>,
    convex: bool,
    /// Where the later edges meet a bevel from the first step.
    corners: Vec<DVec3>,
}

/// None when everything can be beveled at once.
pub fn split(net: &Net, chains: &[Chain]) -> Option<Stages> {
    let mut later: BTreeSet<usize> = BTreeSet::new();
    for (n, node) in net.nodes.iter().enumerate() {
        later.extend((0..node.spokes.len()).filter(|&k| net.beaten(n, k)).map(|k| node.spokes[k].run));
    }
    // Edges of one kind that share a corner stay together.
    loop {
        let before = later.len();
        for node in &net.nodes {
            let kinds: Vec<bool> = node.spokes.iter().filter(|s| later.contains(&s.run)).map(|s| net.runs[s.run].convex).collect();
            let joins = |r: usize| net.runs[r].picked && kinds.contains(&net.runs[r].convex);
            later.extend(node.spokes.iter().map(|s| s.run).filter(|&r| joins(r)));
        }
        if later.len() == before {
            break;
        }
    }
    let convex = net.runs[*later.first()?].convex;
    if later.iter().any(|&r| net.runs[r].convex != convex) {
        return None;
    }
    let sides: BTreeSet<[u32; 2]> = later
        .iter()
        .flat_map(|&r| &net.runs[r].edges)
        .map(|&e| [e / 3, net.twin[e as usize] / 3])
        .flat_map(|[a, b]| [[a, b], [b, a]])
        .collect();
    let waits = |e: &Edge| sides.contains(&[e.left, e.right]);
    let first: Vec<Chain> = chains
        .iter()
        .map(|c| Chain { edges: c.edges.iter().filter(|e| !waits(e)).cloned().collect(), ..c.clone() })
        .filter(|c| !c.edges.is_empty())
        .collect();
    let corners = net
        .nodes
        .iter()
        .filter(|n| {
            let has = |x: bool| n.spokes.iter().any(|s| net.runs[s.run].picked && later.contains(&s.run) == x);
            has(true) && has(false)
        })
        .map(|n| net.at(n.vertex))
        .collect();
    let later = later.iter().flat_map(|&r| &net.runs[r].edges).map(|&e| [net.from(e), net.to(e)].map(|v| net.at(v))).collect();
    (!first.is_empty()).then_some(Stages { first, later, convex, corners })
}

impl Stages {
    /// The later edges as they run after the first step, with the bends that
    /// lead on from them. `old` surfaces were there before.
    pub fn second(&self, now: &Solid, old: usize, width: f64) -> Option<Vec<Chain>> {
        let all: Vec<Edge> = features(now).into_iter().filter(|e| e.convex == self.convex).collect();
        let at = |i: u32| now.points[i as usize];
        let slack = width * 1e-3;
        let whole = |e: &Edge| {
            let [p, q] = e.ends.map(at);
            self.later.iter().any(|&[a, b]| {
                let d = b - a;
                let off = |p: DVec3| p.distance(a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.));
                off(p) < slack && off(q) < slack && (q - p).normalize_or_zero().dot(d.normalize_or_zero()).abs() > 0.99
            })
        };
        let new = |t: u32| now.owner[t as usize] as usize >= old;
        let mut picked: Vec<bool> = all.iter().map(whole).collect();
        let near = |p: DVec3| self.corners.iter().any(|c| c.distance(p) < width * 8.);
        let mut met: BTreeSet<u32> = all.iter().zip(&picked).filter(|x| *x.1).flat_map(|x| x.0.ends).collect();
        if met.is_empty() {
            return None;
        }
        loop {
            let mut grown = false;
            for (e, on) in all.iter().zip(&mut picked) {
                let bend = !*on && new(e.left) != new(e.right) && e.ends.iter().all(|&i| near(at(i)));
                if bend && e.ends.iter().any(|i| met.contains(i)) {
                    *on = true;
                    met.extend(e.ends);
                    grown = true;
                }
            }
            if !grown {
                break;
            }
        }
        let edges: Vec<Edge> = all.into_iter().zip(picked).filter(|x| x.1).map(|x| x.0).collect();
        Some(vec![Chain { surfaces: [0; 2], edges, closed: false, convex: self.convex }])
    }
}

/// Give the bevel of the second step the surface of the first one.
pub fn merge(mut done: Solid, old: usize) -> Solid {
    let mut to: Vec<u32> = vec![];
    let mut kept: Vec<usize> = vec![];
    for (i, s) in done.surfaces.iter().enumerate() {
        let twin = kept.iter().position(|&k| k >= old && i >= old && s.kind == SurfaceKind::Bevel && done.surfaces[k] == *s);
        to.push(twin.unwrap_or(kept.len()) as u32);
        if twin.is_none() {
            kept.push(i);
        }
    }
    done.owner.iter_mut().for_each(|o| *o = to[*o as usize]);
    done.surfaces = kept.into_iter().map(|k| done.surfaces[k].clone()).collect();
    done
}
