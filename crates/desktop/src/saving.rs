//! Saves are written on a thread of their own. Moving two files into place takes longer than a
//! frame. They go in the order of asking, and a newer save of a slot takes the place of one that
//! still waits. A save counts as done when it lies on the disk, and nobody is told before that.
//! Whoever reads the saves waits until all of them are written.
//!
//! The [journal](crate::journal) goes the same way, so it is removed only after the saves that were
//! asked for before.
use crate::storage::{Recovery, Saves, StateFile};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// Packs a state. That is slow and needs the game no longer.
pub type Pack = Box<dyn FnOnce() -> Vec<u8> + Send>;
pub struct Job {
    pub slot: String,
    /// What `Saves::commit` takes.
    pub data: Value,
    /// Packs the state for the file beside the recording.
    pub state: Option<Pack>,
    /// Look again at what the last error left behind.
    pub recovery: bool,
}
pub struct Written {
    pub slot: String,
    pub tick: Value,
    pub status: Result<Value, String>,
    /// What `Saves::recovery` says now, if the job asked for it.
    pub recovery: Option<Option<Recovery>>,
}
impl Written {
    /// Why the save is not on the disk. Without room or rights the store holds it in memory.
    pub fn error(&self) -> Option<String> {
        match &self.status {
            Ok(status) => (status["mode"] != "persistent").then(|| status["reason"].as_str().unwrap_or_default().into()),
            Err(reason) => Some(reason.clone()),
        }
    }
    /// What a game hears of this save as `u.game.persistence`: the state of its own slot, and an
    /// error of any slot until a later save is written. `told` in `web/storage.mjs` is the same.
    pub fn tell(&self, persistence: &mut Value) {
        if let (Ok(status), "local") = (&self.status, self.slot.as_str()) {
            *persistence = status.clone();
        }
        let Some(fields) = persistence.as_object_mut() else { return };
        match self.error() {
            Some(error) => drop(fields.insert("error".into(), error.into())),
            None => drop(fields.shift_remove("error")),
        }
    }
}
enum Work {
    Save(Job),
    /// A line of the journal, with its path if it is the first.
    Note(Option<PathBuf>, String),
    /// The state beside the journal of this path, which takes the place of the one before.
    Keep(PathBuf, Pack),
    /// Remove the journal. Its state goes to the save that has all of it, if there is one.
    Forget(PathBuf, Option<StateFile>),
}
#[derive(Default)]
struct Queue {
    waiting: Vec<Work>,
    busy: bool,
    /// What it is busy with is a save.
    saving: bool,
    ended: bool,
    written: Vec<Written>,
}
struct Shared {
    queue: Mutex<Queue>,
    turn: Condvar,
    saves: Mutex<Saves>,
    journal: Mutex<Option<File>>,
}
impl Shared {
    fn work(&self, work: Work) {
        match work {
            Work::Save(job) => self.write(job),
            Work::Note(first, line) => {
                let mut journal = lock(&self.journal);
                if let Some(path) = first {
                    // The first game on a computer has no folder yet.
                    let _ = path.parent().map(fs::create_dir_all);
                    StateFile::beside(&path).remove();
                    *journal = File::create(path).ok();
                }
                // A full disk leaves a line cut off, and the ones before it still count.
                // The game goes on without a journal then.
                if journal.as_mut().is_some_and(|file| file.write_all(line.as_bytes()).is_err()) {
                    *journal = None;
                }
            }
            Work::Keep(path, state) => {
                // Without a journal it belongs to nothing.
                if lock(&self.journal).is_some() {
                    StateFile::beside(&path).write(&state());
                }
            }
            Work::Forget(path, save) => {
                *lock(&self.journal) = None;
                let state = StateFile::beside(&path);
                if let Some(save) = save {
                    state.go(&save);
                }
                state.remove();
                let _ = fs::remove_file(path);
            }
        }
    }
    fn write(&self, job: Job) {
        let mut saves = lock(&self.saves);
        let status = saves.commit(&job.slot, &job.data);
        let recovery = job.recovery.then(|| saves.recovery());
        let file = status.as_ref().ok().and_then(|status| saves.state_file(&job.slot, status));
        drop(saves);
        lock(&self.queue).written.push(Written { slot: job.slot, tick: job.data["tick"].clone(), status, recovery });
        // The save is complete without it, so nobody waits for it to hear of the save.
        if let (Some(file), Some(state)) = (file, job.state) {
            file.write(&state());
        }
    }
    fn serve(&self) {
        let mut queue = lock(&self.queue);
        loop {
            if !queue.waiting.is_empty() {
                let work = queue.waiting.remove(0);
                (queue.busy, queue.saving) = (true, matches!(work, Work::Save(_)));
                drop(queue);
                // The released player ends on a panic. A test goes on, and nobody may wait forever then.
                let _ = catch_unwind(AssertUnwindSafe(|| self.work(work)));
                queue = lock(&self.queue);
                (queue.busy, queue.saving) = (false, false);
                self.turn.notify_all();
            } else if queue.ended {
                return;
            } else {
                queue = self.turn.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Saving {
    shared: Arc<Shared>,
    /// Without a thread the caller writes.
    alone: bool,
}
impl Saving {
    pub fn new(saves: Saves) -> Self {
        let shared = Arc::new(Shared { queue: Mutex::default(), turn: Condvar::new(), saves: Mutex::new(saves), journal: Mutex::default() });
        let thread = shared.clone();
        let alone = std::thread::Builder::new().name("saves".into()).spawn(move || thread.serve()).is_err();
        Self { shared, alone }
    }
    fn ask(&self, work: Work) {
        if self.alone {
            return self.shared.work(work);
        }
        let mut queue = lock(&self.shared.queue);
        let same = |older: &Work| matches!((older, &work), (Work::Save(older), Work::Save(job)) if older.slot == job.slot);
        // In the place of the older one, so that it stays before the end of a journal that comes after that.
        match queue.waiting.iter().position(same) {
            Some(at) => queue.waiting[at] = work,
            None => queue.waiting.push(work),
        }
        self.shared.turn.notify_all();
    }
    pub fn save(&self, job: Job) {
        self.ask(Work::Save(job));
    }
    /// Add a line to the journal. `first` begins a new one there.
    pub fn note(&self, first: Option<PathBuf>, line: String) {
        self.ask(Work::Note(first, line));
    }
    /// Keep a state beside the journal, after the lines that it has until now.
    pub fn keep(&self, journal: PathBuf, state: Pack) {
        self.ask(Work::Keep(journal, state));
    }
    /// Remove the journal once the saves that were asked for before are written. `save` is where
    /// its state belongs now.
    pub fn forget(&self, journal: PathBuf, save: Option<StateFile>) {
        self.ask(Work::Forget(journal, save));
    }
    fn wait(&self, until: impl Fn(&Queue) -> bool) {
        let mut queue = lock(&self.shared.queue);
        while !until(&queue) {
            queue = self.shared.turn.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
    }
    /// Wait until nothing is left to write.
    pub fn settle(&self) {
        self.wait(|queue| !queue.busy && queue.waiting.is_empty());
    }
    /// What was written since the last call.
    pub fn written(&self) -> Vec<Written> {
        std::mem::take(&mut lock(&self.shared.queue).written)
    }
    /// The saves, once all of them are on the disk. The journal may still wait.
    pub fn saves(&self) -> MutexGuard<'_, Saves> {
        self.wait(|queue| !queue.saving && !queue.waiting.iter().any(|work| matches!(work, Work::Save(_))));
        lock(&self.shared.saves)
    }
}
impl Drop for Saving {
    fn drop(&mut self) {
        lock(&self.shared.queue).ended = true;
        self.shared.turn.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;
    use serde_json::json;
    use std::sync::mpsc::{Receiver, channel};
    fn job(slot: &str, tick: u64) -> Job {
        let record = json!({"simulation":"sim","ticks":tick,"inputs":[],"integrity":"x"}).to_string();
        Job { slot: slot.into(), data: json!({"tick":tick,"record":record}), state: Some(Box::new(move || vec![tick as u8; 3])), recovery: false }
    }
    /// A job that holds up the thread after its save until the test lets it go on.
    fn held(slot: &str, tick: u64) -> (Job, impl FnOnce(), Receiver<()>) {
        let ((go, wait), (reached, at)) = (channel::<()>(), channel());
        let state = move || {
            let _ = reached.send(());
            let _ = wait.recv();
            vec![0]
        };
        (Job { state: Some(Box::new(state)), ..job(slot, tick) }, move || drop(go), at)
    }
    fn ticks(saving: &Saving) -> Vec<(String, u64)> {
        saving.written().into_iter().map(|w| (w.slot, w.tick.as_u64().unwrap())).collect()
    }
    #[test]
    fn the_newest_save_of_a_slot_wins_and_a_reader_waits_for_it() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-saving-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let new = || Saves::new("game", "build", "sim", Store::new(&dir));
        let saving = Saving::new(new());
        let (first, go, at) = held("local", 1);
        saving.save(first);
        at.recv().unwrap();
        // It is told as soon as it can be opened, while its state is still being packed.
        assert_eq!(ticks(&saving), [("local".into(), 1)]);
        assert_eq!(new().open("local").unwrap()["tick"], 1);
        for (slot, tick) in [("local", 2), ("camp", 3), ("local", 4), ("camp", 5), ("local", 6)] {
            saving.save(job(slot, tick));
        }
        assert!(saving.written().is_empty(), "nobody hears of a save that waits");
        go();
        let item = saving.saves().open("local").unwrap();
        assert_eq!((&item["tick"], &item["generation"]), (&json!(6), &json!(2)));
        assert_eq!(saving.saves().state("local", &item), [6; 3]);
        assert_eq!(ticks(&saving), [("local".into(), 6), ("camp".into(), 5)]);
        // A recording that does not fit is refused, and what an error left behind is looked at again.
        saving.save(Job { data: json!({"tick":7,"record":"{}"}), ..job("local", 7) });
        saving.save(Job { recovery: true, ..job("recovery", 9) });
        drop(saving.saves());
        let written = saving.written();
        assert!(written[0].status.is_err() && written[0].recovery.is_none());
        assert_eq!(written[1].recovery.as_ref().unwrap().as_ref().unwrap().tick(), 9);
        // The thread ends with what still waits.
        let shared = saving.shared.clone();
        saving.save(job("local", 11));
        drop(saving);
        while Arc::strong_count(&shared) > 1 {
            std::thread::yield_now();
        }
        assert_eq!(new().open("local").unwrap()["tick"], 11);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn the_journal_and_the_saves_do_not_hold_up_the_game() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-journal-thread-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let saving = Saving::new(Saves::new("game", "build", "sim", Store::new(&dir)));
        let path = dir.join("storage").join("a.journal.jsonl");
        let text = || fs::read_to_string(&path).unwrap_or_default();
        saving.note(Some(path.clone()), "1\n".into());
        saving.note(None, "2\n".into());
        saving.settle();
        assert_eq!(text(), "1\n2\n");
        // A save is being written. The lines after it wait, and the game does not.
        let (first, go, at) = held("camp", 1);
        saving.save(first);
        at.recv().unwrap();
        saving.note(None, "3\n".into());
        saving.save(job("local", 4));
        saving.forget(path.clone(), None);
        assert_eq!(text(), "1\n2\n", "the journal stays while the save before its end is not written");
        go();
        saving.settle();
        assert!(!path.exists());
        assert_eq!(saving.saves().open("local").unwrap()["tick"], 4);
        // Nor does a newer save of a slot let the end of the journal pass.
        saving.note(Some(path.clone()), "1\n".into());
        let (first, go, at) = held("camp", 5);
        saving.save(first);
        at.recv().unwrap();
        saving.save(job("local", 6));
        saving.forget(path.clone(), None);
        let journal = path.clone();
        let there = move || {
            assert!(journal.exists(), "the journal goes after the save");
            vec![]
        };
        saving.save(Job { state: Some(Box::new(there)), ..job("local", 7) });
        go();
        saving.settle();
        assert!(!path.exists());
        assert_eq!(saving.saves().open("local").unwrap()["tick"], 7);
        // Without a first line there is no journal to add to, and a new run begins a new one.
        saving.note(None, "5\n".into());
        saving.settle();
        assert!(!path.exists());
        for line in ["6\n", "7\n"] {
            saving.note(Some(path.clone()), line.into());
        }
        saving.settle();
        assert_eq!(text(), "7\n");
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn journal_lines_stay_whole_and_in_order_around_saves() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-journal-order-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let saving = Saving::new(Saves::new("game", "build", "sim", Store::new(&dir)));
        let path = dir.join("storage").join("a.journal.jsonl");
        let line = |n: usize| format!("{n} {}\n", "x".repeat(n * 997 % 9000));
        let all = |n: usize| (0..n).map(line).collect::<String>();
        for n in 0..60 {
            if n % 20 == 10 {
                let (save, go, at) = held("last", n as u64);
                saving.save(save);
                at.recv().unwrap();
                // Lines come while that save is being written.
                saving.note(None, line(n));
                assert_eq!(fs::read_to_string(&path).unwrap(), all(n), "whole lines up to the save");
                go();
            } else {
                saving.note((n == 0).then(|| path.clone()), line(n));
                saving.save(job(["camp", "local"][n % 2], n as u64));
            }
        }
        saving.settle();
        assert_eq!(fs::read_to_string(&path).unwrap(), all(60));
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn a_panic_while_a_save_is_written_holds_up_nobody() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-saving-panic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let saving = Saving::new(Saves::new("game", "build", "sim", Store::new(&dir)));
        saving.save(Job { state: Some(Box::new(|| panic!("on purpose"))), ..job("camp", 1) });
        saving.save(job("local", 2));
        assert_eq!(saving.saves().open("local").unwrap()["tick"], 2);
        saving.settle();
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn a_save_that_cannot_be_written_says_so() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-unwritten-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let new = || Saves::new("game", "build", "sim", Store::new(&dir));
        let saving = Saving::new(new());
        let mut persistence = json!({"mode":"empty"});
        let mut tell = |slot: &str, tick: u64| {
            saving.save(job(slot, tick));
            drop(saving.saves());
            let written = saving.written();
            written[0].tell(&mut persistence);
            (written.len(), persistence["mode"].clone(), written[0].error(), persistence["error"].as_str().map(str::to_owned))
        };
        let unwritten = Some("Save available in this session only".to_owned());
        assert_eq!(tell("camp", 1), (1, json!("empty"), None, None));
        // A file where the folder was: nothing can be written there.
        let folder = dir.join("storage");
        std::fs::rename(&folder, dir.join("away")).unwrap();
        std::fs::write(&folder, "").unwrap();
        assert_eq!(tell("camp", 2), (1, json!("empty"), unwritten.clone(), unwritten.clone()));
        assert_eq!(tell("local", 2), (1, json!("memory"), unwritten.clone(), unwritten.clone()));
        assert_eq!(saving.saves().open("camp").unwrap()["tick"], 2, "it is still there to load");
        std::fs::remove_file(&folder).unwrap();
        std::fs::rename(dir.join("away"), &folder).unwrap();
        assert_eq!(new().open("camp").unwrap()["tick"], 1, "the older one is whole");
        assert_eq!(tell("camp", 3), (1, json!("memory"), None, None), "a save that was written ends the message");
        assert_eq!(tell("local", 3), (1, json!("persistent"), None, None));
        assert_eq!(new().open("camp").unwrap()["tick"], 3);
        let _ = std::fs::remove_dir_all(dir);
    }
}
