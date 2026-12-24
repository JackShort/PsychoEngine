//! Plugins offer DSP nodes as checked graph libraries (`SimPlugin::dsp_library`).
//! Linking replaces each such node by plain nodes, so they run through the same
//! engine processors as locally authored ones and no plugin code runs on an
//! audio thread.
use super::graph::{Control, Graph, Plan};
use super::*;
use std::borrow::Cow;
pub const DSP_VERSION: u32 = 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    version: u32,
    nodes: BTreeMap<String, Definition>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    #[serde(default)]
    inputs: Vec<String>,
    #[serde(default)]
    controls: BTreeMap<String, Parameter>,
    nodes: Vec<Value>,
    output: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    plugin: String,
    node: String,
    #[serde(default)]
    inputs: BTreeMap<String, String>,
    #[serde(default)]
    controls: BTreeMap<String, Value>,
}

fn socket(value: &mut Value, wires: &BTreeMap<String, String>) -> Result<()> {
    let key = value.as_str().ok_or("DSP node edge must be a local name")?;
    let id = wires
        .get(key)
        .ok_or_else(|| format!("DSP body references undeclared input or node {key}"))?;
    *value = json!(id);
    Ok(())
}
fn body(
    def: &Definition,
    wires: &BTreeMap<String, String>,
    controls: &BTreeMap<String, Value>,
) -> Result<Vec<Value>> {
    let mut used = BTreeSet::new();
    let mut expanded = def.nodes.clone();
    for row in &mut expanded {
        let obj = row
            .as_object_mut()
            .ok_or("DSP body must contain graph nodes")?;
        if obj.get("type").and_then(Value::as_str) == Some("plugin") {
            return Err("DSP library bodies cannot nest plugin nodes".into());
        }
        // A sample names a file of the project, which a library cannot know.
        if obj.get("type").and_then(Value::as_str) == Some("sample") {
            return Err("DSP library bodies cannot read samples".into());
        }
        for (key, value) in obj {
            match key.as_str() {
                "id" | "input" | "a" | "b" => socket(value, wires)?,
                "modulator" if !value.is_null() => socket(value, wires)?,
                "inputs" => {
                    for wire in value.as_array_mut().ok_or("mix.inputs must be a list")? {
                        socket(wire, wires)?
                    }
                }
                _ => {
                    if let Some(control) = value.get("control").and_then(Value::as_str) {
                        if value.as_object().is_none_or(|o| o.len() != 1) {
                            return Err("a DSP control reference contains only control".into());
                        }
                        used.insert(control.to_string());
                        *value = controls
                            .get(control)
                            .ok_or_else(|| format!("undeclared DSP control {control}"))?
                            .clone();
                    }
                }
            }
        }
    }
    if used.len() != controls.len() {
        return Err("unused DSP control".into());
    }
    Ok(expanded)
}
fn identity(def: &Definition) -> Result<BTreeMap<String, String>> {
    let mut ids = BTreeMap::new();
    for name in def
        .inputs
        .iter()
        .map(String::as_str)
        .chain(def.nodes.iter().map(|n| n["id"].as_str().unwrap_or("")))
    {
        if !valid_id(name) || ids.insert(name.into(), name.into()).is_some() {
            return Err(format!("duplicate or invalid DSP name {name}"));
        }
    }
    if !ids.contains_key(&def.output) || def.inputs.contains(&def.output) {
        return Err("DSP output must name a body node".into());
    }
    Ok(ids)
}
fn check(def: &Definition) -> Result<()> {
    if !(1..=24).contains(&def.nodes.len()) || def.controls.len() > 8 || def.inputs.len() > 8 {
        return Err("DSP definitions allow 1–24 body nodes, up to 8 inputs and 8 controls".into());
    }

    let wires = identity(def)?;
    let mut controls = BTreeMap::new();
    for (key, p) in &def.controls {
        if !valid_id(key) || p.smooth_ms != 0. {
            return Err(
                "DSP controls require a valid name, smoothing belongs on audio.parameters".into(),
            );
        }
        p.validate()?;
        controls.insert(key.clone(), json!({"parameter":key}));
    }
    let mut nodes = def
        .inputs
        .iter()
        .map(|id| json!({"id":id,"type":"oscillator","hz":0}))
        .collect::<Vec<_>>();
    nodes.extend(body(def, &wires, &controls)?);
    let spec: Graph =
        serde_json::from_value(json!({"continuous":true,"nodes":nodes,"output":def.output}))
            .map_err(|e| e.to_string())?;
    Plan::compile(spec, &def.controls)?;
    Ok(())
}
fn parse(raw: &Value) -> Result<Library> {
    let lib: Library = serde_json::from_value(raw.clone()).map_err(|e| e.to_string())?;
    if lib.version != DSP_VERSION || lib.nodes.is_empty() {
        return Err("a DSP library requires version 1 and at least 1 node definition".into());
    }
    for (name, def) in &lib.nodes {
        if !valid_id(name) {
            return Err(format!("invalid DSP node name {name}"));
        }
        check(def).map_err(|e| format!("DSP library node {name}: {e}"))?
    }
    Ok(lib)
}

