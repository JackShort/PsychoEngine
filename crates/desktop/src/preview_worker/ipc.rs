//! Process-local IPC server for `--preview-worker <DIR>`.
//!
//! - Unix: private mode `0600` Unix domain socket at `<dir>/gpu` (atomically
//!   staged inside a `0700` sibling directory when path length permits).
//! - Windows: named pipe `\\.\pipe\psychoengine-<48-hex-nonce>` secured with
//!   a current-user-only SDDL (`O:<SID>D:P(A;;GA;;;<SID>)`), plus an exclusive
//!   `create_new(true)` nonce file at `<dir>/gpu`.
//!
//! Protocol parity with `tools/preview.mjs`:
//! - Line-delimited JSON requests up to 128 MiB; validates `channel == basename(dir)`.
//! - `{"close": true}` cancels active work, replies `{"closed": true}\n` (unless
//!   `detach: true`), removes endpoint/dir, and initiates clean exit.
//! - Emits 1-second heartbeats `{"steps": n, "progress": ...}\n` while waiting
//!   or executing, and detects peer EOF/disconnect immediately to flip
//!   `cancelled` and clean up `req["work"]`.
use super::{Job, ReplySlot, WorkerConfig, WorkerState, clear_work_dir};
use crate::bundle::Res;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Maximum incoming request line length (128 MiB).
pub const MAX_REQUEST_BYTES: usize = 128 * 1024 * 1024;

/// How often the connection monitor polls for peer disconnect and reply readiness.
const POLL_STEP: Duration = Duration::from_millis(25);

/// Initial timeout to receive the JSON request line after a client connects.
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Write timeout for heartbeats and replies.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Abstract bidirectional local IPC stream (UnixStream or Windows named pipe).
pub(crate) trait LocalStream: Send + 'static {
    /// Read one `\n`-terminated line up to `max_bytes` within `timeout`.
    fn read_request_line(&mut self, max_bytes: usize, timeout: Duration) -> io::Result<Vec<u8>>;
    /// Non-blocking check whether the peer has closed/disconnected the stream.
    fn is_peer_disconnected(&mut self) -> bool;
    /// Write all bytes within `timeout` and flush.
    fn write_all_timed(&mut self, data: &[u8], timeout: Duration) -> io::Result<()>;
}

