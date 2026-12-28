//! Immutable PCM shared by voices that name the same project file.
//! Only the host resolves asset IDs. No path appears in a graph.
use super::codec::{self, StreamAsset};
use super::graph::Op;
use super::*;
use std::sync::Arc;

#[derive(Debug)]
enum Backing {
    Pcm16(Box<[u8]>),
    Stream(Arc<StreamAsset>),
}

#[derive(Debug)]
pub(super) struct Pcm {
    pub hz: u32,
    pub channels: u16,
    pub frames: u32,
    pub encoded: usize,
    /// Greatest amplitude. A stream is not read for it.
    peak: f32,
    backing: Backing,
}
impl Pcm {
    pub(super) fn is_stream(&self) -> bool {
        matches!(self.backing, Backing::Stream(_))
    }
    pub(super) fn codec_name(&self) -> &'static str {
        match &self.backing {
            Backing::Pcm16(_) => "pcm16",
            Backing::Stream(asset) => asset.info.codec.as_str(),
        }
    }
    pub(super) fn pcm_bytes(&self) -> usize {
        match &self.backing {
            Backing::Pcm16(data) => data.len(),
            Backing::Stream(asset) => {
                let win = asset.info.frames.min(asset.info.rate * codec::WINDOW);
                (win * asset.info.channels * 2) as usize
            }
        }
    }
    pub(super) fn decode(src: &[u8]) -> Result<Self> {
        if let Some(asset) = codec::parse_stream(src)? {
            let info = asset.info;
            return Ok(Self {
                hz: info.rate as u32,
                channels: info.channels as u16,
                frames: info.frames as u32,
                encoded: src.len(),
                peak: 1.,
                backing: Backing::Stream(Arc::new(asset)),
            });
        }
        if src.len() < 12 || &src[..4] != b"RIFF" || &src[8..12] != b"WAVE"
        {
            return Err("sample needs a PCM16 WAV or cooked stream".into());
        }
        let word = |p| u16::from_le_bytes([src[p], src[p + 1]]);
        let num = |p| u32::from_le_bytes([src[p], src[p + 1], src[p + 2], src[p + 3]]);
        let body = num(4) as usize;
        if !(4..=src.len() - 8).contains(&body) {
            return Err("invalid RIFF length".into());
        }
        let end = body + 8;
        let mut pos = 12;
        let (mut layout, mut samples) = (None, None);
        while pos + 8 <= end {
            let tag = &src[pos..pos + 4];
            let n = num(pos + 4) as usize;
            pos += 8;
            if n > end - pos {
                return Err("invalid sample chunk".into());
            }
            if tag == b"fmt " {
                if layout.is_some() || n < 16 || word(pos) != 1 || word(pos + 14) != 16 {
                    return Err("expected one PCM16 WAV format".into());
                }

                let channels = word(pos + 2);
                let hz = num(pos + 4);
                if !(1..=2).contains(&channels)
                    || word(pos + 12) != 2 * channels
                    || !(8000..=96000).contains(&hz)
                {
                    return Err("sample requires mono/stereo PCM16 at 8–96 kHz".into());
                }
                layout = Some((channels, hz))
            } else if tag == b"data" && samples.replace(&src[pos..pos + n]).is_some() {
                return Err("multiple sample data chunks".into());
            }
            pos += n + (n & 1);
        }
        let (channels, hz) = layout.ok_or("missing sample format")?;
        let data = samples.ok_or("missing sample data")?;
        let stride = 2 * channels as usize;
        if data.is_empty() || !data.len().is_multiple_of(stride) {
            return Err("incomplete PCM frame".into());
        }
        let frames = (data.len() / stride) as u32;
        let peak = data.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap_or(0);
        Ok(Self {
            hz,
            channels,
            frames,
            encoded: src.len(),
            peak: f32::from(peak) * (1. / 32768.),
            backing: Backing::Pcm16(data.into()),
        })
    }
    /// Decode all frames into stereo `Vec2` samples (for bounded IR loading).
    pub(super) fn decode_all(&self, max_frames: usize) -> Result<Vec<Vec2>> {
        let count = (self.frames as usize).min(max_frames);
        let mut out = Vec::with_capacity(count);
        match &self.backing {
            Backing::Pcm16(data) => {
                for frame in 0..count {
                    out.push(read_pcm16(data, self.channels, frame as u32));
                }
            }
            Backing::Stream(asset) => {
                let n = asset.info.channels as usize;
                let mut block_buf = Vec::new();
                let blocks = (count as u64).div_ceil(asset.info.block_frames) as u32;
                for b in 0..blocks {
                    asset.decode_block(b, &mut block_buf)?;
                    for pair in block_buf.chunks_exact(n) {
                        if out.len() >= count {
                            break;
                        }
                        let l = f32::from(pair[0]) * (1. / 32768.);
                        let r = if n == 1 {
                            l
                        } else {
                            f32::from(pair[1]) * (1. / 32768.)
                        };
                        out.push(vec2(l, r));
                    }
                }
            }
        }
        Ok(out)
    }
}

