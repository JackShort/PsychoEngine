//! What was played, on disk while the game runs. A panic, a fault in native code, a forced end or
//! a power cut leaves nobody to ask for the state. The next start makes the recovery save from this.
//!
//! Each line has a stretch of the recording. The thread of the saves writes them, and the file goes
//! when the game ends in order.
use crate::{saving::Saving, storage::Saves};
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
}
impl Journal {
    pub fn new(path: PathBuf, build: &str) -> Self {
        Self { path, build: build.into(), fresh: true, tick: 0, camera: Value::Null, due: Instant::now() }
    }
    /// Another run has begun, or this one goes on from an earlier tick.
    pub fn restart(&mut self) {
        (self.fresh, self.tick) = (true, 0);
        self.due = Instant::now();
    }
    /// The run needs no recovery: it is over, or a save has all of it.
    pub fn end(&mut self, saving: &Saving) {
        self.restart();
        saving.forget(self.path.clone());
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
        // A recording of another version of the game is of no use. With a full disk it may be of use next time.
        if status.is_none_or(|s| s.map_or(true, |s| s["mode"] == "persistent")) {
            let _ = fs::remove_file(path);
        }
    }
}
