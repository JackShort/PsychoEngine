//! The state of a take every two seconds, with what every plan needs to know
//! of the ticks before it. A plan reads these files instead of replaying the
//! recording, then replays only the stretches that its shots show.
//!
//! A file is named by its tick and a digest of the program, the game, its
//! seed and every input up to that tick, so nothing else ever finds it. After a
//! damaged one, all others of the take count as missing too.
use super::*;
use engine::checkpoint;
pub(super) use engine::checkpoint::State;
use world::{Run, audio::{RoomPose, RoomTracker}};

/// Ticks between two checkpoints.
pub(super) const STEP: u32 = 120;
/// Bytes a project keeps for all its takes (2 GiB).
pub(super) const LIMIT: u64 = 2u64 << 30;
/// Bytes of states that one take keeps, in its files and in memory (1.5 GiB).
pub(super) const SHARE: u64 = 1536u64 << 20;

/// What a take knows of every tick, in order.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Ledger {
    pub hashes: Vec<String>,
    /// How far the frame of a streamed level has moved.
    pub frames: Vec<[f32; 3]>,
    /// True where a listener at the game's camera jumps.
    pub jumps: Vec<bool>,
    /// The level and the tick it was entered at.
    pub visits: Vec<Option<(String, u32)>>,
    /// Zones tied to an entity. Empty if there are none.
    pub rooms: Vec<Vec<RoomPose>>,
    /// How often their frame has shifted.
    pub shifts: Vec<u32>,
    /// Tick, kind and detail.
    pub events: Vec<(u32, String, String)>,
}
impl Ledger {
    /// Add the tick that `run` is at, but for its digest. Its events start at `first`.
    pub fn note(&mut self, run: &Run, first: usize, tracker: Option<&mut RoomTracker>, shifts: u32) {
        self.frames.push(run.frame_shift());
        self.jumps.push(run.jumps());
        self.visits.push(run.active_level().map(|v| (v.id.clone(), v.entered)));
        if let Some(tracker) = tracker {
            self.rooms.push(tracker.tick(run, run.state.tick));
            self.shifts.push(shifts + u32::from(tracker.shifted));
        }
        self.events.extend(run.events[first..].iter().map(|e| (e.tick, e.kind.clone(), e.detail.clone())));
    }
    pub fn append(&mut self, mut next: Self) {
        self.hashes.append(&mut next.hashes);
        self.frames.append(&mut next.frames);
        self.jumps.append(&mut next.jumps);
        self.visits.append(&mut next.visits);
        self.rooms.append(&mut next.rooms);
        self.shifts.append(&mut next.shifts);
        self.events.append(&mut next.events);
    }
}

/// The digests of ticks in a row, a few at a time on all threads. That of a large game takes longer
/// than its tick, and a copy of a state shares what the next tick leaves alone.
#[derive(Default)]
pub(super) struct Digests {
    waiting: Vec<world::State>,
    done: Vec<String>,
}
impl Digests {
    const WAITING: usize = 24;
    pub fn add(&mut self, state: &world::State) {
        self.waiting.push(state.clone());
        if self.waiting.len() == Self::WAITING {
            self.finish();
        }
    }
    fn finish(&mut self) {
        self.done.append(&mut world::State::digests(&self.waiting));
        self.waiting.clear();
    }
    /// Those of every state since the last call.
    pub fn take(&mut self) -> Vec<String> {
        self.finish();
        std::mem::take(&mut self.done)
    }
}

/// The stretches from one state to the next. All multiples of it have one.
pub(super) fn every(states: &[State]) -> usize {
    let mut every = 1;
    while states.iter().skip(every - 1).step_by(every).any(State::is_empty) {
        every *= 2;
    }
    every
}

pub(super) type Mark = engine::checkpoint::Mark<Ledger>;

/// One name for each checkpoint of a take, which no other take has unless the two are the same up
/// to there.
pub(super) fn names(program: &str, p: &Project, run: &Run, zones: Option<&RoomTracker>, ticks: u32) -> Result<Vec<String>> {
    // Sequences are documents and takes are routes. The game reads neither.
    let mut game = p.clone();
    game.documents.clear();
    game.routes.clear();
    let mut digest = blake3::Hasher::new();
    // The simulation's name covers the compiled code.
    digest.update(&serde_json::to_vec(&(program, &run.simulation, game,
        run.initial.seed, run.initial.player, zones.map(|t| &t.zones)))?);
    let mut inputs = run.inputs.iter().peekable();
    let mut names = vec![];
    for tick in (STEP..=ticks).step_by(STEP as usize) {
        while let Some((_, commands)) = inputs.next_if(|(at, _)| **at <= tick) {
            digest.update(&serde_json::to_vec(commands)?);
        }
        names.push(format!("{tick:08}-{}", digest.finalize().to_hex()));
    }
    Ok(names)
}

/// The files of one take. Without a folder nothing is kept.
pub(super) struct Shelf {
    folder: Option<PathBuf>,
    names: Vec<String>,
    used: usize,
}
impl Shelf {
    /// `run` holds all inputs of the take.
    pub fn open(folder: Option<&Path>, p: &Project, run: &Run, zones: Option<&RoomTracker>, ticks: u32) -> Result<Self> {
        let Some((folder, program)) = folder.filter(|_| ticks >= STEP).zip(checkpoint::program()) else {
            return Ok(Self { folder: None, names: vec![], used: 0 });
        };
        Ok(Self { folder: Some(folder.into()), names: names(program, p, run, zones, ticks)?, used: 0 })
    }
    /// The checkpoints that are there, without a gap.
    pub fn load(&mut self) -> Vec<Mark> {
        let Some(folder) = &self.folder else { return vec![] };
        let marks: Vec<_> = self.names.iter().map_while(|name| Mark::read(&folder.join(name))).collect();
        self.used = marks.len();
        marks
    }
    /// Keep the next checkpoint. A full disk only costs the next plan some time.
    pub fn keep(&mut self, index: usize, mark: &Mark) {
        let Some(folder) = &self.folder else { return };
        if mark.write(&folder.join(&self.names[index])).is_ok() {
            self.used = self.used.max(index + 1);
        } else {
            self.folder = None;
        }
    }
    /// Keep only every second state of a take, or every fourth and so on, until they fit into
    /// `share`. The ledgers stay. Without them, every later plan would replay the end of a long
    /// take, and without a state it only replays the way from the one before.
    pub fn thin(&self, states: &mut [State], share: u64) {
        let mut bytes = states.iter().map(|s| s.bytes().len() as u64).sum::<u64>();
        let mut every = every(states);
        while bytes > share && every <= 2 * states.len() {
            for (index, state) in states.iter_mut().enumerate().filter(|(i, s)| (i + 1) % every != 0 && !s.is_empty()) {
                bytes -= state.bytes().len() as u64;
                state.clear();
                if let Some(folder) = &self.folder {
                    let _ = checkpoint::strip(&folder.join(&self.names[index]));
                }
            }
            every *= 2;
        }
    }
    /// Remove the files unused for longest. All of this take count as used at
    /// the same time, and then the last ticks go first.
    pub fn trim(&self) {
        let Some(folder) = &self.folder else { return };
        checkpoint::trim(folder, &self.names[..self.used], LIMIT);
    }
}