/// Cleanup helper for `<dir>/gpu` and `<dir>` (best effort).
pub(crate) fn cleanup_endpoint(dir: &Path) {
    let _ = fs::remove_file(dir.join("gpu"));
    // The engine sends standard error there. See crates/engine/src/last_words.rs.
    let _ = fs::remove_file(dir.join("stderr"));
    let _ = fs::remove_dir(dir);
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    };
    use std::sync::atomic::AtomicU64;

    pub(crate) struct Endpoint {
        listener: UnixListener,
        dir: PathBuf,
    }

    impl Endpoint {
        pub(crate) fn bind(dir: &Path) -> Res<Self> {
            static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);
            let sock_path = dir.join("gpu");
            let _ = fs::remove_file(&sock_path);

            let listener = (|| -> io::Result<UnixListener> {
                let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
                let stage_dir = dir.join(format!(".pe-{}-{seq}", std::process::id()));
                let stage_sock = stage_dir.join("s");
                // Stay safely below macOS's 104-byte sockaddr_un sun_path limit.
                if stage_sock.as_os_str().len() < 100 {
                    fs::DirBuilder::new().mode(0o700).create(&stage_dir)?;
                    struct StageCleanup(PathBuf, PathBuf);
                    impl Drop for StageCleanup {
                        fn drop(&mut self) {
                            let _ = fs::remove_file(&self.0);
                            let _ = fs::remove_dir(&self.1);
                        }
                    }
                    let _guard = StageCleanup(stage_sock.clone(), stage_dir);
                    let listener = UnixListener::bind(&stage_sock)?;
                    fs::set_permissions(&stage_sock, fs::Permissions::from_mode(0o600))?;
                    fs::hard_link(&stage_sock, &sock_path)?;
                    return Ok(listener);
                }
                let listener = UnixListener::bind(&sock_path)?;
                fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600))?;
                Ok(listener)
            })()
            .map_err(|e| format!("Could not bind preview socket {}: {e}", sock_path.display()))?;

            listener
                .set_nonblocking(true)
                .map_err(|e| format!("Could not configure preview socket: {e}"))?;
            Ok(Self {
                listener,
                dir: dir.to_path_buf(),
            })
        }

        pub(crate) fn try_accept(&self) -> io::Result<Option<UnixConn>> {
            match self.listener.accept() {
                Ok((stream, _)) => Ok(Some(UnixConn { stream })),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
                Err(e) => Err(e),
            }
        }

        pub(crate) fn wake_for_shutdown(&self) {
            // Non-blocking accept loop polls every ~20 ms; nothing extra needed.
        }
    }

    impl Drop for Endpoint {
        fn drop(&mut self) {
            cleanup_endpoint(&self.dir);
        }
    }

    pub(crate) struct UnixConn {
        stream: UnixStream,
    }

    impl LocalStream for UnixConn {
        fn read_request_line(&mut self, max_bytes: usize, timeout: Duration) -> io::Result<Vec<u8>> {
            // macOS refuses the timeout once the client has left. What it wrote
            // can still be read, without waiting for more.
            let left = self.stream.set_read_timeout(Some(timeout)).is_err();
            self.stream.set_nonblocking(left)?;
            let mut buf = Vec::with_capacity(1024);
            let mut chunk = [0u8; 4096];
            loop {
                let n = match self.stream.read(&mut chunk) {
                    Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                if let Some(pos) = chunk[..n].iter().position(|&b| b == b'\n') {
                    if buf.len() + pos + 1 > max_bytes {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "request exceeds limit",
                        ));
                    }
                    buf.extend_from_slice(&chunk[..=pos]);
                    // Switch to non-blocking for subsequent EOF monitoring.
                    self.stream.set_nonblocking(true)?;
                    return Ok(buf);
                }
                if buf.len() + n > max_bytes {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "request exceeds limit",
                    ));
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        }

        fn is_peer_disconnected(&mut self) -> bool {
            let mut probe = [0u8; 16];
            loop {
                match self.stream.read(&mut probe) {
                    Ok(0) => return true,
                    Ok(_) => continue,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        return false;
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return true,
                }
            }
        }

        fn write_all_timed(&mut self, data: &[u8], timeout: Duration) -> io::Result<()> {
            let start = Instant::now();
            let mut written = 0usize;
            while written < data.len() {
                match self.stream.write(&data[written..]) {
                    Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
                    Ok(n) => written += n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        if start.elapsed() >= timeout {
                            return Err(io::Error::from(io::ErrorKind::TimedOut));
                        }
                        thread::sleep(Duration::from_millis(4));
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        collections::hash_map::RandomState,
        ffi::OsStr,
        fs::{File, OpenOptions},
        hash::BuildHasher,
        mem,
        os::windows::{
            ffi::OsStrExt,
            fs::OpenOptionsExt,
            io::{AsRawHandle, FromRawHandle},
        },
        ptr, slice,
        time::SystemTime,
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_CONNECTED,
            ERROR_PIPE_LISTENING, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
            TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
        },
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, PIPE_NOWAIT, PIPE_READMODE_BYTE,
                PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
                PeekNamedPipe, SetNamedPipeHandleState,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };

    const BUFFER: u32 = 64 * 1024;

    fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text).encode_wide().chain(Some(0)).collect()
    }

    fn generate_nonce_hex48() -> String {
        use std::fmt::Write;
        let mut h = Sha256::new();
        for i in 0u64..8 {
            let state = RandomState::new();
            h.update(state.hash_one(i).to_le_bytes());
        }
        h.update(std::process::id().to_le_bytes());
        if let Ok(d) = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) {
            h.update(d.as_nanos().to_le_bytes());
        }
        let digest = h.finalize();
        digest[..24]
            .iter()
            .fold(String::with_capacity(48), |mut s, b| {
                let _ = write!(s, "{b:02x}");
                s
            })
    }

    fn pipe_sddl(sid: &str) -> Res<String> {
        if !(sid.starts_with("S-1-")
            && sid.len() <= 184
            && sid[4..].split('-').all(|part| {
                !part.is_empty() && part.len() <= 20 && part.bytes().all(|b| b.is_ascii_digit())
            }))
        {
            return Err("unexpected account identifier".into());
        }
        Ok(format!("O:{sid}D:P(A;;GA;;;{sid})"))
    }

    struct User(Vec<u64>);
    impl User {
        fn current() -> io::Result<Self> {
            unsafe {
                let mut token: HANDLE = ptr::null_mut();
                if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let mut bytes = 0u32;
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
                CloseHandle(token);
                if ok == 0 {
                    return Err(error);
                }
                Ok(Self(buffer))
            }
        }
        fn sid(&self) -> PSID {
            unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }
        fn text(&self) -> io::Result<String> {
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

    struct Descriptor(PSECURITY_DESCRIPTOR);
    // SAFETY: The self-relative security descriptor is immutable once constructed.
    unsafe impl Send for Descriptor {}
    unsafe impl Sync for Descriptor {}
    impl Descriptor {
        fn current_user_only() -> Res<Self> {
            let sid = User::current()
                .and_then(|u| u.text())
                .map_err(|e| format!("could not read current user SID: {e}"))?;
            let sddl = wide(&pipe_sddl(&sid)?);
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
                return Err(format!(
                    "could not build the pipe descriptor: {}",
                    io::Error::last_os_error()
                ));
            }
            Ok(Self(descriptor))
        }
    }
    impl Drop for Descriptor {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
    }

    fn create_instance(name: &[u16], security: &Descriptor, first: bool) -> io::Result<File> {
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
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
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

    fn code(error: &io::Error, expected: u32) -> bool {
        error.raw_os_error() == Some(expected as i32)
    }

    pub(crate) struct Endpoint {
        pipe_name: String,
        wide_name: Vec<u16>,
        security: Descriptor,
        pending: Mutex<Option<File>>,
        dir: PathBuf,
    }

    impl Endpoint {
        pub(crate) fn bind(dir: &Path) -> Res<Self> {
            let nonce = generate_nonce_hex48();
            let pipe_name = format!(r"\\.\pipe\psychoengine-{nonce}");
            let wide_name = wide(&pipe_name);
            let security = Descriptor::current_user_only()?;
            let first = create_instance(&wide_name, &security, true)
                .map_err(|e| format!("could not create preview pipe {pipe_name}: {e}"))?;
            let rendezvous = dir.join("gpu");
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&rendezvous)
                .map_err(|e| {
                    format!(
                        "could not write preview rendezvous {}: {e}",
                        rendezvous.display()
                    )
                })?;
            file.write_all(nonce.as_bytes()).map_err(|e| {
                let _ = fs::remove_file(&rendezvous);
                format!(
                    "could not write preview rendezvous {}: {e}",
                    rendezvous.display()
                )
            })?;
            Ok(Self {
                pipe_name,
                wide_name,
                security,
                pending: Mutex::new(Some(first)),
                dir: dir.to_path_buf(),
            })
        }

        pub(crate) fn try_accept(&self) -> io::Result<Option<PipeConn>> {
            let mut slot = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            let Some(pipe) = slot.as_ref() else {
                return Ok(None);
            };
            let ok = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), ptr::null_mut()) };
            if ok == 0 {
                let err = io::Error::last_os_error();
                if code(&err, ERROR_PIPE_LISTENING) {
                    return Ok(None);
                }
                // A client may already have left. What it wrote can still be
                // read, and only a new instance lets the next client in.
                if !code(&err, ERROR_PIPE_CONNECTED) && !code(&err, ERROR_NO_DATA) {
                    return Err(err);
                }
            }
            let connected = slot.take().expect("pending pipe");
            // Immediately open the next listening instance so the name stays owned by this user.
            *slot = Some(create_instance(&self.wide_name, &self.security, false)?);
            let mode = PIPE_READMODE_BYTE | PIPE_NOWAIT;
            let _ = unsafe {
                SetNamedPipeHandleState(connected.as_raw_handle(), &mode, ptr::null(), ptr::null())
            };
            Ok(Some(PipeConn { file: connected }))
        }

        pub(crate) fn wake_for_shutdown(&self) {
            let _ = OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(&self.pipe_name);
        }
    }

    impl Drop for Endpoint {
        fn drop(&mut self) {
            cleanup_endpoint(&self.dir);
        }
    }

    pub(crate) struct PipeConn {
        file: File,
    }

    impl LocalStream for PipeConn {
        fn read_request_line(&mut self, max_bytes: usize, timeout: Duration) -> io::Result<Vec<u8>> {
            let start = Instant::now();
            let mut buf = Vec::with_capacity(1024);
            let mut chunk = [0u8; 4096];
            loop {
                let mut available = 0u32;
                let ok = unsafe {
                    PeekNamedPipe(
                        self.file.as_raw_handle(),
                        ptr::null_mut(),
                        0,
                        ptr::null_mut(),
                        &mut available,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    let err = io::Error::last_os_error();
                    return if code(&err, ERROR_BROKEN_PIPE) {
                        Err(io::Error::from(io::ErrorKind::UnexpectedEof))
                    } else {
                        Err(err)
                    };
                }
                if available > 0 {
                    let to_read = (available as usize).min(chunk.len());
                    match self.file.read(&mut chunk[..to_read]) {
                        Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
                        Ok(n) => {
                            if let Some(pos) = chunk[..n].iter().position(|&b| b == b'\n') {
                                if buf.len() + pos + 1 > max_bytes {
                                    return Err(io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "request exceeds limit",
                                    ));
                                }
                                buf.extend_from_slice(&chunk[..=pos]);
                                return Ok(buf);
                            }
                            if buf.len() + n > max_bytes {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "request exceeds limit",
                                ));
                            }
                            buf.extend_from_slice(&chunk[..n]);
                            continue;
                        }
                        Err(e) if code(&e, ERROR_NO_DATA) => {}
                        Err(e) if code(&e, ERROR_BROKEN_PIPE) => {
                            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                        }
                        Err(e) => return Err(e),
                    }
                }
                if start.elapsed() >= timeout {
                    return Err(io::Error::from(io::ErrorKind::TimedOut));
                }
                thread::sleep(Duration::from_millis(4));
            }
        }

        fn is_peer_disconnected(&mut self) -> bool {
            let mut available = 0u32;
            let ok = unsafe {
                PeekNamedPipe(
                    self.file.as_raw_handle(),
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut available,
                    ptr::null_mut(),
                )
            };
            ok == 0
        }

        fn write_all_timed(&mut self, data: &[u8], timeout: Duration) -> io::Result<()> {
            let start = Instant::now();
            let mut written = 0usize;
            while written < data.len() {
                let slice = &data[written..(written + 16 * 1024).min(data.len())];
                match self.file.write(slice) {
                    Ok(0) => {
                        if start.elapsed() >= timeout {
                            return Err(io::Error::from(io::ErrorKind::TimedOut));
                        }
                        thread::sleep(Duration::from_millis(4));
                    }
                    Ok(n) => written += n,
                    // `ERROR_NO_DATA` here means that the client has left.
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }
    }
}

