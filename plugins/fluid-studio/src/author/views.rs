//! What to draw: views, moments and channels of a request, and the sheets
//! that come of them.
use super::sheet::{Tile, sheet};
use crate::{
    doc::Doc,
    fault::{Fault, Result, unknown},
    order::{CHANNELS, Camera, Channel, Shot},
};
use image::RgbaImage;
use serde_json::{Value, json};

/// Named views with their azimuth and elevation in degrees. The front is -Z.
pub const VIEWS: &[(&str, f32, f32)] =
    &[("hero", 38., 12.), ("front", 0., 4.), ("right", 90., 4.), ("back", 180., 4.), ("left", -90., 4.), ("top", 0., 89.), ("bottom", 0., -89.)];
const MOST: usize = 24;

struct View {
    label: String,
    azimuth: f32,
    elevation: f32,
    zoom: f32,
    at: Option<[f32; 3]>,
}
/// One picture made of several, and what is on each.
pub struct Sheet {
    pub what: &'static str,
    pub shots: Vec<Shot>,
    labels: Vec<String>,
    columns: usize,
}

fn view(v: &Value) -> Result<View> {
    const FIELDS: &[&str] = &["view", "azimuth", "elevation", "zoom", "at", "label"];
    let want = "\"front\", or {\"azimuth\": 30, \"elevation\": 10, \"zoom\": 2, \"at\": [0, 1, 0]}";
    let bad = |field: &str| Fault::new("bad_view", format!("`{field}` in a view is not usable.")).fix(want);
    let named = |name: &str| {
        let known: Vec<&str> = VIEWS.iter().map(|v| v.0).collect();
        VIEWS.iter().find(|v| v.0 == name).ok_or_else(|| unknown("view", name, &known))
    };
    let Some(map) = v.as_object() else {
        let (name, azimuth, elevation) = named(v.as_str().ok_or_else(|| bad("view"))?)?;
        return Ok(View { label: (*name).into(), azimuth: *azimuth, elevation: *elevation, zoom: 1., at: None });
    };
    if let Some(k) = map.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(unknown("view field", k, FIELDS));
    }
    let base = named(map.get("view").map_or(Some("hero"), Value::as_str).ok_or_else(|| bad("view"))?)?;
    let number = |k: &str, least: f64, most: f64, own: f32| match map.get(k) {
        None => Ok(own),
        Some(x) => x.as_f64().filter(|x| (least..=most).contains(x)).map(|x| x as f32).ok_or_else(|| bad(k)),
    };
    let own = View {
        label: String::new(),
        azimuth: number("azimuth", -720., 720., base.1)?,
        elevation: number("elevation", -90., 90., base.2)?,
        zoom: number("zoom", 0.05, 50., 1.)?,
        at: map.get("at").map(|a| serde_json::from_value(a.clone()).map_err(|_| bad("at"))).transpose()?,
    };
    let turned = map.contains_key("azimuth") || map.contains_key("elevation");
    let name = if turned { format!("{}\u{b0} / {}\u{b0}", own.azimuth, own.elevation) } else { base.0.to_owned() };
    let label = map.get("label").and_then(Value::as_str).map_or(name, |l| l.chars().take(40).collect());
    Ok(View { label, ..own })
}
/// Azimuth and elevation of a view, for a film. Its lens follows the gas.
pub fn direction(v: &Value) -> Result<(f32, f32)> {
    if let Some(k) = ["zoom", "at"].into_iter().find(|k| v.get(*k).is_some()) {
        return Err(Fault::new("bad_view", format!("`{k}` has no use here, as the lens of a film follows the gas.")).fix("view: {\"azimuth\": 30, \"elevation\": 10}"));
    }
    view(v).map(|v| (v.azimuth, v.elevation))
}
fn seconds(frame: u32, doc: &Doc) -> String {
    format!("{} s", (f64::from(frame) / f64::from(doc.fps) * 100.).round() / 100.)
}
/// Frames of the moments: times in seconds, or how many spread over the whole.
fn moments(v: &Value, doc: &Doc) -> Result<Vec<u32>> {
    // The last frame of a loop is its first again.
    let end = doc.frames() - u32::from(doc.repeat.is_some());
    let bad = || Fault::new("bad_moments", "`moments` are times in seconds or a number of them.").fix("moments: [0.5, 1, 2], or moments: 6");
    if let Some(n) = v.as_u64() {
        let n = (n as u32).clamp(1, MOST as u32).min(end.max(1));
        // The very first moment of most recipes is empty.
        return Ok((1..=n).map(|i| (f64::from(end) * f64::from(i) / f64::from(n)).round() as u32).collect());
    }
    let list = v.as_array().filter(|l| !l.is_empty()).ok_or_else(bad)?;
    let whole = f64::from(end) / f64::from(doc.fps);
    list.iter()
        .map(|t| {
            let t = t.as_f64().filter(|t| *t >= 0.).ok_or_else(bad)?;
            if t > whole + 1e-3 {
                return Err(Fault::new("moment_too_late", format!("{t} s is after the end, which is at {whole:.2} s.")).fix(format!("moments: [{whole:.2}], or fluid({{ seconds: {t} }})")));
            }
            Ok((t * f64::from(doc.fps)).round() as u32)
        })
        .collect()
}
fn channel(v: &Value) -> Result<Channel> {
    let name = v.as_str().unwrap_or_default();
    let known: Vec<&str> = CHANNELS.iter().map(|c| c.0).collect();
    CHANNELS.iter().find(|c| c.0 == name).map(|c| c.1).ok_or_else(|| unknown("channel", name, &known))
}
fn described(c: Channel) -> (&'static str, &'static str) {
    CHANNELS.iter().find(|x| x.1 == c).map_or(("", ""), |x| (x.0, x.2))
}

