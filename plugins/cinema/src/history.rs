//! The plugin clock belongs to the recorded take, not to output frames.
//! This schedule deliberately excludes sample seeds, selected frames,
//! exposure quality, pass order and restart boundaries.
use super::*;

const VERSION: u32 = 1;
const MAX_TICKS: u32 = world::MAX_PLAY_TICKS;
const MAX_BYTES: usize = usize::MAX / 2;
const MAX_SEARCH: usize = usize::MAX / 2;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Policy {
    pub version: u32,
    pub key: String,
    pub ticks: u32,
    pub max_steps: u32,
    rays: u32,
    camera_bytes: usize,
    held_ticks: u32,
}
impl Policy {
    pub fn estimate(&self) -> Value {
        json!({"mode":"ticks","version":self.version,"ticksFromOrigin":self.ticks,
            "maxStepsPerWorker":self.max_steps,"maxSceneDrawsPerWorker":self.max_steps,
            "maxResidentCheckpointBytes":192u32 << 20,"maxSlots":32,
            "cameraBytes":self.camera_bytes,"heldTicks":self.held_ticks,
            "canonicalRays":self.rays,
            "cost":"Separate from output draws. Compute-only unless a compute pass reads scene attachments or lighting. Rewinds and worker restarts may repeat ticks."})
    }
}

struct Span {
    shot: usize,
    frames: [f64; 2],
    times: [f64; 2],
}
impl Span {
    fn distance(&self, t: f64) -> f64 {
        let [a, b] = self.times;
        (t - t.clamp(a.min(b), a.max(b))).abs()
    }
    fn frame(&self, seq: &Sequence, t: f64) -> f64 {
        let [a, b] = self.times;
        let [mut lo, mut hi] = self.frames;
        if a == b || (t - a) * (b - a) <= 0. {
            return lo - 0.5;
        }
        if (t - b) * (b - a) >= 0. {
            return hi - 0.5;
        }
        let shot = &seq.shots[self.shot];
        for _ in 0..54 {
            let mid = (lo + hi) * 0.5;
            if (shot.time(seq, mid) < t) == (a < b) {
                lo = mid
            } else {
                hi = mid
            }
        }
        (lo + hi) * 0.5 - 0.5
    }
}

fn spans(seq: &Sequence) -> Vec<Span> {
    let mut spans = vec![];
    for (shot, s) in seq.shots.iter().enumerate() {
        for pair in s.history_keys().windows(2) {
            let frames = [pair[0], pair[1]];
            spans.push(Span {
                shot,
                frames,
                times: frames.map(|v| s.time(seq, v)),
            });
        }
    }
    spans
}

/// The frame at which a shot shows the take's time `t`, on its first visit. Its
/// ends hold.
pub(super) fn visit(seq: &Sequence, shot: usize, t: f64) -> f64 {
    let spans = spans(seq).into_iter().filter(|s| s.shot == shot);
    spans.min_by(|a, b| a.distance(t).total_cmp(&b.distance(t))).map_or(0., |s| s.frame(seq, t))
}

pub(super) fn schedule(d: &Director, build: &str, shadows: u32) -> Result<(Policy, Vec<Value>)> {
    let ticks = d.seq.take_end().saturating_add(1);
    ensure!(
        ticks <= MAX_TICKS,
        "pluginHistory supports at most {MAX_TICKS} committed ticks including tick zero"
    );
    let spans = spans(d.seq);
    ensure!(
        !spans.is_empty() && spans.len().saturating_mul(ticks as usize) <= MAX_SEARCH,
        "pluginHistory camera search exceeds {MAX_SEARCH} time spans. Split the take or simplify speed keys"
    );
    let mut cameras = Vec::with_capacity(ticks as usize);
    let mut previous = None;
    let mut held = 0;
    let mut bytes = 2;
    for tick in 0..ticks {
        // First authored visit wins on a repeated tick, including dissolves
        // and reversals. Gaps hold the nearest shot's authored key time,
        // while tracking, weather and game cameras use the real source tick.
        let t = f64::from(tick);
        let span = spans
            .iter()
            .min_by(|a, b| a.distance(t).total_cmp(&b.distance(t)))
            .unwrap();
        let shot = &d.seq.shots[span.shot];
        let frame = span.frame(d.seq, t);
        let camera = d.history_camera(shot, frame, tick).with_context(|| {
            format!(
                "pluginHistory tick {tick} camera {} at frame {frame:.5}",
                shot.id
            )
        })?;
        let mut row = camera.central();
        held += u32::from(span.distance(t) > 1e-8);
        let visit = (span.shot, camera.entry.as_ref().map(|v| v.tick));
        row["cut"] = json!(Some(visit) != previous);
        previous = Some(visit);
        row.as_object_mut().unwrap().remove("reset");
        row.as_object_mut().unwrap().remove("weight");
        bytes += serde_json::to_vec(&row)?.len() + usize::from(tick > 0);
        ensure!(
            bytes <= MAX_BYTES,
            "pluginHistory camera schedule exceeds {MAX_BYTES} bytes"
        );
        cameras.push(row);
    }
    let rays = 8;
    let key = world::fingerprint(&(
        "film.pluginHistory",
        VERSION,
        build,
        &d.take.recording.integrity,
        &d.take.hashes,
        d.take.levels.changes(),
        d.width,
        d.height,
        shadows,
        rays,
        &cameras,
    ));
    let policy = Policy {
        version: VERSION,
        key,
        ticks,
        max_steps: ticks.saturating_mul(8).max(256),
        rays,
        camera_bytes: bytes,
        held_ticks: held,
    };
    Ok((policy, cameras))
}

