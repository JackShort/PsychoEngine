//! Native inspection of the live portal graph. Strongly connected regions
//! preserve one-way access. These reports never enter the simulation state.
use super::*;
use live::View;

type Arcs = Vec<Vec<usize>>;

struct Network {
    incoming: Arcs,
    outgoing: Arcs,
    blocked: Vec<bool>,
}

impl Network {
    fn collect(v: &View<'_>) -> Result<Self> {
        let layer = &v.layer;
        let n = layer.spans.len();
        let mut blocked = Vec::with_capacity(n);
        for span in &layer.spans {
            blocked.push(v.blocked(span.at, span.at, None)?.is_some());
        }
        let mut incoming = vec![vec![]; n];
        let mut outgoing = vec![vec![]; n];
        for (i, span) in layer.spans.iter().enumerate() {
            if blocked[i] {
                continue;
            }
            for edge in &span.edges {
                let j = edge.to as usize;
                let both = edge.link.is_none() && layer.joined(edge.to, i as Cell);
                if (both && j < i) || blocked[j] {
                    continue;
                }
                if v.edge(i as Cell, edge)?.is_none() {
                    outgoing[i].push(j);
                    incoming[j].push(i);
                }
                // What hangs over a step can leave one of the two ways open.
                if both && v.edge(edge.to, &graph::Edge { to: i as Cell, ..*edge })?.is_none() {
                    outgoing[j].push(i);
                    incoming[i].push(j);
                }
            }
        }
        Ok(Self {
            incoming,
            outgoing,
            blocked,
        })
    }
    /// Iterative Kosaraju traversal. Large winding corridors must not
    /// consume native stack proportional to the number of floor spans.
    fn components(&self) -> Vec<Option<usize>> {
        let n = self.blocked.len();
        let mut order = Vec::with_capacity(n);
        let mut visited = self.blocked.clone();
        let mut frames = Vec::new();
        for first in 0..n {
            if visited[first] {
                continue;
            }
            visited[first] = true;
            frames.push((first, 0usize));
            while let Some((i, k)) = frames.last_mut() {
                if let Some(&next) = self.outgoing[*i].get(*k) {
                    *k += 1;
                    if !visited[next] {
                        visited[next] = true;
                        frames.push((next, 0));
                    }
                } else {
                    order.push(*i);
                    frames.pop();
                }
            }
        }
        let mut work = Vec::new();
        let mut members = Vec::new();
        let mut ids = vec![None; n];
        for first in order.into_iter().rev() {
            if ids[first].is_some() {
                continue;
            }
            work.push(first);
            ids[first] = Some(first);
            let mut lowest = first;
            while let Some(i) = work.pop() {
                members.push(i);
                lowest = lowest.min(i);
                for &prev in &self.incoming[i] {
                    if ids[prev].is_none() {
                        ids[prev] = Some(first);
                        work.push(prev);
                    }
                }
            }
            for i in members.drain(..) {
                ids[i] = Some(lowest);
            }
        }
        ids
    }
}

#[derive(Default)]
struct Region {
    cells: usize,
    min: Point,
    max: Point,
    outgoing: BTreeSet<usize>,
    incoming: BTreeSet<usize>,
}

impl Mesh {
    /// Regions include currently open links and scheduled rides whose
    /// platforms are enabled. A controller proof still needs actual motion.
    pub fn regions(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        profile: &str,
        actor: Option<&str>,
        from: Option<Point>,
        (offset, limit): (usize, usize),
    ) -> Result<Value> {
        if !(1..=256).contains(&limit) {
            return Err("navigation page limit 1–256".into());
        }
        let v = View::new(self, terrain, physics, profile, actor)?;
        let start = match (actor, from) {
            (Some(id), None) => Some(v.profile().check_actor(physics, id)?),
            (None, Some(p)) if finite(p) => Some(p),
            (None, None) => None,
            _ => return Err("choose one navigation start: actor or from:[x,y,z]".into()),
        };
        let network = Network::collect(&v)?;
        let labels = network.components();
        let mut regions = BTreeMap::<usize, Region>::new();
        let mut blocked = 0;
        let [sx, sz] = v.layer.grid.spacing;
        for (i, &key) in labels.iter().enumerate() {
            let Some(id) = key else {
                blocked += 1;
                continue;
            };
            let point = v.layer.spans[i].at;
            let row = regions.entry(id).or_default();
            if row.cells == 0 {
                row.min = point;
                row.max = point;
            }
            row.cells += 1;
            for (k, &x) in point.iter().enumerate() {
                row.min[k] = row.min[k].min(x);
                row.max[k] = row.max[k].max(x);
            }
            for &next in &network.outgoing[i] {
                let dst = labels[next].unwrap();
                if id != dst {
                    row.outgoing.insert(dst);
                }
            }
            for &prev in &network.incoming[i] {
                let src = labels[prev].unwrap();
                if id != src {
                    row.incoming.insert(src);
                }
            }
        }
        let root = start
            .and_then(|p| v.layer.pick(p))
            .and_then(|id| labels[id as usize]);
        let mut seen = BTreeSet::new();
        let mut stack: Vec<_> = root.into_iter().collect();
        let mut reachable_cells = 0;
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                reachable_cells += regions[&id].cells;
                stack.extend(&regions[&id].outgoing);
            }
        }
        let total = regions.len();
        if offset > total {
            return Err("navigation offset beyond end".into());
        }
        let end = (offset + limit).min(total);
        let mut rows = vec![];
        for (&id, row) in regions.iter().skip(offset).take(limit) {
            let [x, y, z] = row.min;
            let [a, b, c] = row.max;
            rows.push(json!({"id":id,"example":v.at(id as Cell),"cells":row.cells,
                "horizontalArea":sx*sz*row.cells as f32,"bounds":[x-sx*0.5,y,z-sz*0.5,a+sx*0.5,b,c+sz*0.5],
                "outgoing":row.outgoing,"incoming":row.incoming,"reachable":root.map(|_|seen.contains(&id))}));
        }
        let free = labels.len() - blocked;
        Ok(
            json!({"table":"regions","profile":profile,"actor":actor,"from":start,"startRegion":root,
            "meshRevision":self.revision,"navigationRevision":v.revision,"total":total,
            "freeCells":free,"blockedCells":blocked,"reachableCells":root.map(|_|reachable_cells),
            "unreachableCells":root.map(|_|free-reachable_cells),"unreachableRegions":root.map(|_|total-seen.len()),
            "offset":offset,"next":(end<total).then_some(end),"rows":rows}),
        )
    }
}
