//! A second digest beside that of the whole state, over what a player would notice: the
//! game's own state, that of its scripts, and where everything is. The first one changes with
//! every field that the engine adds to its state, so an update would refuse saves that play
//! on just as before.
//!
//! It names each value it takes, and never writes out an engine struct, so that a new field
//! leaves it alone. Change what it covers only together with `KIND`. Saves then fall back to
//! the digest of the whole state.
use super::*;

const KIND: &str = "seen-1";

fn part(hash: &mut blake3::Hasher, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}
fn value(hash: &mut blake3::Hasher, value: &Value) {
    part(hash, value.to_string().as_bytes());
}
impl State {
    /// Two states with the same digest look the same and hold the same game. The rest, such
    /// as what a solver remembers, may differ.
    pub fn seen(&self) -> String {
        let mut hash = blake3::Hasher::new();
        let h = &mut hash;
        part(h, KIND.as_bytes());
        for n in [self.tick, self.seed, u32::from(self.player)] {
            h.update(&n.to_le_bytes());
        }
        value(h, &self.result.as_ref().map_or(Value::Null, |r| json!([r.tick, r.winner, r.reason])));
        let Some(play) = &self.play else { return hash.finalize().to_hex().to_string() };
        value(h, &play.level.as_ref().map_or(Value::Null, |l| json!([l.id, l.entered])));
        value(h, &play.state);
        let members = play.sdk.iter().flat_map(|sdk| sdk.members.iter());
        for (id, member) in members {
            part(h, id.as_bytes());
            h.update(&(member.bindings.len() as u64).to_le_bytes());
            for (name, script) in &member.bindings {
                part(h, name.as_bytes());
                h.update(&[u8::from(script.enabled)]);
                value(h, &script.state);
            }
        }
        part(h, b"poses");
        for (id, pose) in play.poses.iter() {
            part(h, id.as_bytes());
            for x in pose.translation.iter().chain(&pose.rotation).chain(&pose.scale) {
                h.update(&x.to_bits().to_le_bytes());
            }
            h.update(&[u8::from(pose.visible)]);
        }
        hash.finalize().to_hex().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn it_changes_with_what_a_player_notices_and_with_nothing_else() {
        let entities = json!([
            {"id":"ball","name":"B","components":{"Transform":{"translation":[0,2,0]},"Body":{"kind":"dynamic","shape":{"type":"sphere","radius":0.5},"mass":1},
                "Driver":{"bindings":{"m":{"module":"m"}}}}},
            {"id":"camera","name":"C","components":{"Transform":{"translation":[0,4,12]},"Camera":{"target":[0,0,0],"fov":45}}}]);
        let mut p: Project = serde_json::from_value(json!({
            "game":{"schema":1,"id":"seen","name":"seen","scene":"main","seed":1,"tickLimit":1000,"rules":"game","terrain":{},"environment":{"vegetation":0.0},
                "play":{"controls":{},"sdk":{"version":1,"behaviors":{"m":{"script":"m","state":{"type":"object","properties":{"n":{"type":"integer","default":0}}}}}}}},
            "scene":{"schema":1,"scene":"main","entities":entities}}))
        .unwrap();
        p.scripts.insert("game".into(), "return {step(f){f.state.x=f.tick;return {}}}".into());
        p.scripts.insert("m".into(), "return {onTick(c){c.state.n++}}".into());
        let code = cook_rules(&crate::sdk::link(&p, &p.scripts["game"]).unwrap()).unwrap();
        let mut run = Run::new(&p, &code, 9, 0).unwrap();
        run.advance(20).unwrap();
        let base = run.state.clone();
        let changed = |edit: &dyn Fn(&mut Arcade)| {
            let mut state = base.clone();
            edit(state.play.as_mut().unwrap());
            assert_ne!(state.digest(), base.digest());
            state.seen() != base.seen()
        };
        assert!(changed(&|g| g.state["x"] = json!(1)));
        assert!(changed(&|g| g.sdk.as_mut().unwrap().members.get_mut("ball").unwrap().bindings.get_mut("m").unwrap().state["n"] = json!(1)));
        assert!(changed(&|g| g.poses.get_mut("ball").unwrap().translation[1] += 1e-6));
        assert!(changed(&|g| g.poses.get_mut("ball").unwrap().visible = false));
        assert!(!changed(&|g| g.hits = json!({"a":1})));
        assert!(!changed(&|g| g.sdk.as_mut().unwrap().serial += 1));
        let later = |s: &mut State| s.tick += 1;
        let mut state = base.clone();
        later(&mut state);
        assert_ne!(state.seen(), base.seen());
        // Saves carry it, so it must never change by accident, and not between machines.
        assert_eq!(run.initial.seen(), "0acbc6c5bbcd88d2486855ae275991a217aeb4390ddb88492ff0c2a41e63fd5e");
    }
}
