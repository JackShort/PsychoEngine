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
use crate::parallel::{par_for_each_mut_chunks, par_for_each_mut_dynamic};

/// Lists of at least this many rows or bodies are shared between threads, in
/// chunks of at least so many.
const SHARED: usize = if cfg!(debug_assertions) { 16 } else { 512 };
const CHUNK: usize = if cfg!(debug_assertions) { 4 } else { 64 };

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
    fn speed(&self, speeds: &[[V; 2]]) -> f64 {
        let ([va, wa], [vb, wb]) = (speeds[self.pair.0 as usize], speeds[self.pair.1 as usize]);
        self.n.dot(va - vb) + self.ra.dot(wa) - self.rb.dot(wb)
    }
}

/// A way to go: the impulses, the speeds they give the bodies, and what both
/// take from what is left to do.
#[derive(Clone, Debug, Default)]
struct Step {
    impulses: Vec<f64>,
    speeds: Vec<[V; 2]>,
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
        for (step, [v, w]) in self.speeds.iter_mut().zip(&guess.speeds) {
            *step = [*v + step[0] * mix, *w + step[1] * mix];
        }
    }
}

/// The steps of one island from pass to pass. Nothing in it outlives a substep.
#[derive(Clone, Debug, Default)]
pub(super) struct Gradient {
    axes: Vec<Axis>,
    /// Rows with bounds, by their place, and the bounds.
    bounds: Vec<(u32, [f64; 2])>,
    /// How far each row gives under its own impulse.
    soft: Vec<f64>,
    /// Joints of several rows by their first, how many there are, and how far
    /// each gives under the impulses of the others.
    joints: Vec<(u32, u32)>,
    shared: Vec<f64>,
    /// Whether the five above are those of the rows.
    ready: bool,
    /// Where the pass starts: impulses, speeds, and how far each row is from
    /// its target.
    impulses: Vec<f64>,
    speeds: Vec<[V; 2]>,
    rest: Vec<f64>,
    /// Whether the three above are those of the rows and bodies.
    known: bool,
    guess: Step,
    /// The step before.
    step: Step,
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
        let Self {
            axes,
            bounds,
            soft,
            joints,
            shared,
            ready: _,
            impulses,
            speeds,
            rest,
            known: _,
            guess,
            step,
            last: _,
        } = self;
        let steps = [guess, step].map(|step| of(&step.impulses) + of(&step.speeds) + of(&step.taken));
        let numbers = [soft, shared, impulses, rest].map(of).iter().sum::<usize>();
        numbers + steps[0] + steps[1] + of(axes) + of(bounds) + of(joints) + of(speeds)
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

