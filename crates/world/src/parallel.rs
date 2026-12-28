//! Zero-dependency deterministic intra-tick parallelism for the `world` crate.
//!
//! All helpers guarantee exact canonical index ordering and identical results
//! across `1, 2, 4, 8, ...` native threads and `wasm32-unknown-unknown`.
//! On Wasm only explicit CPU batches on the dedicated tick worker may use
//! spare draw workers. All general-purpose passes remain serial.
//!
//! On native targets a lazy, bounded persistent worker pool avoids per-tick OS
//! thread creation overhead (`pthread_create`) while supporting scoped borrowed
//! closures (`Fn + Sync`) with full panic safety and zero re-entrancy deadlocks.

#[cfg(not(target_arch = "wasm32"))]
use std::cell::Cell;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Condvar, Mutex, OnceLock, TryLockError};

/// Upper bound on worker threads used by intra-tick world parallelism.
pub const MAX_THREADS: usize = 16;

/// Environment variable overriding the automatic native thread count.
pub const THREADS_ENV: &str = "PSYCHOENGINE_WORLD_THREADS";

#[cfg(not(target_arch = "wasm32"))]
static GLOBAL_THREADS: AtomicUsize = AtomicUsize::new(0);

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    /// Scoped per-thread override set by [`with_threads`], allowing parallel
    /// unit tests to compare `threads = 1, 2, 4, 8` without env-var races.
    static SCOPED_THREADS: Cell<Option<usize>> = const { Cell::new(None) };
    /// True while executing inside an active parallel pool dispatch (on either
    /// a pool worker thread or the calling thread), preventing re-entrant
    /// dispatch-lock deadlocks and nested oversubscription.
    static IN_PARALLEL_SCOPE: Cell<bool> = const { Cell::new(false) };
    /// True on the thread of [`aside`].
    static BESIDE: Cell<bool> = const { Cell::new(false) };
}

/// Set the process-wide thread count for intra-tick world parallelism.
///
/// Passing `0` restores automatic selection (`PSYCHOENGINE_WORLD_THREADS` if
/// set, otherwise `std::thread::available_parallelism`, clamped to
/// `1..=MAX_THREADS`). On `wasm32`, this is a no-op and [`configured_threads`]
/// always returns `1`.
pub fn set_threads(count: usize) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        GLOBAL_THREADS.store(count.min(MAX_THREADS), Ordering::Relaxed);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = count;
    }
}

/// Effective thread count for the calling thread.
///
/// Always returns `1` on `wasm32-unknown-unknown` and inside pool worker
/// threads (preventing nested oversubscription). On native targets, precedence
/// is:
/// 1. Scoped override from [`with_threads`]
/// 2. Process-wide override from [`set_threads`] (when non-zero)
/// 3. `PSYCHOENGINE_WORLD_THREADS` environment variable (parsed once)
/// 4. `std::thread::available_parallelism()`, clamped to `1..=MAX_THREADS`
pub fn configured_threads() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if IN_PARALLEL_SCOPE.with(Cell::get) {
            return 1;
        }
        if let Some(n) = SCOPED_THREADS.with(Cell::get) {
            return n;
        }
        match GLOBAL_THREADS.load(Ordering::Relaxed) {
            0 => default_threads(),
            n => n.clamp(1, MAX_THREADS),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn default_threads() -> usize {
    static DEFAULT: OnceLock<usize> = OnceLock::new();
    *DEFAULT.get_or_init(|| {
        if let Ok(raw) = std::env::var(THREADS_ENV)
            && let Ok(parsed) = raw.trim().parse::<usize>()
            && parsed >= 1
        {
            return parsed.clamp(1, MAX_THREADS);
        }
        std::thread::available_parallelism().map_or(1, |n| n.get().clamp(1, MAX_THREADS))
    })
}

/// Execute `f` with a scoped thread-local thread count override.
///
/// Restores the previous override on return or unwind. On `wasm32`, runs `f`
/// directly on the single thread.
pub fn with_threads<R>(threads: usize, f: impl FnOnce() -> R) -> R {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = threads;
        f()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        struct Guard(Option<usize>);
        impl Drop for Guard {
            fn drop(&mut self) {
                SCOPED_THREADS.with(|cell| cell.set(self.0));
            }
        }
        let clamped = threads.clamp(1, MAX_THREADS);
        let prev = SCOPED_THREADS.with(|cell| cell.replace(Some(clamped)));
        let _guard = Guard(prev);
        f()
    }
}

/// Compute how many worker threads (including the caller) should execute
/// `work_items` given a minimum work-item threshold to leave the serial path.
#[inline]
pub fn worker_count(work_items: usize, threshold: usize) -> usize {
    if work_items < threshold.max(2) {
        return 1;
    }
    configured_threads().min(work_items).max(1)
}

#[cfg(not(target_arch = "wasm32"))]
mod pool {
    use super::*;
    use std::any::Any;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

    /// Short spin count before a thread parks. It spares the system call of a
    /// wakeup between the passes of one tick, and idle workers still use no
    /// processor time.
    const SPIN_ITERS: u32 = 1024;

    /// The state word holds `generation << 10 | running << 5 | open`. `open`
    /// is how many pool workers may still join the job, `running` how many
    /// have joined and not finished. Both change in one atomic step, so no
    /// worker can join a job whose caller has stopped waiting for it.
    ///
    /// A worker that wakes late never sees the data of a finished job. It reads
    /// the job only after it has joined, and it joins by exchanging the word it
    /// read. `close` clears `open`, and the next job brings a new generation, so
    /// that exchange fails and the worker looks at the present word instead. A
    /// worker that did join counts as running, and the caller waits for it.
    const FIELD: u64 = 31;
    const RUNNING: u64 = 1 << 5;
    const GENERATION: u32 = 10;

    struct Job {
        call: fn(*const (), usize),
        data: *const (),
        panic: Mutex<Option<Box<dyn Any + Send + 'static>>>,
    }

    // SAFETY: `Job::data` points to an `F: Sync` closure on the caller's stack
    // that lives strictly longer than the pool dispatch (enforced by waiting
    // until no worker runs before `run_scoped` returns or unwinds).
    unsafe impl Sync for Job {}

    struct Shared {
        state: AtomicU64,
        job: AtomicPtr<Job>,
        /// Set while the worker sleeps or is about to. A missed wakeup costs
        /// speed only, because the caller never waits for a worker that has
        /// not joined.
        parked: [AtomicBool; MAX_THREADS],
        workers: [OnceLock<std::thread::Thread>; MAX_THREADS],
        caller_parked: AtomicBool,
        done_lock: Mutex<()>,
        done: Condvar,
        #[cfg(test)]
        hold: tests::Hold,
    }

    impl Shared {
        fn wake(&self, id: usize) {
            if self.parked[id].swap(false, Ordering::SeqCst)
                && let Some(worker) = self.workers[id].get()
            {
                worker.unpark();
            }
        }
        /// Every thread wakes at most two others, so no thread pays for all.
        fn wake_below(&self, id: usize, open: usize) {
            for next in [2 * id + 1, 2 * id + 2] {
                if next <= open {
                    self.wake(next);
                }
            }
        }
        /// Close the job to new workers and wait for those that joined. The
        /// caller has found no work left, so late workers are not missed.
        fn close(&self) {
            self.state.fetch_and(!FIELD, Ordering::SeqCst);
            let running = || (self.state.load(Ordering::SeqCst) / RUNNING) & FIELD != 0;
            for _ in 0..SPIN_ITERS {
                if !running() {
                    break;
                }
                std::hint::spin_loop();
            }
            if running() {
                let mut guard = self.done_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.caller_parked.store(true, Ordering::SeqCst);
                while running() {
                    guard = self.done.wait(guard).unwrap_or_else(|e| e.into_inner());
                }
                self.caller_parked.store(false, Ordering::SeqCst);
            }
            self.job.store(std::ptr::null_mut(), Ordering::Relaxed);
        }
        /// Join the current job if worker `id` may and has not seen it yet.
        fn join(&self, id: usize, seen: &mut u64) -> Option<(*mut Job, usize)> {
            let mut word = self.state.load(Ordering::SeqCst);
            loop {
                let open = (word & FIELD) as usize;
                if id > open || word >> GENERATION == *seen {
                    return None;
                }
                #[cfg(test)]
                self.hold.here(tests::BEFORE_JOINING);
                match self.state.compare_exchange_weak(
                    word,
                    word + RUNNING,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => {
                        *seen = word >> GENERATION;
                        return Some((self.job.load(Ordering::Relaxed), open));
                    }
                    Err(now) => word = now,
                }
            }
        }
    }

    pub(super) struct Pool {
        /// Serializes outer pool dispatches so workers never oversubscribe.
        /// Stores `(spawned_workers, last_generation)`.
        dispatch: Mutex<(usize, u64)>,
        shared: Arc<Shared>,
    }

    impl Pool {
        fn new() -> Self {
            Self {
                dispatch: Mutex::new((0, 0)),
                shared: Arc::new(Shared {
                    state: AtomicU64::new(0),
                    job: AtomicPtr::new(std::ptr::null_mut()),
                    parked: std::array::from_fn(|_| AtomicBool::new(false)),
                    workers: std::array::from_fn(|_| OnceLock::new()),
                    caller_parked: AtomicBool::new(false),
                    done_lock: Mutex::new(()),
                    done: Condvar::new(),
                    #[cfg(test)]
                    hold: tests::Hold::default(),
                }),
            }
        }

        fn ensure_workers(&self, spawned: &mut usize, needed: usize) {
            while *spawned < needed {
                let id = *spawned + 1;
                let shared = Arc::clone(&self.shared);
                let builder = std::thread::Builder::new().name(format!("pe-world-{id}"));
                match builder.spawn(move || worker_loop(id, &shared)) {
                    Ok(handle) => {
                        let _ = self.shared.workers[id].set(handle.thread().clone());
                        *spawned += 1;
                    }
                    Err(_) => break,
                }
            }
        }

        /// Run `f(worker_id)` on the caller (worker `0`) and on up to
        /// `total_threads - 1` pool workers, and block until all that started
        /// are finished. `f` must hand out its work itself and return only
        /// when none is left: a worker that starts too late does not run it.
        pub(super) fn run_scoped<F>(&self, total_threads: usize, f: &F)
        where
            F: Fn(usize) + Sync,
        {
            self.run(total_threads, true, f)
        }

        /// As [`Self::run_scoped`], but while another thread uses the pool the
        /// caller does all the work itself instead of waiting for its turn.
        pub(super) fn run_or_alone<F>(&self, total_threads: usize, f: &F)
        where
            F: Fn(usize) + Sync,
        {
            self.run(total_threads, false, f)
        }

        fn run<F>(&self, total_threads: usize, wait: bool, f: &F)
        where
            F: Fn(usize) + Sync,
        {
            if total_threads <= 1 || IN_PARALLEL_SCOPE.with(Cell::get) {
                f(0);
                return;
            }
            struct ScopeGuard(bool);
            impl Drop for ScopeGuard {
                fn drop(&mut self) {
                    IN_PARALLEL_SCOPE.with(|flag| flag.set(self.0));
                }
            }
            let prev_scope = IN_PARALLEL_SCOPE.with(|flag| flag.replace(true));
            let _scope_guard = ScopeGuard(prev_scope);

            let turn = if wait {
                Some(self.dispatch.lock().unwrap_or_else(|e| e.into_inner()))
            } else {
                match self.dispatch.try_lock() {
                    Ok(state) => Some(state),
                    Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
                    Err(TryLockError::WouldBlock) => None,
                }
            };
            let Some(mut state) = turn else {
                f(0);
                return;
            };
            let desired_pool = (total_threads - 1).min(MAX_THREADS - 1);
            self.ensure_workers(&mut state.0, desired_pool);
            let pool_workers = state.0.min(desired_pool);
            if pool_workers == 0 {
                drop(state);
                f(0);
                return;
            }
            // Generation 0 means that a worker has seen no job yet.
            state.1 = (state.1 + 1).max(1);

            fn trampoline<F: Fn(usize) + Sync>(data: *const (), worker_id: usize) {
                let f = unsafe { &*(data as *const F) };
                f(worker_id);
            }

            let job = Job {
                call: trampoline::<F>,
                data: (f as *const F).cast::<()>(),
                panic: Mutex::new(None),
            };
            self.shared
                .job
                .store((&job as *const Job).cast_mut(), Ordering::Relaxed);
            let word = (state.1 << GENERATION) | pool_workers as u64;
            self.shared.state.store(word, Ordering::SeqCst);
            self.shared.wake_below(0, pool_workers);

            // The panic is caught, so `job` outlives every worker that joined.
            let caller_res = catch_unwind(AssertUnwindSafe(|| f(0)));
            self.shared.close();

            let mut first_panic = job.panic.into_inner().unwrap_or_else(|e| e.into_inner());
            if first_panic.is_none()
                && let Err(err) = caller_res
            {
                first_panic = Some(err);
            }
            drop(state);
            if let Some(payload) = first_panic {
                resume_unwind(payload);
            }
        }
    }

