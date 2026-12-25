//! Where a photograph was taken from. Owner: photo.
//!
//! Points of the model and where they are in the picture, circles and points
//! on their image, and known lengths go in. Eye, direction, roll and lens come
//! out, with how far off each of them is and whether they settle the answer.
//!
//! The error is measured in the picture and made small by damped least squares
//! (Marquardt 1963), from many directions at once, since one start often ends
//! in a wrong valley. A circle's image is an ellipse that fixes its plane and
//! place once the radius is known (Kanatani and Liu 1993, 3D interpretation of
//! conics and orthogonality). Here its points are compared with the ellipse
//! itself, so half a rim is enough. Points in one plane leave the lens open
//! when the plane faces the camera (Sturm and Maybank 1999, On plane-based
//! camera calibration), and seen from far away they fit two directions
//! (Schweighofer and Pinz 2006, Robust pose estimation from a planar target).
//! Both are found here by looking at the solution and its rivals, not at the
//! input.
//!
//! The lens is taken to be straight, with its middle in the middle of the
//! picture. Only `+ - * /`, square roots and `libm` are used, so every machine
//! gives the same numbers.
use crate::kernel::fault::{Fault, Result};
use glam::{DVec2, DVec3};

mod solve;
#[cfg(test)]
mod tests;

/// A place on the model. What is None is found out.
pub type Coords = [Option<f64>; 3];

/// A point of the model and where the picture has it, in pixels from the top
/// left corner.
#[derive(Clone, Debug)]
pub struct Spot {
    pub pixel: DVec2,
    pub at: Coords,
}
/// A circle and points on its image, in any order, from any part of it.
#[derive(Clone, Debug)]
pub struct Rim {
    pub center: Coords,
    pub axis: DVec3,
    pub radius: Option<f64>,
    pub on: Vec<DVec2>,
}
/// How far two of the spots are from each other, in metres.
#[derive(Clone, Debug)]
pub struct Length {
    pub between: [usize; 2],
    pub metres: f64,
}
#[derive(Clone, Debug, Default)]
pub struct Problem {
    /// The whole picture in pixels.
    pub size: DVec2,
    pub spots: Vec<Spot>,
    pub rims: Vec<Rim>,
    pub lengths: Vec<Length>,
    /// Degrees from the top of the picture to the bottom, if known.
    pub fov: Option<f64>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub eye: DVec3,
    /// On the line of sight, as far away as what was given.
    pub target: DVec3,
    /// Degrees from the top of the picture to the bottom.
    pub fov: f64,
    /// Degrees. A positive one turns the picture clockwise.
    pub roll: f64,
}
#[derive(Clone, Debug)]
pub struct Solution {
    pub camera: Camera,
    /// Pixels that each spot is off, in the order given.
    pub spots: Vec<f64>,
    /// Where the camera sees each spot.
    pub seen: Vec<DVec2>,
    /// The same for the points of each rim: on average, and the worst.
    pub rims: Vec<[f64; 2]>,
    /// The rims as the camera sees them.
    pub ellipses: Vec<Vec<DVec2>>,
    /// Metres that each length is off.
    pub lengths: Vec<f64>,
    /// Pixels that all points are off on average.
    pub mean: f64,
    /// The places, centres and radii with what was found out.
    pub places: Vec<DVec3>,
    pub centers: Vec<(DVec3, f64)>,
    /// What a slip of a pixel in each point can do: the share of the distance
    /// that the eye may be off, and the degrees of the lens.
    pub play: [f64; 2],
    /// Another camera that fits about as well.
    pub rival: Option<Camera>,
    /// Why the points do not settle the camera, and what would.
    pub open: Option<String>,
    /// A spot that spoils the rest: its number, and the mean without it.
    pub odd: Option<(usize, f64)>,
    /// Nothing says from which side of the circles' axis it was taken, so the
    /// front was chosen.
    pub turned: bool,
}

/// The narrowest and widest lens that every renderer here has.
pub const LENS: [f64; 2] = [5., 155.];
const MOST: usize = 200;

/// Find the camera.
pub fn solve(p: &Problem) -> Result<Solution> {
    check(p)?;
    solve::solve(p)
}

