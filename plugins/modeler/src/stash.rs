//! Slow results that outlive a command. They lie in `.engine/models` of the
//! project, each under a digest of everything it was made from, and whatever
//! was not used for the longest time goes first. Any file may be deleted at
//! any time, and one that is damaged counts as missing.
use crate::kernel::keep::Keep;
use engine::{project, store};
use std::{fs, path::PathBuf, sync::OnceLock, time::SystemTime};

const FOLDER: &str = ".engine/models";
/// All of them together, and one alone.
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
        for part in [program(), kind.as_bytes(), from] {
            h.update(&(part.len() as u64).to_le_bytes()).update(part);
        }
        Some(self.folder.as_ref()?.join(format!("{kind}-{}", h.finalize().to_hex())))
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
        Some(all)
    }
    fn put(&self, kind: &str, from: &[u8], mut made: Vec<u8>) {
        let Some(path) = self.path(kind, from).filter(|_| made.len() <= LARGEST) else { return };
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
        let mut all: Vec<(SystemTime, u64, PathBuf)> =
            list.flatten().filter_map(|e| e.metadata().ok().filter(fs::Metadata::is_file).map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path()))).collect();
        all.sort();
        let mut size: u64 = all.iter().map(|e| e.1).sum();
        for (_, len, path) in all {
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
            stash.put("n", k, vec![0; 100]);
            let at = SystemTime::now() - std::time::Duration::from_secs(age);
            fs::File::options().write(true).open(stash.path("n", k).unwrap()).unwrap().set_modified(at).unwrap();
        }
        // Used just now, so the second is the oldest.
        assert!(stash.get("n", b"1").is_some());
        stash.trim(300);
        assert_eq!([b"1", b"2", b"3"].map(|k| stash.get("n", k).is_some()), [true, false, true]);
    }
}
