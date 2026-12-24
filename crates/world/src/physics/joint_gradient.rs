//! Conjugate gradients for joints that close loops, such as nets and bridges.
//!
//! Every pass over joints is a guess of the step that solves them all. On its
//! own it spreads a load one joint further, so a net needs hundreds of them, and
//! what is left when they end can add energy. Mixed with the step before, a
//! guess gives the best step in the plane of both, which takes far fewer.
//!
//! A rope, stop or motor has bounds. A step ends at the first bound that it
//! meets. If mixing leads to one, the guess is taken alone, and the next step
//! starts anew. So no step leaves more to do than there was, and the passes
//! still find out which ropes and stops pull.
//!
//! After the bodies have moved the joints give as much as before. A bridge that
//! hangs straight between its ends cannot carry a load without any give: the
//! impulses would grow without end.
use super::joint_solver::{JointRow, RowKind, size};
use super::joint_tree::own_softness;
use super::solver_types::{LocalPair, SolverBody};
use super::*;
use crate::parallel::par_for_each_mut_at_home;

/// Threads share the bodies in chunks of so many.
const BODIES: usize = if cfg!(debug_assertions) { 8 } else { 64 };

/// What a row does to its bodies.
#[derive(Clone, Copy, Debug)]
struct Axis {
    pair: LocalPair,
    n: V,
    ra: V,
    rb: V,
}

impl Axis {
    #[inline]
    fn speed(&self, of: impl Fn(usize) -> [V; 2]) -> f64 {
        let ([va, wa], [vb, wb]) = (of(self.pair.0 as usize), of(self.pair.1 as usize));
        self.n.dot(va - vb) + self.ra.dot(wa) - self.rb.dot(wb)
    }
}

/// A way to go: the impulses, and what they take from what is left to do.
#[derive(Clone, Debug, Default)]
struct Step {
    impulses: Vec<f64>,
    taken: Vec<f64>,
}

impl Step {
    /// Go this way and `mix` times the one before.
    fn follow(&mut self, guess: &Self, mix: f64) {
        for (step, guess) in self.impulses.iter_mut().zip(&guess.impulses) {
            *step = guess + mix * *step;
        }
        for (step, guess) in self.taken.iter_mut().zip(&guess.taken) {
            *step = guess + mix * *step;
        }
    }
}

/// Some joints of an island, always the same ones. One thread works on them at a
/// time. Sums run over each chunk first, and then over the chunks in order, so
/// they do not depend on the number of threads.
#[derive(Clone, Debug, Default)]
struct Chunk {
    axes: Vec<Axis>,
    /// Rows with bounds, by their place, and the bounds.
    bounds: Vec<(u32, [f64; 2])>,
    /// How far each row gives under its own impulse.
    soft: Vec<f64>,
    /// Joints of several rows by their first, how many there are, and how far
    /// each gives under the impulses of the others.
    joints: Vec<(u32, u32)>,
    shared: Vec<f64>,
    /// Where the pass starts: impulses, and how far each row is from its target.
    impulses: Vec<f64>,
    rest: Vec<f64>,
    guess: Step,
    /// The step before.
    step: Step,
    /// What the guess would do to what is left, see [`Gradient::after`].
    slope: f64,
    stiff: f64,
    mixed: f64,
    /// How far the guess alone may go until a row meets a bound, if a thread
    /// found that out already.
    until: Option<f64>,
}

