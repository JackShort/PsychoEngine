//! One running copy of a game for each folder of saves.
//!
//! The first copy holds a lock that the system lets go of however the program ends. A second one asks it to
//! come to the front, by a file that the first looks for, and ends. While the first writes its last saves
//! it no longer looks, and the second starts as soon as it is done.
use std::{
    fs::{self, File, TryLockError},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The first copy may still open its level, or write its saves, which can take ten seconds.
const WAIT: Duration = Duration::from_secs(15);
const LOOK: Duration = Duration::from_millis(250);

pub struct Only {
    /// Closed, it is free.
    _lock: File,
    request: PathBuf,
    looked: Instant,
}
impl Only {
    /// Whether another copy was started since the last call.
    pub fn asked(&mut self) -> bool {
        if self.looked.elapsed() < LOOK {
            return false;
        }
        self.looked = Instant::now();
        self.request.exists() && fs::remove_file(&self.request).is_ok()
    }
}
pub enum Claim {
    /// This copy may write. There is nothing to hold where the folder has no locks.
    First(Option<Only>),
    /// The other one has come to the front.
    Shown,
}
pub fn claim(data: &Path) -> Result<Claim, String> {
    claim_within(data, WAIT)
}
fn claim_within(data: &Path, limit: Duration) -> Result<Claim, String> {
    let _ = fs::create_dir_all(data);
    let Ok(lock) = File::options().create(true).truncate(false).write(true).open(data.join("running.lock")) else {
        return Ok(Claim::First(None));
    };
    let request = data.join("show.request");
    let (start, mut asked) = (Instant::now(), false);
    loop {
        match lock.try_lock() {
            Ok(()) => {
                let _ = fs::remove_file(&request);
                return Ok(Claim::First(Some(Only { _lock: lock, request, looked: Instant::now() })));
            }
            Err(TryLockError::Error(_)) => return Ok(Claim::First(None)),
            Err(TryLockError::WouldBlock) => {}
        }
        if asked && !request.exists() {
            return Ok(Claim::Shown);
        }
        if !asked {
            crate::system::let_front();
            asked = fs::write(&request, "").is_ok();
        }
        if start.elapsed() >= limit {
            let _ = fs::remove_file(&request);
            return Err("This game is already running. Close it first.".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_copy_shows_the_first_or_takes_its_place() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-instance-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let short = Duration::from_millis(200);
        // Left behind by a copy that nobody answered.
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("show.request"), "").unwrap();
        let Ok(Claim::First(Some(mut first))) = claim(&dir) else { panic!("the folder is free") };
        std::thread::sleep(LOOK);
        assert!(!first.asked());
        // It hangs.
        assert!(claim_within(&dir, short).is_err());
        let second = std::thread::spawn({
            let dir = dir.clone();
            move || claim(&dir)
        });
        while !first.asked() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(second.join().unwrap(), Ok(Claim::Shown)));
        // It closes and does not look any more.
        let third = std::thread::spawn({
            let dir = dir.clone();
            move || claim(&dir)
        });
        std::thread::sleep(short);
        drop(first);
        assert!(matches!(third.join().unwrap(), Ok(Claim::First(Some(_)))));
        let _ = fs::remove_dir_all(dir);
    }
}
