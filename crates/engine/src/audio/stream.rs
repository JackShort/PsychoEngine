//! Streamed recordings. A music-length source is decoded packet by packet
//! and cooked to either IMA ADPCM (4 bits/sample, ~4:1) or lossless RFC 9639
//! FLAC with a SEEKTABLE (~1.6-3x, >96 dB / bit-exact 16-bit PCM). Each block
//! restarts independently, so players keep the encoded bytes and decode only
//! the active window. Neither side ever holds the whole recording as PCM.
use super::*;
use std::{
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom},
};
pub(crate) use world::audio::codec::{
    ADPCM_ALIGN as ALIGN, ADPCM_BLOCK as PER_BLOCK, ADPCM_HEADER as HEADER,
    ADPCM_MOVES as MOVES, ADPCM_STEPS as STEPS, ADPCM_TAG as TAG, FLAC_BLOCK, MAX_BYTES,
    StreamCodec, StreamInfo as Info, WINDOW,
};

const MAX_SOURCE: u64 = u64::MAX / 2;
const MAX_SECONDS: f64 = f64::MAX;
const MAX_PACKETS: usize = usize::MAX / 2;
const MAX_INPUT_CHANNELS: usize = 8;

/// `None` when the file is plain PCM (neither IMA-ADPCM nor FLAC stream).
pub(crate) fn parse(data: &[u8]) -> Result<Option<Info>> {
    world::audio::codec::parse_stream(data)
        .map(|opt| opt.map(|asset| asset.info))
        .map_err(anyhow::Error::msg)
}

