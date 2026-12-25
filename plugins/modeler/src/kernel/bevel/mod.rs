//! Chamfers and fillets on any chain of edges, including where cuts meet.
//! Owner: bevel.
//!
//! Each surface beside a chosen edge is trimmed along a line one width away.
//! The strip between the two trimmed borders is bridged by a section placed
//! at every point of the edge, and the gaps where strips meet get a patch.
//! Trimming is exact on flat faces (`inset`) and follows the facets on curved
//! ones (`walk`, `carve`). Nothing is approximated by a cut, so untouched
//! surfaces keep their triangles and a border point always lies on the
//! surface it came from.
use crate::kernel::{
    edges::Chain,
    fault::{Fault, Result},
    solid::Solid,
};
use glam::DVec3;
use std::collections::HashSet;

mod border;
mod build;
mod carve;
mod corner;
mod curve;
mod darn;
mod fill;
mod inset;
mod net;
mod plan;
mod plane;
mod section;
mod spokes;
mod stages;
mod stations;
mod verify;
mod walk;
mod web;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Distance from the edge to each side of the bevel, along the surfaces.
    pub width: f64,
    /// One is a chamfer.
    pub segments: u32,
    /// 0 is a chamfer, 1 a round, negative scoops inward.
    pub shape: f64,
}

/// The narrowest bevel, in metres.
const LEAST: f64 = 1e-5;
/// The surface name of every new face.
pub const NAME: &str = "bevel";

/// Replace the chosen edges. New faces belong to surfaces named `bevel` of
/// kind `Bevel`. The result is closed whenever the input is. Where the width
/// uses up a face exactly, a sliver of up to two hundredths of the width is
/// left of it. A width that does not fit is refused with the largest that does.
pub fn bevel(solid: &Solid, chains: &[Chain], settings: Settings) -> Result<Solid> {
    fitted(solid, chains, settings, 1.).map(|x| x.0)
}

/// [`bevel`], but a width that does not fit shrinks to the largest that does,
/// down to `least` as a share of the width asked for. Gives the width used.
pub fn fitted(solid: &Solid, chains: &[Chain], settings: Settings, least: f64) -> Result<(Solid, f64)> {
    let Settings { width, segments, shape } = settings;
    if !(width.is_finite() && width >= LEAST) {
        return Err(Fault::new("bevel_width", format!("`width` is {width}. It must be at least 0.00001 metres.")).fix("width: 0.01"));
    }
    if !(1..=64).contains(&segments) {
        return Err(Fault::new("bevel_segments", format!("`segments` is {segments}. It must be from 1 to 64.")).fix("segments: 3"));
    }
    if !(-1. ..=1.).contains(&shape) {
        return Err(Fault::new("bevel_shape", format!("`shape` is {shape}. It must be from -1, a scoop, to 1, a round.")).fix("shape: 1"));
    }
    if chains.iter().all(|c| c.edges.is_empty()) {
        return Ok((solid.clone(), width));
    }
    if !(least > 0. && least <= 1.) {
        return Err(Fault::new("bevel_fit", format!("`fit` is {least}. It must be above 0 and at most 1, as a share of the width.")).fix("fit: 0.5"));
    }
    let net = net::Net::new(solid, chains)?;
    let stages = stages::split(&net, chains);
    let wrong = match attempt(solid, &net, stages.as_ref(), settings) {
        Ok(done) => return Ok((done, width)),
        Err(t) => t,
    };
    // Half the thickness of a plate is a natural width to ask for.
    for share in [0.995, 0.98] {
        if let Ok(done) = attempt(solid, &net, stages.as_ref(), Settings { width: width * share, ..settings }) {
            return Ok((done, width));
        }
    }
    // Close in on the largest width that works, by halving on a log scale.
    let (mut low, mut high) = (0., width);
    let mut guess = width / 2.;
    for _ in 0..18 {
        // A width nobody may ask for is no advice.
        if guess < LEAST {
            break;
        }
        if attempt(solid, &net, stages.as_ref(), Settings { width: guess, ..settings }).is_ok() {
            low = guess;
        } else {
            high = guess;
        }
        guess = if low == 0. { high / 3. } else { (low + high) / 2. };
        if low > 0. && high - low < 0.01 * high {
            break;
        }
    }
    let p = wrong.at;
    let place = format!("near [{:.3}, {:.3}, {:.3}]", p.x, p.y, p.z);
    let nearest = |run: &usize| {
        net.runs[*run]
            .edges
            .iter()
            .map(|&e| {
                let (a, d) = (net.at(net.from(e)), net.along(e));
                p.distance(a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.))
            })
            .fold(f64::MAX, f64::min)
    };
    let label = (0..net.runs.len())
        .filter(|&r| net.runs[r].picked)
        .min_by(|a, b| nearest(a).total_cmp(&nearest(b)))
        .map(|r| net.label(r))
        .unwrap_or_default();
    if low == 0. {
        return Err(Fault::new("bevel_failed", format!("No width works for the edge `{label}` {place}: {}.", wrong.why))
            .fix("bevel fewer edges at once, or bevel before the cut that made this edge"));
    }
    // Two digits are enough to act on. Round down, so that it still fits.
    let digits = 10f64.powf(2. - low.log10().ceil());
    let mut best = (low * digits).floor() / digits;
    let mut done = attempt(solid, &net, stages.as_ref(), Settings { width: best, ..settings });
    if done.is_err() {
        best = low;
        done = attempt(solid, &net, stages.as_ref(), Settings { width: best, ..settings });
    }
    if let (Ok(done), true) = (done, best >= width * least) {
        return Ok((done, best));
    }
    let limit = if least < 1. { format!(" `fit` allows no less than {:.3} m.", width * least) } else { String::new() };
    Err(Fault::new(
        "bevel_too_wide",
        format!("A bevel {width} m wide does not fit the edge `{label}` {place}: {}. The largest width that fits here is {best} m.{limit}", wrong.why),
    )
    .fix(format!("width: {best}")))
}

