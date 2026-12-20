//! Streamed recordings. A music-length source is decoded packet by packet
//! and cooked to IMA ADPCM in a standard WAV container, about a quarter of
//! the size of PCM16. Each 2,041-frame block restarts its own predictor, so a
//! player keeps the cooked bytes and decodes only the blocks it is about to
//! play. Neither side ever holds the whole recording as PCM.
use super::*;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

/// WAVE_FORMAT_DVI_ADPCM.
const TAG: u16 = 0x11;
/// One uncompressed frame and 2,040 four-bit codes per channel.
pub(crate) const PER_BLOCK: u64 = 2041;
/// Bytes of one block per channel.
const ALIGN: u64 = 1024;
const HEADER: usize = 60;
/// The asset store accepts no larger immutable file.
pub(crate) const MAX_BYTES: u64 = 24 * 1024 * 1024;
const MAX_SOURCE: u64 = 1024 * 1024 * 1024;
const MAX_SECONDS: f64 = 3600.;
const MAX_PACKETS: usize = 8_000_000;
/// Decoded audio a player holds for one stream, in seconds.
pub(crate) const WINDOW: u64 = 3;

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408,
    449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630,
    9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
];
const MOVES: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Info {
    pub channels: u64,
    pub rate: u64,
    pub frames: u64,
}
impl Info {
    fn blocks(self) -> u64 {
        self.frames.div_ceil(PER_BLOCK)
    }
    pub(crate) fn describe(self) -> Value {
        json!({"sampleRate":self.rate,"frames":self.frames,"channels":self.channels,
            "codec":"ima-adpcm","blockFrames":PER_BLOCK,"blockBytes":ALIGN*self.channels})
    }
}

/// `None` when the file is not ADPCM, so the PCM reader can report on it.
/// Only the exact layout this cooker writes is accepted.
pub(crate) fn parse(data: &[u8]) -> Result<Option<Info>> {
    let word = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    let long = |i: usize| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
    if data.len() < 24
        || &data[..4] != b"RIFF"
        || &data[8..16] != b"WAVEfmt "
        || word(20) != TAG
    {
        return Ok(None);
    }
    ensure!(data.len() > HEADER, "truncated streamed audio header");
    let (channels, rate) = (u64::from(word(22)), u64::from(long(24)));
    let (frames, size) = (u64::from(long(48)), u64::from(long(56)));
    let info = Info {
        channels,
        rate,
        frames,
    };
    ensure!(
        long(16) == 20
            && (1..=2).contains(&channels)
            && (8000..=96000).contains(&rate)
            && u64::from(word(32)) == ALIGN * channels
            && word(34) == 4
            && word(36) == 2
            && u64::from(word(38)) == PER_BLOCK
            && &data[40..48] == b"fact\x04\0\0\0"
            && &data[52..56] == b"data",
        "unsupported ADPCM layout: import the original recording with settings.stream"
    );
    ensure!(
        frames > 0
            && size == info.blocks() * ALIGN * channels
            && data.len() as u64 == HEADER as u64 + size
            && u64::from(long(4)) + 8 == data.len() as u64
            && data.len() as u64 <= MAX_BYTES,
        "streamed audio length does not match its header"
    );
    // A block header states its starting step. Reject one outside the table
    // here, so no decoder has to.
    for block in data[HEADER..].chunks_exact((ALIGN * channels) as usize) {
        for channel in 0..channels as usize {
            ensure!(
                block[channel * 4 + 2] <= 88 && block[channel * 4 + 3] == 0,
                "invalid ADPCM block header"
            );
        }
    }
    Ok(Some(info))
}

#[derive(Clone, Copy, Default)]
struct State {
    predictor: i32,
    index: i32,
}
impl State {
    fn step(&mut self, code: u8) {
        let step = STEPS[self.index as usize];
        let mut delta = step >> 3;
        if code & 4 != 0 {
            delta += step
        }
        if code & 2 != 0 {
            delta += step >> 1
        }
        if code & 1 != 0 {
            delta += step >> 2
        }
        self.predictor = if code & 8 != 0 {
            self.predictor - delta
        } else {
            self.predictor + delta
        }
        .clamp(-32768, 32767);
        self.index = (self.index + MOVES[(code & 7) as usize]).clamp(0, 88);
    }
    fn encode(&mut self, sample: i16) -> u8 {
        let step = STEPS[self.index as usize];
        let difference = i32::from(sample) - self.predictor;
        let mut rest = difference.abs();
        let mut code = if difference < 0 { 8 } else { 0 };
        for (bit, size) in [(4, step), (2, step >> 1), (1, step >> 2)] {
            if rest >= size {
                code |= bit;
                rest -= size;
            }
        }
        self.step(code);
        code
    }
}

