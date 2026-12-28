//! Filesystem and monotonic clock for the shared progress journal.
use crate::storage::Store;
use serde_json::Value;
use std::time::{Duration, Instant};

pub type Progress = render::progress_book::Progress<Store>;

/// A game may return progress on every tick. The file is written this often at most.
const EVERY: Duration = Duration::from_secs(1);

/// Between the store and the run. Each call may give a document to hand to the run.
pub struct Keeper {
    pub progress: Progress,
    waiting: Option<Value>,
    last: Option<Instant>,
    foreign: bool,
}
impl Keeper {
    pub fn new(progress: Progress) -> Self {
        Self { progress, waiting: None, last: None, foreign: false }
    }
    /// A run starts, or goes on from a save. Call it once the new one is there. The progress of
    /// this player has no business in a recording from somebody else, which is `foreign`.
    pub fn start(&mut self, resumed: bool, foreign: bool) -> Option<Value> {
        self.flush();
        self.foreign = foreign;
        self.progress.reset();
        if foreign { None } else { self.progress.offer(resumed) }
    }
    /// What `take_progress` gave.
    pub fn take(&mut self, write: Value) -> Option<Value> {
        if !self.foreign {
            self.waiting = Some(write);
        }
        self.tick()
    }
    /// Once per frame.
    pub fn tick(&mut self) -> Option<Value> {
        self.last.is_none_or(|t| t.elapsed() >= EVERY).then(|| self.flush()).flatten()
    }
    /// Before the player closes the game or leaves the run.
    pub fn flush(&mut self) -> Option<Value> {
        let write = self.waiting.take()?;
        self.last = Some(Instant::now());
        self.progress.store(&write)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;
    struct Folder(std::path::PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn folder(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("progress-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Folder(path)
    }
    /// The browser runs the same list in `tests/unit/progress.test.mjs`.
    #[test]
    fn the_desktop_and_the_browser_store_progress_alike() {
        let cases: Value = serde_json::from_str(include_str!("../../../tests/fixtures/progress.json")).unwrap();
        for (n, case) in cases.as_array().unwrap().iter().enumerate() {
            let folder = folder(&format!("case-{n}"));
            let store = Store::new(&folder.0);
            let mut players: BTreeMap<String, Progress> = BTreeMap::new();
            for (i, step) in case["steps"].as_array().unwrap().iter().enumerate() {
                let at = format!("{}, step {i}", case["name"]);
                let key = |name: &Value| format!("game.a/game.progress-v1.{}", name.as_str().unwrap());
                if step["cut"].is_string() {
                    let raw = store.get(&key(&step["cut"])).expect(&at);
                    store.set(&key(&step["cut"]), &raw[..raw.len() - 2]).unwrap();
                    continue;
                }
                if step["put"].is_string() {
                    store.set(&key(&step["put"]), &step["text"].to_string()).unwrap();
                    continue;
                }
                if step["has"].is_string() {
                    let found: Option<Value> = store.get(&key(&step["has"])).map(|t| serde_json::from_str(&t).unwrap_or(Value::Null));
                    assert_eq!(found.is_some(), step["found"] != false, "{at}");
                    if let Some(sections) = step["sections"].as_object() {
                        assert_eq!(found.unwrap()["sections"], json!(sections), "{at}");
                    }
                    continue;
                }
                let who = step["who"].as_str().unwrap();
                let build = who.split('.').next().unwrap();
                let player = players.entry(who.into()).or_insert_with(|| Progress::new("a/game", build, store.clone()));
                let given = match step["do"].as_str().unwrap() {
                    "offer" => player.offer(false),
                    "resume" => player.offer(true),
                    "begin" => player.begin(),
                    "store" => player.store(&step["write"]),
                    other => panic!("{other}"),
                };
                if let Some(document) = &given {
                    world::check_progress(document).expect(&at);
                }
                assert_eq!(given.unwrap_or(Value::Null), step["gives"], "{at}");
                if step["status"].is_object() {
                    assert_eq!(player.status, step["status"], "{at}");
                }
            }
        }
    }
    #[test]
    fn a_folder_that_nobody_can_write_to_keeps_progress_until_the_end() {
        let folder = folder("denied");
        std::fs::write(&folder.0, "a file where the folder should be").unwrap();
        let mut keeper = Keeper::new(Progress::new("g", "b", Store::new(&folder.0)));
        let write = |n: u32| json!({"read":0,"sections":{"a":{"version":1,"data":{"n":n}}}});
        assert_eq!((keeper.start(false, false), keeper.take(write(1))), (None, None));
        assert_eq!(keeper.progress.status, json!({"mode":"memory","serial":1}));
        // Writes that come soon after wait for each other, and a new run waits for none.
        for n in 2..9 {
            assert_eq!(keeper.take(write(n)), None);
        }
        assert_eq!(keeper.progress.status["serial"], 1);
        assert_eq!(keeper.start(true, false).unwrap()["sections"]["a"]["data"]["n"], 8);
        // A recording from somebody else neither gets nor changes it.
        assert_eq!((keeper.start(true, true), keeper.take(write(50)), keeper.flush()), (None, None, None));
        std::fs::remove_file(&folder.0).unwrap();
        assert_eq!(keeper.start(false, false).unwrap()["serial"], 2);
        assert_eq!(keeper.take(write(9)).or(keeper.flush()), None);
        assert_eq!(keeper.progress.status, json!({"mode":"persistent","serial":3}));
        std::fs::create_dir_all(&folder.0).unwrap();
    }
}
