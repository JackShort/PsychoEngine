//! Opt-in development control for an ordinary, interactive desktop game.
//! Only the I/O thread waits on the editor. At most one request can be in flight.
use crate::{Platform, Res};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Command {
    // Serde ignores extra fields on internally tagged unit variants. Empty
    // structs keep deny_unknown_fields effective for every command.
    Status {},
    Swap {
        path: PathBuf,
        #[serde(rename = "fromBuild", default, deserialize_with = "expected_build")]
        from_build: Option<String>,
    },
    Rollback {},
    Redo {},
}

// A missing field opts out of the check. A supplied null must not do so.
fn expected_build<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

impl Command {
    fn check(&self, running: &str) -> Res<()> {
        if let Self::Swap { path, from_build } = self {
            if from_build
                .as_deref()
                .is_some_and(|expected| expected != running)
            {
                return Err("Running build differs from fromBuild".into());
            }
            if path.as_os_str().is_empty() {
                return Err("Live swap requires a non-empty build path".into());
            }
        }
        Ok(())
    }
}

const MAX_LINE: usize = 16 * 1024;

fn request(input: &mut impl BufRead) -> io::Result<Option<Res<Command>>> {
    let mut data = Vec::new();
    if input
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut data)?
        == 0
    {
        return Ok(None);
    }
    if data.len() > MAX_LINE {
        if data.last() != Some(&b'\n') {
            input.skip_until(b'\n')?;
        }
        return Ok(Some(Err("Live request exceeds 16 KiB".into())));
    }
    // Serde also accepts positional arrays for tagged enums, e.g. ["rollback"].
    if !data.trim_ascii_start().starts_with(b"{") {
        return Ok(Some(
            Err("Expected a JSON object for a live request".into()),
        ));
    }
    Ok(Some(
        serde_json::from_slice(&data).map_err(|e| e.to_string()),
    ))
}

