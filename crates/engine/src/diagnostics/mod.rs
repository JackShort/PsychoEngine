//! A single read-only WebGPU observation, bound to a sealed replay and frame.
//! The harness keeps PNG displays separate from lossless numeric evidence.
use super::*;
use std::path::Path;

mod buffer;
pub(crate) mod guide;
mod measure;
pub mod layers;
mod preview;
mod request;
mod sheet;
mod views;

const BUDGET: usize = 1024 * 1024 * 1024;
/// Active local lights are prioritized into renderer clusters while allowing
/// dense scenes up to 65,536 diagnostic lights.
const MAX_LOCAL_LIGHTS: usize = 65_536;
/// Maximum diagnostic viewport width/height (16K 2D texture dimension).
const MAX_DIM: u32 = 16384;
const FLOATS: &[&str] = &[
    "color", "direct", "indirect", "specular", "shadow", "albedo", "bounce", "emission", "fog",
    "normals", "material", "velocity", "localRadiance", "airVisibility", "skin", "cloud",
    "uv", "position", "geomNormals", "tangents", "bitangents", "tangentSign", "backfaces", "matcap",
];
/// Views drawn from another buffer: see [`views::buffer_of`].
const DERIVED: &[&str] = &["roughness", "metallic", "ao", "uvChecker"];
const OVERLAYS: &[&str] = &[
    "bounds",
    "colliders",
    "skeleton",
    "joints",
    "navigation",
    "shadowCasters",
];
const SIGHT: &[&str] = &["depth", "deviceDepth", "ids", "materialIds"];

pub(super) fn request(db: &Db, s: &Session, revision: &str, input: &mut Value) -> Result<()> {
    request::prepare(db, s, revision, input)
}
pub(super) fn buffer(db: &Db, a: &Value) -> Result<Value> {
    buffer::read(db, a)
}
pub(super) fn sheet(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    sheet::assemble(db, s, a)
}

fn stamp(out: &Value, input: &Value) -> Value {
    let replay = &out["replay"];
    let recording = input["args"]
        .get("recordingDigest")
        .unwrap_or(&replay["integrity"]);
    let origin = world::fingerprint(&(&out["build"], recording, &input["args"]["run"]));
    json!({"build":out["build"],"revision":input["revision"],"run":input["args"]["run"],
        "replay":format!("review_{}",&origin[..24]),"recording":recording,"digest":replay["digest"],
        "tick":out["tick"],"frame":out["presentation"]["frame"],"viewport":out["viewport"],"profile":out["profile"],
        "alpha":out["sampling"]["alpha"],"scene":replay["scene"]})
}

pub(super) fn metadata(out: &Value, input: &Value, scope: &str, label: &str) -> Value {
    let frame = &out["frame"];
    let p = &out["presentation"];
    let mut result = json!({"operation":"view.diagnose","label":label,"scope":scope,
        "frameStamp":stamp(out,input),"subject":out["subject"],"build":out["build"],"revision":input["revision"],
        "profile":out["profile"],"browser":out["browser"],"adapter":out["adapter"],"module":out["module"],
        "seal":out["seal"],"harness":out["harness"],"probeModule":out["probeModule"],"platform":out["platform"],
        "camera":out["camera"],"tick":out["tick"],"width":p["width"],"height":p["height"],"debug":0,
        "matrix":p["matrix"],"inverse":p["inverse"],"exposure":frame["exposure"],"sampling":out["sampling"],
        "digest":out["replay"]["digest"],"inputs":out["replay"]["integrity"],"measurement":buffer::source(label)});
    // Hash the submitted pose before enriching joints with front-depth values.
    let pose = out
        .get("poseDigest")
        .cloned()
        .unwrap_or_else(|| pose_digest(out));
    result["poseDigest"] = pose;
    result["residency"] = json!(world::fingerprint(&(
        &frame["materials"],
        &frame["geometry"]["resident"],
        &p["drawGroups"]
    )));
    if OVERLAYS.contains(&label) || label == "wireframe" {
        result["xray"] = json!(input["args"].flag("xray"))
    }
    if label == "navigation" {
        result["navigation"] = input["args"]["navigation"].clone()
    }
    if label == "bounds" {
        result["groundY"] = input["args"]["groundY"].clone()
    }
    if label == "shadowCasters" && input["args"].get("shadowHighlight").is_some() {
        result["shadowHighlight"] = input["args"]["shadowHighlight"].clone()
    }
    // Hold the channel and scope out of the shared-frame key. A sight mask
    // must be reusable by the sibling color, shading and fragment channels.
    result["conditions"] = json!(world::fingerprint(&(
        &out["build"],
        &out["profile"],
        &out["browser"],
        &out["adapter"],
        &out["viewport"],
        &out["camera"],
        &out["sampling"],
        &out["replay"]["integrity"],
        &out["presentation"],
        &result["poseDigest"],
        &result["residency"]
    )));
    if label == "presented" {
        result["measurement"] = json!(if out["runner"] == "native" {
            "Actual WebGPU presentation captured by the native renderer without UI"
        } else {
            "Actual WebGPU presentation captured by the browser without UI"
        });
    }
    result
}

