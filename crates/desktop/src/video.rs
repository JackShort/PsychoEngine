//! Spatial presentation preferences, independent of both the OS window and
//! the render-scale governor. The scene resolves to this many pixels before
//! the player composites the interface at the display's resolution.
use crate::{runtime::Size, storage::Store};
use render::{
    Renderer,
    scalability::{CompiledGraphics, GraphicsSettings, QUALITY_MODES, Vsync},
};
use serde_json::{Value, json};

const OUTPUT: &str = "game.renderer.outputResolution";
const AA: &str = "game.renderer.antiAliasing";
const SCALE: &str = "game.renderer.resolution";
const GRAPHICS: &str = "game.renderer.graphics";
const VSYNC: &str = "game.renderer.vsync";
const SHADOW_CACHE: &str = "game.renderer.shadowCacheMiB";
const MAX_DIM: u32 = 16_384;
const HEIGHTS: [(&str, u32); 8] = [
    ("540p", 540),
    ("720p", 720),
    ("900p", 900),
    ("1080p", 1080),
    ("1440p", 1440),
    ("2160p", 2160),
    ("2880p", 2880),
    ("4320p", 4320),
];

// Fit the physical viewport at its original aspect ratio inside the requested
// line count and the renderer's 16384-pixel safety ceiling.
fn fit([width, height]: [u32; 2], lines: u32) -> [u32; 2] {
    let (w, h) = ((width as f64).max(1.), (height as f64).max(1.));
    let limit = MAX_DIM as f64;
    let scale = 1f64.min(limit / w).min(lines.min(MAX_DIM) as f64 / h);
    [
        ((w * scale).round() as u32).max(64),
        ((h * scale).round() as u32).max(48),
    ]
}

fn choices(height: u32, current: &str) -> impl Iterator<Item = &'static str> {
    std::iter::once("auto")
        .chain(
            HEIGHTS
                .into_iter()
                .filter_map(move |(id, lines)| (lines < height || id == current).then_some(id)),
        )
        .chain(std::iter::once("native"))
}

fn parse_shadow_cache(value: &Value) -> Result<Option<u32>, &'static str> {
    match value {
        Value::String(s) if s == "auto" => Ok(None),
        Value::String(s)
            if (s == "0" || (s.starts_with(|c: char| c.is_ascii_digit() && c != '0') && s.bytes().all(|b| b.is_ascii_digit()))) =>
        {
            s.parse::<u32>()
                .map(Some)
                .map_err(|_| "Expected shadow cache auto or a whole MiB value")
        }
        Value::Number(n) => n
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .map(Some)
            .ok_or("Expected shadow cache auto or a whole MiB value"),
        _ => Err("Expected shadow cache auto or a whole MiB value"),
    }
}

pub struct Video {
    output: &'static str,
    aa: &'static str,
    vsync: &'static str,
    graphics: GraphicsSettings,
    shadow_cache: Option<u32>,
    store: Option<Store>,
}

impl Video {
    // A scripted run without its own data folder neither reads nor writes
    // the user's display choices. Never trust a saved string as a size.
    pub fn new(store: Option<&Store>) -> Self {
        let get = |key| store.and_then(|s| s.get(key));
        let output = get(OUTPUT);
        let aa = get(AA);
        let vsync = get(VSYNC)
            .as_deref()
            .and_then(Vsync::parse)
            .unwrap_or_default()
            .name();
        let graphics = get(GRAPHICS)
            .as_deref()
            .map(GraphicsSettings::from_stored)
            .unwrap_or_default();
        let shadow_cache = get(SHADOW_CACHE)
            .and_then(|s| parse_shadow_cache(&Value::String(s)).ok())
            .flatten();
        Self {
            output: choices(u32::MAX, "")
                .find(|&m| Some(m) == output.as_deref())
                .unwrap_or("auto"),
            aa: Renderer::ANTI_ALIASING_MODES
                .into_iter()
                .find(|&m| Some(m) == aa.as_deref())
                .unwrap_or("tsr"),
            vsync,
            graphics,
            shadow_cache,
            store: store.cloned(),
        }
    }

    pub fn scale(&self) -> Option<f64> {
        self.store.as_ref()?.get(SCALE)?.parse().ok()
    }

