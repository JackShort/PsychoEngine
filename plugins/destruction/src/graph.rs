//! Deterministic connected components and preallocated collider selection.
use super::*;

pub fn low(n: u32) -> u32 {
    if n >= 32 { u32::MAX } else { (1 << n) - 1 }
}
pub fn take(x: &mut u32) -> usize {
    let i = x.trailing_zeros() as usize;
    *x &= x.wrapping_sub(1);
    i
}

#[derive(Copy, Clone, Default, PartialEq, Eq)]
pub struct Flags(pub [u32; 3]);
impl Flags {
    pub fn load(id: u32, k: u32) -> Self {
        Self(rows(id, LINKS, k))
    }
    pub fn save(self, id: u32, k: u32) {
        put(id, LINKS, k, &self.0)
    }
    pub fn has(&self, i: usize) -> bool {
        self.0[i / 32] & (1 << (i % 32)) != 0
    }
    pub fn mark(&mut self, i: usize, yes: bool) {
        if yes {
            self.0[i / 32] |= 1 << (i % 32)
        } else {
            self.0[i / 32] &= !(1 << (i % 32))
        }
    }
    pub fn count(&self) -> u32 {
        self.0.iter().map(|w| w.count_ones()).sum()
    }
    pub fn changed(&self, other: Self) -> Self {
        Self(core::array::from_fn(|i| self.0[i] ^ other.0[i]))
    }
}

pub struct Layout {
    pub owners: [u32; N],
    pub supported: u32,
    pub count: u32,
}
pub struct Graph {
    pub id: u32,
    pub n: usize,
    pub bits: u32,
    pub b: usize,
    pub bonds: [u32; B],
    pub edge: [u32; B],
    pub hold: [u32; N],
    pub free: bool,
    pub rate: u32,
    pub limit: u32,
    pub masks: [u32; P],
    pub pool: [u32; P],
    pub len: usize,
}
impl Graph {
    pub fn load(id: u32) -> Self {
        let n = read(id, COLLECTION, key("count"));
        Self {
            id,
            n: n as usize,
            bits: low(n),
            b: read(id, COLLECTION, key("bonds")) as usize,
            bonds: rows(id, LINKS, key("id")),
            edge: rows(id, LINKS, key("edge")),
            hold: rows(id, COLLECTION, key("hold")),
            free: read(id, COLLECTION, key("free")) != 0,
            rate: read(id, COLLECTION, key("rate")),
            limit: read(id, COLLECTION, key("active")),
            masks: rows(id, STATE, key("members")),
            pool: rows(id, STATE, key("bodies")),
            len: read(id, STATE, key("poolSize")) as usize,
        }
    }

    pub fn owners(&self) -> [u32; N] {
        rows(self.id, STATE, key("now"))
    }
    pub fn planned(&self) -> [u32; N] {
        rows(self.id, STATE, key("next"))
    }
    pub fn index(&self, k: u32) -> Option<usize> {
        self.bonds[..self.b].iter().position(|x| *x == k)
    }
    pub fn valid(&self, mask: u32) -> bool {
        mask != 0 && mask & !self.bits == 0
    }
    pub fn validate(&self) -> Result<(), u32> {
        let revision = read(self.id, COLLECTION, key("revision"));
        if revision == 0 || self.n == 0 || self.n > N || self.b > B || self.len > P {
            return Err(MALFORMED);
        }
        let ids: [u32; N] = rows(self.id, COLLECTION, key("part"));
        for i in 0..self.n {
            if ids[i] == 0 || ids[..i].contains(&ids[i]) {
                return Err(MALFORMED);
            }
            if self.hold[i] != 0
                && (self.hold[..i].contains(&self.hold[i])
                    || self.pool[..self.len].contains(&self.hold[i]))
            {
                return Err(CONFLICT);
            }
        }
        for i in 0..self.len {
            if !self.valid(self.masks[i])
                || self.pool[i] == 0
                || self.pool[..i].contains(&self.pool[i])
                || self.masks[..i].contains(&self.masks[i])
            {
                return Err(MALFORMED);
            }
        }
        let limits: [f32; B] = rows(self.id, LINKS, key("threshold"));
        for i in 0..self.b {
            if !self.valid(self.edge[i])
                || self.edge[i].count_ones() != 2
                || self.bonds[i] == 0
                || (i > 0 && self.bonds[i] <= self.bonds[i - 1])
                || limits[i] <= 0.
            {
                return Err(MALFORMED);
            }
        }
        Ok(())
    }