    fn worker_loop(id: usize, shared: &Shared) {
        IN_PARALLEL_SCOPE.with(|flag| flag.set(true));
        let mut seen = 0u64;
        loop {
            let (job_ptr, open) = 'wait: loop {
                for _ in 0..SPIN_ITERS {
                    if let Some(job) = shared.join(id, &mut seen) {
                        break 'wait job;
                    }
                    std::hint::spin_loop();
                }
                shared.parked[id].store(true, Ordering::SeqCst);
                // A job published before the flag was set wakes nobody here.
                let job = shared.join(id, &mut seen);
                if job.is_none() {
                    std::thread::park();
                }
                shared.parked[id].store(false, Ordering::SeqCst);
                if let Some(job) = job {
                    break 'wait job;
                }
            };
            shared.wake_below(id, open);
            #[cfg(test)]
            shared.hold.here(tests::BEFORE_RUNNING);

            // SAFETY: This worker is counted as running, so the caller cannot
            // leave `close` or drop the job until the `fetch_sub` below.
            {
                let job = unsafe { &*job_ptr };
                if let Err(payload) = catch_unwind(AssertUnwindSafe(|| (job.call)(job.data, id))) {
                    let mut slot = job.panic.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.is_none() {
                        *slot = Some(payload);
                    }
                }
            }
            // Do NOT touch `job_ptr` after this worker stops counting as running.
            let before = shared.state.fetch_sub(RUNNING, Ordering::SeqCst);
            if (before / RUNNING) & FIELD == 1 && shared.caller_parked.load(Ordering::SeqCst) {
                let _lock = shared.done_lock.lock().unwrap_or_else(|e| e.into_inner());
                shared.done.notify_one();
            }
        }
    }

    pub(super) fn global() -> &'static Pool {
        static POOLS: [OnceLock<Pool>; 2] = [const { OnceLock::new() }; 2];
        POOLS[usize::from(BESIDE.with(Cell::get))].get_or_init(Pool::new)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::AtomicUsize;
        use std::time::Duration;

        /// The caller wakes the first two workers itself, so each can be held.
        const WORKERS: usize = 2;
        pub(super) const BEFORE_JOINING: usize = 1;
        pub(super) const BEFORE_RUNNING: usize = 2;

        /// Holds the workers of one pool at a chosen place until the test lets
        /// them go.
        #[derive(Default)]
        pub(super) struct Hold {
            place: AtomicUsize,
            held: AtomicUsize,
        }
        impl Hold {
            pub(super) fn here(&self, place: usize) {
                if self.place.load(Ordering::SeqCst) == place {
                    self.held.fetch_add(1, Ordering::SeqCst);
                    until(|| self.place.load(Ordering::SeqCst) != place);
                    self.held.fetch_sub(1, Ordering::SeqCst);
                }
            }
            fn set(&self, place: usize) {
                self.place.store(place, Ordering::SeqCst);
            }
            fn release(&self) {
                self.set(0);
                until(|| self.held.load(Ordering::SeqCst) == 0);
            }
            fn caught(&self) {
                until(|| self.held.load(Ordering::SeqCst) == WORKERS);
            }
        }
        fn until(done: impl Fn() -> bool) {
            let start = std::time::Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(60), "waited too long");
                std::thread::yield_now();
            }
        }
        /// Wait until every worker has given up on the present job and sleeps.
        fn asleep(pool: &Pool) {
            until(|| (1..=WORKERS).all(|id| pool.shared.parked[id].load(Ordering::SeqCst)));
        }

        /// Both workers read that a job is open, and are held before they can
        /// join it. The pass ends without them.
        #[test]
        fn a_late_worker_never_runs_a_finished_pass() {
            let pool = Pool::new();
            let hold = &pool.shared.hold;
            for round in 0..50 {
                let ran = AtomicUsize::new(0);
                hold.set(BEFORE_JOINING);
                {
                    let data = vec![round; 1000];
                    pool.run_scoped(WORKERS + 1, &|_| {
                        assert!(data.iter().all(|&x| x == round));
                        ran.fetch_add(1, Ordering::SeqCst);
                        hold.caught();
                    });
                }
                // The data of the pass is gone, and both workers still believe
                // that its job is open.
                assert_eq!(ran.load(Ordering::SeqCst), 1, "the caller ran it alone");
                hold.release();
                asleep(&pool);
                assert_eq!(ran.load(Ordering::SeqCst), 1, "a late worker ran it");
                assert_eq!(pool.shared.state.load(Ordering::SeqCst) & (FIELD | FIELD * RUNNING), 0);
            }
        }

        /// The same workers wake up while the next pass runs. They must take
        /// part in that one, and only once.
        #[test]
        fn a_late_worker_joins_the_pass_that_runs_now() {
            let pool = Pool::new();
            let hold = &pool.shared.hold;
            for _ in 0..50 {
                let ran: [AtomicUsize; 2] = Default::default();
                hold.set(BEFORE_JOINING);
                pool.run_scoped(WORKERS + 1, &|_| {
                    ran[0].fetch_add(1, Ordering::SeqCst);
                    hold.caught();
                });
                pool.run_scoped(WORKERS + 1, &|id| {
                    ran[1].fetch_add(1, Ordering::SeqCst);
                    if id == 0 {
                        hold.release();
                        until(|| ran[1].load(Ordering::SeqCst) == 1 + WORKERS);
                    }
                });
                asleep(&pool);
                assert_eq!(ran.map(AtomicUsize::into_inner), [1, 1 + WORKERS]);
            }
        }

        /// A worker that has joined but not begun holds the caller back.
        #[test]
        fn the_caller_waits_for_a_worker_that_joined_but_is_slow() {
            let pool = Pool::new();
            let hold = &pool.shared.hold;
            hold.set(BEFORE_RUNNING);
            let (ran, returned) = (AtomicUsize::new(0), AtomicBool::new(false));
            std::thread::scope(|s| {
                s.spawn(|| {
                    pool.run_scoped(WORKERS + 1, &|id| {
                        ran.fetch_add(1, Ordering::SeqCst);
                        if id == 0 {
                            hold.caught();
                        }
                    });
                    returned.store(true, Ordering::SeqCst);
                });
                hold.caught();
                until(|| pool.shared.caller_parked.load(Ordering::SeqCst));
                std::thread::sleep(Duration::from_millis(20));
                assert!(!returned.load(Ordering::SeqCst), "the caller left a running worker");
                assert_eq!(ran.load(Ordering::SeqCst), 1);
                hold.release();
            });
            assert_eq!(ran.load(Ordering::SeqCst), 1 + WORKERS);
        }

        /// While one thread holds the pool, another that must not wait is done
        /// before the first has finished.
        #[test]
        fn a_caller_that_must_not_wait_works_alone_beside_a_taken_pool() {
            let pool = Pool::new();
            let (taken, done) = (AtomicBool::new(false), AtomicBool::new(false));
            let ran = AtomicUsize::new(0);
            std::thread::scope(|s| {
                s.spawn(|| {
                    pool.run_scoped(WORKERS + 1, &|id| {
                        if id == 0 {
                            taken.store(true, Ordering::SeqCst);
                            until(|| done.load(Ordering::SeqCst));
                        }
                    });
                });
                until(|| taken.load(Ordering::SeqCst));
                pool.run_or_alone(WORKERS + 1, &|id| {
                    assert_eq!(id, 0);
                    ran.fetch_add(1, Ordering::SeqCst);
                });
                assert_eq!(ran.load(Ordering::SeqCst), 1);
                done.store(true, Ordering::SeqCst);
            });
            // With the pool free again the workers help.
            pool.run_or_alone(WORKERS + 1, &|_| {
                ran.fetch_add(1, Ordering::SeqCst);
                until(|| ran.load(Ordering::SeqCst) == 2 + WORKERS);
            });
        }

        fn message(result: std::thread::Result<()>) -> String {
            *result.expect_err("the pass must panic").downcast::<String>().unwrap()
        }

        /// A panic of a worker reaches the caller after all others have
        /// finished, and one of the caller does not wait for late workers. The
        /// pool works on after both.
        #[test]
        fn a_panic_in_a_worker_or_beside_a_late_one_leaves_the_pool_sound() {
            let pool = Pool::new();
            let hold = &pool.shared.hold;
            for round in 0..20 {
                let (began, ended) = (AtomicUsize::new(0), AtomicUsize::new(0));
                let caught = catch_unwind(AssertUnwindSafe(|| {
                    pool.run_scoped(WORKERS + 1, &|id| {
                        began.fetch_add(1, Ordering::SeqCst);
                        until(|| began.load(Ordering::SeqCst) == 1 + WORKERS);
                        if id == 2 {
                            resume_unwind(Box::new(format!("worker {round}")));
                        }
                        std::thread::sleep(Duration::from_millis(1));
                        ended.fetch_add(1, Ordering::SeqCst);
                    });
                }));
                assert_eq!(ended.load(Ordering::SeqCst), WORKERS, "the panic overtook a worker");
                assert_eq!(message(caught), format!("worker {round}"));

                asleep(&pool);
                let ran = AtomicUsize::new(0);
                hold.set(BEFORE_JOINING);
                let caught = catch_unwind(AssertUnwindSafe(|| {
                    pool.run_scoped(WORKERS + 1, &|_| {
                        ran.fetch_add(1, Ordering::SeqCst);
                        hold.caught();
                        resume_unwind(Box::new(format!("caller {round}")));
                    });
                }));
                assert_eq!(message(caught), format!("caller {round}"));
                hold.release();
                asleep(&pool);
                assert_eq!(ran.load(Ordering::SeqCst), 1, "a late worker ran a failed pass");
            }
        }
    }
}

/// A pointer that several workers write through, each to elements of its own.
pub(crate) struct SyncMutPtr<T>(*mut T);

impl<T> SyncMutPtr<T> {
    pub(crate) fn new(slice: &mut [T]) -> Self {
        Self(slice.as_mut_ptr())
    }
    /// # Safety
    /// `offset` must lie inside the slice, and no two threads may use one
    /// element at a time unless both only read it.
    #[inline]
    pub(crate) unsafe fn add(&self, offset: usize) -> *mut T {
        unsafe { self.0.add(offset) }
    }
}

// SAFETY: Used strictly with disjoint elements inside scoped parallel
// dispatches where `T: Send`. Elements that several threads read are `Sync`.
unsafe impl<T: Send> Sync for SyncMutPtr<T> {}

/// How many pieces a pass hands out for each worker. The cores of one
/// processor can differ several times in speed, so a slow core must not hold a
/// large share when the others are done.
#[cfg(not(target_arch = "wasm32"))]
const PIECES: usize = 12;

