//! Turn a model's materials into textures. Owner: materials.
//!
//! Every textured surface shares one square image, so a model costs the engine
//! one texture layer however many materials it has. The patterns are worked
//! out at the point in space that each texel shows, which is why no seam
//! shows in them. `Finish` holds the finished images: `preview` reads them and
//! `glb` writes them.
//!
//! Steps: `unwrap` gives every triangle a place, `texels` finds the point of
//! each texel, `form` measures edges, corners and shadow there, `surface`
//! turns a material into colour, roughness, metal and height, `layer` puts
//! other materials over it by masks of the shape, `decal` lays signs over it, and the heights become normals.
mod brush;
mod decal;
mod form;
pub(in crate::kernel) mod image;
mod layer;
#[cfg(test)]
mod layer_tests;
mod letters;
mod metal;
mod mineral;
pub mod motif;
#[cfg(test)]
mod motif_tests;
pub(in crate::kernel) mod noise;
pub(crate) mod ray;
mod repeat;
pub(in crate::kernel) mod seat;
mod soft;
pub mod shared;
mod surface;
#[cfg(test)]
mod detail_tests;
#[cfg(test)]
mod repeat_tests;
#[cfg(test)]
mod shared_tests;
#[cfg(test)]
mod tests;
mod texels;
mod timber;
mod twins;

pub use image::{Look, Sample};
pub use letters::knows as draws;
pub use repeat::{Coat, Tile};
pub use surface::FAMILIES;

use crate::kernel::{
    doc::{self, JointKind, Material},
    fault::{Fault, Result},
    glb::{Dressing, Maps, Repeat},
    model::{Joint, Model, Part, Skeleton},
    solid::Solid,
    keep::{Keep, Pack, Unpack},
    unwrap::{Chart, Kept, Layout, Uvs, area, unwrap_with},
};
use blake3::Hasher;
use form::{Form, Near, SHARES, Sky};
use layer::{Marks, Measure, Plan, ROOM};
use glam::{DVec3, Vec3};
use image::{Image, Raw};
use rayon::prelude::*;
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    sync::Arc,
};
use decal::{Outline, Stamp};
use surface::{Film, Recipe, Site};
use texels::{EMPTY, Texels};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    /// For looking while editing. Up to 1024 texels a side.
    #[default]
    Preview,
    /// For the exported file.
    Final,
}
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub quality: Quality,
    /// The most texels along a side, whatever the recipe asks for.
    pub limit: Option<u32>,
    /// PNG files that decals may ask for, by name.
    pub images: BTreeMap<String, Vec<u8>>,
    /// Show one layer or one mask by itself instead of the finished surface.
    pub only: Option<Only>,
}
/// One step of a material, to look at alone. A layer is named `coat` or
/// `barrel.coat`, and `barrel.base` is what lies below them all.
#[derive(Clone, Debug, PartialEq)]
pub enum Only {
    /// The layer where it covers, and nothing elsewhere.
    Layer(String),
    /// White where a layer covers, black where it does not. Or a mask of the
    /// shape: edges, corners, cavities, height or slope.
    Mask(String),
}
/// What the channels of the packed masks hold, red first. All are linear.
pub const MASKS: [&str; 4] = ["edges", "corners and cavities", "height, 0 at the bottom and 1 at the top", "up, 0 on walls and 1 on level tops"];

/// A texel this wide shows from a step away, in metres.
const CLOSE: f64 = 0.010;

