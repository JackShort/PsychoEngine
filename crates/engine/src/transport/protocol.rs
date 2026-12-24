//! The daemon protocol over any byte stream.
//!
//! One connection carries one request line and one response line, both JSON
//! terminated by `\n`. Nothing here names a socket or a pipe: the Unix and
//! Windows endpoints only bind, accept and connect, then hand their stream to
//! [`serve`] or [`exchange`]. That keeps this layer testable on every host.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// Largest accepted request line, newline included.
pub const REQUEST_LIMIT: u64 = crate::registry::MAX_INPUT as u64;
/// Largest response line a client reads, newline included.
pub const RESPONSE_LIMIT: u64 = 128 * 1024 * 1024;
/// Connections served at once. Further connections are dropped unanswered.
pub const CONNECTIONS: usize = 128;
/// Per-call read and write budget for a daemon worker.
pub const SERVER_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a client waits for the response line.
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(720);
/// The only accepted Windows pipe namespace: local, never `\\server\pipe\`.
pub const PIPE_PREFIX: &str = r"\\.\pipe\";

/// Read one JSON line. `Ok(None)` is a clean end of input.
pub fn frame(input: &mut impl BufRead) -> Result<Option<Value>> {
    let mut bytes = vec![];
    if input.take(REQUEST_LIMIT + 1).read_until(b'\n', &mut bytes)? == 0 {
        return Ok(None);
    }
    if bytes.len() as u64 > REQUEST_LIMIT {
        if !bytes.ends_with(b"\n") {
            input.skip_until(b'\n')?;
        }
        anyhow::bail!("request exceeds 64 MiB")
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

/// Daemon side of one connection: read a request, write the answer.
/// A missing, oversized or malformed request gets the fixed invalid reply.
pub fn serve<S: Read + Write>(
    stream: &mut S,
    answer: impl FnOnce(&Value) -> Value,
) -> io::Result<()> {
    let reply = match frame(&mut BufReader::new(&mut *stream)) {
        Ok(Some(request)) => answer(&request),
        _ => json!({"error":"invalid envelope"}),
    };
    // One buffer, one write: a polled pipe pays per call.
    let mut bytes = serde_json::to_vec(&reply)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)?;
    stream.flush()
}

/// Client side of one connection: write a request, read the answer.
pub fn exchange<S: Read + Write>(stream: &mut S, request: &Value) -> Result<Value> {
    let mut bytes = serde_json::to_vec(request)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() as u64 <= REQUEST_LIMIT,
        crate::registry::oversized(request["op"].as_str().unwrap_or("this request"), bytes.len(), request.get("args"))
    );
    stream.write_all(&bytes)?;
    stream.flush()?;
    let mut line = vec![];
    BufReader::new(&mut *stream)
        .take(RESPONSE_LIMIT)
        .read_until(b'\n', &mut line)?;
    ensure!(
        !line.is_empty(),
        "daemon closed the connection without a reply"
    );
    ensure!(
        line.ends_with(b"\n") || (line.len() as u64) < RESPONSE_LIMIT,
        "response exceeds 128 MiB"
    );
    Ok(serde_json::from_slice(&line)?)
}

/// Shared cap on concurrent connections. A [`Slot`] returns itself on drop,
/// including when a worker panics.
#[derive(Clone, Default)]
pub struct Slots(Arc<AtomicUsize>);
pub struct Slot(Arc<AtomicUsize>);
impl Slots {
    pub fn take(&self) -> Option<Slot> {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < CONNECTIONS).then_some(n + 1)
            })
            .ok()
            .map(|_| Slot(self.0.clone()))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Serve one connection on a thread of its own, with the stack an operation
/// has in the CLI. If the system has no thread left, the connection closes
/// unanswered and the daemon goes on.
pub fn worker(run: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("request".into())
        .stack_size(crate::runner::STACK)
        .spawn(run);
}