/// Call `f` with ranges that together cover `0..len` exactly once.
///
/// Runs `f(0..len)` on the caller under the same conditions as
/// [`par_for_each_mut_chunks`].
pub fn par_ranges<F>(len: usize, threshold: usize, min_chunk: usize, f: F)
where
    F: Fn(std::ops::Range<usize>) + Sync,
{
    if len == 0 {
        return;
    }
    let workers = worker_count(len, threshold);
    #[cfg(not(target_arch = "wasm32"))]
    if workers > 1 {
        let chunk_size = len.div_ceil(workers * PIECES).max(min_chunk.max(1));
        if chunk_size < len {
            let next = AtomicUsize::new(0);
            let task = |_worker_id: usize| loop {
                let start = next.fetch_add(chunk_size, Ordering::Relaxed);
                if start >= len {
                    break;
                }
                f(start..(start + chunk_size).min(len));
            };
            pool::global().run_scoped(workers.min(len.div_ceil(chunk_size)), &task);
            return;
        }
    }
    let _ = (workers, min_chunk);
    f(0..len);
}

/// Process disjoint mutable chunks of `slice`, passing `(start_index, chunk)`
/// to `f`.
///
/// Runs serially without thread synchronization when `slice.len() < threshold`,
/// when `configured_threads() <= 1`, or on `wasm32`. When parallel, chunks are
/// claimed lock-free via an atomic counter for load balance across uneven tasks
/// and asymmetric CPU cores, while each chunk writes only to its own disjoint
/// elements.
pub fn par_for_each_mut_chunks<T, F>(slice: &mut [T], threshold: usize, min_chunk: usize, f: F)
where
    T: Send,
    F: Fn(usize, &mut [T]) + Sync,
{
    let len = slice.len();
    let base = SyncMutPtr::new(slice);
    par_ranges(len, threshold, min_chunk, |range| {
        // SAFETY: The ranges are disjoint and in bounds.
        let chunk = unsafe { std::slice::from_raw_parts_mut(base.add(range.start), range.len()) };
        f(range.start, chunk);
    });
}

/// Sort by an order in which no two elements that differ are equal, so that the result is the same
/// for any number of threads.
pub fn par_sort_by<T, F>(slice: &mut [T], threshold: usize, order: F)
where
    T: Send,
    F: Fn(&T, &T) -> std::cmp::Ordering + Sync,
{
    let workers = worker_count(slice.len(), threshold);
    if workers < 2 {
        return slice.sort_unstable_by(order);
    }
    let run = slice.len().div_ceil(workers).max(256);
    par_for_each_mut_dynamic(&mut slice.chunks_mut(run).collect::<Vec<_>>(), 2, |_, run| run.sort_unstable_by(&order));
    // This one finds the sorted runs and only merges them.
    slice.sort_by(order);
}

/// Mutate every element of `slice` in parallel chunks, passing `(index, &mut item)`.
pub fn par_for_each_mut<T, F>(slice: &mut [T], threshold: usize, f: F)
where
    T: Send,
    F: Fn(usize, &mut T) + Sync,
{
    par_for_each_mut_chunks(slice, threshold, 1, |start, chunk| {
        for (offset, item) in chunk.iter_mut().enumerate() {
            f(start + offset, item);
        }
    });
}

/// Take a large value apart on a thread of its own, so that nobody waits for its memory to be
/// freed. When that thread is behind, or can't start, the caller does it.
pub fn discard<T: Send + 'static>(value: T) {
    #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
    drop(value);
    #[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
    retire::submit(&retire::BIN, value);
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::mpsc::{SyncSender, sync_channel};
        static BIN: OnceLock<Option<SyncSender<Box<dyn Send>>>> = OnceLock::new();
        let bin = BIN.get_or_init(|| {
            let (bin, values) = sync_channel::<Box<dyn Send>>(4);
            let work = move || values.into_iter().for_each(drop);
            std::thread::Builder::new().name("pe-world-discard".into()).spawn(work).ok().map(|_| bin)
        });
        if let Some(bin) = bin {
            // What does not fit comes back and is dropped here.
            let _ = bin.try_send(Box::new(value));
        }
    }
}

/// The first thinning of the replay cache may release many snapshots on a
/// single frame. Do not put this work on the simulation queue. Its current
/// job may run indefinitely while the player keeps sending commands.
#[cfg(any(test, all(target_arch = "wasm32", target_feature = "atomics")))]
mod retire {
    use std::sync::{OnceLock, mpsc::SyncSender};

    type Sender = SyncSender<Box<dyn Send>>;

    #[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
    pub(super) static BIN: OnceLock<Sender> = OnceLock::new();

    pub(super) fn submit(bin: &OnceLock<Sender>, value: impl Send + 'static) {
        if let Some(tx) = bin.get() {
            // A full or disconnected queue returns the value for a local drop.
            let _ = tx.try_send(Box::new(value));
        }
    }

    #[cfg(test)]
    #[test]
    fn a_busy_or_absent_worker_releases_the_value_on_the_caller() {
        use std::sync::{Arc, mpsc::sync_channel};
        let bin = OnceLock::new();
        let value = Arc::new(());
        submit(&bin, value.clone());
        assert_eq!(Arc::strong_count(&value), 1);

        let (tx, rx) = sync_channel(1);
        assert!(bin.set(tx).is_ok());
        submit(&bin, value.clone());
        submit(&bin, value.clone());
        assert_eq!(Arc::strong_count(&value), 2);
        drop(rx.recv().unwrap());
        drop(rx);
        submit(&bin, value.clone());
        assert_eq!(Arc::strong_count(&value), 1);
    }
}

/// Whether `aside` has a thread to run something on.
pub const ASIDE: bool = cfg!(any(not(target_arch = "wasm32"), target_feature = "atomics"));

/// Opt-in helper registration for the dedicated simulation worker.
#[cfg(any(test, all(target_arch = "wasm32", target_feature = "atomics")))]
#[doc(hidden)]
pub mod web_helpers;

/// Only for short, independent, CPU-only batches with no JS handles or
/// dependencies on the renderer. The native scheduler is unchanged.
pub(crate) fn prepare_batches<T: Send>(
    items: &mut [T],
    threshold: usize,
    f: impl Fn(usize, &mut T) + Sync,
) {
    #[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
    if items.len() >= threshold {
        web_helpers::fill(items, f);
        return;
    }
    par_for_each_mut_dynamic(items, threshold, f)
}

/// The optional WebAssembly worker takes ownership of simulation jobs.
#[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
pub mod background {
    use std::sync::{OnceLock, mpsc::{SyncSender, sync_channel}};

    type Job = Box<dyn FnOnce() + Send + 'static>;
    static WORK: OnceLock<SyncSender<Job>> = OnceLock::new();

    /// Called once on a dedicated worker with its own TLS and stack.
    pub fn run() {
        let (tx, rx) = sync_channel::<Job>(1);
        if WORK.set(tx).is_err() {
            return;
        }
        for work in rx {
            work();
        }
    }

    /// Only owned, thread-safe snapshots and states ever cross this channel.
    /// As with the native discard thread, bound the queue to four values.
    pub fn run_discard() {
        let (tx, rx) = sync_channel(4);
        if super::retire::BIN.set(tx).is_ok() {
            rx.into_iter().for_each(drop);
        }
    }

    pub fn available() -> bool {
        WORK.get().is_some()
    }

    pub(super) fn submit(work: impl FnOnce() + Send + 'static) -> bool {
        WORK.get().is_some_and(|tx| tx.try_send(Box::new(work)).is_ok())
    }
}

/// Run `work` beside the caller, after what was given here before, on a thread that lives as long
/// as the program. Its passes have workers of their own, so neither waits for the other. False
/// when there is no such thread.
pub fn aside(work: impl FnOnce() + Send + 'static) -> bool {
    #[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
    {
        background::submit(work)
    }
    #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
    {
        drop(work);
        false
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::mpsc::{Sender, channel};
        type Work = Box<dyn FnOnce() + Send>;
        static QUEUE: OnceLock<Option<Sender<Work>>> = OnceLock::new();
        let queue = QUEUE.get_or_init(|| {
            let (queue, all) = channel::<Work>();
            let run = move || {
                BESIDE.with(|flag| flag.set(true));
                for work in all {
                    // Whoever waits for the result sees that it never comes.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
                }
            };
            // As much stack as the main thread has.
            let thread = std::thread::Builder::new().name("pe-world-aside".into()).stack_size(8 << 20);
            thread.spawn(run).ok().map(|_| queue)
        });
        queue.as_ref().is_some_and(|queue| queue.send(Box::new(work)).is_ok())
    }
}

/// One piece of work that a spare thread may do while its owner goes on. See [`errand`].
pub struct Errand<T>(Kept<T>);

#[cfg(target_arch = "wasm32")]
type Kept<T> = T;
#[cfg(not(target_arch = "wasm32"))]
type Kept<T> = Arc<errands::Task<T>>;

impl<T> Errand<T> {
    /// What came of it. Work that no thread has taken up yet is done here, so to hand something
    /// over never takes longer than to do it. A panic in the work goes on here.
    pub fn wait(self) -> T {
        #[cfg(target_arch = "wasm32")]
        {
            self.0
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.0.wait()
        }
    }
}

/// Give `work` to a spare thread and go on. Meant for a few larger pieces in a picture that need
/// nothing from each other: the threads that share out one pass over many items are others. Done
/// at once where there are no threads, or only one is wanted.
pub fn errand<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Errand<T> {
    #[cfg(target_arch = "wasm32")]
    {
        Errand(work())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let task = Arc::new(errands::Task::new(Box::new(work)));
        if configured_threads() > 1 {
            errands::send(task.clone());
        }
        Errand(task)
    }
}

/// Run both, `work` on a spare thread if one is free. Returns when both are done, so they may
/// borrow. A panic in either goes on in the caller.
#[cfg(not(target_arch = "wasm32"))]
pub fn beside<A: Send, B>(work: impl FnOnce() -> A + Send, here: impl FnOnce() -> B) -> (A, B) {
    if configured_threads() < 2 {
        return (work(), here());
    }
    let mut result = None;
    let borrowed: Box<dyn FnOnce() + Send + '_> = Box::new(|| result = Some(work()));
    // SAFETY: `Joined` waits for the task or takes it back before this frame ends, also when
    // `here` panics, so nothing that it borrows is gone while it runs.
    let owned: Box<dyn FnOnce() + Send> = unsafe { std::mem::transmute(borrowed) };
    struct Joined(Option<Arc<errands::Task<()>>>);
    impl Drop for Joined {
        fn drop(&mut self) {
            if let Some(task) = self.0.take() {
                task.settle();
            }
        }
    }
    let task = Arc::new(errands::Task::new(owned));
    let mut joined = Joined(Some(task.clone()));
    errands::send(task);
    let there = here();
    joined.0.take().unwrap().wait();
    (result.unwrap(), there)
}

/// Both, one after the other: there are no threads.
#[cfg(target_arch = "wasm32")]
pub fn beside<A, B>(work: impl FnOnce() -> A, here: impl FnOnce() -> B) -> (A, B) {
    (work(), here())
}

#[cfg(not(target_arch = "wasm32"))]
mod errands {
    use super::*;
    use std::any::Any;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::mpsc::{Sender, channel};

    enum State<T> {
        Waiting(Box<dyn FnOnce() -> T + Send>),
        Running,
        Done(Result<T, Box<dyn Any + Send>>),
        Gone,
    }

    pub struct Task<T> {
        state: Mutex<State<T>>,
        done: Condvar,
    }

    pub trait Run: Send + Sync {
        fn run(&self);
    }

