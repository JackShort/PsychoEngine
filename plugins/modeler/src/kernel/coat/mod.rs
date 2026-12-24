//! Feathers, fur, scales, shingles, leaves and straw: many small pieces that
//! lie on a finished part and overlap. Owner: coat.
//!
//! # Loose pieces
//!
//! A coat belongs to a part, like its decals, and grows once the part's shape,
//! its paint and its bones are done. It is no solid. So no boolean, bevel or
//! unwrap ever meets a piece, and the colliders, the weight and every check
//! read the body alone, without a rule for each of them. What does see the
//! pieces: the pictures, the export, the count of triangles and the levels.
//!
//! # What a piece is
//!
//! Three forms were laid on one body of 0.2 m², 34 cm long, and compared in
//! the game's own look at 0.3, 1 and 5 m:
//!
//! | Form | Pieces | Triangles | File | What it looks like |
//! | --- | --- | --- | --- | --- |
//! | Curved shells of 20 triangles | 5,000 | 100,000 | 17.1 MB | Cut paper at every distance, with a hard rim round each |
//! | Cards of 4 to 8 triangles with a cut-out picture | 5,000 to 8,000 | 32,000 to 40,000 | 3.6 MB | Down, feathers and fur, down to single barbs and hairs |
//! | 12 copies of the body with a pattern of hairs | | 47,600 | 2.2 MB | Short fur, even softer, but combed flat views show the layers |
//!
//! On the graphics processor (Apple M-series, 1690 x 950, 16 to 20 ms a picture
//! with shadows) the three differ no more than one measurement does from the
//! next, so triangles and bytes decide. Cards win for feathers, fur, leaves
//! and straw. Copies of the body need their own seamless
//! coordinates, a cutout for each layer and as many triangles again for every
//! detail of the body, so short fur takes small cards instead. Scales and
//! shingles are hard and have a real rim, so they get one.
//!
//! What took the look of cut paper away, in this order: a picture with single
//! hairs or barbs; normals that lean toward the body's own, so that light goes
//! over the coat and not over each card; a darker root; and colours that vary
//! by 10%, not 30%.
//!
//! # Where they lie
//!
//! Places are drawn evenly over the area and thinned out by sample elimination
//! (Yuksel, "Sample Elimination for Generating Poisson Disk Sample Sets",
//! 2015), so there are neither clumps nor rows. Scales and shingles do lie in
//! rows, where the surface runs with the direction. Directions come from the
//! recipe, are laid into the surface and spread to where they say nothing, as
//! in Turk, "Texture Synthesis on Surfaces" (2001). A piece follows the body
//! from its root to its tip, so it neither floats nor sinks in.
//!
//! Shingles and straw cover roofs, which have hard edges. There each face is
//! covered by itself: shingles in rows that are counted from the eave up, as a
//! roofer lays them, and cut to the width of the face. No piece goes past the
//! side of a face, and past the eave only by a tenth or a fifth of its length.
//! Where two faces fall away from each other a row of pieces lies over the
//! edge, and the underside stays bare.
//!
//! The forms of a feather follow Chen, Xu, Guo and Shum, "Modeling and
//! Rendering of Realistic Feathers" (2002) and Streit and Heidrich, "A
//! Biologically-Parameterized Feather Model" (2002): a shaft with barbs on
//! both sides that leave it at an angle and bend toward the tip.
mod blade;
mod flow;
mod gaps;
mod lay;
mod picture;
mod place;
mod roof;
#[cfg(test)]
mod tests;
mod tint;

pub use blade::Blade;
pub use picture::{CUTOFF, Picture};
pub use place::thin;
pub use tint::{Reader, Tints, tints};