impl Chunk {
    /// Note how the rows of these joints act on their bodies.
    fn list<'a>(&mut self, joints: impl Iterator<Item = (LocalPair, &'a [JointRow])>, bodies: &[SolverBody]) {
        self.axes.clear();
        self.bounds.clear();
        self.soft.clear();
        self.joints.clear();
        self.shared.clear();
        for (pair, rows) in joints {
            let soft = own_softness(pair, rows, bodies);
            if rows.len() > 1 {
                self.joints.push((self.axes.len() as u32, rows.len() as u32));
            }
            for (r, row) in rows.iter().enumerate() {
                self.soft.push(soft[r][r]);
                if rows.len() > 1 {
                    self.shared.extend((0..rows.len()).map(|c| if c == r { 0. } else { soft[r][c] }));
                }
                if row.kind != RowKind::Rigid {
                    self.bounds.push((self.axes.len() as u32, [row.min, row.max]));
                }
                self.axes.push(Axis { pair, n: row.axis.n, ra: row.axis.ra, rb: row.axis.rb });
            }
        }
    }

    /// The place of its first joint among the bodies.
    fn place(&self) -> u32 {
        self.axes.first().map_or(0, |axis| axis.pair.0.min(axis.pair.1))
    }

    /// Note the impulses, and how far each row is from its target.
    fn start<'a>(&mut self, rows: impl Iterator<Item = &'a JointRow>, bodies: &[SolverBody], inv_h: f64, bias: bool) {
        self.impulses.clear();
        self.rest.clear();
        for ((row, axis), soft) in rows.zip(&self.axes).zip(&self.soft) {
            let target = if bias { row.target(inv_h) - soft * row.impulse } else { 0. };
            self.rest.push(target - axis.speed(|i| [bodies[i].v, bodies[i].w]));
            self.impulses.push(row.impulse);
        }
        if bias {
            share(&self.joints, &self.shared, &self.impulses, &mut self.rest, -1.);
        }
    }

    /// Take what the pass did to these `rows` as the guess.
    fn guess(&mut self, rows: &[JointRow], bodies: &[SolverBody], speeds: &[[V; 2]], mix: bool) {
        let guess = &mut self.guess;
        guess.impulses.clear();
        guess.impulses.extend(rows.iter().zip(&self.impulses).map(|(row, before)| row.impulse - before));
        let change = |i: usize| [bodies[i].v - speeds[i][0], bodies[i].w - speeds[i][1]];
        guess.taken.clear();
        let own = self.axes.iter().zip(&self.soft).zip(&guess.impulses);
        guess.taken.extend(own.map(|((axis, soft), impulse)| axis.speed(change) + soft * impulse));
        share(&self.joints, &self.shared, &guess.impulses, &mut guess.taken, 1.);
        self.slope = dot(&self.rest, &guess.impulses);
        self.stiff = dot(&guess.taken, &guess.impulses);
        self.mixed = if mix { dot(&self.step.taken, &guess.impulses) } else { 0. };
        self.until = if mix { None } else { Some(self.reach(0.)) };
    }

    /// How far the guess and `mix` times the step before may go until a row
    /// meets a bound.
    fn reach(&self, mix: f64) -> f64 {
        let mut length = f64::INFINITY;
        for &(k, [min, max]) in &self.bounds {
            let k = k as usize;
            let step = self.guess.impulses[k] + if mix > 0. { mix * self.step.impulses[k] } else { 0. };
            let bound = if step < 0. { min } else { max };
            // A row that stays gives no number or one without end.
            let until = (bound - self.impulses[k]) / step;
            length = if until < length { until } else { length };
        }
        length
    }

    /// Go `length` times the guess and `mix` times the step before.
    fn go(&mut self, rows: &mut [JointRow], mix: f64, length: f64) {
        if mix > 0. {
            self.step.follow(&self.guess, mix);
        } else {
            std::mem::swap(&mut self.step, &mut self.guess);
        }
        for (impulse, step) in self.impulses.iter_mut().zip(&self.step.impulses) {
            *impulse += length * step;
        }
        for &(k, [min, max]) in &self.bounds {
            let impulse = &mut self.impulses[k as usize];
            *impulse = impulse.clamp(min, max);
        }
        for (rest, taken) in self.rest.iter_mut().zip(&self.step.taken) {
            *rest -= length * taken;
        }
        for (row, impulse) in rows.iter_mut().zip(&self.impulses) {
            row.impulse = *impulse;
        }
    }
}

/// What threads share at the end of a step.
enum Work<'a> {
    Rows(&'a mut Chunk, &'a mut [JointRow]),
    /// Bodies, their speeds before the pass, and those of the step before. Last
    /// the largest change of the pass.
    Bodies(&'a mut [SolverBody], &'a mut [[V; 2]], &'a mut [[V; 2]], f64),
}

/// The steps of one island from pass to pass. Nothing in it outlives a substep.
#[derive(Clone, Debug, Default)]
pub(super) struct Gradient {
    /// Those in use come first.
    chunks: Vec<Chunk>,
    used: usize,
    /// Whether the chunks know their rows.
    ready: bool,
    /// The speeds of the bodies where the pass starts.
    speeds: Vec<[V; 2]>,
    /// Whether the speeds, and the impulses of the chunks, are those of the
    /// bodies and rows.
    known: bool,
    /// The speeds that the step before gives the bodies.
    step: Vec<[V; 2]>,
    /// What the step before took from `rest`, times its impulses, or zero to
    /// start anew.
    last: f64,
}

