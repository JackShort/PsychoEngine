//! An immutable catalog of sources and aliases with a lazy clip cache.
//! Validation resolves all references without synthesizing any PCM.
use super::{
    graph::{Graph, Plan},
    *,
};
use std::sync::Arc;

pub struct Clip {
    pub samples: Vec<Vec2>,
    pub levels: Levels,
    pub digest: String,
    /// Greatest amplitude from each `STRIDE` frames to the end.
    rest: Vec<f32>,
}
const STRIDE: usize = 1024;
impl Clip {
    pub(super) fn new(samples: Vec<Vec2>, levels: Levels) -> Self {
        let digest = crate::digest(bytemuck::cast_slice(&samples));
        let peaks = samples.chunks(STRIDE).map(|c| c.iter().fold(0f32, |m, v| m.max(v.abs().max_element())));
        let mut rest = peaks.collect::<Vec<_>>();
        for i in (1..rest.len()).rev() {
            rest[i - 1] = rest[i - 1].max(rest[i])
        }
        Self {
            rest,
            samples,
            levels,
            digest,
        }
    }
    /// The greatest amplitude still to come at a position. A resampler
    /// reads a few frames before it.
    pub(super) fn after(&self, frame: f64) -> f32 {
        self.rest.get((frame as usize).saturating_sub(16) / STRIDE).copied().unwrap_or(0.)
    }
    pub fn interleaved(&self) -> &[f32] {
        bytemuck::cast_slice(&self.samples)
    }
    pub fn report(&self) -> Value {
        json!({"rate":RATE,"frames":self.samples.len(),"channels":2,"digest":self.digest,"levels":self.levels})
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub graph: String,
    pub bus: Bus,
    pub pitch: f32,
    pub gain: f32,
    pub range: f32,
    pub priority: u8,
    pub duck: bool,
    #[serde(skip_serializing_if = "Emitter::is_default")]
    pub spatial: Emitter,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Alias {
    graph: String,
    bus: Option<Bus>,
    gain: Option<f32>,
    pitch: Option<f32>,
    range: Option<f32>,
    priority: Option<u8>,
    duck: Option<bool>,
    caption: Option<crate::caption::Caption>,
    caption_ms: Option<u32>,
    rise: Option<f32>,
    #[serde(default)]
    spatial: Emitter,
}
impl Alias {
    fn resolve(&self, plans: &BTreeMap<String, Arc<Plan>>, bed: Option<Bus>) -> Result<Binding> {
        let source = &plans
            .get(&self.graph)
            .ok_or_else(|| format!("no graph named {}", self.graph))?
            .spec;
        let bus = bed.or(self.bus).unwrap_or(source.bus);
        let gain = self.gain.unwrap_or(1.);
        let pitch = self.pitch.unwrap_or(1.);
        let range = self.range.unwrap_or(source.range);
        let priority = self
            .priority
            .or(source.priority)
            .unwrap_or_else(|| bus.priority());
        if !(0.0..=3.).contains(&gain)
            || !(0.22..=4.).contains(&pitch)
            || !(0.1..=10000.).contains(&range)
            || priority > 5
            || self.caption.as_ref().is_some_and(|c| c.validate().is_err())
            || self.caption_ms.is_some_and(|v| v > 60000)
            || self
                .rise
                .is_some_and(|v| bed.is_none() || !(-1.0..=3.).contains(&v))
            || (bed.is_some() && self.bus.is_some_and(|b| b != bus))
        {
            return Err(format!(
                "invalid gain, pitch, range, priority, caption or loop options for {}",
                self.graph
            ));
        }
        self.spatial.validate()?;
        Ok(Binding {
            graph: self.graph.clone(),
            bus,
            gain,
            pitch,
            range,
            priority: if bed.is_some() { 5 } else { priority },
            duck: self.duck.unwrap_or(bus == Bus::Dialogue),
            spatial: self.spatial.over(&source.spatial),
        })
    }
}
#[derive(Serialize)]
pub(super) struct Bed {
    pub name: String,
    pub binding: Binding,
    pub rise: f32,
}
pub struct Bank {
    pub routing: Routing,
    pub bindings: BTreeMap<String, Binding>,
    pub(super) beds: Vec<Bed>,
    pub(super) plans: BTreeMap<String, Arc<Plan>>,
    pub parameters: BTreeMap<String, Parameter>,
    cache: BTreeMap<String, Arc<Clip>>,
    pub(super) limits: crate::ResolvedAssetBudgets,
}
fn alias(value: &Value, path: &str) -> Result<Alias> {
    serde_json::from_value(value.clone()).map_err(|e| format!("{path}: {e}"))
}
impl Bank {
    pub fn compile(audio: &Value) -> Result<Self> {
        let audio = &*linked_config(audio)?;
        let parameters = parameters(audio)?;
        let routing: Routing = audio
            .get("graphMix")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()
            .map_err(|e| format!("audio.graphMix: {e}"))?
            .unwrap_or_default();
        if !(1..=MAX_VOICES).contains(&routing.voices)
            || !routing.gains.valid()
            || !(0.0..=1.).contains(&routing.duck)
        {
            return Err(format!("audio.graphMix accepts 1–{MAX_VOICES} simultaneous voices, master and bus gains 0–4 and duck 0–1"));
        }
        Zone::validate(&routing.zones)?;
        if let Some(spatial) = &routing.spatial {
            spatial.validate(&routing.zones)?
        }
        let mut plans = BTreeMap::new();
        let mut bindings = BTreeMap::new();
        let (mut samples, mut work) = (0, 0);
        if let Some(graphs) = audio.get("graphs") {
            let graphs = graphs
                .as_object()
                .ok_or("audio.graphs must be an object keyed by source name")?;
            if graphs.len() > MAX_GRAPHS {
                return Err(format!("audio.graphs exceeds {MAX_GRAPHS} sources"));
            }
            for (name, value) in graphs {
                if !valid_id(name) {
                    return Err(format!("invalid graph ID {name}"));
                }
                let spec: Graph = serde_json::from_value(value.clone())
                    .map_err(|e| format!("audio.graphs.{name}: {e}"))?;
                let plan = Plan::compile(spec, &parameters)
                    .map_err(|e| format!("audio.graphs.{name}: {e}"))?;
                samples += plan.samples;
                work += plan.work;
                if samples > MAX_FRAMES || work > MAX_WORK {
                    return Err(format!(
                        "audio graphs exceed bank budget ({samples}/{MAX_FRAMES} stereo frames, {work}/{MAX_WORK} processing units)"
                    ));
                }
                let bus = plan.spec.bus;
                plan.spec
                    .spatial
                    .validate()
                    .map_err(|e| format!("audio.graphs.{name}: {e}"))?;
                let priority = plan.spec.priority.unwrap_or_else(|| bus.priority());
                bindings.insert(
                    name.clone(),
                    Binding {
                        graph: name.clone(),
                        bus,
                        gain: 1.,
                        pitch: 1.,
                        range: plan.spec.range,
                        priority,
                        duck: bus == Bus::Dialogue,
                        spatial: plan.spec.spatial.clone(),
                    },
                );
                plans.insert(name.clone(), Arc::new(plan));
            }
        }
        if !routing.zones.is_empty() && plans.is_empty() {
            return Err("audio zones require at least one procedural graph".into());
        }
        if let Some(cues) = audio["cues"].as_object() {
            for (key, entry) in cues {
                if entry.get("graph").is_none() {
                    if plans.contains_key(key) {
                        return Err(format!(
                            "audio.cues.{key} would hide a graph with the same name"
                        ));
                    }
                    continue;
                }
                if !valid_id(key) {
                    return Err(format!("invalid cue ID {key}"));
                }
                let def = alias(entry, &format!("audio.cues.{key}"))?;
                if plans.contains_key(key) && key != &def.graph {
                    return Err(format!("audio.cues.{key} cannot shadow a different graph"));
                }
                bindings.insert(key.clone(), def.resolve(&plans, None)?);
            }
        }
        let mut beds = vec![];
        let mut add = |name: &str, entry: &Value, bus: Bus| -> Result<()> {
            if entry.get("graph").is_none() {
                return Ok(());
            }
            let a = alias(entry, &format!("audio.{name}"))?;
            let binding = a.resolve(&plans, Some(bus))?;
            if plans[&binding.graph].spec.continuous {
                return Err(format!(
                    "start continuous graph {} by cue and instance, automatic beds require finite graphs",
                    binding.graph
                ));
            }
            beds.push(Bed {
                name: name.into(),
                binding,
                rise: a.rise.unwrap_or(0.38),
            });
            Ok(())
        };
        if let Some(ambient) = audio["ambient"].as_array() {
            for (i, entry) in ambient.iter().enumerate() {
                add(&format!("ambient-{i}"), entry, Bus::Ambient)?;
            }
        } else {
            add("ambient-0", &audio["ambient"], Bus::Ambient)?
        }
        add("music", &audio["music"], Bus::Music)?;
        if beds.len() > routing.voices {
            return Err("graphMix.voices must accommodate all looping graphs".into());
        }
        Ok(Self {
            plans,
            parameters,
            bindings,
            beds,
            routing,
            cache: BTreeMap::new(),
            limits: Default::default(),
        })
    }
    pub fn is_continuous(&self, id: &str) -> bool {
        self.bindings
            .get(id)
            .and_then(|b| self.plans.get(&b.graph))
            .is_some_and(|p| p.spec.continuous)
    }
    pub fn zones(&self) -> &[Zone] {
        &self.routing.zones
    }
    pub fn has_streams(&self) -> bool {
        self.plans.values().any(|p| p.spec.continuous)
    }
    pub fn has_graphs(&self) -> bool {
        !self.plans.is_empty()
    }
    pub fn clip(&mut self, name: &str) -> Result<Arc<Clip>> {
        if let Some(c) = self.cache.get(name) {
            return Ok(c.clone());
        }
        let plan = self
            .plans
            .get(name)
            .ok_or_else(|| format!("unknown graph {name}"))?;
        let clip = plan.clip().map_err(|e| format!("graph {name}: {e}"))?;
        self.cache.insert(name.to_string(), clip.clone());
        Ok(clip)
    }
    /// Give a finite graph the clip another bank of this config baked.
    pub fn adopt(&self, name: &str, samples: &[f32]) -> Result<()> {
        let plan = self.plans.get(name).ok_or_else(|| format!("unknown graph {name}"))?;
        plan.adopt(samples).map_err(|e| format!("graph {name}: {e}"))
    }
    pub fn inspect(&self) -> Value {
        let graphs=self.plans.iter().map(|(name,plan)|{
            let g=&plan.spec;
            json!({"id":name,"bus":g.bus,"frames":plan.samples,"duration":g.duration,"continuous":g.continuous,"unitsPerSample":plan.live_cost,"delayFrames":plan.delay_frames,"nodes":g.nodes.len(),
                "bytes":plan.samples*8,"processingUnits":plan.work,
                "order":plan.order.iter().map(|&j|&g.nodes[j].id).collect::<Vec<_>>(),
                "clip":self.cache.get(name).map(|c|c.report())})
        }).collect::<Vec<_>>();
        let mut report = json!({"rate":RATE,"channels":2,"samplesPerTick":TICK,"graphs":graphs,"bindings":self.bindings,
            "loops":self.beds,"parameters":self.parameters,"graphMix":self.routing,"bytes":self.plans.values().map(|p|p.samples*8).sum::<u32>(),
            "impulseBytes":if self.routing.zones.is_empty(){0}else{zone::IMPULSE_FRAMES*16},
            "limits":{"graphs":MAX_GRAPHS,"voices":MAX_VOICES,"nodesPerGraph":MAX_NODES,"frames":MAX_FRAMES,
                "maxStreamUnits":super::continuous::MAX_STREAM_COST,"maxStreamBlock":super::continuous::MAX_BLOCK,"secondsPerGraph":3600,"processingUnits":MAX_WORK,"mixFrames":MAX_SAMPLES,"events":MAX_EVENTS}});
        if let Some(samples) = self.sample_summary() {
            report["samples"] = samples
        }
        report
    }
}
