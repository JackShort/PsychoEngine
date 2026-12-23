//! The temporary folder that one cook writes to, `cook-<process>-<nanoseconds>`.
//!
//! An engine that is killed cannot remove its folder, so each cook first
//! removes those whose engine has ended. The folder holds a file that its
//! engine keeps locked. The system releases the lock when the process ends,
//! however it ends, and unlike a process ID a lock cannot pass to another one.
use anyhow::Result;
use std::{
    fs::{self, File},
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const LOCK: &str = "cook.lock";
/// Older engines, and temporary folders that cannot lock, leave no lock. Then
/// the process ID has to do, and it says nothing about a process in another
/// container that shares the folder. No cook takes this long.
const UNLOCKED_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// By now the process with this ID is another program that was given the same
/// number.
const REUSED_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub(super) struct CookFolder {
    path: PathBuf,
    lock: Option<File>,
}
impl CookFolder {
    pub fn new(root: &Path) -> Result<Self> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
        sweep(root, now);
        let path = root.join(format!("cook-{}-{}", std::process::id(), now.as_nanos()));
        fs::create_dir(&path)?;
        let mut folder = Self { path, lock: None };
        // It gets its name once it is locked, so nobody finds it unlocked
        // while this process runs.
        let unnamed = folder.path.join("cook.lock.new");
        let file = File::create(&unnamed)?;
        if file.try_lock().is_ok() {
            fs::rename(&unnamed, folder.path.join(LOCK))?;
            folder.lock = Some(file);
        } else {
            drop(file);
            fs::remove_file(&unnamed)?;
        }
        Ok(folder)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for CookFolder {
    fn drop(&mut self) {
        // Windows may not remove a folder with an open file.
        self.lock = None;
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Remove what ended engines left in `root`. What cannot be read or removed
/// stays, since it must not stop a cook.
fn sweep(root: &Path, now: Duration) {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some((process, stamp)) = name.to_str().and_then(owner) else { continue };
        // `file_type` does not follow a link.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let age = now.as_nanos().saturating_sub(stamp);
            let ended = age > UNLOCKED_AGE.as_nanos() && !running(process);
            remove_abandoned(&entry.path(), ended || age > REUSED_AGE.as_nanos());
        }
    }
}
/// The process and time in a cook folder's name, if it is exactly one.
fn owner(name: &str) -> Option<(u32, u128)> {
    let (process, stamp) = name.strip_prefix("cook-")?.split_once('-')?;
    let (process, stamp) = (process.parse().ok()?, stamp.parse().ok()?);
    (process != 0 && name == format!("cook-{process}-{stamp}")).then_some((process, stamp))
}
/// Remove `path` if this can take its lock, or if it has none and `ended`.
fn remove_abandoned(path: &Path, ended: bool) {
    let lock = match File::open(path.join(LOCK)) {
        Ok(file) if file.try_lock().is_ok() => Some(file),
        Err(e) if e.kind() == ErrorKind::NotFound && ended => None,
        _ => return,
    };
    // The lock goes last. A sweep that is killed half way leaves a folder that
    // the next one still knows to be abandoned.
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        if entry.file_name() != LOCK {
            let _ = match entry.file_type() {
                Ok(kind) if kind.is_dir() => fs::remove_dir_all(entry.path()),
                _ => fs::remove_file(entry.path()),
            };
        }
    }
    drop(lock);
    let _ = fs::remove_dir_all(path);
}

/// Whether a process has this ID now. It says so when it cannot tell.
#[cfg(unix)]
fn running(process: u32) -> bool {
    // Zero and negative numbers name process groups.
    let Some(process) = i32::try_from(process).ok().filter(|p| *p > 0) else { return true };
    // SAFETY: signal 0 is not sent. The call only checks for the process.
    let found = unsafe { libc::kill(process, 0) } == 0;
    found || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}
#[cfg(windows)]
fn running(process: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    // SAFETY: the handle is closed once, after its only use.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, process);
        if handle.is_null() {
            return GetLastError() != ERROR_INVALID_PARAMETER;
        }
        // A process that has ended keeps its ID while somebody holds a handle.
        let ended = WaitForSingleObject(handle, 0) == WAIT_OBJECT_0;
        CloseHandle(handle);
        !ended
    }
}
#[cfg(not(any(unix, windows)))]
fn running(_: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_cook_removes_only_folders_whose_engine_has_ended() -> Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let root = std::env::temp_dir().join(format!("engine-cook-folders-{}-{now}", std::process::id()));
        fs::create_dir(&root)?;
        let make = |name: String, locked: bool| -> Result<PathBuf> {
            let path = root.join(name);
            fs::create_dir_all(path.join("levels"))?;
            fs::write(path.join("levels/a"), "a")?;
            if locked {
                fs::write(path.join(LOCK), "")?;
            }
            Ok(path)
        };
        let day = UNLOCKED_AGE.as_nanos();
        let (us, old) = (std::process::id(), now - 2 * day);
        // A process that has ended and is collected. Its ID may be given out
        // again, though hardly while this test runs.
        let mut child = std::process::Command::new(std::env::current_exe()?).arg("--list").stdout(std::process::Stdio::null()).spawn()?;
        child.wait()?;
        let dead = child.id();

        let held = CookFolder::new(&root)?;
        // The process ID is in use, and it does not matter: nobody has the lock.
        let reused = make(format!("cook-{us}-{now}"), true)?;
        let ended = make(format!("cook-{dead}-{old}"), false)?;
        // Another program has the number of an engine that ended long ago.
        let passed = make(format!("cook-{us}-{}", now - 8 * day), false)?;
        let kept = [
            make(format!("cook-{us}-{old}"), false)?,
            make(format!("cook-{dead}-{now}"), false)?,
            make(format!("cook-0{dead}-{old}"), true)?,
            make(format!("cook-+{dead}-{old}"), true)?,
            make(format!("cook-0-{old}"), true)?,
            make(format!("cook-{dead}-{old}-1"), true)?,
            make(format!("cook-{dead}-"), true)?,
            make(format!("cooked-{dead}-{old}"), true)?,
        ];
        let file = root.join(format!("cook-{dead}-{}", old + 1));
        fs::write(&file, "")?;

        let next = CookFolder::new(&root)?;
        assert!(!reused.exists() && !ended.exists() && !passed.exists());
        assert!(held.path().join(LOCK).is_file() && next.path().join(LOCK).is_file());
        assert!(kept.iter().all(|path| path.join("levels/a").is_file()) && file.is_file());
        let path = held.path().to_path_buf();
        drop(held);
        assert!(!path.exists() && next.path().exists());
        drop(next);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