fn pose_digest(out: &Value) -> Value {
    json!(world::fingerprint(&(
        &out["replay"]["digest"],
        &out["pose"]["joints"],
        &out["pose"]["bounds"]
    )))
}

pub(super) fn compare_conditions(
    l: &Value,
    r: &Value,
    mismatches: &mut Vec<&'static str>,
) -> Value {
    if l["operation"] != "view.diagnose" && r["operation"] != "view.diagnose" {
        return Value::Null;
    }
    for key in [
        "operation",
        "build",
        "revision",
        "module",
        "adapter",
        "browser",
        "platform",
        "harness",
        "probeModule",
        "inputs",
        "digest",
        "matrix",
        "exposure",
        "previewStops",
        "sampling",
        "poseDigest",
        "residency",
        "subject",
        "xray",
        "navigation",
        "groundY",
        "shadowHighlight",
        "depthRange",
    ] {
        if l[key] != r[key] {
            mismatches.push(key)
        }
    }
    if mismatches.is_empty() && l["conditions"] != r["conditions"] {
        mismatches.push("conditions")
    }
    json!({"left":l["scope"],"right":r["scope"],"paired":l["scope"]!=r["scope"]&&mismatches.is_empty()})
}

struct Observation<'a> {
    db: &'a Db,
    path: &'a Path,
    input: &'a Value,
    blobs: &'a mut Vec<Blob>,
    width: u32,
    height: u32,
    remaining: usize,
}
impl Observation<'_> {
    fn raw(&mut self, scope: &str, key: &str, item: &Value) -> Result<Vec<u8>> {
        let kind = buffer::Kind::of(key)?;
        let n = self.width as usize * self.height as usize * kind.stride();
        ensure!(
            n <= self.remaining && item["bytes"] == n,
            "diagnostic byte budget or size mismatch"
        );
        self.remaining -= n;
        let name = format!("{scope}-{key}.raw");
        ensure!(item["file"] == name, "unexpected diagnostic filename");
        let file = project::local(self.path, &name)?;
        ensure!(
            fs::metadata(&file)?.len() == n as u64,
            "diagnostic payload has the wrong size"
        );
        Ok(fs::read(file)?)
    }
    fn buffer(&mut self, out: &mut Value, scope: &str, key: &str, raw: &[u8]) -> Result<()> {
        let kind = buffer::Kind::of(key)?;
        let mut m = metadata(out, self.input, scope, key);
        m["channels"] = json!(kind.names(key));
        m["pixelFormat"] = json!(kind.format());
        m["stride"] = json!(kind.stride());
        m["layout"] = json!("top-left, rows then columns, little-endian, no padding");
        m["compression"] = json!("zlib");
        m["uncompressedBytes"] = json!(raw.len());
        if key != "sight" {
            m["sight"] = out["buffers"][scope]["sight"].clone()
        }
        let data = miniz_oxide::deflate::compress_to_vec_zlib(raw, 3);
        let blob = Blob::make(self.db, buffer::MIME, &data, m)?;
        out["buffers"][scope][key] = json!(blob.id);
        self.blobs.push(blob);
        Ok(())
    }
    fn image(
        &mut self,
        out: &mut Value,
        scope: &str,
        key: &str,
        rgba: &[u8],
        buffer: &str,
    ) -> Result<()> {
        let mut m = metadata(out, self.input, scope, key);
        if let Some(stops) = self.input["args"]["previewStops"].get(key) {
            m["previewStops"] = stops.clone();
        }
        m["display"] = json!(preview::description(key));
        if key == "depth" {
            m["depthRange"] = out["depthRange"].clone();
        }
        m["buffer"] = out["buffers"][scope][buffer].clone();
        let png = preview::png_bytes(self.width, self.height, rgba)?;
        let blob = Blob::make(self.db, "image/png", &png, m)?;
        out["captures"][format!("{scope}-{key}")] = json!(blob.id);
        self.blobs.push(blob);
        Ok(())
    }
    fn scope(
        &mut self,
        out: &mut Value,
        scope: &str,
        files: &Value,
        background: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        let context = scope == "context";
        let sight = self.raw(scope, "sight", &files["sight"])?;
        self.buffer(out, scope, "sight", &sight)?;
        measure::coverage(out, scope, &sight, self.width);
        if context {
            measure::pose(out, &sight, self.width, self.height);
            let range = &out["measurements"]["context"]["axialMetres"];
            out["depthRange"] = self.input["args"]
                .get("depthRange")
                .cloned()
                .unwrap_or_else(|| {
                    let near = range[0].as_f64().unwrap_or(0.07);
                    let far = range[1].as_f64().unwrap_or(490.);
                    json!([near * 0.98, far * 1.02])
                });
        }
        let range: [f32; 2] = serde_json::from_value(out["depthRange"].clone())?;
        let exposure = out["frame"]["exposure"].as_f64().unwrap_or(1.) as f32;
        let asked = if self.input["args"]["views"].is_array() { "views" } else { "passes" };
        let mut keys = self.input["args"][asked]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if context {
            for overlay in self.input["args"]["overlays"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
            {
                if out["overlays"][overlay]["available"] == true {
                    keys.push(overlay)
                }
            }
        }
        // Build the base image first, independent of requested channel order.
        // Views of one buffer follow each other.
        keys.sort_by_key(|&k| (k != "color", views::buffer_of(k), views::buffer_of(k) != k));
        let mut color = None;
        let mut held: Option<(String, Vec<u8>)> = None;
        for key in keys {
            if SIGHT.contains(&key) {
                out["buffers"][scope][key] = out["buffers"][scope]["sight"].clone();
                let rgba = preview::render(key, &sight, buffer::Kind::Sight, self.width, exposure, range, &|_| true, None);
                self.image(out, scope, key, &rgba, "sight")?;
                continue;
            }
            let from = views::buffer_of(key);
            // Roughness, metalness and occlusion are read once.
            if held.as_ref().is_none_or(|(name, _)| name != from) {
                let raw = self.raw(scope, from, &files[from])?;
                self.buffer(out, scope, from, &raw)?;
                held = Some((from.to_owned(), raw));
            }
            let raw = &held.as_ref().unwrap().1;
            out["buffers"][scope][key] = out["buffers"][scope][from].clone();
            let stops = self.input["args"]["previewStops"][key]
                .as_f64()
                .unwrap_or(0.) as f32;
            let rgba = preview::render(
                key,
                raw,
                buffer::Kind::of(from)?,
                self.width,
                exposure * stops.exp2(),
                range,
                &|_| true,
                background.or(color.as_deref()),
            );
            self.image(out, scope, key, &rgba, from)?;
            if key == "color" {
                measure::tone(out, scope, &rgba, &sight);
                color = Some(rgba);
            } else if key == "cost" {
                measure::cost(out, scope, raw, &sight)
            }
        }
        Ok(sight)
    }
}