impl Gradient {
    /// Bytes of all buffers. A new buffer must be named here to compile.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        fn of<T>(list: &Vec<T>) -> usize {
            list.capacity() * size_of::<T>()
        }
        let chunk = |chunk: &Chunk| {
            let Chunk {
                axes,
                bounds,
                soft,
                joints,
                shared,
                impulses,
                rest,
                guess,
                step,
                slope: _,
                stiff: _,
                mixed: _,
                until: _,
            } = chunk;
            let steps = [guess, step].map(|step| of(&step.impulses) + of(&step.taken));
            let numbers = [soft, shared, impulses, rest].map(of).iter().sum::<usize>();
            numbers + steps[0] + steps[1] + of(axes) + of(bounds) + of(joints)
        };
        let Self { chunks, used: _, ready: _, speeds, known: _, step, last: _ } = self;
        of(chunks) + chunks.iter().map(chunk).sum::<usize>() + of(speeds) + of(step)
    }

    /// The rows are others now.
    pub fn restart(&mut self) {
        self.ready = false;
        self.interrupt();
    }

    /// Something else changed the impulses, speeds or targets.
    pub fn interrupt(&mut self) {
        self.known = false;
        self.last = 0.;
    }

    /// Note where a pass starts. Each of `parts` gives the rows of some joints
    /// with their bodies. The parts and their joints are always the same ones in
    /// the same order. Up to `threads` threads share the parts.
    pub fn before<'a, J>(
        &mut self,
        parts: impl Iterator<Item = J>,
        bodies: &[SolverBody],
        inv_h: f64,
        bias: bool,
        threads: usize,
    ) where
        J: Iterator<Item = (LocalPair, &'a [JointRow])> + Clone + Send,
    {
        if self.known {
            return;
        }
        let ready = std::mem::replace(&mut self.ready, true);
        self.known = true;
        self.speeds.clear();
        self.speeds.extend(bodies.iter().map(|body| [body.v, body.w]));
        self.step.resize(bodies.len(), [V::ZERO; 2]);
        let parts: Vec<_> = parts.collect();
        self.used = parts.len();
        if self.chunks.len() < self.used {
            self.chunks.resize_with(self.used, Chunk::default);
        }
        let mut work: Vec<_> = self.chunks.iter_mut().zip(parts).collect();
        par_for_each_mut_at_home(&mut work, threads, |(chunk, joints)| {
            if !ready {
                chunk.list(joints.clone(), bodies);
            }
            chunk.start(joints.clone().flat_map(|(_, rows)| rows), bodies, inv_h, bias);
        });
    }

    /// Replace the pass that ran since [`Self::before`] by a better step. `parts`
    /// hold the rows as they were there. Up to `threads` threads share the work.
    /// Returns the largest change of the pass, as [`solve_rows_dir`] does.
    pub fn after<'a>(
        &mut self,
        parts: impl Iterator<Item = &'a mut [JointRow]>,
        bodies: &mut [SolverBody],
        threads: usize,
    ) -> f64 {
        let mut work: Vec<_> = self.chunks[..self.used].iter_mut().zip(parts).collect();
        // Joints that lie together go to the same thread, whatever their colour.
        work.sort_by_key(|(chunk, _)| chunk.place());
        let (all, speeds, last) = (&*bodies, &self.speeds, self.last);
        par_for_each_mut_at_home(&mut work, threads, |(chunk, rows)| {
            chunk.guess(rows, all, speeds, last > 0.);
        });
        // What a step leaves to do is a parabola over its length. The step before
        // went to the lowest point of its own, so it has no slope any more, and
        // is mixed in so that this one does not climb it again.
        let sum = |f: fn(&Chunk) -> f64| work.iter().map(|(chunk, _)| f(chunk)).sum::<f64>();
        let (slope, stiff) = (sum(|chunk| chunk.slope), sum(|chunk| chunk.stiff));
        let least_of = |f: &dyn Fn(&Chunk) -> f64| work.iter().fold(f64::INFINITY, |least, (chunk, _)| least.min(f(chunk)));
        let mut mix = 0.;
        let mut best = slope / stiff;
        let mut length = 0.;
        if last > 0. {
            let mixed = sum(|chunk| chunk.mixed);
            mix = -mixed / last;
            best = slope / (stiff + mix * mixed);
            if mix > 0. && useful(slope, best) {
                length = best.min(least_of(&|chunk| chunk.reach(mix)));
            }
        }
        if !(mix > 0. && useful(slope, best) && length == best) {
            mix = 0.;
            best = slope / stiff;
            length = best.min(least_of(&|chunk| chunk.until.unwrap_or_else(|| chunk.reach(0.)))).max(0.);
        }
        let useful = useful(slope, best);
        let go = useful.then_some([mix, length]);
        let mut change = 0f64;
        if threads > 1 {
            let rows = work.into_iter().filter(|_| useful).map(|(chunk, rows)| (chunk.place(), Work::Rows(chunk, rows)));
            let lists = bodies.chunks_mut(BODIES).zip(self.speeds.chunks_mut(BODIES)).zip(self.step.chunks_mut(BODIES));
            let bodies = lists.enumerate().map(|(k, ((bodies, speeds), step))| {
                ((k * BODIES) as u32, Work::Bodies(bodies, speeds, step, 0.))
            });
            let mut work: Vec<_> = rows.chain(bodies).collect();
            work.sort_by_key(|(place, _)| *place);
            par_for_each_mut_at_home(&mut work, threads, |(_, work)| match work {
                Work::Rows(chunk, rows) => chunk.go(rows, mix, length),
                Work::Bodies(bodies, speeds, step, change) => *change = go_bodies(bodies, speeds, step, go),
            });
            for (_, work) in &work {
                if let Work::Bodies(.., x) = work {
                    change = change.max(*x);
                }
            }
        } else {
            work.into_iter().filter(|_| useful).for_each(|(chunk, rows)| chunk.go(rows, mix, length));
            change = go_bodies(bodies, &mut self.speeds, &mut self.step, go);
        }
        if useful {
            self.last = if length < best { 0. } else { slope / best };
        } else {
            // Nothing to gain that numbers this small can tell.
            self.interrupt();
        }
        change
    }
}

