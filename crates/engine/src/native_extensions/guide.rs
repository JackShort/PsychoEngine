use super::*;
pub const GUIDE: &str = "native.inspect can normalize an ABI 1 manifest and report its SHA-256 without opening a guest. Launch requires native and execute in session.open, an operator allowlist outside the project, a verified image, exact pin and explicit project grants. native.install only records the pin. native.run opens a separate approved process for one pure method. native.bake writes declared typed outputs after a repeatability check. native.verify compares pure simulation-v2 fixtures. The default nativeOnly delivery blocks web export. See docs/native-extensions.md.";

pub(super) fn host() -> Value {
    json!({"abi":ABI,"profile":PROFILE,"platform":std::env::consts::OS,"available":cfg!(unix),
        "guide":GUIDE,"requires":["native","execute","operatorApproval","projectGrants"],
        "lifecycle":["open","call","reset","close"],"order":"little-endian 32-bit words, lexical field order",
        "wire":"sdk/native/guest.h","examples":["examples/native/offset.c","examples/native/offset.wat"],
        "limits":{"binaryBytes":authority::BINARY_BYTES,"methods":MAX_METHODS,"cases":MAX_CASES,"timeoutMs":MAX_MS,
            "inputBytes":MAX_BYTES,"outputBytes":MAX_BYTES,"recordWords":4096,"fieldWords":1024},
        "kinds":["i32","u32","bool","f32","vec2","vec3","vec4","quat"],
        "web":["nativeOnly","bake","portable"],"sandboxed":false,"operatorPolicyThroughProject":false})
}

pub(super) fn files() -> Value {
    json!({
        "guest.h": include_str!("../../../../sdk/native/guest.h"),
        "offset.c": include_str!("../../../../examples/native/offset.c"),
        "offset.wat": include_str!("../../../../examples/native/offset.wat"),
    })
}

pub(crate) fn schema(op: &str, spec: &mut Value) {
    let p = &mut spec["properties"];
    if op == "native.inspect" {
        p["sdk"] = json!({"type":"string","enum":["c"],"description":"Return the C SDK and a matching native and portable query in host.files."});
    }
    if matches!(op, "native.inspect" | "native.install") {
        let field = json!({"type":"object","required":["type"],"additionalProperties":false,
            "properties":{"type":{"enum":["i32","u32","bool","f32","vec2","vec3","vec4","quat"]},
             "min":{"type":"number"},"max":{"type":"number"},"default":{},
             "count":{"type":"integer","minimum":1,"maximum":1024}}});
        let fields = json!({"type":"object","maxProperties":64,"additionalProperties":field});
        let methods = json!({"type":"object","minProperties":1,"maxProperties":MAX_METHODS,
            "additionalProperties":{"type":"object","additionalProperties":false,"properties":{
             "mode":{"const":"query"},"params":fields,"results":fields}}});
        let bytes = json!({"type":"integer","minimum":128,"maximum":MAX_BYTES});
        p["manifest"] = json!({"type":"object","additionalProperties":false,
            "required":["abi","profile","version","binarySha256","limits","methods"],
            "properties":{"version":{"type":"string","description":"Semantic version"},
                "profile":{"const":PROFILE},"abi":{"const":ABI},
                "binarySha256":{"type":"string","pattern":"^[0-9a-f]{64}$"},
                "capabilities":{"type":"array","items":{"enum":["bake.transform","bake.state"]}},
                "methods":methods,
                "limits":{"type":"object","required":["timeoutMs","inputBytes","outputBytes"],
                    "additionalProperties":false,"properties":{"timeoutMs":{"type":"integer","minimum":10,"maximum":MAX_MS},
                    "inputBytes":bytes,"outputBytes":bytes}}}});
    }
    if op == "native.install" {
        p["grants"] = json!({"type":"array","items":{"type":"string"},"description":"Explicit call.<method> grants and any required bake.transform or bake.state permission."});
        p["web"] = json!({"type":"object","description":"Default nativeOnly blocks web delivery. Bake outputs bind every result to a target. Portable uses a pinned simulation-v2 plugin.",
        "oneOf":[
            {"required":["kind"],"additionalProperties":false,"properties":{"kind":{"const":"nativeOnly"}}},
            {"required":["kind","plugin","digest"],"additionalProperties":false,"properties":{"kind":{"const":"portable"},"plugin":{"type":"string"},"digest":{"type":"string"}}},
            {"required":["kind","method","outputs"],"additionalProperties":false,"properties":{"kind":{"const":"bake"},"method":{"type":"string"},
             "outputs":{"type":"object","additionalProperties":{"oneOf":[
              {"type":"object","required":["target","entity","property"],"additionalProperties":false,"properties":{
                "target":{"const":"transform"},"entity":{"type":"string"},"property":{"enum":["translation","rotation","scale"]}}},
              {"type":"object","required":["target","key"],"additionalProperties":false,"properties":{
                "target":{"const":"state"},"key":{"type":"string"}}}
             ]}}}}
        ]});
    }
    if op == "native.verify" {
        p["cases"] = json!({"type":"array","minItems":1,"maxItems":MAX_CASES,
            "items":{"type":"object","required":["method","args"],"additionalProperties":false,
                "properties":{"method":{"type":"string"},"args":{"type":"object"}}}});
    }
    if let Some(expected) = p.get_mut("expected") {
        expected["description"] = json!("Exact pin from native.inspect. Mandatory on replacement.");
    }
    if matches!(op, "native.bake" | "native.verify") {
        p["dryRun"]["description"] =
            json!("Validate approval, arguments and exchange budget without launching a process.");
    }
}

pub(crate) fn example(op: &str, a: &mut Value) {
    a["id"] = json!("garden.offset");
    let args = json!({"delta":[1.5,0.25,-1],"point":[2.25,1,0]});
    match op {
        "native.install" | "native.inspect" => {
            a["manifest"] = json!({"abi":1,"profile":PROFILE,"version":"1.0.0",
                "binarySha256":"0".repeat(64),"limits":{"inputBytes":4096,"outputBytes":4096,"timeoutMs":500},
                "capabilities":["bake.transform","bake.state"],
                "methods":{"offset":{"mode":"query","params":{"delta":{"type":"vec3"},"point":{"type":"vec3"}},"results":{"position":{"type":"vec3"}}}}});
            if op == "native.install" {
                a["grants"] = json!(["call.offset", "bake.transform"]);
                a["web"] = json!({"kind":"bake","method":"offset","outputs":{"position":{"target":"transform","entity":"marker","property":"translation"}}});
            }
        }
        "native.run" => {
            a["args"] = args;
            a["method"] = json!("offset");
        }
        "native.bake" => a["args"] = args,
        "native.verify" => a["cases"] = json!([{"method":"offset","args":args}]),
        _ => {}
    }
}
