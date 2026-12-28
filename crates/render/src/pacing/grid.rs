//! Output surfaces describe their physical limits. The engine chooses the
//! profile, render grid, presentation grid and available output sizes.
use wasm_bindgen::prelude::wasm_bindgen;

pub(super) const HEIGHTS: [u32; 8] = [540, 720, 900, 1080, 1440, 2160, 2880, 4320];
pub(super) const MAX_EDGE: f64 = 16384.;
fn physical(n: f64, minimum: f64) -> f64 {
    if n.is_finite() && n > 0. { n } else { minimum }
}

/// Returns width, height, scale, resolved width and height, profile, menu
/// mask, and the initial spatial scale. A stereo layer is already in pixels.
#[wasm_bindgen]
pub fn pe_display_grid(
    w: f64,
    h: f64,
    dpr: f64,
    max_edge: f64,
    requested: u32,
    mobile: bool,
    cores: u32,
    output: u32,
    stereo: bool,
    fixed: f64,
) -> Vec<f64> {
    let w = physical(w, 64.);
    let h = physical(h, 48.);
    let profile = match requested {
        1..=5 => requested,
        _ if mobile => 1,
        _ if w < 740. || (1..=4).contains(&cores) => 2,
        _ => 3,
    };
    let low = profile <= 2;
    let limit = if max_edge.is_finite() && max_edge >= 64. {
        max_edge.floor()
    } else {
        MAX_EDGE
    };
    let ratio = (if stereo {
        1.
    } else {
        physical(dpr, 1.).min(2.)
    })
    .min(limit / w)
    .min(limit / h);
    let width = (w * ratio).round().max(64.);
    let height = (h * ratio).round().max(48.);
    let mut menu = 1u32 | (1u32 << 9);
    for (i, n) in HEIGHTS.iter().enumerate() {
        if f64::from(*n) < height || output == i as u32 + 1 {
            menu |= 1u32 << (i + 1);
        }
    }
    let (rw, rh) = if stereo {
        let budget = if low { 1_300_000. } else { 16_000_000. };
        let fit = (budget / (width * height)).sqrt().min(1.);
        ((width * fit).round(), (height * fit).round())
    } else if (1..=9).contains(&output) {
        let desired = if output == 9 {
            height
        } else {
            height.min(f64::from(HEIGHTS[output as usize - 1]))
        };
        ((width * desired / height).round(), desired)
    } else {
        let scale = if low {
            ratio.min(1280. / w).min(960. / h)
        } else {
            ratio
        };
        ((w * scale).round(), (h * scale).round())
    };
    let start = if super::fixed_scale(fixed) {
        fixed
    } else if profile == 1 {
        0.66
    } else {
        super::Resolution::new(low, None).start
    };
    vec![
        width,
        height,
        ratio,
        rw.clamp(64., width),
        rh.clamp(48., height),
        f64::from(profile),
        f64::from(menu),
        start,
    ]
}

#[cfg(test)]
mod tests {
    use super::pe_display_grid as grid;
    #[test]
    fn display_grid_keeps_device_limits_separate_from_scene_budgets() {
        let auto = grid(1920., 1080., 2., 16384., 0, false, 4, 0, false, 0.);
        assert_eq!(&auto[..6], &[3840., 2160., 2., 1280., 720., 2.]);
        assert_eq!(auto[7], 0.73);
        let standard = grid(1920., 1080., 2., 16384., 0, false, 8, 0, false, 0.);
        assert_eq!(standard[7], 0.88);
        let vr = grid(7320., 3200., 3., 16384., 0, true, 8, 9, true, 0.91);
        assert_eq!(&vr[..3], &[7320., 3200., 1.]);
        assert!(vr[3] * vr[4] < 1_302_000.);
        assert_eq!(vr[5], 1.);
        assert_eq!(vr[7], 0.91);
        let custom = grid(900., 540., 2., 1024., 5, true, 1, 8, false, 0.);
        assert_eq!(custom[0], 1024.);
        assert_eq!(custom[5], 5.);
        assert_eq!(custom[6] as u32, 1 | 2 | 256 | 512);
    }
}
