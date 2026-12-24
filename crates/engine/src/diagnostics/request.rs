//! Bounded, read-only replay observations. Reject unsupported combinations
//! before launching a browser or touching the evidence store.
use super::*;
use std::collections::BTreeSet;

fn finite<T: AsRef<str>>(v: &Value, name: T, min: f64, max: f64) -> Result<f64> {
    let n = v.as_f64().filter(|n| (min..=max).contains(n));
    n.with_context(|| format!("{} requires a finite number in {min}–{max}", name.as_ref()))
}

fn camera(cam: &Value) -> Result<()> {
    for (k, v) in cam.as_object().context("expected a camera object")? {
        match k.as_str() {
            "eye" | "target" | "sun" => {
                let [x, y, z]: [f32; 3] = serde_json::from_value(v.clone())
                    .with_context(|| format!("camera.{k} requires [x,y,z]"))?;
                ensure!(
                    [x, y, z].iter().all(|c| c.is_finite()),
                    "camera.{k} coordinates must be finite"
                );
                ensure!(
                    k != "sun" || x * x + y * y + z * z > 1e-8,
                    "choose a nonzero sun direction"
                )
            }
            "fov" => {
                finite(v, k, 5., 155.)?;
            }
            "seconds" | "clusterError" => {
                finite(v, k, 0., 1e6)?;
            }
            "roll" => {
                finite(v, k, -100., 100.)?;
            }
            "alpha" | "rain" | "clouds" => {
                finite(v, k, 0., 1.)?;
            }
            "wind" => {
                finite(v, k, -100., 100.)?;
            }
            "fog" | "strength" | "exposure" | "focus" => {
                finite(v, k, 0., 10000.)?;
            }
            "effects" | "clusterDepth" => ensure!(v.is_boolean(), "camera.{k} must be true or false"),
            "rays" | "gi" => {
                let limit = if k == "gi" { 2 } else { 192 };
                ensure!(cam.int(k, 0)? <= limit, "camera.{k} must be 0–{limit}")
            }
            "shadowCacheMiB" => {
                ensure!(cam.int(k, 0)? <= 32768, "camera.shadowCacheMiB must be 0–32768")
            }
            "lights" => {
                let lights = v.as_array().context("camera.lights must be an array")?;
                ensure!(
                    lights.len() <= MAX_LOCAL_LIGHTS,
                    "camera accepts at most {MAX_LOCAL_LIGHTS} local lights"
                );
                for light in lights {
                    ensure!(
                        light.as_object().is_some_and(|l| l.len() == 2),
                        "each light has pos_radius and color_watts"
                    );
                    let p: [f32; 4] = serde_json::from_value(light["pos_radius"].clone())
                        .context("use pos_radius [x,y,z,radius]")?;
                    let c: [f32; 4] = serde_json::from_value(light["color_watts"].clone())
                        .context("use color_watts [r,g,b,watts]")?;
                    ensure!(
                        p.iter().all(|x| x.is_finite())
                            && p[3] > 0.
                            && c.iter().all(|x| x.is_finite() && (0.0..=1.0e9).contains(x)),
                        "positive finite light radius, finite coordinates and nonnegative RGB and intensity up to 1e9 required"
                    )
                }
            }
            _ => bail!("unknown or reserved diagnostic camera field {k}"),
        }
    }
    if let (Some(eye), Some(target)) = (cam.get("eye"), cam.get("target")) {
        let vector = |v: &Value| -> Result<glam::Vec3> {
            Ok(glam::Vec3::from_array(serde_json::from_value(v.clone())?))
        };
        ensure!(
            vector(eye)?.distance_squared(vector(target)?) >= 1e-6,
            "camera eye and target must be distinct"
        );
    }
    Ok(())
}

