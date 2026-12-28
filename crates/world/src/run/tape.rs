//! The inputs of a run, by the tick that takes them, and their text in a recording.
//!
//! A recording holds every input since tick 0, so writing it anew costs more the longer
//! somebody plays. Here each tick adds what it took to a text and to the digest over it, and
//! a save only copies the text and adds the end. Reading goes through `Deref`. Whatever
//! changes a tick that the text already has must go through a method here, which cuts it.
use super::*;
use std::ops::Deref;

#[derive(Clone, Default)]
pub struct Tape {
    rows: BTreeMap<u32, Vec<Command>>,
    /// Counts at a tick catch appends. Cutting a replay can replace a command
    /// while preserving that count. This revision only belongs to live jobs.
    pub(super) revision: u64,
    /// The commands up to and including tick `upto` as JSON, with commas between them.
    text: String,
    upto: u32,
    /// Over `head` and `text`, once there is a head.
    hash: blake3::Hasher,
    /// What a recording of this run starts with.
    head: String,
    /// The serial of the progress that each tick was handed.
    handed: BTreeMap<u32, u64>,
}
impl Deref for Tape {
    type Target = BTreeMap<u32, Vec<Command>>;
    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}
/// `start` is where the list begins in `out`.
fn append(out: &mut String, start: usize, command: &Command) {
    if out.len() > start {
        out.push(',');
    }
    out.push_str(&serde_json::to_string(command).expect("serializable command"));
}
impl Tape {
    pub(super) fn clear(&mut self) {
        *self = Self { revision: self.revision.wrapping_add(1), ..Self::default() };
    }
    /// Forget the commands after `tick`.
    pub(super) fn cut(&mut self, tick: u32) {
        self.revision = self.revision.wrapping_add(1);
        self.rows.split_off(&(tick + 1));
        self.handed.split_off(&(tick + 1));
        self.unwrite(tick);
    }
    pub(super) fn push(&mut self, command: Command) {
        self.unwrite(command.tick.saturating_sub(1));
        if hands_progress(&command.input) && let Ok(serial) = check_progress(&command.input[PROGRESS]) {
            self.handed.insert(command.tick, serial);
        }
        self.rows.entry(command.tick).or_default().push(command);
    }
    /// The serial of the last progress that was handed in up to `tick`, or 0.
    pub(crate) fn handed(&self, tick: u32) -> u64 {
        self.handed.range(..=tick).next_back().map_or(0, |(_, serial)| *serial)
    }
    /// The commands after `tick`, to change them.
    pub(super) fn after(&mut self, tick: u32) -> impl Iterator<Item = &mut Command> {
        self.revision = self.revision.wrapping_add(1);
        self.unwrite(tick);
        self.rows.range_mut(tick + 1..).flat_map(|(_, v)| v)
    }
    /// Start the text again if it goes further than `tick`. That happens when somebody goes
    /// back and plays on from there, which costs a replay anyway.
    fn unwrite(&mut self, tick: u32) {
        if self.upto > tick {
            (self.text, self.upto, self.head) = Default::default();
        }
    }
    /// Whether the next `write` needs a head.
    pub(super) fn unwritten(&self) -> bool {
        self.head.is_empty()
    }
    /// The run has taken every command up to `tick`.
    pub(super) fn write(&mut self, tick: u32, head: impl FnOnce() -> String) {
        if self.upto >= tick {
            return;
        }
        if self.head.is_empty() {
            self.head = head();
            self.hash = blake3::Hasher::new();
            self.hash.update(self.head.as_bytes());
        }
        let from = self.text.len();
        for command in self.rows.range(self.upto + 1..=tick).flat_map(|(_, v)| v) {
            append(&mut self.text, 0, command);
        }
        self.hash.update(&self.text.as_bytes()[from..]);
        self.upto = tick;
    }
    /// `head`, every command and `tail`, and the digest of that. A live edit changes the head,
    /// and then all of it is hashed again.
    pub(super) fn text(&self, head: &str, tail: &str) -> (String, blake3::Hash) {
        let mut out = String::with_capacity(head.len() + self.text.len() + tail.len() + 1024);
        out.push_str(head);
        out.push_str(&self.text);
        let mut done = out.len();
        let mut hash = self.hash.clone();
        if self.head != head {
            hash = blake3::Hasher::new();
            done = 0;
        }
        for command in self.rows.range(self.upto + 1..).flat_map(|(_, v)| v) {
            append(&mut out, head.len(), command);
        }
        out.push_str(tail);
        hash.update(&out.as_bytes()[done..]);
        (out, hash.finalize())
    }
    /// The digest of `head` and the commands up to `tick`, which costs nothing right after that tick.
    pub(super) fn played(&self, head: &str, tick: u32) -> blake3::Hash {
        if self.upto == tick && self.head == head {
            return self.hash.finalize();
        }
        played(head, self.rows.range(..=tick).flat_map(|(_, v)| v))
    }
}
fn played<'a>(head: &str, commands: impl Iterator<Item = &'a Command>) -> blake3::Hash {
    let mut out = head.to_owned();
    commands.for_each(|command| append(&mut out, head.len(), command));
    blake3::hash(out.as_bytes())
}
impl Recording {
    /// What names a run at `tick`, whatever it does after that: the game, its version, the seed and
    /// all inputs until then.
    pub(super) fn played(&self, tick: u32) -> blake3::Hash {
        let empty = Self { epochs: self.epochs.clone(), simulation: self.simulation.clone(), inputs: vec![], digest: String::new(), seen: String::new(), integrity: String::new(), ..*self };
        played(&halves(&empty).0, self.inputs.iter().filter(|c| c.tick <= tick))
    }
}
/// What a recording without inputs has before and after the place for them.
fn halves(empty: &Recording) -> (String, String) {
    const LIST: &str = "\"inputs\":[";
    let mut head = serde_json::to_string(empty).expect("serializable recording");
    // Only digests follow the list, so the last match is the list itself.
    let tail = head.split_off(head.rfind(LIST).expect("a list of inputs") + LIST.len());
    (head, tail)
}
impl Run {
    /// The text of `recording`, and its checksum. The cost hardly grows with the run, because
    /// only the end is new. `digest` and `seen` are those of the state.
    pub(super) fn text(&self, digest: String, seen: String) -> (String, String) {
        let (head, tail) = halves(&self.frame(digest, seen));
        let (mut text, hash) = self.inputs.text(&head, &tail);
        let sum = hash.to_hex().to_string();
        text.insert_str(text.len() - "\"}".len(), &sum);
        (text, sum)
    }
    /// `Recording::played` of this run at its tick.
    pub(super) fn played(&self) -> blake3::Hash {
        self.inputs.played(&halves(&self.frame(String::new(), String::new())).0, self.state.tick)
    }
    /// The recording as JSON, the same bytes as `recording` gives.
    pub fn recording_text(&self) -> String {
        self.text(self.state.digest(), self.state.seen()).0
    }
    /// A recording without its inputs and checksum.
    pub(super) fn frame(&self, digest: String, seen: String) -> Recording {
        Recording {
            epochs: self.epochs(),
            version: ENGINE_API,
            simulation: self.simulation.clone(),
            seed: self.initial.seed,
            seat: self.initial.player,
            inputs: vec![],
            ticks: self.state.tick,
            digest,
            seen,
            integrity: String::new(),
        }
    }
    /// Add what the ticks up to this one took to the text.
    pub(super) fn write_inputs(&mut self) {
        let tick = self.state.tick;
        // A live edit changes the head. Such a run is hashed anew for each recording.
        let empty = self.inputs.unwritten().then(|| self.frame(String::new(), String::new()));
        self.inputs.write(tick, || halves(&empty.expect("a frame")).0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input(tick: u32, id: &str) -> Command {
        Command { tick, id: id.into(), seat: 0, input: json!({}), action: Action::Input, ..Default::default() }
    }

    #[test]
    fn replacement_input_does_not_compete_with_a_discarded_full_tick() {
        let (p, code) = super::super::sharing_tests::game(false);
        let mut run = Run::new(&p, &code, 9, 0).unwrap();
        for i in 0..128 {
            run.issue(input(2, &format!("old-{i}"))).unwrap();
        }
        assert_eq!(run.issue(input(2, "extra")).unwrap_err(), "too_many_orders");
        run.advance(2).unwrap();
        run.seek(1).unwrap();
        // Rejects and duplicate deliveries leave the old future intact.
        assert_eq!(run.issue(input(1, "invalid")).unwrap_err(), "invalid_input_tick");
        assert_eq!(run.issue(input(3, "old-1")).unwrap_err(), "request_key_mismatch");
        assert_eq!(run.issue(input(2, "old-1")).unwrap(), 2);
        assert_eq!((run.horizon, run.inputs[&2].len()), (2, 128));
        assert_eq!(run.issue(input(2, "replacement")).unwrap(), 2);
        assert_eq!((run.horizon, run.inputs[&2].len()), (1, 1));
        assert_eq!(run.issue(input(3, "old-1")).unwrap(), 3);
        run.advance(2).unwrap();
        assert_eq!(run.receipts.last().unwrap().id, "old-1");
    }

    #[test]
    fn replacement_input_only_counts_retained_keys_at_capacity() {
        let (p, code) = super::super::sharing_tests::game(false);
        let mut run = Run::new(&p, &code, 9, 0).unwrap();
        for i in 0..run.input_capacity() {
            run.issue(input(1 + (i / 128) as u32, &format!("old-{i}"))).unwrap();
        }
        assert_eq!(run.issue(input(900, "extra")).unwrap_err(), "input_capacity");
        run.advance(2).unwrap();
        run.seek(1).unwrap();
        assert_eq!(run.issue(input(900, "replacement")).unwrap(), 900);
        assert_eq!(run.keys.len(), 129);
        assert_eq!(run.inputs[&1].len(), 128);
        assert_eq!(run.inputs[&900].len(), 1);
    }

    /// Play, go back, play on in another way, seek, edit, copy and park in a mixed order. The text
    /// must always be what the plain way writes.
    #[test]
    fn the_growing_text_is_the_recording() {
        let src = "return {step(f){f.state.x=(f.state.x||0)+(f.input.moveX||0);return {}}}";
        let mut p = crate::fixtures::example();
        p.game.play = Some(serde_json::from_value(json!({"controls":{"move":true}})).unwrap());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene.entities.retain(|e| e.components.camera.is_some());
        p.scripts.insert(p.game.rules.clone(), src.into());
        let mut run = Run::new(&p, &cook_rules(src).unwrap(), 5, 0).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        let (mut dice, mut most) = (7u32, 0);
        let mut roll = |n: u32| {
            dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (dice >> 8) % n
        };
        let same = |run: &Run| {
            let plain = run.recording();
            let text = run.recording_text();
            assert_eq!(text, serde_json::to_string(&plain).unwrap());
            assert_eq!(run.text(plain.digest.clone(), plain.seen.clone()).1, plain.integrity);
            assert_eq!(run.played(), plain.played(plain.ticks));
            plain
        };
        same(&run);
        for _ in 0..900 {
            let now = run.state.tick;
            let what = roll(12);
            seen.insert(what);
            match what {
                0 => drop(run.seek(roll(run.horizon + 1)).unwrap()),
                1 => run = run.navigation_copy().unwrap(),
                2 => {
                    let plain = same(&run);
                    run.restore(&plain).unwrap();
                }
                3 => {
                    let (plain, saved) = (same(&run), run.saved().unwrap());
                    if run.horizon == now {
                        run.restore_from(&plain, &saved, vec![], vec![]).unwrap();
                    }
                }
                6 => run = run.park().open().unwrap(),
                4 if roll(6) == 0 => run.reset(roll(9), 0).unwrap(),
                5 => {
                    // One for a later tick, and its text has quotes and no whole number.
                    let input = json!({"moveX":f64::from(roll(99)) / 98.});
                    run.enqueue(Command { input, id: format!("late-{now}-{}", roll(9999)), tick: now + 1 + roll(9), ..Default::default() }).unwrap();
                }
                _ => {
                    if roll(3) > 0 {
                        run.control(json!({"moveX":f64::from(roll(5)) / 4. - 0.5,"moveY":1.0})).unwrap();
                    }
                    run.advance(1 + roll(7)).unwrap();
                    assert!(run.inputs.upto >= run.state.tick);
                }
            }
            same(&run);
            most = most.max(run.inputs.len());
        }
        assert_eq!(seen.len(), 12);
        assert!(most > 20, "{most}");
    }
}