/// A model's textures and where they go.
#[derive(Clone, Debug)]
pub struct Finish {
    /// For each part, the place of each triangle. Empty for parts without
    /// texture.
    pub uvs: Vec<Uvs>,
    /// Whether each of the model's materials reads the textures.
    pub textured: Vec<bool>,
    /// How bright the glow image is at full white, for each material that
    /// needs that image because a decal on it glows.
    lit: Vec<bool>,
    bright: f32,
    image: Image,
    /// Images that wide surfaces of a large model repeat, and which faces of
    /// each part do. A part without any has an empty coat.
    pub tiles: Vec<Tile>,
    pub coats: Vec<Coat>,
    /// Metres that one texel of the shared image covers.
    pub texel: f64,
    /// Texels along a side that the recipe asks for, or that the model needs
    /// to look sharp, before any limit.
    pub wanted: u32,
    /// Masks of the shape as one RGBA image. See `MASKS`.
    masks: Option<Arc<Vec<u8>>>,
    /// Which way the surface is brushed, and how strongly. See `brush`.
    brush: Option<Arc<Vec<u8>>>,
    /// Layers that no face shows, and how to change that.
    idle: Vec<String>,
    /// Patterns that the textures draw larger than life, or not at all.
    fine: Vec<String>,
    /// Why wide faces of a large model do not repeat an image, if so.
    held: Option<String>,
}
impl Finish {
    /// The packed masks as a PNG, when the recipe asks for them.
    pub fn masks(&self) -> Option<Vec<u8>> {
        self.masks.as_ref().map(|m| image::rgba(self.image.size(), m))
    }
    /// Texels along a side.
    pub fn size(&self) -> u32 {
        self.image.size() as u32
    }
    /// What to do when the textures are too coarse to stand beside.
    pub fn advice(&self) -> Option<String> {
        let all: Vec<String> = self.idle.iter().cloned().chain(self.fine()).chain(self.held.clone().filter(|_| self.texel > CLOSE)).chain(self.coarse()).collect();
        (!all.is_empty()).then(|| all.join(" "))
    }
    fn fine(&self) -> Option<String> {
        const MOST: usize = 3;
        if self.fine.is_empty() {
            return None;
        }
        let more = if self.fine.len() > MOST { format!(" So it is with {} more.", self.fine.len() - MOST) } else { String::new() };
        let sharper = if self.size() < 4096 { "Quality `ultra` with finish({ atlas: 4096 })" } else { "finish({ detail: { name: 3 } })" };
        Some(format!("{}{more} {sharper} gives more texels.", self.fine[..self.fine.len().min(MOST)].join(" ")))
    }
    fn coarse(&self) -> Option<String> {
        if self.texel <= CLOSE {
            return None;
        }
        if !self.tiles.is_empty() {
            return Some(format!(
                "Wide faces repeat sharp images of their own. Everything else shares one image, where a texel covers {:.0} mm. finish({{ detail: {{ name: 3 }} }}) gives one part more of it.",
                self.texel * 1000.
            ));
        }
        let best = self.texel * f64::from(self.size()) / 4096.;
        let sharper = if self.size() < 4096 { format!("Quality `ultra` with finish({{ atlas: 4096 }}) brings it to {:.0} mm. ", best * 1000.) } else { String::new() };
        Some(format!(
            "A texel covers {:.0} mm, too coarse to stand beside. {sharper}Sharper still: make its large pieces, such as a house's walls, roof and inside, models of their own, since each model has its own texture. finish({{ detail: {{ name: 3 }} }}) gives one part more of it.",
            self.texel * 1000.
        ))
    }
    /// The surface at a place in the texture. `width` is how many texels one
    /// pixel of the picture covers.
    pub fn sample(&self, uv: [f32; 2], width: f32) -> Sample {
        let s = self.image.sample(uv, width);
        Sample { glow: s.glow * self.bright, ..s }
    }
    /// The surface at a place in an image that repeats.
    pub fn repeated(&self, tile: usize, uv: [f32; 2], width: f32) -> Sample {
        let (t, s) = (&self.tiles[tile], self.tiles[tile].image.again(uv, width));
        Sample { color: s.color * t.color, ..s }
    }
    /// Whether the texture holds this material's own light too.
    pub fn lit(&self, material: u32) -> bool {
        self.lit.get(material as usize) == Some(&true)
    }
    /// The same textures for a model whose parts were melted together. Each
    /// group lists the parts of one new part, in the order their solids were
    /// appended.
    pub fn joined(&self, model: &Model, groups: &[Vec<usize>]) -> Self {
        let uvs = groups.iter().map(|g| {
            if g.iter().all(|&i| self.uvs[i].is_empty()) {
                return vec![];
            }
            let of = |&i: &usize| {
                let bare = if self.uvs[i].is_empty() { model.parts[i].solid.triangles.len() } else { 0 };
                self.uvs[i].iter().copied().chain(std::iter::repeat_n([[0.; 2]; 3], bare))
            };
            g.iter().flat_map(of).collect()
        });
        let coats = groups.iter().map(|g| {
            let mut out = Coat::default();
            if g.iter().any(|&i| !self.coats[i].of.is_empty()) {
                for &i in g {
                    let n = model.parts[i].solid.triangles.len();
                    let bare = if self.coats[i].of.is_empty() { n } else { 0 };
                    out.of.extend(self.coats[i].of.iter().copied().chain(std::iter::repeat_n(0, bare)));
                    out.tint.extend(self.coats[i].tint.iter().copied().chain(std::iter::repeat_n([[255; 3]; 3], bare)));
                }
            }
            out
        });
        Self { uvs: uvs.collect(), coats: coats.collect(), ..self.clone() }
    }
    /// UVs and PNG files for the exporter.
    pub fn dressing(&self, name: &str) -> Dressing {
        let looks = [Look::Color, Look::Normal, Look::Orm, Look::Glow];
        let looks: Vec<Look> = looks.into_iter().filter(|l| *l != Look::Glow || self.image.glows()).collect();
        let mut textures: Vec<Vec<u8>> = looks.par_iter().map(|&l| self.image.png(l)).collect();
        // Nothing hides the light of a wide face for certain, so its images
        // carry no shadow.
        let first = textures.len();
        let mut images: Vec<&Arc<Image>> = vec![];
        let repeats: Vec<Repeat> = self
            .tiles
            .iter()
            .map(|t| {
                let i = images.iter().position(|x| Arc::ptr_eq(x, &t.image)).unwrap_or_else(|| {
                    images.push(&t.image);
                    images.len() - 1
                });
                let at = |k: usize| Some(first + i * 3 + k);
                let maps = Maps { color: at(0), normal: at(1), orm: at(2), ..Maps::default() };
                Repeat { material: t.material, level: t.level, size: t.size, color: t.color.to_array(), edge: t.image.size() as u32, maps }
            })
            .collect();
        textures.par_extend(images.par_iter().flat_map(|t| [Look::Color, Look::Normal, Look::Orm].into_par_iter().map(|l| t.png(l))));
        let masks = self.masks().map(|m| {
            textures.push(m);
            textures.len() - 1
        });
        let brush = self.brush.as_ref().map(|b| {
            textures.push(image::rgb(self.image.size(), b));
            textures.len() - 1
        });
        let place = |l: Look| looks.iter().position(|x| *x == l);
        let maps = Maps { masks, brush, color: place(Look::Color), normal: place(Look::Normal), orm: place(Look::Orm), ..Maps::default() };
        Dressing {
            name: name.into(),
            repeats,
            coats: self.coats.iter().enumerate().filter(|(_, c)| !c.of.is_empty()).map(|(i, c)| (i, c.clone())).collect(),
            uvs: self.uvs.iter().enumerate().filter(|(_, u)| !u.is_empty()).map(|(i, u)| (i, u.clone())).collect(),
            textures,
            maps: self
                .textured
                .iter()
                .enumerate()
                .filter(|(_, t)| **t)
                .map(|(i, _)| {
                    let emissive = if self.lit[i] { place(Look::Glow) } else { None };
                    (i as u32, Maps { emissive, strength: self.bright, ..maps })
                })
                .collect(),
            ..Dressing::default()
        }
    }
}

/// Everything that depends on shape alone, so new colours come quickly.
struct Ground {
    layout: Layout,
    forms: Vec<Option<Form>>,
    texels: Texels,
    /// Open sky at each texel.
    sky: Vec<f32>,
    wide: Option<Wide>,
}
/// What a model with repeating surfaces needs besides.
struct Wide {
    /// For each part. Empty where no face repeats an image.
    meshes: Vec<repeat::Mesh>,
    /// The materials to repeat, and whether for level faces.
    wanted: Vec<(u32, bool)>,
}
/// Keeps the slow part of the last few models. One per session.
#[derive(Default)]
pub struct Cache {
    list: Vec<([u8; 32], Arc<Ground>)>,
    charts: Kept,
    tiles: Vec<([u8; 32], Arc<Image>)>,
    marks: Vec<layer::Kept>,
    /// Where the slow part also outlives this list.
    pub store: Option<Arc<dyn Keep>>,
}
const TILES: usize = 32;
const KEPT: usize = 4;
/// The share of the square that pieces cover, as the example recipes go.
const PACKED: f64 = 0.53;