fn validate(a: &mut Value) -> Result<()> {
    if let Some(raw) = a.get("backend")
        && !raw.is_null()
    {
        let chosen = raw
            .as_str()
            .context("backend must be auto, native or browser")?;
        ensure!(
            matches!(chosen, "auto" | "native" | "browser"),
            "unsupported diagnostic backend {chosen}; choose auto, native or browser"
        );
    }
    let subject = a.get("entity").is_some();
    if subject {
        ensure!(
            a.text("entity")?.len() <= 256,
            "entity ID exceeds 256 bytes"
        )
    }
    ensure!(
        subject || a.get("part").is_none(),
        "part requires an entity"
    );
    let isolate = a.get("isolate").map_or(subject, |v| v == true);
    ensure!(subject || !isolate, "isolate requires an entity");
    if let Some(v) = a.get("minimum") {
        ensure!(isolate, "minimum requires a paired isolated capture");
        finite(v, "minimum", 0., 1.)?;
    }
    if let Some(v) = a.get("groundY") {
        v.as_f64()
            .filter(|n| n.is_finite())
            .context("groundY requires a finite number")?;
    }
    if let Some(v) = a.get("depthRange") {
        let [near, far]: [f32; 2] = serde_json::from_value(v.clone())
            .context("depthRange requires [near,far] in metres")?;
        ensure!(
            near.is_finite() && far.is_finite() && near >= 0.001 && near < far,
            "choose a positive, increasing finite depthRange"
        );
    }
    if let Some(v) = a.get("camera") {
        camera(v)?;
    }
    if let Some(v)=a.get("delayPages"){
        let pages=v.as_array().context("delayPages expects positive detail page IDs")?;
        let mut seen=std::collections::BTreeSet::new();
        let max_id=u64::from(art::refinement::NATIVE_MAX_PAGE_ID);
        ensure!(pages.len()<max_id as usize&&pages.iter().all(|p|p.as_u64().is_some_and(|id|(1..max_id).contains(&id)&&seen.insert(id))),
                "delayPages requires distinct IDs from 1 to {}. The foundation must stay resident", max_id - 1);
    }
    let w = a.int("width", 640)?;
    let h = a.int("height", 360)?;
    let warmup = a.int("warmup", 8)?;
    ensure!(
        (64..=MAX_DIM).contains(&w) && (64..=MAX_DIM).contains(&h),
        "diagnostic dimensions must be 64–{MAX_DIM} pixels"
    );
    ensure!((1..=600).contains(&warmup), "warmup must be 1–600 frames");
    let passes = a.get("passes").cloned().unwrap_or_else(|| {
        json!([
            "color", "ids", "depth", "normals", "albedo", "material", "cost"
        ])
    });
    let overlays = a.get("overlays").cloned().unwrap_or_else(|| {
        if subject {
            json!(["bounds", "skeleton", "joints"])
        } else {
            json!([])
        }
    });
    let mut seen = BTreeSet::new();
    let mut read: Vec<&str> = vec![];
    let mut stride = 16;
    for item in passes.as_array().context("passes must be an array")? {
        let name = item.as_str().context("expected diagnostic pass name")?;
        ensure!(seen.insert(name), "duplicate pass {name}");
        // Several views may come from one buffer.
        let from = views::buffer_of(name);
        if read.contains(&from) {
            continue;
        }
        read.push(from);
        stride += match from {
            "uv" | "position" => 16,
            "depth" | "deviceDepth" | "ids" | "materialIds" => 0,
            "wireframe" => 4,
            "cost" => 16,
            _ if FLOATS.contains(&from) => 8,
            _ => bail!(
                "unknown diagnostic pass {name}. Choose color, ids, depth, deviceDepth, normals, albedo, material, materialIds, direct, indirect, specular, localRadiance, shadow, airVisibility, cloud, bounce, emission, fog, velocity, skin, geomNormals, tangents, bitangents, tangentSign, uv, uvChecker, backfaces, position, roughness, metallic, ao, matcap, wireframe or cost"
            ),
        }
    }
    if isolate {
        stride *= 2
    }
    if let Some(stops) = a.get("previewStops") {
        for (name, value) in stops.as_object().context("expected previewStops by pass")? {
            ensure!(
                seen.contains(name.as_str())
                    && matches!(
                        name.as_str(),
                        "direct"
                            | "indirect"
                            | "specular"
                            | "localRadiance"
                            | "bounce"
                            | "emission"
                            | "fog"
                    ),
                "previewStops requires a selected lighting pass, got {name}"
            );
            finite(value, name, -12., 12.)?;
        }
    }
    for item in overlays.as_array().context("overlays must be an array")? {
        let name = item.as_str().context("expected diagnostic overlay name")?;
        ensure!(
            OVERLAYS.contains(&name),
            "choose bounds, colliders, skeleton, joints, navigation or shadowCasters"
        );
        ensure!(seen.insert(name), "duplicate overlay {name}");
        ensure!(
            subject || !matches!(name, "bounds" | "skeleton"),
            "{name} needs a selected entity"
        );
        stride += 4;
    }
    ensure!(
        a.get("navigation").is_none() || seen.contains("navigation"),
        "navigation settings need the navigation overlay"
    );
    if let Some(hl) = a.get("shadowHighlight") {
        ensure!(
            seen.contains("shadowCasters"),
            "shadowHighlight settings need the shadowCasters overlay"
        );
        let obj = hl
            .as_object()
            .context("shadowHighlight must be an object with optional rowId, cascade, asset, lod, bucket")?;
        for (k, v) in obj {
            let text = v
                .as_str()
                .with_context(|| format!("shadowHighlight.{k} must be a string"))?;
            ensure!(!text.is_empty() && text.len() <= 256, "shadowHighlight.{k} must be 1–256 bytes");
            match k.as_str() {
                "rowId" | "asset" => {}
                "cascade" => ensure!(
                    matches!(text, "near" | "far" | "distant0" | "distant1" | "detail"),
                    "shadowHighlight.cascade must be near, far, distant0, distant1 or detail"
                ),
                "lod" => ensure!(
                    matches!(text, "fine" | "coarse" | "foundation" | "static"),
                    "shadowHighlight.lod must be fine, coarse, foundation or static"
                ),
                "bucket" => ensure!(
                    matches!(text, "static" | "dynamic"),
                    "shadowHighlight.bucket must be static or dynamic"
                ),
                _ => bail!("unknown shadowHighlight field {k}"),
            }
        }
    }
    let required = w as usize * h as usize * stride;
    ensure!(
        required <= BUDGET,
        "{required} readback bytes exceed the 1024 MiB diagnostic budget. Reduce the viewport, request fewer passes or disable isolate"
    );
    // The player reads buffers back. What is drawn from them is settled here.
    let read = json!(read);
    a["views"] = passes;
    a["passes"] = read;
    a["overlays"] = overlays;
    a["isolate"] = json!(isolate);
    a["width"] = json!(w);
    a["height"] = json!(h);
    a["warmup"] = json!(warmup);
    Ok(())
}

