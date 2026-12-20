//! Streamed audio container parsers and block decoders shared by native,
//! WebAssembly and the engine cooker. Neither side expands a whole stream to
//! PCM: only the block(s) being read are decoded with portable integer math.
use crate::Result;
use serde_json::{Value, json};

/// WAVE_FORMAT_DVI_ADPCM.
pub const ADPCM_TAG: u16 = 0x11;
/// One uncompressed frame and 2,040 four-bit codes per channel.
pub const ADPCM_BLOCK: u64 = 2041;
/// Bytes of one IMA-ADPCM block per channel.
pub const ADPCM_ALIGN: u64 = 1024;
pub const ADPCM_HEADER: usize = 60;

/// Fixed block size of lossless FLAC streams written by the cooker.
pub const FLAC_BLOCK: u64 = 2048;

/// Maximum encoded size of one streamed asset.
pub const MAX_BYTES: u64 = 24 * 1024 * 1024;
/// Maximum duration of one streamed asset, in seconds.
pub const MAX_SECONDS: u64 = 3600;
/// Decoded audio window a player charges per stream, in seconds.
pub const WINDOW: u64 = 3;

pub const ADPCM_STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408,
    449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630,
    9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
];
pub const ADPCM_MOVES: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamCodec {
    ImaAdpcm,
    Flac,
}
impl StreamCodec {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ImaAdpcm => "ima-adpcm",
            Self::Flac => "flac",
        }
    }
    pub fn block_frames(self) -> u64 {
        match self {
            Self::ImaAdpcm => ADPCM_BLOCK,
            Self::Flac => FLAC_BLOCK,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamInfo {
    pub codec: StreamCodec,
    pub channels: u64,
    pub rate: u64,
    pub frames: u64,
    pub block_frames: u64,
}
impl StreamInfo {
    pub fn blocks(self) -> u64 {
        self.frames.div_ceil(self.block_frames)
    }
    pub fn describe(self) -> Value {
        match self.codec {
            StreamCodec::ImaAdpcm => json!({
                "sampleRate": self.rate,
                "frames": self.frames,
                "channels": self.channels,
                "codec": "ima-adpcm",
                "blockFrames": ADPCM_BLOCK,
                "blockBytes": ADPCM_ALIGN * self.channels,
            }),
            StreamCodec::Flac => json!({
                "sampleRate": self.rate,
                "frames": self.frames,
                "channels": self.channels,
                "codec": "flac",
                "blockFrames": self.block_frames,
            }),
        }
    }
}

#[derive(Debug)]
pub struct StreamAsset {
    pub info: StreamInfo,
    /// Encoded stream bytes kept resident instead of whole PCM.
    data: Box<[u8]>,
    /// For FLAC: byte offset of each frame in `data` (length = blocks + 1,
    /// where the last entry is `data.len()`). Empty for IMA-ADPCM.
    offsets: Box<[u32]>,
}

impl StreamAsset {
    pub fn encoded_len(&self) -> usize {
        self.data.len()
    }
    /// Decode one independent block `block_idx` into interleaved `i16` samples.
    /// The caller receives exactly `block_frames_at(block_idx) * channels` samples.
    pub fn decode_block(&self, block_idx: u32, out: &mut Vec<i16>) -> Result<()> {
        let blocks = self.info.blocks();
        if u64::from(block_idx) >= blocks {
            return Err("stream block index out of range".into());
        }
        let want_frames = self.block_len(block_idx);
        match self.info.codec {
            StreamCodec::ImaAdpcm => self.decode_adpcm_block(block_idx, want_frames, out),
            StreamCodec::Flac => self.decode_flac_block(block_idx, want_frames, out),
        }
    }
    pub fn block_len(&self, block_idx: u32) -> usize {
        let start = u64::from(block_idx) * self.info.block_frames;
        self.info.frames.saturating_sub(start).min(self.info.block_frames) as usize
    }
    fn decode_adpcm_block(&self, block_idx: u32, want_frames: usize, out: &mut Vec<i16>) -> Result<()> {
        let n = self.info.channels as usize;
        let stride = ADPCM_ALIGN as usize * n;
        let base_off = ADPCM_HEADER + block_idx as usize * stride;
        let block = self
            .data
            .get(base_off..base_off + stride)
            .ok_or("truncated ADPCM block")?;
        out.clear();
        out.resize(ADPCM_BLOCK as usize * n, 0i16);
        for channel in 0..n {
            let head = &block[channel * 4..channel * 4 + 4];
            let mut predictor = i32::from(i16::from_le_bytes([head[0], head[1]]));
            let mut index = i32::from(head[2]).min(88);
            out[channel] = predictor as i16;
            let mut frame = 1usize;
            for group in block[4 * n..].chunks_exact(4).skip(channel).step_by(n) {
                for &byte in group {
                    for code in [byte & 15, byte >> 4] {
                        let step = ADPCM_STEPS[index as usize];
                        let mut delta = step >> 3;
                        if code & 4 != 0 {
                            delta += step;
                        }
                        if code & 2 != 0 {
                            delta += step >> 1;
                        }
                        if code & 1 != 0 {
                            delta += step >> 2;
                        }
                        predictor = if code & 8 != 0 {
                            predictor - delta
                        } else {
                            predictor + delta
                        }
                        .clamp(-32768, 32767);
                        index = (index + ADPCM_MOVES[(code & 7) as usize]).clamp(0, 88);
                        out[frame * n + channel] = predictor as i16;
                        frame += 1;
                    }
                }
            }
        }
        out.truncate(want_frames * n);
        Ok(())
    }
    fn decode_flac_block(&self, block_idx: u32, want_frames: usize, out: &mut Vec<i16>) -> Result<()> {
        let i = block_idx as usize;
        let start = self.offsets[i] as usize;
        let end = self.offsets[i + 1] as usize;
        let frame_bytes = self
            .data
            .get(start..end)
            .ok_or("truncated FLAC frame")?;
        decode_flac_frame(frame_bytes, &self.info, want_frames, out)
    }
}

/// CRC-8 with polynomial 0x07 (x^8 + x^2 + x + 1), used by RFC 9639 frame headers.
pub fn crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in bytes {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// CRC-16 with polynomial 0x8005 (x^16 + x^15 + x^2 + 1), used by RFC 9639 frames.
pub fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in bytes {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Parse a cooked streamed asset (IMA-ADPCM WAV or RFC 9639 FLAC with SEEKTABLE).
/// Returns `Ok(None)` when the bytes are neither streamed format (e.g., plain PCM16 WAV).
pub fn parse_stream(data: &[u8]) -> Result<Option<StreamAsset>> {
    if data.len() >= 4 && &data[..4] == b"fLaC" {
        return parse_flac(data).map(Some);
    }
    parse_adpcm(data)
}

fn parse_adpcm(data: &[u8]) -> Result<Option<StreamAsset>> {
    let word = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    let long = |i: usize| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
    if data.len() < 24
        || &data[..4] != b"RIFF"
        || &data[8..16] != b"WAVEfmt "
        || word(20) != ADPCM_TAG
    {
        return Ok(None);
    }
    if data.len() <= ADPCM_HEADER {
        return Err("truncated streamed audio header".into());
    }
    let (channels, rate) = (u64::from(word(22)), u64::from(long(24)));
    let (frames, size) = (u64::from(long(48)), u64::from(long(56)));
    let info = StreamInfo {
        codec: StreamCodec::ImaAdpcm,
        channels,
        rate,
        frames,
        block_frames: ADPCM_BLOCK,
    };
    if !(long(16) == 20
        && (1..=2).contains(&channels)
        && (8000..=96000).contains(&rate)
        && u64::from(word(32)) == ADPCM_ALIGN * channels
        && word(34) == 4
        && word(36) == 2
        && u64::from(word(38)) == ADPCM_BLOCK
        && &data[40..48] == b"fact\x04\0\0\0"
        && &data[52..56] == b"data")
    {
        return Err("unsupported ADPCM layout: import the original recording with settings.stream".into());
    }
    if !(frames > 0
        && size == info.blocks() * ADPCM_ALIGN * channels
        && data.len() as u64 == ADPCM_HEADER as u64 + size
        && u64::from(long(4)) + 8 == data.len() as u64
        && data.len() as u64 <= MAX_BYTES)
    {
        return Err("streamed audio length does not match its header".into());
    }
    for block in data[ADPCM_HEADER..].chunks_exact((ADPCM_ALIGN * channels) as usize) {
        for channel in 0..channels as usize {
            if block[channel * 4 + 2] > 88 || block[channel * 4 + 3] != 0 {
                return Err("invalid ADPCM block header".into());
            }
        }
    }
    Ok(Some(StreamAsset {
        info,
        data: data.into(),
        offsets: Box::new([]),
    }))
}

fn parse_flac(data: &[u8]) -> Result<StreamAsset> {
    if data.len() as u64 > MAX_BYTES {
        return Err("streamed FLAC audio exceeds 24 MiB".into());
    }
    if data.len() < 42 {
        return Err("truncated streamed FLAC header".into());
    }
    let mut pos = 4usize;
    let mut info: Option<StreamInfo> = None;
    let mut seekpoints: Vec<(u64, u64, u16)> = Vec::new();
    let mut blocks_seen = 0usize;
    loop {
        if pos + 4 > data.len() {
            return Err("truncated FLAC metadata header".into());
        }
        blocks_seen += 1;
        if blocks_seen > 16 {
            return Err("too many FLAC metadata blocks".into());
        }
        let header = data[pos];
        let is_last = (header & 0x80) != 0;
        let kind = header & 0x7F;
        let len = ((data[pos + 1] as usize) << 16)
            | ((data[pos + 2] as usize) << 8)
            | (data[pos + 3] as usize);
        pos += 4;
        if pos + len > data.len() {
            return Err("truncated FLAC metadata block".into());
        }
        let body = &data[pos..pos + len];
        pos += len;
        match kind {
            0 => {
                if info.is_some() || len != 34 {
                    return Err("invalid FLAC STREAMINFO block".into());
                }
                let min_bs = u64::from(u16::from_be_bytes([body[0], body[1]]));
                let max_bs = u64::from(u16::from_be_bytes([body[2], body[3]]));
                let packed = u64::from_be_bytes([
                    body[10], body[11], body[12], body[13], body[14], body[15], body[16], body[17],
                ]);
                let rate = (packed >> 44) & 0xF_FFFF;
                let channels = ((packed >> 41) & 0x7) + 1;
                let bps = ((packed >> 36) & 0x1F) + 1;
                let frames = packed & 0xF_FFFF_FFFF;
                if !(16..=65535).contains(&min_bs)
                    || min_bs != max_bs
                    || max_bs > 8192
                    || !(8000..=96000).contains(&rate)
                    || !(1..=2).contains(&channels)
                    || bps != 16
                    || frames == 0
                    || frames > rate * MAX_SECONDS
                {
                    return Err("unsupported FLAC stream format: use fixed-block 16-bit mono/stereo at 8–96 kHz".into());
                }
                info = Some(StreamInfo {
                    codec: StreamCodec::Flac,
                    channels,
                    rate,
                    frames,
                    block_frames: max_bs,
                });
            }
            3 => {
                if !seekpoints.is_empty() || len % 18 != 0 {
                    return Err("invalid FLAC SEEKTABLE block".into());
                }
                let count = len / 18;
                seekpoints.reserve(count);
                for chunk in body.chunks_exact(18) {
                    let sample = u64::from_be_bytes(chunk[0..8].try_into().unwrap());
                    let offset = u64::from_be_bytes(chunk[8..16].try_into().unwrap());
                    let samples = u16::from_be_bytes([chunk[16], chunk[17]]);
                    seekpoints.push((sample, offset, samples));
                }
            }
            127 => return Err("invalid FLAC metadata block type".into()),
            _ => {}
        }
        if is_last {
            break;
        }
    }
    let info = info.ok_or("missing FLAC STREAMINFO")?;
    let frames_start = pos;
    if frames_start >= data.len() {
        return Err("missing FLAC audio frames".into());
    }
    let blocks = info.blocks() as usize;
    if seekpoints.len() != blocks {
        return Err("FLAC stream requires one seekpoint per block".into());
    }
    let mut offsets = Vec::with_capacity(blocks + 1);
    let mut prev_end = frames_start;
    for (i, &(sample, rel_offset, count)) in seekpoints.iter().enumerate() {
        let expected_sample = i as u64 * info.block_frames;
        let expected_count = info
            .frames
            .saturating_sub(expected_sample)
            .min(info.block_frames);
        let abs = (frames_start as u64)
            .checked_add(rel_offset)
            .ok_or("FLAC seek offset overflow")?;
        if sample != expected_sample
            || u64::from(count) != expected_count
            || abs < prev_end as u64
            || abs >= data.len() as u64
            || (i == 0 && rel_offset != 0)
        {
            return Err("invalid FLAC seektable entry".into());
        }
        offsets.push(abs as u32);
        prev_end = abs as usize + 1;
    }
    offsets.push(data.len() as u32);
    // Validate every frame sync code, header CRC-8 and frame CRC-16 up front.
    for i in 0..blocks {
        let start = offsets[i] as usize;
        let end = offsets[i + 1] as usize;
        let frame = &data[start..end];
        validate_flac_frame_envelope(frame, &info, i as u64)?;
    }
    Ok(StreamAsset {
        info,
        data: data.into(),
        offsets: offsets.into_boxed_slice(),
    })
}

fn read_utf8_number(bytes: &[u8], pos: &mut usize) -> Result<u64> {
    let first = *bytes.get(*pos).ok_or("truncated FLAC frame number")?;
    *pos += 1;
    if first < 0x80 {
        return Ok(u64::from(first));
    }
    let extra = first.leading_ones() as usize;
    if !(2..=7).contains(&extra) {
        return Err("invalid FLAC UTF-8 frame number".into());
    }
    let mask = if extra == 7 { 0 } else { (1u8 << (7 - extra)) - 1 };
    let mut value = u64::from(first & mask);
    for _ in 1..extra {
        let b = *bytes.get(*pos).ok_or("truncated FLAC frame number")?;
        *pos += 1;
        if b & 0xC0 != 0x80 {
            return Err("invalid FLAC UTF-8 continuation byte".into());
        }
        value = (value << 6) | u64::from(b & 0x3F);
    }
    Ok(value)
}

fn validate_flac_frame_envelope(frame: &[u8], info: &StreamInfo, index: u64) -> Result<()> {
    if frame.len() < 8 {
        return Err("truncated FLAC frame".into());
    }
    if frame[0] != 0xFF || frame[1] != 0xF8 {
        return Err("invalid FLAC frame sync".into());
    }
    let bs_code = frame[2] >> 4;
    let sr_code = frame[2] & 0x0F;
    let ch_assign = frame[3] >> 4;
    let ss_code = (frame[3] >> 1) & 0x07;
    if (frame[3] & 1) != 0 || ss_code != 4 {
        return Err("unsupported FLAC frame sample format".into());
    }
    let valid_ch = match info.channels {
        1 => ch_assign == 0,
        2 => matches!(ch_assign, 1 | 8 | 9 | 10),
        _ => false,
    };
    if !valid_ch {
        return Err("invalid FLAC channel assignment".into());
    }
    let mut pos = 4usize;
    let number = read_utf8_number(frame, &mut pos)?;
    if number != index {
        return Err("FLAC frame number mismatch".into());
    }
    match bs_code {
        6 => {
            pos += 1;
        }
        7 => {
            pos += 2;
        }
        1..=5 | 8..=15 => {}
        _ => return Err("invalid FLAC block size code".into()),
    }
    match sr_code {
        12 => pos += 1,
        13 | 14 => pos += 2,
        15 => return Err("invalid FLAC sample rate code".into()),
        _ => {}
    }
    if pos + 3 > frame.len() {
        return Err("truncated FLAC frame header".into());
    }
    if crc8(&frame[..pos]) != frame[pos] {
        return Err("FLAC frame header CRC mismatch".into());
    }
    let stored_crc16 = u16::from_be_bytes([frame[frame.len() - 2], frame[frame.len() - 1]]);
    if crc16(&frame[..frame.len() - 2]) != stored_crc16 {
        return Err("FLAC frame CRC-16 mismatch".into());
    }
    Ok(())
}

struct BitReader<'a> {
    bytes: &'a [u8],
    byte: usize,
    bit: u8,
}
impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, byte: 0, bit: 0 }
    }
    #[inline]
    fn read_bit(&mut self) -> Result<u32> {
        let b = *self.bytes.get(self.byte).ok_or("unexpected end of FLAC bitstream")?;
        let out = u32::from((b >> (7 - self.bit)) & 1);
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.byte += 1;
        }
        Ok(out)
    }
    #[inline]
    fn read_u32(&mut self, mut n: u32) -> Result<u32> {
        let mut out = 0u32;
        while n > 0 {
            let b = *self.bytes.get(self.byte).ok_or("unexpected end of FLAC bitstream")?;
            let avail = u32::from(8 - self.bit);
            let take = n.min(avail);
            let shift = avail - take;
            let mask = ((1u16 << take) - 1) as u8;
            out = (out << take) | u32::from((b >> shift) & mask);
            self.bit += take as u8;
            if self.bit == 8 {
                self.bit = 0;
                self.byte += 1;
            }
            n -= take;
        }
        Ok(out)
    }
    #[inline]
    fn read_signed(&mut self, n: u32) -> Result<i32> {
        if n == 0 {
            return Ok(0);
        }
        let raw = self.read_u32(n)?;
        let shift = 32 - n;
        Ok(((raw << shift) as i32) >> shift)
    }
    #[inline]
    fn read_unary(&mut self) -> Result<u32> {
        let mut zeros = 0u32;
        loop {
            let b = *self.bytes.get(self.byte).ok_or("unexpected end of FLAC bitstream")?;
            let avail = u32::from(8 - self.bit);
            let masked = b & (((1u16 << avail) - 1) as u8);
            if masked != 0 {
                let lead = masked.leading_zeros() - u32::from(self.bit);
                zeros += lead;
                self.bit += (lead + 1) as u8;
                if self.bit == 8 {
                    self.bit = 0;
                    self.byte += 1;
                }
                return Ok(zeros);
            }
            zeros += avail;
            if zeros > 1_048_576 {
                return Err("FLAC unary code overflow".into());
            }
            self.bit = 0;
            self.byte += 1;
        }
    }
}

