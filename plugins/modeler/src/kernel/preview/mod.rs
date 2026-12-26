//! Pictures without a GPU, a browser or a player. Owner: preview.
use crate::kernel::{check::Finding, fault::Result, model::Model};
use glam::DQuat;
use std::collections::BTreeMap;

mod around;
mod camera;
mod canvas;
mod close;
mod extra;
mod layers;
mod light;
pub(in crate::kernel) mod material;
mod overlay;
mod paint;
mod pair;
mod raster;
mod real;
#[cfg(test)]
pub(in crate::kernel) mod sample;
mod scene;
mod studio;
mod surface;
mod texture;
mod values;
#[cfg(test)]
mod tests;

pub use close::{At, Close, place};
pub use material::Look;
pub use pair::{Figure, Heat, Skin, covered, pair, real_pair, worst_place};
pub use real::{Eye, Plan, Stand, plan};
pub use values::Colours;
pub use extra::{By, Mark, closeup, compare, marked, named, resize, silhouette, strip, views};

/// Whether a material mostly mirrors what is around it.
pub fn metallic(m: &crate::kernel::doc::Material) -> bool {
    material::Look::of(m).metal > 0.5
}
use paint::Style;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Lens {
    /// Three-quarter view of the front.
    #[default]
    Hero,
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
    /// Degrees around the model from its front, then up.
    Orbit { azimuth: f64, elevation: f64 },
    /// From one place toward another, as somebody who stands there sees it.
    Stand { from: [f64; 3], to: [f64; 3] },
    /// A camera that is known in full, such as that of a photograph.
    Camera(crate::kernel::photo::Camera),
}
/// The shape of a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    /// Width over height.
    Aspect(f64),
    Pixels([u32; 2]),
}
#[derive(Clone, Debug, Default)]
pub struct Shot {
    pub lens: Lens,
    /// Frame only these parts. Others stay visible but faint. The name of a
    /// bone frames the skin around it.
    pub focus: Vec<String>,
    /// Frame one place instead. Every part stays as it is.
    pub close: Option<Close>,
    /// Joint values in radians or metres.
    pub pose: BTreeMap<String, f64>,
    /// How far bones are turned. See `organic::skin::turn`.
    pub bones: BTreeMap<String, DQuat>,
    /// The name of a clip and a time in it, before `pose` and `bones`.
    pub clip: Option<(String, f64)>,
    /// Remove everything on the side this plane's normal points to.
    pub section: Option<([f64; 3], [f64; 3])>,
    pub wireframe: bool,
    /// The shape of the picture. None leaves it square.
    pub format: Option<Format>,
    /// Short text drawn on the tile.
    pub label: String,
}
#[derive(Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Opaque sRGB.
    pub rgba: Vec<u8>,
}
impl Picture {
    /// Read any PNG, such as a reference image. Clear pixels become white.
    pub fn read(png: &[u8]) -> Result<Self> {
        extra::read(png)
    }
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut out = vec![];
        let fail = |e: png::EncodingError| crate::kernel::fault::Fault::new("png", e.to_string());
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().map_err(fail)?.write_image_data(&self.rgba).map_err(fail)?;
        Ok(out)
    }
}

/// Draw one tile per shot into a labelled sheet. `marks` are circled and
/// numbered from 1 in the order given.
pub fn sheet(model: &Model, shots: &[Shot], tile: [u32; 2], marks: &[Finding]) -> Result<Picture> {
    let tiles = pictures(studio::draw(model, shots, tile, marks, Style::Studio, &[], false)?);
    Ok(grid(&tiles, columns(tiles.len())))
}
/// The same with one tile for each of `passes`, shot by shot: views of the
/// surface that `colours` knows by name, and `beauty` for the picture itself.
pub fn passes(model: &Model, shots: &[Shot], tile: [u32; 2], marks: &[Finding], passes: &[String], colours: Colours) -> Result<Picture> {
    let lit = passes.iter().any(|p| p == "beauty").then(|| studio::draw(model, shots, tile, marks, Style::Studio, &[], false)).transpose()?;
    let views: Vec<&str> = passes.iter().map(String::as_str).filter(|p| *p != "beauty").collect();
    let mut tiles = vec![];
    for (i, drawn) in studio::values(model, shots, tile, &views, colours)?.into_iter().enumerate() {
        let mut drawn = drawn.into_iter();
        for pass in passes {
            tiles.extend(if pass == "beauty" { lit.as_ref().map(|l| l[i].picture.clone()) } else { drawn.next() });
        }
    }
    Ok(rows(&tiles, shots.len(), passes.len()))
}
/// Each shot gets a row, so that its passes stand side by side.
fn rows(tiles: &[Picture], shots: usize, passes: usize) -> Picture {
    grid(tiles, if passes > 1 && shots > 1 { passes } else { columns(tiles.len()) })
}

fn pictures(tiles: Vec<studio::Taken>) -> Vec<Picture> {
    tiles.into_iter().map(|t| t.picture).collect()
}
fn columns(count: usize) -> usize {
    match count {
        0..=3 => count.max(1),
        4 => 2,
        n => (1..).find(|c| c * c >= n).unwrap_or(1),
    }
}
/// Tiles of one size in rows, with a thin gap between them.
pub fn grid(tiles: &[Picture], columns: usize) -> Picture {
    const GAP: u32 = 2;
    let (w, h) = tiles.first().map_or((1, 1), |t| (t.width, t.height));
    let (across, down) = (columns as u32, tiles.len().div_ceil(columns) as u32);
    let mut out = Picture::blank(across * (w + GAP) - GAP, down.max(1) * (h + GAP) - GAP, canvas::DARK);
    for (i, t) in tiles.iter().enumerate() {
        let (x, y) = ((i % columns) as u32, (i / columns) as u32);
        out.place(x * (w + GAP), y * (h + GAP), t);
    }
    out
}
