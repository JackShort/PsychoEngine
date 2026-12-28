//! Numeric browser interface for the shared display policy. The adapter sends
//! display observations, receives the new scale, and retains public histories.
use super::{Memory, Resolution, Window, bounded_scale, catalog};
use crate::scalability::GraphicsSettings;
use serde_json::{Value, json};
use wasm_bindgen::prelude::wasm_bindgen;

/// A separate entry point lets the exporter distinguish older settings
/// implementations that silently ignore a catalog request.
#[wasm_bindgen]
pub fn pe_display_catalog() -> String {
    catalog::catalog().to_string()
}

#[wasm_bindgen]
pub fn pe_display_settings(request: &str) -> String {
    let Ok(input) = serde_json::from_str::<Value>(request) else {
        return json!({"error":"Invalid graphics settings"}).to_string();
    };
    if input["catalog"] == true {
        return pe_display_catalog();
    }
    if let Some(values) = input.get("preferences") {
        return catalog::preferences(values).to_string();
    }
    let mut settings = GraphicsSettings::from_stored(input["stored"].as_str().unwrap_or("{}"));
    if let Some(load) = input["load"].as_str() {
        settings = settings.load_stored(load);
    }
    if let Some(patch) = input.get("patch")
        && let Err(error) = settings.apply_patch(patch)
    {
        return json!({"error":error}).to_string();
    }
    if input["read"] == true {
        return json!({"model":settings.model(), "stored":settings.to_stored()}).to_string();
    }
    if input.get("patch").is_some() {
        return settings.model().to_string();
    }
    let options = settings.compile(input.get("relief"));
    json!({"shading":options.shading,"clusterErrorScale":options.cluster_error_scale}).to_string()
}

#[wasm_bindgen]
pub fn pe_quantize_scale(scale: f64, width: u32, height: u32, floor: f64, ceiling: f64) -> f64 {
    bounded_scale(scale, width, height, floor, ceiling)
}

fn transition(before: usize, after: usize) -> f64 {
    match after.cmp(&before) {
        std::cmp::Ordering::Greater => 1.,
        std::cmp::Ordering::Less => 2.,
        std::cmp::Ordering::Equal => 0.,
    }
}

fn bit(v: bool) -> f64 {
    u8::from(v).into()
}

#[wasm_bindgen]
pub struct WebDisplayScale(Resolution, [u32; 2]);

impl Default for WebDisplayScale {
    fn default() -> Self {
        Self(Resolution::new(false, None), [0; 2])
    }
}

impl WebDisplayScale {
    /// The first eleven values describe the current configuration. Remaining
    /// values carry memory, timing-window, scale-change and relief reports.
    fn report(&self) -> Vec<f64> {
        let r = &self.0;
        let (least, most) = r.unhelped.unwrap_or((-1., 0.));
        let mut row = vec![0.; 32];
        row[..11].copy_from_slice(&[
            r.scale,
            r.floor,
            r.ms,
            r.memory_budget,
            f64::from(r.oscillations),
            f64::from(r.promote_windows()),
            f64::from(r.windows),
            bit(r.memory_stuck),
            least,
            most,
            r.relief.tier() as f64,
        ]);
        row[29] = r.relief.max_tier() as f64;
        if let Some(m) = r.memory {
            row[11..15].copy_from_slice(&[
                m.bytes,
                m.least_bytes,
                bit(m.over),
                bit(m.scale_can_fit),
            ]);
        }
        row
    }
}

#[wasm_bindgen]
impl WebDisplayScale {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep the page grid separate from the last submitted picture. A
    /// delayed sample or a temporary headset grid cannot replace the fallback.
    pub fn size(&mut self, width: f64, height: f64) {
        self.1 = [width, height].map(|n| {
            if n.is_finite() && n >= 16. {
                n.round() as u32
            } else {
                0
            }
        });
    }

    pub fn configure(
        &mut self,
        low: bool,
        mobile: bool,
        floor: f64,
        fixed: f64,
        frame: u32,
        retarget: bool,
    ) -> Vec<f64> {
        let mut r = Resolution::new(low, None);
        if mobile {
            r.start = 0.66;
        }
        r.floor = if (0.46..=0.95).contains(&floor) {
            floor
        } else if low {
            0.58
        } else {
            0.5
        };
        if !retarget {
            r.memory_budget = self.0.memory_budget;
        }
        let mode = if fixed == 0. {
            json!("auto")
        } else {
            json!(fixed)
        };
        if !r.configure(&mode, frame) {
            return Vec::new();
        }
        self.0 = r;
        self.report()
    }

    pub fn reset(&mut self, frame: u32) {
        self.0.reset(frame);
    }

    pub fn present(&mut self, frame: u32, interval: f64, refresh: f64) {
        self.0.present(frame, interval, refresh);
    }