/// The sheets for a request. Without a wish it is a strip of moments and one
/// moment from four sides.
pub fn sheets(doc: &Doc, a: &Value) -> Result<Vec<Sheet>> {
    let list = |key: &str| a.get(key).and_then(Value::as_array);
    let late = json!([f64::from(doc.frames()) * 0.6 / f64::from(doc.fps)]);
    if ["views", "moments", "channels"].iter().all(|k| a.get(*k).is_none()) {
        return Ok(vec![one(doc, "moments", &[json!("hero")], &json!(8), &[json!("beauty")])?, one(doc, "views", &["hero", "front", "right", "top"].map(|v| json!(v)), &late, &[json!("beauty")])?]);
    }
    if ["views", "channels"].iter().any(|k| list(k).is_some_and(Vec::is_empty)) {
        return Ok(vec![]);
    }
    let hero = vec![json!("hero")];
    let beauty = vec![json!("beauty")];
    Ok(vec![one(doc, "pictures", list("views").unwrap_or(&hero), a.get("moments").unwrap_or(&late), list("channels").unwrap_or(&beauty))?])
}
fn one(doc: &Doc, what: &'static str, views: &[Value], when: &Value, channels: &[Value]) -> Result<Sheet> {
    let views = views.iter().map(view).collect::<Result<Vec<_>>>()?;
    let frames = moments(when, doc)?;
    let channels = channels.iter().map(channel).collect::<Result<Vec<_>>>()?;
    let count = views.len() * frames.len() * channels.len();
    if count > MOST {
        return Err(Fault::new("too_many_pictures", format!("{} views at {} moments in {} channels are {count} pictures. The limit is {MOST}.", views.len(), frames.len(), channels.len()))
            .fix("Fewer of one of them, and the rest in a second call."));
    }
    // Agents pay for pixels. Fewer tiles may each be larger.
    let edge = match count {
        0..=1 => 768,
        2..=4 => 512,
        5..=9 => 400,
        _ => 320,
    };
    let (mut shots, mut labels) = (vec![], vec![]);
    for c in &channels {
        for v in &views {
            for f in &frames {
                shots.push(Shot { frame: *f, channel: *c, camera: Camera { azimuth: v.azimuth, elevation: v.elevation, zoom: v.zoom, at: v.at, span: None, hide: false, right: false, width: edge, height: edge } });
                let name = described(*c).0;
                let parts = [(channels.len() > 1 || *c != Channel::Beauty).then(|| name.to_owned()), (views.len() > 1).then(|| v.label.clone()), Some(seconds(*f, doc))];
                labels.push(parts.into_iter().flatten().collect::<Vec<_>>().join(", "));
            }
        }
    }
    // Rows that belong together where there are several of a kind.
    let across = [frames.len(), views.len(), channels.len()].into_iter().find(|n| *n > 1).unwrap_or(1);
    let columns = if across > 6 || across == count { (count as f64).sqrt().ceil() as usize } else { across };
    Ok(Sheet { what, shots, labels, columns: if count == 8 { 4 } else { columns } })
}
impl Sheet {
    /// Put the drawn pictures together. None where the frame does not exist.
    pub fn compose(&self, pictures: Vec<Option<(RgbaImage, f32)>>) -> Option<RgbaImage> {
        let tiles: Vec<Tile> = pictures
            .into_iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let (mut image, most) = p?;
                if self.shots[i].channel == Channel::Gas {
                    // The sheet is there to be read. Its alpha would vanish.
                    for p in image.pixels_mut() {
                        let a = u32::from(p[3]);
                        p.0 = [0, 1, 2, 3].map(|k| if k == 3 { 255 } else { (u32::from(p[k]) * a / 255) as u8 });
                    }
                }
                let unit = described(self.shots[i].channel).1;
                let top = (!unit.is_empty() || most > 0. && !matches!(self.shots[i].channel, Channel::Slice | Channel::Gas)).then(|| format!("{} {unit}", short(most)).trim().to_owned());
                Some(Tile { image, label: self.labels[i].clone(), top })
            })
            .collect();
        (!tiles.is_empty()).then(|| sheet(&tiles, self.columns))
    }
}
/// Three digits are enough on a picture.
pub fn short(x: f32) -> String {
    let digits = (2 - (x.abs().max(1e-6).log10().floor() as i32)).clamp(0, 6) as usize;
    let text = format!("{x:.digits$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_owned() } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_request_becomes_shots_or_a_fault_that_helps() {
        let doc = Doc { seconds: 2., fps: 24., ..Doc::default() };
        let plain = sheets(&doc, &json!({})).unwrap();
        assert_eq!(plain.iter().map(|s| s.shots.len()).collect::<Vec<_>>(), [8, 4]);
        assert_eq!(plain[0].shots.last().unwrap().frame, 48);
        let own = sheets(&doc, &json!({"views":["front",{"azimuth":20,"zoom":3}],"moments":[0.5,1],"channels":["temperature"]})).unwrap();
        assert_eq!((own.len(), own[0].shots.len(), own[0].columns), (1, 4, 2));
        assert_eq!(own[0].labels[3], "temperature, 20\u{b0} / 12\u{b0}, 1 s");
        assert!(sheets(&doc, &json!({"views":[]})).unwrap().is_empty());
        let fault = |a: Value| sheets(&doc, &a).err().unwrap();
        assert_eq!(fault(json!({"channels":["temprature"]})).fix, "temperature");
        assert_eq!(fault(json!({"moments":[3]})).code, "moment_too_late");
        assert_eq!(fault(json!({"moments":20,"views":["front","back"]})).code, "too_many_pictures");
    }
    #[test]
    fn numbers_stay_short() {
        assert_eq!([1234.5, 12.34, 0.01234, 2.].map(short), ["1234", "12.3", "0.0123", "2"]);
    }
}