struct Encoder {
    channels: usize,
    state: [State; 2],
    /// Interleaved frames of the block being filled.
    pending: Vec<i16>,
    out: Vec<u8>,
    frames: u64,
}
impl Encoder {
    fn new(channels: usize) -> Self {
        Self {
            channels,
            state: [State::default(); 2],
            pending: Vec::with_capacity(PER_BLOCK as usize * channels),
            out: vec![0; HEADER],
            frames: 0,
        }
    }
    fn push(&mut self, frame: &[i16]) -> Result<()> {
        self.pending.extend_from_slice(frame);
        self.frames += 1;
        if self.pending.len() == PER_BLOCK as usize * self.channels {
            self.flush()?
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        let n = self.channels;
        ensure!(
            (self.out.len() + ALIGN as usize * n) as u64 <= MAX_BYTES,
            "streamed audio exceeds 24 MiB"
        );
        // A short final block repeats its last frame. The header keeps the
        // true length.
        let last = self.pending[self.pending.len() - n..].to_vec();
        while self.pending.len() < PER_BLOCK as usize * n {
            self.pending.extend_from_slice(&last);
        }
        for channel in 0..n {
            let first = self.pending[channel];
            self.state[channel].predictor = i32::from(first);
            self.out.extend(first.to_le_bytes());
            self.out.extend([self.state[channel].index as u8, 0]);
        }
        for group in 0..(PER_BLOCK as usize - 1) / 8 {
            for channel in 0..n {
                for pair in 0..4 {
                    let at = (1 + group * 8 + pair * 2) * n + channel;
                    let low = self.state[channel].encode(self.pending[at]);
                    let high = self.state[channel].encode(self.pending[at + n]);
                    self.out.push(low | high << 4);
                }
            }
        }
        self.pending.clear();
        Ok(())
    }
    fn finish(mut self, rate: u32) -> Result<Vec<u8>> {
        if !self.pending.is_empty() {
            self.flush()?
        }
        let n = self.channels as u32;
        let size = (self.out.len() - HEADER) as u32;
        let align = ALIGN as u32 * n;
        let mut head = Vec::with_capacity(HEADER);
        head.extend(b"RIFF");
        head.extend((HEADER as u32 - 8 + size).to_le_bytes());
        head.extend(b"WAVEfmt ");
        head.extend(20u32.to_le_bytes());
        head.extend(TAG.to_le_bytes());
        head.extend((n as u16).to_le_bytes());
        head.extend(rate.to_le_bytes());
        head.extend(((u64::from(rate) * u64::from(align) / PER_BLOCK) as u32).to_le_bytes());
        head.extend((align as u16).to_le_bytes());
        head.extend(4u16.to_le_bytes());
        head.extend(2u16.to_le_bytes());
        head.extend((PER_BLOCK as u16).to_le_bytes());
        head.extend(b"fact");
        head.extend(4u32.to_le_bytes());
        head.extend((self.frames as u32).to_le_bytes());
        head.extend(b"data");
        head.extend(size.to_le_bytes());
        self.out[..HEADER].copy_from_slice(&head);
        Ok(self.out)
    }
}

/// Interleaved PCM16 of a whole cooked stream, to check the cooker. The
/// player decodes a few blocks at a time with the same arithmetic.
#[cfg(test)]
pub(crate) fn decode(data: &[u8]) -> Result<(Info, Vec<i16>)> {
    let info = parse(data)?.context("expected streamed ADPCM audio")?;
    let n = info.channels as usize;
    let mut out = Vec::with_capacity(info.blocks() as usize * PER_BLOCK as usize * n);
    for block in data[HEADER..].chunks_exact(ALIGN as usize * n) {
        let base = out.len();
        out.resize(base + PER_BLOCK as usize * n, 0i16);
        for channel in 0..n {
            let head = &block[channel * 4..channel * 4 + 4];
            let mut state = State {
                predictor: i32::from(i16::from_le_bytes([head[0], head[1]])),
                index: i32::from(head[2]),
            };
            out[base + channel] = state.predictor as i16;
            for (i, byte) in block[4 * n..]
                .chunks_exact(4)
                .skip(channel)
                .step_by(n)
                .flatten()
                .enumerate()
            {
                for (half, code) in [byte & 15, byte >> 4].into_iter().enumerate() {
                    state.step(code);
                    out[base + (1 + i * 2 + half) * n + channel] = state.predictor as i16;
                }
            }
        }
    }
    out.truncate(info.frames as usize * n);
    Ok((info, out))
}

fn number(settings: &Value, key: &str, default: f64, range: std::ops::RangeInclusive<f64>) -> Result<f64> {
    let value = match settings.get(key) {
        None | Some(Value::Null) => default,
        Some(v) => v
            .as_f64()
            .with_context(|| format!("settings.{key} must be a number"))?,
    };
    ensure!(
        range.contains(&value),
        "settings.{key} must be within {} to {}",
        range.start(),
        range.end()
    );
    Ok(value)
}

/// Counts what the decoder reads, so the import can report it.
struct Counted(File, u64);
impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}
impl Seek for Counted {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(pos)
    }
}
impl symphonia::core::io::MediaSource for Counted {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.1)
    }
}

