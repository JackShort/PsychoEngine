//! Topic responses stay short enough for a single tool call. The runtime
//! signatures come from the plugin manifest. A test runs every example.
use super::*;

const TOPICS:&[&str]=&["overview","quickstart","asset","emitters","contacts","motion",
    "modules","birth","impact","presentation","grid","graphics","decals","runtime","quality","sheet","comparison","resources","workflow"];
fn program(source:&str)->Value {
    json!({"language":"psychoscript","operation":"script.run","source":source})
}
pub fn describe(a:&Value)->Check<Value>{
    let topic=text(a,"topic","overview")?;
    let mut body=assets::describe();
    body["topics"]=json!(TOPICS);
    if topic=="overview"{return Ok(body)}
    let result=match topic{
        "quickstart"=>program(concat!(include_str!("../../examples/lib/effect.psy"),"\n",
            include_str!("../../examples/quickstart.psy"))),
        "sheet"=>program(include_str!("../../examples/sweep.psy")),
        "birth"=>program(include_str!("../../examples/rosette.psy")),
        "impact"=>program(include_str!("../../examples/impact.psy")),
        "grid"=>program(include_str!("../../examples/grid.psy")),
        "decals"=>program(include_str!("../../examples/decals.psy")),
        "comparison"=>program(include_str!("../../examples/compare.psy")),
        "resources"=>program(include_str!("../../examples/field.psy")),
        "workflow"=>json!({
            "stages":["vfx.create","vfx.report","vfx.sheet","render.sweep","vfx.configure","scene.patch","build.create"],
            "authoring":"Every tool is a command, such as call('vfx.report',{preset:'waterfall'}). Only vfx.configure and vfx.clear change the project.",
            "files":"Pass files as {source:{json}}, or {base64} or {text} for other data. A result lists its files in products as {id,mime,sha256} with json or base64.",
            "apply":"vfx.configure {base,value:{preset}} or {base,value:{effect}} puts an effect into the project. effect is the json of the product source.",
            "private":"To look at an effect without keeping it, commit it, pass that revision to render.sweep and undo the commits with revision.revert. Describe topic sheet does this.",
            "gameplay":"Use f.plugin('vfx').methods in the game script. Check command results in f.results next tick.",
            "isolated":program(include_str!("../../examples/repair.psy")),
            "input":{"path":"emitters/spray/capacity","good":384,"bad":64,"rule":"capacity.exhausted","metric":"/emitters/spray/dropped"}
        }),
        "asset"=>json!({
            "schema":1,"example":assets::preset("waterfall")?,
            "units":{"distance":"m","time":"s","velocity":"m/s","angular":"rad","up":"+Y","color":"linear"},
            "syntax":"Provide one of effect, preset or a source file. All IDs begin with an ASCII letter, at most 63 characters including dots, underscores and hyphens.",
            "parameters":{
                "types":["number","integer","boolean","enum","vector","color","curve","gradient","asset"],
                "choices":{"planVersion":5,"preset":"prism-fan","type":["curve","gradient","asset"],
                    "kind":["mesh","spline","mask","vectorField","distanceField"],
                    "binding":"Declare values as named resource IDs and default as one label. Use asset:{param:name} on an update or shape. Supply kind for asset parameters.",
                    "limits":"Same shape point count or common field dimensions, origin and spacing. All options share 32 points per emitter and 32 curves per plan.",
                    "control":"Use parameters[].key with choices[].key in choose({handle,param,choice}). Existing set and startSet use ordinals.",
                    "migration":"Match selected names, reject missing choices and ordinal-only legacy enums. A numeric enum binding reads the current plan ordinal."},
                "binding":["manual","age","speed","distance","wind","windSpeed"],
                "scope":["new","live","both","unused"],
                "continuous":"Numbers and integers require min, max and default. Vectors have four lanes. Colors use linear RGBA or #RRGGBB[AA]. Optional smooth is seconds.",
                "discrete":"Integers, booleans and enums are manual and unsmoothed. Supply enum values and a named default."
            },
            "variants":{"patch":"expected digest and changes array. A change takes path, optional expected value and either value or remove:true.",
                "example":{"path":"emitters/spray/capacity","expected":384,"value":64},
                "derive":"Supply a new id. rebase detects changed parent paths. flatten removes inheritance."}
        }),
        "emitters"=>json!({
            "required":["id","capacity","spawn","init","render"],
            "clock":"60 Hz. start, duration, period and bursts[].time use seconds. Omit duration for unlimited emission.",
            "space":["world","local"],"overflow":["drop","replaceOldest"],
            "slots":{"max":SLOTS,"instances":sim::INSTANCES,"share":"The emitter has one pool across all instances."},
            "spawn":{"rate":"Scalar per second or {param,scale}","perMetre":[0,1024],"teleport":"break after 10 m by default. bridge:true continues across jumps",
                "modules":"Ordered {id,module} calls use particleSpawn or particleEvent. See describe topics birth and impact.",
                "bursts":"Up to eight {time,count} entries, count 1..65535","eventOnly":"Exclude continuous, distance and scheduled births."},
            "shapes":{"point":"at","line":"from, to","box":"from, to","disc":"at, radius","sphere":"at, radius","cone":"from, to, radius",
                "spline":"2..32 points, arc length","mask":"1..32 points with weights","mesh":"1..10 triangles of vec3, weighted by area"},
            "init":{"life":[1./60.,3600.],"width":"nonnegative scalar in m or {param,scale}","stretch":[0,128],
                "tint":"linear RGBA, hexadecimal sRGB or {param}","velocity":"vec3","spread":"nonnegative vec3","scalePosition":"{param} affects drawing only"},
            "events":{"on":["firstContact","contact","death","birth","module"],"emit":"target emitter ID","count":[1,256],
                "inherit":[-16,16],"tint":"inherit color","follow":"follow parent by ID",
                "module":{"version":1,"preset":"cooling-sparks","module":"Local custom update ID","name":"Unique within source emitter",
                    "attribute":"A numeric custom output of this step","crossing":["rising","falling"],
                    "threshold":"Inclusive arrival from strictly below or above. Default crossing is rising.",
                    "copy":"Map written numeric attributes to child attributes with compatible bounds.",
                    "example":{"version":1,"on":"module","name":"cooled","module":"loseHeat","attribute":"heat",
                        "threshold":0.5,"crossing":"falling","copy":{"heat":"glow"},"emit":"sparks","count":2}},
                "inspect":"queuedEvent({index}) reads one pending group on the committed tick. Pass events:1..16 to inspect, then read profile diagnostics.observed.events.",
                "queue":{"version":1,"index":"Zero-based. Status 5 means absent. Read groups for current length.",
                    "kind":["firstContact","contact","death","birth","module"],
                    "name":"Module event key scoped by emitter, zero for built-ins.",
                    "delivery":"Next unpaused tick. Compare emittedTick and ordinal across pauses.",
                    "snapshot":"Source lanes after the watched update, position and velocity after integration, tint before contacts. Module events have a zero normal."},
                "compatibility":"Module events require VFX4 or VFX5 plans. The source schema stays at 1 and the simulation ABI stays at 2.",
                "order":"Acyclic, delivered next step. Eight subscriptions per emitter, 256 groups per tick."}
        }),
        "contacts"=>json!({
            "surfaces":["plane","water","terrain","scene","sdf"],"response":["expire","bounce","slide","stick"],
            "fields":{"planeY":"m","radius":[0,100],"restitution":[0,1],"friction":[0,1],
              "maxContacts":"0..65535 per particle over its lifetime. Zero is unlimited. All contact modules share this limit."},
            "scene":"layer and mask are nonzero 32-bit masks. ignoreOwner defaults true. sensors defaults false. Radius zero casts a ray, otherwise a sphere of at least 0.001 m. 128 casts per hook across emitters.",
            "sdf":"distanceField resource or inline origin, spacing, dimensions and values in metres, x fastest. Trilinear signed distance and normal at the end of each step. Positive outside, negative inside.",
            "fallback":"For missing samples use ignore (default) or plane at planeY. A tested miss never uses the fallback. surfaceMisses includes unavailable and skipped samples. sceneCasts and castLimited count submitted and denied casts.",
            "water":"Submit a local tangent plane with surface each fixed step, including the observation tick, height in point.y, unit normal, wet and velocity."
        }),
        "motion"=>json!({
            "clock":"60 Hz semi-implicit Euler. Ordered forces, one integration, appearance, then ordered contacts.",
            "sample":{"args":{"preset":"campfire","emitter":"glow","seed":7,"ordinal":0,"ages":[0,10,15,40]},"clock":"ages are ticks since one independent birth. Closed-form evaluation takes no steps. At life, alive is false.","supports":"Fixed origin in world space. Static shapes, initial spread, constant gravity and lifetime appearance curves. No inherited motion, event edges, collisions, live modules or bound appearance."},
            "frames":{"values":["world","instance"],"default":"world","modules":["gravity","attract","repel","vortex","orbit"],
                "origin":"Point in metres. The current instance transform includes its offset, translation, rotation and scale.",
                "direction":"axis and gravity value use the basis without translation. Normalize the orbit axis and retain acceleration strength in m/s².",
                "clock":"Resolve once per committed step from a free instance, owner, socket or weighted skin anchor. A missing attachment skips its instance forces. A collapsed direction contributes nothing.",
                "space":"Emitter space controls existing particle transport independently. Use local to carry particles with a moving source. World leaves the particles behind.",
                "inspection":"Read emitters[i].forceFrames on inspect. Each entry identifies the update index, module ID, default or explicit frame. Use report for instance forces. The random-access sample has no pose history.",
                "example":program(include_str!("../../examples/force-frames.psy"))},
            "gravity":"value: vec3 acceleration in m/s²",
            "drag":"value: nonnegative coefficient",
            "speedLimit":"value: nonnegative maximum m/s",
            "attract, repel, vortex, orbit":"origin and strength. Vortex and orbit also use axis. The frame of each module defaults to world.",
            "wind":"coupling, fallback velocity",
            "curlNoise":"strength, frequency, speed",
            "followSpline":"speed, offset 0..1, loop. Requires spline shape.",
            "vectorField":"origin, spacing, dimensions, values (vec3, x fastest). Shares 32 points with shapes and contact fields.",
            "curves":{"types":["opacityOverLife","colorOverLife","sizeOverLife","stretchOverLife","rotationOverLife","dragOverLife","temperatureOverLife"],
                "keys":"1..16 [normalizedAge,value] pairs, strict increasing ages 0..1, temperature 1000..12000 K",
                "interpolation":["linear","step"],"extrapolate":["clamp","repeat","mirror"]}
        }),
        "modules"=>json!({
            "stage":"particleUpdate","stages":["particleSpawn","particleEvent","particleUpdate"],
            "event":{"example":"Run the impact topic via script.run. Pass result.settings to the sheet topic.",
                "declaration":"Use stage particleEvent on a spawn.eventOnly emitter with incoming events. Manual burst is rejected. Runs once per accepted child with the shared spawn credits.",
                "fields":"p.eventPosition, eventVelocity, eventNormal are world vec3s. eventNormal is zero except for contacts. eventTint is the queued parent RGBA. Use p.birthRandom as for particleSpawn.",
                "indices":"p.eventIndex is the original zero-based sibling, eventCount is the requested group size. p.id is the child birth ordinal. eventParent is the parent particle ID. eventTick and eventOrdinal give the low 24 bits of emittedTick and group ordinal.",
                "eventKind":["firstContact","contact","death","birth","module"],
                "inspect":"previewBirth({effect,expected,emitter,event,eventIndex,ordinal,seed,params}) accepts a queuedEvent result or report.measurement.events.samples entry. Supply the source digest and the child ordinal, never event.ordinal."},
            "backend":"Fixed-tick simulation on the CPU, optional generated WGSL",
            "spawn":{"example":"Run the birth topic source via script.run. Pass result.settings to the sheet topic.",
                "declaration":"Use stage particleSpawn. Put ordered {id,module} entries in emitter.spawn.modules. Spawn and update allow 16 combined calls.",
                "fields":"Read p.birthRandom as four values in [0,1), keyed by instance seed, emitter, birth ordinal and local step ID.",
                "limits":"1024 shared credits per tick. Each birth costs 8 per call plus VIR1 instructions. Inspect spawnPrograms and birthLimited.",
                "inspect":"previewBirth({effect,emitter,ordinal,seed,position,params}) returns birthSample.trace for a stationary anchor without parent events."},
            "version":1,"limit":8,"attributeLanes":4,"example":assets::preset("campfire")?,
            "compile":"Validate the effect and inspect report.modules for instructions, cost, source positions, typed writes and WGSL.",
            "functions":"One function (p,inputs,dt) with const declarations and a final object of declared writes. No loops or calls into gameplay.",
            "portable":["sampleCurve","sampleGradient","sampleTexture","sampleField"]
        }),
        "presentation"=>json!({
            "field":"emitters[].presentation",
            "example":{"version":1,"stage":"presentation","id":"pulse","inputs":{"amount":0.2},
                "source":"function pulse(p,inputs,dt){return {size:p.size*(1+inputs.amount*sin(p.age*6))}}",
                "writes":["size"]},
            "execution":"WebGPU particle pass from the current committed display row. Repeated views never integrate twice. Queries, events, replay and native lights use simulation values.",
            "grid":"Optional presentation.grid produces an 8×8 vec4 field per active instance, sampled as p.field. Use describe topic grid for an executable example. Only presentation changes.",
            "limits":{"instructions":24,"programsPerEmitter":1,"parameterSlots":16,"displayBytesPerInstance":272,
                "writes":["size","tint","position","rotation","velocity"]},
            "inputs":"Use literal values or {param:name}. No tables, custom attributes, life writes, native lamp emitters or direct shader text.",
            "comfort":"Reduced flash bypasses display programs. Alpha never exceeds the incoming value.",
            "apply":"The renderer takes the program from the configured effect.",
            "inspect":"Use previewDisplay with effect, emitter ID, particle and optional evaluated params. This is a CPU reference. Look at the picture for the result on the GPU."
        }),
        "runtime"=>{
            let manifest:Value=serde_json::from_str(include_str!("../manifest.json")).map_err(|e|e.to_string())?;
            json!({"methods":manifest["simulation"]["methods"],
                "explain":{"version":1,"input":"Use the same observation as profile. Omit observation for a reference simulation.",
                    "evidence":"Read diagnostics and explanation together. Findings distinguish tick values, cumulative counters and frame measurements. Center tests cannot establish pixel coverage.",
                    "pin":"Optional expectedInputDigest compares with the renderer inputDigest."},
                "inputChange":{"method":manifest["simulation"]["onInputChange"],
                    "scope":"Host input changes only. Validate all active instances, restart schedules, clear particles and child events, cancel pending bursts.",
                    "parameters":"Counted per retained instance. New and bound controls start at defaults. Removing smoothing snaps to the target.",
                    "reasons":["accepted","previous input unavailable","invalid plan","invalid checkpoint",
                        "system changed","active effect missing","manual control missing","owner, type or binding changed",
                        "enum labels unavailable","current or target outside new bounds","selected option missing or ambiguous"]},
                "source":include_str!("../../examples/falls.game.psy"),
                "clock":"Queries read the committed tick. Commands receive a result at f.results[key] next tick."})
        },
        "graphics"=>json!({
            "renderers":["sprite","mesh","ribbon","decal","light","distortion"],
            "decal":{"example":{"type":"decal","materialFilter":{"version":1,"mode":"allow","ids":[2,7]}},
                "materialFilter":{"version":1,"mode":["allow","deny"],"ids":"1 to 8 unique positive u32 values, sorted on compile. Omit materialFilter to keep all receivers."},
                "input":"Match the materialIds samples at the covered opaque pixel. Zero is sky and cannot receive a mark. IDs are surface kind plus one, not object tags or asset slots.",
                "pick":"Request materialIds with view.diagnose. Give buffers.context.materialIds as artifact and [[x,y]] as points to view.buffer. Read rows[0].values.kindPlusOne at the opaque pixel.",
                "scope":"Only that emitter's projected decal layer. Alpha, slope, plane and lifetime gates remain in force.",
                "inspection":"inspect includes the policy table for filtered plans. For a plain plan set surfaces:true. profile checks frame, tick, markers and IDs. Counters count candidates, not receiving pixels.",
                "program":"describe topic decals"},
            "light":{"transport":["screen","native"],"default":"screen",
                "example":{"type":"light","transport":"native","lumens":1200,"radius":4,"priority":20,"scattering":0.2},
                "native":"Required lumens 0..200000, radius 0.1..100 metres. Optional u32 priority and scattering 0..4 default to zero. Particle alpha scales flux, linear RGB clamps to 0..1.",
                "admission":"16 lamps per project, priority descending then particle ID ascending. No screen light on suppression. Query lightStats for submitted and suppressed counts. World and film lights take precedence at the host."},
            "appearance":["generic","water","flame","leaf","mist","flipbook"],
            "align":["camera","velocity","axis"],"blend":["alpha","add"],
            "geometry":"graphics.geometry takes fine and optional coarse nonindexed triangle positions, 3..768 vertices each. material is linear RGB plus roughness. The mesh is centred and scaled to the width of the particle. A particle smaller than 16 pixels uses the coarse one. Models require provenance, file and sha256.",
            "sheet":"graphics.sheet takes file, sha256, tileWidth, tileHeight, rows, columns, padding, frames, fps, loop, colorSpace and interpolate. A tile includes its padding on every side. The pixel budget is 262144. Without fps the frames spread over the life of the particle. Sprites with appearance flipbook show it.",
            "mask":"Optional sheet.mask takes a matching file, sha256, channel (red, green, blue or alpha) and invert flag. Existing alpha multiplies coverage.",
            "files":"Pass the PNG in files, 8-bit RGB or RGBA. The product source then holds the pictures in graphics.sheet.pixels, so that effect needs no file. Configure that one.",
            "without":"Particles with a mesh draw a built-in octahedron without graphics.geometry. Flipbook sprites draw nothing without graphics.sheet.",
            "program":program(include_str!("../../examples/graphics.psy")),
            "projection":projection()
        }),
        "quality"=>json!({
            "policy":["adaptive","fixed"],"default":"adaptive","seedPolicy":["instance","fixed"],
            "priority":{"version":1,"range":[0,255],"default":0,
                "set":"startPriority takes startSet arguments plus priority. Use effect 0 for a standalone system. Change it later with priority({handle,priority}).",
                "order":"Admit larger priorities first. Ties retain pending event order, then emitter and instance slot order.",
                "capacity":"Drop keeps existing particles. replaceOldest stops at a higher-priority owner. No reservation of future slots. Priority does not affect light selection or event enqueueing.",
                "inspect":"Inspect priority on the instance. Check burst receipts and the dropped and birthLimited counts on the emitter."},
            "tiers":[0.0,0.25,0.5,1.0],"thresholds":[1,8,32],"hysteresis":0.15,
            "fallback":{"through":"Inclusive highest tier, 0..2. Declared per emitter.",
                "minimumRatePercent":"0..100, applies to all adaptive tiers. It cannot override a pool capacity or global budget.",
                "trailPercent":"1..100, shortens drawn ribbon tails.",
                "render":"One sprite (including flipbook) or ribbon. Inspect particle fallback, rateScale, drawOpacity and renderFlags."},
            "comfort":"Send comfort with handle and reducedFlash:true for muted non-additive output, no local lights or distortion and 120 ms fades. Inspect instance.reducedFlash and particle.drawTint.",
            "score":"pixels * importance / (cost * (1 + distance / referenceDistance))",
            "usage":"Pass a recorded reference observation to the quality command. Explicit bursts stay eligible. inspect returns the tier, score, changes and denied count.",
            "limits":{"births":sim::BIRTH_BUDGET,"groups":sim::EVENT_GROUPS,"casts":sim::MAX_CASTS,
                "checkpoint":sim::STATE_BYTES,"config":size_of::<Plan>()}
        }),
        _=>return Err(format!("topic: choose {}",TOPICS.join(", ")))
    };
    Ok(json!({"plugin":"vfx","schema":1,"topic":topic,"topics":TOPICS,"details":result}))
}