/// Deterministic channel fold-down matrix from 1..=8 input channels to mono or stereo.
/// Uses ITU-R BS.775 speaker weights normalized by the largest channel sum so
/// multi-channel sources (quad, 5.1, 7.1) fold cleanly without clipping.
pub(crate) struct FoldMap {
    out_channels: usize,
    left: [f32; MAX_INPUT_CHANNELS],
    right: [f32; MAX_INPUT_CHANNELS],
    in_channels: usize,
}
impl FoldMap {
    pub(crate) fn new(channels: symphonia::core::audio::Channels, mono: bool) -> Result<Self> {
        use symphonia::core::audio::Channels;
        let n = channels.count();
        ensure!(
            (1..=MAX_INPUT_CHANNELS).contains(&n),
            "unsupported recording format: use 1 to {MAX_INPUT_CHANNELS} channels"
        );
        let mut left = [0f32; MAX_INPUT_CHANNELS];
        let mut right = [0f32; MAX_INPUT_CHANNELS];
        if n == 1 {
            left[0] = 1.;
            return Ok(Self {
                out_channels: 1,
                left,
                right,
                in_channels: 1,
            });
        }
        if n == 2 {
            if mono {
                left[0] = 0.5;
                left[1] = 0.5;
                return Ok(Self {
                    out_channels: 1,
                    left,
                    right,
                    in_channels: 2,
                });
            }
            left[0] = 1.;
            right[1] = 1.;
            return Ok(Self {
                out_channels: 2,
                left,
                right,
                in_channels: 2,
            });
        }
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let bits = channels.bits();
        let mut idx = 0usize;
        for bit in 0..32u32 {
            let mask = 1u32 << bit;
            if bits & mask == 0 {
                continue;
            }
            if idx >= n {
                break;
            }
            let ch = Channels::from_bits_truncate(mask);
            let (lw, rw) = if ch == Channels::FRONT_LEFT {
                (1., 0.)
            } else if ch == Channels::FRONT_RIGHT {
                (0., 1.)
            } else if ch == Channels::FRONT_CENTRE {
                (s, s)
            } else if ch == Channels::LFE1 || ch == Channels::LFE2 {
                (0.5, 0.5)
            } else if ch == Channels::REAR_LEFT
                || ch == Channels::SIDE_LEFT
                || ch == Channels::FRONT_LEFT_CENTRE
                || ch == Channels::TOP_FRONT_LEFT
                || ch == Channels::TOP_REAR_LEFT
            {
                (s, 0.)
            } else if ch == Channels::REAR_RIGHT
                || ch == Channels::SIDE_RIGHT
                || ch == Channels::FRONT_RIGHT_CENTRE
                || ch == Channels::TOP_FRONT_RIGHT
                || ch == Channels::TOP_REAR_RIGHT
            {
                (0., s)
            } else {
                (0.5, 0.5)
            };
            left[idx] = lw;
            right[idx] = rw;
            idx += 1;
        }
        while idx < n {
            left[idx] = 0.5;
            right[idx] = 0.5;
            idx += 1;
        }
        let l_sum: f32 = left[..n].iter().sum();
        let r_sum: f32 = right[..n].iter().sum();
        let norm = 1. / l_sum.max(r_sum).max(1.);
        for i in 0..n {
            left[i] *= norm;
            right[i] *= norm;
        }
        if mono {
            for i in 0..n {
                left[i] = (left[i] + right[i]) * 0.5;
                right[i] = 0.;
            }
            Ok(Self {
                out_channels: 1,
                left,
                right,
                in_channels: n,
            })
        } else {
            Ok(Self {
                out_channels: 2,
                left,
                right,
                in_channels: n,
            })
        }
    }
    pub(crate) fn out_channels(&self) -> usize {
        self.out_channels
    }
    #[inline]
    pub(crate) fn fold(&self, frame: &[f32]) -> [f32; 2] {
        let mut l = 0f32;
        let mut r = 0f32;
        for i in 0..self.in_channels {
            let s = frame[i];
            l += s * self.left[i];
            if self.out_channels == 2 {
                r += s * self.right[i];
            }
        }
        [l, r]
    }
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

struct BitWriter {
    bytes: Vec<u8>,
    acc: u8,
    bits: u8,
}
impl BitWriter {
    fn new(cap: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(cap),
            acc: 0,
            bits: 0,
        }
    }
    #[inline]
    fn write_bits(&mut self, value: u64, mut count: u32) {
        while count > 0 {
            let space = u32::from(8 - self.bits);
            let take = count.min(space);
            let shift = count - take;
            let chunk = ((value >> shift) & ((1u64 << take) - 1)) as u8;
            if take == 8 {
                self.bytes.push(chunk);
            } else {
                self.acc = (self.acc << take) | chunk;
                self.bits += take as u8;
                if self.bits == 8 {
                    self.bytes.push(self.acc);
                    self.acc = 0;
                    self.bits = 0;
                }
            }
            count -= take;
        }
    }
    #[inline]
    fn write_signed(&mut self, value: i32, bits: u32) {
        let mask = if bits == 32 {
            u64::from(u32::MAX)
        } else {
            (1u64 << bits) - 1
        };
        self.write_bits((i64::from(value) as u64) & mask, bits);
    }
    #[inline]
    fn write_unary(&mut self, mut zeros: u32) {
        while zeros >= 32 {
            self.write_bits(0, 32);
            zeros -= 32;
        }
        if zeros > 0 {
            self.write_bits(0, zeros);
        }
        self.write_bits(1, 1);
    }
    fn align_zero(&mut self) {
        if self.bits > 0 {
            self.bytes.push(self.acc << (8 - self.bits));
            self.acc = 0;
            self.bits = 0;
        }
    }
    fn bit_len(&self) -> usize {
        self.bytes.len() * 8 + usize::from(self.bits)
    }
}

fn write_utf8_number(out: &mut Vec<u8>, v: u64) {
    if v < 0x80 {
        out.push(v as u8);
    } else if v < 0x800 {
        out.push(0xC0 | ((v >> 6) as u8));
        out.push(0x80 | ((v & 0x3F) as u8));
    } else if v < 0x1_0000 {
        out.push(0xE0 | ((v >> 12) as u8));
        out.push(0x80 | (((v >> 6) & 0x3F) as u8));
        out.push(0x80 | ((v & 0x3F) as u8));
    } else if v < 0x20_0000 {
        out.push(0xF0 | ((v >> 18) as u8));
        out.push(0x80 | (((v >> 12) & 0x3F) as u8));
        out.push(0x80 | (((v >> 6) & 0x3F) as u8));
        out.push(0x80 | ((v & 0x3F) as u8));
    } else {
        out.push(0xF8 | ((v >> 24) as u8));
        out.push(0x80 | (((v >> 18) & 0x3F) as u8));
        out.push(0x80 | (((v >> 12) & 0x3F) as u8));
        out.push(0x80 | (((v >> 6) & 0x3F) as u8));
        out.push(0x80 | ((v & 0x3F) as u8));
    }
}

