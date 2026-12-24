//! Use a bounded breadth-first frontier. Never enumerate all 2^N subsets.
use super::*;
use recipe::{Assembly, bit, names};
use std::collections::VecDeque;

pub struct Layout {
    pub static_mask: BitSet,
    pub loose: Vec<BitSet>,
    pub slots: Vec<BitSet>,
    pub complete: bool,
    pub summary: Value,
}

pub fn layout(a: &Assembly, failed: &[Value]) -> Result<Layout> {
    let n = a.parts.len();
    let mut blocked = BTreeSet::new();
    for x in failed {
        let name = x.as_str().ok_or("Provide join names in failed")?;
        require(
            blocked.insert(name) && a.joins.iter().any(|j| j.label == name),
            &format!("Duplicate or unknown join {name}"),
        )?;
    }
    let mut adj: Vec<Vec<(usize, u32)>> = vec![Vec::new(); n];
    for j in &a.joins {
        if blocked.contains(j.label.as_str()) {
            continue;
        }
        if let Some((u, v)) = j.edge.pair() {
            adj[u].push((v, j.key));
            adj[v].push((u, j.key));
        }
    }
    for neighbors in &mut adj {
        neighbors.sort_by_key(|&(v, _)| v);
    }

    let mut visited = vec![false; n];
    let mut static_mask = BitSet::new();
    let mut sets = vec![];
    let mut loose = vec![];
    let mut queue = VecDeque::new();
    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        queue.push_back(start);
        let mut cur = BitSet::new();
        while let Some(u) = queue.pop_front() {
            cur.insert(u);
            for &(v, _) in &adj[u] {
                if !visited[v] {
                    visited[v] = true;
                    queue.push_back(v);
                }
            }
        }
        let supported = cur.intersects(&a.pins);
        if supported {
            static_mask.union_with(&cur);
        } else {
            loose.push(cur.clone());
        }
        let cur_pins = a.pins.intersection(&cur);
        sets.push(json!({
            "members": names(&a.parts, &cur),
            "mask": cur,
            "attached": supported,
            "pins": names(&a.parts, &cur_pins),
        }));
    }

    // Seed the search with every anchor, in canonical stable part order.
    let mut paths = BTreeMap::new();
    let mut distance = vec![usize::MAX; n];
    let mut parent = vec![usize::MAX; n];
    let mut parent_bond = vec![0u32; n];
    let mut bfs: VecDeque<usize> = a.pins.iter().collect();
    for i in a.pins.iter() {
        distance[i] = 0;
        parent[i] = i;
    }
    while let Some(u) = bfs.pop_front() {
        for &(v, bond_key) in &adj[u] {
            if distance[v] > distance[u] + 1 {
                distance[v] = distance[u] + 1;
                parent[v] = u;
                parent_bond[v] = bond_key;
                bfs.push_back(v);
            }
        }
    }
    for (i, p) in a.parts.iter().enumerate() {
        let mut u = i;
        let mut via = vec![];
        let mut nodes = vec![p.name.as_str()];
        while parent[u] != usize::MAX && parent[u] != u {
            via.push(parent_bond[u]);
            u = parent[u];
            nodes.push(&a.parts[u].name);
        }
        paths.insert(
            &p.name,
            json!({"attached": distance[i] < usize::MAX, "parts": nodes, "bonds": via}),
        );
    }

    let mut pending: VecDeque<BitSet> = (0..n).map(bit).collect();
    let mut known: BTreeSet<BitSet> = pending.iter().cloned().collect();
    let mut selected: BTreeSet<BitSet> = loose.iter().cloned().collect();
    let mut complete = true;
    while let Some(m) = pending.pop_front() {
        if selected.len() >= a.limit && !selected.contains(&m) {
            complete = false;
            break;
        }
        selected.insert(m.clone());
        let mut frontier = BitSet::new();
        for u in m.iter() {
            for &(v, _) in &adj[u] {
                if !m.has(v) {
                    frontier.insert(v);
                }
            }
        }
        for i in frontier.iter() {
            let mut target = m.clone();
            target.insert(i);
            if known.insert(target.clone()) {
                pending.push_back(target);
            }
        }
    }
    let fits = loose.len() <= a.active as usize && loose.len() <= a.limit;
    if failed.is_empty() {
        require(fits, "Initial configuration exceeds the available owners")?
    }
    let summary = json!({
        "components": sets,
        "paths": paths,
        "supported": static_mask,
        "failed": failed,
        "initialCapacity": fits,
        "detached": loose.len(),
    });
    Ok(Layout {
        static_mask,
        loose,
        slots: selected.into_iter().collect(),
        complete,
        summary,
    })
}