#[inline]
fn read_pcm16(data: &[u8], channels: u16, frame: u32) -> Vec2 {
    let i = 2 * frame as usize * channels as usize;
    let read = |k: usize| f32::from(i16::from_le_bytes([data[k], data[k + 1]])) * (1. / 32768.);
    let left = read(i);
    vec2(
        left,
        if channels == 1 {
            left
        } else {
            read(i + 2)
        },
    )
}

impl Bank {
    fn file_ops(&self) -> impl Iterator<Item = &Op> {
        self.plans
            .values()
            .flat_map(|p| p.spec.nodes.iter().map(|n| &n.op))
    }
    /// All required project WAV identities after DSP library expansion,
    /// including `sample` nodes and imported convolution `ir.file` references.
    pub fn sample_ids(&self) -> Vec<String> {
        let mut ids = BTreeSet::new();
        for op in self.file_ops() {
            match op {
                Op::Sample { file, .. } => {
                    ids.insert(file.as_str());
                }
                Op::Reverb {
                    ir: Some(spec), ..
                } => {
                    if let Some(file) = spec.file() {
                        ids.insert(file);
                    }
                }
                _ => {}
            }
        }
        for z in &self.routing.zones {
            if let Some(file) = z.ir.as_ref().and_then(convolve::IrSpec::file) {
                ids.insert(file);
            }
        }
        ids.into_iter().map(str::to_owned).collect()
    }
    /// Hold sample files to a project's `game.budgets.assets`, before any is
    /// bound. A bank is unconstrained until this is called.
    pub fn limit_samples(&mut self, limits: crate::ResolvedAssetBudgets) -> Result<()> {
        let count = self.sample_ids().len();
        if count > limits.max_audio_files {
            return Err(format!(
                "audio graphs read {count} sample files, limit {} (raise game.budgets.assets.maxAudioFiles)",
                limits.max_audio_files
            ));
        }
        self.limits = limits;
        Ok(())
    }
    /// PCM and streamed files have separate allowances, for each file and
    /// for all of `bound` together.
    fn check_budget(&self, id: &str, pcm: &Pcm, bound: &BTreeMap<&str, (usize, bool)>) -> Result<()> {
        let l = &self.limits;
        let (single, total, fields) = if pcm.is_stream() {
            (l.max_file_bytes, l.max_audio_stream_bytes, ["maxFileBytes", "maxAudioStreamBytes"])
        } else {
            (l.max_audio_file_bytes, l.max_audio_decoded_bytes, ["maxAudioFileBytes", "maxAudioDecodedBytes"])
        };
        let size = pcm.encoded as u64;
        if size > single {
            return Err(format!(
                "sample {id} is {size} bytes, limit {single} (raise game.budgets.assets.{})",
                fields[0]
            ));
        }
        let used = bound.values().filter(|(_, stream)| *stream == pcm.is_stream()).map(|(n, _)| *n as u64).sum::<u64>();
        if used.saturating_add(size) > total {
            return Err(format!(
                "{} sample files total {} bytes with {id}, limit {total} (raise game.budgets.assets.{})",
                if pcm.is_stream() { "streamed" } else { "PCM" },
                used.saturating_add(size),
                fields[1]
            ));
        }
        if !pcm.is_stream() && u64::from(pcm.frames) > u64::from(pcm.hz).saturating_mul(l.max_audio_seconds) {
            return Err(format!(
                "sample {id} exceeds {} seconds (raise game.budgets.assets.maxAudioSeconds)",
                l.max_audio_seconds
            ));
        }
        Ok(())
    }
    pub(super) fn require_zone_irs(&self) -> Result<()> {
        for z in &self.routing.zones {
            if let Some(file) = z.ir.as_ref().and_then(convolve::IrSpec::file)
                && z.compiled.get().is_none()
            {
                return Err(format!(
                    "missing impulse response binding for zone {} ({file})",
                    z.id
                ));
            }
        }
        Ok(())
    }
    /// Each file is bound once, before a referencing voice can start. The
    /// Stream already created by the player sees the same Arc<Plan>.
    pub fn bind_sample(&mut self, id: &str, data: &[u8]) -> Result<()> {
        let mut files = BTreeMap::new();
        let mut pending_samples = Vec::new();
        let mut pending_node_irs = Vec::new();
        let mut pending_zone_irs = Vec::new();
        for op in self.file_ops() {
            match op {
                Op::Sample {
                    file,
                    clip,
                    start,
                    end,
                    ..
                } => {
                    if let Some(pcm) = clip.get() {
                        if file == id {
                            return Err(format!("sample {id} is already bound"));
                        }
                        files.insert(file.as_str(), (pcm.encoded, pcm.is_stream()));
                    } else if file == id {
                        pending_samples.push((clip, *start, *end));
                    }
                }
                Op::Reverb {
                    ir: Some(spec),
                    compiled,
                    ..
                } => {
                    if let Some(file) = spec.file() {
                        if let Some(ir) = compiled.get() {
                            if file == id {
                                return Err(format!("sample {id} is already bound"));
                            }
                            if let Some(meta) = ir.source {
                                files.insert(file, (meta.encoded, meta.is_stream));
                            }
                        } else if file == id {
                            pending_node_irs.push((spec, compiled));
                        }
                    }
                }
                _ => {}
            }
        }
        for z in &self.routing.zones {
            if let Some(spec) = &z.ir
                && let Some(file) = spec.file()
            {
                if let Some(ir) = z.compiled.get() {
                    if file == id {
                        return Err(format!("sample {id} is already bound"));
                    }
                    if let Some(meta) = ir.source {
                        files.insert(file, (meta.encoded, meta.is_stream));
                    }
                } else if file == id {
                    pending_zone_irs.push((spec, z.compiled.as_ref()));
                }
            }
        }
        if pending_samples.is_empty() && pending_node_irs.is_empty() && pending_zone_irs.is_empty() {
            return Err(format!("unreferenced sample {id}"));
        }
        let pcm = Arc::new(Pcm::decode(data).map_err(|e| format!("sample {id}: {e}"))?);
        self.check_budget(id, &pcm, &files)?;
        for &(_, start, end) in &pending_samples {
            let end = end.unwrap_or(pcm.frames);
            if start >= end || end > pcm.frames {
                return Err(format!(
                    "sample {id} interval [{start}, {end}) exceeds {} source frames",
                    pcm.frames
                ));
            }
        }
        // Compile all IR targets before committing any slots so errors leave state intact.
        let mut compiled_nodes = Vec::with_capacity(pending_node_irs.len());
        for (spec, slot) in pending_node_irs {
            let ir = spec
                .compile_from_pcm(&pcm)
                .map_err(|e| format!("sample {id}: {e}"))?;
            compiled_nodes.push((slot, ir));
        }
        let mut compiled_zones = Vec::with_capacity(pending_zone_irs.len());
        for (spec, slot) in pending_zone_irs {
            let ir = spec
                .compile_from_pcm(&pcm)
                .map_err(|e| format!("sample {id}: {e}"))?;
            compiled_zones.push((slot, ir));
        }
        for (slot, _, _) in pending_samples {
            slot.set(pcm.clone())
                .map_err(|_| format!("sample {id} was already bound"))?
        }
        for (slot, ir) in compiled_nodes {
            slot.set(ir)
                .map_err(|_| format!("sample {id} was already bound"))?
        }
        for (slot, ir) in compiled_zones {
            slot.set(ir)
                .map_err(|_| format!("sample {id} was already bound"))?
        }
        Ok(())
    }
    pub(super) fn sample_summary(&self) -> Option<Value> {
        fn record_ir(
            files: &mut BTreeMap<String, Value>,
            ready: &mut bool,
            bytes: &mut usize,
            file: &str,
            compiled: &std::sync::OnceLock<Arc<convolve::PartitionedIr>>,
        ) {
            if files.contains_key(file) {
                return;
            }
            let v = if let Some(ir) = compiled.get()
                && let Some(m) = ir.source
            {
                *bytes += m.encoded;
                let mut entry = json!({"frames":m.frames,"channels":m.channels,"sourceRate":m.hz,
                    "bytes":m.encoded,"pcmBytes":m.pcm_bytes,"irFrames":ir.len_frames()});
                if m.is_stream {
                    entry["stream"] = json!(true);
                    entry["codec"] = json!(m.codec);
                }
                entry
            } else {
                *ready = false;
                Value::Null
            };
            files.insert(file.to_string(), v);
        }
        let mut files = BTreeMap::new();
        let mut ready = true;
        let mut bytes = 0;
        for op in self.file_ops() {
            match op {
                Op::Sample { file, clip, .. } => {
                    if files.contains_key(file.as_str()) {
                        continue;
                    }
                    let v = if let Some(p) = clip.get() {
                        bytes += p.encoded;
                        let mut entry = json!({"frames":p.frames,"channels":p.channels,"sourceRate":p.hz,
                            "bytes":p.encoded,"pcmBytes":p.pcm_bytes()});
                        if p.is_stream() {
                            entry["stream"] = json!(true);
                            entry["codec"] = json!(p.codec_name());
                        }
                        entry
                    } else {
                        ready = false;
                        Value::Null
                    };
                    files.insert(file.clone(), v);
                }
                Op::Reverb {
                    ir: Some(spec),
                    compiled,
                    ..
                } => {
                    if let Some(file) = spec.file() {
                        record_ir(&mut files, &mut ready, &mut bytes, file, compiled);
                    }
                }
                _ => {}
            }
        }
        for z in &self.routing.zones {
            if let Some(file) = z.ir.as_ref().and_then(convolve::IrSpec::file) {
                record_ir(&mut files, &mut ready, &mut bytes, file, &z.compiled);
            }
        }
        (!files.is_empty()).then(|| {
            let l = &self.limits;
            json!({"ready":ready,"files":files,"bytes":bytes,
            "limits":{"bytes":l.max_audio_decoded_bytes,"fileBytes":l.max_audio_file_bytes,
                "streamBytes":l.max_audio_stream_bytes,"streamFileBytes":l.max_file_bytes,
                "files":l.max_audio_files,"seconds":l.max_audio_seconds,"streamSeconds":codec::MAX_SECONDS}})
        })
    }
}