/// Return the largest change of these bodies in the pass that ran, and if there is
/// a step to `go`, give them its speeds: `mix` times the `step` before, and the
/// length.
fn go_bodies(bodies: &mut [SolverBody], speeds: &mut [[V; 2]], step: &mut [[V; 2]], go: Option<[f64; 2]>) -> f64 {
    let mut change = 0f64;
    for ((body, speeds), step) in bodies.iter_mut().zip(speeds).zip(step) {
        let guess = [body.v - speeds[0], body.w - speeds[1]];
        change = change.max(size(guess[0], guess[1]));
        if let Some([mix, length]) = go {
            *step = if mix > 0. { [guess[0] + step[0] * mix, guess[1] + step[1] * mix] } else { guess };
            *speeds = [speeds[0] + step[0] * length, speeds[1] + step[1] * length];
            [body.v, body.w] = *speeds;
        }
    }
    change
}

/// Whether a step of this length leaves less to do.
fn useful(slope: f64, length: f64) -> bool {
    slope > 0. && length > 0. && length.is_finite()
}

/// Four sums side by side, always in the same order.
#[inline]
fn dot(a: &[f64], b: &[f64]) -> f64 {
    let mut sums = [0.; 4];
    let (a, b) = (a.chunks_exact(4), b.chunks_exact(4));
    for (k, (a, b)) in a.remainder().iter().zip(b.remainder()).enumerate() {
        sums[k] = a * b;
    }
    for (a, b) in a.zip(b) {
        for k in 0..4 {
            sums[k] += a[k] * b[k];
        }
    }
    sums[0] + sums[1] + (sums[2] + sums[3])
}

/// Add to `rows` how far those of joints with several give under the others'
/// `impulses`, times `sign`.
fn share(joints: &[(u32, u32)], shared: &[f64], impulses: &[f64], rows: &mut [f64], sign: f64) {
    let mut lines = shared;
    for &(at, count) in joints {
        let joint = at as usize..(at + count) as usize;
        for row in &mut rows[joint.clone()] {
            let (line, others) = lines.split_at(count as usize);
            let give: f64 = line.iter().zip(&impulses[joint.clone()]).map(|(a, b)| a * b).sum();
            *row += sign * give;
            lines = others;
        }
    }
}
