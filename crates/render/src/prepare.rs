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

#[cfg(any(test, all(target_arch = "wasm32", target_feature = "atomics")))]
mod pool {
    use std::sync::{
        Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    static WORKERS: AtomicUsize = AtomicUsize::new(0);
    static STATE: Mutex<State> = Mutex::new(State {
        turn: 0,
        current: None,
        active: 0,
    });
    static START: Condvar = Condvar::new();
    static FINISHED: Condvar = Condvar::new();

    struct State {
        turn: u64,
        current: Option<Task>,
        active: usize,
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

    struct Close;
    impl Drop for Close {
        fn drop(&mut self) {
            let mut state = STATE.lock().unwrap();
            state.current = None;
            while state.active != 0 {
                state = FINISHED.wait(state).unwrap();
            }
        }
    }

    struct Active;
    impl Drop for Active {
        fn drop(&mut self) {
            let mut state = STATE.lock().unwrap();
            state.active -= 1;
            if state.active == 0 {
                // A new dispatch can finish before the previous caller
                // reacquires the lock. Release every completed scope.
                FINISHED.notify_all();
            }
        }
    }

    pub(super) fn ready() -> bool {
        WORKERS.load(Ordering::Acquire) != 0
    }

    pub(super) fn run<F: Fn() + Sync>(work: F) {
        unsafe fn invoke<F: Fn() + Sync>(pointer: *const ()) {
            // SAFETY: call and pointer were paired by run; Active keeps
            // the callback alive until after this invocation returns.
            unsafe { (&*pointer.cast::<F>())() }
        }
        let mut state = STATE.lock().unwrap();
        if state.current.is_some() || state.active != 0 {
            // Reentrant use or another dispatch. Never wait on ourselves.
            drop(state);
            work();
            return;
        }
        state.turn = state.turn.wrapping_add(1);
        state.current = Some(Task {
            callback: std::ptr::from_ref(&work).cast(),
            call: invoke::<F>,
        });
        let close = Close;
        drop(state);
        START.notify_all();
        work();
        drop(close);
    }

    // A worker that starts late simply misses earlier turns. No dispatch
    // waits for a worker to start or requires one to take an item.
    pub(super) fn worker(stop: impl Fn() -> bool) {
        let mut last = 0;
        WORKERS.fetch_add(1, Ordering::Release);
        loop {
            let mut state = STATE.lock().unwrap();
            let task = loop {
                if stop() {
                    WORKERS.fetch_sub(1, Ordering::Release);
                    return;
                }
                if state.turn != last
                    && let Some(task) = state.current
                {
                    break task;
                }
                state = START.wait(state).unwrap();
            };
            last = state.turn;
            state.active += 1;
            let active = Active;
            drop(state);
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
            for _ in 0..3 {
                scope.spawn(|| worker(|| done.load(Ordering::Relaxed)));
            }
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
        });
        assert!(!ready());
    }
}
