//! The pages of geometry that the previews of a project show, in one folder for all its cooks.
//!
//! A page has its contents for a name, see `art::scene::Page::by_contents`. A cook writes the ones
//! that no cook before it had, a few hundred of twenty thousand after a change to one model. That
//! matters most on Windows, where each file takes up to 1.5 ms to make and a second name as long.
//!
//! No link leads here. The manifest of a stage says that its pages are in this folder, so
//! removing a stage or a cook, by hand or by the engine, never reaches a page.
//!
//! Several engines may use the folder at once, without a lock:
//! - The time of a page is always a whole hour. It is set once the drive has all of the page, so a
//!   file with another time isn't finished, or another program wrote into it. Then the contents
//!   are checked before anybody uses the page. To write under another name and rename says the
//!   same and takes Windows five times as long, 5.7 instead of 1 ms a page.
//! - Only a file that is there and not as it should be is replaced by renaming, because the engine
//!   that is still writing it may have it open.
//! - `prune` takes only pages that no cook lists and whose time is over a day old. A cook that
//!   finds a page with half of that behind it renews the time first, so it has half a day to
//!   finish its list.
use crate::{pack, project};
use anyhow::{Context, Result};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Beside the folders of the stages and of the cooks.
pub(super) const FOLDER: &str = "preview-pages";
const HOUR: Duration = Duration::from_secs(60 * 60);
/// A time says up to an hour more than has passed.
const OLD: Duration = Duration::from_secs(25 * 60 * 60);

