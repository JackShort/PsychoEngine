//! Streamed music, as `streamInfo` and `streamFrames` in `web/audio.mjs`.
//! A music-length recording is cooked as IMA ADPCM in 2041-frame blocks
//! that each restart their own predictor. The file stays encoded in memory
//! and the output callback decodes only the block it is playing, at the
//! original sample rate.
use std::sync::Arc;

/// The largest streamed file, and all streamed files together.
pub const STREAM_FILE: usize = 24 * 1024 * 1024;
pub const STREAM_TOTAL: usize = 48 * 1024 * 1024;
pub const BLOCK: usize = 2041;
const HEADER: usize = 60;
const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190,
    209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500,
    20350, 22385, 24623, 27086, 29794, 32767,
];
const MOVES: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// One cooked stream, still encoded.
pub struct Encoded {
    pub data: Vec<u8>,
    pub channels: usize,
    pub rate: f64,
    pub frames: usize,
    /// The decode budget the page charges for it: three seconds of float PCM.
    pub window: usize,
}

/// None for PCM. Only the exact layout the cooker writes is a stream, and
/// then it takes the bytes.
pub fn stream_info(bytes: &mut Vec<u8>) -> Result<Option<Encoded>, String> {
    let b = &*bytes;
    let u16 = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
    let u32 = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize;
    if b.len() < 24 || &b[..4] != b"RIFF" || &b[8..12] != b"WAVE" || &b[12..16] != b"fmt " || u16(20) != 0x11 {
        return Ok(None);
    }
    if b.len() <= HEADER || b.len() > STREAM_FILE {
        return Err("Invalid stream size".into());
    }
    let (channels, rate, frames, size) = (u16(22), u32(24), u32(48), u32(56));
    if u32(16) != 20
        || !(1..=2).contains(&channels)
        || !(8000..=96000).contains(&rate)
        || u16(32) != 1024 * channels
        || u16(34) != 4
        || u16(36) != 2
        || u16(38) != BLOCK
        || &b[40..44] != b"fact"
        || u32(44) != 4
        || &b[52..56] != b"data"
    {
        return Err("Unsupported stream layout".into());
    }
    if frames < 1 || size != frames.div_ceil(BLOCK) * 1024 * channels || b.len() != HEADER + size || u32(4) + 8 != b.len() {
        return Err("Stream length mismatch".into());
    }
    let window = frames.min(rate * 3) * channels * 4;
    Ok(Some(Encoded { data: std::mem::take(bytes), channels, rate: rate as f64, frames, window }))
}

impl Encoded {
    fn base(&self, index: usize) -> usize {
        HEADER + index * 1024 * self.channels
    }
    /// The first frame of a block is stored whole in its header.
    fn head(&self, index: usize, channel: usize) -> f32 {
        let at = self.base(index) + 4 * channel;
        i16::from_le_bytes([self.data[at], self.data[at + 1]]) as f32 / 32768.
    }
    /// Decode one whole block, interleaved, into `out`.
    fn decode(&self, index: usize, out: &mut [f32]) {
        let (n, d, base) = (self.channels, &self.data, self.base(index));
        for c in 0..n {
            let head = base + 4 * c;
            let mut p = i16::from_le_bytes([d[head], d[head + 1]]) as i32;
            let mut step = d[head + 2].min(88) as i32;
            out[c] = p as f32 / 32768.;
            let mut k = 1;
            let mut i = base + 4 * n + 4 * c;
            while k < BLOCK {
                for j in 0..4 {
                    let mut code = d[i + j] as i32;
                    for _ in 0..2 {
                        let size = STEPS[step as usize];
                        let mut delta = size >> 3;
                        if code & 4 != 0 {
                            delta += size;
                        }
                        if code & 2 != 0 {
                            delta += size >> 1;
                        }
                        if code & 1 != 0 {
                            delta += size >> 2;
                        }
                        p = if code & 8 != 0 { (p - delta).max(-32768) } else { (p + delta).min(32767) };
                        step = (step + MOVES[(code & 7) as usize]).clamp(0, 88);
                        out[k * n + c] = p as f32 / 32768.;
                        k += 1;
                        code >>= 4;
                    }
                }
                i += 4 * n;
            }
        }
    }
    /// `count` frames from frame `start`, one vector per channel. The
    /// position wraps, so a loop needs no seam handling by the caller.
    #[cfg(test)]
    pub fn frames_from(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        let mut reader = Playhead::new(Arc::new(Encoded { data: self.data.clone(), ..*self }));
        let mut out = vec![Vec::with_capacity(count); self.channels];
        for i in 0..count {
            let frame = reader.at((start + i) % self.frames);
            for (c, o) in out.iter_mut().enumerate() {
                o.push(frame[c]);
            }
        }
        out
    }
}

