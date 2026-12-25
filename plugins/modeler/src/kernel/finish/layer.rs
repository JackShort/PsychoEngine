//! Layers over a material, such as paint over primer over steel, and the masks
//! that say where each of them lies.
//!
//! A mask is measured on the finished shape: how near an outer edge, an inner
//! corner or another part is, how closed in a place is (after Miller,
//! "Efficient Algorithms for Local and Global Accessibility Shading", 1994),
//! how high it lies and which way it faces. All of it is measured once and
//! kept, so new colours come quickly. Laying one coat over another by its
//! share of the surface follows Dorsey and Hanrahan, "Modeling and Rendering
//! of Metallic Patinas" (1996).
use super::{
    Quality,
    form::{Edges, Form, Sky},
    noise::{change, cloud, rim},
    ray::Scene,
    surface::{Recipe, Site},
    texels::{EMPTY, Texels},
};
use crate::kernel::{
    doc::Material,
    fault::{Fault, Result, nearest},
    keep::{Pack, Unpack},
    model::Model,
};
use glam::Vec3;
use rayon::prelude::*;
use serde_json::{Map, Value};
use std::sync::Arc;

/// Layers on one material.
pub const MOST_LAYERS: usize = 6;
/// Different masks in one model. Each is measured at every texel.
pub const MOST_MASKS: usize = 8;
/// Room for those, one to look at alone and the three that are packed.
pub const ROOM: usize = MOST_MASKS + 4;
/// The widest mask, in metres. A wider one would look at every edge there is.
const WIDEST: f64 = 0.5;
const KINDS: [&str; 6] = ["edges", "corners", "cavities", "height", "slope", "near"];
/// How far the noise strays from its middle, for the share it covers.
const SPREAD: f32 = 0.0825;

/// Something measured on the shape, 0 to 1 at every point.
#[derive(Clone, Debug, PartialEq)]
pub enum Measure {
    /// All of these reach `width` metres.
    Edges { width: f32 },
    Corners { width: f32 },
    Cavities { width: f32 },
    /// The part's place in the model.
    Near { part: usize, width: f32 },
    /// Metres above the lowest point. It fades over `width`.
    Height { at: f32, width: f32, below: bool },
    /// Faces within `angle` of a direction, in radians.
    Slope { way: Vec3, angle: f32 },
}
#[derive(Clone, Debug)]
pub struct Term {
    /// Its place in the model's list of measures.
    pub measure: usize,
    pub strength: f32,
}
#[derive(Clone, Debug)]
pub struct Layer {
    pub name: String,
    pub recipe: Recipe,
    /// Where it lies. Everywhere when empty.
    pub on: Vec<Term>,
    /// Where it is gone all the same.
    pub except: Vec<Term>,
    pub amount: f32,
    /// 0 has crisp rims, as chipped paint does. 1 thins out, as dust does.
    pub soft: f32,
    /// How ragged its rims are.
    pub uneven: f32,
    /// Metres that it stands above what lies below it.
    pub thick: f32,
    /// How large the bites in its rims are.
    pub bite: f32,
}
impl Layer {
    /// How much of a texel the layer covers. `marks` are the model's measures
    /// there. `seed` is shared by the layers of one material, so that primer
    /// shows as a rim around each chip in the paint over it.
    pub fn cover(&self, s: &Site, marks: &[f32], seed: u32) -> f32 {
        let any = |list: &[Term]| 1. - list.iter().map(|t| 1. - marks[t.measure] * t.strength).product::<f32>();
        let on = if self.on.is_empty() { 1. } else { any(&self.on) };
        let there = self.share(on * self.amount, s, seed);
        if there <= 0. || self.except.is_empty() {
            return there;
        }
        there * (1. - self.share(any(&self.except), s, seed))
    }
    /// Turn a share of the surface into places that are covered and bare, so
    /// that on average just that share is covered. Nothing stays nothing and
    /// all stays all.
    fn share(&self, share: f32, s: &Site, seed: u32) -> f32 {
        if share <= 0.001 || share >= 0.999 {
            return share.round();
        }
        let size = self.bite.max(s.texel * 2.5);
        let n = cloud(s.q, size, 5, 0.7, seed + 71, s.texel) + 0.5 * cloud(s.q, size * 6., 2, 0.5, seed + 72, s.texel);
        // The noise is close to a bell curve, and its logistic twin makes every
        // value equally likely.
        let odds = n / (SPREAD * 1.6);
        let even = 1. / (1. + libm::expf(-odds));
        let even = 0.5 + (even - 0.5) * self.uneven;
        let step = change(size, 5, 0.7, s.texel) * even * (1. - even) / (SPREAD * 1.6);
        let hard = rim(-0.06, 0.06, share - even, step);
        // What settled has no rim. It lies thicker here and thinner there, and
        // reaches further where it is thick.
        let thin = 1. / (1. + (1. - share) / share * libm::expf(0.5 * odds * self.uneven));
        hard + (thin - hard) * self.soft
    }
}