    pub fn solve(&self, failed: Flags, pins: u32) -> Result<Layout, u32> {
        if pins & !self.bits != 0 || (pins != 0 && self.free) {
            return Err(CONFLICT);
        }
        // Adjacency is built once per candidate, independent of insertion order.
        let mut edges = [0; N];
        for k in 0..self.b {
            if failed.has(k) {
                continue;
            }
            let mut e = self.edge[k];
            if e.count_ones() != 2 {
                return Err(MALFORMED);
            }
            let i = take(&mut e);
            let j = take(&mut e);
            edges[i] |= 1 << j;
            edges[j] |= 1 << i;
        }
        let mut layout = Layout {
            owners: [0; N],
            supported: 0,
            count: 0,
        };
        let mut unseen = self.bits;
        while unseen != 0 {
            let mut component = 0u32;
            let mut frontier = unseen & unseen.wrapping_neg();
            while frontier != 0 {
                let i = take(&mut frontier);
                component |= 1 << i;
                frontier |= edges[i] & !component;
            }
            unseen &= !component;
            if component & pins != 0 {
                layout.supported |= component;
                while component != 0 {
                    let i = take(&mut component);
                    if self.hold[i] == 0 {
                        return Err(MISSING);
                    }
                    layout.owners[i] = self.hold[i];
                }
            } else {
                layout.count += 1;
                if layout.count > self.limit {
                    return Err(LIMIT);
                }
                let which = self.masks[..self.len]
                    .iter()
                    .position(|x| *x == component)
                    .ok_or(POOL)?;
                while component != 0 {
                    layout.owners[take(&mut component)] = self.pool[which]
                }
            }
        }
        Ok(layout)
    }
    pub fn initial(&self) -> (Flags, u32) {
        if read(self.id, STATE, key("effective")) != 0 {
            (
                Flags(rows(self.id, STATE, key("plan"))),
                read(self.id, STATE, key("planPins")),
            )
        } else {
            (
                Flags::load(self.id, key("failed")),
                read(self.id, STATE, key("pins")),
            )
        }
    }

    pub fn next(&self, current: Flags, goal: Flags) -> Flags {
        let mut step = current;
        let mut budget = self.rate;
        for i in 0..self.b {
            if current.has(i) != goal.has(i) {
                step.mark(i, goal.has(i));
                budget -= 1;
                if budget == 0 {
                    break;
                }
            }
        }
        step
    }

    pub fn preflight(&self, goal: Flags, pins: u32, restore: bool) -> Result<(), u32> {
        // Validate every intermediate partition before accepting a cascade.
        let (now, _) = self.initial();
        if restore || now.changed(goal).count() <= self.rate {
            self.solve(goal, pins)?;
            return Ok(());
        }
        partition::preflight(self, now, goal, pins)
    }
}

/// Pose of the original collection frame, optionally attached to a support.
/// Per-owner offsets and rotations are applied separately by Poses::read.
pub fn transform(id: u32) -> (V, Q) {
    let p: V = scalar(id, COLLECTION, key("rest"));
    let q: Q = scalar(id, COLLECTION, key("rotation"));
    let parent = read(id, COLLECTION, key("support"));
    if parent != 0 {
        if let Some(body) = psy::body(parent) {
            return (
                plus(body.translation, rotate(body.rotation, p)),
                multiply(body.rotation, q),
            );
        }
    }
    (p, q)
}
pub fn multiply(a: Q, b: Q) -> Q {
    let x = [a[0], a[1], a[2]];
    let y = [b[0], b[1], b[2]];
    let v = plus(plus(sign(x, b[3]), sign(y, a[3])), cross(x, y));
    [v[0], v[1], v[2], a[3] * b[3] - dot(x, y)]
}

