//! Close-ups of one place on a model.
use crate::kernel::{
    fault::{Fault, Result, nearest},
    model::{Model, Part},
    solid::Bounds,
};
use glam::{DAffine3, DVec3};
use std::collections::{BTreeMap, BTreeSet};

/// What a close-up looks at.
#[derive(Clone, Debug, PartialEq)]
pub enum At {
    /// In model space.
    Point([f64; 3]),
    /// A socket, a part or a surface, wherever the pose has put it. `door.grip`
    /// looks for `grip` on the part `door` only.
    Named(String),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Close {
    pub at: At,
    /// Metres across the picture. None fits what was named.
    pub size: Option<f64>,
}

/// A place found on a posed model.
pub(super) struct Place {
    pub at: DVec3,
    pub size: f64,
    /// Which way it faces, where that is clear.
    pub normal: Option<DVec3>,
}
impl Place {
    /// A ball that fills the frame from every side.
    pub fn points(&self) -> Vec<DVec3> {
        let ways = (0..27).map(|i| DVec3::new((i % 3) as f64 - 1., (i / 3 % 3) as f64 - 1., (i / 9) as f64 - 1.));
        ways.filter(|d| *d != DVec3::ZERO).map(|d| self.at + d.normalize() * self.size * 0.5).collect()
    }
}

/// The smallest close-up. Beyond it, rounding shows.
const LEAST: f64 = 1e-3;

/// Where a socket, a part or a surface of the model at rest is.
pub fn place(model: &Model, name: &str) -> Result<DVec3> {
    find(model, &model.world(&BTreeMap::new()), &Close { at: At::Named(name.into()), size: None }).map(|p| p.at)
}

pub(super) fn find(model: &Model, world: &[DAffine3], close: &Close) -> Result<Place> {
    if close.size.is_some_and(|s| !s.is_finite() || s < LEAST) {
        return Err(Fault::new("closeup_size", "A close-up's `size` is how many metres it shows across, at least 0.001.").fix("`size: 0.2`"));
    }
    let whole = model.bounds().map_or(1., |b| b.size().max_element()).max(LEAST);
    let place = |at: DVec3, own: f64, normal| Place { at, size: close.size.unwrap_or((own * 1.1).max(whole * 0.02)), normal };
    let name = match &close.at {
        At::Point(p) => {
            let p = DVec3::from_array(*p);
            return if p.is_finite() { Ok(place(p, whole * 0.2, None)) } else { Err(Fault::new("closeup_at", "A close-up's `at` is not three ordinary numbers.").fix("`at: [0, 0.5, 0]`")) };
        }
        At::Named(name) => name.as_str(),
    };
    // A part in front of the name says where to look. The longest one wins.
    let owner = model.parts.iter().filter_map(|p| Some((p, name.strip_prefix(&p.name)?.strip_prefix('.')?))).max_by_key(|(p, _)| p.name.len());
    let scopes = owner.map(|(p, rest)| (Some(p.name.as_str()), rest)).into_iter().chain([(None, name)]);
    for (only, name) in scopes {
        let parts = || model.parts.iter().zip(world).filter(move |(p, _)| only.is_none_or(|n| n == p.name));
        for (p, m) in parts() {
            if let Some(s) = p.sockets.iter().find(|s| s.name == name) {
                return Ok(place(m.transform_point3(s.frame.translation), whole * 0.2, Some(m.transform_vector3(s.frame.matrix3.y_axis))));
            }
        }
        if let Some((p, m)) = parts().find(|(p, _)| p.name == name)
            && let Some(b) = Bounds::of(p.solid.points.iter().map(|&x| m.transform_point3(x)))
        {
            return Ok(place(b.center(), b.size().length(), None));
        }
        if let Some((at, own, normal)) = parts().find_map(|(p, m)| surface(p, m, name)) {
            return Ok(place(at, own, normal));
        }
    }
    let sockets = model.parts.iter().flat_map(|p| p.sockets.iter().map(|s| s.name.as_str()));
    let parts = model.parts.iter().map(|p| p.name.as_str());
    let surfaces = model.parts.iter().flat_map(|p| p.solid.surfaces.iter().map(|s| s.name.as_str()));
    let mut told = BTreeSet::new();
    let all: Vec<&str> = sockets.chain(parts).chain(surfaces).filter(|n| told.insert(*n)).collect();
    let list = all.iter().take(20).copied().collect::<Vec<_>>().join(", ");
    let fault = Fault::new("unknown_place", format!("No socket, part or surface is called `{name}`. There are: {list}{}.", if all.len() > 20 { " and more" } else { "" }));
    Err(fault.fix(nearest(name, all.iter().copied()).map_or("Use one of the listed names, or a point [x, y, z].".into(), |n| format!("`{n}`"))))
}

/// The middle, size and direction of a named surface on one part.
fn surface(p: &Part, m: &DAffine3, name: &str) -> Option<(DVec3, f64, Option<DVec3>)> {
    let s = &p.solid;
    let named = |t: &usize| s.surfaces.get(s.owner[*t] as usize).is_some_and(|x| x.answers(name));
    let mine: Vec<usize> = (0..s.triangles.len()).filter(named).collect();
    let b = Bounds::of(mine.iter().flat_map(|&t| s.corners(t)).map(|x| m.transform_point3(x)))?;
    let (sum, area) = mine.iter().map(|&t| s.cross(t)).fold((DVec3::ZERO, 0.), |(v, a), c| (v + c, a + c.length()));
    let normal = (sum.length() > area * 0.5).then(|| m.transform_vector3(sum).normalize_or_zero());
    Some((b.center(), b.size().length(), normal))
}