pub(super) struct Pages(PathBuf);
impl Pages {
    /// Those of the project that has this folder of stages or cooks.
    pub fn beside(folder: &Path) -> Self {
        Self(folder.with_file_name(FOLDER))
    }
    /// The file name of a page that belongs here. `foundation.mesh` and the few other pages with a
    /// fixed name stay with their cook.
    pub fn name(file: &str) -> Option<&str> {
        let name = file.rsplit('/').next()?;
        let digest = contents(name.strip_suffix(".mesh")?);
        (digest.len() == 32 && digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(name)
    }
    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        fs::read(self.0.join(name))
    }
    /// Size and time of every file. On Windows they come with the list of the folder.
    fn list(&self) -> HashMap<String, (u64, SystemTime)> {
        let one = |item: fs::DirEntry| {
            let meta = item.metadata().ok().filter(|m| m.is_file())?;
            Some((item.file_name().into_string().ok()?, (meta.len(), meta.modified().ok()?)))
        };
        fs::read_dir(&self.0).into_iter().flatten().flatten().filter_map(one).collect()
    }
    /// Make sure that these pages are there. Those that are found are compared in full, which
    /// takes under a second for 20,000.
    pub fn store<B: AsRef<[u8]> + Sync>(&self, pages: &[(&str, B)]) -> Result<()> {
        fs::create_dir_all(&self.0)?;
        let there = self.list();
        pack::each(pages, |(name, data)| {
            let (path, data) = (self.0.join(name), data.as_ref());
            let found = there.get(*name).is_some_and(|&(bytes, time)| {
                bytes == data.len() as u64 && ours(time) && fs::read(&path).is_ok_and(|had| had == data)
                    && (age(time) < OLD / 2 || renew(&path).is_ok())
            });
            if found { Ok(()) } else { write(&path, data).with_context(|| format!("write {}", path.display())) }
        })?;
        pages.last().map_or(Ok(()), |(name, _)| project::settle(&self.0.join(name)))
    }
    /// Whether all these pages are there and whole.
    pub fn hold<'a>(&self, wanted: impl IntoIterator<Item = (&'a str, u64)>) -> bool {
        let mut there = None;
        let mut doubtful = vec![];
        let listed = wanted.into_iter().all(|(name, bytes)| {
            let found = there.get_or_insert_with(|| self.list()).get(name).filter(|f| f.0 == bytes);
            if found.is_some_and(|f| !ours(f.1)) {
                doubtful.push(name);
            }
            found.is_some()
        });
        listed && pack::each(&doubtful, |name| {
            anyhow::ensure!(contents(name).starts_with(&world::digest(&self.read(name)?)[..32]), "changed page {name}");
            Ok(renew(&self.0.join(name))?)
        }).is_ok()
    }
    /// Remove the old pages that nobody lists. `listed` is asked after the folder was read, and
    /// without an answer everything stays.
    pub fn prune(&self, listed: impl FnOnce() -> Option<HashSet<String>>) {
        let old = self.list().into_iter().filter(|(_, (_, time))| age(*time) > OLD).map(|(name, _)| name).collect::<Vec<_>>();
        if old.is_empty() {
            return;
        }
        let Some(listed) = listed() else { return };
        for path in old.into_iter().filter(|name| !listed.contains(name)).map(|name| self.0.join(name)) {
            // A cook may have renewed it since.
            if fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|time| age(time) > OLD) {
                let _ = fs::remove_file(path);
            }
        }
    }
}
/// What the name of a page says of its contents.
fn contents(name: &str) -> &str {
    name.strip_prefix(art::scene::foundation::PREFIX).unwrap_or(name)
}
/// Zero for a time that is still to come, so such a page stays.
fn age(time: SystemTime) -> Duration {
    time.elapsed().unwrap_or_default()
}
fn ours(time: SystemTime) -> bool {
    time.duration_since(UNIX_EPOCH).is_ok_and(|t| t.subsec_nanos() == 0 && t.as_secs().is_multiple_of(HOUR.as_secs()))
}
fn this_hour() -> SystemTime {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    UNIX_EPOCH + Duration::from_secs(now - now % HOUR.as_secs())
}
fn renew(path: &Path) -> io::Result<()> {
    let mut how = fs::OpenOptions::new();
    how.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        how.access_mode(windows_sys::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES);
    }
    how.open(path)?.set_modified(this_hour())
}
fn fill(mut file: fs::File, data: &[u8]) -> Result<()> {
    use io::Write;
    file.write_all(data)?;
    project::hand_over(&file)?;
    Ok(file.set_modified(this_hour())?)
}
fn write(path: &Path, data: &[u8]) -> Result<()> {
    let new = |path: &Path| fs::OpenOptions::new().create_new(true).write(true).open(path);
    match new(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        file => return fill(file?, data),
    }
    let draft = project::beside(path)?;
    let done = new(&draft).map_err(Into::into).and_then(|file| fill(file, data)).and_then(|()| Ok(fs::rename(&draft, path)?));
    if done.is_err() {
        let _ = fs::remove_file(&draft);
        // Another engine may have brought the same page at the same time.
        if fs::metadata(path).is_ok_and(|m| m.len() == data.len() as u64 && m.modified().is_ok_and(ours)) {
            return Ok(());
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("engine-pages-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
        fn set(&self, name: &str, time: SystemTime) {
            fs::File::options().write(true).open(self.0.join(FOLDER).join(name)).unwrap().set_modified(time).unwrap();
        }
        fn time(&self, name: &str) -> SystemTime {
            fs::metadata(self.0.join(FOLDER).join(name)).unwrap().modified().unwrap()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn made(from: std::ops::Range<u32>) -> Vec<(String, Vec<u8>)> {
        from.map(|i| {
            let data = i.to_le_bytes().repeat(300);
            (format!("{}.mesh", &world::digest(&data)[..32]), data)
        }).collect()
    }
    fn refer(pages: &[(String, Vec<u8>)]) -> Vec<(&str, &Vec<u8>)> {
        pages.iter().map(|(name, data)| (name.as_str(), data)).collect()
    }
    fn sizes(pages: &[(String, Vec<u8>)]) -> Vec<(&str, u64)> {
        pages.iter().map(|(name, data)| (name.as_str(), data.len() as u64)).collect()
    }

    #[test]
    fn only_pages_named_by_their_contents_belong_here() {
        let name = "0123456789abcdef0123456789abcdef.mesh";
        assert_eq!(Pages::name(&format!("levels/ab/scenery/{name}")), Some(name));
        let part = format!("foundation-{name}");
        assert_eq!(Pages::name(&format!("scenery/{part}")), Some(&part[..]));
        for other in ["scenery/foundation.mesh", "scenery/foundation-.mesh", "scenery/models-32.mesh", &name[1..], "0123456789ABCDEF0123456789abcdef.mesh", "0123456789abcdef0123456789abcdef.mat"] {
            assert_eq!(Pages::name(other), None, "{other}");
        }
    }

    #[test]
    fn a_page_is_written_once_and_a_damaged_one_again() {
        let dir = Folder::new("store");
        let pages = Pages::beside(&dir.0.join("preview-cache"));
        let all = made(0..40);
        assert!(pages.hold([]) && !pages.hold(sizes(&all)));
        pages.store(&refer(&all[..30])).unwrap();
        assert!(pages.hold(sizes(&all[..30])) && !pages.hold(sizes(&all)));
        // A recent page is left alone, and one with half its time behind it lasts longer.
        let (recent, tired) = (this_hour() - 3 * HOUR, this_hour() - 20 * HOUR);
        dir.set(&all[0].0, recent);
        dir.set(&all[1].0, tired);
        pages.store(&refer(&all)).unwrap();
        assert_eq!(dir.time(&all[0].0), recent);
        assert!(dir.time(&all[1].0) >= this_hour() - HOUR);
        assert_eq!(pages.list().len(), 40);

        let path = |i: usize| dir.0.join(FOLDER).join(&all[i].0);
        let damage: [&dyn Fn(); 3] = [
            &|| fs::remove_file(path(2)).unwrap(),
            &|| fs::write(path(3), b"cut").unwrap(),
            // As long as before, with one byte that differs.
            &|| fs::write(path(4), { let mut data = all[4].1.clone(); data[9] ^= 1; data }).unwrap(),
        ];
        for harm in damage {
            harm();
            assert!(!pages.hold(sizes(&all)));
            pages.store(&refer(&all)).unwrap();
            assert!(pages.hold(sizes(&all)));
        }
        // Damage that left the time alone goes with the next cook.
        let time = dir.time(&all[6].0);
        fs::write(path(6), vec![1; all[6].1.len()]).unwrap();
        dir.set(&all[6].0, time);
        pages.store(&refer(&all)).unwrap();
        for (name, data) in &all {
            assert_eq!(&pages.read(name).unwrap(), data);
        }
        // Another program that writes the same bytes does no harm. It is noticed and looked at once.
        fs::write(path(5), &all[5].1).unwrap();
        assert!(!ours(dir.time(&all[5].0)));
        assert!(pages.hold(sizes(&all)) && ours(dir.time(&all[5].0)));
    }

    #[test]
    fn only_old_pages_that_nobody_lists_go() {
        let dir = Folder::new("prune");
        let pages = Pages::beside(&dir.0.join("preview-cache"));
        let all = made(0..5);
        pages.store(&refer(&all)).unwrap();
        // An engine that was stopped left it.
        fs::write(dir.0.join(FOLDER).join("broken.tmp.1.2.3"), b"half").unwrap();
        pages.prune(|| panic!("nothing is old"));
        for name in [&all[0].0, &all[1].0, &all[2].0, "broken.tmp.1.2.3"] {
            dir.set(name, this_hour() - 30 * HOUR);
        }
        // Without the lists nothing goes.
        pages.prune(|| None);
        assert_eq!(pages.list().len(), 6);
        // One is listed. Another is found by a cook that starts while the lists are read.
        pages.prune(|| {
            pages.store(&refer(&all[1..2])).unwrap();
            Some([all[0].0.clone()].into())
        });
        let mut left = pages.list().into_keys().collect::<Vec<_>>();
        let mut want = [0, 1, 3, 4].map(|i| all[i].0.clone()).to_vec();
        (left.sort(), want.sort());
        assert_eq!(left, want);
    }

    #[test]
    fn several_engines_may_bring_the_same_pages_at_once() {
        let dir = Folder::new("crowd");
        let pages = Pages::beside(&dir.0.join("preview-cache"));
        let all = made(0..200);
        std::thread::scope(|s| (0..6).for_each(|_| { s.spawn(|| pages.store(&refer(&all)).unwrap()); }));
        assert!(pages.hold(sizes(&all)));
        assert_eq!(pages.list().len(), 200, "no draft is left");
    }

    #[test]
    fn a_page_that_is_still_written_is_not_taken_for_a_whole_one() {
        let dir = Folder::new("half");
        let pages = Pages::beside(&dir.0.join("preview-cache"));
        let all = made(1..2);
        let path = dir.0.join(FOLDER).join(&all[0].0);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // It already has its length and not yet all its contents.
        let other = fs::File::create_new(&path).unwrap();
        other.set_len(all[0].1.len() as u64).unwrap();
        assert!(!pages.hold(sizes(&all)));
        // Whoever needs it meanwhile brings a whole one, and the first engine goes on undisturbed.
        pages.store(&refer(&all)).unwrap();
        assert!(pages.hold(sizes(&all)));
        fill(other, &all[0].1).unwrap();
        assert_eq!(pages.read(&all[0].0).unwrap(), all[0].1);
        assert!(pages.hold(sizes(&all)));
        assert_eq!(pages.list().len(), 1);
    }
}
