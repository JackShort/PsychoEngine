//! What becomes of a pass once it is drawn: its picture, its file, its place in the
//! record of the frame. That runs beside the drawing of the next pass, on one thread
//! that does everything in the order in which it was handed over. After a failure it
//! does nothing more, so a record never names a file that is not whole.
use super::*;
use records::{json_file, put};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(super) enum Pixels {
    /// Linear light, or the values of a pass.
    Linear(Vec<[f32; 4]>),
    /// The interface has 8 bits a channel.
    Layer(Vec<[u8; 4]>),
}
pub(super) struct Drawn {
    pub name: String,
    pub images: Vec<String>,
    pub schedule: String,
    pub report: Value,
    pub pixels: Pixels,
    /// The interface that belongs into the picture.
    pub over: Option<String>,
}
enum Task {
    Frame { work: progress::Frame, frame: u32, sample: Value, start: Instant },
    Pass(Box<Drawn>),
    Commit,
}
/// The file of a picture, or a note for the report of its pass.
pub(super) type Make = Box<dyn Fn(u32, &str, &mut Drawn, &Value) -> Result<Vec<u8>> + Send>;

enum Told {
    Wrote,
    Committed { frame: u32, receipt: Value, report: Value },
}
pub(super) struct Writer {
    tasks: Option<mpsc::Sender<Task>>,
    told: mpsc::Receiver<Result<Told>>,
    thread: Option<thread::JoinHandle<()>>,
    /// Passes and frames handed over that it has not told of.
    waiting: u32,
    pub failed: bool,
    pub done: Done,
}
/// What the committed frames add up to.
#[derive(Default)]
pub(super) struct Done {
    pub receipts: Value,
    pub frames: usize,
    pub not_traced: Vec<Value>,
    pub peak_wasm: u64,
    pub peak_gpu: u64,
}
impl Done {
    pub fn add(&mut self, frame: u32, receipt: Value, report: &Value) {
        for gap in report["pathTrace"]["notTraced"].as_array().into_iter().flatten() {
            if !self.not_traced.contains(gap) {
                self.not_traced.push(gap.clone());
            }
        }
        self.peak_gpu = self.peak_gpu.max(report["gpuBytes"].as_u64().unwrap_or_default());
        self.peak_wasm = self.peak_wasm.max(report["wasmBytes"].as_u64().unwrap_or_default());
        self.receipts[frame.to_string()] = receipt;
        self.frames += 1;
    }
}
impl Writer {
    pub fn new(dir: &Path, id: &str, fps: [u32; 2], make: Make) -> Result<Self> {
        let (tasks, orders) = mpsc::channel();
        let (tell, told) = mpsc::channel();
        let (dir, id) = (dir.to_owned(), id.to_owned());
        let thread = thread::Builder::new().name("film writer".into()).spawn(move || {
            let mut hand = Hand { dir, id, fps, make, at: None, last: None };
            for task in orders {
                match hand.work(task) {
                    Ok(None) => {}
                    Ok(Some(done)) => {
                        let _ = tell.send(Ok(done));
                    }
                    Err(error) => {
                        let _ = tell.send(Err(error));
                        return;
                    }
                }
            }
        })?;
        Ok(Self {
            tasks: Some(tasks),
            told,
            thread: Some(thread),
            waiting: 0,
            failed: false,
            done: Done { receipts: json!({}), ..Done::default() },
        })
    }
    fn hand(&mut self, task: Task) {
        self.waiting += u32::from(!matches!(task, Task::Frame { .. }));
        // When it has stopped, `news` says why.
        let _ = self.tasks.as_ref().unwrap().send(task);
    }
    /// The passes that follow belong to this frame.
    pub fn frame(&mut self, work: progress::Frame, frame: u32, sample: Value, start: Instant) {
        self.hand(Task::Frame { work, frame, sample, start });
    }
    /// Waits for the pass before this one, so at most two are in memory.
    pub fn pass(&mut self, drawn: Drawn, check: &mut impl FnMut(usize) -> Result<()>) -> Result<()> {
        self.rest(check)?;
        self.hand(Task::Pass(Box::new(drawn)));
        Ok(())
    }
    pub fn commit(&mut self) {
        self.hand(Task::Commit);
    }
    fn hear(&mut self, told: Result<Told>) -> Result<()> {
        self.waiting -= 1;
        self.failed = told.is_err();
        if let Told::Committed { frame, receipt, report } = told? {
            self.done.add(frame, receipt, &report);
        }
        Ok(())
    }
    /// It has gone without a word, so it panicked.
    fn why(&mut self) -> anyhow::Error {
        self.failed = true;
        let panic = self.thread.take().and_then(|thread| thread.join().err());
        let text = panic.as_ref().and_then(|p| p.downcast_ref::<String>().map(String::as_str).or(p.downcast_ref::<&str>().copied()));
        anyhow::anyhow!("the film writer stopped: {}", text.unwrap_or("no reason given"))
    }
    /// Take in what it has told so far, without waiting. Returns the frames that are done.
    pub fn news(&mut self) -> Result<usize> {
        loop {
            match self.told.try_recv() {
                Ok(told) => self.hear(told)?,
                Err(mpsc::TryRecvError::Empty) => return Ok(self.done.frames),
                Err(mpsc::TryRecvError::Disconnected) => return Err(self.why()),
            }
        }
    }
    /// Wait until everything handed over is written.
    pub fn rest(&mut self, check: &mut impl FnMut(usize) -> Result<()>) -> Result<()> {
        while self.waiting > 0 {
            match self.told.recv_timeout(Duration::from_millis(500)) {
                Ok(told) => self.hear(told)?,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(self.why()),
            }
            check(self.done.frames)?;
        }
        Ok(())
    }
}
impl Drop for Writer {
    /// A film that stops keeps the frame that is drawn already. It is one at most.
    fn drop(&mut self) {
        drop(self.tasks.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Hand {
    dir: PathBuf,
    id: String,
    fps: [u32; 2],
    make: Make,
    at: Option<(progress::Frame, u32, Value, Instant)>,
    last: Option<Instant>,
}
impl Hand {
    fn work(&mut self, task: Task) -> Result<Option<Told>> {
        match task {
            Task::Frame { work, frame, sample, start } => {
                self.at = Some((work, frame, sample, start));
                Ok(None)
            }
            Task::Pass(drawn) => {
                let frame = self.at.as_ref().context("a pass without a frame")?.1;
                let name = drawn.name.clone();
                self.pass(*drawn).with_context(|| format!("frame {frame:06}, pass {name}"))?;
                Ok(Some(Told::Wrote))
            }
            Task::Commit => {
                let (mut work, frame, sample, start) = self.at.take().context("no frame to commit")?;
                work.row["sample"] = sample;
                work.row["timecode"] = json!(sheet::timecode(frame, self.fps));
                // Frames overlap. Each counts from the end of the one before, so that
                // together they give the time of the film.
                let start = self.last.map_or(start, |last| last.max(start));
                work.row["seconds"] = json!(start.elapsed().as_secs_f64());
                records::seal(&mut work.row, &self.id, frame);
                let receipt = json_file(&self.dir, &records::frame_path(frame), &work.row)?;
                work.complete(&self.dir, frame);
                self.last = Some(Instant::now());
                Ok(Some(Told::Committed { frame, receipt, report: work.row["reports"]["beauty"].take() }))
            }
        }
    }
    fn pass(&mut self, mut drawn: Drawn) -> Result<()> {
        let (work, frame, sample, _) = self.at.as_mut().unwrap();
        for image in drawn.images.clone() {
            let bytes = (self.make)(*frame, &image, &mut drawn, sample)?;
            work.row["files"][&image] = put(&self.dir, &image, &bytes)?;
        }
        work.row["schedule"][&drawn.name] = json!(drawn.schedule);
        work.row["reports"][&drawn.name] = drawn.report;
        work.save(&self.dir, &self.id, *frame, &drawn.name, sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(name: &str) -> Drawn {
        Drawn {
            name: name.into(),
            images: vec![format!("{name}.bin")],
            schedule: "schedule".into(),
            report: json!({"gpuBytes":7}),
            pixels: Pixels::Layer(vec![]),
            over: None,
        }
    }
    /// A film of the passes `depth` and `beauty` whose second frame has no room for the latter.
    fn film(dir: &Path, full: bool) -> Result<Writer> {
        let make: Make = Box::new(move |frame, image, _, _| {
            thread::sleep(Duration::from_millis(20));
            ensure!(!full || frame < 2 || image != "beauty.bin", "the drive is full");
            Ok(vec![frame as u8; 9])
        });
        Writer::new(dir, "plan", [24, 1], make)
    }
    fn draw(writer: &mut Writer, dir: &Path, frame: u32) -> Result<()> {
        writer.frame(progress::Frame::open(dir, "plan", frame), frame, json!({"frame":frame}), Instant::now());
        for name in ["depth", "beauty"] {
            writer.pass(drawn(name), &mut |_| Ok(()))?;
        }
        writer.commit();
        Ok(())
    }
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("film-writer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        dir
    }
    #[test]
    fn a_frame_that_could_not_be_written_never_counts_as_done() {
        let dir = folder("full");
        let mut writer = film(&dir, true).unwrap();
        let error = (1..5).find_map(|frame| draw(&mut writer, &dir, frame).err()).unwrap();
        assert!(writer.failed && format!("{error:#}") == "frame 000002, pass beauty: the drive is full", "{error:#}");
        assert_eq!(writer.done.frames, 1);
        drop(writer);
        let committed = |frame| dir.join(records::frame_path(frame)).exists();
        assert_eq!([1, 2, 3, 4].map(committed), [true, false, false, false]);
        // The film goes on with the pass that is whole.
        let work = progress::Frame::open(&dir, "plan", 2);
        assert!(work.staged_pass("depth") && !work.staged_pass("beauty"));
        records::check(&dir, "depth.bin", &work.row["files"]["depth.bin"]).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn a_panic_of_the_writer_reaches_the_error_of_the_film() {
        let dir = folder("panic");
        let make: Make = Box::new(|frame, _, _, _| panic!("row {frame} is missing"));
        let mut writer = Writer::new(&dir, "plan", [24, 1], make).unwrap();
        let error = draw(&mut writer, &dir, 5).unwrap_err();
        assert!(writer.failed && error.to_string() == "the film writer stopped: row 5 is missing", "{error:#}");
        drop(writer);
        assert!(!dir.join(records::frame_path(5)).exists());
        fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn a_film_that_stops_keeps_the_frame_that_is_drawn() {
        let dir = folder("stopped");
        let mut writer = film(&dir, false).unwrap();
        draw(&mut writer, &dir, 1).unwrap();
        draw(&mut writer, &dir, 2).unwrap();
        // The third is only begun.
        writer.frame(progress::Frame::open(&dir, "plan", 3), 3, json!({"frame":3}), Instant::now());
        let cancelled = writer.pass(drawn("depth"), &mut |_| bail!("cancelled")).unwrap_err();
        assert!(!writer.failed && cancelled.to_string() == "cancelled");
        drop(writer);
        assert!([1, 2].iter().all(|&f| dir.join(records::frame_path(f)).exists() && !dir.join(format!("pending/{f:06}.json")).exists()));
        assert!(!dir.join(records::frame_path(3)).exists());
        let seconds = |f| records::saved(&dir, "plan", f)["seconds"].as_f64().unwrap();
        assert!(seconds(1) > 0.03 && seconds(2) > 0.03, "each frame has its own time");
        fs::remove_dir_all(&dir).unwrap();
    }
}
