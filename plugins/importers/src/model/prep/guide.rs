//! Model-specific request hints for CLI discovery, MCP and authoring tools.
use serde_json::{Value, json};

pub fn schema(name: &str, root: &mut Value) {
    if name == "models.refinement" {
        let fields=&mut root["properties"];
        fields["mode"]["enum"]=json!(["auto","on","off"]);
        fields["mode"]["description"]=json!("on asks for clusters, off writes clustered:false and auto removes the setting, which keeps conventional levels like off. Explicit options require on.");
        fields["digest"]["description"]=json!("Prepared digest from asset.inspect.asset.digest, distinct from the Fab acquisition digest.");
        fields["settings"]=super::refinement::options();
        return;
    }
    if name == "models.mesh" {
        return super::mesh::schema::input(root);
    }
    if super::character::guide::schema(name,root) { return; }
    if name == "models.prepare" {
        root["oneOf"] =
            json!([{"required":["source"]},{"required":["geometry","author","license"]}]);
    }
    let p = &mut root["properties"];
    if p.get("keepCollider").is_some() {
        p["keepCollider"]["description"] = json!(
            "Keep the running collider after reviewing a fit warning. Cannot replace actual collision geometry."
        );
    }
    if p.get("rebind").is_some() {
        p["rebind"]["description"] = json!(
            "Pin the rig of the new model in the same revision, as plugin.animation.bind does. Without it, details.binding.dropped reports a pin that is lost."
        );
    }
    if p.get("mode").is_some() {
        p["mode"]["enum"] = json!(["all", "mesh", "materials", "textures", "animations"]);
        p["mode"]["default"] = json!("all");
    }
    if p.get("table").is_some() {
        p["table"]["enum"] = json!([
            "pieces",
            "nodes",
            "bones",
            "weights",
            "morphs",
            "vertices",
            "triangles",
            "clips",
            "motion",
            "materials",
            "uv",
            "charts",
            "seams",
            "overlaps"
        ]);
        p["table"]["default"] = json!(if name == "models.pose" {
            "nodes"
        } else {
            "pieces"
        });
        p["lod"]["enum"] = json!(["fine", "coarse"]);
        p["lod"]["default"] = json!("fine");
        p["piece"]["description"] = json!("Zero-based piece for triangles, weights or vertices.");
        p["cursor"]["description"] = json!("Continue with the same revision, table and pose.");
    }
    if name == "models.pose" {
        p["animation"]["description"] = json!(
            "Sample up to eight entries each in layers, look and ik. Targets are in fitted metres. Override up to 128 morphs with node, target, weight and optional mix. Use names or #index."
        );
        p["seconds"]["description"] = json!("Local clip time. Non-looping by default.");
        p["floor"]["description"] =
            json!("Flat support height for animation.locomotion inspection, in fitted metres.");
        p["animation"]["properties"]["locomotion"] = movement();
    }
    if name == "models.match" {
        p["query"] = movement();
        p["query"]["properties"]["mode"]["enum"] = json!(["match", "graph"]);
        p["iterations"] = json!({"type":"integer","minimum":1,"maximum":256,"default":1});
        p["seconds"]["description"] = json!("Current time in the outgoing clip, in seconds.");
        p["rate"]["description"] =
            json!("Current playback rate, used to compare landmark velocities.");
    }
    if name != "models.prepare" {
        return;
    }
    p["id"]["description"] = json!("A new model ID. Keeps every input and its provenance.");
    p["source"]["description"] = json!("An existing model, GLB or glTF asset ID.");
    p["derivedFrom"] = json!({
        "type":"array","minItems":1,"maxItems":64,"uniqueItems":true,
        "description":"Additional immutable project inputs such as meshes read by a cooker. Contributes provenance and distribution restrictions. Declare each ID once.",
        "items":{"type":"object","additionalProperties":false,"required":["id","digest"],
            "properties":{"id":{"type":"string"},"digest":{"type":"string","pattern":"^[0-9a-f]{64}$"}}}
    });
    p["geometry"]["description"] = json!(
        "Inline Visual primitives, mesh, group, or a pinned panel with kind drape. Supply author, license and the applicable distribute grant."
    );
    let xyz=json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}});
    let dye=json!({"type":"string","pattern":"^#[0-9a-fA-F]{6}$"});
    p["geometry"]["if"]=json!({"required":["kind"],"properties":{"kind":{"const":"drape"}}});
    p["geometry"]["then"]=json!({"type":"object","additionalProperties":false,"properties":{
        "kind":{"const":"drape"},
        "width":{"type":"number","minimum":0.04,"maximum":10,"default":0.48,"description":"Pinned collar span in metres across local X."},
        "length":{"type":"number","minimum":0.04,"maximum":10,"default":0.94,"description":"Drop in metres down local Y."},
        "hem":{"type":"number","minimum":0.04,"maximum":10,"default":0.76,"description":"Free edge span in metres."},
        "trail":{"type":"number","minimum":0,"default":0.24,"description":"Rearward hem offset along negative Z. Up to the length."},
        "wrap":{"type":"number","minimum":0,"default":0.035,"description":"Forward curl at the sides. At most 48 percent of width."},
        "depth":{"type":"number","minimum":0,"default":0.025,"description":"Fold depth in metres. At most one fifth of the smallest span."},
        "pleats":{"type":"number","minimum":0,"default":3.5,"description":"At most half the column count."},
        "segments":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"integer"},"default":[24,16],
            "description":"Grid of 4..48 columns by 4..32 rows."},
        "fabric":{"type":"string","enum":["silk","linen","wool","leather"],"default":"linen"},
        "color":dye,
        "trim":{"type":"object","additionalProperties":false,"required":["color","width"],"properties":{
            "color":dye,"width":{"type":"number","minimum":0.001}}},
        "supports":{"type":"array","maxItems":8,"description":"Socket-local collision capsules in metres. Endpoints may coincide.",
            "items":{"type":"object","additionalProperties":false,"required":["a","b","radius"],
                "properties":{"a":xyz,"b":xyz,"radius":{"type":"number","minimum":0.001,"maximum":10}}}},
        "motion":{"type":"object","additionalProperties":false,
            "description":"Optional baked loop. Wind and gust are local accelerations in m/s². No motion stores a static panel.",
            "properties":{"name":{"type":"string","default":"flutter"},"seconds":{"type":"number","minimum":0.5,"maximum":8,"default":2.4},
                "samples":{"type":"integer","minimum":4,"maximum":32,"default":16},
                "gravity":{"type":"number","minimum":0,"maximum":39.24,"default":9.81},
                "wind":xyz,"gust":xyz}}
    }});
    let metres = json!({"type":"number","minimum":0.00001,"maximum":0.1});
    let mut settings = json!({
        "surface":{"type":"string","description":"Apply a project surface before unwrapping. Import a local image or map ZIP via asset.import with settings.kind set to surface."},
        "rig":{"description":"auto, humanoid, quadruped, chain or custom. Options include type, forward, joints, axis, segments, softness, smooth, replace, testPose, zones and weightCopies. A zone limits selected piece indices to listed joint names or #indices.",
            "properties":{"weightCopies":super::rigging::weight_copies::schema(),
                "zones":{"type":"array","maxItems":256,"items":{"type":"object","additionalProperties":false,
                "required":["pieces","joints"],"properties":{
                    "pieces":{"type":"array","uniqueItems":true,"minItems":1,"items":{"type":"integer","minimum":0}},
                    "joints":{"type":"array","uniqueItems":true,"minItems":1,"items":{"type":"string"}}}}}}},
        "animations":{"type":"array","items":{"type":"object","required":["name","channels"]},"description":"Author named translation, rotation, scale and weights clips with node, path, curve, times and values in each channel. Weights use node target order from models.pose table morphs."},
        "clips":{"description":"Retain existing clips by index or name, or pass an empty array to omit them before authoring."},
        "retarget":{"type":"object","required":["source"],"description":"Transfer clips from another model. Optionally specify clips, map, strict, root, translation, prefix, fps or scale."},
        "markers":{"type":"object","description":"Map each clip name to an array of {name,time} cues in seconds."},
        "rootMotion":{"description":"Name a node or pass {node,axes,fps,strip,clips}. Defaults to XZ displacement at 60 Hz."},
        "locomotion":{"description":"Set true for anatomical discovery or provide fps, pelvis, feet, features and clips. Each clip accepts kind, velocity, yaw, path, contacts and followJoint. Builds the shared fixed-tick motion index."},
        "topology":{"description":"repair, rebuild or {mode,weld,maxEdge,passes,flips,relax,normals} in metres."},
        "uv":{"description":"atlas, box or {mode,padding,maxAngle,bake,texelsPerMetre}. Omit to preserve author UVs."},
        "triangles":{"type":"integer","minimum":1,"maximum":super::super::MAX_TRIANGLES,"default":32000},
        "coarseTriangles":{"type":"integer","minimum":1,"maximum":super::super::MAX_TRIANGLES},
        "preserveShells":{"type":"boolean","default":false,"description":"Allow a level to exceed twice its target when needed to keep disconnected surfaces whole. Border and error constraints still take priority."},
        "lockBorders":{"type":"boolean","default":false,"description":"Lock open boundary vertices during coarse LOD simplification and disable sloppy collapse. Preserves seams between adjacent terrain halves, bridges and connected structures."},
        "maxCoarseError":{"type":"number","exclusiveMinimum":0,"maximum":1,"description":"Maximum meshopt relative geometric error bound for the coarse startup LOD. Suppresses sloppy fallback and stops simplification when the bound is reached."},
        "levels":{"type":"array","maxItems":6,"description":"Levels between the finest and the coarse one, from fine to coarse. Each replaces the finer ones while the model is smaller than `below` pixels across, down to `threshold`, where the coarse one takes over. They share the page of the finest level, and vertex colours count in every reduction of such a model. Not with blend shapes or baked UVs. Read report.levels.","items":{"type":"object","additionalProperties":false,"required":["triangles","below"],"properties":{"triangles":{"type":"integer","minimum":2},"below":{"type":"number","exclusiveMinimum":0,"maximum":8192}}}},
        "keepFoliage":{"type":"boolean","default":false,"description":"For trees and shrubs with masked leaf cards. The coarse level keeps the sky its crown covers and the twigs that carry it, within the same coarseTriangles. Leaf cards stay whole or go, and the remaining ones grow up to twice their length from where they meet the wood. Needs a static model with mergeStatic. Read report.foliage."},
        "wetness":{"type":["number","null"],"minimum":0,"maximum":1,"default":1,"description":"Rain wetness response multiplier in [0, 1] for imported materials (top level or per material under materials.<name>.wetness, or carried in extras.psychoengine.wetness). 1 applies full scene wetness; 0 keeps porous surfaces such as bark matte in rain. Null resets to 1."},
        "material":{"type":["string","null"],"description":"Optional first-class Material, MaterialInstance, or surface ID assigned as default Finish.materialRef across model material slots (overridden per slot by materials.<slot>.material; null clears)."},
        "materials":{"type":"object","description":"Per-material-slot import overrides keyed by source material name. Supports material (Material/MaterialInstance/surface ID or null), shading, wetness, loadEarly, wind, groom, cutoff, relief, heightMm, textureEdge and texture map overrides."},
        "loadEarly":{"type":"boolean","default":false,"description":"Stream imported material maps as if they were already in the foreground, for held items and other surfaces about to appear close up (top level or per material under materials.<name>.loadEarly, or carried in extras.psychoengine.loadEarly). Reorders downloads only and does not hold the first frame."}
    });
    if let Value::Object(tail) = json!({
        "wind":wind(),
        "lodAdvice":{"type":"object","additionalProperties":false,
            "description":"models.prepare dryRun only on an existing rigid model. Give coarseTriangles as a hard cap. Compares conventional startup to fine geometry and measures seam-preserving area and face allocations. Read details.lodAdvice. When recommended, use recommendation.settings unchanged with the same source and base in a separate models.prepare. No asset changes during advice.",
            "required":["maxStreamBytes","maxAddedStretch","maxSilhouetteError"],
            "properties":{
                "maxStreamBytes":{"type":"integer","minimum":1,"maximum":super::lod::MAX_BYTES,"description":"Raw startup mesh stream, including the header. Check the final compressed export separately."},
                "maxAddedStretch":{"type":"number","minimum":0,"maximum":1,"description":"Allowed increase in severe UV distortion above the source per textured section, weighted by fine surface area."},
                "maxSilhouetteError":{"type":"number","minimum":0,"maximum":1,"description":"One minus mask intersection over union, four bind views."},
                "minMaterialContinuity":{"type":"number","minimum":0,"maximum":1},
                "maxDepthRmsMetres":{"type":"number","minimum":0}
            }},
        "coarseAllocation":{"type":"object","additionalProperties":false,
            "description":"models.prepare only. Keep an existing rigid source's detail stream, maps and grants. Give one startup target per section in models.inspect pieces order. Supply coarseTriangles as a cap on both requested and delivered faces. Leave other edits to separate steps.",
            "required":["sourceDigest","targets","maxStreamBytes"],
            "properties":{
                "sourceDigest":{"type":"string","description":"Pinned asset digest."},
                "sourceRecord":{"type":"string","description":"Optional exact metadata and grant pin from lodAdvice."},
                "expectedDigest":{"type":"string","description":"Refuse publication unless the cooked payload matches the preview."},
                "targets":{"type":"array","minItems":1,"maxItems":super::super::MAX_PARTS,"items":{"type":"integer","minimum":1,"maximum":super::super::MAX_TRIANGLES}},
                "maxStreamBytes":{"type":"integer","minimum":1,"maximum":super::lod::MAX_BYTES}
            }},
        "clipPrecision":{"default":art::visual::clips::DEFAULT_ERROR as f64,
            "description":"How far the skin may be off, in metres, when an export, a preview or a pin packs this model's clips to about a sixth of their size. \"exact\" keeps every key as imported, and {exact:[names]} does so for single clips, for instance for contact that must hold to the last bit. The model file itself always keeps exact keys. Bind again after a change on a pinned model.",
            "oneOf":[{"const":"exact"},metres,{"type":"object","additionalProperties":false,"properties":{
                "error":metres,"exact":{"type":"array","items":{"type":"string"}}}}]},
        "clustered":{"description":"Off unless asked. True or sizes build a cluster hierarchy at cook time; \"auto\" enables clustering at build time when the model (>= 65,536 triangles) and scene (>= 262,144 dense triangles) meet clusterAdvice thresholds; omitted or false keeps conventional levels. geometry.visuals.clusterAdvice in the renderer report says whether each conventional model would likely pay.",
            "oneOf":[{"type":"boolean"},{"const":"auto"},super::refinement::options()]},
        "liveCloth":live_cloth(),
        "liveGroom":live_groom(),
        "threshold":{"type":"integer","minimum":1,"maximum":1_048_576,"default":112,"description":"Projected diameter in pixels for fine geometry."},
        "mergeStatic":{"type":"boolean","default":true,"description":"Merge rigid static primitives by material and deduplicate exact-attribute vertices. Large conventional opaque pieces (> 32 m, >= 4,096 triangles) are automatically split into spatially tight chunks with shared vertices so frustum and shadow culling remain effective unless spatialChunks is false."},
        "spatialChunks":{"type":"boolean","default":true,"description":"Split large merged conventional opaque static pieces (> 32 m, >= 4,096 triangles) into spatially tight chunks with shared vertices for culling. Set false to keep one continuous welded piece per source material."},
        "morphs":{"type":"boolean","default":true,"description":"Keep blend shapes, rest weights and weight animation tracks on both levels. False uses the unmodified base mesh."},
        "metresPerUnit":{"type":"number"},
        "up":{"type":"string","enum":["X","Y","Z"]},
        "rotation":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3,"description":"Euler angles [x,y,z] in radians."},
        "pivot":{"type":"string","enum":["source","center","floor"]},
        "offset":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3,"description":"Translation in metres after pivoting."},
        "fitHeight":{"type":"number"},"fitWidth":{"type":"number"},"fitDepth":{"type":"number"}
    }) {
        settings.as_object_mut().unwrap().extend(tail);
    }
    p["settings"]["properties"] = settings;
}

