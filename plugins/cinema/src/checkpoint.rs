//! The state of a take every two seconds, with what every plan needs to know
//! of the ticks before it. A plan reads these files instead of replaying the
//! recording, then replays only the stretches that its shots show.
//!
//! A file is named by its tick and a digest of the program, the game, its
//! seed and every input up to that tick, so nothing else ever finds it. It
//! starts with a digest of its contents. A damaged one counts as missing, and
//! so do all after it.
use super::*;
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::{
    io::{Read, Write},
    sync::OnceLock,
    time::SystemTime,
};
use world::{Run, audio::{RoomPose, RoomTracker}};

/// Ticks between two checkpoints.
pub(super) const STEP: u32 = 120;
/// Bytes a project keeps for all its takes.
const LIMIT: u64 = 256 << 20;
const DIGEST: usize = 32;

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
    /// Add the tick that `run` is at. Its events start at `first`.
    pub fn note(&mut self, run: &Run, first: usize, tracker: Option<&mut RoomTracker>, shifts: u32) {
        self.hashes.push(run.state.digest());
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

/// A compressed state, and the ledger of the ticks since the last checkpoint.
pub(super) struct Mark {
    pub ledger: Ledger,
    pub state: State,
}
pub(super) struct State(Vec<u8>);
impl State {
    pub fn of(run: &Run) -> Result<Self> {
        Ok(Self(pack(&run.state)?))
    }
    pub fn resume(&self, run: &mut Run) -> Result<()> {
        run.resume(&unpack(&self.0)?).map_err(anyhow::Error::msg)
    }
}
fn pack(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut out = ZlibEncoder::new(Vec::new(), Compression::fast());
    out.write_all(&serde_json::to_vec(value)?)?;
    Ok(out.finish()?)
}
fn unpack(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    ZlibDecoder::new(bytes).read_to_end(&mut out)?;
    Ok(out)
}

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
        let Some((folder, program)) = folder.filter(|_| ticks >= STEP).zip(program()) else {
            return Ok(Self { folder: None, names: vec![], used: 0 });
        };
        Ok(Self { folder: Some(folder.into()), names: names(program, p, run, zones, ticks)?, used: 0 })
    }
    /// The checkpoints that are there, without a gap.
    pub fn load(&mut self) -> Vec<Mark> {
        let Some(folder) = &self.folder else { return vec![] };
        let marks: Vec<_> = self.names.iter().map_while(|name| read(&folder.join(name))).collect();
        self.used = marks.len();
        marks
    }
    /// Keep the next checkpoint. A full disk only costs the next plan some time.
    pub fn keep(&mut self, index: usize, mark: &Mark) {
        let Some(folder) = &self.folder else { return };
        if store::private_dir(folder).and_then(|()| write(&folder.join(&self.names[index]), mark)).is_ok() {
            self.used = self.used.max(index + 1);
        } else {
            self.folder = None;
        }
    }
    /// Remove the files unused for longest. All of this take count as used at
    /// the same time, and then the last ticks go first.
    pub fn trim(&self) {
        let Some(folder) = &self.folder else { return };
        let now = SystemTime::now();
        for name in &self.names[..self.used] {
            let _ = fs::File::options().write(true).open(folder.join(name)).and_then(|f| f.set_modified(now));
        }
        let _ = engine::preview::prune_dir(folder, usize::MAX, LIMIT, &[]);
    }
}
/// Covers the name too, so a file copied over another is noticed.
fn seal(path: &Path, body: &[u8]) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    hash.update(path.file_name().unwrap_or_default().as_encoded_bytes());
    hash.update(body).finalize()
}
fn read(path: &Path) -> Option<Mark> {
    let data = fs::read(path).ok()?;
    let (digest, body) = data.split_at_checked(DIGEST)?;
    if seal(path, body).as_bytes() != digest {
        return None;
    }
    let (size, body) = body.split_first_chunk::<4>()?;
    let (ledger, state) = body.split_at_checked(u32::from_le_bytes(*size) as usize)?;
    Some(Mark { ledger: serde_json::from_slice(&unpack(ledger).ok()?).ok()?, state: State(state.into()) })
}
/// Other processes read here, so a file appears complete or not at all. It is
/// not flushed: one that a power failure cuts off fails its digest.
fn write(path: &Path, mark: &Mark) -> Result<()> {
    let ledger = pack(&mark.ledger)?;
    let body = [&u32::try_from(ledger.len())?.to_le_bytes(), &ledger[..], &mark.state.0].concat();
    let part = path.with_extension(format!("{}.part", std::process::id()));
    let done = fs::write(&part, [seal(path, &body).as_bytes(), &body[..]].concat())
        .and_then(|()| fs::rename(&part, path));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    Ok(done?)
}

/// The program's own file. A rebuilt engine may replace it while this one
/// still runs, so it is opened at the start and read when it is first needed.
static PROGRAM: OnceLock<Option<fs::File>> = OnceLock::new();
pub(super) fn pin() -> Option<&'static fs::File> {
    PROGRAM.get_or_init(|| fs::File::open(std::env::current_exe().ok()?).ok()).as_ref()
}
fn program() -> Option<&'static str> {
    static DIGEST: OnceLock<Option<String>> = OnceLock::new();
    DIGEST.get_or_init(|| {
        let mut hash = blake3::Hasher::new();
        let (mut file, mut block) = (pin()?, vec![0; 1 << 20]);
        loop {
            match file.read(&mut block).ok()? {
                0 => break,
                n => hash.update(&block[..n]),
            };
        }
        Some(hash.finalize().to_hex().to_string())
    }).as_deref()
}
