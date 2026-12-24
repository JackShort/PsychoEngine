//! Opt-in, measured conventional LOD planning for cooked rigid assets.
//! Probe settings are dry-run only. An explicit allocation is the adoption
//! boundary. Every published asset still goes through Inputs and publish().
use super::*;
use serde::Deserialize;
mod allocation;
mod geometry;
use geometry::Geometry;

pub(super) const MAX_BYTES: usize = 1024 * 1024 * 1024;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    coarse_triangles: usize,
    threshold: Option<u32>,
    lod_advice: Option<Limits>,
    coarse_allocation: Option<Allocation>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Limits {
    max_stream_bytes: usize,
    max_added_stretch: f64,
    max_silhouette_error: f64,
    min_material_continuity: Option<f64>,
    max_depth_rms_metres: Option<f64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Allocation {
    source_digest: String,
    source_record: Option<String>,
    max_stream_bytes: usize,
    targets: Vec<usize>,
    expected_digest: Option<String>,
}

fn count(row: &Value, key: &str) -> usize {
    row[key].as_u64().expect("integer from Geometry::metrics") as usize
}
fn cost(row: &Value) -> (usize, usize) {
    (count(row, "streamBytes"), count(row, "triangles"))
}
impl Request {
    fn validate(&self, dry: bool, asset: &Asset) -> Result<()> {
        ensure!(
            (1..=MAX_TRIANGLES).contains(&self.coarse_triangles)
                && self.threshold.is_none_or(|v| (1..=1_048_576).contains(&v)),
            "invalid coarseTriangles or threshold"
        );
        let cap = match (&self.lod_advice, &self.coarse_allocation) {
            (Some(l), None) => {
                ensure!(
                    dry,
                    "lodAdvice requires dryRun:true. Review the result and adopt its settings separately"
                );
                let fraction = |v: f64| (0.0..=1.0).contains(&v);
                ensure!(
                    fraction(l.max_added_stretch)
                        && fraction(l.max_silhouette_error)
                        && l.min_material_continuity.is_none_or(fraction)
                        && l.max_depth_rms_metres
                            .is_none_or(|d| d.is_finite() && d >= 0.),
                    "quality fractions must be 0..1 and maximum depth RMS must be nonnegative"
                );
                l.max_stream_bytes
            }
            (None, Some(plan)) => {
                ensure!(
                    plan.source_digest == asset.digest,
                    "stale coarseAllocation sourceDigest"
                );
                ensure!(
                    plan.source_record
                        .as_ref()
                        .is_none_or(|v| *v == world::fingerprint(asset)),
                    "stale coarseAllocation sourceRecord or grants"
                );
                ensure!(
                    (1..=MAX_PARTS).contains(&plan.targets.len())
                        && plan.targets.iter().all(|&v| (1..=MAX_TRIANGLES).contains(&v))
                        && plan.targets.iter().sum::<usize>() <= self.coarse_triangles,
                    "invalid coarseAllocation targets or sum exceeds coarseTriangles"
                );
                plan.max_stream_bytes
            }
            _ => bail!("supply exactly one of lodAdvice or coarseAllocation"),
        };
        ensure!(
            (1..=MAX_BYTES).contains(&cap),
            "maxStreamBytes must be 1..{MAX_BYTES}"
        );
        Ok(())
    }
}

impl Limits {
    fn violations(&self, v: &Value, cap: usize) -> Vec<&'static str> {
        let mut issues = vec![];
        if count(v, "triangles") > cap {
            issues.push("coarseTriangles")
        }
        if count(v, "streamBytes") > self.max_stream_bytes {
            issues.push("maxStreamBytes")
        }
        if v["addedStretch"]
            .as_f64()
            .is_none_or(|t| t > self.max_added_stretch)
        {
            issues.push("maxAddedStretch")
        }
        let bind = &v["bind"];
        if !bind["available"].as_bool().unwrap_or(false)
            || bind["matchedPixels"].as_u64().unwrap_or(0) == 0
        {
            issues.push("noMeasuredCoverage");
        } else {
            if bind["silhouetteError"]
                .as_f64()
                .is_none_or(|t| t > self.max_silhouette_error)
            {
                issues.push("maxSilhouetteError")
            }
            if self
                .min_material_continuity
                .is_some_and(|k| bind["materialContinuity"].as_f64().is_none_or(|t| t < k))
            {
                issues.push("minMaterialContinuity")
            }
            if self
                .max_depth_rms_metres
                .is_some_and(|k| bind["depthRmsMetres"].as_f64().is_none_or(|t| t > k))
            {
                issues.push("maxDepthRmsMetres")
            }
        }
        issues
    }
}

struct Winner {
    settings: Value,
    metrics: Value,
    digest: String,
    targets: Vec<usize>,
    index: usize,
}

