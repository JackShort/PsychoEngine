//! Shapes that pass through themselves. Where a pipe only comes back to itself
//! the two stretches are joined, as if they had been built apart. Where the
//! skin folds over nothing sensible is left to join, so that is a fault.
use super::{loft, sweep};
use crate::kernel::{
    csg,
    doc::{Op, Point3},
    fault::{Fault, Result},
    profile::show,
    solid::Solid,
};
use glam::DVec3;

/// Which stretch of a shape some points belong to.
pub struct Rows {
    /// Points of each row before welding.
    pub rows: Vec<Vec<DVec3>>,
}
impl Rows {
    /// The first row that has a corner of the triangle.
    fn of(&self, corners: [DVec3; 3]) -> usize {
        let near = |r: &Vec<DVec3>| r.iter().any(|p| corners.contains(p));
        self.rows.iter().position(near).unwrap_or(0)
    }
}

pub fn place(p: DVec3) -> String {
    let r = |x: f64| show((x * 1e4).round() / 1e4 + 0.);
    format!("[{}, {}, {}]", r(p.x), r(p.y), r(p.z))
}

/// The shape itself when it is sound, or joined with what to say about that.
pub fn check(op: &Op, solid: Solid) -> Result<(Solid, Option<String>)> {
    if !matches!(op, Op::Sweep { .. } | Op::Loft { .. } | Op::Mesh { .. }) && !matches!(op, Op::Extrude { twist, .. } if *twist != 0.) {
        return Ok((solid, None));
    }
    let Some(&([a, b], at)) = csg::crossings(&solid, 1)?.first() else { return Ok((solid, None)) };
    let corners = [solid.corners(a), solid.corners(b)];
    let note = match op {
        Op::Sweep { profile, path, scale, twist, segments } => {
            let (rows, trace) = sweep::rows(profile, path, scale, *twist, *segments)?;
            let pair = corners.map(|c| rows.of(c));
            sweep::meets(path, &rows, &trace, pair, at)?
        }
        Op::Loft { sections, smooth, segments } => {
            let (rows, spans) = loft::rows(sections, *smooth, *segments)?;
            loft::meets(corners.map(|c| spans[rows.of(c).min(spans.len() - 1)]), sections.len(), at).map_err(|e| straighter(op, e))?
        }
        Op::Mesh { points, faces, .. } => meets(&solid, points, faces, [a, b], at)?,
        _ => {
            return Err(Fault::new("twist_crosses", format!("The twist is so strong for its steps that the walls pass through each other near {}.", place(at)))
                .fix("raise `segments`, or lower `twist`"));
        }
    };
    let joined = csg::heal(&solid)?;
    Ok((joined, Some(format!("{note} near {}. The overlap was joined into one solid.", place(at)))))
}

/// What to say about a skin that closes up to nothing, so that welding left
/// two walls on one edge. None when it is not about how the skin runs.
pub fn pinched(op: &Op, welded: &Solid) -> Option<Box<Fault>> {
    let first = welded.directed();
    let (t, k, other) = (0..welded.triangles.len()).find_map(|t| {
        let c = welded.triangles[t];
        (0..3).map(|k| (t, k, first[&(c[k], c[(k + 1) % 3])] as usize)).find(|x| x.2 != t)
    })?;
    let corners = [other, t].map(|t| welded.corners(t));
    let at = corners[1][k];
    let close = |note: String| {
        Fault::new("skin_pinched", format!("{note} near {}, and only touches there, so it cannot be joined into one solid.", place(at)))
            .fix("move the two stretches a millimetre closer together or further apart")
    };
    match op {
        Op::Sweep { profile, path, scale, twist, segments } => {
            let (rows, trace) = sweep::rows(profile, path, scale, *twist, *segments).ok()?;
            Some(sweep::meets(path, &rows, &trace, corners.map(|c| rows.of(c)), at).map_or_else(|e| e, close))
        }
        Op::Loft { sections, smooth, segments } => {
            let (rows, spans) = loft::rows(sections, *smooth, *segments).ok()?;
            let pair = corners.map(|c| spans[rows.of(c).min(spans.len() - 1)]);
            Some(loft::meets(pair, sections.len(), at).map_or_else(|e| straighter(op, e), close))
        }
        _ => None,
    }
}
/// A smooth skin swings out before a section with another outline. Where a
/// straight one is sound, that is the easiest way out.
fn straighter(op: &Op, mut fault: Box<Fault>) -> Box<Fault> {
    if let Op::Loft { sections, smooth: true, segments } = op
        && sections.len() > 2
        && matches!(super::build_noted(&Op::Loft { sections: sections.clone(), smooth: false, segments: *segments }), Ok((_, None)))
    {
        fault.fix = format!("`smooth: false`, or {}", fault.fix);
    }
    fault
}

/// Pieces of a mesh may overlap each other, but one piece not itself.
fn meets(solid: &Solid, points: &[Point3], faces: &[Vec<u32>], pair: [usize; 2], at: DVec3) -> Result<String> {
    let shells = solid.shells();
    let home = |t: usize| shells.iter().position(|s| s.binary_search(&(t as u32)).is_ok());
    let face = |t: usize| {
        let has = |f: &Vec<u32>, p: DVec3| f.iter().any(|&i| DVec3::from_array(points[i as usize]).distance(p) < 1e-6);
        faces.iter().position(|f| solid.corners(t).into_iter().all(|p| has(f, p))).unwrap_or(0)
    };
    let [a, b] = pair.map(face);
    if home(pair[0]) != home(pair[1]) {
        return Ok(format!("Two pieces of the mesh pass through each other at `faces[{a}]` and `faces[{b}]`"));
    }
    let what = if a == b { format!("`faces[{a}]` folds over itself") } else { format!("`faces[{a}]` and `faces[{b}]` pass through each other") };
    Err(Fault::new("mesh_crosses", format!("{what} near {}, so inside and outside are mixed up there.", place(at)))
        .fix("move their points apart, check that the points of each face go around it in order, or build the pieces separately and join them with `union(...)`"))
}
