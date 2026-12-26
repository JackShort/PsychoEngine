//! What a long build says while it works, on standard error, where it cannot
//! get into the answer.
use std::{
    io::Write,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// Most builds are done before the first word.
const FIRST: Duration = Duration::from_secs(10);
const NEXT: Duration = Duration::from_secs(15);

#[derive(Default)]
struct State {
    now: Vec<&'static str>,
    done: Vec<&'static str>,
    ended: bool,
}
impl State {
    fn line(&self, id: &str, seconds: u64) -> String {
        let now = if self.now.is_empty() { "still at work".to_owned() } else { format!("working on {}", self.now.join(", ")) };
        let done = if self.done.is_empty() { String::new() } else { format!(". Done: {}", self.done.join(", ")) };
        format!("model.build {id}, {seconds} s: {now}{done}")
    }
}

type Shared = Arc<(Mutex<State>, Condvar)>;
pub struct Progress(Shared);
impl Progress {
    pub fn start(id: &str) -> Self {
        Self::telling(id, [FIRST, NEXT], |line| {
            let _ = writeln!(std::io::stderr(), "{line}");
        })
    }
    fn telling(id: &str, [first, next]: [Duration; 2], tell: impl Fn(&str) + Send + 'static) -> Self {
        let shared = Shared::default();
        let (seen, id, clock) = (shared.clone(), id.to_owned(), Instant::now());
        // Without the thread the build runs all the same.
        let _ = std::thread::Builder::new().name("build-progress".into()).spawn(move || {
            let (state, bell) = &*seen;
            let mut wait = first;
            loop {
                let Ok(lock) = state.lock() else { return };
                let Ok((now, _)) = bell.wait_timeout_while(lock, wait, |s| !s.ended) else { return };
                if now.ended {
                    return;
                }
                let line = now.line(&id, clock.elapsed().as_secs());
                drop(now);
                tell(&line);
                wait = next;
            }
        });
        Self(shared)
    }
    fn change(&self, change: impl FnOnce(&mut State)) {
        if let Ok(mut state) = self.0.0.lock() {
            change(&mut state);
        }
    }
    /// Do one step. Several may run at the same time.
    pub fn step<T>(&self, name: &'static str, work: impl FnOnce() -> T) -> T {
        self.change(|s| s.now.push(name));
        let out = work();
        self.change(|s| {
            s.now.retain(|n| *n != name);
            s.done.push(name);
        });
        out
    }
}
impl Drop for Progress {
    fn drop(&mut self) {
        self.change(|s| s.ended = true);
        self.0.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_long_step_names_itself_and_what_is_done() {
        let (told, heard) = mpsc::channel();
        let tick = Duration::from_millis(1);
        let progress = Progress::telling("smithy", [tick, tick], move |line| {
            let _ = told.send(line.to_owned());
        });
        progress.step("shapes", || ());
        // The step lasts until somebody has heard of it.
        progress.step("textures", || {
            let line = heard.iter().find(|line| line.contains("working on")).unwrap();
            assert!(line.starts_with("model.build smithy, ") && line.ends_with(" s: working on textures. Done: shapes"), "{line}");
        });
        drop(progress);
        // The channel closes when the thread is gone.
        assert!(heard.iter().all(|line| line.starts_with("model.build smithy")));
    }
    #[test]
    fn a_short_build_says_nothing() {
        let (told, heard) = mpsc::channel::<()>();
        let long = Duration::from_secs(3600);
        drop(Progress::telling("cup", [long, long], move |_| told.send(()).unwrap()));
        assert!(heard.iter().next().is_none());
    }
}
