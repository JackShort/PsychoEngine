//! Exact Rust port of `tools/live/coverage.mjs`: decodes `rg16float` binary16
//! additive fragment counts (`depthPassed`, `positiveWeight`), builds
//! histograms & bounds, and generates the overdraw heatmap PNG.
use super::image_io::encode_png;
use crate::bundle::Res;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// Maximum PNG budget matching `tools/preview.mjs` (`40 * 1024 * 1024`).
pub const COVERAGE_IMAGE_BUDGET: usize = 40 * 1024 * 1024;

#[derive(Clone, Debug)]
struct Histogram {
    pixels: u64,
    fragments: u64,
    overlap: u64,
    peak: u32,
    saturated: u64,
    bins: [u64; 8],
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
}

impl Histogram {
    fn new() -> Self {
        Self {
            pixels: 0,
            fragments: 0,
            overlap: 0,
            peak: 0,
            saturated: 0,
            bins: [0; 8],
            min_x: u32::MAX,
            min_y: u32::MAX,
            max_x: 0,
            max_y: 0,
        }
    }

    #[inline]
    fn add(&mut self, n: u32, x: u32, y: u32) {
        let bin = if n < 4 {
            n as usize
        } else if n < 8 {
            4
        } else if n < 16 {
            5
        } else if n < 32 {
            6
        } else {
            7
        };
        self.bins[bin] += 1;
        if n == 0 {
            return;
        }
        self.pixels += 1;
        self.fragments += u64::from(n);
        if n > 1 {
            self.overlap += 1;
        }
        if n > self.peak {
            self.peak = n;
        }
        if n == 2048 {
            self.saturated += 1;
        }
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x + 1);
        self.max_y = self.max_y.max(y + 1);
    }

    fn to_json(&self, total_pixels: u64) -> Value {
        let mean = if self.pixels > 0 {
            json!(self.fragments as f64 / self.pixels as f64)
        } else {
            Value::Null
        };
        let fraction = if total_pixels > 0 {
            self.pixels as f64 / total_pixels as f64
        } else {
            0.0
        };
        let bounds = if self.pixels > 0 {
            json!([self.min_x, self.min_y, self.max_x, self.max_y])
        } else {
            Value::Null
        };
        json!({
            "pixels": self.pixels,
            "fragments": self.fragments,
            "overlap": self.overlap,
            "peak": self.peak,
            "saturated": self.saturated,
            "bins": self.bins,
            "bounds": bounds,
            "mean": mean,
            "fraction": fraction,
            "lowerBound": self.saturated > 0,
        })
    }
}

/// Additive unit counts remain exact through 2048 in a binary16 plane.
/// Mirrors `read()` in `tools/live/coverage.mjs` bit-for-bit.
pub fn decode_f16_count(bits: u16) -> Res<u32> {
    if bits == 0 {
        return Ok(0);
    }
    if bits > 0x6800 {
        return Err("Coverage count outside binary16 range".into());
    }
    let exp = i32::from(bits >> 10) - 25;
    let mant = 1024u32 + u32::from(bits & 1023);
    if exp >= 0 {
        mant.checked_shl(exp as u32)
            .ok_or_else(|| "Coverage count outside binary16 range".into())
    } else {
        let shift = (-exp) as u32;
        if shift >= 32 || (mant & ((1u32 << shift) - 1)) != 0 {
            return Err("Non-integer coverage".into());
        }
        Ok(mant >> shift)
    }
}

