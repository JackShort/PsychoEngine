//! What a recipe returns: a flat, serializable description with no meshes.
//! Every operation names earlier operations by index, so the document is a
//! graph in evaluation order. Equal operations have equal hashes, which is
//! what makes rebuilding one part cheap.
use crate::kernel::{
    fault::{Fault, Result},
    shading::{Anisotropy, Family, Shading},
};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const VERSION: u32 = 1;
pub type Point2 = [f64; 2];
pub type Point3 = [f64; 3];
/// Index of an earlier node.
pub type Ref = u32;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Doc {
    pub version: u32,
    /// Declared parameters with the values used for this document.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Param>,
    pub nodes: Vec<Node>,
    pub parts: Vec<Part>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<Material>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<Clip>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rig: Option<Rig>,
    pub budget: Budget,
    /// Surface treatment for the whole model: atlas size, wear, baking.
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub finish: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Param {
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    #[serde(flatten)]
    pub op: Op,
    /// Recipe line, for messages. Never part of the hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Axis {
    X,
    #[default]
    Y,
    Z,
}
impl Axis {
    pub fn vector(self) -> DVec3 {
        match self {
            Self::X => DVec3::X,
            Self::Y => DVec3::Y,
            Self::Z => DVec3::Z,
        }
    }
}

/// Angles in degrees, lengths in metres. Every solid is centred on its own
/// origin unless the operation says otherwise.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Op {
    // Solids. Surfaces: box and wedge name all six sides, round shapes name
    // `side`, `top` and `bottom` along their own axis.
    Box { size: Point3, #[serde(default)] round: f64, #[serde(default)] segments: Option<u32> },
    Cylinder {
        radius: f64,
        /// Radius at the +axis end. Zero makes a cone.
        #[serde(default)] top: Option<f64>,
        height: f64,
        #[serde(default)] axis: Axis,
        #[serde(default)] segments: Option<u32>,
    },
    Tube {
        radius: f64, wall: f64, height: f64,
        #[serde(default)] axis: Axis,
        #[serde(default)] segments: Option<u32>,
    },
    Sphere { radius: f64, #[serde(default)] segments: Option<u32> },
    /// `height` includes both caps.
    Capsule {
        radius: f64, height: f64,
        #[serde(default)] axis: Axis,
        #[serde(default)] segments: Option<u32>,
    },
    Torus {
        radius: f64, tube: f64,
        #[serde(default)] axis: Axis,
        #[serde(default)] segments: Option<u32>,
    },
    /// Full height at the back, falling to `lip` at the front. `top` is the
    /// slope. Without a lip there is no `front`.
    Wedge { size: Point3, #[serde(default)] lip: f64 },
    /// Closed polygon faces, counter-clockwise from outside.
    Mesh {
        points: Vec<Point3>,
        faces: Vec<Vec<u32>>,
        /// Surface name of each face. One name covers all of them.
        #[serde(default)] names: Vec<String>,
        /// Edges that turn by more degrees than this are hard.
        #[serde(default, skip_serializing_if = "Option::is_none")] crease: Option<f64>,
    },

    // Solids from outlines. The outline lies in XZ for Y, XY for Z and ZY for
    // X, so an extrusion always grows along its axis. Walls split into
    // `side.0`, `side.1`... at corners, see `Ring::ends_surface`.
    Extrude {
        profile: Profile, height: f64,
        #[serde(default)] axis: Axis,
        /// Scale of the far end.
        #[serde(default = "one")] taper: f64,
        /// Counter-clockwise seen from the far end.
        #[serde(default)] twist: f64,
        /// Layers along the height, for a smoother twist.
        #[serde(default)] segments: Option<u32>,
    },
    /// The outline is [distance from axis, position along axis]. Flat ends are
    /// `top` and `bottom`, the rest `side` or `side.N`. Part turns add `start`
    /// and `end`.
    Revolve {
        profile: Profile,
        #[serde(default)] axis: Axis,
        #[serde(default = "turn")] angle: f64,
        /// Steps over the whole angle.
        #[serde(default)] segments: Option<u32>,
    },
    /// Looking along the path, the outline's first coordinate points right and
    /// its second up. On a helix they point away from the axis and along it.
    /// Ends are `start` and `end`. Corners split each
    /// wall along the path, as `side.0`, `side.1`, or `side.N.0`, `side.N.1`.
    Sweep {
        profile: Profile, path: Path,
        /// Scale at evenly spaced stations along the path.
        #[serde(default)] scale: Vec<f64>,
        #[serde(default)] twist: f64,
        /// Steps in each rounded bend, each span of a spline, each helix turn and
        /// each full turn of a twist.
        #[serde(default)] segments: Option<u32>,
    },
    /// Outlines lie flat in XZ, then turn and move. The upper end is `top`.
    /// `segments` counts the steps between two sections.
    Loft { sections: Vec<Section>, #[serde(default)] smooth: bool, #[serde(default)] segments: Option<u32> },

    // Combinations. Surfaces keep their names. Tool surfaces gain `label.`.
    Union { items: Vec<Ref> },
    Cut { from: Ref, tools: Vec<Ref>, #[serde(default)] label: Option<String> },
    Intersect { items: Vec<Ref> },
    Hull { items: Vec<Ref> },
    /// Cut by a plane and cap it. Keeps the side the normal points to.
    Slice { of: Ref, point: Point3, normal: Point3, #[serde(default)] label: Option<String> },

    // Modifiers.
    Bevel {
        of: Ref, edges: EdgeQuery,
        /// Distance from the edge to each side of the bevel.
        width: f64,
        /// One is a chamfer. More approximates an arc.
        #[serde(default)] segments: Option<u32>,
        /// 0 is a chamfer, 1 a round, negative scoops inward.
        #[serde(default)] shape: Option<f64>,
        /// Narrow a bevel that does not fit, down to this share of `width`.
        /// Without it a width that does not fit is a fault.
        #[serde(default, skip_serializing_if = "Option::is_none")] fit: Option<f64>,
    },
    /// Hollow a solid with walls of one thickness, open at named surfaces.
    Shell { of: Ref, wall: f64, #[serde(default)] open: Vec<String> },
    /// `hold` is the share of the length whose cross-section stays in place, 0
    /// for the low end.
    Bend { of: Ref, axis: Axis, angle: f64, #[serde(default)] toward: Option<Point3>, #[serde(default = "half")] hold: f64 },
    Twist { of: Ref, axis: Axis, angle: f64 },
    Taper { of: Ref, axis: Axis, scale: f64 },
    Subdivide {
        of: Ref, levels: u32,
        #[serde(default)] keep: Option<EdgeQuery>,
        /// Levels that `keep` stays sharp for. None keeps it sharp for good.
        #[serde(default)] hold: Option<f64>,
    },
    /// At most this many triangles, evenly shaped and denser on tight curves.
    Reduce { of: Ref, triangles: u32 },
    /// Seeded bumps along the surface's normals, up to `by` high and deep and
    /// about `size` apart.
    Displace {
        of: Ref, by: f64, size: f64,
        #[serde(default)] relief: Relief,
        #[serde(default)] seed: u32,
        /// Layers, each half as large as the one before.
        #[serde(default)] detail: Option<u32>,
        #[serde(default)] stretch: Stretch,
    },
    /// Organic union. `radius` is how far neighbours melt into each other.
    Blend { items: Vec<Ref>, radius: f64, #[serde(default)] cell: Option<f64>, #[serde(default)] minus: Vec<Ref> },

    // Placement.
    Transform {
        of: Ref,
        #[serde(default)] move_by: Point3,
        /// Applied about X, then Y, then Z, around `pivot`.
        #[serde(default)] rotate: Point3,
        #[serde(default = "ones")] scale: Point3,
        #[serde(default)] pivot: Point3,
    },
    /// Put anchor `from` of `of` onto anchor `to`.
    Place {
        of: Ref, from: Anchor, to: Anchor,
        #[serde(default)] gap: f64,
        /// Along the target's u and v.
        #[serde(default)] offset: Point2,
        #[serde(default)] spin: f64,
        /// Turn the shape so the two anchors face each other. Otherwise the
        /// shape only slides and keeps its own orientation.
        #[serde(default)] face: bool,
        /// Then slide along the target's normal until the two shapes really
        /// touch, however their bounds compare. `gap` counts from there.
        #[serde(default)] contact: bool,
        /// Lean the shape over to the target's own surface under its middle.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] tilt: bool,
    },
    Mirror { of: Ref, axis: Axis, #[serde(default)] at: f64, /** Keep the original too. */ #[serde(default = "yes")] both: bool },
    Array { of: Ref, layout: Layout },

    // Naming.
    Paint {
        of: Ref, material: u32,
        #[serde(default)] surfaces: Option<String>,
        /// Leave surfaces alone that already have a material.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] bare: bool,
        /// The way wood grain runs. None follows the longest side.
        #[serde(default, skip_serializing_if = "Option::is_none")] grain: Option<Axis>,
    },
    Rename { of: Ref, #[serde(default)] surfaces: Option<String>, name: String },
    /// Shapes kept side by side without joining their insides. Stands for an
    /// assembly while it is placed, never for the material of a part.
    Group { items: Vec<Ref> },
    /// Move `of` the way the assembly `to` was moved since it was made. Its
    /// mark [`HOME`] remembers where it started.
    Follow { of: Ref, to: Ref },
    /// Stand an upright shape between two places: its origin on `from`, and +Y
    /// toward `to`. Its front stays in front as far as that allows.
    Reach { of: Ref, from: Anchor, to: Anchor },
    /// Add a named anchor to a shape.
    Mark { of: Ref, name: String, point: Point3, normal: Point3 },
}
/// The mark at the origin of an assembly. Names that start with `#` belong to
/// the modeler and are not shown.
pub const HOME: &str = "#home";
fn one() -> f64 { 1. }
fn even() -> Point2 { [1.; 2] }
fn is_even(by: &Point2) -> bool { *by == even() }
fn ones() -> Point3 { [1.; 3] }
fn turn() -> f64 { 360. }
fn yes() -> bool { true }
fn half() -> f64 { 0.5 }

impl Op {
    /// Every node this one reads.
    pub fn inputs(&self) -> Vec<Ref> {
        match self {
            Self::Union { items } | Self::Intersect { items } | Self::Hull { items } | Self::Group { items } => items.clone(),
            Self::Follow { of, to } => vec![*of, *to],
            Self::Cut { from, tools, .. } => [&[*from], tools.as_slice()].concat(),
            Self::Blend { items, minus, .. } => [items.as_slice(), minus].concat(),
            Self::Place { of, from, to, .. } | Self::Reach { of, from, to } => {
                [Some(*of), from.of, to.of].into_iter().flatten().collect()
            }
            Self::Slice { of, .. } | Self::Bevel { of, .. } | Self::Shell { of, .. } | Self::Bend { of, .. }
            | Self::Twist { of, .. } | Self::Taper { of, .. } | Self::Subdivide { of, .. }
            | Self::Reduce { of, .. } | Self::Displace { of, .. }
            | Self::Transform { of, .. } | Self::Mirror { of, .. } | Self::Array { of, .. }
            | Self::Paint { of, .. } | Self::Rename { of, .. } | Self::Mark { of, .. } => vec![*of],
            _ => vec![],
        }
    }
}

impl Doc {
    /// The same model with its fine relief left out, for quick looks while a
    /// recipe is still changing. Sizes, names and parts stay as they are.
    pub fn draft(&mut self) {
        for node in &mut self.nodes {
            if let Op::Displace { detail, .. } = &mut node.op {
                *detail = Some(1);
            }
        }
    }
}

/// Lengthens bumps.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Stretch {
    /// So many times, along the limb or edge that the surface belongs to.
    Along(f64),
    /// By a factor for each axis.
    Axes(Point3),
}
impl Default for Stretch {
    fn default() -> Self {
        Self::Axes([1.; 3])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Relief {
    /// Rolling hills and dents.
    #[default]
    Soft,
    /// Sharp crests, as on worn rock or bark.
    Ridged,
    /// Raised plates with grooves between them, as on scales or dry mud.
    Plates,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Layout {
    /// `count` copies including the original.
    Line { count: u32, step: Point3 },
    Ring { count: u32, #[serde(default)] axis: Axis, #[serde(default)] center: Point3, #[serde(default = "turn")] angle: f64 },
    Grid { counts: [u32; 3], step: Point3, /** Centre the grid on the original. */ #[serde(default)] centered: bool },
    /// One copy for each place, and none besides.
    Places { places: Vec<Place> },
}
/// Scaled and turned about the origin, then moved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Place {
    pub move_by: Point3,
    pub rotate: Point3,
    pub scale: Point3,
}
impl Default for Place {
    fn default() -> Self {
        Self { move_by: [0.; 3], rotate: [0.; 3], scale: [1.; 3] }
    }
}

/// A closed outline in two dimensions, with holes where it has them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Profile {
    Rect { size: Point2, #[serde(default)] round: f64 },
    Circle { radius: f64, #[serde(default)] segments: Option<u32> },
    Ellipse { radii: Point2, #[serde(default)] segments: Option<u32> },
    /// Stands on a flat side. `radius` reaches the corners.
    Ngon { sides: u32, radius: f64, #[serde(default)] round: f64 },
    /// The first point is straight up.
    Star { points: u32, outer: f64, inner: f64 },
    /// A rectangle with fully round ends. `length` includes them.
    Slot { length: f64, width: f64 },
    /// Involute teeth. `radius` reaches the tips and `bore` is a radius too.
    Gear { teeth: u32, radius: f64, depth: f64, #[serde(default)] bore: f64 },
    Polygon { points: Vec<Point2>, #[serde(default)] holes: Vec<Vec<Point2>> },
    /// Straight and curved segments, closed back to the start.
    Outline { start: Point2, segments: Vec<Segment> },
    /// Grow, or shrink when negative.
    Offset { of: Box<Profile>, by: f64, #[serde(default)] round: bool },
    /// Round every corner sharper than 5 degrees.
    Rounded { of: Box<Profile>, radius: f64 },
    Moved { of: Box<Profile>, #[serde(default)] by: Point2, #[serde(default)] rotate: f64, #[serde(default = "one")] scale: f64, #[serde(default = "even", skip_serializing_if = "is_even")] stretch: Point2 },
    Union { items: Vec<Profile> },
    Cut { from: Box<Profile>, tools: Vec<Profile> },
    Intersect { items: Vec<Profile> },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Segment {
    /// `name` is for the surface this edge makes in a solid.
    Line { end: Point2, #[serde(default, skip_serializing_if = "Option::is_none")] name: Option<String> },
    /// Through a point on the arc.
    Arc { through: Point2, end: Point2, #[serde(default, skip_serializing_if = "Option::is_none")] name: Option<String> },
    /// One control point is quadratic, two are cubic.
    Curve { controls: Vec<Point2>, end: Point2, #[serde(default, skip_serializing_if = "Option::is_none")] name: Option<String> },
}
impl Segment {
    pub fn end(&self) -> Point2 {
        match self {
            Self::Line { end, .. } | Self::Arc { end, .. } | Self::Curve { end, .. } => *end,
        }
    }
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Line { name, .. } | Self::Arc { name, .. } | Self::Curve { name, .. } => name.as_deref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Path {
    /// Straight runs. `round` bends each corner with that radius.
    Line { points: Vec<Point3>, #[serde(default)] closed: bool, #[serde(default)] round: f64 },
    /// A smooth curve through every point.
    Spline { points: Vec<Point3>, #[serde(default)] closed: bool },
    /// Centred, right-handed. Negative `turns` make it left-handed.
    Helix { radius: f64, pitch: f64, turns: f64, #[serde(default)] axis: Axis },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Section {
    pub profile: Profile,
    pub at: Point3,
    #[serde(default)]
    pub rotate: Point3,
    #[serde(default = "one")]
    pub scale: f64,
}

/// A point with a direction on a shape. `at` is `top`, `bottom`, `front`,
/// `back`, `left`, `right` or `center` of the bounds, a mark, or a surface
/// name. `u` and `v` slide across it from 0 to 1.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Anchor {
    /// The shape it belongs to. None reads `point` in model space.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of: Option<Ref>,
    pub at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv: Option<Point2>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point: Option<Point3>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normal: Option<Point3>,
    /// The placed assembly that this spot moved along with. Everything above,
    /// and the axis of a joint here, is as it was before the assembly moved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home: Option<Ref>,
}

impl Anchor {
    /// Every node this anchor reads.
    pub fn refs(&self) -> impl Iterator<Item = Ref> {
        self.of.into_iter().chain(self.home)
    }
    pub fn refs_mut(&mut self) -> impl Iterator<Item = &mut Ref> {
        self.of.iter_mut().chain(&mut self.home)
    }
}

/// `"top"`, `{between:["top","bore.side"]}` or a list of either.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EdgeQuery {
    /// `all`, `convex`, `concave`, `vertical`, `horizontal`, or a surface.
    Word(String),
    Any(Vec<EdgeQuery>),
    Rule(EdgeRule),
}
/// Every given field must hold.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct EdgeRule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub between: Option<[String; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub convex: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis: Option<Axis>,
    /// Degrees between the two faces' normals. A box edge is 90.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longer: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<Point3>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<Point3>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not: Option<Box<EdgeQuery>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Part {
    pub name: String,
    pub node: Ref,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joint: Option<Joint>,
    /// Instead of a joint: the part stays between two places. Its `parent` has
    /// the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<Reach>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sockets: Vec<Socket>,
    /// Lettering, signs and small fittings drawn into the texture.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decals: Vec<Decal>,
    /// Feathers, fur and the like that grow on the finished shape.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coats: Vec<crate::kernel::coat::Coat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colliders: Vec<Collider>,
    /// Overlaps with these parts are intended, such as a pin in its hole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub touches: Vec<String>,
    /// Kilograms at the size it was modelled. None weighs it by its volume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass: Option<f64>,
}
/// A part that turns to a place on another part wherever joints or a clip put
/// that, such as half of a ram, or a chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reach {
    /// Where the part begins, on its parent.
    pub from: Anchor,
    pub to: Anchor,
    /// The part that `to` is on.
    pub on: String,
    /// Metres after which its pattern repeats, for a part that ends at `to` at
    /// any distance. 0 has no pattern. None only turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stretch: Option<f64>,
}
/// How a joint moves with another. At most one of `times`, `values` and
/// `keeps` says how, and without any it moves by the same amount. Degrees or
/// metres.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Follows {
    /// The part that owns the joint it follows.
    pub joint: String,
    /// How much it moves for each degree or metre of the other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<f64>,
    /// Pairs of the other's value and its own, straight between them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<Point2>>,
    /// A part that reaches, whose two places stay as far apart as at rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keeps: Option<String>,
}
/// The kilograms that a part may state, as many as a body can have.
pub const MASS: std::ops::RangeInclusive<f64> = 0.001..=1e6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JointKind {
    /// Turns about `axis`. Limits in degrees.
    Hinge,
    /// Slides along `axis`. Limits in metres.
    Slider,
    /// Turns freely, like a wheel or a fan.
    Spin,
    /// Leans up to `limits[1]` degrees any way. Its value leans it about X.
    Ball,
    /// Turns about `axis` and slides along it by `pitch` metres each turn.
    /// Limits in degrees, which may be many turns.
    Screw,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Joint {
    pub kind: JointKind,
    pub axis: Point3,
    /// Where the part turns, in model space. Becomes the part's origin.
    pub pivot: Anchor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<Point2>,
    /// For a screw: metres along the axis for one turn. Below 0 is a left-hand
    /// thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f64>,
    /// Another joint that this one moves with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<Follows>,
    /// Extra settings passed to the physics joint, such as `motorSpeed`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub physics: Map<String, Value>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Socket {
    pub name: String,
    pub anchor: Anchor,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepts: Vec<String>,
}
/// Something drawn on a part. One of `text`, `sign` and `image` says what.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Decal {
    pub anchor: Anchor,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign: Option<Sign>,
    /// The name of a PNG file handed over with the document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Width and height. A width of 0 follows from the height.
    pub size: Point2,
    /// Right and up from the anchor, as seen from outside.
    pub offset: Point2,
    /// Degrees, counterclockwise as seen from outside.
    pub angle: f64,
    /// How far it sinks into the surface. Below 0 it stands out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glow: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strength: Option<f64>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sign {
    #[default]
    Stripe,
    Hazard,
    Arrow,
    Warning,
    Circle,
    /// A groove around a separate plate.
    Panel,
    Screw,
    Vent,
}
impl Sign {
    /// Width against height when only the height is given.
    pub fn aspect(self) -> f32 {
        match self {
            Self::Stripe | Self::Hazard => 6.,
            Self::Arrow => 0.6,
            Self::Panel | Self::Vent => 1.5,
            _ => 1.,
        }
    }
    /// How deep it sinks when nothing says so.
    pub fn depth(self, size: glam::Vec2) -> f32 {
        let small = size.min_element();
        match self {
            Self::Panel => (small * 0.02).clamp(0.0003, 0.002),
            Self::Screw => small * 0.09,
            Self::Vent => (small * 0.08).clamp(0.0005, 0.01),
            _ => 0.,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ColliderKind {
    /// The simplest shape that fits well.
    #[default]
    Auto,
    Box,
    Sphere,
    Capsule,
    Hull,
    /// Several hulls that follow hollows.
    Hulls,
    None,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Collider {
    pub kind: ColliderKind,
    /// A simpler shape to use instead of the part itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<Ref>,
}

/// `settings` holds the preset's options. See `material`. The rest is what the
/// engine draws beyond a plain surface, see [`crate::kernel::shading`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Material {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub settings: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shading: Option<Shading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anisotropy: Option<Anisotropy>,
    /// The ID of a material that belongs to the project. The engine draws that
    /// one, so nothing else may be set here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<String>,
    /// How pictures show a material of the project. The document does not
    /// know, so whoever has the project fills it in.
    #[serde(skip)]
    pub stand_in: Option<crate::kernel::preview::material::Look>,
}
impl Material {
    /// The family the engine draws it with.
    pub fn family(&self) -> Family {
        let plain = if self.preset.as_deref() == Some("glass") { Family::Glass } else { Family::Standard };
        self.shading.as_ref().map_or(plain, |s| s.family)
    }
    /// Refuse a surface the engine would refuse.
    pub fn check(&self) -> Result<()> {
        if let Some(id) = &self.shared {
            let bare = Self { name: self.name.clone(), shared: self.shared.clone(), stand_in: self.stand_in, ..Self::default() };
            if *self != bare || id.is_empty() {
                return Err(Fault::new("shared_material", format!("The material `{}` is the project's `{id}`, so it takes nothing else.", self.name)).fix("Leave out `shared`, or everything beside it."));
            }
        }
        self.shading.as_ref().map_or(Ok(()), |s| s.check(&self.name))?;
        if let Some(k) = ["iris", "gaze", "pupil"].into_iter().find(|k| self.settings.contains_key(*k) && self.family() != Family::Eye) {
            return Err(Fault::new("unknown_option", format!("Material `{}`: {k} is for the family \"eye\" only.", self.name))
                .fix("shading: { family: \"eye\" }"));
        }
        if self.settings.contains_key("mortar") && self.preset.as_deref() != Some("brick") {
            return Err(Fault::new("unknown_option", format!("Material `{}`: mortar is the colour between bricks, for the preset \"brick\" only.", self.name))
                .fix("material(\"wall\", \"brick\", { mortar: \"#6b6258\" })"));
        }
        if self.family() == Family::Eye {
            // Its picture is drawn whole, so nothing else is painted there.
            let odd = self.settings.keys().map(String::as_str).find(|k| !["color", "iris", "gaze", "pupil", "roughness"].contains(k));
            if let Some(k) = odd.or(self.preset.as_ref().map(|_| "preset")) {
                return Err(Fault::new("unknown_option", format!("Material `{}`: an eye takes color, iris, pupil, gaze and roughness, not {k}.", self.name))
                    .fix("material(\"eye\", { iris: \"#4a7a9c\", shading: { family: \"eye\" } })"));
            }
        }
        self.anisotropy.as_ref().map_or(Ok(()), |a| a.check(&self.name, self.family()))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Clip {
    pub name: String,
    pub seconds: f64,
    #[serde(default)]
    pub looping: bool,
    pub tracks: Vec<Track>,
}
/// Moves one part, in its joint's own units or freely.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Track {
    /// A part or, in a rigged model, a bone.
    pub part: String,
    pub keys: Vec<PoseKey>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct PoseKey {
    pub time: f64,
    /// Joint value: degrees for a hinge, metres for a slider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub move_by: Option<Point3>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotate: Option<Point3>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<Point3>,
    /// Instead of `rotate`, for a bone. Its tail points at this place in the
    /// model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aim: Option<Point3>,
    /// Its front turns to this place, upright.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<Point3>,
    /// Its tail touches this place, and its parent turns with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reach: Option<Point3>,
    /// The way the joint between the two goes in a reach.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pole: Option<Point3>,
    /// Degrees about the bone's length, with `aim` or `reach`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roll: Option<f64>,
    /// `linear`, `smooth` or `step` toward the next key.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ease: String,
}

/// A skeleton for organic models. Bones are listed parents first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Rig {
    pub bones: Vec<Bone>,
    /// Parts to deform. Empty deforms every part without a joint.
    pub skin: Vec<String>,
    /// Hard parts that move with one bone and do not bend, by part. Naming a
    /// pair (`arm` for `arm_right` and `arm_left`) splits the part at x = 0.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub rigid: BTreeMap<String, String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Bone {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub head: Point3,
    pub tail: Point3,
    /// Influence radius. None fits it to the surface, and zero bends no skin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
}

/// Limits that turn into warnings when a build exceeds them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Budget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triangles: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub materials: Option<u32>,
    /// Expected overall size in metres, to catch unit mistakes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<Point3>,
    /// Held, hung or mounted, so it need not stand on the ground. Unset, a
    /// socket for a hand says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<bool>,
}
impl Doc {
    /// Whether something else carries the model.
    pub fn is_held(&self) -> bool {
        let hand = |s: &Socket| s.accepts.iter().any(|a| a == "hand");
        self.budget.held.unwrap_or_else(|| self.parts.iter().flat_map(|p| &p.sockets).any(hand))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn documents_round_trip_and_reject_unknown_fields() {
        let text = serde_json::json!({"version":1,"budget":{},
            "nodes":[{"op":"box","size":[1.,1.,1.],"line":3},{"op":"cylinder","radius":0.1,"height":2.,"axis":"z"},
                {"op":"cut","from":0,"tools":[1],"label":"bore"},
                {"op":"bevel","of":2,"edges":[{"between":["front","bore.side"]},"vertical"],"width":0.02}],
            "parts":[{"name":"body","node":3}]});
        let doc: Doc = serde_json::from_value(text).unwrap();
        assert_eq!(doc.nodes[2].op.inputs(), [0, 1]);
        assert_eq!(doc.nodes[0].line, Some(3));
        let again: Doc = serde_json::from_value(serde_json::to_value(&doc).unwrap()).unwrap();
        assert_eq!(doc, again);
        assert!(serde_json::from_value::<Op>(serde_json::json!({"op":"sphere","radius":1.,"radios":2})).is_err());
    }
}
