use super::*;

pub fn input(root: &mut Value) {
    let p = &mut root["properties"];
    p["table"]["enum"] = json!(TABLES);
    p["table"]["default"] = json!("pieces");
    p["table"]["description"] = json!(
        "Pieces, nodes and joints cover the model. Vertices, triangles, targets and morphs cover one piece at one LOD."
    );
    p["piece"]["default"] = json!(0);
    p["piece"]["description"] = json!(
        "Zero-based piece. Its vertices use first-reference order with explicit streamIndex for the packed model."
    );
    p["lod"]["enum"] = json!(["coarse", "fine"]);
    p["lod"]["default"] = json!("fine");
    p["pin"]["pattern"] = json!("^[a-f0-9]{64}$");
    p["pin"]["description"] = json!(
        "Repeat the first response's pin on every request to reject changes to the asset or cooked mesh."
    );
    p["limit"] = json!({"type":"integer","minimum":1,"maximum":ROW_LIMIT,"default":128,
        "description":"Maximum rows. A page also stops at 512 KiB of row data."});
    p["cursor"]["description"] =
        json!("Opaque continuation token. Keep revision, id, table, lod and piece unchanged.");
}

fn record(properties: Value) -> Value {
    let fields = properties.as_object().unwrap().keys().collect::<Vec<_>>();
    json!({"type":"object","required":fields,"properties":properties})
}

pub fn output(root: &mut Value) {
    let p = &mut root["properties"];
    let n = json!({"type":"number"});
    let t = json!({"type":"string"});
    let u = json!({"type":"integer","minimum":0});
    let opt = json!({"type":["integer","null"],"minimum":0});
    let arr =
        |item: &Value, k: usize| json!({"type":"array","items":item,"minItems":k,"maxItems":k});
    let xyz = arr(&n, 3);
    let mat = arr(&n, 16);
    let mut nodes = arr(&u, 4);
    nodes["type"] = json!(["array", "null"]);
    let bytes = arr(&json!({"type":"integer","minimum":0,"maximum":255}), 4);
    p["version"]["const"] = json!(VERSION);
    p["table"]["enum"] = json!(TABLES);
    for field in ["meshId", "rigId", "pin", "digest"] {
        p[field]["pattern"] = json!("^[a-f0-9]{64}$");
    }
    p["meshId"]["description"] = json!(
        "Cooked BLAKE3 binding. Both streams, rig, clips, keys, morphs and correction. Stable across material remaps."
    );
    p["rigId"]["description"] = json!("Rig, clips, keys and model correction.");
    p["assetKey"]["description"] = json!(
        "Unsigned FNV-1a over the UTF-8 asset ID. Use the returned meshId to verify the binding."
    );
    p["cursor"] = json!({"type":["string","null"]});
    p["summary"] = record(
        json!({"pieces":u,"nodes":u,"skins":u,"joints":u,"hasDetail":{"type":"boolean"},
       "correction":mat,"streamVertices":u,"streamIndices":u,
       "selected":record(json!({"node":opt,"skin":opt,"materialIndex":opt,"streamFirst":u}))}),
    );
    let details = [
        (
            "pieces",
            json!({"index":u,"node":opt,"skin":opt,"materialIndex":opt,"material":{"type":"object"},
            "streamFirst":u,"vertices":u,"triangles":u,"targets":u}),
        ),
        (
            "nodes",
            json!({"index":u,"poseKey":u,"key":t,"name":t,"parent":opt,"local":mat,"matrix":mat}),
        ),
        (
            "joints",
            json!({"index":u,"poseKey":u,"skin":u,"joint":u,"node":u,"inverseBind":mat,"palette":mat}),
        ),
        (
            "vertices",
            json!({"index":u,"streamIndex":u,"position":xyz,"normal":xyz,"uv":arr(&n,2),
            "normalBytes":arr(&json!({"type":"integer","minimum":-128,"maximum":127}),4),
            "color":bytes,"weights":bytes,"joints":arr(&u,4),"nodes":nodes,
            "restPosition":xyz,"morphedPosition":xyz,"morphedNormal":xyz}),
        ),
        (
            "triangles",
            json!({"index":u,"indices":arr(&u,3),"streamIndices":arr(&u,3)}),
        ),
        (
            "targets",
            json!({"index":u,"node":u,"name":t,"weight":n,"scale":n}),
        ),
        (
            "morphs",
            json!({"index":u,"target":u,"vertex":u,"streamIndex":u,"position":xyz,"normal":xyz}),
        ),
    ];
    // Keep a conventional object at the top level for the MCP bridge.
    root["allOf"] = Value::Array(
        details
            .into_iter()
            .map(|(table, fields)| {
                json!({
                    "if":{"properties":{"table":{"const":table}}},
                    "then":{"properties":{"rows":{"items":record(fields)}}}
                })
            })
            .collect(),
    );
}
