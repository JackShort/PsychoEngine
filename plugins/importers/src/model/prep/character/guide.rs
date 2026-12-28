use serde_json::{Value, json};
pub fn schema(name: &str, root: &mut Value) -> bool {
    if !matches!(name, "models.character" | "models.cast" | "models.assemble") {
        return false;
    }
    let p = &mut root["properties"];
    let names = json!({"type":"array","items":{"type":"string"}});
    let vector = |n| json!({"type":"array","minItems":n,"maxItems":n,"items":{"type":"number"}});
    let fit = json!({"type":"object","description":"Inclusive [min,max] requirements in fitted metres. Missing measurements fail the choice.","additionalProperties":vector(2)});
    if name == "models.cast" {
        p["requires"] = json!({"type":"object","additionalProperties":false,"properties":{
            "roles":names,"actions":names,"sockets":names,"expressions":names,"parts":names,"fit":fit,
            "accepts":{"type":"array","items":{"type":"string"},"description":"Explicitly declared socket item classes, for example lantern."},
            "distribute":{"type":"boolean"}
        }});
        return true;
    }
    let sections = json!({"type":"array","items":{"type":"integer","minimum":0},"minItems":1,"uniqueItems":true});
    let aliases = json!({"type":"object","additionalProperties":{"type":"string"}});
    let material = json!({"type":"object","additionalProperties":false,
        "description":"Override a named region or all selected donor pieces on both geometry levels. Colors use #RRGGBB, glow is linear RGB.",
        "properties":{"color":{"type":"string","pattern":"^#[a-fA-F0-9]{6}$"},
            "surface":{"type":"string"},"surfaceDigest":{"type":"string"},
            "roughness":{"type":"number","minimum":0,"maximum":1},"metallic":{"type":"number","minimum":0,"maximum":1},
            "wetness":{"type":"number","minimum":0,"maximum":1},
            "repeat":{"type":"number","exclusiveMinimum":0,"maximum":4096},"glow":vector(3)}});
    let spec = json!({"type":"object","additionalProperties":false,"required":["asset"],"properties":{
        "asset":{"type":"string"},"reference":{"type":"string","description":"Optional required body skeleton fingerprint."},
        "socket":{"type":"string","description":"Rigid parent socket. Omit to bind a skinned outfit to existing joints."},
        "kind":{"type":"string","description":"Item class checked against the socket's accepts list."},
        "pieces":sections,"hide":names,"map":aliases,"fit":fit,"material":material,
        "clips":{"type":"object","additionalProperties":{"type":"string"},
            "description":"For sockets, map pure donor weight clips on retained pieces to new clip and action names. Omit to drop donor clips."},
        "maxCrossingTriangles":{"type":"integer","minimum":0,"maximum":500000,
            "description":"Optional upper bound on part triangles crossing the visible body in the bind pose at each LOD, after this part's own hides. Incomplete checks fail."},
        "tolerance":{"type":"number","minimum":0,"maximum":1,"default":0.02},
        "translation":vector(3),"rotation":vector(4),"scale":vector(3)
    }});
    p["parts"] = json!({"type":"object","maxProperties":super::MAX_SLOTS,
        "description":"Slot name to one part, ordered options with an optional fallback, or null to detach. Quaternions use XYZW.",
        "additionalProperties":{"oneOf":[spec,{"type":"null"},{"type":"object","required":["options"],"additionalProperties":false,"properties":{
            "options":{"type":"array","minItems":1,"maxItems":super::MAX_OPTIONS,"items":spec},"optional":{"type":"boolean"}}}]}});
    p["profile"] = json!({"type":"object","additionalProperties":false,
    "description":"Body roles, metric sockets, face expressions, action aliases, material regions, measurement pieces and an optional controller capsule.",
    "properties":{"roles":aliases,"actions":aliases,"regions":{"type":"object","additionalProperties":sections},
        "materials":{"type":"object","additionalProperties":material},
        "measurePieces":sections,"capsule":{"type":"object","required":["center","radius","halfHeight"],
            "properties":{"center":vector(3),"radius":{"type":"number"},"halfHeight":{"type":"number"}}},
        "sockets":{"type":"object","additionalProperties":{"type":"object","oneOf":[{"required":["node"]},{"required":["role"]}],
            "properties":{"node":{"type":"string"},"role":{"type":"string"},"offset":vector(3),"rotation":vector(4),"accepts":names}}},
        "expressions":{"type":"object","additionalProperties":{"type":"array","minItems":1,"maxItems":world::visual::MAX_MORPH_CONTROLS,"items":{
            "type":"object","required":["node","target","weight"],"properties":{"node":{"type":"string"},"target":{"type":"string"},"weight":{"type":"number"},"mix":{"type":"number","minimum":0,"maximum":1}}}}}
    }});
    if name == "models.assemble" {
        p["source"]["description"] = json!(
            "Existing body or character asset ID. An existing assembly retains unedited slots."
        );
        p["id"]["description"] =
            json!("A new project model ID. The original body and donor records remain immutable.");
    } else {
        p["table"]["enum"] = json!([
            "roles", "sockets", "regions", "parts", "controls", "fit", "actions"
        ]);
        p["table"]["default"] = json!("sockets");
        p["lod"]["enum"] = json!(["fine", "coarse"]);
        p["expressions"] = json!({"type":"object","description":"Named strengths added as reusable animation layers.",
            "additionalProperties":{"type":"number","minimum":0,"maximum":1}});
        p["animation"]["description"] = json!(
            "Shared animation controls from models.pose, including layers, look, IK, morphs and locomotion."
        );
    }
    true
}
pub fn example(name: &str, request: &mut Value) {
    match name {
        "models.character" => {
            request["id"] = json!("guide");
            request["table"] = json!("sockets");
            request["seconds"] = json!(0.25);
        }
        "models.cast" => {
            request["requires"] =
                json!({"actions":["sit"],"expressions":["smile"],"accepts":["lantern"]});
        }
        "models.assemble" => {
            request["id"] = json!("guide");
            request["source"] = json!("walker");
            request["profile"] = json!({"sockets":{"grip":{"role":"hand.R","accepts":["lantern"],"offset":[0,-0.04,0]}}});
            request["parts"] = json!({"light":{"asset":"lamp","socket":"grip","kind":"lantern"}});
        }
        _ => {}
    }
}