fn attempt(solid: &Solid, net: &net::Net, stages: Option<&stages::Stages>, settings: Settings) -> plan::Step<Solid> {
    stages.and_then(|s| in_turn(solid, s, settings)).map_or_else(|| together(solid, net, settings), Ok)
}
/// One kind of edge after the other, or None if that does not work.
fn in_turn(solid: &Solid, stages: &stages::Stages, settings: Settings) -> Option<Solid> {
    let old = solid.surfaces.len();
    let half = together(solid, &net::Net::new(solid, &stages.first).ok()?, settings).ok()?;
    let rest = stages.second(&half, old, settings.width)?;
    let done = together(&half, &net::Net::new(&half, &rest).ok()?, settings).ok()?;
    Some(stages::merge(done, old))
}
fn together(solid: &Solid, net: &net::Net, settings: Settings) -> plan::Step<Solid> {
    // Borders that turn on the creases of a curved surface need the fewest
    // triangles. Where a crease runs too far aslant they cannot follow it.
    once(solid, net, settings, 0.7).or_else(|_| once(solid, net, settings, 0.995))
}
fn once(solid: &Solid, net: &net::Net, settings: Settings, square: f64) -> plan::Step<Solid> {
    let out = build::build(net, plan::Plan::new(net, settings, square)?)?;
    let middle = || net.at(net.from(net.runs.iter().find(|r| r.picked).map_or(0, |r| r.edges[0])));
    if !out.closure().is_closed() {
        return plan::trouble(middle(), "the bevels leave no closed surface");
    }
    let key = |s: &Solid, t: usize| {
        let mut k = s.corners(t).map(|p| p.to_array().map(f64::to_bits));
        k.sort_unstable();
        k
    };
    let old: HashSet<[[u64; 3]; 3]> = (0..solid.triangles.len()).map(|t| key(solid, t)).collect();
    let fresh: Vec<bool> = (0..out.triangles.len()).map(|t| !old.contains(&key(&out, t))).collect();
    if let Some(at) = verify::crossing(&out, &fresh) {
        return plan::trouble(at, "the bevels run into each other or into another surface");
    }
    let made: Vec<bool> = fresh.iter().zip(&out.owner).map(|(&f, &o)| f && o as usize >= solid.surfaces.len()).collect();
    if let Some(at) = verify::fold(&out, &made, &net.knives(), settings.width) {
        return plan::trouble(at, "the bevel folds back onto itself");
    }
    if out.volume() <= 0. && solid.volume() > 0. {
        let at: DVec3 = middle();
        return plan::trouble(at, "nothing would be left of the shape");
    }
    Ok(out)
}
