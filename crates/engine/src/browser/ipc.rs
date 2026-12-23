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
#[cfg(all(test, windows))]
pub use mock::Listener;
#[cfg(all(test, unix))]
pub use std::os::unix::net::UnixListener as Listener;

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
        Foundation::{ERROR_BROKEN_PIPE, ERROR_PIPE_BUSY},
        Storage::FileSystem::SECURITY_IDENTIFICATION,
        System::Pipes::{PIPE_NOWAIT, PeekNamedPipe, SetNamedPipeHandleState},
    };
    /// A worker opens its next pipe once it has seen the last client, within
    /// milliseconds. One that is gone has no pipe and fails at once.
    const BUSY: Duration = Duration::from_secs(2);
    fn code(error: &io::Error, expected: u32) -> bool {
        error.raw_os_error() == Some(expected as i32)
    }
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
            let start = Instant::now();
            let file = loop {
                let attempt = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .security_qos_flags(SECURITY_IDENTIFICATION)
                    .open(format!(r"\\.\pipe\psychoengine-{id}"));
                match attempt {
                    Err(e) if code(&e, ERROR_PIPE_BUSY) => pause(start, Some(BUSY))?,
                    other => break other?,
                }
            };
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
                    let error = io::Error::last_os_error();
                    // The worker closed its end and everything it wrote was read.
                    return if code(&error, ERROR_BROKEN_PIPE) { Ok(0) } else { Err(error) };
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

/// The worker's end for tests, with the part of `UnixListener` they use.
#[cfg(all(test, windows))]
mod mock {
    use std::{
        fs::{self, File},
        io,
        os::windows::{
            ffi::OsStrExt,
            io::{AsRawHandle, FromRawHandle},
        },
        path::Path,
        ptr,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::PIPE_ACCESS_DUPLEX,
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
            PIPE_UNLIMITED_INSTANCES,
        },
    };
    pub struct Listener {
        name: Vec<u16>,
        next: File,
    }
    impl Listener {
        pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
            let path = path.as_ref();
            let id = blake3::hash(path.as_os_str().as_encoded_bytes()).to_hex()[..48].to_string();
            let name = std::ffi::OsStr::new(&format!(r"\\.\pipe\psychoengine-{id}")).encode_wide().chain(Some(0)).collect();
            let next = instance(&name)?;
            fs::write(path, id)?;
            Ok(Self { name, next })
        }
        pub fn incoming(mut self) -> impl Iterator<Item = io::Result<File>> {
            std::iter::repeat_with(move || {
                // SAFETY: the pipe is open. It fails for a client that is already there.
                unsafe { ConnectNamedPipe(self.next.as_raw_handle(), ptr::null_mut()) };
                Ok(std::mem::replace(&mut self.next, instance(&self.name)?))
            })
        }
    }
    fn instance(name: &Vec<u16>) -> io::Result<File> {
        // SAFETY: the name ends with a zero, and the handle gets one owner.
        unsafe {
            let mode = PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS;
            let pipe = CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_DUPLEX, mode, PIPE_UNLIMITED_INSTANCES, 65536, 65536, 0, ptr::null());
            if pipe == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(File::from_raw_handle(pipe)) }
        }
    }

    /// The worker looks for a client every 15 ms, and until then its pipe is
    /// busy for any other. An engine that gives up would start a second worker.
    #[test]
    fn callers_wait_while_the_worker_has_yet_to_answer_another() {
        use super::Stream;
        use std::io::{Read, Write};
        let path = std::env::temp_dir().join(format!("pe-busy-{}", std::process::id()));
        let listener = Listener::bind(&path).unwrap();
        std::thread::spawn(move || {
            let mut clients = listener.incoming();
            loop {
                std::thread::sleep(Duration::from_millis(15));
                clients.next().unwrap().unwrap().write_all(b"hello").unwrap();
            }
        });
        std::thread::scope(|scope| {
            for _ in 0..12 {
                scope.spawn(|| {
                    let mut stream = Stream::connect(&path).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut text = String::new();
                    // The end of the pipe is the end of the file, as on Unix.
                    stream.read_to_string(&mut text).unwrap();
                    assert_eq!(text, "hello");
                });
            }
        });
        fs::remove_file(&path).unwrap();
        // A worker that is gone is known at once.
        let start = Instant::now();
        assert!(Stream::connect(&path).is_err() && start.elapsed() < Duration::from_secs(1));
    }
}