fn wind() -> Value {
    json!({"description":"Opt-in procedural foliage wind driven by weather.wind without per-actor animation. Set true or {amplitude,flutter,frequency,source,rootHeight,tipHeight,exponent} at top level (applies to foliage materials or primitives carrying _WIND_WEIGHT) or per material under materials.<name>.wind. Per-vertex bend weight (0 = anchored root/wood, 1 = tip) comes from glTF _WIND_WEIGHT, COLOR_0 channels or fitted height above rootHeight.","oneOf":[{"type":"boolean"},{"type":"object","additionalProperties":false,"properties":{
        "amplitude":{"type":"number","exclusiveMinimum":0,"maximum":2,"default":0.14},
        "flutter":{"type":"number","minimum":0,"maximum":0.5,"default":0.035},
        "frequency":{"type":"number","minimum":0.5,"maximum":4,"default":1.0},
        "source":{"type":"string","enum":["auto","attribute","height","colorRed","colorGreen","colorBlue","colorAlpha"],"default":"auto"},
        "rootHeight":{"type":"number"},
        "tipHeight":{"type":"number"},
        "exponent":{"type":"number","minimum":0.25,"maximum":6,"default":1.5}
    }}]})
}

/// What the player reads. It clamps numbers to these ranges.
fn live_cloth() -> Value {
    let xyz = json!({"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3});
    let range = |low: f64, high: f64, default: f64| json!({"type":"number","minimum":low,"maximum":high,"default":default});
    let compliance = |default: f64| json!({"type":"number","minimum":0,"default":default});
    let count = json!({"type":"integer","minimum":1,"maximum":16,"default":4});
    let mut gravity = xyz.clone();
    gravity["default"] = json!([0, -9.81, 0]);
    json!({"description":"Simulate the model's pieces as cloth while the game runs. True uses the defaults, false keeps a piece stiff although its material is named like cloth. Pieces with blend shapes and clustered pieces are left out. The coarse mesh is simulated and the fine mesh follows it, so coarseTriangles sets how small the folds can be. gravity and wind use world axes, colliders use fitted model metres.",
        "oneOf":[{"type":"boolean"},{"type":"object","additionalProperties":false,"properties":{
            "gravity":gravity,"wind":xyz,
            "drag":range(0.,8.,0.45),"lift":range(0.,4.,0.12),"damping":range(0.,20.,1.8),
            "stretchCompliance":compliance(1e-5),"shearCompliance":compliance(8e-5),"bendCompliance":compliance(2.5e-3),
            "friction":range(0.,1.,0.35),"thickness":range(0.,0.25,0.004),
            "substeps":count,"iterations":count,
            "maxStretchRatio":{"type":"number","exclusiveMinimum":1,"exclusiveMaximum":10,"description":"Edges stretched past this ratio tear. Omit for cloth that never tears."},
            "limbs":{"type":"boolean","default":true,"description":"Whether capsules around the limbs of the wearer push the cloth. They are fitted to the skin."},
            "colliders":colliders()
        }}]})
}

fn live_groom() -> Value {
    let xyz = json!({"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3});
    let range = |low: f64, high: f64, default: f64| json!({"type":"number","minimum":low,"maximum":high,"default":default});
    let mut gravity = xyz.clone();
    gravity["default"] = json!([0, -9.81, 0]);
    json!({"description":"How hair strands move while the game runs. They move unless this is false, so omit it for the defaults. gravity and wind use world axes, colliders use fitted model metres and replace the skull that is fitted when there are none.",
        "oneOf":[{"type":"boolean"},{"type":"object","additionalProperties":false,"properties":{
            "gravity":gravity,"wind":xyz,
            "drag":range(0.,8.,0.4),"damping":range(0.,20.,3.2),"friction":range(0.,1.,0.3),"thickness":range(0.,0.25,0.005),
            "ftlDamping":range(0.,0.95,0.6),"inertia":range(0.,1.,0.85),
            "maxHeadStep":{"type":"number","minimum":0.05,"maximum":20,"default":1.5,"description":"The hair starts again from rest when the head moves further than this many metres in one frame."},
            "substeps":{"type":"integer","minimum":1,"maximum":12,"default":3},
            "colliders":colliders()
        }}]})
}

fn colliders() -> Value {
    let xyz = json!({"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3});
    let radius = json!({"type":"number","exclusiveMinimum":0.0001});
    json!({"type":"array","maxItems":64,"items":{"oneOf":[
        {"type":"object","additionalProperties":false,"required":["a","b","radius"],"properties":{"a":xyz,"b":xyz,"radius":radius}},
        {"type":"object","additionalProperties":false,"required":["center","radius"],"properties":{"center":xyz,"radius":radius}}]}})
}

fn movement() -> Value {
    json!({"type":"object","description":"Motion search in fitted model coordinates. Velocity is relative to the supporting body. XZ offsets predict 0.2, 0.4 and 0.7 seconds ahead.",
    "properties":{
        "enabled":{"type":"boolean"},"interval":{"type":"integer","minimum":1,"maximum":60},
        "fade":{"type":"number","minimum":0,"maximum":2},
        "mode":{"type":"string","enum":["match","graph","manual"]},
        "velocity":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3},
        "facing":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2},
        "path":{"type":"array","items":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2},"minItems":3,"maxItems":3},
        "normal":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3},
        "toePlant":{"type":"number","minimum":0,"maximum":1,"default":1},
        "action":{"type":"string"},"grounded":{"type":"boolean"},"plant":{"type":"number","minimum":0,"maximum":1},
        "minRate":{"type":"number"},"maxRate":{"type":"number"},"stepHeight":{"type":"number"},"maxPin":{"type":"number"},
        "maxSlide":{"type":"number"},
        "maxDrop":{"type":"number"},"slopeLimit":{"type":"number"}
    }})
}

pub fn example(name: &str, request: &mut Value) {
    if request.get("id").is_some() {
        request["id"] = json!("marker");
    }
    super::character::guide::example(name,request);
    match name {
        "models.refinement" => {
            request["mode"]=json!("on");
            request["settings"]=json!({"contourSupport":true,"pageKiB":144});
            request["digest"]=json!("<asset.inspect.asset.digest>");
        }
        "models.mesh" => {
            request["table"] = json!("vertices");
            request["piece"] = json!(0);
            request["lod"] = json!("fine");
            request["limit"] = json!(32);
        }
        "models.prepare" => {
            request["geometry"] = json!({"kind":"capsule","size":[0.4,2,0.4],"color":"#ad5528"});
            request["author"] = json!("Example author");
            request["license"] = json!("Local example");
            request["distribute"] = json!(false);
            request["settings"] = json!({"rig":{"type":"chain","segments":5},"uv":{"padding":3,"bake":true},"coarseTriangles":160});
        }
        "models.pose" => {
            request["clip"] = json!("rig-check");
            request["seconds"] = json!(0.75);
            request["table"] = json!("bones");
        }
        "models.match" => {
            request["id"] = json!("walker");
            request["clip"] = json!("walk");
            request["seconds"] = json!(0.37);
            request["query"] = json!({"velocity":[0,0,3],"facing":[0,1]});
        }
        "models.inspect" => {
            request["table"] = json!("charts");
            request["lod"] = json!("fine");
        }
        "models.compatibility" | "models.replace" => {
            request["replacement"] = json!("marker-blue");
            request["mode"] = json!("materials");
        }
        "models.swap" => {
            request["requestKey"] = json!("switch-marker-01");
        }
        _ => {}
    }
}
