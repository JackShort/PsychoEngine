//! Saves are written on a thread of their own. Moving two files into place takes longer than a
//! frame. They go in the order of asking, and a newer save of a slot takes the place of one that
//! still waits. A save counts as done when it lies on the disk, and nobody is told before that.
//! Whoever reads the saves waits until all of them are written.
use crate::storage::{Recovery, Saves};
use serde_json::Value;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

pub struct Job {
    pub slot: String,
    /// What `Saves::commit` takes.
    pub data: Value,
    /// Packs the state for the file beside the recording.
    pub state: Option<Box<dyn FnOnce() -> Vec<u8> + Send>>,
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
#[derive(Default)]
struct Queue {
    waiting: Vec<Job>,
    busy: bool,
    ended: bool,
    written: Vec<Written>,
}
struct Shared {
    queue: Mutex<Queue>,
    turn: Condvar,
    saves: Mutex<Saves>,
}
impl Shared {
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
                let job = queue.waiting.remove(0);
                queue.busy = true;
                drop(queue);
                self.write(job);
                queue = lock(&self.queue);
                queue.busy = false;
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
        let shared = Arc::new(Shared { queue: Mutex::default(), turn: Condvar::new(), saves: Mutex::new(saves) });
        let thread = shared.clone();
        let alone = std::thread::Builder::new().name("saves".into()).spawn(move || thread.serve()).is_err();
        Self { shared, alone }
    }
    pub fn save(&self, job: Job) {
        if self.alone {
            return self.shared.write(job);
        }
        let mut queue = lock(&self.shared.queue);
        queue.waiting.retain(|older| older.slot != job.slot);
        queue.waiting.push(job);
        self.shared.turn.notify_all();
    }
    /// What was written since the last call.
    pub fn written(&self) -> Vec<Written> {
        std::mem::take(&mut lock(&self.shared.queue).written)
    }
    /// The saves, once everything that waits is on the disk.
    pub fn saves(&self) -> MutexGuard<'_, Saves> {
        let mut queue = lock(&self.shared.queue);
        while queue.busy || !queue.waiting.is_empty() {
            queue = self.shared.turn.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
        drop(queue);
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
        assert_eq!(ticks(&saving), [("camp".into(), 5), ("local".into(), 6)]);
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