/// What a model's layers and pictures need measured.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub measures: Vec<Measure>,
}
impl Plan {
    pub fn add(&mut self, m: Measure) -> usize {
        self.measures.iter().position(|x| *x == m).unwrap_or_else(|| {
            self.measures.push(m);
            self.measures.len() - 1
        })
    }
}

fn refuse(code: &str, at: &str, why: String, fix: &str) -> Box<Fault> {
    Fault::new(code, format!("{at} {why}")).fix(fix)
}
const MASK: &str = "except: { edges: mm(6) }";

/// The layers of one material. The prelude has checked what a recipe wrote,
/// with its line. This reads any document, so it checks again.
pub fn read(m: &Material, all: &Map<String, Value>, model: &Model, plan: &mut Plan) -> Result<Vec<Layer>> {
    let Some(list) = m.settings.get("layers") else { return Ok(vec![]) };
    let own = format!("material \"{}\"", m.name);
    let list = list.as_array().ok_or_else(|| refuse("wrong_type", &own, "needs a list of layers.".into(), "layers: [{ name: \"coat\", preset: \"paint\" }]"))?;
    if list.len() > MOST_LAYERS {
        return Err(refuse("too_many_layers", &own, format!("has {} layers. The limit is {MOST_LAYERS}.", list.len()), "Merge layers that lie in the same places."));
    }
    let mut out: Vec<Layer> = vec![];
    let mut widest = 0f32;
    for (i, v) in list.iter().enumerate() {
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        let preset = text("preset");
        let name = text("name").or(preset.clone()).unwrap_or_else(|| format!("layer_{}", i + 1));
        let at = format!("Layer \"{name}\" of {own}");
        if out.iter().any(|l| l.name == name) {
            return Err(refuse("duplicate_name", &at, "has the name of another layer.".into(), &format!("name: \"{name}_2\"")));
        }
        if preset.as_deref() == Some("glass") {
            return Err(refuse("unknown_value", &at, "cannot be glass, which has no surface to lay over another.".into(), "preset: \"ceramic\""));
        }
        let unit = |k: &str, or: f32| match v.get(k).map(|x| x.as_f64()) {
            None => Ok(or),
            Some(Some(x)) if (0. ..=1.).contains(&x) => Ok(x as f32),
            _ => Err(refuse("out_of_range", &at, format!("has {k}: {}. It needs a number from 0 to 1.", v[k]), &format!("{k}: 0.5"))),
        };
        // Its own coat is new, whatever the model's wear is.
        let mut settings = v.as_object().cloned().unwrap_or_default();
        for k in ["wear", "dirt"] {
            settings.entry(k).or_insert(Value::from(0));
        }
        let plain = preset.is_none();
        let mut recipe = Recipe::new(Some(&Material { name: name.clone(), preset, settings, ..Material::default() }), all);
        recipe.dirt = 0.;
        let mut terms = |k: &str| -> Result<Vec<Term>> {
            let Some(v) = v.get(k) else { return Ok(vec![]) };
            let map = v.as_object().filter(|m| !m.is_empty()).ok_or_else(|| refuse("wrong_type", &at, format!("needs masks in {k}, not {v}."), &format!("{k}: {{ edges: mm(6) }}")))?;
            map.iter().map(|(kind, v)| {
                let (measure, strength) = term(kind, v, model).map_err(|why| refuse("bad_mask", &format!("{at}, {k}, {kind}:"), why, MASK))?;
                if let Measure::Edges { width } | Measure::Corners { width } | Measure::Near { width, .. } = measure {
                    widest = widest.max(width);
                }
                Ok(Term { measure: plan.add(measure), strength })
            }).collect()
        };
        let (on, except) = (terms("on")?, terms("except")?);
        // Coats chip, and what merely settled thins out.
        let soft = unit("soft", if plain && except.is_empty() { 1. } else { 0. })?;
        let thick = v.get("thick").and_then(Value::as_f64).unwrap_or(if soft > 0.5 { 2e-5 } else { 8e-5 });
        if !(0. ..=0.01).contains(&thick) {
            return Err(refuse("out_of_range", &at, format!("is {thick} m thick. A layer is at most 0.01."), "thick: mm(0.2)"));
        }
        out.push(Layer { name, recipe, on, except, amount: unit("amount", 1.)?, soft, uneven: unit("uneven", 1.)?, thick: thick as f32, bite: 0. });
        if plan.measures.len() > MOST_MASKS {
            return Err(refuse("too_many_masks", &format!("Layer \"{}\" of {own}", out[i].name), format!("brings the model to {} different masks. The limit is {MOST_MASKS}.", plan.measures.len()), "Give masks of one kind the same width. They then count once."));
        }
    }
    // One rhythm for all, so that the layers wear together.
    let bite = if widest > 0. { (widest * 1.3).clamp(0.003, 0.06) } else { 0.03 };
    out.iter_mut().for_each(|l| l.bite = bite);
    Ok(out)
}

