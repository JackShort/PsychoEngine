//! Public procedural audio tools. Project editing, decoding budgets and
//! private evidence live here. DSP and scheduling live in world::audio.
use crate::{
    error::{Args, id},
    store::{self, Db, Session},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;
use world::{
    Project,
    audio::{self, Bank, Request},
};
pub(crate) mod budget;
pub mod isolated;
pub(crate) mod stream;
mod take;

pub const GUIDE: &str = "Set play.audio.graphs with game.set or call audio.set with base, id and value {duration:0.35,bus:'ui',nodes:[{id:'tone',type:'oscillator',hz:660},{id:'ring',type:'envelope',input:'tone',attack:0.004,decay:0.24,sustain:0.1,release:0.08}]}. Reverb nodes and graphMix.zones accept optional partitioned convolution ir (preset name, procedural config, or imported WAV/stream file). Import long recordings with settings.stream:true and settings.codec ('adpcm' or lossless 'flac') to drive beds, cues, sound cursors and graph sample nodes. Return {sounds:[{cue:'bell',at:[1,0,-3]}]} or use the SDK sound command. audio.inspect checks graph budgets, referenced WAV/stream files and decode bytes. audio.render with mix {samples:24000,events:[{cue:'bell',sample:0}]} creates a private 48 kHz stereo WAV. Provide a run to mix recorded graph cues at their camera positions. Add graphMix.spatial for headphone 3D, distance models, Doppler, smooth zone crossfading, multi-hop portals, collider occlusion and optional occlusion.diffraction around edges. Set entity on a zone to tie it to an actor, so the room streams in, moves and leaves with it. See docs/audio.md, docs/spatial-audio.md and docs/import-formats.md.";

pub fn example(op: &str, a: &mut Value) {
    if op == "audio.set" || op == "audio.remove" {
        a["id"] = json!("bell")
    }
    if op == "audio.set" {
        a["value"] = json!({"duration":0.35,"bus":"ui","nodes":[
            {"id":"tone","type":"oscillator","hz":660},
            {"id":"ring","type":"envelope","input":"tone","attack":0.004,"decay":0.24,"sustain":0.1,"release":0.08}]})
    }
    if op == "audio.render" {
        a["mix"] = json!({"samples":24000,"events":[{"cue":"bell","sample":0}]})
    }
}

pub fn edit(p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let config = &mut p
        .game
        .play
        .as_mut()
        .context("set game.play before adding a graph")?
        .audio;
    if config.is_null() {
        *config = json!({})
    }
    ensure!(config.is_object(), "play.audio must be an object");
    if config.get("graphs").is_none() {
        config["graphs"] = json!({})
    }
    let graphs = config["graphs"]
        .as_object_mut()
        .context("play.audio.graphs must be an object")?;
    let previous = match op {
        "audio.set" => graphs.insert(name.to_string(), a["value"].clone()),
        "audio.remove" => Some(graphs.remove(name).context("missing audio graph")?),
        _ => bail!("unknown audio edit {op}"),
    };
    Ok(
        json!({"op":op,"id":name,"graphs":graphs.len(),"previous":previous.as_ref().map(world::fingerprint)}),
    )
}

/// Keep presentation-only file and preset overrides compatible. When the
/// scripted game supplies graphs, merge its cue map with UI aliases.
pub fn effective(p: &Project) -> Value {
    let base = p.game.play.as_ref().map_or(&Value::Null, |v| &v.audio);
    let overlay = &p.ui["presentation"]["audio"];
    if !overlay.is_object() {
        return base.clone();
    }
    if base["soundEvents"].is_null() && base["voiceLimits"].is_null()
        && base["graphs"].as_object().is_none_or(|m| m.is_empty()) {
        let mut result=overlay.clone();
        // Scripted WAV instances survive a presentation containing UI-only presets.
        if let Some(cues)=base["cues"].as_object(){
            for (id,def) in cues {
                if def["file"].is_string() &&
                    (result["cues"].is_null() || result["cues"].is_object() && result["cues"].get(id).is_none()) {
                    result["cues"][id]=def.clone();
                }
            }
        }
        return result;
    }
    let mut result = base.clone();
    for (k, v) in overlay.as_object().unwrap() {
        if matches!(k.as_str(), "graphs" | "cues") && v.is_object() && result[k].is_object() {
            result[k]
                .as_object_mut()
                .unwrap()
                .extend(v.as_object().unwrap().clone())
        } else {
            result[k] = v.clone()
        }
    }
    result
}
pub fn file_users(p: &Project, id: &str) -> Vec<String> {
    let config = effective(p);
    budget::users(&linked(p, &config).unwrap_or(config), id)
}
pub fn linked(p:&Project, base:&Value)->Result<Value>{
    if let Some(play)=p.game.play.as_ref(){
        audio::linked_config(play,base).map_err(anyhow::Error::msg)
    }else{
        Ok(base.clone())
    }
}
pub fn inspect(root: &Path, p: &Project, rev: &str, a: &Value) -> Result<Value> {
    let config = a.get("value").cloned().unwrap_or_else(|| effective(p));
    let mut bank = Bank::compile(&linked(p,&config)?).map_err(anyhow::Error::msg)?;
    budget::bind(root, p, &mut bank)?;
    let named = a.opt("id");
    if let Some(key) = named {
        ensure!(config["graphs"].get(key).is_some(), "unknown graph {key}")
    }
    if a.flag("bake")
        && let Some(graphs) = config["graphs"].as_object()
    {
        for id in graphs
            .keys()
            .filter(|k| named.is_none_or(|want| want == k.as_str()))
        {
            if !bank.is_continuous(id) {
                bank.clip(id).map_err(anyhow::Error::msg)?;
            }
        }
    }
    let mut summary = bank.inspect();
    if let Some(key) = named {
        summary["graphs"]
            .as_array_mut()
            .unwrap()
            .retain(|v| v["id"] == key);
    }
    let budget = budget::inspect(root, p, &config);
    summary["revision"] = json!(rev);
    summary["verdict"] = budget["verdict"].clone();
    summary["files"] = budget;
    summary["preview"] = json!(a.get("value").is_some());
    if a.flag("source") {
        summary["source"] =
            named.map_or_else(|| config.clone(), |key| config["graphs"][key].clone())
    }
    Ok(summary)
}

pub fn render(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    const OP: &str = "audio.render";
    let key = store::request(a)?;
    if let Some(value) = store::receipt(&db.sql, &s.actor, OP, key, a)? {
        return Ok(value);
    }
    let (rev, run) = if let Some(id) = a.opt("run") {
        let (rev, run) = crate::runner::read_only_take(db, s, id)?;
        ensure!(
            a.opt("revision").is_none_or(|r| r == rev),
            "run revision mismatch"
        );
        (rev, Some(run))
    } else {
        ensure!(a.get("fromTick").is_none(), "fromTick requires a run");
        (a.opt("revision").unwrap_or(&s.head).into(), None)
    };
    let p = store::read(&db.sql, &rev)?;
    let config = linked(&p,&effective(&p))?;
    let mut bank = Bank::compile(&config).map_err(anyhow::Error::msg)?;
    budget::bind(&db.root, &p, &mut bank)?;
    ensure!(
        bank.has_graphs(),
        "set play.audio.graphs before rendering procedural audio"
    );
    let mut request: Request = a
        .get("mix")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?
        .unwrap_or_default();
    let source = if let Some(run) = run {
        take::replay(run, &config, &bank, a, &mut request)?
    } else {
        json!({"events":request.events.len(),"listeners":request.listeners.len()})
    };
    let rendered = audio::render(&mut bank, &request).map_err(anyhow::Error::msg)?;
    let bytes = rendered.wav();
    let schedule=if request.stream_history.is_empty(){world::fingerprint(&request)}
        else{world::fingerprint(&(&request,&request.stream_history))};
    let info = json!({"revision":rev,"rate":audio::RATE,"channels":2,"bits":16,
        "encoding":"PCM","frames":request.samples,"schedule":schedule,
        "source":source,"floatDigest":rendered.report.digest});
    store::once(&db.sql, &s.actor, OP, a, |_| {
        let artifact = crate::evidence::retain(db, &rev, "audio/wav", &bytes, info)?;
        Ok(
            json!({"revision":rev,"source":source,"artifact":artifact,"report":rendered.report,
            "scope":"procedural graphs before device output","physicalOutput":"unmeasured"}),
        )
    })
}

/// Attach advisory costs to the build receipt. A missing optional sample
/// can still use its legacy preset fallback. Strict callers check verdict.
pub fn preflight(
    config: &Value,
    files: &std::collections::BTreeMap<String, Vec<u8>>,
) -> Result<Value> {
    preflight_with_budget(config, files, world::ResolvedAssetBudgets::default())
}

pub fn preflight_with_budget(
    config: &Value,
    files: &std::collections::BTreeMap<String, Vec<u8>>,
    ab: world::ResolvedAssetBudgets,
) -> Result<Value> {
    let mut report = budget::packed_with_budget(config, files, ab);
    let mut bank = Bank::compile(config).map_err(anyhow::Error::msg)?;
    bank.limit_samples(ab).map_err(anyhow::Error::msg)?;
    for id in bank.sample_ids() {
        let bytes = files.get(&format!("audio/{id}.wav"))
            .with_context(|| format!("missing required graph sample {id}"))?;
        bank.bind_sample(&id, bytes).map_err(anyhow::Error::msg)?;
    }
    let info = bank.inspect();
    if let Some(samples) = info.get("samples") {
        report["graphSamples"] = samples.clone();
    }
    report["graphBytes"] = info["bytes"].clone();
    report["impulseBytes"] = info["impulseBytes"].clone();
    Ok(report)
}
