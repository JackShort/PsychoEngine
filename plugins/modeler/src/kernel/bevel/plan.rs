//! Decide where every new border point goes: how far each neighbour surface is
//! trimmed along a run, and what happens where runs meet.
use super::{
    Settings,
    net::{Net, Spoke},
    walk::{Place, Spot, Walker},
};
use glam::DVec3;
use std::collections::{BTreeMap, HashSet};

/// Why one width does not work, and where.
#[derive(Clone, Copy, Debug)]
pub struct Trouble {
    pub at: DVec3,
    pub why: &'static str,
}
pub type Step<T> = Result<T, Trouble>;
pub fn trouble<T>(at: DVec3, why: &'static str) -> Step<T> {
    Err(Trouble { at, why })
}

/// A cross section is placed at every station.
#[derive(Clone, Copy, Debug)]
pub struct Station {
    pub spot: Spot,
    pub width: f64,
    /// Never dropped to even out the spacing.
    pub fixed: bool,
}

/// One trimmed border along a run.
#[derive(Clone, Default)]
pub struct Side {
    /// The border point of each station. Neighbours may share one.
    pub ids: Vec<u32>,
    /// Points between stations where the border crosses facets.
    pub between: Vec<Vec<u32>>,
    /// The same with points that only the patch needs.
    pub full: Vec<Vec<u32>>,
    /// Direction from the border point back to the edge, on curved patches.
    pub ways: Vec<Option<DVec3>>,
    /// How far a smooth surface would move the border point. See `lean`.
    pub leans: Vec<DVec3>,
}

/// A run being beveled.
#[derive(Clone, Default)]
pub struct Strip {
    pub stations: Vec<Station>,
    pub sides: [Side; 2],
    pub fades: [bool; 2],
    /// Points of each section from left to right.
    pub rows: Vec<Vec<u32>>,
}

/// The new border of one sector, from its first spoke to its second.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// Nothing changed around the node here.
    Same,
    /// The patch keeps its old corner although its spokes were shortened.
    Keep,
    Points(Vec<u32>),
}

/// How the gap around a node closes.
#[derive(Clone, Debug, PartialEq)]
pub enum Joint {
    None,
    /// Two strips share one section, or a strip ends on a surface.
    Seam,
    /// The strip ends in a flat cap.
    Cap,
    /// A patch between sections. The spoke is the odd one out, turning the
    /// other way than its two neighbours.
    Sweep(usize),
    Patch,
}

pub struct Plan<'a> {
    pub net: &'a Net,
    pub settings: Settings,
    pub points: Vec<DVec3>,
    pub spots: BTreeMap<u32, Spot>,
    pub strips: Vec<Option<Strip>>,
    /// Where an untouched run now starts and ends: distance from its node
    /// and the point there.
    pub trims: BTreeMap<(usize, usize), (f64, u32)>,
    /// Points from a node to a run's new end, where that lies before the node.
    pub lead: BTreeMap<(usize, usize), Vec<u32>>,
    pub pieces: Vec<Vec<Piece>>,
    pub joints: Vec<Joint>,
    /// Steps of the border around a swept corner.
    pub arcs: BTreeMap<usize, Vec<Vec<u32>>>,
    pub cuts: BTreeMap<usize, Vec<[u32; 2]>>,
    /// Points on the seam between two facets of one plane.
    pub spare: HashSet<u32>,
    /// Images of stations on flat patches: corner number and position.
    pub flat: BTreeMap<(usize, usize), Vec<(usize, DVec3)>>,
    /// How square to its edge a crease must be to carry the border point. 1 is
    /// a right angle.
    pub square: f64,
}

impl<'a> Plan<'a> {
    pub fn new(net: &'a Net, settings: Settings, square: f64) -> Step<Self> {
        let nodes = net.nodes.len();
        let mut plan = Self {
            net,
            settings,
            points: net.solid.points.clone(),
            spots: BTreeMap::new(),
            strips: vec![],
            trims: BTreeMap::new(),
            lead: BTreeMap::new(),
            pieces: net.nodes.iter().map(|n| vec![Piece::Same; n.spokes.len()]).collect(),
            joints: vec![Joint::None; nodes],
            arcs: BTreeMap::new(),
            cuts: BTreeMap::new(),
            spare: HashSet::new(),
            flat: BTreeMap::new(),
            square,
        };
        plan.place_stations();
        plan.inset_flat()?;
        plan.trim_spokes()?;
        for node in 0..nodes {
            plan.join(node)?;
        }
        plan.trim_sides()?;
        plan.sections();
        for node in 0..nodes {
            plan.land(node)?;
            plan.sew(node);
        }
        Ok(plan)
    }

    pub fn point(&mut self, spot: Spot) -> u32 {
        if let Place::Vertex(v) = spot.place {
            return v;
        }
        let id = self.free(spot.at);
        self.spots.insert(id, spot);
        id
    }
    /// A point that lies on no curved patch.
    pub fn free(&mut self, at: DVec3) -> u32 {
        self.points.push(at);
        self.points.len() as u32 - 1
    }
    pub fn at(&self, id: u32) -> DVec3 {
        self.points[id as usize]
    }
    pub fn spot(&self, id: u32) -> Option<Spot> {
        if (id as usize) < self.net.solid.points.len() {
            return Some(Spot { place: Place::Vertex(id), at: self.at(id) });
        }
        self.spots.get(&id).copied()
    }
    pub fn walker(&self, patch: usize) -> Walker<'a> {
        Walker { net: self.net, patch }
    }
    /// A flat face of one surface is outlined afresh. Any other patch is cut.
    pub fn is_plain(&self, patch: usize) -> bool {
        self.net.patches[patch].flat.is_some() && !self.net.patches[patch].mixed
    }
    /// A new border point on a flat patch.
    pub fn border_point(&mut self, patch: usize, at: DVec3) -> Step<u32> {
        if self.is_plain(patch) {
            return Ok(self.free(at));
        }
        let normal = self.net.patches[patch].flat.unwrap_or(DVec3::Y);
        match self.walker(patch).cast(at, normal) {
            Some((s, spot)) if s.abs() < 1e-6 => Ok(self.point(spot)),
            _ => trouble(at, "a bevel runs off its surface"),
        }
    }
    /// Whether a spoke is beveled at full width here.
    pub fn active(&self, s: &Spoke) -> bool {
        self.strips[s.run].as_ref().is_some_and(|x| !x.fades[s.end])
    }
    /// Unit direction in which a spoke leaves its node.
    pub fn heading(&self, s: &Spoke) -> DVec3 {
        self.net.along(s.edge).normalize_or_zero()
    }
}

/// Which side of its run a spoke's left or right is, seen leaving the node.
pub fn outgoing_side(s: &Spoke, left: bool) -> usize {
    usize::from((s.end == 0) != left)
}
