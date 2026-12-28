//! A tick on a dedicated worker can borrow idle draw workers for a few
//! explicitly selected CPU passes. Other callers, including a fallback tick
//! running on the player, never need to enter or wait for the draw pool.
use std::cell::OnceCell;
use std::sync::Mutex;

#[derive(Clone, Copy)]
struct Runner {
    idle: fn() -> bool,
    run: fn(&(dyn Fn(bool) + Sync)),
}
thread_local! {
    static RUNNER: OnceCell<Runner> = const { OnceCell::new() };
}

/// Register on the simulation thread only. The runner borrows the callback
/// until its last helper returns and always executes it on the caller too.
pub fn install(idle: fn() -> bool, run: fn(&(dyn Fn(bool) + Sync))) {
    RUNNER.with(|slot| {
        let _ = slot.set(Runner { idle, run });
    });
}

fn runner() -> Option<Runner> {
    RUNNER
        .with(|slot| slot.get().copied())
        .filter(|r| (r.idle)())
}

pub(crate) fn available() -> bool {
    runner().is_some()
}

/// The caller drains all unclaimed batches, even if no worker has started or
/// a draw interrupts the helpers. The mutex never covers the actual work.
pub(crate) fn fill<T: Send>(batches: &mut [T], f: impl Fn(usize, &mut T) + Sync) {
    let Some(runner) = runner() else {
        batches
            .iter_mut()
            .enumerate()
            .for_each(|(i, batch)| f(i, batch));
        return;
    };
    let jobs = Mutex::new(batches.iter_mut().enumerate());
    (runner.run)(&|helper| {
        while !helper || (runner.idle)() {
            let job = jobs.lock().unwrap().next();
            let Some((i, batch)) = job else { break };
            f(i, batch);
        }
    });
    // Even a runner that yielded every worker before starting has a fallback.
    for (i, batch) in jobs.into_inner().unwrap() {
        f(i, batch);
    }
}
#[cfg(test)]
#[test]
fn registration_is_local_and_the_caller_finishes_interrupted_jobs() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DRAW: AtomicBool = AtomicBool::new(false);
    fn idle() -> bool {
        !DRAW.load(Ordering::Acquire)
    }
    fn run(f: &(dyn Fn(bool) + Sync)) {
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // Neither a generic worker nor a nested callback opts itself in.
                assert!(!available());
                f(true);
            });
        });
        f(false);
    }
    assert!(!available());
    install(idle, run);
    assert!(available());
    let mut counts = [0; 97];
    fill(&mut counts, |i, count| {
        *count += i + 1;
        if i == 5 {
            DRAW.store(true, Ordering::Release);
        }
    });
    assert!(!available());
    assert!(counts.into_iter().enumerate().all(|(i, n)| n == i + 1));
    fill(&mut counts, |i, count| *count += i + 1);
    assert!(
        counts
            .into_iter()
            .enumerate()
            .all(|(i, n)| n == 2 * (i + 1))
    );
}
