//! `guide model` and its topics. The function list is the same text that the
//! recipe language ships with, so the two cannot drift apart.
use super::{game, inspect, pictures};
use crate::kernel::recipe::{API, EXAMPLES};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::OnceLock};

const OWN: &str = include_str!("guide.md");
/// What `guide` lists. The first is the way in. Each recipe in `EXAMPLES` is a
/// topic too, as `model example rifle`.
pub const TOPICS: &[&str] = &[
    "model", "model api", "model workflow", "model shapes", "model edges", "model placing", "model joints", "model reach", "model materials", "model shading", "model coats", "model checks",
    "model levels", "model baking", "model export", "model library", "model together",
    "model weapons", "model vehicles", "model driving", "model furniture", "model buildings", "model characters", "model creatures", "model examples",
];

/// What somebody means who searches for a thing to make.
pub fn search_words(phrase: &str, words: &[&str]) -> &'static [&'static str] {
    let has = |any: &[&str]| words.iter().any(|w| any.contains(w));
    let craft = [
        "modeling", "modelling", "modeler", "sculpt", "mesh", "cad", "3d", "prop", "props", "furniture", "object", "chamfer", "bevel", "hinge", "csg", "boolean", "recipe",
        "parametric",
    ];
    // Making a model cheap is about any model, not only one from a recipe.
    let cheap = ["lod", "lods", "decimate", "decimation", "simplify", "simplification", "reduce", "reduction", "lowpoly", "low-poly", "polycount", "hausdorff", "chamfer distance"];
    if has(&cheap) || phrase.contains("level of detail") || phrase.contains("levels of detail") {
        return &["model.levels", "model.compare", "model levels"];
    }
    let baked = ["bake", "baking", "baked", "normalmap", "highpoly", "high-poly", "curvature", "cage"];
    if has(&baked) || phrase.contains("normal map") || phrase.contains("high poly") || phrase.contains("ambient occlusion map") {
        return &["model.bake", "model.levels", "model baking"];
    }
    let faults = ["lint", "clipping", "clips", "interpenetrate", "interpenetration", "penetration", "z-fighting", "zfighting", "flicker", "flickers", "floating"];
    if has(&faults) && (has(&["scene", "model", "models", "props", "prop", "level", "mesh", "meshes"]) || phrase.contains("each other")) {
        return &["scene.lint", "scene.audit", "model.inspect", "model lint"];
    }
    // An export of the game is another thing.
    if has(&["meshopt"]) || has(&["export", "exporting"]) && has(&["model", "models", "mesh", "glb", "gltf"]) {
        return &["model.export", "model.levels", "model export"];
    }
    let photo = ["photo", "photograph", "resection", "camera pose", "matchmove"];
    if has(&photo) && (has(&craft) || has(&["model", "camera", "match", "reference"])) || phrase.contains("camera pose") {
        return &["model.camera", "model.inspect", "model.build", "model workflow"];
    }
    let make = ["make", "create", "build", "design", "generate"];
    let thing = ["model", "models", "asset", "shape", "chair", "table", "door", "weapon", "tool", "machine"];
    if phrase.starts_with("model ") || has(&craft) || has(&make) && has(&thing) {
        &["model.build", "model.inspect", "model.camera", "model.parts", "model.export", "model.levels", "model.bake", "model.compare", "model", "recipe"]
    } else {
        &[]
    }
}

