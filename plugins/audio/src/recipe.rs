//! Versioned, self-contained edit language. File IDs and operation IDs share
//! a namespace. A recipe can retain unused branches for undos and rebakes.
use crate::{
    MAX_FRAMES, MAX_LIVE, MAX_WORK, RATE,
    sound::{Loop, Marker, Marks},
    valid_cook_id, wav,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use world::Result;

pub const MAX_STEPS: usize = 1024;
pub const MAX_OP_INPUTS: usize = 256;

fn yes() -> bool {
    true
}
fn off(value: &bool) -> bool {
    !value
}
fn one() -> usize {
    1
}
fn rate() -> usize {
    RATE
}
fn stereo() -> String {
    "stereo".into()
}
fn q() -> f32 {
    std::f32::consts::FRAC_1_SQRT_2
}
fn target() -> f32 {
    -1.
}
fn attack() -> f32 {
    8.
}
fn release() -> f32 {
    120.
}
fn knee() -> f32 {
    6.
}
fn wet() -> f32 {
    0.3
}
fn damping() -> f32 {
    0.4
}
fn full() -> f32 {
    1.
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    #[default]
    Imported,
    Recorded,
    Generated,
    Capture,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Source {
    pub sha256: String,
    pub origin: Origin,
    /// The only range expressed in the source file's native sample clock.
    pub range: Option<Selection>,
    pub layout: Option<String>,
    pub sample_rate: Option<usize>,
    pub channels: Option<usize>,
    pub bits: Option<usize>,
    pub frames: Option<usize>,
    pub encoding: Option<String>,
    pub edit_frames: Option<usize>,
    pub markers: Vec<Marker>,
    pub loops: Vec<Loop>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Args {
    #[serde(default = "one")]
    pub version: usize,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_hash: Option<String>,
    #[serde(default = "rate")]
    pub sample_rate: usize,
    #[serde(default = "stereo")]
    pub layout: String,
    #[serde(default)]
    pub sources: BTreeMap<String, Source>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<String>,
    #[serde(default = "yes")]
    pub images: bool,
    #[serde(default = "yes")]
    pub reference_audio: bool,
    #[serde(default, skip_serializing_if = "off")]
    pub scan_clicks: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Curve {
    Linear,
    #[default]
    Smooth,
    EqualPower,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Filter {
    Lowpass,
    Highpass,
    Bandpass,
    Notch,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EqKind {
    #[default]
    Peak,
    LowShelf,
    HighShelf,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Layer {
    pub input: String,
    #[serde(default)]
    pub at: usize,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub pan: f32,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Step {
    pub id: String,
    #[serde(flatten)]
    pub op: Op,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Op {
    Synth {
        frames: usize,
        #[serde(default)]
        seed: u32,
        voices: Vec<crate::synth::Voice>,
    },
    Trim {
        input: String,
        start: usize,
        end: usize,
    },
    Split {
        input: String,
        at: usize,
        right: String,
    },
    Splice {
        input: String,
        start: usize,
        end: usize,
        #[serde(default)]
        insert: Option<String>,
    },
    Concat {
        inputs: Vec<String>,
    },
    Crossfade {
        left: String,
        right: String,
        frames: usize,
        #[serde(default)]
        curve: Curve,
    },
    Fade {
        input: String,
        #[serde(default)]
        fade_in: usize,
        #[serde(default)]
        fade_out: usize,
        #[serde(default)]
        curve: Curve,
    },
    Reverse {
        input: String,
    },
    RepairClicks {
        input: String,
        regions: Vec<crate::clicks::Region>,
    },
    Gain {
        input: String,
        db: f32,
    },
    Normalize {
        input: String,
        #[serde(default = "target")]
        target_dbfs: f32,
    },
    Pitch {
        input: String,
        semitones: f32,
    },
    Stretch {
        input: String,
        factor: f64,
    },
    Filter {
        input: String,
        kind: Filter,
        hz: f32,
        #[serde(default = "q")]
        q: f32,
    },
    Eq {
        input: String,
        #[serde(default)]
        kind: EqKind,
        hz: f32,
        #[serde(default = "q")]
        q: f32,
        db: f32,
    },
    Compress {
        input: String,
        threshold_db: f32,
        ratio: f32,
        #[serde(default = "attack")]
        attack_ms: f32,
        #[serde(default = "release")]
        release_ms: f32,
        #[serde(default = "knee")]
        knee_db: f32,
        #[serde(default)]
        makeup_db: f32,
    },
    Distort {
        input: String,
        drive_db: f32,
        #[serde(default = "full")]
        mix: f32,
    },
    Delay {
        input: String,
        delay_ms: f32,
        #[serde(default)]
        feedback: f32,
        #[serde(default = "wet")]
        mix: f32,
        #[serde(default)]
        tail_frames: usize,
        #[serde(default)]
        ping_pong: bool,
    },
    Reverb {
        input: String,
        decay_seconds: f32,
        #[serde(default = "damping")]
        damping: f32,
        #[serde(default)]
        predelay_ms: f32,
        #[serde(default = "wet")]
        mix: f32,
        #[serde(default)]
        tail_frames: usize,
    },
    Layer {
        layers: Vec<Layer>,
        #[serde(default)]
        frames: Option<usize>,
    },
    Markers {
        input: String,
        #[serde(default)]
        markers: Vec<Marker>,
        #[serde(default)]
        loops: Vec<Loop>,
        #[serde(default)]
        replace: bool,
    },
    Loop {
        input: String,
        crossfade: usize,
        #[serde(default)]
        start: usize,
        #[serde(default)]
        end: Option<usize>,
        #[serde(default)]
        curve: Curve,
    },
}

impl Op {
    pub fn inputs(&self) -> Vec<&str> {
        use Op::*;
        match self {
            Synth { .. } => vec![],
            Concat { inputs } => inputs.iter().map(String::as_str).collect(),
            Layer { layers, .. } => layers.iter().map(|l| l.input.as_str()).collect(),
            Crossfade { left, right, .. } => vec![left, right],
            Splice { input, insert, .. } => std::iter::once(input.as_str())
                .chain(insert.as_deref())
                .collect(),
            Trim { input, .. }
            | Split { input, .. }
            | Fade { input, .. }
            | Reverse { input }
            | RepairClicks { input, .. }
            | Gain { input, .. }
            | Normalize { input, .. }
            | Pitch { input, .. }
            | Stretch { input, .. }
            | Filter { input, .. }
            | Eq { input, .. }
            | Compress { input, .. }
            | Distort { input, .. }
            | Delay { input, .. }
            | Reverb { input, .. }
            | Markers { input, .. }
            | Loop { input, .. } => vec![input],
        }
    }

    pub fn second(&self) -> Option<&str> {
        if let Self::Split { right, .. } = self {
            Some(right)
        } else {
            None
        }
    }
}

pub struct Plan {
    pub order: Vec<usize>,
    pub frames: BTreeMap<String, usize>,
    pub uses: BTreeMap<String, usize>,
    pub output: String,
    pub compare: Option<String>,
    pub work: u64,
    pub peak_frames: usize,
}

fn check(valid: bool, why: &str) -> Result<()> {
    if valid { Ok(()) } else { Err(why.to_owned()) }
}

pub fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn range(value: f32, lo: f32, hi: f32, id: &str) -> Result<()> {
    if (lo..=hi).contains(&value) {
        Ok(())
    } else {
        Err(format!("{id} must be within {lo}..{hi}"))
    }
}

fn budget(n: usize) -> Result<usize> {
    check(
        (1..=MAX_FRAMES).contains(&n),
        "clip frame budget exceeded or empty edit",
    )?;
    Ok(n)
}

fn area(start: usize, end: usize, n: usize) -> Result<()> {
    check(start < end && end <= n, "invalid half-open source range")
}

fn count(n: usize) -> Result<()> {
    check(
        (1..=MAX_OP_INPUTS).contains(&n),
        "each operation needs 1 to 256 inputs",
    )
}

struct Shape {
    frames: usize,
    other: usize,
    scratch: usize,
    work: u64,
}

impl Op {
    /// All dependencies have been resolved and bounded before checking this
    /// operation. No edit is executed until the entire recipe passes.
    fn shape(&self, lens: &BTreeMap<String, usize>) -> Result<Shape> {
        use Op::*;
        if let Synth { frames, voices, .. } = self {
            budget(*frames)?;
            let active = crate::synth::validate(*frames, voices)?;
            return Ok(Shape {
                frames: *frames,
                other: 0,
                work: (active as u64)
                    .saturating_mul(8)
                    .saturating_add(*frames as u64),
                scratch: 4097,
            });
        }
        let ids = self.inputs();
        count(ids.len())?;
        let n = lens[ids[0]];
        let mut other = 0;
        let mut scratch = 0;
        let mut weight: u64 = 1;
        let mut more = 0;
        let frames = match self {
            Synth { .. } => unreachable!(),
            Trim { start, end, .. } => {
                area(*start, *end, n)?;
                end - start
            }
            Split { at, .. } => {
                check(*at > 0 && *at < n, "invalid split point")?;
                other = n - at;
                *at
            }
            Splice {
                start, end, insert, ..
            } => {
                check(
                    *start <= *end && *end <= n && (start < end || insert.is_some()),
                    "invalid splice range",
                )?;
                (n - (end - start)).saturating_add(insert.as_ref().map_or(0, |id| lens[id]))
            }
            Concat { inputs } => inputs
                .iter()
                .fold(0usize, |acc, key| acc.saturating_add(lens[key])),
            Crossfade { right, frames, .. } => {
                let r = lens[right];
                check(
                    *frames >= 2 && *frames <= n.min(r),
                    "crossfade outside source lengths",
                )?;
                n + r - frames
            }
            Fade {
                fade_in, fade_out, ..
            } => {
                check(
                    *fade_in <= n
                        && *fade_out <= n
                        && *fade_in != 1
                        && *fade_out != 1
                        && fade_in + fade_out > 0,
                    "each fade must be 0 or 2..length frames and at least one is required",
                )?;
                n
            }
            Reverse { .. } => n,
            RepairClicks { regions, .. } => {
                more = crate::clicks::validate(regions, n)?;
                scratch = 1024;
                n
            }
            Gain { db, .. } => {
                range(*db, -120., 48., "db")?;
                n
            }
            Normalize { target_dbfs, .. } => {
                range(*target_dbfs, -96., 0., "targetDbfs")?;
                n
            }
            Pitch { semitones, .. } => {
                range(*semitones, -24., 24., "semitones")?;
                check(
                    n >= 256 || *semitones == 0.,
                    "pitch requires at least 256 frames",
                )?;
                weight = 28;
                scratch = n;
                n
            }
            Stretch { factor, .. } => {
                check(
                    (0.25..=4.).contains(factor),
                    "factor must be within 0.25..4",
                )?;
                check(
                    n >= 256 || *factor == 1.0,
                    "stretch requires at least 256 frames",
                )?;
                let out = budget((n as f64 * factor).round() as usize)?;
                weight = 15;
                scratch = n.max(out);
                out
            }
            Filter { hz, q, .. } | Eq { hz, q, .. } => {
                range(*hz, 10., 23400., "hz")?;
                range(*q, 0.1, 24., "q")?;
                if let Eq { db, .. } = self {
                    range(*db, -36., 36., "db")?;
                }
                weight = 3;
                n
            }
            Compress {
                threshold_db,
                ratio,
                attack_ms,
                release_ms,
                knee_db,
                makeup_db,
                ..
            } => {
                range(*threshold_db, -96., 0., "thresholdDb")?;
                range(*ratio, 1., 100., "ratio")?;
                range(*attack_ms, 0., 2000., "attackMs")?;
                range(*release_ms, 0.1, 10000., "releaseMs")?;
                range(*knee_db, 0., 48., "kneeDb")?;
                range(*makeup_db, -36., 36., "makeupDb")?;
                weight = 6;
                n
            }
            Distort { drive_db, mix, .. } => {
                range(*drive_db, -12., 60., "driveDb")?;
                range(*mix, 0., 1., "mix")?;
                weight = 4;
                n
            }
            Delay {
                delay_ms,
                feedback,
                mix,
                tail_frames,
                ..
            } => {
                range(*delay_ms, 0.1, 5000., "delayMs")?;
                range(*feedback, -0.98, 0.98, "feedback")?;
                range(*mix, 0., 1., "mix")?;
                check(*tail_frames <= MAX_FRAMES, "delay tail too long")?;
                weight = 3;
                scratch = (*delay_ms * 48.) as usize + 3;
                n.saturating_add(*tail_frames)
            }
            Reverb {
                decay_seconds,
                damping,
                predelay_ms,
                mix,
                tail_frames,
                ..
            } => {
                range(*decay_seconds, 0.1, 20., "decaySeconds")?;
                range(*damping, 0., 0.98, "damping")?;
                range(*predelay_ms, 0., 500., "predelayMs")?;
                range(*mix, 0., 1., "mix")?;
                check(*tail_frames <= MAX_FRAMES, "reverb tail too long")?;
                weight = 12;
                scratch = RATE;
                n.saturating_add(*tail_frames)
            }
            Layer { layers, frames } => {
                let mut min = 0usize;
                for l in layers {
                    range(l.gain_db, -120., 48., "gainDb")?;
                    range(l.pan, -1., 1., "pan")?;
                    check(l.at <= MAX_FRAMES, "layer offset too large")?;
                    min = min.max(l.at.saturating_add(lens[&l.input]));
                    more = more.saturating_add(lens[&l.input]);
                }
                let out = frames.unwrap_or(min);
                check(out >= min, "layer exceeds requested frame count")?;
                out
            }
            Markers { markers, loops, .. } => {
                Marks {
                    markers: markers.clone(),
                    loops: loops.clone(),
                }
                .validate(n)?;
                n
            }
            Loop {
                start,
                end,
                crossfade,
                ..
            } => {
                let end = end.unwrap_or(n);
                area(*start, end, n)?;
                check(
                    *crossfade >= 2 && *crossfade <= (end - start) / 2,
                    "loop needs 2..half the range crossfade frames",
                )?;
                end - start - crossfade
            }
        };
        budget(frames)?;
        let work = weight.saturating_mul(
            (frames as u64)
                .saturating_add(other as u64)
                .saturating_add(more as u64),
        );
        Ok(Shape {
            frames,
            other,
            work,
            scratch,
        })
    }
}

fn pin<T: PartialEq>(field: &mut Option<T>, value: T, name: &str) -> Result<()> {
    if field.as_ref().is_some_and(|v| *v != value) {
        return Err(format!("source {name} does not match WAV header"));
    }
    *field = Some(value);
    Ok(())
}

impl Source {
    pub fn bind(&mut self, hash: &str, reader: &mut wav::Input<'_>) -> Result<()> {
        check(
            self.sha256.is_empty() || self.sha256 == hash,
            "source SHA-256 mismatch",
        )?;
        self.sha256 = hash.to_owned();
        if let Some(value) = &self.provenance {
            check(
                serde_json::to_vec(value).map_err(|e| e.to_string())?.len() <= 8192,
                "source provenance exceeds 8 KiB",
            )?;
        }
        pin(&mut self.sample_rate, reader.rate, "sampleRate")?;
        pin(&mut self.channels, reader.channels, "channels")?;
        pin(&mut self.bits, reader.bits, "bits")?;
        pin(&mut self.frames, reader.total_frames, "frames")?;
        pin(
            &mut self.layout,
            if reader.channels == 1 {
                "mono".into()
            } else {
                "stereo".into()
            },
            "layout",
        )?;
        self.range = Some(self.range.unwrap_or(Selection {
            start: 0,
            end: reader.total_frames,
        }));
        pin(
            &mut self.encoding,
            if reader.float {
                "float".into()
            } else {
                "pcm".into()
            },
            "encoding",
        )?;
        pin(&mut self.edit_frames, reader.frames, "editFrames")?;
        let mut extra = Marks {
            markers: self.markers.clone(),
            loops: self.loops.clone(),
        };
        extra.validate(reader.frames)?;
        reader.marks.extend(&extra, 0)?;
        reader.marks.validate(reader.frames)
    }
}

impl Args {
    pub fn plan(
        &mut self,
        inputs: &BTreeMap<String, wav::Input<'_>>,
        first: &str,
        last: &str,
        edit: bool,
    ) -> Result<Plan> {
        check(self.version == 1, "unsupported recipe version")?;
        check(
            self.layout == "stereo" && self.sample_rate == RATE,
            "version 1 edit clock is stereo 48000 Hz",
        )?;
        check(
            self.steps.len() <= MAX_STEPS,
            "recipe operation budget exceeded",
        )?;
        check(
            self.sources.len() == inputs.len(),
            "missing recipe source file",
        )?;
        check(
            edit || self.steps.is_empty(),
            "analyze accepts source files only",
        )?;
        if !edit && self.revision.is_empty() {
            self.revision = "analysis".into();
        }
        check(valid_cook_id(&self.revision), "missing or invalid revision")?;
        if let Some(parent) = &self.parent {
            check(
                valid_cook_id(parent) && *parent != self.revision,
                "parent must name a different revision",
            )?;
        }
        if let Some(hash) = &self.parent_hash {
            check(
                self.parent.is_some() && digest(hash),
                "parentHash requires parent and a lowercase SHA-256",
            )?;
        }
        let output = self
            .output
            .get_or_insert_with(|| {
                self.steps
                    .last()
                    .map(|s| s.id.clone())
                    .unwrap_or_else(|| last.to_owned())
            })
            .clone();
        if self.name.is_empty() {
            self.name = output.clone();
        }
        check(valid_cook_id(&self.name), "invalid bake name")?;
        if !inputs.is_empty()
            && self.compare.is_none()
            && (inputs.len() > 1 || edit && output != first)
        {
            let id = if output == first { last } else { first };
            self.compare = Some(id.to_owned());
        }
        let mut ids = BTreeSet::new();
        let mut frames = BTreeMap::new();
        for (id, reader) in inputs {
            ids.insert(id.as_str());
            frames.insert(id.clone(), reader.frames);
        }
        for s in &self.steps {
            if !matches!(s.op, Op::Synth { .. }) {
                count(s.op.inputs().len())?;
            }
            for id in std::iter::once(s.id.as_str()).chain(s.op.second()) {
                check(
                    valid_cook_id(id) && ids.insert(id),
                    "invalid or duplicate edit ID",
                )?;
            }
        }
        for id in self
            .steps
            .iter()
            .flat_map(|s| s.op.inputs())
            .chain([output.as_str()])
            .chain(self.compare.as_deref())
        {
            if !ids.contains(id) {
                return Err(format!("missing clip: {id}"));
            }
        }
        let mut sorted = vec![];
        while sorted.len() < self.steps.len() {
            let prior = sorted.len();
            for (i, s) in self.steps.iter().enumerate() {
                if frames.contains_key(&s.id)
                    || !s.op.inputs().iter().all(|id| frames.contains_key(*id))
                {
                    continue;
                }
                let shape = s.op.shape(&frames).map_err(|e| format!("{}: {e}", s.id))?;
                frames.insert(s.id.clone(), shape.frames);
                if let Some(other) = s.op.second() {
                    frames.insert(other.to_owned(), shape.other);
                }
                sorted.push((i, shape));
            }
            check(sorted.len() > prior, "cyclic edit graph")?;
        }

        // Account for every active edge. Branches can select any earlier
        // result. An unselected edit remains validated but costs no DSP time.
        let mut uses = BTreeMap::new();
        for id in std::iter::once(&output).chain(self.compare.as_ref()) {
            *uses.entry(id.clone()).or_insert(0) += 1;
        }
        let mut active = vec![false; self.steps.len()];
        for (i, _) in sorted.iter().rev() {
            let s = &self.steps[*i];
            if uses.contains_key(&s.id) || s.op.second().is_some_and(|o| uses.contains_key(o)) {
                active[*i] = true;
                for id in s.op.inputs() {
                    *uses.entry(id.to_owned()).or_insert(0) += 1;
                }
            }
        }
        let mut order = vec![];
        let mut left = uses.clone();
        let mut work = 0;
        let mut live = 0;
        let mut peak_frames = 0;
        for (id, r) in inputs {
            if uses.contains_key(id) {
                let resample = r.frames != r.native_frames;
                live += r.frames;
                peak_frames = peak_frames.max(live + if resample { r.native_frames } else { 0 });
                work += r.native_frames as u64 + if resample { 12 * r.frames as u64 } else { 0 };
            }
        }
        for (i, shape) in sorted {
            if !active[i] {
                continue;
            }
            order.push(i);
            let s = &self.steps[i];
            work += shape.work;
            peak_frames = peak_frames.max(live + shape.frames + shape.other + shape.scratch);
            for out in std::iter::once(s.id.as_str()).chain(s.op.second()) {
                if left.contains_key(out) {
                    live += frames[out];
                }
            }
            for id in s.op.inputs() {
                let uses = left.entry(id.to_owned()).or_default();
                *uses -= 1;
                if *uses == 0 {
                    live -= frames[id];
                }
            }
        }
        check(
            peak_frames <= MAX_LIVE,
            "peak working frame budget exceeded",
        )?;
        if self.scan_clicks {
            work += 6 * frames[&output] as u64;
            if let Some(before) = &self.compare {
                if before != &output {
                    work += 6 * frames[before] as u64;
                }
            }
        }
        check(work <= MAX_WORK, "recipe work budget exceeded")?;
        Ok(Plan {
            order,
            frames,
            uses,
            output,
            compare: self.compare.clone(),
            work,
            peak_frames,
        })
    }
}