    /// An explicit scene-target pool is already separate from the shadow
    /// cache. In aggregate reports the cache can shrink on demand.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        frame: u32,
        bytes: f64,
        budget_mib: f64,
        scalable: f64,
        reclaim: f64,
        pool: bool,
        pool_used: f64,
        pool_limit: f64,
        unavailable: bool,
        target_hz: f64,
        width: f64,
        height: f64,
        gpu: &[f64],
    ) -> Vec<f64> {
        let (bytes, limit, reclaim) = if pool {
            (pool_used, pool_limit, 0.)
        } else {
            (bytes, budget_mib * 1048576., reclaim)
        };
        let budget = (limit.is_finite() && limit > 0.).then_some(limit);
        let held = Memory {
            bytes,
            budget,
            scalable,
        };
        // Browser canvases expose their own output-resolution menu. Desktop
        // may also trim the resolve target on a high-density monitor.
        let edge = |n: f64, fallback| {
            if n.is_finite() && n >= 16. {
                n as u32
            } else {
                fallback
            }
        };
        self.0.resolve_w = edge(width, self.1[0]);
        self.0.resolve_h = edge(height, self.1[1]);
        let change = self
            .0
            .update_from(frame, held, gpu, true, !unavailable, target_hz, reclaim);
        let mut row = self.report();
        if !matches!(self.0.mode, super::Scale::Auto) {
            return row;
        }
        row[31] = 1.;
        if let Some(w) = self.0.latest {
            row[15..23].copy_from_slice(&[
                1.,
                w.p90.unwrap_or(-1.),
                w.p50.unwrap_or(-1.),
                w.samples as f64,
                w.drops.unwrap_or(-1.),
                bit(w.memory),
                w.promotion_budget,
                bit(w.fits),
            ]);
            if let Some((demote, promote, tier)) = w.relief {
                row[25..29].copy_from_slice(&[1., demote, promote, tier as f64]);
                row[30] = transition(tier, self.0.relief.tier());
            }
        }
        if let Some(change) = change {
            row[23] = catalog::SCALE_REASONS
                .iter()
                .position(|reason| Some(*reason) == change["reason"].as_str())
                .unwrap_or_default() as f64;
            row[24] = change["saved"].as_f64().unwrap_or(f64::NAN);
        }
        row
    }

    /// Optional shading can also be driven independently by a host which
    /// already chooses its own render scale.
    #[allow(clippy::too_many_arguments)]
    pub fn relief(
        &mut self,
        low: bool,
        clear: bool,
        reset: bool,
        timed: bool,
        floor: bool,
        p90: f64,
        drops: f64,
        memory: bool,
        budget: f64,
        interval: f64,
        ratio: f64,
        demote: u32,
        promote: u32,
    ) -> Vec<f64> {
        if low != self.0.compact {
            self.0 = Resolution::new(low, None);
        }
        let before = self.0.relief.tier();
        let evaluate = !clear && !reset && timed && floor;
        if clear {
            self.0.relief.clear();
        } else if !evaluate {
            self.0.relief.reset_window();
        } else {
            let window = Window {
                frame: 0,
                p90: Some(p90),
                drops: (drops >= 0.).then_some(drops),
                memory,
                gpu_budget: budget,
                interval,
                p50: None,
                pace: None,
            };
            self.0.relief.evaluate_with(&window, ratio, demote, promote);
        }
        let mut row = self.report();
        if evaluate {
            row[30] = transition(before, self.0.relief.tier());
            row[25..29].copy_from_slice(&[
                1.,
                budget * ratio,
                (budget * 0.65).min(interval * 0.88),
                before as f64,
            ]);
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::WebDisplayScale;
    use crate::cadence::WebCadence;

    fn gpu(first: u32, ms: f64) -> [f64; 384] {
        let mut samples = [0.; 384];
        for (i, row) in samples.chunks_exact_mut(12).enumerate() {
            row[0] = f64::from(first) + i as f64;
            row[1] = ms;
        }
        samples
    }

    #[test]
    fn stale_gpu_rows_cannot_slow_the_display_twice() {
        let mut c = WebCadence::new();
        for i in 0..32 {
            c.scan(if i == 12 { 24. } else { 1000. / 120. });
        }
        let initial = c.feedback(32., &gpu(1, 4.));
        assert_eq!((initial[0], initial[2]), (120., 2.));
        assert_eq!(c.feedback(32., &gpu(1, 36.))[0], 120.);
        assert_eq!(c.feedback(64., &gpu(33, 36.))[0], 120.);
        assert_eq!(c.feedback(96., &gpu(65, 36.))[0], 60.);
    }

    #[test]
    fn restore_a_grid_that_gave_no_speedup_and_remember_its_load() {
        let mut scale = WebDisplayScale::new();
        let mut frame = |tick| {
            scale.update(
                tick,
                16777216.,
                384.,
                1048576.,
                0.,
                false,
                0.,
                0.,
                false,
                60.,
                1920.,
                1080.,
                &gpu(tick - 31, 40.),
            )
        };
        let first = frame(32);
        assert_eq!((first[0], first[23]), (0.5, 3.));
        assert_eq!(frame(64)[0], 0.5);
        let third = frame(96);
        assert_eq!((third[0], third[23], third[24]), (0.88, 6., 0.));
        let fourth = frame(128);
        assert_eq!(
            (fourth[0], fourth[23], fourth[8], fourth[9]),
            (0.88, 0., 40., 40.)
        );
    }

    #[test]
    fn respect_fixed_settings_and_separately_budgeted_pools() {
        let mut scale = WebDisplayScale::new();
        scale.configure(true, true, 0., 1.2, 0, true);
        let fixed = scale.update(
            32,
            16777216.,
            384.,
            1048576.,
            0.,
            false,
            0.,
            0.,
            false,
            60.,
            1920.,
            1080.,
            &gpu(1, 50.),
        );
        assert_eq!((fixed[0], fixed[15]), (1.2, 0.));
        scale.configure(true, true, 0., 0., 0, true);
        let pool = scale.update(
            1,
            16.,
            64.,
            1.,
            2048.,
            true,
            512.,
            32.,
            true,
            0.,
            640.,
            480.,
            &[],
        );
        assert_eq!((pool[0], pool[23]), (0.58, 1.));
        assert_eq!((pool[11], pool[13], pool[14]), (512., 1., 0.));
    }
}