#[derive(Clone)]
struct BlockSlot {
    block: u32,
    samples: Vec<i16>,
}

// Fixed-point cursor with 48,000 × 2²⁰ units per source frame. Integer
// source rates at unity wrap exactly. Recompute the increment from the
// parameter lane each output frame without relaunching or rounding the voice.
const ONE: u64 = (RATE as u64) << 20;
#[derive(Clone)]
pub(super) struct Head {
    pcm: Arc<Pcm>,
    start: u32,
    size: u32,
    span: u64,
    position: u64,
    looping: bool,
    wraps: u64,
    /// Two-slot decoded block cache for windowed streamed sample readers.
    /// Avoids thrashing across block boundaries during 4-point interpolation.
    cache: Option<[BlockSlot; 2]>,
    next_slot: usize,
}
impl Head {
    pub fn new(pcm: Arc<Pcm>, start: u32, end: Option<u32>, looping: bool) -> Self {
        let size = end.unwrap_or(pcm.frames) - start;
        let cache = pcm.is_stream().then(|| {
            [
                BlockSlot {
                    block: u32::MAX,
                    samples: Vec::new(),
                },
                BlockSlot {
                    block: u32::MAX,
                    samples: Vec::new(),
                },
            ]
        });
        Self {
            pcm,
            start,
            size,
            span: u64::from(size) * ONE,
            position: 0,
            looping,
            wraps: 0,
            cache,
            next_slot: 0,
        }
    }
    #[inline]
    fn read(&mut self, i: i32) -> Vec2 {
        let n = self.size as i32;
        let index = if (0..n).contains(&i) {
            i
        } else if self.looping {
            i.rem_euclid(n)
        } else {
            i.clamp(0, n - 1)
        };
        let frame = self.start + index as u32;
        match &self.pcm.backing {
            Backing::Pcm16(data) => read_pcm16(data, self.pcm.channels, frame),
            Backing::Stream(asset) => {
                let block = (u64::from(frame) / asset.info.block_frames) as u32;
                let within = (u64::from(frame) % asset.info.block_frames) as usize;
                let ch = asset.info.channels as usize;
                let slots = self.cache.as_mut().expect("stream head cache");
                let slot = if slots[0].block == block {
                    0
                } else if slots[1].block == block {
                    1
                } else {
                    let target = self.next_slot;
                    self.next_slot ^= 1;
                    if asset.decode_block(block, &mut slots[target].samples).is_ok() {
                        slots[target].block = block;
                    } else {
                        slots[target].block = u32::MAX;
                        return Vec2::ZERO;
                    }
                    target
                };
                let samples = &slots[slot].samples;
                let base = within * ch;
                let left = f32::from(samples[base]) * (1. / 32768.);
                vec2(
                    left,
                    if ch == 1 {
                        left
                    } else {
                        f32::from(samples[base + 1]) * (1. / 32768.)
                    },
                )
            }
        }
    }
    pub fn next(&mut self, rate: f32, pitch: f32) -> Vec2 {
        if self.position >= self.span {
            return Vec2::ZERO;
        }
        let i = (self.position / ONE) as i32;
        let part = self.position % ONE;
        let a = self.read(i);
        let out = if part == 0 {
            a
        } else {
            // Four-point cubic at the sub-sample position. Lookaround
            // wraps inside the crop and cannot read a trimmed neighbor.
            let t = part as f32 / (ONE as f32);
            let (p, b, c) = (self.read(i - 1), self.read(i + 1), self.read(i + 2));
            let h = (b - p) * 0.5;
            let k = (c - a) * 0.5;
            a + t * (h + t * ((b - a) * 3. - h * 2. - k + t * ((a - b) * 2. + h + k)))
        };

        self.skip(1, rate, pitch);
        out
    }
    /// Advance `n` output frames at a constant rate.
    #[inline]
    pub fn skip(&mut self, n: u32, rate: f32, pitch: f32) {
        self.go(u128::from(self.step(rate, pitch)) * u128::from(n))
    }
    #[inline]
    pub fn go(&mut self, way: u128) {
        let (to, span) = (u128::from(self.position) + way, u128::from(self.span));
        self.position = if to < span {
            to as u64
        } else if self.looping {
            self.wraps += (to / span) as u64;
            (to % span) as u64
        } else {
            self.span
        };
    }
    /// Greatest amplitude from here on.
    pub fn loudest(&self) -> f32 {
        if self.position >= self.span { 0. } else { self.pcm.peak }
    }
    /// Go back `n` output frames at a constant rate. A reader that has come to
    /// its end stays there.
    pub fn back(&mut self, n: u32, rate: f32, pitch: f32) {
        if self.position >= self.span {
            return;
        }
        let way = i128::from(self.step(rate, pitch)) * i128::from(n);
        let to = i128::from(self.position) - way;
        self.position = if self.looping { to.rem_euclid(i128::from(self.span)) } else { to.max(0) } as u64;
    }
    pub fn clock(&self) -> (u64, u64) {
        (self.position, self.wraps)
    }
    pub fn set_clock(&mut self, clock: (u64, u64)) {
        (self.position, self.wraps) = clock
    }
    pub fn step(&self, rate: f32, pitch: f32) -> u64 {
        (f64::from(rate) * f64::from(pitch) * f64::from(self.pcm.hz) * 1048576.).round() as u64
    }
    pub fn describe(&self) -> Value {
        json!({"sourceRate":self.pcm.hz,"start":self.start,"end":self.start+self.size,
            "frame":self.start as u64+self.position/ONE,"fraction":(self.position%ONE)as f64/ONE as f64,
            "loop":self.looping,"wraps":self.wraps,"finished":self.position>=self.span})
    }
}

