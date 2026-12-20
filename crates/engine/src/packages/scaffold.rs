//! Public ABI examples generated on request. Each template is ordinary source,
//! not a special-case runtime or plugin-specific recipe.
use super::*;

const INCREMENT: &str = r#"(module
  (import "psy_v1" "arg" (func $arg (param i32) (result i32)))
  (func (export "run") (param i32) (result i32)
    i32.const 0 call $arg i32.const 1 i32.add))
"#;
const COMPUTE: &str = r#"// A shared initialization and per-frame compute kernel.
@compute @workgroup_size(3)
fn cs_main(@builtin(local_invocation_index) i:u32) {
    let corners = array<vec2f,3>(vec2f(-1.,0.),vec2f(1.,0.),vec2f(0.,1.6));
    let p = corners[i] + vec2f(0.,1.5 + .25 * sin(oe.clock.x));
    positions[i] = vec4f(p,0.,1.);
}
"#;
const DRAW: &str = r#"struct Varying {
    @builtin(position) clip:vec4f,
    @location(0) world:vec3f,
}
@vertex fn vs_main(@builtin(vertex_index) id:u32)->Varying {
    let p = points[id];
    return Varying(oe.clip * p, p.xyz);
}
@fragment fn fs_main(v:Varying)->OESurface {
    return oe_surface(vec3f(.12,1.2,.9),v.world,v.world,.7);
}
"#;

fn counter() -> String {
    // ABI 2 symbol keys use unsigned FNV-1a over UTF-8.
    let key = b"count"
        .iter()
        .fold(2166136261u32, |v, b| (v ^ *b as u32).wrapping_mul(16777619));
    format!(
        r#"(module
  (import "psy_v2" "publish" (func $publish (param i32 i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "state_ptr") (result i32) i32.const 64)
  (func (export "step") (param i32) (result i32)
    i32.const 64 i32.const 64 i32.load i32.const 1 i32.add i32.store
    ;; count, source address, byte length, reserved, reserved
    i32.const {key} i32.const 64 i32.const 4 i32.const 0 i32.const 0 call $publish drop
    i32.const 0))
"#
    )
}

pub(crate) fn default_engine_range_for(version: &str) -> String {
    if let Ok(parsed) = semver::Version::parse(version) {
        let upper_major = if parsed.major == 0 {
            1
        } else {
            parsed.major + 1
        };
        format!(
            ">={}.{}.{}, <{upper_major}.0.0",
            parsed.major, parsed.minor, parsed.patch
        )
    } else {
        format!(">={version}, <1.0.0")
    }
}

pub fn source(id: &str, version: &str, template: &str) -> Result<Map<&'static str, String>> {
    let mut files = Map::new();
    let (description, capability, mut host, tests, input) = match template {
        "integer-v1" => {
            files.insert("src/main.wat", INCREMENT.to_string());
            (
                "Add one to a signed input word with 32-bit wrapping.",
                "math.increment",
                json!({"abi":1,"profile":"integer-v1","imports":["psy_v1.arg"],"capabilities":["request.read"],
                "limits":{"fuel":10000,"memoryPages":0,"hostCalls":1,"outputs":0}}),
                json!([{"name":"increment","case":{"args":[41]},"expect":{"value":42,"output":[]}},
                    {"name":"wrap","case":{"args":[2147483647]},"expect":{"value":-2147483648}}]),
                "args:[41]",
            )
        }
        "simulation-v2" => {
            files.insert("src/main.wat", counter());
            (
                "Count committed post-physics ticks in persistent memory. Publish the little-endian word on the count channel.",
                "simulation.counter",
                json!({"abi":2,"profile":"simulation-v2","imports":["psy_v2.publish"],"capabilities":["channel.write"],
                "limits":{"fuel":12000,"memoryPages":1,"hostCalls":1,"outputs":1},
                "simulation":{"systems":["postPhysics"],"stateBytes":4,"channels":{"count":{"maxBytes":4}}}}),
                json!([{"name":"initial","case":{"ticks":1},"expect":{"channels":{"count":{"preview":[1,0,0,0]}}}},
                    {"name":"persistent","case":{"ticks":7},"expect":{"channels":{"count":{"preview":[7,0,0,0]}}}}]),
                "case:{ticks:7}",
            )
        }
        "gpu" => {
            files.insert("shaders/position.wgsl", COMPUTE.to_string());
            files.insert("shaders/draw.wgsl", DRAW.to_string());
            let kernel = |id: &str, stage: &str| {
                json!({"id":id,"stage":stage,"shader":"position",
               "groups":[1,1,1],"workgroup":[3,1,1],"bindings":[{"resource":"vertices","name":"positions","access":"readWrite"}]})
            };
            (
                "Animate a world-space triangle using a persistent GPU buffer, a shared initialization and compute shader, and a depth-tested draw pass. Headless checks validate WGSL and its resource contract. View it in a WebGPU build.",
                "graphics.procedural",
                json!({"abi":2,"profile":"simulation-v2","imports":[],"capabilities":["gpu.compute","gpu.frame","gpu.render","gpu.storage"],
                "limits":{"fuel":0,"memoryPages":0,"hostCalls":0,"outputs":0},
                "gpu":{"abi":1,"budget":{"bytes":1024,"invocations":6,"vertices":3},
                    "resources":{"vertices":{"kind":"buffer","format":"vec4f","bytes":48}},
                    "shaderFiles":{"position":"shaders/position.wgsl"},
                    "passes":[kernel("prepare","init"),kernel("animate","compute"),
                         {"id":"draw","stage":"draw","vertices":3,"depth":"write",
                          "sourceFile":"shaders/draw.wgsl","bindings":[{"resource":"vertices","name":"points"}]}]}}),
                json!([{"name":"headless","case":{"ticks":2},"expect":{"tick":2}}]),
                "case:{ticks:2}",
            )
        }
        _ => bail!("template must be integer-v1, simulation-v2 or gpu"),
    };
    host["version"] = json!(version);
    host["targets"] = json!(["web", "headless"]);
    files.insert(
        "examples/use.psy",
        format!("return await call('plugin.run', {{id:'{id}',{input}}})\n"),
    );
    files.insert(
        "tests/cases.json",
        format!("{}\n", serde_json::to_string_pretty(&tests)?),
    );
    files.insert("README.md",format!("# {id}\n\n{description}\n\nUse [the Psychoscript example](examples/use.psy) after installing. Review the license and permissions before staging a release.\n"));
    let mut manifest = json!({
        "schema":1,"id":id,"version":version,"title":id,"description":description,"engine":default_engine_range_for(crate::VERSION),
        "license":"UNLICENSED","targets":host["targets"],"capabilities":[capability],"permissions":host["capabilities"],
        "resources":host["limits"],"dependencies":{},"docs":"README.md","examples":["examples/use.psy"],"tests":["tests/cases.json"],
        "files":files.keys().collect::<Vec<_>>(),"wasm":{"manifest":host}});
    if files.contains_key("src/main.wat") {
        manifest["wasm"]["entry"] = json!("src/main.wat");
    }
    files.insert(
        "plugin.json",
        format!("{}\n", serde_json::to_string_pretty(&manifest)?),
    );
    Ok(files)
}
