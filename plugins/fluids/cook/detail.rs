//! Planning for the optional detailed GPU layer. The grid choice repeats the
//! guest's f32 arithmetic, so the numbers match its `detailInfo` query.
use super::document::{Result, number, typed};
use serde_json::{Value, json};

const BRICKS: [u32; 2] = [512, 128];
const PARTICLES: [u32; 2] = [131_072, 32_768];
const ATLAS: [u32; 2] = [512, 640];

fn root3(x: f32) -> f32 {
    if x <= 0. {
        return 0.;
    }
    let mut y = f32::from_bits(x.to_bits() / 3 + 709_921_077);
    for _ in 0..4 {
        y = (2. * y + x / (y * y)) / 3.
    }
    y
}
fn fit(size: [f32; 3], bricks: u32, particles: u32, volume: f32, rows: u32) -> [u32; 3] {
    let whole = size[0] * size[1] * size[2];
    let mut h = root3(whole / (512. * bricks as f32)).max(root3(8. * volume / particles as f32));
    let mut n = [1u32; 3];
    for _ in 0..96 {
        n = size.map(|s| ((s / (8. * h) + 0.5) as u32).clamp(1, 16));
        let columns = ATLAS[0] / (8 * n[0]);
        let gas = (8 * n[2]).div_ceil(columns) * 8 * n[1];
        let fine = (4 * n[2]).div_ceil(columns) * 16 * n[1];
        let cell = whole / (512 * n[0] * n[1] * n[2]) as f32;
        let full = cell * particles as f32 >= 7.999 * volume || n == [1; 3];
        if n[0] * n[1] * n[2] <= bricks && gas <= rows && fine <= rows && full {
            break;
        }
        h *= 1.03;
    }
    n
}
/// Grid, cell size and liquid capacity of one region in both profiles.
pub fn plan(size: [f64; 3], liquid: bool, share: u64, capacity: f64, initial: f64) -> Value {
    let size = size.map(|x| x as f32);
    let volume = if liquid {
        (capacity as f32).max(1.15 * initial as f32)
    } else {
        0.
    };
    let share = share as u32;
    let rows = [0, 1].map(|q| {
        let n = fit(
            size,
            BRICKS[q] / share,
            PARTICLES[q] / share,
            volume,
            ATLAS[1] / share,
        )
        .map(|k| 8 * k);
        let spacing: [f64; 3] = std::array::from_fn(|k| size[k] as f64 / n[k] as f64);
        let particles = if liquid { PARTICLES[q] / share } else { 0 };
        json!({"cells":n,"cellSize":spacing,"particles":particles,
            "capacityM3":spacing.iter().product::<f64>()/8.*particles as f64})
    });
    json!({"standard":rows[0],"compact":rows[1]})
}
/// Validate one region's settings and return them.
pub fn check(config: &Value, rules: &Value, solver: u64, mode: u64, path: &str) -> Result<()> {
    typed(config, rules, path, false)?;
    if !matches!(solver, 2 | 3 | 5) || mode == 2 {
        return Err(format!(
            "{path} requires gas3d, shallow or flip3d in visual or combined mode"
        ));
    }
    if config.get("region").is_some() || !config["enabled"].is_boolean() {
        return Err(format!(
            "{path} requires explicit enabled. Its region comes from the owner"
        ));
    }
    Ok(())
}
/// Count the coarse cells whose centre lies inside a box or disc source.
/// The committed solver feeds only those. A linked source moves at runtime.
pub fn covered(region: &Value, row: &Value, solver: u64) -> Option<u64> {
    let shape = row["shape"].as_u64().unwrap_or(2);
    if solver > 3 || !matches!(shape, 2 | 3) || row.get("target").is_some() {
        return None;
    }
    let v = |o: &Value, k: &str, d: f64| -> [f64; 3] {
        std::array::from_fn(|i| o[k][i].as_f64().unwrap_or(d))
    };
    let quat = |o: &Value| -> [f64; 4] {
        std::array::from_fn(|i| o["rotation"][i].as_f64().unwrap_or([0., 0., 0., 1.][i]))
    };
    let (size, n) = (v(region, "size", 1.), v(region, "resolution", 1.));
    let (origin, turn) = (v(region, "center", 0.), quat(region));
    let (center, half, q) = (v(row, "center", 0.), v(row, "half", 0.5), quat(row));
    let back = [-q[0], -q[1], -q[2], q[3]];
    let mut hits = 0;
    for z in 0..n[2] as u64 {
        for y in 0..n[1] as u64 {
            for x in 0..n[0] as u64 {
                let c = [x, y, z];
                let local = std::array::from_fn(|i| size[i] * ((c[i] as f64 + 0.5) / n[i] - 0.5));
                let p = rotate(turn, local);
                let mut d: [f64; 3] = std::array::from_fn(|i| origin[i] + p[i] - center[i]);
                if solver == 3 || shape == 3 {
                    d[1] = 0.
                }
                let d = rotate(back, d);
                hits += (0..3).all(|i| d[i].abs() <= half[i]) as u64;
            }
        }
    }
    Some(hits)
}
fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let u = [q[0], q[1], q[2]];
    let t = cross(u, v).map(|x| 2. * x);
    let s = cross(u, t);
    std::array::from_fn(|i| v[i] + q[3] * t[i] + s[i])
}
/// Two detailed regions need half of the shared pool each.
pub fn share(config: &Value, others: &mut Vec<u64>, path: &str) -> Result<u64> {
    let n = match config.get("share") {
        Some(v) => number(v, &format!("{path}.share"), 1., 2.)? as u64,
        None => 1,
    };
    if !others.is_empty() && (n != 2 || others.contains(&1)) {
        return Err(format!(
            "{path}.share must be 2 on both regions when two regions use detail"
        ));
    }
    others.push(n);
    Ok(n)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grids() {
        let gas = plan([2.2, 3.2, 2.2], false, 1, 0., 0.);
        assert!(gas["standard"]["cells"][1].as_u64() > gas["standard"]["cells"][0].as_u64());
        assert_eq!(gas["standard"]["particles"], 0);
        let mud = plan([5., 3.4, 8.], true, 1, 9., 0.);
        for profile in ["standard", "compact"] {
            assert!(mud[profile]["capacityM3"].as_f64().unwrap() >= 8.99);
        }
    }
    #[test]
    fn coverage() {
        let region = json!({"size":[2,2,2],"resolution":[4,4,4],"center":[0,1,0]});
        let hits = |half: f64| {
            covered(
                &region,
                &json!({"center":[0,1,0],"half":[half,half,half]}),
                2,
            )
            .unwrap()
        };
        assert_eq!((hits(0.2), hits(0.25), hits(1.)), (0, 8, 64));
        assert_eq!(covered(&region, &json!({"shape":1}), 2), None);
    }
}