use crate::kernel::{
    check::body::Body,
    doc::Ref,
    fault::{Fault, Result},
    shade::{Shaded, shade},
    solid::Solid,
};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Triangles that one coat may have.
pub const MOST: usize = 400_000;
/// Unless the recipe says otherwise.
pub const BUDGET: usize = 40_000;
/// Enough places to feel how the limbs of a body run.
const PLACES: usize = 3000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Feathers,
    Down,
    Fur,
    Scales,
    Shingles,
    Leaves,
    Straw,
}
/// What a recipe asks for. Angles in degrees, lengths in metres.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Coat {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// A shape to lay instead. It lies on the ground with its front as the tip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub piece: Option<Ref>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    /// How many pieces lie over one another.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<f64>,
    /// How far a piece stands up at its root, and how far it turns down again
    /// on its way to the tip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lift: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bend: Option<f64>,
    /// Which way the tips point, near some places or everywhere.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flow: Vec<Way>,
    /// Along the limbs of the body instead.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub along: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<Region>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bare: Vec<Region>,
    /// How much pieces differ, from 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vary: Option<f64>,
    /// Instead of the paint below, and what the tips fade to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triangles: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
}
/// A direction, and the place where it holds. Without one it holds everywhere.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Way {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[f64; 3]>,
    pub way: [f64; 3],
}
/// The name of a surface, or a shape around some of the body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Region {
    Named(String),
    Inside(Ref),
}
impl Coat {
    /// Every shape that has to be ready first.
    pub fn shapes(&self) -> Vec<Ref> {
        let inside = |r: &Region| if let Region::Inside(n) = r { Some(*n) } else { None };
        self.piece.into_iter().chain(self.on.iter().chain(&self.bare).filter_map(inside)).collect()
    }
    pub fn shapes_mut(&mut self) -> Vec<&mut Ref> {
        fn inside(r: &mut Region) -> Option<&mut Ref> {
            if let Region::Inside(n) = r { Some(n) } else { None }
        }
        self.piece.iter_mut().chain(self.on.iter_mut().chain(&mut self.bare).filter_map(inside)).collect()
    }
    /// The same coat without its colours, which move no piece.
    pub fn form(&self) -> Self {
        Self { color: None, tip: None, roughness: None, ..self.clone() }
    }
    /// What it is called in messages and materials.
    pub fn name(&self) -> &'static str {
        match self.kind.filter(|_| self.piece.is_none()) {
            Some(Kind::Feathers) => "feathers",
            Some(Kind::Down) => "down",
            Some(Kind::Fur) => "fur",
            Some(Kind::Scales) => "scales",
            Some(Kind::Shingles) => "shingles",
            Some(Kind::Leaves) => "leaves",
            Some(Kind::Straw) => "straw",
            None => "pieces",
        }
    }
}

/// A place on a body: a triangle and the shares of its corners.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Root {
    pub triangle: u32,
    pub weights: [f64; 3],
}
impl Root {
    pub fn mix<T: Copy + std::ops::Mul<f64, Output = T> + std::iter::Sum>(&self, corners: [T; 3]) -> T {
        corners.into_iter().zip(self.weights).map(|(c, w)| c * w).sum()
    }
}

/// A coat that has grown, in the space of its part.
#[derive(Clone, Debug)]
pub struct Pelt {
    pub coat: Coat,
    /// Metres from root to tip and across.
    pub size: [f64; 2],
    pub blade: Arc<Blade>,
    /// Where each piece hangs on the body.
    pub roots: Vec<Root>,
    /// For a shape of the recipe, the material of each of its surfaces.
    pub paints: Vec<u32>,
    /// Which of the pictures each piece shows, and whether mirrored.
    pub looks: Vec<u8>,
    /// Where each column of each piece finds its colour.
    pub under: Vec<Root>,
    pub bright: Vec<f32>,
    /// The blade's points, piece after piece, with unit normals.
    pub points: Vec<DVec3>,
    pub normals: Vec<DVec3>,
}
impl Pelt {
    pub fn pieces(&self) -> usize {
        self.roots.len()
    }
    pub fn triangles(&self) -> usize {
        self.roots.len() * self.blade.triangles.len()
    }
    pub fn bytes(&self) -> usize {
        self.points.len() * 48 + (self.roots.len() + self.under.len()) * 32
    }
    /// For the part table: how many, how large, and what they cost.
    pub fn words(&self) -> String {
        let mm = |x: f64| (x * 1e4).round() / 10.;
        let colors: Vec<&str> = [&self.coat.color, &self.coat.tip].into_iter().filter_map(|c| c.as_deref()).collect();
        let colors = if colors.is_empty() { String::new() } else { format!(", {}", colors.join(" to ")) };
        format!("{} {} of {} x {} mm{colors}, {} triangles", self.pieces(), self.coat.name(), mm(self.size[0]), mm(self.size[1]), self.triangles())
    }
    /// Every triangle, by its points.
    pub fn corners(&self) -> impl Iterator<Item = [u32; 3]> + '_ {
        let n = self.blade.points.len() as u32;
        (0..self.roots.len() as u32).flat_map(move |p| self.blade.triangles.iter().map(move |t| t.map(|v| v + p * n)))
    }
    /// Where a point of the blade lies in the picture, for one piece.
    pub fn uv(&self, piece: usize, point: usize) -> [f32; 2] {
        self.blade.uv(self.looks[piece], point)
    }
    /// Which bones carry each piece, and how much, from the body's weights.
    pub fn weights(&self, solid: &Solid, body: &[[(u16, f32); 4]]) -> Vec<[(u16, f32); 4]> {
        let one = |r: &Root| {
            let mut sum: Vec<(u16, f32)> = vec![];
            for (v, share) in solid.triangles[r.triangle as usize].into_iter().zip(r.weights) {
                for &(bone, w) in body[v as usize].iter().filter(|w| w.1 > 0.) {
                    let w = w * share as f32;
                    match sum.iter_mut().find(|s| s.0 == bone) {
                        Some(s) => s.1 += w,
                        None => sum.push((bone, w)),
                    }
                }
            }
            sum.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            sum.resize(4, (0, 0.));
            let whole: f32 = sum.iter().map(|s| s.1).sum();
            [0, 1, 2, 3].map(|k| (sum[k].0, sum[k].1 / whole.max(1e-9)))
        };
        self.roots.iter().map(one).collect()
    }
    /// The body got so many triangles in front of its own.
    pub fn shift(&mut self, by: u32) {
        self.roots.iter_mut().chain(&mut self.under).for_each(|r| r.triangle += by);
    }
    /// The same pieces on a body whose triangles were cut smaller.
    pub fn rooted(&self, old: &Solid, new: &Solid) -> Self {
        let body = Body::new(new);
        let find = |r: &Root| {
            let p = r.mix(old.corners(r.triangle as usize));
            body.nearest(p, f64::INFINITY).map_or(*r, |n| share(new, n.triangle, n.point))
        };
        Self { roots: self.roots.iter().map(find).collect(), under: self.under.iter().map(find).collect(), ..self.clone() }
    }
    /// Move every piece whole, as `m` says for it.
    pub fn moved(&self, m: impl Fn(usize) -> glam::DAffine3) -> Self {
        let n = self.blade.points.len();
        let mut out = self.clone();
        for p in 0..self.roots.len() {
            let m = m(p);
            for v in p * n..(p + 1) * n {
                out.points[v] = m.transform_point3(self.points[v]);
                out.normals[v] = m.transform_vector3(self.normals[v]).normalize_or(self.normals[v]);
            }
        }
        out
    }
}

