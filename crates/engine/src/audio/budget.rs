//! Match the player's sequential load order and count unique decoded files,
//! even when several cue names alias a sample. Read actual cooked headers
//! rather than trusting extension, original archive or optional metadata.
use super::*;
use std::collections::BTreeMap;

#[cfg(test)]
const DECODED: u64 = world::budgets::DEFAULT_AUDIO_MAX_DECODED_BYTES;

#[derive(Debug, Copy, Clone)]
struct Format {
    channels: u64,
    rate: u64,
    frames: u64,
    bytes: u64,
    /// Block-streamed audio (IMA-ADPCM or FLAC) decoded in small windows.
    stream: Option<stream::StreamCodec>,
}
impl Format {
    fn parse(data: &[u8]) -> Result<Self> {
        if let Some(v) = stream::parse(data)? {
            return Ok(Self {
                channels: v.channels,
                rate: v.rate,
                frames: v.frames,
                bytes: data.len() as u64,
                stream: Some(v.codec),
            });
        }
        let first = data.get(..12).context("truncated WAV header")?;
        ensure!(
            &first[..4] == b"RIFF" && &first[8..] == b"WAVE",
            "expected RIFF/WAVE"
        );
        let word = |d: &[u8], i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
        let size = |d: &[u8], i: usize| u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
        let mut fmt = None;
        let mut n = None;
        let mut p = 12;
        let end = (size(first, 4) as usize)
            .checked_add(8)
            .context("invalid WAV length")?;
        ensure!(end <= data.len(), "truncated RIFF");
        while p + 8 <= end {
            let len = size(data, p + 4) as usize;
            let tag = &data[p..p + 4];
            p += 8;
            ensure!(len <= end - p, "invalid WAV chunk");
            let d = &data[p..p + len];
            if tag == b"fmt " {
                ensure!(
                    fmt.is_none() && d.len() >= 16 && word(d, 0) == 1 && word(d, 14) == 16,
                    "expected one 16-bit PCM format"
                );
                let ch = u64::from(word(d, 2));
                ensure!(
                    (1..=2).contains(&ch) && u64::from(word(d, 12)) == 2 * ch,
                    "invalid channels or WAV alignment"
                );
                fmt = Some((ch, u64::from(size(d, 4))));
            } else if tag == b"data" {
                ensure!(n.replace(len as u64).is_none(), "multiple PCM streams");
            }
            p += len + (len & 1);
        }
        let (channels, rate) = fmt.context("missing WAV format")?;
        let n = n.context("missing PCM stream")?;
        ensure!(
            (8000..=96000).contains(&rate) && n > 0 && n % (2 * channels) == 0,
            "invalid sampling rate or PCM size"
        );
        Ok(Self {
            channels,
            rate,
            frames: n / (2 * channels),
            bytes: data.len() as u64,
            stream: None,
        })
    }
    fn decoded(self) -> u64 {
        let frames = if self.stream.is_some() {
            self.frames.min(self.rate * stream::WINDOW)
        } else {
            self.frames
        };
        frames * self.channels * 4
    }
}

/// Validate WAV container & PCM format metadata without enforcing size budgets
/// (used when re-reading already-stored project blobs whose sizes were validated
/// against `game.budgets.assets`).
pub(crate) fn pcm_metadata(data: &[u8]) -> Result<Value> {
    let v = Format::parse(data)?;
    ensure!(
        v.stream.is_none(),
        "this file holds streamed audio: import the original recording with settings.stream"
    );
    Ok(json!({"sampleRate":v.rate,"frames":v.frames,"channels":v.channels}))
}

/// Web Audio keeps these source frames intact. The playback device can
/// resample them directly from this clock at presentation time.
pub(crate) fn pcm(data: &[u8]) -> Result<Value> {
    pcm_with_budget(data, world::ResolvedAssetBudgets::default())
}

