//! Split CPU-only draw-list work between workers of a threaded WebGPU player.
//! The render worker always participates and determines canonical output order.
//! None of the workers owns the renderer, a GPU resource or a JS handle.

#[inline]
pub(crate) fn parallel() -> bool {
    #[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
    {
        pool::ready()
    }
    #[cfg(not(all(target_arch = "wasm32", target_feature = "atomics")))]
    {
        world::parallel::configured_threads() > 1
    }
}

#[inline]
pub(crate) fn fill<T: Send, F: Fn(usize, &mut T) + Sync>(items: &mut [T], threshold: usize, f: F) {
    #[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
    {
        if items.len() >= threshold && pool::ready() {
            let jobs = std::sync::Mutex::new(items.iter_mut().enumerate());
            pool::run(|| {
                loop {
                    let item = jobs.lock().unwrap().next();
                    let Some((index, piece)) = item else { break };
                    f(index, piece);
                }
            });
        } else {
            items
                .iter_mut()
                .enumerate()
                .for_each(|(i, item)| f(i, item));
        }
    }
    #[cfg(not(all(target_arch = "wasm32", target_feature = "atomics")))]
    world::parallel::par_for_each_mut_dynamic(items, threshold, f);
}

#[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn pe_prepare_run() {
    pool::worker(|| false);
}

#[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
/// An exception escaped a dedicated worker's Wasm loop. Its turn cannot
/// produce a result. Retire its registration and wake any waiting owner.
///
/// # Safety
/// Call only in the same worker immediately after its exported loop trapped.
/// No callback from that loop can resume. Never use this on cancellation,
/// a delayed callback, a live worker or on behalf of another worker.
#[wasm_bindgen::prelude::wasm_bindgen]
pub unsafe fn pe_prepare_stopped() {
    // SAFETY: the worker entry point has already failed, as required above.
    unsafe { pool::stopped() }
}

#[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
pub(crate) fn install_tick_helpers() {
    world::parallel::web_helpers::install(pool::idle, pool::spare);
}

#[cfg(any(test, all(target_arch = "wasm32", target_feature = "atomics")))]
mod pool {
    use std::cell::Cell;
    use std::sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    // The renderer never has to give up its parallel path to a tick. The tick
    // uses the same workers, but releases them between chunks for a draw.
    const DRAW: usize = 0;
    const EXTRA: usize = 1;
    static WORKERS: AtomicUsize = AtomicUsize::new(0);
    static DRAWING: AtomicBool = AtomicBool::new(false);
    static STATE: Mutex<[Lane; 2]> = Mutex::new([Lane::EMPTY; 2]);
    static START: Condvar = Condvar::new();
    static FINISHED: Condvar = Condvar::new();
    #[derive(Clone, Copy)]
    #[cfg_attr(test, allow(dead_code))]
    enum Role {
        Owner(usize),
        Helper(usize),
    }
    thread_local! {
        static INSIDE: Cell<Option<Role>> = const { Cell::new(None) };

    }

    #[derive(Clone, Copy)]
    struct Lane {
        turn: u64,
        current: Option<Task>,
        active: usize,
        closing: bool,
        failed: bool,
    }
    impl Lane {
        const EMPTY: Self = Self {
            turn: 0,
            current: None,
            active: 0,
            closing: false,
            failed: false,
        };
        fn busy(self) -> bool {
            self.current.is_some() || self.closing
        }
    }

    // The dispatcher holds a shared borrow of the Sync callback for the
    // entire turn, including its close. No worker can obtain a task after
    // Close has removed it, or finish the turn while a borrower is active.
    #[derive(Clone, Copy)]
    struct Task {
        callback: *const (),
        call: unsafe fn(*const ()),
    }
    // SAFETY: The only constructor below accepts a Sync callback, and both
    // publication and completion synchronize through STATE.
    unsafe impl Send for Task {}

    struct Close(usize);
    impl Drop for Close {
        fn drop(&mut self) {
            let mut state = STATE.lock().unwrap();
            state[self.0].current = None;
            state[self.0].closing = true;
            while state[self.0].active != 0 {
                state = FINISHED.wait(state).unwrap();
            }
            state[self.0].closing = false;
            let failed = std::mem::take(&mut state[self.0].failed);
            if self.0 == DRAW {
                DRAWING.store(false, Ordering::Release);
            }
            INSIDE.with(|inside| inside.set(None));
            drop(state);
            // Never publish a partially copied tick or draw. Do this after
            // releasing the mutex and after all other borrowers have left.
            assert!(
                !failed || std::thread::panicking(),
                "a prepare worker failed"
            );
        }
    }

