//! A save on its way to being a run. Without the state that this build kept beside it, a save opens
//! by its replay, which can take a minute. So the replay goes on in parts, between two pictures or on
//! a thread of its own, and the run that is there stays as it is until the new one stands.
use super::*;

pub struct Replay<R = Rules> {
    run: Run<R>,
    recording: Recording,
    /// Only the version that wrote it takes it. See `Run::restore_across`.
    own: bool,
    spared: bool,
    /// It began at a state from the way there. If that leads nowhere, it begins again without it.
    ahead: bool,
}
fn other(e: String) -> String {
    format!("{OTHER_VERSION}: {e}")
}
impl Run {
    /// Begin to open a save of any version of this game. `kept` is the state that `build` kept
    /// beside it, or nothing. One of its last tick spares the replay, and an earlier one all of it
    /// up to there. Which saves open, see `Run::restore_across`.
    pub fn replay(&self, r: &Recording, kept: &[u8], build: &str) -> Result<Replay> {
        if let Some(run) = self.unpacked(r, kept, build) {
            let ahead = run.state.tick < r.ticks;
            return Ok(Replay { run, own: self.own(r), recording: r.as_written().into_owned(), spared: !ahead, ahead });
        }
        let mut r = r.as_written().into_owned();
        if !r.intact() {
            return Err("damaged_recording".into());
        }
        let own = self.own(&r);
        let run = if own {
            match self.before_epochs(&r).map_err(other)? {
                Some(previous) => previous.loaded(&r),
                None => self.loaded(&r),
            }
        } else {
            r.simulation.clone_from(&self.simulation);
            self.loaded(&r)
        };
        Ok(Replay { run: run.map_err(other)?, recording: r, own, spared: false, ahead: false })
    }
    fn own(&self, r: &Recording) -> bool {
        r.digest.is_empty() || !r.epochs.is_empty() || !self.transitions.is_empty()
    }
}
impl Replay {
    /// Play on until the end or until `stop` says so, which is asked after each tick. Returns
    /// whether it is at the end.
    pub fn advance(&mut self, mut stop: impl FnMut() -> bool) -> Result<bool> {
        let end = self.recording.ticks.min(self.run.state.limit);
        loop {
            let run = &mut self.run;
            let mut went = Ok(());
            while run.state.tick < end && run.state.result.is_none() {
                went = run.step().map_err(other);
                if went.is_err() || stop() {
                    break;
                }
            }
            let there = run.state.tick >= end || run.state.result.is_some();
            if !self.ahead || went.is_ok() && !there || there && self.fits().is_ok() {
                return went.map(|()| there);
            }
            (self.run, self.ahead) = (self.run.loaded(&self.recording).map_err(other)?, false);
        }
    }
    /// The run, if it is the one that was saved. Before the end it never is.
    pub fn finish(self) -> Result<Run> {
        if self.spared {
            return Ok(self.run);
        }
        self.fits()?;
        Ok(Run { exchange: Default::default(), ..self.run })
    }
    /// Whether the run at its end is the one that was saved.
    fn fits(&self) -> Result<()> {
        let (run, r) = (&self.run, &self.recording);
        run.state.invariant().map_err(other)?;
        if self.own {
            return if run.recorded(r) { Ok(()) } else { Err(other("recording_mismatch".into())) };
        }
        let now = run.recording();
        let equal = now.digest == r.digest || (!r.seen.is_empty() && now.seen == r.seen);
        if now.ticks != r.ticks || !equal || now.inputs != r.inputs || now.seat != r.seat {
            return Err(other("the same inputs lead to another state here".into()));
        }
        Ok(())
    }
}
impl<R> Replay<R> {
    /// The run as far as it is.
    pub fn run(&self) -> &Run<R> {
        &self.run
    }
    /// How far it is, and how many ticks there are.
    pub fn progress(&self) -> [u32; 2] {
        [self.run.state.tick, self.recording.ticks]
    }
    /// Whether the kept state spared the replay.
    pub fn spared(&self) -> bool {
        self.spared
    }
}
impl Run {
    /// Leave the VM behind, to go to another thread.
    pub fn rest(self) -> Run<Resting> {
        let Ok(run) = self.change(|rules| Ok::<_, std::convert::Infallible>(rules.rest()));
        run
    }
}
impl Run<Resting> {
    pub fn wake(self) -> Result<Run> {
        self.change(Resting::wake)
    }
}
impl<R> Run<R> {
    #[rustfmt::skip]
    fn change<S, E>(self, f: impl FnOnce(R) -> std::result::Result<S, E>) -> std::result::Result<Run<S>, E> {
        let Run { loading, edits, transitions, applied, parted, native_plugins, state, nav, simulation, opening, template, initial, inputs,
            events, receipts, rules, code, keys, cache, temp, horizon, paused_error, exchange, taken } = self;
        Ok(Run { loading, edits, transitions, applied, parted, native_plugins, state, nav, simulation, opening, template, initial, inputs,
            events, receipts, rules: f(rules)?, code, keys, cache, temp, horizon, paused_error, exchange, taken })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parallel::with_threads;

    /// Boxes with behaviors, a pool, timers and chance. The script makes it cost more or do another thing.
    fn game(more: &str) -> Run {
        with_cache(more, None)
    }
    fn with_cache(more: &str, cache: Option<bool>) -> Run {
        let entities: Vec<Value> = (0..14)
            .map(|i| {
                json!({"id":format!("b{i}"),"name":"B","components":{
                "Transform":{"translation":[(i % 6) as f64 * 0.9, 0.6 + (i / 6) as f64 * 1.05, (i % 5) as f64 * 0.2]},
                "Body":{"kind":"dynamic","shape":{"type":"box","halfExtents":[0.5,0.5,0.5]},"mass":4},
                "Driver":{"bindings":{"m":{"module":"m"}}}}})
            })
            .chain([json!({"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,12]},"Camera":{"target":[0,0,0],"fov":45}}})])
            .collect();
        let mut p: Project = serde_json::from_value(json!({
            "game":{"schema":1,"id":"replay","name":"replay","cacheSeeks":cache,"scene":"main","seed":1,"tickLimit":100000,"rules":"game","terrain":{},"environment":{"vegetation":0.0},
                "play":{"controls":{"move":true},"sdk":{"version":1,"behaviors":{"m":{"script":"m","read":["Transform"],"write":["Transform","Body"],
                    "state":{"type":"object","properties":{"n":{"type":"integer","default":0}}}}}}}},
            "scene":{"schema":1,"scene":"main","entities":entities}}))
        .unwrap();
        let script = "return {step(f){MORE;f.state.x=(f.state.x||0)+(f.input.moveX||0);return {events:f.tick%50===0?[{kind:'bell'}]:[]}}}";
        p.scripts.insert("game".into(), script.replace("MORE", more));
        let one = "return {onStart(c){c.schedule('t',7,null,13)},onTimer(c){c.state.n++;if(c.draw()>0.7)c.change(c.me,{velocity:[c.draw()*3-1.5,4,0]})}}";
        p.scripts.insert("m".into(), one.into());
        let code = cook_rules(&crate::sdk::link(&p, &p.scripts["game"]).unwrap()).unwrap();
        Run::new(&p, &code, 9, 0).unwrap()
    }
    fn play(run: &mut Run, ticks: u32) {
        for _ in 0..ticks {
            if run.state.tick.is_multiple_of(11) {
                run.control(json!({"moveX":(run.state.tick % 9) as f64 / 9.})).unwrap();
            }
            run.advance(1).unwrap();
        }
    }
    /// All that a player or a tool finds in a run.
    fn whole(run: &Run) -> (Vec<u8>, Value, Recording, [u32; 3]) {
        (run.saved().unwrap(), json!([run.events, run.receipts]), run.recording(), [60, 120, 126].map(|t| run.nearest(t)))
    }

    #[test]
    fn live_cache_is_optional_without_changing_the_tape_or_save() {
        let mut cached = game("");
        let mut live = with_cache("", Some(false));
        assert_eq!(live.simulation, cached.simulation);
        assert_eq!(serde_json::to_value(&live.template.game).unwrap()["cacheSeeks"], false);
        assert!(serde_json::to_value(&cached.template.game).unwrap().get("cacheSeeks").is_none());
        play(&mut cached, 375);
        play(&mut live, 375);
        let tape = cached.recording();
        assert_eq!(tape, live.recording());
        let saved = cached.saved().unwrap();
        assert_eq!(live.saved().unwrap(), saved);
        assert_eq!(cached.nearest(350), 240);
        assert_eq!(live.nearest(350), 0);
        assert!(live.cache.is_empty());
        for tick in [252, 129, 4, 375] {
            assert_eq!(live.seek(tick).unwrap(), tick);
            cached.seek(tick).unwrap();
            assert_eq!(live.saved().unwrap(), cached.saved().unwrap());
            assert_eq!(live.recording(), cached.recording());
            assert_eq!(json!(live.events), json!(cached.events));
        }
        assert_eq!(live.recording(), tape);
        let mut replayed = with_cache("", Some(false));
        replayed.restore(&tape).unwrap();
        assert_eq!(replayed.saved().unwrap(), saved);
        assert!(replayed.cache.is_empty());

        // A restored save is a different kind of checkpoint. It remains useful even if
        // the player will never retain another state for seeking.
        let mut loaded = with_cache("", Some(false));
        loaded.restore_from(&tape, &saved, cached.events.clone(), cached.receipts.clone()).unwrap();
        play(&mut loaded, 245);
        play(&mut cached, 245);
        assert_eq!(loaded.recording(), cached.recording());
        assert_eq!(loaded.cache.len(), 1);
        assert_eq!(loaded.nearest(610), 375);
        loaded.seek(375).unwrap();
        cached.seek(375).unwrap();
        // Both recordings include future inputs. The journal stops at the current tick.
        assert_eq!(loaded.recording(), cached.recording());
        assert_eq!(loaded.stretch(0).inputs, tape.inputs);
        assert_eq!(loaded.saved().unwrap(), saved);
        loaded.seek(110).unwrap();
        cached.seek(110).unwrap();
        assert_eq!(loaded.saved().unwrap(), cached.saved().unwrap());
    }
    #[test]
    fn a_long_run_goes_back_to_any_tick_from_few_snapshots() {
        let mut run = game("");
        play(&mut run, 3_200);
        let kept: Vec<u32> = run.cache.iter().map(|s| s.state.tick).collect();
        // The last four lie as close together as in a short run.
        assert_eq!(kept, [vec![120], (1..=11).map(|i| i * 240).collect(), vec![2_760, 2_880, 3_000, 3_120]].concat());
        assert_eq!([100, 200, 700, 3_100].map(|t| run.nearest(t)), [0, 120, 480, 3_000]);
        let mut fresh = game("");
        play(&mut fresh, 1_130);
        run.seek(1_130).unwrap();
        assert_eq!(run.saved().unwrap(), fresh.saved().unwrap());
        // From there on it keeps them close together again.
        play(&mut run, 200);
        assert_eq!(run.nearest(1_329), 1_320);
    }
    #[test]
    fn a_replay_in_parts_ends_as_the_same_run() {
        fn moves<T: Send>(v: T) -> T {
            v
        }
        let mut old = game("");
        play(&mut old, 130);
        let mut journal = old.stretch(0);
        journal.seal();
        // One of this version, one of another, and one without a digest.
        for (kind, now, r) in [("own", "", old.recording()), ("other version", "1", old.recording()), ("journal", "", journal)] {
            let new = game(now);
            for threads in if kind == "own" { vec![1, 3, 16] } else { vec![3] } {
                with_threads(threads, || {
                    let mut at_once = new.fork_empty().unwrap();
                    at_once.restore_across(&r).unwrap();
                    let mut here = new.fork_empty().unwrap();
                    play(&mut here, 30);
                    let before = whole(&here);
                    let mut replay = here.replay(&r, &[], "").unwrap();
                    let mut stops = 0;
                    while !replay.advance(|| true).unwrap() {
                        stops += 1;
                        assert_eq!(replay.progress(), [stops, 130]);
                    }
                    let mut parts = replay.finish().unwrap();
                    let blank = moves(here.blank().unwrap());
                    let there = std::thread::scope(|s| {
                        s.spawn(|| {
                            with_threads(threads, || {
                                let mut replay = blank.wake().unwrap().replay(&r, &[], "").unwrap();
                                assert!(replay.advance(|| false).unwrap() && !replay.spared());
                                moves(replay.finish().unwrap().rest())
                            })
                        })
                        .join()
                        .unwrap()
                    });
                    let mut there = there.wake().unwrap();
                    assert!(whole(&here) == before, "{kind}: the run that is there has changed");
                    for tick in (0..60).step_by(12) {
                        let want = whole(&at_once);
                        assert!(whole(&parts) == want && whole(&there) == want, "{kind}, {threads} threads, {tick} ticks later");
                        for run in [&mut at_once, &mut parts, &mut there] {
                            play(run, 12);
                        }
                    }
                    for run in [&mut at_once, &mut parts, &mut there] {
                        run.seek(70).unwrap();
                        run.seek(190).unwrap();
                    }
                    assert!(whole(&parts) == whole(&at_once) && whole(&there) == whole(&at_once), "{kind} after a seek");
                });
            }
        }
    }
    #[test]
    fn a_replay_that_does_not_fit_changes_nothing() {
        let mut old = game("");
        play(&mut old, 90);
        let r = old.recording();
        for (more, after) in [("if(f.tick===40)throw new Error('here')", 39), ("f.state.y=1", 90)] {
            let run = game(more);
            let before = whole(&run);
            let mut replay = run.replay(&r, &[], "").unwrap();
            let end = replay.advance(|| false);
            assert_eq!(replay.progress(), [after, 90], "{more}");
            let e = end.and_then(|_| replay.finish().map(drop)).unwrap_err();
            assert!(e.starts_with(OTHER_VERSION), "{e}");
            assert!(whole(&run) == before);
        }
        let run = game("");
        let mut early = run.replay(&r, &[], "").unwrap();
        assert!(!early.advance(|| true).unwrap());
        assert!(early.finish().is_err(), "before the end it is another run");
        let mut damaged = r;
        damaged.seed += 1;
        assert_eq!(run.replay(&damaged, &[], "").map(drop), Err("damaged_recording".into()));
    }
}