/// Plays one stream on the output callback. It keeps the block under the
/// play position decoded, so a block is decoded once each time it plays.
pub struct Playhead {
    pub stream: Arc<Encoded>,
    block: Option<usize>,
    cache: Vec<f32>,
}
impl Playhead {
    /// Allocate here, off the output callback.
    pub fn new(stream: Arc<Encoded>) -> Self {
        let cache = vec![0.; BLOCK * stream.channels];
        Self { stream, block: None, cache }
    }
    /// The frame at `frame`, below `frames`, as left and right.
    pub fn at(&mut self, frame: usize) -> [f32; 2] {
        let s = &*self.stream;
        let (index, offset) = (frame / BLOCK, frame % BLOCK);
        let pick = |c: usize| c.min(s.channels - 1);
        if self.block != Some(index) {
            // The next frame after a block is the head of the next one,
            // which needs no decoding.
            if offset == 0 {
                return [s.head(index, pick(0)), s.head(index, pick(1))];
            }
            s.decode(index, &mut self.cache);
            self.block = Some(index);
        }
        let n = s.channels;
        [self.cache[offset * n + pick(0)], self.cache[offset * n + pick(1)]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The cooker's layout and arithmetic, as tests/unit/audio-stream.mjs writes
    /// it. Returns the file and what it decodes to, one vector per channel.
    fn cook(rate: u32, pcm: &[Vec<i16>]) -> (Vec<u8>, Vec<Vec<f32>>) {
        let (n, frames) = (pcm.len(), pcm[0].len());
        let blocks = frames.div_ceil(BLOCK);
        let mut file = vec![0u8; HEADER + blocks * 1024 * n];
        let len = file.len() as u32;
        let mut put = |at: usize, bytes: &[u8]| file[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, b"RIFF");
        put(4, &(len - 8).to_le_bytes());
        put(8, b"WAVEfmt ");
        put(16, &20u32.to_le_bytes());
        put(20, &0x11u16.to_le_bytes());
        put(22, &(n as u16).to_le_bytes());
        put(24, &rate.to_le_bytes());
        put(28, &((rate as usize * 1024 * n / BLOCK) as u32).to_le_bytes());
        put(32, &((1024 * n) as u16).to_le_bytes());
        put(34, &4u16.to_le_bytes());
        put(36, &2u16.to_le_bytes());
        put(38, &(BLOCK as u16).to_le_bytes());
        put(40, b"fact");
        put(44, &4u32.to_le_bytes());
        put(48, &(frames as u32).to_le_bytes());
        put(52, b"data");
        put(56, &((blocks * 1024 * n) as u32).to_le_bytes());
        let mut decoded = vec![vec![0f32; frames]; n];
        let mut index = vec![0i32; n];
        for b in 0..blocks {
            for c in 0..n {
                let at = |i: usize| pcm[c][(b * BLOCK + i).min(frames - 1)] as i32;
                let base = HEADER + b * 1024 * n;
                let mut p = at(0);
                file[base + 4 * c..base + 4 * c + 2].copy_from_slice(&(p as i16).to_le_bytes());
                file[base + 4 * c + 2] = index[c] as u8;
                decoded[c][b * BLOCK] = p as f32 / 32768.;
                for i in 1..BLOCK {
                    let step = STEPS[index[c] as usize];
                    let diff = at(i) - p;
                    let (mut rest, mut code, mut delta) = (diff.abs(), if diff < 0 { 8 } else { 0 }, step >> 3);
                    for (bit, size) in [(4, step), (2, step >> 1), (1, step >> 2)] {
                        if rest >= size {
                            code |= bit;
                            rest -= size;
                            delta += size;
                        }
                    }
                    p = if code & 8 != 0 { (p - delta).max(-32768) } else { (p + delta).min(32767) };
                    index[c] = (index[c] + MOVES[(code & 7) as usize]).clamp(0, 88);
                    if b * BLOCK + i < frames {
                        decoded[c][b * BLOCK + i] = p as f32 / 32768.;
                    }
                    let (group, half) = ((i - 1) >> 3, (i - 1) & 7);
                    file[base + 4 * n + (group * n + c) * 4 + (half >> 1)] |= (code as u8) << if half & 1 != 0 { 4 } else { 0 };
                }
            }
        }
        (file, decoded)
    }
    fn song(rate: u32, frames: usize, channels: usize) -> Vec<Vec<i16>> {
        (0..channels)
            .map(|c| {
                (0..frames)
                    .map(|i| {
                        let t = i as f64 / rate as f64;
                        (9000. * (t * 220. * (1. + c as f64 / 2.) * std::f64::consts::TAU).sin()
                            + 4000. * (t * 3.1 * (c + 1) as f64).sin()
                            + ((i * 7919 + c * 131) % 257) as f64
                            - 128.)
                            .round() as i16
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_eight_codes_decode_as_the_engine_steps_them() {
        let (mut file, _) = cook(8000, &[vec![0; BLOCK]]);
        file[60..62].copy_from_slice(&(-3i16).to_le_bytes());
        file[62] = 5;
        file[64..68].copy_from_slice(&[7 | 15 << 4, 8 << 4, 4 | 3 << 4, 12 | 1 << 4]);
        let s = stream_info(&mut file).unwrap().unwrap();
        let out: Vec<f32> = s.frames_from(0, 9)[0].iter().map(|v| v * 32768.).collect();
        assert_eq!(out, [-3., 19., -27., -21., -27., 23., 69., 13., 35.]);
    }
    #[test]
    fn a_stream_decodes_every_window_and_wraps() {
        for (rate, channels, frames) in [(48000, 2, 15000), (44100, 1, 2041), (22050, 2, 4083), (8000, 1, 1), (96000, 2, 70)] {
            let (mut file, decoded) = cook(rate, &song(rate, frames, channels));
            let s = stream_info(&mut file).unwrap().unwrap();
            assert_eq!((s.channels, s.rate, s.frames), (channels, rate as f64, frames));
            assert_eq!(s.window, frames.min(rate as usize * 3) * channels * 4);
            assert_eq!(s.frames_from(0, frames), decoded);
            for (start, count) in [(0, 1), (2040, 3), (frames - 1, 2), (frames + 5, 7), (frames / 3, frames * 2 + 9)] {
                let out = s.frames_from(start, count);
                for c in 0..channels {
                    for i in 0..count {
                        assert_eq!(out[c][i], decoded[c][(start + i) % frames], "{rate} {start} {i}");
                    }
                }
            }
            // A mono stream plays the same frame in both ears.
            let mut reader = Playhead::new(Arc::new(s));
            let first = reader.at(0);
            assert!(channels == 2 || first[0] == first[1]);
        }
    }
    #[test]
    fn a_bed_plays_through_the_engine_at_its_pitch_and_loops() {
        use super::super::engine::{Engine, Generator, Source, Voice};
        // Two seconds of 220 Hz at 22,050 Hz, played at 1.5 on a 48 kHz device.
        let tone: Vec<i16> = (0..44100).map(|i| (8192. * (i as f64 * 220. / 22050. * std::f64::consts::TAU).sin()).round() as i16).collect();
        let (mut file, _) = cook(22050, &[tone]);
        let stream = Arc::new(stream_info(&mut file).unwrap().unwrap());
        let mut e = Engine::new(48000., 0.);
        e.master.set(1., 0);
        let mut voice = Voice { id: 1, bus: 0, gain: super::super::dsp::Param::new(1.), placement: None, sources: vec![] };
        voice.sources.push(Source::new(Generator::Stream { playhead: Playhead::new(stream), position: 0., pitch: 1.5 }, 0));
        e.voices.push(voice);
        // Past the loop point twice over.
        let mut out = vec![0f32; 48000 * 2 * 3];
        e.render(&mut out, 2);
        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        let last = &left[left.len() - 48000..];
        let rising = last.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count();
        assert!((328..=332).contains(&rising), "{rising} Hz");
        assert!(last.iter().fold(0f32, |m, v| m.max(v.abs())) > 0.2);
    }
    #[test]
    fn pcm_is_not_a_stream_and_a_damaged_stream_is_refused() {
        let (file, _) = cook(16000, &song(16000, 5000, 2));
        let mut pcm = vec![0u8; 48];
        pcm[..4].copy_from_slice(b"RIFF");
        pcm[4..8].copy_from_slice(&40u32.to_le_bytes());
        pcm[8..16].copy_from_slice(b"WAVEfmt ");
        pcm[20] = 1;
        assert!(stream_info(&mut pcm).unwrap().is_none() && pcm.len() == 48);
        assert!(stream_info(&mut vec![0; 12]).unwrap().is_none());
        let edit = |at: usize, value: u8| {
            let mut copy = file.clone();
            copy[at] = value;
            copy
        };
        for bad in [
            file[..60].to_vec(),
            file[..file.len() - 1].to_vec(),
            edit(22, 3),
            edit(25, 0),
            edit(32, 1),
            edit(34, 8),
            edit(38, 0),
            edit(40, 0),
            edit(44, 8),
            edit(50, 1),
            edit(52, 0),
            edit(57, 0),
            edit(4, 0),
        ] {
            assert!(stream_info(&mut bad.clone()).is_err());
        }
        let mut huge = file.clone();
        huge.resize(STREAM_FILE + 1, 0);
        assert!(stream_info(&mut huge).is_err());
        assert!(super::super::mixer::decode_pcm(&file, 1 << 24).is_err());
    }
}
