//! From a material's words to the layers of one point: the bare surface of its
//! family, then wear, then dirt.
//!
//! Base colours come from `Look`, which a recipe's `color` replaces. Metals
//! use measured reflectance at normal incidence, and other surfaces stay
//! between the albedo of charcoal (0.02) and of fresh snow (0.85), with most
//! between 0.04 and 0.6 (Akenine-Möller, Haines and Hoffman, "Real-Time
//! Rendering", 4th edition, chapter 9).
use super::{
    decal::Stamp,
    form::Near,
    layer::Layer,
    metal, mineral,
    noise::{Spot, cells, change, cloud, haze, holds, rim, smooth},
    soft, timber,
};
use crate::kernel::{
    doc::Material,
    preview::material::{Look, hex},
};
use glam::Vec3;
use serde_json::Value;

/// What a point knows about its place. Lengths are metres.
pub struct Site<'a> {
    /// In the piece's own axes: x along the grain. From the piece's middle.
    pub p: Spot,
    /// In the part's space, the same across pieces.
    pub q: Spot,
    /// The normal in the piece's axes and in the part's.
    pub n: Vec3,
    pub m: Vec3,
    pub piece: &'a super::form::Piece,
    /// The width of a texel.
    pub texel: f32,
    /// What the texel shows of edges and corners, share by share.
    pub near: &'a [Near],
    /// The width of a rounded edge and how far wear and dirt spread from it,
    /// in texels.
    pub round: f32,
    pub rub: f32,
    /// 0 to 1 toward an outer edge and into an inner corner, on average.
    pub edge: f32,
    pub crease: f32,
    /// How wide a band wear takes along a long edge.
    pub reach: f32,
    /// The share of open sky.
    pub sky: f32,
    /// Metres above the lowest point, or far when it does not matter. Infinite
    /// when dirt is laid on elsewhere.
    pub ground: f32,
}
impl Site<'_> {
    /// Differs from piece to piece, 0 to 1.
    pub fn chance(&self, k: u32) -> f32 {
        super::noise::random(self.piece.seed, k)
    }
    /// 1 where a band along an edge is wide enough for the image to show a
    /// pattern on it, down to 0 for a hair line. `spread` is the share of the
    /// reach that the band covers.
    fn clear(&self, spread: f32) -> f32 {
        smooth(2., 6., self.round + self.rub * 1.4 * spread.clamp(0., 1.))
    }
    /// A place in a pattern of its own for every piece.
    pub fn own(&self, seed: u32) -> Spot {
        let k = self.piece.seed ^ seed.wrapping_mul(0x9e37_79b1);
        self.p + Vec3::new((k & 1023) as f32, (k >> 10 & 1023) as f32, (k >> 20 & 1023) as f32) * 0.037
    }
    /// Along the surface, seen along the axis it faces most.
    pub fn flat(&self, p: Spot, n: Vec3) -> Spot {
        let a = n.abs();
        if a.x > a.y && a.x > a.z {
            p.plane(2, 1, 0.)
        } else if a.y > a.z {
            p.plane(0, 2, 0.)
        } else {
            p.plane(0, 1, 0.)
        }
    }
}

