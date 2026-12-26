//! Warm headless GPU preview worker (`--preview-worker <DIR>`).
//!
//! Owns:
//! - Single dedicated GPU thread consuming a FIFO job queue so wgpu device,
//!   compiled WGSL pipelines, textures, and virtual tile caches stay hot across
//!   requests.
//! - 180-second idle shutdown watchdog (disarmed while work is queued/active).
//! - Progress tracker with strictly monotonic `steps` counters.
//! - Clean removal of `<dir>/gpu` and `<dir>` on close or idle exit.
pub mod audio_mix;
#[cfg(feature = "path-tracer")]
mod bake;
mod diagnose;
#[cfg(feature = "path-tracer")]
pub mod film;
mod history;
pub mod image_io;
pub mod interface_host;
pub mod ipc;
pub mod session;
pub mod terrain_erode;
mod whole;

use crate::bundle::Res;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Default idle timeout before the warm worker shuts itself down (180 s).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(180);

/// Default heartbeat period emitted while queued or executing (1 s).
pub const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug)]
pub struct WorkerConfig {
    pub idle_timeout: Duration,
    pub heartbeat_interval: Duration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            heartbeat_interval: DEFAULT_HEARTBEAT_INTERVAL,
        }
    }
}

#[derive(Debug)]
struct ProgressState {
    steps: u64,
    phase: String,
    completed: Option<u64>,
    total: Option<u64>,
}

/// Shared monotonic progress reporter matching `tools/preview.mjs` `step()`.
#[derive(Clone, Debug)]
pub struct ProgressTracker {
    inner: Arc<Mutex<ProgressState>>,
}

impl Default for ProgressTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ProgressTracker {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(ProgressState {
                steps: 0,
                phase: "load".into(),
                completed: None,
                total: None,
            })),
        }
    }

    /// Increment `steps` by 1 without changing the current phase (file reads,
    /// warmup draws, etc.).
    pub fn step_tick(&self) {
        let mut st = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        st.steps += 1;
    }

    /// Advance phase or progress counters; `steps` increments only on genuine
    /// forward progress (never regresses).
    pub fn step_phase(&self, phase: &str, completed: Option<u64>, total: Option<u64>) {
        let mut st = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let further = phase != st.phase
            || completed.is_none()
            || completed.is_some_and(|c| c > st.completed.unwrap_or(0));
        st.phase = phase.to_string();
        st.completed = completed;
        st.total = total;
        if further {
            st.steps += 1;
        }
    }

    /// Build a heartbeat JSON frame matching `crates/engine/src/preview.rs`.
    pub fn snapshot(&self, queued: bool) -> Value {
        let st = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if queued {
            json!({
                "steps": st.steps,
                "progress": { "phase": "queued" }
            })
        } else {
            let mut prog = serde_json::Map::new();
            prog.insert("phase".into(), json!(st.phase));
            if let Some(c) = st.completed {
                prog.insert("completed".into(), json!(c));
            }
            if let Some(t) = st.total {
                prog.insert("total".into(), json!(t));
            }
            json!({
                "steps": st.steps,
                "progress": Value::Object(prog)
            })
        }
    }
}

pub(crate) enum ReplySlot {
    Pending,
    Ready(Value),
    Disconnected,
}

pub(crate) struct Job {
    pub(crate) req: Value,
    pub(crate) work_dir: Option<PathBuf>,
    pub(crate) queued: Arc<AtomicBool>,
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) reply: Arc<(Mutex<ReplySlot>, Condvar)>,
}

struct QueueInner {
    pending: VecDeque<Job>,
    in_flight: usize,
    active_cancel: Option<Arc<AtomicBool>>,
    idle_since: Option<Instant>,
}

pub(crate) struct WorkerState {
    pub(crate) closing: AtomicBool,
    queue: Mutex<QueueInner>,
    cv: Condvar,
    pub(crate) progress: ProgressTracker,
}

