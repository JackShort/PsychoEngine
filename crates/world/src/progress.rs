//! What a player keeps from one run to the next: unlocked levels, coins, records. A save is a
//! recording and belongs to one version of a game. Progress is plain data in sections, each
//! with a version of its own, so an update can carry it on.
//!
//! The run never reads a store. The host hands the document in as the input `progress`, so a
//! recording holds it and replays anywhere. What the game returns as `progress` waits in the
//! run until the host takes it. Nothing in the state depends on whether it was stored.
use crate::*;
use serde_json::{Value, json};

/// The input field that hands a document in, and the field of a step that returns one.
pub const PROGRESS: &str = "progress";
/// The form of the document. A later one is refused, never guessed at.
pub const PROGRESS_FORMAT: u64 = 1;
pub const MAX_PROGRESS_BYTES: usize = 1024 * 1024;
const MAX_SECTIONS: usize = 256;
/// For games with the budgets of a web page, times the scale of their scripts.
const WEB_BYTES: usize = 64 * 1024;

/// Whether an input hands in progress. A number under this name is an axis like any other,
/// as it was before.
pub fn hands_progress(input: &Value) -> bool {
    input.get(PROGRESS).is_some_and(Value::is_object)
}
fn whole(value: &Value) -> Option<u64> {
    let float = || value.as_f64().filter(|x| x.fract() == 0. && (0. ..=9e15).contains(x)).map(|x| x as u64);
    value.as_u64().or_else(float)
}
fn sections(value: &Value) -> Result<()> {
    let map = value.as_object().ok_or("progress needs sections as an object")?;
    if map.len() > MAX_SECTIONS {
        return Err(format!("progress has {} sections, at most {MAX_SECTIONS} are kept", map.len()));
    }
    for (id, section) in map {
        let named = id.len() <= 64
            && id.starts_with(|c: char| c.is_ascii_alphanumeric())
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !named {
            return Err(format!("progress section {id:?} needs a name of up to 64 letters, digits, '.', '_' or '-'"));
        }
        let fields = section.as_object().filter(|s| s.len() == 2);
        let fits = fields.is_some_and(|s| s.get("version").and_then(whole).is_some_and(|v| v > 0) && s.get("data").is_some_and(Value::is_object));
        if !fits {
            return Err(format!("progress section {id:?} must be {{version, data}} with a whole version from 1 and an object as data"));
        }
    }
    Ok(())
}
/// The serial of a document that a host hands in.
pub fn check_progress(document: &Value) -> Result<u64> {
    let fields = document.as_object().ok_or("progress must be an object")?;
    match fields.get("format").and_then(whole) {
        Some(PROGRESS_FORMAT) => {}
        Some(newer) if newer > PROGRESS_FORMAT => return Err(format!("progress format {newer} needs a newer version of the engine")),
        _ => return Err("progress needs format 1".into()),
    }
    if let Some(key) = fields.keys().find(|k| !matches!(k.as_str(), "format" | "serial" | "sections" | "resumed")) {
        return Err(format!("unknown progress field {key:?}"));
    }
    if fields.get("resumed").is_some_and(|v| !v.is_boolean()) {
        return Err("progress.resumed must be true or false".into());
    }
    let serial = fields.get("serial").and_then(whole).ok_or("progress needs a serial")?;
    sections(fields.get("sections").unwrap_or(&Value::Null))?;
    if document.to_string().len() > MAX_PROGRESS_BYTES {
        return Err("progress is larger than 1 MiB".into());
    }
    Ok(serial)
}
/// The sections that a step returned as `{sections}`.
pub(crate) fn returned(mut value: Value, budgets: &ResolvedBudgets) -> Result<Value> {
    let fields = value.as_object_mut().filter(|v| v.len() == 1).and_then(|v| v.remove("sections"));
    let mut out = fields.ok_or("progress must be {sections}")?;
    sections(&out)?;
    let limit = if budgets.simulation.is_unconstrained() {
        MAX_PROGRESS_BYTES
    } else {
        WEB_BYTES.saturating_mul(budgets.simulation.vm_scale() as usize).min(MAX_PROGRESS_BYTES)
    };
    // Room for the fields that a store adds.
    let bytes = out.to_string().len() + 256;
    if bytes > limit {
        return Err(format!("progress may take {} KiB and is {} KiB", limit / 1024, bytes.div_ceil(1024)));
    }
    portable_numbers(&mut out);
    Ok(out)
}