fn decode_flac_frame(
    frame: &[u8],
    info: &StreamInfo,
    want_frames: usize,
    out: &mut Vec<i16>,
) -> Result<()> {
    let bs_code = frame[2] >> 4;
    let sr_code = frame[2] & 0x0F;
    let ch_assign = frame[3] >> 4;
    let mut pos = 4usize;
    let _ = read_utf8_number(frame, &mut pos)?;
    let block_size = match bs_code {
        1 => 192,
        2..=5 => 576 << (bs_code - 2),
        6 => {
            let v = usize::from(frame[pos]) + 1;
            pos += 1;
            v
        }
        7 => {
            let v = usize::from(u16::from_be_bytes([frame[pos], frame[pos + 1]])) + 1;
            pos += 2;
            v
        }
        8..=15 => 256 << (bs_code - 8),
        _ => return Err("invalid FLAC block size".into()),
    };
    match sr_code {
        12 => pos += 1,
        13 | 14 => pos += 2,
        _ => {}
    }
    // Skip CRC-8 byte.
    pos += 1;
    if block_size != want_frames {
        return Err("FLAC block size mismatch".into());
    }
    let payload = &frame[pos..frame.len() - 2];
    let mut reader = BitReader::new(payload);
    let n = info.channels as usize;
    let mut channels = [Vec::new(), Vec::new()];
    for ch in 0..n {
        let side = (ch_assign == 8 && ch == 1)
            || (ch_assign == 9 && ch == 0)
            || (ch_assign == 10 && ch == 1);
        let bps = if side { 17 } else { 16 };
        channels[ch] = decode_flac_subframe(&mut reader, block_size, bps)?;
    }
    out.clear();
    out.reserve(block_size * n);
    if n == 1 {
        for &s in &channels[0] {
            out.push(s.clamp(-32768, 32767) as i16);
        }
    } else {
        for i in 0..block_size {
            let a = channels[0][i];
            let b = channels[1][i];
            let (l, r) = match ch_assign {
                1 => (a, b),
                8 => (a, a - b),
                9 => (a + b, b),
                10 => {
                    let mid = (a << 1) + (b & 1);
                    ((mid + b) >> 1, (mid - b) >> 1)
                }
                _ => return Err("invalid FLAC channel assignment".into()),
            };
            out.push(l.clamp(-32768, 32767) as i16);
            out.push(r.clamp(-32768, 32767) as i16);
        }
    }
    Ok(())
}