/// Heatmap pixel color matching `tools/live/coverage.mjs` lines 66-69.
#[inline]
pub fn heatmap_pixel(depth_passed: u32, positive_weight: u32) -> [u8; 4] {
    let a = depth_passed;
    let b = positive_weight;
    let r = if b > 1 {
        125u32.saturating_add(b.saturating_mul(26)).min(255) as u8
    } else if b > 0 {
        19
    } else if a > 0 {
        110
    } else {
        0
    };
    let g = if b > 1 {
        224u32.saturating_sub(b.saturating_mul(13)).max(15) as u8
    } else if b > 0 {
        156
    } else if a > 0 {
        32
    } else {
        0
    };
    let bl = if b > 1 {
        32
    } else if b > 0 {
        211
    } else if a > 0 {
        169
    } else {
        0
    };
    [r, g, bl, 255]
}

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// Analyze decoded `rg16float` band readbacks into the exact `coverage.mjs`
/// JSON report plus optional PNG bytes (with `sha256` embedded when produced).
pub fn analyze_coverage_strips(
    meter: &Value,
    tick: u32,
    width: u32,
    height: u32,
    strips: &[(u32, u32, &[u8])],
    max_image_bytes: usize,
) -> Res<(Value, Option<Vec<u8>>)> {
    let mut all = Histogram::new();
    let mut contributing = Histogram::new();
    let want_image = max_image_bytes > 0;
    let mut rgba = if want_image {
        vec![0u8; (width as usize) * (height as usize) * 4]
    } else {
        Vec::new()
    };

    for &(top, rows, raw) in strips {
        let expected = (rows as usize) * (width as usize) * 4;
        if raw.len() != expected {
            return Err("Coverage readback length".into());
        }
        let count = (width as usize) * (rows as usize);
        for j in 0..count {
            let a_bits = u16::from_le_bytes([raw[4 * j], raw[4 * j + 1]]);
            let b_bits = u16::from_le_bytes([raw[4 * j + 2], raw[4 * j + 3]]);
            let a = decode_f16_count(a_bits)?;
            let b = decode_f16_count(b_bits)?;
            if b > a {
                return Err("Coverage mismatch".into());
            }
            let x = (j % width as usize) as u32;
            let y = top + (j / width as usize) as u32;
            all.add(a, x, y);
            contributing.add(b, x, y);
            if want_image {
                let offset = ((top as usize) * (width as usize) + j) * 4;
                rgba[offset..offset + 4].copy_from_slice(&heatmap_pixel(a, b));
            }
        }
    }

    let total_pixels = u64::from(width) * u64::from(height);
    let mut result = meter.as_object().cloned().unwrap_or_else(Map::new);
    result.insert("tick".into(), json!(tick));
    result.insert("kind".into(), json!("post-depth-discard"));
    result.insert("depthPassed".into(), all.to_json(total_pixels));
    result.insert("positiveWeight".into(), contributing.to_json(total_pixels));
    result.insert("histogramStarts".into(), json!([0, 1, 2, 3, 4, 8, 16, 32]));

    let mut png_out = None;
    if want_image {
        let png = encode_png(width, height, &rgba)?;
        if png.len() > max_image_bytes {
            result.insert(
                "imageUnavailable".into(),
                json!("Coverage image exceeds the diagnostic budget"),
            );
        } else {
            result.insert("sha256".into(), json!(sha256_hex(&png)));
            png_out = Some(png);
        }
    }
    Ok((Value::Object(result), png_out))
}