fn expand(
    graph: &mut Value,
    params: &BTreeMap<String, Parameter>,
    libs: &BTreeMap<String, Library>,
) -> Result<()> {
    let continuous = graph["continuous"].as_bool().unwrap_or(false);
    let infer = graph["output"].is_null();
    let output = graph["output"].as_str().map(str::to_string);
    let Some(list) = graph.get_mut("nodes").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    if !list.iter().any(|v| v["type"] == "plugin") {
        return Ok(());
    }
    if list.len() > MAX_NODES {
        return Err(format!("graph exceeds {MAX_NODES} nodes"));
    }
    let mut reserved = BTreeSet::new();
    for node in list.iter() {
        let id = node["id"].as_str().ok_or("each node needs an id")?;
        if !valid_id(id) || !reserved.insert(id.to_string()) {
            return Err(format!("duplicate or invalid node id {id}"));
        }
    }
    if output.is_some_and(|k| !reserved.contains(&k)) {
        return Err("unknown graph output".into());
    }
    let last = list.last().expect("plugin").get("id").unwrap().clone();
    let mut avoid = reserved.clone();
    for n in list.iter() {
        for key in ["input", "a", "b", "modulator"] {
            if let Some(id) = n[key].as_str() {
                avoid.insert(id.to_string());
            }
        }
        if let Some(ids) = n["inputs"].as_array() {
            avoid.extend(ids.iter().filter_map(Value::as_str).map(str::to_string));
        }
    }
    let mut seq = 0;
    let mut result = Vec::new();
    for node in std::mem::take(list) {
        if node["type"] != "plugin" {
            result.push(node);
            continue;
        }
        let call: Call = serde_json::from_value(node).map_err(|e| e.to_string())?;
        let lib = libs.get(&call.plugin).ok_or_else(|| {
            format!(
                "node {} comes from the plugin {}, which this build does not have or which offers no DSP nodes",
                call.id, call.plugin
            )
        })?;
        let def = lib.nodes.get(&call.node).ok_or_else(|| {
            let known = lib.nodes.keys().cloned().collect::<Vec<_>>().join(", ");
            format!("the plugin {} has no DSP node {}, choose from {known}", call.plugin, call.node)
        })?;
        if call.kind != "plugin"
            || call.inputs.len() != def.inputs.len()
            || def
                .inputs
                .iter()
                .any(|key| !call.inputs.get(key).is_some_and(|v| reserved.contains(v)))
            || call
                .controls
                .keys()
                .any(|key| !def.controls.contains_key(key))
        {
            return Err(format!(
                "{} requires the declared inputs and only declared controls",
                call.id
            ));
        }

        if result.len() + def.nodes.len() > MAX_NODES {
            return Err(format!("expanded graph exceeds {MAX_NODES} nodes"));
        }
        let mut controls = call.controls;
        for (name, p) in &def.controls {
            let control = controls
                .entry(name.clone())
                .or_insert_with(|| json!(p.default));
            let mut c: Control =
                serde_json::from_value(control.clone()).map_err(|e| e.to_string())?;
            c.bind(continuous, params)?;
            c.check(name, p.min, p.max, u32::MAX)?;
        }
        let mut wires = call.inputs;
        for row in &def.nodes {
            let id = row["id"].as_str().expect("validated");
            let resolved = if id == def.output {
                call.id.clone()
            } else {
                loop {
                    seq += 1;
                    let key = format!("oeDsp{seq}");
                    if avoid.insert(key.clone()) {
                        break key;
                    }
                }
            };
            wires.insert(id.to_string(), resolved);
        }
        result.extend(body(def, &wires, &controls)?);
    }
    if result.len() > MAX_NODES {
        return Err(format!("expanded graph exceeds {MAX_NODES} nodes"));
    }
    *list = result;
    if infer {
        graph["output"] = last
    }
    Ok(())
}

