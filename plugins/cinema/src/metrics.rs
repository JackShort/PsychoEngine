//! Scan frame receipts without opening the GPU or decoding media. A producer
//! may be committing more frames as we scan. File integrity is a separate,
//! more expensive film.verify operation.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const DEFAULT: &[&str] = &[
    "luminance",
    "lightChangeStops",
    "exposure",
    "exposureChangeStops",
    "linearPeak",
    "clippedFraction",
    "indirect",
    "initialIndirect",
    "samples",
    "imageBytes",
    "gpuBytes",
    "wasmBytes",
];
const TRACKING: &[&str] = &[
    "visibleFraction",
    "visiblePixels",
    "isolatedPixels",
    "depthMeters",
    "anchorX",
    "anchorY",
    "anchorDistancePx",
    "motionPxPerSecond",
    "headroom",
    "minimumSafeMargin",
    "occupiedFraction",
    "focusErrorMeters",
    "absoluteFocusErrorMeters",
];

const OPTICAL: &[&str] = &["defocusPx", "boundsDefocusPx", "minimumFNumber"];
fn tracking_field(name: &str) -> bool {
    TRACKING.contains(&name) || OPTICAL.contains(&name)
}

/// Resolve the binding by ID for every view. Shot cuts, framing and fades can
/// change the subjects array and its order. Missing measurements stay null.
struct Tracked<'a> {
    camera: &'a Value,
    subject: Option<&'a Value>,
}
impl<'a> Tracked<'a> {
    fn find(views: &'a [Value], subject: &str, view: Option<&str>) -> Option<Self> {
        let camera = views
            .iter()
            .filter(|v| view.is_none_or(|name| v["shot"] == name))
            .max_by(|a, b| {
                let weight = |v: &Value| v["weight"].as_f64().unwrap_or_default();
                weight(a).total_cmp(&weight(b))
            })?;
        let subject = camera["subjects"]
            .as_array()
            .and_then(|all| all.iter().find(|s| s["id"] == subject));
        Some(Self { camera, subject })
    }
    fn value(&self, field: &str) -> Option<f64> {
        let s = self.subject?;
        match field {
            "anchorX" => s["anchor"][0].as_f64(),
            "anchorY" => s["anchor"][1].as_f64(),
            "motionPxPerSecond" => {
                let speed = &s["motionPxPerSecond"];
                Some(speed[0].as_f64()?.hypot(speed[1].as_f64()?))
            }
            "defocusPx" => s["depthOfField"]["diameterPx"].as_f64(),
            "boundsDefocusPx" => s["depthOfField"]["bounds"]["diameterPx"].as_f64(),
            "minimumFNumber" => s["depthOfField"]["minimumFNumber"].as_f64(),
            "absoluteFocusErrorMeters" => s["focusErrorMeters"].as_f64().map(f64::abs),
            "anchorDistancePx" | "headroom" | "minimumSafeMargin" | "occupiedFraction" => {
                s["composition"][field].as_f64()
            }
            "visibleFraction" | "visiblePixels" | "isolatedPixels" => {
                s["visibility"][field].as_f64()
            }
            _ => s[field].as_f64(),
        }
    }
    fn info(&self) -> Value {
        let s = self.subject.unwrap_or(&Value::Null);
        json!({"shot":self.camera["shot"],"weight":self.camera["weight"],"entity":s["entity"],
            "socket":s["socket"],"status":s["status"].as_str().unwrap_or("notSampled"),
            "visibility":s["visibility"]["status"]})
    }
}
fn receipt_field(field: &str) -> Option<&str> {
    match field {
        "linearPeak" => Some("/reports/beauty/linear/peak"),
        "clippedFraction" => Some("/reports/beauty/clippedFraction"),
        "indirect" => Some("/reports/beauty/irradiance/resolved/mean"),
        "initialIndirect" => Some("/reports/beauty/irradiance/initial/mean"),
        "samples" => Some("/reports/beauty/samples"),
        "gpuBytes" => Some("/reports/beauty/gpuBytes"),
        "wasmBytes" => Some("/reports/beauty/wasmBytes"),
        name if name.starts_with('/') => Some(name),
        _ => None,
    }
}

#[derive(Default)]
struct Span {
    count: u32,
    total: usize,
    ranges: Vec<[u32; 2]>,
}
impl Span {
    fn add(&mut self, frame: u32) {
        self.count += 1;
        if self.total == self.ranges.len()
            && let Some(last) = self.ranges.last_mut()
            && last[1] == frame
        {
            last[1] += 1;
        } else {
            self.total += 1;
            if self.ranges.len() < 128 {
                self.ranges.push([frame, frame + 1]);
            }
        }
    }
    fn summary(&self) -> Value {
        json!({"count":self.count,"ranges":self.ranges,"more":self.total>self.ranges.len()})
    }
}

