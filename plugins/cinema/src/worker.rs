//! Bounded media transport. The Chromium process receives no project source
//! paths, editable files, project database or command channel.
use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// How long one step may take: a verified stretch of replay, or a finished
/// sample, tile, history tick, block of output or stretch of sound.
const STALL: Duration = Duration::from_secs(1800);

/// Only validated replay progress during startup can renew the worker's
/// inactivity deadline. A browser that goes on from the native states replays
/// too little to send any.
fn verification(message: &Value, data: &Value, previous: u64) -> Result<Option<u64>> {
    let Some(value) = data.get("verifiedTick") else {
        return Ok(None);
    };
    let tick = value.as_u64().context("invalid film verification tick")?;
    let hashes = message["tickHashes"].as_array().context("unexpected film verification")?;
    ensure!(
        message["op"] == "start"
            && data.get("ok").is_none()
            && tick > previous
            && tick < hashes.len() as u64
            && message["recording"]["ticks"].as_u64().is_some_and(|n| tick <= n)
            && data["digest"].is_string()
            && hashes[tick as usize] == data["digest"],
        "invalid film verification at tick {tick}"
    );
    Ok(Some(tick))
}

/// After startup the worker counts the steps it has finished. Only a higher
/// count renews the deadline, so a worker that repeats itself still times out.
fn step(message: &Value, data: &Value, previous: u64) -> Result<Option<u64>> {
    let Some(value) = data.get("step") else {
        return Ok(None);
    };
    let count = value.as_u64().context("invalid film step")?;
    ensure!(
        message["op"] != "start" && data.get("ok").is_none() && count > previous,
        "invalid film step {count}"
    );
    Ok(Some(count))
}

