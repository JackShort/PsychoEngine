//! Short-form direction compiles into the same sealed plan as film.plan.
//! GPU work, recovery, replay attestation and encoding stay in the film worker.
use super::*;
use ::image::codecs::jpeg::JpegEncoder;

fn resolution(a: &Value, quality: &str) -> Result<[u32; 2]> {
    let size = match a.get("resolution") {
        None => match quality {
            "preview" => [640, 360],
            "review" => [1280, 720],
            "master" => [3840, 2160],
            _ => bail!("use preview, review or master"),
        },
        Some(v) if v == "8k" => [7680, 4320],
        Some(v) if v == "4k" => [3840, 2160],
        Some(v) if v == "1080p" => [1920, 1080],
        Some(v) if v == "720p" => [1280, 720],
        Some(v) => {
            serde_json::from_value(v.clone()).context("use 720p, 1080p, 4k, 8k or [width,height]")?
        }
    };
    ensure!(
        size[0] >= 64
            && size[0] <= 16384
            && size[1] >= 64
            && size[1] <= 16384
            && size.iter().all(|n| n % 2 == 0),
        "expected even dimensions from 64x64 to 16384x16384"
    );
    Ok(size)
}

fn sequence(a: &Value, still: bool, [w, h]: [u32; 2]) -> Result<Value> {
    let fps = a.int("fps", 24)?;
    ensure!((1..=120).contains(&fps), "fps must be 1..120");
    let list = match a.get("shots") {
        Some(v) => {
            ensure!(
                !["camera", "tick", "duration", "aperture", "focus", "stabilization", "nearMeters", "farMeters"]
                    .iter()
                    .any(|k| a.get(k).is_some()),
                "put camera, tick, duration, aperture, focus, stabilization and clip planes inside each shot"
            );
            v.as_array()
                .context("shots must be an array")?
                .iter()
                .collect::<Vec<_>>()
        }
        None => vec![a],
    };
    ensure!(
        (1..=4096).contains(&list.len()) && (!still || list.len() == 1),
        "use 1..4096 shots or one camera for a still"
    );
    let mut end = 0_u32;
    let mut shots = Vec::new();
    for (index, v) in list.iter().enumerate() {
        if a.get("shots").is_some() {
            for key in v.as_object().context("expected a shot object")?.keys() {
                ensure!(
                    matches!(
                        key.as_str(),
                        "id" | "camera"
                            | "tick"
                            | "duration"
                            | "focus"
                            | "aperture"
                            | "tracks"
                            | "dissolve"
                            | "stabilization"
                            | "nearMeters"
                            | "farMeters"
                            | "dampingFrames"
                            | "follow"
                            | "lookAt"
                            | "local"
                            | "lights"
                    ),
                    "unknown shot field {key}"
                );
            }
        }
        let seconds = match v.get("duration") {
            Some(t) => t.as_f64().context("expected seconds")?,
            None => 1.0,
        };
        ensure!(
            seconds.is_finite() && seconds > 0.,
            "duration must be finite and positive"
        );
        let count = if still {
            1
        } else {
            (seconds * fps as f64).round().max(1.) as u32
        };
        let dissolve = v.int("dissolve", 0)?;
        let start = end
            .checked_sub(dissolve)
            .context("dissolve exceeds the preceding shot")?;
        end = start
            .checked_add(count)
            .context("sequence frame count overflow")?;
        let mut shot = json!({"id":v.opt("id").map(str::to_owned).unwrap_or_else(||format!("shot{}",index+1)),"range":[start,end],"dissolve":dissolve});
        if v.get("tick").is_some() || still {
            shot["startTick"] = json!(v.int("tick", 0)?);
        }
        if still {
            shot["speed"] = json!(0);
            shot["muteEvents"] = json!(true);
        }
        let mut tracks = v.get("tracks").cloned().unwrap_or_else(|| json!({}));
        ensure!(
            tracks.is_object() && !(still && tracks.get("speed").is_some()),
            "supply tracks as an object and omit speed for stills"
        );
        match v.get("camera") {
            None => shot["camera"] = json!("camera"),
            Some(Value::String(id)) => {
                shot["camera"] = json!(if id == "$game" { "game" } else { id })
            }
            Some(lens) => {
                for k in lens
                    .as_object()
                    .context("use a camera ID or {eye,target,fov,roll}")?
                    .keys()
                {
                    ensure!(
                        matches!(k.as_str(), "eye" | "target" | "fov" | "roll" | "nearMeters" | "farMeters"),
                        "unknown lens field {k}"
                    );
                }
                clip::transfer(lens, &mut tracks)?;
                let fov = match lens.get("fov") {
                    Some(n) => n.as_f64().context("expected fov in degrees")?,
                    None => 48.,
                };
                ensure!((1.0..179.).contains(&fov), "invalid field of view");
                tracks["eye"] = lens["eye"].clone();
                tracks["target"] = lens["target"].clone();
                tracks["focalMm"] =
                    json!(18.0 * h as f64 / w as f64 / (0.5 * fov.to_radians()).tan());
                if let Some(roll) = lens.get("roll") {
                    tracks["roll"] = roll.clone();
                }
            }
        }
        clip::transfer(v, &mut tracks)?;
        if let Some(v) = v.get("aperture") {
            tracks["aperture"] = v.clone();
        }
        if let Some(f) = v.get("focus") {
            if f.is_string() {
                shot["focusOn"] = f.clone();
            } else {
                ensure!(f.is_number(), "use a subject ID or metres for focus");
                tracks["focusMeters"] = f.clone();
            }
        }
        for key in ["stabilization", "dampingFrames", "follow", "lookAt", "local", "lights"] {
            if let Some(value) = v.get(key) {
                shot[key] = value.clone();
            }
        }
        shot["tracks"] = tracks;
        shots.push(shot);
    }
    Ok(
        json!({"version":1,"title":a.opt("title").unwrap_or("Film"),"fps":[fps,1],"aspect":[w,h],
        "shutter":if still{json!(0)}else{a.get("shutter").cloned().unwrap_or(json!(180))},"shots":shots}),
    )
}

