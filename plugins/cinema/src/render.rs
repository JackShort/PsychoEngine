use super::*;
use records::{json_file, put};
use std::time::Instant;

fn metric(data: &[[f32; 4]]) -> Value {
    let mut peak = 0f32;
    let mut luma = 0.;
    let mut high = 0;
    for [r, g, b, _] in data {
        let v = r.max(*g).max(*b);
        peak = peak.max(v);
        high += usize::from(v > 1.);
        luma += 0.2126 * (*r as f64) + 0.7152 * (*g as f64) + 0.0722 * (*b as f64);
    }
    json!({"peak":peak,"mean":luma/data.len()as f64,"aboveOne":high})
}
/// Reproduce the precise input and media checks in a preflight without
/// constructing a second set of settings or writing any master files.
pub(super) fn pinned_take(db:&Db, app:&Path, plan: &Plan, p: &Project, code: &[u8]) -> Result<Take> {
    let s = &plan.settings;
    plan.sequence.validate(p)?;
    let seq = &plan.sequence;
    let mut input = serde_json::to_value(&s.review)?;
    input["recording"] = json!(plan.recording);
    let meta = project::local(app, &format!("app-{}/scenery.json", plan.build))?;
    let authored = if acting::needed(seq) {
        Some(store::read(&db.sql, &plan.build_revision)?)
    } else { None };
    let models = authored.as_ref().map(|authored| acting::Source {meta:&meta, authored});
    let take = Take::record(p, code, seq, p, &input, models, Some(&plan::takes(db)?))?;
    ensure!(
        world::fingerprint(&take.hashes) == plan.state_hash && take.event_hash == plan.event_hash,
        "state or event ledger changed"
    );
    Ok(take)
}
/// The workers that draw a film, each started when it is first needed: the
/// native player for the frames of a path-traced film, the browser for all the
/// rest.
pub(super) struct Crew<'a> {
    db: &'a Db,
    app: &'a Path,
    runners: plan::Runners,
    plan: &'a Plan,
    take: &'a Take,
    /// A browser that nobody has asked for anything yet.
    opened: Option<worker::Worker>,
    browser: Option<worker::Worker>,
    tracer: Option<worker::Worker>,
    /// What the worker that draws the frames said about itself.
    pub device: Value,
    /// The browser that made the sound, masks or interface of a traced film.
    pub helper: Value,
}
impl<'a> Crew<'a> {
    /// `opened` is a browser that loads the build already.
    pub fn new(
        db: &'a Db,
        app: &'a Path,
        runners: plan::Runners,
        plan: &'a Plan,
        take: &'a Take,
        opened: Option<worker::Worker>,
    ) -> Self {
        Self { db, app, runners, plan, take, opened, browser: None, tracer: None, device: Value::Null, helper: Value::Null }
    }
    pub fn browser(&mut self, check: &mut impl FnMut() -> Result<()>) -> Result<&mut worker::Worker> {
        if self.browser.is_none() {
            let mut worker = match self.opened.take() {
                Some(worker) => worker,
                None => worker::Worker::new(self.db, self.app, &worker::Host::Browser(self.runners.client.clone()), self.plan)?,
            };
            let about = attest(&mut worker, self.plan, self.take, check)?;
            *if self.runners.tracer.is_some() { &mut self.helper } else { &mut self.device } = about;
            self.browser = Some(worker);
        }
        self.browser.as_mut().context("no film worker")
    }
    /// The worker for beauty and the passes that go with it.
    pub fn painter(&mut self, check: &mut impl FnMut() -> Result<()>) -> Result<&mut worker::Worker> {
        let Some(player) = &self.runners.tracer else { return self.browser(check) };
        if self.tracer.is_none() {
            let mut worker = worker::Worker::new(self.db, self.app, &worker::Host::Player(player.clone()), self.plan)?;
            self.device = attest(&mut worker, self.plan, self.take, check)?;
            self.tracer = Some(worker);
        }
        self.tracer.as_mut().context("no film worker")
    }
    fn profile(&self) -> Value {
        let all = || self.browser.iter().chain(&self.tracer);
        let mut out = json!({"readbackBytes":all().map(|w| w.readback_bytes).sum::<u64>(),
            "browserBatches":self.browser.as_ref().map_or(0, |w| w.batches)});
        if let Some(tracer) = &self.tracer {
            out["playerRestarts"] = json!(tracer.restarts);
        }
        out
    }
}
fn attest(
    worker: &mut worker::Worker,
    plan: &Plan,
    take: &Take,
    check: &mut impl FnMut() -> Result<()>,
) -> Result<Value> {
    // Preserve exact command number tokens on the way to the worker. The
    // replay integrity covers the serialized input, including 1.0 versus 1.
    let input_text = plan
        .recording
        .inputs
        .iter()
        .map(serde_json::to_string)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let request=json!({"op":"start","recording":plan.recording,"inputText":input_text,"tickHashes":take.hashes,"levels":take.levels.changes(),
        "states":worker.lay_out(take)?});
    let device=worker.request(&request,check)?;
    ensure!(
        device["finalState"] == take.recording.digest,
        "the film worker did not reach the end of the take"
    );
    Ok(device)
}
pub(super) fn mix_identity(input: &Value, director: &Director, settings: &Settings) -> String {
    world::fingerprint(&(input, &director.seq.markers, settings.sound()))
}
fn mix(
    crew: &mut Crew,
    dir: &Path,
    id: &str,
    director: &Director,
    settings: &Settings,
    files: &mut Value,
    check: &mut impl FnMut() -> Result<()>,
) -> Result<(Value, bool)> {
    if !settings.has("wav") {
        return Ok((Value::Null, false));
    }
    let mut input = director.audio(settings)?;
    let identity = mix_identity(&input, director, settings);
    if let Ok(saved) = audio::committed(dir, id, settings, Some(&identity)) {
        for (name, data) in saved["files"].as_object().context("invalid PCM receipts")? {
            files[name] = data.clone();
        }
        files["audio.receipt.json"] = records::audit_file(dir, "audio.receipt.json")?;
        return Ok((saved["report"].clone(), true));
    }
    let mut audio_files = json!({});
    let mut mix = json!({});
    let worker = crew.browser(check)?;
    for name in settings.sound() {
        let stem = name
            .strip_prefix("stems/")
            .and_then(|v| v.strip_suffix(".wav"));
        input["stem"] = json!(stem);
        let mut report = worker.request(&input, check)?;
        ensure!(
            report["samples"] == input["samples"]
                && report["maxDriftSamples"].as_f64().is_some_and(|x| x <= 1.),
            "offline mix length or cue drift mismatch"
        );
        let n = report["samples"].as_u64().context("missing mix length")?;
        let samples = worker.read::<2>(n as usize)?;
        let bytes = media::wav(&samples)?;
        media::validate_wav(&bytes, n)?;
        // Meter the delivered samples. OfflineAudioContext can produce
        // implementation-dependent sub-LSB differences in the float graph.
        let mut peak = 0u32;
        let mut squares = 0u64;
        for v in bytes[44..].chunks_exact(2) {
            let value = u32::from(i16::from_le_bytes([v[0], v[1]]).unsigned_abs());
            peak = peak.max(value);
            squares += u64::from(value) * u64::from(value);
        }
        report["meter"] = json!("PCM16 stereo");
        report["peak"] = json!(peak as f64 / 32768.);
        report["rms"] = json!((squares as f64 / (n * 2) as f64).sqrt() / 32768.);
        audio_files[&name] = put(dir, &name, &bytes)?;
        mix[stem.unwrap_or("master")] = report;
    }
    let mut cues = json!({"mix":mix,"events":input["events"],"footfalls":input["footfalls"],"listenerHash":world::fingerprint(&input["listeners"]),
        "markers":director.seq.markers,"origin":input["offset"],"samples":input["samples"]});
    if let Some(report) = input.get("occlusion") {
        cues["occlusion"] = report.clone();
    }
    audio_files["mix.json"] = json_file(dir, "mix.json", &cues)?;
    let seal = world::fingerprint(&(id, &identity, &audio_files, &mix));
    for (name, item) in audio_files.as_object().unwrap() {
        files[name] = item.clone();
    }
    files["audio.receipt.json"] = json_file(
        dir,
        "audio.receipt.json",
        &json!({
            "plan":id,"input":identity,"files":audio_files,"report":mix,"seal":seal
        }),
    )?;
    Ok((mix, false))
}
pub(super) fn execute(
    db: &Db,
    id: &str,
    plan: &Plan,
    mut progress: impl FnMut(u32, u32) -> Result<()>,
) -> Result<Value> {
    execute_detailed(db, id, plan, |value| {
        progress(value.int("completed", 0)?, value.int("total", 0)?)
    })
}
pub(super) fn execute_detailed(
    db: &Db,
    id: &str,
    plan: &Plan,
    push: impl FnMut(&Value) -> Result<()>,
) -> Result<Value> {
    let start = Instant::now();
    let s = &plan.settings;
    let total = u32::try_from(s.frames.len())?;
    let mut progress = progress::Tracker::new(id, s, push);
    progress.pulse()?;
    let dir = plan::folder(db, id)?;
    let (app, p, code, seal) = plan::app(db, &plan.build)?;
    ensure!(
        seal == plan.seal && version() == plan.engine,
        "build or cinema implementation changed, make a fresh plan"
    );
    let runners = plan::runners(&app, &plan.build, s.path_trace.is_some())?;
    ensure!(
        runners.renderer == plan.renderer,
        "renderer or mixer changed, make a fresh plan"
    );
    // The browser opens and loads the build while the take is replayed here.
    let opened = match &runners.tracer {
        Some(_) => None,
        None => Some(worker::Worker::new(db, &app, &worker::Host::Browser(runners.client.clone()), plan)?),
    };
    let take = pinned_take(db, &app, plan, &p, &code)?;
    let seq = &plan.sequence;
    let director = Director {
        p: &p,
        seq,
        take: &take,
        width: s.width,
        height: s.height,
    };
    let meta = project::local(&app, &format!("app-{}/scenery.json", plan.build))?;
    let inspector = inspection::Inspector::new(&director, &s.review, Some(&meta))?;
    let mut files = json!({});
    let mut receipts = json!({});
    progress.stage("start")?;
    let mut crew = Crew::new(db, &app, runners, plan, &take, opened);
    crew.painter(&mut || progress.pulse())?;
    let ids = records::ids(&p, &app, &plan.build, &take)?;
    files["ids.json"] = json_file(&dir, "ids.json", &ids)?;
    files["states.json"] = json_file(
        &dir,
        "states.json",
        &{
            let mut states=json!({"tickRate":world::HZ,"digests":take.hashes,"events":take.event_hash});
            if !take.levels.changes().is_empty() { states["levels"] = json!(take.levels.changes()); }
            states
        },
    )?;
    let credits = project::local(&app, &format!("app-{}/credits.txt", plan.build))?;
    if credits.exists() {
        files["credits.txt"] = put(&dir, "credits.txt", &fs::read(credits)?)?;
    }
    // Fail a missing cue before a long image run.
    progress.stage("mix")?;
    let (audio, reused_audio) = mix(&mut crew, &dir, id, &director, s, &mut files, &mut || {
        progress.pulse()
    })?;
    let mut reused = 0;
    let mut rendered = 0;
    let mut recovered_frames = 0;
    let mut not_traced = Vec::new();
    let mut peak_wasm = 0u64;
    let mut peak_gpu = 0u64;
    for (index, &frame) in s.frames.iter().enumerate() {
        let frame_start = Instant::now();
        progress.enter(frame);
        let mut work = progress::Frame::open(&dir, id, frame);
        let mut sample = inspector.sample(&director, frame)?;
        sampling::stamp(plan, frame, &mut sample)?;
        if s.review.has("depthOfField") {
            sample["apertureSampling"] = depth_of_field::sampling(s, true);
        }
        let mut dirty = work.staged;
        let mut recovered = false;
        let matte_paths = s.review.masks(seq, frame);
        if !matte_paths.is_empty() {
            if matte_paths
                .iter()
                .all(|name| records::check(&dir, name, &work.row["files"][name]).is_ok())
            {
                sample = work.row["sample"].clone();
            } else {
                progress.stage("masks")?;
                inspection::visibility(
                    crew.browser(&mut || progress.pulse())?,
                    &dir,
                    &director,
                    frame,
                    &mut sample,
                    &mut work.row["files"],
                    &ids,
                    &mut || progress.pulse(),
                )?;
                work.save(&dir, id, frame, "masks", &sample)?;
                dirty = true;
            }
        }
        for (pass_index, name) in s.planes().enumerate() {
            let images = s.images(frame, name);
            let cmd = director.plane(frame, name, s)?;
            let digest = world::fingerprint(&cmd);
            let matching = work.row["schedule"][name] == digest;
            if matching {
                progress.inspect(pass_index, name)?;
            }
            if matching
                && images
                    .iter()
                    .all(|image| records::check(&dir, image, &work.row["files"][image]).is_ok())
            {
                let staged = work.staged_pass(name);
                recovered |= staged;
                progress.finished(true, staged);
                continue;
            }
            progress.draw(
                pass_index,
                name,
                cmd["samples"].as_array().map_or(0, Vec::len),
            )?;
            let worker = if name == "interface" {
                crew.browser(&mut || progress.pulse())
            } else {
                crew.painter(&mut || progress.pulse())
            }?;
            let traced = worker.traced.clone();
            let &(shot, _) = seq.views(frame).iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .context("uncovered frame")?;
            let mut report = worker
                .draw(&director, shot, frame, &cmd, &mut || {
                    progress.traced(traced.get());
                    progress.pulse()
                })
                .with_context(|| format!("frame {frame:06}, pass {name}"))?;
            ensure!(
                report["samples"].as_u64() == cmd["samples"].as_array().map(|v| v.len() as u64),
                "incomplete sample set"
            );
            progress.stage("write")?;
            let count = (s.width * s.height) as usize;
            let mut pixels = vec![];
            if name == "interface" {
                let bytes = engine::interface_layer::png(s.width, s.height, worker.layer(count)?.into_iter())?;
                work.row["files"][&images[0]] = put(&dir, &images[0], &bytes)?;
            } else {
                pixels = worker.read::<4>(count)?;
            }
            if name == "motion" && cmd["previous"].is_null() {
                pixels.fill([0., 0., 0., 1.]);
            }
            if name == "beauty" {
                ensure!(
                    pixels.iter().all(|p| (p[3] - 1.).abs() < 0.001),
                    "lost shutter coverage"
                );
                report["linear"] = metric(&pixels);
            }
            for image in images.iter().filter(|_| name != "interface") {
                let bytes = if image.ends_with(".png") {
                    let look = media::Look::from_sample(&sample)?;
                    let layer = if cmd["interface"].is_null() {
                        None
                    } else {
                        Some(fs::read(project::local(&dir, &s.images(frame, "interface")[0])?)?)
                    };
                    let png = media::display(s.width, s.height, &pixels, look, layer.as_deref())?;
                    let img = engine::image::Image::decode(&png)?;
                    let clipped = img.pixels.iter().filter(|v| v[..3].contains(&255)).count();
                    report["clippedFraction"] = json!(clipped as f64 / pixels.len() as f64);
                    png
                } else {
                    media::exr_bytes(plan, name, frame, &pixels, &sample)?
                };
                progress.pulse()?;
                work.row["files"][image] = put(&dir, image, &bytes)?;
            }
            work.row["schedule"][name] = json!(digest);
            work.row["reports"][name] = report;
            progress.pulse()?;
            work.save(&dir, id, frame, name, &sample)?;
            progress.finished(false, false);
            dirty = true;
        }
        recovered_frames += u32::from(recovered);
        let report = &work.row["reports"]["beauty"];
        for gap in report["pathTrace"]["notTraced"].as_array().into_iter().flatten() {
            if !not_traced.contains(gap) {
                not_traced.push(gap.clone());
            }
        }
        peak_gpu = peak_gpu.max(report["gpuBytes"].as_u64().unwrap_or_default());
        peak_wasm = peak_wasm.max(report["wasmBytes"].as_u64().unwrap_or_default());
        let path = records::frame_path(frame);
        let receipt = if dirty {
            rendered += 1;
            work.row["sample"] = sample;
            work.row["timecode"] = json!(sheet::timecode(frame, seq.fps));
            work.row["seconds"] = json!(frame_start.elapsed().as_secs_f64());
            records::seal(&mut work.row, id, frame);
            progress.stage("commit")?;
            let receipt = json_file(&dir, &path, &work.row)?;
            work.complete(&dir, frame);
            receipt
        } else {
            reused += 1;
            records::audit_file(&dir, &path)?
        };
        receipts[frame.to_string()] = receipt;
        progress.committed(index + 1)?;
    }
    let mut profile = crew.profile();
    profile["peakGpuBytesEstimate"] = json!(peak_gpu);
    profile["peakWasmBytes"] = json!(peak_wasm);
    profile["seconds"] = json!(start.elapsed().as_secs_f64());
    let (device, helper) = (crew.device.take(), crew.helper.take());
    drop(crew);
    progress.finalize()?;
    let mut review = inspection::report(
        db,
        &plan.revision,
        seq,
        &s.review,
        s.range,
        &s.selection,
        |i| {
            let path = project::local(&dir, &records::frame_path(i))?;
            let mut info: Value = project::json_file(path)?;
            Ok(info["sample"].take())
        },
    )?;
    files["review.json"] = json_file(&dir, "review.json", &review)?;
    let mut artifact = None;
    let mut contact = None;
    let mut tiles = None;
    if s.has("png") {
        let (bytes, index) = sheet::contact(&dir, plan)?;
        files["contact.png"] = put(&dir, "contact.png", &bytes)?;
        files["contact.json"] = json_file(&dir, "contact.json", &index)?;
        let sheet = records::artifact(
            db,
            &plan.revision,
            "image/png",
            &bytes,
            json!({"plan":id,"kind":"film.contact","tiles":index.as_array().map(Vec::len)}),
        )?;
        artifact = Some(sheet);
        contact = Some(format!("{}/contact.png", plan::root(id)));
        tiles = Some(index);
    }
    let mut manifest = json!({"version":1,"plan":id,"build":plan.build,"buildSeal":plan.seal,"revision":plan.revision,"film":seq.title,
        "engine":plan.engine,"renderer":plan.renderer,"settings":s,"frames":total,"receipts":receipts,"files":files,"device":device,
        "samplingSeed":s.sampling_seed,"sampling":sampling::source(s.sampling_seed),
        "profile":profile,
        "fps":seq.fps,"take":plan.recording.integrity,"events":plan.event_hash,"stateHash":plan.state_hash,"ticks":plan.recording.ticks,
        "derivedFrom":"world.json + orders.psbc + sealed game media","counts":plan.counts,"audio":audio,"artifact":artifact,
        "measurements":review["artifact"],"mode":if s.preview{"preview"}else{"offline"},
        "channels":records::channels(s),"viewTransform":"scene-linear sRGB/D65, sharpen, bloom, exposure and per-view grade, sRGB transfer, grain",
        "graph":["validate","verify take","pin media","mix","warm GI","accumulate","resolve passes","verify"],
        "comparison":plan.renderer["comparison"],
        "tilePolicy":"full-frame optics, lighting and filters; tiled GPU readback only"});
    if !helper.is_null() {
        manifest["helperDevice"] = helper;
    }
    progress.stage("manifest")?;
    json_file(&dir, "manifest.json", &manifest)?;
    progress.stage("verify")?;
    let verified = records::verify_with_heartbeat(db, id, plan, || progress.pulse())?;
    ensure!(
        verified["valid"] == true,
        "film delivery verification failed: {}",
        verified["issues"]
    );
    let mut result = plan::summary(id, plan);
    result["complete"] = json!(true);
    result["verified"] = json!(verified["checked"]);
    result["bytes"] = verified["bytes"].clone();
    result["reusedFrames"] = json!(reused);
    result["renderedFrames"] = json!(rendered);
    result["recoveredFrames"] = json!(recovered_frames);
    progress.summarize(&mut result);
    result["audio"] = audio;
    result["reusedAudio"] = json!(reused_audio);
    if s.path_trace.is_some() {
        result["pathTrace"]["notTraced"] = json!(not_traced);
    }
    result["artifact"] = json!(artifact);
    result["contact"] = json!(contact);
    result["tiles"] = json!(tiles);
    result["measurements"] = review["artifact"].take();
    for k in [
        "coverage",
        "measures",
        "obstructed",
        "obstructedCount",
        "violations",
        "violationCount",
        "truncated",
        "rows",
    ] {
        if review.get(k).is_some() {
            result[k] = review[k].take();
        }
    }
    result["errors"] = json!([]);
    result["profile"] = profile;
    result["seconds"] = json!(start.elapsed().as_secs_f64());
    Ok(result)
}
