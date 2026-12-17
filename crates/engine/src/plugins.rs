//! Project-level authoring and isolated probes for the portable plugin host.
use crate::error::{Args, id};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use world::{Project, plugins::*};

mod bindings;
pub(crate) mod live;
pub mod animation;
pub mod deformation;
mod subjects;
pub(crate) mod budget;

pub const GUIDE: &str = "Call plugin.inspect for ABI 1 imports, target names and ceilings. For any controller, preview plugin.install with dryRun, explicit grants, manifest and either wat source or standard base64 wasm. Bytecode and grants are pinned to the revision. plugin.run tests one guest call with args, tick and seed. A gameplay step can return {plugins:{cost:{plugin:'score',args:[42]}}}. Read f.plugins.cost.value and .output next tick. SDK behaviors list their plugins and call c.request('cost',{type:'plugin',plugin:'score',args:[42]}). Read c.results.cost next tick. Traps stop the whole tick before commit. For ABI 2 simulation-v2, plugin.inspect host.simulation lists hooks, capabilities, GPU grants and limits. plugin.inspect sdk:'rust', 'c' or 'typescript' returns guest source or generated gameplay overloads at host.simulation.files. Enable play.sdk.version 1 for scripted extension methods. Use plugin.budget to lower per-hook fuel and inspect reservations with plugin.inspect. Discover plugin.subjects and use plugin.bind for explicit component batches. Games with an existing controller attach game.passive on first install and keep their inputs and outcome. Inspect committed component rows with play.actors. In scripted games, author entity.components.Extensions and invoke typed f.extension(id) or c.extension(id) methods. Use plugin.run case {ticks:60,entities:[],calls:[]} for a headless test. Use host.simulation.providers for replacement slots. Discover optional directional shadows and local light sources in host.simulation.gpuScene.lighting. To add point emitters through a fixed-tick channel see host.simulation.lights and docs/plugin-lights.md. Review plugin.preflight {id,fromBuild,build}, then publish the same pair through plugin.swap with a control attachment and requestKey. A run.reload input change requires pluginInput {id,expected}. See docs/plugin-reload.md. Use render.sweep measureDraw for surface overdraw. Inspect providers for resolved owners. Use models.mesh table nodes, plugin.animation.bind and plugin.animation.inspect for authorized bone and socket reads. Use the animation system hook for weighted joint edits with animation.write. For vertex streams see host.simulation.deformation, plugin.deformation.inspect and docs/deformation.md. See docs/animation-bindings.md, docs/plugins.md, docs/simulation-extensions.md and docs/providers.md.";
pub fn example(op: &str, a: &mut Value) {
    if matches!(op,"plugin.preflight"|"plugin.swap"){a["id"]=json!("vfx");return}
    if matches!(op,"plugin.tools"|"plugin.documents"){return}
    if op=="plugin.cook" {a["id"]=json!("vfx");a["method"]=json!("describe");a["sha256"]=json!("0".repeat(64));return}
    if op=="plugin.apply" {a["id"]=json!("vfx");a["clear"]=json!(true);return}
    if op=="plugin.bake" {a["id"]=json!("audio");a["product"]=json!("result");a["asset"]=json!("bell-loop");return}
    if op.starts_with("plugin.animation.") {
        a["asset"]=json!("actor");
        return;
    }
    if op=="plugin.budget" {a["id"]=json!("sample");a["budget"]=json!({"systemFuel":{"prePhysics":32000}});return}
    if op=="plugin.bind" {a["id"]=json!("sample");a["bindings"]=json!({"actor":{"Watch":{}}});return}
    if matches!(op,"plugin.inspect"|"plugin.subjects"|"plugin.deformation.inspect") {
        return;
    }
    a["id"] = json!("score");
    if op == "plugin.run" {
        a["args"] = json!([42]);
        a["tick"] = json!(12);
    }
    if op == "plugin.install" {
        a["grants"] = json!(["request.read", "time.tick"]);
        a["manifest"] = json!({"version":"1.0.0","abi":ABI,"profile":PROFILE,"targets":["headless","web"],
            "imports":["psy_v1.arg","psy_v1.tick"],"capabilities":a["grants"],
            "limits":{"fuel":10000,"memoryPages":0,"hostCalls":2,"outputs":0}});
        a["wat"] = json!(
            r#"(module
  (import "psy_v1" "arg" (func $arg (param i32) (result i32)))
  (import "psy_v1" "tick" (func $tick (result i32)))
  (func (export "run") (param i32) (result i32)
    i32.const 0 call $arg call $tick i32.add))"#
        );
    }
}
fn info(name: &str, plugin: &Plugin) -> Value {
    let padding = plugin
        .wasm
        .bytes()
        .rev()
        .take(2)
        .take_while(|&v| v == b'=')
        .count();
    let bytes = (plugin.wasm.len() / 4 * 3).saturating_sub(padding);
    json!({"id":name,"digest":plugin.digest,"manifest":plugin.manifest,"grants":plugin.grants,"bytes":bytes})
}
fn inspected(name: &str, plugin: &Plugin) -> Result<Value> {
    let mut row = info(name, plugin);
    if let Some(graph) = &plugin.manifest.gpu {
        let channels = plugin
            .manifest
            .simulation
            .as_ref()
            .into_iter()
            .flat_map(|s| s.channels.iter())
            .map(|(name, ch)| (name.clone(), ch.max_bytes))
            .collect();
        let estimate = graph
            .structure(&plugin.manifest.capabilities, &plugin.grants, &channels)
            .map_err(anyhow::Error::msg)?;
        let checked = graph.compile().map_err(anyhow::Error::msg)?;
        row["gpu"] = json!({"estimate":estimate,"passes":checked});
    }
    Ok(row)
}
fn interface() -> Value {
    use world::plugins::simulation as v2;
    let functions = v2::contract::IMPORTS
        .iter()
        .map(|(name, requires, params, _)| json!({"name":name,"requires":requires,"params":params}))
        .collect::<Vec<_>>();
    let mut catalog=json!({
        "abi":v2::ABI,"profile":v2::PROFILE,"targets":["headless","web"],
        "entry":"step(token:i32) -> i32","success":0,"phases":{"prePhysics":1,"postPhysics":2,"animation":3},
        "methods":"FNV-1a 32-bit token over UTF-8 method name",
        "state":"export state_ptr() -> i32 if simulation.stateBytes > 0",
        "memory":"export private wasm32 memory, little endian",
        "signature":"(i32,i32,i32,i32,i32) -> i32, zero unused slots",
        "animation":animation::capabilities(),
        "imports":functions,"gpuCapabilities":world::extension_gpu::CAPABILITIES,"providers":v2::providers::catalog(),
        "deformation":world::extension_gpu::deformation::catalog(),
        "controllers":v2::controller::catalog(),
        "gpuScene":{"version":1,"grant":"gpu.scene","access":"read","guide":"docs/extension-gpu.md",
            "@normals":{"format":"rgba8unorm","space":"world","decode":"oe_scene_normal","missing":[0,0,0]},
            "@ids":{"format":"r32uint","field":"objectTag","missing":0},
            "@materialIds":{"format":"r32uint","field":"materialKindPlusOne","missing":0,
                "description":"Matches the material ID diagnostic at the same opaque sample. Zero is sky. Values depend on the active level and asset bindings."}},
        "gpuOrder":{"version":world::extension_gpu::order::VERSION,"maxEdges":world::extension_gpu::order::MAX_EDGES,
            "guide":"docs/gpu-order.md","field":"manifest.gpu.order",
            "example":{"version":1,"edges":[{"pass":"overlay","after":"sample.surface","optional":true}]}},
        "reservation":{"version":1,"edit":"plugin.budget","project":"pluginBudgets","caps":{"systemFuel":{"prePhysics":32000},"methodFuel":{"sample":4000}},"methods":"simulation.methods.<method>.fuel","systems":"simulation.systemFuel.<phase>",
            "default":"limits.fuel","min":1,"maximum":"limits.fuel","callsPerTick":64,
            "methodsPerTick":v2::MAX_PHASE_FUEL,"systemsPerTick":v2::MAX_PHASE_FUEL,
            "costFields":["fuel","fuelLimit"],"guide":"docs/simulation-extensions.md"},
        "massProperties":{"version":1,"bytes":32,"read":"psy_v2.mass","write":"psy_v2.set_mass",
            "phase":"prePhysics","capability":"body.mass","maxWritersPerBody":1,
            "fields":["mass:f32","inertia:f32[3]","centerOfMass:f32[3]","flags:u32"],
            "flags":{"AUTO_INERTIA":1,"KEEP_MOMENTUM":2},"guide":"docs/mass-properties.md"},
        "limits":{"totalEncodedBytes":MAX_ENCODED,"bytes":v2::MAX_CODE,"memoryPages":v2::MAX_PAGES,"fuel":v2::MAX_FUEL,
        "outputs":v2::MAX_OUTPUTS,"hostCalls":v2::MAX_CALLS,"stateBytes":v2::MAX_STATE,
        "channelBytes":v2::MAX_CHANNEL,"projectBytes":v2::MAX_PERSISTENT,"systemFuel":v2::MAX_PHASE_FUEL},
        "attachment":"entity.components.Extensions[plugin][component]",
        "api":"f.extension(id), c.extension(id) with play.sdk. Use .read(target,component), .write(target,component,patch), .members(component), .methods.name(args) for queries or .methods.name(key,args) for commands",
        "atmosphere":{"version":1,"grant":"atmosphere.write","source":"simulation.atmosphere.channel","maxBytes":8240,"guide":"docs/atmosphere.md"},
        "sdks":["rust","c","typescript"],"guide":"docs/simulation-extensions.md",
        "fields":{"types":["f32","i32","u32","bool","entity","vec2","vec3","vec4","quat"],"options":["default","count","min","max"]},
        "example":{"simulation":{"components":{"Spring":{"fields":{"length":{"type":"f32","min":0,"default":1}}}},
                     "methods":{"sample":{"mode":"query","params":{"point":{"type":"vec3"}},"results":{"force":{"type":"vec3"}}}}},
            "case":{"ticks":1,"entities":[{"id":"bob","components":{"Spring":{"length":0.5}}}],
                "calls":[{"tick":1,"method":"sample","args":{"point":[0,1,0]}}]}}
    });
    catalog["productVariant"]=json!({"version":1,"feature":world::extension_gpu::variant::CAPABILITY,"guide":"docs/extension-gpu.md",
            "selection":"fixed product buffers only","stages":["draw","post"],
            "optionalSurfaceReads":["@ids","@materialIds","@normals"],"modes":["absent","bound","conservative"]});
    catalog["compiledInput"]=json!({"version":1,"guide":"docs/plugin-reload.md",
            "review":"plugin.preflight","control":"plugin.swap","native":"run.reload",
            "change":"pluginInput:{id,expected}","default":"reset","migration":"simulation.onInputChange",
            "command":{"params":{},"results":{"status":{"type":"u32"}},"success":1,"maxResultWords":64},
            "previous":"psy_v2.previous_config","grant":"config.read","limitPerRun":32});
    catalog["lights"]=json!({"version":v2::lights::VERSION,"grant":v2::lights::GRANT,
            "source":"simulation.lights.channel","stride":v2::lights::STRIDE,
            "maxRows":v2::lights::MAX_LIGHTS,"globalRows":v2::lights::MAX_LIGHTS,
            "kind":"point","guide":"docs/plugin-lights.md",
            "words":["id:u32","priority:u32","scattering:f32","reserved:u32=0","position:vec3","radius:f32",
                "previous:vec3","previousLumens:f32","linearRGB:vec3","lumens:f32"],
            "requires":["psy_v2.publish","channel.write","lights.write"],
            "priority":"Scene and film first, then descending priority, package id, local id.",
            "diagnostics":"renderer.pluginLights","fixture":"tests/lamp_publish.py"});
    catalog["gpuScene"]["lighting"]=json!({
        "version":1, "field":"manifest.gpu.passes[].lighting", "stages":["draw","post"],
        "permission":"gpu.scene","guide":"docs/extension-gpu.md#read-scene-lighting",
        "example":{"version":1,"directional":true,"local":true},
        "graphBytes":world::extension_gpu::illumination::FRAME_BYTES,
        "inputs":"Use world metres. Local and directional also take a unit world normal. Select one or more features.",
        "atmosphere":{"signature":"oe_atmosphere(p:vec3f) -> OEAtmosphere",
            "additionalGraphBytes":world::extension_gpu::illumination::ATMOSPHERE_BYTES,
            "example":{"version":1,"atmosphere":true},
            "fields":["density","extinction","wind","clouds","rain","snow","direct","ambient","weight","radiance:vec4f"],
            "returns":"Use radiance in place of oe.direct. Includes precipitation and field gains once. Scripted weather outside, no field gain when unavailable.",
            "guide":"docs/extension-gpu.md#read-local-weather"},
        "directional":{"textures":2,"signature":"oe_shadow_visibility(p:vec3f,n:vec3f) -> f32",
            "returns":"Geometric visibility in [0,1]. Apply oe.direct.rgb separately."},
        "local":{"textures":1,"storageBuffers":1,"slots":8,
            "signature":"oe_local_light(p:vec3f,n:vec3f,slot:u32) -> OELightSample",
            "fields":["wi:vec3f","radiance:vec3f","cosine:f32","position:vec3f","range:f32",
                "visibility:f32","source:u32","complete:bool"],
            "returns":"Sum radiance * cosine. Source 0 is empty. Visibility is included in radiance. Incomplete means an upper bound.",
            "proxyVisitLimit":world::extension_gpu::illumination::PROXY_VISITS},
        "fixture":"tests/illumination.py"
    });
    catalog["gpuScene"]["overdraw"]=json!({
        "operation":"render.sweep","measureDraw":{"plugin":"vfx","pass":"sprite"},
        "output":"tiles[].coverage","channels":["depthPassed","positiveWeight"],
        "attachment":"rg16float","saturation":2048,"requires":"draw with OESurface result",
        "fixture":"tests/coverage.py","guide":"docs/extension-gpu.md#measure-overdraw"
    });
    catalog["massProperties"]["readInertia"]=json!("Body-axis diagonal. Off-diagonal terms are omitted. Legacy writes reset the basis.");
    catalog["massFrame"]=json!({
        "version":1,"bytes":48,"read":"psy_v2.mass_frame","write":"psy_v2.set_mass_frame",
        "phase":"prePhysics","readCapability":"body.read","capability":"body.mass",
        "maxWritersPerBody":1,"fields":["mass:f32","inertia:f32[3]","centerOfMass:f32[3]",
            "flags:u32","inertiaOrientation:f32[4]"],
        "orientation":"Principal axes to body axes. Unit XYZW. Automatic convex inertia can have a nonidentity basis.",
        "flags":{"AUTO_INERTIA":1,"KEEP_MOMENTUM":2},"guide":"docs/mass-frames.md"
    });
    catalog["compound"]=json!({
        "shape":6,"name":"compound","parts":16,"vertices":256,"triangles":496,
        "source":"Ordered body-local convex parts. Body.dimensions[0] counts parts. Body.vertices and triangles give totals.",
        "read":"psy_v2.body","topology":"psy_v2.mesh","prepare":"geometry.compound",
        "ranges":"mesh kind 2 returns [firstVertex,vertexCount,firstTriangle,triangleCount]. Indices from mesh kind 1 are rebased.",
        "query":"Set shape=COMPOUND and ignore to a component-bound compound body to sweep or overlap it at a proposed pose.",
        "guide":"docs/compound.md"
    });
    catalog["convex"]=json!({
        "shape":5,"name":"convex","vertices":64,"triangles":124,
        "read":"psy_v2.body","topology":"psy_v2.mesh","prepare":"geometry.convex",
        "query":"Set shape=CONVEX and ignore to a component-bound convex body for a sweep or overlap at a proposed pose.",
        "guide":"docs/convex.md"
    });
    catalog["dsp"]=json!({"version":world::audio::DSP_VERSION,"grant":world::audio::DSP_GRANT,
            "field":"manifest.dsp","guide":"docs/continuous-audio.md","rate":world::audio::RATE,
            "limits":{"bytes":65536,"definitions":8,"inputs":8,"controls":8,"body":24,"expandedGraph":world::audio::MAX_NODES},
            "example":{"version":1,"nodes":{"trim":{"inputs":["dry"],"controls":{"level":{"default":1,"min":0,"max":1}},
                "nodes":[{"id":"out","type":"gain","input":"dry","gain":{"control":"level"}}],"output":"out"}}},
            "use":{"id":"wet","type":"plugin","plugin":"example","node":"trim","inputs":{"dry":"source"},
                "controls":{"level":{"parameter":"intensity"}}}});
    catalog
}

