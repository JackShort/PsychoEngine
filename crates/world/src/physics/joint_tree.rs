//! Exact solve for joints that form trees.
//!
//! Passes over joints carry a load one joint further each time. A long chain
//! or a heavy body on a light one takes hundreds of them, and what is left
//! when they end can add energy. Where joints form no loop, all their rows can
//! be solved at once instead: from the ends of the tree each joint is folded
//! into the inverse mass of the body before it, and the impulses follow on the
//! way back. That takes time in proportion to the number of joints.
//!
//! A stop, motor or spring takes part while it pushes below its bounds. If a
//! step would lead past a bound, it ends there and the next one leaves that row
//! as it is. Contacts and joints that close a loop stay with the passes, and so
//! does finding which stops push. Both have the same solution, so they can take
//! turns.
use super::joint_solver::{JointRow, RowKind};
use super::solver_types::{LocalPair, SolverBody, pair_mut};

/// Linear and angular directions of a body.
const DIRECTIONS: usize = 6;
/// Most rows of one joint: a hinge with a motor, a spring and a stop.
const ROWS: usize = 8;
/// How a body moves with an impulse or the rows of a joint with a body.
type Mass = [[f64; DIRECTIONS]; DIRECTIONS];
type Sides = [[f64; DIRECTIONS]; ROWS];
pub(super) type Block = [[f64; ROWS]; ROWS];
const ZERO: Block = [[0.; ROWS]; ROWS];
const NO_MASS: Mass = [[0.; DIRECTIONS]; DIRECTIONS];
const NO_SIDES: Sides = [[0.; DIRECTIONS]; ROWS];
const NOBODY: u32 = u32::MAX;
/// Softness of rows that have none, as a share of a joint's own resistance. It
/// keeps joints that hold the same body twice from dividing by zero.
const LEAST_SOFTNESS: f64 = 1.0e-9;
/// Steps of one solve that may end at a bound.
const STEPS: usize = 4;

/// The rows of one joint that take part.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    joint: u32,
    pair: LocalPair,
    /// Whether each of the two bodies can move.
    moves: [bool; 2],
    rows: [u32; ROWS],
    count: usize,
}

/// A joint of the tree with what the solve keeps for it.
#[derive(Clone, Debug)]
struct Link {
    held: Held,
    /// Its place in the list of joints.
    index: u32,
    /// The body nearer to the root, and the other one unless it cannot move.
    parent: u32,
    child: u32,
    /// How each row moves with the linear and angular velocity of both.
    to_parent: Sides,
    to_child: Sides,
    soft: Block,
    inverse: Block,
    /// What an impulse at this joint does to the parent, with all joints
    /// further out held.
    carry: [[f64; ROWS]; DIRECTIONS],
    /// How far the rows are from their targets, then the impulses to add.
    rest: [f64; ROWS],
}

/// The trees of an island. Holds nothing that outlives a tick.
#[derive(Clone, Debug, Default)]
pub(super) struct JointTree {
    held: Vec<Held>,
    planned: Vec<Held>,
    /// Joints in the order of a walk from the roots.
    links: Vec<Link>,
    /// Whether every row is rigid.
    all_rigid: bool,
    /// Whether a joint of this island is known to close a loop.
    loops: bool,
    /// Whether `links` hold the softness of the rows, or none.
    ready: Option<bool>,
    start: Vec<u32>,
    touching: Vec<u32>,
    walk: Vec<u32>,
    /// The place of a joint, its parent and its child, in the order of the walk.
    order: Vec<[u32; 3]>,
    mass: Vec<Mass>,
    /// The inverse inertia that the rows were built with.
    inertia: Vec<glam::DMat3>,
    push: Vec<[f64; DIRECTIONS]>,
}

/// How a row moves with the linear and angular velocity of `body`.
#[inline]
fn side(row: &JointRow, body: u32) -> [f64; DIRECTIONS] {
    let (n, r) = if body == row.pair.0 {
        (row.axis.n, row.axis.ra)
    } else {
        (-row.axis.n, -row.axis.rb)
    };
    [n.x, n.y, n.z, r.x, r.y, r.z]
}

#[inline]
fn dot(a: &[f64; DIRECTIONS], b: &[f64; DIRECTIONS]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3] + a[4] * b[4] + a[5] * b[5]
}