pub(crate) fn pcm_with_budget(data: &[u8], ab: world::ResolvedAssetBudgets) -> Result<Value> {
    let v = Format::parse(data)?;
    ensure!(
        v.stream.is_none(),
        "this file holds streamed audio: import the original recording with settings.stream"
    );
    ensure!(
        v.frames <= v.rate.saturating_mul(ab.max_audio_seconds)
            && v.bytes <= ab.max_audio_file_bytes
            && v.decoded() <= ab.max_audio_decoded_bytes,
        "WAV exceeds {} seconds, {} MiB encoded or {} MiB decoded",
        ab.max_audio_seconds,
        ab.max_audio_file_bytes / (1024 * 1024),
        ab.max_audio_decoded_bytes / (1024 * 1024),
    );
    Ok(json!({"sampleRate":v.rate,"frames":v.frames,"channels":v.channels}))
}

pub(crate) fn entries(audio: &Value) -> Vec<(String, &Value, bool)> {
    let mut refs = vec![("music".into(), &audio["music"], true)];
    if let Some(ambient) = audio["ambient"].as_array() {
        refs.extend(
            ambient
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("ambient[{i}]"), v, true)),
        )
    } else {
        refs.push(("ambient".into(), &audio["ambient"], true))
    }
    if let Some(cues) = audio["cues"].as_object() {
        // JavaScript Object.values visits integer indices first. Keep the
        // sealed JSON order for all other keys (including strings like 02).
        let mut sorted: Vec<_> = cues.iter().collect();
        sorted.sort_by_key(|(k, _)| {
            k.parse::<u32>()
                .ok()
                .filter(|x| x.to_string() == **k)
                .unwrap_or(u32::MAX)
        });
        refs.extend(
            sorted
                .into_iter()
                .map(|(k, v)| (format!("cues.{k}"), v, true)),
        )
    }
    refs
}
pub(super) fn users(audio: &Value, id: &str) -> Vec<String> {
    let mut refs: Vec<String> = entries(audio)
        .into_iter()
        .filter_map(|(path, entry, _)| {
            (entry.opt("file") == Some(id)).then(|| format!("audio:{path}"))
        })
        .collect();
    for (name, graph) in audio["graphs"].as_object().into_iter().flatten() {
        for node in graph["nodes"].as_array().into_iter().flatten() {
            if node["type"] == "sample" && node.opt("file") == Some(id) {
                refs.push(format!(
                    "audio:graphs.{name}.{}",
                    node.opt("id").unwrap_or("?")
                ));
            }
            if node["type"] == "reverb" && node["ir"].opt("file") == Some(id) {
                refs.push(format!(
                    "audio:graphs.{name}.{}",
                    node.opt("id").unwrap_or("?")
                ));
            }
        }
    }
    for zone in audio["graphMix"]["zones"].as_array().into_iter().flatten() {
        if zone["ir"].opt("file") == Some(id) {
            refs.push(format!(
                "audio:graphMix.zones.{}",
                zone.opt("id").unwrap_or("?")
            ));
        }
    }
    refs
}