/// Validate `report["extensions"]["coverage"]`, read `@coverage` in bounded
/// bands via `Renderer::extension_data_now`, and return `(coverage_json, png_bytes)`.
pub fn measure_draw(
    renderer: &render::Renderer,
    report: &Value,
    frame: u32,
    tick: u32,
    selection: &Value,
    max_image_bytes: usize,
) -> Res<(Value, Option<Vec<u8>>)> {
    let plugin = selection["plugin"]
        .as_str()
        .ok_or("measureDraw missing plugin")?;
    let pass = selection["pass"]
        .as_str()
        .ok_or("measureDraw missing pass")?;
    let ext = &report["extensions"];
    let meter = &ext["coverage"];
    let expected_pass_name = format!("plugin.{plugin}.{pass}");
    let owner_has_pass = ext["packages"]
        .as_array()
        .and_then(|pkgs| pkgs.iter().find(|p| p["id"].as_str() == Some(plugin)))
        .and_then(|owner| owner["passes"].as_array())
        .is_some_and(|passes| {
            passes.iter().any(|s| {
                s["name"].as_str() == Some(expected_pass_name.as_str())
                    && s["order"] == meter["order"]
                    && s["executed"] == true
            })
        });

    if !meter.is_object()
        || meter["plugin"].as_str() != Some(plugin)
        || meter["pass"].as_str() != Some(pass)
        || meter["frame"].as_u64() != Some(u64::from(frame))
        || ext["frame"].as_u64() != Some(u64::from(frame))
        || ext["tick"].as_u64() != Some(u64::from(tick))
        || meter["format"].as_str() != Some("rg16float")
        || meter["saturation"].as_u64() != Some(2048)
        || !owner_has_pass
    {
        return Err("The selected draw has no measurement on this frame".into());
    }

    let size = meter["size"]
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or("Mismatched draw measurement size")?;
    let width = size[0].as_u64().ok_or("Mismatched draw measurement size")? as u32;
    let height = size[1].as_u64().ok_or("Mismatched draw measurement size")? as u32;
    let internal = report["internal"].as_array();
    let internal_w = internal.and_then(|a| a.first()).and_then(Value::as_u64);
    let internal_h = internal.and_then(|a| a.get(1)).and_then(Value::as_u64);
    if internal_w != Some(u64::from(width))
        || internal_h != Some(u64::from(height))
        || width < 1
        || height < 1
        || u64::from(width) * u64::from(height) > 8_388_608
    {
        return Err("Mismatched draw measurement size".into());
    }

    let stride = (u64::from(width) * 4).div_ceil(256) * 256;
    let band = ((2_097_152u64 / stride) as u32).max(1);
    let mut owned_strips: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    let mut top = 0u32;
    while top < height {
        let rows = band.min(height - top);
        let raw = renderer.extension_data_now(plugin, "@coverage", 0, top, width, rows)?;
        if raw.len() != (rows as usize) * (width as usize) * 4 {
            return Err("Coverage readback length".into());
        }
        owned_strips.push((top, rows, raw));
        top += rows;
    }
    let refs: Vec<(u32, u32, &[u8])> = owned_strips
        .iter()
        .map(|(t, r, v)| (*t, *r, v.as_slice()))
        .collect();
    analyze_coverage_strips(meter, tick, width, height, &refs, max_image_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode exact integer 0..=2048 into IEEE-754 binary16 bits for tests.
    fn encode_f16_int(n: u32) -> u16 {
        if n == 0 {
            return 0;
        }
        let msb = 31 - n.leading_zeros();
        let exp = (msb + 15) as u16;
        let mant = if msb <= 10 {
            ((n ^ (1 << msb)) << (10 - msb)) as u16
        } else {
            ((n ^ (1 << msb)) >> (msb - 10)) as u16
        };
        (exp << 10) | mant
    }

    #[test]
    fn binary16_integer_counts_decode_identically_to_coverage_mjs() {
        for n in 0..=2048u32 {
            let bits = encode_f16_int(n);
            assert_eq!(decode_f16_count(bits).unwrap(), n, "n={n}");
        }
        assert!(decode_f16_count(0x6801).is_err());
        assert!(decode_f16_count(0x3800).is_err()); // 0.5
        assert!(decode_f16_count(0x0001).is_err()); // subnormal
    }

    #[test]
    fn coverage_analysis_matches_histograms_bounds_and_heatmap_colors() {
        // 4x2 image:
        // (0,0): a=0, b=0 (empty)
        // (1,0): a=1, b=0 (zero-weight depth-passed)
        // (2,0): a=1, b=1 (single contributing)
        // (3,0): a=5, b=3 (overlapping)
        // (0,1): a=2048, b=2048 (saturated)
        // (1,1)..(3,1): empty
        let pixels = [
            (0u32, 0u32),
            (1, 0),
            (1, 1),
            (5, 3),
            (2048, 2048),
            (0, 0),
            (0, 0),
            (0, 0),
        ];
        let mut raw = Vec::with_capacity(pixels.len() * 4);
        for (a, b) in pixels {
            raw.extend_from_slice(&encode_f16_int(a).to_le_bytes());
            raw.extend_from_slice(&encode_f16_int(b).to_le_bytes());
        }
        let meter = json!({
            "plugin": "vfx",
            "pass": "sprite",
            "frame": 7,
            "order": 2,
            "format": "rg16float",
            "saturation": 2048,
            "size": [4, 2]
        });
        let (report, png) =
            analyze_coverage_strips(&meter, 42, 4, 2, &[(0, 2, &raw)], COVERAGE_IMAGE_BUDGET)
                .unwrap();
        let png = png.expect("coverage PNG");
        assert_eq!(report["tick"], 42);
        assert_eq!(report["kind"], "post-depth-discard");
        assert_eq!(report["histogramStarts"], json!([0, 1, 2, 3, 4, 8, 16, 32]));
        assert_eq!(report["sha256"], sha256_hex(&png));

        let dp = &report["depthPassed"];
        assert_eq!(dp["pixels"], 4);
        assert_eq!(dp["fragments"], 1 + 1 + 5 + 2048);
        assert_eq!(dp["overlap"], 2);
        assert_eq!(dp["peak"], 2048);
        assert_eq!(dp["saturated"], 1);
        assert_eq!(dp["lowerBound"], true);
        assert_eq!(dp["bounds"], json!([0, 0, 4, 2]));
        assert_eq!(dp["bins"], json!([4, 2, 0, 0, 1, 0, 0, 1]));

        let pw = &report["positiveWeight"];
        assert_eq!(pw["pixels"], 3);
        assert_eq!(pw["fragments"], 1 + 3 + 2048);
        assert_eq!(pw["overlap"], 2);
        assert_eq!(pw["peak"], 2048);
        assert_eq!(pw["saturated"], 1);
        assert_eq!(pw["bins"], json!([5, 1, 0, 1, 0, 0, 0, 1]));

        // Verify heatmap colors match tools/live/coverage.mjs
        assert_eq!(heatmap_pixel(0, 0), [0, 0, 0, 255]);
        assert_eq!(heatmap_pixel(1, 0), [110, 32, 169, 255]);
        assert_eq!(heatmap_pixel(1, 1), [19, 156, 211, 255]);
        assert_eq!(heatmap_pixel(5, 3), [125 + 3 * 26, 224 - 3 * 13, 32, 255]);
        assert_eq!(heatmap_pixel(2048, 2048), [255, 15, 32, 255]);
    }

    #[test]
    fn coverage_rejects_contributing_exceeding_depth_passed() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&encode_f16_int(1).to_le_bytes());
        raw.extend_from_slice(&encode_f16_int(2).to_le_bytes());
        let meter = json!({"plugin":"p","pass":"d","frame":1,"order":0,"format":"rg16float","saturation":2048,"size":[1,1]});
        assert!(analyze_coverage_strips(&meter, 0, 1, 1, &[(0, 1, &raw)], 0).is_err());
    }
}
