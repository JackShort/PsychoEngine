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

fn bind(path: &Path) -> Result<UnixListener> {
    ensure!(path.is_absolute(), "socket path must be absolute");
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
        std::thread::spawn(move || {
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
}
