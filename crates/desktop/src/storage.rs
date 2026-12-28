//! Preferences and save slots on disk. `Store` stands in for the page's
//! `localStorage` with one small file per key, replaced atomically. `Saves`
//! uses the same engine as `web/storage.mjs`: two generations per slot, scoped to the
//! simulation, so a patched game cannot silently consume another replay.
//! `Saves::others` names the ones it leaves alone.
//! The checksum catches storage damage. The Rust recorder independently
//! validates version, input integrity and replayed state before committing.
use render::save_book::{STATE_LIMIT, valid_slot};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) const LIMIT: usize = 512 * 1024 * 1024;
/// The build that a kept state belongs to: the game's, and this very program. A player that
/// was built again may keep its number and move bodies in another way.
pub fn state_build(build: &str) -> String {
    static PROGRAM: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let program = PROGRAM.get_or_init(|| {
        use sha2::Digest;
        let program = fs::read(std::env::current_exe().ok()?).ok()?;
        Some(sha2::Sha256::digest(program).iter().map(|b| format!("{b:02x}")).collect())
    });
    // Without a program to read, no other run may take the state.
    let own = || format!("process {}", std::process::id());
    format!("{build} {}", program.clone().unwrap_or_else(own))
}

/// Where this game keeps its files. `PSYCHOENGINE_PLAYER_DATA` or `--data`
/// replaces the per-user location.
pub fn data_dir(game: &str, explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_path_buf();
    }
    if let Some(path) = std::env::var_os("PSYCHOENGINE_PLAYER_DATA").filter(|v| !v.is_empty()) {
        return path.into();
    }
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = var("HOME").unwrap_or_else(|| ".".into());
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        var("APPDATA").unwrap_or(home)
    } else {
        var("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"))
    };
    base.join(format!("games.psychoengine.{game}"))
}

/// Keep why the player stopped.
pub fn last_error(data: &Path, reason: &str, build: &str) -> std::io::Result<()> {
    fs::create_dir_all(data)?;
    fs::write(data.join("last-error.txt"), format!("{reason}\nBuild {build}\n"))
}

#[derive(Clone)]
pub struct Store {
    folder: PathBuf,
}
impl Store {
    pub fn new(data: &Path) -> Self {
        Self {
            folder: data.join("storage"),
        }
    }
    fn path(&self, key: &str) -> PathBuf {
        self.file(key, ".json")
    }
    fn file(&self, key: &str, end: &str) -> PathBuf {
        let mut name = String::with_capacity(key.len() + 6);
        for b in key.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') {
                name.push(b as char);
            } else {
                name.push_str(&format!("%{b:02X}"));
            }
        }
        self.folder.join(name + end)
    }
    pub fn get(&self, key: &str) -> Option<String> {
        let path = self.path(key);
        (fs::metadata(&path).ok()?.len() < LIMIT as u64)
            .then(|| fs::read_to_string(path).ok())
            .flatten()
    }
    pub fn set(&self, key: &str, value: &str) -> std::io::Result<()> {
        replace(&self.path(key), value.as_bytes())
    }
    pub fn remove(&self, key: &str) {
        let _ = fs::remove_file(self.path(key));
    }
    /// The keys that begin with `prefix`, in no particular order.
    pub fn keys(&self, prefix: &str) -> Vec<String> {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        files.filter_map(|f| key_of(f.file_name().to_str()?)).filter(|k| k.starts_with(prefix)).collect()
    }
}

