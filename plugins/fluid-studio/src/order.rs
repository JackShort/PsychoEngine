//! What the commands ask of the tool that simulates and draws, and what it
//! answers. The two are different programs: the engine starts the authoring
//! player with an [`Order`] in `order.json` of a folder, hears one [`Word`] a
//! line, and finds the pictures as plain pixels in that folder.
use crate::doc::Doc;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The name after `--tool`.
pub const TOOL: &str = "fluid-studio";
pub const ORDER: &str = "order.json";
/// The report beside the kept volumes of a run.
pub const RUN: &str = "run.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Order {
    pub doc: Doc,
    /// Where volumes are kept. If they are there already, nothing is simulated.
    pub run: PathBuf,
    /// Frames to keep, beside those that the pictures show.
    pub keep: Vec<u32>,
    pub shots: Vec<Shot>,
    /// Draw frames that are not kept while a second simulation passes them,
    /// for a film of more frames than there is room for.
    #[serde(default)]
    pub passing: bool,
    /// Filter frames while the solver holds them, without retaining sparse
    /// velocity, advection and pressure data for the whole run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lattice: Option<Lattice>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Lattice {
    pub frames: Vec<u32>,
    pub bounds: Range,
    pub settings: crate::resample::Settings,
}
pub fn sample(frame: u32) -> String {
    format!("{frame:05}.lattice")
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    pub frame: u32,
    pub channel: Channel,
    pub camera: Camera,
}
impl Order {
    /// The pixels of a shot, as rows of RGBA: bytes, or for a channel of a
    /// film the numbers themselves as four `f16`.
    pub fn picture(shot: usize) -> String {
        format!("shot-{shot}.rgba")
    }
    /// Every frame that has to be kept, in order.
    pub fn frames(&self) -> Vec<u32> {
        let shown = if self.passing { &[][..] } else { &self.shots };
        let mut out: Vec<u32> = shown.iter().map(|s| s.frame).chain(self.keep.iter().copied()).collect();
        if !self.passing && let Some(grid) = &self.lattice {
            out.extend_from_slice(&grid.frames);
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}
/// The file of a kept volume.
pub fn volume(frame: u32) -> String {
    format!("{frame:05}.volume")
}

/// One line of the tool.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "say")]
pub enum Word {
    Simulating { frame: i64, frames: u32, bricks: u32, seconds: f64 },
    Drawing { done: usize, of: usize },
    Done { run: Box<Run>, tops: Vec<f32> },
    Failed { reason: String },
}

/// What a picture can show. The numbers are the shader's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    /// As a camera sees it.
    #[default]
    Beauty,
    Density,
    Temperature,
    Fuel,
    Velocity,
    Vorticity,
    Slice,
    /// What a sheet of gas for particles holds, as docs/particle-sheets.md has
    /// it: red is sunlight from the left that white smoke throws back, green
    /// its heat, blue light of the sky, and alpha how much it hides. Red and
    /// blue are stored with the sRGB curve.
    Gas,
    /// For a film: the same without heat, and red and blue times alpha.
    Light,
    /// For a film: the light of its fire alone, with what the smoke throws
    /// back of it. A black body at 1900 K has the brightness 1.
    Glow,
    /// For a film, and no picture: a row of [`RINGS`] with the light of the fire on
    /// the ground around `at`, and the share of the directions it was taken from.
    /// The last one is the light that the fire sends to the sides.
    Ground,
}
/// Distances at which [`Channel::Ground`] measures, in widths of its `span`.
pub const RINGS: [f32; 4] = [1., 1.6, 2.5, 4.];
impl Channel {
    /// Whether its pictures hold numbers instead of colors.
    pub fn film(self) -> bool {
        matches!(self, Self::Light | Self::Glow | Self::Ground)
    }
}
/// Every channel to look at with its name and the unit at the top of its scale. A new
/// kind of picture is one more row here and one more case in `draw.wgsl`.
pub const CHANNELS: &[(&str, Channel, &str)] = &[
    ("beauty", Channel::Beauty, ""),
    ("density", Channel::Density, "m"),
    ("temperature", Channel::Temperature, "K"),
    ("fuel", Channel::Fuel, ""),
    ("velocity", Channel::Velocity, "m/s"),
    ("vorticity", Channel::Vorticity, "1/s"),
    ("slice", Channel::Slice, ""),
    ("gas", Channel::Gas, ""),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Camera {
    /// Degrees about y. 0 stands before the front and looks along +z.
    pub azimuth: f32,
    /// Degrees above the horizon.
    pub elevation: f32,
    /// More than 1 comes closer.
    pub zoom: f32,
    /// What it looks at. None is the middle of everything that is drawn.
    pub at: Option<[f32; 3]>,
    /// Metres across and up that the picture shows at `at`, from so far away
    /// that near and distant gas have the same size. Then `zoom` has no effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<[f32; 2]>,
    /// For films: leave out the gas that colliders hide from here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide: bool,
    /// For films: the sun stands to the right of the camera, not to its left.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub right: bool,
    pub width: u32,
    pub height: u32,
}
/// Corners in metres of all that a set of pictures shows, so that the camera
/// stands still from one to the next.
pub type Range = ([f32; 3], [f32; 3]);

/// A finished simulation.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    /// Of the last frame, which every earlier one leads to.
    pub digest: String,
    pub card: String,
    pub backend: String,
    pub moments: Vec<Moment>,
    /// Frames whose volumes were kept.
    pub kept: Vec<u32>,
    pub range: Option<Range>,
    pub tally: Tally,
    /// Set when the memory was full before the end.
    pub limited: Option<Limited>,
    pub seam: Option<Seam>,
}
/// One frame in numbers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Moment {
    pub frame: u32,
    pub bricks: u32,
    pub smoke: f64,
    /// Kelvin above the air.
    pub hottest: f32,
    pub fastest: f32,
    /// Fuel that has not burned yet.
    pub fuel: f64,
    /// Corners of the gas that can be seen, to the cell.
    pub visible: Option<Range>,
    /// The same with gas so thin that only much of it shows, to the brick.
    pub whole: Option<Range>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limited {
    /// The first frame that is missing.
    pub frame: u32,
    pub bricks: usize,
    pub room: usize,
    /// MiB that this frame would have needed.
    pub needs: u64,
}
/// How the end of a loop fits its beginning: the difference between the last
/// frame and the first, beside that of any two frames that follow each other.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seam {
    pub seam: f32,
    pub step: f32,
}
/// What a simulation did.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tally {
    pub steps: u32,
    /// Frames that needed more steps than allowed.
    pub hurried: u32,
    pub bricks_most: u32,
    pub cells_most: u64,
    /// Bricks that were woken and given back, over the whole run.
    pub woken: u64,
    pub freed: u64,
    /// Bytes on the card at the most.
    pub bytes: u64,
    /// The worst step: the root mean square of what still swells after the
    /// pressure, in 1/s, and as a share of what there was before.
    pub swelling: f32,
    pub swelling_share: f32,
    /// The same on average over the steps.
    pub swelling_mean: f32,
    /// Smoke that was lost when bricks were given back, in cubic metres of
    /// thickness 1, and the largest correction of a step.
    pub dropped: f64,
    pub corrected: f32,
    /// The largest correction of the heat in a step.
    pub warmed: f32,
    /// Cells times steps, and the time that took in seconds.
    pub work: f64,
    pub seconds: f64,
}