/// One point of a finished surface.
#[derive(Clone, Copy, Debug)]
pub struct Film {
    /// Linear.
    pub color: Vec3,
    pub rough: f32,
    pub metal: f32,
    /// Metres above the shape.
    pub height: f32,
}
impl Film {
    pub fn mix(self, o: Self, t: f32) -> Self {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Self { color: self.color.lerp(o.color, t), rough: f(self.rough, o.rough), metal: f(self.metal, o.metal), height: f(self.height, o.height) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// Named by no preset: an even coat in one colour.
    Plain,
    Steel,
    Stainless,
    Gunmetal,
    Iron,
    Aluminium,
    Titanium,
    Chrome,
    Silver,
    Brass,
    Bronze,
    Copper,
    Gold,
    Rust,
    Paint,
    Plastic,
    Rubber,
    Carbon,
    Wood,
    Oak,
    Walnut,
    Leather,
    Fabric,
    Glass,
    Ceramic,
    Concrete,
    Stone,
    Brick,
    Skin,
    Bone,
    Plaster,
    Rooftile,
    Foliage,
}
use Family::*;
pub const FAMILIES: [(&str, Family); 32] = [
    ("steel", Steel),
    ("stainless", Stainless),
    ("gunmetal", Gunmetal),
    ("iron", Iron),
    ("aluminium", Aluminium),
    ("titanium", Titanium),
    ("chrome", Chrome),
    ("silver", Silver),
    ("brass", Brass),
    ("bronze", Bronze),
    ("copper", Copper),
    ("gold", Gold),
    ("rust", Rust),
    ("paint", Paint),
    ("plastic", Plastic),
    ("rubber", Rubber),
    ("carbon", Carbon),
    ("wood", Wood),
    ("oak", Oak),
    ("walnut", Walnut),
    ("leather", Leather),
    ("fabric", Fabric),
    ("glass", Glass),
    ("ceramic", Ceramic),
    ("concrete", Concrete),
    ("stone", Stone),
    ("brick", Brick),
    ("skin", Skin),
    ("bone", Bone),
    ("plaster", Plaster),
    ("rooftile", Rooftile),
    ("foliage", Foliage),
];

/// Settings of one material, ready to evaluate.
#[derive(Clone, Debug)]
pub struct Recipe {
    pub family: Family,
    pub look: Look,
    pub wear: f32,
    pub dirt: f32,
    /// How much larger than life the pattern is.
    pub scale: f32,
    pub seed: u32,
    pub eye: bool,
    /// The colour between bricks, when a recipe says so.
    pub mortar: Option<Vec3>,
    /// Fine bumps all over, in the normal and roughness images.
    pub relief: Option<Relief>,
    /// Somebody chose the scale.
    pub scaled: bool,
    /// Drawn by a material of the project, so nothing is painted here.
    pub shared: bool,
    /// What lies over it, from the bottom to the top.
    pub layers: Vec<Layer>,
}
/// How a piece was cast or beaten into shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relief {
    /// Low, soft pebbles, as on machine parts and stoves.
    Cast,
    /// Sharper grit from a sand mould, as on hydrants and drain covers.
    Sand,
    /// Shallow dents from a hammer.
    Hammered,
}
/// How far the noise of worn edges strays from its middle.
const SPREAD: f32 = 0.15;
/// How used something looks when nothing says so.
const WEAR: f32 = 0.15;
const DIRT: f32 = 0.15;

/// A recipe's seed, far from the next one, so that a pattern can count on from
/// it. The top bits stay free, or the counting would run over.
fn spread(seed: f64) -> u32 {
    let far = (seed as u64).wrapping_mul(7919);
    (far ^ far >> 32) as u32 & 0x3fff_ffff
}

impl Recipe {
    pub fn new(m: Option<&Material>, all: &serde_json::Map<String, Value>) -> Self {
        let Some(m) = m else {
            return Self { family: Plain, look: Look::clay(), wear: 0., dirt: 0., scale: 1., seed: 0, eye: false, mortar: None, relief: None, scaled: false, shared: false, layers: vec![] };
        };
        let number = |k: &str| m.settings.get(k).and_then(Value::as_f64).map(|x| x as f32);
        let whole = |k: &str| all.get(k).and_then(Value::as_f64).map(|x| x as f32);
        let family = m.preset.as_deref().and_then(|p| FAMILIES.iter().find(|f| f.0 == p)).map_or(Plain, |f| f.1);
        // A material that names nothing is a plain colour and stays clean.
        let (wear, dirt) = if family == Plain { (0., 0.) } else { (WEAR, DIRT) };
        Self {
            family,
            look: Look::of(m),
            wear: number("wear").or(whole("wear")).unwrap_or(wear).clamp(0., 1.),
            dirt: number("dirt").or(whole("dirt")).unwrap_or(dirt).clamp(0., 1.),
            scale: number("scale").unwrap_or(1.).max(1e-3),
            seed: spread(m.settings.get("seed").and_then(Value::as_f64).unwrap_or(0.)),
            eye: crate::kernel::eye::is_eye(m),
            mortar: m.settings.get("mortar").and_then(Value::as_str).map(super::decal::color),
            relief: m.settings.get("relief").and_then(Value::as_str).and_then(|x| match x {
                "cast" => Some(Relief::Cast),
                "sand" => Some(Relief::Sand),
                "hammered" => Some(Relief::Hammered),
                _ => None,
            }),
            scaled: number("scale").is_some(),
            shared: m.shared.is_some(),
            layers: vec![],
        }
    }
    /// Only what says how the pattern lies and where dirt gathers. The rest is
    /// blank.
    pub fn laid(&self) -> Self {
        Self { look: Look::clay(), wear: 0., relief: None, scaled: false, layers: vec![], ..*self }
    }
    /// Glass keeps its one colour, so that it stays clear and smooth. An eye
    /// has a picture of its own, see `crate::kernel::eye`.
    pub fn textured(&self) -> bool {
        !self.shared && !self.eye && self.family != Glass && !self.look.clear()
    }
    /// Fine patterns grow a little, up to three times life size, until the
    /// finished image can show them.
    pub fn fit(&mut self, texel: f32) {
        self.layers.iter_mut().for_each(|l| l.recipe.fit(texel));
        if let Some(m) = self.family.motif() {
            self.scale *= m.growth(m.size * self.scale, texel);
        }
    }
    /// How uneven age has made a surface. New things are even all over.
    pub fn age(&self) -> f32 {
        self.wear.max(self.dirt)
    }
    /// The finished surface and its own light. `marks` are the masks that the
    /// layers ask for, at this point.
    pub fn film(&self, s: &Site, stamps: &[Stamp], marks: &[f32]) -> (Film, Vec3) {
        let mut film = self.bare(s);
        // Signs go with the coat that they were painted on.
        let mut gone = 0f32;
        for l in &self.layers {
            let share = l.cover(s, marks, self.seed);
            if l.on.is_empty() && !l.except.is_empty() {
                gone = gone.max(1. - share);
            }
            if share > 0. {
                let top = l.recipe.bare(s);
                film = film.mix(Film { height: film.height + top.height + l.thick, ..top }, share);
            }
        }
        let k = 1. / self.scale;
        let near = Site { p: s.p * k, q: s.q * k, texel: s.texel * k, piece: s.piece, ..*s };
        let mut glow = Vec3::ZERO;
        if !stamps.is_empty() {
            let rub = haze(s.q, 0.03, 5, 0.68, self.seed + 51, s.texel);
            let chips = self.worn(&near, 0.12).max(smooth(0.98 - 0.42 * self.wear, 1.02 - 0.40 * self.wear, rub + 0.12) * smooth(0.02, 0.15, self.wear));
            for d in stamps {
                film = d.lay(*s.q, s.m, s.texel, chips.max(gone), film, &mut glow);
            }
        }
        (self.soil(&near, film), glow)
    }
    /// The material by itself, without layers, signs and dirt.
    pub fn bare(&self, s: &Site) -> Film {
        let base = Film { color: self.look.color, rough: self.look.roughness, metal: self.look.metal, height: 0. };
        // Patterns shrink instead of growing the numbers everywhere.
        let k = 1. / self.scale;
        let near = Site { p: s.p * k, q: s.q * k, texel: s.texel * k, piece: s.piece, ..*s };
        let real = s;
        let s = near;
        let mut film = match self.family {
            Plain | Glass => base,
            Steel | Stainless | Gunmetal | Iron | Aluminium | Titanium | Chrome | Silver | Brass | Bronze | Copper | Gold => {
                metal::film(self, &s, base)
            }
            Rust => metal::rust(self, &s, base),
            Paint => metal::paint(self, &s, base),
            Plastic => soft::plastic(self, &s, base),
            Rubber => soft::rubber(self, &s, base),
            Carbon => soft::carbon(self, &s, base),
            Leather => soft::leather(self, &s, base),
            Fabric => soft::fabric(self, &s, base),
            Skin => soft::skin(self, &s, base),
            Wood | Oak | Walnut => timber::film(self, &s, base),
            Bone => mineral::bone(self, &s, base),
            Ceramic => mineral::ceramic(self, &s, base),
            Concrete => mineral::concrete(self, &s, base),
            Stone => mineral::stone(self, &s, base),
            Brick => mineral::brick(self, &s, base),
            Plaster => mineral::plaster(self, &s, base),
            Rooftile => mineral::rooftile(self, &s, base),
            Foliage => soft::foliage(self, &s, base),
        };
        film.height *= self.scale;
        self.bumps(real, &mut film);
        film
    }
    /// Fine bumps on top of the pattern. They grow a little, up to four times
    /// life size, until the image can show them, and what is still too fine
    /// makes the surface rougher instead.
    fn bumps(&self, s: &Site, film: &mut Film) {
        let Some(relief) = self.relief else { return };
        let motif = relief.motif();
        let size = motif.size * motif.growth(motif.size, s.texel);
        let seen = holds(size, s.texel);
        let seed = self.seed + 61;
        let up = match relief {
            Relief::Cast => {
                let pit = cells(s.q / (size * 3.), 1., seed + 1);
                (cloud(s.q, size, 3, 0.55, seed, s.texel) - smooth(0.3, 0.05, pit.near) * smooth(0.6, 0.8, pit.random(3))) * 0.07
            }
            Relief::Sand => cloud(s.q, size, 3, 0.75, seed, s.texel) * 0.10,
            Relief::Hammered => {
                // Every blow leaves a shallow bowl, and they meet in ridges.
                let blow = cells(s.q / size, 1., seed);
                (blow.near * blow.near).min(1.2) * 0.16
            }
        };
        film.height += up * size * seen;
        let grit = if relief == Relief::Hammered { 0.03 } else { 0.14 };
        film.rough = (film.rough + grit * (1.1 - 0.5 * seen)).min(1.);
        film.color *= 1. + (up * 1.5).clamp(-0.12, 0.06) * seen;
    }
    /// How far wear has gone here, 0 to 1. Edges go first, in uneven bites,
    /// then the open parts of a face.
    /// `soft` is how gradual the rim is: small for chips, large for rubbing.
    pub fn worn(&self, s: &Site, soft: f32) -> f32 {
        if self.wear <= 0. {
            return 0.;
        }
        // Bites are as large as the band is wide, on a slower rhythm of busy
        // and quiet stretches.
        let bite = cloud(s.q, s.reach * 2.4, 5, 0.72, self.seed + 31, s.texel);
        let busy = cloud(s.q, s.reach * 14., 3, 0.6, self.seed + 32, s.texel);
        let step = 1.5 * change(s.reach * 2.4, 5, 0.72, s.texel) * 0.75;
        // The share of a sharp edge that is bare, which leaves new things alone
        // and rises evenly. The noise is close to a bell curve, so its
        // logistic twin gives the threshold for a share.
        let share = self.wear.powf(1.1).clamp(1e-4, 0.995);
        let least = 0.55 * SPREAD * libm::logf((1. - share) / share);
        // Rounder edges hold out longer, the more so on new things.
        let round = 1. + 0.8 * (1. - self.wear);
        // Single bites on a hair line would look like dots, so it shows how
        // much of it is bare on average.
        let clear = s.clear(0.15 + 1.15 * self.wear);
        let edge = s.near.iter().filter(|n| n.edge > 0.).map(|n| {
            // The band also grows wider.
            let sure = (n.edge - 1.) * round - least + 0.5 * self.wear;
            let even = share * (1. + busy * 0.5) * n.edge * n.edge;
            let bare = if clear > 0. { even + (rim(0., soft, sure + bite * 0.75 + busy * 0.6, step) - even) * clear } else { even };
            bare * smooth(0., 0.12, n.edge) * n.share
        });
        let edge: f32 = edge.sum();
        let step = 1.5 * change(0.09, 6, 0.6, s.texel) * 0.5;
        // Only hard use bares open faces. Earlier, chips there look like faults.
        let open = if self.wear > 0.6 {
            let bare = haze(s.q, 0.09, 6, 0.6, self.seed + 33, s.texel) + (self.wear - 0.75) * 0.5;
            rim(0.62, 0.65 + soft * 0.6, bare, step) * smooth(0.6, 0.85, self.wear)
        } else {
            0.
        };
        edge.max(open * s.sky)
    }
    /// Dirt gathers softly in corners, in sheltered places and near the
    /// ground, and lies thicker on what faces up. The shape says where it can
    /// gather, and noise only makes that uneven (Wong, Ng and Heng, "A
    /// Geometry Dependent Texture Generation Framework for Simulating Surface
    /// Imperfections", 1997).
    fn soil(&self, s: &Site, film: Film) -> Film {
        if self.dirt <= 0. || s.ground == f32::INFINITY {
            return film;
        }
        let corner: f32 = s.near.iter().map(|n| n.crease * n.crease * n.share).sum();
        let broad = haze(s.q, 0.2, 3, 0.5, self.seed + 41, s.texel);
        let grain = haze(s.q, 0.014, 5, 0.75, self.seed + 43, s.texel);
        let amount = self.covered(corner, s.sky, s.m.y, s.ground, broad, grain);
        let mud = mud(film.color) * (0.75 + 0.5 * haze(s.q, 0.012, 3, 0.6, self.seed + 42, s.texel));
        let dirt = Film { color: mud, rough: 0.92, metal: 0., height: film.height + 4e-5 };
        film.mix(dirt, amount)
    }
    /// How far up from the ground dirt splashes, in metres.
    pub fn splash(&self) -> f32 {
        if self.dirt > 0. { 0.05 + 0.3 * self.dirt } else { 0. }
    }
    /// How much of the surface dirt hides, from 0 to 1.
    fn covered(&self, corner: f32, sky: f32, up: f32, ground: f32, broad: f32, grain: f32) -> f32 {
        let shelter = smooth(0.1, 0.85, 1. - sky) * (0.7 + 0.5 * up.max(0.));
        let low = (1. - smooth(0., self.splash(), ground)) * (0.35 + 0.5 * self.dirt);
        let place = 1. - (1. - corner.min(1.)) * (1. - shelter.min(1.)) * (1. - low);
        let thick = 3. * self.dirt * (place + 0.25 * self.dirt * broad) * (0.65 + 0.7 * broad) * (0.45 + 1.1 * grain);
        // Specks that fall at random hide this much of the ground.
        (1. - libm::expf(-thick)) * 0.95
    }
    /// How much dirt hides at a place, 0 to 1, without its grain.
    pub fn gathers(&self, q: Vec3, n: Vec3, sky: f32, ground: f32) -> f32 {
        let broad = haze(q, 0.9, 2, 0.5, self.seed + 41, 0.);
        self.covered(0., sky, n.y, ground, broad, 0.5)
    }
    /// What full dirt makes of a surface that is `clean` on average: a factor
    /// for its colour, never lighter.
    pub fn soiled(&self, clean: Vec3) -> Vec3 {
        (mud(clean) / clean.max(Vec3::splat(1e-3))).min(Vec3::ONE)
    }
}
/// Dust turns pale on dark things, grime turns pale things dark.
fn mud(on: Vec3) -> Vec3 {
    hex(0x4a4036).lerp(hex(0x6b6357), smooth(0.15, 0.02, on.element_sum() / 3.))
}