impl WorkerState {
    fn new() -> Self {
        Self {
            closing: AtomicBool::new(false),
            queue: Mutex::new(QueueInner {
                pending: VecDeque::new(),
                in_flight: 0,
                active_cancel: None,
                idle_since: Some(Instant::now()),
            }),
            cv: Condvar::new(),
            progress: ProgressTracker::new(),
        }
    }

    pub(crate) fn enqueue(&self, job: Job) -> bool {
        let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        if self.closing.load(Ordering::Acquire) {
            return false;
        }
        q.in_flight += 1;
        q.idle_since = None;
        q.pending.push_back(job);
        self.cv.notify_one();
        true
    }

    pub(crate) fn request_shutdown(&self) {
        self.closing.store(true, Ordering::Release);
        let q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(active) = &q.active_cancel {
            active.store(true, Ordering::Release);
        }
        for job in &q.pending {
            job.cancelled.store(true, Ordering::Release);
        }
        self.cv.notify_all();
    }

    fn finish_job(&self) {
        let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        q.active_cancel = None;
        q.in_flight = q.in_flight.saturating_sub(1);
        if q.in_flight == 0 && q.pending.is_empty() && !self.closing.load(Ordering::Acquire) {
            q.idle_since = Some(Instant::now());
        }
    }

    /// Block until the next job arrives, shutdown is requested, or the idle
    /// timeout expires.
    fn next_job(&self, idle_timeout: Duration) -> Option<Job> {
        let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(job) = q.pending.pop_front() {
                if self.closing.load(Ordering::Acquire) {
                    job.cancelled.store(true, Ordering::Release);
                }
                q.active_cancel = Some(job.cancelled.clone());
                return Some(job);
            }
            if self.closing.load(Ordering::Acquire) {
                return None;
            }
            if q.in_flight == 0 {
                let since = *q.idle_since.get_or_insert_with(Instant::now);
                let elapsed = since.elapsed();
                if elapsed >= idle_timeout {
                    self.closing.store(true, Ordering::Release);
                    return None;
                }
                let wait = idle_timeout - elapsed;
                let (next_q, _) = self
                    .cv
                    .wait_timeout(q, wait)
                    .unwrap_or_else(|p| p.into_inner());
                q = next_q;
            } else {
                q = self.cv.wait(q).unwrap_or_else(|p| p.into_inner());
            }
        }
    }
}

/// Remove a cancelled capture's scratch directory with short retries (Windows
/// can hold directory handles briefly), matching `tools/preview.mjs` `clear()`.
pub(crate) fn clear_work_dir(dir: Option<&Path>) {
    let Some(dir) = dir.filter(|p| !p.as_os_str().is_empty()) else {
        return;
    };
    for attempt in 0..5 {
        match fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if attempt < 4 => thread::sleep(Duration::from_millis(50)),
            Err(_) => return,
        }
    }
}

fn deliver_or_cleanup(job: &Job, reply: Value) {
    let (lock, cv) = &*job.reply;
    let mut slot = lock.lock().unwrap_or_else(|p| p.into_inner());
    let disconnected = matches!(*slot, ReplySlot::Disconnected);
    if disconnected || job.cancelled.load(Ordering::Acquire) {
        *slot = ReplySlot::Disconnected;
        drop(slot);
        clear_work_dir(job.work_dir.as_deref());
    } else {
        *slot = ReplySlot::Ready(reply);
        cv.notify_one();
    }
}

/// Production entry point invoked by `psychoengine-player --preview-worker <DIR>`.
pub fn run(dir: &Path) -> Res<()> {
    run_with_config(dir, WorkerConfig::default(), || {
        let mut session = session::PreviewSession::new();
        move |req: &Value, cancelled: &AtomicBool, progress: &ProgressTracker| {
            session.handle_request(req, cancelled, progress)
        }
    })
}

