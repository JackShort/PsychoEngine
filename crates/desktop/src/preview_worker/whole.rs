//! Jobs whose work on the graphics card came to its end.
use crate::bundle::Res;

/// How often a job runs at most.
const TRIES: u32 = 4;

/// A worker that runs a job again if the system broke off some of its work.
/// See `render::broken_off`.
pub(super) struct Whole<H> {
    worker: H,
    fresh: Box<dyn Fn() -> H>,
    /// How much was lost before `worker` began.
    before: u32,
    lost: fn() -> u32,
    /// A job was given up. macOS ignores a program that it had to stop too often.
    pub spent: bool,
}
impl<H> Whole<H> {
    pub fn new(fresh: impl Fn() -> H + 'static, lost: fn() -> u32) -> Self {
        Self { before: lost(), worker: fresh(), fresh: Box::new(fresh), lost, spent: false }
    }
    pub fn run<T>(&mut self, stop: impl Fn() -> bool, mut job: impl FnMut(&mut H) -> Res<T>) -> Res<T> {
        for n in 0..TRIES {
            // What a scene keeps from one picture to the next may miss something too,
            // so a loss costs the whole scene, also one between two jobs.
            if (self.lost)() != self.before {
                self.worker = (self.fresh)();
                self.before = (self.lost)();
            }
            let done = job(&mut self.worker);
            if (self.lost)() == self.before || stop() {
                return done;
            }
            render::broken_off::rest(n);
        }
        self.spent = true;
        Err(format!("{}, {TRIES} times in a row. Try again when less runs beside it", render::broken_off::WHY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    #[test]
    fn a_job_that_lost_work_runs_again_in_a_fresh_scene() {
        static LOST: AtomicU32 = AtomicU32::new(3);
        static SCENES: AtomicU32 = AtomicU32::new(0);
        let mut worker = Whole::new(|| SCENES.fetch_add(1, Relaxed), || LOST.load(Relaxed));
        let mut runs = 0;
        let mut job = |worker: &mut Whole<u32>, losses: u32, stop: bool| {
            runs = 0;
            let done = worker.run(|| stop, |scene| {
                runs += 1;
                LOST.fetch_add((runs <= losses) as u32, Relaxed);
                Ok(*scene)
            });
            (done, runs)
        };
        assert_eq!(job(&mut worker, 0, false), (Ok(0), 1));
        assert_eq!(job(&mut worker, 0, false), (Ok(0), 1), "a scene stays warm");
        assert_eq!(job(&mut worker, 2, false), (Ok(2), 3));
        LOST.fetch_add(1, Relaxed);
        assert_eq!(job(&mut worker, 0, false), (Ok(3), 1), "lost between two jobs");
        assert!(!worker.spent);
        let (given_up, runs) = job(&mut worker, 99, false);
        assert!(given_up.is_err_and(|e| e.contains("other programs")) && runs == TRIES);
        assert!(worker.spent);
        assert_eq!(job(&mut worker, 99, true).1, 1, "nobody waits for it any more");
    }
}
