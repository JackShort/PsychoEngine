//! Static `AttentionPlan` / `Attention` / `AttentionStyle` plan validation and preview cooking.
use super::*;
use crate::schema::{MAX_ATTENTION_CHANGES, MAX_ATTENTION_KEEP, MAX_ATTENTION_SLOTS};

const MAX_PLACEMENTS: usize = 4096;

pub fn schema() -> Value {
    json!({
        "source": "profiles:{asset:{joint,tip?,options?}}, actors?, part?, cadences?, plan?, shared?",
        "options": "point in metres, target entity, basis xyzw, limits [yaw,pitch] radians, response [frequency,speed], noise, weight and capture",
        "plan": "owner actor, anchor?, point?, keep?, slots 1..512, changes 1..128, interval 1..240 ticks, fade 1..120 ticks, margin 0..100m, radius 0..100000m (zero unlimited), pairs? array of 2-actor groups, 2048 max. Optional headingHistory for an upright rig and fixed world targets",
        "shared": "Optional style sharing for a plan with stable membership. Inspect each filter with gazeState.",
        "limits": {
            "placements": MAX_PLACEMENTS,
            "slots": MAX_ATTENTION_SLOTS,
            "changes": MAX_ATTENTION_CHANGES,
            "reserved": MAX_ATTENTION_KEEP,
            "maxCadenceTicks": 12
        },
        "compile": "Preview-only request payload resolving attention layout, reserved slots, pairs, and budget bounds.",
        "probe": "Returns the same preview with a schedule budget. No runtime binding, workload measurement or model lookup occurs in this tool."
    })
}

pub fn preset() -> Value {
    json!({
        "version": 1,
        "kind": "attention",
        "id": "watch",
        "part": "Visual",
        "actors": ["lead", "peer", "extra"],
        "cadences": [1, 2, 5],
        "profiles": {
            "body": {
                "joint": "neck",
                "tip": "head",
                "options": {
                    "point": [2, 1.6, 4],
                    "limits": [0.52, 0.29],
                    "response": [12, 2.7],
                    "noise": 0.016,
                    "weight": 0.85
                }
            }
        },
        "plan": {
            "owner": "lead",
            "point": [1, 1.6, 4],
            "keep": ["lead"],
            "slots": 2,
            "changes": 1,
            "interval": 12,
            "fade": 8,
            "margin": 1.25
        }
    })
}

fn actors<'a>(v: &'a Value, key: &str, limit: usize) -> R<Vec<&'a str>> {
    let input = rows(v, key, limit)?;
    for x in input {
        id(x, key)?;
    }
    unique(input, key)
}