/// Give a model its textures. `settings` is the document's `finish`.
pub fn finish(model: &mut Model, settings: &Map<String, Value>, options: &Options, cache: &mut Cache) -> Result<()> {
    model.finish = None;
    if settings.get("bake") == Some(&Value::Bool(false)) {
        return Ok(());
    }
    // A decal needs a texture, also on a part that names no material.
    let bare = |p: &Part| p.material.is_none() && !p.decals.is_empty();
    if model.parts.iter().any(bare) {
        let plain = model.materials.len() as u32;
        model.materials.push(Material { name: "plain".into(), ..Material::default() });
        model.parts.iter_mut().filter(|p| bare(p)).for_each(|p| p.material = Some(plain));
    }
    let mut plan = Plan::default();
    let mut recipes: Vec<Recipe> = model.materials.iter().map(|m| Recipe::new(Some(m), settings)).collect();
    for (r, m) in recipes.iter_mut().zip(&model.materials) {
        r.layers = layer::read(m, settings, model, &mut plan)?;
    }
    let textured: Vec<bool> = recipes.iter().map(Recipe::textured).collect();
    let take = |m: Option<u32>| m.is_some_and(|m| textured.get(m as usize) == Some(&true));
    if !model.parts.iter().any(|p| p.solid.surfaces.iter().any(|s| take(s.material.or(p.material)))) {
        return Ok(());
    }
    let weights: Vec<f64> = model
        .parts
        .iter()
        .map(|p| settings.get("detail").and_then(|d| d.get(&p.name)).and_then(Value::as_f64).unwrap_or(1.))
        .collect();
    let mut read = BTreeMap::new();
    let stamps: Vec<Vec<Stamp>> = model.parts.iter().map(|p| decal::stamps(p, &options.images, &mut read)).collect::<Result<_>>()?;
    // A decal on glass or on a shared material needs no texel here.
    let wears = |p: &Part| p.solid.surfaces.iter().any(|s| take(s.material.or(p.material)));
    let finest = model.parts.iter().zip(&stamps).filter(|(p, _)| wears(p)).flat_map(|(_, s)| s).map(Stamp::finest).fold(f32::INFINITY, f32::min) as f64;
    let pick = options.only.as_ref().map(|o| Pick::new(o, model, &recipes, &mut plan)).transpose()?;
    let packed = packed(settings, model, &mut plan)?;
    let large = settings.get("repeat") != Some(&Value::Bool(false)) && pick.is_none() && repeat::coarse(area(model, &take, &weights, &|_| true));
    // An image that repeats has no place for what only one spot shows.
    let coarse = large && packed.is_none();
    let held = if large { repeat::held_back(model, &recipes, packed.is_some()) } else { None };
    let chosen = if coarse { repeat::chosen(model, &recipes) } else { vec![] };
    let coarse = coarse.then(|| Coarse {
        recipes: recipes.iter().map(Recipe::laid).collect(),
        chosen,
        outlines: stamps.iter().map(|l| l.iter().map(Stamp::outline).collect()).collect(),
    });
    let every = packed.is_some() || pick.as_ref().is_some_and(|p| p.measure.is_some());
    let spots = twins::spots(model, &recipes, &textured, &plan, every);
    let shapes = Shapes::new(model, settings, options, textured, weights, finest, coarse, spots);
    let key = shapes.key();
    let ground = match cache.list.iter().position(|e| e.0 == key) {
        Some(i) => {
            let e = cache.list.remove(i);
            cache.list.push(e);
            cache.list[cache.list.len() - 1].1.clone()
        }
        None => {
            let g = Arc::new(Ground::new(&shapes, &mut cache.charts, &key, cache.store.as_deref())?);
            cache.list.push((key, g.clone()));
            if cache.list.len() > KEPT {
                cache.list.remove(0);
            }
            g
        }
    };
    let texel = |size: usize| 1. / (ground.layout.density * size as f64);
    // Judge patterns by the exported size, so that a preview shows the same.
    let wanted = size(&ground.layout, &shapes);
    let last = texel(wanted);
    let alone = recipes.clone();
    recipes.iter_mut().for_each(|r| r.fit(last as f32));
    // Which materials need the glow image, because a decal on them glows.
    let mut lit = vec![false; recipes.len()];
    for (p, _) in model.parts.iter().zip(&stamps).filter(|(_, s)| s.iter().any(|s| s.glow != Vec3::ZERO)) {
        for m in p.solid.surfaces.iter().filter_map(|s| s.material.or(p.material)) {
            lit[m as usize] = true;
        }
    }
    let glows = stamps.iter().flatten().map(|s| s.glow).chain(recipes.iter().zip(&lit).filter(|(_, l)| **l).map(|(r, _)| r.look.glow));
    let bright = glows.fold(0f32, |a, g| a.max(g.max_element())).max(1.);
    let marks = cache.marks(model, key, &ground, &plan, &recipes, pick.as_ref(), packed.is_some(), options);
    let image = ground.paint(model, &recipes, &stamps, &lit, bright, marks.as_deref(), pick.as_ref());
    let idle = marks.as_ref().filter(|_| pick.is_none()).map_or(vec![], |m| ground.idle(model, &recipes, m));
    let masks = marks.as_ref().zip(packed).map(|(m, at)| Arc::new(ground.pack(model, m, at)));
    let brush = ground.brush(model, &|i| image.metal(i)).map(Arc::new);
    let texel = texel(ground.texels.size);
    let mut done = Finish { uvs: ground.layout.uvs.clone(), textured: shapes.textured, lit, bright, image, tiles: vec![], coats: vec![Coat::default(); model.parts.len()], texel, wanted: wanted as u32, masks, brush, idle, fine: vec![], held };
    if let Some(w) = &ground.wide {
        done.tiles = w.wanted.iter().map(|&(m, level)| cache.tile(m, level, &alone[m as usize], options)).collect();
        for (i, m) in w.meshes.iter().enumerate().filter(|(_, m)| !m.of.is_empty()) {
            let p = &mut model.parts[i];
            if let Some(s) = &m.solid {
                p.pelts = p.pelts.iter().map(|c| Arc::new(c.rooted(&p.solid, s))).collect();
                p.solid = s.clone();
            }
            done.uvs[i] = m.uvs.clone();
            done.coats[i] = repeat::coat(&p.solid, m, &alone, &done.tiles);
        }
        if ground.layout.filled <= 0. {
            // Every face repeats, so the shared image stands for nothing.
            done.texel = done.tiles.first().map_or(texel, |t| f64::from(t.size[0]) / t.image.size() as f64);
        }
    }
    // A quick look has fewer texels, which says nothing about the real thing.
    let real = if options.quality == Quality::Final { texel } else { last };
    for (m, r) in alone.iter().enumerate().filter(|(m, _)| done.textured[*m] && pick.is_none()) {
        let name = &model.materials[m].name;
        let tile = done.tiles.iter().find(|t| t.material as usize == m);
        let (drawn, texel) = tile.map_or((last, real), |t| [f64::from(t.size[0].max(t.size[1])) / t.image.size() as f64; 2].into());
        let mut fitted = r.clone();
        fitted.fit(drawn as f32);
        done.fine.extend(motif::lost(name, r, fitted.scale, texel as f32));
        for (l, f) in r.layers.iter().zip(&fitted.layers) {
            done.fine.extend(motif::lost(&format!("{name}.{}", l.name), &l.recipe, f.recipe.scale, texel as f32));
        }
    }
    model.finish = Some(Arc::new(done));
    Ok(())
}

