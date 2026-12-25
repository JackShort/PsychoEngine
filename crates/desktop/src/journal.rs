//! What was played, on disk while the game runs. A panic, a fault in native code, a forced end or
//! a power cut leaves nobody to ask for the state. The next start makes the recovery save from this.
//!
//! Each line has a stretch of the recording. The thread of the saves writes them, and the file goes
//! when the game ends in order.
//!
//! Beside it lies one state of the run, not older than a minute, so that the recovery opens without
//! a replay of all that was played. Without one that fits, the inputs alone still do.
use crate::{
    saving::Saving,
    storage::{Saves, StateFile, state_build},
};
use render::Game;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

/// The most that an end without a word can cost.
const EVERY: Duration = Duration::from_secs(1);
/// How long a state is good for. Playing a minute again takes a second or two.
const STATE: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    record: world::Recording,
    next_id: u64,
    /// In the first line, who wrote it. Another build may move bodies in another way.
    #[serde(default)]
    build: Option<String>,
    /// Where it changed, in a list, because null is the game's own.
    #[serde(default)]
    camera: Option<Value>,
    /// In the first line, the tick at which the run took up a recovery save.
    #[serde(default)]
    resumed: Option<u64>,
}

pub struct Journal {
    path: PathBuf,
    build: String,
    /// The run has no line in it yet.
    fresh: bool,
    /// The last tick in it.
    tick: u32,
    camera: Value,
    due: Instant,
    state_due: Instant,
}
impl Journal {
    pub fn new(path: PathBuf, build: &str) -> Self {
        Self { path, build: build.into(), fresh: true, tick: 0, camera: Value::Null, due: Instant::now(), state_due: Instant::now() }
    }
    /// Another run has begun, or this one goes on from an earlier tick.
    pub fn restart(&mut self) {
        (self.fresh, self.tick) = (true, 0);
        // The run may have a long way behind it, so its first state does not wait either.
        (self.due, self.state_due) = (Instant::now(), Instant::now());
    }
    /// The run needs no recovery: it is over, or a save has all of it. `save` is where the state of
    /// that one goes, if it came without.
    pub fn end(&mut self, saving: &Saving, save: Option<StateFile>) {
        self.restart();
        saving.forget(self.path.clone(), save);
    }
    /// Add what was played since the last line, once a second or `now`.
    pub fn keep(&mut self, saving: &Saving, game: &Game, next_id: u64, camera: Option<&Value>, resumed: Option<u64>, now: bool) {
        let tick = game.tick();
        if tick < self.tick {
            self.restart();
        }
        if tick == self.tick || !now && Instant::now() < self.due {
            return;
        }
        self.due = Instant::now() + EVERY;
        let first = std::mem::take(&mut self.fresh);
        let mut line = format!(r#"{{"record":{},"nextId":{next_id}"#, game.stretch(self.tick));
        let camera = camera.unwrap_or(&Value::Null);
        if first || *camera != self.camera {
            line += &format!(r#","camera":{}"#, json!([camera]));
            self.camera = camera.clone();
        }
        if first {
            line += &format!(r#","build":{}"#, json!(self.build));
        }
        if let Some(from) = resumed.filter(|_| first) {
            line += &format!(r#","resumed":{from}"#);
        }
        self.tick = tick;
        saving.note(first.then(|| self.path.clone()), line + "}\n");
        self.keep_state(saving, game);
    }
    /// Take the state once in a while. A large one takes longer, and then the next one waits
    /// longer: a minute for each millisecond.
    fn keep_state(&mut self, saving: &Saving, game: &Game) {
        let start = Instant::now();
        if start < self.state_due {
            return;
        }
        let kept = game.keep_state();
        let end = Instant::now();
        self.state_due = end + STATE.mul_f64((end - start).as_secs_f64() * 1000.).max(STATE);
        if let Ok(kept) = kept {
            let build = self.build.clone();
            saving.keep(self.path.clone(), Box::new(move || kept.state(&state_build(&build))));
        }
    }
    /// Turn what a game left that ended without a word into the recovery save.
    pub fn take(&self, saves: &mut Saves) {
        let path = &self.path;
        if fs::metadata(path).map_or(0, |m| m.len()) >= crate::storage::LIMIT as u64 {
            let _ = fs::remove_file(path);
        }
        let Ok(bytes) = fs::read(path) else { return };
        let (mut next_id, mut camera, mut resumed) = (1, Value::Null, None);
        // The last line may be cut off.
        let mut lines = bytes.split(|b| *b == b'\n').map_while(|line| serde_json::from_slice::<Line>(line).ok()).peekable();
        let own = lines.peek().is_some_and(|line| line.build.as_ref() == Some(&self.build));
        let records = lines.filter(|_| own).map(|line| {
            next_id = line.next_id;
            resumed = resumed.or(line.resumed);
            if let Some(mut changed) = line.camera {
                camera = changed[0].take();
            }
            line.record
        });
        let kept = world::Recording::joined(records).filter(|r| r.ticks > 0);
        let data = kept.map(|r| json!({"tick":r.ticks,"record":serde_json::to_string(&r).unwrap_or_default(),"camera":camera,"nextId":next_id}));
        let status = data.filter(|run| !saves.covers(run)).map(|run| saves.keep_recovery(&run, resumed));
        let state = StateFile::beside(path);
        if let Some(save) = status.as_ref().and_then(|s| saves.state_file("recovery", s.as_ref().ok()?)) {
            state.go(&save);
        }
        // A recording of another version of the game is of no use. With a full disk it may be of use next time.
        if status.is_none_or(|s| s.map_or(true, |s| s["mode"] == "persistent")) {
            let _ = fs::remove_file(path);
            state.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opening::{
        Opening,
        tests::{LONG, game, play},
    };
    use crate::storage::Store;

    /// The recovery that the next start finds, and the first tick that opening it does not play.
    fn next_start(dir: &std::path::Path, build: &str) -> Option<(Game, Value, u32)> {
        let mut saves = Saves::new("game", build, &simulation(), Store::new(dir));
        let path = saves.journal();
        Journal::new(path.clone(), build).take(&mut saves);
        assert!(!path.exists() && !path.with_extension("state").exists());
        let item = saves.recovery()?.item;
        let state = saves.state("recovery", &item);
        let mut run = game(5);
        let build = state_build(build);
        let record = item["record"].as_str().unwrap().to_string();
        let from = run.begin_save(&record, &state, &build).map_err(|_| ()).unwrap().tick();
        let opening = Opening::begin(&run, record, move || (state, build)).unwrap();
        run.take_run(opening.result(LONG).unwrap().unwrap().wake().unwrap()).unwrap();
        Some((run, item, from))
    }
    fn simulation() -> String {
        serde_json::from_str::<Value>(&game(5).save()).unwrap()["simulation"].as_str().unwrap().into()
    }

    #[test]
    fn the_recovery_begins_at_the_last_state_of_the_journal() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-journal-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let saves = || Saves::new("game", "build", &simulation(), Store::new(&dir));
        let path = saves().journal();
        let state = path.with_extension("state");
        // Play on, and keep the state after `ticks` more of them if it is due.
        let on = |saving: &Saving, journal: &mut Journal, game: &mut Game, ticks: u32, due: bool| {
            play(game, ticks);
            if due {
                journal.state_due = Instant::now();
            }
            journal.keep(saving, game, 1, None, None, true);
        };
        let played = || {
            let (saving, mut journal, mut run) = (Saving::new(saves()), Journal::new(path.clone(), "build"), game(5));
            on(&saving, &mut journal, &mut run, 40, false);
            on(&saving, &mut journal, &mut run, 60, false);
            saving.settle();
            let first = fs::read(&state).unwrap();
            on(&saving, &mut journal, &mut run, 50, true);
            on(&saving, &mut journal, &mut run, 70, false);
            saving.settle();
            assert!(fs::read(&state).unwrap() != first, "it took the place of the one before");
            (saving, journal, run)
        };
        let same = |got: &mut Game, want: &mut Game| {
            for _ in 0..3 {
                assert_eq!([got.save(), got.digest(), got.events(0)], [want.save(), want.digest(), want.events(0)]);
                [&mut *got, &mut *want].into_iter().for_each(|game| play(game, 30));
            }
        };
        // The program is gone without a word.
        let mut run = played().2;
        let (mut again, item, from) = next_start(&dir, "build").unwrap();
        assert_eq!((from, &item["tick"]), (150, &json!(220)));
        same(&mut again, &mut run);
        // Without the state, or with a damaged one, the inputs are enough.
        for harm in [None, Some(20)] {
            let mut run = played().2;
            match harm {
                None => fs::remove_file(&state).unwrap(),
                Some(at) => {
                    let mut bytes = fs::read(&state).unwrap();
                    bytes[at] ^= 1;
                    fs::write(&state, bytes).unwrap();
                }
            }
            let (mut again, _, from) = next_start(&dir, "build").unwrap();
            assert_eq!(from, 0);
            same(&mut again, &mut run);
        }
        // An error leaves time to save the inputs. The state is the one that is there.
        let (saving, mut journal, mut run) = played();
        play(&mut run, 9);
        let mut saves = saving.saves();
        let status = saves.keep_recovery(&json!({"tick":run.tick(),"record":run.save()}), None).unwrap();
        let file = saves.state_file("recovery", &status);
        drop(saves);
        journal.end(&saving, file);
        saving.settle();
        let (mut again, item, from) = next_start(&dir, "build").unwrap();
        assert_eq!((from, &item["tick"]), (150, &json!(229)));
        same(&mut again, &mut run);
        // Another run begins, and a run that ends in order leaves nothing.
        let (saving, mut journal, _) = played();
        let mut other = game(5);
        journal.restart();
        journal.state_due = Instant::now() + STATE;
        play(&mut other, 30);
        journal.keep(&saving, &other, 1, None, None, true);
        saving.settle();
        assert!(path.exists() && !state.exists(), "the state of the last run went with its journal");
        on(&saving, &mut journal, &mut other, 30, true);
        saving.settle();
        assert!(state.exists());
        journal.end(&saving, None);
        saving.settle();
        assert!(!path.exists() && !state.exists());
        // Another build of the game takes neither.
        drop(played());
        let mut later = Saves::new("game", "later", &simulation(), Store::new(&dir));
        Journal::new(path.clone(), "later").take(&mut later);
        assert_eq!(later.recovery().unwrap().tick(), 229, "that is the one from before");
        assert!(!path.exists() && !state.exists());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn a_state_that_takes_long_comes_seldom() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-journal-seldom-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let saving = Saving::new(Saves::new("game", "build", "sim", Store::new(&dir)));
        let (mut journal, mut run) = (Journal::new(dir.join("a.journal.jsonl"), "build"), game(5));
        play(&mut run, 10);
        let start = Instant::now();
        journal.keep(&saving, &run, 1, None, None, true);
        let took = start.elapsed();
        let wait = journal.state_due - start;
        assert!(wait >= STATE && wait <= STATE + took + STATE.mul_f64(took.as_secs_f64() * 1000.), "{wait:?} after {took:?}");
        saving.settle();
        let _ = fs::remove_dir_all(dir);
    }
}
