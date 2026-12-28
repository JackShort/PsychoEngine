//! The tool in the authoring player: starting it, hearing how far it is, and
//! the folder where its runs are kept.
use crate::{
    doc::{Detail, Doc},
    order::{ORDER, Order, RUN, Run, Shot, TOOL, Word},
};
use anyhow::{Context, Result, bail, ensure};
use engine::{desktop, error::fault, project, store::Db};
use image::RgbaImage;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};

/// Hears progress. An error means that nobody waits any more.
pub type Watch<'a> = &'a mut dyn FnMut(&Value) -> Result<()>;
const KEPT: &str = ".engine/fluid";
/// Bytes of all kept runs together. The oldest go first.
const ROOM: u64 = 4 << 30;
/// No simulation takes this long without writing a frame.
const ABANDONED: Duration = Duration::from_secs(24 * 3600);
/// Without a word for so long the tool is stuck.
const SILENCE: Duration = Duration::from_secs(300);

/// A simulation and where it is or will be kept. The folder's name follows
/// from everything that decides the result, with the program that makes it.
pub struct Place {
    player: PathBuf,
    pub run: PathBuf,
}
pub fn place(db: &Db, doc: &Doc) -> Result<Place> {
    let (player, sha) = desktop::tool(TOOL)?;
    // How it looks changes only the pictures. Of the detail, the simulation
    // only has to know that there is any.
    let detail = doc.detail.as_ref().map(|_| Detail { size: 0., depth: 0., rough: 0., crisp: 0., licks: 0., cracks: 0. });
    let bare = Doc { look: Default::default(), detail, ..doc.clone() };
    let key = blake3::hash(format!("{sha}{}", serde_json::to_string(&bare)?).as_bytes()).to_hex()[..24].to_owned();
    Ok(Place { player, run: project::local(&db.root, &format!("{KEPT}/{key}"))? })
}
impl Place {
    /// The report, if the simulation has run.
    pub fn known(&self) -> Option<Run> {
        serde_json::from_slice(&fs::read(self.run.join(RUN)).ok()?).ok()
    }
    /// Whether the pictures can be drawn without simulating again.
    pub fn has(&self, frames: &[u32]) -> bool {
        self.known().is_some_and(|run| {
            let end = run.limited.as_ref().map_or(u32::MAX, |l| l.frame);
            frames.iter().filter(|f| **f < end).all(|f| run.kept.contains(f))
        })
    }
}

