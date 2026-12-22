//! Inspect the actual temporal input and output. These observations never
//! render, advance or reset a frame.
#[cfg(target_arch = "wasm32")]
use super::*;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
impl Renderer {
    /// Post-composition input, motion field and both TAA surfaces as unpadded
    /// RGBA16F rows. The previous surface is invalid after a reset or cut.
    #[wasm_bindgen(js_name=diagnosticHistory)]
    pub async fn diagnostic_history(&self, game: &Game) -> JsResult<JsValue> {
        if self.frames == 0
            || self.film.is_some()
            || self.last_tick != game.tick()
            || self.frame.settings[2] != 0
        {
            return Err(err(
                "draw a real-time colour frame at this tick before reading temporal history",
            ));
        }
        let [w, h, fw, fh] = self.targets.dimensions();
        if (u64::from(w) * u64::from(h) + u64::from(fw) * u64::from(fh)) * 16 > 128 * 1024 * 1024 {
            return Err(err(
                "reduce viewport to fit the 128 MiB history readback budget",
            ));
        }
        let result = js_sys::Object::new();
        let output = ((self.frames - 1) % 2) as usize;
        for (name, image) in [
            ("input", self.targets.resolved()),
            ("motion", &self.targets.motion),
            ("output", &self.targets.history[output]),
            ("previous", &self.targets.history[1 - output]),
        ] {
            put(&result, name, raster::pixels(self, image, 8).await?)?;
        }
        let report = json!({"frame":self.frames,"tick":self.last_tick,"format":"RGBA16F",
            "internal":[w,h],"display":[fw,fh],"reset":self.frame.settings[1]!=0,"jitter":[self.frame.lens.y,self.frame.lens.z],
            "previousJitter":[self.frame.aux.z,self.frame.aux.w],"matrix":self.frame.clip.to_cols_array(),
            "inverse":self.frame.inv_clip.to_cols_array(),"eye":self.frame.eye.to_array(),"fog":self.frame.grade.x,
            "waterY":self.frame.weather.w,"waterType":self.frame.lake.w});
        js_sys::Reflect::set(
            &result,
            &JsValue::from_str("report"),
            &JsValue::from_str(&report.to_string()),
        )?;
        Ok(result.into())
    }
}
