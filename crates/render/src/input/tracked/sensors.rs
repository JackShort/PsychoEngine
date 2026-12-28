//! The headset reports reference-space measurements, never game actions.
//! This layer calibrates poses, hand tracking and the in-world menu together.
use super::{axis, number, pos, rounded};
use serde_json::{Value, json};
use std::f64::consts::{FRAC_PI_6, PI};

fn components<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let items = v.as_array()?;
    if items.len() != N || !items.iter().all(Value::is_number) {
        return None;
    }
    Some(std::array::from_fn(|i| number(&items[i])))
}
const IDENTITY: [f64; 4] = [0., 0., 0., 1.];
fn quaternion(v: &Value) -> [f64; 4] {
    components(v).unwrap_or(IDENTITY)
}
fn vector(v: &Value) -> [f64; 3] {
    components(v).unwrap_or_default()
}
fn norm(v: &[f64]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}
fn yaw([x, y, z, w]: [f64; 4]) -> f64 {
    let (a, b) = (2. * (x * z + w * y), 1. - 2. * (x * x + y * y));
    if a.abs() + b.abs() < 1e-6 {
        0.
    } else {
        a.atan2(b)
    }
}
fn heading(yaw: f64) -> [f64; 4] {
    [0., (yaw * 0.5).sin(), 0., (yaw * 0.5).cos()]
}
fn multiply([x, y, z, w]: [f64; 4], [u, v, s, t]: [f64; 4]) -> [f64; 4] {
    [
        w * u + x * t + y * s - z * v,
        w * v - x * s + y * t + z * u,
        w * s + x * v - y * u + z * t,
        w * t - x * u - y * v - z * s,
    ]
}
fn normalized(q: [f64; 4]) -> [f64; 4] {
    let n = norm(&q);
    if n > 1e-8 { q.map(|x| x / n) } else { IDENTITY }
}
fn rotate([x, y, z, w]: [f64; 4], [a, b, c]: [f64; 3]) -> [f64; 3] {
    let (u, v, t) = (
        2. * (y * c - z * b),
        2. * (z * a - x * c),
        2. * (x * b - y * a),
    );
    [
        a + w * u + (y * t - z * v),
        b + w * v + (z * u - x * t),
        c + w * t + (x * v - y * u),
    ]
}
fn calibrated(v: &Value, offset: &Value) -> Option<Value> {
    let mut position: [f64; 3] = components(&v["position"])?;
    let mut orientation: [f64; 4] = components(&v["orientation"])?;
    if offset.is_object() {
        let origin = vector(&offset["origin"]);
        let q = heading(number(&offset["yaw"]));
        position = rotate(q, std::array::from_fn(|i| position[i] - origin[i]));
        orientation = normalized(multiply(q, orientation));
    }
    Some(json!({"position":position,"orientation":orientation}))
}
fn hand(v: &Value, offset: &Value, previous: bool) -> Option<Value> {
    let wrist = calibrated(&v["wrist"], offset)?;
    let thumb = calibrated(&v["thumbTip"], offset)?;
    let index = calibrated(&v["indexTip"], offset)?;
    let a = vector(&thumb["position"]);
    let b = vector(&index["position"]);
    let d = norm(&[a[0] - b[0], a[1] - b[1], a[2] - b[2]]);
    let pinch = rounded((1. - (d - 0.012) / (0.065 - 0.012)).clamp(0., 1.), 1000.);
    let pinching = pinch >= if previous { 0.55 } else { 0.75 };
    Some(json!({"wrist":wrist,"thumbTip":thumb,"indexTip":index,"pinch":pinch,"pinching":pinching}))
}
fn pointing(hand: &Value) -> Value {
    let tip = vector(&hand["indexTip"]["position"]);
    let wrist = vector(&hand["wrist"]["position"]);
    let d = [tip[0] - wrist[0], tip[1] - wrist[1], tip[2] - wrist[2]];
    let angle = if norm(&d) > 1e-5 {
        (-d[0]).atan2(-d[2])
    } else {
        yaw(quaternion(&hand["wrist"]["orientation"]))
    };
    json!({"position":tip,"orientation":heading(angle)})
}
fn source(c: &Value, offset: &Value) -> Value {
    let mut buttons = 0u32;
    let mut levels = [0.; 2];
    if let Some(keys) = c["buttons"].as_array() {
        for (i, b) in keys.iter().take(24).enumerate() {
            let pressed = b["pressed"] == true;
            let v = b["value"]
                .as_f64()
                .unwrap_or(if pressed { 1. } else { 0. })
                .clamp(0., 1.);
            if pressed || v >= 0.5 {
                buttons |= 1 << i
            }
            if i < 2 {
                levels[i] = rounded(v, 1000.)
            }
        }
    }
    let mut stick = [0.; 2];
    if let Some(axes) = c["axes"].as_array().filter(|a| a.len() >= 2) {
        let start = if axes.len() >= 4 { 2 } else { 0 };
        stick = [axis(&axes[start]), axis(&axes[start + 1])];
    }
    let mut out = json!({"trigger":levels[0],"squeeze":levels[1],"thumbstick":stick,"hasHaptics":c["hasHaptics"]==true});
    if let Some(aim) = calibrated(&c["aim"], offset) {
        out["aim"] = aim
    }
    if let Some(grip) = calibrated(&c["grip"], offset) {
        out["grip"] = grip
    }
    if let Some(h) = hand(&c["hand"], offset, c["pinching"] == true) {
        if out["aim"].is_null() {
            out["aim"] = pointing(&h)
        }
        out["hand"] = h;
    }
    let select = c["select"] == true
        || buttons & 1 != 0
        || levels[0] >= 0.5
        || out["hand"]["pinching"] == true;
    let squeeze = c["squeezePressed"] == true || buttons & 2 != 0 || levels[1] >= 0.5;
    out["select"] = json!(select);
    out["squeezePressed"] = json!(squeeze);
    out["buttons"] = json!(buttons | ((select as u32) << 6) | ((squeeze as u32) << 7));
    out
}
fn sources(q: &Value) -> Value {
    let mut out = json!({"left":null,"right":null});
    let mut count = 0;
    if let Some(rows) = q["sources"].as_array() {
        for row in rows {
            if let Some(side @ ("left" | "right")) = row["side"].as_str() {
                out[side] = source(row, &q["offset"]);
                count += 1;
            }
        }
    }
    out["count"] = json!(count);
    out
}
fn preview(q: &Value) -> Value {
    let mut out = Value::Null;
    for side in ["left", "right"] {
        let h = &q["inputs"][side];
        for key in ["grip", "aim", "wrist"] {
            let v = if key == "wrist" && !h["hand"]["wrist"].is_null() {
                &h["hand"]["wrist"]
            } else {
                &h[key]
            };
            if let Some(pose) = calibrated(v, &Value::Null) {
                out[side][key] = pose
            }
        }
    }
    if !out.is_null() && q["actors"].as_array().is_some_and(|a| !a.is_empty()) {
        out["actors"] = q["actors"].clone();
    }
    out
}
fn anchor(q: &Value) -> Value {
    let cfg = &q["config"];
    let setting =
        |k: &str, default: f64, lo: f64, hi: f64| cfg[k].as_f64().unwrap_or(default).clamp(lo, hi);
    let dimension = |i: usize, d: f64| q["size"][i].as_f64().filter(|x| *x != 0.).unwrap_or(d);
    let aspect = dimension(1, 720.) / dimension(0, 1280.);
    let width = setting("width", 1.5, 0.3, 6.);
    let height = setting("height", width * aspect, 0.2, 4.);
    let radius = setting("curvatureRadius", 2., 0., 100.);
    let segments = if radius > 0. {
        setting("segments", 8., 2., 16.).round() as u32
    } else {
        1
    };
    let distance = setting("distance", 1.5, 0.4, 8.);
    let v = setting("verticalOffset", 0., -2., 2.);
    let p = vector(&q["head"]["position"]);
    let orientation = heading(yaw(quaternion(&q["head"]["orientation"])));
    let f = rotate(normalized(orientation), [0., 0., -1.]);
    let center = [
        pos(p[0] + f[0] * distance),
        pos(p[1] + v),
        pos(p[2] + f[2] * distance),
    ];
    json!({"space":"xr","center":center,"orientation":orientation.map(pos),"width":pos(width),"height":pos(height),
        "curvatureRadius":pos(radius),"segments":segments,"depth":if cfg["depth"]=="scene"{"scene"}else{"always"},"twoSided":cfg["twoSided"]!=false})
}
fn turn(q: &Value) -> f64 {
    let yaw = number(&q["yaw"]);
    let direction = number(&q["direction"]);
    if direction == 0. {
        return yaw;
    }
    let step = q["angle"]
        .as_f64()
        .filter(|x| *x != 0.)
        .unwrap_or(FRAC_PI_6)
        .abs()
        .clamp(0.05, PI);
    let mut next = (yaw - direction.signum() * step) % (2. * PI);
    if next > PI {
        next -= 2. * PI
    } else if next < -PI {
        next += 2. * PI
    }
    pos(next)
}
pub(super) fn request(mode: &str, q: &Value) -> Value {
    let quat = || quaternion(&q["q"]);
    match mode {
        "sources" => sources(q),
        "hand" => hand(&q["hand"], &q["offset"], q["pinching"] == true).unwrap_or_default(),
        "anchor" => anchor(q),
        "preview" => preview(q),
        "yaw" => json!(yaw(quat())),
        "heading" => json!(heading(number(&q["angle"]))),
        "multiply" => json!(multiply(quat(), quaternion(&q["r"]))),
        "normalize" => json!(normalized(quat())),
        "rotate" => json!(rotate(quat(), vector(&q["v"]))),
        "forward" => json!(rotate(normalized(quat()), [0., 0., -1.])),
        "pose" => calibrated(&q["pose"], &q["offset"]).unwrap_or_default(),
        "turn" => json!(turn(q)),
        "floor" => json!(
            q["height"]
                .as_f64()
                .unwrap_or(if q["space"] == "local-floor" { 1.6 } else { 0. })
        ),
        "recenter" => {
            let mut origin = vector(&q["head"]["position"]);
            if q["space"] != "local" {
                origin[1] = 0.
            }
            json!({"origin":origin,"yawOffset":pos(-yaw(quaternion(&q["head"]["orientation"])))})
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tracks_button_edges_and_calibrates_floor_space() {
        let raw = json!({"sources":[{"side":"left","buttons":[{"value":0.4999},{"pressed":true}],"axes":[0.2,-0.7,1.3,-0.4]}]});
        let c = sources(&raw);
        assert_eq!(c["left"]["buttons"], 194);
        assert_eq!(c["left"]["thumbstick"], json!([1.0, -0.4]));
        let recenter = request(
            "recenter",
            &json!({"space":"local-floor","head":{"position":[1.,1.6,2.]}}),
        );
        assert_eq!(recenter["origin"], json!([1., 0., 2.]));
        assert_eq!(request("turn", &json!({"direction":1})), json!(-0.5236));
    }
}