pub(super) fn prepare(db: &Db, s: &Session, revision: &str, input: &mut Value) -> Result<()> {
    let a = &mut input["args"];
    validate(a)?;
    let mut recording = a.as_object_mut().unwrap().remove("recording");
    if let Some(id) = a.opt("run") {
        ensure!(recording.is_none(), "choose either run or recording");
        let mut saved = runner::inspect(db, s, "run.recording", &json!({"run":id}))?;
        ensure!(
            saved["revision"] == revision,
            "the run is from a different revision"
        );
        if a.opt("build").is_none() && saved["build"].is_string() {
            a["build"] = saved["build"].clone();
        }
        ensure!(
            saved["build"].is_null() || saved["build"] == a["build"],
            "the run is from a different build"
        );
        recording = Some(saved["recording"].take());
    }
    if let Some(v) = recording {
        let record: world::Recording =
            serde_json::from_value(v).context("invalid pinned input recording")?;
        let record = record.as_written();
        ensure!(
            record.epochs.is_empty(),
            "use an ordinary recording from one sealed build without module reloads"
        );
        let tick = a.int("tick", record.ticks)?;
        ensure!(
            tick <= record.ticks && record.ticks <= world::MAX_PLAY_TICKS,
            "requested tick exceeds recording horizon"
        );
        ensure!(
            record.inputs.len() <= (world::MAX_PLAY_TICKS as usize).saturating_add(1024),
            "recording exceeds input limits"
        );
        a["tick"] = json!(tick);
        a["recordingDigest"] = json!(record.integrity);
        input["recording"] = json!(record);
        // The page checks `integrity`, which covers 1.0 versus 1.
        input["recordingText"] = json!(serde_json::to_string(&record)?);
    }
    input["revision"] = json!(revision);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_stops_are_bounded_to_selected_light_passes() {
        for bad in [
            json!({"indirect":13}),
            json!({"direct":1}),
            json!({"ids":1}),
            json!({"indirect":"4"}),
        ] {
            assert!(
                validate(&mut json!({"passes":["indirect","ids"],"previewStops":bad})).is_err()
            );
        }
        validate(&mut json!({"passes":["indirect"],"previewStops":{"indirect":4}})).unwrap();
    }
    #[test]
    fn bound_combinations() {
        let mut a = json!({"entity":"pilot"});
        validate(&mut a).unwrap();
        assert_eq!(a["isolate"], true);
        assert_eq!(a["width"], 640);
        for mut v in [
            json!({"isolate":true}),
            json!({"minimum":0.5}),
            json!({"passes":["cost","cost"]}),
            json!({"overlays":["bounds"]}),
            json!({"width":8192,"height":8192}),
            json!({"camera":{"mask":[1,2,3,4]}}),
            json!({"camera":{"clusterError":-1}}),
            json!({"camera":{"clusterDepth":1}}),
            json!({"delayPages":[0]}),
            json!({"delayPages":[32,32]}),
            json!({"delayPages":[art::refinement::NATIVE_MAX_PAGE_ID]}),
            json!({"camera":{"eye":[1,2,3],"target":[1,2,3]}}),
            json!({"camera":{"lights":[{"pos_radius":[0,0,0,0],"color_watts":[1,1,1,1]}]}}),
        ] {
            assert!(validate(&mut v).is_err(), "{v}")
        }
    }
    #[test]
    fn the_guide_and_the_request_agree_on_the_last_page() {
        let mut root = json!({"properties":{}});
        crate::evidence::diagnostics::guide::schema("view.diagnose", &mut root);
        let last = root["properties"]["delayPages"]["items"]["maximum"].as_u64().unwrap();
        validate(&mut json!({"delayPages":[last]})).unwrap();
        assert!(validate(&mut json!({"delayPages":[last + 1]})).is_err());
    }
    #[test]
    fn packed_sight_is_one_transfer() {
        let mut a = json!({"passes":["ids","depth","materialIds","deviceDepth"],"width":2048,"height":1536});
        validate(&mut a).unwrap();
        assert_eq!(a["isolate"], false);
    }
    #[test]
    fn shadow_casters_overlay_and_highlight_validation() {
        let mut ok = json!({
            "overlays": ["shadowCasters"],
            "shadowHighlight": {"cascade": "near", "asset": "oak_tree", "lod": "fine", "bucket": "static"},
            "camera": {"shadowCacheMiB": 0}
        });
        validate(&mut ok).unwrap();
        for mut bad in [
            json!({"shadowHighlight": {"cascade": "near"}}),
            json!({"overlays": ["shadowCasters"], "shadowHighlight": {"cascade": "bogus"}}),
            json!({"overlays": ["shadowCasters"], "shadowHighlight": {"lod": "ultra"}}),
            json!({"overlays": ["shadowCasters"], "shadowHighlight": {"bucket": "both"}}),
            json!({"overlays": ["shadowCasters"], "shadowHighlight": {"extra": "x"}}),
        ] {
            assert!(validate(&mut bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn backend_validation_accepts_auto_native_browser_only() {
        for ok in ["auto", "native", "browser"] {
            assert!(validate(&mut json!({"backend": ok})).is_ok(), "{ok}");
        }
        assert!(validate(&mut json!({"backend": "vulkan"})).is_err());
        assert!(validate(&mut json!({"backend": 42})).is_err());

        let cmd = crate::registry::get("view.diagnose").unwrap();
        let schema = cmd.input();
        let required = schema["required"].as_array().unwrap();
        assert!(
            !required.iter().any(|v| v == "build"),
            "view.diagnose build must be optional for native auto-staging: {required:?}"
        );
        assert_eq!(
            schema["properties"]["backend"]["enum"],
            json!(["auto", "native", "browser"])
        );
    }
    #[test]
    fn lifted_local_lights_and_dimensions_match_schema() {
        let mut root = json!({"properties":{}});
        crate::evidence::diagnostics::guide::schema("view.diagnose", &mut root);
        assert_eq!(
            root["properties"]["camera"]["properties"]["lights"]["maxItems"],
            MAX_LOCAL_LIGHTS
        );
        assert_eq!(root["properties"]["width"]["maximum"], MAX_DIM);
        assert_eq!(root["properties"]["height"]["maximum"], MAX_DIM);

        let light = json!({"pos_radius":[0,2,0,5],"color_watts":[1,1,1,100]});
        let ok_lights = vec![light.clone(); MAX_LOCAL_LIGHTS];
        validate(&mut json!({"camera":{"lights":ok_lights}})).unwrap();
        let too_many_lights = vec![light; MAX_LOCAL_LIGHTS + 1];
        let err = validate(&mut json!({"camera":{"lights":too_many_lights}}))
            .unwrap_err()
            .to_string();
        assert!(err.contains(&format!("at most {MAX_LOCAL_LIGHTS} local lights")), "{err}");

        // Viewport dimensions up to 16384 validate when within the readback budget.
        for (w, h) in [(2560, 1440), (4096, 1024), (8192, 512), (16384, 512), (512, 16384)] {
            validate(&mut json!({"passes":["ids","depth"],"width":w,"height":h})).unwrap();
        }
        for (w, h) in [(16385, 64), (64, 16385)] {
            let err = validate(&mut json!({"passes":["ids"],"width":w,"height":h}))
                .unwrap_err()
                .to_string();
            assert!(err.contains("64–16384"), "{w}x{h}: {err}");
        }

        // Open-world coordinates, high watts, 32 GiB shadow cache and 600-frame warmup validate.
        validate(&mut json!({
            "warmup": 600,
            "groundY": 50000.0,
            "depthRange": [0.1, 500000.0],
            "camera": {
                "eye": [500000.0, 1000.0, -500000.0],
                "target": [500000.0, 0.0, -500100.0],
                "sun": [50000.0, 50000.0, 0.0],
                "shadowCacheMiB": 32768,
                "lights": [{"pos_radius": [500000.0, 50.0, -500000.0, 50000.0], "color_watts": [1.0, 1.0, 1.0, 1.0e8]}]
            }
        }))
        .unwrap();
        for mut bad in [
            json!({"warmup": 601}),
            json!({"camera": {"shadowCacheMiB": 32769}}),
            json!({"camera": {"lights": [{"pos_radius": [0, 0, 0, 1], "color_watts": [1, 1, 1, 1.0e10]}]}}),
        ] {
            assert!(validate(&mut bad).is_err(), "{bad}");
        }
    }
}