/// Parameterized entry point allowing deterministic tests to inject a mock
/// capture handler and custom idle/heartbeat timings while exercising the real
/// local IPC endpoint, FIFO GPU queue, heartbeat loop, cancellation, and cleanup.
pub fn run_with_config<F, H>(dir: &Path, config: WorkerConfig, make_handler: F) -> Res<()>
where
    F: Fn() -> H + Send + 'static,
    H: FnMut(&Value, &AtomicBool, &ProgressTracker) -> Res<Value>,
{
    let channel = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .ok_or("Preview worker directory must have a valid UTF-8 basename")?
        .to_string();

    // Whoever asked keeps the answers.
    render::broken_off::listen();
    let endpoint = Arc::new(ipc::Endpoint::bind(dir)?);
    let state = Arc::new(WorkerState::new());

    // Dedicated GPU/worker thread executing jobs strictly FIFO.
    let gpu_state = state.clone();
    let gpu_endpoint = endpoint.clone();
    let address = dir.join("gpu");
    let gpu_thread = thread::Builder::new()
        .name("preview-gpu".into())
        .stack_size(16 << 20)
        .spawn(move || {
            let mut worker = whole::Whole::new(make_handler, render::broken_off::total);
            while let Some(job) = gpu_state.next_job(config.idle_timeout) {
                let reply = if gpu_state.closing.load(Ordering::Acquire) {
                    ipc::error_reply(true, "Preview is closing")
                } else if job.cancelled.load(Ordering::Acquire) {
                    ipc::error_reply(false, "Capture cancelled")
                } else {
                    job.queued.store(false, Ordering::Release);
                    let stop = || job.cancelled.load(Ordering::Acquire);
                    match worker.run(stop, |handler| handler(&job.req, &job.cancelled, &gpu_state.progress)) {
                        Ok(out) => out,
                        Err(err) => {
                            ipc::error_reply(gpu_state.closing.load(Ordering::Acquire), &err)
                        }
                    }
                };
                deliver_or_cleanup(&job, reply);
                gpu_state.finish_job();
                if worker.spent {
                    // The next request starts a program of its own. This answer has to leave first.
                    thread::sleep(Duration::from_millis(500));
                    gpu_state.request_shutdown();
                }
            }
            // Giving back a large scene takes a moment. A request in that time has to find
            // nobody here and start another worker, not wait for one that never answers.
            let _ = fs::remove_file(address);
            // Idle shutdown or explicit close: wake accept loop so process exits cleanly.
            gpu_endpoint.wake_for_shutdown();
        })
        .map_err(|e| format!("Failed to spawn preview worker thread: {e}"))?;

    ipc::accept_loop(endpoint.clone(), channel, state.clone(), config);
    state.request_shutdown();
    let _ = gpu_thread.join();
    drop(endpoint);
    ipc::cleanup_endpoint(dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    #[cfg(unix)]
    type Client = std::os::unix::net::UnixStream;
    /// Reads block, and end with the worker's side of the pipe.
    #[cfg(windows)]
    type Client = fs::File;

    #[cfg(unix)]
    fn try_connect(dir: &Path) -> std::io::Result<Client> {
        let client = Client::connect(dir.join("gpu"))?;
        client.set_read_timeout(Some(Duration::from_secs(5)))?;
        Ok(client)
    }
    #[cfg(windows)]
    fn try_connect(dir: &Path) -> std::io::Result<Client> {
        let id = fs::read_to_string(dir.join("gpu"))?;
        fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\psychoengine-{id}"))
    }

    fn connect_local(dir: &Path) -> Client {
        let start = Instant::now();
        loop {
            if let Ok(s) = try_connect(dir) {
                return s;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "worker socket never appeared"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// The folder that `browser::ipc::directory` in the engine uses.
    fn temp() -> PathBuf {
        if cfg!(unix) { "/tmp".into() } else { std::env::temp_dir() }
    }

    /// Only this user may open the endpoint.
    #[cfg(unix)]
    fn assert_private(dir: &Path, _: &Client) {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join("gpu")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    #[cfg(windows)]
    fn assert_private(_: &Path, client: &Client) {
        use std::{os::windows::io::AsRawHandle, ptr};
        use windows_sys::Win32::{
            Foundation::LocalFree,
            Security::{
                Authorization::{
                    ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
                    SE_KERNEL_OBJECT,
                },
                DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
            },
        };
        let what = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let (mut descriptor, mut raw, mut length) = (ptr::null_mut(), ptr::null_mut::<u16>(), 0);
        // SAFETY: both results are allocated by the system and freed once, after the copy.
        let text = unsafe {
            let handle = client.as_raw_handle();
            let none = ptr::null_mut;
            assert_eq!(GetSecurityInfo(handle, SE_KERNEL_OBJECT, what, none(), none(), ptr::null_mut(), ptr::null_mut(), &mut descriptor), 0);
            assert_ne!(ConvertSecurityDescriptorToStringSecurityDescriptorW(descriptor, SDDL_REVISION_1, what, &mut raw, &mut length), 0);
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(raw, length as usize));
            LocalFree(raw.cast());
            LocalFree(descriptor);
            text
        };
        // One entry, for the owner, and nothing inherited.
        let text = text.trim_end_matches('\0');
        let (owner, access) = text.strip_prefix("O:").and_then(|t| t.split_once("D:")).unwrap();
        assert_eq!(access, format!("P(A;;FA;;;{owner})"));
    }

    fn temp_channel_dir(label: &str) -> (PathBuf, String) {
        use std::sync::atomic::AtomicU64;
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let name = format!(
            "pe-pw-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let dir = temp().join(&name);
        let _ = fs::remove_dir_all(&dir);
        #[allow(unused_mut)]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).unwrap();
        (dir, name)
    }

    /// It takes a while to give back a large scene, and a request in that time got no answer.
    #[test]
    fn nobody_finds_a_worker_that_is_ending() {
        struct Scene(PathBuf, Arc<Mutex<Option<bool>>>);
        impl Drop for Scene {
            fn drop(&mut self) {
                *self.1.lock().unwrap() = Some(self.0.join("gpu").exists());
            }
        }
        let (dir, _) = temp_channel_dir("end");
        let found = Arc::new(Mutex::new(None));
        let (folder, seen) = (dir.clone(), found.clone());
        let config = WorkerConfig { idle_timeout: Duration::from_millis(50), ..Default::default() };
        run_with_config(&dir, config, move || {
            let scene = Scene(folder.clone(), seen.clone());
            move |_: &Value, _: &AtomicBool, _: &ProgressTracker| Ok(json!(scene.0.exists()))
        })
        .unwrap();
        assert_eq!(*found.lock().unwrap(), Some(false));
        assert!(!dir.exists());
    }

    #[test]
    fn ipc_roundtrip_channel_rejection_heartbeats_and_clean_close() {
        let (dir, channel) = temp_channel_dir("rt");
        // What the engine opens for standard error goes with the folder.
        fs::write(dir.join("stderr"), "a warning").unwrap();
        let server_dir = dir.clone();
        let cfg = WorkerConfig {
            idle_timeout: Duration::from_secs(30),
            heartbeat_interval: Duration::from_millis(80),
        };
        let handle = thread::spawn(move || {
            run_with_config(&server_dir, cfg, || {
                move |req: &Value, cancelled: &AtomicBool, progress: &ProgressTracker| {
                    progress.step_phase("frames", Some(0), Some(3));
                    for i in 1..=3u64 {
                        if cancelled.load(Ordering::Acquire) {
                            return Err("Capture cancelled".into());
                        }
                        thread::sleep(Duration::from_millis(75));
                        progress.step_phase("frames", Some(i), Some(3));
                    }
                    Ok(json!({
                        "warm": false,
                        "loaded": true,
                        "reloaded": "full",
                        "echo": req["tag"]
                    }))
                }
            })
            .unwrap();
        });

        // 1. Only the current user may connect.
        let mut s_bad = connect_local(&dir);
        assert_private(&dir, &s_bad);

        // 2. Wrong channel is rejected by closing the connection without reply.
        writeln!(s_bad, "{}", json!({"channel": "wrong-channel", "tag": 1})).unwrap();
        let mut line = String::new();
        let n = BufReader::new(s_bad).read_line(&mut line).unwrap();
        assert_eq!(n, 0, "wrong channel should get EOF, got {line:?}");

        // 3. Valid request emits monotonic heartbeat `steps` and then final reply.
        let mut s = connect_local(&dir);
        writeln!(s, "{}", json!({"channel": channel, "tag": "ok"})).unwrap();
        let mut reader = BufReader::new(s);
        let mut heartbeats = Vec::new();
        let final_reply = loop {
            let mut l = String::new();
            let n = reader.read_line(&mut l).unwrap();
            assert!(n > 0, "unexpected EOF before final reply");
            let msg: Value = serde_json::from_str(&l).unwrap();
            if let Some(steps) = msg["steps"].as_u64() {
                heartbeats.push((steps, msg["progress"].clone()));
            } else {
                break msg;
            }
        };
        assert!(!heartbeats.is_empty(), "expected at least one heartbeat");
        for pair in heartbeats.windows(2) {
            assert!(
                pair[1].0 >= pair[0].0,
                "steps must be monotonic: {} -> {}",
                pair[0].0,
                pair[1].0
            );
        }
        assert_eq!(final_reply["echo"], "ok");
        assert_eq!(final_reply["reloaded"], "full");

        // 4. Clean close replies `{"closed":true}` and cleans up `<dir>/gpu` and `<dir>`.
        let mut s_close = connect_local(&dir);
        writeln!(s_close, "{}", json!({"channel": channel, "close": true})).unwrap();
        let mut close_line = String::new();
        BufReader::new(s_close).read_line(&mut close_line).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&close_line).unwrap(),
            json!({"closed": true})
        );
        handle.join().unwrap();
        assert!(!dir.join("gpu").exists(), "socket must be removed on close");
        assert!(!dir.exists(), "channel dir must be removed on close");
    }

    #[test]
    fn disconnect_cancels_active_capture_and_removes_work_dir() {
        let (dir, channel) = temp_channel_dir("cancel");
        let work_dir = temp().join(format!("pe-pw-work-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work_dir);
        fs::create_dir_all(&work_dir).unwrap();
        fs::write(work_dir.join("partial.png"), b"partial").unwrap();

        let started = Arc::new(AtomicBool::new(false));
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let started_h = started.clone();
        let saw_cancel_h = saw_cancel.clone();

        let server_dir = dir.clone();
        let cfg = WorkerConfig {
            idle_timeout: Duration::from_secs(30),
            heartbeat_interval: Duration::from_secs(1),
        };
        let handle = thread::spawn(move || {
            run_with_config(&server_dir, cfg, move || {
                let (started_h, saw_cancel_h) = (started_h.clone(), saw_cancel_h.clone());
                move |_req: &Value, cancelled: &AtomicBool, _progress: &ProgressTracker| {
                    started_h.store(true, Ordering::Release);
                    for _ in 0..200 {
                        if cancelled.load(Ordering::Acquire) {
                            saw_cancel_h.store(true, Ordering::Release);
                            return Err("Capture cancelled".into());
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    Ok(json!({"unexpected": true}))
                }
            })
            .unwrap();
        });

        let mut s = connect_local(&dir);
        writeln!(
            s,
            "{}",
            json!({"channel": channel, "work": work_dir})
        )
        .unwrap();
        // Wait until GPU thread begins executing, then abruptly drop the client socket.
        let t0 = Instant::now();
        while !started.load(Ordering::Acquire) {
            assert!(t0.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        drop(s);

        // Worker must notice EOF, flip `cancelled`, and delete `work_dir`.
        let t1 = Instant::now();
        while work_dir.exists() || !saw_cancel.load(Ordering::Acquire) {
            assert!(
                t1.elapsed() < Duration::from_secs(5),
                "cancel or work cleanup timed out (saw_cancel={}, work_exists={})",
                saw_cancel.load(Ordering::Acquire),
                work_dir.exists()
            );
            thread::sleep(Duration::from_millis(15));
        }

        let mut s_close = connect_local(&dir);
        writeln!(s_close, "{}", json!({"channel": channel, "close": true})).unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn idle_watchdog_shuts_down_and_cleans_up_automatically() {
        let (dir, _channel) = temp_channel_dir("idle");
        let server_dir = dir.clone();
        let cfg = WorkerConfig {
            idle_timeout: Duration::from_millis(120),
            heartbeat_interval: Duration::from_secs(1),
        };
        let t0 = Instant::now();
        run_with_config(&server_dir, cfg, || {
            move |_req: &Value, _cancelled: &AtomicBool, _progress: &ProgressTracker| {
                Ok(json!({}))
            }
        })
        .unwrap();
        assert!(t0.elapsed() >= Duration::from_millis(100));
        assert!(t0.elapsed() < Duration::from_secs(3));
        assert!(!dir.join("gpu").exists());
        assert!(!dir.exists());
    }

    /// A worker that answers at once, and would stay for 30 seconds.
    fn echo_worker(dir: &Path) -> thread::JoinHandle<()> {
        let dir = dir.to_path_buf();
        let cfg = WorkerConfig { idle_timeout: Duration::from_secs(30), heartbeat_interval: Duration::from_secs(1) };
        thread::spawn(move || {
            run_with_config(&dir, cfg, || {
                |req: &Value, _: &AtomicBool, _: &ProgressTracker| Ok(json!({"echo": req["tag"]}))
            })
            .unwrap()
        })
    }
    fn ends_soon(worker: thread::JoinHandle<()>) {
        let start = Instant::now();
        while !worker.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(5), "the worker never heard the close");
            thread::sleep(Duration::from_millis(10));
        }
        worker.join().unwrap();
    }

    #[test]
    fn clients_that_leave_at_once_do_not_block_the_next_one() {
        let (dir, channel) = temp_channel_dir("leave");
        let worker = echo_worker(&dir);
        for _ in 0..20 {
            drop(connect_local(&dir));
        }
        let mut s = connect_local(&dir);
        writeln!(s, "{}", json!({"channel": channel, "tag": "next"})).unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["echo"], "next");
        writeln!(connect_local(&dir), "{}", json!({"channel": channel, "close": true})).unwrap();
        ends_soon(worker);
    }

    /// The engine does not wait for an answer when a session ends.
    #[test]
    fn a_detached_close_is_heard_after_its_client_has_left() {
        for _ in 0..5 {
            let (dir, channel) = temp_channel_dir("detach");
            let worker = echo_worker(&dir);
            let mut s = connect_local(&dir);
            s.write_all(format!("{}\n", json!({"channel": channel, "close": true, "detach": true})).as_bytes()).unwrap();
            drop(s);
            ends_soon(worker);
            assert!(!dir.exists());
        }
    }

    #[test]
    fn ipc_accepts_requests_larger_than_4_mib() {
        assert_eq!(ipc::MAX_REQUEST_BYTES, 128 * 1024 * 1024);
        let (dir, channel) = temp_channel_dir("large-req");
        let server_dir = dir.clone();
        let cfg = WorkerConfig {
            idle_timeout: Duration::from_secs(30),
            heartbeat_interval: Duration::from_secs(1),
        };
        let worker = thread::spawn(move || {
            run_with_config(&server_dir, cfg, || {
                |req: &Value, _: &AtomicBool, _: &ProgressTracker| {
                    let len = req["payload"].as_str().map_or(0, str::len);
                    Ok(json!({"receivedBytes": len}))
                }
            })
            .unwrap();
        });

        let payload = "x".repeat(5 * 1024 * 1024);
        let mut s = connect_local(&dir);
        writeln!(s, "{}", json!({"channel": channel, "payload": payload})).unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap(),
            json!({"receivedBytes": 5 * 1024 * 1024})
        );

        writeln!(
            connect_local(&dir),
            "{}",
            json!({"channel": channel, "close": true})
        )
        .unwrap();
        ends_soon(worker);
    }
}
