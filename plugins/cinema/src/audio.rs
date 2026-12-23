//! Read-only inspection of the exact committed stereo mix and its cue ledger.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// Seal the PCM and cue ledgers separately, before the first frame.
/// A deferred movie encoder or a failed image pass must never trigger
/// a second Web Audio mix when the original samples are still valid.
pub(super) fn committed(
    dir: &Path,
    id: &str,
    settings: &Settings,
    expected: Option<&str>,
) -> Result<Value> {
    let path = project::local(dir, "audio.receipt.json")?;
    ensure!(
        fs::metadata(&path)?.len() <= 1024 * 1024,
        "oversized audio receipt"
    );
    let receipt: Value = project::json_file(path)?;
    let files = &receipt["files"];
    ensure!(
        files
            .as_object()
            .is_some_and(|v| v.len() == settings.sound().len() + 1),
        "invalid sound file count"
    );
    let identity = receipt.text("input")?;
    let hash = world::fingerprint(&(id, identity, files, &receipt["report"]));
    ensure!(
        receipt["plan"] == id && expected.is_none_or(|v| identity == v) && receipt["seal"] == hash,
        "audio receipt unavailable or changed"
    );
    for name in settings
        .sound()
        .into_iter()
        .chain(std::iter::once("mix.json".into()))
    {
        records::check(dir, &name, &files[&name])?;
    }
    Ok(receipt)
}

/// Exact, integer PCM16 statistics in the sample domain. A full-scale
/// code is distinguishable from a clipped input reported by the mixer.
#[derive(Default)]
struct Meter {
    samples: u64,
    peak: [u16; 2],
    energy: [u64; 2],
    cross: i64,
    full: u64,
    at: Option<u64>,
}
impl Meter {
    fn read(&mut self, pcm: &[u8], start: u64) {
        for (i, bytes) in pcm.chunks_exact(4).enumerate() {
            let pair = [
                i16::from_le_bytes([bytes[0], bytes[1]]),
                i16::from_le_bytes([bytes[2], bytes[3]]),
            ];
            for (ch, v) in pair.into_iter().enumerate() {
                let x = v.unsigned_abs();
                if x > self.peak[0].max(self.peak[1]) {
                    self.at = Some(start + i as u64);
                }
                self.peak[ch] = self.peak[ch].max(x);
                self.energy[ch] += u64::from(x) * u64::from(x);
                self.full += u64::from(matches!(v, i16::MIN | i16::MAX));
            }
            self.cross += i64::from(pair[0]) * i64::from(pair[1]);
            self.samples += 1;
        }
    }
    fn add(&mut self, other: &Self) {
        if other.peak[0].max(other.peak[1]) > self.peak[0].max(self.peak[1]) {
            self.at = other.at;
        }
        for ch in 0..2 {
            self.peak[ch] = self.peak[ch].max(other.peak[ch]);
            self.energy[ch] += other.energy[ch];
        }
        self.samples += other.samples;
        self.cross += other.cross;
        self.full += other.full;
    }
    fn report(&self) -> Value {
        let norm = (self.energy[0] as f64 * self.energy[1] as f64).sqrt();
        let peak = self.peak.map(|v| f64::from(v) / 32768.);
        let rms = self
            .energy
            .map(|v| (v as f64 / self.samples as f64).sqrt() / 32768.);
        json!({"samples":self.samples,"peakSample":self.at,"peak":peak[0].max(peak[1]),"channelPeak":peak,"channelRms":rms,
        "rms":((self.energy[0]+self.energy[1]) as f64/(self.samples*2) as f64).sqrt()/32768.,
        "fullScaleCodes":self.full,"stereoCorrelation":(norm>0.).then(|| (self.cross as f64/norm).clamp(-1.,1.))})
    }
}

