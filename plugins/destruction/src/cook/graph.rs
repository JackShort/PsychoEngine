//! Which parts hang together at first, and which sets of them get a body.
use super::*;
use recipe::{Assembly, Bond, names};
use std::collections::VecDeque;
pub struct Layout {
    pub static_mask: PartSet,
    pub loose: Vec<PartSet>,
    pub slots: Vec<PartSet>,
    pub complete: bool,
    pub summary: Value,
}

/// Neighbours of each part with the key of the join, lowest part first.
pub fn neighbours<'a>(n: usize, joins: impl Iterator<Item = &'a Bond>) -> Vec<Vec<(usize, u32)>> {
    let mut adj = vec![vec![]; n];
    for j in joins {
        let [first, second] = j.edge;
        adj[first].push((second, j.key));
        adj[second].push((first, j.key));
    }
    adj.iter_mut().for_each(|row| row.sort_unstable());
    adj
}

/// The parts of `within` that a part hangs together with, itself included.
pub fn flood(adj: &[Vec<(usize, u32)>], root: usize, within: &PartSet) -> PartSet {
    let mut found = PartSet::one(adj.len(), root);
    let mut queue = vec![root];
    while let Some(i) = queue.pop() {
        for (peer, _) in &adj[i] {
            if within.has(*peer) && !found.has(*peer) {
                found.mark(*peer, true);
                queue.push(*peer);
            }
        }
    }
    found
}

pub fn layout(a: &Assembly, failed: &[Value]) -> Result<Layout> {
    let n = a.parts.len();
    let labels: BTreeSet<&str> = a.joins.iter().map(|j| j.label.as_str()).collect();
    let mut blocked = BTreeSet::new();
    for x in failed {
        let name = x.as_str().ok_or("Provide join names in failed")?;
        require(
            blocked.insert(name) && labels.contains(name),
            &format!("Duplicate or unknown join {name}"),
        )?;
    }
    let adj = neighbours(
        n,
        a.joins
            .iter()
            .filter(|j| !blocked.contains(j.label.as_str())),
    );
    let every = PartSet::first_n(n);
    let mut found = PartSet::sized(n);
    let mut static_mask = PartSet::sized(n);
    let mut sets = vec![];
    let mut loose = vec![];
    for root in 0..n {
        if found.has(root) {
            continue;
        }
        let cur = flood(&adj, root, &every);
        found.add(&cur);
        let mut pins = a.pins.clone();
        pins.keep(&cur);
        let supported = !pins.is_empty();
        sets.push(
            json!({"members":names(&a.parts,&cur),"mask":cur,"attached":supported,
               "pins":names(&a.parts,&pins)}),
        );
        if supported {
            static_mask.add(&cur)
        } else {
            loose.push(cur)
        }
    }
    // Seed the search with every anchor, in canonical stable part order.
    let mut paths = BTreeMap::new();
    let mut distance = vec![usize::MAX; n];
    let mut parent = vec![(usize::MAX, 0); n];
    let mut queue: VecDeque<_> = a.pins.iter().collect();
    for i in a.pins.iter() {
        distance[i] = 0;
        parent[i] = (i, 0);
    }
    while let Some(u) = queue.pop_front() {
        for (v, key) in &adj[u] {
            if distance[*v] > distance[u] + 1 {
                distance[*v] = distance[u] + 1;
                parent[*v] = (u, *key);
                queue.push_back(*v);
            }
        }
    }
    for (i, p) in a.parts.iter().enumerate() {
        let mut u = i;
        let mut via = vec![];
        let mut nodes = vec![p.name.as_str()];
        while parent[u].0 != usize::MAX && parent[u].0 != u {
            via.push(parent[u].1);
            u = parent[u].0;
            nodes.push(&a.parts[u].name);
        }
        paths.insert(
            &p.name,
            json!({"attached":distance[i]!=usize::MAX,"parts":nodes,"bonds":via}),
        );
    }

    let mut selected: BTreeSet<PartSet> = loose.iter().cloned().collect();
    selected.extend(a.clusters.iter().cloned());
    let mut complete = a.search;
    if a.search {
        // Breadth first from the single parts, never all 2^n sets.
        let mut pending: VecDeque<_> = (0..n).map(|i| PartSet::one(n, i)).collect();
        let mut known: BTreeSet<_> = pending.iter().cloned().collect();
        while let Some(m) = pending.pop_front() {
            if selected.len() >= a.limit && !selected.contains(&m) {
                complete = false;
                break;
            }
            let peers: BTreeSet<usize> = m
                .iter()
                .flat_map(|i| &adj[i])
                .map(|(peer, _)| *peer)
                .filter(|i| !m.has(*i))
                .collect();
            for i in peers {
                let mut target = m.clone();
                target.mark(i, true);
                if !known.contains(&target) {
                    known.insert(target.clone());
                    pending.push_back(target);
                }
            }
            selected.insert(m);
        }
    } else {
        selected.extend((0..n).map(|i| PartSet::one(n, i)));
    }
    let fits = loose.len() <= a.active as usize && loose.len() <= a.limit;
    if failed.is_empty() {
        require(fits, "Initial configuration exceeds the available owners")?;
        require(
            selected.len() <= MAX_POOL,
            &format!("The parts and clusters need more than {MAX_POOL} bodies"),
        )?
    }
    let summary = json!({"components":sets,"paths":paths,"supported":static_mask,
        "failed":failed,"initialCapacity":fits,"detached":loose.len()});
    Ok(Layout {
        static_mask,
        loose,
        slots: selected.into_iter().collect(),
        complete,
        summary,
    })
}
