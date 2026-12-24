//! What a player keeps from one run of a game to the next. The rules are those of
//! `web/progress.mjs`, and `tests/fixtures/progress.json` holds both to them.
use crate::storage::Store;
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

const FORMAT: u64 = world::PROGRESS_FORMAT;
/// A game may return progress on every tick. The file is written this often at most.
const EVERY: Duration = Duration::from_secs(1);

fn checksum(text: &str) -> String {
    let hash = text.encode_utf16().fold(2166136261u32, |h, unit| (h ^ u32::from(unit)).wrapping_mul(16777619));
    format!("{hash:08x}")
}
fn serial(value: &Value) -> u64 {
    value["serial"].as_u64().unwrap_or(0)
}
/// What counts now. `head` is the highest serial that was ever written.
#[derive(Default)]
struct Found {
    document: Option<Value>,
    /// The document only lives in memory.
    ours: bool,
    head: u64,
    index: Option<u64>,
    /// A later engine wrote it.
    blocked: bool,
    damaged: bool,
}

pub struct Progress {
    game: String,
    build: String,
    store: Store,
    memory: Option<Value>,
    /// The document that this run was given last, and the last one that it wrote itself.
    offered: u64,
    own: u64,
    pub status: Value,
}
impl Progress {
    pub fn new(game: &str, build: &str, store: Store) -> Self {
        Self { game: game.into(), build: build.into(), store, memory: None, offered: 0, own: 0, status: json!({"mode":"none"}) }
    }
    fn key(&self, name: impl std::fmt::Display) -> String {
        format!("game.{}.progress-v1.{name}", self.game)
    }
    fn generation(&self, index: u64) -> Option<Value> {
        let packet: Value = serde_json::from_str(&self.store.get(&self.key(index))?).ok()?;
        let fits = packet["format"] == FORMAT
            && packet["game"] == self.game.as_str()
            && packet["index"] == index
            && serial(&packet) > 0
            && packet["sections"].is_object();
        let mut item = packet.clone();
        let hash = item.as_object_mut()?.remove("hash")?;
        (fits && hash == checksum(&item.to_string()).as_str()).then_some(packet)
    }
    fn look(&self) -> Found {
        let kept = self.memory.as_ref().map_or(0, serial);
        let mut found = Found { document: self.memory.clone(), ours: true, head: kept, ..Default::default() };
        let Some(raw) = self.store.get(&self.key("head")) else { return found };
        let head: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        if head["format"].as_u64().is_some_and(|f| f > FORMAT) {
            return Found { document: None, blocked: true, ..found };
        }
        let index = u64::from(head["index"] == 1);
        found.index = Some(index);
        let current = self.generation(index).filter(|d| serial(d) == serial(&head) && d["hash"] == head["hash"]);
        let document = current.or_else(|| {
            let most = Some(serial(&head)).filter(|s| *s > 0).unwrap_or(u64::MAX);
            let rest = [index, 1 - index].into_iter().filter_map(|i| self.generation(i));
            rest.filter(|d| serial(d) <= most).max_by_key(serial)
        });
        match &document {
            Some(document) => found.index = document["index"].as_u64(),
            None => found.damaged = true,
        }
        let now = document.as_ref().map_or(0, serial);
        found.head = found.head.max(serial(&head)).max(now);
        if document.is_some() && now >= kept {
            (found.document, found.ours) = (document, false);
        }
        found
    }
    /// The document for the run that starts now, if there is one. `resumed` marks one for a
    /// run that knew an older document.
    pub fn offer(&mut self, resumed: bool) -> Option<Value> {
        let found = self.look();
        self.status = match &found.document {
            Some(d) => json!({"mode":if found.ours {"memory"} else {"persistent"},"serial":serial(d)}),
            None => json!({"mode":"none"}),
        };
        if found.blocked || found.damaged {
            self.status["reason"] = json!(if found.blocked { "newer" } else { "damaged" });
        }
        let document = found.document?;
        self.offered = serial(&document);
        let mut out = json!({"format":FORMAT,"serial":self.offered,"sections":document["sections"]});
        if resumed {
            out["resumed"] = json!(true);
        }
        Some(out)
    }
    /// The run that got the last offer has begun. The one before it may have written since. Only
    /// a page needs this, because its worker answers later. `Keeper::start` waits for nobody.
    #[cfg(test)]
    pub fn begin(&mut self) -> Option<Value> {
        self.own = 0;
        let now = self.look().document.as_ref().map_or(0, serial);
        if now > self.offered { self.offer(true) } else { None }
    }
    /// Store what a run returned: `{read, sections}`, where `read` is the serial that it knew.
    /// Gives a newer document if there is one, for the run to join. Then nothing is stored.
    pub fn store(&mut self, write: &Value) -> Option<Value> {
        let found = self.look();
        let now = found.document.as_ref().map_or(0, serial);
        if found.blocked {
            self.status = json!({"mode":"none","reason":"newer"});
            return None;
        }
        if !found.ours && now > self.own.max(write["read"].as_u64().unwrap_or(0)) {
            return if now > self.offered { self.offer(true) } else { None };
        }
        // A section that this version does not know stays. One that a later version of the
        // game wrote is not written over.
        let mut next = found.document.as_ref().and_then(|d| d["sections"].as_object().cloned()).unwrap_or_default();
        let (mut newer, mut changed) = (vec![], found.ours);
        for (id, part) in write["sections"].as_object().unwrap_or(&Map::new()) {
            match next.get(id) {
                Some(old) if old["version"].as_u64() > part["version"].as_u64() => newer.push(id.clone()),
                Some(old) if old == part => {}
                _ => {
                    next.insert(id.clone(), part.clone());
                    changed = true;
                }
            }
        }
        let (mode, serial) = if !changed {
            self.own = now;
            ("persistent", now)
        } else {
            let index = u64::from(found.index == Some(0));
            let mut body = json!({"format":FORMAT,"game":self.game,"build":self.build,"serial":found.head + 1,"index":index,"sections":next});
            body["hash"] = json!(checksum(&body.to_string()));
            let text = body.to_string();
            if text.len() > world::MAX_PROGRESS_BYTES {
                self.status["reason"] = json!("size");
                return None;
            }
            if self.write(&found, index, &body, &text).is_some() {
                self.memory = None;
                self.own = found.head + 1;
                ("persistent", self.own)
            } else {
                // No room, or a folder that nobody may write to. It lasts as long as the game.
                self.memory = Some(body);
                ("memory", found.head + 1)
            }
        };
        self.status = json!({"mode":mode,"serial":serial});
        if !newer.is_empty() {
            self.status["newer"] = json!(newer);
        }
        None
    }
    fn write(&self, found: &Found, index: u64, body: &Value, text: &str) -> Option<()> {
        // The last document of another version, and one that can't be read, stay as they were.
        if found.damaged {
            for i in [0, 1] {
                if let Some(raw) = self.store.get(&self.key(i)) {
                    self.store.set(&self.key(format!("damaged.{i}")), &raw).ok()?;
                }
            }
        } else if let Some(old) = found.document.as_ref().filter(|d| !found.ours && d["build"] != self.build.as_str()) {
            self.store.set(&self.key("before"), &old.to_string()).ok()?;
        }
        self.store.set(&self.key(index), text).ok()?;
        self.generation(index).filter(|d| d["hash"] == body["hash"])?;
        let head = json!({"format":FORMAT,"serial":body["serial"],"index":index,"hash":body["hash"]});
        self.store.set(&self.key("head"), &head.to_string()).ok()
    }
}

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
        self.progress.own = 0;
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
