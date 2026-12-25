//! Cheaper versions of a model. Edges go in the order of what they cost, over
//! all of its meshes at once, so a budget ends up where it is seen. Texture
//! coordinates, normals, colours and skin weights are part of the cost, and
//! what is left keeps them. So every level wears the textures of the first.
mod charts;
mod collapse;
mod loose;
mod quadric;
mod shell;
#[cfg(test)]
mod shell_tests;
mod spare;
#[cfg(test)]
mod tests;

use crate::kernel::{
    compare::{self, Ask, Report},
    fault::{Fault, Result},
    glb,
    mesh::{Mesh, Piece, Set},
};
use collapse::{Queue, Web};
pub use collapse::Costs;
pub use shell::{Cover, Wrapped};
use serde::{Deserialize, Serialize};

/// Levels in one chain.
pub const MOST: usize = 8;
/// Samples for finding out how far a level is off while making it.
const SAMPLES: usize = 10_000;
/// How often a level is made again because it was off by more than allowed.
const TRIES: usize = 6;

/// When to stop. With both, whichever comes first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Want {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triangles: Option<usize>,
    /// Metres by which no place may be off, on either surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<f64>,
    /// Maps of its own, baked from the finest level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maps: Option<Maps>,
    /// One closed surface around the whole model in place of its parts. None
    /// takes whichever is nearer to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<bool>,
}
/// How large a level's own maps are along each side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Maps {
    /// As large as shows at the size on the screen that the level is good to,
    /// or none at all.
    Fit(bool),
    Texels(usize),
}
impl Want {
    pub fn baked(&self) -> bool {
        self.maps.map_or(self.shell == Some(true), |m| m != Maps::Fit(false))
    }
}
#[derive(Clone, Debug)]
pub struct Level {
    /// The pieces of the original in the same order, with the same places.
    pub set: Set,
    /// For each vertex of each piece, the vertex of the original piece that it
    /// is nearest to. Whatever a mesh does not know can be taken from there.
    pub from: Vec<Vec<u32>>,
    /// How far it is off, measured, in metres.
    pub report: Report,
    /// The shape allows no fewer triangles without losing a piece or a
    /// material.
    pub least: bool,
    /// It is a surface around the model, and has none of its parts.
    pub shell: bool,
    /// Up to how many pixels the other of the two ways is good, if both were
    /// tried.
    pub other: Option<u32>,
}

/// For a model that is `size` metres across.
pub fn costs(size: f64) -> Costs {
    Costs { normal: 0.01 * size, texture: 0.5, color: 0.03 * size, weight: 0.06 * size }
}

/// One level for each entry of `wants`, each made from the one before.
pub fn reduce(set: &Set, wants: &[Want]) -> Result<Vec<Level>> {
    check(set, wants)?;
    let Some((firm, olds, mut coats)) = loose::split(set) else { return firmly(set, wants) };
    let mut most = firm.triangles();
    let own = wants.iter().map(|w| {
        // Where a coat goes, the body gets its triangles, and may keep all.
        most = w.triangles.map_or(most, |n| coats.body(n).clamp(4, most));
        Want { triangles: w.triangles.map(|_| most), ..*w }
    });
    let own: Vec<Want> = own.collect();
    let mut out = firmly(&firm, &own)?;
    let whole = set.whole();
    let high = compare::High::new(set, &whole)?;
    for (level, want) in out.iter_mut().zip(wants) {
        for (from, old) in level.from.iter_mut().zip(&olds) {
            from.iter_mut().for_each(|v| *v = old[*v as usize]);
        }
        coats.lay(set, &mut level.set, &mut level.from, want.triangles, want.error);
        level.report = high.compare(&level.set, &Ask { samples: SAMPLES, ..Ask::default() })?;
    }
    Ok(out)
}
/// The same for a set that wears no coat.
fn firmly(set: &Set, wants: &[Want]) -> Result<Vec<Level>> {
    let whole = set.whole();
    whole.check()?;
    let Some(bounds) = whole.bounds() else {
        return Err(Fault::new("levels_empty", "The model has no triangles.").fix("give it at least one part with a surface"));
    };
    let mut piece = Vec::with_capacity(whole.positions.len());
    set.pieces.iter().zip(0..).for_each(|(p, k)| piece.resize(piece.len() + p.mesh.positions.len(), k));
    let plain = |m: &String| glb::plain_name(m).to_owned();
    let kinds: Vec<u32> = set.materials.iter().map(|m| set.materials.iter().position(|o| plain(o) == plain(m)).unwrap_or(0) as u32).collect();
    let mut web = Web::new(&whole, &kinds, &piece, costs(bounds.size().length()));
    let mut queue = Queue::new(&web);
    let (high, ask) = (compare::High::new(set, &whole)?, Ask { samples: SAMPLES, ..Ask::default() });
    let mut out = vec![];
    for want in wants {
        let (most, error) = (want.triangles.unwrap_or(0), want.error.unwrap_or(f64::INFINITY));
        let mut limit = error;
        let mut tried = None;
        for turn in 0..TRIES {
            let (mut w, mut q) = (web.clone(), queue.clone());
            let more = q.run(&mut w, most, limit);
            let (made, from) = cut(set, &whole, &piece, &w)?;
            let off = if want.error.is_some() { high.off(&made, &ask)? } else { 0. };
            let fits = off <= error;
            if fits || turn + 1 == TRIES {
                let report = high.compare(&made, &Ask { baked: want.baked(), ..ask })?;
                tried = Some((w, q, Level { set: made, from, report, least: !more, shell: false, other: None }));
                break;
            }
            // The last try takes away only what costs nothing.
            limit = if turn + 2 == TRIES { 0. } else { limit.min(q.spent.sqrt()) * (error / off).clamp(0.3, 0.9) };
        }
        let Some((w, q, level)) = tried else { continue };
        (web, queue) = (w, q);
        out.push(level);
    }
    Ok(out)
}