#[derive(Clone, Copy, Serialize)]
struct Point {
    frame: u32,
    value: f64,
}
#[derive(Default)]
struct Statistic {
    samples: u32,
    mean: f64,
    first: Option<Point>,
    last: Option<Point>,
    low: Option<Point>,
    high: Option<Point>,
}
impl Statistic {
    fn observe(&mut self, point: Point) {
        self.samples += 1;
        self.mean += (point.value - self.mean) / self.samples as f64;
        self.first.get_or_insert(point);
        self.last = Some(point);
        if self.low.is_none_or(|p| p.value > point.value) {
            self.low = Some(point)
        }
        if self.high.is_none_or(|p| p.value < point.value) {
            self.high = Some(point)
        }
    }
    fn summary(&self, committed: u32) -> Value {
        json!({"samples":self.samples,"missing":committed-self.samples,"first":self.first,"last":self.last,
            "min":self.low,"max":self.high,"mean":(self.samples>0).then_some(self.mean)})
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Test {
    field: String,
    op: String,
    value: f64,
}
impl Test {
    fn passes(&self, v: f64) -> Result<bool> {
        Ok(match self.op.as_str() {
            "lt" => v < self.value,
            "le" => v <= self.value,
            "gt" => v > self.value,
            "ge" => v >= self.value,
            "eq" => v == self.value,
            "ne" => v != self.value,
            _ => bail!("use lt, le, gt, ge, eq or ne for the metric test"),
        })
    }
}

#[derive(Clone, Copy)]
struct Light {
    frame: u32,
    exposure: f64,
    luminance: f64,
}
impl Light {
    fn at(row: &Value, frame: u32) -> Option<Self> {
        let views = row["sample"]["views"].as_array()?;
        let exposure = views
            .iter()
            .map(|v| Some(v["weight"].as_f64()? * v["camera"]["exposure"].as_f64()?))
            .sum::<Option<f64>>()?;
        Some(Self {
            frame,
            exposure,
            luminance: row["reports"]["beauty"]["linear"]["mean"].as_f64()? * exposure,
        })
    }
}
fn stops(a: f64, b: f64) -> Option<f64> {
    if a > 0. && b > 0. {
        Some((a.log2() - b.log2()).abs())
    } else {
        None
    }
}
fn sample(row: &Value, field: &str, light: Option<Light>, previous: Option<Light>) -> Option<f64> {
    match field {
        "luminance" => Some(light?.luminance),
        "exposure" => Some(light?.exposure),
        "lightChangeStops" => stops(light?.luminance, previous?.luminance),
        "exposureChangeStops" => stops(light?.exposure, previous?.exposure),
        "imageBytes" => row["files"]
            .as_object()?
            .values()
            .map(|v| v["bytes"].as_f64())
            .sum(),
        _ => {
            let value = row.pointer(receipt_field(field)?)?;
            value
                .as_f64()
                .or_else(|| value.as_bool().map(|b| if b { 1. } else { 0. }))
        }
    }
}
pub(super) fn read(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let id = a.text("plan")?;
    let plan = plan::read(db, id)?;
    let dir = plan::folder(db, id)?;
    let selected = plan::requested(&plan, a)?;
    let unique = selected.iter().copied().collect::<BTreeSet<_>>();
    let subject = a
        .get("subject")
        .map(|_| a.text("subject").and_then(engine::error::id))
        .transpose()?;
    let view = a.get("viewShot").map(|_| a.text("viewShot")).transpose()?;
    if let Some(name) = view {
        ensure!(
            subject.is_some() && plan.sequence.shots.iter().any(|shot| shot.id == name),
            "viewShot needs a subject and a shot in the plan"
        );
    }
    let view = view.or_else(|| a.opt("shot"));
    let defaults = if subject.is_some() { TRACKING } else { DEFAULT };
    let fields: Vec<String> = a
        .get("fields")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_else(|| defaults.iter().map(|s| s.to_string()).collect());
    ensure!(
        (1..=24).contains(&fields.len())
            && fields.iter().collect::<BTreeSet<_>>().len() == fields.len(),
        "choose 1–24 distinct metrics or numeric receipt pointers"
    );
    for field in &fields {
        ensure!(
            field.len() <= 160
                && (DEFAULT.contains(&field.as_str())
                    || receipt_field(field).is_some()
                    || subject.is_some() && tracking_field(field)),
            "unknown metric, use a receipt JSON pointer or one of {DEFAULT:?}. With subject also use {TRACKING:?} or {OPTICAL:?}"
        );
    }
    let filter: Option<Test> = a
        .get("test")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?;
    if let Some(t) = &filter {
        ensure!(
            fields.contains(&t.field) && t.value.is_finite(),
            "choose a selected numeric field for the test"
        );
        t.passes(0.)?;
    }
    let offset = a.int("offset", 0)? as usize;
    let limit = a.int("limit", 16)? as usize;
    ensure!(
        offset <= selected.len() && limit <= 64,
        "offset outside selection or page size above 64"
    );
    let max_rows =
        (112 * 1024 / (serde_json::to_vec(&fields)?.len() + fields.len() * 32 + 800)).max(1);
    let end = (offset + limit.min(max_rows)).min(selected.len());
    let page = &selected[offset..end];
    let wanted = page.iter().copied().collect::<BTreeSet<_>>();
    let mut committed = 0;
    let mut missing = Span::default();
    let mut invalid = Span::default();
    let mut matches = Span::default();
    let mut previous = None;
    let mut stats = fields
        .iter()
        .map(|k| (k.as_str(), Statistic::default()))
        .collect::<BTreeMap<_, _>>();
    let mut rows = BTreeMap::new();
    for (index, frame) in unique.iter().copied().enumerate() {
        if index % 64 == 0 {
            store::check_active(&db.sql, s)?
        }
        let path = project::local(&dir, &records::frame_path(frame))?;
        let row = records::saved(&dir, id, frame);
        let timecode = sheet::timecode(frame, plan.sequence.fps);
        let include = wanted.contains(&frame);
        if row["sample"]["frame"] != frame || row["timecode"] != timecode {
            let status = if path.exists() {
                invalid.add(frame);
                "invalid"
            } else {
                missing.add(frame);
                "uncommitted"
            };
            if include {
                rows.insert(
                    frame,
                    json!({"frame":frame,"timecode":timecode,"status":status}),
                );
            }
            previous = None;
            continue;
        }
        committed += 1;
        let views = row["sample"]["views"]
            .as_array()
            .context("missing camera views")?;
        let cut = views.iter().any(|v| v["cut"] == true);
        let light = Light::at(&row, frame);
        let tracked = subject.and_then(|name| Tracked::find(views, name, view));
        let prior = previous.filter(|l: &Light| l.frame + 1 == frame && !cut);
        let mut values = json!({});
        let mut pass = None;
        for (field, metric) in &mut stats {
            let v = if tracking_field(field) {
                tracked.as_ref().and_then(|item| item.value(field))
            } else {
                sample(&row, field, light, prior)
            }
            .filter(|v| v.is_finite());
            if let Some(value) = v {
                metric.observe(Point { frame, value });
                if let Some(t) = &filter
                    && t.field == *field
                {
                    pass = Some(t.passes(value)?);
                    if pass == Some(true) {
                        matches.add(frame)
                    }
                }
            }
            if include {
                values[*field] = json!(v)
            }
        }
        if include {
            rows.insert(frame,json!({"frame":frame,"timecode":timecode,"status":"committed","cut":cut,
                "shots":views.iter().map(|v|&v["shot"]).collect::<Vec<_>>(),"values":values,"passes":pass}));
            if subject.is_some() {
                rows.get_mut(&frame).unwrap()["tracking"] = tracked
                    .as_ref()
                    .map(Tracked::info)
                    .unwrap_or_else(|| json!({"status":"inactiveShot"}));
            }
        }
        previous = light;
    }
    let mut summary = json!({});
    for (field, metric) in stats {
        summary[field] = metric.summary(committed);
    }
    let records = page.iter().map(|frame| &rows[frame]).collect::<Vec<_>>();
    let next = (limit > 0 && end < selected.len()).then_some(end);
    Ok(
        json!({"plan":id,"build":plan.build,"take":plan.recording.integrity,"fps":plan.sequence.fps,
        "source":"frameReceipts","mediaChecked":false,"selected":selected.len(),"unique":unique.len(),"committed":committed,
        "uncommitted":missing.summary(),"invalid":invalid.summary(),"summary":summary,
        "subject":subject,"viewShot":subject.and(view),
        "test":a["test"],"matches":filter.map(|_|matches.summary()),"rows":records,"offset":offset,"next":next}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolve_by_binding_across_dissolves() {
        let left = json!({"shot":"one","weight":0.5,"subjects":[
            {"id":"friend","entity":"b","focusErrorMeters":4.0},
            {"id":"lead","entity":"a","focusErrorMeters":-0.3,"motionPxPerSecond":[3,4],
             "visibility":{"visibleFraction":0.0}}
        ]});
        let right = json!({"shot":"two","weight":0.5,"subjects":[
            {"id":"lead","entity":"a","focusErrorMeters":1.5,"visibility":{"visibleFraction":null}}
        ]});
        let rows = [left, right];
        let a = Tracked::find(&rows, "lead", Some("one")).unwrap();
        assert_eq!(a.value("motionPxPerSecond"), Some(5.));
        assert_eq!(a.value("absoluteFocusErrorMeters"), Some(0.3));
        assert_eq!(a.value("visibleFraction"), Some(0.));
        let b = Tracked::find(&rows, "lead", None).unwrap();
        assert_eq!(b.info()["shot"], "two");
        assert_eq!(b.value("focusErrorMeters"), Some(1.5));
        assert_eq!(b.value("visibleFraction"), None);
        assert!(Tracked::find(&rows, "lead", Some("three")).is_none());
        let absent = Tracked::find(&rows, "friend", Some("two")).unwrap();
        assert_eq!(absent.info()["status"], "notSampled");
        assert_eq!(absent.value("focusErrorMeters"), None);
    }
}
