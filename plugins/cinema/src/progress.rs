//! Leased job telemetry and private, recoverable per-pass work. A checkpoint
//! is not a frame receipt. Readers of film.metrics, film.inspect and delivery
//! see only committed frames whose complete pass set has been published.
use super::*;
use std::collections::BTreeSet;

pub(super) struct Tracker<F> {
    push: F,
    state: Value,
    per_frame: usize,
    rendered: usize,
    reused: usize,
    recovered: usize,
}
impl<F: FnMut(&Value) -> Result<()>> Tracker<F> {
    pub fn new(id: &str, settings: &Settings, push: F) -> Self {
        let count = settings.planes().count();
        Self {
            push,
            per_frame: count,
            rendered: 0,
            reused: 0,
            recovered: 0,
            state: json!({"plan":id,"completed":0,"total":settings.frames.len(),
                "passesPerFrame":count,"totalPasses":settings.frames.len()*count,
                "renderedPasses":0,"reusedPasses":0,"recoveredPasses":0,
                "passesProcessed":0,"phase":"validate"}),
        }
    }
    pub fn pulse(&mut self) -> Result<()> {
        (self.push)(&self.state)
    }
    pub fn stage(&mut self, phase: &str) -> Result<()> {
        self.state["phase"] = json!(phase);
        self.pulse()
    }
    pub fn enter(&mut self, frame: u32) {
        self.state["frame"] = json!(frame);
        self.state["pass"] = Value::Null;
        self.state["samples"] = Value::Null;
        self.state["passIndex"] = Value::Null;
        self.state["framePassesProcessed"] = json!(0);
        self.state.as_object_mut().unwrap().remove("traced");
    }
    pub fn inspect(&mut self, index: usize, pass: &str) -> Result<()> {
        self.state["passIndex"] = json!(index);
        self.state["pass"] = json!(pass);
        self.state["samples"] = Value::Null;
        self.stage("inspect")
    }
    pub fn draw(&mut self, index: usize, pass: &str, samples: usize) -> Result<()> {
        self.state["passIndex"] = json!(index);
        self.state["pass"] = json!(pass);
        self.state["samples"] = json!(samples);
        self.stage("render")
    }
    /// Samples of a path-traced frame so far, of those wanted.
    pub fn traced(&mut self, [done, total]: [u64; 2]) {
        if total > 0 {
            self.state["traced"] = json!([done, total]);
        }
    }
    pub fn finished(&mut self, reused: bool, recovered: bool) {
        if reused {
            self.reused += 1
        } else {
            self.rendered += 1
        }
        if recovered {
            self.recovered += 1
        }
        self.state["renderedPasses"] = json!(self.rendered);
        self.state["reusedPasses"] = json!(self.reused);
        self.state["recoveredPasses"] = json!(self.recovered);
        let done = self.reused + self.rendered;
        self.state["passesProcessed"] = json!(done);
        self.state["framePassesProcessed"] = json!((done - 1) % self.per_frame + 1);
    }
    pub fn committed(&mut self, count: usize) -> Result<()> {
        self.state["completed"] = json!(count);
        self.state["passIndex"] = Value::Null;
        self.state["pass"] = Value::Null;
        self.state["samples"] = Value::Null;
        self.stage("committed")
    }
    pub fn finalize(&mut self) -> Result<()> {
        self.state["frame"] = Value::Null;
        self.state["framePassesProcessed"] = Value::Null;
        self.stage("review")
    }
    pub fn summarize(&self, out: &mut Value) {
        for key in [
            "totalPasses",
            "passesProcessed",
            "reusedPasses",
            "recoveredPasses",
            "renderedPasses",
        ] {
            out[key] = self.state[key].clone();
        }
    }
}

