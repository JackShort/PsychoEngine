//! Unix-socket endpoint for the daemon. The socket file is mode 0600, so the
//! owning user is the boundary. The protocol itself lives in `protocol`.
use super::protocol::{self, Slots};
use crate::service::Service;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::Path,
};

pub const USAGE: &str = "use daemon --socket /absolute/path.sock";

pub fn connect(path: &Path, request: &Value) -> Result<Value> {
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(protocol::CLIENT_TIMEOUT))?;
    protocol::exchange(&mut stream, request)
}

pub(super) fn bind(path: &Path) -> Result<UnixListener> {
    use std::os::unix::fs::DirBuilderExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    ensure!(path.is_absolute(), "socket path must be absolute");
    static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

    // Stage the socket inside an owner-only (0700) sibling directory, restrict
    // its mode to 0600 while unreachable by other local users, then hard-link it
    // atomically into place. `hard_link` fails with `AlreadyExists` so a live
    // socket is never replaced, eliminating the bind->chmod TOCTOU window.
    if let Some(parent) = path.parent() {
        let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let stage_dir = parent.join(format!(".pe-{}-{seq}", std::process::id()));
        let stage_sock = stage_dir.join("s");
        // Stay safely below macOS's 104-byte sockaddr_un sun_path limit.
        if stage_sock.as_os_str().len() < 100 {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&stage_dir)
                .with_context(|| format!("could not stage private dir for {}", path.display()))?;
            struct Cleanup {
                sock: std::path::PathBuf,
                dir: std::path::PathBuf,
            }
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = fs::remove_file(&self.sock);
                    let _ = fs::remove_dir(&self.dir);
                }
            }
            let _cleanup = Cleanup {
                sock: stage_sock.clone(),
                dir: stage_dir,
            };
            let listener = UnixListener::bind(&stage_sock).with_context(|| {
                format!("could not bind {}. Choose a fresh socket", path.display())
            })?;
            fs::set_permissions(&stage_sock, fs::Permissions::from_mode(0o600))?;
            fs::hard_link(&stage_sock, path).with_context(|| {
                format!("could not bind {}. Choose a fresh socket", path.display())
            })?;
            return Ok(listener);
        }
    }

    let listener = UnixListener::bind(path)
        .with_context(|| format!("could not bind {}. Choose a fresh socket", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn accept(listener: UnixListener, service: Service) {
    let slots = Slots::default();
    for socket in listener.incoming() {
        let Ok(mut socket) = socket else { continue };
        let Some(slot) = slots.take() else { continue };
        let service = service.clone();
        protocol::worker(move || {
            let _slot = slot;
            let _ = socket.set_read_timeout(Some(protocol::SERVER_TIMEOUT));
            let _ = socket.set_write_timeout(Some(protocol::SERVER_TIMEOUT));
            let _ = protocol::serve(&mut socket, |request| super::handle(&service, request));
        });
    }
}

pub fn listen(service: Service, path: &Path) -> Result<()> {
    let listener = bind(path)?;
    eprintln!("Listening on {}", path.display());
    accept(listener, service);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{registry, transport::Client};
    use serde_json::json;

    #[test]
    fn daemon_socket_is_private_and_answers_the_shared_protocol() {
        // Unix socket paths are short, particularly on macOS.
        let path = Path::new("/tmp").join(format!("pe-daemon-test-{}.sock", std::process::id()));
        let _ = fs::remove_file(&path);
        assert!(bind(Path::new("relative.sock")).is_err());
        let listener = bind(&path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(bind(&path).is_err(), "a live socket is never replaced");
        let mut service = Service::local();
        service.actor = "socket-test".into();
        let daemon = service.clone();
        std::thread::spawn(move || accept(listener, daemon));
        let client = Client {
            service,
            socket: Some(path.clone()),
        };
        let remote = client.call("capabilities", json!({})).unwrap();
        assert_eq!(remote["actor"], "socket-test");
        assert_eq!(remote["schema"], *registry::DIGEST);
        // Faults keep their structure across the stream.
        let error = client.call("describe", json!({"name":"no.such"})).unwrap_err();
        assert!(error.downcast_ref::<crate::error::Fault>().is_some());
        // A client configured for another actor is refused by the daemon.
        let mut stranger = Service::local();
        stranger.actor = "stranger".into();
        let other = Client {
            service: stranger,
            socket: Some(path.clone()),
        };
        assert!(other.call("capabilities", json!({})).is_err());
        let raw = json!({"api":world::ENGINE_API,"id":7,"actor":"socket-test","op":"capabilities","args":{}});
        assert_eq!(connect(&path, &raw).unwrap()["id"], 7);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn daemon_socket_never_appears_with_permissive_mode_during_bind() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        for round in 0..40 {
            let path = Path::new("/tmp").join(format!(
                "pe-toctou-test-{}-{round}.sock",
                std::process::id()
            ));
            let _ = fs::remove_file(&path);
            let done = Arc::new(AtomicBool::new(false));
            let seen_bad = Arc::new(AtomicBool::new(false));
            let watch_path = path.clone();
            let watch_done = Arc::clone(&done);
            let watch_bad = Arc::clone(&seen_bad);
            let watcher = std::thread::spawn(move || {
                while !watch_done.load(Ordering::Relaxed) {
                    if let Ok(meta) = fs::symlink_metadata(&watch_path)
                        && meta.permissions().mode() & 0o777 != 0o600
                    {
                        watch_bad.store(true, Ordering::Relaxed);
                        break;
                    }
                }
            });
            std::thread::yield_now();
            let listener = bind(&path).unwrap();
            done.store(true, Ordering::Relaxed);
            watcher.join().unwrap();
            drop(listener);
            let _ = fs::remove_file(&path);
            assert!(
                !seen_bad.load(Ordering::Relaxed),
                "socket became visible with non-0600 permissions before chmod completed (round {round})"
            );
        }
    }
}
