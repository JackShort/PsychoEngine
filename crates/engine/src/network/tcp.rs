//! Local, message-only line transport for native clients and test harnesses.
//! Each loopback connection carries one request and one correlated response.
//! A bounded worker pool isolates the host tick clock from slow readers.
use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    time::Duration,
};
type Ticket = SyncSender<HostReply>;
type Pending = (Ticket, HostRequest);
const TIMEOUT: Duration = Duration::from_secs(4);

fn parse(reader: impl Read) -> HostRequest {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Frame {
        invitation: String,
        message: Value,
    }
    let mut bytes = Vec::new();
    if BufReader::new(reader.take(33793))
        .read_until(b'\n', &mut bytes)
        .is_err()
        || bytes.len() > 33792
        || bytes.last() != Some(&b'\n')
    {
        return HostRequest::Invalid;
    }
    let Ok(frame) = serde_json::from_slice::<Frame>(&bytes) else {
        return HostRequest::Invalid;
    };
    HostRequest::Message {
        invitation: frame.invitation,
        body: frame.message.to_string().into_bytes(),
    }
}
fn deliver(mut stream: TcpStream, queue: &SyncSender<Pending>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let req = parse(&stream);
    let (tx, rx) = mpsc::sync_channel(1);
    if queue.try_send((tx, req)).is_ok()
        && let Ok(reply) = rx.recv_timeout(TIMEOUT)
    {
        write!(stream, "{{\"status\":{},\"body\":", reply.status)?;
        stream.write_all(&reply.body)?;
        stream.write_all(b"}\n")
    } else {
        stream.write_all(b"{\"status\":503,\"body\":{\"message\":\"The game host is busy.\"}}\n")
    }
}

pub(super) struct JsonLines {
    addr: String,
    incoming: Receiver<Pending>,
}
impl JsonLines {
    pub fn new() -> Result<Self> {
        let server = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = format!("tcp://{}", server.local_addr()?);
        let (send, wait) = mpsc::sync_channel::<TcpStream>(16);
        let sockets = Arc::new(Mutex::new(wait));
        let (relay, incoming) = mpsc::sync_channel::<Pending>(8);
        for _ in 0..4 {
            let tx = relay.clone();
            let rx = Arc::clone(&sockets);
            std::thread::spawn(move || {
                loop {
                    let stream = rx.lock().unwrap().recv();
                    let Ok(stream) = stream else { break };
                    let _ = deliver(stream, &tx);
                }
            });
        }
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                if let Err(mpsc::TrySendError::Disconnected(_)) = send.try_send(stream) {
                    break;
                }
            }
        });
        Ok(Self { addr, incoming })
    }
}
impl HostTransport for JsonLines {
    type Ticket = Ticket;
    fn name(&self) -> &str {
        "tcp-json"
    }
    fn address(&self) -> String {
        self.addr.clone()
    }
    fn receive(&mut self, wait: Duration) -> Result<Option<Pending>> {
        match self.incoming.recv_timeout(wait) {
            Ok(frame) => Ok(Some(frame)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => bail!("local transport closed"),
        }
    }
    fn respond(&mut self, ticket: Ticket, reply: HostReply) {
        let _ = ticket.try_send(reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_is_bounded() {
        let valid = b"{\"invitation\":\"private\",\"message\":{\"op\":\"sync\"}}\n";
        let HostRequest::Message { invitation, body } = parse(&valid[..]) else {
            panic!("missing message")
        };
        assert_eq!(invitation, "private");
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"op":"sync"})
        );
        assert!(matches!(
            parse(&valid[..valid.len() - 1]),
            HostRequest::Invalid
        ));
        assert!(matches!(parse(&vec![0u8; 35000][..]), HostRequest::Invalid));
    }
}