/// The file appears complete or not at all.
fn replace(path: &Path, value: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let done = fs::write(&temp, value).and_then(|()| fs::rename(&temp, path));
    done.inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

/// Where the state of one written generation goes. It can be packed and written on another
/// thread. `Run::open` finds out by itself if it does not belong to the recording.
pub struct StateFile(PathBuf);
impl StateFile {
    /// The one of a journal.
    pub fn beside(journal: &Path) -> Self {
        Self(journal.with_extension("state"))
    }
    /// Go where the recording has gone.
    pub fn go(&self, to: &Self) {
        if fs::rename(&self.0, &to.0).is_err() {
            to.remove();
        }
    }
    pub fn remove(&self) {
        let _ = fs::remove_file(&self.0);
    }
    /// Without room there is none. The recording beside it is complete without it.
    pub fn write(&self, state: &[u8]) -> bool {
        let done = state.len() < STATE_LIMIT && replace(&self.0, state).is_ok();
        if !done {
            let _ = fs::remove_file(&self.0);
        }
        done
    }
}

/// The key that `Store::path` made this file name from.
fn key_of(file: &str) -> Option<String> {
    let mut bytes = file.strip_suffix(".json")?.bytes();
    let mut key = vec![];
    while let Some(b) = bytes.next() {
        key.push(match b {
            b'%' => {
                let pair = [bytes.next()?, bytes.next()?];
                u8::from_str_radix(std::str::from_utf8(&pair).ok()?, 16).ok()?
            }
            _ => b,
        });
    }
    String::from_utf8(key).ok()
}

fn parse(raw: Option<String>) -> Option<Value> {
    raw.filter(|r| r.len() < LIMIT)
        .and_then(|r| serde_json::from_str(&r).ok())
}

/// What an error left behind.
pub struct Recovery {
    pub item: Value,
    /// It goes on from the last save, or there is none. Then Continue means this one.
    pub continues: bool,
}
impl Recovery {
    pub fn tick(&self) -> u64 {
        self.item["tick"].as_u64().unwrap_or(0)
    }
}
/// Whether one recording is the other one, or that one played further.
fn follows(earlier: &Value, later: &Value) -> bool {
    let parts = |item: &Value| parse(item["record"].as_str().map(String::from));
    let (Some(a), Some(b)) = (parts(earlier), parts(later)) else { return false };
    let (Some(first), Some(all), Some(at)) = (a["inputs"].as_array(), b["inputs"].as_array(), a["ticks"].as_u64()) else { return false };
    ["epochs", "version", "simulation", "seed", "seat"].iter().all(|k| a[k] == b[k])
        && b["ticks"].as_u64() >= Some(at)
        && all.starts_with(first)
        && all[first.len()..].iter().all(|input| input["tick"].as_u64() >= Some(at))
}

/// What was noted of the recovery before the player took it up.
pub struct Taken([(String, Option<String>); 2]);


impl render::save_book::JournalStore for Store {
    const LIMIT: usize = LIMIT;
    fn get(&self, key: &str) -> Option<String> { Store::get(self, key) }
    fn set(&self, key: &str, text: &str) -> std::io::Result<()> { Store::set(self, key, text) }
    fn keys(&self, prefix: &str) -> Vec<String> { Store::keys(self, prefix) }
}

/// Files and recovery features specific to this desktop.
pub struct Saves(render::save_book::Saves<Store>);

impl std::ops::Deref for Saves {
    type Target = render::save_book::Saves<Store>;
    fn deref(&self) -> &Self::Target { &self.0 }
}
impl std::ops::DerefMut for Saves {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.0 }
}
impl Saves {
    pub fn new(game: &str, build: &str, simulation: &str, store: Store) -> Self {
        Self(render::save_book::Saves::new(game, build, simulation, store))
    }
    /// Where the state belongs that the run had when `item` was written. `item` is what `open`
    /// or `commit` gave. One that only lives in memory has no place.
    pub fn state_file(&self, name: &str, item: &Value) -> Option<StateFile> {
        let index = item["index"].as_u64().filter(|i| *i <= 1 && valid_slot(name))?;
        Some(StateFile(self.store().file(&format!("{}{index}.{name}", self.prefix()), ".state")))
    }
    /// The state kept beside a save of this version, or nothing. `Run::open` takes both.
    pub fn state(&self, name: &str, item: &Value) -> Vec<u8> {
        let file = self.state_file(name, item).filter(|_| item["from"].is_null());
        let file = file.filter(|f| fs::metadata(&f.0).is_ok_and(|m| m.len() < STATE_LIMIT as u64));
        file.and_then(|f| fs::read(f.0).ok()).unwrap_or_default()
    }
    fn seen_key(&self) -> String {
        format!("{}recovery-seen", self.prefix())
    }
    /// Where the [journal](crate::journal) of a running game goes. All versions of the game share it.
    pub fn journal(&self) -> PathBuf {
        self.store().path(&format!("game.{}.journal", self.game())).with_extension("jsonl")
    }
    /// Whether the player's own save has all of this run.
    pub fn covers(&self, run: &Value) -> bool {
        self.open("local").is_some_and(|local| follows(run, &local))
    }
    /// Keep what an error left behind. `resumed` is the tick at which the run took up a recovery.
    pub fn keep_recovery(&mut self, data: &Value, resumed: Option<u64>) -> Result<Value, String> {
        let status = self.commit("recovery", data)?;
        // That one led to an error again within a minute. Continue means the player's own save then.
        if resumed.is_some_and(|from| data["tick"].as_u64() < Some(from + 60 * 60)) {
            self.recovery_seen();
        }
        Ok(status)
    }
    /// The player takes it up. If the game ends twice without a word on the way there, it is offered
    /// no longer.
    pub fn recovery_taken(&self) -> Option<Taken> {
        let item = self.open("recovery")?;
        let (key, generation) = (format!("{}recovery-taken", self.prefix()), item["generation"].to_string());
        let before = Taken([key.clone(), self.seen_key()].map(|key| (key.clone(), self.store().get(&key))));
        if self.store().get(&key).is_some_and(|taken| taken == generation) {
            self.recovery_seen();
        } else {
            let _ = self.store().set(&key, &generation);
        }
        Some(before)
    }
    /// The player turned back on the way there. That was no try.
    pub fn recovery_left(&self, before: Taken) {
        for (key, value) in before.0 {
            match value {
                Some(value) => drop(self.store().set(&key, &value)),
                None => self.store().remove(&key),
            }
        }
    }
    /// What an error left behind, unless a game was played and closed in order since.
    pub fn recovery(&self) -> Option<Recovery> {
        let item = self.open("recovery").filter(|item| !self.refused(self.simulation(), "recovery", item))?;
        if self.store().get(&self.seen_key()).is_some_and(|seen| seen == item["generation"].to_string()) {
            return None;
        }
        let continues = self.open("local").is_none_or(|local| follows(&local, &item));
        Some(Recovery { item, continues })
    }
    /// The game ends in order. `returned` says that it did so on the way to what an error left
    /// behind, which the player has not seen then.
    pub fn closed(&self, played: bool, returned: bool) {
        if played && !returned {
            self.recovery_seen();
        }
    }
    /// Offer it no longer. It stays in its slot.
    pub fn recovery_seen(&self) {
        if let Some(item) = self.open("recovery") {
            let _ = self.store().set(&self.seen_key(), &item["generation"].to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pe-desktop-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }
    fn record(ticks: u64) -> String {
        json!({"simulation":"sim","ticks":ticks,"inputs":[],"integrity":"x"}).to_string()
    }
    #[test]
    fn a_damaged_generation_falls_back_to_the_previous_one() {
        let dir = scratch("saves");
        let store = Store::new(&dir);
        let mut saves = Saves::new("game", "build", "sim", store.clone());
        assert!(saves.open("local").is_none());
        let first = saves.commit("local", &json!({"tick":4,"record":record(4),"nextId":2})).unwrap();
        assert_eq!(first["generation"], 1);
        let second = saves.commit("local", &json!({"tick":9,"record":record(9)})).unwrap();
        assert_eq!((&second["mode"], &second["generation"]), (&json!("persistent"), &json!(2)));
        assert_eq!(saves.open("local").unwrap()["tick"], 9);
        // Generation two lives in index 1. Damage it.
        let key = "game.game.save-v1.sim.1.local";
        let text = store.get(key).unwrap().replace("\"tick\":9", "\"tick\":8");
        store.set(key, &text).unwrap();
        let recovered = saves.open("local").unwrap();
        assert_eq!((&recovered["tick"], &recovered["recovered"]), (&json!(4), &json!(true)));
        // The next save must not overwrite the only good generation.
        saves.commit("local", &json!({"tick":12,"record":record(12)})).unwrap();
        assert_eq!(saves.open("local").unwrap()["tick"], 12);
        assert_eq!(saves.read(0, "local").unwrap()["tick"], 4);
        assert!(saves.commit("local", &json!({"tick":3,"record":record(4)})).is_err());
        assert!(Saves::new("game", "build", "other", store).open("local").is_none());
        assert!(saves.import_recording(&record(7)).is_ok());
        assert!(saves.import_recording("{}").is_err());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn a_save_keeps_the_text_that_older_players_wrote() {
        let dir = scratch("format");
        let store = Store::new(&dir);
        let record = r#"{"simulation":"sim","ticks":4,"inputs":[{"tick":1,"id":"é🎮"}],"integrity":"x"}"#;
        let data = json!({"tick":4,"record":record,"camera":{"hash":"00000000"},"interface":"ü"});
        let mut saves = Saves::new("game", "build", "sim", store.clone());
        saves.commit("local", &data).unwrap();
        let old = r#"{"schema":1,"game":"game","build":"build","tick":4,"record":"{\"simulation\":\"sim\",\"ticks\":4,\"inputs\":[{\"tick\":1,\"id\":\"é🎮\"}],\"integrity\":\"x\"}","selection":null,"camera":{"hash":"00000000"},"nextId":null,"interface":"ü","index":0,"generation":1,"hash":"d1c9fb20"}"#;
        assert_eq!(store.get("game.game.save-v1.sim.0.local").unwrap(), old);
        assert_eq!(store.get("game.game.save-v1.sim.head.local").unwrap(), r#"{"index":0,"generation":1,"hash":"d1c9fb20"}"#);
        assert_eq!(saves.open("local").unwrap()["record"], record);
        for damaged in [old.replace("é", "e"), old.replace("d1c9fb20", "d1c9fb21"), old.replace(r#","hash":"d1c9fb20""#, "")] {
            store.set("game.game.save-v1.sim.0.local", &damaged).unwrap();
            assert!(saves.open("local").is_none());
        }
        for wrong in [r#"{"simulation":"sim","ticks":4,"inputs":{},"integrity":"x"}"#, r#"{"simulation":"sim","ticks":4,"inputs":[],"integrity":1}"#, r#"{"simulation":"sim","ticks":4,"inputs":[}"#, "7"] {
            assert!(saves.commit("other", &json!({"tick":4,"record":wrong})).is_err());
        }
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn a_save_goes_on_from_what_lies_on_the_disk() {
        let dir = scratch("two");
        let store = Store::new(&dir);
        let new = || Saves::new("game", "build", "sim", store.clone());
        let (mut one, mut two) = (new(), new());
        let save = |saves: &mut Saves, tick: u64| saves.commit("local", &json!({"tick":tick,"record":record(tick)})).unwrap()["generation"].as_u64();
        // The second player has written since the first one did.
        assert_eq!([save(&mut one, 1), save(&mut one, 2), save(&mut two, 3), save(&mut two, 4), save(&mut one, 5)], [1, 2, 3, 4, 5].map(Some));
        assert_eq!(new().open("local").unwrap()["tick"], 5);
        // Without a disk the newest one is held, and written over the older one as soon as it can be.
        let folder = dir.join("storage");
        fs::rename(&folder, dir.join("away")).unwrap();
        fs::write(&folder, "").unwrap();
        assert_eq!(one.commit("local", &json!({"tick":6,"record":record(6)})).unwrap()["mode"], "memory");
        assert_eq!(one.open("local").unwrap()["tick"], 6);
        fs::remove_file(&folder).unwrap();
        fs::rename(dir.join("away"), &folder).unwrap();
        assert_eq!(save(&mut one, 7), Some(6));
        assert_eq!((&new().open("local").unwrap()["tick"], &new().read(0, "local").unwrap()["tick"]), (&json!(7), &json!(5)));
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn a_state_lies_beside_its_own_generation() {
        let dir = scratch("states");
        let mut saves = Saves::new("game", "build", "sim", Store::new(&dir));
        let mut save = |tick: u64| {
            let status = saves.commit("local", &json!({"tick":tick,"record":record(tick)})).unwrap();
            assert!(saves.state_file("local", &status).unwrap().write(&[tick as u8; 9]));
            saves.open("local").unwrap()
        };
        let (first, second) = (save(4), save(9));
        let saves = Saves::new("game", "build", "sim", Store::new(&dir));
        assert_eq!(saves.state("local", &first), [4; 9]);
        assert_eq!(saves.state("local", &second), [9; 9]);
        assert!(state_build("a") == state_build("a") && state_build("a") != state_build("b"));
        // It is no save, and the state of another version is never read.
        assert!(saves.others().is_empty());
        let other = Saves::new("game", "next", "newer", Store::new(&dir));
        assert!(other.state("local", &other.openable("local").unwrap()).is_empty());
        // Without room the older state goes as well, and the recording stays.
        assert!(!saves.state_file("local", &second).unwrap().write(&vec![0; STATE_LIMIT]));
        assert!(saves.state("local", &second).is_empty());
        assert_eq!(saves.open("local").unwrap()["tick"], 9);
        assert!(saves.state_file("local", &json!({"tick":9})).is_none());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn saves_of_another_version_stay_and_are_named() {
        let dir = scratch("others");
        let store = Store::new(&dir);
        let mut old = Saves::new("a/game", "first", "sim", store.clone());
        old.commit("local", &json!({"tick":9,"record":record(9)})).unwrap();
        old.commit("camp.2", &json!({"tick":30,"record":record(30)})).unwrap();
        assert!(old.others().is_empty());
        // Another game in the same folder is nobody's business.
        Saves::new("a", "x", "sim", store.clone()).commit("local", &json!({"tick":1,"record":record(1)})).unwrap();
        let mut new = Saves::new("a/game", "second", "newer", store.clone());
        assert!(new.open("local").is_none());
        let rows = json!([{"slot":"camp.2","reason":"version","tick":30,"build":"first","refused":false},{"slot":"local","reason":"version","tick":9,"build":"first","refused":false}]);
        assert_eq!(json!(new.others()), rows);
        // It is worth a try until it turns out not to fit. A later build tries again.
        let item = new.openable("local").unwrap();
        assert_eq!((&item["tick"], &item["from"]), (&json!(9), &json!("sim")));
        new.refuse("local", &item);
        assert!(new.openable("local").is_none() && new.openable("camp.2").is_some());
        assert_eq!(new.others()[1]["refused"], true);
        assert!(Saves::new("a/game", "third", "newer", store.clone()).openable("local").is_some());
        // Under the same identity too, if the engine moves bodies in another way.
        new.commit("own", &json!({"tick":3,"record":record(3).replace("sim\"", "newer\"")})).unwrap();
        let own = new.openable("own").unwrap();
        new.refuse("own", &own);
        assert!(new.openable("own").is_none() && new.open("own").is_some());
        assert_eq!(new.others()[2], json!({"slot":"own","reason":"version","tick":3,"build":"second","refused":true}));
        // The version that wrote them still opens them.
        assert_eq!(Saves::new("a/game", "first", "sim", store.clone()).open("local").unwrap()["tick"], 9);
        store.set("game.a/game.save-v1.sim.0.local", "{").unwrap();
        assert!(old.open("local").is_none());
        assert_eq!(old.others().last(), Some(&json!({"slot":"local","reason":"damaged"})));
        assert!(new.others().contains(&json!({"slot":"local","reason":"damaged"})));
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn a_recovery_continues_the_run_of_the_last_save() {
        let dir = scratch("recovery");
        let mut saves = Saves::new("game", "build", "sim", Store::new(&dir));
        let mut keep = |slot: &str, seed: u32, ticks: u64, inputs: &[u64]| {
            let inputs: Vec<_> = inputs.iter().map(|tick| json!({"tick":tick,"id":format!("action-{tick}")})).collect();
            let record = json!({"version":1,"simulation":"sim","seed":seed,"seat":0,"inputs":inputs,"ticks":ticks,"digest":ticks.to_string(),"integrity":"x"});
            saves.commit(slot, &json!({"tick":ticks,"record":record.to_string()})).unwrap();
            saves.recovery().map(|r| (r.tick(), r.continues))
        };
        assert_eq!(keep("last", 1, 50, &[]), None);
        assert_eq!(keep("recovery", 1, 90, &[3, 40]), Some((90, true)), "nothing else is there");
        assert_eq!(keep("local", 1, 30, &[3]), Some((90, true)));
        assert_eq!(keep("local", 1, 30, &[3, 20]), Some((90, false)), "it went another way before the save");
        assert_eq!(keep("local", 1, 95, &[3, 40]), Some((90, false)), "saved after it");
        assert_eq!(keep("local", 2, 30, &[3]), Some((90, false)), "another run");
        saves.recovery_seen();
        assert!(saves.recovery().is_none() && saves.open("recovery").is_some());
        // The next error leaves a new one.
        saves.keep_recovery(&json!({"tick":4,"record":record(4)}), None).unwrap();
        assert_eq!(saves.recovery().unwrap().tick(), 4);
        // Turning back is no try, however often. The game ended on the way there: it gets a second try
        // and no third.
        let turn_back = |saves: &Saves| {
            for _ in 0..3 {
                saves.recovery_left(saves.recovery_taken().unwrap());
                assert!(saves.recovery().is_some());
            }
        };
        turn_back(&saves);
        // The player had played something before, and closes the game on the way there.
        saves.recovery_left(saves.recovery_taken().unwrap());
        saves.closed(true, true);
        assert!(saves.recovery().is_some());
        saves.recovery_taken();
        assert!(saves.recovery().is_some());
        turn_back(&saves);
        saves.recovery_taken();
        assert!(saves.recovery().is_none());
        // Another error within a minute of taking it up, and one later.
        saves.keep_recovery(&json!({"tick":3603,"record":record(3603)}), Some(4)).unwrap();
        assert!(saves.recovery().is_none());
        saves.keep_recovery(&json!({"tick":3604,"record":record(3604)}), Some(4)).unwrap();
        assert_eq!(saves.recovery().unwrap().tick(), 3604);
        // A game that closes in order has shown it, if anything was played.
        saves.closed(false, false);
        assert!(saves.recovery().is_some());
        saves.closed(true, false);
        assert!(saves.recovery().is_none());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn a_journal_becomes_the_recovery_up_to_its_last_whole_line() {
        let dir = scratch("journal");
        let mut saves = Saves::new("game", "build", "sim", Store::new(&dir));
        let path = saves.journal();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let journal = crate::journal::Journal::new(path.clone(), "build");
        let line = |simulation: &str, ticks: u32, inputs: &[u32], more: &str| {
            let inputs: Vec<_> = inputs.iter().map(|tick| world::Command { action: world::Action::Input, id: format!("action-{tick}"), tick: *tick, ..Default::default() }).collect();
            let record = world::Recording { epochs: vec![], version: 1, simulation: simulation.into(), seed: 7, seat: 0, inputs, ticks, digest: String::new(), seen: String::new(), integrity: String::new() };
            format!("{{\"record\":{},\"nextId\":{ticks},\"build\":\"build\"{more}}}\n", json!(record))
        };
        let mut kept = |text: String| {
            fs::write(&path, text).unwrap();
            journal.take(&mut saves);
            assert!(!path.exists());
            let found = saves.recovery().map(|r| r.item);
            if let Some(item) = found.as_ref().filter(|item| item["tick"] == 240) {
                saves.commit("local", item).unwrap();
                saves.recovery_seen();
            }
            found
        };
        let lines = [line("sim", 60, &[3, 40], r#","camera":[{"fov":50}]"#), line("sim", 121, &[90], ""), line("sim", 180, &[150], r#","camera":[null]"#)];
        let item = kept(lines[..2].concat() + &lines[2][..90]).unwrap();
        assert_eq!((&item["tick"], &item["nextId"], &item["camera"]["fov"]), (&json!(121), &json!(121), &json!(50)));
        let record: world::Recording = serde_json::from_str(item["record"].as_str().unwrap()).unwrap();
        assert_eq!((record.ticks, record.inputs.iter().map(|c| c.tick).collect::<Vec<_>>()), (121, vec![3, 40, 90]));
        let item = kept(lines.concat()).unwrap();
        assert_eq!((&item["tick"], &item["camera"]), (&json!(180), &Value::Null));
        // Nothing usable leaves the one before.
        let later = line("sim", 300, &[], "").replace("\"build\":\"build\"", "\"build\":\"later\"");
        for text in [String::new(), "\0\0\0".into(), line("another version", 300, &[], ""), later] {
            assert_eq!(kept(text).unwrap()["tick"], 180);
        }
        // The run had taken up a recovery only seconds before.
        assert!(kept(line("sim", 200, &[], r#","resumed":180"#)).is_none());
        // The player saved in the last moment.
        assert_eq!(kept(line("sim", 240, &[3], "")).unwrap()["tick"], 240);
        assert!(kept(line("sim", 240, &[3], "")).is_none());
        assert_eq!(kept(line("sim", 241, &[3], "")).unwrap()["tick"], 241);
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn keys_become_plain_file_names() {
        let dir = scratch("store");
        let store = Store::new(&dir);
        store.set("game.a/b.cursor-v1", "captured").unwrap();
        assert_eq!(store.get("game.a/b.cursor-v1").as_deref(), Some("captured"));
        assert!(dir.join("storage/game.a%2Fb.cursor-v1.json").is_file());
        store.remove("game.a/b.cursor-v1");
        assert!(store.get("game.a/b.cursor-v1").is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
