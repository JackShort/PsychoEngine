//! Query the exact fixed-tick selector without modifying a scene or a run.
//! Timing uses a native monotonic clock isolated to the inspection request.
use super::*;
use std::hint::black_box;
use std::time::Instant;
use world::visual::{LocomotionRequest, Motion, MotionIndex, SearchMode};

pub(super) fn tracks(asset: &Asset) -> Result<Motion> {
    let value = asset
        .settings
        .get("motion")
        .context("model needs prepared motion tracks")?;
    Ok(serde_json::from_value(value.clone())?)
}

pub(super) fn search(asset: &Asset, revision: &str, a: &Value) -> Result<Value> {
    let motion = tracks(asset)?;
    let index = MotionIndex::new(&motion).map_err(anyhow::Error::msg)?;
    let mut request: LocomotionRequest =
        serde_json::from_value(a.get("query").cloned().unwrap_or_else(|| json!({})))?;
    ensure!(
        request.mode != SearchMode::Manual,
        "use models.pose for manual placement"
    );
    let clip = a.opt("clip");
    ensure!(
        clip.is_none_or(|name| motion.get(name).is_some_and(|c| c.locomotion.is_some())),
        "current clip is not indexed"
    );
    let seconds = a["seconds"].as_f64().unwrap_or(0.) as f32;
    let rate = a["rate"].as_f64().unwrap_or(1.) as f32;
    let n = a.int("iterations", 1)?;
    ensure!((1..=256).contains(&n), "use 1..256 timing iterations");
    let mut result = json!({"revision":revision,"digest":asset.digest,"asset":a["id"],
        "database":index.statistics(),"iterations":n,"timeUnit":"microseconds per query",
        "timingScope":"native search and boundary metrics, warm index, no I/O or pose solving"});
    result["database"]["trackBytes"] = json!(
        motion
            .values()
            .filter_map(|c| c.locomotion.as_ref())
            .map(|t| serde_json::to_vec(t).map(|v| v.len()))
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .sum::<usize>()
    );
    for (name, mode) in [("graph", SearchMode::Graph), ("match", SearchMode::Match)] {
        request.mode = mode;
        let run = || {
            index
                .select(&request, clip, seconds, rate)
                .map_err(anyhow::Error::msg)
        };
        let chosen = run()?;
        let start = Instant::now();
        for _ in 0..n {
            black_box(run()?);
        }
        let elapsed = start.elapsed().as_secs_f64() * 1e6 / f64::from(n);
        result[name] = json!(chosen);
        result[name]["micros"] = json!(elapsed);
    }
    Ok(result)
}

pub(super) fn page(asset: &Asset, a: &Value, bind: &str) -> Result<Value> {
    let motion = tracks(asset)?;
    let _ = MotionIndex::new(&motion).map_err(anyhow::Error::msg)?;
    let clip = a.opt("clip");
    let mut lookup = vec![];
    for (name, c) in &motion {
        if clip.is_some_and(|s| s != name) {
            continue;
        }
        let Some(t) = &c.locomotion else { continue };
        for i in 0..t.samples.len() {
            lookup.push((name, c.seconds, t, i))
        }
    }
    ensure!(!lookup.is_empty(), "no sampled frames for this clip");
    inspect::indexed(lookup.len(), bind, a, |i| {
        let (name, seconds, t, k) = lookup[i];
        let row = &t.samples[k];
        let nodes = std::iter::once(&t.rig.pelvis)
            .chain(t.rig.feet.iter().map(|f| &f.node))
            .chain(t.rig.features.iter());
        let points = nodes
            .zip(&row.pose)
            .map(|(name, p)| (name.clone(), json!(p.map(|x| x as f32 * 0.001))))
            .collect::<BTreeMap<_, _>>();
        let contacts = t
            .rig
            .feet
            .iter()
            .enumerate()
            .filter_map(|(j, f)| (row.contacts & (1 << j) != 0).then_some(&f.node))
            .collect::<Vec<_>>();
        json!({"clip":name,"frame":k,"kind":t.kind,"looping":t.looping,"seconds":seconds*k as f32/(t.samples.len()-1)as f32,
            "path":row.path.map(|x|x as f32*0.001),"points":points,"contacts":contacts})
    })
}
