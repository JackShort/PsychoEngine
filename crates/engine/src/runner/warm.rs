//! Worlds that stay open between the calls of one process.
//!
//! An entry is found by a digest of everything that makes a run: the project folder, the ID,
//! the revision and the ledger, as the journal has them at that moment. So nothing has to
//! notice a change. A run that another process moved on, or one of another session, has
//! another digest and opens from the journal as before.
use super::*;
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};
use world::Parked;

/// How long a world stays open after its last use.
pub const STAY: Duration = Duration::from_secs(300);
/// An estimate of the bytes of all open worlds. A project counts four times the size of its
/// text and each run in it once more. For a game with 80 MB of text that allowed five runs, and
/// the process took 750 MB with one and 1.35 GB with five. The last run always stays.
const ROOM: u64 = 1 << 30;
const RUNS: usize = if cfg!(test) { 1024 } else { 16 };
/// Opening for less than this is not worth a process that stays.
const SLOW: Duration = Duration::from_millis(500);

pub(super) struct Entry {
    run: (PathBuf, String),
    key: blake3::Hash,
    tree: String,
    text: u64,
    used: Instant,
    parked: Arc<Parked>,
}
/// The last used comes first.
struct Open {
    entries: Vec<Entry>,
    watched: bool,
}
static OPEN: Mutex<Open> = Mutex::new(Open { entries: vec![], watched: false });
static WAITED: AtomicBool = AtomicBool::new(false);

fn open() -> MutexGuard<'static, Open> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}
impl Open {
    fn find(&mut self, fits: impl Fn(&Entry) -> bool) -> Option<Arc<Parked>> {
        let at = self.entries.iter().position(fits)?;
        self.entries[..=at].rotate_right(1);
        self.entries[0].used = Instant::now();
        Some(self.entries[0].parked.clone())
    }
    /// What has to go. The caller drops it without the lock, which can take a while.
    fn trim(&mut self) -> Vec<Entry> {
        let (mut left, mut kept, mut trees) = (ROOM, 0, std::collections::BTreeSet::new());
        self.entries
            .extract_if(.., |e| {
                let cost = if trees.contains(&e.tree) { e.text } else { e.text * 5 };
                let stays = e.used.elapsed() < STAY && kept < RUNS && (kept == 0 || cost <= left);
                if stays {
                    kept += 1;
                    left = left.saturating_sub(cost);
                    trees.insert(e.tree.clone());
                }
                !stays
            })
            .collect()
    }
}
fn key(db: &Db, id: &str, revision: &str, data: &[u8]) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    for part in [db.root.as_os_str().as_encoded_bytes(), id.as_bytes(), revision.as_bytes(), data] {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize()
}
/// What a world opens from: a sealed build or a project tree.
fn source(db: &Db, revision: &str, build: Option<&str>) -> Result<String> {
    build.map_or_else(|| store::tree(&db.sql, revision), |id| Ok(format!("build/{id}")))
}
/// Whether the files of these builds are still what was sealed. If not, opening one says why.
fn sealed<'a>(db: &Db, builds: impl IntoIterator<Item = &'a str>) -> bool {
    builds.into_iter().all(|id| crate::jobs::payloads(db, id).is_ok())
}
/// The run as the last call left it, if the journal still says the same of it.
pub(super) fn find(db: &Db, id: &str, revision: &str, data: &[u8], old: &Saved) -> Option<Run> {
    let key = key(db, id, revision, data);
    let parked = open().find(|e| e.key == key)?;
    let base = old.base();
    let last = old.build.as_deref().filter(|id| base.as_deref() != Some(id));
    sealed(db, base.as_deref().into_iter().chain(last)).then(|| parked.open().ok())?
}
/// Tick 0 of a sealed build or a project tree whose world is open.
pub(super) fn start(db: &Db, revision: &str, build: Option<&str>, seed: Option<u32>, seat: u8) -> Result<Option<Run>> {
    let tree = source(db, revision, build)?;
    let parked = open().find(|e| e.tree == tree);
    Ok(parked.filter(|_| sealed(db, build)).and_then(|p| p.start(seed.unwrap_or(p.template().game.seed), seat).ok()))
}
/// Keep the world of a run whose ledger the journal has as `data`. No other run starts from
/// one that was `patched`, because what is open is not what its first tick had.
pub(super) fn hold(db: &Db, id: &str, live: &Live, data: &[u8], patched: bool) {
    let epochs = live.run.epochs().len() as u64;
    let patched = patched || epochs > 0;
    let from = live.base_build.as_deref().or(live.build.as_deref());
    let Ok(text) = store::tree(&db.sql, &live.revision).and_then(|tree| store::tree_size(&db.sql, &tree)) else { return };
    let Ok(tree) = (if patched { Ok(format!("run/{id}")) } else { source(db, &live.revision, from) }) else { return };
    // A patched run also holds the worlds from before each patch, to go back to.
    let (text, parked) = (text * (1 + epochs), live.run.park());
    let entry = Entry {
        run: (db.root.clone(), id.to_owned()),
        key: key(db, id, &live.revision, data),
        tree,
        text,
        used: Instant::now(),
        parked: Arc::new(parked),
    };
    let mut open = open();
    let mut old: Vec<_> = open.entries.extract_if(.., |e| e.run == entry.run).collect();
    open.entries.insert(0, entry);
    old.extend(open.trim());
    if !open.watched {
        open.watched = std::thread::Builder::new().name("open worlds".into()).spawn(watch).is_ok();
    }
    drop(open);
}
fn watch() {
    loop {
        std::thread::sleep(STAY / 10);
        let mut open = open();
        let old = open.trim();
        open.watched = !open.entries.is_empty();
        let done = !open.watched;
        drop(open);
        drop(old);
        if done {
            return;
        }
    }
}
/// Note how long a call waited for its world.
pub(super) fn waited(since: Instant) {
    if since.elapsed() >= SLOW {
        WAITED.store(true, Ordering::Relaxed);
    }
}
/// Whether this process has an open world, and waited long for it if that has to be so.
pub fn worth_it(always: bool) -> bool {
    (always || WAITED.load(Ordering::Relaxed)) && !open().entries.is_empty()
}
/// Whether the world of a run is open.
#[cfg(test)]
pub(super) fn holds(root: &std::path::Path, id: &str) -> bool {
    open().entries.iter().any(|e| e.run.0 == root && e.run.1 == id)
}
/// Take the open worlds of a project, and give some back.
#[cfg(test)]
pub(super) fn swap(root: &std::path::Path, other: Vec<Entry>) -> Vec<Entry> {
    let mut open = open();
    let old = open.entries.extract_if(.., |e| e.run.0 == root).collect();
    open.entries.extend(other);
    old
}