/// What waits between a run and its host. It is no part of the state.
#[derive(Clone, Default)]
pub(crate) struct Exchange {
    /// For the next tick that nobody recorded yet.
    offered: Option<Value>,
    /// What the game returned last, and at which tick.
    returned: Option<(u32, Value)>,
    /// Whether the host has not seen that yet.
    waiting: bool,
}
impl Run {
    /// Hand a stored document to the game. It becomes an input of the next live tick, so while
    /// a recording plays it waits for the end, or for the player to take over.
    pub fn offer_progress(&mut self, document: Value) -> Result<()> {
        check_progress(&document)?;
        self.exchange.offered = Some(document);
        Ok(())
    }
    pub(crate) fn has_progress_to_hand(&self) -> bool {
        self.exchange.offered.is_some()
    }
    /// Before a tick. One that can't be recorded is left out: the game then knows only an older
    /// serial, and no host stores over a newer document with that.
    pub(crate) fn hand_progress(&mut self) {
        if self.state.tick < self.horizon || self.state.play.is_none() {
            return;
        }
        let Some(document) = self.exchange.offered.take() else { return };
        let next = self.state.tick + 1;
        let row = self.inputs.get(&next).map_or(0, Vec::len);
        let _ = self.issue(Command {
            action: Action::Input,
            id: format!("progress-{next}-{row}"),
            input: json!({ PROGRESS: document }),
            ..Default::default()
        });
    }
    /// After a tick. `live` means that it was played now and not repeated from a recording.
    pub(crate) fn keep_progress(&mut self, tick: u32, live: bool, returned: Option<Value>) {
        if !live {
            return;
        }
        // The store may hold something else since then, so the same answer counts again.
        if self.inputs.get(&tick).is_some_and(|row| row.iter().any(|c| hands_progress(&c.input))) {
            self.exchange.returned = None;
        }
        if let Some(sections) = returned
            && self.exchange.returned.as_ref().is_none_or(|(_, last)| *last != sections)
        {
            (self.exchange.returned, self.exchange.waiting) = (Some((tick, sections)), true);
        }
    }
    /// Whether `take_progress` has something.
    pub fn keeps_progress(&self) -> bool {
        self.exchange.waiting
    }
    /// What the game returned since the last call, for the host to store: `{tick, read,
    /// sections}`. `read` is the serial of the document that the game knew, or 0. Only live
    /// ticks count, never a replay, a seek or a restore.
    pub fn take_progress(&mut self) -> Option<Value> {
        if !std::mem::take(&mut self.exchange.waiting) {
            return None;
        }
        let (tick, sections) = self.exchange.returned.as_ref()?;
        Some(json!({"tick": tick, "read": self.inputs.handed(*tick), "sections": sections}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GAME: &str = "return {step(f){
        const s=f.state;let keep=!!f.uiEvents
        if(f.progress){s.coins=Math.max(s.coins||0,f.progress.sections.purse?.data.coins||0);s.told=f.progress.serial;s.resumed=!!f.progress.resumed;keep=true}
        s.coins=(s.coins||0)+(f.input.right||0)
        return keep?{state:s,progress:{sections:{purse:{version:1,data:{coins:s.coins}}}}}:{state:s}
    }}";
    fn game(src: &str) -> Run {
        let mut p = fixtures::example();
        p.game.play = Some(Play::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene.entities.retain(|e| e.components.camera.is_some());
        p.scripts.insert(p.game.rules.clone(), src.into());
        Run::new(&p, &cook_rules(src).unwrap(), 5, 0).unwrap()
    }
    fn stored(serial: u32, coins: u32) -> Value {
        json!({"format":1,"serial":serial,"sections":{"purse":{"version":1,"data":{"coins":coins}}}})
    }
    fn own(run: &Run) -> &Value {
        &run.state.play.as_ref().unwrap().state
    }
    #[test]
    fn progress_goes_in_as_an_input_and_comes_back_once() {
        let mut run = game(GAME);
        run.control(json!({"right":1})).unwrap();
        run.offer_progress(stored(4, 30)).unwrap();
        run.advance(3).unwrap();
        // The axis is still held.
        assert_eq!(own(&run), &json!({"coins":33,"told":4,"resumed":false}));
        let back = run.take_progress().unwrap();
        assert_eq!(back, json!({"tick":1,"read":4,"sections":{"purse":{"version":1,"data":{"coins":31}}}}));
        assert_eq!(run.take_progress(), None);
        // The same answer again is no news, another one is.
        let ask = json!({"uiEvents":[{"kind":"keep"}]});
        run.control(ask.clone()).unwrap();
        run.advance(1).unwrap();
        assert_eq!(run.take_progress().unwrap()["tick"], 4);
        run.control(ask).unwrap();
        run.advance(1).unwrap();
        assert_eq!(run.take_progress(), None);
        // A document from the store counts as news even if the game answers the same.
        run.offer_progress(stored(9, 1)).unwrap();
        run.advance(1).unwrap();
        let back = run.take_progress().unwrap();
        assert_eq!((&back["read"], &back["sections"]["purse"]["data"]["coins"]), (&json!(9), &json!(33)));
        // Another machine without that store replays it, and has nothing to store itself.
        let r = run.recording();
        assert_eq!(run.recording_text(), serde_json::to_string(&r).unwrap());
        for open in [Run::restore, Run::restore_across] {
            let mut other = game(GAME);
            open(&mut other, &r).unwrap();
            assert_eq!(other.state.digest(), run.state.digest());
            assert_eq!(other.take_progress(), None);
            other.advance(1).unwrap();
            assert_eq!(other.take_progress(), None);
        }
    }
    #[test]
    fn a_replay_neither_takes_nor_gives_progress() {
        let mut run = game(GAME);
        run.offer_progress(stored(1, 5)).unwrap();
        run.advance(10).unwrap();
        run.take_progress().unwrap();
        let end = run.state.digest();
        run.seek(0).unwrap();
        run.offer_progress(json!({"format":1,"serial":2,"resumed":true,"sections":stored(2, 50)["sections"]})).unwrap();
        run.advance(10).unwrap();
        assert_eq!((run.state.digest(), run.take_progress()), (end, None));
        // The first tick that nobody recorded.
        run.advance(1).unwrap();
        assert_eq!(own(&run), &json!({"coins":50,"told":2,"resumed":true}));
        assert_eq!(run.take_progress().unwrap()["read"], 2);
        // Going back to before that also goes back to what the game knew then.
        run.seek(4).unwrap();
        run.control(json!({"right":1,"uiEvents":[{"kind":"keep"}]})).unwrap();
        run.advance(1).unwrap();
        assert_eq!(run.take_progress().unwrap(), json!({"tick":5,"read":1,"sections":{"purse":{"version":1,"data":{"coins":6}}}}));
        // Taking over in the middle of a recording ends it, so what waits goes in there.
        run.seek(2).unwrap();
        run.offer_progress(stored(7, 70)).unwrap();
        run.advance(1).unwrap();
        assert_eq!(own(&run)["told"], 1);
        run.control(json!({"right":1})).unwrap();
        run.advance(1).unwrap();
        assert_eq!(own(&run), &json!({"coins":71,"told":7,"resumed":false}));
        let copy = run.navigation_copy().unwrap();
        assert_eq!(copy.recording(), run.recording());
        run.reset(3, 0).unwrap();
        assert_eq!(run.take_progress(), None);
    }
    #[test]
    fn a_document_that_does_not_fit_is_named() {
        let mut run = game(GAME);
        let bad = |change: Value| {
            let mut document = stored(1, 1);
            for (k, v) in change.as_object().unwrap() {
                document[k] = v.clone();
            }
            document
        };
        for (change, reason) in [
            (json!({"format":2}), "needs a newer version of the engine"),
            (json!({"format":null}), "format 1"),
            (json!({"serial":-1}), "serial"),
            (json!({"seat":1}), "unknown progress field"),
            (json!({"resumed":1}), "true or false"),
            (json!({"sections":[]}), "sections"),
            (json!({"sections":{"../x":{"version":1,"data":{}}}}), "needs a name"),
            (json!({"sections":{"a":{"version":0,"data":{}}}}), "{version, data}"),
            (json!({"sections":{"a":{"version":1,"data":[]}}}), "{version, data}"),
            (json!({"sections":{"a":{"version":1,"data":{"x":"y".repeat(1 << 20)}}}}), "1 MiB"),
        ] {
            let document = bad(change);
            let error = run.offer_progress(document.clone()).unwrap_err();
            assert!(error.contains(reason), "{error}");
            assert!(run.issue(Command { action: Action::Input, id: "x".into(), input: json!({"progress":document}), ..Default::default() }).is_err());
        }
        // A game that already has an axis of this name keeps it.
        run.control(json!({"progress":0.5})).unwrap();
        run.advance(1).unwrap();
        assert_eq!(run.state.play.as_ref().unwrap().controls["progress"], 500);
        for (step, reason) in [
            ("{progress:{purse:{}}}", "progress must be {sections}"),
            ("{progress:{sections:{purse:{version:'1',data:{}}}}}", "\"purse\" must be"),
            ("{progress:{sections:{purse:{version:1,data:{x:'y'.repeat(2000000)}}}}}", "progress may take"),
        ] {
            let error = game(&format!("return {{step(f){{return {step}}}}}")).advance(1).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }
}
