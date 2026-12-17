//! Reverse Dijkstra on sparse directed corridor samples. Zero is not a vertex.
use super::*;
const INF: f32 = 1e20;
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Node {
    pos: V,
    floor: u32,
    head: u32,
    valid: u32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Edge {
    from: u32,
    to: u32,
    cost: f32,
    width: f32,
    flags: u32,
    open: u32,
    next: u32,
    link: u32,
    blocker: u32,
    attributes: u32,
}
#[repr(C)]
struct Field {
    goal: u32,
    profile: u32,
    region: u32,
    policy: u32,
    allow: u32,
    radius: f32,
    budget: u32,
    interval: u32,
    smoothing: f32,
    penalty: f32,
    threshold: f32,
    start: u32,
    status: u32,
    revision: u32,
    hits: u32,
    invalidations: u32,
    expansions: u32,
    work: u32,
    visits: u32,
    dist: [f32; C + 1],
    link: [u32; C + 1],
    done: [u8; C + 1],
    density: [f32; C + 1],
    prior: [u32; C + 1],
}
#[repr(C)]
pub struct Planner {
    n: u32,
    e: u32,
    revision: u32,
    cursor: u32,
    nav: psy::NavProfile,
    available: u32,
    blocked: u32,
    accepted: u32,
    nodes: [Node; C + 1],
    edges: [Edge; E + 1],
    field: [Field; F + 1],
    alias: [u32; F + 1],
}
fn reset(f: &mut Field, tick: u32, revision: u32, stale: bool) {
    f.dist.fill(INF);
    f.dist[f.goal as usize] = 0.;
    f.link.fill(0);
    f.done.fill(0);
    f.work = 0;
    f.visits = 0;
    f.revision = revision;
    f.status = if stale { INVALIDATED } else { PLANNING };
    f.start = tick;
    if stale {
        f.invalidations += 1
    }
}
impl Planner {
    pub fn compatible(&self, id: usize, profile: u32) -> bool {
        self.field[self.alias[id] as usize].profile == profile
    }
    fn invalidate(&mut self, tick: u32, link: u32, reopen: bool) {
        self.revision += 1;
        for field in &mut self.field[1..] {
            if field.goal == 0 {
                continue;
            }
            if link == 0 || reopen || field.status != MOVING || field.link.contains(&link) {
                reset(field, tick, self.revision, true);
            } else {
                field.revision = self.revision;
            }
        }
    }
    pub fn edit(&mut self, t: u32, tick: u32) -> Ack {
        if t == key("surface") {
            return self.import(tick);
        }
        if self.nav.profile != 0 && t != key("flowField") {
            return Err((18, self.nav.profile));
        }
        if t == key("nodes") {
            let p: [V; 32] = input("points");
            let floor: [u32; 32] = input("floors");
            let offset = idx("first");
            let n = idx("count");
            if offset + n > C + 1 {
                return Err((6, C as u32));
            }
            for j in 0..n {
                self.nodes[offset + j] = Node {
                    pos: p[j],
                    floor: floor[j],
                    valid: 1,
                    ..self.nodes[offset + j]
                };
            }
            self.n = self.n.max((offset + n - 1) as u32);
            self.invalidate(tick, 0, false);
            return Ok(self.revision);
        }
        if t == key("links") {
            let rows: [Row; 32] = input("rows");
            let masks: [u32; 32] = input("flags");
            let off = idx("first");
            let n = idx("count");
            if off + n > E + 1 {
                return Err((6, E as u32));
            }
            for j in 0..n {
                let [a, b, cost, width] = rows[j];
                let valid = |v: f32| {
                    v > 0.
                        && v <= C as f32
                        && v as usize as f32 == v
                        && self.nodes[v as usize].valid != 0
                };
                if !valid(a) || !valid(b) || a == b || cost <= 0. || width <= 0. || cost > 100000. {
                    return Err((7, (off + j) as u32));
                }
            }
            for j in 0..n {
                let [a, b, cost, width] = rows[j];
                self.edges[off + j] = Edge {
                    from: a as u32,
                    to: b as u32,
                    cost,
                    width,
                    flags: masks[j],
                    open: 1,
                    next: 0,
                    ..Default::default()
                };
            }
            self.e = self.e.max((off + n - 1) as u32);
            for node in &mut self.nodes[..=self.n as usize] {
                node.head = 0
            }
            for i in (1..=self.e as usize).rev() {
                let edge = &mut self.edges[i];
                if edge.to == 0 {
                    continue;
                }
                let head = &mut self.nodes[edge.to as usize].head;
                edge.next = *head;
                *head = i as u32;
            }
            self.invalidate(tick, 0, false);
            return Ok(self.revision);
        }
        if t == key("link") {
            let id = idx("id");
            let open = u("open");
            if self.edges[id].from == 0 {
                return Err((7, id as u32));
            }
            if open != self.edges[id].open {
                self.edges[id].open = open;
                self.invalidate(tick, id as u32, open != 0)
            }
            return Ok(self.revision);
        }
        if t != key("flowField") {
            return Err((20, t));
        }
        let id = idx("field");
        let goal = idx("goal");
        let profile = u("profile");
        if self.nodes[goal].valid == 0 {
            return Err((7, goal as u32));
        }
        if self.nav.profile != 0
            && (self.nav.profile != profile || f("radius") > self.nav.radius + 0.0001)
        {
            return Err((5, self.nav.profile));
        }
        let region = u("region");
        let policy = u("policy");
        let radius = f("radius");
        let allow = u("allow");
        let interval = u("interval");
        let smoothing = f("smoothing");
        let penalty = f("penalty");
        let threshold = f("threshold");
        for k in 1..=F {
            let field = &mut self.field[k];
            if field.goal == goal as u32
                && field.profile == profile
                && field.region == region
                && field.policy == policy
                && field.radius == radius
                && field.allow == allow
                && field.interval == interval
                && field.smoothing == smoothing
                && field.penalty == penalty
                && field.threshold == threshold
            {
                field.hits += 1;
                self.alias[id] = k as u32;
                return Ok(k as u32);
            }
        }
        // Reuse a cache row only when there are no remaining public aliases to it.
        let Some(k) = (1..=F).find(|k| !(1..=F).any(|i| i != id && self.alias[i] == *k as u32))
        else {
            return Err((6, F as u32));
        };
        self.alias[id] = k as u32;
        let p = &mut self.field[k];
        p.goal = goal as u32;
        p.profile = profile;
        p.region = region;
        p.policy = policy;
        p.allow = allow;
        p.radius = radius;
        p.budget = u("budget");
        p.interval = interval;
        p.smoothing = smoothing;
        p.penalty = penalty;
        p.threshold = threshold;
        p.hits = 0;
        p.invalidations = 0;
        p.expansions = 0;
        p.prior.fill(0);
        p.density.fill(0.);
        reset(p, tick, self.revision, false);
        Ok(k as u32)
    }
    fn expand(&mut self, k: usize) {
        let p = &mut self.field[k];
        let mut best = INF;
        let mut v = 0;
        for j in 1..=self.n as usize {
            if p.done[j] == 0 && p.dist[j] < best {
                best = p.dist[j];
                v = j
            }
        }
        if v == 0 {
            p.status = MOVING;
            return;
        }
        p.done[v] = 1;
        p.visits += 1;
        p.expansions += 1;
        p.work += 1;
        let mut link = self.nodes[v].head;
        while link != 0 {
            let edge = &self.edges[link as usize];
            let j = edge.from as usize;
            if edge.open != 0
                && edge.width >= 2. * p.radius
                && edge.flags & !p.allow == 0
                && p.done[j] == 0
            {
                let extra = (p.penalty * p.density[v]).min(p.penalty);
                // A cost for leaving the last tree makes route changes hysteretic.
                let change = if p.prior[j] != 0 && p.prior[j] != link {
                    p.threshold
                } else {
                    0.
                };
                let candidate = best + edge.cost + extra + change;
                if candidate < p.dist[j] || (candidate == p.dist[j] && link < p.link[j]) {
                    p.dist[j] = candidate;
                    p.link[j] = link;
                }
            }
            link = edge.next;
        }
    }
    pub fn advance(&mut self, tick: u32, members: &[Member; N + 1], ids: &[u32]) {
        let mut pending = 0;
        for k in 1..=F {
            let p = &mut self.field[k];
            p.work = 0;
            if p.goal == 0 {
                continue;
            }
            if self.nodes[p.goal as usize].valid == 0 && tick > p.start {
                p.status = UNREACHABLE;
                continue;
            }
            if p.status == INVALIDATED && tick > p.start {
                p.status = PLANNING
            }
            if p.status == MOVING && p.interval != 0 && tick - p.start >= p.interval {
                let mut qty = [0u32; C + 1];
                for &i in ids {
                    let m = &members[i as usize];
                    if m.enabled != 0 && self.alias[m.field as usize] == k as u32 {
                        qty[m.cell as usize] += 1
                    }
                }
                for (j, &n) in qty[..=self.n as usize].iter().enumerate() {
                    p.density[j] += p.smoothing * (n as f32 / 4. - p.density[j]);
                }
                p.prior.copy_from_slice(&p.link);
                reset(p, tick, self.revision, false);
            }
            if p.status == PLANNING {
                pending += 1
            }
        }
        // Per-field allowances also share this global round-robin budget.
        let mut remaining = 24;
        while remaining > 0 && pending > 0 {
            self.cursor = self.cursor % F as u32 + 1;
            let k = self.cursor as usize;
            let p = &self.field[k];
            if p.status != PLANNING || p.work >= p.budget {
                continue;
            }
            self.expand(k);
            remaining -= 1;
            let p = &self.field[k];
            if p.status != PLANNING || p.work >= p.budget {
                pending -= 1
            }
        }
    }
    pub fn route(&self, m: &mut Member, g: &Group, dest: V) -> (V, u32) {
        let p = &self.field[self.alias[g.field as usize] as usize];
        m.field = g.field;
        if p.status == INVALIDATED || p.goal == 0 {
            m.next = 0;
            return (m.pos, INVALIDATED);
        }
        if p.radius < m.radius - 0.0001 || p.profile != g.profile {
            m.next = 0;
            return (m.pos, OVERSIZE);
        }
        if self.nodes[p.goal as usize].valid == 0
            || m.cell != 0 && self.nodes[m.cell as usize].valid == 0
        {
            m.next = 0;
            return (m.pos, UNREACHABLE);
        }
        if m.cell == 0 {
            let mut best = INF;
            for j in 1..=self.n as usize {
                if self.nodes[j].valid == 0 {
                    continue;
                }
                let d = sub(self.nodes[j].pos, m.pos);
                let score = dot(d, d);
                if score < best {
                    m.cell = j as u32;
                    best = score;
                }
            }
        }
        if m.next != 0 {
            let d = sub(self.nodes[m.next as usize].pos, m.pos);
            if length(if g.volume != 0 { d } else { flat(d) }) <= g.limits[3].max(0.12) {
                m.cell = m.next;
                m.next = 0;
            }
        }
        let j = m.cell as usize;
        if p.done[j] == 0 {
            m.next = 0;
            return (
                m.pos,
                if p.status == MOVING {
                    UNREACHABLE
                } else {
                    PLANNING
                },
            );
        }
        if m.cell == p.goal {
            m.next = 0;
            return (dest, MOVING);
        }
        let edge = self.edges[p.link[j] as usize];
        if edge.open == 0 || edge.from != m.cell {
            m.next = 0;
            return (m.pos, INVALIDATED);
        }
        m.next = edge.to;
        let pos = self.nodes[edge.to as usize].pos;
        let delta = sub(pos, m.pos);
        m.remaining =
            length(if g.volume != 0 { delta } else { flat(delta) }) + p.dist[edge.to as usize];
        (pos, MOVING)
    }
    pub fn inspect(&self, w: &World, t: u32) {
        if t == key("surfaceInfo") {
            let p = &self.nav;
            output("tick", p.tick);
            output("profile", p.profile);
            output("cells", p.cell_count);
            output("edges", p.edge_count);
            output("links", p.link_count);
            output("accepted", self.accepted);
            output("available", self.available);
            output("blocked", self.blocked);
            output("revision", self.revision);
            output("radius", p.radius);
            output("height", p.body_height);
            output("staticRevision", p.static_revision);
            output("liveRevision", p.live_revision);
            return;
        }
        if t == key("edge") {
            let edge = &self.edges[idx("id")];
            output("source", edge.from);
            output("target", edge.to);
            output("open", edge.open);
            output("cost", edge.cost);
            output("width", edge.width);
            output("link", edge.link);
            output("blocker", edge.blocker);
            output("flags", edge.attributes);
            return;
        }
        let k = self.alias[idx("field")] as usize;
        let p = &self.field[k];
        output("revision", p.revision);
        if t == key("flowCell") {
            let j = idx("id");
            let done = p.done[j] != 0;
            let status = if done {
                if j as u32 == p.goal { ARRIVED } else { MOVING }
            } else if p.status == MOVING {
                UNREACHABLE
            } else {
                p.status
            };
            let next = if done {
                self.edges[p.link[j] as usize].to
            } else {
                0
            };
            output("status", status);
            output("distance", if done { p.dist[j] } else { -1. });
            output("link", if done { p.link[j] } else { 0 });
            output("next", next);
            let node = self.nodes[j];
            output("point", node.pos);
            output("floor", node.floor);
            output("density", p.density[j]);
            output(
                "direction",
                if next != 0 {
                    unit(sub(self.nodes[next as usize].pos, node.pos))
                } else {
                    ZERO
                },
            );
            output("settled", done as u32);
            return;
        }
        output("field", k as u32);
        output("status", p.status);
        output("goal", p.goal);
        output(
            "age",
            if p.status == MOVING {
                0
            } else {
                w.tick.saturating_sub(p.start)
            },
        );
        output("hits", p.hits);
        output("expansions", p.expansions);
        output("invalidations", p.invalidations);
        output("work", p.work);
        output(
            "waiting",
            self.field
                .iter()
                .filter(|q| q.status == PLANNING || q.status == INVALIDATED)
                .count() as u32,
        );
        output(
            "shared",
            w.group[1..]
                .iter()
                .filter(|g| g.active != 0 && self.alias[g.field as usize] == k as u32)
                .count() as u32,
        );
    }
}

// A complete import is one atomic host invocation. All indices in package
// queries use one-based handles. External support and door keys pass through.
impl Planner {
    fn import(&mut self, tick: u32) -> Ack {
        let index = idx("index");
        let ignore = u("ignore");
        let flags = if u("baked") != 0 { psy::NAV_BAKED } else { 0 };
        if flags != 0 && ignore != 0 {
            return Err((4, ignore));
        }
        let mut profile = [psy::NavProfile::default()];
        if psy::navigation(0, 0, psy::NAV_BAKED, index, &mut profile) != 1 {
            return Err((17, index as u32));
        }
        let token = profile[0].profile;
        // Prevent an active handle from being silently rebound to another map.
        if self.n != 0 && self.nav.profile != token {
            return Err((18, self.nav.profile));
        }
        if psy::navigation(token, ignore, flags, 0, &mut profile) != 1 {
            return Err((17, token));
        }
        let p = profile[0];
        if p.cell_count > C as u32 {
            return Err((6, p.cell_count));
        }
        if p.edge_count > E as u32 {
            return Err((6, p.edge_count));
        }
        if p.link_count > 32 {
            return Err((6, p.link_count));
        }
        if self.nav.static_revision == p.static_revision
            && self.nav.live_revision == p.live_revision
            && self.nav.profile == token
        {
            self.nav = p;
            return Ok(token);
        }
        let mut doors = [psy::NavLink::default(); 32];
        let nl = psy::navigation(token, ignore, flags, 0, &mut doors);
        assert_eq!(nl, p.link_count as usize);
        self.n = p.cell_count;
        self.e = p.edge_count;
        self.nav = p;
        self.nodes.fill(Node::default());
        self.edges.fill(Edge::default());
        self.available = 0;
        self.blocked = 0;
        self.accepted = 0;
        let mut cells = [psy::NavCell::default(); 128];
        let mut start = 0;
        while start < self.n as usize {
            let n = psy::navigation(token, ignore, flags, start, &mut cells);
            assert!(n > 0);
            for cell in &cells[..n] {
                let free = (cell.flags & psy::NAV_BLOCKED == 0) as u32;
                self.available += free;
                self.nodes[cell.cell as usize + 1] = Node {
                    pos: cell.floor,
                    floor: cell.support,
                    valid: free,
                    head: 0,
                };
            }
            start += n
        }
        let mut edges = [psy::NavEdge::default(); 128];
        start = 0;
        while start < self.e as usize {
            let n = psy::navigation(token, ignore, flags, start, &mut edges);
            assert!(n > 0);
            for (j, edge) in edges[..n].iter().enumerate() {
                let from = edge.from + 1;
                let to = edge.to + 1;
                let mut width = p.clearance_radius * 2.;
                if edge.link != 0 {
                    if let Some(link) = doors[..nl].iter().find(|x| x.id == edge.link) {
                        width = link.width
                    }
                }
                let free = edge.flags & psy::NAV_BLOCKED == 0
                    && self.nodes[from as usize].valid != 0
                    && self.nodes[to as usize].valid != 0;
                self.accepted += free as u32;
                self.blocked += (!free) as u32;
                let index = (start + j + 1) as u32;
                self.edges[index as usize] = Edge {
                    from,
                    to,
                    cost: (edge.cost_mm.max(1) as f32) * 0.001,
                    width,
                    flags: 0,
                    open: free as u32,
                    next: self.nodes[to as usize].head,
                    link: edge.link,
                    blocker: edge.blocked_by,
                    attributes: edge.flags,
                };
                self.nodes[to as usize].head = index;
            }
            start += n
        }
        self.invalidate(tick, 0, true);
        Ok(token)
    }
}