/// Ends the tool when nobody waits for it any more.
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct Folder(PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The run of a recipe, simulated if it is not kept.
pub fn run(db: &Db, place: &Place, doc: &Doc, watch: Watch) -> Result<Run> {
    if let Some(run) = place.known() {
        return Ok(run);
    }
    Ok(ask(db, place, Order { doc: doc.clone(), run: place.run.clone(), keep: vec![], shots: vec![], lattice: None, passing: false }, watch)?.1)
}
/// The numbers of a film's shots, four `f16` a pixel, drawn while a second
/// simulation passes them.
pub fn film(db: &Db, place: &Place, doc: &Doc, shots: Vec<Shot>, watch: Watch) -> Result<Vec<Vec<u8>>> {
    let sizes: Vec<usize> = shots.iter().map(|s| (s.camera.width * s.camera.height * 8) as usize).collect();
    let (folder, _, _) = ask(db, place, Order { doc: doc.clone(), run: place.run.clone(), keep: vec![], shots, lattice: None, passing: true }, watch)?;
    let mut out = vec![];
    for (i, size) in sizes.iter().enumerate() {
        let pixels = fs::read(folder.0.join(Order::picture(i))).context("the tool left out a picture")?;
        ensure!(pixels.len() == *size, "a picture has the wrong size");
        out.push(pixels);
    }
    Ok(out)
}
impl Place {
    /// Something that was made from the run, and is kept as long as it.
    pub fn beside(&self, key: &str, make: impl FnOnce() -> Result<Vec<u8>>) -> Result<Vec<u8>> {
        let file = self.run.join(key);
        if let Ok(old) = fs::read(&file) {
            return Ok(old);
        }
        let new = make()?;
        project::atomic(&file, &new)?;
        let _ = tidy(&self.run);
        Ok(new)
    }
}

pub struct Drawn {
    pub run: Run,
    /// None for a frame that the simulation did not reach.
    pub pictures: Vec<Option<(RgbaImage, f32)>>,
}
fn ask(db: &Db, place: &Place, order: Order, watch: Watch) -> Result<(Folder, Run, Vec<f32>)> {
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_nanos();
    let folder = Folder(project::local(&db.root, &format!("{KEPT}/order-{}-{stamp}", std::process::id()))?);
    fs::create_dir_all(&folder.0)?;
    super::models::write(&order.doc, &order.run)?;
    fs::write(folder.0.join(ORDER), serde_json::to_vec(&order)?)?;
    let (run, tops) = hear(&place.player, &folder.0, watch)?;
    Ok((folder, run, tops))
}
/// The solver writes filtered voxels into the temporary order folder. Keep
/// its lifetime through the exposure and packing passes and drop it on error.
pub(super) fn lattice(db: &Db, place: &Place, doc: &Doc, take: &crate::sequence::Sequence<'_>, watch: Watch) -> Result<world::gas::Clip> {
    let request = crate::order::Lattice { frames: take.frames.to_vec(), bounds: take.bounds, settings: take.settings };
    let order = Order { doc: doc.clone(), run: place.run.clone(), keep: vec![], shots: vec![], passing: true, lattice: Some(request) };
    let (folder, _, _) = ask(db, place, order, watch)?;
    take.filtered(&folder.0, |i,n| {
        if i % 4 == 0 || i == n {
            watch(&json!({"stage":"volume","done":i,"total":n})).map_err(|e| e.to_string())?;
        }
        Ok(())
    }).map_err(anyhow::Error::msg)
}

pub fn work(db: &Db, place: &Place, doc: &Doc, keep: Vec<u32>, shots: Vec<Shot>, watch: Watch) -> Result<Drawn> {
    let (folder, run, tops) = ask(db, place, Order { doc: doc.clone(), run: place.run.clone(), keep, shots: shots.clone(), lattice: None, passing: false }, watch)?;
    let mut pictures = vec![];
    for (i, shot) in shots.iter().enumerate() {
        if !run.kept.contains(&shot.frame) {
            pictures.push(None);
            continue;
        }
        let pixels = fs::read(folder.0.join(Order::picture(i))).context("the tool left out a picture")?;
        let image = RgbaImage::from_raw(shot.camera.width, shot.camera.height, pixels).context("a picture has the wrong size")?;
        pictures.push(Some((image, tops.get(i).copied().unwrap_or(0.))));
    }
    let _ = tidy(&place.run);
    Ok(Drawn { run, pictures })
}
fn hear(player: &Path, folder: &Path, watch: Watch) -> Result<(Run, Vec<f32>)> {
    let mut child = Command::new(player)
        .args(["--tool", TOOL])
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot start {}", player.display()))?;
    let (out, err) = (child.stdout.take().context("no output")?, child.stderr.take().context("no output")?);
    let mut child = Running(child);
    let (send, words) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    // A full pipe would stop the tool.
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = BufReader::new(err).take(64 << 10).read_to_string(&mut text);
        text
    });
    let mut heard = Instant::now();
    let mut last = json!({"state":"starting"});
    watch(&last)?;
    loop {
        match words.recv_timeout(Duration::from_millis(500)) {
            Ok(line) => {
                heard = Instant::now();
                match serde_json::from_str::<Word>(&line) {
                    Ok(Word::Done { run, tops }) => return Ok((*run, tops)),
                    Ok(Word::Failed { reason }) => return failed(&reason),
                    Ok(word) => {
                        last = serde_json::to_value(word)?;
                        watch(&last)?;
                    }
                    // Drivers may print lines of their own.
                    Err(_) => {}
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                watch(&last)?;
                ensure!(heard.elapsed() < SILENCE, "the fluid tool said nothing for {} s and was stopped. Try larger cells", SILENCE.as_secs());
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = child.0.wait()?;
    let said = errors.join().unwrap_or_default();
    let said: Vec<&str> = said.lines().rev().take(4).collect();
    bail!("the fluid tool ended early ({status}): {}", said.into_iter().rev().collect::<Vec<_>>().join(" "))
}
fn failed<T>(reason: &str) -> Result<T> {
    let (code, fix) = if reason.starts_with("the memory is full") {
        ("memory_full", "fluid({ memory: … }) in MiB, or a larger cell")
    } else if reason.contains("left all bounds") {
        ("unstable", "Smaller strength, velocity or pressure")
    } else {
        ("simulation_failed", "Try larger cells. If it stays, the graphics card or its driver is at fault")
    };
    fault(code, reason, json!({"fix":fix}))
}

/// Give back room by dropping whole runs, the ones used longest ago first.
fn tidy(current: &Path) -> Result<()> {
    let used = fs::File::options().append(true).open(current.join(RUN))?;
    used.set_modified(SystemTime::now())?;
    let folder = current.parent().context("no folder")?;
    let mut runs = vec![];
    for entry in fs::read_dir(folder)?.flatten() {
        let path = entry.path();
        let Ok(when) = fs::metadata(path.join(RUN)).and_then(|m| m.modified()) else {
            // Orders and runs under way have no report yet. One that was
            // stopped never gets it, and goes after a day.
            let touched = entry.metadata().and_then(|m| m.modified())?;
            if touched.elapsed().is_ok_and(|age| age > ABANDONED) {
                fs::remove_dir_all(&path)?;
            }
            continue;
        };
        let bytes: u64 = fs::read_dir(&path)?.flatten().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
        runs.push((when, bytes, path));
    }
    runs.sort();
    let mut all: u64 = runs.iter().map(|r| r.1).sum();
    for (_, bytes, path) in runs {
        if all <= ROOM {
            break;
        }
        if path != current {
            fs::remove_dir_all(&path)?;
            all -= bytes;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn a_stopped_run_goes_after_a_day_and_one_under_way_stays() {
        let kept = std::env::temp_dir().join(format!("fluid-tidy-{}", std::process::id()));
        let [current, stopped, under_way] = ["current", "stopped", "under-way"].map(|n| kept.join(n));
        for folder in [&current, &stopped, &under_way] {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("00000.volume"), "frame").unwrap();
        }
        fs::write(current.join(RUN), "{}").unwrap();
        let mut open = fs::OpenOptions::new();
        open.read(true);
        // Windows opens a folder only with FILE_FLAG_BACKUP_SEMANTICS, here to write its attributes.
        #[cfg(windows)]
        open.custom_flags(0x0200_0000).access_mode(0x100);
        open.open(&stopped).unwrap().set_modified(SystemTime::now() - ABANDONED * 2).unwrap();
        tidy(&current).unwrap();
        let left = [&current, &stopped, &under_way].map(|f| f.exists());
        fs::remove_dir_all(&kept).unwrap();
        assert_eq!(left, [true, false, true]);
    }
}
