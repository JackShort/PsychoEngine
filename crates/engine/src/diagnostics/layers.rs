//! The buffers that a preview worker leaves beside a picture, one set for each
//! view, as pictures and as retained numbers. The real-time renderer and the
//! path tracer write the same ones under the same names.
use super::{DERIVED, FLOATS, SIGHT, buffer::{self, Kind, counts}, preview, views};
use crate::store::Db;
use ::image::RgbaImage;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet}, fs, path::Path};

/// Light that the path tracer keeps apart.
const LIGHT: &[&str] = &["color", "direct", "indirect", "emission"];

/// Everything that can be asked for beside `beauty`, the picture itself.
pub fn names(traced: bool) -> Vec<&'static str> {
    if traced {
        return LIGHT.iter().chain(views::SURFACE).chain(&["depth", "ids", "materialIds"]).copied().collect();
    }
    FLOATS.iter().chain(DERIVED).chain(SIGHT).chain(&["wireframe", "cost"]).copied().filter(|n| !matches!(*n, "velocity" | "cloud")).collect()
}
/// `pass` or `passes` of a request, under one name each. `beauty` stays in it.
pub fn asked(a: &Value, traced: bool) -> Result<Vec<String>> {
    let known = names(traced);
    let list = match (a.get("pass"), a.get("passes")) {
        (Some(_), Some(_)) => bail!("give pass or passes, not both"),
        (Some(one), None) => vec![one.clone()],
        (None, Some(all)) if all == "all" => return Ok(known.iter().map(|n| n.to_string()).collect()),
        (None, Some(some)) => some.as_array().context("passes is a list of names, or \"all\"")?.clone(),
        (None, None) => vec![],
    };
    let mut out: Vec<String> = vec![];
    for item in &list {
        let name = match item.as_str().context("a pass is a name")? {
            "objectIds" => "ids",
            "shadows" => "shadow",
            name => name,
        };
        ensure!(
            name == "beauty" || known.contains(&name),
            "{} has no pass {name}. Choose beauty, {}",
            if traced { "the path tracer" } else { "the renderer" },
            known.join(", ")
        );
        ensure!(!out.iter().any(|o| o == name), "duplicate pass {name}");
        out.push(name.into());
    }
    Ok(out)
}
/// The buffers that a worker must read for these views. `sight`, which names
/// the object at each pixel, always comes with them.
pub fn needed(passes: &[String]) -> Vec<String> {
    let own = passes.iter().map(String::as_str).filter(|p| *p != "beauty");
    let all: BTreeSet<&str> = own.map(|p| if SIGHT.contains(&p) { "sight" } else { views::buffer_of(p) }).collect();
    if all.is_empty() {
        return vec![];
    }
    all.into_iter().chain(["sight"]).map(str::to_owned).collect::<BTreeSet<_>>().into_iter().collect()
}
/// Whether a view shows the surface or its place, not its light.
pub fn surface(view: &str) -> bool {
    views::SURFACE.contains(&view) || SIGHT.contains(&view) || matches!(view, "material" | "wireframe")
}
/// The views that one place of a mesh decides alone, so any program that knows
/// the mesh can draw them.
pub const SURFACE: &[&str] = views::SURFACE;
/// The picture of such a view from four numbers for each pixel, top row first,
/// as the renderer's own buffer of it has them (`Kind::names`). Roughness,
/// metallic and ao are the first three of one buffer. A pixel stays clear where
/// the last number is 0.
pub fn colours(view: &str, values: &[[f32; 4]], width: u32) -> Vec<u8> {
    let raw: Vec<u8> = values.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
    preview::render(view, &raw, Kind::Exact, width, 1., [0.07, 490.], &|_| true, None)
}
pub fn description(view: &str) -> &'static str {
    if view == "beauty" { "The picture itself, with all its light" } else { preview::description(view) }
}

