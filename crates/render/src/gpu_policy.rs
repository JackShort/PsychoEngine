//! Browser graphics recovery. The page owns browser objects and supplies clock
//! readings. These decisions live with the engine, apart from device lifetime.
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::wasm_bindgen;

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct GpuPolicy;

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl GpuPolicy {
    /// Allow the browser to deliver device.lost before starting over.
    pub fn delay() -> u32 {
        1_000
    }

    /// Material wait after the first visible loading frame. A failed map
    /// completes its slot. Return -2 for no gate, -1 on timeout, zero when
    /// complete or the next background poll interval in milliseconds.
    pub fn materials(enabled: bool, ready: u32, total: u32, failed: u32, elapsed: f64, timeout: f64) -> i32 {
        if !enabled {
            return -2;
        }
        if ready.saturating_add(failed) >= total {
            return 0;
        }
        let limit = if timeout.is_finite() { timeout.clamp(100., 60_000.) } else { 12_000. };
        if elapsed >= limit { -1 } else { 33 }
    }

    /// Negative values mean abort (-2) or wait (-1). Zero updates the caption
    /// only. A positive value also gives the next time to log a warning.
    pub fn connection(age: f64, loss_age: f64, opened: bool, report: f64) -> f64 {
        if loss_age >= 5_000. {
            return -2.;
        }
        if age < 60_000. || opened {
            return -1.;
        }
        if age >= report { age * 2. } else { 0. }
    }

    /// A startup retry (1) can run without a checkpoint. During play use the
    /// first or second restore (2/3). A minute without losses starts a new pair.
    pub fn recover(
        reason: &str,
        terminal: bool,
        unavailable: bool,
        opened: bool,
        attempts: u32,
        since: f64,
    ) -> u32 {
        let lost =
            !terminal && (reason.contains("device_lost") || reason.contains("Device was lost"));
        if !opened {
            return u32::from(!terminal && (lost || unavailable) && attempts == 0);
        }
        let spent = if since >= 60_000. { 0 } else { attempts };
        if lost && spent < 2 { 2 + spent } else { 0 }
    }

    /// After an earlier adapter offer, a missing adapter can indicate a browser
    /// withholding access after a second GPU-process crash.
    pub fn second(unavailable: bool, seen: bool) -> bool {
        unavailable && seen
    }

    /// Wait for deferred pipelines until the third presented frame.
    pub fn later(frame: u32) -> bool {
        frame >= 3
    }

    /// The initial wait is for pipelines. The first tile status starts a short
    /// deadline of its own. Return -1 to release, -2 to keep waiting for status.
    pub fn hold(known: bool, found: bool, elapsed: f64, prior: f64) -> f64 {
        let deadline = if known && prior < 0. {
            elapsed + 400.
        } else {
            prior
        };
        let limit = if deadline >= 0. { deadline } else { 2_000. };
        if found || elapsed > limit {
            -1.
        } else {
            deadline
        }
    }
}

#[cfg(test)]
mod tests {
    use super::GpuPolicy as P;

    #[test]
    fn material_wait_counts_failed_slots_and_starts_after_shader_setup() {
        assert_eq!(P::materials(false, 0, 2, 0, 0., 0.), -2);
        assert_eq!(P::materials(true, 0, 2, 0, 0., f64::NAN), 33);
        assert_eq!(P::materials(true, 1, 2, 0, 12_000., f64::NAN), -1);
        assert_eq!(P::materials(true, 1, 2, 1, 12_000., 100.), 0);
        assert_eq!(P::materials(true, 1, 2, 0, 99., 0.), 33);
        assert_eq!(P::materials(true, 1, 2, 0, 60_000., 90_000.), -1);
    }

    #[test]
    fn loss_is_distinct_from_a_slow_first_compile() {
        assert_eq!(P::connection(59_999., -1., false, 0.), -1.);
        assert_eq!(P::connection(60_000., -1., false, 0.), 120_000.);
        assert_eq!(P::connection(60_001., -1., false, 120_000.), 0.);
        assert_eq!(P::connection(1_000., 5_000., true, 0.), -2.);
        assert_eq!(P::connection(120_000., 4_999., true, 0.), -1.);
        assert!(!P::later(2) && P::later(3));
    }

    #[test]
    fn one_start_retry_two_restores_then_cooldown() {
        let lost = "Device was lost";
        assert_eq!(P::recover(lost, false, false, false, 0, 0.), 1);
        assert_eq!(P::recover(lost, false, false, false, 1, 0.), 0);
        assert_eq!(P::recover("adapter", false, true, false, 0, 0.), 1);
        assert_eq!(P::recover("adapter", true, true, false, 0, 0.), 0);
        assert_eq!(P::recover(lost, true, false, true, 0, 0.), 0);
        assert_eq!(P::recover(lost, false, false, true, 1, 1.), 3);
        assert_eq!(P::recover("device_lost", false, false, true, 2, 59_999.), 0);
        assert_eq!(P::recover(lost, false, false, true, 2, 60_000.), 2);
        assert_eq!(P::recover("validation", false, false, true, 0, 0.), 0);
        assert!(P::second(true, true) && !P::second(true, false));
    }

    #[test]
    fn first_status_starts_one_tile_wait() {
        assert_eq!(P::hold(false, false, 2_001., -2.), -1.);
        let until = P::hold(true, false, 1_990., -2.);
        assert_eq!(until, 2_390.);
        assert_eq!(P::hold(true, false, 2_100., until), until);
        assert_eq!(P::hold(true, false, 2_391., until), -1.);
        assert_eq!(P::hold(true, true, 2_100., until), -1.);
    }
}
