//! One closed shell for each occupied part, all expressed in the owner's
//! local frame. Keep the geometric centroid distinct from the mass centre.
use super::*;
use geometry::{add, sub};
use hull::Hull;
use recipe::Part;

pub struct Candidate {
    pub solids: Vec<Hull>,
    pub ratio: f64,
}

impl Candidate {
    pub fn one(h: Hull) -> Self {
        Self {
            ratio: h.ratio,
            solids: vec![h],
        }
    }
    pub fn compound(&self) -> bool {
        self.solids.len() > 1
    }
    pub fn shape(&self, pivot: V, q: Q) -> Value {
        if self.compound() {
            let shapes = self
                .solids
                .iter()
                .map(|s| s.shape(pivot, q))
                .collect::<Vec<_>>();
            json!({"type":"compound","parts":shapes})
        } else {
            self.solids[0].shape(pivot, q)
        }
    }
}

fn cuboid(part: &Part) -> Hull {
    // Bit 0, 1, 2 choose the positive x, y and z planes respectively.
    let vertices = (0..8)
        .map(|i| {
            let delta = std::array::from_fn(|axis| {
                part.size[axis] * if i & (1 << axis) == 0 { -0.5 } else { 0.5 }
            });
            add(part.centre, delta)
        })
        .collect();
    let triangles = vec![
        [0, 1, 5],
        [0, 5, 4],
        [2, 6, 7],
        [2, 7, 3],
        [0, 4, 6],
        [0, 6, 2],
        [1, 3, 7],
        [1, 7, 5],
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
    ];
    Hull {
        vertices,
        triangles,
        ratio: 1.,
        rings: Vec::new(),
        eps: 0.,
    }
}
pub fn leaves(parts: &[Part]) -> Result<Vec<Hull>> {
    let mut solids = Vec::with_capacity(parts.len());
    for (i, p) in parts.iter().enumerate() {
        let hull = if p.solid.is_some() {
            // The cutter already establishes disjoint interiors. Reconstruct
            // the closed support mesh just once for each individual fragment.
            hull::exact(parts, &PartSet::one(parts.len(), i))
                .map_err(|msg| format!("Part {}: {msg}", p.name))?
        } else {
            for other in &parts[..i] {
                let overlap = (0..3).all(|k| {
                    let sum = (p.size[k] + other.size[k]) * 0.5;
                    let separation = (p.centre[k] - other.centre[k]).abs();
                    sum - separation > 1e-9 * sum.max(1.)
                });
                if overlap {
                    return Err(format!(
                        "Overlapping interiors: {} and {}",
                        p.name, other.name
                    ));
                }
            }
            cuboid(p)
        };
        solids.push(hull)
    }
    Ok(solids)
}

const MAX_COMPOUND_SOLIDS: usize = 256;
const MAX_COMPOUND_VERTICES: usize = 16_384;
const MAX_COMPOUND_TRIANGLES: usize = 32_768;
const MAX_COMPOUND_EXTENT: f64 = 10_000.0;

pub fn combine(parts: &[Part], leaves: &[Hull], mask: &PartSet) -> Result<Candidate> {
    let count = mask.count() as usize;
    require(
        (1..=MAX_COMPOUND_SOLIDS).contains(&count),
        "An owner needs 1–256 compound solids",
    )?;
    let mut solids = Vec::with_capacity(count);
    let mut vertices = 0;
    let mut triangles = 0;
    let mut occupied = 0.;
    let mut volume = 0.;
    let mut centre = ZERO;
    let mut mass = 0.;
    for i in mask.iter() {
        let (part, h) = (&parts[i], &leaves[i]);
        vertices += h.vertices.len();
        triangles += h.triangles.len();
        require(
            vertices <= MAX_COMPOUND_VERTICES && triangles <= MAX_COMPOUND_TRIANGLES,
            "Compound exceeds 16,384 vertices or 32,768 triangles",
        )?;
        solids.push(h.clone());
        occupied += part.volume * h.ratio;
        volume += part.volume;
        mass += part.mass;
        centre = add(centre, geometry::scale(part.centre, part.mass));
    }
    require(
        solids.len() == count && volume > 0. && mass > 0.,
        "Missing child solid",
    )?;
    let origin = geometry::scale(centre, 1. / mass);
    for point in solids.iter().flat_map(|s| s.vertices.iter()) {
        require(
            sub(*point, origin)
                .iter()
                .all(|x| x.abs() <= MAX_COMPOUND_EXTENT),
            "Compound exceeds 10,000 metres from the local mass centre",
        )?;
    }
    for h in &mut solids {
        h.rebase(origin)?;
    }
    Ok(Candidate {
        solids,
        ratio: occupied / volume,
    })
}