fn flac_sr_code(rate: u32) -> u8 {
    match rate {
        88200 => 1,
        8000 => 4,
        16000 => 5,
        22050 => 6,
        24000 => 7,
        32000 => 8,
        44100 => 9,
        48000 => 10,
        96000 => 11,
        _ => 0,
    }
}

#[inline]
fn zigzag(r: i32) -> u32 {
    if r >= 0 {
        (r as u32) << 1
    } else {
        (((-r - 1) as u32) << 1) | 1
    }
}

fn encode_flac_subframe(samples: &[i32], bps: u32, dst: &mut BitWriter) {
    let n = samples.len();
    // 1. CONSTANT check.
    if samples.iter().all(|&s| s == samples[0]) {
        dst.write_bits(0, 8);
        dst.write_signed(samples[0], bps);
        return;
    }
    // 2. Compare FIXED orders 0..=4 against VERBATIM and choose the smallest.
    let verbatim_bits = 8 + n * bps as usize;
    let mut best_bits = verbatim_bits;
    let mut best_order: Option<usize> = None;
    let mut best_po = 0u32;
    let mut best_method = 0u32;
    let mut best_params = [0u32; 16];
    let mut best_residuals = Vec::new();
    let mut residuals = vec![0i32; n];

    for order in 0..=4usize {
        if n <= order {
            continue;
        }
        let mut fit = true;
        for i in order..n {
            let pred = match order {
                0 => 0,
                1 => i64::from(samples[i - 1]),
                2 => 2 * i64::from(samples[i - 1]) - i64::from(samples[i - 2]),
                3 => {
                    3 * i64::from(samples[i - 1]) - 3 * i64::from(samples[i - 2])
                        + i64::from(samples[i - 3])
                }
                4 => {
                    4 * i64::from(samples[i - 1]) - 6 * i64::from(samples[i - 2])
                        + 4 * i64::from(samples[i - 3])
                        - i64::from(samples[i - 4])
                }
                _ => unreachable!(),
            };
            let diff = i64::from(samples[i]) - pred;
            if diff < i64::from(i32::MIN / 2) || diff > i64::from(i32::MAX / 2) {
                fit = false;
                break;
            }
            residuals[i] = diff as i32;
        }
        if !fit {
            continue;
        }
        for po in 0..=4u32 {
            let parts = 1usize << po;
            if n % parts != 0 || (n >> po) <= order {
                break;
            }
            let part_len = n >> po;
            let mut params = [0u32; 16];
            let mut need_rice2 = false;
            let mut total_bits = 8 + order * bps as usize + 6;
            let mut cursor = order;
            let mut viable = true;
            for part in 0..parts {
                let count = if part == 0 {
                    part_len - order
                } else {
                    part_len
                };
                let slice = &residuals[cursor..cursor + count];
                cursor += count;
                let mut sum = 0u64;
                let mut max_u = 0u32;
                for &r in slice {
                    let u = zigzag(r);
                    sum += u64::from(u);
                    max_u = max_u.max(u);
                }
                let mean = sum / count.max(1) as u64;
                let est = if mean == 0 {
                    0u32
                } else {
                    (63 - mean.leading_zeros()).min(24)
                };
                let min_k = if max_u > 4096 {
                    (32 - (max_u / 4096).leading_zeros()).min(24)
                } else {
                    0
                };
                let mut pick_k = est.max(min_k);
                let mut pick_bits = usize::MAX;
                for cand in [
                    est.saturating_sub(1).max(min_k),
                    est.max(min_k),
                    (est + 1).min(24).max(min_k),
                ] {
                    let mut bits = 0usize;
                    for &r in slice {
                        bits += (zigzag(r) >> cand) as usize + 1 + cand as usize;
                    }
                    if bits < pick_bits {
                        pick_bits = bits;
                        pick_k = cand;
                    }
                }
                if pick_k > 30 || pick_bits > count * 32 {
                    viable = false;
                    break;
                }
                if pick_k >= 15 {
                    need_rice2 = true;
                }
                params[part] = pick_k;
                total_bits += pick_bits;
            }
            if !viable {
                continue;
            }
            total_bits += parts * if need_rice2 { 5 } else { 4 };
            if total_bits < best_bits {
                best_bits = total_bits;
                best_order = Some(order);
                best_po = po;
                best_method = u32::from(need_rice2);
                best_params = params;
                best_residuals.clear();
                best_residuals.extend_from_slice(&residuals);
            }
        }
    }

    let Some(order) = best_order else {
        // VERBATIM fallback (subframe type 1).
        dst.write_bits(1 << 1, 8);
        for &s in samples {
            dst.write_signed(s, bps);
        }
        return;
    };

    // FIXED subframe header: type = 8 + order, wasted = 0.
    dst.write_bits(((8 + order as u64) << 1) & 0x7E, 8);
    for &s in &samples[..order] {
        dst.write_signed(s, bps);
    }
    dst.write_bits(u64::from(best_method), 2);
    dst.write_bits(u64::from(best_po), 4);
    let parts = 1usize << best_po;
    let part_len = n >> best_po;
    let param_bits = if best_method == 1 { 5 } else { 4 };
    let mut cursor = order;
    for part in 0..parts {
        let count = if part == 0 {
            part_len - order
        } else {
            part_len
        };
        let k = best_params[part];
        dst.write_bits(u64::from(k), param_bits);
        for &r in &best_residuals[cursor..cursor + count] {
            let u = zigzag(r);
            dst.write_unary(u >> k);
            if k > 0 {
                dst.write_bits(u64::from(u & ((1u32 << k) - 1)), k);
            }
        }
        cursor += count;
    }
}

