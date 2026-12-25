//! Slow results that outlive a command. They lie in `.engine/models` of the
//! project, each under a digest of everything it was made from. When there are
//! too many, those that another version of the program wrote go first, since
//! nothing reads them any more, and then whatever was not used for the longest
//! time. Any file may be deleted at any time, and one that is damaged counts
//! as missing.
use crate::kernel::keep::Keep;
use engine::{project, store};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    sync::OnceLock,
    time::SystemTime,
};

const FOLDER: &str = ".engine/models";
/// All of them together, and one alone, as they lie on the disk.
const MOST: u64 = 384 << 20;
const LARGEST: usize = 96 << 20;

/// None of its faults stop a build: it is only slower without.
#[derive(Clone, Default)]
pub struct Stash {
    folder: Option<PathBuf>,
}
/// The program that is running. Another one may compute the same differently.
fn program() -> &'static [u8] {
    static PROGRAM: OnceLock<Vec<u8>> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let mut out = env!("CARGO_PKG_VERSION").as_bytes().to_vec();
        if let Some(m) = std::env::current_exe().ok().and_then(|p| fs::metadata(p).ok()) {
            out.extend(m.len().to_le_bytes());
            let made = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
            out.extend(made.map_or(0, |t| t.as_nanos()).to_le_bytes());
        }
        out
    })
}
/// What the names of its files have in common.
fn tag() -> &'static str {
    static TAG: OnceLock<String> = OnceLock::new();
    TAG.get_or_init(|| blake3::hash(program()).to_hex()[..12].to_owned())
}
impl Stash {
    pub fn of(root: &std::path::Path) -> Self {
        let open = || {
            let folder = project::local(root, FOLDER).ok()?;
            store::private_dir(&folder).ok()?;
            Some(folder)
        };
        Self { folder: open() }
    }
    fn path(&self, kind: &str, from: &[u8]) -> Option<PathBuf> {
        let mut h = blake3::Hasher::new();
        for part in [kind.as_bytes(), from] {
            h.update(&(part.len() as u64).to_le_bytes()).update(part);
        }
        Some(self.folder.as_ref()?.join(format!("{kind}-{}-{}", tag(), h.finalize().to_hex())))
    }
}
impl Keep for Stash {
    fn get(&self, kind: &str, from: &[u8]) -> Option<Vec<u8>> {
        let path = self.path(kind, from)?;
        let mut all = fs::read(&path).ok()?;
        let own = all.split_off(all.len().checked_sub(32)?);
        if blake3::hash(&all).as_bytes()[..] != own {
            _ = fs::remove_file(&path);
            return None;
        }
        // The time says when it was used last.
        _ = fs::File::options().write(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
        let mut out = vec![];
        DeflateDecoder::new(&all[..]).read_to_end(&mut out).ok()?;
        Some(out)
    }
    fn put(&self, kind: &str, from: &[u8], made: Vec<u8>) {
        let Some(path) = self.path(kind, from) else { return };
        // The quickest setting. Lists of points and numbers shrink to a third.
        let mut small = DeflateEncoder::new(vec![], Compression::fast());
        let Some(mut made) = small.write_all(&made).and_then(|()| small.finish()).ok().filter(|s| s.len() <= LARGEST) else { return };
        let own = blake3::hash(&made);
        made.extend(own.as_bytes());
        // Several commands may write the same at once.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let turn = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let part = path.with_extension(format!("{}-{turn}.part", std::process::id()));
        if fs::write(&part, made).and_then(|()| fs::rename(&part, &path)).is_err() {
            _ = fs::remove_file(&part);
        }
        self.trim(MOST);
    }
}
impl Stash {
    fn trim(&self, most: u64) {
        let Some(list) = self.folder.as_ref().and_then(|f| fs::read_dir(f).ok()) else { return };
        let ours = |e: &fs::DirEntry| e.file_name().to_string_lossy().contains(&format!("-{}-", tag()));
        let mut all: Vec<(bool, SystemTime, u64, PathBuf)> =
            list.flatten().filter_map(|e| e.metadata().ok().filter(fs::Metadata::is_file).map(|m| (ours(&e), m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path()))).collect();
        all.sort();
        let mut size: u64 = all.iter().map(|e| e.2).sum();
        for (_, _, len, path) in all {
            if size <= most {
                break;
            }
            size -= len;
            _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::keep::{Pack, Unpack};

    #[test]
    fn it_gives_back_what_it_got_and_forgets_the_oldest() {
        let lab = crate::tests::Lab::new();
        let stash = Stash::of(&lab.project_root());
        assert_eq!(stash.get("a", b"one"), None);
        let mut p = Pack::default();
        p.text("two words").list(&[1.5f32, -0.]).list::<[u32; 3]>(&[]).count(7);
        stash.put("a", b"one", p.0.clone());
        assert!(stash.get("b", b"one").is_none() && stash.get("a", b"two").is_none());
        let back = stash.get("a", b"one").unwrap();
        let mut u = Unpack(&back);
        assert_eq!((u.text().unwrap().as_str(), u.list::<u32>().unwrap()), ("two words", vec![1.5f32.to_bits(), (-0f32).to_bits()]));
        assert_eq!((u.list::<[u32; 3]>().unwrap().len(), u.count(), u.count()), (0, Some(7), None));

        // A damaged file counts as missing.
        let path = stash.path("a", b"one").unwrap();
        let mut all = fs::read(&path).unwrap();
        all[3] ^= 1;
        fs::write(&path, all).unwrap();
        assert!(stash.get("a", b"one").is_none() && !path.exists());

        for (k, age) in [(b"1", 30), (b"2", 20), (b"3", 10)] {
            stash.put("n", k, k.repeat(100));
            let at = SystemTime::now() - std::time::Duration::from_secs(age);
            fs::File::options().write(true).open(stash.path("n", k).unwrap()).unwrap().set_modified(at).unwrap();
        }
        let size = |k: &[u8]| fs::metadata(stash.path("n", k).unwrap()).unwrap().len();
        let three = size(b"1") + size(b"2") + size(b"3");
        // Used just now, so the second is the oldest.
        assert_eq!(stash.get("n", b"1"), Some(b"1".repeat(100)));
        // What another version left goes before all of these, however new.
        let folder = stash.folder.clone().unwrap();
        let (left, old) = (folder.join("n-0123456789ab-77"), folder.join("ground-77"));
        [&left, &old].into_iter().for_each(|p| fs::write(p, [0; 100]).unwrap());
        stash.trim(three);
        assert!(!left.exists() && !old.exists());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
        stash.trim(three - 1);
        assert_eq!([b"1", b"2", b"3"].map(|k| stash.get("n", k).is_some()), [true, false, true]);
    }

    /// Most of a mask is all or nothing.
    #[test]
    fn what_repeats_takes_little_room() {
        let lab = crate::tests::Lab::new();
        let stash = Stash::of(&lab.project_root());
        let mut p = Pack::default();
        p.list(&(0..40_000u32).map(|i| if i % 1000 < 900 { 0. } else { (i % 1000 - 900) as f32 / 100. }).collect::<Vec<f32>>());
        stash.put("a", b"net", p.0.clone());
        let size = fs::metadata(stash.path("a", b"net").unwrap()).unwrap().len() as usize;
        assert!(size * 5 < p.0.len(), "{size} of {}", p.0.len());
        assert_eq!(stash.get("a", b"net"), Some(p.0));
    }
}
