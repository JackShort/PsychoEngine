//! The state of a run at a tick of its recording, kept beside it. One of the last tick opens a save
//! at once, and an earlier one spares the replay up to there. It is a shortcut and never a source
//! of truth: only the build that wrote it uses it, only for a run that it belongs to, and anything
//! wrong with it costs the replay.
//!
//! The bytes are `MAGIC`, a BLAKE3 digest, the tick as four bytes and a zlib stream. The stream
//! holds the length of what `Run::saved` gives as four bytes, that, and the events of the run as
//! JSON. A player needs those to go on with music that started long ago. Receipts are left out.
//! The digest covers the stream, the tick, the build, and what was played up to the tick. So
//! nothing is unpacked that this build did not write for this run.
use super::*;
use miniz_oxide::{deflate::compress_to_vec_zlib, inflate::decompress_to_vec_zlib_with_limit};

const MAGIC: &[u8; 4] = b"PEK2";
const SEAL: usize = MAGIC.len() + 32;
const HEAD: usize = SEAL + 4;
/// Bytes of a state for the scripts and events of a game, for each entity, and at most.
const BASE: usize = 32 << 20;
const ROW: usize = 16 << 10;
const MOST: usize = 512 << 20;

/// A recording and the state at its end, taken at one tick.
pub struct Kept {
    /// As JSON, like `Run::recording_text`. `Run::keep_state` leaves it empty.
    pub recording: String,
    pub tick: u32,
    /// `Recording::played`.
    played: blake3::Hash,
    state: Vec<u8>,
    events: Vec<u8>,
    room: usize,
}
impl Kept {
    /// Pack the state. This is the slow part, and it needs the run no longer. One that is too
    /// large to be opened again gives nothing.
    pub fn pack(&self, build: &str) -> Vec<u8> {
        if self.raw_bytes() + 4 > self.room {
            return vec![];
        }
        let size = u32::try_from(self.state.len()).unwrap_or(u32::MAX).to_le_bytes();
        let body = compress_to_vec_zlib(&[&size[..], &self.state, &self.events].concat(), 1);
        let mut out = MAGIC.to_vec();
        out.extend(seal(build, &self.played, self.tick, &body).as_bytes());
        out.extend(self.tick.to_le_bytes());
        out.extend(body);
        out
    }
    pub fn raw_bytes(&self) -> usize {
        self.state.len() + self.events.len()
    }
}
fn seal(build: &str, played: &blake3::Hash, tick: u32, body: &[u8]) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    hash.update(&(build.len() as u64).to_le_bytes()).update(build.as_bytes());
    hash.update(played.as_bytes()).update(&tick.to_le_bytes()).update(body).finalize()
}
/// Anybody can compute the seal, so it proves no more than that the bytes are whole. What
/// they say is up to the digest of the recording here and to the checks of `Run::resume`.
fn unpack(kept: &[u8], build: &str, r: &Recording, room: usize) -> Option<(u32, Vec<u8>, Vec<Event>)> {
    let (head, body) = kept.split_at_checked(HEAD)?;
    let tick = u32::from_le_bytes(head[SEAL..].try_into().ok()?);
    if &head[..MAGIC.len()] != MAGIC || tick > r.ticks || seal(build, &r.played(tick), tick, body).as_bytes() != &head[MAGIC.len()..SEAL] {
        return None;
    }
    let body = decompress_to_vec_zlib_with_limit(body, room).ok()?;
    let (size, body) = body.split_first_chunk::<4>()?;
    let (state, events) = body.split_at_checked(u32::from_le_bytes(*size) as usize)?;
    // Nothing of a state is read that does not lead to the digest of the recording. An earlier one
    // has that checked at the end. What a journal kept has no digest.
    let cut = state.iter().position(|b| *b == b'\n')?;
    if tick == r.ticks && !r.digest.is_empty() && crate::digest(&state[..cut]) != r.digest {
        return None;
    }
    let events: Vec<Event> = serde_json::from_slice(events).ok()?;
    let ordered = events.is_sorted_by_key(|e| e.tick) && events.last().is_none_or(|e| e.tick <= tick);
    ordered.then(|| (tick, state.to_vec(), events))
}
impl Run {
    /// The most bytes that a state of this project may unpack to. It follows from the project
    /// and never from the file.
    fn room(&self) -> usize {
        let budget = self.template.budgets().world.entities;
        let rows = if budget < crate::budgets::UNLIMITED_COUNT { budget } else { self.template.scene.entities.len() };
        rows.saturating_mul(ROW).saturating_add(BASE).min(MOST)
    }
    /// What a save needs. It writes the state out once, for the digest and for `Kept::pack`.
    pub fn keep(&self) -> Result<Kept> {
        let state = self.saved()?;
        let cut = state.iter().position(|b| *b == b'\n').unwrap_or(state.len());
        let recording = self.text(crate::digest(&state[..cut]), self.state.seen()).0;
        self.kept(recording, state)
    }
    /// The state alone, for a journal that has the recording itself.
    pub fn keep_state(&self) -> Result<Kept> {
        self.kept(String::new(), self.saved()?)
    }
    fn kept(&self, recording: String, state: Vec<u8>) -> Result<Kept> {
        let events = serde_json::to_vec(&self.events).map_err(|e| e.to_string())?;
        Ok(Kept { recording, tick: self.state.tick, played: self.played(), state, events, room: self.room() })
    }
    /// Open a save. With the state that this build kept for it, that takes no replay. Without
    /// one that fits, its replay decides. Returns whether the state was used.
    pub fn open(&mut self, r: &Recording, kept: &[u8], build: &str) -> Result<bool> {
        let mut replay = self.replay(r, kept, build)?;
        while !replay.advance(|| false)? {}
        let spared = replay.spared();
        *self = replay.finish()?;
        Ok(spared)
    }
    /// The run at the end of `r` or on the way there, from the state that `build` kept beside it.
    pub(super) fn unpacked(&self, r: &Recording, kept: &[u8], build: &str) -> Option<Self> {
        let r = &*r.as_written();
        let (tick, state, events) = unpack(kept, build, r, self.room())?;
        if tick == r.ticks {
            return self.resumed(r, &state, events, vec![]).ok();
        }
        let mut fresh = self.loaded(r).ok().filter(|_| r.intact())?;
        fresh.resume(&state).ok()?;
        fresh.take_over(events, vec![]);
        (fresh.state.tick == tick).then_some(fresh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn game(threads: usize) -> Run {
        scene(threads, 14)
    }
    fn scene(threads: usize, bodies: usize) -> Run {
        let entities: Vec<Value> = (0..bodies)
            .map(|i| {
                json!({"id":format!("b{i}"),"name":"B","components":{
                "Transform":{"translation":[(i % 6) as f64 * 0.9, 0.6 + (i / 6) as f64 * 1.05, (i % 5) as f64 * 0.2]},
                "Body":{"kind":"dynamic","shape":{"type":"box","halfExtents":[0.5,0.5,0.5]},"mass":4},
                "Driver":{"bindings":{"m":{"module":"m"}}}}})
            })
            .chain([("smoke", "local"), ("spray", "world")].map(|(id, space)| {
                json!({"id":id,"name":"E","components":{"Transform":{"translation":[0,1,0]},
                "Emitter":{"kind":"embers","rate":30,"color":"#ff8844","simulation":{"space":space,"capacity":64,"lifetime":0.5}},"Driver":{}}})
            }))
            .chain([json!({"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,12]},"Camera":{"target":[0,0,0],"fov":45}}})])
            .collect();
        let mut p: Project = serde_json::from_value(json!({
            "game":{"schema":1,"id":"kept","name":"kept","scene":"main","seed":1,"tickLimit":100000,"rules":"game","terrain":{},"environment":{"vegetation":0.0},
                "play":{"controls":{"move":true},"sdk":{"version":1,"behaviors":{"m":{"script":"m","read":["Transform"],"write":["Transform","Body"],
                    "state":{"type":"object","properties":{"n":{"type":"integer","default":0},"r":{"type":"number","default":0}}}}}}}},
            "scene":{"schema":1,"scene":"main","entities":entities}}))
        .unwrap();
        p.scripts.insert(
            "game".into(),
            "return {step(f){f.state.x=(f.state.x||0)+(f.input.moveX||0);const e={emitter:{rate:f.tick%23*9}};
                return {actors:{smoke:e,spray:e},events:f.tick%50===0?[{kind:'bell',detail:String(f.tick)}]:[]}}}".into(),
        );
        // Timers, messages to oneself, chance and a push now and then.
        p.scripts.insert(
            "m".into(),
            "return {onStart(c){c.schedule('t',7,null,13)},onTimer(c){c.state.n++;if(c.draw()>0.8)c.change(c.me,{velocity:[c.draw()*3-1.5,4,0]})},onTick(c){c.state.r=c.draw('own')}}".into(),
        );
        let code = cook_rules(&crate::sdk::link(&p, &p.scripts["game"]).unwrap()).unwrap();
        crate::parallel::with_threads(threads, || Run::new(&p, &code, 9, 0).unwrap())
    }
    fn play(run: &mut Run, ticks: u32) {
        for _ in 0..ticks {
            if run.state.tick.is_multiple_of(11) {
                run.control(json!({"moveX":(run.state.tick % 9) as f64 / 9.})).unwrap();
            }
            run.advance(1).unwrap();
        }
    }
    #[test]
    fn a_kept_state_opens_the_save_and_goes_on_like_the_run() {
        let mut run = game(1);
        play(&mut run, 247);
        let kept = run.keep().unwrap();
        let r = run.recording();
        assert_eq!(kept.recording, serde_json::to_string(&r).unwrap());
        let bytes = kept.pack("build");
        let events = json!(run.events);
        let mut after = vec![];
        for _ in 0..150 {
            play(&mut run, 1);
            after.push(run.state.digest());
        }
        for threads in [1, 3, 16] {
            crate::parallel::with_threads(threads, || {
                let mut other = game(threads);
                assert_eq!(other.open(&r, &bytes, "build"), Ok(true));
                assert_eq!(json!(other.events), events);
                for (i, want) in after.iter().enumerate() {
                    play(&mut other, 1);
                    assert_eq!(&other.state.digest(), want, "{i} ticks later on {threads} threads");
                }
                assert_eq!(other.recording(), run.recording());
                // Only going back to before the save needs its replay.
                assert_eq!((other.nearest(247), other.nearest(246)), (247, 0));
                other.seek(100).unwrap();
                other.seek(397).unwrap();
                assert_eq!(&other.state.digest(), after.last().unwrap());
            });
        }
    }
    #[test]
    fn a_parked_run_is_the_one_that_is_read_back() {
        let mut run = game(1);
        play(&mut run, 247);
        let state = run.saved().unwrap();
        for threads in [1, 16] {
            crate::parallel::with_threads(threads, || {
                let mut read = game(threads);
                read.restore_from(&run.recording(), &state, run.events.clone(), run.receipts.clone()).unwrap();
                let parked = run.park();
                // Both an opened and a started run leave the parked one as it is.
                parked.open().unwrap().advance(30).unwrap();
                let (mut new, mut old) = (parked.start(4, 0).unwrap(), game(threads));
                old.reset(4, 0).unwrap();
                let mut here = parked.open().unwrap();
                let same = |a: &Run, b: &Run, when: &str| {
                    assert!(a.saved().unwrap() == b.saved().unwrap(), "{when} on {threads} threads");
                    // Also the VM's counts and its heap.
                    assert_eq!(a.inspect(), b.inspect(), "{when}");
                    assert_eq!((json!(a.events), &a.receipts, a.recording()), (json!(b.events), &b.receipts, b.recording()), "{when}");
                    assert_eq!(a.nearest(246), b.nearest(246), "{when}");
                };
                for i in 0..130 {
                    same(&here, &read, &format!("{i} ticks later"));
                    play(&mut here, 1);
                    play(&mut read, 1);
                }
                for tick in [120, 300, 40] {
                    here.seek(tick).unwrap();
                    read.seek(tick).unwrap();
                    same(&here, &read, &format!("back at {tick}"));
                    // The recorded future is still there.
                    same(&here.park().open().unwrap(), &read.park().open().unwrap(), "parked there");
                }
                same(&new, &old, "at the start");
                play(&mut new, 70);
                play(&mut old, 70);
                same(&new, &old, "from the start");
            });
        }
    }
    #[test]
    fn a_state_that_does_not_belong_to_the_save_costs_only_the_replay() {
        let mut run = game(1);
        play(&mut run, 60);
        let kept = run.keep().unwrap();
        let (r, bytes) = (run.recording(), kept.pack("build"));
        let digest = run.state.digest();
        play(&mut run, 1);
        let later = run.keep().unwrap().pack("build");
        let mut damaged = bytes.clone();
        *damaged.last_mut().unwrap() ^= 1;
        let mut swapped = bytes.clone();
        swapped[10] ^= 1;
        for (what, state, build) in [
            ("none", &[][..], "build"),
            ("another build", &bytes, "next"),
            ("a later tick", &later, "build"),
            ("damaged", &damaged, "build"),
            ("another seal", &swapped, "build"),
            ("cut off", &bytes[..bytes.len() / 2], "build"),
            ("another format", &bytes[1..], "build"),
        ] {
            let mut other = game(1);
            assert_eq!(other.open(&r, state, build), Ok(false), "{what}");
            assert_eq!(other.state.digest(), digest, "{what}");
        }
        assert_eq!(game(1).open(&r, &bytes, "build"), Ok(true));
        // A recording that was changed is refused with or without its state.
        let mut changed = r.clone();
        changed.seed += 1;
        assert!(game(1).open(&changed, &bytes, "build").is_err());
    }
    #[test]
    fn an_earlier_state_spares_the_way_to_it() {
        let mut run = game(1);
        play(&mut run, 247);
        let mut states = vec![(247, run.keep_state().unwrap().pack("build"))];
        // What waits for a later tick was not played yet.
        run.enqueue(Command { input: json!({"moveX":0.5}), id: "late".into(), tick: 250, ..Default::default() }).unwrap();
        play(&mut run, 1);
        states.push((248, run.keep_state().unwrap().pack("build")));
        play(&mut run, 60);
        let whole = run.recording();
        let mut journal = run.stretch(0);
        journal.seal();
        let end = (run.saved().unwrap(), json!(run.events));
        play(&mut run, 40);
        let after = run.saved().unwrap();
        for threads in [1, 3, 16] {
            crate::parallel::with_threads(threads, || {
                for (from, state) in &states {
                    // With the digest of the end, and as a journal has it.
                    for r in [&whole, &journal] {
                        let mut other = game(threads);
                        let mut replay = other.replay(r, state, "build").unwrap();
                        assert_eq!((replay.progress(), replay.spared()), ([*from, 308], false));
                        while !replay.advance(|| true).unwrap() {}
                        other = replay.finish().unwrap();
                        assert!((other.saved().unwrap(), json!(other.events)) == end, "from {from} on {threads} threads");
                        assert_eq!(other.recording(), whole);
                        play(&mut other, 40);
                        assert!(other.saved().unwrap() == after);
                        other.seek(100).unwrap();
                        other.seek(348).unwrap();
                        assert!(other.saved().unwrap() == after);
                    }
                }
            });
        }
        // Not for another run, however alike, nor for another build or a damaged file.
        let state = &states[0].1;
        let begins = |r: &Recording, state: &[u8], build: &str| game(1).replay(r, state, build).unwrap().progress()[0];
        assert_eq!(begins(&journal, state, "build"), 247);
        let mut other = game(1);
        play(&mut other, 100);
        other.control(json!({"moveX":0.25})).unwrap();
        play(&mut other, 208);
        let mut damaged = state.clone();
        *damaged.last_mut().unwrap() ^= 1;
        let mut moved = state.clone();
        moved[SEAL] ^= 1;
        let mut short = whole.clone();
        (short.ticks, short.digest, short.seen) = (246, String::new(), String::new());
        short.inputs.retain(|c| c.tick <= 246);
        short.seal();
        for (what, r, state, build) in [
            ("another run", &other.recording(), state, "build"),
            ("a shorter one", &short, state, "build"),
            ("another build", &whole, state, "next"),
            ("damaged", &whole, &damaged, "build"),
            ("another tick", &whole, &moved, "build"),
        ] {
            assert_eq!(begins(r, state, build), 0, "{what}");
        }
        let mut changed = whole.clone();
        changed.seed += 1;
        assert!(game(1).replay(&changed, state, "build").is_err());
    }
    /// Another computer or engine may keep other things in its state. What the player sees decides
    /// then, and an earlier state of this build changes nothing about that.
    #[test]
    fn an_earlier_state_refuses_no_save_that_its_replay_opens() {
        let mut run = game(1);
        play(&mut run, 100);
        let state = run.keep_state().unwrap().pack("build");
        play(&mut run, 50);
        let end = run.saved().unwrap();
        for (seen, opens) in [(true, true), (false, false)] {
            let mut r = run.recording();
            r.digest = crate::digest(b"elsewhere");
            if !seen {
                r.seen = crate::digest(b"something else");
            }
            r.seal();
            let mut ends = vec![];
            for state in [&[][..], &state] {
                let mut replay = game(1).replay(&r, state, "build").unwrap();
                assert_eq!(replay.progress()[0], if state.is_empty() { 0 } else { 100 });
                let mut turns = 1;
                while !replay.advance(|| true).unwrap() {
                    turns += 1;
                }
                if opens {
                    assert_eq!(turns, if state.is_empty() { 150 } else { 50 }, "it does not begin again");
                }
                ends.push(replay.finish().map(|run| run.saved().unwrap()));
            }
            assert!(ends[0] == ends[1], "with the state as without it");
            assert_eq!(ends[1].as_ref().ok() == Some(&end), opens);
        }
    }
    #[test]
    fn a_state_that_leads_elsewhere_costs_only_the_replay() {
        let mut run = game(1);
        play(&mut run, 100);
        let mut kept = run.keep_state().unwrap();
        play(&mut run, 50);
        let (r, end) = (run.recording(), run.saved().unwrap());
        // Whole and sealed, but from a game that went another way.
        let mut astray = game(1);
        astray.control(json!({"moveX":0.7})).unwrap();
        play(&mut astray, 100);
        kept.state = astray.keep_state().unwrap().state;
        let state = kept.pack("build");
        let mut replay = game(1).replay(&r, &state, "build").unwrap();
        let (mut last, mut again) = (100, 0);
        assert_eq!(replay.progress()[0], last);
        while !replay.advance(|| true).unwrap() {
            let now = replay.progress()[0];
            again += u32::from(now < last);
            last = now;
        }
        assert_eq!(again, 1, "it began again");
        assert!(replay.finish().unwrap().saved().unwrap() == end);
    }
    /// The file that somebody could write who knows the format, for any content.
    fn forged(r: &Recording, content: &[u8]) -> Vec<u8> {
        let body = compress_to_vec_zlib(content, 1);
        [MAGIC, &seal("build", &r.played(r.ticks), r.ticks, &body).as_bytes()[..], &r.ticks.to_le_bytes(), &body].concat()
    }
    fn content(state: &[u8], events: &[u8]) -> Vec<u8> {
        [&(state.len() as u32).to_le_bytes(), state, events].concat()
    }
    #[test]
    fn no_bytes_of_a_state_do_more_than_ask_for_the_replay() {
        let small = || scene(1, 3);
        let mut run = small();
        play(&mut run, 60);
        let kept = run.keep().unwrap();
        let (r, bytes, room) = (&run.recording(), kept.pack("build"), run.room());
        let read = |bytes: &[u8]| unpack(bytes, "build", r, room);
        assert!(read(&bytes).is_some());
        for at in (0..bytes.len()).step_by(3) {
            let mut flipped = bytes.clone();
            flipped[at] ^= 1 << (at % 8);
            assert!(read(&bytes[..at]).is_none() && read(&flipped).is_none(), "{at}");
        }
        // Whole files with a true seal. The digest of the recording settles all but the births.
        let whole = content(&kept.state, &kept.events);
        let births = kept.state.iter().position(|b| *b == b'\n').unwrap() + 4..kept.state.len() + 4;
        for at in (0..births.start).step_by(births.start / 200 + 1).chain(births.clone().step_by(births.len() / 150 + 1)).chain(births.end..whole.len()) {
            let mut flipped = whole.clone();
            flipped[at] ^= 1 << (at % 7);
            let read = |content: &[u8]| read(&forged(r, content));
            assert!(read(&whole[..at]).is_none(), "{at}");
            let read = read(&flipped);
            assert!(at >= births.start || read.is_none(), "{at}");
            if let Some((_, state, events)) = read {
                let mut other = small();
                if other.restore_from(r, &state, events, vec![]).is_ok() {
                    other.advance(3).unwrap();
                }
            }
        }
        // Files that unpack to more than any state of this project has.
        let zeros = vec![b' '; 3 << 20];
        let tight = |content: &[u8]| unpack(&forged(r, content), "build", r, 1 << 20);
        assert!(tight(&whole).is_some() && tight(&zeros).is_none() && tight(&[&whole[..], &zeros].concat()).is_none());
        let deep = "[".repeat(1 << 20);
        for (state, events) in [
            (&[][..], &[][..]),
            (&kept.state, b"[{\"tick\":61,\"kind\":\"later\"}]"),
            (&kept.state, b"[{\"tick\":9,\"kind\":\"a\"},{\"tick\":8,\"kind\":\"b\"}]"),
            (&kept.state, deep.as_bytes()),
        ] {
            let mut other = small();
            assert_eq!(other.open(r, &forged(r, &content(state, events)), "build"), Ok(false));
            assert_eq!(other.recording(), *r);
        }
        let mut large = run.keep().unwrap();
        large.room = large.raw_bytes();
        assert!(large.pack("build").is_empty());
    }
    /// Every number and list of a state in turn, with a recording that claims the result.
    #[test]
    fn a_state_whose_recording_is_forged_as_well_never_ends_the_program() {
        let mut run = scene(1, 3);
        play(&mut run, 60);
        let kept = run.keep().unwrap();
        let cut = kept.state.iter().position(|b| *b == b'\n').unwrap();
        let states: [Value; 2] = [&kept.state[..cut], &kept.state[cut + 1..]].map(|b| serde_json::from_slice(b).unwrap());
        fn walk(v: &Value, path: &str, seen: &mut std::collections::BTreeSet<String>, out: &mut Vec<String>) {
            // One of each kind: names and places that differ only in digits are alike.
            let kind: String = path.chars().filter(|c| !c.is_ascii_digit()).collect();
            if seen.insert(kind) {
                out.push(path.into());
            }
            match v {
                Value::Array(l) => l.iter().enumerate().take(3).for_each(|(i, v)| walk(v, &format!("{path}/{i}"), seen, out)),
                Value::Object(m) => m.iter().for_each(|(k, v)| walk(v, &format!("{path}/{}", k.replace('~', "~0").replace('/', "~1")), seen, out)),
                _ => {}
            }
        }
        let (mut tried, mut opened, mut bad) = (0, 0, vec![]);
        for part in 0..2 {
            let mut paths = vec![];
            walk(&states[part], "", &mut Default::default(), &mut paths);
            for path in paths {
                let was = states[part].pointer(&path).unwrap();
                let mut values = vec![json!(-1), json!(u32::MAX), json!(1e300), json!([]), json!("")];
                if let Value::Array(l) = was {
                    values.push(json!(l[..l.len() / 2]));
                    values.push(json!([&l[..], &l[..]].concat()));
                }
                for value in values.into_iter().filter(|v| v != was) {
                    let mut next = states.clone();
                    *next[part].pointer_mut(&path).unwrap() = value.clone();
                    // As the engine itself would write it, or it is refused for its form.
                    let [state, births] = next;
                    let (Ok(state), Ok(births)) = (serde_json::from_value::<State>(state), serde_json::from_value::<crate::particles::Ledger>(births)) else { continue };
                    let text = [serde_json::to_string(&state).unwrap(), serde_json::to_string(&births).unwrap()];
                    let mut r = Recording { digest: crate::digest(text[0].as_bytes()), integrity: String::new(), ..run.recording() };
                    r.integrity = fingerprint(&r);
                    let file = forged(&r, &content(text.join("\n").as_bytes(), &kept.events));
                    tried += 1;
                    let end = std::panic::catch_unwind(|| {
                        let mut other = scene(1, 3);
                        let (_, state, events) = unpack(&file, "build", &r, other.room())?;
                        other.restore_from(&r, &state, events, vec![]).ok()?;
                        let _ = other.advance(3);
                        Some(())
                    });
                    match end {
                        Ok(Some(())) => opened += 1,
                        Ok(None) => {}
                        Err(_) => bad.push(format!("{part}{path} = {value}")),
                    }
                }
            }
        }
        assert!(opened > 100 && opened < tried, "{tried} tried, {opened} opened");
        assert!(bad.is_empty(), "{} ended it:\n{}", bad.len(), bad.join("\n"));
    }
}