fn encode_flac_frame(
    rate: u32,
    channels: usize,
    block_index: u64,
    interleaved: &[i16],
) -> Vec<u8> {
    let n = interleaved.len() / channels;
    let mut header = Vec::with_capacity(16);
    header.push(0xFF);
    header.push(0xF8);
    let bs_code: u8 = if n == FLAC_BLOCK as usize { 0xB } else { 0x7 };
    let sr_code = flac_sr_code(rate);
    header.push((bs_code << 4) | sr_code);
    header.push(0); // placeholder for channel assignment + 16-bit sample size
    write_utf8_number(&mut header, block_index);
    if bs_code == 0x7 {
        header.extend_from_slice(&((n - 1) as u16).to_be_bytes());
    }

    let mut best_payload = Vec::new();
    let mut best_ch_assign = 0u8;

    if channels == 1 {
        let mono: Vec<i32> = interleaved.iter().map(|&s| i32::from(s)).collect();
        let mut bw = BitWriter::new(n * 2 + 16);
        encode_flac_subframe(&mono, 16, &mut bw);
        bw.align_zero();
        best_payload = bw.bytes;
        best_ch_assign = 0;
    } else {
        let mut left = Vec::with_capacity(n);
        let mut right = Vec::with_capacity(n);
        let mut side = Vec::with_capacity(n);
        let mut mid = Vec::with_capacity(n);
        for pair in interleaved.chunks_exact(2) {
            let l = i32::from(pair[0]);
            let r = i32::from(pair[1]);
            left.push(l);
            right.push(r);
            side.push(l - r);
            mid.push((l + r) >> 1);
        }
        let candidates: [(u8, &[i32], u32, &[i32], u32); 4] = [
            (1, &left, 16, &right, 16),
            (8, &left, 16, &side, 17),
            (9, &side, 17, &right, 16),
            (10, &mid, 16, &side, 17),
        ];
        let mut best_bits = usize::MAX;
        for (assign, ch0, bps0, ch1, bps1) in candidates {
            let mut bw = BitWriter::new(n * 4 + 16);
            encode_flac_subframe(ch0, bps0, &mut bw);
            encode_flac_subframe(ch1, bps1, &mut bw);
            let bits = bw.bit_len();
            if bits < best_bits {
                bw.align_zero();
                best_bits = bits;
                best_payload = bw.bytes;
                best_ch_assign = assign;
            }
        }
    }

    header[3] = (best_ch_assign << 4) | (4 << 1);
    let c8 = world::audio::codec::crc8(&header);
    header.push(c8);

    let mut frame = Vec::with_capacity(header.len() + best_payload.len() + 2);
    frame.extend_from_slice(&header);
    frame.extend_from_slice(&best_payload);
    let c16 = world::audio::codec::crc16(&frame);
    frame.extend_from_slice(&c16.to_be_bytes());
    frame
}

