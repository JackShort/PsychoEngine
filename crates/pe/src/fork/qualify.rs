use super::*;

/// JSON callers may use numbers, CLI callers supply strings. Never silently
/// discard an explicit limit if its representation is unexpected.
pub(super) fn limit(args: &Value) -> Result<Option<f64>> {
    let Some(v) = args.get("maxRegression") else {
        return Ok(None);
    };
    let threshold = match v.as_str() {
        Some(s) => s.parse::<f64>()?,
        None => v.as_f64().context("expected a maxRegression percentage")?,
    };
    ensure!(
        threshold.is_finite() && threshold >= 0.,
        "maxRegression must be a nonnegative percentage"
    );
    Ok(Some(threshold))
}
/// What the time limit says about a candidate.
#[derive(Debug, PartialEq)]
pub(super) enum Time {
    Within,
    Over,
    /// The measurements cannot tell. That never qualifies a candidate.
    Undecided(String),
}
impl Time {
    /// For a receipt: `null` where nothing was decided.
    fn within(&self) -> Option<bool> {
        match self {
            Self::Within => Some(true),
            Self::Over => Some(false),
            Self::Undecided(_) => None,
        }
    }
}
/// Judge the change of the median GPU time, or of the frame interval where
/// there are no GPU times. Two trials of one revision run the same work. Where
/// they lie further apart than the limit, the difference between the revisions
/// says more about the graphics card, which may change its clock.
pub(super) fn judge(data: &Value, trials: &Value, limit: Option<f64>) -> Time {
    let Some(limit) = limit else { return Time::Within };
    let change = |key: &str| data["deltaPct"][key].as_f64();
    let (key, name, change) = match (change("gpuMedian"), change("intervalMedian")) {
        (Some(change), _) => ("gpu", "GPU time", change),
        (None, Some(change)) => ("times", "frame interval", change),
        (None, None) => return Time::Undecided("no time was measured".into()),
    };
    for (source, revision) in [("a", "reference"), ("b", "candidate")] {
        let runs = trials.as_array().into_iter().flatten().filter(|trial| trial["source"] == source);
        let medians: Vec<_> = runs.filter_map(|trial| median(&trial[key])).collect();
        let [first, second] = medians[..] else {
            return Time::Undecided(format!("the {name} of the {revision} needs two trials and has {}", medians.len()));
        };
        let apart = (first.max(second) / first.min(second) - 1.) * 100.;
        if apart > limit {
            return Time::Undecided(format!(
                "the two trials of the {revision} took {first:.2} and {second:.2} ms ({name}, median), which is {apart:.1}% apart and more than the limit of {limit}%; compare again when the graphics card keeps its clock, or without a limit"
            ));
        }
    }
    if change <= limit { Time::Within } else { Time::Over }
}
fn median(times: &Value) -> Option<f64> {
    let mut times: Vec<_> = times.as_array()?.iter().filter_map(Value::as_f64).filter(|t| *t > 0.).collect();
    times.sort_by(f64::total_cmp);
    times.get(times.len().checked_sub(1)? / 2).copied()
}

pub(super) fn artifacts(folder: &Path, trials: &Value) -> Result<()> {
    let images = trials["images"]
        .as_array()
        .context("comparison needs four images")?;
    ensure!(
        trials["order"] == "ABBA" && images.len() == 4,
        "expected two trials per revision"
    );
    ensure!(
        sha_file(&path(folder, "trials.json")?)? == trials["details"],
        "comparison timing data changed"
    );
    for (i, digest) in images.iter().enumerate() {
        ensure!(
            sha_file(&path(folder, &format!("frame-{i}.png"))?)? == *digest,
            "comparison image {i} changed"
        );
    }
    Ok(())
}
impl Workspace {
    pub(super) fn qualification(&self, id: &str) -> Result<Value> {
        let r = read(
            &self.dir,
            &format!("comparisons/{}/report.json", token(id)?),
        )?;
        ensure!(
            seal(&r)? == id && r["schema"] == SCHEMA && r["project"] == self.base.project,
            "comparison does not match this project"
        );
        artifacts(
            &path(&self.dir, &format!("comparisons/{id}"))?,
            &r["trials"],
        )?;
        Ok(r)
    }
    pub(super) fn compare(&self, args: &Value) -> Result<Value> {
        self.verify_base()?;
        let id = token(args.text("id")?)?;
        let active = self.pin_state()?;
        let a = token(
            args.opt("reference")
                .or_else(|| active.opt("active"))
                .unwrap_or(id),
        )?;
        let left = self.verify(a)?;
        let right = self.verify(id)?;
        let route = args
            .opt("route")
            .or_else(|| self.base.routes.first().map(|s| s.as_str()))
            .context("author at least one regression route for a fork comparison")?;
        ensure!(
            self.base.routes.iter().any(|r| r == route),
            "unknown comparison route"
        );
        let frames: u32 = match args.get("frames") {
            None => 96,
            Some(Value::String(text)) => text.parse()?,
            Some(n) => n.as_u64().context("expected a frame count")?.try_into()?,
        };
        let tolerance = limit(args)?;
        ensure!(
            (32..=1200).contains(&frames),
            "choose 32–1200 samples per trial"
        );
        let profile = args.opt("profile").unwrap_or("standard");
        ensure!(
            matches!(profile, "standard" | "compact"),
            "choose standard or compact"
        );
        let camera = match args.get("camera") {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s)?,
            Some(v) => v.clone(),
            None => Value::Null,
        };
        ensure!(
            camera.is_object() || camera.is_null(),
            "expected camera object"
        );
        let folder = path(
            &self.dir,
            &format!("comparisons/.stage-{}-{}", now(), std::process::id()),
        )?;
        fs::create_dir(&folder)?;
        let input = json!({"a":self.location(a)?,"b":self.location(id)?,"route":route,"profile":profile,"frames":frames,
            "routes":left["routes"],"camera":camera});
        save_json(folder.join("input.json"), &input)?;
        let harness = path(&pack::root(), "tools/forks/compare.mjs")?;
        let result = build::parsed(Command::new("node").arg(&harness).arg(&folder))?;
        let regression = left["routes"] == right["routes"];
        artifacts(&folder, &result)?;
        let time = judge(&result, &json_file(path(&folder, "trials.json")?)?, tolerance);
        let within = time.within();
        let undecided = match time {
            Time::Undecided(reason) => Some(reason),
            _ => None,
        };
        self.verify(a)?;
        self.verify(id)?;
        let eligible = regression && within == Some(true) && result["matched"] == true;
        let receipt = json!({"schema":SCHEMA,"project":self.base.project,"reference":a,"candidate":id,
            "route":route,"profile":profile,"trials":result,"harnessHash":sha_file(&harness)?,
            "nativeRegression":regression,"maxRegression":tolerance,"withinBudget":within,"undecided":undecided,"eligible":eligible});
        let proof = seal(&receipt)?;
        save_json(folder.join("report.json"), &receipt)?;
        let output = path(&self.dir, &format!("comparisons/{proof}"))?;
        if !output.exists() {
            fs::rename(&folder, &output)?;
        }
        Ok(
            json!({"proof":proof,"evidence":output,"reference":a,"candidate":id,"eligible":eligible,
            "matched":result["matched"],"deltaPct":result["deltaPct"],"nativeRegression":regression,"withinBudget":within,"undecided":undecided}),
        )
    }
}