pub struct Poses {
    pub origin: [V; N],
    pub rotation: [Q; N],
}
impl Poses {
    pub fn read(g: &Graph, owners: [u32; N]) -> Self {
        let (t, q) = transform(g.id);
        let mut out = Self {
            origin: [t; N],
            rotation: [q; N],
        };
        // A conservative restore envelope may have a different centre
        // and orientation from the collider fitted inside it.
        let explicit = read(g.id, COLLECTION, key("holderFrames")) != 0;
        let local: [V; N] = if explicit {
            rows(g.id, COLLECTION, key("holderPivot"))
        } else {
            rows(g.id, COLLECTION, key("local"))
        };
        let held: [Q; N] = if explicit {
            rows(g.id, COLLECTION, key("holderRotation"))
        } else {
            [[0., 0., 0., 1.]; N]
        };
        let centre: [V; P] = rows(g.id, STATE, key("centre"));
        let orientation: [Q; P] = rows(g.id, STATE, key("orientation"));
        for i in 0..g.n {
            let actor = owners[i];
            if actor == 0 {
                continue;
            }
            if let Some(previous) = owners[..i].iter().position(|x| *x == actor) {
                out.origin[i] = out.origin[previous];
                out.rotation[i] = out.rotation[previous];
                continue;
            }
            if let Some(body) = psy::body(actor) {
                out.rotation[i] = body.rotation;
                let c = if actor == g.hold[i] {
                    if explicit {
                        let [x, y, z, w] = held[i];
                        out.rotation[i] = multiply(body.rotation, [-x, -y, -z, w]);
                    }
                    local[i]
                } else if let Some(j) = g.pool[..g.len].iter().position(|x| *x == actor) {
                    let [x, y, z, w] = orientation[j];
                    out.rotation[i] = multiply(body.rotation, [-x, -y, -z, w]);
                    centre[j]
                } else {
                    continue;
                };
                out.origin[i] = sub(body.translation, rotate(out.rotation[i], c));
            }
        }
        out
    }
    pub fn world(&self, i: usize, p: V) -> V {
        plus(self.origin[i], rotate(self.rotation[i], p))
    }
}
/// Breadth first search over the same committed topology used by the solver.
/// Joint order is canonical by stable key. A path contains the queried part
/// and anchor, and the joins in order, padded with zeros.
pub fn support(id: u32) {
    let g = Graph::load(id);
    let ids: [u32; N] = rows(id, COLLECTION, key("part"));
    let seek = number(key("part"));
    let mut queue = [0; N];
    let mut previous = [0; N];
    let mut incoming = [0; N];
    let mut path = [0; N];
    let mut bonds = [0; N];
    let mut visited = 0u32;
    let mut count = 0;
    let mut anchor = 0;
    let mut group = 0;
    let pins = read(id, STATE, key("pins"));
    let failed = Flags::load(id, key("failed"));
    if let Some(root) = ids[..g.n].iter().position(|x| *x == seek && seek != 0) {
        group = 1 << root;
        visited = group;
        queue[0] = root;
        let mut write = 1;
        let mut cursor = 0;
        while cursor < write {
            let i = queue[cursor];
            let bit = 1 << i;
            cursor += 1;
            if pins & bit != 0 && anchor == 0 {
                anchor = ids[i];
                let mut j = i;
                loop {
                    path[count] = ids[j];
                    count += 1;
                    if j == root {
                        break;
                    }
                    bonds[count - 1] = incoming[j];
                    j = previous[j];
                }
                path[..count].reverse();
                bonds[..count - 1].reverse();
            }
            for k in 0..g.b {
                if failed.has(k) || g.edge[k] & bit == 0 {
                    continue;
                }
                let other = g.edge[k] & g.bits & !visited;
                if other == 0 {
                    continue;
                }
                let j = other.trailing_zeros() as usize;
                previous[j] = i;
                incoming[j] = g.bonds[k];
                queue[write] = j;
                write += 1;
                visited |= 1 << j;
            }
        }
    }
    bit(key("available"), group != 0);
    bit(key("supported"), anchor != 0);
    result(key("part"), seek);
    result(key("group"), group);
    result(key("anchor"), anchor);
    result(key("count"), count as u32);
    result(key("parts"), path);
    result(key("bonds"), bonds);
    result(key("reachable"), visited);
    result(key("pins"), pins & visited);
    result(key("topology"), read(id, STATE, key("topology")));
}