// A thumbnail is a separate bounded evidence object. Never put the master in MCP JSON.
pub(super) fn attach(db: &Db, id: &str, p: &Plan, out: &mut Value) -> Result<()> {
    if !p.settings.has("png") {
        return Ok(());
    }
    let dir = plan::folder(db, id)?;
    let frame = p.settings.frames[0];
    let single = p.settings.frames.len() == 1;
    let name = if single {
        format!("png/{frame:06}.png")
    } else {
        "contact.png".into()
    };
    let file = project::local(&dir, &name)?;
    let bytes = fs::read(&file)?;
    let original = if single {
        records::artifact(
            db,
            &p.revision,
            "image/png",
            &bytes,
            json!({"plan":id,"frame":frame,"kind":"film.still"}),
        )?
    } else {
        out.text("artifact")?.to_string()
    };
    let image = ::image::load_from_memory_with_format(&bytes, ::image::ImageFormat::Png)?;
    let mut jpeg = Vec::new();
    for width in [768, 512, 320] {
        jpeg.clear();
        let small = image.thumbnail(width, 512).to_rgb8();
        JpegEncoder::new_with_quality(&mut jpeg, 81).encode_image(&small)?;
        if jpeg.len() <= 262144 {
            break;
        }
    }
    let thumb = records::artifact(
        db,
        &p.revision,
        "image/jpeg",
        &jpeg,
        json!({"previewOf":original,"plan":id}),
    )?;
    out["image"] = json!({"id":original});
    out["previews"] = json!([file]);
    out["thumbnails"] = json!([thumb]);
    out["imagePath"] = json!(file);
    Ok(())
}

