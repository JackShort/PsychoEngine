//! Use a bounded breadth-first frontier. Never enumerate all 2^N subsets.
use super::*;
use recipe::{Assembly, bit, multiple, names};
use std::collections::VecDeque;
pub struct Layout {
    pub static_mask: u32,
    pub loose: Vec<u32>,
    pub slots: Vec<u32>,
    pub complete: bool,
    pub summary: Value,
}
fn each(mut mask: u32) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let i = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(i)
    })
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
    let mut adj = [0u32; N];
    let mut bonds = [[0u32; N]; N];
    for j in &a.joins {
        if blocked.contains(j.label.as_str()) {
            continue;
        }
        for k in each(j.edge) {
            let peer = j.edge ^ bit(k);
            adj[k] |= peer;
            bonds[k][peer.trailing_zeros() as usize] = j.key;
        }
    }
    let next = |m: u32| each(m).fold(0, |set, i| set | adj[i]) & !m;
    let mut rest = multiple(n);
    let mut static_mask = 0u32;
    let mut sets = vec![];
    let mut loose = vec![];
    while rest != 0 {
        let mut cur = bit(rest.trailing_zeros() as usize);
        loop {
            let delta = next(cur);
            if delta == 0 {
                break;
            }
            cur |= delta;
        }
        let supported = cur & a.pins != 0;
        if supported {
            static_mask |= cur
        } else {
            loose.push(cur)
        }
        sets.push(
            json!({"members":names(&a.parts,cur),"mask":cur,"attached":supported,
               "pins":names(&a.parts,a.pins&cur)}),
        );
        rest &= !cur;
    }
    // Seed the search with every anchor, in canonical stable part order.
    let mut paths = BTreeMap::new();
    let mut distance = [N; N];
    let mut parent = [N; N];
    let mut queue: VecDeque<_> = each(a.pins).collect();
    for i in each(a.pins) {
        distance[i] = 0;
        parent[i] = i
    }
    while let Some(u) = queue.pop_front() {
        for v in each(adj[u]) {
            if distance[v] > distance[u] + 1 {
                distance[v] = distance[u] + 1;
                parent[v] = u;
                queue.push_back(v);
            }
        }
    }
    for (i, p) in a.parts.iter().enumerate() {
        let mut u = i;
        let mut via = vec![];
        let mut nodes = vec![p.name.as_str()];
        while parent[u] != N && parent[u] != u {
            via.push(bonds[u][parent[u]]);
            u = parent[u];
            nodes.push(&a.parts[u].name);
        }
        paths.insert(
            &p.name,
            json!({"attached":distance[i]<N,"parts":nodes,"bonds":via}),
        );
    }

    let mut pending: VecDeque<_> = (0..n).map(bit).collect();
    let mut known: BTreeSet<_> = pending.iter().copied().collect();
    let mut selected: BTreeSet<_> = loose.iter().copied().collect();
    let mut complete = true;
    while let Some(m) = pending.pop_front() {
        if selected.len() >= a.limit && !selected.contains(&m) {
            complete = false;
            break;
        }
        selected.insert(m);
        for i in each(next(m)) {
            let target = m | bit(i);
            if known.insert(target) {
                pending.push_back(target);
            }
        }
    }
    let fits = loose.len() <= a.active as usize && loose.len() <= a.limit;
    if failed.is_empty() {
        require(fits, "Initial configuration exceeds the available owners")?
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