pub fn cook(v: &Value, compile: bool, probe: Option<&Value>) -> Reply {
    keys(
        v,
        "attention",
        "version kind id profiles actors part cadences plan shared",
    )?;
    if let Some(args) = probe {
        keys(args, "args", "source")?;
    }
    if flag(v, "shared")? {
        need(
            v.get("plan").is_some(),
            "shared",
            "requires an attention plan",
        )?;
    }
    let profiles = obj(&v["profiles"], "profiles")?;
    need(
        (1..=MAX_PLACEMENTS).contains(&profiles.len()),
        "profiles",
        &format!("expected 1..{MAX_PLACEMENTS} asset entries"),
    )?;
    for (asset, profile) in profiles {
        id(&json!(asset), "asset")?;
        keys(profile, asset, "joint tip options")?;
        name(&profile["joint"], "profiles.joint")?;
        if let Some(x) = profile.get("tip") {
            name(x, "profiles.tip")?;
        }
        if let Some(x) = profile.get("options") {
            keys(
                x,
                "options",
                "basis point target limits response noise weight capture",
            )?;
            quat(x, "basis")?;
            vec_or(x, "point", [0.0; 3], -100_000.0, 100_000.0)?;
            if let Some(target) = x.get("target") {
                id(target, "target")?;
            }
            vec_or(x, "limits", [0.52, 0.29], 0.0, 1.5)?;
            vec_or(x, "response", [12.0, 2.7], 0.05, 35.0)?;
            scalar(x, "noise", 0.016, 0.0, 0.25)?;
            scalar(x, "weight", 1.0, 0.0, 1.0)?;
            flag(x, "capture")?;
        }
    }
    let selection = actors(v, "actors", MAX_PLACEMENTS)?;
    need(
        v.get("actors").is_none() || !selection.is_empty(),
        "actors",
        "empty selection",
    )?;
    if let Some(x) = v.get("part") {
        name(x, "part")?;
    }
    let mut cadence = vec![1];
    if let Some(field) = v.get("cadences") {
        cadence = array(field, "cadences", 1, MAX_PLACEMENTS)?
            .iter()
            .map(|x| uint(x, "cadences", 1, 12))
            .collect::<R<_>>()?;
    }
    let limit = if selection.is_empty() {
        MAX_PLACEMENTS
    } else {
        selection.len()
    };
    let mut report = json!({
        "assets": profiles.len(),
        "selected": selection.len(),
        "resolveAtPreview": selection.is_empty(),
        "cadences": cadence,
        "shared": flag(v, "shared")?,
        "staticChecksOnly": true,
        "steadyUpperBound": limit,
        "fadeUpperBound": limit
    });
    if let Some(plan) = v.get("plan") {
        keys(
            plan,
            "plan",
            "owner anchor point keep slots changes interval fade margin radius pairs headingHistory",
        )?;
        let owner = id(&plan["owner"], "plan.owner")?;
        if let Some(field) = plan.get("anchor") {
            id(field, "plan.anchor")?;
        }
        vec_or(plan, "point", [0.0; 3], -100_000.0, 100_000.0)?;
        let slots = count(plan, "slots", 12, 1, MAX_ATTENTION_SLOTS)?;
        let changes = count(plan, "changes", 3, 1, MAX_ATTENTION_CHANGES)?;
        let interval = count(plan, "interval", 12, 1, 240)?;
        let fade = count(plan, "fade", 8, 1, 120)?;
        scalar(plan, "margin", 1.25, 0.0, 100.0)?;
        let keep = actors(plan, "keep", slots.min(MAX_ATTENTION_KEEP))?;
        need(
            selection.is_empty()
                || (selection.contains(&owner) && keep.iter().all(|k| selection.contains(k))),
            "plan",
            "owner and reserved actors must be selected",
        )?;
        flag(plan, "headingHistory")?;
        let radius = scalar(plan, "radius", 0.0, 0.0, 100_000.0)?;
        let pairs = rows(plan, "pairs", MAX_PLACEMENTS / 2)?;
        need(
            pairs.is_empty() || (slots >= 2 && changes >= 2),
            "plan.pairs",
            "pairs require at least two slots and two changes",
        )?;
        let mut paired = BTreeSet::new();
        let mut reserved = keep.len();
        for pair in pairs {
            let names = array(pair, "plan.pairs", 2, 2)?;
            let mut forced = 0;
            for who in names {
                let name = id(who, "plan.pairs")?;
                need(
                    selection.is_empty() || selection.contains(&name),
                    "plan.pairs",
                    "every actor must be selected",
                )?;
                need(
                    paired.insert(name),
                    "plan.pairs",
                    "each actor belongs to at most one pair",
                )?;
                if keep.contains(&name) {
                    forced += 1;
                }
            }
            if forced == 1 {
                reserved += 1;
            }
        }
        need(
            reserved <= slots,
            "plan.keep",
            "reserved partners exceed slots",
        )?;
        report["pairs"] = json!(pairs.len());
        report["radiusM"] = json!(radius);
        report["rankEveryTicks"] = json!(interval.max(fade));
        report["reserved"] = json!(reserved);
        report["steadyUpperBound"] = json!(slots.min(limit));
        report["fadeUpperBound"] = json!((slots + changes.min(slots - reserved)).min(limit));
    }
    let mut out = vec![];
    if compile || probe.is_some() {
        let mut req = v.clone();
        for k in ["id", "kind", "version"] {
            req.as_object_mut().unwrap().remove(k);
        }
        req["apply"] = json!(false);
        out.push(product("request", &req));
    }
    Ok((report, out))
}