    impl<T> Task<T> {
        pub fn new(work: Box<dyn FnOnce() -> T + Send>) -> Self {
            Self { state: Mutex::new(State::Waiting(work)), done: Condvar::new() }
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, State<T>> {
            self.state.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Do the work unless somebody has begun with it.
        fn begin(&self) {
            let mut state = self.lock();
            if !matches!(*state, State::Waiting(_)) {
                return;
            }
            let State::Waiting(work) = std::mem::replace(&mut *state, State::Running) else { unreachable!() };
            drop(state);
            let result = catch_unwind(AssertUnwindSafe(work));
            *self.lock() = State::Done(result);
            self.done.notify_all();
        }

        fn take(&self) -> Option<Result<T, Box<dyn Any + Send>>> {
            self.begin();
            let mut state = self.lock();
            while matches!(*state, State::Running) {
                state = self.done.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            match std::mem::replace(&mut *state, State::Gone) {
                State::Done(result) => Some(result),
                _ => None,
            }
        }

        pub fn wait(&self) -> T {
            match self.take().expect("an errand has one owner") {
                Ok(value) => value,
                Err(panic) => resume_unwind(panic),
            }
        }

        /// Wait without its result, while another panic is on its way.
        pub fn settle(&self) {
            drop(self.take());
        }
    }

    impl<T: Send> Run for Task<T> {
        fn run(&self) {
            self.begin();
        }
    }

    /// As many as there are larger pieces at a time.
    const THREADS: usize = 4;

    pub fn send(task: Arc<dyn Run>) {
        static QUEUE: OnceLock<Option<Sender<Arc<dyn Run>>>> = OnceLock::new();
        let queue = QUEUE.get_or_init(|| {
            let (queue, tasks) = channel::<Arc<dyn Run>>();
            let tasks = Arc::new(Mutex::new(tasks));
            let mut any = false;
            for k in 0..THREADS.min(default_threads()) {
                let tasks = tasks.clone();
                let next = move || tasks.lock().ok()?.recv().ok();
                let run = move || {
                    while let Some(task) = next() {
                        task.run();
                    }
                };
                // As much stack as the main thread has.
                let thread = std::thread::Builder::new().name(format!("pe-errand-{k}")).stack_size(8 << 20);
                any |= thread.spawn(run).is_ok();
            }
            any.then_some(queue)
        });
        if let Some(queue) = queue {
            // Its owner does what never arrives.
            let _ = queue.send(task);
        }
    }
}

/// Claim elements of `slice` dynamically one at a time across workers.
///
/// Ideal for coarse, uneven work items (such as physics islands sorted by
/// descending constraint weight) where grouping two heavy neighbors into the
/// same chunk would create straggler tail latency.
pub fn par_for_each_mut_dynamic<T, F>(slice: &mut [T], threshold: usize, f: F)
where
    T: Send,
    F: Fn(usize, &mut T) + Sync,
{
    claim_each(slice, threshold, true, f);
}

/// As [`par_for_each_mut_dynamic`], for a caller that must not wait for the
/// work of another thread: while the pool is taken it does everything itself.
pub fn par_for_each_mut_or_alone<T, F>(slice: &mut [T], threshold: usize, f: F)
where
    T: Send,
    F: Fn(usize, &mut T) + Sync,
{
    claim_each(slice, threshold, false, f);
}

fn claim_each<T, F>(slice: &mut [T], threshold: usize, wait: bool, f: F)
where
    T: Send,
    F: Fn(usize, &mut T) + Sync,
{
    let len = slice.len();
    if len == 0 {
        return;
    }
    let workers = worker_count(len, threshold);
    #[cfg(not(target_arch = "wasm32"))]
    if workers > 1 {
        let next = AtomicUsize::new(0);
        let base = SyncMutPtr::new(slice);
        let task = |_worker_id: usize| loop {
            let idx = next.fetch_add(1, Ordering::Relaxed);
            if idx >= len {
                break;
            }
            // SAFETY: Every `idx < len` is claimed at most once across workers.
            let item = unsafe { &mut *base.add(idx) };
            f(idx, item);
        };
        if wait {
            pool::global().run_scoped(workers, &task);
        } else {
            pool::global().run_or_alone(workers, &task);
        }
        return;
    }
    let _ = (workers, wait);
    for (idx, item) in slice.iter_mut().enumerate() {
        f(idx, item);
    }
}

/// Run `f(stage, item)` for every item of every stage on up to `threads` threads.
/// `stages` tells how many items each has. A stage begins once the one before it
/// is finished, but the threads are woken only once for all.
///
/// Each thread begins with the same share of the items in every stage, and in the
/// next call too, so what it works on stays in the cache of its core. Only then
/// it helps the others.
pub(crate) fn par_stages<F>(stages: &[usize], threads: usize, f: F)
where
    F: Fn(usize, usize) + Sync,
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        let most = stages.iter().copied().max().unwrap_or(0);
        let workers = worker_count(most, 2).min(threads);
        if workers > 1 {
            // Whether an item is taken, and how many of each stage are not done.
            let taken: Vec<AtomicBool> = (0..stages.iter().sum()).map(|_| AtomicBool::new(false)).collect();
            let open: Vec<AtomicUsize> = stages.iter().map(|&count| AtomicUsize::new(count)).collect();
            /// Counts an item as done, also if it panics, so nobody waits for it.
            struct Done<'a>(&'a AtomicUsize);
            impl Drop for Done<'_> {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                }
            }
            let task = |worker: usize| {
                let mut first = 0;
                for (stage, (&count, open)) in stages.iter().zip(&open).enumerate() {
                    let taken = &taken[first..first + count];
                    let home = count * worker / workers;
                    for item in (home..count).chain(0..home) {
                        if !taken[item].load(Ordering::Relaxed) && !taken[item].swap(true, Ordering::Relaxed) {
                            let _done = Done(open);
                            f(stage, item);
                        }
                    }
                    let mut spins = 0;
                    while open.load(Ordering::Acquire) > 0 {
                        spins += 1;
                        if spins < STAGE_SPINS {
                            std::hint::spin_loop();
                        } else {
                            std::thread::yield_now();
                        }
                    }
                    first += count;
                }
            };
            pool::global().run_scoped(workers, &task);
            return;
        }
    }
    let _ = threads;
    for (stage, &count) in stages.iter().enumerate() {
        (0..count).for_each(|item| f(stage, item));
    }
}

/// How often a thread looks whether a stage is finished before it lets another
/// thread have its core.
#[cfg(not(target_arch = "wasm32"))]
const STAGE_SPINS: u32 = 4096;

/// Mutate every element of `slice` on up to `threads` threads, each the same ones in
/// every call if it can. See [`par_stages`].
pub(crate) fn par_for_each_mut_at_home<T, F>(slice: &mut [T], threads: usize, f: F)
where
    T: Send,
    F: Fn(&mut T) + Sync,
{
    if threads <= 1 {
        slice.iter_mut().for_each(f);
        return;
    }
    let len = slice.len();
    let base = SyncMutPtr::new(slice);
    // SAFETY: Every item is in bounds and runs once.
    par_stages(&[len], threads, |_, item| f(unsafe { &mut *base.add(item) }));
}

/// Append `f(index, item)` of every item to `out` in exact input index order.
///
/// Workers write only into disjoint slots, so the order never depends on
/// thread count or scheduling. Room reserved in `out` is used as it is. If `f`
/// panics, the results made so far are leaked.
pub fn par_extend<T, R, F>(out: &mut Vec<R>, items: &[T], threshold: usize, f: F)
where
    T: Sync,
    R: Send,
    F: Fn(usize, &T) -> R + Sync,
{
    out.reserve(items.len());
    let slots = SyncMutPtr::new(&mut out.spare_capacity_mut()[..items.len()]);
    par_ranges(items.len(), threshold, 1, |range| {
        for k in range {
            // SAFETY: Every index is in bounds and belongs to one range.
            unsafe { (*slots.add(k)).write(f(k, &items[k])) };
        }
    });
    // SAFETY: The ranges covered every index, so every slot is written.
    unsafe { out.set_len(out.len() + items.len()) };
}

/// Map `items` to `Vec<R>` in exact input index order. Every thread that takes part gets a seat of
/// its own from `seat`, on that thread, and keeps it for all the items that it claims, one at a time.
pub(crate) fn par_map_seated<T, R, S>(
    items: &[T],
    threshold: usize,
    seat: impl Fn() -> S + Sync,
    f: impl Fn(&mut S, &T) -> R + Sync,
) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    let workers = worker_count(items.len(), threshold);
    #[cfg(not(target_arch = "wasm32"))]
    if workers > 1 {
        let mut out = Vec::with_capacity(items.len());
        let slots = SyncMutPtr::new(&mut out.spare_capacity_mut()[..items.len()]);
        let next = AtomicUsize::new(0);
        pool::global().run_scoped(workers, &|_| {
            let claim = || Some(next.fetch_add(1, Ordering::Relaxed)).filter(|k| *k < items.len());
            let Some(mut k) = claim() else { return };
            let mut seat = seat();
            loop {
                // SAFETY: Every index is in bounds and claimed once.
                unsafe { (*slots.add(k)).write(f(&mut seat, &items[k])) };
                match claim() {
                    Some(next) => k = next,
                    None => break,
                }
            }
        });
        // SAFETY: The caller returns only once every index is claimed and its slot written.
        unsafe { out.set_len(items.len()) };
        return out;
    }
    let _ = workers;
    let mut seat = seat();
    items.iter().map(|item| f(&mut seat, item)).collect()
}

