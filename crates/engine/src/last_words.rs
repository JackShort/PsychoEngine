//! What a worker process said before it ended.
//!
//! A worker's standard error goes to a file, because a preview worker outlives the call that
//! started it and a pipe would end with that call. When the worker is gone, the error of the
//! request quotes the last lines and how the process ended.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    process::{Child, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};
use world::hidden::Hidden;

/// The name of the file in the folder of a preview worker, which deletes it when it closes in
/// order. The other places are `cleanup_endpoint` in crates/desktop and `tools/preview.mjs`.
pub const FILE: &str = "stderr";
/// A longer file is cut down to its end.
const LONGEST: u64 = 256 << 10;
const KEPT: u64 = 32 << 10;
/// What an error quotes at most.
const LINES: usize = 6;
const LINE: usize = 400;
/// Begins the line that says how the process ended.
const ENDED: &str = "== ended: ";

#[derive(Clone)]
pub struct LastWords(PathBuf);
impl LastWords {
    pub fn new(file: PathBuf) -> Self {
        Self(file)
    }
    /// For the standard error of a new worker. Without the file it works all the same.
    pub fn stderr(&self) -> Stdio {
        OpenOptions::new().create(true).append(true).open(&self.0).map_or_else(|_| Stdio::null(), Stdio::from)
    }
    /// Wait for the end of the worker on a thread of its own, and add how it ended. One that
    /// closed in order has deleted the file, and nothing makes it again.
    pub fn follow(&self, mut child: Child) {
        let file = self.0.clone();
        thread::spawn(move || {
            let Ok(status) = child.wait() else { return };
            if let Ok(mut out) = OpenOptions::new().append(true).open(file) {
                let _ = out.write_all(format!("\n{ENDED}{status}\n").as_bytes());
            }
        });
    }
    /// Keep the file small. What a worker writes in just this moment can get lost.
    pub fn trim(&self) {
        if fs::metadata(&self.0).is_ok_and(|m| m.len() > LONGEST) {
            let end = self.end();
            // The worker appends, so it goes on behind this.
            if let Ok(mut out) = OpenOptions::new().append(true).open(&self.0)
                && File::options().write(true).open(&self.0).and_then(|f| f.set_len(0)).is_ok()
            {
                let _ = out.write_all(&end);
            }
        }
    }
    fn end(&self) -> Vec<u8> {
        let mut end = vec![];
        if let Ok(mut file) = File::open(&self.0) {
            let length = file.metadata().map_or(0, |m| m.len());
            let _ = file.seek(SeekFrom::Start(length.saturating_sub(KEPT)));
            let _ = file.take(KEPT).read_to_end(&mut end);
        }
        end
    }
    /// A sentence to add to an error, for a worker that somebody `follow`s. It waits up to
    /// `patience` until it is known how the process ended.
    pub fn quote(&self, patience: Duration) -> String {
        let start = Instant::now();
        loop {
            if !self.0.exists() {
                return " It had closed in order, so it did not crash.".into();
            }
            let text = String::from_utf8_lossy(&self.end()).into_owned();
            if let Some((said, ended)) = text.rsplit_once(ENDED) {
                return quote(said, Some(ended.trim()));
            }
            if start.elapsed() >= patience {
                return quote(&text, None);
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    /// The same for a worker whose process is at hand.
    pub fn quote_child(&self, child: &mut Child) -> String {
        let ended = ended(child, Duration::from_secs(1)).map(|status| status.to_string());
        quote(&String::from_utf8_lossy(&self.end()), ended.as_deref())
    }
    /// Remove what a dead preview worker left. A folder with anything else in it stays.
    pub fn clear(&self) {
        let _ = fs::remove_file(&self.0);
        if let Some(folder) = self.0.parent() {
            let _ = fs::remove_file(folder.join("gpu"));
            let _ = fs::remove_dir(folder);
        }
    }
}

/// How a process ended, if it does so in this time.
fn ended(child: &mut Child, patience: Duration) -> Option<ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(None) if start.elapsed() < patience => thread::sleep(Duration::from_millis(10)),
            status => return status.ok().flatten(),
        }
    }
}

/// Read to the end, so that the writer never waits, and keep the last part.
pub fn tail(mut from: impl Read) -> String {
    let (mut kept, mut part) = (vec![], [0; 4096]);
    while let Ok(n @ 1..) = from.read(&mut part) {
        kept.extend_from_slice(&part[..n]);
        if kept.len() > 2 * KEPT as usize {
            kept.drain(..kept.len() - KEPT as usize);
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// A sentence with the end of what a process wrote, without the names of people and folders.
pub fn quote(text: &str, ended: Option<&str>) -> String {
    let frame = |line: &str| {
        // Those of a panic and of Node.
        let number = line.trim_start_matches(|c: char| c.is_ascii_digit());
        line.starts_with("at ") || number.len() < line.len() && number.starts_with(": ")
    };
    let lines: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !frame(line) && !line.starts_with("note: ") && *line != "stack backtrace:")
        .collect();
    // After a panic come only its consequences.
    let from = lines.iter().rposition(|line| line.contains("panicked at")).unwrap_or(lines.len().saturating_sub(LINES));
    let hidden = Hidden::new(&[]);
    let said: Vec<String> = lines[from..].iter().take(LINES).map(|line| hidden.clean(line).chars().take(LINE).collect()).collect();
    let said = said.join(" | ");
    match (ended, said.is_empty()) {
        (Some(ended), false) => format!(" It ended ({ended}) and last said: {said}"),
        (Some(ended), true) => format!(" It ended ({ended}) and said nothing."),
        (None, false) => format!(" It last said: {said}"),
        (None, true) => " It said nothing.".into(),
    }
}

#[cfg(test)]
#[path = "last_words_tests.rs"]
mod tests;
