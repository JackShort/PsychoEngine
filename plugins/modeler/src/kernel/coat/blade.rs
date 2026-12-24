//! One piece before it is laid: a small sheet of rows and columns, or a shape
//! of the recipe.
use super::{Kind, picture::ACROSS};
use crate::kernel::{shade::shade, solid::Solid};
use glam::DVec3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    /// Widths to the right as seen from outside, from -0.5 to 0.5, and lengths
    /// from the root, from 0 to 1.
    pub across: f64,
    pub along: f64,
    /// Lengths above the sheet.
    pub up: f64,
    /// Right, up and toward the tip.
    pub normal: DVec3,
    /// Which of the places under the root gives its colour.
    pub column: usize,
}
/// The shape of every piece of one coat.
#[derive(Clone, Debug, PartialEq)]
pub struct Blade {
    pub points: Vec<Point>,
    pub triangles: Vec<[u32; 3]>,
    pub columns: usize,
    /// Where the sheet may bend, as lengths from the root.
    pub rows: Vec<f64>,
    /// The kind whose picture it shows.
    pub picture: Option<Kind>,
    /// For a shape of the recipe, the surface of each point.
    pub surfaces: Vec<u32>,
}

/// How a kind of piece is made. Heights are shares of the length.
struct Form {
    rows: &'static [f64],
    /// The width at each row.
    wide: &'static [f64],
    columns: usize,
    /// How far the sides hang down.
    cup: f64,
    /// The height of the rim. 0 is a sheet.
    rim: f64,
}
fn form(kind: Kind) -> Form {
    const FULL: &[f64] = &[1.; 3];
    let sheet = |columns, cup| Form { rows: &[0., 0.5, 1.], wide: FULL, columns, cup, rim: 0. };
    match kind {
        Kind::Fur => sheet(1, 0.),
        Kind::Straw => sheet(1, 0.),
        Kind::Feathers | Kind::Down => sheet(2, 0.12),
        Kind::Leaves => sheet(2, -0.15),
        Kind::Scales => Form { rows: &[0., 0.55, 0.85, 1.], wide: &[0.8, 1., 0.74, 0.3], columns: 2, cup: 0.12, rim: 0.05 },
        Kind::Shingles => Form { rows: &[0., 1.], wide: &[1., 1.], columns: 1, cup: 0., rim: 0.035 },
    }
}

impl Blade {
    pub fn of(kind: Kind) -> Self {
        let f = form(kind);
        let mut out = Self { points: vec![], triangles: vec![], columns: f.columns + 1, rows: f.rows.to_vec(), picture: Some(kind), surfaces: vec![] };
        let last = f.columns;
        let place = |row: usize, column: usize, up: f64| {
            let u = column as f64 / last as f64 * 2. - 1.;
            Point {
                across: u * f.wide[row] / 2.,
                along: f.rows[row],
                // The sides of the root stay on the body.
                up: up - f.cup * u * u * f.wide[row] * f.rows[row],
                normal: DVec3::new(u * f.cup * 2.2, 1., 0.).normalize(),
                column,
            }
        };
        for row in 0..f.rows.len() {
            out.points.extend((0..=last).map(|c| place(row, c, f.rim)));
        }
        let at = |row: usize, column: usize| (row * (last + 1) + column) as u32;
        for row in 0..f.rows.len() - 1 {
            for c in 0..last {
                // Across, then toward the tip, turns to the outside.
                let (a, b, d, e) = (at(row, c), at(row, c + 1), at(row + 1, c), at(row + 1, c + 1));
                out.triangles.extend([[a, b, d], [b, e, d]]);
            }
        }
        if f.rim > 0. {
            // Down one side, around the tip and up the other. The root is hidden.
            let end = f.rows.len() - 1;
            let mut ring: Vec<(usize, usize)> = (0..=end).map(|r| (r, last)).collect();
            ring.extend((0..last).rev().map(|c| (end, c)));
            ring.extend((0..end).rev().map(|r| (r, 0)));
            for ends in ring.windows(2) {
                let [p, q] = [ends[0], ends[1]].map(|(r, c)| place(r, c, f.rim));
                let way = DVec3::new(q.across - p.across, 0., q.along - p.along);
                // Up is Y and the tip Z, so this points outward.
                let normal = DVec3::new(way.z, 0., -way.x).normalize_or(DVec3::Z);
                let first = out.points.len() as u32;
                for (point, down) in [(p, 0.), (q, 0.), (p, 1.6 * f.rim), (q, 1.6 * f.rim)] {
                    out.points.push(Point { up: point.up - down, normal, ..point });
                }
                out.triangles.extend([[first, first + 2, first + 1], [first + 1, first + 2, first + 3]]);
            }
        }
        out
    }
    /// A shape that lies on the ground with its front as the tip, and its own
    /// length and width. None if it is flat one way.
    pub fn from(solid: &Solid) -> Option<(Self, [f64; 2])> {
        let b = solid.bounds()?;
        let size = b.size();
        if size.x <= 0. || size.z <= 0. {
            return None;
        }
        let shaded = shade(solid);
        let points = shaded.positions.iter().zip(&shaded.normals).map(|(p, n)| Point {
            across: (p.x - b.center().x) / size.x,
            along: (b.max.z - p.z) / size.z,
            up: (p.y - b.min.y) / size.z,
            normal: DVec3::new(n.x, n.y, -n.z),
            column: 0,
        });
        let rows = (0..=4).map(|k| f64::from(k) / 4.).collect();
        let out = Self { points: points.collect(), triangles: shaded.triangles.clone(), columns: 1, rows, picture: None, surfaces: shaded.surface.clone() };
        Some((out, [size.z, size.x]))
    }
    pub fn uv(&self, look: u8, point: usize) -> [f32; 2] {
        let p = &self.points[point];
        let (k, turned) = (look as usize % (ACROSS * ACROSS), look as usize >= ACROSS * ACROSS);
        let u = if turned { 0.5 - p.across } else { 0.5 + p.across };
        // A little inside, so that no drawing shows its neighbour.
        let inside = |x: f64| 0.004 + 0.992 * x.clamp(0., 1.);
        [(inside(u) + (k % ACROSS) as f64) / ACROSS as f64, (inside(p.along) + (k / ACROSS) as f64) / ACROSS as f64].map(|x| x as f32)
    }
}
