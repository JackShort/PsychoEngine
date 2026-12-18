//! The HTTP bridge handles framing and the private same-origin boundary.
//! All seat, authority, clock and content checks live in host.rs.
use super::*;
use std::io::{self, Read};
use std::sync::{
    Arc, Mutex,
    mpsc::{self, SyncSender},
};
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
fn header<'a>(req: &'a Request, name: &'static str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}
// Socket writes of a large client binary must not stall the authority
// clock or another peer's input. Keep the worker count and queue bounded.
// Static files share a single allocation while responses are in flight.
type Reply = (Request, u16, &'static str, Arc<[u8]>);
struct Replies(SyncSender<Reply>);
impl Replies {
    fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel::<Reply>(12);
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..4 {
            let queue = Arc::clone(&rx);
            std::thread::spawn(move || {
                loop {
                    let msg = queue.lock().unwrap().recv();
                    let Ok((req, status, mime, body)) = msg else {
                        break;
                    };
                    answer(req, status, mime, body)
                }
            });
        }
        Self(tx)
    }
    fn send(&self, req: Request, status: u16, mime: &'static str, data: impl Into<Arc<[u8]>>) {
        if let Err(error) = self.0.try_send((req, status, mime, data.into())) {
            let (req, _, _, _) = match error {
                mpsc::TrySendError::Full(reply) | mpsc::TrySendError::Disconnected(reply) => reply,
            };
            answer(req, 503, "text/plain", Arc::from([]));
        }
    }
}
fn answer(req: Request, status: u16, mime: &str, data: Arc<[u8]>) {
    let length = data.len();
    let mut response = Response::new(
        StatusCode(status),
        Vec::new(),
        io::Cursor::new(data),
        Some(length),
        None,
    );
    for (k, v) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("Referrer-Policy", "no-referrer"),
        (
            "Content-Security-Policy",
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; img-src data:; frame-ancestors 'none'",
        ),
    ] {
        response.add_header(Header::from_bytes(k, v).unwrap());
    }
    let _ = req.respond(response);
}

pub(super) struct Http {
    server: Server,
    host: String,
    origin: String,
    prefix: String,
    transport_json: Option<Arc<[u8]>>,
    replies: Replies,
}
impl Http {
    pub fn new(path: &str, lobby: bool, spectators: bool) -> Result<Self> {
        let server =
            Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("loopback listener: {e}"))?;
        let host = server.server_addr().to_string();
        let origin = format!("http://{host}");
        let transport_json = lobby.then(|| {
            json!({
                "transport": "http",
                "push": false,
                "lobby": true,
                "spectators": spectators
            })
            .to_string()
            .into_bytes()
            .into()
        });
        Ok(Self {
            server,
            host,
            origin,
            prefix: format!("/{path}/"),
            transport_json,
            replies: Replies::new(),
        })
    }
    fn request(&self, req: &mut Request) -> HostRequest {
        if header(req, "Host") != Some(self.host.as_str()) || !req.url().starts_with(&self.prefix) {
            return HostRequest::Invalid;
        }
        let path = &req.url()[self.prefix.len()..];
        let invitation = header(req, "Authorization")
            .and_then(|x| x.strip_prefix("Bearer "))
            .map(str::to_owned);
        if req.method() == &Method::Get {
            return HostRequest::Read {
                invitation,
                path: path.to_owned(),
            };
        }
        if req.method() != &Method::Post
            || path != "messages"
            || header(req, "Origin") != Some(self.origin.as_str())
            || header(req, "Content-Type") != Some("application/json")
            || req.body_length().is_none_or(|len| len > 32768)
        {
            return HostRequest::Invalid;
        }
        let Some(invitation) = invitation else {
            return HostRequest::Invalid;
        };
        let mut body = Vec::new();
        if req.as_reader().take(32769).read_to_end(&mut body).is_err() {
            return HostRequest::Invalid;
        }
        HostRequest::Message { invitation, body }
    }
}
impl HostTransport for Http {
    type Ticket = Request;
    fn name(&self) -> &str {
        "http-reliable"
    }
    fn address(&self) -> String {
        format!("{}{}", self.origin, self.prefix)
    }
    fn receive(&mut self, wait: Duration) -> Result<Option<(Request, HostRequest)>> {
        loop {
            let Some(mut req) = self.server.recv_timeout(wait)? else {
                return Ok(None);
            };
            if let Some(meta) = &self.transport_json
                && req.method() == &Method::Get
                && header(&req, "Host") == Some(self.host.as_str())
                && req.url().starts_with(&self.prefix)
                && &req.url()[self.prefix.len()..] == "transport.json"
            {
                self.replies
                    .send(req, 200, "application/json", Arc::clone(meta));
                continue;
            }
            let message = self.request(&mut req);
            return Ok(Some((req, message)));
        }
    }
    fn respond(&mut self, ticket: Request, reply: HostReply) {
        self.replies
            .send(ticket, reply.status, reply.content_type, reply.body)
    }
}
