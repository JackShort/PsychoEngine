//! What a process that stays needs from macOS and Linux: a socket in a folder that only its
//! user can enter, and beside it a lock.
use crate::{checkpoint, transport::unix};
use anyhow::{Context, Result};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::{fs::{DirBuilderExt, MetadataExt}, net::{UnixListener, UnixStream}, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub type Stream = UnixStream;
pub struct Listener {
    socket: UnixListener,
    _lock: fs::File,
}
impl Listener {
    pub fn accept(&mut self) -> io::Result<Option<UnixStream>> {
        Ok(self.socket.accept().ok().map(|caller| caller.0))
    }
}

/// Where the process of this user, program and environment listens. The folder is the
/// boundary: only its owner can enter it.
pub fn address(mut hash: blake3::Hasher) -> Option<PathBuf> {
    let program = checkpoint::pin()?.metadata().ok()?;
    for n in [program.dev(), program.ino(), program.size(), program.mtime() as u64, program.mtime_nsec() as u64] {
        hash.update(&n.to_le_bytes());
    }
    let user = unsafe { libc::getuid() };
    // Socket paths are short, particularly on macOS.
    let folder = PathBuf::from(format!("/tmp/pe-{user}"));
    let _ = fs::DirBuilder::new().mode(0o700).create(&folder);
    let found = fs::symlink_metadata(&folder).ok()?;
    let private = found.is_dir() && found.uid() == user && found.mode() & 0o077 == 0;
    private.then(|| folder.join(format!("{}.sock", &hash.finalize().to_hex()[..16])))
}
pub fn connect(at: &Path) -> Option<UnixStream> {
    UnixStream::connect(at).ok()
}
/// Start the process and hand it its first request. It outlives this one and its terminal.
pub fn start(at: &Path, first: &str) -> Result<()> {
    let mut child = Command::new(env::current_exe()?)
        .arg("__resident")
        .arg(at)
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    Ok(writeln!(child.stdin.take().context("no input")?, "{first}")?)
}
/// None if another process stays already.
pub fn claim(at: &Path) -> Result<Option<Listener>> {
    let mut lock = fs::File::options().create(true).append(true).open(at.with_extension("lock"))?;
    if lock.try_lock().is_err() {
        return Ok(None);
    }
    lock.set_len(0)?;
    writeln!(lock, "{}", std::process::id())?;
    // Only the holder of the lock gets here, so a socket that is there belongs to nobody.
    let _ = fs::remove_file(at);
    Ok(Some(Listener { socket: unix::bind(at)?, _lock: lock }))
}
/// Without its socket nobody finds the process.
pub fn found(at: &Path) -> bool {
    at.exists()
}
pub fn leave(at: &Path) {
    let _ = fs::remove_file(at);
}

/// Who waits for an answer.
pub struct Caller(UnixStream);
impl Caller {
    pub fn new(stream: &UnixStream) -> Option<Self> {
        stream.try_clone().ok().map(Self)
    }
    pub fn gone(&self) -> io::Result<bool> {
        let mut stream = &self.0;
        // It sends nothing after its request, so there is an end to read or nothing yet.
        stream.set_nonblocking(true)?;
        let gone = matches!(stream.read(&mut [0]), Ok(0));
        stream.set_nonblocking(false)?;
        Ok(gone)
    }
}
pub fn limit(stream: &UnixStream, time: std::time::Duration) {
    let _ = stream.set_read_timeout(Some(time));
    let _ = stream.set_write_timeout(Some(time));
}