    struct Active(usize);
    impl Drop for Active {
        fn drop(&mut self) {
            self.leave(std::thread::panicking());
        }
    }
    impl Active {
        fn leave(&self, failed: bool) {
            INSIDE.with(|inside| inside.set(None));
            let mut state = STATE.lock().unwrap();
            let lane = &mut state[self.0];
            lane.failed |= failed;
            lane.active -= 1;
            if lane.active == 0 {
                FINISHED.notify_all();
            }
        }
    }

    struct Joined;
    impl Drop for Joined {
        fn drop(&mut self) {
            WORKERS.fetch_sub(1, Ordering::Release);
        }
    }

    // A Wasm trap bypasses destructors. Retire only a worker whose own
    // exported loop has trapped. A timeout or cancellation cannot prove that
    // a callback has stopped accessing its borrow.
    #[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
    pub(super) unsafe fn stopped() {
        match INSIDE.with(Cell::take) {
            Some(Role::Helper(which)) => {
                let active = std::mem::ManuallyDrop::new(Active(which));
                active.leave(true);
                drop(Joined);
            }
            Some(Role::Owner(which)) => drop(Close(which)),
            None => {}
        }
    }

    pub(super) fn ready() -> bool {
        WORKERS.load(Ordering::Acquire) != 0
    }

    pub(super) fn idle() -> bool {
        ready() && !DRAWING.load(Ordering::Acquire)
    }

    pub(super) fn spare(work: &(dyn Fn(bool) + Sync)) {
        dispatch(EXTRA, work)
    }

    pub(super) fn run<F: Fn() + Sync>(work: F) {
        dispatch(DRAW, |_| work())
    }

    fn dispatch<F: Fn(bool) + Sync>(which: usize, work: F) {
        unsafe fn invoke<F: Fn(bool) + Sync>(pointer: *const ()) {
            // SAFETY: call and pointer were paired by dispatch; Active
            // keeps the callback alive until after this invocation returns.
            unsafe { (&*pointer.cast::<F>())(true) }
        }
        if INSIDE.with(Cell::get).is_some() {
            work(false);
            return;
        }
        let mut state = STATE.lock().unwrap();
        if state[which].busy() || (which == EXTRA && state[DRAW].busy()) {
            // Never wait to start. In particular, don't delay a tick waiting
            // for draw workers, or require a worker to finish a nested pass.
            drop(state);
            work(false);
            return;
        }
        let lane = &mut state[which];
        INSIDE.with(|inside| inside.set(Some(Role::Owner(which))));
        if which == DRAW {
            DRAWING.store(true, Ordering::Release);
        }
        lane.turn = lane.turn.wrapping_add(1);
        lane.current = Some(Task {
            callback: std::ptr::from_ref(&work).cast(),
            call: invoke::<F>,
        });
        let close = Close(which);
        drop(state);
        START.notify_all();
        work(false);
        drop(close);
    }

    // A worker that starts late simply misses earlier turns. No dispatch
    // waits for a worker to start or requires one to take an item.
    pub(super) fn worker(stop: impl Fn() -> bool) {
        let mut last = [0; 2];
        WORKERS.fetch_add(1, Ordering::Release);
        let _joined = Joined;
        loop {
            let mut state = STATE.lock().unwrap();
            let (which, task) = loop {
                if stop() {
                    return;
                }
                // A worker that has finished its share of the current draw
                // cannot steal more tick work until that draw closes.
                let which = if state[DRAW].busy() { DRAW } else { EXTRA };
                if state[which].turn != last[which]
                    && let Some(task) = state[which].current
                {
                    break (which, task);
                }
                state = START.wait(state).unwrap();
            };
            last[which] = state[which].turn;
            state[which].active += 1;
            let active = Active(which);
            drop(state);
            INSIDE.with(|inside| inside.set(Some(Role::Helper(which))));
            // SAFETY: the worker registered in active under the same lock
            // that Close must take before the caller can drop the borrow.
            unsafe { (task.call)(task.callback) };
            drop(active);
        }
    }

