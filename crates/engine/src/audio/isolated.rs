//! Recordings are decoded in a short-lived child process. symphonia 0.5.5
//! panics on some damaged Ogg Vorbis setup headers and packets, and a
//! release engine aborts on any panic, so a decoder failure must end the
//! child and not the engine. The child is the engine binary itself, started
//! as `__audio`. It reads one request on stdin and writes one framed answer
//! on stdout. Unit tests start the test binary instead, filtered to `child`.
use super::*;
use crate::last_words;
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

/// Starts both frames. A different engine build answers with another tag.
const MAGIC: &[u8; 8] = b"PEAUDIO1";
/// Maximum framed answer from the isolated audio child process (covers both
/// large streamed imports and up to 1 GiB uncompressed PCM decodes plus report).
const MAX_ANSWER: u64 = 1088 << 20;
pub(crate) const STOPPED: &str = "the recording stopped the audio decoder: it is damaged or uses a feature the decoder cannot read. Export it again as WAV, FLAC, Ogg Vorbis or MP3";

/// Decodes a recording held in memory and returns the edited PCM WAV and its report.
pub(crate) fn memory(bytes: &[u8], name: &str, settings: &Value) -> Result<(Vec<u8>, Value)> {
    let (report, wav) = run(&json!({"kind":"memory","name":name,"settings":settings}), bytes)?;
    Ok((wav, report))
}

/// Streams a recording from disk and returns the cooked file, its report and the source digest.
pub(crate) fn file(path: &Path, extension: &str, settings: &Value) -> Result<(Vec<u8>, Value, String)> {
    let path = path.to_str().context("the recording path is not valid UTF-8")?;
    let request = json!({"kind":"file","path":path,"extension":extension,"settings":settings});
    let (answer, cooked) = run(&request, &[])?;
    let digest = answer["digest"].as_str().context("the audio decoder gave no digest")?;
    Ok((cooked, answer["report"].clone(), digest.to_string()))
}

/// Serves one request in the child. Decoder errors are part of the answer.
pub fn serve() -> Result<()> {
    let mut input = Vec::new();
    std::io::stdin().lock().read_to_end(&mut input)?;
    let (header, payload) = unframe(&input, None)?;
    let answer = match decode(&header, payload) {
        Ok((report, bytes)) => frame(Some(0), &report, &bytes)?,
        Err(e) => frame(Some(1), &json!(format!("{e:#}")), &[])?,
    };
    let mut out = std::io::stdout().lock();
    out.write_all(&answer)?;
    out.flush()?;
    Ok(())
}

fn decode(header: &Value, payload: &[u8]) -> Result<(Value, Vec<u8>)> {
    let settings = &header["settings"];
    match header["kind"].as_str() {
        Some("memory") => {
            let name = header["name"].as_str().context("invalid audio request")?;
            let (wav, report) = crate::media::decode_audio(payload.to_vec(), name, settings)?;
            Ok((report, wav))
        }
        Some("file") => {
            let path = header["path"].as_str().context("invalid audio request")?;
            let extension = header["extension"].as_str().context("invalid audio request")?;
            let (cooked, report, digest) = stream::cook(Path::new(path), extension, settings)?;
            Ok((json!({"report":report,"digest":digest}), cooked))
        }
        _ => bail!("invalid audio request"),
    }
}

/// `MAGIC`, an optional status byte, the header and payload lengths, the JSON header and the payload.
fn frame(status: Option<u8>, header: &Value, payload: &[u8]) -> Result<Vec<u8>> {
    let header = serde_json::to_vec(header)?;
    let mut out = Vec::with_capacity(MAGIC.len() + 9 + header.len() + payload.len());
    out.extend_from_slice(MAGIC);
    out.extend(status);
    out.extend_from_slice(&u32::try_from(header.len())?.to_le_bytes());
    out.extend_from_slice(&u32::try_from(payload.len())?.to_le_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(payload);
    Ok(out)
}

/// Reads a frame. An answer carries a status byte; a request does not.
fn unframe<'a>(data: &'a [u8], status: Option<&mut u8>) -> Result<(Value, &'a [u8])> {
    let mut rest = data.strip_prefix(MAGIC.as_slice()).context("invalid audio frame")?;
    if let Some(status) = status {
        let (&first, tail) = rest.split_first().context("invalid audio frame")?;
        (*status, rest) = (first, tail);
    }
    let word = |at: usize| rest.get(at..at + 4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) as usize);
    let (Some(header), Some(payload)) = (word(0), word(4)) else { bail!("invalid audio frame") };
    let rest = &rest[8..];
    ensure!(header <= rest.len() && payload <= rest.len() - header, "invalid audio frame");
    Ok((serde_json::from_slice(&rest[..header])?, &rest[header..header + payload]))
}

fn command() -> Result<Command> {
    let mut command = Command::new(std::env::current_exe().context("the audio decoder could not start")?);
    if cfg!(test) {
        command.args(["--exact", "audio::isolated::tests::child", "--nocapture", "--quiet", "--test-threads=1"]);
        command.env("PE_AUDIO_CHILD", "1");
    } else {
        command.arg("__audio");
    }
    Ok(command)
}

fn run(header: &Value, payload: &[u8]) -> Result<(Value, Vec<u8>)> {
    let request = frame(None, header, payload)?;
    let mut child = command()?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("the audio decoder could not start")?;
    let (mut input, output, errors) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (output, said) = std::thread::scope(|scope| {
        let said = scope.spawn(|| errors.map(last_words::tail).unwrap_or_default());
        // A child that stops early closes its input. Its exit status reports that.
        scope.spawn(move || {
            if let Some(input) = &mut input {
                let _ = input.write_all(&request);
            }
        });
        let mut answer = Vec::new();
        let read = output.map(|out| out.take(MAX_ANSWER + 1).read_to_end(&mut answer));
        if answer.len() as u64 > MAX_ANSWER {
            let _ = child.kill();
        }
        (read.map(|read| read.map(|_| answer)), said.join().unwrap_or_default())
    });
    let status = child.wait().context("the audio decoder could not finish")?;
    let output = output.context("the audio decoder gave no answer")??;
    ensure!(output.len() as u64 <= MAX_ANSWER, "the audio decoder answer exceeds {} MiB", MAX_ANSWER >> 20);
    // A panic ends the child with a failure status, or a signal when panics abort.
    ensure!(status.success(), "{STOPPED}.{}", last_words::quote(&said, Some(&status.to_string())));
    // The test harness prints its own lines around the answer.
    let start = output.windows(MAGIC.len()).position(|w| w == MAGIC).context("the audio decoder gave no answer")?;
    let mut code = 0;
    let (header, payload) =
        unframe(&output[start..], Some(&mut code)).context("the audio decoder gave a malformed answer")?;
    match code {
        0 => Ok((header, payload.to_vec())),
        1 => bail!("{}", header.as_str().unwrap_or("the audio decoder failed")),
        _ => bail!("the audio decoder gave a malformed answer"),
    }
}

#[cfg(test)]
#[path = "isolated_tests.rs"]
mod tests;