    /// Note where a pass starts. `joints` are the rows of each joint with its
    /// bodies, always in the same order.
    pub fn before<'a>(
        &mut self,
        joints: impl Iterator<Item = (LocalPair, &'a [JointRow])> + Clone,
        bodies: &[SolverBody],
        inv_h: f64,
        bias: bool,
    ) {
        if !self.ready {
            self.ready = true;
            self.axes.clear();
            self.bounds.clear();
            self.soft.clear();
            self.joints.clear();
            self.shared.clear();
            for (pair, rows) in joints.clone() {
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
        if self.known {
            return;
        }
        self.known = true;
        self.speeds.clear();
        self.speeds.extend(bodies.iter().map(|body| [body.v, body.w]));
        self.impulses.clear();
        self.rest.clear();
        for ((row, axis), soft) in joints.flat_map(|(_, rows)| rows).zip(&self.axes).zip(&self.soft) {
            let target = if bias { row.target(inv_h) - soft * row.impulse } else { 0. };
            self.rest.push(target - axis.speed(&self.speeds));
            self.impulses.push(row.impulse);
        }
        if bias {
            share(&self.joints, &self.shared, &self.impulses, &mut self.rest, -1.);
        }
    }

    /// Replace the pass that ran since [`Self::before`] by a better step. `parts`
    /// hold the rows in the same order. If `parallel`, threads share the work.
    /// Returns the largest change of the pass, as [`solve_rows_dir`] does.
    pub fn after(&mut self, parts: &mut [&mut [JointRow]], bodies: &mut [SolverBody], parallel: bool) -> f64 {
        let shared = if parallel { SHARED } else { usize::MAX };
        let guess = &mut self.guess;
        guess.speeds.resize(bodies.len(), [V::ZERO; 2]);
        par_for_each_mut_chunks(&mut guess.speeds, shared, CHUNK, |at, speeds| {
            for ((speeds, body), [v, w]) in speeds.iter_mut().zip(&bodies[at..]).zip(&self.speeds[at..]) {
                *speeds = [body.v - *v, body.w - *w];
            }
        });
        let change = guess.speeds.iter().fold(0f64, |change, [v, w]| change.max(size(*v, *w)));
        guess.impulses.clone_from(&self.impulses);
        each_part(parts, &mut guess.impulses, parallel, |row, impulse| *impulse = row.impulse - *impulse);
        guess.taken.resize(self.axes.len(), 0.);
        par_for_each_mut_chunks(&mut guess.taken, shared, CHUNK, |at, taken| {
            let own = self.axes[at..].iter().zip(&self.soft[at..]).zip(&guess.impulses[at..]);
            for (taken, ((axis, soft), impulse)) in taken.iter_mut().zip(own) {
                *taken = axis.speed(&guess.speeds) + soft * impulse;
            }
        });
        share(&self.joints, &self.shared, &guess.impulses, &mut guess.taken, 1.);
        // What a step leaves to do is a parabola over its length. The step before
        // went to the lowest point of its own, so it has no slope any more, and
        // is mixed in so that this one does not climb it again.
        let slope = dot(&self.rest, &guess.impulses);
        let stiff = dot(&guess.taken, &guess.impulses);
        let mut mix = 0.;
        let mut best = slope / stiff;
        if self.last > 0. {
            let shared = dot(&self.step.taken, &guess.impulses);
            mix = -shared / self.last;
            best = slope / (stiff + mix * shared);
        }
        let mut length = best;
        if mix > 0. {
            length = self.reach(best, mix);
        }
        if !(mix > 0. && useful(slope, best) && length == best) {
            mix = 0.;
            best = slope / stiff;
            length = self.reach(best, mix);
        }
        if !useful(slope, best) {
            // Nothing to gain that numbers this small can tell.
            self.interrupt();
            return change;
        }
        if mix > 0. {
            self.step.follow(&self.guess, mix);
        } else {
            std::mem::swap(&mut self.step, &mut self.guess);
        }
        self.last = if length < best { 0. } else { slope / best };
        let step = &self.step;
        for (impulse, step) in self.impulses.iter_mut().zip(&step.impulses) {
            *impulse += length * step;
        }
        for &(k, [min, max]) in &self.bounds {
            let impulse = &mut self.impulses[k as usize];
            *impulse = impulse.clamp(min, max);
        }
        for (rest, taken) in self.rest.iter_mut().zip(&step.taken) {
            *rest -= length * taken;
        }
        for (speeds, step) in self.speeds.iter_mut().zip(&step.speeds) {
            *speeds = [speeds[0] + step[0] * length, speeds[1] + step[1] * length];
        }
        par_for_each_mut_chunks(bodies, shared, CHUNK, |at, bodies| {
            for (body, speeds) in bodies.iter_mut().zip(&self.speeds[at..]) {
                [body.v, body.w] = *speeds;
            }
        });
        each_part(parts, &mut self.impulses, parallel, |row, impulse| row.impulse = *impulse);
        change
    }

    /// How far the guess and `mix` times the step before may go until a row
    /// meets a bound, at most `length`.
    fn reach(&self, length: f64, mix: f64) -> f64 {
        let mut length = length;
        for &(k, [min, max]) in &self.bounds {
            let k = k as usize;
            let step = self.guess.impulses[k] + if mix > 0. { mix * self.step.impulses[k] } else { 0. };
            let bound = if step < 0. { min } else { max };
            // A row that stays gives no number or one without end.
            let until = (bound - self.impulses[k]) / step;
            length = if until < length { until } else { length };
        }
        length.max(0.)
    }
}

/// Call `f` with every row and its place in `list`.
fn each_part(
    parts: &mut [&mut [JointRow]],
    mut list: &mut [f64],
    parallel: bool,
    f: impl Fn(&mut JointRow, &mut f64) + Sync,
) {
    let run = |rows: &mut [JointRow], list: &mut [f64]| rows.iter_mut().zip(list).for_each(|(row, x)| f(row, x));
    let mut shared = vec![];
    for rows in parts {
        let part;
        (part, list) = std::mem::take(&mut list).split_at_mut(rows.len());
        if parallel {
            shared.push((&mut **rows, part));
        } else {
            run(rows, part);
        }
    }
    par_for_each_mut_dynamic(&mut shared, 2, |_, (rows, part)| run(rows, part));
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