fn term(kind: &str, v: &Value, model: &Model) -> std::result::Result<(Measure, f32), String> {
    let get = |k: &str| v.get(k).and_then(Value::as_f64);
    let strength = get("strength").unwrap_or(1.);
    if !(0. ..=1.).contains(&strength) {
        return Err(format!("strength is {strength}. It needs a number from 0 to 1."));
    }
    let width = |or: Option<f64>| match v.as_f64().or(get("width")).or(or) {
        Some(w) if (0.0002..=WIDEST).contains(&w) => Ok(w as f32),
        Some(w) => Err(format!("width is {w} m. It needs 0.0002 to {WIDEST}, such as mm(6).")),
        None => Err("needs a width, such as mm(6).".to_owned()),
    };
    let measure = match kind {
        "edges" => Measure::Edges { width: width(None)? },
        "corners" => Measure::Corners { width: width(None)? },
        "cavities" => Measure::Cavities { width: width(None)? },
        "height" => match (get("above"), get("below")) {
            (Some(at), None) => Measure::Height { at: at as f32, width: width(Some(0.05))?, below: false },
            (None, Some(at)) => Measure::Height { at: at as f32, width: width(Some(0.05))?, below: true },
            _ => return Err("needs either above or below, in metres over the model's lowest point.".into()),
        },
        "slope" => {
            let way: Vec<f64> = v.get("way").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_f64).collect();
            let way = <[f64; 3]>::try_from(way).ok().map(|w| Vec3::from_array(w.map(|x| x as f32))).and_then(Vec3::try_normalize);
            let angle = get("angle").unwrap_or(45.);
            if !(1. ..=180.).contains(&angle) {
                return Err(format!("angle is {angle}. It needs 1 to 180 degrees."));
            }
            Measure::Slope { way: way.ok_or("needs a way to face, such as \"top\".")?, angle: angle.to_radians() as f32 }
        }
        "near" => {
            let name = v.get("part").and_then(Value::as_str).ok_or("needs the name of a part.")?;
            let part = model.parts.iter().position(|p| p.name == name).ok_or_else(|| {
                let best = nearest(name, model.parts.iter().map(|p| p.name.as_str()));
                format!("there is no part \"{name}\".{}", best.map_or(String::new(), |b| format!(" Did you mean \"{b}\"?")))
            })?;
            Measure::Near { part, width: width(None)? }
        }
        _ => return Err(format!("there is no such mask. There is {}.", KINDS.join(", "))),
    };
    Ok((measure, strength as f32))
}

