//! Read-only plan compatibility and recoverability checks. No render or
//! encoder is queued. A probe is explicit because it boots the real client.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    retained: usize,
    staged: usize,
    missing: usize,
    invalid: usize,
    bytes: u64,
}
fn ready(dir: &Path, row: &Value, files: &[String], hash: bool) -> Result<u64> {
    let mut bytes = 0;
    for name in files {
        let item = &row["files"][name];
        if hash {
            records::check(dir, name, item)?;
        } else {
            let meta = fs::metadata(project::local(dir, name)?)?;
            ensure!(
                item["path"] == name.as_str()
                    && meta.is_file()
                    && meta.len() > 0
                    && item["bytes"] == meta.len(),
                "invalid pass size"
            );
        }
        bytes += item["bytes"].as_u64().context("missing file extent")?;
    }
    Ok(bytes)
}

fn inventory(
    dir: &Path,
    id: &str,
    plan: &Plan,
    director: Option<&Director>,
    args: &Value,
) -> Result<Value> {
    let selected = plan::requested(plan, args)?;
    let offset = args.int("offset", 0)? as usize;
    let limit = args.int("limit", 16)? as usize;
    ensure!(
        limit <= 128 && offset <= selected.len(),
        "use up to 128 frames and an offset within the selection"
    );
    let end = (offset + limit).min(selected.len());
    let page = &selected[offset..end];
    let mut rows = BTreeMap::new();
    let hash = args.flag("verify");
    let frames = selected.iter().copied().collect::<BTreeSet<_>>();
    let settings = &plan.settings;
    let mut passes: BTreeMap<&str, Count> =
        settings.planes().map(|p| (p, Count::default())).collect();
    let mut mask_sets = Count::default();
    let mut candidate_bytes = 0;
    let mut committed = 0;
    let mut staged = 0;
    let mut first = None;
    let mut regenerate = 0;
    let mut recovered = 0;
    for &frame in &frames {
        let work = progress::Frame::open(dir, id, frame);
        let row = &work.row;
        let mut retained = vec![];
        let mut partial = vec![];
        let mut missing = vec![];
        let mut invalid = vec![];
        let mut bytes = 0;
        for (name, count) in &mut passes {
            let images = settings.images(frame, name);
            let exists = row["schedule"][name].is_string()
                && images.iter().all(|n| row["files"][n].is_object());
            if !exists {
                missing.push(*name);
                count.missing += 1;
                continue;
            }
            let schedule = match director {
                Some(d) if hash => {
                    row["schedule"][name] == world::fingerprint(&d.plane(frame, name, settings)?)
                }
                _ => true,
            };
            if schedule && let Ok(n) = ready(dir, row, &images, hash) {
                if work.staged_pass(name) {
                    count.staged += 1;
                    partial.push(*name)
                } else {
                    count.retained += 1;
                    retained.push(*name)
                }
                count.bytes += n;
                bytes += n;
            } else {
                invalid.push(*name);
                count.invalid += 1;
            }
        }
        let masks = settings.review.masks(&plan.sequence, frame);
        let matte = if masks.is_empty() {
            "disabled"
        } else if !masks.iter().all(|n| row["files"][n].is_object()) {
            mask_sets.missing += 1;
            "missing"
        } else if let Ok(n) = ready(dir, row, &masks, hash) {
            bytes += n;
            mask_sets.bytes += n;
            if work.staged_pass("masks") {
                mask_sets.staged += 1;
                "staged"
            } else {
                mask_sets.retained += 1;
                "retained"
            }
        } else {
            mask_sets.invalid += 1;
            "invalid"
        };
        candidate_bytes += bytes;
        regenerate += missing.len() + invalid.len();
        recovered += partial.len();
        let complete = !work.staged
            && row["seal"].is_string()
            && missing.is_empty()
            && invalid.is_empty()
            && !matches!(matte, "missing" | "invalid");
        if complete {
            committed += 1;
        } else {
            first.get_or_insert(frame);
        }
        if work.staged {
            staged += 1;
        }
        if page.contains(&frame) {
            rows.insert(frame,json!({"frame":frame,"committed":complete,"checkpoint":work.staged,
                "retained":retained,"staged":partial,"missing":missing,"invalid":invalid,"masks":matte,"bytes":bytes}));
        }
    }
    let page_rows = page.iter().map(|frame| &rows[frame]).collect::<Vec<_>>();
    Ok(json!({"check":if hash{"sha256"}else{"size"},
        "schedulesChecked":hash&&director.is_some(),"selectionCount":selected.len(),"frames":frames.len(),
        "committedFrames":committed,"checkpointFrames":staged,"stagedPasses":recovered,"firstIncompleteFrame":first,
        "totalPasses":passes.len()*frames.len(),"passesToRender":regenerate,"candidateBytes":candidate_bytes,
        "passes":passes,"maskSets":mask_sets,"offset":offset,"rows":page_rows,
        "next":(end<selected.len()&&limit>0).then_some(end)}))
}

