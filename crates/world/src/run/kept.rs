//! The state of a run at the last tick of its recording, kept beside it so that a save opens
//! at once. It is a shortcut and never a source of truth: only the build that wrote it uses
//! it, only for the recording it belongs to, and anything wrong with it costs the replay.
//!
//! The bytes are `MAGIC`, a BLAKE3 digest and a zlib stream. The stream holds the length of
//! what `Run::saved` gives as four bytes, that, and the events of the run as JSON. A player
//! needs those to go on with music that started long ago. Receipts are left out. The digest covers the stream, the build, and the recording by its own checksum. So nothing is
//! unpacked that this build did not write for this recording.
use super::*;
use miniz_oxide::{deflate::compress_to_vec_zlib, inflate::decompress_to_vec_zlib};

const MAGIC: &[u8; 4] = b"PEK1";
const HEAD: usize = MAGIC.len() + 32;

/// A recording and the state at its end, taken at one tick.
pub struct Kept {
    pub recording: Recording,
    state: Vec<u8>,
    events: Vec<u8>,
}
impl Kept {
    /// Pack the state. This is the slow part, and it needs the run no longer.
    pub fn pack(&self, build: &str) -> Vec<u8> {
        let size = u32::try_from(self.state.len()).unwrap_or(u32::MAX).to_le_bytes();
        let body = compress_to_vec_zlib(&[&size[..], &self.state, &self.events].concat(), 1);
        let mut out = MAGIC.to_vec();
        out.extend(seal(build, &self.recording, &body).as_bytes());
        out.extend(body);
        out
    }
    pub fn raw_bytes(&self) -> usize {
        self.state.len() + self.events.len()
    }
}
fn seal(build: &str, r: &Recording, body: &[u8]) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    for part in [build, &r.integrity] {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    hash.update(body).finalize()
}
fn unpack(kept: &[u8], build: &str, r: &Recording) -> Option<(Vec<u8>, Vec<Event>)> {
    let (head, body) = kept.split_at_checked(HEAD)?;
    if &head[..MAGIC.len()] != MAGIC || seal(build, r, body).as_bytes() != &head[MAGIC.len()..] {
        return None;
    }
    let body = decompress_to_vec_zlib(body).ok()?;
    let (size, body) = body.split_first_chunk::<4>()?;
    let (state, events) = body.split_at_checked(u32::from_le_bytes(*size) as usize)?;
    Some((state.to_vec(), serde_json::from_slice(events).ok()?))
}
impl Run {
    /// What a save needs. It writes the state out once, for the digest and for `Kept::pack`.
    pub fn keep(&self) -> Result<Kept> {
        let state = self.saved()?;
        let cut = state.iter().position(|b| *b == b'\n').unwrap_or(state.len());
        Ok(Kept { recording: self.recorded(crate::digest(&state[..cut])), state, events: serde_json::to_vec(&self.events).map_err(|e| e.to_string())? })
    }
    /// Open a save. With the state that this build kept for it, that takes no replay. Without
    /// one that fits, `restore_across` decides. Returns whether the state was used.
    pub fn open(&mut self, r: &Recording, kept: &[u8], build: &str) -> Result<bool> {
        if let Some((state, events)) = unpack(kept, build, r)
            && self.restore_from(r, &state, events, vec![]).is_ok()
        {
            return Ok(true);
        }
        self.restore_across(r).map(|()| false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn game(threads: usize) -> Run {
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
            "game":{"schema":1,"id":"kept","name":"kept","scene":"main","seed":1,"tickLimit":100000,"rules":"game","terrain":{},"environment":{"vegetation":0.0},
                "play":{"controls":{"move":true},"sdk":{"version":1,"behaviors":{"m":{"script":"m","read":["Transform"],"write":["Transform","Body"],
                    "state":{"type":"object","properties":{"n":{"type":"integer","default":0},"r":{"type":"number","default":0}}}}}}}},
            "scene":{"schema":1,"scene":"main","entities":entities}}))
        .unwrap();
        p.scripts.insert(
            "game".into(),
            "return {step(f){f.state.x=(f.state.x||0)+(f.input.moveX||0);return f.tick%50===0?{events:[{kind:'bell',detail:String(f.tick)}]}:{}}}".into(),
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
        assert_eq!(kept.recording, run.recording());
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
                assert_eq!(other.open(&kept.recording, &bytes, "build"), Ok(true));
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
    fn a_state_that_does_not_belong_to_the_save_costs_only_the_replay() {
        let mut run = game(1);
        play(&mut run, 60);
        let kept = run.keep().unwrap();
        let bytes = kept.pack("build");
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
            assert_eq!(other.open(&kept.recording, state, build), Ok(false), "{what}");
            assert_eq!(other.state.digest(), digest, "{what}");
        }
        assert_eq!(game(1).open(&kept.recording, &bytes, "build"), Ok(true));
        // A recording that was changed is refused with or without its state.
        let mut changed = kept.recording.clone();
        changed.seed += 1;
        assert!(game(1).open(&changed, &bytes, "build").is_err());
    }
}
