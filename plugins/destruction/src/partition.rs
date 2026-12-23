//! Check a whole sequence of topology changes without solving every tick from scratch.
//! Edges have at most one transition. Recursive bisection only adds links
//! that stay live throughout a child interval. At most 96 leaves, depth 7.

use crate::graph::{Flags, Graph, take};
use crate::{B, CONFLICT, LIMIT, MALFORMED, MISSING, N, POOL};

pub fn preflight(g: &Graph, start: Flags, goal: Flags, pins: u32) -> Result<(), u32> {
    if pins & !g.bits != 0 || (pins != 0 && g.free) {
        return Err(CONFLICT);
    }
    if g.rate == 0 {
        return Err(MALFORMED);
    }
    let mut changes = [0u8; B];
    let mut n = 0usize;
    let mut base = Partition::new(g, pins);
    for i in 0..g.b {
        let edge = g.edge[i];
        if edge.count_ones() != 2 || edge & !g.bits != 0 {
            return Err(MALFORMED);
        }
        if start.has(i) != goal.has(i) {
            changes[n] = i as u8;
            n += 1;
        } else if !goal.has(i) {
            base.merge(g, pins, edge);
        }
    }
    // Pure cuts are the common case. Start with the final partition and
    // add links in reverse execution order. At most n-1 unions succeed.
    if changes[..n].iter().all(|&i| goal.has(i as usize)) {
        for batch in changes[..n].chunks(g.rate as usize).rev() {
            base.check(g)?;
            for &i in batch {
                base.merge(g, pins, g.edge[i as usize]);
            }
        }
        return Ok(());
    }
    visit(g, pins, goal, &changes[..n], base)
}

#[derive(Clone, Copy, Default)]
struct Partition {
    /// Every member indexes its entire connected component.
    group: [u32; N],
    /// One set bit per unsupported component, at its lowest member.
    dynamic: u32,
    missing_pool: u32,
    supported: u32,
    no_holder: u32,
}

impl Partition {
    fn new(g: &Graph, pins: u32) -> Self {
        let mut s = Self::default();
        for i in 0..g.n {
            let bit = 1u32 << i;
            if g.hold[i].is_none() {
                s.no_holder |= bit;
            }
            s.add(g, pins, bit);
        }
        s
    }

    fn add(&mut self, g: &Graph, pins: u32, mask: u32) {
        let mut members = mask;
        while members != 0 {
            self.group[take(&mut members)] = mask;
        }
        self.dynamic &= !mask;
        self.missing_pool &= !mask;
        if mask & pins != 0 {
            self.supported |= mask;
        } else {
            self.dynamic |= mask & mask.wrapping_neg();
            if !g.masks.contains(&mask) {
                self.missing_pool |= mask;
            }
        }
    }

    fn merge(&mut self, g: &Graph, pins: u32, mut edge: u32) {
        let a = self.group[take(&mut edge)];
        let b = self.group[take(&mut edge)];
        if a != b {
            self.add(g, pins, a | b);
        }
    }

    fn check(&self, g: &Graph) -> Result<(), u32> {
        if self.supported & self.no_holder != 0 {
            Err(MISSING)
        } else if self.dynamic.count_ones() > g.limit {
            Err(LIMIT)
        } else if self.missing_pool != 0 {
            Err(POOL)
        } else {
            Ok(())
        }
    }
}

/// A mixture of cuts and connections has no single monotone traversal.
/// Each visit starts with all links shared across the entire interval.
fn visit(
    g: &Graph,
    pins: u32,
    goal: Flags,
    changes: &[u8],
    mut base: Partition,
) -> Result<(), u32> {
    let rate = g.rate as usize;
    if changes.len() <= rate {
        for &index in changes {
            let i = index as usize;
            if !goal.has(i) {
                base.merge(g, pins, g.edge[i]);
            }
        }
        return base.check(g);
    }
    let split = (changes.len().div_ceil(rate) / 2) * rate;
    let (early, late) = changes.split_at(split);
    let mut left = base;
    for &index in late {
        let i = index as usize;
        if goal.has(i) {
            left.merge(g, pins, g.edge[i]);
        }
    }
    visit(g, pins, goal, early, left)?;
    for &index in early {
        let i = index as usize;
        if !goal.has(i) {
            base.merge(g, pins, g.edge[i]);
        }
    }
    visit(g, pins, goal, late, base)
}
