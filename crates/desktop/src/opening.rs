//! A save that opens on a thread of its own. Without a state of this build it opens by a replay, which
//! can take a minute, and the window goes on meanwhile. The game that is there stands still. It is
//! replaced only by the finished run, so whoever turns back has lost nothing.
use crate::bundle::Res;
use render::{Game, open_run};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    mpsc::{Receiver, RecvTimeoutError, sync_channel},
};
use std::time::Duration;
use world::{Resting, Run};

#[derive(Default)]
struct Way {
    tick: AtomicU32,
    ticks: AtomicU32,
    left: AtomicBool,
}
/// Who drops it turns back. The thread ends after the tick that it is in, and nobody waits for it.
pub struct Opening {
    way: Arc<Way>,
    run: Receiver<Res<Option<Run<Resting>>>>,
}
impl Opening {
    /// `state` gives the state kept beside `record`, or nothing, and the build that kept it.
    pub fn begin(game: &Game, record: String, state: impl FnOnce() -> (Vec<u8>, String) + Send + 'static) -> Res<Self> {
        let blank = game.blank_run()?;
        let way = Arc::new(Way::default());
        let (done, run) = sync_channel(1);
        let far = way.clone();
        let work = move || {
            let (state, build) = state();
            let run = open_run(blank, &record, &state, &build, |tick, ticks| {
                far.tick.store(tick, Relaxed);
                far.ticks.store(ticks, Relaxed);
                far.left.load(Relaxed)
            });
            let _ = done.send(run);
        };
        // Scripts run on it, as deep as on the main thread.
        std::thread::Builder::new().name("opening a save".into()).stack_size(16 << 20).spawn(work).map_err(|e| e.to_string())?;
        Ok(Self { way, run })
    }
    /// How many ticks are done, and of how many. Both are 0 until the save is read.
    pub fn progress(&self) -> [u32; 2] {
        [self.way.tick.load(Relaxed), self.way.ticks.load(Relaxed)]
    }
    /// The run or why there is none, once that is known. Waits up to `wait` for it.
    pub fn result(&self, wait: Duration) -> Option<Res<Run<Resting>>> {
        match self.run.recv_timeout(wait) {
            Ok(run) => Some(run.and_then(|run| run.ok_or_else(|| "The save was left".into()))),
            Err(RecvTimeoutError::Timeout) => None,
            // The released player ends on a panic. A test goes on.
            Err(RecvTimeoutError::Disconnected) => Some(Err("The save could not be opened".into())),
        }
    }
}
impl Drop for Opening {
    fn drop(&mut self) {
        self.way.left.store(true, Relaxed);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Instant;

    pub(crate) const LONG: Duration = Duration::from_secs(120);
    /// `work` is how many turns a loop takes in each tick.
    pub(crate) fn game(work: u32) -> Game {
        let source = "return {step(f){let n=0;for(let i=0;i<WORK;i++)n+=i%7;return {state:{x:(f.state.x||0)+(f.input.moveX||0)+n}}}}".replace("WORK", &work.to_string());
        let mut entities = vec![json!({"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,4,12]},"Camera":{"target":[0,0,0],"fov":45}}})];
        entities.extend((0..6).map(|i| {
            json!({"id":format!("b{i}"),"name":"Box","components":{"Transform":{"translation":[(i % 3) as f64 * 0.9, 0.6 + (i / 3) as f64 * 1.05, 0]},
                "Body":{"kind":"dynamic","mass":2,"shape":{"type":"box","halfExtents":[0.5,0.5,0.5]}},"Driver":{}}})
        }));
        let project = json!({
            "game":{"schema":1,"id":"opening","name":"Opening","scene":"main","seed":3,"tickLimit":100000,"rules":"main","terrain":{},"environment":{"vegetation":0.0},"play":{"controls":{"move":true}}},
            "scene":{"schema":1,"scene":"main","entities":entities},"scripts":{"main":source}});
        Game::new(&project.to_string(), &world::cook_rules(source.as_str()).unwrap()).unwrap()
    }
    pub(crate) fn play(game: &mut Game, ticks: u32) {
        for _ in 0..ticks {
            if game.tick().is_multiple_of(9) {
                game.controls(&json!({"moveX":f64::from(game.tick() % 5) / 5.}).to_string()).unwrap();
            }
            game.advance(1).unwrap();
        }
    }
    fn whole(game: &Game) -> [String; 4] {
        [game.save(), game.digest(), game.events(0), game.hud()]
    }
    fn nothing() -> (Vec<u8>, String) {
        Default::default()
    }

    #[test]
    fn a_save_opens_beside_the_game_and_is_the_same_run() {
        let mut old = game(10);
        play(&mut old, 200);
        let mut here = game(10);
        play(&mut here, 40);
        let before = whole(&here);
        let kept = old.keep().unwrap().state("build");
        // By its replay, and at once by the state that this build kept.
        for state in [vec![], kept] {
            let mut want = here.navigation_copy().unwrap();
            want.open_save(&old.save(), &state, "build").unwrap();
            let opening = Opening::begin(&here, old.save(), move || (state, "build".into())).unwrap();
            let run = opening.result(LONG).unwrap().unwrap();
            assert_eq!(whole(&here), before, "the game stays as it is until it takes the run");
            assert_eq!(opening.progress()[1], 200);
            let mut got = here.navigation_copy().unwrap();
            got.take_run(run.wake().unwrap()).unwrap();
            for _ in 0..3 {
                assert_eq!(whole(&got), whole(&want));
                [&mut got, &mut want].into_iter().for_each(|game| play(game, 30));
            }
        }
    }
    #[test]
    fn a_save_that_does_not_fit_says_why() {
        let mut old = game(10);
        play(&mut old, 30);
        let here = game(11);
        let why = |record: String| Opening::begin(&here, record, nothing).unwrap().result(LONG).unwrap().map(drop).unwrap_err();
        assert!(why(old.save()).starts_with(world::OTHER_VERSION));
        assert!(why("{".into()).starts_with(world::OTHER_VERSION));
        assert_eq!(why(old.save().replace("\"seed\":3", "\"seed\":4")), "damaged_recording");
        let opening = Opening::begin(&here, old.save(), || panic!("on purpose")).unwrap();
        assert!(opening.result(LONG).unwrap().is_err(), "nobody waits for a thread that is gone");
    }
    #[test]
    fn turning_back_takes_no_time_in_the_middle_of_a_long_tick() {
        let mut old = game(20_000);
        play(&mut old, 60);
        let (record, here) = (old.save(), game(20_000));
        let before = whole(&here);
        let begin = || Opening::begin(&here, record.clone(), nothing).unwrap();
        let (one, two) = (begin(), begin());
        while two.progress()[0] < 3 {
            assert!(two.result(Duration::from_millis(1)).is_none());
        }
        let way = one.way.clone();
        let start = Instant::now();
        drop(one);
        let took = start.elapsed();
        assert!(took < Duration::from_millis(100), "{took:?}");
        while Arc::strong_count(&way) > 1 {
            assert!(start.elapsed() < LONG);
            std::thread::yield_now();
        }
        assert!(way.tick.load(Relaxed) < 60, "its thread ends before the save does");
        // The other one goes on, and the game never noticed either.
        assert!(two.result(LONG).unwrap().is_ok());
        assert_eq!(whole(&here), before);
    }
}