/// The text under a `## ` heading, without the heading.
fn section(text: &'static str, name: &str) -> Option<&'static str> {
    let start = text.find(&format!("\n## {name}\n"))? + name.len() + 5;
    let rest = &text[start..];
    Some(rest[..rest.find("\n## ").unwrap_or(rest.len())].trim())
}
fn topics() -> &'static BTreeMap<String, String> {
    static ALL: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    ALL.get_or_init(|| {
        let join = |first: &str, names: &[&str]| {
            let mut out = first.to_owned();
            for name in names {
                out += &format!("\n\n## {name}\n\n{}", section(API, name).unwrap_or_default());
            }
            out.trim_start().to_owned()
        };
        let own = |name: &str| section(OWN, name).unwrap_or_default().to_owned();
        let lines = |name: &str, keep: &[&str]| {
            let text = section(API, name).unwrap_or_default();
            text.lines().filter(|l| keep.iter().any(|k| l.contains(k))).collect::<Vec<_>>().join("\n")
        };
        let list = EXAMPLES.iter().map(|e| format!("- `{}` {}", e.name, e.about())).collect::<Vec<_>>().join("\n");
        let recipes = EXAMPLES.iter().map(|e| (format!("model example {}", e.name.replace('_', " ")), e.source.to_owned()));
        let written = [
            ("model weapons", own("weapons")),
            ("model vehicles", own("vehicles")),
            ("model furniture", own("furniture")),
            ("model buildings", own("buildings")),
            ("model characters", own("characters")),
            ("model creatures", own("creatures")),
            ("model examples", format!("Finished recipes to read and to change. Read one with `guide \"model example {}\"`. Copy its way of working, not its shapes.\n\n{list}", EXAMPLES[0].name)),
            ("model", OWN[..OWN.find("\n## ").unwrap_or(OWN.len())].trim().to_owned()),
            ("model api", API.trim().to_owned()),
            ("model driving", own("driving")),
            ("model workflow", own("workflow")),
            ("model passes", own("passes")),
            ("model shading", own("shading")),
            ("model coats", own("coats")),
            ("model checks", own("checks")),
            ("model reach", own("reach")),
            ("model lint", own("lint")),
            ("model linkage", own("linkage")),
            ("model levels", own("levels")),
            ("model baking", own("baking")),
            ("model export", own("export")),
            ("model library", own("library")),
            ("model together", own("together")),
            ("model shapes", join("Solids, outlines and the methods every shape has. Metres, Y up, front is -Z.", &["solids", "outlines", "shape"]) + "\n\nIn `sweep` the outline's x points to the right of the path and its y up, looking along it. `rect(0.1, 0.02)` on a level path is a strip lying flat, 0.1 wide and 0.02 thick. Swap the numbers to stand it on edge. On a path that starts straight up, x stays on the model's x, so the strip's wide side faces front."),
            (
                "model edges",
                format!(
                    "Bevels and shells select edges and surfaces by name, never by number, so a selection survives later changes. `model.inspect {{id, what: \"surfaces\", part}}` lists the names a built part has, with the length and angle of every edge.\n\n{}\n\n`curve` in words. An outside corner loses material: 0 cuts it off flat, 1 leaves it round like a pebble, -1 takes a hollow quarter pipe out of it. An inside corner, where a wall meets a floor, gains material: 0 is a flat ramp, 1 a smooth fillet that runs out along both, like putty drawn with a finger, and -1 a raised bead, like a rod laid in the corner. So a fillet is `bevel(\"concave\", 0.01, {{ curve: 1 }})`.\n\nBevel the big shape before cutting small holes in it, then bevel the rim of the hole by the cut's label: `body.cut(tool, \"bore\").bevel({{ between: [\"top\", \"bore\"] }}, 0.002)`. A bevel must be narrower than the faces beside it. `segments: 1` is a flat chamfer.",
                    lines("shape", &["bevel(", "Edges:", "Surfaces:", "shell("])
                ),
            ),
            ("model placing", join("Say where things sit instead of adding up numbers.", &["placing"])),
            (
                "model joints",
                format!(
                    "{}\n\nLimits are measured from the pose you model in, and turn right-handed about the axis: about `y`, a positive angle turns the front (-Z) toward the left (-X). Draw both ends with `poses`. A ball's number leans it about x, from `-lean` to `lean`. To lean another way give a clip `rotate: [x, 0, z]`.\n\n`screw({{ axis: \"y\", at: neck.at(\"top\"), pitch: 0.004, limits: [0, 1800] }})` turns five times and climbs 20 mm. Its value is degrees, which may pass 360. Physics has no screw, so a placed one is a hinge and a slider with a small body between them, and the `script` that `model.build` returns links them every tick. Turn it with `turnScrews(f, state, {{ \"door_1.cap\": 3 }})`, in radians a second. That costs a body, a joint and a tick of delay, and pushing it along does not turn it.\n\nIn a clip, a part without a joint turns about the pivot of the nearest jointed part above it, or about [0, 0, 0], not about its own middle: x first, then y, then z, each about the model's axes. Give it a joint to turn it in place. Joints that move together, such as two leaves, gears, a lever and what it lifts, say so with `follows`: `guide \"model linkage\"`. A placed model with joints plays no clip, so a part that only a clip moves, such as a chain on a cap, stays where it is. Give it a joint or make it a child of what it goes with. The checks move every joint through its range and report what it hits.\n\n`model.build {{…, place: {{as: \"door_1\", at: [0, 0, 2]}}}}` adds it to the scene. Parts that cannot move against each other become one body. The base is static unless `fixed: false`. Joints are named `door_1.<part>`: read `f.joint(\"door_1.leaf\").angle` in radians, or `.travel` in metres (`f.joints[\"door_1.leaf\"]` in a project without `play.sdk`). Move a joint with its own motor or spring, returned from `step`: `joints: {{\"door_1.leaf\": {{motorSpeed: 1.5, maxTorque: 20}}}}` turns it, `{{motorSpeed: 0, maxTorque: 20}}` holds it still and `{{spring: {{stiffness: 12, damping: 1.6, rest: 1.2}}}}` brings it to an angle and keeps it there (add `maxTorque: 0` when the joint `holds`). A slider takes `maxForce` in place of `maxTorque`, and its `rest` is in metres. Pushing the body with `actors: {{\"door_1.leaf\": {{torque: [0, 5, 0]}}}}` is for blows and wind. For a motor or a spring that is there from the start, add `physics: {{motorSpeed: 1, maxTorque: 20}}` or `physics: {{spring: {{stiffness: 6, damping: 1.2}}}}` to the joint, in radians and newton metres. A joint that would sag under gravity, and a slider that nothing holds, rubs enough to stay put unless `physics` says otherwise, so a script must push harder than `holds`. A body weighs its volume times what its material does: the preset tells, or else a word in the material's name. `weighs` in the answer says which. Parts count as solid, so for sheet metal or something hollow say what the real thing weighs: `part(\"door\", shape, {{ mass: 32 }})`, in kilograms at the size you model it. A `Body.mass` set in the scene goes before both.\n\nPlace it again, with only `as`, after a rebuild that changes shapes or joints. What you set in the scene since stays, and a notice says where the recipe disagrees.",
                    lines("model", &["part(name", "Joints:", "`reach:", "`at` is", "sockets", "`collider`", "clip("])
                ),
            ),
            ("model materials", join(
                "Pictures show colors as the player's screen does, in the sun of a new project. Lamps of another color or a dark room change them there, so light the scene better instead of recoloring the model. Metal has no color but what it mirrors: `place` gives an empty scene a reflection probe. Elsewhere add one as large as the room to `environment.reflectionProbes`, or a sky image. What is seen through casts no shadow (glass, or `opacity` under 0.6) unless `shadow: true`.",
                &["materials"],
            ) + "\n\n## sizes\n\n" + &crate::kernel::finish::motif::sizes() + "\n\n## layers\n\n" + &own("layers") + "\n\n## shared\n\n" + &own("shared")),
        ];
        written.into_iter().map(|(name, text)| (name.to_owned(), text)).chain(recipes).collect()
    })
}