fn runtime(current: &Value, pinned: &Value) -> Value {
    let a = &current["sha256"];
    let b = &pinned["sha256"];
    let keys = a
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .chain(b.as_object().into_iter().flat_map(|m| m.keys()))
        .collect::<BTreeSet<_>>();
    let changed = keys
        .into_iter()
        .filter(|file| a[file] != b[file])
        .map(|file| json!({"file":file,"pinned":b[file],"current":a[file]}))
        .collect::<Vec<_>>();
    json!({"matches":current==pinned,"source":current["source"],"pinnedSource":pinned["source"],
        "profile":current["profile"],"pinnedProfile":pinned["profile"],"changedFiles":changed})
}

pub(super) fn read(db: &Db, session: &Session, args: &Value) -> Result<Value> {
    use std::time::Instant;
    let id = args.text("plan")?;
    let plan = plan::read(db, id)?;
    let settings = &plan.settings;
    let dir = plan::folder(db, id)?;
    let probe = args.flag("probe");
    let mut blockers = Vec::<&str>::new();
    let mut probe_report = json!({"requested":probe,"state":if probe{"skipped"}else{"disabled"}});
    let current = version();
    if current != plan.engine {
        blockers.push("nativeVersion")
    }
    let mut dependencies = json!({"native":{"pinned":plan.engine,"current":current,"matches":current==plan.engine},
        "build":{"verified":false,"expected":plan.seal},"rightsChecked":false,"takeMatches":false,
        "runtime":runtime(&Value::Null,&plan.renderer)});
    let source = plan::app(db, &plan.build);
    let mut scored = None;
    let mut can_mix = None;
    let mut device = None;
    if let Ok((app, world, code, seal)) = &source {
        dependencies["build"]["actual"] = json!(seal);
        if seal == &plan.seal {
            dependencies["build"]["verified"] = json!(true);
        } else {
            blockers.push("buildSeal")
        }
        // Match plan creation. Cooked world.json intentionally omits source
        // metadata such as distribution records, so it cannot prove rights.
        dependencies["rightsRevision"] = json!(plan.build_revision);
        if let Ok(authored) = store::read(&db.sql, &plan.build_revision) {
            let rights = engine::assets::check_rights(&authored);
            dependencies["rightsChecked"] = json!(true);
            dependencies["rightsEligible"] = json!(rights.is_ok());
            if rights.is_err() {
                blockers.push("assetRights")
            }
        } else {
            blockers.push("rightsUnavailable")
        }
        let runner = plan::runners(app, &plan.build, plan.settings.path_trace.is_some());
        if let Ok(plan::Runners { renderer: data, .. }) = &runner {
            dependencies["runtime"] = runtime(data, &plan.renderer);
            if data != &plan.renderer {
                blockers.push("runtimeChanged")
            }
        } else {
            blockers.push("runtimeUnavailable")
        }
        if let Ok(take) = render::pinned_take(db, app, &plan, world, code) {
            dependencies["takeMatches"] = json!(true);
            dependencies["authoritativeStates"] = json!(take.hashes.len());
            if probe && blockers.is_empty() {
                let now = Instant::now();
                let run = || -> Result<Value> {
                    let mut check = || store::check_active(&db.sql, session);
                    let mut crew = render::Crew::new(db, app, runner?, &plan, &take, None);
                    crew.painter(&mut check)?;
                    Ok(crew.device)
                };
                match run() {
                    Ok(result) => {
                        device = Some(result);
                        probe_report["state"] = json!("attested");
                    }
                    Err(err) => {
                        probe_report["state"] = json!("failed");
                        probe_report["reason"] =
                            json!(err.to_string().chars().take(512).collect::<String>());
                        blockers.push("deviceProbe");
                    }
                }
                probe_report["seconds"] = json!(now.elapsed().as_secs_f64());
            }
            scored = Some(take);
        } else {
            blockers.push("simulationChanged")
        }
    } else {
        blockers.push("buildUnavailable")
    }
    let director = source
        .as_ref()
        .ok()
        .zip(scored.as_ref())
        .map(|((_, p, _, _), take)| Director {
            p,
            seq: &plan.sequence,
            take,
            width: settings.width,
            height: settings.height,
        });
    if let Some(d) = &director
        && settings.has("wav")
    {
        let input = d.audio(settings)?;
        can_mix = Some(render::mix_identity(&input, d, settings));
    }
    let audio = if !settings.has("wav") {
        json!({"required":false})
    } else {
        let receipt = audio::committed(&dir, id, settings, can_mix.as_deref()).ok();
        json!({"required":true,"matchedInputs":can_mix.as_ref().map(|_|receipt.is_some()),
            "filesVerified":receipt.is_some(),"stems":settings.stems,
            "origin":plan.sequence.sample(settings.range[0]),"samples":plan.sequence.sample(settings.range[1])-plan.sequence.sample(settings.range[0])})
    };
    let summary = inventory(&dir, id, &plan, director.as_ref(), args)?;
    let busy = super::busy(&db.sql, id)?;
    let at_capacity = jobs::queue_full(&db.sql, session)?;
    let recommendation = if settings.preview {
        "Preview only. Use film.preview for a new preview or film.plan for a master."
    } else if busy {
        "Already queued for this plan. Wait for the active job before rechecking interrupted work."
    } else if at_capacity {
        "Wait for a queue slot and run preflight again."
    } else if !blockers.is_empty() {
        "Restore matching inputs and worker dependencies before repair, or create a separate plan. Existing media remains available for film.verify."
    } else if summary["firstIncompleteFrame"].is_null()
        && (!settings.has("wav") || audio["filesVerified"] == true)
    {
        "Selected image receipts are present. Use film.verify to check the entire master and its manifest."
    } else {
        "Queue film.render for new work or film.resume to recheck and retain earlier passes."
    };
    store::check_active(&db.sql, session)?;
    Ok(
        json!({"plan":id,"build":plan.build,"revision":plan.revision,"preview":settings.preview,
        "compatible":blockers.is_empty(),"queueEligible":!settings.preview&&blockers.is_empty()&&!busy&&!at_capacity,
        "queue":{"planBusy":busy,"atCapacity":at_capacity},
        "blockers":blockers,"dependencies":dependencies,"probe":probe_report,"device":device,
        "audio":audio,"estimate":settings.estimate(&plan.sequence),"images":summary,
        "samplingSeed":settings.sampling_seed,"sampling":sampling::source(settings.sampling_seed),
        "hasManifest":project::local(&dir,"manifest.json")?.is_file(),"recommendation":recommendation}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comparison_catches_new_missing_and_replaced_components() {
        let earlier = json!({"source":"engine","sha256":{"audio":"a","player":"b","old":"x"}});
        let newer = json!({"source":"engine","sha256":{"audio":"a","player":"new","extra":"y"}});
        let result = runtime(&newer, &earlier);
        let rows = result["changedFiles"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|item| item["file"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["extra", "old", "player"]
        );
        assert!(rows[0]["pinned"].is_null());
        assert!(rows[1]["current"].is_null());
        assert_eq!(runtime(&earlier, &earlier)["matches"], true);
    }
}