pub fn edit(p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    if op=="plugin.bind"{return subjects::bind(p,a)}
    if op=="plugin.budget"{return budget::edit(p,a)}
    let name = id(a.text("id")?)?;
    ensure!(
        !p.game.package_lock.contains_key(name),
        "package managed plugin, use engine plugin update/remove"
    );
    let host=if p.game.play.is_some(){"play"}else{"passive"};
    let play = p.game.host_or_insert();
    let current = play.plugins.get(name);
    if let Some(expected) = a.opt("expected") {
        ensure!(
            current.is_some_and(|v| v.digest == expected),
            "plugin digest changed"
        )
    }
    let previous = current.map(|v| info(name, v));
    match op {
        "plugin.install" => {
            let manifest: Manifest =
                serde_json::from_value(a["manifest"].clone()).context("invalid plugin manifest")?;
            let grants =
                serde_json::from_value(a["grants"].clone()).context("expected explicit grants")?;
            let plugin = match (a.opt("wat"), a.opt("wasm")) {
                (Some(text), None) => Plugin::from_wat(manifest, grants, text),
                (None, None) if manifest.abi == simulation::ABI => {
                    Plugin::from_bytes(manifest, grants, &[])
                }
                (None, Some(bytes)) => {
                    let limit = if manifest.abi == simulation::ABI {
                        simulation::MAX_CODE
                    } else {
                        MAX_MODULE_BYTES
                    };
                    ensure!(
                        bytes.len() <= limit.div_ceil(3) * 4,
                        "plugin exceeds {} KiB",
                        limit / 1024
                    );
                    Plugin::from_bytes(
                        manifest,
                        grants,
                        &STANDARD
                            .decode(bytes)
                            .context("expected standard base64 wasm")?,
                    )
                }
                _ => bail!("choose one of wat or wasm"),
            }
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("game.{host}.plugins.{name}"))?;
            let details = info(name, &plugin);
            play.plugins.insert(name.into(), plugin);
            if let Some(v)=a.get("budget"){budget::apply(play,name,v)?}
            Ok(json!({"op":op,"host":host,"installed":details,"previous":previous,"reservations":budget::summary(Some(play))?}))
        }
        "plugin.remove" => {
            ensure!(
                play.plugins.remove(name).is_some(),
                "uninstalled plugin {name}"
            );
            play.plugin_budgets.remove(name);
            play.plugin_inputs.remove(name);
            p.game.prune_host();
            Ok(json!({"op":op,"removed":previous,"host":host}))
        }
        _ => bail!("unknown plugin operation {op}"),
    }
}
pub fn inspect(p: &Project, rev: &str, op: &str, a: &Value) -> Result<Value> {
    if op == "plugin.subjects"{return subjects::inspect(p,rev,a)}
    if op == "plugin.animation.inspect" { return animation::inspect(p,rev,a); }
    let modules = p.game.host().map(|v| &v.plugins);
    let get = |name: &str| {
        modules
            .and_then(|m| m.get(name))
            .with_context(|| format!("uninstalled plugin {name}"))
    };
    match op {
        "plugin.inspect" => {
            let items = if let Some(name) = a.opt("id") {
                vec![inspected(name, get(name)?)?]
            } else {
                modules
                    .into_iter()
                    .flatten()
                    .map(|(name, v)| inspected(name, v))
                    .collect::<Result<Vec<_>>>()?
            };
            let imports = IMPORTS.map(
                |(name, cap, signature)| json!({"name":name,"requires":cap,"signature":signature}),
            );
            let mut simulation = interface();
            let order = p.game.host().map(world::extension_gpu::order::resolve)
                .transpose().map_err(anyhow::Error::msg)?.unwrap_or_default();
            if a.get("sdk").is_some() {
                simulation["files"] = bindings::files(p,a)?;
            }
            Ok(json!({"revision":rev,"mode":if p.game.play.is_some(){"scripted"}else if p.game.passive.is_some(){"passive"}else{"available"},"plugins":items,"reservations":budget::summary(p.game.host())?,"gpuOrder":order,"providers":simulation::providers::inspect(p.game.host()),"host":{
                "abi":ABI,"profile":PROFILE,"targets":["headless","web"],"imports":imports,
                "simulation":simulation,"entry":"run(argc: i32) -> i32","instance":"fresh per request","delivery":"next tick",
                "limits":{"plugins":MAX_PLUGINS,"bytes":MAX_MODULE_BYTES,"fuel":MAX_FUEL,"memoryPages":MAX_PAGES,
                    "hostCalls":MAX_HOST_CALLS,"outputs":MAX_OUTPUTS,"args":MAX_ARGS,"callsPerBatch":MAX_CALLS,
                    "fuelPerBatch":MAX_FUEL_PER_BATCH,"stackBytes":65536,"recursion":128}
            }}))
        }
        "plugin.run" => {
            let name = id(a.text("id")?)?;
            let plugin = get(name)?;
            if plugin.manifest.abi == simulation::ABI {
                ensure!(
                    !["args", "seed", "tick"].iter().any(|k| a.get(k).is_some()),
                    "ABI 2 expects a case object with ticks, seed, entities or calls"
                );
                let report = plugin
                    .test_simulation_with_input(name, a.get("case").unwrap_or(&json!({})),p.game.host().and_then(|v|v.plugin_budgets.get(name)),p.game.host().and_then(|v|v.plugin_inputs.get(name)))
                    .map_err(anyhow::Error::msg)?;
                return Ok(json!({"revision":rev,"plugin":info(name,plugin),"report":report}));
            }
            ensure!(a.get("case").is_none(), "case requires ABI 2");
            let args: Vec<i32> = a
                .get("args")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            let tick = a.int("tick", 0)?;
            let seed = a.int("seed", p.game.seed)?;
            ensure!(tick <= world::MAX_TICKS, "tick out of range");
            let report = plugin
                .call(name, tick, seed, &args)
                .map_err(anyhow::Error::msg)?;
            Ok(
                json!({"revision":rev,"plugin":info(name,plugin),"tick":tick,"seed":seed,"report":report}),
            )
        }
        _ => bail!("unknown plugin operation {op}"),
    }
}
