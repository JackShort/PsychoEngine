//! An outline pushed along an axis.
use super::{
    plane,
    skin::{Skin, Station, build, walls},
};
use crate::kernel::{
    doc::{Axis, Profile},
    fault::{Fault, Result},
    profile::{Region, TOLERANCE, circle_count, count, degrees, finite, positive, region, show},
    solid::Solid,
};

pub fn extrude(profile: &Profile, height: f64, axis: Axis, taper: f64, twist: f64, segments: Option<u32>) -> Result<Solid> {
    positive("height", height)?;
    finite("taper", &[taper])?;
    finite("twist", &[twist])?;
    count("segments", segments, 1, 4096)?;
    if taper < 0. {
        return Err(Fault::new(
            "taper_negative",
            format!("`taper` is {}. It scales the far end: 1 keeps the size, 0 ends in a point.", show(taper)),
        )
        .fix("`taper: 0` for a point, or `taper: 0.8` for a slight slope"));
    }
    if twist.abs() > 36_000. {
        return Err(Fault::new("twist_too_big", format!("`twist` is {} degrees. The limit is 36000, a hundred turns.", show(twist)))
            .fix("`twist: 360` for one full turn"));
    }
    let mut region = region(profile, TOLERANCE)?;
    let taper = if taper * region.reach() < 1e-6 { 0. } else { taper };
    let steps = segments.unwrap_or_else(|| {
        let round = f64::from(circle_count(region.reach().max(1e-3), TOLERANCE).max(24));
        (twist.abs() / 360. * round - 1e-9).ceil().max(1.) as u32
    });
    if twist != 0. {
        // A twisted wall is not flat, so its quads must not be wide either.
        region.split(widest(&region, twist.to_radians() / f64::from(steps)));
    }
    let [u, v, w] = plane(axis);
    let stations = (0..=steps)
        .map(|i| {
            let t = f64::from(i) / f64::from(steps);
            let (r, scale) = (degrees(twist * t), 1. + (taper - 1.) * t);
            // The twist is counter-clockwise seen from the far end.
            let r = if u.cross(v).dot(w) < 0. { glam::DVec2::new(r.x, -r.y) } else { r };
            Station {
                origin: w * (height * (t - 0.5)),
                u: (u * r.x + v * r.y) * scale,
                v: (v * r.x - u * r.y) * scale,
            }
        })
        .collect();
    let skin = Skin {
        walls: walls(&region),
        region: &region,
        stations,
        bands: vec![0; steps as usize],
        closed: false,
        caps: ["bottom", "top"],
        thin: 0.,
    };
    build(&skin, u.cross(v).dot(w) < 0.)
}

/// The widest quad that stays near a wall turning by `angle` each step.
pub fn widest(region: &Region, angle: f64) -> f64 {
    // A small gap is still a large share of a thin shape.
    let gap = (TOLERANCE * 2.).max(region.reach() * 0.003).min(region.thickness() * 0.05);
    8. * gap / angle.abs().max(1e-9)
}