struct FlacEncoder {
    channels: usize,
    rate: u32,
    pending: Vec<i16>,
    frames_buf: Vec<u8>,
    seekpoints: Vec<(u64, u64, u16)>,
    min_frame: u32,
    max_frame: u32,
    frames: u64,
}
impl FlacEncoder {
    fn new(channels: usize, rate: u32) -> Self {
        Self {
            channels,
            rate,
            pending: Vec::with_capacity(FLAC_BLOCK as usize * channels),
            frames_buf: Vec::new(),
            seekpoints: Vec::new(),
            min_frame: u32::MAX,
            max_frame: 0,
            frames: 0,
        }
    }
    fn push(&mut self, frame: &[i16]) -> Result<()> {
        self.pending.extend_from_slice(frame);
        self.frames += 1;
        if self.pending.len() == FLAC_BLOCK as usize * self.channels {
            self.flush()?
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        let count = self.pending.len() / self.channels;
        if count == 0 {
            return Ok(());
        }
        let block_index = self.seekpoints.len() as u64;
        let sample_start = block_index * FLAC_BLOCK;
        let encoded = encode_flac_frame(self.rate, self.channels, block_index, &self.pending);
        let seek_bytes = (self.seekpoints.len() + 1) * 18;
        let header_bytes = 4 + 38 + 4 + seek_bytes;
        ensure!(
            (header_bytes + self.frames_buf.len() + encoded.len()) as u64 <= MAX_BYTES,
            "streamed audio exceeds 24 MiB"
        );
        let rel_offset = self.frames_buf.len() as u64;
        self.min_frame = self.min_frame.min(encoded.len() as u32);
        self.max_frame = self.max_frame.max(encoded.len() as u32);
        self.seekpoints.push((sample_start, rel_offset, count as u16));
        self.frames_buf.extend_from_slice(&encoded);
        self.pending.clear();
        Ok(())
    }
    fn finish(mut self) -> Result<Vec<u8>> {
        if !self.pending.is_empty() {
            self.flush()?
        }
        let seek_len = self.seekpoints.len() * 18;
        ensure!(seek_len < (1 << 24), "FLAC seektable exceeds metadata limit");
        let total_len = 4 + 38 + 4 + seek_len + self.frames_buf.len();
        ensure!(total_len as u64 <= MAX_BYTES, "streamed audio exceeds 24 MiB");
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(b"fLaC");
        // STREAMINFO (not last, type 0, 34 bytes)
        out.extend_from_slice(&[0x00, 0x00, 0x00, 34]);
        let bs = FLAC_BLOCK as u16;
        out.extend_from_slice(&bs.to_be_bytes());
        out.extend_from_slice(&bs.to_be_bytes());
        let min_f = if self.min_frame == u32::MAX {
            0
        } else {
            self.min_frame
        };
        let max_f = self.max_frame;
        out.extend_from_slice(&min_f.to_be_bytes()[1..4]);
        out.extend_from_slice(&max_f.to_be_bytes()[1..4]);
        let packed = (u64::from(self.rate) << 44)
            | ((self.channels as u64 - 1) << 41)
            | (15u64 << 36)
            | (self.frames & 0xF_FFFF_FFFF);
        out.extend_from_slice(&packed.to_be_bytes());
        out.extend_from_slice(&[0u8; 16]); // MD5 unset (standard RFC 9639)
        // SEEKTABLE (is last, type 3)
        out.push(0x83);
        out.extend_from_slice(&(seek_len as u32).to_be_bytes()[1..4]);
        for (sample, offset, count) in &self.seekpoints {
            out.extend_from_slice(&sample.to_be_bytes());
            out.extend_from_slice(&offset.to_be_bytes());
            out.extend_from_slice(&count.to_be_bytes());
        }
        out.extend_from_slice(&self.frames_buf);
        Ok(out)
    }
}

enum StreamEncoder {
    Adpcm(Encoder),
    Flac(FlacEncoder),
}
impl StreamEncoder {
    fn new(codec: StreamCodec, channels: usize, rate: u32) -> Self {
        match codec {
            StreamCodec::ImaAdpcm => Self::Adpcm(Encoder::new(channels)),
            StreamCodec::Flac => Self::Flac(FlacEncoder::new(channels, rate)),
        }
    }
    fn push(&mut self, frame: &[i16]) -> Result<()> {
        match self {
            Self::Adpcm(e) => e.push(frame),
            Self::Flac(e) => e.push(frame),
        }
    }
    fn frames(&self) -> u64 {
        match self {
            Self::Adpcm(e) => e.frames,
            Self::Flac(e) => e.frames,
        }
    }
    fn channels(&self) -> usize {
        match self {
            Self::Adpcm(e) => e.channels,
            Self::Flac(e) => e.channels,
        }
    }
    fn finish(self, rate: u32) -> Result<Vec<u8>> {
        match self {
            Self::Adpcm(e) => e.finish(rate),
            Self::Flac(e) => e.finish(),
        }
    }
}

/// Interleaved PCM16 of a whole cooked stream (IMA-ADPCM or FLAC), to check the cooker.
#[cfg(test)]
pub(crate) fn decode(data: &[u8]) -> Result<(Info, Vec<i16>)> {
    let asset = world::audio::codec::parse_stream(data)
        .map_err(anyhow::Error::msg)?
        .context("expected streamed audio")?;
    let info = asset.info;
    let n = info.channels as usize;
    let mut out = Vec::with_capacity(info.frames as usize * n);
    let mut block_buf = Vec::new();
    for b in 0..info.blocks() as u32 {
        asset
            .decode_block(b, &mut block_buf)
            .map_err(anyhow::Error::msg)?;
        out.extend_from_slice(&block_buf);
    }
    Ok((info, out))
}

fn codec_setting(settings: &Value) -> Result<StreamCodec> {
    match settings.get("codec") {
        None | Some(Value::Null) => Ok(StreamCodec::ImaAdpcm),
        Some(v) => match v.as_str() {
            Some("adpcm" | "ima-adpcm") => Ok(StreamCodec::ImaAdpcm),
            Some("flac") => Ok(StreamCodec::Flac),
            _ => bail!("settings.codec must be adpcm or flac"),
        },
    }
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
    waves.check(&mut Cursor::new(bytes))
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
    ensure!(
        matches!(extension, "wav" | "flac" | "ogg" | "mp3"),
        "settings.stream needs a WAV, FLAC, Ogg Vorbis or MP3 recording"
    );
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
    let source = symphonia::core::io::MediaSourceStream::new(
        Box::new(Counted(file, length)),
        Default::default(),
    );
    let (cooked, report) = cook_stream(source, extension, length, settings)?;
    Ok((cooked, report, hasher.finalize().to_hex().to_string()))
}

/// Decode an in-memory recording into a cooked stream (used by `media.import`
/// and `fab.import` when `settings.stream: true`, lifting the 90 s whole-sound cap).
pub(crate) fn cook_bytes(raw: Vec<u8>, extension: &str, settings: &Value) -> Result<(Vec<u8>, Value)> {
    ensure!(
        matches!(extension, "wav" | "flac" | "ogg" | "mp3"),
        "settings.stream needs a WAV, FLAC, Ogg Vorbis or MP3 recording"
    );
    let length = raw.len() as u64;
    ensure!(
        length <= MAX_SOURCE,
        "a streamed source must be at most 1 GiB"
    );
    check_waves(&raw)?;
    let source = symphonia::core::io::MediaSourceStream::new(
        Box::new(Cursor::new(raw)),
        Default::default(),
    );
    cook_stream(source, extension, length, settings)
}

fn cook_stream(
    source: symphonia::core::io::MediaSourceStream,
    extension: &str,
    length: u64,
    settings: &Value,
) -> Result<(Vec<u8>, Value)> {
    use symphonia::core::{audio::SampleBuffer, errors::Error, probe::Hint};
    let codec = codec_setting(settings)?;
    let start = number(settings, "start", 0., 0.0..=MAX_SECONDS)?;
    let seconds = number(settings, "seconds", MAX_SECONDS, 0.05..=MAX_SECONDS)?;
    let gain = number(settings, "gain", 1., 0.0..=8.)? as f32;
    let mono = match settings.get("mono") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().context("settings.mono must be true or false")?,
    };
    let mut hint = Hint::new();
    hint.with_extension(extension);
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
    let mut folder: Option<FoldMap> = None;
    let mut encoder: Option<StreamEncoder> = None;
    let (mut position, mut peak) = (0u64, 0f32);
    let (mut first, mut last) = (0u64, 0u64);
    let mut packets = 0;
    let block_frames = codec.block_frames();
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
            (1..=MAX_INPUT_CHANNELS).contains(&channels)
                && (8000..=96000).contains(&config.rate)
                && data.capacity() <= 1_048_576,
            "unsupported recording format: use 1 to {MAX_INPUT_CHANNELS} channels at 8,000 to 96,000 Hz"
        );
        if spec.is_none() {
            spec = Some(config);
            let rate = f64::from(config.rate);
            first = (start * rate).round() as u64;
            last = ((start + seconds) * rate).round() as u64;
            let map = FoldMap::new(config.channels, mono)?;
            encoder = Some(StreamEncoder::new(codec, map.out_channels(), config.rate));
            folder = Some(map);
        }
        let map = folder.as_ref().unwrap();
        let out_ch = map.out_channels();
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
            let folded = map.fold(frame);
            let mut cooked = [0i16; 2];
            for c in 0..out_ch {
                let value = folded[c] * gain;
                ensure!(value.is_finite(), "non-finite audio sample");
                peak = peak.max(value.abs());
                cooked[c] = (value * 32768.).round().clamp(-32768., 32767.) as i16;
            }
            encoder.push(&cooked[..out_ch]).with_context(|| {
                let rate = u64::from(config.rate);
                match codec {
                    StreamCodec::ImaAdpcm => {
                        let fit = (MAX_BYTES - HEADER as u64) / (ALIGN * out_ch as u64)
                            * PER_BLOCK
                            / rate;
                        format!(
                            "a stream of {out_ch} channel(s) at {rate} Hz holds about {} minutes {} seconds: shorten it with settings.seconds{}",
                            fit / 60,
                            fit % 60,
                            if out_ch == 2 { " or set settings.mono" } else { "" }
                        )
                    }
                    StreamCodec::Flac => format!(
                        "FLAC stream of {out_ch} channel(s) at {rate} Hz exceeded 24 MiB: shorten it with settings.seconds, set settings.mono, or use settings.codec=\"adpcm\""
                    ),
                }
            })?;
        }
    }
    let config = spec.context("empty recording")?;
    let src_channels = config.channels.count();
    let encoder = encoder.unwrap();
    let frames = encoder.frames();
    let channels = encoder.channels();
    ensure!(frames > 0, "audio selection is empty");
    let cooked = encoder.finish(config.rate)?;
    let mut report = json!({
        "stream": true,
        "codec": codec.as_str(),
        "rate": config.rate,
        "channels": channels,
        "frames": frames,
        "seconds": frames as f64 / f64::from(config.rate),
        "blocks": frames.div_ceil(block_frames),
        "encodedBytes": cooked.len(),
        "sourceBytes": length,
        "peakBeforeClipping": peak
    });
    if src_channels > 2 {
        report["sourceChannels"] = json!(src_channels);
        report["folded"] = json!(true);
    }
    Ok((cooked, report))
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tests;
