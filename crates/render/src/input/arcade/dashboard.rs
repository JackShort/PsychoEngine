//! Presentation decisions for games with the single-seat display. A client
//! supplies its viewport and the measured text widths. The same rows and clip
//! transform can then be consumed by a native surface or a browser canvas.
use super::{array, number, text};
use serde_json::{Value, json};

fn string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(x) => x.as_f64().unwrap_or_default().to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Object(_) => "[object Object]".into(),
        Value::Array(a) => a.iter().map(string).collect::<Vec<_>>().join(","),
    }
}
fn numeric(v: &Value) -> Option<f64> {
    match v {
        Value::Bool(b) => Some(if *b { 1. } else { 0. }),
        Value::String(s) if s.trim().is_empty() => Some(0.),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => v.as_f64(),
    }
}
fn finite(v: &Value) -> f64 {
    numeric(v).unwrap_or_default()
}
fn fallback<'a>(s: &'a str, other: &'a str) -> &'a str {
    if s.is_empty() { other } else { s }
}
fn tint<'a>(v: &'a Value, other: &'a str) -> &'a str {
    if world::valid_color(text(v)) {
        text(v)
    } else {
        other
    }
}
fn contrast(hex: &str) -> &'static str {
    let channel = |at: usize| {
        let v = u8::from_str_radix(&hex[at..at + 2], 16).unwrap_or_default() as f64 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    if 0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5) > 0.19 {
        "#061015"
    } else {
        "#ffffff"
    }
}
fn theme(ui: &Value) -> Value {
    let (style, base, default_hud) = match text(&ui["style"]) {
        "bold" => ("bold", "#ffb13a", "scoreboard"),
        "classic" => ("classic", "#f7d193", "classic"),
        "noir" => ("noir", "#f59481", "minimal"),
        _ => ("precision", "#8af5f0", "glass"),
    };
    let hud = match text(&ui["hud"]) {
        s @ ("glass" | "scoreboard" | "minimal" | "classic") => s,
        _ => default_hud,
    };
    let rtl = ui["direction"] == "rtl";
    let align = match text(&ui["align"]) {
        s @ ("left" | "center" | "right") => s,
        _ => {
            if rtl {
                "right"
            } else {
                "left"
            }
        }
    };
    let accent = tint(&ui["accent"], base);
    let secondary = tint(&ui["secondary"], "#ffcf83");
    json!({"palette":{"style":style,"align":align,"accent":accent,"secondary":secondary,"hud":hud},
        "lang":ui["lang"].as_str().unwrap_or("en"),"dir":if rtl{"rtl"}else{"ltr"},
        "colors":{"accent":accent,"secondary":secondary,"paper":tint(&ui["text"],"#f8f8f5"),"ink":contrast(accent)}})
}
fn clock(seconds: f64) -> String {
    let n = seconds.ceil().max(0.) as u64;
    format!("{}:{:02}", n / 60, n % 60)
}
// Round the actual binary value, including values just below a decimal tie.
// Splitting the fractional part keeps the residual exact through five digits.
fn fixed(n: f64, digits: usize) -> String {
    if n.abs() >= 1e19 {
        return format!("{n:.digits$}");
    }
    let scale = 10u64.pow(digits as u32);
    let fractional = n.abs().fract();
    let product = fractional * scale as f64;
    let split = fractional * 134217729.;
    let high = split - (split - fractional);
    let error = (high * scale as f64 - product) + (fractional - high) * scale as f64;
    let up = product.fract() > 0.5 || (product.fract() == 0.5 && error >= 0.);
    let last = product as u64 + u64::from(up);
    let whole = n.abs() as u64 + last / scale;
    let prefix = if n < 0. { "-" } else { "" };
    if digits == 0 {
        return format!("{prefix}{whole}");
    }
    format!("{prefix}{whole}.{:0digits$}", last % scale)
}
fn rows(base: &Value, values: &Value, kind: &str, order: &Value) -> Vec<Value> {
    let templates: Vec<_> = array(base)
        .iter()
        .filter(|b| b.is_object())
        .enumerate()
        .map(|(i, v)| {
            let id = if v["id"].is_null() {
                i.to_string()
            } else {
                string(&v["id"])
            };
            (id, v)
        })
        .collect();
    let mut fields: Vec<(String, &Value)> = vec![];
    if let Some(map) = values.as_object() {
        if order.is_array() {
            for key in array(order).iter().filter_map(Value::as_str) {
                if let Some(v) = map.get(key) {
                    fields.push((key.into(), v))
                }
            }
        } else {
            fields.extend(map.iter().map(|(k, v)| (k.clone(), v)));
        }
    }
    for (i, v) in array(values).iter().enumerate() {
        let id = if v["id"].is_null() {
            templates
                .get(i)
                .map(|(k, _)| k.to_owned())
                .unwrap_or_else(|| i.to_string())
        } else {
            string(&v["id"])
        };
        if let Some((_, old)) = fields.iter_mut().find(|(k, _)| k == &id) {
            *old = v
        } else {
            fields.push((id, v))
        }
    }
    let mut out = vec![];
    let mut append = |id: String, mut row: Value, raw: Option<&Value>| {
        if let Some(v) = raw {
            if v.is_null() || v == false {
                return;
            }
            if let Some(map) = v.as_object() {
                row.as_object_mut().unwrap().extend(map.clone())
            } else {
                row[kind] = v.clone()
            }
        }
        row["id"] = Value::String(id);
        if row["hidden"] != true && !row[kind].is_null() {
            out.push(row)
        }
    };
    for (id, b) in templates {
        let value = fields
            .iter()
            .position(|(k, _)| k == &id)
            .map(|i| fields.remove(i).1);
        append(id, b.clone(), value)
    }
    for (id, v) in fields {
        append(id, json!({}), Some(v))
    }
    out
}
fn stat(mut s: Value, accent: &str) -> Value {
    let style = match text(&s["style"]) {
        v @ ("score" | "clock" | "bar" | "text") => v,
        _ => {
            if finite(&s["max"]) > 0. {
                "bar"
            } else {
                "text"
            }
        }
    }
    .to_string();
    let slot = match text(&s["slot"]) {
        v @ ("left" | "right" | "center" | "bottom") => v,
        _ => {
            if style == "score" || style == "clock" {
                "center"
            } else {
                "left"
            }
        }
    }
    .to_string();
    let value = match numeric(&s["value"]) {
        Some(n) if style == "clock" => clock(n),
        Some(n) if !s["decimals"].is_null() => {
            fixed(n, finite(&s["decimals"]).clamp(0., 5.) as usize)
        }
        _ => string(&s["value"]),
    };
    let min = finite(&s["min"]);
    let max = numeric(&s["max"]).unwrap_or(1.);
    let fill = ((finite(&s["value"]) - min) / (max - min).max(0.0001)).clamp(0., 1.);
    s["label"] = json!(if !s["label"].is_null() {
        string(&s["label"])
    } else if numeric(&s["id"]).is_none() {
        string(&s["id"])
    } else {
        String::new()
    });
    s["style"] = json!(style);
    s["slot"] = json!(slot);
    s["fill"] = json!(fill);
    s["display"] = json!(format!(
        "{}{}{}",
        string(&s["prefix"]),
        value,
        string(&s["suffix"])
    ));
    let color = tint(&s["color"], accent);
    let segments = finite(&s["segments"]).clamp(0., 36.).floor() as u32;
    json!({"row":s,"tint":color,"ink":contrast(color),"segments":segments,"tracks":segments.max(1),"segmented":segments>1})
}
fn meter(v: &Value, accent: &str) -> Value {
    if !v.is_object() {
        return Value::Null;
    }
    let max = numeric(&v["max"]).unwrap_or(1.).max(0.001);
    let value = (finite(&v["value"]) / max).clamp(0., 1.);
    let lo = (finite(&v["zone"][0]) / max).clamp(0., 1.);
    let hi = (finite(&v["zone"][1]) / max).clamp(lo, 1.);
    let hit = hi > lo && value >= lo && value <= hi;
    let label = string(&v["label"]);
    let percent = (value * 100.).round() as u32;
    json!({"meter":{"value":value,"zone":[lo,hi],"hit":hit,"label":label},"tint":tint(&v["color"],accent),
        "fill":value*100.,"zone":lo*100.,"span":(hi-lo)*100.,"aria":fallback(&label,"Power"),"percent":percent,
        "spoken":format!("{percent}%{}",if hit{" · In range"}else{""})})
}
fn point(v: &Value) -> Option<[f64; 3]> {
    let p = v.as_array()?;
    if p.len() != 3 {
        return None;
    };
    Some([p[0].as_f64()?, p[1].as_f64()?, p[2].as_f64()?])
}
fn state(q: &Value) -> Value {
    let accent = tint(&q["accent"], "#8af5f0");
    let stats: Vec<_> = rows(&q["baseStats"], &q["stats"], "value", &q["statOrder"])
        .into_iter()
        .take(18)
        .map(|s| stat(s, accent))
        .collect();
    let cue = &q["callout"];
    let title = string(if cue.is_object() { &cue["title"] } else { cue });
    let body = string(&cue["body"]);
    let duration = finite(&cue["duration"]);
    let callout = json!({"id":format!("{}/{title}/{body}",string(&cue["id"])),"title":title,"body":body,"hidden":title.is_empty()&&body.is_empty(),
        "tint":tint(&cue["color"],accent),"duration":if duration>0.{duration.clamp(250.,60000.)}else{0.}});
    let prompt = &q["prompt"];
    let label = string(if prompt.is_object() {
        &prompt["label"]
    } else {
        prompt
    });
    let flash = &q["flash"];
    let strength = finite(if flash.is_object() {
        &flash["strength"]
    } else {
        flash
    })
    .clamp(0., if q["motion"] == true { 0.08 } else { 0.68 });
    let mut markers = vec![];
    let mut landmarks = vec![];
    let eye = point(&q["eye"]);
    for mut marker in rows(
        &q["baseMarkers"],
        &q["markers"],
        "position",
        &q["markerOrder"],
    ) {
        let Some(p) = point(&marker["position"]) else {
            continue;
        };
        let mut label = string(&marker["label"]);
        if !label.is_empty() {
            landmarks.push(label.clone())
        }
        if let Some(eye) = eye.filter(|_| marker["distance"] == true) {
            let meters = (0..3)
                .map(|i| (p[i] - eye[i]).powi(2))
                .sum::<f64>()
                .sqrt()
                .round() as u64;
            if !label.is_empty() {
                label.push_str("  ")
            }
            label.push_str(&format!("{meters} m"))
        }
        marker["label"] = json!(label);
        markers.push(marker);
        if markers.len() == 96 {
            break;
        }
    }
    json!({"stats":stats,"meter":meter(&q["meter"],accent),"prompt":{"action":prompt["action"],"label":label},"callout":callout,
        "markers":markers,"landmarks":landmarks.join(", "),"strength":strength,"flash":tint(&flash["color"],tint(&q["secondary"],"#ffcf83")),
        "crosshair":if q["crosshair"].is_null(){&q["defaultCrosshair"]}else{&q["crosshair"]}})
}

