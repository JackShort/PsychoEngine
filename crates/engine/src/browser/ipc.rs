//! Process-local control stays off HTTP. On Windows the address is a
//! short-lived rendezvous file, distinct from the caller's capability.
use std::path::PathBuf;

pub fn directory(id: &str) -> PathBuf {
    // Unix sockets have a short pathname limit, particularly on macOS.
    #[cfg(unix)]
    let temp = PathBuf::from("/tmp");
    #[cfg(windows)]
    let temp = std::env::temp_dir();
    temp.join(id)
}

#[cfg(windows)]
pub use pipe::Stream;
#[cfg(unix)]
pub use std::os::unix::net::UnixStream as Stream;

#[cfg(windows)]
mod pipe {
    use std::{
        cell::Cell,
        fs::{self, File, OpenOptions},
        io::{self, Read, Write},
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::Path,
        ptr, thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Storage::FileSystem::SECURITY_IDENTIFICATION,
        System::Pipes::{PIPE_NOWAIT, PeekNamedPipe, SetNamedPipeHandleState},
    };
    pub struct Stream {
        file: File,
        read: Cell<Option<Duration>>,
        write: Cell<Option<Duration>>,
    }
    impl Stream {
        pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
            let id = fs::read_to_string(path)?;
            if id.len() != 48 || !id.bytes().all(|x| x.is_ascii_hexdigit()) {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(format!(r"\\.\pipe\psychoengine-{id}"))?;
            // Keep a live file handle for the call. The node:net server
            // uses byte mode. Poll only to bound stalled workers.
            let mode = PIPE_NOWAIT;
            let ok = unsafe {
                SetNamedPipeHandleState(file.as_raw_handle(), &mode, ptr::null(), ptr::null())
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                file,
                read: Cell::new(None),
                write: Cell::new(None),
            })
        }
        pub fn set_read_timeout(&self, d: Option<Duration>) -> io::Result<()> {
            self.read.set(d);
            Ok(())
        }
        pub fn set_write_timeout(&self, d: Option<Duration>) -> io::Result<()> {
            self.write.set(d);
            Ok(())
        }
    }
    fn pause(start: Instant, budget: Option<Duration>) -> io::Result<()> {
        if budget.is_some_and(|t| start.elapsed() >= t) {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        thread::sleep(Duration::from_millis(4));
        Ok(())
    }
    impl Read for Stream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let start = Instant::now();
            loop {
                let mut count = 0;
                // Only retrieve the available byte count. A disconnected
                // worker is reported immediately instead of timing out.
                let ok = unsafe {
                    PeekNamedPipe(
                        self.file.as_raw_handle(),
                        ptr::null_mut(),
                        0,
                        ptr::null_mut(),
                        &mut count,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(io::Error::last_os_error());
                }
                if count > 0 {
                    return self.file.read(buf);
                }
                pause(start, self.read.get())?;
            }
        }
    }
    impl Write for Stream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let start = Instant::now();
            loop {
                let n = self.file.write(&buf[..buf.len().min(16384)])?;
                if n != 0 {
                    return Ok(n);
                }
                pause(start, self.write.get())?;
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}