/// Validate a Windows daemon address and return it unchanged.
/// Accepts `\\.\pipe\NAME` where NAME has no path separators or control
/// characters and the whole string is at most 256 characters, the system limit.
pub fn pipe_name(address: &str) -> Result<&str> {
    let head = address.get(..PIPE_PREFIX.len()).unwrap_or("");
    ensure!(
        head.eq_ignore_ascii_case(PIPE_PREFIX),
        r"pipe address must look like \\.\pipe\NAME"
    );
    let name = &address[PIPE_PREFIX.len()..];
    ensure!(!name.is_empty(), "pipe name is empty");
    ensure!(
        address.chars().count() <= 256,
        "pipe address exceeds 256 characters"
    );
    ensure!(
        !name.chars().any(|c| matches!(c, '\\' | '/') || c.is_control()),
        "pipe name contains a separator or control character"
    );
    Ok(address)
}

/// Security descriptor for the daemon pipe, in SDDL. The current user is the
/// owner and holds the only access entry. `P` blocks inherited entries, so no
/// other account, including the default Everyone read entry, gets through.
pub fn pipe_sddl(sid: &str) -> Result<String> {
    ensure!(
        sid.starts_with("S-1-")
            && sid.len() <= 184
            && sid[4..].split('-').all(|part| {
                !part.is_empty() && part.len() <= 20 && part.bytes().all(|b| b.is_ascii_digit())
            }),
        "unexpected account identifier"
    );
    Ok(format!("O:{sid}D:P(A;;GA;;;{sid})"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{registry, service::Service, transport};
    use std::io::Cursor;

    /// The daemon end of a connection with scripted input and captured output.
    struct Wire {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
        chunk: usize,
    }
    impl Wire {
        fn new(input: impl Into<Vec<u8>>) -> Self {
            Self {
                input: Cursor::new(input.into()),
                output: vec![],
                chunk: usize::MAX,
            }
        }
        fn reply(&self) -> Value {
            assert_eq!(
                self.output.iter().filter(|b| **b == b'\n').count(),
                1,
                "exactly one response line"
            );
            assert!(self.output.ends_with(b"\n"));
            serde_json::from_slice(&self.output).unwrap()
        }
    }
    impl Read for Wire {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(self.chunk);
            self.input.read(&mut buf[..n])
        }
    }
    impl Write for Wire {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let n = buf.len().min(self.chunk);
            self.output.extend_from_slice(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A whole daemon behind `Read + Write`: bytes written are the request,
    /// the first read runs [`serve`] and yields the response. No OS endpoint.
    struct Daemon {
        service: Service,
        sent: Vec<u8>,
        reply: Option<Cursor<Vec<u8>>>,
        chunk: usize,
    }
    impl Daemon {
        fn new(service: Service, chunk: usize) -> Self {
            Self {
                service,
                sent: vec![],
                reply: None,
                chunk,
            }
        }
    }
    impl Write for Daemon {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let n = buf.len().min(self.chunk);
            self.sent.extend_from_slice(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Read for Daemon {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.reply.is_none() {
                let mut wire = Wire::new(std::mem::take(&mut self.sent));
                wire.chunk = self.chunk;
                serve(&mut wire, |request| {
                    transport::handle(&self.service, request)
                })?;
                self.reply = Some(Cursor::new(wire.output));
            }
            let n = buf.len().min(self.chunk);
            self.reply.as_mut().unwrap().read(&mut buf[..n])
        }
    }

    fn service(actor: &str) -> Service {
        let mut service = Service::local();
        service.actor = actor.into();
        service
    }
    fn request(actor: &str, op: &str) -> Value {
        json!({"api":world::ENGINE_API,"id":"t-1","actor":actor,"schema":&*registry::DIGEST,"op":op,"args":{}})
    }

    #[test]
    fn serve_answers_one_request_with_one_line() {
        let service = service("local");
        let mut wire = Wire::new(format!("{}\n", request("local", "capabilities")));
        serve(&mut wire, |r| transport::handle(&service, r)).unwrap();
        let reply = wire.reply();
        assert_eq!(reply["id"], "t-1");
        assert_eq!(reply["actor"], "local");
        assert_eq!(reply["api"], world::ENGINE_API);
        assert_eq!(reply["result"]["protocol"], world::ENGINE_API);
        assert!(reply.get("error").is_none());
    }

    #[test]
    fn serve_reads_only_the_first_line_and_accepts_a_missing_newline() {
        let service = service("local");
        let first = request("local", "capabilities");
        let mut second = request("local", "capabilities");
        second["id"] = json!("t-2");
        let mut wire = Wire::new(format!("{first}\n{second}\n"));
        serve(&mut wire, |r| transport::handle(&service, r)).unwrap();
        assert_eq!(wire.reply()["id"], "t-1");
        // A peer that closes its write half without a newline is still framed.
        let mut wire = Wire::new(first.to_string());
        serve(&mut wire, |r| transport::handle(&service, r)).unwrap();
        assert_eq!(wire.reply()["id"], "t-1");
    }

    #[test]
    fn serve_rejects_empty_malformed_and_oversized_input() {
        let invalid = json!({"error":"invalid envelope"});
        let mut oversized = vec![b' '; REQUEST_LIMIT as usize + 1];
        oversized.push(b'\n');
        for input in [vec![], b"{not json\n".to_vec(), b"\n".to_vec(), oversized] {
            let mut wire = Wire::new(input);
            let mut called = false;
            serve(&mut wire, |_| {
                called = true;
                json!({})
            })
            .unwrap();
            assert!(!called, "the handler never sees an invalid frame");
            assert_eq!(wire.reply(), invalid);
        }
    }

    #[test]
    fn serve_accepts_a_request_of_exactly_the_limit() {
        let mut line = b"{\"pad\":\"".to_vec();
        line.resize(REQUEST_LIMIT as usize - 3, b'x');
        line.extend_from_slice(b"\"}\n");
        assert_eq!(line.len() as u64, REQUEST_LIMIT);
        let mut wire = Wire::new(line);
        serve(&mut wire, |r| json!({"length":r["pad"].as_str().unwrap().len()})).unwrap();
        assert_eq!(wire.reply()["length"], REQUEST_LIMIT - 11);
    }

    #[test]
    fn envelope_errors_travel_as_responses() {
        let service = service("local");
        let cases = [
            (request("other", "capabilities"), "actor mismatch"),
            (
                {
                    let mut r = request("local", "capabilities");
                    r["api"] = json!("0");
                    r
                },
                "incompatible API version",
            ),
            (request("local", "no.such.operation"), "no.such.operation"),
        ];
        for (request, needle) in cases {
            let mut wire = Wire::new(format!("{request}\n"));
            serve(&mut wire, |r| transport::handle(&service, r)).unwrap();
            let reply = wire.reply();
            assert!(reply.get("result").is_none());
            assert!(
                reply["error"].to_string().contains(needle),
                "{} lacks {needle}",
                reply["error"]
            );
        }
        let mut stale = request("local", "capabilities");
        stale["schema"] = json!("stale");
        let mut wire = Wire::new(format!("{stale}\n"));
        serve(&mut wire, |r| transport::handle(&service, r)).unwrap();
        assert_eq!(wire.reply()["error"]["code"], "schema_changed");
    }

    #[test]
    fn exchange_round_trips_through_an_in_memory_daemon() {
        // One byte per call exercises short reads and short writes, which is
        // how a polled pipe behaves under load.
        for chunk in [usize::MAX, 1, 7] {
            let mut daemon = Daemon::new(service("local"), chunk);
            let reply = exchange(&mut daemon, &request("local", "capabilities")).unwrap();
            assert_eq!(reply["id"], "t-1");
            assert_eq!(reply["result"]["actor"], "local");
        }
    }

    #[test]
    fn client_call_uses_the_same_envelope_as_the_local_path() {
        // What `Client::call` sends over a daemon stream must be answered the
        // same way as its in-process call.
        let client = transport::Client {
            service: service("agent"),
            socket: None,
        };
        let local = client.call("capabilities", json!({})).unwrap();
        let mut daemon = Daemon::new(service("agent"), 3);
        let reply = exchange(&mut daemon, &request("agent", "capabilities")).unwrap();
        assert_eq!(reply["result"], local);
        // A daemon serving another actor refuses the same request.
        let mut daemon = Daemon::new(service("someone"), 3);
        let reply = exchange(&mut daemon, &request("agent", "capabilities")).unwrap();
        assert!(reply["error"].to_string().contains("actor mismatch"));
    }

    #[test]
    fn exchange_reports_a_silent_or_oversized_daemon() {
        let mut silent = Wire::new(vec![]);
        let error = exchange(&mut silent, &json!({"id":1})).unwrap_err();
        assert!(error.to_string().contains("without a reply"));
        assert_eq!(silent.output, b"{\"id\":1}\n");
        let mut flood = Wire::new(vec![b'1'; RESPONSE_LIMIT as usize + 16]);
        let error = exchange(&mut flood, &json!({"id":1})).unwrap_err();
        assert!(error.to_string().contains("exceeds 128 MiB"));
        let big = json!({"op":"scene.patch","args":{"ops":[{"op":"create","id":"ground","pad":"x".repeat(REQUEST_LIMIT as usize)}]}});
        let mut unused = Wire::new(vec![]);
        let error = exchange(&mut unused, &big).unwrap_err().to_string();
        assert!(error.contains("scene.patch") && error.contains("ops[0] (create ground)"), "{error}");
        assert!(unused.output.is_empty(), "an oversized request is not sent");
    }

    #[test]
    fn slots_cap_concurrent_connections_and_release_on_drop() {
        let slots = Slots::default();
        let mut held: Vec<_> = (0..CONNECTIONS).map(|_| slots.take().unwrap()).collect();
        assert!(slots.take().is_none());
        held.pop();
        let again = slots.take();
        assert!(again.is_some());
        assert!(slots.take().is_none());
        drop(held);
        drop(again);
        assert_eq!(slots.0.load(Ordering::Acquire), 0);
        let worker = slots.clone();
        let _ = std::thread::spawn(move || {
            let _slot = worker.take().unwrap();
            panic!("worker failed");
        })
        .join();
        assert_eq!(slots.0.load(Ordering::Acquire), 0, "a panic returns its slot");
    }

    #[test]
    fn pipe_names_are_local_and_flat() {
        assert_eq!(
            pipe_name(r"\\.\pipe\psychoengine-dev").unwrap(),
            r"\\.\pipe\psychoengine-dev"
        );
        assert!(pipe_name(r"\\.\PIPE\Game.1").is_ok());
        for bad in [
            "",
            "/tmp/engine.sock",
            r"C:\pipes\engine",
            r"\\.\pipe\",
            r"\\server\pipe\engine",
            r"\\.\pipe\a\b",
            r"\\.\pipe\a/b",
            "\\\\.\\pipe\\a\nb",
            "\\\\.\\pipe\\a\0b",
            r"\\?\pipe\engine",
            "é",
        ] {
            assert!(pipe_name(bad).is_err(), "{bad:?} should be refused");
        }
        let longest = format!("{PIPE_PREFIX}{}", "n".repeat(256 - PIPE_PREFIX.len()));
        assert!(pipe_name(&longest).is_ok());
        assert!(pipe_name(&format!("{longest}n")).is_err());
    }

    #[test]
    fn pipe_descriptor_names_only_the_current_user() {
        let sid = "S-1-5-21-1004336348-1177238915-682003330-1001";
        let sddl = pipe_sddl(sid).unwrap();
        assert_eq!(sddl, format!("O:{sid}D:P(A;;GA;;;{sid})"));
        assert_eq!(sddl.matches("(A;").count(), 1, "a single allow entry");
        assert!(!sddl.contains("WD") && !sddl.contains("AU") && !sddl.contains("BA"));
        for bad in ["", "WD", "S-1-", "S-1-5-21)(A;;GA;;;WD", "S-1-5--32", "S-1-5-x"] {
            assert!(pipe_sddl(bad).is_err(), "{bad:?} should be refused");
        }
    }
}