pub(crate) use platform::Endpoint;

/// Run the accept loop until `state.closing` becomes true. Spawns one lightweight
/// monitor thread per accepted connection for request framing, 1-second heartbeats,
/// and instant EOF disconnect cancellation.
pub(crate) fn accept_loop(
    endpoint: Arc<Endpoint>,
    channel: String,
    state: Arc<WorkerState>,
    config: WorkerConfig,
) {
    while !state.closing.load(Ordering::Acquire) {
        match endpoint.try_accept() {
            Ok(Some(conn)) => {
                let channel = channel.clone();
                let state = state.clone();
                let endpoint = endpoint.clone();
                thread::spawn(move || {
                    handle_connection(conn, &channel, state, endpoint, config);
                });
            }
            Ok(None) => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                if state.closing.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

fn handle_connection<S: LocalStream>(
    mut stream: S,
    channel: &str,
    state: Arc<WorkerState>,
    endpoint: Arc<Endpoint>,
    config: WorkerConfig,
) {
    let Ok(line) = stream.read_request_line(MAX_REQUEST_BYTES, REQUEST_READ_TIMEOUT) else {
        return;
    };
    let Ok(req) = serde_json::from_slice::<Value>(&line) else {
        return;
    };
    if req["channel"].as_str() != Some(channel) || state.closing.load(Ordering::Acquire) {
        return;
    }

    if req["close"] == Value::Bool(true) {
        state.request_shutdown();
        endpoint.wake_for_shutdown();
        if req["detach"] != Value::Bool(true) {
            let _ = stream.write_all_timed(b"{\"closed\":true}\n", WRITE_TIMEOUT);
        }
        return;
    }

    let work_dir = req["work"].as_str().map(PathBuf::from);
    let queued = Arc::new(AtomicBool::new(true));
    let cancelled = Arc::new(AtomicBool::new(false));
    let reply_slot = Arc::new((Mutex::new(ReplySlot::Pending), Condvar::new()));

    let job = Job {
        req,
        work_dir: work_dir.clone(),
        queued: queued.clone(),
        cancelled: cancelled.clone(),
        reply: reply_slot.clone(),
    };
    if !state.enqueue(job) {
        // Worker began closing concurrently.
        let _ = stream.write_all_timed(
            b"{\"error\":\"Preview closed before the capture finished\"}\n",
            WRITE_TIMEOUT,
        );
        return;
    }

    let mut next_beat = Instant::now() + config.heartbeat_interval;
    loop {
        // Check if the GPU thread delivered a final reply.
        {
            let (lock, cv) = &*reply_slot;
            let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
            let (mut guard, _) = cv
                .wait_timeout(guard, POLL_STEP)
                .unwrap_or_else(|p| p.into_inner());
            if let ReplySlot::Ready(reply) = std::mem::replace(&mut *guard, ReplySlot::Pending) {
                drop(guard);
                let mut bytes = serde_json::to_vec(&reply).unwrap_or_else(|_| {
                    b"{\"error\":\"Failed to serialize preview reply\"}".to_vec()
                });
                bytes.push(b'\n');
                if stream.write_all_timed(&bytes, WRITE_TIMEOUT).is_err() {
                    clear_work_dir(work_dir.as_deref());
                }
                return;
            }
        }

        // Check for immediate peer disconnect (cancel).
        if stream.is_peer_disconnected() {
            cancel_and_claim_cleanup(&cancelled, &reply_slot, work_dir.as_deref());
            return;
        }

        // Emit periodic heartbeat with monotonic `steps`.
        let now = Instant::now();
        if now >= next_beat {
            next_beat = now + config.heartbeat_interval;
            let beat = state.progress.snapshot(queued.load(Ordering::Acquire));
            let mut bytes = serde_json::to_vec(&beat).unwrap_or_default();
            bytes.push(b'\n');
            if stream.write_all_timed(&bytes, WRITE_TIMEOUT).is_err() {
                cancel_and_claim_cleanup(&cancelled, &reply_slot, work_dir.as_deref());
                return;
            }
        }
    }
}

/// Atomically mark a connection disconnected & cancelled. If the GPU thread
/// already finished and placed `ReplySlot::Ready`, clean up `work_dir` here;
/// otherwise transition to `ReplySlot::Disconnected` so the GPU thread cleans
/// up `work_dir` immediately once it exits the job (eliminating any write/delete race).
fn cancel_and_claim_cleanup(
    cancelled: &AtomicBool,
    reply_slot: &(Mutex<ReplySlot>, Condvar),
    work_dir: Option<&Path>,
) {
    cancelled.store(true, Ordering::Release);
    let (lock, _) = reply_slot;
    let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    match *guard {
        ReplySlot::Ready(_) => {
            *guard = ReplySlot::Disconnected;
            drop(guard);
            clear_work_dir(work_dir);
        }
        ReplySlot::Pending | ReplySlot::Disconnected => {
            *guard = ReplySlot::Disconnected;
        }
    }
}

/// Format an arbitrary error message capped to 1600 chars, matching `tools/preview.mjs`.
pub(crate) fn error_reply(closing: bool, msg: &str) -> Value {
    if closing {
        json!({"error": "Preview closed before the capture finished"})
    } else {
        let clipped: String = msg.chars().take(1600).collect();
        json!({"error": clipped})
    }
}