/// The inverse of the first `N` rows and columns of a symmetric matrix, or
/// nothing if it is not positive.
fn invert<const N: usize>(m: &Block) -> Option<Block> {
    let mut lower = ZERO;
    let mut d = [0f64; ROWS];
    for i in 0..N {
        for j in 0..=i {
            let mut x = m[i][j];
            for k in 0..j {
                x -= lower[i][k] * lower[j][k] * d[k];
            }
            if i > j {
                lower[i][j] = x / d[j];
            } else if x > 1e-12 * m[i][i] {
                d[i] = x;
            } else {
                return None;
            }
        }
    }
    let mut out = ZERO;
    for column in 0..N {
        let mut y = [0f64; ROWS];
        y[column] = 1.;
        for i in column + 1..N {
            for k in column..i {
                y[i] -= lower[i][k] * y[k];
            }
        }
        for i in (0..N).rev() {
            y[i] /= d[i];
            for k in i + 1..N {
                y[i] -= lower[k][i] * y[k];
            }
            out[i][column] = y[i];
        }
    }
    Some(out)
}

/// Call a function with the number of rows as a constant.
macro_rules! with_rows {
    ($count:expr, $f:ident($($arg:expr),*)) => {
        match $count {
            1 => $f::<1>($($arg),*),
            2 => $f::<2>($($arg),*),
            3 => $f::<3>($($arg),*),
            4 => $f::<4>($($arg),*),
            5 => $f::<5>($($arg),*),
            6 => $f::<6>($($arg),*),
            7 => $f::<7>($($arg),*),
            _ => $f::<8>($($arg),*),
        }
    };
}

/// The softness of a joint's rows as the passes have it: the pin gives by its
/// own resistance, and the turning rows by theirs with the pin held.
fn softness<const N: usize>(held: &Held, rows: &[JointRow], bodies: &[SolverBody], bias: bool) -> Block {
    let row = |r: usize| &rows[held.rows[r] as usize];
    let mut out = ZERO;
    for (r, line) in out.iter_mut().enumerate().take(N) {
        line[r] = LEAST_SOFTNESS * row(r).axis.inv_mass + row(r).gamma;
    }
    if !bias {
        return out;
    }
    let mass = |i: u32| if bodies[i as usize].dynamic { bodies[i as usize].mass_inv } else { 0. };
    let sum = mass(held.pair.0) + mass(held.pair.1);
    let mut own = ZERO;
    for r in 0..N {
        for c in 0..=r {
            let (x, y) = (&row(r).axis, &row(c).axis);
            own[r][c] = sum * x.n.dot(y.n) + x.ra.dot(y.ia) + x.rb.dot(y.ib);
            own[c][r] = own[r][c];
        }
    }
    let first = held.rows[0] as usize;
    let rigid = |r: usize| row(r).kind == RowKind::Rigid;
    let pin = (0..N).take_while(|&r| rigid(r) && !row(r).axis.is_angular()).count();
    // The passes hold the pin only where it leads the rows of its joint.
    let leads = first == 0 || rows[first - 1].joint_index != held.joint;
    let pinned = match pin {
        2 if leads && N > 2 => invert::<2>(&own),
        3 if leads && N > 3 => invert::<3>(&own),
        _ => None,
    };
    for r in 0..N {
        let soft = &row(r).softness;
        let ratio = soft.impulse_scale / soft.mass_scale;
        for c in 0..N {
            let block = rigid(r) && rigid(c) && row(r).axis.is_angular() == row(c).axis.is_angular();
            if ratio == 0. || !(block || r == c) {
                continue;
            }
            let mut x = own[r][c];
            if let Some(held) = pinned.filter(|_| r >= pin) {
                for i in 0..pin {
                    for k in 0..pin {
                        x -= row(0).softness.mass_scale * own[r][i] * held[i][k] * own[c][k];
                    }
                }
            }
            out[r][c] += ratio * x;
        }
    }
    out
}

/// The softness of all rows of one joint, given on their own.
pub(super) fn own_softness(pair: LocalPair, rows: &[JointRow], bodies: &[SolverBody]) -> Block {
    let count = rows.len().min(ROWS);
    let held = Held {
        joint: rows[0].joint_index,
        pair,
        moves: [true; 2],
        rows: std::array::from_fn(|r| r as u32),
        count,
    };
    with_rows!(count, softness(&held, rows, bodies, true))
}

