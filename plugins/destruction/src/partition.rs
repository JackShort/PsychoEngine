//! Check a whole sequence of topology changes without solving every tick from scratch.
//! Edges have at most one transition. Recursive bisection only adds links
//! that stay live throughout a child interval. Scales dynamically to arbitrary part and bond counts.

use crate::graph::{BitSet, Flags, Graph};
use crate::{CONFLICT, LIMIT, MALFORMED, MISSING, POOL};
use std::collections::BTreeSet;

pub fn preflight(g: &Graph, start: &Flags, goal: &Flags, pins: &BitSet) -> Result<(), u32> {
    if !pins.is_subset_of(&g.bits) || (!pins.is_empty() && g.free) {
        return Err(CONFLICT);
    }
    if g.rate == 0 {
        return Err(MALFORMED);
    }
    let pool_set: BTreeSet<&BitSet> = g.masks[..g.len].iter().collect();
    let mut changes: Vec<usize> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::with_capacity(g.b);
    let mut base = Partition::new(g, pins, &pool_set);
    for i in 0..g.b {
        let Some((a, b)) = g.edge[i].pair() else {
            return Err(MALFORMED);
        };
        if b >= g.n {
            return Err(MALFORMED);
        }
        pairs.push((a, b));
        if start.has(i) != goal.has(i) {
            changes.push(i);
        } else if !goal.has(i) {
            base.merge(a, b, &pool_set);
        }
    }
    // Pure cuts are the common case. Start with the final partition and
    // add links in reverse execution order. At most n-1 unions succeed.
    if changes.iter().all(|&i| goal.has(i)) {
        for batch in changes.chunks(g.rate as usize).rev() {
            base.check(g)?;
            for &i in batch {
                let (a, b) = pairs[i];
                base.merge(a, b, &pool_set);
            }
        }
        return Ok(());
    }
    visit(g, goal, &pairs, &pool_set, &changes, base)
}

#[derive(Clone)]
struct Partition {
    parent: Vec<usize>,
    members: Vec<BitSet>,
    has_pin: Vec<bool>,
    missing_holder: Vec<bool>,
    dynamic_count: u32,
    missing_pool_count: u32,
    missing_holder_supported_count: u32,
}

impl Partition {
    fn new(g: &Graph, pins: &BitSet, pool_set: &BTreeSet<&BitSet>) -> Self {
        let mut parent = Vec::with_capacity(g.n);
        let mut members = Vec::with_capacity(g.n);
        let mut has_pin = Vec::with_capacity(g.n);
        let mut missing_holder = Vec::with_capacity(g.n);
        let mut dynamic_count = 0u32;
        let mut missing_pool_count = 0u32;
        let mut missing_holder_supported_count = 0u32;

        for i in 0..g.n {
            parent.push(i);
            let m = BitSet::from_bit(i);
            let pinned = pins.has(i);
            let no_hold = g.hold[i].is_none();
            if pinned {
                if no_hold {
                    missing_holder_supported_count += 1;
                }
            } else {
                dynamic_count += 1;
                if !pool_set.contains(&m) {
                    missing_pool_count += 1;
                }
            }
            members.push(m);
            has_pin.push(pinned);
            missing_holder.push(no_hold);
        }

        Self {
            parent,
            members,
            has_pin,
            missing_holder,
            dynamic_count,
            missing_pool_count,
            missing_holder_supported_count,
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn remove_stats(&mut self, root: usize, pool_set: &BTreeSet<&BitSet>) {
        if self.has_pin[root] {
            if self.missing_holder[root] {
                self.missing_holder_supported_count -= 1;
            }
        } else {
            self.dynamic_count -= 1;
            if !pool_set.contains(&self.members[root]) {
                self.missing_pool_count -= 1;
            }
        }
    }

    fn add_stats(&mut self, root: usize, pool_set: &BTreeSet<&BitSet>) {
        if self.has_pin[root] {
            if self.missing_holder[root] {
                self.missing_holder_supported_count += 1;
            }
        } else {
            self.dynamic_count += 1;
            if !pool_set.contains(&self.members[root]) {
                self.missing_pool_count += 1;
            }
        }
    }

    fn merge(&mut self, a: usize, b: usize, pool_set: &BTreeSet<&BitSet>) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return;
        }
        self.remove_stats(ra, pool_set);
        self.remove_stats(rb, pool_set);
        let (root, child) = if ra < rb { (ra, rb) } else { (rb, ra) };
        self.parent[child] = root;
        let child_members = std::mem::take(&mut self.members[child]);
        self.members[root].union_with(&child_members);
        self.has_pin[root] |= self.has_pin[child];
        self.missing_holder[root] |= self.missing_holder[child];
        self.add_stats(root, pool_set);
    }

    fn check(&self, g: &Graph) -> Result<(), u32> {
        if self.missing_holder_supported_count > 0 {
            Err(MISSING)
        } else if self.dynamic_count > g.limit {
            Err(LIMIT)
        } else if self.missing_pool_count > 0 {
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
    goal: &Flags,
    pairs: &[(usize, usize)],
    pool_set: &BTreeSet<&BitSet>,
    changes: &[usize],
    mut base: Partition,
) -> Result<(), u32> {
    let rate = g.rate as usize;
    if changes.len() <= rate {
        for &i in changes {
            if !goal.has(i) {
                let (a, b) = pairs[i];
                base.merge(a, b, pool_set);
            }
        }
        return base.check(g);
    }
    let split = (changes.len().div_ceil(rate) / 2) * rate;
    let (early, late) = changes.split_at(split);
    let mut left = base.clone();
    for &i in late {
        if goal.has(i) {
            let (a, b) = pairs[i];
            left.merge(a, b, pool_set);
        }
    }
    visit(g, goal, pairs, pool_set, early, left)?;
    for &i in early {
        if !goal.has(i) {
            let (a, b) = pairs[i];
            base.merge(a, b, pool_set);
        }
    }
    visit(g, goal, pairs, pool_set, late, base)
}
