//! Re-evaluate the same commands sent to the offline renderer. Planning
//! diagnostics report dependency changes, not claims of file availability.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

struct Source {
    id: String,
    plan: Plan,
    world: Project,
    take: Take,
    dir: PathBuf,
}
impl Source {
    fn load(db: &Db, id: &str) -> Result<Self> {
        let plan = plan::read(db, id)?;
        let dir = plan::folder(db, id)?;
        let (app, world, code, seal) = plan::app(db, &plan.build)?;
        ensure!(
            seal == plan.seal && version() == plan.engine,
            "restore the sealed build and native scheduler to audit this plan"
        );
        let take = render::pinned_take(db, &app, &plan, &world, &code)?;
        Ok(Self {
            id: id.into(),
            plan,
            world,
            take,
            dir,
        })
    }
    fn director(&self) -> Director<'_> {
        let s = &self.plan.settings;
        Director {
            p: &self.world,
            seq: &self.plan.sequence,
            take: &self.take,
            width: s.width,
            height: s.height,
        }
    }
    fn has(&self, frame: u32) -> bool {
        self.plan.settings.frames.binary_search(&frame).is_ok()
    }
}
pub(super) fn schedule(db: &Db, a: &Value) -> Result<Value> {
    let src = Source::load(db, a.text("plan")?)?;
    let frame = a.int("frame", 0)?;
    ensure!(src.has(frame), "frame is outside the pinned selection");
    let name = a.opt("channel").unwrap_or("beauty");
    let settings = &src.plan.settings;
    ensure!(
        settings.planes().any(|plane| plane == name),
        "channel not requested by this plan"
    );
    let offset = a.int("offset", 0)? as usize;
    let limit = a.int("limit", 32)? as usize;
    ensure!((1..=64).contains(&limit), "choose 1–64 samples per page");
    let d = src.director();
    let cmd = d.plane(frame, name, settings)?;
    let digest = world::fingerprint(&cmd);
    let receipt = records::saved(&src.dir, &src.id, frame);
    let prior = &receipt["schedule"][name];
    let data = cmd["samples"].as_array().context("no camera samples")?;
    ensure!(offset < data.len(), "offset outside sample schedule");
    let mut rows = Vec::new();
    let mut bytes = 0;
    for (i, sample) in data.iter().enumerate().skip(offset).take(limit) {
        let mut item = sample.clone();
        item["index"] = json!(i);
        item["state"] = json!(src.take.hashes[item.int("tick", 0)? as usize]);
        let size = serde_json::to_vec(&item)?.len();
        if !rows.is_empty() && bytes + size > 180 * 1024 {
            break;
        }
        bytes += size;
        rows.push(item);
    }
    let next = offset + rows.len();
    let mut camera = d.describe(frame)?;
    if settings.review.has("depthOfField") {
        camera["apertureSampling"] = depth_of_field::sampling(settings, clock::pass(name)?.1);
    }
    let weights: f64 = data.iter().filter_map(|v| v["weight"].as_f64()).sum();
    let [p, q] = src.plan.sequence.fps;
    let mut report=json!({"plan":src.id,"build":src.plan.build,"take":src.plan.recording.integrity,"frame":frame,"channel":name,
        "sha256":pack::sha(&serde_json::to_vec(&cmd)?),"schedule":digest,"receiptSchedule":prior,
        "samplingSeed":settings.sampling_seed,"sampling":sampling::source(settings.sampling_seed),
        "integrated":clock::pass(name)?.1,
        "matchesReceipt":prior.as_str().map(|s|s==digest),"center":camera,"warmup":cmd["warmup"],
        "weightSum":weights,"previous":cmd["previous"],"seconds":[frame as f64*q as f64/p as f64,(frame+1)as f64*q as f64/p as f64],
        "total":data.len(),"offset":offset,"next":(next<data.len()).then_some(next),"rows":rows});
    if let Some(policy)=&settings.plugin_history {
        report["pluginHistory"]=json!(policy);
        if let Some(usage)=receipt["reports"][name].get("pluginHistory"){
            report["historyUsage"]=usage.clone();
        }
    }
    Ok(report)
}