/// A body as the coat needs it: to measure from, and with smooth normals.
struct Ground<'a> {
    solid: &'a Solid,
    body: Body,
    shaded: Shaded,
}
impl<'a> Ground<'a> {
    fn new(solid: &'a Solid) -> Self {
        Self { solid, body: Body::new(solid), shaded: shade(solid) }
    }
    fn point(&self, r: &Root) -> DVec3 {
        r.mix(self.solid.corners(r.triangle as usize))
    }
    fn normal(&self, r: &Root) -> DVec3 {
        let t = r.triangle as usize;
        r.mix(self.shaded.triangles[t].map(|v| self.shaded.normals[v as usize])).normalize_or(self.solid.normal(t))
    }
    /// The nearest place on the surface.
    fn nearest(&self, p: DVec3) -> Option<(Root, DVec3)> {
        let near = self.body.nearest(p, f64::INFINITY)?;
        Some((self.root(near.triangle, near.point), near.point))
    }
    fn root(&self, triangle: u32, p: DVec3) -> Root {
        share(self.solid, triangle, p)
    }
}
fn share(solid: &Solid, triangle: u32, p: DVec3) -> Root {
    let [a, b, c] = solid.corners(triangle as usize);
    let n = (b - a).cross(c - a);
    let whole = n.length_squared().max(1e-300);
    let share = |x: DVec3, y: DVec3| ((x - p).cross(y - p).dot(n) / whole).clamp(0., 1.);
    let u = share(b, c);
    let v = share(c, a).min(1. - u);
    Root { triangle, weights: [u, v, 1. - u - v] }
}
/// The coats of a part that moved whole.
pub fn carry(pelts: &[Arc<Pelt>], m: glam::DAffine3) -> Vec<Arc<Pelt>> {
    pelts.iter().map(|p| Arc::new(p.moved(|_| m))).collect()
}

/// The shapes a coat names, in the space of the part.
pub struct Shapes {
    pub piece: Option<Arc<Solid>>,
    pub on: Vec<Area>,
    pub bare: Vec<Area>,
}
pub enum Area {
    /// Surfaces of the body by their number.
    Surfaces(Vec<u32>),
    Inside(Body),
}
impl Area {
    fn holds(&self, solid: &Solid, r: &Root, p: DVec3) -> bool {
        match self {
            Self::Surfaces(list) => list.contains(&solid.owner[r.triangle as usize]),
            Self::Inside(body) => body.nearest(p, f64::INFINITY).is_some_and(|n| n.signed <= 0.),
        }
    }
}

/// Grow a coat on a body.
pub fn grow(coat: &Coat, solid: &Solid, shapes: &Shapes) -> Result<Pelt> {
    let ground = Ground::new(solid);
    let plan = lay::Plan::new(coat, shapes)?;
    let field = place::Field::new(&ground, shapes, plan.under());
    if field.area <= 0. {
        return Err(Fault::new("coat_nowhere", format!("The {} find no place on the part.", coat.name()))
            .fix("Look at `on` and `bare`: a shape there has to lie around some of the body's surface."));
    }
    let limbs = coat.along.then(|| flow::limbs(&ground, &field.even(PLACES, 1)));
    let flow = flow::Flow::new(&ground, &plan.ways, limbs);
    lay::lay(coat, &ground, &field, &flow, &plan)
}