fn decode_flac_subframe(reader: &mut BitReader<'_>, n: usize, mut bps: u32) -> Result<Vec<i32>> {
    let header = reader.read_u32(8)?;
    if (header & 0x80) != 0 {
        return Err("invalid FLAC subframe padding bit".into());
    }
    let kind = (header >> 1) & 0x3F;
    let mut wasted = 0u32;
    if (header & 1) != 0 {
        wasted = reader.read_unary()? + 1;
        if wasted >= bps {
            return Err("invalid FLAC wasted bits".into());
        }
        bps -= wasted;
    }
    let mut out = vec![0i32; n];
    match kind {
        0 => {
            let value = reader.read_signed(bps)?;
            out.fill(value);
        }
        1 => {
            for slot in &mut out {
                *slot = reader.read_signed(bps)?;
            }
        }
        8..=12 => {
            let order = (kind - 8) as usize;
            if order > n {
                return Err("FLAC fixed predictor order exceeds block size".into());
            }
            for slot in &mut out[..order] {
                *slot = reader.read_signed(bps)?;
            }
            decode_flac_residual(reader, &mut out, order)?;
            for i in order..n {
                let r = i64::from(out[i]);
                let pred = match order {
                    0 => 0,
                    1 => i64::from(out[i - 1]),
                    2 => 2 * i64::from(out[i - 1]) - i64::from(out[i - 2]),
                    3 => {
                        3 * i64::from(out[i - 1]) - 3 * i64::from(out[i - 2])
                            + i64::from(out[i - 3])
                    }
                    4 => {
                        4 * i64::from(out[i - 1]) - 6 * i64::from(out[i - 2])
                            + 4 * i64::from(out[i - 3])
                            - i64::from(out[i - 4])
                    }
                    _ => unreachable!(),
                };
                out[i] = (r + pred) as i32;
            }
        }
        32..=63 => {
            let order = (kind - 31) as usize;
            if order > n {
                return Err("FLAC LPC predictor order exceeds block size".into());
            }
            for slot in &mut out[..order] {
                *slot = reader.read_signed(bps)?;
            }
            let prec = reader.read_u32(4)? + 1;
            if prec == 16 {
                return Err("invalid FLAC LPC precision".into());
            }
            let shift = reader.read_signed(5)?;
            if shift < 0 {
                return Err("negative FLAC LPC shift".into());
            }
            let mut coeffs = [0i64; 32];
            for c in &mut coeffs[..order] {
                *c = i64::from(reader.read_signed(prec)?);
            }
            decode_flac_residual(reader, &mut out, order)?;
            for i in order..n {
                let mut sum = 0i64;
                for j in 0..order {
                    sum += coeffs[j] * i64::from(out[i - 1 - j]);
                }
                out[i] = (i64::from(out[i]) + (sum >> shift)) as i32;
            }
        }
        _ => return Err("unsupported FLAC subframe type".into()),
    }
    if wasted > 0 {
        for s in &mut out {
            *s <<= wasted;
        }
    }
    Ok(out)
}