/// Totals for this invocation, including isolated masks and all fresh
/// workers. Reused or recovered passes carry their original receipts.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Usage {
    ticks: u64,
    scene_draws: u64,
    compute_only: u64,
    saves: u64,
    restores: u64,
    hits: u64,
    copy_bytes: u64,
    peak_bytes: u64,
    seconds: f64,
}
impl Usage {
    pub fn observe(&mut self, policy: &Value, report: &Value) -> Result<()> {
        ensure!(
            report["key"] == policy["key"] && report["version"] == VERSION,
            "worker returned a foreign film history"
        );
        let u: Self = serde_json::from_value(report.clone())?;
        ensure!(
            u.ticks <= policy["maxSteps"].as_u64().unwrap_or(0)
                && u.scene_draws.checked_add(u.compute_only) == Some(u.ticks)
                && u.peak_bytes <= 192 << 20
                && u.seconds.is_finite()
                && u.seconds >= 0.,
            "invalid GPU history measurements"
        );
        self.ticks += u.ticks;
        self.scene_draws += u.scene_draws;
        self.compute_only += u.compute_only;
        self.saves += u.saves;
        self.restores += u.restores;
        self.hits += u.hits;
        self.copy_bytes += u.copy_bytes;
        self.peak_bytes = self.peak_bytes.max(u.peak_bytes);
        self.seconds += u.seconds;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sequence(options: Value) -> Sequence {
        let mut shot = json!({"id":"test","range":[0,6]});
        shot.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        serde_json::from_value(json!({"version":1,"fps":[60,1],"shots":[shot]})).unwrap()
    }
    #[test]
    fn history_costs_require_consistent_worker_receipts() {
        let policy = json!({"key":"a","maxSteps":256});
        let report = json!({"key":"a","version":VERSION,"ticks":7,"sceneDraws":0,
            "computeOnly":7,"hits":2,"saves":7,"restores":3,"copyBytes":200,
            "peakBytes":140,"seconds":0.25});
        let mut usage = Usage::default();
        usage.observe(&policy, &report).unwrap();
        for (name, bad) in [
            ("key", json!("b")),
            ("version", json!(VERSION + 1)),
            ("sceneDraws", json!(1)),
            ("seconds", json!(-1)),
            ("peakBytes", json!((192 << 20) + 1)),
        ] {
            let mut stale = report.clone();
            stale[name] = bad;
            assert!(usage.observe(&policy, &stale).is_err());
        }
        let mut invalid = report.clone();
        invalid["ticks"] = json!(257);
        invalid["computeOnly"] = json!(257);
        assert!(usage.observe(&policy, &invalid).is_err());
        usage.observe(&policy, &report).unwrap();
        assert_eq!(
            (usage.ticks, usage.copy_bytes, usage.peak_bytes),
            (14, 400, 140)
        );
        assert_eq!(usage.seconds, 0.5);
    }

    #[test]
    fn reverse_held_and_ramped_visits() {
        let seq = sequence(json!({"speed":-1,"startTick":6}));
        let list = spans(&seq);
        assert_eq!(list[0].frame(&seq, 6.), -0.5);
        assert!((list[0].frame(&seq, 2.) - 3.5).abs() < 1e-9);
        assert_eq!(list[0].frame(&seq, -1.), 5.5);
        let seq = sequence(json!({"speed":0,"startTick":2}));
        assert_eq!(spans(&seq)[0].frame(&seq, 2.), -0.5);
        let seq = sequence(
            json!({"tracks":{"speed":{"keys":[{"frame":0,"value":1.},{"frame":6,"value":-1.}]}}}),
        );
        let list = spans(&seq);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].distance(1.), 0.);
        assert_eq!(list[1].distance(1.), 0.);
        assert!(list[0].frame(&seq, 1.) < list[1].frame(&seq, 1.));
    }
}