/// What `Only` stands for in this model.
struct Pick {
    /// For each material the layer to show: 0 is what lies below them all.
    of: Vec<Option<usize>>,
    /// Or a mask of the shape.
    measure: Option<usize>,
    mask: bool,
}
/// How wide a mask is when nothing says so.
fn usual(model: &Model) -> f32 {
    model.bounds().map_or(0.01, |b| (b.size().max_element() * 0.02).clamp(0.003, 0.08)) as f32
}
impl Pick {
    fn new(only: &Only, model: &Model, recipes: &[Recipe], plan: &mut Plan) -> Result<Self> {
        let (name, mask) = match only {
            Only::Layer(n) => (n.as_str(), false),
            Only::Mask(n) => (n.as_str(), true),
        };
        let names = |m: usize| {
            let own = &model.materials[m].name;
            let layers = recipes[m].layers.iter().map(|l| l.name.as_str());
            std::iter::once("base").chain(layers).enumerate().map(move |(i, l)| (i, format!("{own}.{l}")))
        };
        let of: Vec<Option<usize>> = (0..recipes.len())
            .map(|m| names(m).find(|(_, n)| n == name || n.split_once('.').is_some_and(|(_, l)| l == name) || (!mask && name == model.materials[m].name && n.ends_with(".base"))).map(|(i, _)| i))
            .collect();
        if of.iter().any(Option::is_some) {
            return Ok(Self { of, measure: None, mask });
        }
        let (width, size) = (usual(model), model.bounds().map_or(1., |b| b.size().y) as f32);
        let measure = match name {
            "edges" => Measure::Edges { width },
            "corners" => Measure::Corners { width },
            "cavities" => Measure::Cavities { width: width * 5. },
            "height" => Measure::Height { at: size * 0.5, width: size, below: false },
            "slope" => Measure::Slope { way: Vec3::Y, angle: std::f32::consts::FRAC_PI_4 },
            _ => {
                let all: Vec<String> = (0..recipes.len()).filter(|&m| !recipes[m].layers.is_empty()).flat_map(|m| names(m).map(|n| n.1)).collect();
                let kinds = if mask { "edges, corners, cavities, height, slope" } else { "" };
                let list = [all.join(", "), kinds.to_owned()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ");
                let there = if list.is_empty() { "No material here has layers.".into() } else { format!("There is {list}.") };
                return Err(Fault::new("unknown_layer", format!("There is no layer or mask \"{name}\". {there}")).fix("mask: \"edges\""));
            }
        };
        if !mask {
            return Err(Fault::new("unknown_layer", format!("\"{name}\" is a mask and not a layer.")).fix(format!("mask: \"{name}\"")));
        }
        Ok(Self { of: vec![None; recipes.len()], measure: Some(plan.add(measure)), mask })
    }
    fn show(&self, material: usize, recipe: &Recipe, s: &Site, marks: &[f32]) -> Raw {
        let layer = self.of[material].and_then(|k| k.checked_sub(1)).map(|k| &recipe.layers[k]);
        let share = match (self.measure, self.of[material]) {
            (Some(m), _) => marks[m],
            (_, None) => 0.,
            (_, Some(_)) => layer.map_or(1., |l| l.cover(s, marks, recipe.seed)),
        };
        // What is not shown stays dark, and dull so that nothing shines there.
        let none = Film { color: Vec3::splat(0.012), rough: 1., metal: 0., height: 0. };
        let one = if self.mask { Film { color: Vec3::splat(0.85), ..none } } else { layer.map_or(recipe, |l| &l.recipe).bare(s) };
        let f = if share > 0. { none.mix(one, share) } else { none };
        Raw { color: f.color, rough: f.rough, metal: f.metal, height: f.height, ..Raw::default() }
    }
}
/// The measures that go into the packed masks: edges, corners and cavities.
fn packed(settings: &Map<String, Value>, model: &Model, plan: &mut Plan) -> Result<Option<[usize; 3]>> {
    let Some(v) = settings.get("masks").filter(|v| **v != Value::Bool(false)) else { return Ok(None) };
    let width = usual(model);
    let of = |k: &str, or: f32| match v.get(k).map(|x| x.as_f64().unwrap_or(-1.)) {
        None => Ok(or),
        Some(w) if (0.0002..=0.5).contains(&w) => Ok(w as f32),
        Some(_) => Err(Fault::new("out_of_range", format!("finish() masks {k} is {}. It needs a width from 0.0002 to 0.5 m.", v[k])).fix("finish({ masks: { edges: mm(10) } })")),
    };
    Ok(Some([
        plan.add(Measure::Edges { width: of("edges", width)? }),
        plan.add(Measure::Corners { width: of("corners", width)? }),
        plan.add(Measure::Cavities { width: of("cavities", (width * 5.).min(0.5))? }),
    ]))
}

impl Cache {
    #[allow(clippy::too_many_arguments)]
    fn marks(&mut self, model: &Model, from: [u8; 32], ground: &Ground, plan: &Plan, recipes: &[Recipe], pick: Option<&Pick>, packed: bool, options: &Options) -> Option<Arc<Marks>> {
        if plan.measures.is_empty() {
            return None;
        }
        let all = (1u32 << plan.measures.len()) - 1;
        let every = packed || pick.is_some_and(|p| p.measure.is_some());
        let of = |r: &Recipe| r.layers.iter().flat_map(|l| l.on.iter().chain(&l.except)).fold(0, |a, t| a | 1 << t.measure);
        let wants: Vec<u32> = recipes.iter().map(|r| if every { all } else { of(r) }).collect();
        let mut h = Hasher::new_derive_key("modeler finish marks");
        h.update(&from).update(format!("{plan:?} {wants:?}").as_bytes());
        let key = *h.finalize().as_bytes();
        let marks = match self.marks.iter().position(|m| m.0 == key) {
            Some(i) => self.marks.remove(i).1,
            None => {
                // Each measure is kept by itself, so that large textures do not
                // make one entry too large and a new mask leaves the others.
                let store = self.store.as_deref();
                let keys: Vec<[u8; 32]> = plan.measures.iter().enumerate().map(|(k, m)| {
                    let mut h = Hasher::new_derive_key("modeler finish one mark");
                    let who: Vec<bool> = wants.iter().map(|w| w & 1 << k != 0).collect();
                    h.update(&from).update(format!("{m:?} {who:?}").as_bytes());
                    *h.finalize().as_bytes()
                }).collect();
                let known: Vec<Option<Vec<u16>>> = keys.iter().map(|k| Marks::recall(&store?.get("marks", k)?, ground.texels.face.len())).collect();
                let new: Vec<usize> = (0..keys.len()).filter(|&k| known[k].is_none()).collect();
                let marks = if new.is_empty() { Marks::of(known.into_iter().flatten().collect()) } else { ground.marks(model, plan, &wants, options.quality, known) };
                if let Some(s) = store {
                    new.iter().for_each(|&k| s.put("marks", &keys[k], marks.remember(k)));
                }
                Arc::new(marks)
            }
        };
        self.marks.push((key, marks.clone()));
        if self.marks.len() > KEPT {
            self.marks.remove(0);
        }
        Some(marks)
    }
    fn tile(&mut self, material: u32, level: bool, recipe: &Recipe, options: &Options) -> Tile {
        // A model for close looks gets twice the texels, and a quick look half.
        let most = match (options.quality, options.limit) {
            (Quality::Preview, _) => 512,
            (_, Some(l)) if l > 2048 => 2048,
            _ => 1024,
        };
        let size = options.limit.map_or(most, |l| most.min(l.max(64))) as usize;
        let (plain, color) = repeat::undyed(recipe);
        let key = *blake3::hash(format!("{plain:?} {level} {size}").as_bytes()).as_bytes();
        let image = match self.tiles.iter().position(|t| t.0 == key) {
            Some(i) => self.tiles.remove(i).1,
            None => Arc::new(repeat::paint_tile(level, &plain, size)),
        };
        self.tiles.push((key, image.clone()));
        if self.tiles.len() > TILES {
            self.tiles.remove(0);
        }
        Tile { material, level, size: repeat::span(recipe), color, image }
    }
}
impl Wide {
    fn new(model: &Model, recipes: &[Recipe], layout: &Layout, forms: &[Option<Form>], shade: &Sky, world: &[Vec3]) -> Self {
        let floor = model.bounds().map_or(0., |b| b.min.y) as f32;
        let mut wanted = vec![];
        let mut meshes = vec![];
        for (i, p) in model.parts.iter().enumerate() {
            let own = layout.twin[i];
            let Some(form) = forms[i].as_ref().filter(|_| layout.loose[own].contains(&true)) else {
                meshes.push(repeat::Mesh::default());
                continue;
            };
            let mut uvs = layout.uvs[i].clone();
            let of = repeat::lay(p, form, recipes, &layout.charts[own], &layout.loose[own], &mut uvs, &mut wanted);
            let seeds = form.of.iter().map(|&k| form.pieces[k as usize].seed).collect();
            let spins = p.joint.as_ref().is_some_and(|j| j.kind == JointKind::Spin);
            let paint = |s: u32| p.solid.surfaces[s as usize].material.or(p.material);
            let dirt = repeat::Dirt { sky: shade, part: i, origin: world[i], floor: (!spins).then_some(floor), recipes, paint: &paint };
            meshes.push(repeat::split(&p.solid, uvs, of, seeds, &dirt));
        }
        Self { meshes, wanted }
    }
}

/// Everything `Ground` depends on, and the key it is kept under. `Ground` sees
/// nothing else, so an input that is missing here is missing from every
/// finish. It can not be missing from the key alone.
#[derive(Clone, Debug)]
struct Shapes {
    /// Parts, solids, materials by number and what bones hold. The rest is
    /// blank: names, colours, limits, motion.
    model: Model,
    /// For each material.
    textured: Vec<bool>,
    clear: Vec<bool>,
    /// For each part.
    weights: Vec<f64>,
    /// The first part that carries the same decals.
    signs: Vec<usize>,
    /// The thinnest line of a decal in metres.
    finest: f64,
    atlas: Option<u64>,
    quality: Quality,
    limit: Option<u32>,
    coarse: Option<Coarse>,
    /// For each part, what its place changes in its texels.
    spots: Vec<twins::Spot>,
}
/// What decides which faces of a large model repeat an image, and where it
/// starts.
#[derive(Clone, Debug)]
struct Coarse {
    /// Without what only colours them.
    recipes: Vec<Recipe>,
    /// Which of them may repeat.
    chosen: Vec<bool>,
    /// Where the decals of each part lie.
    outlines: Vec<Vec<Outline>>,
}
impl Shapes {
    #[allow(clippy::too_many_arguments)]
    fn new(model: &Model, settings: &Map<String, Value>, options: &Options, textured: Vec<bool>, weights: Vec<f64>, finest: f64, coarse: Option<Coarse>, spots: Vec<twins::Spot>) -> Self {
        let joint = |j: &Joint| Joint { kind: j.kind, axis: DVec3::ZERO, limits: None, pitch: 0., follows: None, physics: Map::new() };
        let part = |p: &Part| Part {
            name: String::new(),
            parent: p.parent,
            origin: p.origin,
            solid: p.solid.clone(),
            material: p.material,
            joint: p.joint.as_ref().map(joint),
            reach: p.reach.clone(),
            sockets: vec![],
            decals: vec![],
            pelts: vec![],
            colliders: vec![],
            touches: vec![],
            mass: None,
            digest: String::new(),
        };
        // The frame says where a decal is, so what it was fixed to is no matter.
        let worn = |p: &Part| -> Vec<_> { p.decals.iter().map(|d| (d.frame, doc::Decal { anchor: Default::default(), ..d.look.clone() })).collect() };
        let worn: Vec<_> = model.parts.iter().map(worn).collect();
        let bones = |s: &Skeleton| Skeleton { weights: s.weights.keys().map(|&i| (i, vec![])).collect(), ..Skeleton::default() };
        Self {
            model: Model { parts: model.parts.iter().map(part).collect(), skeleton: model.skeleton.as_ref().map(bones), ..Model::default() },
            clear: model.materials.iter().map(|m| crate::kernel::preview::material::Look::of(m).clear()).collect(),
            textured,
            weights,
            signs: worn.iter().map(|w| worn.iter().position(|o| o == w).unwrap_or(0)).collect(),
            finest,
            atlas: settings.get("atlas").and_then(Value::as_u64),
            quality: options.quality,
            limit: options.limit,
            coarse,
            spots,
        }
    }
    /// The digest of all of it. New fields count without a line here.
    fn key(&self) -> [u8; 32] {
        let mut h = Hasher::new_derive_key("modeler finish ground");
        let mut rest = self.clone();
        let mut bytes: Vec<u8> = vec![];
        for p in &mut rest.model.parts {
            // The long lists as bytes, which is quicker than as text.
            let Solid { points, triangles, owner, surfaces } = &*std::mem::take(&mut p.solid);
            bytes.clear();
            [points.len(), triangles.len(), owner.len()].iter().for_each(|n| bytes.extend((*n as u64).to_le_bytes()));
            points.iter().for_each(|p| p.to_array().iter().for_each(|x| bytes.extend(x.to_le_bytes())));
            triangles.iter().flatten().chain(owner).for_each(|x| bytes.extend(x.to_le_bytes()));
            h.update(&bytes);
            h.update(format!("{surfaces:?}").as_bytes());
        }
        h.update(format!("{rest:?}").as_bytes());
        *h.finalize().as_bytes()
    }
}

fn remember(l: &Layout, seen: &[f32]) -> Vec<u8> {
    let mut p = Pack::default();
    p.list(&[l.density, l.filled, l.area]).list(seen);
    for i in 0..l.uvs.len() {
        p.list(&l.uvs[i]).count(l.twin[i]).count(l.charts[i].len());
        for c in &l.charts[i] {
            p.list(&c.triangles).list(&c.uv).list(&c.outline);
        }
        p.list(&l.loose[i].iter().map(|l| u8::from(*l)).collect::<Vec<_>>());
    }
    p.0
}
fn recall(bytes: &[u8], parts: usize) -> Option<(Layout, Vec<f32>)> {
    let mut u = Unpack(bytes);
    let [density, filled, area] = u.list()?.try_into().ok()?;
    let mut l = Layout { density, filled, area, ..Layout::default() };
    let seen = u.list()?;
    for _ in 0..parts {
        l.uvs.push(u.list()?);
        l.twin.push(u.count()?);
        let charts = u.count()?;
        l.charts.push((0..charts).map(|_| Some(Chart { triangles: u.list()?, uv: u.list()?, outline: u.list()? })).collect::<Option<_>>()?);
        l.loose.push(u.list::<u8>()?.into_iter().map(|l| l == 1).collect());
    }
    Some((l, seen))
}

impl Ground {
    /// `key` is that of the shapes.
    fn new(shapes: &Shapes, kept: &mut Kept, key: &[u8; 32], store: Option<&dyn Keep>) -> Result<Self> {
        let model = &shapes.model;
        let is = |list: &[bool], m: Option<u32>| m.is_some_and(|m| list.get(m as usize) == Some(&true));
        let world: Vec<Vec3> = model.world(&BTreeMap::new()).iter().map(|m| m.translation.as_vec3()).collect();
        let take = |m| is(&shapes.textured, m);
        let shade = Sky::new(model, &world, &|m| is(&shapes.clear, m));
        // The layout and the light on it take rays and packing.
        let old = store.and_then(|s| s.get("ground", key)).and_then(|b| recall(&b, model.parts.len()));
        // A body with bones can open up when it bends.
        let still = model.skeleton.is_none() && old.is_none();
        let buried: Vec<Vec<bool>> = if still { model.parts.iter().enumerate().map(|(i, p)| shade.buried(i, &p.solid, world[i])).collect() } else { vec![] };
        let forms: Vec<Option<Form>> = model
            .parts
            .par_iter()
            .map(|p| {
                let of = |s: u32| p.solid.surfaces[s as usize].material.or(p.material);
                p.solid.owner.iter().any(|&s| take(of(s))).then(|| Form::new(&p.solid, &of))
            })
            .collect();
        let bends = |i: usize| model.skeleton.as_ref().is_some_and(|s| s.weights.contains_key(&i));
        let aside = |i: usize, chart: &Chart| {
            let (Some(c), Some(form)) = (&shapes.coarse, &forms[i]) else { return false };
            !bends(i) && repeat::loose(&model.parts[i], form, &c.recipes, &c.chosen, &c.outlines[i], shapes.weights[i], chart)
        };
        let known = old.is_some();
        let (layout, open) = old.unzip();
        let make = |kept: &mut Kept| {
            let twins = twins::Twins::new(model, &shapes.spots, &shade);
            unwrap_with(model, &take, &shapes.weights, &buried, &aside, &|i, j| shapes.signs[i] == shapes.signs[j] && twins.alike(i, j), shapes.atlas, kept)
        };
        let layout = layout.map_or_else(|| make(kept), Ok)?;
        let most = if shapes.quality == Quality::Preview { 1024 } else { 4096 };
        let size = size(&layout, shapes).min(shapes.limit.map_or(most, |l| most.min(l.max(64) as usize)));
        let texels = Texels::new(model, &layout, &forms, size);
        // Only what the rays found is kept. A large texture has a hundred times
        // as many texels, and they follow from it quickly.
        let mut probes = Probes::new(&texels, &world, shapes.quality);
        if !open.is_some_and(|o| probes.recall(&o)) {
            probes.look(model, &shade, None);
        }
        let sky = probes.spread(&texels, &world);
        if let Some(s) = store.filter(|_| !known) {
            s.put("ground", key, remember(&layout, &probes.seen()));
        }
        let wide = shapes.coarse.as_ref().filter(|_| layout.loose.iter().flatten().any(|l| *l)).map(|c| Wide::new(model, &c.recipes, &layout, &forms, &shade, &world));
        Ok(Self { layout, forms, texels, sky, wide })
    }

