//! Private diagnostic input. This changes only the sight stream. The public
//! render.sweep tool supplies the attachment, frame stamp and readback.
use super::*;

/// A public sweep attachment belongs to one named draw. The frame stamp
/// proves when it was read. By itself it cannot identify the selected emitter.
pub(super) fn coverage(o: &Value, tick: u32, frame: u32) -> Check<Value> {
    let c = &o["coverage"];
    if c.is_null() || c["plugin"].as_str().is_some_and(|s| s != "vfx") {
        return Ok(json!({"unavailable":"no VFX draw measurement in this observation"}));
    }
    if let Some(reason) = c["unavailable"].as_str() {
        return Ok(json!({"unavailable":reason}));
    }
    if c["plugin"] != "vfx" || c["tick"] != tick || c["frame"] != frame {
        return Err("draw coverage must match plugin, tick and frame".into());
    }
    let pass = string(c, "pass")?;
    let size = arr(c, "size", 2, 2)?;
    let n = size
        .iter()
        .map(Value::as_u64)
        .try_fold(1u64, |total, v| total.checked_mul(v?))
        .filter(|n| *n > 0 && n.checked_mul(4).is_some_and(|bytes| c["bytes"] == bytes))
        .ok_or("invalid draw coverage attachment size")?;
    let mut previous = (n, u64::MAX);
    for channel in ["depthPassed", "positiveWeight"] {
        let r = &c[channel];
        let field = |key: &str| {
            r[key]
                .as_u64()
                .ok_or_else(|| format!("coverage.{channel}.{key} missing"))
        };
        let (pixels, fragments, peak, overlap, saturated) = (
            field("pixels")?,
            field("fragments")?,
            field("peak")?,
            field("overlap")?,
            field("saturated")?,
        );
        if pixels > previous.0
            || fragments > previous.1
            || fragments < pixels
            || overlap > pixels
            || peak > fragments
            || fragments > pixels.saturating_mul(peak)
            || saturated > overlap
            || r["lowerBound"] != (saturated > 0)
        {
            return Err(format!("invalid coverage.{channel} counts"));
        }
        previous = (pixels, fragments);
    }
    Ok(json!({"frame":frame,"tick":tick,"ageFrames":0,"pass":pass,
        "scope":"one instrumented draw, before subsequent blending",
        "hardwareDepth":if pass.ends_with("Raw"){"disabled"}else{"as configured"},
        "depthPassed":c["depthPassed"],"positiveWeight":c["positiveWeight"],"size":c["size"],
        "image":c["image"],"sha256":c["sha256"],"imageUnavailable":c["imageUnavailable"]}))
}

pub(super) fn select(s: &mut System, args: &Value, report: &mut Value) -> Check<()> {
    let selector = &args["probe"];
    fields(selector, "version emitter draw particle")?;
    if selector["version"] != 1 {
        return Err("probe.version must be 1".into());
    }
    let label = string(selector, "emitter")?;
    let emitter = s
        .names
        .iter()
        .position(|x| x == label)
        .ok_or_else(|| format!("probe.emitter: unknown ID {label}"))?;
    let draw = string(selector, "draw")?;
    if !matches!(draw, "sprite" | "glow" | "trail" | "radiant") {
        return Err(format!(
            "probe.draw: {draw} has no per-emitter meter. Choose sprite, glow, trail or radiant"
        ));
    }
    let capacity = s.plan.emitters[emitter].capacity;
    let row = if selector.get("particle").is_some() {
        uint(selector, "particle", 0, 0, capacity - 1)? + 1
    } else {
        0
    };
    s.plan.flags |= ((emitter as u32 + 1) << METER_EMITTER) | (row << METER_ROW);
    report["probe"] = json!({
        "version":1,"emitter":label,"index":emitter,"particle":selector["particle"],
        "draw":draw,"passes":{"tested":format!("{draw}Hits"),"withoutDepth":format!("{draw}Raw")},
        "source":"render.sweep.measureDraw",
        "unit":if matches!(draw,"trail"|"radiant") {"outgoing segment"} else {"particle row"},
        "layers":if draw=="sprite" {"distortion, projected decal and alpha sprite"} else {"one"},
        "private":"Use this config only on private preview candidates. Re-cook the source with create before applying it.",
        "cost":{"sightMaxBytes":capacity*4,"attachmentBytesPerInternalPixel":4,"additionalDraws":8},
        "measurement":{"unavailable":"this is a plan. Run describe topic visibility with script.run."}
    });
    if draw=="sprite" && let Some(filter)=s.surfaces.get(&emitter){
        report["probe"]["materialFilter"]=filter.describe(emitter);
    }
    Ok(())
}