/// Fold a joint and everything further out into the inverse mass of its parent.
fn fold<const N: usize>(link: &mut Link, mass: &mut [Mass]) -> bool {
    let mut resist = link.soft;
    if link.child != NOBODY {
        let far = &mass[link.child as usize];
        for c in 0..N {
            let moved: [f64; DIRECTIONS] = std::array::from_fn(|i| dot(&far[i], &link.to_child[c]));
            for r in 0..N {
                resist[r][c] += dot(&link.to_child[r], &moved);
            }
        }
    }
    let near = &mut mass[link.parent as usize];
    let moved: [[f64; DIRECTIONS]; N] =
        std::array::from_fn(|r| std::array::from_fn(|i| dot(&near[i], &link.to_parent[r])));
    for r in 0..N {
        for c in 0..N {
            resist[r][c] += dot(&link.to_parent[r], &moved[c]);
        }
    }
    let Some(inverse) = invert::<N>(&resist) else { return false };
    for i in 0..DIRECTIONS {
        for c in 0..N {
            link.carry[i][c] = (0..N).map(|r| moved[r][i] * inverse[r][c]).sum();
        }
    }
    for i in 0..DIRECTIONS {
        for k in 0..=i {
            let x = near[i][k] - (0..N).map(|c| link.carry[i][c] * moved[c][k]).sum::<f64>();
            near[i][k] = x;
            near[k][i] = x;
        }
    }
    link.inverse = inverse;
    true
}

/// How far a joint is from its target, on the way from the ends to the root.
fn inward<const N: usize>(
    link: &mut Link,
    rows: &[JointRow],
    bodies: &[SolverBody],
    push: &mut [[f64; DIRECTIONS]],
    inv_h: f64,
    bias: bool,
) {
    let (a, b) = (&bodies[link.held.pair.0 as usize], &bodies[link.held.pair.1 as usize]);
    for r in 0..N {
        let row = &rows[link.held.rows[r] as usize];
        let mut x = -row.axis.speed(a, b);
        if bias {
            x += row.target(inv_h);
            for c in 0..N {
                x -= link.soft[r][c] * rows[link.held.rows[c] as usize].impulse;
            }
        }
        if link.child != NOBODY {
            x -= dot(&link.to_child[r], &push[link.child as usize]);
        }
        link.rest[r] = x - dot(&link.to_parent[r], &push[link.parent as usize]);
    }
    let push = &mut push[link.parent as usize];
    for i in 0..DIRECTIONS {
        push[i] += (0..N).map(|r| link.carry[i][r] * link.rest[r]).sum::<f64>();
    }
}

/// The impulses to add at a joint, on the way from the root to the ends. `push`
/// holds what the joints before it do to a body.
fn outward<const N: usize>(link: &mut Link, push: &mut [[f64; DIRECTIONS]]) {
    let near = push[link.parent as usize];
    let impulse: [f64; N] = std::array::from_fn(|r| {
        (0..N).map(|c| link.inverse[r][c] * link.rest[c]).sum::<f64>()
            - (0..DIRECTIONS).map(|i| link.carry[i][r] * near[i]).sum::<f64>()
    });
    for r in 0..N {
        for i in 0..DIRECTIONS {
            push[link.parent as usize][i] += link.to_parent[r][i] * impulse[r];
            if link.child != NOBODY {
                push[link.child as usize][i] += link.to_child[r][i] * impulse[r];
            }
        }
    }
    link.rest[..N].copy_from_slice(&impulse);
}

/// Which bodies hang together by joints. Bodies that cannot move join nothing.
pub(super) struct Bonds(Vec<u32>);

impl Bonds {
    pub fn new(bodies: usize) -> Self {
        Self((0..bodies as u32).collect())
    }

    /// One body that stands for all that hang together with `i`.
    pub fn root(&mut self, mut i: u32) -> u32 {
        let parent = &mut self.0;
        while parent[i as usize] != i {
            parent[i as usize] = parent[parent[i as usize] as usize];
            i = parent[i as usize];
        }
        i
    }

    /// Note a joint. Returns whether it closes a loop.
    pub fn join(&mut self, (a, b): LocalPair, bodies: &[SolverBody]) -> bool {
        if !bodies[a as usize].dynamic || !bodies[b as usize].dynamic {
            return false;
        }
        let (a, b) = (self.root(a), self.root(b));
        self.0[a as usize] = b;
        a == b
    }
}