pub(super) fn process(
    db: &Db,
    path: &Path,
    input: &Value,
    out: &mut Value,
    blobs: &mut Vec<Blob>,
) -> Result<()> {
    let w = input["args"].int("width", 0)?;
    let h = input["args"].int("height", 0)?;
    ensure!(
        out["presentation"]["width"] == w
            && out["presentation"]["height"] == h
            && out["tick"] == out["presentation"]["tick"],
        "diagnostic viewport or tick differs from the presentation"
    );
    let present = blobs
        .iter()
        .find(|b| out["captures"]["presented"] == b.id)
        .context("missing presented frame")?;
    let image = Image::decode(&fs::read(file(db, &present.digest)?)?)?;
    ensure!(image.w == w && image.h == h, "presented PNG size mismatch");
    out["frameStamp"] = stamp(out, input);
    out["poseDigest"] = pose_digest(out);
    let files = out
        .as_object_mut()
        .unwrap()
        .remove("readbacks")
        .context("missing diagnostic buffers")?;
    let mut observation = Observation {
        db,
        path,
        input,
        blobs,
        width: w,
        height: h,
        remaining: BUDGET,
    };
    let context = observation.scope(
        out,
        "context",
        &files["context"],
        Some(bytemuck::cast_slice(&image.pixels)),
    )?;
    if input["args"].flag("isolate") {
        let subject = observation.scope(out, "isolated", &files["isolated"], None)?;
        measure::visibility(out, input, &context, &subject, w)?;
    } else {
        out["visibility"] = json!({"available":false,"reason":"Choose an entity and request isolation to measure projected coverage"});
    }
    out["draws"] = out["presentation"]["drawGroups"].clone();
    out["summary"] = json!({"source":"sealed build, independent WebGPU replay","digest":out["replay"]["digest"],
        "unchanged":out["unchanged"].as_object().is_some_and(|map|map.values().all(|v|v==true)),
        "drawSource":"current visible geometry submissions including indirect terrain, before per-fragment isolation",
        "submissions":out["submissions"]["count"],"omittedSubmissions":out["submissions"]["omitted"],
        "geometry":out["pose"]["source"],"poseUnavailable":out["pose"]["reason"],
        "jointSource":out["pose"]["jointSource"],"jointUnavailable":out["pose"]["jointUnavailable"],
        "jointRowsOmitted":out["pose"]["jointRowsOmitted"],"colliders":out["physics"]["shapeCount"],
        "readbackBytes":BUDGET-observation.remaining,"selectedGeometryBytes":out["pose"]["geometryReadBytes"],
        "navigation":out["navigation"].as_object().map(|n|n.iter().filter(|(k,_)|k.as_str()!="walkableRows"&&k.as_str()!="path").map(|(k,v)|(k.clone(),v.clone())).collect::<serde_json::Map<_,_>>()),
        "convention":"nearest alpha-tested geometry, including transparent surfaces that pass coverage. The presented frame additionally includes the sky, effects and image formation."});
    Ok(())
}