fn setup(db: &Db, s: &Session, a: &Value, action: &str) -> Result<Value> {
    let preview = action == "preview";
    let quality = a
        .opt("quality")
        .unwrap_or(if preview { "preview" } else { "review" });
    let mut size = resolution(a, quality)?;
    let mut input = json!({"preset":quality});
    for k in [
        "temporal",
        "samplingSeed",
        "pathTrace",
        "spatial",
        "warmup",
        "rays",
        "shadows",
        "passes",
        "interface",
        "subjects",
        "measures",
        "safe",
        "radius",
        "focusTolerancePx",
        "contactSheet",
        "frame",
        "frames",
    ] {
        if let Some(v) = a.get(k) {
            input[k] = v.clone();
        }
    }
    let seq = if let Some(id) = a.opt("fromPreview") {
        ensure!(
            !preview
                && ![
                    "camera",
                    "shots",
                    "stabilization",
                    "nearMeters",
                    "farMeters",
                    "sequence",
                    "duration",
                    "fps",
                    "focus",
                    "aperture",
                    "shutter",
                    "tick",
                    "revision",
                    "build",
                    "take",
                    "recording",
                    "recordingText",
                    "title"
                ]
                .iter()
                .any(|k| a.get(k).is_some()),
            "a preview fixes its source, camera and clock. Override only delivery settings"
        );
        let p = plan::read(db, id)?;
        ensure!(p.settings.preview, "fromPreview needs the plan of a preview, not of a still or a render. Make one with film.direct --action preview");
        if let Some(requested) = sampling::parse(a)? {
            ensure!(
                p.settings.sampling_seed == Some(requested),
                "promotion must preserve the preview sampling seed"
            );
        }
        if let Some(n) = p.settings.sampling_seed {
            input["samplingSeed"] = json!(n);
        }
        if p.settings.review.has("depthOfField") {
            if a.get("subjects").is_none() {
                input["subjects"] = json!(p.settings.review.subjects);
            }
            if a.get("focusTolerancePx").is_none() && a.get("measures").is_none() {
                input["focusTolerancePx"] = json!(p.settings.review.focus_limit());
            }
        }
        let proof = records::verify(db, id, &p)?;
        ensure!(
            proof["valid"] == true,
            "verify the preview before promotion"
        );
        let [w, h] = [p.settings.width, p.settings.height];
        if a.get("resolution").is_none()
            && u64::from(size[0]) * u64::from(h) != u64::from(size[1]) * u64::from(w)
        {
            size = [w, h];
        }
        ensure!(
            u64::from(size[0]) * u64::from(h) == u64::from(size[1]) * u64::from(w),
            "promotion must preserve preview aspect"
        );
        input["revision"] = json!(p.revision);
        input["build"] = json!(p.build);
        input["recording"] = json!(p.recording);
        input["sequence"] = json!(p.sequence);
        p.sequence
    } else {
        let rev = engine::runner::resolve(db, s, a)?;
        input["revision"] = json!(rev);
        for k in ["take", "recording", "recordingText"] {
            if let Some(v) = a.get(k) {
                input[k] = v.clone();
            }
        }
        input["sequence"] = if let Some(seq) = a.get("sequence") {
            ensure!(
                ![
                    "shots", "camera", "tick", "duration", "aperture", "focus", "fps", "shutter", "stabilization",
                    "nearMeters", "farMeters", "title"
                ]
                .iter()
                .any(|k| a.get(k).is_some()),
                "choose a sequence or short-form shots"
            );
            seq.clone()
        } else {
            sequence(a, action == "still", size)?
        };
        let project = store::read(&db.sql, &rev)?;
        let seq = timeline::parse(&project, &input)?;
        input["build"] = json!(engine::preview::build(db, s, a, &rev)?);
        seq
    };
    input["width"] = json!(size[0]);
    input["height"] = json!(size[1]);
    if preview && a.get("frames").is_none() && a.get("frame").is_none() {
        let mut frames = std::collections::BTreeSet::new();
        for shot in seq.shots.iter().take(16) {
            let [start, end] = shot.range;
            frames.extend([start, (start + end) / 2, end - 1]);
        }
        if input.get("contactSheet").is_none() && frames.len() % 3 == 0 {
            input["contactSheet"] = json!({"columns":3});
        }
        input["frames"] = json!(frames);
    }
    if action == "still" {
        ensure!(a.get("frames").is_none(), "a still accepts one frame");
        input["frame"] = json!(a.int("frame", 0)?);
    }
    if preview || action == "still" || !a.get("audio").and_then(Value::as_bool).unwrap_or(true) {
        input["outputs"] = if !preview && quality == "master" {
            json!(["png", "exr"])
        } else {
            json!(["png"])
        };
    }
    Ok(input)
}

fn estimate(db: &Db, s: &Session, mut input: Value, p: &Plan, out: &mut Value) -> Result<()> {
    let frame = p.settings.frames[0];
    input.as_object_mut().unwrap().remove("frames");
    input["frame"] = json!(frame);
    input["outputs"] = json!(["png"]);
    let (id, sample) = plan::create(db, s, &input, true)?;
    let mut image = render::execute(db, &id, &sample, |_, _| store::check_active(&db.sql, s))?;
    attach(db, &id, &sample, &mut image)?;
    let row = records::saved(&plan::folder(db, &id)?, &id, frame);
    let seconds = row["seconds"].as_f64().context("missing frame time")?;
    out["estimate"]["timing"] = json!({"sampleFrame":frame,"sampleSeconds":seconds,
        "projectedRenderSeconds":seconds*p.settings.frames.len() as f64,"samplePlan":id,
        "basis":"One frame at target sampling. Excludes audio, extra master formats, encoding and changes in scene complexity."});
    for key in ["thumbnails", "previews", "imagePath", "image"] {
        out[key] = image[key].take();
    }
    Ok(())
}