#[derive(Default)]
struct Changes {
    frames: Vec<u32>,
    intervals: Vec<[u32; 2]>,
}
impl Changes {
    fn add(&mut self, frame: u32) {
        self.frames.push(frame);
        match self.intervals.last_mut() {
            Some(r) if r[1] == frame => r[1] += 1,
            _ => self.intervals.push([frame, frame + 1]),
        }
    }
    fn summary(&self) -> Value {
        json!({"count":self.frames.len(),"ranges":self.intervals})
    }
}
fn image_runner(p: &Plan) -> String {
    let renderer = &p.renderer;
    let hashes = &renderer["sha256"];
    let base = world::fingerprint(&(
        &p.engine,
        &p.seal,
        &p.state_hash,
        &p.recording.integrity,
        &renderer["profile"],
        &hashes["player_bg.wasm"],
        &hashes["player.js"],
        &hashes["tests/runtime/harness.mjs"],
        &hashes["tests/runtime/cinema-worker.mjs"],
        &hashes["tests/runtime/cinema-runtime.mjs"],
    ));
    match hashes.get("web/levels.mjs") {
        Some(stream) => world::fingerprint(&(&base, stream)),
        None => base,
    }
}
fn mix_runner(src: &Source) -> Result<String> {
    let p = &src.plan;
    let hashes = &p.renderer["sha256"];
    Ok(world::fingerprint(&(
        &p.engine,
        &p.seal,
        &hashes["tests/runtime/cinema-mix.mjs"],
        &hashes["web/audio.mjs"],
        &hashes["web/audio-graphs.mjs"],
        &hashes["player.js"],
        &hashes["player_bg.wasm"],
        src.director().audio(&p.settings)?,
    )))
}
fn channels(p: &Plan) -> Vec<&str> {
    let s = &p.settings;
    let mut names = Vec::new();
    if s.has("png") {
        names.push("png")
    }
    if s.has("exr") {
        names.push("beauty")
    }
    names.extend(s.passes.iter().map(String::as_str));
    if s.review.has("visibility") {
        names.push("masks")
    }
    names
}
fn family(name: &str) -> &'static str {
    match name {
        "motion" => "motion",
        "masks" => "masks",
        "depth" | "albedo" | "objectId" | "materialId" | "normal" => "albedo",
        _ => "beauty",
    }
}
fn frame_key(src: &Source, frame: u32, kind: &str) -> Result<String> {
    let p = &src.plan;
    let d = src.director();
    let s = &p.settings;
    if kind == "masks" {
        let mut views = Vec::new();
        for (shot, _) in p.sequence.views(frame) {
            let c = d.camera(shot, frame as f64)?;
            let tags = s
                .review
                .ids(shot)
                .iter()
                .map(|id| src.take.levels.scene(c.tick).shapes.get(id).map(|shape| shape.tags.clone()))
                .collect::<Vec<_>>();
            views.push((c.central(), tags));
        }
        Ok(world::fingerprint(&views))
    } else {
        let operation = d.plane(frame, kind, s)?;
        // Different pass names in the same family share the exact sampling
        // command. An OpenEXR header also records camera parameters.
        let mut metadata = Vec::new();
        for (shot, weight) in p.sequence.views(frame) {
            let c = d.camera(shot, frame as f64)?;
            metadata.push((c.focus, c.aperture, c.shutter, c.exposure, weight));
        }
        Ok(world::fingerprint(&(operation, metadata, p.sequence.fps)))
    }
}
pub(super) fn diff(db: &Db, session: &Session, a: &Value) -> Result<Value> {
    let source = Source::load(db, a.text("left")?)?;
    let target = Source::load(db, a.text("right")?)?;
    let p = &source.plan;
    let q = &target.plan;
    let old = &p.settings;
    let new = &q.settings;
    let requested = ["frame", "frames", "range", "stride", "shot"]
        .iter()
        .any(|key| a.get(key).is_some());
    let frames: Vec<u32> = if requested {
        let selected = plan::select(&q.sequence, a, true)?.1;
        selected
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    } else {
        new.frames.clone()
    };
    ensure!(
        frames.iter().all(|&i| target.has(i)),
        "select frames from the target plan"
    );
    ensure!(
        frames.len() <= 1024
            && frames.len() * (old.temporal * old.spatial + new.temporal * new.spatial) as usize
                <= 131072,
        "compare smaller frame ranges, up to 1,024 frames and 131,072 combined spatial and temporal samples"
    );
    let names = channels(q);
    let previous = channels(p);
    let mut global = Vec::new();
    if p.seal != q.seal {
        global.push("build")
    }
    if p.recording.integrity != q.recording.integrity || p.state_hash != q.state_hash {
        global.push("take")
    }
    if global.is_empty() && image_runner(p) != image_runner(q) {
        global.push("renderer")
    }
    if (old.width, old.height) != (new.width, new.height) {
        global.push("extent")
    }
    if old.preview != new.preview {
        global.push("mode")
    }
    if old.plugin_history != new.plugin_history {
        global.push("pluginHistory")
    }
    let lighting = (old.rays, old.shadows) != (new.rays, new.shadows);
    let mut changed = Changes::default();
    let mut affected: BTreeMap<&str, Changes> =
        names.iter().map(|&n| (n, Changes::default())).collect();
    for &frame in &frames {
        store::check_active(&db.sql, session)?;
        let mut cache = BTreeMap::new();
        let mut dirty = false;
        for &name in &names {
            let kind = family(name);
            let replace = if !global.is_empty()
                || !source.has(frame)
                || !previous.contains(&name)
                || kind == "beauty" && lighting
            {
                true
            } else if let Some(different) = cache.get(kind) {
                *different
            } else {
                let different =
                    frame_key(&source, frame, kind)? != frame_key(&target, frame, kind)?;
                cache.insert(kind, different);
                different
            };
            if replace {
                affected.get_mut(name).unwrap().add(frame);
                dirty = true;
            }
        }
        if dirty {
            changed.add(frame);
        }
    }
    let sound = new.has("wav") && (!old.has("wav") || mix_runner(&source)? != mix_runner(&target)?);
    let stems = new
        .stems
        .iter()
        .filter(|name| sound || !old.stems.contains(name))
        .collect::<Vec<_>>();
    let audio_ledger = new.has("wav")
        && (sound
            || new.stems != old.stems
            || world::fingerprint(&p.sequence.markers) != world::fingerprint(&q.sequence.markers));
    let movie = new.has("png") && new.frames.len() == (new.range[1] - new.range[0]) as usize;
    let full = frames == new.frames;
    let delivery = if !movie {
        None
    } else if sound
        || new.has("wav") != old.has("wav")
        || p.sequence.fps != q.sequence.fps
        || old.range != new.range
        || old.frames != new.frames
        || !affected["png"].frames.is_empty()
    {
        Some(true)
    } else {
        full.then_some(false)
    };
    let mut planes = json!({});
    for (name, change) in &affected {
        planes[*name] = change.summary();
    }
    let removed = previous
        .iter()
        .filter(|name| !names.contains(name))
        .collect::<Vec<_>>();
    Ok(
        json!({"left":source.id,"right":target.id,"coverage":if full{"complete"}else{"selected"},
        "checked":frames.len(),"frames":changed.summary(),"unaffected":frames.len()-changed.frames.len(),
        "channels":planes,"removedChannels":removed,"globalImageChanges":global,"lightingBudgetChanged":lighting,
        "mix":{"requested":new.has("wav"),"replace":sound,"replaceStems":stems,"replaceLedger":audio_ledger},
        "movieEligible":movie,"replaceMovie":delivery,"manifestChanged":source.id!=target.id,
        "scope":"Planned dependencies only. Validate existing media with film.verify. No files are copied."}),
    )
}