/// How many joints between these pairs close a loop.
pub(super) fn loops(pairs: &[LocalPair], bodies: &[SolverBody]) -> usize {
    let mut bonds = Bonds::new(bodies.len());
    pairs.iter().filter(|&&pair| bonds.join(pair, bodies)).count()
}

impl JointTree {
    /// Bytes of all buffers. A new buffer must be named here to compile.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        fn of<T>(list: &Vec<T>) -> usize {
            list.capacity() * size_of::<T>()
        }
        let Self { held, planned, links, all_rigid: _, loops: _, ready: _, start, touching, walk, order, mass, inertia, push } = self;
        of(held) + of(planned) + of(links) + of(start) + of(touching) + of(walk) + of(order) + of(mass) + of(inertia) + of(push)
    }

    /// Forget the last substep and note the bodies as the new rows see them.
    pub fn restart(&mut self, bodies: &[SolverBody]) {
        self.ready = None;
        self.inertia.clear();
        self.inertia.extend(bodies.iter().map(|body| body.inv_inertia));
    }

    /// Bring every row of the trees that takes part to its target at once.
    /// Returns whether that solved all rows.
    pub fn solve(
        &mut self,
        rows: &mut [JointRow],
        bodies: &mut [SolverBody],
        inv_h: f64,
        bias: bool,
    ) -> bool {
        for _ in 0..STEPS {
            if !self.prepare(rows, bodies, bias) {
                return false;
            }
            if self.step(rows, bodies, inv_h, bias) {
                return self.all_rigid && !self.loops;
            }
        }
        false
    }

    /// Go towards the solution, up to the first bound of a row. Returns whether
    /// there was none.
    fn step(&mut self, rows: &mut [JointRow], bodies: &mut [SolverBody], inv_h: f64, bias: bool) -> bool {
        self.push.clear();
        self.push.resize(bodies.len(), [0.; DIRECTIONS]);
        for link in self.links.iter_mut().rev() {
            with_rows!(link.held.count, inward(link, rows, bodies, &mut self.push, inv_h, bias));
        }
        self.push.fill([0.; DIRECTIONS]);
        for link in &mut self.links {
            with_rows!(link.held.count, outward(link, &mut self.push));
        }
        let mut share = 1f64;
        let mut stop = None;
        if !self.all_rigid {
            for link in &self.links {
                for (&k, &add) in link.held.rows[..link.held.count].iter().zip(&link.rest) {
                    let row = &rows[k as usize];
                    let bound = if add < 0. { row.min } else { row.max };
                    if (row.impulse + add - bound) * add > 0. {
                        let reach = ((bound - row.impulse) / add).max(0.);
                        if reach < share {
                            share = reach;
                            stop = Some((k, bound));
                        }
                    }
                }
            }
        }
        for link in &self.links {
            let (a, b) = pair_mut(bodies, link.held.pair);
            for (&k, &add) in link.held.rows[..link.held.count].iter().zip(&link.rest) {
                let row = &mut rows[k as usize];
                let next = match stop {
                    Some((stop, bound)) if stop == k => bound,
                    _ => (row.impulse + share * add).clamp(row.min, row.max),
                };
                let add = next - row.impulse;
                row.impulse = next;
                row.axis.apply(a, b, add);
            }
        }
        stop.is_none()
    }

    fn prepare(&mut self, rows: &[JointRow], bodies: &[SolverBody], bias: bool) -> bool {
        if self.ready.is_none() || !self.all_rigid {
            self.gather(rows, bodies, bias);
            if self.held != self.planned {
                let same = self.held.len() == self.planned.len()
                    && self.held.iter().zip(&self.planned).all(|(x, y)| {
                        (x.joint, x.pair, x.moves) == (y.joint, y.pair, y.moves)
                    });
                self.planned.clone_from(&self.held);
                if same {
                    for link in &mut self.links {
                        link.held = self.held[link.index as usize];
                    }
                } else {
                    self.plan(bodies.len());
                }
                self.ready = None;
            }
        }
        if self.links.is_empty() {
            return false;
        }
        if self.ready == Some(bias) {
            return true;
        }
        self.ready = None;
        self.mass.resize(bodies.len(), NO_MASS);
        for link in &self.links {
            for i in [link.parent, link.child] {
                if i == NOBODY {
                    continue;
                }
                let mut mass = NO_MASS;
                for r in 0..3 {
                    mass[r][r] = bodies[i as usize].mass_inv;
                    for c in 0..3 {
                        mass[3 + r][3 + c] = self.inertia[i as usize].col(c)[r];
                    }
                }
                self.mass[i as usize] = mass;
            }
        }
        for link in self.links.iter_mut().rev() {
            for r in 0..link.held.count {
                let row = &rows[link.held.rows[r] as usize];
                link.to_parent[r] = side(row, link.parent);
                if link.child != NOBODY {
                    link.to_child[r] = side(row, link.child);
                }
            }
            link.soft = with_rows!(link.held.count, softness(&link.held, rows, bodies, bias));
            if !with_rows!(link.held.count, fold(link, &mut self.mass)) {
                return false;
            }
        }
        self.ready = Some(bias);
        true
    }

    /// Find the rows of every joint that take part.
    fn gather(&mut self, rows: &[JointRow], bodies: &[SolverBody], bias: bool) {
        self.held.clear();
        self.all_rigid = true;
        let mut at = 0;
        for group in rows.chunk_by(|x, y| x.joint_index == y.joint_index) {
            let pair = group[0].pair;
            let mut held = Held {
                joint: group[0].joint_index,
                pair,
                moves: [bodies[pair.0 as usize].dynamic, bodies[pair.1 as usize].dynamic],
                rows: [0; ROWS],
                count: 0,
            };
            for (i, row) in group.iter().enumerate() {
                self.all_rigid &= row.kind == RowKind::Rigid;
                if row.pushes(bias) && held.count < ROWS {
                    held.rows[held.count] = (at + i) as u32;
                    held.count += 1;
                }
            }
            at += group.len();
            if held.count > 0 {
                self.held.push(held);
            }
        }
    }

    /// Order the joints by a walk from the first body of every tree. A joint
    /// that would close a loop is left to the passes.
    fn plan(&mut self, bodies: usize) {
        self.links.clear();
        self.order.clear();
        // The joints of body `i` are `touching[start[i]..start[i + 1]]`.
        self.start.clear();
        self.start.resize(bodies + 2, 0);
        let moving = |held: &Held| {
            [(held.pair.0, held.moves[0]), (held.pair.1, held.moves[1])]
                .into_iter()
                .filter_map(|(i, moves)| moves.then_some(i))
        };
        for held in &self.held {
            moving(held).for_each(|i| self.start[i as usize + 2] += 1);
        }
        for i in 2..self.start.len() {
            self.start[i] += self.start[i - 1];
        }
        self.touching.clear();
        self.touching.resize(self.start[bodies + 1] as usize, 0);
        for (k, held) in self.held.iter().enumerate() {
            for i in moving(held) {
                let next = &mut self.start[i as usize + 1];
                self.touching[*next as usize] = k as u32;
                *next += 1;
            }
        }
        let mut seen = vec![false; bodies];
        let mut used = vec![false; self.held.len()];
        for root in 0..bodies {
            if seen[root] || self.start[root] == self.start[root + 1] {
                continue;
            }
            seen[root] = true;
            self.walk.clear();
            self.walk.push(root as u32);
            let mut next = 0;
            while let Some(&parent) = self.walk.get(next) {
                next += 1;
                let range = self.start[parent as usize] as usize..self.start[parent as usize + 1] as usize;
                for &k in &self.touching[range] {
                    if std::mem::replace(&mut used[k as usize], true) {
                        continue;
                    }
                    let held = self.held[k as usize];
                    let (other, moves) = if held.pair.0 == parent {
                        (held.pair.1, held.moves[1])
                    } else {
                        (held.pair.0, held.moves[0])
                    };
                    let child = if moves { other } else { NOBODY };
                    if child != NOBODY {
                        if std::mem::replace(&mut seen[child as usize], true) {
                            continue;
                        }
                        self.walk.push(child);
                    }
                    self.order.push([k, parent, child]);
                }
            }
        }
        self.loops = self.order.len() != self.held.len();
        self.links.extend(self.order.iter().map(|&[index, parent, child]| Link {
            held: self.held[index as usize],
            index,
            parent,
            child,
            to_parent: NO_SIDES,
            to_child: NO_SIDES,
            soft: ZERO,
            inverse: ZERO,
            carry: [[0.; ROWS]; DIRECTIONS],
            rest: [0.; ROWS],
        }));
    }
}