fn pending(frame: u32) -> String {
    format!("pending/{frame:06}.json")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    version: u8,
    origin: Value,
    passes: BTreeSet<String>,
    row: Value,
    digest: String,
}
impl Checkpoint {
    fn signature(&self, id: &str, frame: u32) -> String {
        world::fingerprint(&(
            self.version,
            id,
            frame,
            &self.origin,
            &self.passes,
            &self.row,
        ))
    }
    fn read(dir: &Path, id: &str, frame: u32, origin: &Value) -> Result<Self> {
        let path = project::local(dir, &pending(frame))?;
        ensure!(
            fs::metadata(&path)?.len() <= 16 * 1024 * 1024,
            "oversized pass checkpoint"
        );
        let saved: Self = project::json_file(path)?;
        ensure!(
            saved.version == 1
                && saved.origin == *origin
                && saved.row["plan"] == id
                && saved.row["frame"] == frame
                && saved.row["sample"]["frame"] == frame
                && saved.digest == saved.signature(id, frame),
            "checkpoint changed"
        );
        Ok(saved)
    }
}
pub(super) struct Frame {
    pub row: Value,
    pub staged: bool,
    origin: Value,
    passes: BTreeSet<String>,
}
impl Frame {
    pub fn open(dir: &Path, id: &str, frame: u32) -> Self {
        let row = records::saved(dir, id, frame);
        let origin = row["seal"].clone();
        if let Ok(old) = Checkpoint::read(dir, id, frame, &origin) {
            Self {
                row: old.row,
                origin,
                staged: true,
                passes: old.passes,
            }
        } else {
            Self {
                row,
                origin,
                staged: false,
                passes: BTreeSet::new(),
            }
        }
    }
    pub fn staged_pass(&self, name: &str) -> bool {
        self.passes.contains(name)
    }
    // All outputs are written atomically before this record. Recovery still
    // rechecks the sample schedule and hashes of every candidate image.
    pub fn save(
        &mut self,
        dir: &Path,
        id: &str,
        frame: u32,
        name: &str,
        sample: &Value,
    ) -> Result<()> {
        self.passes.insert(name.to_owned());
        self.row["sample"] = sample.clone();
        let mut doc = Checkpoint {
            version: 1,
            origin: self.origin.clone(),
            passes: self.passes.clone(),
            row: self.row.take(),
            digest: String::new(),
        };
        doc.digest = doc.signature(id, frame);
        let data = serde_json::to_vec(&doc)?;
        self.row = doc.row;
        project::atomic(project::local(dir, &pending(frame))?, data)?;
        self.staged = true;
        Ok(())
    }
    // After the final frame is atomically committed, its new seal already
    // prevents stale checkpoints from being mistaken for newer work.
    pub fn complete(&self, dir: &Path, frame: u32) {
        if self.staged
            && let Ok(path) = project::local(dir, &pending(frame))
        {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pass_checkpoint_is_bound_to_its_plan_and_previous_receipt() {
        let dir = std::env::temp_dir().join(format!(
            "film-pending-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&dir).unwrap();
        let id = "plan-a";
        let sample = json!({"frame":17});
        let mut work = Frame::open(&dir, id, 17);
        assert!(!work.staged);
        work.row["schedule"]["beauty"] = json!("schedule");
        work.save(&dir, id, 17, "beauty", &sample).unwrap();
        assert!(Frame::open(&dir, id, 17).staged_pass("beauty"));
        assert!(!Frame::open(&dir, "plan-b", 17).staged);
        assert!(records::saved(&dir, id, 17)["seal"].is_null());
        let bytes = fs::read(dir.join(pending(17))).unwrap();
        let mut corrupt: Value = serde_json::from_slice(&bytes).unwrap();
        corrupt["row"]["schedule"]["beauty"] = json!("changed");
        project::save_json(dir.join(pending(17)), &corrupt).unwrap();
        assert!(!Frame::open(&dir, id, 17).staged);
        project::atomic(dir.join(pending(17)), &bytes).unwrap();
        records::seal(&mut work.row, id, 17);
        records::json_file(&dir, &records::frame_path(17), &work.row).unwrap();
        assert!(!Frame::open(&dir, id, 17).staged);
        work.complete(&dir, 17);
        assert!(!dir.join(pending(17)).exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