#[derive(Clone, Copy)]
struct Bounds {
    width: f64,
    height: f64,
    side: f64,
    top: f64,
    bottom: f64,
}
#[derive(Clone, Copy)]
struct Projected {
    x: f64,
    y: f64,
    offscreen: bool,
    angle: f64,
}
impl Projected {
    fn value(self) -> Value {
        json!({"x":self.x,"y":self.y,"offscreen":self.offscreen,"angle":self.angle})
    }
}
impl Bounds {
    fn project(self, matrix: &Value, v: &Value) -> Option<Projected> {
        let [x, y, z] = point(v)?;
        let m = matrix.as_array()?;
        if m.len() != 16 || !m.iter().all(Value::is_number) {
            return None;
        }
        let row = |k: usize| {
            number(&m[k]) * x + number(&m[k + 4]) * y + number(&m[k + 8]) * z + number(&m[k + 12])
        };
        let w = row(3);
        let (cx, cy) = (self.width * 0.5, self.height * 0.5);
        let dx = cx * row(0);
        let mut dy = -cy * row(1);
        if !(dx + dy + w).is_finite() {
            return None;
        }
        let horizontal = (cx - self.side).max(1.);
        let vertical = (cy - if dy < 0. { self.top } else { self.bottom }).max(1.);
        if w > 0.0001 && dx.abs() <= horizontal * w && dy.abs() <= vertical * w {
            return Some(Projected {
                x: cx + dx / w,
                y: cy + dy / w,
                offscreen: false,
                angle: 0.,
            });
        }
        // Use undivided clip coordinates behind the eye to keep arrows on
        // the same side when a marker crosses the near plane.
        if dx.abs() + dy.abs() < 0.00001 {
            dy = 1.
        }
        let k = (dx.abs() / horizontal).max(dy.abs() / vertical);
        Some(Projected {
            x: cx + dx / k,
            y: cy + dy / k,
            offscreen: true,
            angle: dy.atan2(dx),
        })
    }
}
fn size(q: &Value) -> f64 {
    numeric(&q["size"]).filter(|x| *x > 0.).unwrap_or(1.)
}
fn draw(q: &Value) -> Value {
    let width = number(&q["width"]);
    let height = number(&q["height"]);
    let scale = size(q);
    let bounds = Bounds {
        width,
        height,
        side: if width < 600. { 24. } else { 42. },
        top: (height * 0.22).min(if width < 630. { 116. } else { 94. }),
        bottom: (height * 0.24).min(if q["touch"] == true { 151. } else { 76. }),
    };
    let mut labels: Vec<(f64, f64, f64)> = vec![];
    let mut marks = vec![];
    for (i, m) in array(&q["markers"]).iter().take(96).enumerate() {
        let Some(p) = bounds.project(&q["matrix"], &m["position"]) else {
            continue;
        };
        if p.offscreen && m["arrow"] == false {
            continue;
        }
        let focus = m["focus"] == true;
        let radius = numeric(&m["size"])
            .unwrap_or(if focus { 13. } else { 8. })
            .clamp(3., 32.);
        let shape = if p.offscreen {
            "arrow"
        } else {
            fallback(text(&m["shape"]), "diamond")
        };
        let label = text(&m["label"]);
        let mut record = p.value();
        record["id"] = m["id"].clone();
        record["label"] = json!(label);
        record["shape"] = json!(shape);
        record["radius"] = json!(radius);
        if !label.is_empty() && (!p.offscreen || m["edgeLabel"] == true) {
            let w = number(&q["widths"][i]).min(156. * scale) + 14.;
            let h = (21. * scale).ceil();
            let left = (p.x - w / 2.).min(width - w - 6.).max(6.);
            let side = if p.y > height * 0.74 || m["above"] == true {
                -1.
            } else {
                1.
            };
            let top = p.y + side * (radius + h / 2. + 5.) - h / 2.;
            if !labels
                .iter()
                .any(|(x, y, width)| x + width > left && *x < left + w && (y - top).abs() < h)
            {
                labels.push((left, top, w));
                record["rect"] = json!({"left":left,"top":top,"width":w,"height":h})
            }
        }
        marks.push(json!({"record":record,"focus":focus,"tint":tint(&m["color"],tint(&q["accent"],"#8af5f0"))}))
    }
    let hair = &q["crosshair"];
    let center = if hair.is_object() || hair == true || !text(hair).is_empty() {
        let shape = hair["shape"].as_str().or(hair.as_str()).unwrap_or("cross");
        let radius = numeric(&hair["size"])
            .unwrap_or(if shape == "dot" { 7. } else { 12. })
            .clamp(3., 70.);
        let x = width * numeric(&hair["x"]).unwrap_or(0.5).clamp(0., 1.);
        let y = height * numeric(&hair["y"]).unwrap_or(0.5).clamp(0., 1.);
        json!({"shape":shape,"radius":radius,"x":x,"y":y,"tint":tint(&hair["color"],"#ffffff")})
    } else {
        Value::Null
    };
    json!({"marks":marks,"reticle":center,"background":if q["contrast"]==true{"#02080d"}else{"rgba(2,8,13,.77)"}})
}
// Unit paths and styling travel once with the display. Marker batches
// only carry projected positions, colours and the selected brush.
fn brushes() -> Value {
    json!({
       "paths":{
         "arrow":{"points":[[1.,0.],[-1.,0.75],[-0.45,0.],[-1.,-0.75]],"closed":true,"turn":true,"fill":true},
         "bracket":{"points":[[-0.4,-1.],[-1.,-1.],[-1.,-0.4]],"copies":4,"center":true},
         "cross":{"points":[[0.4,0.],[1.,0.]],"copies":4},
         "dot":{"arc":0.32,"fill":true},
         "ring":{"arc":1.,"center":true},
         "diamond":{"points":[[0.,-1.],[-1.,0.],[0.,1.],[1.,0.]],"closed":true}
       },
       "normal":{"outline":3.8,"stroke":1.55},
       "focus":{"outline":4.6,"stroke":2.4},
       "shadow":"rgba(2,8,13,.76)","center":1.5,"corner":3.,"padding":10.,"ink":"#fff"
    })
}