    fn save(&self, key: &str, value: &str) -> Result<(), &'static str> {
        if let Some(store) = &self.store {
            store
                .set(key, value)
                .map_err(|_| "Could not save video preference")?;
        }
        Ok(())
    }

    fn remove(&self, key: &str) {
        if let Some(store) = &self.store {
            store.remove(key);
        }
    }

    pub fn save_scale(&self, value: &str) -> Result<(), &'static str> {
        self.save(SCALE, value)
    }

    pub fn output(&mut self, requested: &str, size: Size) -> Result<(), &'static str> {
        let height = fit([size.width, size.height], MAX_DIM)[1];
        self.output = choices(height, self.output)
            .find(|&m| m == requested)
            .ok_or("Output resolution unavailable")?;
        self.save(OUTPUT, self.output)
    }

    /// Whether the player picked a number of lines.
    pub fn picked_output(&self) -> bool {
        self.output != "auto"
    }

    pub fn anti_aliasing(&mut self, requested: &str) -> Result<(), &'static str> {
        self.aa = Renderer::ANTI_ALIASING_MODES
            .into_iter()
            .find(|&m| m == requested)
            .ok_or("Anti-aliasing mode unavailable")?;
        self.save(AA, self.aa)
    }

    #[cfg(test)]
    pub fn graphics(&self) -> GraphicsSettings {
        self.graphics
    }

    pub fn set_graphics(&mut self, patch: &Value) -> Result<(), String> {
        self.graphics.apply_patch(patch)?;
        match self.graphics.to_stored() {
            Some(json) => self.save(GRAPHICS, &json).map_err(str::to_string)?,
            None => self.remove(GRAPHICS),
        }
        Ok(())
    }

    pub fn reset_graphics(&mut self) {
        if !self.graphics.is_auto() {
            self.graphics.reset();
            self.remove(GRAPHICS);
        }
    }

    pub fn compiled(&self, relief: Option<&Value>) -> CompiledGraphics {
        self.graphics.compile(relief)
    }

    #[cfg(test)]
    pub fn vsync(&self) -> &'static str {
        self.vsync
    }

    pub fn set_vsync(
        &mut self,
        requested: &str,
        supported: &[&'static str],
    ) -> Result<&'static str, &'static str> {
        let Some(parsed) = Vsync::parse(requested) else {
            return Err("Expected vsync on, adaptive or off");
        };
        let mode = parsed.name();
        if !supported.contains(&mode) {
            return Err("VSync mode unavailable on this display");
        }
        self.vsync = mode;
        self.save(VSYNC, self.vsync)?;
        Ok(self.vsync)
    }

    pub fn shadow_cache(&self) -> Option<u32> {
        self.shadow_cache
    }

    pub fn shadow_cache_value(&self) -> Value {
        match self.shadow_cache {
            Some(mib) => json!(mib),
            None => json!("auto"),
        }
    }

    pub fn set_shadow_cache(&mut self, value: &Value) -> Result<(), &'static str> {
        self.shadow_cache = parse_shadow_cache(value)?;
        match self.shadow_cache {
            Some(mib) => self.save(SHADOW_CACHE, &mib.to_string()),
            None => self.save(SHADOW_CACHE, "auto"),
        }
    }

    pub fn size(
        &self,
        physical: [u32; 2],
        logical: [f64; 2],
        factor: f64,
        compact: bool,
        scale: f64,
    ) -> Size {
        let [resolve_width, resolve_height] = if self.output == "auto" {
            if compact {
                // Keep compact/mobile tiers gently bounded on high-DPI displays.
                let [w, h] = logical;
                let scene = factor.min(2.).min(1280. / w).min(960. / h);
                [
                    ((w * scene).round() as u32).max(64),
                    ((h * scene).round() as u32).max(48),
                ]
            } else {
                // Standard / High / Ultra resolve up to the native physical
                // viewport (bounded by MAX_DIM), avoiding artificial 1920x1200 caps.
                fit(physical, MAX_DIM)
            }
        } else {
            let lines = HEIGHTS
                .iter()
                .find(|(id, _)| *id == self.output)
                .map_or(MAX_DIM, |&(_, h)| h);
            fit(physical, lines)
        };
        Size {
            width: physical[0],
            height: physical[1],
            resolve_width,
            resolve_height,
            scale,
            anti_aliasing: self.aa,
            vsync: self.vsync,
        }
    }

    pub fn describe(&self, display: &mut Value, size: Size) {
        let height = fit([size.width, size.height], MAX_DIM)[1];
        display["outputResolution"] = json!(self.output);
        display["outputResolutions"] =
            Value::Array(choices(height, self.output).map(Value::from).collect());
        display["outputSize"] = json!([size.resolve_width, size.resolve_height]);
        display["antiAliasing"] = json!(self.aa);
        display["antiAliasingModes"] = json!(Renderer::ANTI_ALIASING_MODES);
        display["qualityModes"] = json!(QUALITY_MODES);
        display["graphics"] = self.graphics.model();
        display["graphicsOptions"] = GraphicsSettings::options();
        display["shadowCacheMiB"] = self.shadow_cache_value();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(video: &Video, width: u32, height: u32) -> Size {
        video.size(
            [width, height],
            [width as f64 / 2., height as f64 / 2.],
            2.,
            false,
            0.5,
        )
    }

    fn model(video: &Video, width: u32, height: u32) -> Value {
        let mut display = json!({});
        video.describe(&mut display, measure(video, width, height));
        display
    }

    #[test]
    fn auto_resolves_native_on_desktop_keeps_compact_bounded_and_preserves_aspect() {
        let mut video = Video::new(None);
        let compact = video.size([2560, 1440], [1280., 720.], 2., true, 1.);
        assert_eq!([compact.resolve_width, compact.resolve_height], [1280, 720]);
        let initial = model(&video, 2560, 1440);
        assert_eq!(initial["outputResolution"], "auto");
        assert_eq!(initial["outputSize"], json!([2560, 1440]));
        assert_eq!(initial["antiAliasing"], "tsr");
        assert_eq!(initial["antiAliasingModes"], json!(["tsr", "fxaa", "off"]));
        assert_eq!(
            initial["outputResolutions"],
            json!(["auto", "540p", "720p", "900p", "1080p", "native"])
        );
        video.output("native", compact).unwrap();
        assert_eq!(model(&video, 2560, 1440)["outputSize"], json!([2560, 1440]));
        assert_eq!(model(&video, 5120, 1440)["outputSize"], json!([5120, 1440]));
        assert_eq!(model(&video, 1920, 3840)["outputSize"], json!([1920, 3840]));
        assert_eq!(model(&video, 5120, 2880)["outputSize"], json!([5120, 2880]));
        assert_eq!(model(&video, 7680, 4320)["outputSize"], json!([7680, 4320]));
        assert_eq!(model(&video, 20_480, 10_240)["outputSize"], json!([16_384, 8192]));
        assert_eq!(model(&video, 960, 600)["outputSize"], json!([960, 600]));
        let five_k = measure(&video, 5120, 2880);
        assert_eq!(
            model(&video, 5120, 2880)["outputResolutions"],
            json!(["auto", "540p", "720p", "900p", "1080p", "1440p", "2160p", "native"])
        );
        video.output("2160p", five_k).unwrap();
        assert_eq!(model(&video, 5120, 2880)["outputSize"], json!([3840, 2160]));
        let eight_k = measure(&video, 7680, 4320);
        assert_eq!(
            model(&video, 7680, 4320)["outputResolutions"],
            json!(["auto", "540p", "720p", "900p", "1080p", "1440p", "2160p", "2880p", "native"])
        );
        video.output("2880p", eight_k).unwrap();
        assert_eq!(model(&video, 7680, 4320)["outputSize"], json!([5120, 2880]));
    }

    #[test]
    fn auto_mode_exceeds_1920x1200_on_4k_and_5k_displays() {
        let video = Video::new(None);
        let four_k = video.size([3840, 2160], [1920., 1080.], 2., false, 1.);
        assert_eq!([four_k.resolve_width, four_k.resolve_height], [3840, 2160]);
        let five_k = video.size([5120, 2880], [2560., 1440.], 2., false, 1.);
        assert_eq!([five_k.resolve_width, five_k.resolve_height], [5120, 2880]);
        let oversized = video.size([20_480, 10_240], [10_240., 5120.], 2., false, 1.);
        assert_eq!([oversized.resolve_width, oversized.resolve_height], [16_384, 8192]);
        // Compact/mobile stays gently bounded on a 4K display.
        let compact_4k = video.size([3840, 2160], [1920., 1080.], 2., true, 1.);
        assert_eq!([compact_4k.resolve_width, compact_4k.resolve_height], [1280, 720]);
    }

    #[test]
    fn shrinking_a_window_caps_the_scene_and_restores_the_requested_size() {
        let mut video = Video::new(None);
        let full = measure(&video, 2560, 1600);
        video.output("900p", full).unwrap();
        video.anti_aliasing("fxaa").unwrap();
        let small = model(&video, 960, 600);
        assert_eq!(small["outputResolution"], "900p");
        assert_eq!(
            small["outputResolutions"],
            json!(["auto", "540p", "900p", "native"])
        );
        assert_eq!(small["outputSize"], json!([960, 600]));
        assert!(video.output("720p", measure(&video, 960, 600)).is_err());
        assert!(video.output("99999p", full).is_err());
        assert!(video.anti_aliasing("invalid").is_err());
        let restored = measure(&video, 2560, 1600);
        assert_eq!([restored.width, restored.height], [full.width, full.height]);
        assert_eq!(
            [restored.resolve_width, restored.resolve_height],
            [1440, 900]
        );
        assert_eq!(restored.scale, 0.5);
        assert_eq!(restored.anti_aliasing, "fxaa");
        video.anti_aliasing("off").unwrap();
        assert_eq!(measure(&video, 2560, 1600).anti_aliasing, "off");
        assert_eq!(model(&video, 2560, 1600)["outputSize"], json!([1440, 900]));
    }

    #[test]
    fn saved_choices_are_validated_and_scripted_defaults_are_isolated() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-video-{}", std::process::id()));
        let store = Store::new(&dir);
        store.set(OUTPUT, "4096p").unwrap();
        store.set(AA, "broken").unwrap();
        store.set(SCALE, "unknown").unwrap();
        let mut video = Video::new(Some(&store));
        assert_eq!(
            (video.output, video.aa, video.scale()),
            ("auto", "tsr", None)
        );
        video.output("1080p", measure(&video, 2560, 1440)).unwrap();
        video.anti_aliasing("off").unwrap();
        video.save_scale("0.5").unwrap();
        let mut session = Video::new(None);
        assert_eq!(
            (session.output, session.aa, session.scale()),
            ("auto", "tsr", None)
        );
        session
            .output("native", measure(&session, 1920, 1080))
            .unwrap();
        session.anti_aliasing("fxaa").unwrap();
        session.save_scale("0.75").unwrap();
        let saved = Video::new(Some(&store));
        assert_eq!(
            (saved.output, saved.aa, saved.scale()),
            ("1080p", "off", Some(0.5))
        );
        assert_eq!(model(&saved, 1280, 720)["outputSize"], json!([1280, 720]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn graphics_vsync_and_shadow_cache_validate_persist_and_reset() {
        let dir = std::env::temp_dir().join(format!("pe-desktop-graphics-{}", std::process::id()));
        let store = Store::new(&dir);
        store.set(VSYNC, "bogus").unwrap();
        store.set(GRAPHICS, r#"{"shadows":"low","bad":"x"}"#).unwrap();
        store.set(SHADOW_CACHE, "16").unwrap();

        let mut video = Video::new(Some(&store));
        assert_eq!(video.vsync(), "on");
        assert_eq!(video.shadow_cache(), Some(16));
        assert_eq!(video.graphics().model()["shadows"], "low");
        assert_eq!(video.graphics().model()["customized"], true);

        video
            .set_graphics(&json!({"ambientOcclusion": "off", "geometry": "low", "motionBlur": false}))
            .unwrap();
        assert!(video.set_graphics(&json!({"unknown": "low"})).is_err());
        assert_eq!(video.set_vsync("off", &["on", "off"]), Ok("off"));
        assert!(video.set_vsync("adaptive", &["on", "off"]).is_err());
        assert!(video.set_shadow_cache(&json!("auto")).is_ok());
        assert_eq!(video.shadow_cache(), None);
        assert!(video.set_shadow_cache(&json!(-1)).is_err());

        let reloaded = Video::new(Some(&store));
        assert_eq!(reloaded.vsync(), "off");
        assert_eq!(reloaded.shadow_cache(), None);
        assert_eq!(reloaded.graphics().model()["ambientOcclusion"], "off");
        assert_eq!(reloaded.graphics().model()["geometry"], "low");
        assert_eq!(reloaded.graphics().model()["motionBlur"], "off");

        let mut reset_v = reloaded;
        reset_v.reset_graphics();
        assert_eq!(reset_v.graphics().model()["customized"], false);
        assert!(store.get(GRAPHICS).is_none());
        let described = model(&reset_v, 1920, 1080);
        assert_eq!(described["graphics"]["customized"], false);
        assert_eq!(described["qualityModes"], json!(QUALITY_MODES));
        assert!(described["graphicsOptions"]["shadows"].is_array());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