    #[cfg(test)]
    #[test]
    fn dispatch_borrows_until_workers_finish_and_falls_back_on_reentry() {
        use std::sync::atomic::AtomicBool;
        use std::thread;
        use std::time::Duration;
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            // Stop under the same lock as the wait in worker(). Even on an
            // assertion failure the scope can join all of the test threads.
            struct Stop<'a>(&'a AtomicBool);
            impl Drop for Stop<'_> {
                fn drop(&mut self) {
                    let _state = STATE.lock().unwrap();
                    self.0.store(true, Ordering::Relaxed);
                    START.notify_all();
                }
            }
            let _stop = Stop(&done);
            let workers = (0..3)
                .map(|_| scope.spawn(|| worker(|| done.load(Ordering::Relaxed))))
                .collect::<Vec<_>>();
            while !ready() {
                thread::yield_now();
            }
            let caller = thread::current().id();
            let (send, receive) = std::sync::mpsc::channel();
            let helpers = AtomicUsize::new(0);
            let recv = Mutex::new(receive);
            run(|| {
                if thread::current().id() == caller {
                    recv.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                } else {
                    let _ = send.send(());
                    run(|| {
                        helpers.fetch_add(1, Ordering::Relaxed);
                    });
                }
            });
            assert!(helpers.load(Ordering::Relaxed) > 0);
            for turn in 1..=64 {
                let mut rows = [0; 191];
                let jobs = Mutex::new(rows.iter_mut().enumerate());
                run(|| {
                    loop {
                        let job = jobs.lock().unwrap().next();
                        let Some((i, row)) = job else { break };
                        *row += i + turn;
                    }
                });
                assert!(rows.into_iter().enumerate().all(|(i, n)| n == i + turn));
            }
            // A draw must be able to start on a different thread even while
            // the simulation is using the helper pool. Any renderer helper
            // attempting a nested dispatch must take the synchronous path.
            let joined = AtomicBool::new(false);
            let served = AtomicBool::new(false);
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            spare(&|helper| {
                if helper {
                    joined.store(true, Ordering::Release);
                    while idle()
                        && !served.load(Ordering::Acquire)
                        && std::time::Instant::now() < deadline
                    {
                        thread::yield_now();
                    }
                } else {
                    while !joined.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                        thread::yield_now();
                    }
                    assert!(joined.load(Ordering::Acquire));
                    thread::scope(|drawing| {
                        drawing.spawn(|| {
                            let owner = thread::current().id();
                            run(|| {
                                spare(&|nested| assert!(!nested));
                                if thread::current().id() != owner {
                                    served.store(true, Ordering::Release);
                                } else {
                                    while !served.load(Ordering::Acquire)
                                        && std::time::Instant::now() < deadline
                                    {
                                        thread::yield_now();
                                    }
                                }
                            });
                        });
                    });
                }
            });
            assert!(served.load(Ordering::Acquire));
            assert!(idle());
            let result = std::panic::catch_unwind(|| {
                spare(&|helper| {
                    if !helper {
                        panic!("failed tick");
                    }
                })
            });
            assert!(result.is_err());
            assert!(idle());
            let result = std::panic::catch_unwind(|| {
                run(|| {
                    if thread::current().id() == caller {
                        panic!("failed frame");
                    }
                })
            });
            assert!(result.is_err());
            let ran = AtomicBool::new(false);
            run(|| ran.store(true, Ordering::Relaxed));
            assert!(ran.load(Ordering::Relaxed));
            // A helper panic also closes the turn, after joining any other
            // borrowers, and the caller must reject the incomplete result.
            let failed = AtomicBool::new(false);
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let result = std::panic::catch_unwind(|| {
                spare(&|helper| {
                    if helper && !failed.swap(true, Ordering::AcqRel) {
                        panic!("failed helper");
                    }
                    if !helper {
                        while !failed.load(Ordering::Acquire)
                            && std::time::Instant::now() < deadline
                        {
                            thread::yield_now();
                        }
                    }
                });
            });
            assert!(result.is_err());
            assert!(failed.load(Ordering::Acquire));
            drop(_stop);
            let errors = workers
                .into_iter()
                .map(|w| w.join())
                .filter(Result::is_err)
                .count();
            assert_eq!(errors, 1);
        });
        assert!(!ready());
    }
}