fn exchange(
    mut input: impl BufRead,
    mut output: impl Write,
    tx: Sender<Res<Command>>,
    replies: Receiver<Value>,
) -> io::Result<()> {
    while let Some(cmd) = request(&mut input)? {
        if tx.send(cmd).is_err() {
            break;
        }
        let Ok(reply) = replies.recv() else { break };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
    Ok(())
}

pub struct Editor {
    requests: Receiver<Res<Command>>,
    replies: Sender<Value>,
}

impl Editor {
    pub fn start() -> Res<Self> {
        let (tx, requests) = channel();
        let (replies, rx) = channel();
        std::thread::Builder::new()
            .name("live editor".into())
            .spawn(move || {
                // EOF or a disconnected editor leaves the game playable.
                let _ = exchange(io::stdin().lock(), io::stdout(), tx, rx);
            })
            .map_err(|e| format!("Cannot start live editor: {e}"))?;
        Ok(Self { requests, replies })
    }

    pub fn poll(&self, shell: &mut Platform) {
        let Ok(request) = self.requests.try_recv() else {
            return;
        };
        let before = shell.tick;
        let result = request.and_then(|cmd| {
            cmd.check(shell.runtime.bundle.build())?;
            match cmd {
                Command::Status {} => {
                    let report = shell.inspect();
                    Ok(json!({
                        "frames":report["metrics"]["frames"], "frameMs":report["metrics"]["frameMs"],
                        "camera":report["camera"], "uiDigest":report["ui"]["digest"],
                        "errors":report["errors"].as_array().map(Vec::len),
                    }))
                }
                Command::Swap { path, .. } => shell.live_swap(&path, Default::default()),
                Command::Rollback {} => shell.rollback_live_swap(),
                Command::Redo {} => shell.redo_live_swap(),
            }
        });
        let mut reply = json!({
            "ok":result.is_ok(), "build":shell.runtime.bundle.build(),
            "phase":shell.phase, "beforeTick":before, "tick":shell.tick,
        });
        match result {
            Ok(receipt) => reply["result"] = receipt,
            Err(reason) => reply["error"] = json!(reason),
        }
        let _ = self.replies.send(reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_requests_before_a_command_can_run() {
        for line in [
            r#"["rollback"]"#,
            r#"{"op":2}"#,
            r#"{"op":"swap","path":"a","path":"b"}"#,
            r#"{"op":"status","op":"rollback"}"#,
            r#"{"op":"status","unexpected":true}"#,
            r#"{"op":"rollback","fromBuild":"unexpected"}"#,
            r#"{"op":"redo","path":"unexpected"}"#,
            r#"{"op":"swap","path":"game","fromBuid":"typo"}"#,
            r#"{"op":"swap","path":"game","fromBuild":null}"#,
        ] {
            assert!(
                request(&mut line.as_bytes()).unwrap().unwrap().is_err(),
                "{line}"
            );
        }
    }

    #[test]
    fn swap_checks_the_current_build_and_needs_a_target() {
        let check = |line: &str| {
            request(&mut line.as_bytes())
                .unwrap()
                .unwrap()
                .unwrap()
                .check("now")
        };
        assert!(check(r#"{"op":"swap","path":"game","fromBuild":"old"}"#).is_err());
        assert!(check(r#"{"op":"swap","path":""}"#).is_err());
        assert!(check(r#"{"op":"swap","path":"game","fromBuild":"now"}"#).is_ok());
        assert!(check(r#"{"op":"swap","path":"game"}"#).is_ok());
    }

    #[test]
    fn line_limit_includes_the_terminator_without_eating_the_next_line() {
        let status = r#"{"op":"status"}"#;
        let exact = format!("{status:width$}\n", width = MAX_LINE - 1);
        let text = format!("{exact} {exact}\t {status}\r\n");
        let mut input = text.as_bytes();
        assert_eq!(request(&mut input).unwrap(), Some(Ok(Command::Status {})));
        assert!(request(&mut input).unwrap().unwrap().is_err());
        assert_eq!(request(&mut input).unwrap(), Some(Ok(Command::Status {})));
        assert!(request(&mut input).unwrap().is_none());
    }

    #[test]
    fn a_lost_reply_pipe_stops_later_commands() {
        let input = b"{\"op\":\"status\"}\n{\"op\":\"rollback\"}\n";
        let (tx, requests) = channel();
        let (replies, rx) = channel();
        replies.send(json!({"ok": true})).unwrap();
        drop(replies);
        let closed: &mut [u8] = &mut [];
        assert!(exchange(&input[..], closed, tx, rx).is_err());
        assert_eq!(
            requests.into_iter().collect::<Vec<_>>(),
            vec![Ok(Command::Status {})]
        );
    }

    #[test]
    fn bad_lines_do_not_swallow_the_next_request() {
        let text = format!(
            "{}\n{{broken\n{{\"op\":\"swap\"}}\n{{\"op\":\"status\"}}\n",
            "x".repeat(MAX_LINE * 3)
        );
        let mut input = text.as_bytes();
        for _ in 0..3 {
            assert!(request(&mut input).unwrap().unwrap().is_err());
        }
        assert_eq!(request(&mut input).unwrap(), Some(Ok(Command::Status {})));
        assert!(request(&mut input).unwrap().is_none());
    }

    #[test]
    fn reads_a_fenced_swap_and_returns_ordered_replies_until_eof() {
        let input = b"{\"op\":\"swap\",\"path\":\"a b\",\"fromBuild\":\"old\"}\n{\"op\":\"rollback\"}\n{\"op\":\"redo\"}\n";
        let (tx, requests) = channel();
        let (replies, rx) = channel();
        let mut output = Vec::new();
        for n in 1..=3 {
            replies.send(json!({"n":n})).unwrap();
        }
        exchange(&input[..], &mut output, tx, rx).unwrap();
        assert_eq!(
            requests.into_iter().collect::<Vec<_>>(),
            vec![
                Ok(Command::Swap {
                    path: "a b".into(),
                    from_build: Some("old".into())
                }),
                Ok(Command::Rollback {}),
                Ok(Command::Redo {}),
            ]
        );
        assert_eq!(output, b"{\"n\":1}\n{\"n\":2}\n{\"n\":3}\n");
    }
}