pub(super) fn summary(out: &Value, summary: &mut Value) {
    for k in [
        "frameStamp",
        "camera",
        "visibility",
        "groundGap",
        "jointCount",
        "subject",
        "unchanged",
        "notices",
        "draws",
        "depthRange",
        "measurements",
        "overlays",
        "buffers",
        "errors",
    ] {
        if let Some(v) = out.get(k) {
            if v.to_string().len() <= 32768 {
                summary[k] = v.clone()
            }
        }
    }
    if let Some(rows) = out["occluders"].as_array() {
        summary["occluders"] = json!(rows.iter().take(16).collect::<Vec<_>>())
    }
    // As a picture without passes tells it: one entry for each view.
    if out["sampling"]["streamedCells"].is_object() {
        summary["streamedCells"] = json!([out["sampling"]["streamedCells"]]);
    }
    if out["continuity"]["summary"].is_object() {
        summary["rosterSummary"] = out["continuity"]["summary"].clone();
    }
    if let Some(info)=out["refinement"].as_object(){
        summary["refinement"]=Value::Object(info.iter()
            .filter(|(k,_)|!matches!(k.as_str(),"clusters"|"pages"))
            .map(|(k,v)|(k.clone(),v.clone())).collect());
    }
    if let Some(frame)=out.get("frame").and_then(Value::as_object){
        let mut forward=serde_json::Map::new();
        for key in ["opaqueTriangles","overdraw","localLightShadowModes","sunCascadeRefresh","timing"]{
            if let Some(v)=frame.get(key){
                forward.insert(key.to_string(),v.clone());
            }
        }
        if !forward.is_empty(){
            summary["forwardStats"]=Value::Object(forward);
        }
        if let Some(attr)=frame.get("sunShadowAttribution").and_then(Value::as_object){
            let cascades=attr.get("cascades").and_then(Value::as_array).map(|list|{
                list.iter().map(|c|{
                    let top=c["rows"].as_array().map(|rows|rows.iter().take(3).map(|r|json!({
                        "rowId":r["rowId"],"source":r["source"],"asset":r["asset"],"lod":r["lod"],
                        "bucket":r["bucket"],"instanceCount":r["instanceCount"],
                        "submittedTriangles":r["submittedTriangles"],"cascadeShare":r["cascadeShare"],
                        "reasons":r["reasons"]
                    })).collect::<Vec<_>>()).unwrap_or_default();
                    json!({
                        "name":c["name"],"action":c["action"],"redrawn":c["redrawn"],
                        "refreshReasons":c["refreshReasons"],"gpuMs":c["gpuMs"],
                        "submittedTriangles":c["submittedTriangles"],"staticTriangles":c["staticTriangles"],
                        "dynamicTriangles":c["dynamicTriangles"],"rowCount":c["rows"].as_array().map_or(0,Vec::len),
                        "topCasters":top
                    })
                }).collect::<Vec<_>>()
            }).unwrap_or_default();
            summary["shadowAttribution"]=json!({
                "frame":attr.get("frame"),
                "tick":attr.get("tick"),
                "windActive":attr.get("windActive"),
                "metricNote":attr.get("metricNote"),
                "totalSubmittedTriangles":attr.get("totalSubmittedTriangles"),
                "totalStaticTriangles":attr.get("totalStaticTriangles"),
                "totalDynamicTriangles":attr.get("totalDynamicTriangles"),
                "reconciliation":attr.get("reconciliation"),
                "cascades":cascades,
            });
        }
    }
}