pub(super) struct Worker {
    process: Child,
    results: mpsc::Receiver<String>,
    work: PathBuf,
    root: PathBuf,
    build: PathBuf,
    client: PathBuf,
    open: Value,
    setup: Option<(Value, Value)>,
    budget: u64,
    batch: u64,
    pub readback_bytes: u64,
    pub batches: u32,
    /// The level at hand has cloth, hair, ribbons or droplets.
    simulates: bool,
    told: lead::Told,
}
impl Worker {
    /// Start a browser that loads the build of `plan`. The first request waits for it.
    pub fn new(db: &Db, build: &Path, client: &Path, plan: &Plan) -> Result<Self> {
        let root = engine::project::canonical(pack::root())?;
        let work = project::local(
            &db.root,
            &format!(".engine/work/{}", store::token(&db.sql, "cinema")?),
        )?;
        store::private_dir(&work)?;
        // Playwright retains every request of its protocol session, one for
        // each stripe sent to the private readback endpoint. Reopen Chromium
        // at a bounded byte interval, checking the end of the take and the device
        // again. Never reset within a pass, camera exposure or PCM operation.
        let mib = std::env::var("ENGINE_CINEMA_BROWSER_MIB")
            .ok()
            .map(|s| s.parse::<u64>())
            .transpose()?
            .unwrap_or(2048);
        ensure!(mib >= 1, "ENGINE_CINEMA_BROWSER_MIB must be at least 1");
        let s = &plan.settings;
        let open = json!({"op":"open","build":plan.build,"width":s.width,"height":s.height,"shadows":s.shadows,
            "rays":s.rays,"tileSize":s.tile_size});
        let (process, results) = Self::spawn(&root, build, client, &work)?;
        let mut worker = Self {
            process,
            results,
            work,
            root,
            build: build.to_owned(),
            client: client.to_owned(),
            open,
            setup: None,
            budget: mib << 20,
            batch: 0,
            readback_bytes: 0,
            batches: 1,
            simulates: false,
            told: lead::Told::default(),
        };
        worker.send(&worker.open.clone())?;
        Ok(worker)
    }
    fn send(&mut self, message: &Value) -> Result<()> {
        let stdin = self.process.stdin.as_mut().context("film worker stopped")?;
        serde_json::to_writer(&mut *stdin, message)?;
        stdin.write_all(b"\n")?;
        Ok(stdin.flush()?)
    }
    fn spawn(
        root: &Path,
        build: &Path,
        client: &Path,
        work: &Path,
    ) -> Result<(Child, mpsc::Receiver<String>)> {
        let mut process = engine::browser::command()?
            .current_dir(root)
            .arg(root.join("tests/runtime/cinema-worker.mjs"))
            .arg(build)
            .arg(client)
            .arg(&work)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("offline film requires Node.js, Playwright and a WebGPU browser")?;
        let reader = BufReader::new(process.stdout.take().unwrap());
        let (send, results) = mpsc::sync_channel(2);
        thread::spawn(move || {
            for line in reader.lines().map_while(Result::ok) {
                if line.len() > 128 * 1024 || send.send(line).is_err() {
                    break;
                }
            }
        });
        Ok((process, results))
    }
    /// Lay out the states of `take` for the browser, which goes on from them instead of
    /// replaying the ticks before. Returns how many there are, and the ticks between them.
    pub fn lay_out(&self, take: &clock::Take) -> Result<Value> {
        let folder = self.work.join("states");
        store::private_dir(&folder)?;
        let states = take.states();
        let every = checkpoint::every(states);
        for (index, state) in states.iter().skip(every - 1).step_by(every).enumerate() {
            fs::write(folder.join((index + 1).to_string()), state.bytes())?;
        }
        Ok(json!({"every": every as u32 * checkpoint::STEP, "count": states.len() / every}))
    }
    /// Draw `frame`. A worker that has to simulate its way there says so, and
    /// gets the ticks to go through.
    pub fn draw(
        &mut self,
        director: &clock::Director,
        shot: &timeline::Shot,
        frame: u32,
        message: &Value,
        check: &mut impl FnMut() -> Result<()>,
    ) -> Result<Value> {
        if self.simulates {
            let mut message = message.clone();
            self.told.attach(director, shot, frame, &mut message)?;
            let report = self.request(&message, check)?;
            if report["lead"] != true {
                return Ok(report);
            }
        } else {
            let report = self.request(message, check)?;
            if report["lead"] != true {
                return Ok(report);
            }
        }
        // The first such frame, or the first of a fresh browser.
        self.simulates = true;
        self.told.clear();
        let mut message = message.clone();
        self.told.attach(director, shot, frame, &mut message)?;
        let report = self.request(&message, check)?;
        ensure!(report["lead"] != true, "the film worker lost its simulation");
        Ok(report)
    }
    pub fn request(
        &mut self,
        message: &Value,
        check: &mut impl FnMut() -> Result<()>,
    ) -> Result<Value> {
        check()?;
        if self.batch >= self.budget {
            let (setup, expected) = self.setup.clone().context("missing replay bootstrap")?;
            self.stop();
            (self.process, self.results) =
                Self::spawn(&self.root, &self.build, &self.client, &self.work)?;
            self.send(&self.open.clone())?;
            self.batch = 0;
            self.batches += 1;
            let actual = self.rpc(&setup, check)?;
            ensure!(
                actual == expected,
                "browser, replay or GPU changed between film batches"
            );
        }
        let report = self.rpc(message, check)?;
        if message["op"] == "start" {
            self.setup = Some((message.clone(), report.clone()));
        } else {
            let size = fs::metadata(project::local(&self.work, "readback.bin")?)?.len();
            self.readback_bytes += size;
            self.batch += size;
        }
        Ok(report)
    }
    fn rpc(&mut self, message: &Value, check: &mut impl FnMut() -> Result<()>) -> Result<Value> {
        check()?;
        self.send(message)?;
        let mut last_progress = Instant::now();
        let (mut verified, mut steps) = (0, 0);
        loop {
            let result = self.results.recv_timeout(Duration::from_secs(2));
            ensure!(
                last_progress.elapsed() < STALL,
                "film operation {} made no progress for {} seconds after {}",
                message.opt("op").unwrap_or("unknown"),
                STALL.as_secs(),
                if message["op"] == "start" {
                    format!("verification tick {verified}")
                } else {
                    format!("{steps} finished steps")
                }
            );
            match result {
                Ok(line) => {
                    let data: Value =
                        serde_json::from_str(&line).context("invalid film worker reply")?;
                    if let Some(tick) = verification(message, &data, verified)? {
                        check()?;
                        verified = tick;
                        last_progress = Instant::now();
                        continue;
                    }
                    if let Some(count) = step(message, &data, steps)? {
                        check()?;
                        steps = count;
                        last_progress = Instant::now();
                        continue;
                    }
                    ensure!(
                        data["ok"] == true,
                        "WebGPU film worker: {}",
                        data.opt("error").unwrap_or("unknown error")
                    );
                    return Ok(data["report"].clone());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!(
                    "film worker closed. Check Playwright, the selected browser and device memory"
                ),
                Err(mpsc::RecvTimeoutError::Timeout) => check()?,
            }
        }
    }
    pub fn mask_reader(&self, count: usize) -> Result<fs::File> {
        let file = fs::File::open(project::local(&self.work, "readback.bin")?)?;
        ensure!(
            file.metadata()?.len() == count as u64 * 4,
            "partial mask readback"
        );
        Ok(file)
    }
    pub fn mask(file: &mut fs::File, count: usize) -> Result<Vec<u32>> {
        let mut data = vec![0u32; count];
        file.read_exact(bytemuck::cast_slice_mut(&mut data))?;
        for x in &mut data {
            *x = u32::from_le(*x);
            ensure!(*x < 0x1000002, "mask tag outside ID range");
        }
        Ok(data)
    }
    /// The interface layer, which has 8 bits a channel.
    pub fn layer(&self, count: usize) -> Result<Vec<[u8; 4]>> {
        let bytes = fs::read(project::local(&self.work, "readback.bin")?)?;
        ensure!(bytes.len() == count * 4, "partial interface layer");
        Ok(bytes.as_chunks().0.to_vec())
    }
    pub fn read<const N: usize>(&self, count: usize) -> Result<Vec<[f32; N]>> {
        let path = project::local(&self.work, "readback.bin")?;
        let mut file = fs::File::open(path)?;
        ensure!(
            file.metadata()?.len() == count as u64 * N as u64 * 4,
            "partial GPU or PCM output"
        );
        let mut values = vec![[0_f32; N]; count];
        file.read_exact(bytemuck::cast_slice_mut(values.as_flattened_mut()))?;
        #[cfg(target_endian = "big")]
        for p in values.iter_mut().flatten() {
            *p = f32::from_le_bytes(p.to_ne_bytes());
        }
        ensure!(
            values.iter().flatten().all(|v| v.is_finite()),
            "nonfinite film output"
        );
        Ok(values)
    }
    fn stop(&mut self) {
        // EOF closes the browser. If a device fault left it unresponsive,
        // bound shutdown and keep every already committed frame.
        drop(self.process.stdin.take());
        for _ in 0..60 {
            if let Ok(Some(_)) = self.process.try_wait() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
        let _ = fs::remove_dir_all(&self.work);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_higher_count_is_a_finished_step() {
        let plane = json!({"op":"plane"});
        assert_eq!(step(&plane, &json!({"step":3}), 0).unwrap(), Some(3));
        assert_eq!(step(&plane, &json!({"ok":true,"report":{}}), 3).unwrap(), None);
        for (request, reply) in [
            (&plane, json!({"step":3})),
            (&plane, json!({"step":2})),
            (&plane, json!({"step":"4"})),
            (&plane, json!({"step":4,"ok":true})),
            // Startup moves only by verified ticks.
            (&json!({"op":"start"}), json!({"step":4})),
        ] {
            assert!(step(request, &reply, 3).is_err(), "{reply}");
        }
    }
    #[test]
    fn verification_requires_a_new_checked_tick_of_this_take() {
        let request = json!({"op":"start", "recording":{"ticks":2}, "tickHashes":["a","b","c"]});
        let progress = json!({"verifiedTick":1, "digest":"b"});
        assert_eq!(verification(&request, &progress, 0).unwrap(), Some(1));
        assert_eq!(verification(&request, &json!({"verifiedTick":2,"digest":"c"}), 1).unwrap(), Some(2));
        assert_eq!(verification(&request, &json!({"ok":true,"report":{}}), 2).unwrap(), None);
        assert!(verification(&request, &progress, 1).is_err());
        assert!(verification(&request, &progress, 2).is_err());
        assert!(verification(&json!({"op":"plane"}), &progress, 0).is_err());
        for invalid in [
            json!({"verifiedTick":1,"digest":"c"}),
            json!({"verifiedTick":0,"digest":"a"}),
            json!({"verifiedTick":3,"digest":"c"}),
            json!({"verifiedTick":1,"digest":"b","ok":true}),
            json!({"verifiedTick":-1,"digest":"c"}),
            json!({"verifiedTick":1}),
        ] {
            assert!(verification(&request, &invalid, 0).is_err(), "{invalid}");
        }
    }
}