/// symphonia-format-riff 0.5.5 builds a time base from each `fmt ` chunk's
/// sample rate and panics on 0, which aborts a release build. symphonia's
/// probe starts that reader at the first `RIFF` it meets, anywhere in the
/// first megabyte or after an ID3 tag, whatever the file is called. So every
/// `RIFF....WAVE` in a source is collected and walked first, chunk by chunk
/// the way that reader would walk it.
#[derive(Default)]
pub(crate) struct Waves {
    found: Vec<u64>,
    tail: Vec<u8>,
    read: u64,
}

const MAX_WAVES: usize = 16;
const MAX_CHUNKS: usize = 4096;
const OVERFLOW: &str = "the WAV chunk sizes add up to more than 4 GiB";

impl Waves {
    /// Takes the next piece of the source. Only the last 11 bytes of the
    /// previous piece are kept, for a header across the seam.
    pub(crate) fn feed(&mut self, piece: &[u8]) -> Result<()> {
        let mut seam = std::mem::take(&mut self.tail);
        let start = self.read - seam.len() as u64;
        seam.extend_from_slice(&piece[..piece.len().min(11)]);
        for (i, w) in seam.windows(12).enumerate() {
            self.note(start + i as u64, w)?;
        }
        for (i, w) in piece.windows(12).enumerate() {
            self.note(self.read + i as u64, w)?;
        }
        self.read += piece.len() as u64;
        self.tail = match piece.len() {
            n @ 11.. => piece[n - 11..].to_vec(),
            _ => seam[seam.len().saturating_sub(11)..].to_vec(),
        };
        Ok(())
    }

    fn note(&mut self, at: u64, window: &[u8]) -> Result<()> {
        if window[..4] == *b"RIFF" && window[8..] == *b"WAVE" {
            self.found.push(at);
            ensure!(
                self.found.len() <= MAX_WAVES,
                "the file holds more than {MAX_WAVES} RIFF WAVE headers"
            );
        }
        Ok(())
    }

    /// Walks every header found, and leaves the reader at its start.
    pub(crate) fn check(&self, reader: &mut (impl Read + Seek)) -> Result<()> {
        let end = reader.seek(SeekFrom::End(0))?;
        let mut budget = MAX_CHUNKS;
        for &at in &self.found {
            wave(reader, at, end, &mut budget)?;
        }
        reader.seek(SeekFrom::Start(0))?;
        Ok(())
    }
}

/// The whole of an in-memory source.
pub(crate) fn check_waves(bytes: &[u8]) -> Result<()> {
    let mut waves = Waves::default();
    waves.feed(bytes)?;
    waves.check(&mut std::io::Cursor::new(bytes))
}

fn get<const N: usize>(reader: &mut (impl Read + Seek), at: u64) -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    (reader.seek(SeekFrom::Start(at)).is_ok() && reader.read_exact(&mut bytes).is_ok())
        .then_some(bytes)
}