/// Map `items` to `Vec<R>` in exact input index order. See [`par_extend`].
pub fn par_map_indexed<T, R, F>(items: &[T], threshold: usize, f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(usize, &T) -> R + Sync,
{
    let mut out = Vec::new();
    par_extend(&mut out, items, threshold, f);
    out
}

/// Fallible [`par_map_indexed`]. Always returns the first error in canonical
/// input index order (`0..items.len()`), matching serial short-circuit errors.
pub fn par_try_map_indexed<T, R, E, F>(
    items: &[T],
    threshold: usize,
    f: F,
) -> std::result::Result<Vec<R>, E>
where
    T: Sync,
    R: Send,
    E: Send,
    F: Fn(usize, &T) -> std::result::Result<R, E> + Sync,
{
    let len = items.len();
    if len == 0 {
        return Ok(Vec::new());
    }
    let workers = worker_count(len, threshold);
    #[cfg(not(target_arch = "wasm32"))]
    if workers > 1 {
        let results = par_map_indexed(items, threshold, f);
        return results.into_iter().collect();
    }
    let _ = workers;
    items.iter().enumerate().map(|(i, x)| f(i, x)).collect()
}

/// Map chunks of `items` via `f(start_index, chunk) -> Vec<R>` and flatten
/// back in exact canonical input order.
///
/// Useful when workers benefit from chunk-local scratch or memoization caches
/// without touching any shared mutable state.
pub fn par_map_chunks<T, R, F>(
    items: &[T],
    threshold: usize,
    min_chunk: usize,
    f: F,
) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(usize, &[T]) -> Vec<R> + Sync,
{
    let len = items.len();
    if len == 0 {
        return Vec::new();
    }
    let workers = worker_count(len, threshold);
    #[cfg(not(target_arch = "wasm32"))]
    if workers > 1 {
        let target_chunks = (workers * 4).min(len);
        let chunk_size = len.div_ceil(target_chunks).max(min_chunk.max(1));
        if chunk_size < len {
            let chunk_count = len.div_ceil(chunk_size);
            let mut chunk_outputs: Vec<Option<Vec<R>>> = (0..chunk_count).map(|_| None).collect();
            let next_chunk = AtomicUsize::new(0);
            let base = SyncMutPtr::new(&mut chunk_outputs);
            let task = |_worker_id: usize| loop {
                let chunk_idx = next_chunk.fetch_add(1, Ordering::Relaxed);
                if chunk_idx >= chunk_count {
                    break;
                }
                let start = chunk_idx * chunk_size;
                let end = (start + chunk_size).min(len);
                // SAFETY: Every `chunk_idx < chunk_count` is claimed at most once.
                let slot = unsafe { &mut *base.add(chunk_idx) };
                *slot = Some(f(start, &items[start..end]));
            };
            pool::global().run_scoped(workers, &task);
            let mut out = Vec::with_capacity(len);
            for slot in chunk_outputs {
                out.extend(slot.expect("every parallel chunk output is initialized"));
            }
            return out;
        }
    }
    let _ = (workers, min_chunk);
    f(0, items)
}

/// Fallible [`par_map_chunks`]. Always returns the first error in canonical
/// input index order.
pub fn par_try_map_chunks<T, R, E, F>(
    items: &[T],
    threshold: usize,
    min_chunk: usize,
    f: F,
) -> std::result::Result<Vec<R>, E>
where
    T: Sync,
    R: Send,
    E: Send,
    F: Fn(usize, &[T]) -> Vec<std::result::Result<R, E>> + Sync,
{
    let results = par_map_chunks(items, threshold, min_chunk, f);
    results.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errands_run_beside_their_owner_or_are_done_by_it() {
        use std::sync::mpsc::channel;
        // One that somebody else begins: its owner only goes on after a word from it.
        let (began, seen) = channel();
        let task = errand(move || {
            began.send(std::thread::current().id()).unwrap();
            7
        });
        let there = seen.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        assert_ne!(there, std::thread::current().id());
        assert_eq!(task.wait(), 7);
        // One thread means none to spare.
        with_threads(1, || {
            let me = std::thread::current().id();
            assert_eq!(errand(move || std::thread::current().id()).wait(), me);
            let (a, b) = beside(|| std::thread::current().id(), || std::thread::current().id());
            assert_eq!((a, b), (me, me));
        });
        // Far more than there are threads, waited for from the last to the first.
        let many: Vec<_> = (0..200u64).map(|n| errand(move || n * n)).collect();
        assert_eq!(many.into_iter().rev().map(Errand::wait).sum::<u64>(), (0..200u64).map(|n| n * n).sum::<u64>());
    }

    #[test]
    fn beside_borrows_and_passes_panics_on() {
        for _ in 0..200 {
            let (mut left, mut right) = (vec![1u32; 64], vec![2u32; 64]);
            let (a, b) = beside(
                || {
                    left.iter_mut().for_each(|v| *v += 1);
                    left.iter().sum::<u32>()
                },
                || {
                    right.iter_mut().for_each(|v| *v += 1);
                    right.iter().sum::<u32>()
                },
            );
            assert_eq!((a, b), (128, 192));
            assert_eq!((left[63], right[63]), (2, 3));
        }
        let caught = |f: &dyn Fn()| std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err();
        assert!(caught(&|| drop(beside(|| panic!("there"), || 1))));
        // The other half ends before the panic leaves, as it borrows.
        let whole = AtomicUsize::new(0);
        assert!(caught(&|| {
            beside(
                || {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    whole.fetch_add(1, Ordering::SeqCst);
                },
                || panic!("here"),
            );
        }));
        assert_eq!(whole.load(Ordering::SeqCst), 1);
        assert!(caught(&|| errand(|| panic!("there")).wait()));
        assert_eq!(errand(|| 3).wait(), 3);
    }

    #[test]
    fn a_pass_aside_and_a_pass_here_do_not_wait_for_each_other() {
        use std::sync::mpsc::channel;
        let ((started, began), (finish, end), (send, sum)) = (channel(), channel::<()>(), channel());
        let end = std::sync::Mutex::new(end);
        assert!(aside(move || {
            let all = with_threads(4, || {
                par_map_indexed(&[1u32, 2, 3, 4], 1, |i, v| {
                    if i == 0 {
                        started.send(()).unwrap();
                        end.lock().unwrap().recv().unwrap();
                    }
                    v * 2
                })
            });
            send.send(all.iter().sum::<u32>()).unwrap();
        }));
        began.recv().unwrap();
        // The pass aside is in the middle, and this one has all its workers.
        let threads = with_threads(4, || {
            let here = std::sync::Barrier::new(4);
            par_map_indexed(&[(); 4], 1, |_, ()| {
                here.wait();
                std::thread::current().id()
            })
        });
        assert_eq!(threads.iter().collect::<std::collections::HashSet<_>>().len(), 4);
        finish.send(()).unwrap();
        assert_eq!(sum.recv().unwrap(), 20);
        // Work that panics ends alone.
        let (send, more) = channel::<()>();
        assert!(aside(move || {
            let _held = send;
            panic!("on purpose");
        }));
        assert!(more.recv().is_err());
        let (send, more) = channel();
        assert!(aside(move || send.send(7).unwrap()));
        assert_eq!(more.recv(), Ok(7));
    }
    #[test]
    fn what_is_discarded_is_dropped_in_the_end() {
        let one = std::sync::Arc::new(());
        for _ in 0..64 {
            discard(vec![one.clone(); 100]);
        }
        let start = std::time::Instant::now();
        while std::sync::Arc::strong_count(&one) > 1 {
            assert!(start.elapsed().as_secs() < 20);
            std::thread::yield_now();
        }
    }

    #[test]
    fn primitives_match_across_thread_counts_and_preserve_canonical_order() {
        let input: Vec<u64> = (0..257).map(|i| (i * 2654435761) ^ 0x5a5a_a5a5).collect();
        let compute = |idx: usize, &x: &u64| {
            let mut v = x.wrapping_add(idx as u64);
            for _ in 0..8 {
                v = v.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            }
            (idx, v)
        };
        let baseline = with_threads(1, || par_map_indexed(&input, 4, compute));
        for threads in [2, 3, 4, 8] {
            let mapped = with_threads(threads, || par_map_indexed(&input, 4, compute));
            assert_eq!(mapped, baseline, "par_map_indexed diverged at {threads} threads");

            let chunked = with_threads(threads, || {
                par_map_chunks(&input, 4, 2, |start, chunk| {
                    chunk
                        .iter()
                        .enumerate()
                        .map(|(off, x)| compute(start + off, x))
                        .collect()
                })
            });
            assert_eq!(chunked, baseline, "par_map_chunks diverged at {threads} threads");

            let mut mutated: Vec<(usize, u64)> = input.iter().map(|&x| (0, x)).collect();
            with_threads(threads, || {
                par_for_each_mut(&mut mutated, 4, |idx, slot| {
                    *slot = compute(idx, &slot.1);
                });
            });
            assert_eq!(mutated, baseline, "par_for_each_mut diverged at {threads} threads");
        }
    }

    #[test]
    fn try_map_reports_first_canonical_error() {
        let input: Vec<usize> = (0..64).collect();
        for threads in [1, 2, 4, 8] {
            let res: std::result::Result<Vec<usize>, usize> = with_threads(threads, || {
                par_try_map_indexed(&input, 4, |idx, &x| {
                    if x == 17 || x == 42 || x == 55 {
                        Err(idx)
                    } else {
                        Ok(x * 2)
                    }
                })
            });
            assert_eq!(res, Err(17), "wrong first error at {threads} threads");
        }
    }

    /// Short passes in quick succession start while workers of the pass
    /// before still wake up, join late or go to sleep.
    #[test]
    fn short_passes_run_every_index_exactly_once() {
        let mut hits = vec![0u32; 97];
        let mut expected = 0;
        for round in 0..4000usize {
            let len = 2 + round % 96;
            with_threads(2 + round % (MAX_THREADS - 1), || {
                par_for_each_mut_chunks(&mut hits[..len], 2, 1 + round % 5, |_, chunk| {
                    chunk.iter_mut().for_each(|h| *h += 1);
                });
            });
            expected += len as u64;
            if round % 500 == 0 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert_eq!(hits.iter().map(|&h| u64::from(h)).sum::<u64>(), expected, "round {round}");
        }
    }

    /// The caller finds no work left while a worker still holds some.
    #[test]
    fn a_pass_waits_for_the_workers_that_joined() {
        for _ in 0..20 {
            let mut done = vec![false; 8];
            with_threads(8, || {
                par_for_each_mut_dynamic(&mut done, 2, |k, slot| {
                    if k > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    *slot = true;
                });
            });
            assert!(done.iter().all(|&d| d));
        }
    }

    #[test]
    fn a_stage_begins_once_the_one_before_is_finished() {
        let stages = [40, 0, 1, 7, 40];
        for threads in [1, 2, 3, 8, 16] {
            for _ in 0..200 {
                let ran: Vec<Vec<AtomicUsize>> =
                    stages.iter().map(|&count| (0..count).map(|_| AtomicUsize::new(0)).collect()).collect();
                with_threads(threads, || {
                    par_stages(&stages, threads, |stage, item| {
                        let all = |stage: &Vec<AtomicUsize>, n| stage.iter().all(|x| x.load(Ordering::SeqCst) == n);
                        assert!(ran[..stage].iter().all(|before| all(before, 1)), "{threads} threads: stage {stage}");
                        assert!(ran[stage + 1..].iter().all(|after| all(after, 0)), "{threads} threads: stage {stage}");
                        ran[stage][item].fetch_add(1, Ordering::SeqCst);
                    });
                });
                assert!(ran.iter().flatten().all(|x| x.load(Ordering::SeqCst) == 1), "{threads} threads");
            }
        }
    }

    #[test]
    fn a_panic_in_a_stage_reaches_the_caller() {
        for round in 0..20 {
            let caught = std::panic::catch_unwind(|| {
                with_threads(4, || {
                    par_stages(&[16, 16], 4, |stage, item| assert!(stage == 1 || item != round % 16, "planned"));
                });
            });
            assert!(caught.is_err());
        }
        let ran = AtomicUsize::new(0);
        with_threads(4, || par_stages(&[16], 4, |_, _| _ = ran.fetch_add(1, Ordering::SeqCst)));
        assert_eq!(ran.into_inner(), 16);
    }

    #[test]
    fn nested_parallel_calls_never_deadlock() {
        let outer: Vec<usize> = (0..16).collect();
        let inner: Vec<usize> = (0..16).collect();
        let expected: Vec<Vec<usize>> = with_threads(1, || {
            par_map_indexed(&outer, 2, |_, &a| {
                par_map_indexed(&inner, 2, |_, &b| a * 100 + b)
            })
        });
        for threads in [2, 4, 8] {
            let actual = with_threads(threads, || {
                par_map_indexed(&outer, 2, |_, &a| {
                    par_map_indexed(&inner, 2, |_, &b| a * 100 + b)
                })
            });
            assert_eq!(actual, expected, "nested parallel diverged at {threads}");
        }
    }

    #[test]
    fn panic_inside_worker_propagates_cleanly_and_pool_stays_healthy() {
        let input: Vec<usize> = (0..32).collect();
        let caught = std::panic::catch_unwind(|| {
            with_threads(4, || {
                par_map_indexed(&input, 2, |idx, _| {
                    if idx == 19 {
                        panic!("synthetic worker panic");
                    }
                    idx
                })
            })
        });
        assert!(caught.is_err());
        // Pool remains completely operational after a caught worker panic.
        let ok = with_threads(4, || par_map_indexed(&input, 2, |idx, &x| idx + x));
        assert_eq!(ok.len(), 32);
        assert_eq!(ok[19], 38);
    }

    fn build_multi_island_physics(islands: usize) -> (crate::Physics, crate::Terrain) {
        use crate::physics::{
            Body, BodyKind, CharacterMove, Joint, JointKind, Physics, PhysicsConfig, Shape, Spring,
            Wheel,
        };
        let mut config = PhysicsConfig {
            substeps: 2,
            iterations: 8,
            ..Default::default()
        };
        let mut bodies: Vec<(String, Body, [f32; 3])> = Vec::new();
        let mut joints = Vec::new();
        for isl in 0..islands {
            let gx = (isl % 4) as f32 * 8.0 - 12.0;
            let gz = (isl / 4) as f32 * 8.0 - 12.0;
            // Static plinth per island — static bodies must NOT merge dynamic islands.
            bodies.push((
                format!("pad_{isl:02}"),
                Body {
                    kind: BodyKind::Static,
                    shape: Shape::Box {
                        half_extents: [2.5, 0.2, 2.5],
                    },
                    ..Default::default()
                },
                [gx, 0.2, gz],
            ));
            match isl % 3 {
                0 => {
                    // 4-high box stack + 4 falling spheres + 2 capsules = 10 dynamic bodies.
                    for level in 0..4 {
                        bodies.push((
                            format!("isl{isl:02}_box{level}"),
                            Body {
                                shape: Shape::Box {
                                    half_extents: [0.3, 0.3, 0.3],
                                },
                                friction: 0.7,
                                restitution: 0.1,
                                ..Default::default()
                            },
                            [gx - 0.8 + (level as f32) * 0.015, 0.72 + (level as f32) * 0.62, gz],
                        ));
                    }
                    for k in 0..4 {
                        bodies.push((
                            format!("isl{isl:02}_sph{k}"),
                            Body {
                                shape: Shape::Sphere { radius: 0.24 },
                                restitution: 0.45,
                                ccd: k == 0,
                                velocity: if k == 0 { [0.6, -2.5, -0.3] } else { [0.0; 3] },
                                ..Default::default()
                            },
                            [
                                gx + 0.7 + (k % 2) as f32 * 0.52,
                                1.1 + (k / 2) as f32 * 0.65,
                                gz - 0.2 + (k % 2) as f32 * 0.4,
                            ],
                        ));
                    }
                    for k in 0..2 {
                        bodies.push((
                            format!("isl{isl:02}_cap{k}"),
                            Body {
                                shape: Shape::Capsule {
                                    radius: 0.18,
                                    half_height: 0.28,
                                },
                                restitution: 0.25,
                                ..Default::default()
                            },
                            [gx + 0.1, 0.95 + (k as f32) * 1.0, gz + 0.9],
                        ));
                    }
                }
                1 => {
                    // Jointed mechanism: static anchor + 3-link hinge/ball/distance chain + 6 crates = 9 dynamic.
                    let anchor_id = format!("isl{isl:02}_post");
                    bodies.push((
                        anchor_id.clone(),
                        Body {
                            kind: BodyKind::Static,
                            shape: Shape::Box {
                                half_extents: [0.15, 0.15, 0.15],
                            },
                            ..Default::default()
                        },
                        [gx, 3.0, gz],
                    ));
                    let mut prev = anchor_id;
                    for link in 0..3 {
                        let id = format!("isl{isl:02}_arm{link}");
                        bodies.push((
                            id.clone(),
                            Body {
                                shape: Shape::Box {
                                    half_extents: [0.16, 0.35, 0.16],
                                },
                                mass: 1.5,
                                ..Default::default()
                            },
                            [gx + 0.2 * (link + 1) as f32, 2.5 - (link as f32) * 0.72, gz],
                        ));
                        let kind = match link {
                            0 => JointKind::Hinge {
                                axis_a: [0., 0., 1.],
                                axis_b: [0., 0., 1.],
                                motor_speed: 0.5,
                                max_torque: 4.0,
                                limits: Some([-1.2, 1.2]),
                                spring: Some(Spring {
                                    stiffness: 18.0,
                                    damping: 2.0,
                                    rest: 0.0,
                                    max_force: 25.0,
                                }),
                            },
                            1 => JointKind::ConeTwist {
                                axis_a: [0., -1., 0.],
                                axis_b: [0., 1., 0.],
                                swing: 0.9,
                                twist: Some([-0.5, 0.5]),
                                spring: None,
                                target: None,
                            },
                            _ => JointKind::Ball,
                        };
                        joints.push(Joint {
                            id: None,
                            a: prev.clone(),
                            b: id.clone(),
                            anchor_a: [0., -0.35, 0.],
                            anchor_b: [0., 0.35, 0.],
                            kind,
                            contacts: false,
                            ..Joint::default()
                        });
                        prev = id;
                    }
                    for k in 0..6 {
                        bodies.push((
                            format!("isl{isl:02}_crate{k}"),
                            Body {
                                shape: Shape::Box {
                                    half_extents: [0.22, 0.22, 0.22],
                                },
                                restitution: 0.2,
                                ..Default::default()
                            },
                            [
                                gx - 1.1 + (k % 3) as f32 * 0.48,
                                0.65 + (k / 3) as f32 * 0.48,
                                gz + 0.6,
                            ],
                        ));
                    }
                }
                _ => {
                    // Wheeled chassis + pile + kinematic character = 10 dynamic + 1 kinematic.
                    let chassis_id = format!("isl{isl:02}_car");
                    bodies.push((
                        chassis_id,
                        Body {
                            shape: Shape::Box {
                                half_extents: [0.7, 0.25, 1.1],
                            },
                            mass: 12.0,
                            ..Default::default()
                        },
                        [gx, 0.95, gz],
                    ));
                    for k in 0..9 {
                        bodies.push((
                            format!("isl{isl:02}_pile{k}"),
                            Body {
                                shape: Shape::Box {
                                    half_extents: [0.2, 0.2, 0.2],
                                },
                                restitution: 0.35,
                                ..Default::default()
                            },
                            [
                                gx + 1.2 + (k % 3) as f32 * 0.42,
                                0.65 + (k / 3) as f32 * 0.44,
                                gz - 0.8,
                            ],
                        ));
                    }
                    bodies.push((
                        format!("isl{isl:02}_walker"),
                        Body {
                            kind: BodyKind::Kinematic,
                            shape: Shape::Capsule {
                                radius: 0.22,
                                half_height: 0.35,
                            },
                            ..Default::default()
                        },
                        [gx - 1.4, 1.0, gz - 1.0],
                    ));
                }
            }
        }
        config.joints = joints;
        let mut world = Physics::new(config).unwrap();
        for (id, body, pos) in bodies {
            world.insert(&id, &body, pos, [0., 0., 0., 1.]).unwrap();
        }
        // Attach wheels to cars on tick 0 so wheel sweep path is also exercised.
        let _ = (Wheel::default(), CharacterMove::default());
        world.validate().unwrap();
        (world, crate::Terrain::default())
    }

    fn step_multi_island(
        world: &mut crate::Physics,
        terrain: &crate::Terrain,
        islands: usize,
        ticks: u32,
    ) -> Vec<String> {
        use crate::physics::{BodyAction, CharacterMove, Wheel};
        let mut digests = Vec::new();
        for tick in 1..=ticks {
            for isl in (2..islands).step_by(3) {
                let car = format!("isl{isl:02}_car");
                for (mx, mz) in [(-0.55, -0.7), (0.55, -0.7), (-0.55, 0.7), (0.55, 0.7)] {
                    world
                        .apply(
                            &car,
                            BodyAction::Wheel(Wheel {
                                mount: [mx, -0.2, mz],
                                stiffness: 1800.0,
                                damping: 180.0,
                                drive: 8.0,
                                ..Default::default()
                            }),
                        )
                        .unwrap();
                }
                let walker = format!("isl{isl:02}_walker");
                world
                    .apply(
                        &walker,
                        BodyAction::MoveAndSlide(CharacterMove {
                            displacement: [0.02, -0.05, 0.015],
                            ..Default::default()
                        }),
                    )
                    .unwrap();
            }
            if tick % 25 == 10 {
                for isl in 0..islands {
                    let target = match isl % 3 {
                        0 => format!("isl{isl:02}_box0"),
                        1 => format!("isl{isl:02}_arm2"),
                        _ => format!("isl{isl:02}_pile4"),
                    };
                    let bits = crate::sim::mix(0x51a7 ^ tick ^ (isl as u32 * 97));
                    let imp = [
                        ((bits & 255) as f32 / 128.0 - 1.0) * 1.4,
                        0.6,
                        (((bits >> 8) & 255) as f32 / 128.0 - 1.0) * 1.4,
                    ];
                    world.apply(&target, BodyAction::Impulse(imp)).unwrap();
                }
            }
            world.step_at(terrain, -10.0, tick).unwrap();
            if tick % 20 == 0 || tick == ticks {
                digests.push(crate::fingerprint(world));
            }
        }
        digests
    }

    #[test]
    fn physics_multi_island_bit_parity_across_thread_counts() {
        let islands = 12;
        let (template, terrain) = build_multi_island_physics(islands);
        assert!(template.len() > 120, "expected 120+ bodies, got {}", template.len());

        let run_with = |threads: usize| {
            with_threads(threads, || {
                let mut w = template.clone();
                let before = crate::physics::parallel_splits();
                let digests = step_multi_island(&mut w, &terrain, islands, 80);
                let after = crate::physics::parallel_splits();
                let bytes = serde_json::to_vec(&w).unwrap();
                (
                    digests,
                    bytes,
                    (after.0 - before.0, after.1 - before.1),
                )
            })
        };

        let (base_digests, base_bytes, splits_1) = run_with(1);
        assert_eq!(splits_1, (0, 0), "1 thread must not split contacts or islands");

        for threads in [2, 4, 8] {
            let (digests, bytes, (contact_splits, island_splits)) = run_with(threads);
            assert!(
                contact_splits > 10,
                "{threads} threads split only {contact_splits} contact passes"
            );
            assert!(
                island_splits > 50,
                "{threads} threads split only {island_splits} island solves"
            );
            assert_eq!(digests, base_digests, "physics digests diverged at {threads} threads");
            assert_eq!(bytes, base_bytes, "physics snapshot diverged at {threads} threads");
        }
    }

    /// Decks that carry their crates in a moving reference frame, one per roll
    /// angle, beside a tilted ramp and loose tilted boxes in world space. Past
    /// about 57 degrees a crate stands on its deck only by the deck's own up.
    fn build_tilted_frames(rolls: &[f64]) -> crate::Physics {
        use crate::physics::{Body, BodyKind, Physics, PhysicsConfig, Shape};
        let mut w = Physics::new(PhysicsConfig::default()).unwrap();
        let rotation = |q: glam::DQuat| q.normalize().to_array().map(|x| x as f32);
        let slab = |kind| Body {
            kind,
            shape: Shape::Box { half_extents: [6., 0.25, 6.] },
            terrain: false,
            ..Default::default()
        };
        let small = |frame: Option<String>| Body {
            shape: Shape::Box { half_extents: [0.4; 3] },
            mass: 5.,
            friction: 0.8,
            terrain: false,
            frame,
            ..Default::default()
        };
        for (deck, &roll) in rolls.iter().enumerate() {
            let q = glam::DQuat::from_rotation_z(roll);
            let base = glam::dvec3(40. * deck as f64, 60., 0.);
            let id = format!("deck{deck}");
            w.insert(&id, &slab(BodyKind::Kinematic), base.as_vec3().to_array(), rotation(q))
                .unwrap();
            // Four stacks of two: separate islands with crate-on-crate contacts.
            for stack in 0..4 {
                for level in 0..2 {
                    let local = glam::dvec3(
                        f64::from(stack % 2) * 4. - 2.,
                        0.65 + 0.8 * f64::from(level),
                        f64::from(stack / 2) * 4. - 2.,
                    );
                    let at = (base + q * local).as_vec3().to_array();
                    w.insert(&format!("{id}_crate{stack}{level}"), &small(Some(id.clone())), at, rotation(q))
                        .unwrap();
                }
            }
        }
        let ramp = glam::DQuat::from_rotation_z(0.35);
        w.insert("ramp", &slab(BodyKind::Static), [0., 10., 60.], rotation(ramp)).unwrap();
        for k in 0..4 {
            let at = glam::dvec3(0., 10., 60.) + ramp * glam::dvec3(0., 0.9, f64::from(k) * 3. - 4.5);
            let lean = ramp * glam::DQuat::from_rotation_x(0.2 * f64::from(k));
            w.insert(&format!("ramp_box{k}"), &small(None), at.as_vec3().to_array(), rotation(lean))
                .unwrap();
        }
        w
    }

    #[test]
    fn tilted_reference_frames_keep_bit_parity_across_thread_counts() {
        let rolls = [0., 0.5, 1.2, 2.2, std::f64::consts::PI];
        let template = build_tilted_frames(&rolls);
        let terrain = crate::Terrain::default();
        let run_with = |threads: usize| {
            with_threads(threads, || {
                let mut w = template.clone();
                let before = crate::physics::parallel_splits().1;
                let mut digests = vec![];
                for tick in 1..=240u32 {
                    let time = f64::from(tick) / f64::from(crate::HZ);
                    for (deck, &roll) in rolls.iter().enumerate() {
                        let turn = glam::DQuat::from_rotation_y(0.6 * time)
                            * glam::DQuat::from_rotation_z(roll);
                        w.apply(
                            &format!("deck{deck}"),
                            crate::BodyAction::KinematicTarget {
                                translation: [40. * deck as f32 + 3. * time as f32, 60., 0.],
                                rotation: turn.normalize().to_array().map(|x| x as f32),
                            },
                        )
                        .unwrap();
                        // Wake the crates again after they had time to settle.
                        if tick == 120 {
                            w.apply(
                                &format!("deck{deck}_crate01"),
                                crate::BodyAction::Impulse((turn * glam::DVec3::Y * 8.).as_vec3().to_array()),
                            )
                            .unwrap();
                        }
                    }
                    w.step_at(&terrain, -100., tick).unwrap();
                    digests.push(crate::fingerprint(&w));
                }
                (w, digests, crate::physics::parallel_splits().1 - before)
            })
        };
        let (base, digests, splits) = run_with(1);
        assert_eq!(splits, 0, "1 thread must not split islands");
        // Without this the scene could stop reaching the rule it is here for.
        for deck in 0..rolls.len() {
            let pose = base.pose(&format!("deck{deck}_crate10")).unwrap();
            assert_eq!(pose.support.as_deref(), Some(format!("deck{deck}").as_str()));
        }
        for threads in [2, 4, 8] {
            let (other, found, splits) = run_with(threads);
            assert!(splits > 50, "{threads} threads split only {splits} island solves");
            let first = digests.iter().zip(&found).position(|(a, b)| a != b);
            assert_eq!(first, None, "first tick index that differs at {threads} threads");
            assert_eq!(
                serde_json::to_vec(&other).unwrap(),
                serde_json::to_vec(&base).unwrap(),
                "snapshot diverged at {threads} threads"
            );
        }
    }

    fn build_articulated_rig() -> (crate::visual::evaluator::Rig, Vec<crate::visual::evaluator::Key>) {
        use crate::visual::evaluator::{
            Channel, Clip, Curve, ExpressionInput, ExpressionRule, Key, Local, MorphDrive,
            MorphTarget, Node, Path, Rig, Skin,
        };
        let mut nodes = Vec::new();
        let mut add_node = |name: &str, parent: Option<usize>, translation: [f32; 3]| -> usize {
            let idx = nodes.len();
            nodes.push(Node {
                name: name.into(),
                parent,
                rest: Local {
                    translation,
                    rotation: [0., 0., 0., 1.],
                    scale: [1., 1., 1.],
                },
                matrix: None,
            });
            idx
        };
        let pelvis = add_node("pelvis", None, [0., 1.0, 0.]);
        let spine = add_node("spine", Some(pelvis), [0., 0.25, 0.]);
        let chest = add_node("chest", Some(spine), [0., 0.30, 0.]);
        let neck = add_node("neck", Some(chest), [0., 0.20, 0.]);
        let head = add_node("head", Some(neck), [0., 0.14, 0.]);

        let sh_l = add_node("shoulder_l", Some(chest), [-0.22, 0.14, 0.]);
        let el_l = add_node("elbow_l", Some(sh_l), [-0.28, 0., 0.]);
        let ha_l = add_node("hand_l", Some(el_l), [-0.26, 0., 0.]);
        let tw_l = add_node("twist_l", Some(el_l), [-0.13, 0., 0.]);

        let sh_r = add_node("shoulder_r", Some(chest), [0.22, 0.14, 0.]);
        let el_r = add_node("elbow_r", Some(sh_r), [0.28, 0., 0.]);
        let ha_r = add_node("hand_r", Some(el_r), [0.26, 0., 0.]);
        let prop = add_node("prop", Some(pelvis), [0., 0., 0.]);

        let hip_l = add_node("hip_l", Some(pelvis), [-0.12, -0.08, 0.]);
        let knee_l = add_node("knee_l", Some(hip_l), [0., -0.44, 0.]);
        let foot_l = add_node("foot_l", Some(knee_l), [0., -0.44, 0.]);

        let hip_r = add_node("hip_r", Some(pelvis), [0.12, -0.08, 0.]);
        let knee_r = add_node("knee_r", Some(hip_r), [0., -0.44, 0.]);
        let foot_r = add_node("foot_r", Some(knee_r), [0., -0.44, 0.]);

        let mut keys = Vec::new();
        let mut channels_walk = Vec::new();
        let mut channels_wave = Vec::new();

        let push_rot = |keys: &mut Vec<Key>, channels: &mut Vec<Channel>, node: usize, a: f32, b: f32| {
            let first = keys.len() as u32;
            let qa = glam::Quat::from_rotation_x(a).normalize().to_array();
            let qb = glam::Quat::from_rotation_x(b).normalize().to_array();
            keys.push(Key { time: 0.0, value: qa });
            keys.push(Key { time: 0.5, value: qb });
            keys.push(Key { time: 1.0, value: qa });
            channels.push(Channel {
                node,
                path: Path::Rotation,
                curve: Curve::Linear,
                first,
                count: 3,
            });
        };
        for (n, amp) in [
            (spine, 0.12),
            (chest, -0.1),
            (sh_l, 0.45),
            (el_l, -0.35),
            (sh_r, -0.45),
            (el_r, -0.35),
            (hip_l, -0.5),
            (knee_l, 0.6),
            (hip_r, 0.5),
            (knee_r, 0.6),
        ] {
            push_rot(&mut keys, &mut channels_walk, n, amp, -amp);
        }
        for (n, amp) in [(sh_r, 1.1), (el_r, -0.8), (head, 0.2), (tw_l, 0.4)] {
            push_rot(&mut keys, &mut channels_wave, n, 0.0, amp);
        }
        // Morph channel on head.
        let m_first = keys.len() as u32;
        keys.push(Key { time: 0.0, value: [0.0, 0.0, 0.0, 0.0] });
        keys.push(Key { time: 0.5, value: [0.8, 0.3, 0.0, 0.0] });
        keys.push(Key { time: 1.0, value: [0.0, 0.0, 0.0, 0.0] });
        channels_walk.push(Channel {
            node: head,
            path: Path::Weights(0),
            curve: Curve::Linear,
            first: m_first,
            count: 3,
        });

        let mut morphs = std::collections::BTreeMap::new();
        morphs.insert(
            head,
            vec![
                MorphTarget { name: "smile".into(), weight: 0., wrinkle: [0.; 4] },
                MorphTarget { name: "blink".into(), weight: 0., wrinkle: [0.; 4] },
                MorphTarget { name: "smile_blink".into(), weight: 0., wrinkle: [0.; 4] },
            ],
        );

        let skin = Skin {
            joints: (0..nodes.len()).collect(),
            inverse: vec![glam::Mat4::IDENTITY.to_cols_array(); nodes.len()],
        };
        let _ = (ha_l, ha_r, prop, foot_l, foot_r);

        let rig = Rig {
            nodes,
            packed: vec![],
            skins: vec![skin],
            clips: vec![
                Clip { name: "walk".into(), length: 1.0, channels: channels_walk },
                Clip { name: "wave".into(), length: 1.0, channels: channels_wave },
            ],
            morphs,
            expressions: vec![ExpressionRule {
                name: "smile_blink_corr".into(),
                inputs: vec![
                    ExpressionInput { source: "smile".into(), ..Default::default() },
                    ExpressionInput { source: "blink".into(), ..Default::default() },
                ],
                morphs: vec![MorphDrive {
                    node: Some("head".into()),
                    target: "smile_blink".into(),
                    weight: 1.0,
                    additive: true,
                }],
                ..Default::default()
            }],
        };
        rig.validate(&keys).unwrap();
        (rig, keys)
    }

    fn build_actor_animations(count: usize) -> Vec<crate::visual::Animation> {
        use crate::visual::{
            Animation, BoneLimit, Constraint, ConstraintSpace, ConstraintTarget, CutSample, Fbik,
            FbikEffector, Ik, Inertialize, Layer, Look, MorphControl, Transition,
        };
        use crate::visual::evaluator::Expressions;
        (0..count)
            .map(|i| {
                let phase = (i as f32) * 0.07;
                let mut expr_controls = std::collections::BTreeMap::new();
                expr_controls.insert("smile".into(), ((i % 10) as f32) * 0.1);
                expr_controls.insert("blink".into(), (((i + 3) % 10) as f32) * 0.1);
                Animation {
                    rate: 1.0,
                    fade: 0.25,
                    transition: (i % 3 == 0).then(|| Transition {
                        clip: Some("wave".into()),
                        seconds: phase,
                        rate: 1.0,
                        elapsed: 0.12,
                        duration: 0.25,
                    }),
                    inertialize: (i % 3 == 1).then(|| {
                        Box::new(Inertialize {
                            serial: (i + 1) as u32,
                            elapsed: 0.08,
                            duration: 0.2,
                            from: vec![CutSample {
                                clip: Some("wave".into()),
                                seconds: 0.3 + phase * 0.1,
                                rate: 1.0,
                                looping: true,
                                weight: 1.0,
                                scaled: false,
                            }],
                            to: vec![CutSample {
                                clip: Some("walk".into()),
                                seconds: phase,
                                rate: 1.0,
                                looping: true,
                                weight: 1.0,
                                scaled: false,
                            }],
                            prior: None,
                        })
                    }),
                    layers: vec![Layer {
                        clip: "wave".into(),
                        seconds: phase * 1.3,
                        speed: 1.0,
                        looping: true,
                        weight: 0.45,
                        additive: i % 2 == 0,
                        mask: Some("shoulder_r".into()),
                    }],
                    look: vec![Look {
                        node: "head".into(),
                        axis: [0., 0., 1.],
                        target: [phase.sin() * 3.0, 1.7, 4.0],
                        weight: 0.8,
                        limit: 1.2,
                    }],
                    ik: vec![Ik {
                        root: "shoulder_l".into(),
                        joint: "elbow_l".into(),
                        end: "hand_l".into(),
                        target: [-0.45, 1.45 + phase.cos() * 0.1, 0.35],
                        pole: Some([-0.6, 1.2, -0.4]),
                        weight: 0.9,
                    }],
                    fbik: Some(Box::new(Fbik {
                        root: "pelvis".into(),
                        iterations: 8,
                        effectors: vec![
                            FbikEffector {
                                node: "hand_r".into(),
                                chain_root: Some("shoulder_r".into()),
                                target: [0.42, 1.5, 0.3 + phase.sin() * 0.1],
                                ..Default::default()
                            },
                            FbikEffector {
                                node: "foot_l".into(),
                                chain_root: Some("hip_l".into()),
                                target: [-0.14, 0.05, 0.1],
                                ..Default::default()
                            },
                        ],
                        limits: vec![BoneLimit {
                            node: "spine".into(),
                            swing: Some(0.6),
                            ..Default::default()
                        }],
                        ..Default::default()
                    })),
                    constraints: vec![
                        Constraint::Twist {
                            node: "twist_l".into(),
                            source: "hand_l".into(),
                            axis: [1., 0., 0.],
                            factor: 0.5,
                            additive: true,
                            weight: 1.0,
                        },
                        Constraint::ParentSpace {
                            node: "prop".into(),
                            parent: "hand_r".into(),
                            offset_translation: [0., 0.05, 0.1],
                            offset_rotation: [0., 0., 0., 1.],
                            translate: true,
                            rotate: true,
                            scale: false,
                            weight: 1.0,
                        },
                        Constraint::CopyTransform {
                            node: "neck".into(),
                            source: "chest".into(),
                            space: ConstraintSpace::Local,
                            translate: false,
                            rotate: true,
                            scale: false,
                            additive: false,
                            weight: 0.2,
                        },
                        Constraint::Aim {
                            node: "head".into(),
                            target: ConstraintTarget::Point([1.0, 1.8, 3.0]),
                            axis: [0., 0., 1.],
                            up_axis: None,
                            world_up: None,
                            limit: 1.0,
                            weight: 0.25,
                        },
                    ],
                    morphs: vec![MorphControl {
                        node: "head".into(),
                        target: "smile".into(),
                        weight: 0.35,
                        mix: 0.5,
                    }],
                    expressions: Some(Box::new(Expressions {
                        controls: expr_controls,
                        rules: vec![],
                        use_rig: true,
                    })),
                    ..Default::default()
                }
            })
            .collect()
    }

    fn pose_digest(poses: &[crate::visual::evaluator::Pose], stats: &[crate::visual::evaluator::PoseStats]) -> String {
        let mut bytes = Vec::new();
        for (pose, stat) in poses.iter().zip(stats.iter()) {
            for m in &pose.world {
                for x in m.to_cols_array() {
                    bytes.extend_from_slice(&x.to_bits().to_le_bytes());
                }
            }
            for m in &pose.joints {
                for x in m.to_cols_array() {
                    bytes.extend_from_slice(&x.to_bits().to_le_bytes());
                }
            }
            for (&node, weights) in &pose.morphs {
                bytes.extend_from_slice(&(node as u64).to_le_bytes());
                for &w in weights {
                    bytes.extend_from_slice(&w.to_bits().to_le_bytes());
                }
            }
            bytes.extend_from_slice(&(stat.ik as u64).to_le_bytes());
            bytes.extend_from_slice(&(stat.fbik as u64).to_le_bytes());
            bytes.extend_from_slice(&(stat.constraints as u64).to_le_bytes());
            bytes.extend_from_slice(&(stat.expressions as u64).to_le_bytes());
            bytes.extend_from_slice(&(stat.inertialized as u64).to_le_bytes());
        }
        crate::digest(&bytes)
    }

    #[test]
    fn animation_rig_evaluation_bit_parity_across_thread_counts() {
        use crate::visual::evaluator::{ClipSamples, Playback, Pose};
        use crate::visual::joints::Blend;
        let (rig, keys) = build_articulated_rig();
        let animations = build_actor_animations(48);

        let eval_with = |threads: usize| {
            with_threads(threads, || {
                let before = crate::visual::evaluator::eval_splits();
                let mut poses: Vec<Pose> = (0..animations.len()).map(|_| Pose::default()).collect();
                let playbacks: Vec<Playback<'_>> = animations
                    .iter()
                    .enumerate()
                    .map(|(i, anim)| Playback {
                        clip: Some(0),
                        seconds: (i as f32) * 0.037,
                        speed: 1.0,
                        looping: true,
                        animation: Some(anim),
                        model: glam::Mat4::from_translation(glam::Vec3::new((i % 8) as f32 * 2.0, 0., (i / 8) as f32 * 2.0)),
                    })
                    .collect();
                let stats = rig.evaluate_batch(&keys, &playbacks, &mut poses);

                // Also test ClipSamples::sample_batch with mixed cacheable & controlled actors.
                let mut budget = 10_000;
                let mut cache = ClipSamples::for_model(&rig, 48, &mut budget);
                let mixed_playbacks: Vec<Playback<'_>> = (0..48)
                    .map(|i| Playback {
                        clip: Some(i % 2),
                        seconds: if i % 4 == 0 { 0.25 } else { (i as f32) * 0.03 },
                        speed: 1.0,
                        looping: true,
                        animation: (i % 3 == 0).then_some(&animations[i]),
                        model: glam::Mat4::IDENTITY,
                    })
                    .collect();
                let blends = vec![Blend::default(); 48];
                let mut cached_poses: Vec<Pose> = (0..48).map(|_| Pose::default()).collect();
                let batch_res = cache.sample_batch(&rig, &keys, &mixed_playbacks, &blends, &mut cached_poses);
                let cached_stats: Vec<_> = batch_res.iter().map(|r| r.0).collect();
                let reused_flags: Vec<_> = batch_res.iter().map(|r| (r.1, r.2)).collect();

                let after = crate::visual::evaluator::eval_splits();
                (
                    pose_digest(&poses, &stats),
                    pose_digest(&cached_poses, &cached_stats),
                    reused_flags,
                    after - before,
                )
            })
        };

        let (base_ctrl, base_cached, base_reused, splits_1) = eval_with(1);
        assert_eq!(splits_1, 0, "1 thread must not split animation evaluation");
        assert!(base_reused.iter().any(|(_, reused)| *reused));

        for threads in [2, 4, 8] {
            let (ctrl, cached, reused, splits) = eval_with(threads);
            assert!(splits >= 2, "{threads} threads split only {splits} eval passes");
            assert_eq!(ctrl, base_ctrl, "controlled pose eval diverged at {threads} threads");
            assert_eq!(cached, base_cached, "ClipSamples batch eval diverged at {threads} threads");
            assert_eq!(reused, base_reused, "ClipSamples reuse flags diverged at {threads} threads");
        }
    }

    #[cfg(feature = "compiler")]
    #[test]
    fn sdk_batched_dispatch_bit_parity_across_thread_counts() {
        use serde_json::json;
        let mut p = crate::fixtures::example();
        p.kits.clear();
        p.game.requirements.clear();
        p.game.terrain = Some(crate::Terrain::default());
        p.game.play = Some(
            serde_json::from_value(json!({
                "sdk": {
                    "version": 1,
                    "behaviors": {
                        "agent": {
                            "script": "agent",
                            "batch": true,
                            "interval": 1,
                            "priority": 1,
                            "read": ["Transform", "Body"],
                            "write": ["Transform"],
                            "state": {
                                "type": "object",
                                "properties": {
                                    "count": {"type": "integer", "default": 0}
                                }
                            }
                        }
                    }
                }
            }))
            .unwrap(),
        );
        let mut entities = vec![json!({
            "id": "camera",
            "name": "Opening",
            "components": {
                "Transform": {"translation": [0, 8, 16]},
                "Camera": {"target": [0, 0, 0], "fov": 45}
            }
        })];
        for i in 0..24 {
            let gx = (i % 6) as f32 * 2.0 - 5.0;
            let gz = (i / 6) as f32 * 2.0 - 3.0;
            entities.push(json!({
                "id": format!("bot_{i:02}"),
                "name": format!("Bot {i}"),
                "components": {
                    "Transform": {"translation": [gx, 1.2 + (i % 3) as f32 * 0.4, gz]},
                    "Driver": {"bindings": {"ai": {"module": "agent"}}},
                    "Body": {"kind": "dynamic", "shape": {"type": "box", "halfExtents": [0.3, 0.3, 0.3]}},
                    "Visual": {"kind": "model", "asset": "rig", "clip": "walk"}
                }
            }));
        }
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": entities
        }))
        .unwrap();
        p.assets.insert(
            "rig".into(),
            serde_json::from_value(json!({
                "format": "model",
                "source": "rig.model",
                "license": "Test",
                "digest": "test",
                "settings": {
                    "motion": {
                        "walk": {
                            "seconds": 0.5,
                            "markers": [{"name": "step", "time": 0.25}],
                            "root": [[0, 0, 0], [0, 0, 1]]
                        }
                    }
                }
            }))
            .unwrap(),
        );
        let world_src = r#"return { step(f) { f.state.tick = f.tick; return {}; } };"#;
        let agent_src = r#"