fn decode_flac_residual(reader: &mut BitReader<'_>, out: &mut [i32], order: usize) -> Result<()> {
    let method = reader.read_u32(2)?;
    let (param_bits, escape) = match method {
        0 => (4u32, 15u32),
        1 => (5u32, 31u32),
        _ => return Err("unsupported FLAC residual coding method".into()),
    };
    let po = reader.read_u32(4)?;
    let partitions = 1usize << po;
    let n = out.len();
    if n % partitions != 0 || (n >> po) < order {
        return Err("invalid FLAC residual partition order".into());
    }
    let part_len = n >> po;
    let mut cursor = order;
    for part in 0..partitions {
        let count = if part == 0 {
            part_len - order
        } else {
            part_len
        };
        let param = reader.read_u32(param_bits)?;
        if param == escape {
            let raw_bits = reader.read_u32(5)?;
            for _ in 0..count {
                out[cursor] = reader.read_signed(raw_bits)?;
                cursor += 1;
            }
        } else {
            for _ in 0..count {
                let q = reader.read_unary()?;
                let rem = if param > 0 {
                    reader.read_u32(param)?
                } else {
                    0
                };
                let u = (u64::from(q) << param) | u64::from(rem);
                if u > u64::from(u32::MAX) {
                    return Err("FLAC residual overflow".into());
                }
                let signed = ((u >> 1) as i64) ^ -((u & 1) as i64);
                out[cursor] = signed as i32;
                cursor += 1;
            }
        }
    }
    Ok(())
}
