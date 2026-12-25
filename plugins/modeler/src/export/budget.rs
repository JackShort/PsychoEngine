//! What a file may hold at most. It is not written if it holds more, and the
//! answer then says by how much, and where the most is to be had.
use crate::kernel::parcel::{Cost, Receipt};
use anyhow::Result;
use engine::error::fault;
use serde_json::{Value, json};

/// Costliest things of each kind that an answer names.
const SHOWN: usize = 5;

#[derive(Default)]
pub struct Budget {
    most: Vec<(&'static str, usize)>,
    /// The longest side of an image. Larger ones are made smaller.
    pub max_texture: Option<u32>,
}
const KEYS: [&str; 5] = ["triangles", "vertices", "bytes", "materials", "bones"];

impl Budget {
    pub fn read(v: &Value) -> Result<Self> {
        const FIX: &str = "budget: {triangles: 20000, bytes: 2000000, maxTexture: 1024}";
        let mut out = Self::default();
        for (key, v) in v.as_object().into_iter().flatten() {
            let known = KEYS.iter().find(|k| *k == key);
            let Some(n) = v.as_u64().filter(|_| known.is_some() || key == "maxTexture") else {
                let why = if known.is_some() || key == "maxTexture" { format!("{key} is a whole number, not {v}.") } else { format!("There is no limit called `{key}`.") };
                return fault("bad_budget", &why, json!({"known":KEYS.iter().chain(&["maxTexture"]).collect::<Vec<_>>(),"fix":FIX}));
            };
            match known {
                Some(k) => out.most.push((k, n as usize)),
                None if (1..=16_384).contains(&n) => out.max_texture = Some(n as u32),
                None => return fault("bad_budget", &format!("maxTexture is a side of 1 to 16384 texels, not {n}."), json!({"fix":FIX})),
            }
        }
        Ok(out)
    }

    /// An error if the file holds too much.
    pub fn hold(&self, r: &Receipt, a: &Value) -> Result<()> {
        let has = |key: &str| match key {
            "triangles" => r.triangles,
            "vertices" => r.vertices,
            "bytes" => r.bytes.all,
            "materials" => r.materials,
            _ => r.bones,
        };
        let over: Vec<(&str, usize, usize)> = self.most.iter().map(|&(k, most)| (k, has(k), most)).filter(|x| x.1 > x.2).collect();
        if over.is_empty() {
            return Ok(());
        }
        let is = |key: &str| over.iter().find(|x| x.0 == key).map(|x| x.2);
        let top = |mut list: Vec<Cost>, by: fn(&Cost) -> usize| {
            list.sort_by_key(|c| std::cmp::Reverse(by(c)));
            list.truncate(SHOWN);
            list
        };
        let mut costs = json!({});
        if is("triangles").is_some() || is("vertices").is_some() {
            costs["parts"] = json!(top(r.parts.clone(), if is("triangles").is_some() { |c| c.triangles } else { |c| c.vertices }));
        }
        if is("bytes").is_some() {
            let b = &r.bytes;
            costs["bytes"] = json!({"geometry":b.geometry,"levels":b.levels,"textures":b.textures,"animation":b.animation,"other":b.other});
            costs["images"] = json!(b.images.iter().take(SHOWN).collect::<Vec<_>>());
            if costs["parts"].is_null() {
                costs["parts"] = json!(top(r.parts.clone(), |c| c.bytes));
            }
        }
        if !r.levels.is_empty() {
            costs["levels"] = json!(r.levels);
        }
        let told: Vec<String> = over.iter().map(|(k, has, most)| format!("{has} {k}, {} more than {most}", has - most)).collect();
        let rows: Vec<Value> = over.iter().map(|(k, has, most)| json!({"what":k,"has":has,"most":most,"over":has - most})).collect();
        fault("over_budget", &format!("The file would hold {}. It was not written.", told.join(", and ")), json!({"over":rows,"costs":costs,"fix":self.fix(r, a, &is)}))
    }

    /// What to try first, for each limit that is broken.
    fn fix(&self, r: &Receipt, a: &Value, is: &dyn Fn(&str) -> Option<usize>) -> String {
        let mut out = vec![];
        if is("triangles").is_some() || is("vertices").is_some() {
            let fits = |c: &Cost| is("triangles").is_none_or(|n| c.triangles <= n) && is("vertices").is_none_or(|n| c.vertices <= n);
            out.push(match r.levels.iter().position(fits) {
                Some(k) => format!("`level: {}` writes the version with {} triangles alone.", k + 1, r.levels[k].triangles),
                None => {
                    let n = is("triangles").unwrap_or(r.triangles / 2);
                    format!("Make the parts that cost most simpler, or have the engine reduce the model, with finish({{ levels: [{n}] }}) in a recipe or model.levels for any other model, and export `level: 1`.")
                }
            });
        }
        if is("bytes").is_some() {
            let b = &r.bytes;
            let edge = b.images.iter().map(|i| i.size[0].max(i.size[1])).max().unwrap_or(0);
            if b.textures >= b.geometry + b.levels && edge > 256 {
                out.push(format!("Most bytes are textures. `maxTexture: {}` in the budget halves the largest.", edge / 2));
            } else if b.levels > b.geometry / 2 && a.get("level").is_none() {
                out.push("`levels: false` leaves the cheaper versions out.".into());
            }
            if !a["compress"].as_bool().unwrap_or(false) && (b.geometry + b.levels + b.animation) * 4 > b.all {
                out.push("`compress: true` packs meshes and clips, for programs that read EXT_meshopt_compression.".into());
            }
        }
        if is("materials").is_some() {
            out.push("Give parts that look alike the same material.".into());
        }
        if is("bones").is_some() {
            out.push("Leave out bones that move little, such as single finger joints.".into());
        }
        if out.is_empty() {
            out.push("Leave out what nobody sees.".into());
        }
        out.join(" ")
    }
}
