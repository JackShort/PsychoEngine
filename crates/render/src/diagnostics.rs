//! On-demand measurements from an immutable WebGPU frame.
use super::*;
#[path = "diagnostics/continuity.rs"]
mod continuity;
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

pub(crate) use live::{LiveInspector, LiveView};
pub(crate) use reference::Reference;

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
                known if CHANNELS.iter().any(|(c, _)| *c == known) => 8,
                _ => return Err(err("unknown diagnostic channel")),
            };
        }
        if self.overlays.len() > 5 || pixels * (size + 4 * self.overlays.len()) > 96 * 1024 * 1024 {
            return Err(err("reduce diagnostic passes or viewport to fit 96 MiB"));
        }
        Ok(())
    }
}

fn put(result: &js_sys::Object, name: &str, bytes: Vec<u8>) -> JsResult<()> {
    let data = js_sys::Uint8Array::from(bytes.as_slice());
    js_sys::Reflect::set(result, &JsValue::from_str(name), data.as_ref())?;
    Ok(())
}

#[wasm_bindgen]
impl Renderer {
    /// Capture the actual last submitted state without advancing simulation,
    /// animation, shadows, probe age, camera or temporal history.
    #[wasm_bindgen(js_name=diagnosticFrame)]
    pub async fn diagnostic_frame(&self, game: &Game, text: &str) -> JsResult<JsValue> {
        if self.frames == 0 || self.last_tick != game.tick() || self.film.is_some() {
            return Err(err(
                "diagnostics require a committed real-time frame at the requested tick",
            ));
        }
        let options: Options = world::parse_json(text).map_err(err)?;
        let [w, h, _, _] = self.targets.dimensions();
        options.validate(w as usize * h as usize)?;
        let result = js_sys::Object::new();
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let oom = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let data=async{
            let lists=raster::Lists::read(self).await?;
            let depth=raster::capture(self,&options,&lists,&result).await?;
            let mut report=json!({"frame":self.frames,"tick":self.last_tick,"width":w,"height":h,
                "isolate":options.isolate,"drawGroups":lists.report(),"matrix":self.frame.clip.to_cols_array(),
                "inverse":self.frame.inv_clip.to_cols_array(),"drawDigest":world::fingerprint(&lists)});
            if !options.isolate{
                report["submissions"]=lists.submissions();
                let mut sketch=overlay::Sketch::new(&options)?;
                report["pose"]=pose::observe(self,game,&options,&lists,&mut sketch).await?;
                report["physics"]=spatial::physics(game,&mut sketch);
                report["navigation"]=spatial::navigation(game,&self.frame,&options,&mut sketch)?;
                report["overlays"]=sketch.summary();
                sketch.render(self,&depth,options.xray,&result).await?;
            }
            js_sys::Reflect::set(&result,&JsValue::from_str("report"),&JsValue::from_str(&report.to_string()))?;
            Ok::<_,JsValue>(())
        }.await;
        let a = oom.pop().await;
        let b = validation.pop().await;
        if let Some(e) = a.or(b) {
            return Err(err(e));
        }
        data?;
        if let Some(e) = self.fault.lock().unwrap().as_ref() {
            return Err(err(e));
        }
        Ok(result.into())
    }
}