pub struct Layers {
    width: u32,
    height: u32,
    exposure: f32,
    pub matrix: Value,
    held: BTreeMap<String, (Kind, Vec<u8>)>,
}
impl Layers {
    /// Read the buffers of the view numbered `view` in the folder `work`.
    pub fn read(work: &Path, view: usize, about: &Value, [width, height]: [u32; 2], buffers: &[String], traced: bool) -> Result<Self> {
        let mut held = BTreeMap::new();
        for name in buffers {
            let kind = if traced && name != "sight" { Kind::Exact } else { Kind::of(name)? };
            let bytes = fs::read(work.join(format!("view-{view}-{name}.raw"))).with_context(|| format!("the player drew no {name}. Build one as new as the engine"))?;
            ensure!(bytes.len() == width as usize * height as usize * kind.stride(), "incomplete buffer {name}");
            held.insert(name.clone(), (kind, bytes));
        }
        Ok(Self { width, height, exposure: about["exposure"].as_f64().unwrap_or(1.) as f32, matrix: about["matrix"].clone(), held })
    }
    fn sight(&self) -> Result<&[u8]> {
        Ok(&self.held.get("sight").context("missing sight buffer")?.1)
    }
    /// One view as a picture. `models` leaves out everything but models, so
    /// that a stage does not distract from what stands on it.
    pub fn picture(&self, view: &str, models: bool) -> Result<RgbaImage> {
        const EMPTY: [u8; 3] = [24, 26, 31];
        let sight = self.sight()?;
        let shown = |i: usize| {
            let kind = counts(&sight[i * 16..])[1];
            kind != 0 && !(models && kind <= 64)
        };
        let from = if SIGHT.contains(&view) { "sight" } else { views::buffer_of(view) };
        let (kind, raw) = self.held.get(from).with_context(|| format!("missing buffer {from}"))?;
        let (mut near, mut far) = (f32::MAX, 0f32);
        for i in (0..sight.len() / 16).filter(|&i| shown(i)) {
            let z = f32::from_bits(counts(&sight[i * 16..])[2]);
            (near, far) = (near.min(z), far.max(z));
        }
        let range = if far > near { [near * 0.98, far * 1.02] } else { [0.07, 490.] };
        let mut rgba = preview::render(view, raw, *kind, self.width, self.exposure, range, &|i| shown(i) || !models, None);
        for (i, p) in rgba.chunks_exact_mut(4).enumerate() {
            if p[3] == 0 || surface(view) && !shown(i) {
                p.copy_from_slice(&[EMPTY[0], EMPTY[1], EMPTY[2], 255]);
            }
        }
        RgbaImage::from_raw(self.width, self.height, rgba).context("bad view size")
    }
    /// Keep the numbers and a picture of each view as artifacts. Returns their
    /// IDs by name.
    pub fn retain(&self, db: &Db, revision: &str, passes: &[String], about: &Value) -> Result<(Value, Value)> {
        let matrix: [f32; 16] = serde_json::from_value(self.matrix.clone()).context("missing camera matrix")?;
        let inverse = glam::Mat4::from_cols_array(&matrix).inverse().to_cols_array();
        let mut common = about.clone();
        for (key, value) in [
            ("scope", json!("context")),
            ("width", json!(self.width)),
            ("height", json!(self.height)),
            ("matrix", self.matrix.clone()),
            ("inverse", json!(inverse)),
            ("exposure", json!(self.exposure)),
        ] {
            common[key] = value;
        }
        common["conditions"] = json!(world::fingerprint(&common));
        let mut ids = BTreeMap::<&str, Value>::new();
        // The others point to the sight buffer.
        let order = self.held.keys().filter(|k| *k == "sight").chain(self.held.keys().filter(|k| *k != "sight"));
        for name in order {
            let (kind, raw) = &self.held[name];
            let mut m = common.clone();
            m["label"] = json!(name);
            m["measurement"] = json!(buffer::source(name));
            m["channels"] = json!(kind.names(name));
            m["pixelFormat"] = json!(kind.format());
            m["stride"] = json!(kind.stride());
            m["layout"] = json!("top-left, rows then columns, little-endian, no padding");
            m["compression"] = json!("zlib");
            m["uncompressedBytes"] = json!(raw.len());
            if let Some(sight) = ids.get("sight") {
                m["sight"] = sight.clone();
            }
            let data = miniz_oxide::deflate::compress_to_vec_zlib(raw, 3);
            ids.insert(name, super::super::retain(db, revision, buffer::MIME, &data, m)?["id"].clone());
        }
        let (mut captures, mut buffers) = (json!({}), json!({"sight":ids["sight"]}));
        for view in passes.iter().map(String::as_str).filter(|p| *p != "beauty") {
            let from = if SIGHT.contains(&view) { "sight" } else { views::buffer_of(view) };
            let mut m = common.clone();
            m["label"] = json!(view);
            m["display"] = json!(preview::description(view));
            m["buffer"] = ids[from].clone();
            let png = preview::png_bytes(self.width, self.height, self.picture(view, false)?.as_raw())?;
            let public = if view == "ids" { "objectIds" } else { view };
            captures[public] = super::super::retain(db, revision, "image/png", &png, m)?["id"].clone();
            buffers[public] = ids[from].clone();
        }
        Ok((captures, buffers))
    }
}