/// The ledger declares each level entry independently of per-tick state.
/// Visiting a room twice in a row (restart) must still match both ticks.
/// Keep a malformed or oversized saved entry out of the API response.
fn level_difference(ledger: &Value, expected: &[levels::Change]) -> Option<Value> {
    let saved = match ledger.get("levels") {
        None => &[][..],
        Some(Value::Array(list)) => list.as_slice(),
        Some(_) => return Some(json!({"visit":0,"reason":"invalid level entry list"})),
    };
    for i in 0..saved.len().max(expected.len()) {
        let recorded = saved.get(i);
        let headless = expected.get(i).map(|entry| json!(entry));
        if recorded != headless.as_ref() {
            let entry = recorded.and_then(|v| {
                let id = v.get("level")?.as_str()?;
                let tick = v.get("tick")?.as_u64()?;
                world::valid_id(id).then(|| json!({"level":id,"tick":tick}))
            });
            let reason = match (recorded, &headless, &entry) {
                (None, _, _) => "missing visit",
                (_, None, _) => "unexpected visit",
                (_, _, None) => "invalid visit",
                _ => "visit differs",
            };
            return Some(json!({"visit":i,"recorded":entry,"headless":headless,"reason":reason}));
        }
    }
    None
}

/// Independent headless replay of an offline plan. This path uses no camera
/// or render code. It also works on an interrupted render after states.json
/// has been written and before a final media manifest exists.
pub(super) fn replay(db: &Db, s: &Session, args: &Value) -> Result<Value> {
    let id = args.text("plan")?;
    let p = plan::read(db, id)?;
    let r = &p.recording;
    let total = r.ticks as usize + 1;
    let offset = args.int("offset", 0)? as usize;
    let limit = args.int("limit", 8)? as usize;
    ensure!(
        offset <= total && limit <= 256,
        "replay page outside the take or limit above 256"
    );
    let end = (offset + limit).min(total);
    let dir = plan::folder(db, id)?;
    let (_, project, code, seal) = plan::app(db, &p.build)?;
    ensure!(p.seal == seal, "the archived game build changed");
    let mut run = project::run(&project, &code, r.seed, r.seat)?;
    ensure!(
        run.simulation == r.simulation
            && r.version == world::ENGINE_API
            && r.ticks <= run.state.limit
            && r.epochs.is_empty(),
        "use the original game build and a compatible simulation for this take"
    );
    for cmd in &r.inputs {
        run.enqueue(cmd.clone()).map_err(anyhow::Error::msg)?;
    }
    let file = project::local(&dir, "states.json")?;
    let ledger: Option<Value> = if file.is_file() {
        ensure!(
            // 36,001 digests and up to one 96-byte level ID per tick.
            fs::metadata(&file)?.len() <= 8 * 1024 * 1024,
            "unexpectedly large replay ledger"
        );
        Some(project::json_file(&file)?)
    } else {
        None
    };
    let saved = ledger.as_ref().and_then(|data| data["digests"].as_array());
    let mut hashes = Vec::with_capacity(total);
    let mut rows = Vec::new();
    let mut first = None;
    let mut compared = 0;
    let mut differences = 0;
    let mut visits = Vec::new();
    for tick in 0..=r.ticks {
        if tick % 240 == 0 {
            store::check_active(&db.sql, s)?;
        }
        if tick > 0 {
            ensure!(
                run.advance(1).map_err(anyhow::Error::msg)? == tick,
                "world ended before tick {tick}"
            );
        }
        let digest = run.state.digest();
        let index = tick as usize;
        let recorded = saved.and_then(|v| v.get(index)).and_then(Value::as_str);
        let matches = recorded.map(|old| old == digest);
        compared += usize::from(recorded.is_some());
        if ledger.is_some() && matches != Some(true) {
            differences += 1;
            first.get_or_insert_with(|| json!({"tick":tick,"recorded":recorded,"headless":digest}));
        }
        let room = run.active_level();
        if let Some(active) = room
            && active.entered == tick
        {
            visits.push(levels::Change {
                level: active.id.clone(),
                tick,
            });
        }
        if (offset..end).contains(&index) {
            let mut row = json!({"tick":tick,"digest":digest,"recorded":recorded,"match":matches,"eventCount":run.events.len()});
            if let Some(active) = room {
                row["level"] = json!(&active.id);
                row["levelSince"] = json!(active.entered);
            }
            rows.push(row);
        }
        hashes.push(digest);
    }
    run.state.invariant().map_err(anyhow::Error::msg)?;
    let state_hash = world::fingerprint(&hashes);
    let events = world::fingerprint(&run.events);
    let matches_plan =
        state_hash == p.state_hash && events == p.event_hash && run.recording() == *r;
    let first_level = ledger
        .as_ref()
        .and_then(|data| level_difference(data, &visits));
    let matches_levels = ledger.as_ref().map(|_| first_level.is_none());
    let matches_ledger = ledger.as_ref().map(|data| {
        data["tickRate"] == world::HZ
            && data["events"] == events
            && matches_levels == Some(true)
            && saved.is_some_and(|v| v.len() == total)
            && differences == 0
    });
    let valid = matches_plan && matches_ledger == Some(true);
    Ok(
        json!({"plan":id,"build":p.build,"take":r.integrity,"simulation":r.simulation,
        "tickRate":world::HZ,"ticks":r.ticks,"states":total,"compared":compared,"differences":differences,
        "stateHash":state_hash,"finalState":run.state.digest(),"events":events,"eventCount":run.events.len(),
        "matchesPlan":matches_plan,"matchesLedger":matches_ledger,"firstMismatch":first,
        "levelVisits":visits.len(),"matchesLevels":matches_levels,"firstLevelMismatch":first_level,
        "valid":valid,"mediaChecked":false,"source":"headless replay of the sealed game and recorded inputs",
        "rows":rows,"offset":offset,"next":(limit>0&&end<total).then_some(end)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_level_visits_including_a_same_room_restart() {
        let visit = |tick, level: &str| levels::Change {
            tick,
            level: level.into(),
        };
        let expected = [visit(0, "forest"), visit(4, "cave"), visit(8, "cave")];
        let full = json!({"levels":expected});
        assert!(level_difference(&full, &expected).is_none());
        assert!(level_difference(&json!({}), &[]).is_none());
        let mismatch = |ledger: &Value| level_difference(ledger, &expected).unwrap();
        assert_eq!(mismatch(&json!({}))["visit"], 0);
        assert_eq!(mismatch(&json!({"levels":true}))["visit"], 0);
        let mut wrong = full.clone();
        wrong["levels"][1]["level"] = json!("forest");
        assert_eq!(mismatch(&wrong)["visit"], 1);
        let mut lost = full.clone();
        lost["levels"].as_array_mut().unwrap().pop();
        assert_eq!(mismatch(&lost)["reason"], "missing visit");
        assert_eq!(mismatch(&lost)["headless"]["tick"], 8);
        let mut extra = full.clone();
        extra["levels"]
            .as_array_mut()
            .unwrap()
            .push(json!(visit(9, "clearing")));
        assert_eq!(mismatch(&extra)["reason"], "unexpected visit");
        let mut swapped = full;
        swapped["levels"].as_array_mut().unwrap().swap(1, 2);
        assert_eq!(mismatch(&swapped)["visit"], 1);
        assert_eq!(mismatch(&swapped)["recorded"]["tick"], 8);
    }
}