    fn marks(&self, model: &Model, plan: &Plan, wants: &[u32], quality: Quality, known: Vec<Option<Vec<u16>>>) -> Marks {
        let world: Vec<Vec3> = model.world(&BTreeMap::new()).iter().map(|m| m.translation.as_vec3()).collect();
        let shade = Sky::new(model, &world, &|m| clear(model, m));
        Marks::new(model, plan, &self.texels, &self.forms, &shade, &world, quality, wants, known)
    }
    fn material(&self, model: &Model, i: usize) -> Option<usize> {
        let f = self.texels.faces.get(self.texels.face[i] as usize)?;
        let p = &model.parts[f.part as usize];
        p.solid.surfaces[p.solid.owner[f.triangle as usize] as usize].material.or(p.material).map(|m| m as usize)
    }
    /// Layers whose masks find no place on the shape.
    fn idle(&self, model: &Model, recipes: &[Recipe], marks: &Marks) -> Vec<String> {
        let n = self.texels.face.len();
        let mut out = vec![];
        for (m, r) in recipes.iter().enumerate() {
            for l in r.layers.iter().filter(|l| !l.on.is_empty()) {
                let shown = |i: usize| {
                    let mut at = [0.; ROOM];
                    marks.at(i, &mut at);
                    self.material(model, i) == Some(m) && l.on.iter().any(|t| at[t.measure] * t.strength > 0.02)
                };
                if l.amount > 0. && !(0..n).into_par_iter().any(shown) {
                    out.push(format!("Layer \"{}\" of material \"{}\" shows nowhere: its `on` masks find no place on the faces with that material. Look at a mask with mask: \"{}.{}\", or widen it.", l.name, model.materials[m].name, model.materials[m].name, l.name));
                }
            }
        }
        out
    }
    /// The four masks of `MASKS` side by side in one image.
    fn pack(&self, model: &Model, marks: &Marks, at: [usize; 3]) -> Vec<u8> {
        let t = &self.texels;
        let world: Vec<Vec3> = model.world(&BTreeMap::new()).iter().map(|m| m.translation.as_vec3()).collect();
        let (floor, tall) = model.bounds().map_or((0., 1.), |b| (b.min.y as f32, (b.size().y as f32).max(1e-6)));
        let mut out: Vec<[u8; 4]> = (0..t.face.len())
            .into_par_iter()
            .map(|i| {
                let Some(f) = t.faces.get(t.face[i] as usize) else { return [0; 4] };
                let mut m = [0.; ROOM];
                marks.at(i, &mut m);
                let y = (f.point(t.at[i]).y + world[f.part as usize].y - floor) / tall;
                [m[at[0]], 1. - (1. - m[at[1]]) * (1. - m[at[2]]), y, f.smooth(t.at[i]).y].map(|x| (x.clamp(0., 1.) * 255.).round() as u8)
            })
            .collect();
        image::spread(t.size, &mut out, &|i| t.face[i] != EMPTY);
        out.concat()
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(&self, model: &Model, recipes: &[Recipe], stamps: &[Vec<Stamp>], lit: &[bool], bright: f32, marks: Option<&Marks>, pick: Option<&Pick>) -> Image {
        let t = &self.texels;
        let n = t.size;
        let floor = model.bounds().map_or(0., |b| b.min.y) as f32;
        let world: Vec<Vec3> = model.world(&BTreeMap::new()).iter().map(|m| m.translation.as_vec3()).collect();
        // A wheel turns its dirt all the way round.
        let spins: Vec<bool> =
            model.parts.iter().map(|p| p.joint.as_ref().is_some_and(|j| j.kind == JointKind::Spin)).collect();
        let mut raw = vec![Raw::default(); n * n];
        raw.par_chunks_mut(n).enumerate().for_each(|(y, row)| {
            for (x, out) in row.iter_mut().enumerate() {
                let i = y * n + x;
                if t.face[i] == EMPTY {
                    continue;
                }
                let face = &t.faces[t.face[i] as usize];
                let part = &model.parts[face.part as usize];
                let Some(form) = &self.forms[face.part as usize] else { continue };
                let solid = &part.solid;
                let paint = solid.surfaces[solid.owner[face.triangle as usize] as usize].material.or(part.material);
                let Some((index, recipe)) = paint.and_then(|m| Some((m as usize, recipes.get(m as usize)?))) else { continue };
                let (q, m) = (face.point(t.at[i]), face.smooth(t.at[i]));
                let piece = &form.pieces[form.of[face.triangle as usize] as usize];
                let mut shares = [Near::default(); SHARES];
                let (near, [round, rub]) = form.near(face.triangle, q, [face.right, face.up], t.bands(i), &mut shares);
                let texel = (face.right.length() * face.up.length()).sqrt();
                let site = Site {
                    p: (piece.turn * (q - piece.center)).into(),
                    q: q.into(),
                    n: piece.turn * m,
                    m,
                    piece,
                    texel,
                    near,
                    round,
                    rub,
                    edge: near.iter().map(|n| n.edge * n.share).sum(),
                    crease: near.iter().map(|n| n.crease * n.share).sum(),
                    reach: form.reach,
                    sky: self.sky[i],
                    ground: if spins[face.part as usize] { 1e6 } else { q.y + world[face.part as usize].y - floor },
                };
                let mut at = [0.; ROOM];
                if let Some(m) = marks {
                    m.at(i, &mut at);
                }
                if let Some(p) = pick {
                    *out = Raw { sky: self.sky[i], ..p.show(index, recipe, &site, &at) };
                    continue;
                }
                let (f, glow) = recipe.film(&site, &stamps[face.part as usize], &at);
                let glow = if lit[index] { (glow + recipe.look.glow) / bright } else { Vec3::ZERO };
                *out = Raw { color: f.color, rough: f.rough, metal: f.metal, height: f.height, sky: self.sky[i], glow };
            }
        });
        let slope = |i: usize, j: Option<usize>, k: Option<usize>, step: f32| {
            // The rise from j over i to k, within one chart.
            let chart = |i: usize| t.faces[t.face[i] as usize].chart;
            let same = |o: Option<usize>| o.filter(|&o| t.face[o] != EMPTY && chart(o) == chart(i));
            let (a, b) = (same(j), same(k));
            let wide = a.is_some() as u8 as f32 + b.is_some() as u8 as f32;
            let rise = raw[b.unwrap_or(i)].height - raw[a.unwrap_or(i)].height;
            if wide > 0. && step > 0. { (rise / (wide * step)).clamp(-1.5, 1.5) } else { 0. }
        };
        let normals: Vec<Vec3> = (0..n * n)
            .into_par_iter()
            .map(|i| {
                if t.face[i] == EMPTY {
                    return Vec3::Z;
                }
                let (x, y) = (i % n, i / n);
                let face = &t.faces[t.face[i] as usize];
                let right = slope(i, (x > 0).then(|| i - 1), (x + 1 < n).then(|| i + 1), face.right.length());
                let up = slope(i, (y + 1 < n).then(|| i + n), (y > 0).then(|| i - n), face.up.length());
                Vec3::new(-right, -up, 1.).normalize()
            })
            .collect();
        Image::new(n, &raw, &normals, &|i| t.face[i] != EMPTY)
    }
}

/// Texels along a side: what the recipe asks for, or enough to look sharp
/// when the whole model fills a view 700 pixels wide. A limit over 2048 asks
/// for a closer look, twice as sharp.
///
/// This goes by the area to cover and not by how well the pieces packed,
/// which jumps about with every edit. It may not look at an earlier build
/// either: the same recipe always gives the same model.
fn size(layout: &Layout, shapes: &Shapes) -> usize {
    if layout.filled <= 0. {
        return 64;
    }
    let close = shapes.limit.is_some_and(|l| l > 2048);
    let asked = shapes.atlas.map(|x| x as usize);
    let wanted = asked.unwrap_or_else(|| {
        let across = shapes.model.bounds().map_or(1., |b| b.size().length());
        // The thinnest line of a decal needs two texels.
        let pixel = (across / 700.).clamp(0.0002, 0.004).min(shapes.finest * 0.5) * if close { 0.5 } else { 1. };
        let need = (layout.area / PACKED).sqrt() / pixel;
        let most = if close { 4096 } else { 2048 };
        [512, 1024, 2048].into_iter().find(|&s| s as f64 >= need * 0.8 && s < most).unwrap_or(most)
    });
    wanted.clamp(64, 4096)
}

/// Whether light passes through a material.
fn clear(model: &Model, m: Option<u32>) -> bool {
    m.and_then(|m| model.materials.get(m as usize)).is_some_and(|m| crate::kernel::preview::material::Look::of(m).clear())
}

/// How much sky the texels see. Shadow changes slowly, so rays go from one
/// place in every small square of the image, once for each chart in it. The
/// texels between take what the places saw that face the same way.
struct Probes {
    cells: Vec<Vec<Probe>>,
    /// Texels along a cell, cells along the image, and rays from each place.
    cell: usize,
    across: usize,
    rays: u32,
}
struct Probe {
    chart: u32,
    part: u32,
    p: Vec3,
    n: Vec3,
    open: f32,
}
impl Probes {
    fn new(t: &Texels, world: &[Vec3], quality: Quality) -> Self {
        let (cell, rays) = match quality {
            Quality::Preview => ((t.size / 128).max(1), 24),
            Quality::Final => ((t.size / 256).max(1), 64),
        };
        let across = t.size.div_ceil(cell);
        // For each cell, the texel of every chart in it that lies most central.
        let cells = (0..across * across)
            .into_par_iter()
            .map(|c| {
                let (cx, cy) = (c % across * cell, c / across * cell);
                let middle = (cell as f32 - 1.) * 0.5;
                let mut best: Vec<(u32, f32, usize)> = vec![];
                for y in 0..cell.min(t.size - cy) {
                    for x in 0..cell.min(t.size - cx) {
                        let i = (cy + y) * t.size + cx + x;
                        if t.face[i] == EMPTY {
                            continue;
                        }
                        let chart = t.faces[t.face[i] as usize].chart;
                        let d = (x as f32 - middle).powi(2) + (y as f32 - middle).powi(2);
                        match best.iter_mut().find(|b| b.0 == chart) {
                            Some(b) if d < b.1 => (b.1, b.2) = (d, i),
                            Some(_) => {}
                            None => best.push((chart, d, i)),
                        }
                    }
                }
                best.into_iter()
                    .map(|(chart, _, i)| {
                        let f = &t.faces[t.face[i] as usize];
                        let at = t.at[i];
                        Probe { chart, part: f.part, p: f.point(at) + world[f.part as usize], n: f.normal.lerp(f.smooth(at), 0.5).normalize_or(f.normal), open: 1. }
                    })
                    .collect()
            })
            .collect();
        Self { cells, cell, across, rays }
    }
    /// Send the rays. Things further than `far` do not count.
    fn look(&mut self, model: &Model, shade: &Sky, far: Option<f32>) {
        // All rays of one part in one call.
        for part in 0..model.parts.len() as u32 {
            let list: Vec<(usize, usize)> = self
                .cells
                .iter()
                .enumerate()
                .flat_map(|(c, p)| p.iter().enumerate().filter(|(_, p)| p.part == part).map(move |(k, _)| (c, k)))
                .collect();
            if list.is_empty() {
                continue;
            }
            let points: Vec<(Vec3, Vec3)> = list.iter().map(|&(c, k)| (self.cells[c][k].p, self.cells[c][k].n)).collect();
            let open = match far {
                Some(far) => shade.within(part as usize, &points, self.rays, far),
                None => shade.open(part as usize, &points, self.rays),
            };
            list.iter().zip(open).for_each(|(&(c, k), o)| self.cells[c][k].open = o);
        }
    }
    /// What each place saw, in an order that the layout alone decides.
    fn seen(&self) -> Vec<f32> {
        self.cells.iter().flatten().map(|p| p.open).collect()
    }
    /// The way back, if it is about these places.
    fn recall(&mut self, seen: &[f32]) -> bool {
        let fits = self.cells.iter().map(Vec::len).sum::<usize>() == seen.len();
        if fits {
            self.cells.iter_mut().flatten().zip(seen).for_each(|(p, o)| p.open = *o);
        }
        fits
    }
    /// The share of open sky at each texel.
    fn spread(&self, t: &Texels, world: &[Vec3]) -> Vec<f32> {
        let Self { cells, cell, across, .. } = self;
        (0..t.size * t.size)
            .into_par_iter()
            .map(|i| {
                if t.face[i] == EMPTY {
                    return 1.;
                }
                let f = &t.faces[t.face[i] as usize];
                let (p, n) = (f.point(t.at[i]) + world[f.part as usize], f.smooth(t.at[i]));
                let wide = f.right.length().max(f.up.length()) * *cell as f32;
                let (cx, cy) = ((i % t.size / cell) as i32, (i / t.size / cell) as i32);
                let (mut sum, mut total) = (0., 1e-6);
                for y in (cy - 2).max(0)..(cy + 3).min(*across as i32) {
                    for x in (cx - 2).max(0)..(cx + 3).min(*across as i32) {
                        for probe in cells[y as usize * across + x as usize].iter().filter(|q| q.chart == f.chart) {
                            let near = probe.p.distance_squared(p) / (wide * wide * 1.3).max(1e-18);
                            let same = probe.n.dot(n).max(0.);
                            let w = libm::expf(-near) * same * same * same + 1e-5 * same + 1e-9;
                            sum += probe.open * w;
                            total += w;
                        }
                    }
                }
                (sum / total).clamp(0., 1.)
            })
            .collect()
    }
}
