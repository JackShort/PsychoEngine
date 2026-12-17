//! One explicitly requested, sealed executable per bounded transaction.
//! Messages are fixed-width little-endian words. Every expected input and
//! reply size is known before spawning, including lifecycle traffic.
use super::*;
use authority::Executable;
use world::plugins::simulation::exchange::{Record, token};

const MAGIC: u32 = u32::from_le_bytes(*b"OENG");
const OPEN: u32 = 1;
const CALL: u32 = 2;
const RESET: u32 = 3;
const CLOSE: u32 = 4;
const REPLY: u32 = 0x80000000;
const HEADER: usize = 7;

struct Frame {
    op: u32,
    token: u32,
    body: Vec<u32>,
    output: Option<Record>,
}
impl Frame {
    fn empty(op: u32) -> Self {
        Self {
            op,
            token: 0,
            body: vec![],
            output: None,
        }
    }
    fn expected(&self) -> usize {
        self.output.as_ref().map_or(0, Record::words)
    }
    fn bytes(&self, sequence: u32) -> Vec<u8> {
        [
            MAGIC,
            ABI,
            self.op,
            sequence,
            self.token,
            self.body.len() as u32,
            0,
        ]
        .iter()
        .chain(&self.body)
        .flat_map(|v| v.to_le_bytes())
        .collect()
    }
    fn validate(&self, seq: u32, header: [u32; HEADER]) -> Result<()> {
        let [magic, version, op, n, token, words, status] = header;
        if [magic, version, op, n, token] != [MAGIC, ABI, self.op | REPLY, seq, self.token]
            || (status == 0 && words as usize != self.expected())
            || (status != 0 && (words != 0 || status > 5))
        {
            return fault(
                "native_protocol",
                "Invalid frame identity, sequence, length or status",
                json!({"frame":seq,"operation":self.op}),
            );
        }
        if status != 0 {
            let reason = match status {
                1 => "protocol",
                2 => "method",
                3 => "shape",
                4 => "refused",
                _ => "failed",
            };
            return fault(
                "native_guest",
                "Guest declined the exchange",
                json!({"frame":seq,"status":status,"reason":reason}),
            );
        }
        Ok(())
    }
}

pub(super) struct Plan {
    frames: Vec<Frame>,
    repeats: usize,
    calls: usize,
    input: usize,
    output: usize,
    timeout: u32,
}

