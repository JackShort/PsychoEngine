//! Compile fixed-rate shots to the public film.plan format.
use super::*;

fn point(v: &Value, label: &str, default: [f32; 3]) -> Check<[f32; 3]> {
    v.get(label).map_or(Ok(default), |x| vector(x, label))
}

pub(super) fn camera(v: &Value, width: u32, height: u32) -> Check<Value> {
    let eye = point(v, "eye", [0., 1.62, 3.4])?;
    let target = point(v, "target", [0., 1.48, 0.])?;
    let fov = num(v, "fov", 56., 6., 145.)? as f64;
    let focal = 18. * height as f64 / width as f64 / (0.5 * fov.to_radians()).tan();
    let distance = (0..3)
        .map(|i| (eye[i] - target[i]).powi(2))
        .sum::<f32>()
        .sqrt();
    if distance < 0.001 || !(2.0..=1000.0).contains(&focal) {
        return Err("camera needs a distinct target and a focal length in 2..1000 mm".into());
    }
    let aperture = num(v, "aperture", 4., 0.5, 128.)?;
    let focus = num(v, "focusMeters", distance.clamp(0.07, 10000.), 0.07, 10000.)?;
    Ok(json!({"eye":eye,"target":target,"focalMm":focal,"aperture":aperture,"focusMeters":focus}))
}

pub(super) fn clip(args: &Value, source: &Value, products: &mut Vec<Product>) -> Check<Value> {
    let options = json!({});
    let v = args.get("clip").unwrap_or(&options);
    fields(
        v,
        "fps width height title shots exposureMs temporal spatial warmup rays shadows preset",
    )?;
    let fps = uint(v, "fps", 24, 1, 120)?;
    let width = uint(v, "width", 512, 64, 3840)?;
    let height = uint(v, "height", 288, 64, 2160)?;
    if width % 2 != 0 || height % 2 != 0 {
        return Err("width and height must be even".into());
    }
    let title = text(v, "title", "Particle study")?;
    if title.is_empty() || title.len() > 120 {
        return Err("expected a title of 1..120 bytes".into());
    }
    let temporal = uint(v, "temporal", 3, 1, 32)?;
    let spatial = uint(v, "spatial", 1, 1, 32)?;
    if temporal * spatial > 256 {
        return Err("at most 256 samples per frame".into());
    }
    let warmup = uint(v, "warmup", 2, 0, 64)?;
    let rays = uint(v, "rays", 32, 1, 192)?;
    let shadows = uint(v, "shadows", 2048, 2048, 4096)?;
    if shadows != 2048 && shadows != 4096 {
        return Err("shadows must be 2048 or 4096".into());
    }
    let preset = match text(v, "preset", "review")? {
        s @ ("review" | "master" | "preview") => s,
        _ => return Err("unknown quality preset".into()),
    };
    let period = 60. / fps as f64;
    let shutter = match v.get("exposureMs") {
        None => 3. * fps as f64, // 1 / 120 second
        Some(milliseconds) => {
            milliseconds
                .as_f64()
                .filter(|m| *m >= 0. && *m <= 1000. / fps as f64)
                .ok_or("exposureMs needs to fit the frame period")?
                * 0.36
                * fps as f64
        }
    }
    .min(360.);
    let duration = num(args, "seconds", 1., 1. / 120., 60.)?;
    let default = [json!({"id":"front","frames":(duration*fps as f32).round().max(1.) as u32})];
    let shots = if v.get("shots").is_some() {
        arr(v, "shots", 1, 16)?
    } else {
        &default
    };
    let mut body = vec![];
    let mut clock = vec![];
    let mut names = BTreeSet::new();
    let mut start = 0;
    let mut through = 0;
    for spec in shots {
        fields(
            spec,
            "id frames firstCenter eye target fov aperture focusMeters muteEvents",
        )?;
        let id = name(string(spec, "id")?)?;
        if !names.insert(id) {
            return Err(format!("duplicate shot {id}"));
        }
        let frames = uint(spec, "frames", fps, 1, 7200)?;
        let first = match spec.get("firstCenter") {
            Some(x) => x
                .as_f64()
                .filter(|v| *v >= period * 0.5 && *v <= 5_184_000.)
                .ok_or("firstCenter must cover the leading half frame in source ticks")?,
            None => period * 0.5,
        };
        let tracks = camera(spec, width, height)?;
        let origin = first - period * 0.5;
        let stop = start + frames;
        let mute = flag(spec, "muteEvents")?;
        if stop > 7200 {
            return Err("single clip exceeds 7200 frames".into());
        }
        through = through.max((origin + period * frames as f64).ceil() as u32);
        body.push(json!({"id":id,"range":[start,stop],"startTick":origin,
            "speed":1,"muteEvents":mute,"tracks":tracks}));
        clock.push(json!({"shot":id,"range":[start,stop],"firstCenter":first,
            "lastCenter":first+period*(frames-1)as f64,"delta":period}));
        start = stop;
    }
    let sequence = json!({"version":1,"title":title,"sensorMm":36,"aspect":[width,height],
        "fps":[fps,1],"shutter":shutter,"shots":body});
    let film = json!({"sequence":sequence,"preset":preset,"width":width,
        "height":height,"temporal":temporal,"spatial":spatial,"warmup":warmup,
        "rays":rays,"shadows":shadows,"outputs":["png"],"passes":[]});
    let delta = (0..temporal)
        .map(|i| ((i as f64 + 0.5) / temporal as f64 - 0.5) * period * shutter / 360.)
        .collect::<Vec<_>>();
    products.push(json_file("film", &film));
    Ok(
        json!({"format":"vfx.clip/1","source":source,"cameraDependent":true,
        "frameCount":start,"durationSeconds":start as f64/fps as f64,"tickRate":60,
        "minimumTakeTicks":through,"shutterOffsetsTicks":delta,"intervals":clock,
        "filmPlan":film,"filmPlanSha256":digest(&film),
        "requires":["build","revision","recording","requestKey"],"status":"planned"}),
    )
}
