//! Files that spare a replay. Each holds the state of a run at one tick, and what its
//! user has to know of the ticks before it.
//!
//! Their names cover the program, so another build never finds them. A file starts with a
//! digest of its name and contents. One that is damaged, cut off or copied over another
//! counts as missing.
use crate::store;
use anyhow::{Context, Result};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::OnceLock,
    time::SystemTime,
};
use world::Run;

const DIGEST: usize = 32;

pub struct Mark<L> {
    pub ledger: L,
    pub state: State,
}
/// What `Run::resume` takes, compressed as zlib. Empty if only the ledger was kept.
pub struct State(Vec<u8>);
impl State {
    pub fn of(run: &Run) -> Result<Self> {
        Ok(Self(pack(&run.saved().map_err(anyhow::Error::msg)?)?))
    }
    pub fn saved(&self) -> Result<Vec<u8>> {
        unpack(&self.0)
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn clear(&mut self) {
        self.0 = Vec::new();
    }
}
pub(crate) fn pack(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut out = ZlibEncoder::new(Vec::new(), Compression::fast());
    out.write_all(bytes)?;
    Ok(out.finish()?)
}
pub(crate) fn unpack(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    ZlibDecoder::new(bytes).read_to_end(&mut out)?;
    Ok(out)
}
/// Covers the name too, so a file copied over another is noticed.
fn seal(path: &Path, body: &[u8]) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    hash.update(path.file_name().unwrap_or_default().as_encoded_bytes());
    hash.update(body).finalize()
}
/// Other processes read here, so a file appears complete or not at all. It is not
/// flushed: one that a power failure cuts off fails its digest.
pub(crate) fn put(path: &Path, body: &[u8]) -> Result<()> {
    let part = path.with_extension(format!("{}.part", std::process::id()));
    let done = fs::write(&part, [seal(path, body).as_bytes(), body].concat())
        .and_then(|()| fs::rename(&part, path));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    Ok(done?)
}
/// What `put` wrote there, if the file is whole.
pub(crate) fn get(path: &Path) -> Option<Vec<u8>> {
    let mut data = fs::read(path).ok()?;
    let (digest, body) = data.split_at_checked(DIGEST)?;
    if seal(path, body).as_bytes() != digest {
        return None;
    }
    data.drain(..DIGEST);
    Some(data)
}
/// Take the state out of a file and leave the ledger.
pub fn strip(path: &Path) -> Result<()> {
    let body = get(path).context("damaged file")?;
    let (size, _) = body.split_first_chunk::<4>().context("short file")?;
    put(path, body.get(..4 + u32::from_le_bytes(*size) as usize).context("short file")?)
}
impl<L: DeserializeOwned> Mark<L> {
    pub fn read(path: &Path) -> Option<Self> {
        let data = get(path)?;
        let (size, body) = data.split_first_chunk::<4>()?;
        let (ledger, state) = body.split_at_checked(u32::from_le_bytes(*size) as usize)?;
        Some(Self { ledger: serde_json::from_slice(&unpack(ledger).ok()?).ok()?, state: State(state.into()) })
    }
}
impl<L: Serialize> Mark<L> {
    pub fn write(&self, path: &Path) -> Result<()> {
        if let Some(folder) = path.parent() {
            store::private_dir(folder)?;
        }
        let ledger = pack(&serde_json::to_vec(&self.ledger)?)?;
        put(path, &[&u32::try_from(ledger.len())?.to_le_bytes(), &ledger[..], &self.state.0].concat())
    }
}
/// Count a file as used now.
pub fn touch(path: &Path) {
    touch_at(path, SystemTime::now());
}
fn touch_at(path: &Path, time: SystemTime) {
    let _ = fs::File::options().write(true).open(path).and_then(|f| f.set_modified(time));
}
/// Count `names` as used now, then remove the files unused for longest until `limit` bytes
/// are left. Of files with one time, the last by name go first.
pub fn trim(folder: &Path, names: &[String], limit: u64) {
    let now = SystemTime::now();
    for name in names {
        touch_at(&folder.join(name), now);
    }
    let _ = crate::preview::prune_dir(folder, usize::MAX, limit, &[]);
}

/// The program's own file. A rebuilt engine may replace it while this one still runs, so it
/// is opened at the start and read when it is first needed.
static PROGRAM: OnceLock<Option<fs::File>> = OnceLock::new();
pub fn pin() -> Option<&'static fs::File> {
    PROGRAM.get_or_init(|| fs::File::open(std::env::current_exe().ok()?).ok()).as_ref()
}
/// A digest of the running program.
pub fn program() -> Option<&'static str> {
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