pub(super) fn records(db: &Db, a: &Value) -> Result<Value> {
    let id = a.text("evidence")?;
    let out = report(db, id)?;
    ensure!(
        out["operation"] == "view.diagnose",
        "expected a view.diagnose report"
    );
    let table = a.text("table")?;
    let array = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let pairs = |v: &Value| {
        v.as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<Vec<_>>()
    };
    let mut rows = match table {
        "joints" | "bounds" => array(&out["pose"][table]),
        "colliders" | "constraints" => array(&out["physics"][table]),
        "navigation" => array(&out["navigation"]["walkableRows"])
            .into_iter()
            .enumerate()
            .map(|(row, cells)| json!({"row":row,"cells":cells}))
            .collect(),
        "path" => array(&out["navigation"]["path"]["points"])
            .into_iter()
            .enumerate()
            .map(|(index, point)| json!({"index":index,"point":point}))
            .collect(),
        "occluders" | "assets" => array(&out[table]),
        "submissions" => array(&out["submissions"]["rows"]),
        "labels" => pairs(&out["labels"])
            .into_iter()
            .map(|(tag, entity)| json!({"tag":tag.parse::<u32>().ok(),"entity":entity}))
            .collect(),
        "draws" => pairs(&out["draws"])
            .into_iter()
            .map(|(group, mut row)| {
                row["group"] = json!(group);
                row
            })
            .collect(),
        "actors" => array(&out["frame"]["cast"]["actors"]),
        "roster" | "contacts" | "batches" | "regions" => array(&out["continuity"][table]),
        "clusters" | "pages" => array(&out["refinement"][table]),
        "visuals" => array(&out["frame"]["geometry"]["visuals"]["audit"]),
        "shadowCascades" => array(&out["frame"]["sunShadowAttribution"]["cascades"])
            .into_iter()
            .map(|c| {
                json!({
                    "index": c["index"],
                    "name": c["name"],
                    "action": c["action"],
                    "redrawn": c["redrawn"],
                    "staticDrawn": c["staticDrawn"],
                    "dynamicDrawn": c["dynamicDrawn"],
                    "refreshReasons": c["refreshReasons"],
                    "gpuMs": c["gpuMs"],
                    "gpuTimingFrame": c["gpuTimingFrame"],
                    "submittedTriangles": c["submittedTriangles"],
                    "staticTriangles": c["staticTriangles"],
                    "dynamicTriangles": c["dynamicTriangles"],
                    "drawCount": c["drawCount"],
                    "instanceCount": c["instanceCount"],
                    "rowCount": c["rows"].as_array().map_or(0, Vec::len),
                })
            })
            .collect(),
        "shadowCasters" => array(&out["frame"]["sunShadowAttribution"]["cascades"])
            .into_iter()
            .flat_map(|c| {
                let action = c["action"].clone();
                let refresh_reasons = c["refreshReasons"].clone();
                array(&c["rows"]).into_iter().map(move |mut row| {
                    if let Some(obj) = row.as_object_mut() {
                        obj.insert("cascadeAction".into(), action.clone());
                        obj.insert("cascadeRefreshReasons".into(), refresh_reasons.clone());
                    }
                    row
                })
            })
            .collect(),
        "coverage" | "materials" => ["context", "isolated"]
            .into_iter()
            .flat_map(|scope| array(&out[table][scope]))
            .collect(),
        "conditions" => vec![
            json!({"presentation":out["presentation"],"replay":out["replay"],"camera":out["camera"],
            "sampling":out["sampling"],"seal":out["seal"],"module":out["module"],"adapter":out["adapter"],
            "platform":out["platform"],"browser":out["browser"],"sun":out["frame"]["sun"],"profile":out["profile"],
            "exposure":out["frame"]["exposure"],"jitter":out["frame"]["jitter"],"lighting":out["frame"]["lighting"],
            "materials":out["frame"]["materials"],"residentPages":out["frame"]["geometry"]["resident"]}),
        ],
        _ => bail!(
            "choose joints, bounds, colliders, constraints, navigation, path, labels, draws, submissions, actors, roster, contacts, batches, regions, clusters, pages, visuals, shadowCascades, shadowCasters, coverage, materials, assets, occluders or conditions"
        ),
    };
    let query = a.opt("query").unwrap_or_default().to_lowercase();
    let tag = a.get("tag");
    let available = !rows.is_empty();
    rows.retain(|v| {
        tag.is_none_or(|t| {
            v["tag"] == *t || v["tags"].as_array().is_some_and(|list| list.contains(t))
        }) && (query.is_empty() || v.to_string().to_lowercase().contains(&query))
    });
    let key = world::fingerprint(&(id, table, tag, query));
    let mut v = page(rows, &key, a)?;
    v["table"] = json!(table);
    v["frameStamp"] = out["frameStamp"].clone();
    if !available {
        let detail = match table {
            "joints" => out["pose"]
                .opt("jointUnavailable")
                .or_else(|| out["pose"].opt("reason")),
            "bounds" => out["pose"].opt("reason"),
            "navigation" | "path" => out["navigation"].opt("reason"),
            "occluders" => out["visibility"].opt("reason"),
            _ => None,
        };
        v["reason"] = json!(
            detail
                .or_else(|| out.opt("reason"))
                .unwrap_or("No rows in this observation. Check requested overlays and subject.")
        );
    }
    Ok(v)
}
