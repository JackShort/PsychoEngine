//! Pure document tools for Vegetation. Only explicitly supplied files enter the guest.
use crate::host::{Files, Product, Reply};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
mod population;
mod species;

type ResultOf<T> = Result<T, String>;
const DOC_MAX: usize = 512 * 1024;
fn fail(p: &str, e: &str) -> String {
    format!("vegetation.{p} — {e}")
}
fn ensure(yes: bool, p: &str, e: &str) -> ResultOf<()> {
    if yes { Ok(()) } else { Err(fail(p, e)) }
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && !matches!(s, "constructor" | "prototype" | "__proto__")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}
fn object<'a>(v: &'a Value, p: &str) -> ResultOf<&'a serde_json::Map<String, Value>> {
    v.as_object().ok_or_else(|| fail(p, "expected an object"))
}
fn fields(v: &Value, p: &str, allowed: &str) -> ResultOf<()> {
    for k in object(v, p)?.keys() {
        ensure(
            allowed.split_whitespace().any(|x| x == k),
            &format!("{p}.{k}"),
            "unknown field",
        )?;
    }
    Ok(())
}
fn key<'a>(v: &'a Value, p: &str) -> ResultOf<&'a str> {
    v.as_str()
        .filter(|s| identifier(s))
        .ok_or_else(|| fail(p, "expected a short identifier"))
}
fn array<'a>(v: &'a Value, p: &str, min: usize, max: usize) -> ResultOf<&'a [Value]> {
    v.as_array()
        .filter(|a| (min..=max).contains(&a.len()))
        .map(|a| a.as_slice())
        .ok_or_else(|| fail(p, &format!("expected {min}..{max} entries")))
}
fn number(v: &Value, p: &str, lo: f64, hi: f64) -> ResultOf<f64> {
    v.as_f64()
        .filter(|n| (lo..=hi).contains(n))
        .ok_or_else(|| fail(p, &format!("expected {lo}..{hi}")))
}
fn integer(v: &Value, p: &str, lo: u64, hi: u64) -> ResultOf<u64> {
    v.as_u64()
        .filter(|n| (lo..=hi).contains(n))
        .ok_or_else(|| fail(p, &format!("expected integer {lo}..{hi}")))
}
fn vector(v: &Value, p: &str, n: usize, lo: f64, hi: f64) -> ResultOf<Vec<f64>> {
    array(v, p, n, n)?
        .iter()
        .map(|x| number(x, p, lo, hi))
        .collect()
}
fn pair(v: &Value, p: &str, lo: f64, hi: f64) -> ResultOf<[f64; 2]> {
    let w = vector(v, p, 2, lo, hi)?;
    ensure(w[0] <= w[1], p, "range is reversed")?;
    Ok([w[0], w[1]])
}
fn merge(left: &mut Value, right: &Value, depth: usize) -> ResultOf<()> {
    ensure(depth < 12, "patch", "nesting exceeds 12 levels")?;
    if let (Some(a), Some(b)) = (left.as_object_mut(), right.as_object()) {
        for (k, v) in b {
            ensure(identifier(k), "patch", "invalid field name")?;
            merge(a.entry(k).or_insert(Value::Null), v, depth + 1)?;
        }
    } else {
        *left = right.clone()
    }
    Ok(())
}
fn hash(s: &str) -> u32 {
    s.encode_utf16().fold(2166136261u32, |h, c| {
        (h ^ (c as u32)).wrapping_mul(16777619)
    })
}
struct Stream(u32);
impl Stream {
    fn new(s: &str) -> Self {
        Self(hash(s))
    }
    fn draw(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let mut x = self.0;
        x = (x ^ (x >> 15)).wrapping_mul(x | 1);
        x ^= x.wrapping_add((x ^ (x >> 7)).wrapping_mul(x | 61));
        ((x ^ (x >> 14)) as f64) / 4294967296.
    }
    fn between(&mut self, a: f64, b: f64) -> f64 {
        a + self.draw() * (b - a)
    }
}
fn pack(name: &str, v: &Value) -> ResultOf<Product> {
    let bytes = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    ensure(
        bytes.len()
            <= if name == "source" {
                DOC_MAX
            } else {
                2 * 1024 * 1024
            },
        name,
        "output budget exceeded",
    )?;
    Ok(Product::new(name, "application/json", bytes))
}
fn book(species: bool) -> ResultOf<Value> {
    serde_json::from_str(if species {
        include_str!("../presets/species.json")
    } else {
        include_str!("../presets/biomes.json")
    })
    .map_err(|e| e.to_string())
}
fn input(files: &Files) -> ResultOf<Value> {
    let data = files
        .get("source")
        .filter(|_| files.len() == 1)
        .ok_or_else(|| fail("source", "supply only the source JSON file"))?;
    ensure(data.len() <= DOC_MAX, "source", "maximum 512 KiB")?;
    let v: Value = serde_json::from_slice(data).map_err(|e| fail("source", &e.to_string()))?;
    object(&v, "source")?;
    Ok(v)
}
pub fn handle(method: &str, args: &Value, files: &Files) -> Reply {
    let catalog = book(true)?;
    let landscape = book(false)?;
    if matches!(method, "describe" | "create") {
        ensure(files.is_empty(), "files", "this method takes no files")?
    }
    let allowed = match method {
        "describe" => "form habitat heightM",
        "create" => "preset patch layer",
        "edit" => "patch layer",
        "validate" => "",
        "compile" => "slot species guild",
        "sample" => "variant ages days health",
        _ => return Err(fail("method", "unknown operation")),
    };
    fields(args, "args", allowed)?;
    if method == "describe" {
        let tools: Value =
            serde_json::from_str(include_str!("tools.json")).map_err(|e| e.to_string())?;
        return Ok((
            json!({"version":1,"tools":tools,"species":species::search(&catalog,args)?,
   "biomes":landscape["biomes"].as_object().unwrap().keys().collect::<Vec<_>>(),
   "units":{"heightM":"metres","densityHa":"candidates per hectare","angles":"degrees","days":"0..364","ages":"0..1"},
   "source":{"species":"Resolved recipe for vegetation.generate or Workshop.generate","population":"Configuration for Population.preview, with named biomes from presets/biomes.json"},
   "examples":{"biome":{"preset":"woodland","patch":{"bounds":[-28,-34,28,20],"cellM":28},"layer":{"name":"cover","fields":{"densityHa":2250}}},
      "sites":{"patch":{"masks":[{"kind":"sunlight","bounds":[0,1,8,9],"value":0.25}],"propagation":{"steps":2,"radiusM":6}}},
      "traits":{"slot":1,"species":101,"guild":1}},
   "limits":{"documentBytes":DOC_MAX,"cells":256,"candidates":4200,"scatterCentresPerBatch":2048,"samples":32,"masks":128,"maskGridSide":128,"holes":128,"exclusions":256,"propagationSteps":3,"unmatchedPreview":32},
   "guilds":["1 deciduous","2 conifer","3 meadow","4 marsh"],"runtimeBinding":false}),
            vec![],
        ));
    }
    let mut doc = if method == "create" {
        let preset = key(&args["preset"], "preset")?;
        if landscape["biomes"].get(preset).is_some() {
            population::create(preset)
        } else {
            species::resolve(&catalog, preset)?
        }
    } else {
        input(files)?
    };
    let scene = doc.get("biome").is_some();
    if method == "edit" {
        ensure(
            args.get("patch").is_some() || args.get("layer").is_some(),
            "edit",
            "supply patch or layer",
        )?
    }
    if let Some(patch) = args.get("patch") {
        ensure(!object(patch, "patch")?.is_empty(), "patch", "empty edit")?;
        ensure(
            patch.get("grant").is_none(),
            "grant",
            "source grants are not editable",
        )?;
        if scene {
            population::patch(&mut doc, patch)?;
        } else {
            merge(&mut doc, patch, 0)?;
        }
    }
    if let Some(layer) = args.get("layer") {
        ensure(scene, "layer", "requires a population source")?;
        population::edit_layer(&mut doc, layer, &landscape)?;
    }
    let out = if scene {
        population::process(&doc, &landscape, method, args)?
    } else {
        species::process(&doc, &catalog, method, args)?
    };
    let (mut report, mut products) = out;
    let payload = pack("source", &doc)?;
    report["canonicalSha256"] = json!(format!("{:x}", Sha256::digest(&payload.data)));
    report["sourceBytes"] = json!(payload.data.len());
    if method == "edit" || method == "create" {
        products.push(payload)
    }
    Ok((report, products))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn apply(method: &str, args: Value, src: Option<&Value>) -> ResultOf<(Value, Value)> {
        let mut f = Files::new();
        let data = serde_json::to_vec(&src).unwrap();
        if src.is_some() {
            f.insert("source".to_owned(), &data);
        }
        handle(method, &args, &f).map(|(a, b)| {
            (
                a,
                b.first()
                    .map(|p| serde_json::from_slice(&p.data).unwrap())
                    .unwrap_or(Value::Null),
            )
        })
    }
    #[test]
    fn all_presets_round_trip() {
        let (index, _) = apply("describe", json!({}), None).unwrap();
        let mut n = 0;
        for x in index["species"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| &v["id"])
            .chain(index["biomes"].as_array().unwrap())
        {
            let (a, r) = apply("create", json!({"preset":x}), None).unwrap();
            let (b, _) = apply("validate", json!({}), Some(&r)).unwrap();
            assert_eq!(a, b);
            let (_, p) = apply("compile", json!({}), Some(&r)).unwrap();
            assert!(p.is_object());
            n += 1;
        }
        assert_eq!(n, 25);
    }
    #[test]
    fn profiles_and_epochs() {
        let (_, r) = apply("create", json!({"preset":"valley-oak"}), None).unwrap();
        let (_, p) = apply("compile", json!({"slot":2,"species":936}), Some(&r)).unwrap();
        assert_eq!(p["slot"], 2);
        assert_eq!(p["species"], 936);
        assert_eq!(p["sizeAtQuarters"], json!([0.38, 0.75, 0.94, 1]));
        let (_, s) = apply("sample", json!({"days":[0,180,364]}), Some(&r)).unwrap();
        assert_eq!(s["season"][0]["leaves"], 0.);
        assert_eq!(s["season"][1]["leaves"], 1.);
        assert_eq!(s["season"][2]["leaves"], 0.);
        for arg in [json!({"slot":0}), json!({"guild":5}), json!({"species":3})] {
            assert!(apply("compile", arg, Some(&r)).is_err());
        }
    }
    #[test]
    fn unsafe_edits() {
        let (_, r) = apply("create", json!({"preset":"valley-oak"}), None).unwrap();
        for patch in [
            json!({"trunk":{"count":0}}),
            json!({"leaves":{"color":"#12hg98"}}),
            json!({"wind":{"degrees":[2]}}),
            json!({"growth":{"ageSize":[0.05,0.8,0.1,0.9,1]}}),
            json!({"grant":{"distribute":true}}),
            json!({"growth":{"leafOn":[91,210],"leafOff":[189,280]}}),
            json!({"root":{"flare":1}}),
        ] {
            assert!(apply("edit", json!({"patch":patch}), Some(&r)).is_err());
        }
    }
    #[test]
    fn scatter_limits() {
        let (a, r) = apply("create", json!({"preset":"woodland"}), None).unwrap();
        assert_eq!(a["candidates"], 763);
        assert!(apply("edit", json!({"patch":{"cellM":0.2}}), Some(&r)).is_err());
        assert!(
            apply(
                "edit",
                json!({"layer":{"name":"cover","fields":{"densityHa":200000}}}),
                Some(&r)
            )
            .is_err()
        );
        let (b, v) = apply(
            "edit",
            json!({"layer":{"name":"cover","fields":{"species":{"poppy":1},"cluster":7}}}),
            Some(&r),
        )
        .unwrap();
        assert_eq!(b["candidates"], a["candidates"]);
        assert_ne!(b["scatterCentres"], a["scatterCentres"]);
        assert_eq!(
            v["book"]["biomes"]["woodland"][3]["species"],
            json!({"poppy":1})
        );
    }

    #[test]
    fn authored_sites() {
        let args = json!({"preset":"woodland","patch":{
            "masks":[{"kind":"sunlight","bounds":[-10,-8,6,8],"grid":[[0.,1.],[1.,0.5]]}],
            "region":{"holes":[[[0,0],[4,6],[15,1]]]},
            "exclusions":[{"center":[0,8],"radiusM":3.5}],
            "propagation":{"steps":2,"chance":1,"radiusM":4}}});
        let (a, r) = apply("create", args, None).unwrap();
        let n = a["propagated"].as_u64().unwrap();
        assert!(n > 0);
        assert_eq!(a["candidates"], 763 + n);
        assert_eq!(a["siteInputs"]["maskSamples"], 4);
        let id = "survey/0.0/0/canopy/0";
        let (b, t) = apply(
            "edit",
            json!({"patch":{"overrides":{(id):{"remove":true}}}}),
            Some(&r),
        )
        .unwrap();
        assert_eq!(b["unmatchedCount"], 0);
        assert_eq!(b["propagated"], n - 2);
        let (c, _) = apply("edit", json!({"patch":{"overrides":{(id):null}}}), Some(&t)).unwrap();
        assert_eq!(c["candidates"], a["candidates"]);
        for patch in [
            json!({"candidateLimit":763}),
            json!({"masks":[{"kind":"soil","bounds":[0,0,4,4],"grid":[[0,1],[0]]}]}),
            json!({"region":{"holes":[[[1,0],[2,0],[3,0]]]}}),
            json!({"exclusions":[{"center":[0,0],"bounds":[0,1,2,3]}]}),
            json!({"overrides":{(id):{"protect":true,"remove":true}}}),
            json!({"propagation":{"steps":4}}),
        ] {
            assert!(apply("edit", json!({"patch":patch}), Some(&r)).is_err());
        }
    }
}