/// The names of the plugins whose DSP nodes the graphs of `audio` use.
pub fn dsp_plugins(audio: &Value) -> BTreeSet<&str> {
    let graphs = audio["graphs"].as_object().into_iter().flat_map(|m| m.values());
    graphs
        .filter_map(|g| g["nodes"].as_array())
        .flatten()
        .filter(|n| n["type"] == "plugin")
        .map(|n| n["plugin"].as_str().unwrap_or_default())
        .collect()
}

/// Replace the nodes of `libraries` by plain ones.
pub fn link_libraries(audio: &Value, libraries: &BTreeMap<String, Value>) -> Result<Value> {
    let params = parameters(audio)?;
    let libs = libraries
        .iter()
        .map(|(k, v)| parse(v).map(|lib| (k.clone(), lib)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut out = audio.clone();
    if let Some(graphs) = out.get_mut("graphs").and_then(Value::as_object_mut) {
        if graphs.len() > MAX_GRAPHS {
            return Err("too many audio graphs".into());
        }
        for (name, graph) in graphs {
            expand(graph, &params, &libs).map_err(|e| format!("audio.graphs.{name}: {e}"))?;
        }
    }
    Ok(out)
}
/// Link with the libraries of the plugins in this build. `Bank::compile` does it
/// too, so every player hears the same from the text of the project.
pub fn linked_config(audio: &Value) -> Result<Cow<'_, Value>> {
    let used = dsp_plugins(audio);
    if used.is_empty() {
        return Ok(Cow::Borrowed(audio));
    }
    let registry = crate::plugin::global_sim_registry();
    let libraries = used
        .into_iter()
        .filter_map(|id| Some((id.to_string(), registry.get(id)?.dsp_library()?)))
        .collect();
    link_libraries(audio, &libraries).map(Cow::Owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn library() -> Value {
        json!({"version":1,"nodes":{
          "voice":{"inputs":["dry"],"controls":{"level":{"min":0,"max":1,"default":0.1}},
            "nodes":[{"id":"out","type":"gain","input":"pre","gain":{"control":"level"}},
                     {"id":"pre","type":"gain","input":"dry","gain":0.5}],
            "output":"out"}
        }})
    }
    fn config() -> Value {
        json!({"parameters":{"pressure":{"min":0,"default":0.4,"max":1}},
        "graphs":{"first":{"continuous":true,"nodes":[
         {"type":"oscillator","id":"oeDsp1","hz":200},
         {"type":"plugin","id":"fx","plugin":"fixture","node":"voice",
            "inputs":{"dry":"oeDsp1"},"controls":{"level":{"parameter":"pressure"}}},
         {"type":"plugin","id":"end","plugin":"fixture","node":"voice","inputs":{"dry":"fx"}}
        ]}}})
    }
    #[test]
    fn scoped_node_expansion_preserves_original_output_and_rejects_malformed_calls() {
        let libs = BTreeMap::from([("fixture".to_string(), library())]);
        let mut graph = config();
        let linked = link_libraries(&graph, &libs).unwrap();
        let g = &linked["graphs"]["first"];
        assert_eq!(g["nodes"].as_array().unwrap().len(), 5);
        assert_eq!(g["output"], "end");
        assert_eq!(g["nodes"][2]["input"], "oeDsp1");
        assert_eq!(g["nodes"][3]["gain"], 0.1_f32);
        let bank = Bank::compile(&linked).unwrap();
        assert!(bank.is_continuous("first"));
        let missing = Bank::compile(&graph).err().unwrap();
        assert!(missing.contains("audio.graphs.first") && missing.contains("plugin fixture"), "{missing}");
        graph["parameters"]["pressure"]["max"] = json!(1.1);
        assert!(link_libraries(&graph, &libs).is_err());
        let mut graph = config();
        graph["graphs"]["first"]["nodes"][1]["inputs"]["bad"] = json!("oeDsp1");
        assert!(link_libraries(&graph, &libs).is_err());
    }

    #[test]
    fn reject_recursion_free_wires_unbounded_controls_and_version_skew() {
        for (pointer, bad) in [
            ("/version", json!(2)),
            ("/nodes/voice/output", json!("dry")),
            ("/nodes/voice/nodes/0/type", json!("plugin")),
            ("/nodes/voice/nodes/1/input", json!("outside")),
            ("/nodes/voice/nodes/0/gain", json!({"control":"missing"})),
            ("/nodes/voice/controls/level/max", json!(10000)),
        ] {
            let mut library = library();
            *library.pointer_mut(pointer).unwrap() = bad;
            assert!(parse(&library).is_err(), "{pointer}");
        }
    }
}