impl Plan {
    pub(super) fn new(name: &str, pin: &Pin, cases: &[Case], repeat: bool) -> Result<Self> {
        ensure!(
            (1..=MAX_CASES).contains(&cases.len()),
            "native exchange requires 1..16 cases"
        );
        let mut hello = Frame::empty(OPEN);
        let methods = pin.enabled();
        hello.body = vec![token(name), methods.len() as u32];
        for k in methods {
            let m = pin.method(k)?;
            hello.body.extend([
                token(k),
                record(&m.params)?.words() as u32,
                record(&m.results)?.words() as u32,
            ]);
        }
        let repeats = if repeat { 2 } else { 1 };
        let mut frames = vec![hello];
        for _ in 0..repeats {
            for c in cases {
                let m = pin.method(&c.method)?;
                if frames.len() > 1 {
                    frames.push(Frame::empty(RESET))
                }
                frames.push(Frame {
                    op: CALL,
                    token: token(&c.method),
                    body: pack(&record(&m.params)?, &c.args)?,
                    output: Some(record(&m.results)?),
                });
            }
        }
        frames.push(Frame::empty(CLOSE));
        let input = frames
            .iter()
            .map(|f| 4 * (HEADER + f.body.len()))
            .sum::<usize>();
        let output = frames
            .iter()
            .map(|f| 4 * (HEADER + f.expected()))
            .sum::<usize>();
        let limits = &pin.manifest.limits;
        if input > limits.input_bytes || output > limits.output_bytes {
            return fault(
                "native_limit",
                "Exchange exceeds the declared byte budget",
                json!({"inputBytes":input,"outputBytes":output,"limits":limits}),
            );
        }
        Ok(Self {
            frames,
            repeats,
            calls: cases.len(),
            input,
            output,
            timeout: limits.timeout_ms,
        })
    }
    pub fn report(&self) -> Value {
        json!({"profile":PROFILE,"inputBytes":self.input,"outputBytes":self.output,
            "timeoutMs":self.timeout,"frames":self.frames.len(),"repeats":self.repeats,
            "calls":self.calls*self.repeats,"resets":self.calls*self.repeats-1})
    }
    #[cfg(unix)]
    pub fn run(&self, db: &Db, binary: Executable) -> Result<(Vec<Value>, Value)> {
        let private = unix::Snapshot::stage(db, binary)?;
        let mut io = unix::Transport::spawn(&private, self.timeout)?;
        let mut results = Vec::with_capacity(self.calls);
        for (i, f) in self.frames.iter().enumerate() {
            let seq = i as u32;
            io.send(&f.bytes(seq))?;
            let mut head = [0u8; 4 * HEADER];
            io.recv(&mut head)?;
            f.validate(
                seq,
                std::array::from_fn(|j| {
                    u32::from_le_bytes(head[j * 4..j * 4 + 4].try_into().unwrap())
                }),
            )?;
            if let Some(layout) = &f.output {
                let mut words = vec![0; layout.words() * 4];
                io.recv(&mut words)?;
                let words = words
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                    .collect::<Vec<_>>();
                let out = match layout.unpack(&words) {
                    Ok(out) => out,
                    Err(reason) => {
                        return fault(
                            "native_value",
                            "Guest returned a value outside the method schema",
                            json!({"frame":seq,"reason":reason}),
                        );
                    }
                };
                results.push(out)
            }
        }
        let micros = io.finish()?;
        if self.repeats > 1 {
            let second = results.split_off(self.calls);
            if results != second {
                return fault(
                    "native_repeat",
                    "Guest did not repeat after reset",
                    json!({}),
                );
            }
        }
        let mut report = self.report();
        report["elapsedUs"] = json!(micros);
        report["closed"] = json!(true);
        Ok((results, report))
    }
    #[cfg(not(unix))]
    pub fn run(&self, _db: &Db, _binary: Executable) -> Result<(Vec<Value>, Value)> {
        fault(
            "native_unavailable",
            "This host has no native guest launcher",
            json!({}),
        )
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        fs::{self, DirBuilder, OpenOptions},
        io::{ErrorKind, Read, Write},
        net::Shutdown,
        os::{
            fd::OwnedFd,
            unix::{
                fs::{DirBuilderExt, OpenOptionsExt},
                net::UnixStream,
                process::CommandExt,
            },
        },
        path::PathBuf,
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    // Launch only the exact bytes we verified. The approved source path
    // could be updated independently between verification and spawn.
    pub struct Snapshot(PathBuf);
    impl Snapshot {
        pub fn stage(db: &Db, image: Executable) -> Result<Self> {
            let tmp = std::env::temp_dir().canonicalize()?;
            ensure!(
                !tmp.starts_with(&db.root),
                "native scratch directory cannot be in this project"
            );
            let dir = tmp.join(store::token(&db.sql, "oe_native")?);
            DirBuilder::new().mode(0o700).create(&dir)?;
            let snapshot = Self(dir);
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o500)
                .open(snapshot.path())?;
            file.write_all(&image.0)?;
            file.sync_all()?;
            Ok(snapshot)
        }
        fn path(&self) -> PathBuf {
            self.0.join("guest")
        }
    }
    impl Drop for Snapshot {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.path());
            let _ = fs::remove_dir(&self.0);
        }
    }

    pub struct Transport {
        io: UnixStream,
        process: Child,
        start: Instant,
        timeout: Duration,
        exited: bool,
    }
    // The approved guest owns this one process. Descendants and external
    // effects are outside the contract. Never block on a reader thread.
    impl Drop for Transport {
        fn drop(&mut self) {
            if !self.exited {
                let _ = self.process.kill();
                let _ = self.process.wait();
            }
        }
    }
    fn io_fail<T>(e: std::io::Error) -> Result<T> {
        match e.kind() {
            ErrorKind::TimedOut | ErrorKind::WouldBlock => timeout(),
            _ => fault(
                "native_protocol",
                "Unexpected end of guest communication",
                json!({}),
            ),
        }
    }
    fn timeout<T>() -> Result<T> {
        fault(
            "native_timeout",
            "Guest exceeded the wall-clock deadline",
            json!({}),
        )
    }
    impl Transport {
        pub fn spawn(file: &Snapshot, millis: u32) -> Result<Self> {
            let (io, client) = UnixStream::pair()?;
            // Darwin rejects a socket timeout change after the peer exits,
            // even when its acknowledgement is waiting in the receive queue.
            // Configure only our endpoint before launch. Keep a single absolute
            // deadline for every byte, including a partial or missing reply.
            io.set_nonblocking(true)?;
            let input = Stdio::from(OwnedFd::from(client.try_clone()?));
            let output = Stdio::from(OwnedFd::from(client));
            let start = Instant::now();
            let child = Command::new(file.path())
                .current_dir(&file.0)
                .env_clear()
                .process_group(0)
                .stdin(input)
                .stdout(output)
                .stderr(Stdio::null())
                .spawn();
            let Ok(process) = child else {
                return fault(
                    "native_launch",
                    "Cannot start the approved image on this host",
                    json!({}),
                );
            };
            Ok(Self {
                io,
                process,
                start,
                timeout: Duration::from_millis(millis as u64),
                exited: false,
            })
        }
        fn remaining(&self) -> Result<Duration> {
            let left = self.timeout.saturating_sub(self.start.elapsed());
            if left.is_zero() {
                return timeout();
            }
            Ok(left)
        }
        fn retry(&self, error: std::io::Error) -> Result<()> {
            match error.kind() {
                ErrorKind::Interrupted => Ok(()),
                ErrorKind::WouldBlock => {
                    thread::sleep(self.remaining()?.min(Duration::from_micros(100)));
                    Ok(())
                }
                _ => io_fail(error),
            }
        }
        pub fn send(&mut self, mut data: &[u8]) -> Result<()> {
            while !data.is_empty() {
                self.remaining()?;
                match self.io.write(data) {
                    Ok(0) => {
                        return fault("native_protocol", "Guest did not accept a frame", json!({}));
                    }
                    Ok(n) => data = &data[n..],
                    Err(e) => self.retry(e)?,
                }
            }
            Ok(())
        }
        pub fn recv(&mut self, mut data: &mut [u8]) -> Result<()> {
            while !data.is_empty() {
                self.remaining()?;
                match self.io.read(data) {
                    Ok(0) => {
                        return fault(
                            "native_protocol",
                            "Guest ended before completing a frame",
                            json!({}),
                        );
                    }
                    Ok(n) => data = &mut data[n..],
                    Err(e) => self.retry(e)?,
                }
            }
            Ok(())
        }
        pub fn finish(mut self) -> Result<u64> {
            let _ = self.io.shutdown(Shutdown::Write);
            loop {
                self.remaining()?;
                match self.io.read(&mut [0]) {
                    Ok(0) => break,
                    Ok(_) => {
                        return fault(
                            "native_protocol",
                            "Trailing guest data after close",
                            json!({}),
                        );
                    }
                    Err(e) => self.retry(e)?,
                }
            }
            loop {
                let left = self.remaining()?;
                if let Some(status) = self.process.try_wait()? {
                    self.exited = true;
                    if !status.success() {
                        return fault(
                            "native_exit",
                            "Guest returned failure after close",
                            json!({"status":status.code()}),
                        );
                    }
                    return Ok(self.start.elapsed().as_micros() as u64);
                }
                thread::sleep(left.min(Duration::from_millis(1)))
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        // The command is just a child to reap. Drop the peer synchronously
        // to exercise an already exited guest regardless of host load.
        fn closed_peer(data: &[u8]) -> Transport {
            let (io, mut peer) = UnixStream::pair().unwrap();
            io.set_nonblocking(true).unwrap();
            peer.write_all(data).unwrap();
            drop(peer);
            Transport {
                io,
                process: Command::new("/usr/bin/true").spawn().unwrap(),
                start: Instant::now(),
                timeout: Duration::from_secs(5),
                exited: false,
            }
        }
        #[test]
        fn drains_acknowledgement_after_guest_exit_and_rejects_excess() {
            let mut io = closed_peer(b"done");
            let mut ack = [0; 4];
            io.recv(&mut ack).unwrap();
            assert_eq!(&ack, b"done");
            io.finish().unwrap();
            for data in [b"don".as_slice(), b"done!".as_slice()] {
                let mut io = closed_peer(data);
                let err = io
                    .recv(&mut ack)
                    .and_then(|_| io.finish().map(|_| ()))
                    .unwrap_err();
                assert_eq!(
                    crate::error::message("native.run", &err)["code"],
                    "native_protocol"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frames_require_all_identity_words_and_bounded_lengths() {
        let mut frame = Frame::empty(CALL);
        frame.token = token("offset");
        frame.body.push(0x04030201);
        let bytes = frame.bytes(4);
        assert_eq!(&bytes[..4], b"OENG");
        assert_eq!(&bytes[28..], &[1, 2, 3, 4]);
        let ack = [MAGIC, ABI, CALL | REPLY, 4, frame.token, 0, 0];
        frame.validate(4, ack).unwrap();
        for i in 0..HEADER {
            let mut bad = ack;
            bad[i] ^= 0xffff_ffff;
            assert!(frame.validate(4, bad).is_err());
        }
        let mut refused = ack;
        refused[6] = 4;
        let message = crate::error::message("native.run", &frame.validate(4, refused).unwrap_err());
        assert_eq!(message["code"], "native_guest");
        assert_eq!(message["reason"], "refused");
    }
}