function update(c) {
  const hits = (c.contacts ? c.contacts.length : 0) + (c.markers ? c.markers.length : 0);
  c.state.count = (c.state.count || 0) + 1 + hits;
}
return { onTick: update, onBatch(ctx, rows) { for (const r of rows) update(r); } };
"#;
        p.scripts.insert(p.game.rules.clone(), world_src.into());
        p.scripts.insert("agent".into(), agent_src.into());
        p.validate().unwrap();
        let linked = crate::sdk::link(&p, world_src).unwrap();
        let program = crate::cook_rules(&linked).unwrap();

        let run_with = |threads: usize| {
            with_threads(threads, || {
                let mut run = crate::Run::new(&p, &program, 777, 0).unwrap();
                run.advance(35).unwrap();
                (run.state.digest(), run.recording().digest)
            })
        };

        let base = run_with(1);
        for threads in [2, 4, 8] {
            assert_eq!(run_with(threads), base, "SDK batched dispatch diverged at {threads} threads");
        }
    }

    /// Release benchmark measuring wall-clock scaling across `threads = 1, 2, 4, 8`
    /// on heavy multi-island physics, NPC perception, and articulated animation evaluation,
    /// while asserting 100% bit-identical digests at every thread count.
    #[test]
    #[ignore]
    fn benchmark_world_ticks() {
        use crate::visual::evaluator::{Playback, Pose};
        use serde_json::json;
        use std::time::Instant;

        // 1. Heavy multi-island physics: 24 islands (~270 dynamic bodies + joints + wheels + movers)
        let phys_islands = 24;
        let phys_ticks = 150;
        let (phys_template, phys_terrain) = build_multi_island_physics(phys_islands);

        // 3. Heavy animation rig evaluation: 128 articulated actors with IK, FBIK, constraints, expressions, inertialize
        let (rig, keys) = build_articulated_rig();
        let anim_actors = 128;
        let anim_frames = 120;
        let animations = build_actor_animations(anim_actors);

        // Warm up the thread pool once before timing.
        let _ = with_threads(8, || par_map_indexed(&(0..64).collect::<Vec<_>>(), 2, |i, &x| i + x));

        let mut base_digests: Option<(String, String)> = None;
        let mut base_times: Option<(f64, f64, f64)> = None;
        let mut rows = Vec::new();

        for threads in [1usize, 2, 4, 8] {
            let (phys_ms, phys_digest) = with_threads(threads, || {
                let mut w = phys_template.clone();
                let t0 = Instant::now();
                let digests = step_multi_island(&mut w, &phys_terrain, phys_islands, phys_ticks);
                let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
                (elapsed, digests.last().cloned().unwrap())
            });

            let (anim_ms, anim_digest) = with_threads(threads, || {
                let mut poses: Vec<Pose> = (0..anim_actors).map(|_| Pose::default()).collect();
                let mut last_stats = Vec::new();
                let t0 = Instant::now();
                for frame in 0..anim_frames {
                    let t_sec = (frame as f32) / 60.0;
                    let playbacks: Vec<Playback<'_>> = animations
                        .iter()
                        .enumerate()
                        .map(|(i, anim)| Playback {
                            clip: Some(0),
                            seconds: t_sec + (i as f32) * 0.017,
                            speed: 1.0,
                            looping: true,
                            animation: Some(anim),
                            model: glam::Mat4::from_translation(glam::Vec3::new(
                                (i % 16) as f32 * 2.0,
                                0.,
                                (i / 16) as f32 * 2.0,
                            )),
                        })
                        .collect();
                    last_stats = rig.evaluate_batch(&keys, &playbacks, &mut poses);
                }
                let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
                (elapsed, pose_digest(&poses, &last_stats))
            });

            let total_ms = phys_ms + anim_ms;
            let digests = (phys_digest, anim_digest);
            if let Some(ref expected) = base_digests {
                assert_eq!(digests.0, expected.0, "physics digest diverged at {threads} threads");
                assert_eq!(digests.1, expected.1, "animation digest diverged at {threads} threads");
            } else {
                base_digests = Some(digests);
            }
            let (b_phys, b_anim, b_tot) = *base_times.get_or_insert((phys_ms, anim_ms, total_ms));
            rows.push(json!({
                "threads": threads,
                "physicsMs": (phys_ms * 100.0).round() / 100.0,
                "physicsSpeedup": ((b_phys / phys_ms) * 100.0).round() / 100.0,
                "animationMs": (anim_ms * 100.0).round() / 100.0,
                "animationSpeedup": ((b_anim / anim_ms) * 100.0).round() / 100.0,
                "totalMs": (total_ms * 100.0).round() / 100.0,
                "totalSpeedup": ((b_tot / total_ms) * 100.0).round() / 100.0
            }));
        }

        let report = json!({
            "workload": {
                "physicsIslands": phys_islands,
                "physicsBodies": phys_template.len(),
                "physicsTicks": phys_ticks,
                "animationActors": anim_actors,
                "animationFrames": anim_frames
            },
            "bitIdentical": true,
            "results": rows
        });
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    }
}
