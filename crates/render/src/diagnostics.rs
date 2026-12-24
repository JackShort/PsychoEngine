//! On-demand measurements from an immutable WebGPU frame.
use super::*;
#[path = "diagnostics/continuity.rs"]
mod continuity;
#[cfg(target_arch = "wasm32")]
#[path = "diagnostics/live.rs"]
mod live;
#[path = "diagnostics/overlay.rs"]
mod overlay;
#[path = "diagnostics/pose.rs"]
mod pose;
#[path = "diagnostics/raster.rs"]
mod raster;
#[path = "diagnostics/reference.rs"]
mod reference;
#[path = "diagnostics/spatial.rs"]
mod spatial;

#[cfg(target_arch = "wasm32")]
pub(crate) use live::{LiveInspector, LiveView};
pub(crate) use reference::Reference;
pub use reference::ReferenceOutput;

#[derive(Clone, Debug)]
pub struct DiagnosticOutput {
    pub buffers: std::collections::BTreeMap<String, Vec<u8>>,
    pub report: serde_json::Value,
}

/// The most that one observation reads back. Match the engine's and the workers'.
const READBACK: usize = 128 * 1024 * 1024;
const CHANNELS: &[(&str, u32)] = &[
    ("color", 0),
    ("direct", 1),
    ("indirect", 2),
    ("specular", 3),
    ("shadow", 6),
    ("albedo", 7),
    ("bounce", 8),
    ("emission", 10),
    ("fog", 13),
    ("normals", 14),
    ("material", 15),
    ("velocity", 16),
    ("localRadiance", 17),
    ("airVisibility", 18),
    ("skin", 19),
    ("reflection", 20),
    ("lampIrradiance", 21),
    ("reflectance", 22),
    ("lobe", 23),
    ("modelled", 24),
    ("cloud", 25),
];
/// What a mesh holds: drawn by a shader of its own, which is only made when one
/// of these is asked for. The first two keep full floats, the others half.
/// See diagnostic_surface.wgsl.
const SURFACES: &[(&str, u32)] = &[
    ("uv", 30),
    ("position", 31),
    ("geomNormals", 32),
    ("backfaces", 33),
    ("matcap", 34),
    ("tangents", 35),
    ("bitangents", 36),
    ("tangentSign", 37),
];
/// Whether a pixel holds four full floats.
fn wide(name: &str) -> bool {
    matches!(name, "uv" | "position")
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    passes: Vec<String>,
    overlays: Vec<String>,
    low: u32,
    high: u32,
    cloth: bool,
    xray: bool,
    isolate: bool,
    navigation: Value,
    ground_y: Option<f32>,
    shadow_highlight: Option<crate::shadow_attribution::HighlightFilter>,
}
impl Options {
    fn wants(&self, name: &str) -> bool {
        self.passes.iter().any(|v| v == name)
    }
    fn validate(&self, pixels: usize) -> JsResult<()> {
        if self.low > self.high || self.high > 0xffffff || self.isolate && self.low == 0 {
            return Err(err("invalid diagnostic subject range"));
        }
        let mut size = 16;
        for name in &self.passes {
            size += match name.as_str() {
                "depth" | "ids" | "materialIds" | "deviceDepth" => 0,
                "wireframe" => 4,
                "cost" => 16,
                known if wide(known) => 16,
                known if SURFACES.iter().any(|(c, _)| *c == known) => 8,
                known if CHANNELS.iter().any(|(c, _)| *c == known) => 8,
                _ => return Err(err("unknown diagnostic channel")),
            };
        }
        if self.overlays.len() > 6 || pixels * (size + 4 * self.overlays.len()) > READBACK {
            return Err(err("reduce diagnostic passes or viewport to fit 128 MiB"));
        }
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
fn put(result: &js_sys::Object, name: &str, bytes: Vec<u8>) -> JsResult<()> {
    let data = js_sys::Uint8Array::from(bytes.as_slice());
    js_sys::Reflect::set(result, &JsValue::from_str(name), data.as_ref())?;
    Ok(())
}

impl Renderer {
    pub(crate) async fn diagnostic_frame_data(
        &self,
        game: &Game,
        text: &str,
    ) -> JsResult<DiagnosticOutput> {
        if self.frames == 0 || self.last_tick != game.tick() || self.film.is_some() {
            return Err(err(
                "diagnostics require a committed real-time frame at the requested tick",
            ));
        }
        let options: Options = world::parse_json(text).map_err(err)?;
        let [w, h, _, _] = self.targets.dimensions();
        options.validate(w as usize * h as usize)?;
        let mut buffers = std::collections::BTreeMap::new();
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let oom = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let data = async {
            let lists = raster::Lists::read(self).await?;
            let depth = raster::capture(self, &options, &lists, &mut buffers).await?;
            let mut report = json!({"frame":self.frames,"tick":self.last_tick,"width":w,"height":h,
                "isolate":options.isolate,"drawGroups":lists.report(),"matrix":self.frame.clip.to_cols_array(),
                "inverse":self.frame.inv_clip.to_cols_array(),"drawDigest":world::fingerprint(&lists)});
            if let Some((attr, frozen)) = self.active_shadow_attribution() {
                report["sunShadowAttribution"] = attr.to_json(frozen);
            }
            if let Some(filter) = &options.shadow_highlight {
                report["shadowHighlight"] = json!(filter);
            }
            if !options.isolate {
                report["submissions"] = lists.submissions();
                let mut sketch = overlay::Sketch::new(&options)?;
                report["pose"] = pose::observe(self, game, &options, &lists, &mut sketch).await?;
                report["physics"] = spatial::physics(game, &mut sketch);
                report["navigation"] = spatial::navigation(game, &self.frame, &options, &mut sketch)?;
                sketch.shadow_casters(
                    self.active_shadow_attribution().map(|(a, _)| a),
                    options.shadow_highlight.as_ref(),
                );
                report["overlays"] = sketch.summary();
                sketch.render(self, &depth, options.xray, &mut buffers).await?;
            }
            Ok::<_, crate::Fault>(report)
        }
        .await;
        let a = oom.pop().await;
        let b = validation.pop().await;
        if let Some(e) = a.or(b) {
            return Err(err(e));
        }
        let report = data?;
        if let Some(e) = self.fault.lock().unwrap().as_ref() {
            return Err(err(e));
        }
        Ok(DiagnosticOutput { buffers, report })
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
impl Renderer {
    /// Capture the actual last submitted state without advancing simulation,
    /// animation, shadows, probe age, camera or temporal history.
    #[wasm_bindgen(js_name=diagnosticFrame)]
    pub async fn diagnostic_frame(&self, game: &Game, text: &str) -> JsResult<JsValue> {
        let output = self.diagnostic_frame_data(game, text).await?;
        let result = js_sys::Object::new();
        for (name, bytes) in output.buffers {
            put(&result, &name, bytes)?;
        }
        js_sys::Reflect::set(
            &result,
            &JsValue::from_str("report"),
            &JsValue::from_str(&output.report.to_string()),
        )?;
        Ok(result.into())
    }
}