fn half(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// symphonia's `ChunksReader`: `used` is its 32-bit count of what it has
/// consumed, which sets its padding, while `at` is where it really is. Its
/// format and list parsers can move `at` by more or less than a chunk states.
struct Chunks {
    total: u32,
    used: u64,
}

impl Chunks {
    /// The next chunk's tag and size, or None where that reader stops or
    /// fails. A count past 32 bits panics in a debug build of that reader and
    /// wraps around in a release build, so it is refused.
    fn next(
        &mut self,
        reader: &mut (impl Read + Seek),
        at: &mut u64,
        budget: &mut usize,
    ) -> Result<Option<([u8; 4], u32)>> {
        ensure!(
            *budget > 0,
            "the WAV header has more than {MAX_CHUNKS} chunks before its samples"
        );
        *budget -= 1;
        if self.used & 1 == 1 {
            if get::<1>(reader, *at).is_none() {
                return Ok(None);
            }
            ensure!(self.used < u64::from(u32::MAX), OVERFLOW);
            (*at, self.used) = (*at + 1, self.used + 1);
        }
        ensure!(self.used + 8 <= u64::from(u32::MAX), OVERFLOW);
        if self.used + 8 > u64::from(self.total) {
            return Ok(None);
        }
        let Some(head) = get::<8>(reader, *at) else {
            return Ok(None);
        };
        let size = word(&head, 4);
        (*at, self.used) = (*at + 8, self.used + 8);
        if u64::from(self.total) - self.used < u64::from(size)
            && !(self.total == size && size == u32::MAX)
        {
            return Ok(None);
        }
        self.used = (self.used + u64::from(size)).min(u64::from(u32::MAX));
        Ok(Some(([head[0], head[1], head[2], head[3]], size)))
    }
}

/// One RIFF WAVE header, read as `WavReader::try_new` reads it, up to its
/// data chunk or the first thing that reader rejects. Refusing more than it
/// would is harmless where it would fail anyway.
fn wave(reader: &mut (impl Read + Seek), start: u64, end: u64, budget: &mut usize) -> Result<()> {
    let Some(head) = get::<4>(reader, start + 4) else {
        return Ok(());
    };
    let mut riff = Chunks {
        total: word(&head, 0),
        used: 0,
    };
    let mut at = start + 12;
    while let Some((tag, size)) = riff.next(reader, &mut at, budget)? {
        let (body, size) = (at, u64::from(size));
        at += match &tag {
            b"data" => return Ok(()),
            b"fmt " => {
                let Some(fields) = get::<16>(reader, body).filter(|_| size >= 16) else {
                    return Ok(());
                };
                ensure!(
                    word(&fields, 4) != 0,
                    "the WAV header states a sample rate of 0"
                );
                // How much each format's parser reads, whatever the chunk
                // states. ADPCM, which no enabled codec decodes, has block
                // arithmetic that overflows in a debug build of that reader.
                match half(&fields, 0) {
                    1 | 3 if matches!(size, 16 | 18 | 40) => size,
                    0xFFFE if size >= 40 => 40,
                    6 | 7 if size == 18 => {
                        18 + u64::from(get::<2>(reader, body + 16).map_or(0, |b| half(&b, 0)))
                    }
                    2 | 0x11 => bail!(
                        "ADPCM WAV sources are not supported. Use PCM or floating point samples"
                    ),
                    _ => return Ok(()),
                }
            }
            b"fact" if size == 4 => 4,
            b"fact" => return Ok(()),
            b"LIST" if size < 4 => return Ok(()),
            b"LIST" => {
                let length = size - 4;
                let mut inner = body + 4;
                if get::<4>(reader, body) == Some(*b"INFO") {
                    // Every entry is read into memory whole, at its stated size.
                    let mut list = Chunks {
                        total: length as u32,
                        used: 0,
                    };
                    while let Some((_, size)) = list.next(reader, &mut inner, budget)? {
                        ensure!(
                            inner + u64::from(size) <= end,
                            "a WAV INFO entry runs past the end of the file"
                        );
                        inner += u64::from(size);
                    }
                    inner += length.saturating_sub(list.used);
                } else {
                    inner += length;
                }
                inner + (length & 1) - body
            }
            _ => size,
        };
    }
    Ok(())
}

/// Returns the cooked file, its report and the digest of the source file.
/// The decode runs in a child process, so a decoder that panics on a damaged
/// file fails the import only.
pub(crate) fn import(path: &Path, extension: &str, settings: &Value) -> Result<(Vec<u8>, Value, String)> {
    isolated::file(path, extension, settings)
}

/// The decode itself. Only the audio child process calls it. The source is
/// hashed and decoded from disk in bounded pieces.
pub(crate) fn cook(path: &Path, extension: &str, settings: &Value) -> Result<(Vec<u8>, Value, String)> {
    use symphonia::core::{
        audio::SampleBuffer, errors::Error, io::MediaSourceStream, probe::Hint,
    };
    ensure!(
        matches!(extension, "wav" | "flac" | "ogg" | "mp3"),
        "settings.stream needs a WAV, FLAC, Ogg Vorbis or MP3 recording"
    );
    let start = number(settings, "start", 0., 0.0..=MAX_SECONDS)?;
    let seconds = number(settings, "seconds", MAX_SECONDS, 0.05..=MAX_SECONDS)?;
    let gain = number(settings, "gain", 1., 0.0..=8.)? as f32;
    let mono = match settings.get("mono") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().context("settings.mono must be true or false")?,
    };
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_SOURCE,
        "a streamed source must be a regular file of at most 1 GiB"
    );
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut piece = vec![0u8; 1 << 16];
    let mut length = 0u64;
    let mut waves = Waves::default();
    loop {
        let n = file.read(&mut piece)?;
        if n == 0 {
            break;
        }
        length += n as u64;
        ensure!(length <= MAX_SOURCE, "streamed source grew past 1 GiB");
        hasher.update(&piece[..n]);
        waves.feed(&piece[..n])?;
    }
    drop(piece);
    waves.check(&mut file)?;

    let mut hint = Hint::new();
    hint.with_extension(extension);
    let source = MediaSourceStream::new(Box::new(Counted(file, length)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(&hint, source, &Default::default(), &Default::default())
        .context("unreadable recording")?
        .format;
    let track = format.default_track().context("no audio track")?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &Default::default())
        .context("unsupported audio codec")?;
    let mut spec = None;
    let mut encoder: Option<Encoder> = None;
    let (mut position, mut peak) = (0u64, 0f32);
    let (mut first, mut last) = (0u64, 0u64);
    let mut packets = 0;
    'decode: loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e).context("damaged recording"),
        };
        packets += 1;
        ensure!(packets <= MAX_PACKETS, "recording has too many packets");
        if packet.track_id() != id {
            continue;
        }
        let data = decoder.decode(&packet).context("damaged recording")?;
        let config = *data.spec();
        ensure!(
            spec.is_none_or(|old| old == config),
            "sample rate changed within track"
        );
        let channels = config.channels.count();
        ensure!(
            (1..=2).contains(&channels)
                && (8000..=96000).contains(&config.rate)
                && data.capacity() <= 1_048_576,
            "unsupported recording format: use one or two channels at 8,000 to 96,000 Hz"
        );
        if spec.is_none() {
            spec = Some(config);
            let rate = f64::from(config.rate);
            first = (start * rate).round() as u64;
            last = ((start + seconds) * rate).round() as u64;
            encoder = Some(Encoder::new(if mono { 1 } else { channels }));
        }
        let encoder = encoder.as_mut().unwrap();
        let mut buffer = SampleBuffer::<f32>::new(data.capacity() as u64, config);
        buffer.copy_interleaved_ref(data);
        for frame in buffer.samples().chunks_exact(channels) {
            position += 1;
            if position <= first {
                continue;
            }
            if position > last {
                break 'decode;
            }
            let mut cooked = [0i16; 2];
            let mixed = [(frame[0] + frame[channels - 1]) * 0.5];
            let frame = if mono { &mixed[..] } else { frame };
            for (value, slot) in frame.iter().zip(&mut cooked) {
                let value = value * gain;
                ensure!(value.is_finite(), "non-finite audio sample");
                peak = peak.max(value.abs());
                *slot = (value.clamp(-1., 1.) * 32767.).round() as i16;
            }
            encoder.push(&cooked[..frame.len()]).with_context(|| {
                let rate = u64::from(config.rate);
                let fit = (MAX_BYTES - HEADER as u64) / (ALIGN * frame.len() as u64) * PER_BLOCK / rate;
                format!(
                    "a stream of {} channel(s) at {rate} Hz holds about {} minutes {} seconds: shorten it with settings.seconds{}",
                    frame.len(),
                    fit / 60,
                    fit % 60,
                    if frame.len() == 2 { " or set settings.mono" } else { "" }
                )
            })?;
        }
    }
    let config = spec.context("empty recording")?;
    let encoder = encoder.unwrap();
    ensure!(encoder.frames > 0, "audio selection is empty");
    let (channels, frames) = (encoder.channels, encoder.frames);
    let cooked = encoder.finish(config.rate)?;
    let report = json!({"stream":true,"codec":"ima-adpcm","rate":config.rate,"channels":channels,
        "frames":frames,"seconds":frames as f64/f64::from(config.rate),
        "blocks":frames.div_ceil(PER_BLOCK),"encodedBytes":cooked.len(),
        "sourceBytes":length,"peakBeforeClipping":peak});
    Ok((cooked, report, hasher.finalize().to_hex().to_string()))
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tests;
