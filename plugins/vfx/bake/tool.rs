//! Agent entry points for camera-authored clips, flipbooks and timed caches.
use super::*;
#[path = "atlas.rs"]
mod atlas;
pub(crate) use atlas::decode as decode_png;
#[path = "cache.rs"]
mod cache;
#[path = "clock.rs"]
mod clock;
#[cfg(test)]
#[path = "contract.rs"]
mod contract;

fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn lineage(args: &Value, doc: &Value, system: &System) -> Check<Value> {
    let mut source = json!({"document":digest(doc),"compiled":sha(&system.data()),
        "stepHz":60,"effectSeed":system.plan.seed,
        "instanceSeed":uint(args,"seed",0,0,u32::MAX)?,
        "position":xyz(args,"position",[0.;3])?,"params":args["params"],"member":args["member"]});
    if let Some(d) = args.get("dependencies") {
        let map = obj(d, "dependencies")?;
        if map.len() > 32 {
            return Err("at most 32 additional dependencies".into());
        }
        for (k, v) in map {
            name(k)?;
            if !v
                .as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(format!("dependencies.{k} needs a SHA-256 digest"));
            }
        }
        source["dependencies"] = d.clone();
    }
    Ok(source)
}

pub fn execute(
    method: &str,
    args: &Value,
    files: &Files,
    doc: &Value,
    system: &System,
    report: &mut Value,
    products: &mut Vec<Product>,
) -> Check<()> {
    fields(
        args,
        "effect preset member changes expected seconds seed position params clip atlas cache dependencies expectedBake",
    )?;
    let source = lineage(args, doc, system)?;
    let state = cache::state(system, args)?;
    let mut output = match method {
        "clip" if args.get("atlas").is_none() && args.get("cache").is_none() => {
            clock::clip(args, &source, products)?
        }
        "bake" if args.get("clip").is_none() && args.get("atlas").is_none() => {
            cache::world(args, &source, system, state, products)?
        }
        "bake" if args.get("clip").is_none() && args.get("cache").is_none() => {
            atlas::compose(&args["atlas"], files, &source, products)?
        }
        _ => {
            return Err(
                "use clip with clip options, or bake with exactly one of atlas or cache".into(),
            );
        }
    };
    let fingerprint = digest(&output);
    if args.get("expectedBake").is_some_and(|v| *v != fingerprint) {
        return Err(format!(
            "stale {method} digest. Current output {fingerprint}"
        ));
    }
    output["digest"] = json!(fingerprint);
    products.push(json_file("metadata", &output));
    report[method] = output;
    Ok(())
}
