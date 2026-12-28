//! `guide fluid` and its topics, all in guide.md.
use super::{QUALITIES, WHAT, channel_names, views::VIEWS};
use serde_json::{Value, json};

const TEXT: &str = include_str!("guide.md");
/// What `guide` lists. The first is the way in.
pub const TOPICS: &[&str] = &["fluid", "fluid api", "fluid smoke", "fluid fire", "fluid explosions", "fluid loops", "fluid models", "fluid games", "fluid checks"];

pub fn search_words(phrase: &str, words: &[&str]) -> &'static [&'static str] {
    let own = ["smoke", "fire", "flame", "flames", "explosion", "explosions", "steam", "campfire", "chimney", "fireball", "soot", "plume", "volumetric", "gas", "simulation", "simulate"];
    if phrase.starts_with("fluid ") || words.iter().any(|w| own.contains(w)) { &["fluid.build", "fluid.inspect", "fluid.bake", "fluid"] } else { &[] }
}
/// `fluid api`, `fluid.api` and `fluid/api` are the same topic.
pub fn read(topic: &str) -> Option<&'static str> {
    let name = topic.trim().to_ascii_lowercase().replace(['.', '/', '-', '_'], " ");
    if name == "fluid" {
        return Some(TEXT[..TEXT.find("\n## ").unwrap_or(TEXT.len())].trim());
    }
    let name = TOPICS.iter().find(|t| **t == name)?.strip_prefix("fluid ")?;
    let start = TEXT.find(&format!("\n## {name}\n"))? + name.len() + 5;
    let rest = &TEXT[start..];
    Some(rest[..rest.find("\n## ").unwrap_or(rest.len())].trim())
}
pub fn schema(op: &str, root: &mut Value) {
    let names: Vec<&str> = VIEWS.iter().map(|v| v.0).collect();
    let p = &mut root["properties"];
    let mut say = |key: &str, text: String| {
        if p.get(key).is_some() {
            p[key]["description"] = json!(text);
        }
    };
    say("id", "Name of the fluid in the project.".into());
    say("views", format!("Names ({}) or {{azimuth, elevation, zoom, at:[x,y,z], label}}. [] draws nothing.", names.join(", ")));
    say("moments", "Times in seconds, such as [0.5, 1, 2], or how many to spread over the whole.".into());
    say("channels", "What to show of the gas: beauty as a camera sees it, or a field in colors with its highest value. slice cuts through the middle and shows the bricks.".into());
    say("waitMs", "How long to wait for the simulation. After that the answer names a job, and job.wait returns the pictures. Default 60000.".into());
    say("background", "Return the job at once. job.status and job.wait with a short timeoutMs say how far it is.".into());
    match op {
        "fluid.bake" => {
            say("license", "Asset license, up to 4096 UTF-8 bytes. Keeps the previous license on a rebake. Defaults to MIT on a new asset.".into());
            say("author", "Asset author, up to 256 UTF-8 bytes. Keeps the previous author on a rebake. Defaults to this project on a new asset.".into());
            say("as", "Asset ID. Defaults to ID-film or ID-volume. Baking to the same name replaces it.".into());
            say("entity", "Attach the Emitter or Gas component to this entity, creating it if necessary.".into());
            say("position", "Where in the scene the recipe's origin goes, for `entity`. The emitter may sit above that, see `place` in the answer.".into());
            say("light", "false puts no lamp beside the emitter of `entity`.".into());
            say("view", format!("The side it is filmed from: a name ({}) or {{azimuth, elevation}}. From the front at the height of the gas by default.", names.join(", ")));
            say("hide", "true leaves out the gas that colliders hide from `view`, such as the smoke inside a house, and puts the emitter before them. Such a film fits views from about there.".into());
            say("frames", "Pictures in the film, 64 by default and 128 for more than 5 s. The particle blends each into the next.".into());
            say("ease", "From 1 to 8, for what does not loop. Above 1 the start gets more pictures than the end, 1.5 to 2 for an explosion. The film keeps its true speed. Default 1.".into());
            say("size", "Edge of the whole sheet in pixels at the most, 2048 by default.".into());
            say("maxBytes", format!("Packed budget in bytes. Films default to {} MiB and shrink to fit. Volumes default to a limit of {} MiB.", super::bake::BYTES >> 20, world::gas::MAX_PACKED >> 20));
            say("holdFrom", "Repeat this solver pose at earlier times of a complete one-shot volume.".into());
            p["volumeEdge"] = json!({
                "type":"integer","enum":[24,32,48],
                "description":"Bake a camera-enterable Gas volume with this many samples per side, including the clear rim."
            });
            p["heatRange"] = json!({
                "type":"array","minItems":2,"maxItems":2,
                "items":{"type":"number","minimum":0,"maximum":65504},
                "description":"For a volume, two increasing temperatures in kelvin above ambient."
            });
            p["size"]["enum"] = json!(super::bake::EDGES);
            p["view"] = json!({"description":p["view"]["description"],"anyOf":[{"type":"string","enum":names},{"type":"object"}]});
            return;
        }
        "fluid.export" => {
            say("asset", "A film that fluid.bake made.".into());
            say("path", "The picture beneath dist, such as dist/fire.png. The description gets the same name with .json.".into());
            say("replace", "Write over other files of these names.".into());
            return;
        }
        _ => {}
    }
    if op == "fluid.build" {
        say("source", "The recipe. See guide \"fluid api\". Omit source and path to run the stored one again.".into());
        say("path", "A recipe file inside the project, instead of source.".into());
        say("params", "Values for the recipe's params(). null returns one to its default.".into());
        say("quality", "draft doubles the size of a cell and takes a tenth of the time, high halves it and takes more than ten times as long.".into());
        p["quality"]["enum"] = json!(QUALITIES.iter().map(|q| q.0).collect::<Vec<_>>());
    } else {
        p["what"]["enum"] = json!(WHAT);
    }
    p["channels"]["items"] = json!({"type":"string","enum":channel_names()});
    if let Some(m) = p["moments"].as_object_mut() {
        m.remove("type");
        m.insert("anyOf".into(), json!([{"type":"integer","minimum":1},{"type":"array","items":{"type":"number","minimum":0}}]));
    }
}
pub fn example(op: &str, request: &mut Value) {
    if op == "fluid.export" {
        request["asset"] = json!("chimney-film");
        request["path"] = json!("dist/chimney.png");
        return;
    }
    request["id"] = json!("chimney");
    if op == "fluid.bake" {
        request["entity"] = json!("chimney-smoke");
        request["position"] = json!([2, 5.5, 0]);
        return;
    }
    if op == "fluid.build" {
        request["source"] = json!("fluid({ cell: 0.04, seconds: 3 })\nsource(\"smoke\", sphere(0.2).at(0, 0.3, 0), { smoke: 1, heat: 250, velocity: [0, 1.5, 0] })\nwind([0.4, 0, 0])");
        request["moments"] = json!([1, 2, 3]);
    } else {
        request["channels"] = json!(["temperature", "velocity"]);
        request["moments"] = json!([1, 2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bake_publishes_the_volume_options_accepted_by_the_solver() {
        let mut root = json!({"properties":{
            "as":{}, "license":{}, "author":{}, "entity":{}, "maxBytes":{}, "size":{}, "view":{},
            "volumeEdge":{"type":"integer","minimum":0},
            "heatRange":{"type":"array","items":{}},
            "holdFrom":{"type":"integer","minimum":0}
        }});
        schema("fluid.bake", &mut root);
        let p = &root["properties"];
        assert_eq!(p["volumeEdge"]["enum"], json!([24, 32, 48]));
        assert_eq!(p["heatRange"]["minItems"], 2);
        assert_eq!(p["heatRange"]["maxItems"], 2);
        assert_eq!(p["heatRange"]["items"], json!({"type":"number","minimum":0,"maximum":65504}));
        assert_eq!(p["holdFrom"]["minimum"], 0);
        for (key, word) in [("license", "4096"), ("author", "256"), ("holdFrom", "volume"), ("as", "ID-volume"), ("entity", "Gas"), ("maxBytes", "24 MiB")] {
            assert!(p[key]["description"].as_str().unwrap().contains(word), "{key}");
        }
        assert_eq!(p["size"]["enum"], json!(super::super::bake::EDGES));
    }
    #[test]
    fn every_topic_has_a_text_and_the_first_one_names_them_all() {
        let first = read("fluid").unwrap();
        for t in TOPICS {
            assert!(read(t).unwrap().len() > 300, "{t}");
            assert!(*t == "fluid" || first.contains(&format!("`{t}`")), "{t}");
        }
        assert_eq!(read("fluid.api"), read("fluid api"));
        assert!(read("fluid soup").is_none());
    }
    /// Each block of code in the guide is a whole recipe.
    #[test]
    fn every_recipe_in_the_guide_runs() {
        let blocks: Vec<&str> = TEXT.split("```js\n").skip(1).map(|b| b.split("```").next().unwrap()).collect();
        assert!(blocks.len() >= 5);
        for b in blocks {
            if let Err(e) = crate::recipe::run(b, &Default::default()) {
                panic!("{e}\n{b}");
            }
        }
        let mut a = json!({});
        example("fluid.build", &mut a);
        crate::recipe::run(a["source"].as_str().unwrap(), &Default::default()).unwrap();
    }
}