pub(super) fn inspect(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let id = a.text("plan")?;
    let plan = plan::read(db, id)?;
    let dir = plan::folder(db, id)?;
    let cfg = &plan.settings;
    ensure!(cfg.has("wav"), "this plan has no PCM master");
    let stem = a.opt("stem").unwrap_or("master");
    ensure!(
        stem == "master" || cfg.stems.iter().any(|k| k == stem),
        "unknown stem, select master or one of {:?}",
        cfg.stems
    );
    let view = a.opt("view").unwrap_or("frames");
    ensure!(matches!(view, "frames" | "cues"), "select frames or cues");
    let filter = a
        .get("cue")
        .map(|_| a.text("cue").and_then(engine::error::id))
        .transpose()?;
    let selected = plan::requested(&plan, a)?;
    let unique = selected.iter().copied().collect::<BTreeSet<_>>();
    let offset = a.int("offset", 0)? as usize;
    let limit = a.int("limit", 16)? as usize;
    ensure!(limit <= 64, "page size above 64");
    let receipt = committed(&dir, id, cfg, None)
        .context("complete and verify the mix before audio inspection")?;
    let seq = &plan.sequence;
    let [start, end] = cfg.range.map(|f| seq.sample(f));
    let waves = if stem == "master" {
        "mix.wav".into()
    } else {
        format!("stems/{stem}.wav")
    };
    let source = project::local(&dir, &waves)?;
    let log = project::local(&dir, "mix.json")?;
    ensure!(
        fs::metadata(&log)?.len() <= 64 * 1024 * 1024
            && fs::metadata(&source)?.len() == 44 + 4 * (end - start),
        "invalid audio ledger or WAV extent"
    );
    let ledger: Value = project::json_file(log)?;
    ensure!(
        ledger["origin"] == start
            && ledger["samples"] == end - start
            && ledger["mix"] == receipt["report"],
        "audio ledger disagrees with the receipt"
    );
    let pcm = fs::read(source)?;
    media::validate_wav(&pcm, end - start)?;
    let report = &receipt["report"][stem];
    let events = ledger["events"]
        .as_array()
        .context("missing audio ledger")?;
    ensure!(
        events.len() <= 16384
            && report["samples"] == end - start
            && report["channels"] == 2
            && report["rate"] == 48000,
        "invalid mix metadata"
    );
    let mut prior = 0;
    let mut preroll = 0;
    let mut ids = BTreeSet::new();
    let mut counts = BTreeMap::<u32, u32>::new();
    let mut cues = Vec::new();
    // Samples are absolute film-global indices, including sustained audio
    // that started before an extract. Frame rates need not divide 48 kHz.
    for event in events {
        let sample = event["sample"].as_u64().context("missing cue position")?;
        ensure!(
            sample >= prior && sample < end && ids.insert((event.text("id")?, sample)),
            "invalid cue sequence"
        );
        prior = sample;
        if sample < start {
            preroll += 1;
            continue;
        }
        if filter.is_some_and(|k| event["cue"] != k) {
            continue;
        }
        let index = cfg.frames.partition_point(|f| seq.sample(*f + 1) <= sample);
        let f = *cfg.frames.get(index).context("invalid sample index")?;
        if !unique.contains(&f) {
            continue;
        }
        *counts.entry(f).or_default() += 1;
        cues.push((f, sample, event));
    }
    let n = if view == "frames" {
        selected.len()
    } else {
        cues.len()
    };
    ensure!(offset <= n, "offset outside selection");
    let last = (offset + limit).min(n);
    let wanted = if view == "frames" {
        selected[offset..last]
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let mut whole = Meter::default();
    let mut frames = BTreeMap::new();
    for (i, &f) in unique.iter().enumerate() {
        if i % 256 == 0 {
            store::check_active(&db.sql, s)?;
        }
        let (lo, hi) = (seq.sample(f), seq.sample(f + 1));
        let window = |sample| 44 + 4 * ((sample - start) as usize);
        let mut meter = Meter::default();
        meter.read(&pcm[window(lo)..window(hi)], lo);
        whole.add(&meter);
        if wanted.contains(&f) {
            frames.insert(f,json!({"frame":f,"timecode":sheet::timecode(f,seq.fps),"startSample":lo,"endSample":hi,
                "fileSample":lo-start,"cues":counts.get(&f).copied().unwrap_or(0),"pcm":meter.report()}));
        }
    }
    let rows: Vec<Value> = if view == "frames" {
        selected[offset..last]
            .iter()
            .map(|f| frames[f].clone())
            .collect()
    } else {
        cues[offset..last].iter().map(|&(f,sample,event)|{
            let caption=event["caption"].as_str();
            let mut row=json!({"frame":f,"timecode":sheet::timecode(f,seq.fps),"id":event["id"],"cue":event["cue"],
                "sourceTick":event["tick"],"actor":event["actor"],"bus":event["bus"],"sample":sample,"fileSample":sample-start,
                "inFrame":sample-seq.sample(f),"caption":caption.map(|v|v.chars().take(240).collect::<String>()),
                "captionTruncated":caption.is_some_and(|v|v.chars().count()>240)});
            if event["cursor"].is_object(){
                for field in ["cursor","untilSample","takeTick","sourceRateFactor","shot"]{row[field]=event[field].clone();}
                row["rateKeys"]=json!(event["rates"].as_array().map_or(1,|v|v.len()+1));
            }
            row
        }).collect()
    };
    Ok(
        json!({"plan":id,"build":plan.build,"take":plan.recording.integrity,"stem":stem,"view":view,
    "path":format!("{}/{waves}",plan::root(id)),"sha256":receipt["files"][&waves]["sha256"],
    "ledger":receipt["files"]["mix.json"],"listenerHash":ledger["listenerHash"],
    "rate":48000,"channels":["L","R"],"origin":start,"samples":end-start,
    "clipped":report["clipped"],"maxDriftSamples":report["maxDriftSamples"],"preRollCues":preroll,
    "selection":{"frames":unique.len(),"pcm":whole.report(),"cues":cues.len(),"cue":filter},
    "rows":rows,"offset":offset,"total":n,"next":(limit>0&&last<n).then_some(last)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn meter_tracks_absolute_peaks_silence_and_stereo_polarity() {
        let mut silent = Meter::default();
        silent.read(&[0; 8], 4004);
        let report = silent.report();
        assert!(report["peakSample"].is_null() && report["stereoCorrelation"].is_null());
        let mut inverted = Meter::default();
        inverted.read(&[0, 0, 0, 0, 0, 128, 255, 127], 8008);
        silent.add(&inverted);
        let report = silent.report();
        assert_eq!(report["peakSample"], 8009);
        assert_eq!(report["fullScaleCodes"], 2);
        assert_eq!(report["samples"], 4);
        assert_eq!(report["stereoCorrelation"], -1.);
        assert_eq!(report["channelRms"][0], 0.5);
    }
}
