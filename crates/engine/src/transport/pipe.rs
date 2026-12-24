//! Windows named-pipe endpoint for the daemon.
//!
//! This file is compiled only for Windows. docs/daemon.md says what was checked
//! there. The request and response handling is the shared `protocol` module,
//! which is tested on every host.
//!
//! Access is limited to the current user twice over. The daemon creates every
//! pipe instance with a protected descriptor whose owner and only access entry
//! are the process user, claims the name with `FILE_FLAG_FIRST_PIPE_INSTANCE`,
//! and rejects remote clients. The client refuses a pipe that another account
//! owns and connects at identification level so a server cannot act as it.
use super::protocol::{self, Slots};
use crate::service::Service;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    mem,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    ptr, slice, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
        ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
        },
        EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenElevationType, TokenElevationTypeDefault,
        TokenElevationTypeFull, TokenUser,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_NOWAIT, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
            PeekNamedPipe, SetNamedPipeHandleState, WaitNamedPipeW,
        },
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

pub const USAGE: &str = r"use daemon --socket \\.\pipe\NAME";
/// Kernel buffer hint per direction. Larger responses drain as the peer reads.
const BUFFER: u32 = 64 * 1024;
/// How long a client waits for a free pipe instance before giving up.
const BUSY: Duration = Duration::from_secs(10);

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

/// The process token's user, held in a buffer aligned for `TOKEN_USER`.
pub(super) struct User {
    token: Vec<u64>,
    /// Whether it holds administrator rights that the same user's other processes lack.
    pub elevated: bool,
}
impl User {
    pub(super) fn current() -> io::Result<Self> {
        unsafe {
            let mut token: HANDLE = ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut bytes = 0u32;
            // The first call only reports the size it needs.
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut bytes);
            let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(8)];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut bytes,
            );
            let error = io::Error::last_os_error();
            let mut kind = TokenElevationTypeDefault;
            GetTokenInformation(token, TokenElevationType, (&raw mut kind).cast(), 4, &mut bytes);
            CloseHandle(token);
            if ok == 0 {
                return Err(error);
            }
            Ok(Self { token: buffer, elevated: kind == TokenElevationTypeFull })
        }
    }
    /// Points into `self.token`, valid while `self` lives.
    fn sid(&self) -> PSID {
        unsafe { (*self.token.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
    pub(super) fn text(&self) -> io::Result<String> {
        unsafe {
            let mut raw: *mut u16 = ptr::null_mut();
            if ConvertSidToStringSidW(self.sid(), &mut raw) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut length = 0;
            while *raw.add(length) != 0 {
                length += 1;
            }
            let text = String::from_utf16_lossy(slice::from_raw_parts(raw, length));
            LocalFree(raw.cast());
            Ok(text)
        }
    }
}

/// A self-relative security descriptor allocated by the system.
struct Descriptor(PSECURITY_DESCRIPTOR);
impl Descriptor {
    fn current_user_only() -> Result<Self> {
        let sddl = wide(&protocol::pipe_sddl(&User::current()?.text()?)?);
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error()).context("could not build the pipe descriptor");
        }
        Ok(Self(descriptor))
    }
}
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

/// One blocking pipe instance. Every instance carries the same descriptor, so
/// only the current user may connect or create further instances of the name.
fn instance(name: &[u16], security: &Descriptor, first: bool) -> io::Result<File> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0,
        bInheritHandle: 0,
    };
    let claim = if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | claim,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// A connected pipe end with bounded reads and writes. The handle is switched