/// `model shapes`, `model.shapes` and `model/shapes` are the same topic.
pub fn read(topic: &str) -> Option<&'static str> {
    let name = topic.trim().to_ascii_lowercase().replace(['.', '/', '-', '_'], " ");
    let name = if name == "model example" { "model examples" } else { &name };
    // `model.build` and `model.inspect` are commands, described elsewhere.
    topics().get(name).map(String::as_str)
}

pub fn schema(op: &str, root: &mut Value) {
    let p = &mut root["properties"];
    if p.get("look").is_some() {
        p["look"]["enum"] = json!(game::LOOKS);
        p["trace"] = engine::path_trace::settings();
        if let Some(own) = p["trace"]["properties"].as_object_mut() {
            own.remove("points");
            own["denoise"]["default"] = json!(true);
        }
    }
    let mut say = |key: &str, text: &str| {
        if p.get(key).is_some() {
            p[key]["description"] = json!(text);
        }
    };
    say("id", "Asset ID of the model.");
    say("views", "Names (hero, front, back, left, right, top, bottom) or {view | azimuth, elevation | eye:[x,y,z], target:[x,y,z], fov, roll, aspect or size:[w,h], focus:[parts or bones] or {at:[x,y,z] or a surface or socket, size}, pose:{part:value, bone:[x,y,z]}, clip and time in seconds, section:{axis,at}, wireframe, label}. [] draws nothing.");
    say("poses", "Joint values to draw, in degrees or metres: [{door:90}]. A bone takes degrees about x, y and z: [{arm_right:[0,0,60]}], or a place to aim, look or reach at: [{forearm_right:{reach:[x,y,z], pole:[x,y,z]}}].");
    say("reference", "{path | artifact, view | camera, pose}: lay a picture's outline over the same view. With the camera that model.camera found, the photograph itself lies over the model, and only what its frame shows is scored.");
    say("place", "{as, at:[x,y,z], turn, clip, fixed, drive}: scene entities with colliders and working joints, or a character capsule for a model with bones. drive:true makes a car the player can drive, with keys and a camera. Settings such as {bounce:5, top:4} do too (guide \"model driving\").");
    say("look", "game: the pictures come from the game's own renderer, as players will see the model. quick, the default: a fast preview that also draws sections, wireframes and marks. traced: light followed exactly through the same stage, for glass, bounced light and final pictures. It takes from seconds to minutes.");
    say("passes", "What to draw of each view instead of the picture, in one sheet: beauty, geomNormals, normals, tangents, bitangents, tangentSign, uv, uvChecker, backfaces, position, albedo, roughness, metallic, ao or matcap. With look game or traced also depth, ids, direct, indirect, emission and more, or \"all\". Guide \"model passes\" finds one by the problem.");
    say("pass", "One of passes.");
    say("trace", "Settings of the traced pictures. Without them 256 samples and denoise, and 30 seconds a picture at most unless it runs in the background. The answer's traced.notTraced names what was left out.");
    say("background", "Draw the traced pictures as a job: job.wait and job.status show how far they are and return them, job.cancel stops them. model.inspect and model.compare need a requestKey for it.");
    if op == "model.camera" {
        say("path", "The photograph, a PNG, JPEG or WebP inside the project. With it the answer has a picture of what was given and what was found.");
        say("artifact", "The photograph as an evidence ID, in place of path.");
        say("size", "[width, height] of the picture in which you counted the pixels, if that was not the photograph at its own size.");
        say("points", "[{pixel:[x,y], at:[x,y,z] or a socket, part or surface, name?}]: pixels from the top left corner and the place on the thing in metres, Y up, front at -Z. null in at stands for a number to be found. Six or more, spread in depth.");
        say("circles", "[{center:[x,y,z] or a name, axis:\"y\", radius, on:[[x,y], …]}]: a rim and points along its image, five or more. The part that is hidden may be missing. Leave radius out to have it found.");
        say("lengths", "[{between:[name, name], length}]: metres between two of the points, for places that are not known.");
        say("fov", "Degrees from the top of the picture to the bottom, if known.");
        say("id", "The model whose sockets, parts and surfaces the names mean.");
    } else if op == "model.parts" {
        say("query", "Words to look for, such as \"door handle\".");
        say("library", "Only this library.");
        say("entry", "One entry in full, such as \"stock.hinge\".");
        say("path", "A library file in the project that is not installed yet.");
        say("params", "Values to try, with entry.");
        say("source", "Also return the entry's code.");
    } else if op == "model.export" {
        say("path", "A .glb beneath the project's dist folder.");
        say("replace", "Write over a file that is already there.");
        say("budget", "{triangles, vertices, bytes, materials, bones, maxTexture}: the most that the file may hold. If it holds more, nothing is written and the error says by how much and what costs most. Images with a side longer than maxTexture are halved instead, in the file only. No limits without it. Guide \"model export\" has some to start with.");
        say("compress", "true packs meshes and clips, for programs that read EXT_meshopt_compression and KHR_mesh_quantization.");
        say("tangents", "true writes them for every surface with texture coordinates, false for none. Without it those with a map of normals get them.");
        say("level", "Write one level alone. 0 is the model itself. An imported model always goes out with one.");
        say("levels", "false leaves the cheaper versions out of the file.");
    } else if op == "scene.lint" {
        p["kinds"]["items"] = json!({"enum":crate::lint::Kind::ALL.map(crate::lint::Kind::name)});
        let mut say = |key: &str, text: &str| p[key]["description"] = json!(text);
        say("run", "A run to look at instead of the scene at rest. It needs its own steps first: run.start, run.step.");
        say("ticks", "[from, to] or [from, to, step] of the run. Without it 60 moments spread over all of it.");
        say("kinds", "Only these. built lists fixed things that stand in each other, which is otherwise only counted. collider and coarse look only when named.");
        say("allow", "Pairs that are meant to be in each other: [[\"nozzle\", \"hearth\"], [\"rope*\", \"*\"]], by entity, placement or asset.");
        say("near", "Also tell where something that moves passes something else with a smaller gap than this, in millimetres.");
        say("limit", "Findings in the answer, 20 without it.");
        say("save", "Keep the findings under this name.");
        say("against", "Tell only what is new or worse than under this name, and count what is solved.");
        say("pictures", "true, or how many: a sheet with the worst pairs, the place marked.");
    } else if op == "model.levels" {
        say("levels", "From fine to coarse, up to 8: a number of triangles, or {triangles, error, maps, shell}, where error is in metres and whichever is met first ends the level, and maps: true bakes the finest level into textures of its own for this one. shell: true wraps the model in one closed surface for it, false keeps its parts, and without it the nearer of the two is taken. The last one is always in memory, so make it small.");
        say("hull", "Also fit simple collision shapes: \"convex\", \"compound\", or the settings of geometry.fit.");
    } else if op == "model.mesh" {
        say("mesh", "{positions, triangles, normals?, tangents?, uvs?, colors?, joints?, weights?, materials?, hard?, crease?}: flat lists or small ones, in metres, Y up. See guide \"model levels\".");
        say("pieces", "Several of them: [{name, mesh}].");
        say("materials", "[{name, color, roughness, metallic}], as material() in a recipe. The lists in the mesh count them from 0.");
        say("joints", "[{name, parent, head:[x,y,z]}] for a mesh with weights, parents first.");
        say("levels", "Cheaper versions, as in model.levels.");
    } else if op == "model.compare" {
        say("high", "The detailed model: an ID, {id, level, revision}, or {mesh: {positions, triangles, normals, uvs, …}}.");
        say("low", "The cheap one, in the same way. {level: 1} means a level of the same model.");
        say("pixels", "How large the model is on the screen, corner to corner. `good` then says whether low will do.");
        say("samples", "Places to measure on each of the two. 40000 without it.");
        say("seed", "Another number measures at other places.");
        say("views", "What to draw, up to 8 rows of high, low and the map of the distance: names or views as in model.inspect. Without it three sides and the worst place. [] draws nothing.");
        say("heatTo", "Metres at the dark end of the map. Set it to compare several maps with each other.");
    } else if op == "model.bake" {
        p["size"]["enum"] = json!([512, 1024, 2048, 4096]);
        p["maps"]["items"] = json!({"enum":["normal", "albedo", "roughness", "metallic", "emission", "occlusion", "ao"]});
        p["files"]["items"] = json!({"enum":crate::kernel::bake::Map::ALL.map(|m| m.0)});
        p["to"]["enum"] = json!(["maps", "vertices"]);
        p["uv"]["enum"] = json!(["new", "keep"]);
        let mut say = |key: &str, text: &str| p[key]["description"] = json!(text);
        say("id", "Asset ID of the result: a new one, or that of the cheap model to change it in place.");
        say("high", "The detailed model: an ID, {id, level, revision} or {mesh: {positions, triangles, …}}, or a list of up to 8. They stand where they are, so they must lie over the cheap one.");
        say("low", "The cheap model, in the same way. A mesh in lists may have materials and joints as in model.mesh, and uv names the set of coordinates to use.");
        say("size", "Texels along each side of the maps. 1024 without it.");
        say("maps", "What to take from the detailed model. All but ao without it. What is not named stays as the cheap model has it. ao is the shade that the shape of the detailed model throws on itself.");
        say("files", "Maps to write as pictures beside the model, for shaders of your own: curvature, cavity, thickness, height, position, bentNormal, objectNormal and any other.");
        say("to", "vertices: colours at the corners of the mesh and no textures, for maps albedo and ao.");
        say("slots", "Names of materials of the cheap model that get maps. The others keep theirs. All opaque ones without it.");
        say("uv", "new: lay the cheap model out again, on one image. keep: use its own texture coordinates. Without it they are kept if they fit on an image.");
        say("extrude", "How far outside the cheap surface the rays start, in metres. Without it each place gets what the gap there needs.");
        say("reach", "How far inside the cheap surface the rays still look, in metres.");
        say("far", "For ao: nothing further away than this shades a place, in metres.");
        say("rays", "For ao and thickness: rays for each texel. 64 without it.");
        say("match", "false lets every part of the cheap model show any part of the detailed one. Without it, parts with equal names go together if all have a partner.");
        say("views", "What to draw, up to 8 rows of detailed, cheap and the map of the distance: names or views as in model.inspect. Without it two sides and the places where most rays failed. [] draws nothing.");
    } else if op == "model.build" {
        say("update", "true or library names: use the newest version of these libraries. Without it a model keeps the version it was built with.");
        say("source", "The recipe. See guide \"model api\". Omit source and path to rebuild the stored one.");
        say("path", "A recipe file inside the project, instead of source.");
        say("params", "Values for the recipe's params(). null returns one to its default.");
        say("only", "Draw just these parts and save nothing.");
        say("restore", "{part, revision}, or a list: bring back one part as it was. Without revision it follows the recipe again.");
        say("strict", "Refuse to save a model whose checks found a problem.");
        p["quality"]["enum"] = json!(["draft", "standard", "high", "ultra"]);
    } else {
        say("part", "Part to describe or measure from.");
        say("at", "[x,y,z] in metres: with what walls and a part, the thickness at the nearest surface point.");
        say("to", "Measure the distance or overlap to this part.");
        say("from", "Earlier revision to compare with.");
        say("section", "Cut plane: {axis,at} or {point,normal}. The side the normal points to is removed.");
        say("pose", "Joint values while measuring.");
        say("layer", "Draw one layer of a layered material alone: \"coat\", or \"barrel.coat\" when two materials have one. \"barrel.base\" is what lies under all of them.");
        say("mask", "Draw in white where a layer lies, or a mask of the shape: edges, corners, cavities, height or slope.");
        p["what"]["enum"] = json!(inspect::VIEWS);
    }
}
pub fn example(op: &str, request: &mut Value) {
    if op == "model.parts" {
        request["entry"] = json!("stock.hinge");
        return;
    }
    if op == "model.camera" {
        request["size"] = json!([1024, 768]);
        request["points"] = json!([
            {"pixel":[765, 547],"at":[-0.3, 0, -0.2]}, {"pixel":[386, 683],"at":[0.3, 0, -0.2]}, {"pixel":[263, 535],"at":[0.3, 0, 0.2]},
            {"pixel":[796, 213],"at":[-0.3, 0.5, -0.2]}, {"pixel":[369, 307],"at":[0.3, 0.5, -0.2]}, {"pixel":[616, 137],"at":[-0.3, 0.5, 0.2]}
        ]);
        return;
    }
    if op == "model.export" {
        (request["id"], request["path"]) = (json!("stool"), json!("dist/models/stool.glb"));
        return;
    }
    if op == "model.compare" {
        (request["high"], request["low"], request["pixels"]) = (json!("rock"), json!({"level":1}), json!(300));
        return;
    }
    if op == "model.bake" {
        (request["id"], request["high"], request["low"]) = (json!("statue_game"), json!("statue"), json!("statue_low"));
        return;
    }
    if op == "model.mesh" {
        request["id"] = json!("wedge");
        request["mesh"] = json!({"positions":[0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1],"triangles":[0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3]});
        request["materials"] = json!([{"name":"steel","color":"#8a8f98","metallic":1,"roughness":0.4}]);
        return;
    }
    if op == "model.levels" {
        (request["id"], request["levels"]) = (json!("rock"), json!([4000, {"triangles":500,"error":0.02}]));
        return;
    }
    request["id"] = json!("stool");
    if op == "model.build" {
        request["source"] = json!("const seat = cylinder(0.17, 0.03).bevel(\"all\", 0.006).at([0, 0.45, 0])\npart(\"seat\", seat)\npart(\"legs\", cylinder(0.014, 0.44).at([0.11, 0.22, 0]).ring(3), { parent: \"seat\" })");
        request["views"] = json!(["hero", pictures::VIEWS[1]]);
    } else {
        request["what"] = json!("surfaces");
        request["part"] = json!("seat");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_example_recipe_builds() {
        let mut a = json!({});
        example("model.build", &mut a);
        let doc = crate::kernel::recipe::run(a["source"].as_str().unwrap(), &Default::default()).unwrap();
        let (model, _) = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap();
        assert_eq!(model.parts.len(), 2);
    }
    #[test]
    fn the_example_photograph_has_a_camera() {
        use crate::kernel::photo::{Problem, Spot, solve};
        let mut a = json!({});
        example("model.camera", &mut a);
        let get = |v: &Value| serde_json::from_value::<Vec<f64>>(v.clone()).unwrap();
        let spots = a["points"].as_array().unwrap().iter().map(|p| Spot { pixel: glam::DVec2::from_slice(&get(&p["pixel"])), at: get(&p["at"]).try_into().map(|a: [f64; 3]| a.map(Some)).unwrap() }).collect();
        let s = solve(&Problem { size: glam::DVec2::from_slice(&get(&a["size"])), spots, ..Problem::default() }).unwrap();
        assert!(s.open.is_none() && s.mean < 0.6, "{s:?}");
    }
    /// The steps of the topic, one after another, make one animal.
    #[test]
    fn the_steps_for_a_creature_build_one() {
        let steps: Vec<&str> = section(OWN, "creatures").unwrap().split("```js\n").skip(1).map(|s| s.split("```").next().unwrap()).collect();
        let coats: String = ["fur", "cream", "orange"].iter().map(|n| format!("const {n} = material(\"{n}\", {{ color: \"#806040\" }})\n")).collect();
        let doc = crate::kernel::recipe::run(&(coats + &steps.join("\n")), &Default::default()).unwrap();
        let (model, _) = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap();
        assert_eq!((model.parts.len(), model.materials.len(), model.clips.len()), (1, 4, 1));
        // Every color of the coat shows, and the checks miss only the feet.
        let worn: std::collections::BTreeSet<_> = model.parts[0].solid.surfaces.iter().filter_map(|s| s.material).collect();
        assert_eq!(worn.len(), 4);
        let report = crate::kernel::check::check(&model, &doc);
        assert!(report.findings.iter().all(|f| f.code == "off_ground"), "{:#?}", report.findings);
    }
    #[test]
    fn the_ram_of_the_guide_follows_its_arm() {
        let source = section(OWN, "reach").unwrap().split("```js\n").nth(1).unwrap().split("```").next().unwrap();
        let doc = crate::kernel::recipe::run(source, &Default::default()).unwrap();
        let (model, _) = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap();
        assert_eq!(model.parts.iter().filter(|p| p.reach.is_some()).count(), 2);
        let report = crate::kernel::check::check(&model, &doc);
        // Nothing holds the post, which a yard would.
        assert!(report.findings.iter().all(|f| f.code == "tips_over"), "{:#?}", report.findings);
    }
    #[test]
    fn the_door_of_the_guide_opens_both_its_leaves() {
        let source = section(OWN, "linkage").unwrap().split("```js\n").nth(1).unwrap().split("```").next().unwrap();
        let doc = crate::kernel::recipe::run(source, &Default::default()).unwrap();
        let (model, _) = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap();
        let open = model.world(&[("left".to_owned(), 1.5)].into());
        let middle = |name: &str| { let i = model.find(name).unwrap(); let b = model.parts[i].solid.bounds().unwrap(); open[i].transform_point3((b.min + b.max) * 0.5) };
        // Both swing to the front, as far as each other.
        assert!(middle("left").z < -0.4 && (middle("left") * glam::DVec3::new(-1., 1., 1.)).distance(middle("right")) < 1e-9);
        let report = crate::kernel::check::check(&model, &doc);
        assert!(report.findings.is_empty(), "{:#?}", report.findings);
    }
    #[test]
    fn every_example_can_be_listed_and_read() {
        let list = read("model examples").unwrap();
        assert_eq!(read("model example"), Some(list));
        for e in EXAMPLES {
            assert!(list.contains(&format!("- `{}` {}", e.name, e.about())), "{}", e.name);
            assert_eq!(read(&format!("model example {}", e.name)), Some(e.source));
        }
        assert!(read("model example unicorn").is_none());
        // The guides point only at recipes that exist.
        for (_, rest) in OWN.match_indices("`model example ").map(|(i, m)| OWN.split_at(i + m.len())) {
            let name = rest.split('`').next().unwrap();
            assert!(EXAMPLES.iter().any(|e| e.name == name), "{name}");
        }
    }
    #[test]
    fn every_topic_has_a_body_and_the_first_one_names_them_all() {
        let first = read("model").unwrap();
        for t in TOPICS {
            let body = read(t).unwrap();
            assert!(body.len() > 400, "{t}: {body}");
            assert!(*t == "model" || first.contains(&format!("`{t}`")) || first.contains(&format!("\"{t}\"")), "{t}");
        }
        for t in ["model weapons", "model vehicles", "model furniture", "model buildings", "model characters"] {
            assert!(read(t).unwrap().chars().count() < 2200, "{t} is too long to read before every model");
        }
        // This one leads through a whole build, so it may be longer.
        assert!(read("model creatures").unwrap().chars().count() < 5500);
        assert_eq!(read("model.shapes"), read("model shapes"));
        assert!(read("model.build").is_none() && read("model sheep").is_none());
        for word in ["bevel(", "Edges:", "between"] {
            assert!(read("model edges").unwrap().contains(word), "{word}");
        }
        for word in ["hinge(", "slider(", "`collider`"] {
            assert!(read("model joints").unwrap().contains(word), "{word}");
        }
    }
}