fn check(p: &Problem) -> Result<()> {
    let bad = |what: String, fix: &str| Err(Fault::new("bad_photo", what).fix(fix));
    if !(p.size.is_finite() && p.size.min_element() >= 16.) {
        return bad("The picture's size is not usable.".into(), "`size: [1024, 768]`, width and height in pixels.");
    }
    if p.fov.is_some_and(|f| !(LENS[0]..=LENS[1]).contains(&f)) {
        return bad("`fov` is degrees from the top of the picture to the bottom, 5 to 155.".into(), "`fov: 40`, or leave it out to have it found.");
    }
    let count = p.spots.len() + p.rims.iter().map(|r| r.on.len()).sum::<usize>();
    if count > MOST {
        return bad(format!("{count} points in the picture. The limit is {MOST}."), "Ten good ones are enough.");
    }
    let fine = |c: &Coords| c.iter().flatten().all(|x| x.is_finite() && x.abs() < 1e6);
    if let Some(i) = p.spots.iter().position(|s| !s.pixel.is_finite() || !fine(&s.at)) {
        return bad(format!("Point {} has a number that is not one.", i + 1), "`{\"pixel\": [412, 96], \"at\": [0, 0.5, 0]}`");
    }
    for (i, r) in p.rims.iter().enumerate() {
        if !fine(&r.center) || !r.axis.is_finite() || r.axis.length() < 1e-9 || r.radius.is_some_and(|x| !x.is_finite() || x <= 0.) || r.on.iter().any(|q| !q.is_finite()) {
            return bad(format!("Circle {} is not usable.", i + 1), "`{\"center\": [0, 0.4, 0], \"axis\": \"y\", \"radius\": 0.25, \"on\": [[0, 181], [256, 240]]}`");
        }
        if r.on.is_empty() {
            return bad(format!("Circle {} has no points in the picture.", i + 1), "Give `on` five or more points along the rim.");
        }
    }
    for l in &p.lengths {
        if l.between.iter().any(|&i| i >= p.spots.len()) || l.between[0] == l.between[1] || !l.metres.is_finite() || l.metres <= 0. {
            return bad("A length needs two of the points and how many metres they are apart.".into(), "`{\"between\": [\"foot\", \"top\"], \"length\": 0.8}`");
        }
    }
    // Something has to say how large it all is.
    let known = |s: &&Spot| s.at.iter().all(Option::is_some);
    if p.rims.iter().all(|r| r.radius.is_none()) && p.lengths.is_empty() && p.spots.iter().filter(known).count() < 2 {
        return bad("Nothing says how large the thing is.".into(), "Give two points with all their coordinates, a circle with its radius, or a length.");
    }
    let (have, want) = (p.spots.len() * 2 + count - p.spots.len() + p.lengths.len(), solve::unknowns(p));
    if have < want {
        let more = want - have;
        return Err(Fault::new("too_few_points", format!("{want} numbers are unknown, and what was given fixes {have} at most. A point counts two, a point on a circle or a length one."))
            .fix(format!("Add {}{}.", if more <= 2 { "one more point".into() } else { format!("{} more points", more.div_ceil(2)) }, if p.fov.is_none() { ", or give `fov`" } else { "" })));
    }
    Ok(())
}

impl Camera {
    /// Right, up and forward of the picture.
    pub fn axes(&self) -> [DVec3; 3] {
        let forward = (self.target - self.eye).normalize_or(DVec3::Z);
        // The players look straight up or down with -Z at the top.
        let up = if forward.y.abs() > 0.99995 { DVec3::NEG_Z } else { DVec3::Y };
        let side = forward.cross(up).normalize();
        let (s, c) = libm::sincos(self.roll.to_radians());
        let over = side.cross(forward);
        [side * c + over * s, over * c - side * s, forward]
    }
    /// Where a place is in a picture of this size, and how far away. None for
    /// what lies behind the eye.
    pub fn see(&self, at: DVec3, size: DVec2) -> Option<(DVec2, f64)> {
        let [right, up, forward] = self.axes();
        let d = at - self.eye;
        let depth = d.dot(forward);
        let focal = size.y * 0.5 / libm::tan(self.fov.to_radians() * 0.5);
        (depth > 1e-9).then(|| (size * 0.5 + DVec2::new(d.dot(right), -d.dot(up)) * focal / depth, depth))
    }
}
