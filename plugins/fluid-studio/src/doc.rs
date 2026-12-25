//! What a recipe describes, as plain data. Metres, seconds, Y up. Heat is in
//! kelvin above the air, and one unit of smoke or fuel is as thick as the
//! recipe's source makes it.
use serde::{Deserialize, Serialize};

pub type V3 = [f32; 3];

/// Everything that decides a simulation. The same document, engine and
/// graphics card give the same volume, to the bit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Doc {
    /// Edge of a cell in metres.
    pub cell: f32,
    /// How long the simulation is, after `warm`.
    pub seconds: f32,
    pub fps: f32,
    pub seed: u32,
    /// Seconds that run before the first picture.
    pub warm: f32,
    /// Bytes on the graphics card, in MiB.
    pub memory: Option<u32>,
    /// Temperature of the air in kelvin.
    pub air: f32,
    /// Height of a floor that nothing passes.
    pub ground: Option<f32>,
    pub wind: V3,
    pub gas: Gas,
    pub burning: Burning,
    pub turbulence: Noise,
    pub breakup: Noise,
    pub sources: Vec<Source>,
    pub colliders: Vec<Collider>,
    pub forces: Vec<Force>,
    pub repeat: Option<Repeat>,
    /// Shape finer than the cells, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Detail>,
    pub look: Look,
}
impl Default for Doc {
    fn default() -> Self {
        Self {
            cell: 0.02,
            seconds: 4.,
            fps: 24.,
            seed: 1,
            warm: 0.,
            memory: None,
            air: 293.,
            ground: None,
            wind: [0.; 3],
            gas: Gas::default(),
            burning: Burning::default(),
            turbulence: Noise { strength: 0., scale: 0.2, speed: 1., settle: 0. },
            breakup: Noise { strength: 0., scale: 0.05, speed: 2., settle: 0. },
            sources: vec![],
            colliders: vec![],
            forces: vec![],
            repeat: None,
            detail: None,
            look: Look::default(),
        }
    }
}
impl Doc {
    /// Frames of the finished piece. A loop ends one frame before it starts
    /// again.
    pub fn frames(&self) -> u32 {
        let seconds = self.repeat.as_ref().map_or(self.seconds, |r| r.seconds);
        ((seconds * self.fps).round() as u32).max(1)
    }
    pub fn warm_frames(&self) -> u32 {
        (self.warm * self.fps).round() as u32
    }
    /// Every body, sources first.
    pub fn bodies(&self) -> impl Iterator<Item = &Body> {
        self.sources.iter().map(|s| &s.body).chain(self.colliders.iter().map(|c| &c.body))
    }
    pub fn models(&self) -> impl Iterator<Item = &Model> {
        self.bodies().filter_map(|b| if let Shape::Model(m) = &b.shape { Some(&**m) } else { None })
    }
    /// Every model with the name of its source or collider.
    pub fn models_mut(&mut self) -> impl Iterator<Item = (&str, &mut Model)> {
        let sources = self.sources.iter_mut().map(|s| (s.name.as_str(), &mut s.body));
        let all = sources.chain(self.colliders.iter_mut().map(|c| (c.name.as_str(), &mut c.body)));
        all.filter_map(|(n, b)| if let Shape::Model(m) = &mut b.shape { Some((n, &mut **m)) } else { None })
    }
    pub fn burns(&self) -> bool {
        self.sources.iter().any(|s| s.fuel > 0.)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Gas {
    /// 1 is the lift that hot air has.
    pub lift: f32,
    /// How much smoke pulls down, as a share of gravity for each unit.
    pub weight: f32,
    /// Share of the smoke that goes each second.
    pub fade: f32,
    /// Share of the heat lost to the air each second, apart from glowing.
    pub cool: f32,
    /// Strength that is given back to small whirls, by vorticity confinement.
    pub swirl: f32,
    /// Share of the speed lost each second.
    pub drag: f32,
    /// Smoke that goes each second wherever there is any, so that thin gas is
    /// gone first and thick gas keeps a sharp edge.
    #[serde(default)]
    pub clear: f32,
}
impl Default for Gas {
    fn default() -> Self {
        Self { lift: 1., weight: 0., fade: 0., cool: 0.1, swirl: 1., drag: 0., clear: 0. }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Burning {
    /// Share of the fuel that burns each second once it is hot.
    pub rate: f32,
    /// Kelvin above the air at which fuel catches fire.
    pub ignition: f32,
    /// Kelvin that a unit of fuel adds.
    pub heat: f32,
    /// Smoke that a unit of fuel leaves.
    pub soot: f32,
    /// Volume that a unit of fuel becomes, beyond its own.
    pub expand: f32,
    /// Seconds that young soot goes on glowing.
    pub flame: f32,
    /// How fast glowing gas cools, in kelvin a second at 2000 K.
    pub glow: f32,
    /// How much fuel waits for air: 0 burns all through, 1 only at its edge.
    pub smother: f32,
}
impl Default for Burning {
    fn default() -> Self {
        Self { rate: 6., ignition: 300., heat: 1700., soot: 0.2, expand: 1., flame: 0.25, glow: 2500., smother: 0.7 }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Noise {
    /// Metres per second each second.
    pub strength: f32,
    /// Size of the largest whirls in metres.
    pub scale: f32,
    /// How often the pattern changes each second.
    pub speed: f32,
    /// Seconds in which the strength falls to about a third, as the turbulence
    /// of a blast does. 0 keeps it up for ever.
    #[serde(default)]
    pub settle: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Shape {
    Sphere { radius: f32 },
    /// Whole edge lengths.
    Box { size: V3 },
    /// Along y. `height` is between the ends of its middle line.
    Capsule { radius: f32, height: f32 },
    /// Flat on the ground, about y.
    Ring { radius: f32, thick: f32 },
    /// Standing on its base, from `radius` to `top`.
    Cone { radius: f32, top: f32, height: f32 },
    /// A model of the project, about its own origin.
    Model(Box<Model>),
}
/// Which model, and what the simulator needs of it. The triangles are in a file
/// beside the run that has the name of what is in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Model {
    pub name: String,
    /// Only the parts with these names, or all.
    pub parts: Vec<String>,
    pub scale: V3,
    pub clip: Option<String>,
    /// How fast the clip runs, and whether it stops at its end.
    pub pace: f32,
    pub once: bool,
    /// Takes it as a skin with air inside, even if it is closed.
    pub hollow: bool,
    /// How far from its surface a source reaches, in metres.
    pub layer: Option<f32>,
    pub file: String,
    /// Corners of it before it is scaled, over the whole clip.
    pub low: V3,
    pub high: V3,
    #[serde(skip)]
    pub solid: Option<std::sync::Arc<crate::mesh::Solid>>,
}
impl Model {
    pub fn size(&self) -> glam::Vec3 {
        (glam::Vec3::from(self.high) - glam::Vec3::from(self.low)) * glam::Vec3::from(self.scale)
    }
    /// How far a source reaches from the surface. Less than two cells would
    /// leave gaps.
    pub fn layer(&self, cell: f32) -> f32 {
        self.layer.unwrap_or(0.).max(2. * cell)
    }
    /// How thick its walls are in metres, or nothing for a skin.
    pub fn thick(&self) -> f32 {
        let [x, y, z] = self.scale;
        self.solid.as_ref().and_then(|s| s.thick).map_or(0., |t| t * x.min(y).min(z))
    }
}
impl Shape {
    /// Radius of a ball about its middle that holds it.
    pub fn reach(&self) -> f32 {
        match *self {
            Self::Sphere { radius } => radius,
            Self::Box { size } => glam::Vec3::from(size).length() * 0.5,
            Self::Capsule { radius, height } => radius + height * 0.5,
            Self::Ring { radius, thick } => radius + thick,
            Self::Cone { radius, top, height } => (radius.max(top).powi(2) + height * height * 0.25).sqrt(),
            Self::Model(ref m) => (glam::Vec3::from(m.low).abs().max(glam::Vec3::from(m.high).abs()) * glam::Vec3::from(m.scale)).length(),
        }
    }
}
/// A shape and where it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Body {
    pub shape: Shape,
    pub at: V3,
    /// Degrees about x, then y, then z.
    pub turn: V3,
    /// Places by time, which `at` is added to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<Key>,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub time: f32,
    pub at: V3,
}
impl Body {
    /// Place and speed at a time. The way between keys is a smooth curve.
    pub fn place(&self, time: f32) -> (glam::Vec3, glam::Vec3) {
        let base = glam::Vec3::from(self.at);
        let k = &self.path;
        let Some((first, last)) = k.first().zip(k.last()) else { return (base, glam::Vec3::ZERO) };
        if time <= first.time || k.len() == 1 {
            return (base + glam::Vec3::from(first.at), glam::Vec3::ZERO);
        }
        if time >= last.time {
            return (base + glam::Vec3::from(last.at), glam::Vec3::ZERO);
        }
        let i = k.iter().rposition(|k| k.time <= time).unwrap_or(0).min(k.len() - 2);
        let at = |j: usize| glam::Vec3::from(k[j].at);
        let slope = |j: usize| {
            let (a, b) = (j.saturating_sub(1), (j + 1).min(k.len() - 1));
            (at(b) - at(a)) / (k[b].time - k[a].time).max(1e-6)
        };
        let span = (k[i + 1].time - k[i].time).max(1e-6);
        let t = (time - k[i].time) / span;
        let (p, q, m, n) = (at(i), at(i + 1), slope(i) * span, slope(i + 1) * span);
        let (t2, t3) = (t * t, t * t * t);
        let here = p * (2. * t3 - 3. * t2 + 1.) + m * (t3 - 2. * t2 + t) + q * (3. * t2 - 2. * t3) + n * (t3 - t2);
        let speed = (p * (6. * t2 - 6. * t) + m * (3. * t2 - 4. * t + 1.) + q * (6. * t - 6. * t2) + n * (3. * t2 - 2. * t)) / span;
        (base + here, speed)
    }
    /// Least and most of it along a direction, or of a box or ball around it,
    /// where it stands at the start.
    pub fn along(&self, d: glam::Vec3) -> (f32, f32) {
        let at = self.place(0.).0;
        let (middle, half) = match &self.shape {
            Shape::Model(m) => {
                let [low, high] = [m.low, m.high].map(|c| glam::Vec3::from(c) * glam::Vec3::from(m.scale));
                ((low + high) * 0.5, (high - low) * 0.5)
            }
            Shape::Box { size } => (glam::Vec3::ZERO, glam::Vec3::from(*size) * 0.5),
            _ => {
                let (m, r) = (at.dot(d), self.shape.reach());
                return (m - r, m + r);
            }
        };
        let turned = self.rotation().inverse() * d;
        let (m, r) = (at.dot(d) + middle.dot(turned), half.abs().dot(turned.abs()));
        (m - r, m + r)
    }
    pub fn rotation(&self) -> glam::Quat {
        let [x, y, z] = self.turn.map(f32::to_radians);
        glam::Quat::from_euler(glam::EulerRot::ZYX, z, y, x)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    pub name: String,
    pub body: Body,
    /// What the gas inside the shape is kept at, or, with `add`, what it gets
    /// each second.
    pub smoke: f32,
    pub heat: f32,
    pub fuel: f32,
    pub add: bool,
    /// Speed given to the gas in metres per second.
    pub velocity: V3,
    /// Speed away from the middle of the shape.
    pub spread: f32,
    /// Volume pushed out each second, as a share of the shape's own.
    pub pressure: f32,
    pub start: f32,
    pub stop: Option<f32>,
    /// How ragged the shape is, 0 to 1, and the size of the tatters. A size of
    /// 0 is a third of the reach of a model.
    pub rough: f32,
    pub grain: f32,
    /// How often the tatters change each second.
    pub flicker: f32,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Collider {
    pub name: String,
    pub body: Body,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Force {
    pub kind: ForceKind,
    pub at: V3,
    /// The axis of a vortex, or the way of a push.
    pub axis: V3,
    /// Metres per second each second, or for `drag` the share each second.
    pub strength: f32,
    pub radius: f32,
    pub start: f32,
    pub stop: Option<f32>,
    /// How fast a shock runs in metres per second.
    pub speed: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForceKind {
    Push,
    Vortex,
    Attract,
    Drag,
    Shock,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Repeat {
    pub seconds: f32,
    /// Seconds before the end in which the gas is led back to the start.
    pub blend: f32,
}
/// Round bumps of many sizes on the skin of the gas, with creases between them.
/// They are cut when a picture is drawn, so they can be finer than a cell. The
/// simulation carries marks along, by which they drift with the gas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Detail {
    /// Width of the largest bumps in metres.
    pub size: f32,
    /// How deep the creases go, as a share of the size.
    pub depth: f32,
    /// How much the finer bumps count beside the next larger ones.
    pub rough: f32,
    /// How sharply the gas ends, from 0 as the cells have it to 1 within half a
    /// cell.
    pub crisp: f32,
    /// How far flames are drawn out into streaks with torn tips, from 0 for the
    /// round heads of smoke to 1.
    pub licks: f32,
    /// How much cooler a crease is than a head, so that burning smoke shows
    /// bright cells of any shape between dark cracks.
    pub cracks: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Day,
    Dusk,
    Night,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Look {
    /// Share of light that smoke scatters on, linear.
    pub smoke: V3,
    /// Optical depth of a metre of smoke of thickness 1.
    pub density: f32,
    /// Brightness of the fire. 1 is a wood fire.
    pub glow: f32,
    /// Added to the temperature of the gas when its color is found.
    pub warmer: f32,
    /// None picks one for what the recipe makes.
    pub stage: Option<Stage>,
    pub exposure: f32,
}
impl Default for Look {
    fn default() -> Self {
        Self { smoke: [0.82; 3], density: 12., glow: 1., warmer: 0., stage: None, exposure: 1. }
    }
}
