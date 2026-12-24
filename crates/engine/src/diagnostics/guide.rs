//! The registry supplies the same field descriptions to CLI, MCP and Psy.
use super::{DERIVED, FLOATS, MAX_DIM, MAX_LOCAL_LIGHTS, OVERLAYS, SIGHT};
use serde_json::{Value, json};

pub(crate) fn schema(name: &str, root: &mut Value) {
    let p = &mut root["properties"];
    let vector =
        |n: usize| json!({"type":"array","items":{"type":"number"},"minItems":n,"maxItems":n});
    match name {
        "view.arm" => {
            p["samples"] = json!({"type":"array","minItems":1,"maxItems":256,
                "description":"Requested camera centers and pivots, in strictly increasing seconds. A cut starts a new continuous path.",
                "items":{"type":"object","required":["seconds","eye","target"],"additionalProperties":false,
                    "properties":{"seconds":{"type":"number","minimum":0,"maximum":86400},
                        "eye":vector(3),"target":vector(3),"cut":{"type":"boolean","default":false}}}});
            for (key,default,min,max,description) in [
                ("radius",0.45,0.02,2.0,"Radius of the swept camera and sight corridor, in metres."),
                ("padding",0.08,0.001,2.0,"Additional radial distance to stop before first contact."),
                ("minimum",1.0,0.05,100.0,"Minimum arm length. Less room is reported as unresolved."),
                ("rate",5.0,0.05,100.0,"Maximum rate of change of the correction in m/s. Uses the whole path for anticipation."),
            ] {
                p[key] = json!({"type":"number","default":default,"minimum":min,"maximum":max,"description":description});
            }
            p["ignore"]["description"]=json!("One subject entity to exclude from all probes.");
        }
        "view.diagnose" => {
            p["backend"] = json!({"type":"string","enum":["auto","native","browser"],
                "description":"Diagnostic renderer backend. auto (default) uses the warm native desktop worker when psychoengine-player is available and falls back to browser otherwise."});
            p["build"]["description"] = json!(
                "Optional sealed build ID or native preview stage ID. On native backend, omit to auto-stage directly from the revision without build.create."
            );
            let mut passes = FLOATS.to_vec();
            passes.extend(DERIVED);
            passes.extend(SIGHT);
            passes.extend(["wireframe", "cost"]);
            p["passes"] = json!({"type":"array","items":{"type":"string","enum":passes},"uniqueItems":true,
                "default":["color","ids","depth","normals","albedo","material","cost"],
                "description":"Matched WebGPU channels. The 128 MiB readback budget includes both scopes. A retained sight buffer always contains exact integer IDs and depth."});
            p["overlays"] = json!({"type":"array","items":{"type":"string","enum":OVERLAYS},"uniqueItems":true,
                "description":"World-space context overlays. Defaults to bounds, skeleton and joints for a selected subject."});
            p["entity"]["description"] = json!(
                "Stable entity ID or decimal render tag. Include part to select a formation subset or actor mount."
            );
            p["part"]["enum"] = json!(["body", "mount", "banner", "vehicle", "members", "mounts"]);
            p["isolate"]["description"] = json!(
                "Include paired object-only channels. Enabled by default with entity. Uses the same pose, lighting and submitted geometry."
            );
            p["run"]["description"] = json!(
                "A normal run pinned to this build or revision. Replays saved inputs privately. Omit recording when supplied."
            );
            p["recording"]["description"] = json!(
                "Ordinary verified recording from one simulation, without reloads or interventions."
            );
            p["tick"]["description"] = json!(
                "Committed simulation tick at 60 Hz. Defaults to the recording end or the shot tick, otherwise zero."
            );
            p["minimum"] = json!({"type":"number","minimum":0,"maximum":1,"description":"Optional lower bound on visible / projected subject pixels."});
            p["groundY"]["description"] = json!(
                "Optional horizontal reference plane in world metres. Defaults to terrain if present."
            );
            p["depthRange"] = vector(2);
            p["depthRange"]["description"] = json!(
                "Near and far axial metres for both depth PNGs. Defaults to the context range padded by 2%. Raw depth is unchanged."
            );
            p["shot"]["description"] = json!(
                "Named authored camera, harness shot or $game. Defaults to the game camera, then first authored camera."
            );
            p["camera"]["description"] = json!(
                "Temporary overrides. Y-up world metres, vertical FOV degrees, roll radians, alpha 0–1, lighting time in seconds."
            );
            p["camera"]["properties"] = json!({
                "eye":vector(3),"target":vector(3),"sun":vector(3),"roll":{"type":"number"},
                "fov":{"type":"number","minimum":5,"maximum":155},"seconds":{"type":"number","minimum":0},
                "alpha":{"type":"number","minimum":0,"maximum":1,"default":1},"strength":{"type":"number","minimum":0},
                "focus":{"type":"number","minimum":0},"wind":{"type":"number"},"rain":{"type":"number","minimum":0,"maximum":1},
                "fog":{"type":"number","minimum":0},"exposure":{"type":"number","minimum":0},"effects":{"type":"boolean"},
                "gi":{"type":"integer","minimum":0,"maximum":2},"rays":{"type":"integer","minimum":0,"maximum":192},
                "clusterError":{"type":"number","minimum":0,"maximum":1000000,"description":"Override the static geometry error target in pixels. Zero requests leaves."},
                "clusterDepth":{"type":"boolean","description":"Leave out clusters and whole pieces that stand behind others. Defaults off for object isolation."},
                "shadowCacheMiB":{"type":"integer","minimum":0,"maximum":32768,"description":"Override sun shadow static cache budget in MiB. Zero forces full redraws."},
                "lights":{"type":"array","maxItems":MAX_LOCAL_LIGHTS,"items":{"type":"object","required":["pos_radius","color_watts"],
                    "properties":{"pos_radius":vector(4),"color_watts":vector(4)}}}
            });
            p["camera"]["additionalProperties"] = json!(false);
            let last = art::refinement::NATIVE_MAX_PAGE_ID - 1;
            p["delayPages"]=json!({"type":"array","maxItems":last,"uniqueItems":true,"items":{"type":"integer","minimum":1,"maximum":last},
                "description":"Hold detail pages out of this observation. Use view.records table pages to inspect IDs and misses."});
            p["navigation"]["description"] = json!(
                "Set profile for play.navigation polygons, current blockers and links. Optional actor or from plus to draws a route in XYZ foot coordinates. Omit profile for the XZ sample grid, defaulting to 25×25 samples across 12×12 m around the target with 0.35 m clearance."
            );
            p["navigation"]["properties"] = json!({"center":vector(2),"size":vector(2),"samples":vector(2),
                "profile":{"type":"string"},"actor":{"type":"string"},"from":vector(3),"to":vector(3),
                "ceiling":{"type":"number"},"budget":{"type":"integer","minimum":1,"maximum":65536},
                "radius":{"type":"number","minimum":0,"maximum":5},"path":{"type":"array","items":vector(2),"minItems":2,"maxItems":2}});
            p["xray"]["description"] = json!("Draw hidden edges and strokes at full intensity.");
            p["shadowHighlight"] = json!({
                "type": "object",
                "additionalProperties": false,
                "description": "Filter world-space AABB bounds drawn by the shadowCasters overlay to a matching rowId or (cascade, asset, lod, bucket).",
                "properties": {
                    "rowId": {"type": "string", "maxLength": 256},
                    "cascade": {"type": "string", "enum": ["near", "far", "distant0", "distant1", "detail"]},
                    "asset": {"type": "string", "maxLength": 256},
                    "lod": {"type": "string", "enum": ["fine", "coarse", "foundation", "static"]},
                    "bucket": {"type": "string", "enum": ["static", "dynamic"]}
                }
            });
            for (key, default) in [("width", 640), ("height", 360)] {
                p[key] = json!({"type":"integer","minimum":64,"maximum":MAX_DIM,"default":default})
            }
            p["warmup"] = json!({"type":"integer","minimum":1,"maximum":600,"default":8});
        }
        "view.buffer" => {
            p["region"] = vector(4);
            p["region"]["description"] =
                json!("Top-left pixel corner followed by width and height.");
            p["points"] = json!({"type":"array","items":vector(2),"minItems":1,"maxItems":4096,
                "description":"Integer pixel pairs in the region. Preserves input order and repeats. Statistics use selected samples."});
            p["selection"]["enum"] = json!(["all", "covered", "subject"]);
            p["selection"]["description"] = json!(
                "Defaults to covered, or all for cost counters. Subject uses the paired sight tag."
            );
            p["samples"]["description"] = json!(
                "Request paginated rows for all matching pixels. Explicit points always return rows."
            );
            p["limit"]["maximum"] = json!(96);
        }
        "view.records" => {
            p["table"]["enum"] = json!([
                "joints",
                "bounds",
                "colliders",
                "constraints",
                "navigation",
                "path",
                "labels",
                "draws",
                "submissions",
                "actors",
                "roster",
                "contacts",
                "batches",
                "regions",
                "clusters",
                "pages",
                "visuals",
                "shadowCascades",
                "shadowCasters",
                "coverage",
                "materials",
                "assets",
                "occluders",
                "conditions"
            ]);
            p["query"]["description"] =
                json!("Case-insensitive substring filter over retained row contents.");
            p["limit"]["maximum"] = json!(250);
        }
        "view.sheet" => {
            p["tiles"] = json!({"type":"array","minItems":1,"maxItems":256,"items":{"type":"object","required":["artifact"],
                "properties":{"artifact":{"type":"string"},"label":{"type":"string","maxLength":128}}}});
            p["columns"] = json!({"type":"integer","minimum":1,"maximum":32,"default":3});
            p["tileWidth"] = json!({"type":"integer","minimum":128,"maximum":4096,"default":384});
        }
        _ => {}
    }
}

pub(crate) fn example(name: &str, m: &mut Value) {
    match name {
        "view.arm" => {
            m["samples"]=json!([{"seconds":0,"eye":[3,2,0],"target":[0,1,0]},
                {"seconds":0.1,"eye":[3,2,1],"target":[0,1,1]}]);
        }
        "view.diagnose" => {
            m["entity"] = json!("pilot");
            m["tick"] = json!(42);
            m["camera"] = json!({"eye":[0.85,1.61,4.34],"target":[0,1.078,0],"fov":32});
            m["passes"] = json!(["color", "ids", "depth", "normals", "cost", "wireframe"]);
            m["overlays"] = json!(["bounds", "skeleton", "joints", "colliders", "navigation"]);
        }
        "view.buffer" => {
            m["artifact"] = json!("<buffers.context.sight>");
            m["points"] = json!([[320, 180], [320, 225]])
        }
        "view.records" => {
            m["table"] = json!("joints");
            m["limit"] = json!(12)
        }
        "view.sheet" => {
            m["tiles"] = json!([{"artifact":"<context-color>","label":"Context"},{"artifact":"<isolated-color>","label":"Isolated"}]);
            m["columns"] = json!(2)
        }
        _ => {}
    }
}
