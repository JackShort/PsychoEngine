//! Non-mutating measurements. Each camera in a transition keeps its own
//! trajectory, visibility denominator, replay hash and blend weight.
use super::*;
use clock::Camera;
use framing::View;
use glam::{DVec2, DVec3};
use std::collections::{BTreeMap, BTreeSet};
use timeline::Shot;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Review {
    pub subjects: Vec<String>,
    pub measures: Vec<String>,
    pub safe: Option<[f64; 4]>,
    pub radius: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_tolerance_px: Option<f64>,
}
impl Default for Review {
    fn default() -> Self {
        Self {
            subjects: vec![],
            measures: vec![
                "trajectory".into(),
                "screenBounds".into(),
                "composition".into(),
            ],
            safe: None,
            radius: 0.15,
            focus_tolerance_px: None,
        }
    }
}
impl Review {
    pub fn new(a: &Value) -> Result<Self> {
        let mut data = json!({});
        for k in ["subjects", "measures", "safe", "radius", "focusTolerancePx"] {
            if let Some(v) = a.get(k) {
                data[k] = v.clone();
            }
        }
        let r: Self = serde_json::from_value(data)?;
        ensure!(
            r.subjects.len() <= 16
                && r.subjects.iter().all(|id| world::valid_id(id))
                && r.subjects.iter().collect::<BTreeSet<_>>().len() == r.subjects.len(),
            "choose up to 16 distinct subject IDs or bindings"
        );
        for m in &r.measures {
            ensure!(
                matches!(
                    m.as_str(),
                    "trajectory"
                        | "screenBounds"
                        | "composition"
                        | "clearance"
                        | "meshClearance"
                        | "visibility"
                        | "obstruction"
                        | "focus"
                        | "depthOfField"
                ),
                "unknown measure {m}"
            );
        }
        if let Some(v) = r.safe {
            ensure!(
                framing::rect(v),
                "expected normalized safe rectangle [left,top,right,bottom]"
            );
        }
        ensure!(
            (0.0..=10.).contains(&r.radius),
            "camera radius must be 0–10 metres"
        );
        ensure!(
            (0.01..=4096.).contains(&r.focus_limit()),
            "focusTolerancePx must be between 0.01 and 4096 output pixels"
        );
        Ok(r)
    }
    pub fn focus_limit(&self) -> f64 {
        self.focus_tolerance_px.unwrap_or(1.)
    }
    pub fn has(&self, k: &str) -> bool {
        if k == "depthOfField" && self.focus_tolerance_px.is_some() {
            return true;
        }
        self.measures
            .iter()
            .any(|m| m == k || k == "clearance" && matches!(m.as_str(), "obstruction" | "meshClearance"))
    }
    pub fn ids(&self, s: &Shot) -> Vec<String> {
        let mut ids = self.subjects.clone();
        if let Some(fit) = &s.framing {
            for id in &fit.subjects {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
        if ids.is_empty() {
            for id in s.binds() {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
        ids
    }
    pub fn masks(&self, seq: &Sequence, frame: u32) -> Vec<String> {
        if !self.has("visibility") {
            return vec![];
        }
        seq.views(frame)
            .iter()
            .enumerate()
            .flat_map(|(i, (shot, _))| {
                self.ids(shot)
                    .iter()
                    .enumerate()
                    .map(|(j, _)| mask_path(frame, i, j))
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}
fn mask_path(frame: u32, i: usize, j: usize) -> String {
    format!("masks/{frame:06}-{i:02}-{j:02}.png")
}
pub fn viewport(seq: &Sequence, width: u32, height: u32) -> Result<Value> {
    if let Some([w, h]) = seq.aspect {
        ensure!(
            width * h == height * w,
            "viewport must preserve authored aspect {w}:{h}"
        );
    }
    Ok(
        json!({"width":width,"height":height,"crop":seq.crop,"origin":"top-left","bounds":"left, top, right, bottom",
        "sensorMm":[seq.sensor_mm,seq.sensor_mm*(seq.crop[2]-seq.crop[0])*height as f64/width as f64/(seq.crop[3]-seq.crop[1])]}),
    )
}

pub(super) struct Inspector<'a> {
    review: &'a Review,
    // A full triangle acceleration structure can be large. Retain at most
    // the current level while reviewing arbitrary, potentially reversed views.
    scene: std::cell::RefCell<Option<(usize, std::rc::Rc<clearance::Scene>)>>,
    meta: Option<PathBuf>,
    distance: BTreeMap<String, Vec<f64>>,
    viewport: Value,
}
impl<'a> Inspector<'a> {
    pub fn new(d: &Director, review: &'a Review, path: Option<&Path>) -> Result<Self> {
        let mut distance = BTreeMap::new();
        for s in &d.seq.shots {
            let mut path = Vec::with_capacity((s.range[1] - s.range[0]) as usize);
            let mut prev: Option<(u32,DVec3)> = None;
            let mut length = 0.;
            for frame in s.range[0]..s.range[1] {
                let c = d.camera(s, frame as f64)?;
                if let Some((tick,last)) = prev && d.take.levels.continuous(tick,c.tick) {
                    length += last.distance(c.eye);
                }
                path.push(length);
                prev = Some((c.tick,c.eye));
            }
            distance.insert(s.id.clone(), path);
        }
        Ok(Self {
            review,
            scene: Default::default(),
            meta: path.map(Path::to_path_buf),
            distance,
            viewport: viewport(d.seq, d.width, d.height)?,
        })
    }
    fn scene(&self,d:&Director,tick:u32)->Result<std::rc::Rc<clearance::Scene>> {
        let index=d.take.levels.index(tick);
        if let Some((n,data)) = self.scene.borrow().as_ref() && *n==index {
            return Ok(data.clone());
        }
        self.scene.take();
        let scope = d.take.levels.scene(tick);
        let path = self.meta.as_deref().map(|p|scope.meta(d.p,p)).transpose()?;
        let data = std::rc::Rc::new(clearance::Scene::new(
            scope.project(d.p),path.as_deref(),true,self.review.has("meshClearance"),
        )?);
        self.scene.replace(Some((index,data.clone())));
        Ok(data)
    }
    fn trajectory(
        &self,
        d: &Director,
        s: &Shot,
        frame: u32,
        c: &Camera,
        prev: Option<&Camera>,
    ) -> Result<Value> {
        let hz = d.seq.fps[0] as f64 / d.seq.fps[1] as f64;
        let q = View::new(c).rotation();
        let speed = prev.map(|v| (c.eye - v.eye) * hz);
        let mut acceleration = None;
        if frame >= s.range[0] + 2 && prev.is_some() && d.same_level(s,c.tick,frame as f64 - 2.) {
            let prior = d.camera(s, (frame - 2) as f64)?;
            let last = prev.context("missing previous camera")?;
            acceleration = Some((c.eye - last.eye * 2. + prior.eye) * hz * hz);
        }
        let angular = prev.map(|p| {
            let mut delta = q * View::new(p).rotation().conjugate();
            if delta.w < 0. {
                delta = -delta
            }
            delta.to_scaled_axis() * hz
        });
        let distance = self.distance[&s.id][(frame - s.range[0]) as usize];
        Ok(
            json!({"rotation":q.to_array(),"distanceMeters":distance,"discontinuity":prev.is_none(),
            "velocityMetersPerSecond":speed.map(|v|v.to_array()),"speedMetersPerSecond":speed.map(DVec3::length),
            "accelerationMetersPerSecondSquared":acceleration.map(|v|v.to_array()),
            "angularVelocityRadiansPerSecond":angular.map(|v|v.to_array()),"angularSpeedRadiansPerSecond":angular.map(DVec3::length)}),
        )
    }
    fn subject(
        &self,
        d: &Director,
        s: &Shot,
        frame: u32,
        id: &str,
        c: &Camera,
        prev: Option<&Camera>,
        safe: [f64; 4],
    ) -> Result<Value> {
        let fallback = |state: &str, reason: &str| {
            json!({"id":id,"entity":d.seq.bindings.get(id).map_or(id,|b|b.entity.as_str()),"status":state,"reason":reason,
                "anchor":null,"anchorPx":null,"bounds":null,"boundsPx":null,"motionPxPerSecond":null,"visibleBounds":null,"visibleBoundsPx":null,
                "composition":null,"visibility":{"status":state,"visibleFraction":null}})
        };
        let Ok((shape, pose)) = d.take.subject(id, c.raw, s, frame as f64) else {
            return Ok(fallback("missing", "unresolved, retired or hidden binding"));
        };
        let view = View::new(c);
        let Ok(target) = d.take.anchor(id, c.raw, s, frame as f64) else {
            return Ok(fallback("missing", "rig target unavailable at exposure"));
        };
        let at = target.at;
        let center = view.local(at);
        let anchor = (center.z > 1e-9).then(|| view.project(center));
        let mut motion = None;
        if let Some(before) = prev
            && let Some(xy) = anchor
        {
            let last = View::new(before);
            if let Ok(p) = d.take.anchor(id, before.raw, s, (frame - 1) as f64) {
                let pt = last.local(p.at);
                if pt.z > 1e-9 {
                    motion = Some(
                        ((xy - last.project(pt))
                            * view.size
                            * (d.seq.fps[0] as f64 / d.seq.fps[1] as f64))
                            .to_array(),
                    );
                }
            }
        }
        let mut item = fallback("unavailable", "binding has no geometric bounds");
        item["boundsSource"] = json!(shape.source);
        item["socket"] = json!(shape.socket);
        if let Some(rig) = d.take.levels.scene(c.tick).rigs.annotation(id) {
            item["rig"] = rig.clone();
            item["socket"] = rig["socket"].clone();
            item["anchorRotation"] = json!(target.q.to_array());
        }
        item["tags"] = json!(shape.tags);
        item["position"] = json!(pose.at.to_array());
        item["rotation"] = json!(pose.q.to_array());
        item["worldAnchor"] = json!(at.to_array());
        item["anchor"] = json!(anchor.map(|v| v.to_array()));
        item["anchorPx"] = json!(anchor.map(|v| (v * view.size).to_array()));
        item["motionPxPerSecond"] = json!(motion);
        item["depthMeters"] = json!(center.z);
        item["focusErrorMeters"] = json!(center.z - c.focus);
        if self.review.has("clearance") {
            let (line, physical) = self.scene(d, c.tick)?.sight(d, s, frame, c, at, &shape.entity);
            item["sightLine"] = line;
            if let Some(physical) = physical {
                item["physicalSightLine"] = physical;
            }
        }
        if shape.half.min_element() <= 0. {
            return Ok(item);
        }
        let vertices = shape.points(pose).map(|v| view.local(v));
        let min_depth = vertices.iter().map(|v| v.z).fold(f64::INFINITY, f64::min);
        let max_depth = vertices
            .iter()
            .map(|v| v.z)
            .fold(f64::NEG_INFINITY, f64::max);
        let mut lo = DVec2::splat(f64::INFINITY);
        let mut hi = DVec2::splat(f64::NEG_INFINITY);
        for corner in vertices {
            if corner.z > 0. {
                let t = view.project(corner);
                lo = lo.min(t);
                hi = hi.max(t);
            }
        }
        let outside = hi.x <= 0.
            || hi.y <= 0.
            || lo.x >= 1.
            || lo.y >= 1.
            || min_depth > c.planes.far
            || max_depth < c.planes.near;
        let crosses = min_depth <= 1e-9 && max_depth > 0.;
        let clipped_out = if c.planes.enabled {
            let extent = clip::depth_bounds(&view, &vertices);
            item["depthBounds"] = json!(extent.map(|(a,b)| [a.x,a.y,b.x,b.y]));
            item["depthBoundsPx"] = json!(extent.map(|(a,b)| {
                let (l, h) = (a * view.size, b * view.size);
                [l.x,l.y,h.x,h.y]
            }));
            extent.is_none_or(|(a, b)| b.x <= 0. || b.y <= 0. || a.x >= 1. || a.y >= 1.)
        } else {
            false
        };
        let status = if clipped_out {
            "offscreen"
        } else if crosses {
            "crossesCamera"
        } else if !c.planes.enabled && outside {
            "offscreen"
        } else {
            "projected"
        };
        item["status"] = json!(status);
        item["reason"] = Value::Null;
        item["depthRangeMeters"] = json!([min_depth, max_depth]);
        if c.planes.enabled {
            item["depthClip"] = json!(if max_depth < c.planes.near {"beforeNear"}
                else if min_depth > c.planes.far {"beyondFar"}
                else if min_depth < c.planes.near && max_depth > c.planes.far {"both"}
                else if min_depth < c.planes.near {"near"}
                else if max_depth > c.planes.far {"far"}
                else {"inside"});
        }
        item["visibility"] = json!({"status":if status=="offscreen"{"offscreen"}else{"unavailable"},"visibleFraction":null,
            "reason":"use film.preview with visibility for depth-tested coverage"});
        if crosses || !lo.is_finite() {
            return Ok(item);
        }
        let [l, t, r, b] = [lo.x, lo.y, hi.x, hi.y];
        let w = view.size.x;
        let h = view.size.y;
        let unit = (hi.min(DVec2::ONE) - lo.max(DVec2::ZERO)).max(DVec2::ZERO);
        let margins = [l - safe[0], t - safe[1], safe[2] - r, safe[3] - b];
        let mut violations = vec![];
        for (i, name) in ["left", "top", "right", "bottom"].iter().enumerate() {
            if margins[i] < -1e-8 {
                violations.push(*name);
            }
        }
        if min_depth < c.planes.near - 1e-8 {
            violations.push("near");
        }
        if max_depth > c.planes.far + 1e-8 {
            violations.push("far");
        }
        let error = anchor.map(|v| v - DVec2::from_array(shape.desired));
        item["bounds"] = json!([l, t, r, b]);
        item["boundsPx"] = json!([l * w, t * h, r * w, b * h]);
        item["composition"] = json!({"headroom":t,"headroomPx":t*h,"margins":[l,t,1.-r,1.-b],
            "marginsPx":[l*w,t*h,(1.-r)*w,(1.-b)*h],"safeMargins":margins,"minimumSafeMargin":margins.into_iter().fold(1.,f64::min),
            "insideSafe":violations.is_empty(),"violations":violations,"occupiedFraction":unit.x*unit.y,
            "desiredAnchor":shape.desired,"anchorDistance":error.map(DVec2::length),"anchorDistancePx":error.map(|v|(v*view.size).length())});
        Ok(item)
    }
    pub fn sample(&self, d: &Director, frame: u32) -> Result<Value> {
        let mut result = d.describe(frame)?;
        let [p, q] = d.seq.fps;
        result["time"] = json!({"index":frame,"timescale":p,"start":u64::from(frame)*u64::from(q),
            "end":u64::from(frame+1)*u64::from(q),"seconds":frame as f64*q as f64/p as f64,
            "centerSeconds":(frame as f64+0.5)*q as f64/p as f64,"timecode":sheet::timecode(frame,d.seq.fps)});
        result["viewport"] = self.viewport.clone();
        for (i, (shot, _)) in d.seq.views(frame).into_iter().enumerate() {
            let view = &mut result["views"][i];
            let camera = d.camera(shot, frame as f64)?;
            let last = if frame > shot.range[0] && d.same_level(shot,camera.tick,frame as f64-1.) {
                Some(d.camera(shot, (frame - 1) as f64)?)
            } else {
                None
            };
            view["trajectory"] = self.trajectory(d, shot, frame, &camera, last.as_ref())?;
            let safe = shot
                .framing
                .as_ref()
                .map(|f| f.safe)
                .or(self.review.safe)
                .unwrap_or_else(framing::safe);
            view["safe"] = json!(safe);
            if self.review.has("clearance") {
                view["clearance"] = self.scene(d,camera.tick)?
                    .measure(d, shot, frame, last.as_ref(), &camera, self.review.radius)
                    .result;
            }
            let mut subjects = vec![];
            for id in self.review.ids(shot) {
                let mut item = self.subject(d, shot, frame, &id, &camera, last.as_ref(), safe)?;
                item["required"] = json!(
                    shot.framing
                        .as_ref()
                        .is_some_and(|f| f.subjects.contains(&id))
                        || self.review.has("composition") && self.review.subjects.contains(&id)
                );
                subjects.push(item);
            }
            let mut pairs = vec![];
            for (j, a) in subjects.iter().enumerate() {
                for b in &subjects[j + 1..] {
                    let v = |k: &Value| {
                        serde_json::from_value::<[f64; 2]>(k["anchor"].clone())
                            .ok()
                            .map(DVec2::from_array)
                    };
                    let delta = v(a).zip(v(b)).map(|(x, y)| x - y);
                    let distance = delta.map(DVec2::length);
                    let pixels =
                        delta.map(|v| (v * DVec2::new(d.width as f64, d.height as f64)).length());
                    pairs.push(
                        json!({"a":a["id"],"b":b["id"],"distance":distance,"distancePx":pixels}),
                    );
                }
            }
            view["separation"] = json!(pairs);
            if self.review.has("depthOfField") {
                view["depthOfField"] =
                    depth_of_field::inspect(&camera, self.review.focus_limit(), &mut subjects);
            }
            view["subjects"] = json!(subjects);
        }
        Ok(result)
    }
}
#[derive(Default)]
struct Stat {
    worst: Option<(f64, u32)>,
    measured: BTreeSet<u32>,
    failed: BTreeSet<u32>,
    unavailable: BTreeSet<u32>,
}
impl Stat {
    fn value(&mut self, frame: u32, value: Option<f64>, maximize: bool, failed: bool) {
        if let Some(x) = value {
            self.measured.insert(frame);
            if self.worst.is_none_or(|(y, i)| {
                if x == y {
                    frame < i
                } else {
                    (x > y) == maximize
                }
            }) {
                self.worst = Some((x, frame));
            }
        } else {
            self.unavailable.insert(frame);
        }
        if failed {
            self.failed.insert(frame);
        }
    }
    fn info(&self, hz: f64, unit: &str) -> Value {
        json!({"measuredFrames":self.measured.len(),"unavailableFrames":self.unavailable.len(),"units":unit,
            "worstFrame":self.worst.map(|x|x.1),"worst":self.worst.map(|x|x.0),
            "firstViolation":self.failed.first(),"violationFrames":self.failed.len(),"violationSeconds":self.failed.len()as f64/hz})
    }
}
#[derive(Default)]
struct Summary {
    speed: Stat,
    clearance: Stat,
    composition: Stat,
    visibility: Stat,
    screen: Stat,
    sight: Stat,
    focus: Stat,
    defocus: Stat,
    violations: BTreeMap<(String, String, String, String), Vec<u32>>,
    occluders: BTreeMap<(String, String, u32, String), Vec<u32>>,
    unique: BTreeSet<u32>,
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn name(v: &Value) -> String {
    v.as_str().unwrap_or("").to_owned()
}
impl Summary {
    fn accept(&mut self, frame: u32, row: &Value, r: &Review) {
        if !self.unique.insert(frame) {
            return;
        }
        for view in list(&row["views"]) {
            let shot = name(&view["shot"]);
            let mut fail = |subject: &str, key: &str, detail: &str| {
                self.violations
                    .entry((
                        shot.clone(),
                        subject.to_owned(),
                        key.to_owned(),
                        detail.to_owned(),
                    ))
                    .or_default()
                    .push(frame);
            };
            self.speed.value(
                frame,
                view["trajectory"]["speedMetersPerSecond"].as_f64(),
                true,
                false,
            );
            let clear = &view["clearance"];
            if !clear.is_null() {
                let collision = clear["collision"] == true;
                let near = clear["nearPlane"]["penetrating"] == true;
                self.clearance.value(
                    frame,
                    clear["minimumMeters"].as_f64(),
                    false,
                    collision || near,
                );
                if collision {
                    fail("camera", "collision", &name(&clear["blocker"]));
                }
                if near {
                    for b in list(&clear["nearPlane"]["blockers"]) {
                        fail("camera", "nearPlane", &name(b));
                    }
                }
            }
            for s in list(&view["subjects"]) {
                let id = name(&s["id"]);
                let comp = &s["composition"];
                let required = s["required"] == true;
                let offscreen = matches!(
                    s["status"].as_str(),
                    Some("offscreen" | "crossesCamera" | "missing" | "unavailable")
                );
                let failed = required && (offscreen || comp["insideSafe"] != true);
                self.composition
                    .value(frame, comp["minimumSafeMargin"].as_f64(), false, failed);
                let motion = s["motionPxPerSecond"]
                    .as_array()
                    .and_then(|v| Some(v.first()?.as_f64()?.hypot(v.get(1)?.as_f64()?)));
                self.screen.value(frame, motion, true, offscreen);
                self.focus.value(
                    frame,
                    s["focusErrorMeters"].as_f64().map(f64::abs),
                    true,
                    false,
                );
                if r.has("depthOfField") {
                    let field = &s["depthOfField"];
                    let outside = field["withinLimit"] == false;
                    self.defocus.value(frame, field["diameterPx"].as_f64(), true, outside);
                    if outside {
                        fail(&id, "depthOfField", "anchor exceeds focusTolerancePx");
                    }
                }
                if failed {
                    if comp["violations"].as_array().is_none_or(Vec::is_empty) {
                        fail(&id, "bounds", &name(&s["status"]));
                    } else {
                        for k in list(&comp["violations"]) {
                            fail(&id, "safe", &name(k));
                        }
                    }
                }
                let framing = &view["camera"]["framing"];
                if framing["lensAllowed"] == false && list(&framing["subjects"]).contains(&s["id"])
                {
                    fail(&id, "focalMm", "locked outside lens range");
                }
                if let Some(state) = s["sightLine"]["status"].as_str()
                    && !matches!(state, "beforeNear" | "beyondFar")
                {
                    let blocked = state == "blocked";
                    self.sight.value(
                        frame,
                        s["sightLine"]["firstHitMeters"]
                            .as_f64()
                            .or(s["sightLine"]["distanceMeters"].as_f64()),
                        false,
                        blocked,
                    );
                    if blocked && r.has("obstruction") {
                        fail(&id, "obstruction", &name(&s["sightLine"]["blocker"]));
                    }
                }
                if r.has("visibility") {
                    let mask = &s["visibility"];
                    let fraction = mask["visibleFraction"].as_f64();
                    self.visibility
                        .value(frame, fraction, false, fraction.is_some_and(|x| x < 1.));
                    for item in list(&mask["occluders"]) {
                        if let Some(tag) = item["tag"].as_u64() {
                            self.occluders
                                .entry((shot.clone(), id.clone(), tag as u32, name(&item["id"])))
                                .or_default()
                                .push(frame);
                        }
                    }
                }
            }
        }
    }
    fn finish(mut self, seq: &Sequence, review: &Review, range: [u32; 2], count: usize) -> Value {
        let hz = seq.fps[0] as f64 / seq.fps[1] as f64;
        let mut measures = json!({});
        for (key, stat, unit) in [
            ("trajectory", &self.speed, "m/s"),
            ("screenBounds", &self.screen, "px/s"),
            ("composition", &self.composition, "normalized margin"),
            ("visibility", &self.visibility, "visible fraction"),
            ("clearance", &self.clearance, "m"),
            ("obstruction", &self.sight, "m"),
            ("focus", &self.focus, "m"),
            ("depthOfField", &self.defocus, "px"),
        ] {
            if review.has(key) || key == "obstruction" && review.has("clearance") {
                measures[key] = stat.info(hz, unit);
            }
        }
        let mut violations = vec![];
        let mut obstructed = vec![];
        for ((shot, subject, constraint, detail), frames) in &mut self.violations {
            for [a, b] in intervals(frames) {
                violations.push(json!({"shot":shot,"subject":subject,"constraint":constraint,"detail":detail,"frame":a,"range":[a,b],"seconds":(b-a)as f64/hz}));
            }
        }
        for ((shot, id, tag, entity), frames) in &mut self.occluders {
            for [a, b] in intervals(frames) {
                obstructed.push(json!({"shot":shot,"subject":id,"tag":tag,"occluder":entity,"range":[a,b],"seconds":(b-a)as f64/hz}));
            }
        }
        violations.sort_by_key(|v| v["frame"].as_u64());
        obstructed.sort_by_key(|v| v["range"][0].as_u64());
        let total = violations.len();
        let intervals = obstructed.len();
        violations.truncate(128);
        obstructed.truncate(128);
        let exhaustive = self.unique.len() == (range[1] - range[0]) as usize;
        json!({"takeFps":world::HZ,"fps":seq.fps,"sampleCount":count,"uniqueFrames":self.unique.len(),"range":range,
            "coverage":if exhaustive{"exhaustive"}else{"sampled"},"exhaustive":exhaustive,"measures":measures,
            "violations":violations,"violationCount":total,"obstructed":obstructed,"obstructedCount":intervals,
            "truncated":total>128||intervals>128})
    }
}
fn intervals(frames: &mut Vec<u32>) -> Vec<[u32; 2]> {
    frames.sort_unstable();
    frames.dedup();
    let mut out: Vec<[u32; 2]> = vec![];
    for &f in frames.iter() {
        if let Some(last) = out.last_mut()
            && last[1] == f
        {
            last[1] = f + 1;
        } else {
            out.push([f, f + 1]);
        }
    }
    out
}
/// Evidence pages are sized for artifact.read's JSON path, letting a script
/// read one page without loading or decoding an entire feature-length cut.
pub fn report(
    db: &Db,
    revision: &str,
    seq: &Sequence,
    review: &Review,
    range: [u32; 2],
    selection: &[u32],
    mut sample: impl FnMut(u32) -> Result<Value>,
) -> Result<Value> {
    const PAGE: usize = 400 * 1024;
    let mut size = 0;
    let mut pages = vec![];
    let mut rows = vec![];
    let mut focus = Summary::default();
    let push = |rows: &mut Vec<Value>, pages: &mut Vec<Value>, end: usize| -> Result<()> {
        let count = rows.len();
        let part = json!({"rows":std::mem::take(rows),"offset":end-count,"count":count});
        let id = records::row_artifact(db, revision, &part, "sequence.samples")?;
        pages.push(json!({"artifact":id,"offset":end-count,"count":count}));
        Ok(())
    };
    for (i, &frame) in selection.iter().enumerate() {
        let row = sample(frame)?;
        focus.accept(frame, &row, review);
        let n = serde_json::to_vec(&row)?.len() + 1;
        ensure!(
            n < PAGE,
            "one sample exceeds the 400 KiB evidence page budget"
        );
        if n + size > PAGE {
            push(&mut rows, &mut pages, i)?;
            size = 0;
        }
        size += n;
        rows.push(row);
    }
    let mut result = focus.finish(seq, review, range, selection.len());
    result["revision"] = json!(revision);
    if selection.len() == 1 {
        for (k, v) in rows[0].as_object().context("invalid sample record")? {
            result[k] = v.clone();
        }
    }
    let full = if pages.is_empty() {
        if size < 180 * 1024 {
            result["rows"] = json!(rows);
        }
        json!({"rows":rows,"count":selection.len()})
    } else {
        push(&mut rows, &mut pages, selection.len())?;
        json!({"pages":pages,"count":selection.len()})
    };
    let handle = records::row_artifact(db, revision, &full, "sequence.sample")?;
    result["artifact"] = json!(handle);
    Ok(result)
}

// The public matte stores isolated coverage in red and actual coverage
// in green. A hidden pixel is red, a visible one yellow. The same mask
// supports visual review and numeric remeasurement.
pub fn visibility(
    worker: &mut worker::Worker,
    dir: &Path,
    d: &Director,
    frame: u32,
    sample: &mut Value,
    files: &mut Value,
    labels: &Value,
    check: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    let count = (d.width * d.height) as usize;
    for (i, (shot, _)) in d.seq.views(frame).into_iter().enumerate() {
        let c = d.camera(shot, frame as f64)?;
        let subjects = sample["views"][i]["subjects"]
            .as_array_mut()
            .context("missing view bindings")?;
        if subjects.is_empty() {
            continue;
        }
        let tags: Vec<Vec<u32>> = subjects
            .iter()
            .map(|v| serde_json::from_value(v["tags"].clone()).unwrap_or_default())
            .collect();
        ensure!(
            tags.iter().map(Vec::len).sum::<usize>() <= 64,
            "at most 64 isolated object tags per view"
        );
        let labels = match &c.entry {
            Some(entry) => &labels["levels"][&entry.level],
            None => labels,
        };
        let command = json!({"op":"masks","camera":c.central(),"tags":tags});
        let response = worker.request(&command, check)?;
        ensure!(response["masks"] == tags.len(), "incomplete mask set");
        let mut masks = worker.mask_reader(count * subjects.len())?;
        for (j, item) in subjects.iter_mut().enumerate() {
            let mask = worker::Worker::mask(&mut masks, count)?;
            let mut pixels = vec![0u8; count * 3];
            let mut visible = 0;
            let mut denominator = 0;
            let mut blocked = BTreeMap::<u32, u32>::new();
            let mut bounds = [d.width, d.height, 0u32, 0u32];
            for (at, v) in mask.iter().copied().enumerate() {
                if v == 0 {
                    continue;
                }
                denominator += 1;
                pixels[at * 3] = 255;
                if v == 1 {
                    pixels[at * 3 + 1] = 255;
                    visible += 1;
                    let x = at as u32 % d.width;
                    let y = at as u32 / d.width;
                    bounds[0] = bounds[0].min(x);
                    bounds[1] = bounds[1].min(y);
                    bounds[2] = bounds[2].max(x + 1);
                    bounds[3] = bounds[3].max(y + 1);
                } else {
                    *blocked.entry(v - 2).or_default() += 1;
                }
            }
            let mut occluders=blocked.iter().map(|(tag,n)|json!({"tag":tag,"id":labels["objects"][tag.to_string()],"pixels":n})).collect::<Vec<_>>();
            occluders.sort_by_key(|r| std::cmp::Reverse(r["pixels"].as_u64().unwrap_or(0)));
            let status = if denominator > 0 {
                if visible == 0 {
                    "occluded"
                } else if visible == denominator {
                    "visible"
                } else {
                    "partial"
                }
            } else if item["status"] == "missing" {
                "missing"
            } else if item["status"] == "offscreen" {
                "offscreen"
            } else {
                "unavailable"
            };
            let path = mask_path(frame, i, j);
            files[&path] =
                records::put(dir, &path, &media::png_bytes(d.width, d.height, &pixels)?)?;
            if visible > 0 {
                let [l, t, r, b] = bounds;
                item["visibleBoundsPx"] = json!(bounds);
                item["visibleBounds"] = json!([
                    l as f64 / d.width as f64,
                    t as f64 / d.height as f64,
                    r as f64 / d.width as f64,
                    b as f64 / d.height as f64
                ]);
            }
            item["visibility"] = json!({"status":status,"visiblePixels":visible,"isolatedPixels":denominator,
                "visibleFraction":(denominator>0).then(||visible as f64/denominator as f64),
                "occluders":occluders,"mask":path,"channels":{"red":"isolated","green":"visible"}});
        }
    }
    Ok(())
}
