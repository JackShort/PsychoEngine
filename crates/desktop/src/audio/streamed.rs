//! Cooked IMA-ADPCM and FLAC streams. The loader validates the container
//! with the same codec as the graph bank. Each voice keeps just the two
//! blocks needed for interpolation across a block or loop boundary.
use std::sync::Arc;
use world::audio::codec::{self, StreamAsset};

/// The largest streamed file, and all streamed files together.
pub const STREAM_FILE: usize = 24 * 1024 * 1024;
pub const STREAM_TOTAL: usize = 48 * 1024 * 1024;

pub struct Encoded {
    pub asset: StreamAsset,
    pub channels: usize,
    pub rate: f64,
    pub frames: usize,
    /// The decode budget the page charges for it: three seconds of float PCM.
    pub window: usize,
}

/// None for plain PCM. The extension is .wav for both cooked stream formats.
pub fn stream_info(bytes: &[u8]) -> Result<Option<Encoded>, String> {
    if bytes.len() > STREAM_FILE {
        return Err("Invalid stream size".into());
    }
    let Some(asset) = codec::parse_stream(bytes)? else {
        return Ok(None);
    };
    let info = asset.info;
    let frames = usize::try_from(info.frames).map_err(|_| "Invalid stream frame count")?;
    let window = (info.frames.min(info.rate * codec::WINDOW) * info.channels * 4) as usize;
    Ok(Some(Encoded { asset, channels: info.channels as usize, rate: info.rate as f64, frames, window }))
}

#[cfg(test)]
impl Encoded {
    fn frames_from(self: &Arc<Self>, start: usize, count: usize) -> Vec<Vec<f32>> {
        let mut reader = Playhead::new(self.clone());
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

pub struct Playhead {
    pub stream: Arc<Encoded>,
    cache: [(Option<usize>, Vec<i16>); 2],
}
impl Playhead {
    pub fn new(stream: Arc<Encoded>) -> Self {
        let samples = stream.asset.info.block_frames as usize * stream.channels;
        let cache = std::array::from_fn(|_| (None, Vec::with_capacity(samples)));
        Self { stream, cache }
    }
    /// The frame at `frame`, below `frames`, as left and right.
    pub fn at(&mut self, frame: usize) -> [f32; 2] {
        let s = &*self.stream;
        let block = s.asset.info.block_frames as usize;
        let index = frame / block;
        if self.cache[0].0 != Some(index) {
            self.cache.swap(0, 1);
            let (key, samples) = &mut self.cache[0];
            if *key != Some(index) {
                *key = Some(index);
                if s.asset.decode_block(index as u32, samples).is_err() {
                    // Never replay old samples or retry a malformed block on every frame.
                    samples.clear();
                }
            }
        }
        let samples = &self.cache[0].1;
        if samples.is_empty() {
            return [0.; 2];
        }
        let i = frame % block * s.channels;
        [f32::from(samples[i]) / 32768., f32::from(samples[i + s.channels - 1]) / 32768.]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::{ADPCM_HEADER as HEADER, ADPCM_MOVES as MOVES, ADPCM_STEPS as STEPS};
    const BLOCK: usize = codec::ADPCM_BLOCK as usize;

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
        let s = Arc::new(stream_info(&file).unwrap().unwrap());
        let out: Vec<f32> = s.frames_from(0, 9)[0].iter().map(|v| v * 32768.).collect();
        assert_eq!(out, [-3., 19., -27., -21., -27., 23., 69., 13., 35.]);
    }
    #[test]
    fn a_stream_decodes_every_window_and_wraps() {
        for (rate, channels, frames) in [(48000, 2, 15000), (44100, 1, 2041), (22050, 2, 4083), (8000, 1, 1), (96000, 2, 70)] {
            let (file, decoded) = cook(rate, &song(rate, frames, channels));
            let s = Arc::new(stream_info(&file).unwrap().unwrap());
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
            let mut reader = Playhead::new(s);
            let first = reader.at(0);
            assert!(channels == 2 || first[0] == first[1]);
        }
    }
    #[test]
    fn a_bed_plays_through_the_engine_at_its_pitch_and_loops() {
        use super::super::engine::{Engine, Generator, Source, Voice};
        // Two seconds of 220 Hz at 22,050 Hz, played at 1.5 on a 48 kHz device.
        let tone: Vec<i16> =
            (0..44100).map(|i| (8192. * (i as f64 * 220. / 22050. * std::f64::consts::TAU).sin()).round() as i16).collect();
        let (file, _) = cook(22050, &[tone]);
        let stream = Arc::new(stream_info(&file).unwrap().unwrap());
        let mut e = Engine::new(48000., 0.);
        e.master.set(1., 0);
        let mut voice = Voice { id: 1, bus: 0, gain: super::super::dsp::Param::new(1.), placement: None, sources: vec![] };
        voice.sources.push(Source::new(Generator::Stream { playhead: Playhead::new(stream), position: 0., pitch: 1.5, looping: true }, 0));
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
        assert!(stream_info(&pcm).unwrap().is_none() && pcm.len() == 48);
        assert!(stream_info(&[0; 12]).unwrap().is_none());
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
            assert!(stream_info(&bad).is_err());
        }
        let mut huge = file.clone();
        huge.resize(STREAM_FILE + 1, 0);
        assert!(stream_info(&huge).is_err());
        assert!(super::super::mixer::decode_pcm(&file, 1 << 24).is_err());
    }
}