pub fn check(set: &Set, wants: &[Want]) -> Result<()> {
    if wants.is_empty() || wants.len() > MOST {
        return Err(Fault::new("levels_count", format!("There are {} levels. Give 1 to {MOST}.", wants.len())).fix("levels: [{ triangles: 2000 }, { triangles: 300 }]"));
    }
    let mut before = set.triangles();
    let mut loose = 0.;
    for (i, w) in wants.iter().enumerate() {
        if let Some(Maps::Texels(n)) = w.maps.filter(|m| !matches!(m, Maps::Fit(_) | Maps::Texels(512 | 1024 | 2048))) {
            return Err(Fault::new("levels_maps", format!("Level {} asks for maps of {n} texels.", i + 1)).fix("maps: true for as large as it needs, or 512, 1024 or 2048"));
        }
        if w.shell == Some(true) && w.maps == Some(Maps::Fit(false)) {
            return Err(Fault::new("levels_shell", format!("Level {} asks for a shell without maps. A shell has none of the model's materials, so it needs maps of its own.", i + 1)).fix("{ triangles: 2000, shell: true }"));
        }
        if w.triangles.is_none() && w.error.is_none() {
            return Err(Fault::new("levels_open", format!("Level {} says neither how many triangles it may have nor how far it may be off.", i + 1)).fix("{ triangles: 2000 } or { error: 0.005 }"));
        }
        if let Some(n) = w.triangles {
            if n < 4 {
                return Err(Fault::new("levels_triangles", format!("Level {} asks for {n} triangles. A closed shape needs 4.", i + 1)).fix("{ triangles: 300 }"));
            }
            if n > before {
                return Err(Fault::new("levels_order", format!("Level {} asks for {n} triangles, but what it is made from has {before}. Each level is cheaper than the one before.", i + 1))
                    .fix("list the levels from fine to coarse, after the model itself"));
            }
            before = n;
        }
        if let Some(e) = w.error {
            if !e.is_finite() || e <= 0. {
                return Err(Fault::new("levels_error", format!("Level {} has error {e}. It is the distance in metres by which no place may be off.", i + 1)).fix("{ error: 0.005 }"));
            }
            if e < loose {
                return Err(Fault::new("levels_order", format!("Level {} may be off by {}, less than the level before.", i + 1, compare::length(e))).fix("list the levels from fine to coarse"));
            }
            loose = e;
        }
    }
    Ok(())
}

/// What is left, in pieces as the set has them, and the vertex of the set that
/// each vertex is nearest to.
fn cut(set: &Set, whole: &Mesh, piece: &[u32], web: &Web) -> Result<(Set, Vec<Vec<u32>>)> {
    let (mesh, from, of) = web.mesh();
    let mut out = Set { pieces: vec![], materials: set.materials.clone(), joints: set.joints.clone() };
    let mut origins = vec![];
    let mut first = 0u32;
    for (k, p) in set.pieces.iter().enumerate() {
        let mine = |t: &usize| piece[whole.triangles[of[*t] as usize][0] as usize] as usize == k;
        let mut own = mesh.clone();
        let keep: Vec<usize> = (0..mesh.triangles.len()).filter(mine).collect();
        own.triangles = keep.iter().map(|&t| mesh.triangles[t]).collect();
        if !own.materials.is_empty() {
            own.materials = keep.iter().map(|&t| mesh.materials[t]).collect();
        }
        let old = own.compact();
        origins.push(old.iter().map(|&v| from[v as usize] - first).collect());
        let mut own = own.moved(&p.place.inverse());
        // Lists that only other pieces had.
        if p.mesh.colors.is_empty() {
            own.colors.clear();
        }
        if p.mesh.weights.is_empty() {
            own.joints.clear();
            own.weights.clear();
        }
        own.uvs.retain(|u| p.mesh.uv(&u.name).is_some());
        if !p.mesh.tangents.is_empty() && !own.uvs.is_empty() {
            own.make_tangents()?;
        }
        out.pieces.push(Piece { name: p.name.clone(), place: p.place, mesh: own });
        first += p.mesh.positions.len() as u32;
    }
    Ok((out, origins))
}