impl super::graph::Plan {
    pub(super) fn require_samples(&self) -> Result<()> {
        for node in &self.spec.nodes {
            match &node.op {
                Op::Sample { file, clip, .. } => {
                    if clip.get().is_none() {
                        return Err(format!("missing PCM binding for sample {file}"));
                    }
                }
                Op::Reverb {
                    ir: Some(spec),
                    compiled,
                    ..
                } => {
                    if let Some(file) = spec.file()
                        && compiled.get().is_none()
                    {
                        return Err(format!("missing impulse response binding for {file}"));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pcm(rate: u32, ch: u16, values: &[i16]) -> Vec<u8> {
        let n = (values.len() * 2) as u32;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + n).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(ch.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * 2 * u32::from(ch)).to_le_bytes());
        bytes.extend((ch * 2).to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(n.to_le_bytes());
        for x in values {
            bytes.extend(x.to_le_bytes())
        }
        bytes
    }
    #[test]
    fn cropped_stereo_finite_and_loop_share_one_clip() {
        let mut bank = Bank::compile(&json!({"graphs":{
        "one":{"duration":0.01,"gain":1,"fade":0,"nodes":[
            {"id":"read","type":"sample","file":"raw","start":1,"end":3}
        ]},
        "repeat":{"continuous":true,"gain":1,"fade":0,"nodes":[
            {"id":"read","type":"sample","file":"raw","start":1,"end":3,"loop":true}
        ]}}}))
        .unwrap();
        let mut stream = Stream::new(&bank);
        let event = [StreamEvent {
            cue: Some("repeat".into()),
            ..Default::default()
        }];
        assert!(bank.clip("one").is_err());
        assert!(stream.schedule(&event).is_err());
        assert_eq!(bank.sample_ids(), vec!["raw".to_string()]);
        assert!(!bank.inspect()["samples"]["ready"].as_bool().unwrap());

        assert!(bank
            .bind_sample("raw", &pcm(48000, 2, &[0, 1, 2, 3]))
            .is_err());
        let wav = pcm(
            48000,
            2,
            &[777, 444, 16384, -16384, -8192, 8192, -777, -444],
        );
        assert!(bank.bind_sample("other", &wav).is_err());
        bank.bind_sample("raw", &wav).unwrap();
        assert!(bank.bind_sample("raw", &wav).is_err());
        assert_eq!(bank.inspect()["samples"]["bytes"], wav.len());
        let clip = bank.clip("one").unwrap();
        let pair = [0.5, -0.5, -0.25, 0.25];
        assert_eq!(clip.interleaved()[..4], pair);
        assert!(clip.interleaved()[4..].iter().all(|n| *n == 0.));
        stream.schedule(&event).unwrap();
        assert_eq!(stream.render(6, false).unwrap(), pair.repeat(3));
        let state = stream.report();
        let head = &state["active"][0]["readers"]["read"];
        assert_eq!(head["frame"], 1);
        assert_eq!(head["wraps"], 3);
    }

    #[test]
    fn exact_native_boundaries_with_fractional_resampling() {
        for (hz, m) in [(8000, 8), (44100, 441), (48000, 48), (96000, 96)] {
            let src = Arc::new(Pcm::decode(&pcm(hz, 1, &vec![16384; m])).unwrap());
            let mut head = Head::new(src, 0, None, true);
            for _ in 0..4800 {
                assert_eq!(head.next(1., 1.), Vec2::splat(0.5));
            }
            assert_eq!(head.position, 0);
            assert_eq!(head.wraps, if hz == 44100 { 10 } else { 100 });
        }
    }

    #[test]
    fn malformed_pcm_and_intervals_rejected() {
        let wav = pcm(48000, 1, &[1200; 32]);
        for end in 0..wav.len() {
            assert!(Pcm::decode(&wav[..end]).is_err())
        }
        for x in [
            json!({"file":"../bad"}),
            json!({"file":"x","rate":0}),
            json!({"file":"x","start":3,"end":3}),
            json!({"file":"x","loop":2}),
        ] {
            let mut node = x;
            node["id"] = json!("read");
            node["type"] = json!("sample");
            assert!(
                Bank::compile(&json!({"graphs":{"r":{"continuous":true,"nodes":[node]}}})).is_err()
            );
        }
    }

    #[test]
    fn er193_large_64bit_and_explicit_zero_sample_budgets() {
        let one_tib: u64 = 1_099_511_627_776; // 1 << 40 (wraps to 0 on 32-bit `as usize`)
        let four_gib: u64 = 1_u64 << 32;
        let wav_a = pcm(48000, 2, &[1024; 96]);
        let wav_b = pcm(48000, 2, &[-1024; 96]);
        let cfg = json!({
            "graphs": {
                "a": {"continuous": true, "nodes": [{"id": "s", "type": "sample", "file": "fa", "loop": true}]},
                "b": {"duration": 0.01, "nodes": [{"id": "s", "type": "sample", "file": "fb"}]}
            }
        });

        // Large 64-bit budgets (4 GiB, 4 GiB + 1, 1 TiB, u64::MAX) must all admit both graph sources.
        for cap in [four_gib, four_gib + 1, one_tib, u64::MAX] {
            let mut bank = Bank::compile(&cfg).unwrap();
            let mut limits = crate::ResolvedAssetBudgets::default();
            limits.max_audio_files = 4;
            limits.max_file_bytes = cap;
            limits.max_audio_stream_bytes = cap;
            limits.max_audio_file_bytes = cap;
            limits.max_audio_decoded_bytes = cap;
            limits.max_audio_seconds = 60;
            bank.limit_samples(limits).unwrap();
            bank.bind_sample("fa", &wav_a).unwrap();
            bank.bind_sample("fb", &wav_b).unwrap();
            assert!(bank.inspect()["samples"]["ready"].as_bool().unwrap());
        }

        // Explicit zero file/decoded/seconds/count limits must strictly reject.
        {
            let mut bank = Bank::compile(&cfg).unwrap();
            let mut limits = crate::ResolvedAssetBudgets::default();
            limits.max_audio_files = 0;
            assert!(bank.limit_samples(limits).is_err());
        }
        for zero_field in ["file", "decoded", "seconds"] {
            let mut bank = Bank::compile(&cfg).unwrap();
            let mut limits = crate::ResolvedAssetBudgets::default();
            limits.max_audio_files = 4;
            limits.max_audio_file_bytes = if zero_field == "file" { 0 } else { one_tib };
            limits.max_audio_decoded_bytes = if zero_field == "decoded" { 0 } else { one_tib };
            limits.max_audio_seconds = if zero_field == "seconds" { 0 } else { 60 };
            bank.limit_samples(limits).unwrap();
            assert!(
                bank.bind_sample("fa", &wav_a).is_err(),
                "explicit zero {zero_field} limit must reject sample"
            );
        }

        // Combined cap across two sources rejects the second source when cumulative bytes exceed total.
        {
            let mut bank = Bank::compile(&cfg).unwrap();
            let mut limits = crate::ResolvedAssetBudgets::default();
            limits.max_audio_files = 4;
            limits.max_audio_file_bytes = wav_a.len() as u64;
            limits.max_audio_decoded_bytes = (wav_a.len() + wav_b.len() - 1) as u64;
            limits.max_audio_seconds = 60;
            bank.limit_samples(limits).unwrap();
            bank.bind_sample("fa", &wav_a).unwrap();
            assert!(bank.bind_sample("fb", &wav_b).is_err());
        }
    }
}