pub(super) fn request(q: &Value) -> Value {
    match text(&q["request"]) {
        "theme" => theme(&q["ui"]),
        "brushes" => brushes(),
        "clock" => json!(clock(finite(&q["seconds"]))),
        "rows" => Value::Array(rows(
            &q["base"],
            &q["values"],
            fallback(text(&q["field"]), "value"),
            &q["order"],
        )),
        "state" => state(q),
        "caption" => {
            let enabled = q["enabled"] == true && q["line"] != true;
            let duration = if q["present"] == true {
                finite(&q["duration"]).clamp(600., 10000.)
            } else {
                0.
            };
            json!({"write":enabled,"duration":duration})
        }
        "project" => {
            let margins = &q["margins"];
            Bounds {
                width: number(&q["width"]),
                height: number(&q["height"]),
                side: numeric(&margins["side"]).unwrap_or(32.),
                top: numeric(&margins["top"]).unwrap_or(66.),
                bottom: numeric(&margins["bottom"]).unwrap_or(54.),
            }
            .project(&q["matrix"], &q["position"])
            .map(Projected::value)
            .unwrap_or_default()
        }
        "resize" => json!(number(&q["dpr"]).clamp(1., if q["compact"] == true { 1.5 } else { 2. })),
        "font" => json!(((if number(&q["width"]) < 650. { 11. } else { 12. }) * size(q)).round()),
        "draw" => draw(q),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arcade_meter_values_and_marker_occlusion() {
        assert_eq!(fixed(0.15, 1), "0.1");
        assert_eq!(fixed(-2.55, 1), "-2.5");
        assert_eq!(fixed(2.675, 2), "2.67");
        assert_eq!(fixed(1.125, 2), "1.13");
        assert_eq!(fixed(9.999, 2), "10.00");
        let q = json!({"baseStats":[{"id":"time","style":"clock"}],"stats":{"time":59.9},"meter":{"value":2,"max":4,"zone":[1,2]}});
        let s = state(&q);
        assert_eq!(s["stats"][0]["row"]["display"], "1:00");
        assert_eq!(s["meter"]["spoken"], "50% · In range");
        let draw = draw(
            &json!({"width":1000,"height":600,"matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1],"widths":[20,20],
            "markers":[{"id":"one","position":[0,0,0],"label":"A"},{"id":"two","position":[0,0,0],"label":"B"}]}),
        );
        assert!(draw["marks"][0]["record"]["rect"].is_object());
        assert!(draw["marks"][1]["record"]["rect"].is_null());
    }
}