pub(super) fn direct(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    s.require("read")?;
    let key = store::request(a)?;
    if let Some(old) = store::receipt(&db.sql, &s.actor, "film.direct", key, a)? {
        return Ok(old);
    }
    let action = a.opt("action").unwrap_or("render");
    ensure!(
        matches!(action, "preview" | "estimate" | "render" | "still"),
        "use preview, estimate, still or render"
    );
    ensure!(
        action == "estimate" || !a.flag("benchmark"),
        "benchmark applies to estimates"
    );
    let format = a
        .opt("format")
        .unwrap_or(if action == "render" { "webm" } else { "png" });
    ensure!(
        if action == "render" {
            matches!(format, "webm" | "mp4" | "png")
        } else {
            format == "png" || action == "estimate" && matches!(format, "mp4" | "webm")
        },
        "choose webm, mp4 or png for rendering"
    );
    let wait = a.int("waitMs", 90000)?;
    ensure!(wait <= 3_600_000, "waitMs must be 0..3600000");
    let input = setup(db, s, a, action)?;
    let (id, p) = plan::create(db, s, &input, action == "preview")?;
    let mut result = plan::summary(&id, &p);
    match action {
        "preview" => {
            result = render::execute(db, &id, &p, |_, _| store::check_active(&db.sql, s))?;
            attach(db, &id, &p, &mut result)?;
        }
        "estimate" => {
            if a.flag("benchmark") {
                estimate(db, s, input, &p, &mut result)?;
            }
        }
        _ => {
            ensure!(
                format == "png"
                    || p.settings.frames.len()
                        == (p.settings.range[1] - p.settings.range[0]) as usize,
                "a movie requires contiguous frames"
            );
            let request = json!({"plan":id,"delivery":{"format":format},"requestKey":format!("direct/{}",world::fingerprint(&(&s.id,key)))});
            let job = super::submit(db, s, "film.render", &request)?;
            let status = if wait == 0 {
                job
            } else {
                jobs::dispatch(
                    db,
                    s,
                    "job.wait",
                    &json!({"job":job["id"],"timeoutMs":wait}),
                )?
            };
            if status["state"] == "succeeded" {
                result = status["result"].clone();
            }
            result["ready"] = json!(status["state"] == "succeeded");
            result["job"] = status["id"].clone();
            result["state"] = status["state"].clone();
            if !status["error"].is_null() {
                result["error"] = status["error"].clone();
            }
            if !status["progress"].is_null() {
                result["progress"] = status["progress"].clone();
            }
        }
    }
    result["action"] = json!(action);
    result["format"] = json!(format);
    if let Some(from) = a.opt("fromPreview") {
        result["fromPreview"] = json!(from);
    }
    store::once(&db.sql, &s.actor, "film.direct", a, |tx| {
        store::check_active(tx, s)?;
        Ok(result)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tick_is_exact_for_stills_and_cuts_are_contiguous() {
        let still = sequence(
            &json!({"tick":160,"camera":"bow","focus":"packet","aperture":2.8}),
            true,
            [960, 540],
        )
        .unwrap();
        let shot = &still["shots"][0];
        assert_eq!(shot["startTick"], 160);
        assert_eq!(shot["speed"], 0);
        assert_eq!(shot["focusOn"], "packet");
        let seq=sequence(&json!({"shots":[{"camera":"$game","duration":1.5},{"camera":{"eye":[0,4,8],"target":[0,0,0],"fov":43},"dissolve":4,"duration":1}]}),false,[960,540]).unwrap();
        assert_eq!(seq["shots"][0]["camera"], "game");
        assert_eq!(seq["shots"][1]["range"], json!([32, 56]));
        assert!(seq["shots"][1]["tracks"]["focalMm"].is_number());
        assert!(
            sequence(
                &json!({"shots":[{"camera":"bow"},{"camera":"wide"}]}),
                true,
                [960, 540]
            )
            .is_err()
        );
    }

    #[test]
    fn direct_accepts_high_resolution_up_to_16384_and_over_256_shots() {
        assert_eq!(resolution(&json!({"resolution": "8k"}), "master").unwrap(), [7680, 4320]);
        assert_eq!(resolution(&json!({"resolution": [16384, 16384]}), "master").unwrap(), [16384, 16384]);
        assert!(resolution(&json!({"resolution": [16386, 16384]}), "master").is_err());

        let shots: Vec<Value> = (0..300)
            .map(|i| json!({"id": format!("s{i}"), "camera": "camera", "duration": 0.5}))
            .collect();
        let seq = sequence(&json!({"shots": shots}), false, [16384, 9216]).unwrap();
        assert_eq!(seq["shots"].as_array().unwrap().len(), 300);
        assert_eq!(seq["aspect"], json!([16384, 9216]));
    }
}