/// Graph readers point directly at native-rate PCM. Bind a deduplicated
/// set and charge its own memory ceiling separately from Web Audio decodes.
pub(crate) fn bind(root: &Path, p: &Project, bank: &mut Bank) -> Result<()> {
    bank.limit_samples(p.budgets().assets).map_err(anyhow::Error::msg)?;
    for id in bank.sample_ids() {
        let asset = p
            .assets
            .get(&id)
            .with_context(|| format!("missing required graph sample {id}"))?;
        ensure!(
            asset.format == "wav",
            "graph sample {id} requires a WAV asset"
        );
        let bytes = crate::assets::bytes(root, asset)?;
        bank.bind_sample(&id, &bytes).map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

#[cfg(test)]
fn analyze(audio: &Value, load: impl FnMut(&str) -> Result<Format>) -> Value {
    analyze_with_budget(audio, world::ResolvedBudgets::web().assets, load)
}

fn analyze_with_budget(
    audio: &Value,
    ab: world::ResolvedAssetBudgets,
    mut load: impl FnMut(&str) -> Result<Format>,
) -> Value {
    let single = ab.max_audio_file_bytes;
    let decoded_cap = ab.max_audio_decoded_bytes;
    let max_files = ab.max_audio_files;
    let max_seconds = ab.max_audio_seconds;
    let streams_cap = ab.max_audio_stream_bytes;
    let stream_file_cap = ab.max_file_bytes;
    let mut order: Vec<String> = vec![];
    let mut users = BTreeMap::<String, Vec<String>>::new();
    let mut issues = vec![];
    for (path, entry, _included) in entries(audio) {
        if entry.get("file").is_none() {
            continue;
        }
        let Some(id) = entry.opt("file").filter(|id| world::valid_id(id)) else {
            issues.push(json!({"path":path,"reason":"invalid file ID"}));
            continue;
        };
        if !users.contains_key(id) {
            order.push(id.into())
        }
        users.entry(id.into()).or_default().push(path);
    }
    let mut encoded = 0;
    let mut decoded = 0;
    let mut remaining = decoded_cap;
    let mut files = vec![];
    let mut loaded = 0;
    let mut streamed = 0;
    let mut rates = std::collections::BTreeSet::new();
    for (index, id) in order.iter().enumerate() {
        let mut row = json!({"id":id,"cues":users[id],"remainingBefore":remaining});
        let mut failures = vec![];
        if index >= max_files {
            failures.push(format!("exceeds {max_files} unique files"))
        }
        match load(id) {
            Err(e) => failures.push(format!("{e:#}")),
            Ok(v) => {
                let bytes = v.decoded();
                encoded += v.bytes;
                decoded += bytes;
                row["encodedBytes"] = json!(v.bytes);
                row["sampleRate"] = json!(v.rate);
                row["channels"] = json!(v.channels);
                row["frames"] = json!(v.frames);
                row["seconds"] = json!(v.frames as f64 / v.rate as f64);
                row["decodedBytes"] = json!(bytes);
                let upper = ((remaining.min(single).saturating_sub(44) / (2 * v.channels)) as f64
                    / v.rate as f64)
                    .min((remaining / (4 * v.channels)) as f64 / v.rate as f64)
                    .min(max_seconds as f64);
                row["maxSecondsAtThisPosition"] = json!(upper);
                if let Some(codec) = v.stream {
                    row["stream"] = json!(true);
                    row["codec"] = json!(codec.as_str());
                    let budget_bytes = stream_file_cap.min(streams_cap.saturating_sub(streamed));
                    let max_seconds = match codec {
                        stream::StreamCodec::ImaAdpcm => {
                            (budget_bytes / (1024 * v.channels) * stream::PER_BLOCK) as f64
                                / v.rate as f64
                        }
                        stream::StreamCodec::Flac => {
                            let bytes_per_sec = (v.bytes as f64 * v.rate as f64 / v.frames as f64).max(1.);
                            (budget_bytes as f64 / bytes_per_sec).min(world::audio::codec::MAX_SECONDS as f64)
                        }
                    };
                    row["maxSecondsAtThisPosition"] = json!(max_seconds);
                    if v.bytes > stream_file_cap {
                        failures.push(format!(
                            "streamed file exceeds {} MiB",
                            stream_file_cap / (1024 * 1024)
                        ))
                    } else if streamed + v.bytes > streams_cap {
                        failures.push(format!(
                            "streamed files exceed {} MiB together",
                            streams_cap / (1024 * 1024)
                        ))
                    }
                } else if v.bytes > single {
                    failures.push(format!(
                        "encoded file exceeds {} MiB by {} bytes",
                        single / (1024 * 1024),
                        v.bytes - single
                    ))
                } else if v.bytes > remaining {
                    failures.push("encoded file exceeds remaining decode budget".into())
                }
                if bytes > remaining {
                    failures.push(format!(
                        "decoded PCM exceeds remaining budget by {} bytes",
                        bytes - remaining
                    ))
                }
                if v.stream.is_none() && v.frames > v.rate.saturating_mul(max_seconds) {
                    failures.push(format!("duration exceeds {max_seconds} seconds"))
                }
                if failures.is_empty() {
                    rates.insert(v.rate);
                    loaded += 1;
                    remaining -= bytes;
                    if v.stream.is_some() {
                        streamed += v.bytes
                    }
                }
            }
        }
        if !failures.is_empty() {
            issues.push(json!({"file":id,"cues":users[id],"reasons":failures}))
        }
        row["wouldLoad"] = json!(failures.is_empty());
        files.push(row)
    }
    json!({"verdict":if issues.is_empty(){"pass"}else{"fail"},"issues":issues,
        "files":files,"decodedBytes":decoded,"encodedBytes":encoded,
        "estimate":"Original PCM frames as Float32 per channel",
        "remainingBytes":decoded_cap.saturating_sub(decoded),"decodePolicy":"source",
        "decodeRate":if rates.len()==1{rates.first()}else{None},"decodeRates":rates,
        "expectedLoadedFiles":loaded,"expectedLoadedBytes":decoded_cap-remaining,
        "overBudgetBytes":decoded.saturating_sub(decoded_cap),"streamBytes":streamed,
        "limits":{"fileBytes":single,"decodedBytes":decoded_cap,"files":max_files,"seconds":max_seconds,
            "streamFileBytes":stream_file_cap,"streamBytes":streams_cap,"streamWindowSeconds":stream::WINDOW}})
}

pub(super) fn inspect(root: &Path, p: &Project, audio: &Value) -> Value {
    analyze_with_budget(audio, p.budgets().assets, |id| {
        let source = p.assets.get(id).context("missing cooked file")?;
        ensure!(source.format == "wav", "expected a WAV asset");
        Format::parse(&crate::assets::bytes(root, source)?)
    })
}

#[cfg(test)]
pub(super) fn packed(config: &Value, files: &BTreeMap<String, Vec<u8>>) -> Value {
    packed_with_budget(config, files, world::ResolvedBudgets::web().assets)
}

pub(super) fn packed_with_budget(
    config: &Value,
    files: &BTreeMap<String, Vec<u8>>,
    ab: world::ResolvedAssetBudgets,
) -> Value {
    analyze_with_budget(config, ab, |id| {
        let data = files
            .get(&format!("audio/{id}.wav"))
            .context("not in the packaged file set")?;
        Format::parse(data)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_order_matches_browser_integer_keys_and_loads_all_ambient_beds() {
        let config = json!({"music":{"file":"intro"},"ambient":[{},{},{},{},{"file":"extra"},{"file":"extra2"}],
            "cues":{"02":{"file":"string"},"10":{"file":"ten"},"2":{"file":"two"},"4":{"file":"intro"}}});
        let mut ordered = Vec::new();
        let report = analyze(&config, |id| {
            ordered.push(id.to_string());
            Ok(Format {
                channels: 1,
                rate: 48000,
                frames: 48001,
                bytes: 96046,
                stream: None,
            })
        });
        assert_eq!(ordered, ["intro", "extra", "extra2", "two", "ten", "string"]);
        assert_eq!(report["verdict"], "pass");
        assert_eq!(report["expectedLoadedFiles"], 6);
        assert_eq!(report["expectedLoadedBytes"], 6 * 48001 * 4);
        assert_eq!(report["decodeRate"], 48000);
        assert_eq!(report["decodeRates"], json!([48000]));
        assert_eq!(report["files"][0]["cues"], json!(["music", "cues.4"]));
        assert_eq!(report["files"][1]["cues"], json!(["ambient[4]"]));
        assert_eq!(report["files"][2]["cues"], json!(["ambient[5]"]));
        assert_eq!(report["issues"], json!([]));
    }
    #[test]
    fn decoded_totals_are_unique_and_separate_from_encoded_limits() {
        let config = json!({"music":{"file":"theme"},"ambient":[{"file":"wind"}],
            "cues":{"alias":{"file":"theme"},"ding":{"file":"chime"}}});
        let report = analyze(&config, |id| {
            Ok(match id {
                "theme" => Format {
                    channels: 2,
                    rate: 48000,
                    frames: 48_000 * 26,
                    bytes: 4_992_044,
                    stream: None,
                },
                "wind" => Format {
                    channels: 2,
                    rate: 44100,
                    frames: 44_100 * 36,
                    bytes: 6_350_444,
                    stream: None,
                },
                _ => Format {
                    channels: 1,
                    rate: 16000,
                    frames: 16_000 * 2,
                    bytes: 64044,
                    stream: None,
                },
            })
        });
        assert_eq!(report["verdict"], "pass");
        assert_eq!(report["files"][0]["decodedBytes"], 9_984_000);
        assert_eq!(report["files"][0]["cues"], json!(["music", "cues.alias"]));
        assert_eq!(report["decodedBytes"], 9_984_000 + 12_700_800 + 128_000);
        assert_eq!(report["decodePolicy"], "source");
        assert!(report["decodeRate"].is_null());
        assert_eq!(report["decodeRates"], json!([16000,44100,48000]));
        let too_big = analyze(&config, |_| {
            Ok(Format {
                channels: 2,
                rate: 44100,
                frames: 44_100 * 37,
                bytes: 6_526_844,
                stream: None,
            })
        });
        assert_eq!(too_big["verdict"], "fail");
        assert_eq!(too_big["files"][0]["wouldLoad"], true);
        assert_eq!(too_big["files"][1]["wouldLoad"], false);
        let raw = analyze(&json!({"music":{"file":"theme"}}), |_| {
            Ok(Format {
                channels: 2,
                rate: 96000,
                frames: 96_000 * 24,
                bytes: 9_216_044,
                stream: None,
            })
        });
        assert_eq!(raw["verdict"], "fail");
        assert!(raw["issues"][0]["reasons"][0]
            .as_str()
            .unwrap()
            .contains("8 MiB"));
        assert_eq!(raw["remainingBytes"], DECODED - 24 * 96000 * 8);
    }
    #[test]
    fn actual_cooked_headers_determine_cost_and_problems_are_actionable() {
        let mut bank = Bank::compile(&json!({"graphs":{"tiny":{"duration":0.01,
            "nodes":[{"type":"noise","id":"white"}]}}}))
        .unwrap();
        let request =
            serde_json::from_value(json!({"samples":479,"events":[{"cue":"tiny"}]})).unwrap();
        let pcm = audio::render(&mut bank, &request).unwrap().wav();
        let header = Format::parse(&pcm).unwrap();
        assert_eq!(header.frames, 479);
        assert_eq!(header.decoded(), 479 * 8);
        assert!(Format::parse(&pcm[..pcm.len() - 2]).is_err());
        let config = json!({"cues":{"good":{"file":"a"},"bad":{"file":"b"},"preset":"click"}});
        let report = packed(&config, &BTreeMap::from([("audio/a.wav".into(), pcm)]));
        assert_eq!(report["issues"][0]["file"], "b");
        assert_eq!(report["issues"][0]["cues"], json!(["cues.bad"]));
        assert_eq!(report["verdict"], "fail");
        assert_eq!(users(&config, "a"), vec!["audio:cues.good"]);

        // Desktop profile audio budgets allow large high-rate PCM files (> 8 MiB / > 24 MiB decoded).
        let desktop = world::ResolvedBudgets::profile("desktop").unwrap().assets;
        let big_pcm = analyze_with_budget(&json!({"music":{"file":"symphony"}}), desktop, |_| {
            Ok(Format {
                channels: 2,
                rate: 96000,
                frames: 96_000 * 60, // 60 s stereo 96 kHz -> ~46 MiB decoded, ~23 MiB encoded
                bytes: 23_040_044,
                stream: None,
            })
        });
        assert_eq!(big_pcm["verdict"], "pass", "{big_pcm}");
        assert_eq!(big_pcm["files"][0]["wouldLoad"], true);
    }
}