fn recommend(
    g: &Geometry,
    package: &mut Package,
    threshold: u32,
    asset: &Asset,
    limits: &Limits,
    cap: usize,
    report: &mut Value,
) -> Result<Option<Winner>> {
    let fine = g.source.triangles;
    let budget = cap.min(fine.saturating_sub(1));
    if budget < g.source.pieces.len() {
        report["reason"] =
            json!("A split needs at least one face per material and fewer faces than detail.");
        return Ok(None);
    }
    let mut winner: Option<Winner> = None;
    let mut rows = vec![];
    for (method, targets) in allocation::proposals(&g.source, g.areas(), &g.current, budget)? {
        g.build(&mut package.imported, &targets)?;
        let measured = g.metrics(&package.imported, false)?;
        let mut failures = limits.violations(&measured, cap);
        let (bytes, triangles) = cost(&measured);
        if triangles >= fine {
            failures.push("streamingSplit")
        }
        let requested = targets.iter().sum::<usize>();
        if failures.is_empty() {
            let encoded = package.encode()?;
            if encoded.len() > MAX_BYTES {
                failures.push("assetBytes")
            } else if winner
                .as_ref()
                .is_none_or(|w| cost(&measured) < cost(&w.metrics))
            {
                let digest = world::digest(&encoded);
                let settings = json!({"coarseTriangles":requested.max(triangles),"threshold":threshold,
                    "coarseAllocation":{"sourceDigest":asset.digest,"sourceRecord":world::fingerprint(asset),
                    "targets":targets,"maxStreamBytes":bytes,"expectedDigest":digest}});
                winner = Some(Winner {
                    settings,
                    digest,
                    metrics: measured.clone(),
                    targets,
                    index: rows.len(),
                });
            }
        }
        rows.push(json!({
            "allocation":method, "requestedTriangles":requested,
            "metrics":measured, "violations":failures
        }));
    }
    report["candidates"] = json!(rows);
    Ok(winner)
}

pub(super) fn prepare(
    root: &DiskPath,
    p: &mut Project,
    key: &str,
    a: &Value,
    mut inputs: Inputs,
) -> Result<Value> {
    ensure!(
        a.get("geometry").is_none(),
        "LOD planning requires a cooked model source"
    );
    let source = a.text("source")?;
    let asset = inputs.read(p, source)?;
    ensure!(
        asset.format == "model",
        "LOD planning requires a cooked model"
    );
    let dry = a.flag("dryRun");
    let request: Request =
        serde_json::from_value(a["settings"].clone()).context("invalid rigid LOD settings")?;
    request.validate(dry, asset)?;
    let mut package = load(root, asset)?;
    let threshold = request.threshold.unwrap_or_else(|| {
        package
            .imported
            .model
            .detail
            .as_ref()
            .map_or(112, |d| d.threshold as u32)
    });
    ensure!((1..=1_048_576).contains(&threshold), "invalid detail threshold");
    let g = Geometry::capture(&mut package)?;
    let current = g.metrics(&package.imported, false)?;
    let fine = g.metrics(&package.imported, true)?;
    let mut advice = Value::Null;
    let mut recipe = a["settings"].clone();
    let expected;
    let mut measured = None;
    let (targets, bytes, cap) = if let Some(limits) = &request.lod_advice {
        let issues = limits.violations(&current, request.coarse_triangles);
        advice = json!({"scope":"conventional","current":current,"fine":fine,"sourceDigest":asset.digest,
            "currentViolations":issues,"status":"alreadyFits","candidates":[],"recommendation":null});
        if issues.is_empty() {
            return Ok(json!({"id":key,"lodAdvice":advice}));
        }
        g.split(&mut package.imported, threshold);
        let Some(best) = recommend(
            &g,
            &mut package,
            threshold,
            asset,
            limits,
            request.coarse_triangles,
            &mut advice,
        )?
        else {
            advice["status"] = json!("noFit");
            return Ok(json!({"id":key,"lodAdvice":advice}));
        };
        advice["status"] = json!("recommended");
        advice["recommendation"] =
            json!({"index":best.index,"settings":best.settings,"digest":best.digest});
        recipe = best.settings;
        expected = Some(best.digest);
        measured = Some(best.metrics);
        (
            best.targets,
            limits.max_stream_bytes,
            request.coarse_triangles,
        )
    } else {
        let plan = request.coarse_allocation.unwrap();
        g.split(&mut package.imported, threshold);
        expected = plan.expected_digest;
        (
            plan.targets,
            plan.max_stream_bytes,
            request.coarse_triangles,
        )
    };
    // Rebuild a winner from the source exactly as adoption will. A cap on
    // requested targets alone cannot constrain seam-limited output counts.
    g.build(&mut package.imported, &targets)?;
    let coarse = g.metrics(&package.imported, false)?;
    let (actual, n) = cost(&coarse);
    ensure!(
        actual <= bytes && n <= cap && n < g.source.triangles,
        "measured rigid candidate violates maxStreamBytes, coarseTriangles or streaming split"
    );
    ensure!(
        measured.as_ref().is_none_or(|m| *m == coarse),
        "unstable LOD measurement"
    );
    if let Some(digest) = expected {
        ensure!(
            world::digest(&package.encode()?) == digest,
            "LOD payload differs from expectedDigest"
        );
    }
    let mut metadata = json!({"recipe":recipe,"importer":2});
    if let Some(clusters) = asset.settings.get("clustered") {
        metadata["clustered"] = clusters.clone();
    }
    // The exact keys pass through, so the author's choice does too.
    let precision = [Some(&asset.settings), asset.settings.get("recipe")];
    if let Some(value) = precision.into_iter().flatten().find_map(|v| v.get(art::visual::clips::SETTING)) {
        metadata[art::visual::clips::SETTING] = value.clone();
    }
    package.report["coarseTriangles"] = json!(n);
    package.report["vertices"] = json!(
        package
            .imported
            .detail
            .vertices
            .len()
            .max(package.imported.stream.vertices.len())
    );
    package.report["preparation"] = json!({"variants":{"source":"CPU orthographic projections","views":4,"edge":96,
        "mapEdge":256,"fine":fine,"coarse":coarse},"coarseAllocation":{"sourceDigest":asset.digest,"targets":targets}});
    let mut result = publish(root, p, key, inputs, metadata, package, dry)?;
    if !advice.is_null() {
        result["lodAdvice"] = advice
    }
    Ok(result)
}