/// Every measure of a plan at every texel that needs it.
pub struct Marks {
    lists: Vec<Vec<u16>>,
}
impl Marks {
    /// `wants` says for each material which measures it needs, one bit each.
    /// `known` has the lists that are there already, one place for each measure.
    #[allow(clippy::too_many_arguments)]
    pub fn new(model: &Model, plan: &Plan, t: &Texels, forms: &[Option<Form>], shade: &Sky, world: &[Vec3], quality: Quality, wants: &[u32], mut known: Vec<Option<Vec<u16>>>) -> Self {
        let floor = model.bounds().map_or(0., |b| b.min.y) as f32;
        let all: Vec<u32> = (0..t.size * t.size)
            .into_par_iter()
            .map(|i| {
                if t.face[i] == EMPTY {
                    return 0;
                }
                let f = &t.faces[t.face[i] as usize];
                let p = &model.parts[f.part as usize];
                let m = p.solid.surfaces[p.solid.owner[f.triangle as usize] as usize].material.or(p.material);
                m.and_then(|m| wants.get(m as usize)).copied().unwrap_or(0)
            })
            .collect();
        let each = |k: usize, f: &(dyn Fn(usize) -> f32 + Sync)| -> Vec<u16> {
            let one = |i: usize| if all[i] & 1 << k == 0 { 0 } else { (f(i).clamp(0., 1.) * 65535.).round() as u16 };
            (0..all.len()).into_par_iter().map(one).collect()
        };
        // A band narrower than a few texels is averaged over the texel.
        let spread = |i: usize, width: f32, f: &dyn Fn(Vec3) -> f32| {
            let face = &t.faces[t.face[i] as usize];
            let p = face.point(t.at[i]);
            if width > 6. * face.right.length().max(face.up.length()) {
                return f(p);
            }
            let at = |x: f32, y: f32| f(p + face.right * x + face.up * y);
            (0..16).map(|k| at((k % 4) as f32 * 0.25 - 0.375, (k / 4) as f32 * 0.25 - 0.375)).sum::<f32>() / 16.
        };
        let band = |d: f32| (2. * (1. - d)).clamp(0., 1.);
        let make = |(k, m): (usize, &Measure)| match m {
            Measure::Edges { width } | Measure::Corners { width } => {
                let side = usize::from(matches!(m, Measure::Corners { .. }));
                let lines: Vec<Option<Edges>> = forms.iter().map(|f| f.as_ref().map(|f| f.lines(*width))).collect();
                each(k, &|i| {
                    let f = &t.faces[t.face[i] as usize];
                    let (Some(l), Some(form)) = (&lines[f.part as usize], &forms[f.part as usize]) else { return 0. };
                    let width = form.band(f.triangle, *width);
                    spread(i, width, &|p| band(1. - l.at(p, width).0[side]))
                })
            }
            Measure::Cavities { width } => {
                let mut probes = super::Probes::new(t, world, quality);
                probes.look(model, shade, Some(*width));
                let open = probes.spread(t, world);
                each(k, &|i| super::noise::smooth(0.04, 0.55, 1. - open[i]))
            }
            Measure::Near { part, width } => {
                let solid = &model.parts[*part].solid;
                let list: Vec<[Vec3; 3]> = (0..solid.triangles.len()).map(|t| solid.corners(t).map(|p| p.as_vec3() + world[*part])).collect();
                let scene = Scene::new(&list);
                each(k, &|i| {
                    let own = world[t.faces[t.face[i] as usize].part as usize];
                    spread(i, *width, &|p| band(scene.distance(p + own, *width) / width))
                })
            }
            Measure::Height { at, width, below } => each(k, &|i| {
                let f = &t.faces[t.face[i] as usize];
                let y = f.point(t.at[i]).y + world[f.part as usize].y - floor;
                let up = super::noise::smooth(at - width * 0.5, at + width * 0.5, y);
                if *below { 1. - up } else { up }
            }),
            Measure::Slope { way, angle } => each(k, &|i| {
                let f = &t.faces[t.face[i] as usize];
                let off = libm::acosf(f.smooth(t.at[i]).dot(*way).clamp(-1., 1.));
                super::noise::smooth(angle + 0.13, angle - 0.13, off)
            }),
        };
        let lists = plan.measures.iter().enumerate().map(|(k, m)| known.get_mut(k).and_then(Option::take).unwrap_or_else(|| make((k, m))));
        Self { lists: lists.collect() }
    }
    pub fn of(lists: Vec<Vec<u16>>) -> Self {
        Self { lists }
    }
    /// One measure at every texel.
    pub fn remember(&self, k: usize) -> Vec<u8> {
        let mut p = Pack::default();
        p.runs(&self.lists[k]);
        p.0
    }
    /// None unless the list has one entry for each of `texels`.
    pub fn recall(bytes: &[u8], texels: usize) -> Option<Vec<u16>> {
        Unpack(bytes).runs(texels)
    }
    pub fn at(&self, i: usize, out: &mut [f32; ROOM]) {
        self.lists.iter().zip(out).for_each(|(l, o)| *o = f32::from(l[i]) / 65535.);
    }
}
pub type Kept = ([u8; 32], Arc<Marks>);