/// to non-blocking mode and polled, the same approach as `browser::ipc`.
pub(super) struct Stream {
    file: File,
    read: Duration,
    write: Duration,
}
impl Stream {
    fn new(file: File, read: Duration, write: Duration) -> io::Result<Self> {
        let mode = PIPE_READMODE_BYTE | PIPE_NOWAIT;
        let ok = unsafe {
            SetNamedPipeHandleState(file.as_raw_handle(), &mode, ptr::null(), ptr::null())
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { file, read, write })
    }
    /// Look from elsewhere whether the other end is still open.
    pub(super) fn end(&self) -> io::Result<End> {
        Ok(End(self.file.try_clone()?))
    }
}
/// The other end of a stream.
pub struct End(File);
impl End {
    pub fn gone(&self) -> io::Result<bool> {
        Ok(match waiting(&self.0) {
            Err(error) => code(&error, ERROR_BROKEN_PIPE),
            Ok(_) => false,
        })
    }
}
/// The bytes that can be read now.
fn waiting(pipe: &File) -> io::Result<u32> {
    let mut available = 0;
    let none = ptr::null_mut();
    let ok = unsafe { PeekNamedPipe(pipe.as_raw_handle(), none, 0, ptr::null_mut(), &mut available, ptr::null_mut()) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(available) }
}
fn pause(start: Instant, budget: Duration) -> io::Result<()> {
    let waited = start.elapsed();
    if waited >= budget {
        return Err(io::Error::from(io::ErrorKind::TimedOut));
    }
    // Look often at first, so that a quick answer does not wait.
    thread::sleep((waited / 16).clamp(Duration::from_micros(100), Duration::from_millis(4)));
    Ok(())
}
fn code(error: &io::Error, expected: u32) -> bool {
    error.raw_os_error() == Some(expected as i32)
}
impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let start = Instant::now();
        loop {
            let available = match waiting(&self.file) {
                // The peer closed its end and everything it wrote was read.
                Err(error) if code(&error, ERROR_BROKEN_PIPE) => return Ok(0),
                other => other?,
            };
            if available > 0 {
                match self.file.read(buf) {
                    Err(error) if code(&error, ERROR_NO_DATA) => {}
                    Err(error) if code(&error, ERROR_BROKEN_PIPE) => return Ok(0),
                    other => return other,
                }
            }
            pause(start, self.read)?;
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
            // A full pipe accepts zero bytes in non-blocking mode.
            let n = self.file.write(&buf[..buf.len().min(16 * 1024)])?;
            if n != 0 {
                return Ok(n);
            }
            pause(start, self.write)?;
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The one process that answers under a name.
pub(super) struct Listener {
    name: Vec<u16>,
    security: Descriptor,
    next: File,
}
impl Listener {
    /// Fails if any process has the name already.
    pub(super) fn bind(address: &Path) -> Result<Self> {
        let name = protocol::pipe_name(address.to_str().context("pipe name must be Unicode")?)?;
        let (wide_name, security) = (wide(name), Descriptor::current_user_only()?);
        let next = instance(&wide_name, &security, true)
            .with_context(|| format!("could not create {name}. Choose a fresh pipe name"))?;
        Ok(Self { name: wide_name, security, next })
    }
    /// The next caller, or None if it went at once.
    pub(super) fn accept(&mut self) -> io::Result<Option<Stream>> {
        let connected = unsafe { ConnectNamedPipe(self.next.as_raw_handle(), ptr::null_mut()) } != 0
            || code(&io::Error::last_os_error(), ERROR_PIPE_CONNECTED);
        // Open the next instance before this one is served or dropped, so the
        // name always has a live instance carrying this user's descriptor.
        let pipe = mem::replace(&mut self.next, instance(&self.name, &self.security, false)?);
        Ok(connected.then(|| Stream::new(pipe, protocol::SERVER_TIMEOUT, protocol::SERVER_TIMEOUT).ok()).flatten())
    }
}

pub fn listen(service: Service, address: &Path) -> Result<()> {
    let mut listener = Listener::bind(address)?;
    eprintln!("Listening on {}", address.display());
    let slots = Slots::default();
    loop {
        let caller = listener.accept().context("could not continue listening")?;
        let Some(mut stream) = caller else { continue };
        let Some(slot) = slots.take() else { continue };
        let service = service.clone();
        protocol::worker(move || {
            let _slot = slot;
            let _ = protocol::serve(&mut stream, |request| super::handle(&service, request));
            // Dropping the handle without DisconnectNamedPipe leaves the
            // written response readable by the client.
        });
    }
}

fn open(name: &str) -> io::Result<File> {
    let wide_name = wide(name);
    let start = Instant::now();
    loop {
        let attempt = OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(name);
        match attempt {
            Err(error) if code(&error, ERROR_PIPE_BUSY) && start.elapsed() < BUSY => {
                unsafe { WaitNamedPipeW(wide_name.as_ptr(), 2000) };
            }
            other => return other,
        }
    }
}

/// Refuse a pipe created by another account under the expected name.
fn owned_by_current_user(file: &File) -> Result<()> {
    let user = User::current()?;
    let mut owner: PSID = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    ensure!(
        status == ERROR_SUCCESS,
        "could not read the pipe owner: {}",
        io::Error::from_raw_os_error(status as i32)
    );
    let same = !owner.is_null() && unsafe { EqualSid(owner, user.sid()) } != 0;
    unsafe { LocalFree(descriptor) };
    ensure!(same, "pipe belongs to a different user");
    Ok(())
}

/// Open the pipe of a process of the same user.
pub(super) fn dial(address: &Path) -> Result<Stream> {
    let name = protocol::pipe_name(address.to_str().context("pipe name must be Unicode")?)?;
    let file = open(name).with_context(|| format!("could not connect to {name}"))?;
    owned_by_current_user(&file)?;
    Ok(Stream::new(file, protocol::CLIENT_TIMEOUT, protocol::SERVER_TIMEOUT)?)
}
pub fn connect(address: &Path, request: &Value) -> Result<Value> {
    protocol::exchange(&mut dial(address)?, request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{registry, transport::Client};
    use serde_json::json;
    use std::path::PathBuf;

    /// Start a daemon for `actor` on a fresh pipe and wait until it answers.
    fn daemon(label: &str, actor: &str) -> (PathBuf, Client) {
        let path = PathBuf::from(format!(r"\\.\pipe\pe-test-{label}-{}", std::process::id()));
        let mut service = Service::local();
        service.actor = actor.into();
        let (server, address) = (service.clone(), path.clone());
        thread::spawn(move || listen(server, &address).unwrap());
        let client = Client { service, socket: Some(path.clone()) };
        let start = Instant::now();
        while client.call("capabilities", json!({})).is_err() {
            assert!(start.elapsed() < Duration::from_secs(10), "the daemon never answered");
            thread::sleep(Duration::from_millis(10));
        }
        (path, client)
    }

    #[test]
    fn daemon_pipe_is_claimed_once_and_answers_the_shared_protocol() {
        let (path, client) = daemon("protocol", "pipe-test");
        let remote = client.call("capabilities", json!({})).unwrap();
        assert_eq!(remote["actor"], "pipe-test");
        assert_eq!(remote["schema"], *registry::DIGEST);
        assert!(listen(Service::local(), &path).is_err(), "a live pipe name is never shared");
        // Faults keep their structure across the stream.
        let error = client.call("describe", json!({"name":"no.such"})).unwrap_err();
        assert!(error.downcast_ref::<crate::error::Fault>().is_some());
        // A client configured for another actor is refused by the daemon.
        let mut stranger = Service::local();
        stranger.actor = "stranger".into();
        let other = Client { service: stranger, socket: Some(path.clone()) };
        assert!(other.call("capabilities", json!({})).is_err());
        let raw = json!({"api":world::ENGINE_API,"id":7,"actor":"pipe-test","op":"capabilities","args":{}});
        assert_eq!(connect(&path, &raw).unwrap()["id"], 7);
    }

    #[test]
    fn answers_larger_than_the_pipe_buffer_arrive_whole() {
        let (_, client) = daemon("large", "pipe-large");
        let expected = client.service.call("sdk.types", json!({})).unwrap();
        assert!(expected.to_string().len() > BUFFER as usize, "use a larger answer");
        assert_eq!(client.call("sdk.types", json!({})).unwrap(), expected);
    }

    #[test]
    fn concurrent_callers_each_get_their_own_answer() {
        let (path, client) = daemon("many", "pipe-many");
        thread::scope(|scope| {
            for caller in 0..protocol::CONNECTIONS / 2 {
                let (path, client) = (&path, &client);
                scope.spawn(move || {
                    for turn in 0..20 {
                        let id = format!("{caller}/{turn}");
                        let request = json!({"api":world::ENGINE_API,"id":id,"actor":client.service.actor,
                            "op":"capabilities","args":{}});
                        assert_eq!(connect(path, &request).unwrap()["id"], id);
                    }
                });
            }
        });
    }
}
