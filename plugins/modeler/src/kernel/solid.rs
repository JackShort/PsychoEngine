//! The one mesh type every step reads and writes. A solid is a welded triangle
//! mesh in which each triangle belongs to a named surface. Surfaces survive
//! cuts, so edges can be found by the surfaces they separate, and shading,
//! materials and UVs are decided at the end rather than carried along.
use crate::kernel::fault::{Fault, Result};
use glam::{DAffine3, DMat3, DVec3};
use std::collections::{BTreeMap, HashMap};

/// Positions closer than this are one point.
pub const WELD: f64 = 1e-7;
/// Limits on one evaluated solid.
pub const MAX_TRIANGLES: usize = 2_000_000;
/// Coordinates outside this range are a mistake, not a model.
pub const MAX_COORDINATE: f64 = 10_000.;

pub use unwrap::SurfaceKind;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    /// Unique only by convention: `top`, `side`, `bore.side`. Selections match
    /// the whole name or its last segments, so `side` also finds `bore.side`.
    pub name: String,
    pub kind: SurfaceKind,
    /// Index into the document's materials. None takes the part's material.
    pub material: Option<u32>,
    /// The way wood grain runs, when a recipe says so. It turns with the shape.
    pub grain: Option<DVec3>,
    /// Degrees above which an edge within a free surface is hard, when a recipe
    /// says so.
    pub crease: Option<f64>,
}
impl Surface {
    pub fn new(name: impl Into<String>, kind: SurfaceKind) -> Self {
        Self { name: name.into(), kind, material: None, grain: None, crease: None }
    }
    pub fn answers(&self, query: &str) -> bool {
        self.name == query
            || self.name.strip_suffix(query).is_some_and(|head| head.ends_with('.'))
            || self.name.strip_prefix(query).is_some_and(|tail| tail.starts_with('.'))
    }
}

/// Counter-clockwise triangles seen from outside. A closed solid has every
/// directed edge matched by its reverse exactly once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solid {
    pub points: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
    /// The surface of each triangle.
    pub owner: Vec<u32>,
    pub surfaces: Vec<Surface>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: DVec3,
    pub max: DVec3,
}
impl Bounds {
    pub fn of(points: impl IntoIterator<Item = DVec3>) -> Option<Self> {
        points.into_iter().fold(None, |b, p| {
            Some(b.map_or(Self { min: p, max: p }, |b: Self| Self { min: b.min.min(p), max: b.max.max(p) }))
        })
    }
    pub fn center(&self) -> DVec3 {
        (self.min + self.max) * 0.5
    }
    pub fn size(&self) -> DVec3 {
        self.max - self.min
    }
    pub fn union(self, o: Self) -> Self {
        Self { min: self.min.min(o.min), max: self.max.max(o.max) }
    }
}

/// How a mesh fails to bound a volume.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Closure {
    /// Directed edges without a partner. These are holes.
    pub open: usize,
    /// Directed edges used more than once.
    pub shared: usize,
    pub degenerate: usize,
}
impl Closure {
    pub fn is_closed(&self) -> bool {
        self.open == 0 && self.shared == 0
    }
}

/// Every half edge as its lower point, its higher point and its number, three
/// for each triangle, in that order. Points have few edges each, so the edges
/// are dealt out by point first and only each point's own are sorted.
pub fn edges(triangles: &[[u32; 3]]) -> Vec<(u32, u32, u32)> {
    let most = triangles.iter().flatten().max().map_or(0, |&m| m as usize + 1);
    let all = || {
        (0u32..).zip(triangles.iter().flat_map(|&[a, b, c]| [(a, b), (b, c), (c, a)])).map(|(h, (a, b))| (a.min(b), a.max(b), h))
    };
    let mut place = vec![0usize; most + 1];
    for (a, ..) in all() {
        place[a as usize + 1] += 1;
    }
    for i in 0..most {
        place[i + 1] += place[i];
    }
    let mut out = vec![(0, 0, 0); triangles.len() * 3];
    for e in all() {
        let at = &mut place[e.0 as usize];
        out[*at] = e;
        *at += 1;
    }
    // Each place now is where its point's edges end.
    let mut from = 0;
    for &to in &place[..most] {
        out[from..to].sort_unstable();
        from = to;
    }
    out
}

impl Solid {
    /// For `shape`, which borrows it.
    pub fn kinds(&self) -> Vec<SurfaceKind> {
        self.surfaces.iter().map(|s| s.kind).collect()
    }
    pub fn shape<'a>(&'a self, kinds: &'a [SurfaceKind]) -> unwrap::Shape<'a> {
        unwrap::Shape { points: &self.points, triangles: &self.triangles, owner: &self.owner, kinds }
    }
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }
    pub fn corners(&self, triangle: usize) -> [DVec3; 3] {
        self.triangles[triangle].map(|i| self.points[i as usize])
    }
    /// Unnormalized. Its length is twice the area.
    pub fn cross(&self, triangle: usize) -> DVec3 {
        let [a, b, c] = self.corners(triangle);
        (b - a).cross(c - a)
    }
    pub fn normal(&self, triangle: usize) -> DVec3 {
        self.cross(triangle).normalize_or_zero()
    }
    pub fn bounds(&self) -> Option<Bounds> {
        Bounds::of(self.triangles.iter().flatten().map(|&i| self.points[i as usize]))
    }
    pub fn area(&self) -> f64 {
        (0..self.triangles.len()).map(|t| self.cross(t).length() * 0.5).sum()
    }
    /// Positive for a closed solid with outward faces.
    pub fn volume(&self) -> f64 {
        let origin = self.bounds().map_or(DVec3::ZERO, |b| b.center());
        (0..self.triangles.len())
            .map(|t| {
                let [a, b, c] = self.corners(t).map(|p| p - origin);
                a.dot(b.cross(c))
            })
            .sum::<f64>()
            / 6.
    }
    pub fn surface(&mut self, surface: Surface) -> u32 {
        self.surfaces.push(surface);
        self.surfaces.len() as u32 - 1
    }
    pub fn point(&mut self, p: DVec3) -> u32 {
        self.points.push(p);
        self.points.len() as u32 - 1
    }
    pub fn triangle(&mut self, corners: [u32; 3], surface: u32) {
        self.triangles.push(corners);
        self.owner.push(surface);
    }
    /// A convex planar polygon, counter-clockwise from outside.
    pub fn fan(&mut self, corners: &[u32], surface: u32) {
        for i in 1..corners.len().saturating_sub(1) {
            self.triangle([corners[0], corners[i], corners[i + 1]], surface);
        }
    }
    /// A mirrored transform also turns the triangles over.
    pub fn transform(&mut self, m: DAffine3) {
        for p in &mut self.points {
            *p = m.transform_point3(*p);
        }
        for way in self.surfaces.iter_mut().filter_map(|s| s.grain.as_mut()) {
            *way = (m.matrix3 * *way).normalize_or(*way);
        }
        if m.matrix3.determinant() < 0. {
            self.turn();
        }
    }
    /// Reverse every triangle.
    pub fn turn(&mut self) {
        for t in &mut self.triangles {
            t.swap(1, 2);
        }
    }
    /// Append without joining. Overlaps stay, so prefer `csg::union`.
    pub fn append(&mut self, other: &Self) {
        let (points, surfaces) = (self.points.len() as u32, self.surfaces.len() as u32);
        self.points.extend_from_slice(&other.points);
        self.surfaces.extend_from_slice(&other.surfaces);
        self.triangles.extend(other.triangles.iter().map(|t| t.map(|i| i + points)));
        self.owner.extend(other.owner.iter().map(|o| o + surfaces));
    }
    /// Merge equal points, then drop collapsed triangles, unused points and
    /// unused surfaces. Order is stable, so equal input gives equal output.
    pub fn weld(&mut self, tolerance: f64) {
        let cell = |p: DVec3| (p / tolerance.max(1e-12)).round().to_array().map(|x| x as i64);
        let mut seen: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
        let mut remap = Vec::with_capacity(self.points.len());
        let mut kept: Vec<DVec3> = vec![];
        for &p in &self.points {
            let c = cell(p);
            let mut found = None;
            'search: for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        let Some(list) = seen.get(&[c[0] + dx, c[1] + dy, c[2] + dz]) else { continue };
                        if let Some(&i) = list.iter().find(|&&i| kept[i as usize].distance(p) <= tolerance) {
                            found = Some(i);
                            break 'search;
                        }
                    }
                }
            }
            remap.push(found.unwrap_or_else(|| {
                kept.push(p);
                let i = kept.len() as u32 - 1;
                seen.entry(c).or_default().push(i);
                i
            }));
        }
        self.points = kept;
        for t in &mut self.triangles {
            *t = t.map(|i| remap[i as usize]);
        }
        self.retain(|_, [a, b, c]| a != b && b != c && a != c);
    }
    /// Keep some triangles, then compact points and surfaces.
    pub fn retain(&mut self, mut keep: impl FnMut(usize, [u32; 3]) -> bool) {
        let mut n = 0;
        for i in 0..self.triangles.len() {
            if keep(i, self.triangles[i]) {
                self.triangles[n] = self.triangles[i];
                self.owner[n] = self.owner[i];
                n += 1;
            }
        }
        self.triangles.truncate(n);
        self.owner.truncate(n);
        self.compact();
    }
    fn compact(&mut self) {
        let mut used = vec![u32::MAX; self.points.len()];
        let mut points = vec![];
        for t in &mut self.triangles {
            for i in t {
                let slot = &mut used[*i as usize];
                if *slot == u32::MAX {
                    *slot = points.len() as u32;
                    points.push(self.points[*i as usize]);
                }
                *i = *slot;
            }
        }
        self.points = points;
        let mut used = vec![false; self.surfaces.len()];
        for &o in &self.owner {
            used[o as usize] = true;
        }
        let mut map = vec![0; used.len()];
        let mut n = 0;
        for (i, &u) in used.iter().enumerate() {
            map[i] = n;
            n += u32::from(u);
        }
        for o in &mut self.owner {
            *o = map[*o as usize];
        }
        let mut i = 0;
        self.surfaces.retain(|_| {
            i += 1;
            used[i - 1]
        });
    }
    /// Every directed edge and the triangle that owns it. Later duplicates of a
    /// non-manifold edge are dropped, so check `closure` first when it matters.
    pub fn directed(&self) -> HashMap<(u32, u32), u32> {
        let mut out = HashMap::with_capacity(self.triangles.len() * 3);
        for (i, t) in self.triangles.iter().enumerate() {
            for k in 0..3 {
                out.entry((t[k], t[(k + 1) % 3])).or_insert(i as u32);
            }
        }
        out
    }
    pub fn closure(&self) -> Closure {
        let mut out = Closure {
            degenerate: (0..self.triangles.len()).filter(|&t| self.cross(t).length_squared() < 1e-24).count(),
            ..Closure::default()
        };
        for run in edges(&self.triangles).chunk_by(|p, q| (p.0, p.1) == (q.0, q.1)) {
            let up = run.iter().filter(|&&(a, _, h)| self.triangles[h as usize / 3][h as usize % 3] == a).count();
            let down = run.len() - up;
            out.shared += up.saturating_sub(1) + down.saturating_sub(1);
            // An edge from a point to itself is its own way back.
            out.open += usize::from((up == 0 || down == 0) && run[0].0 != run[0].1);
        }
        out
    }
    /// Separate connected shells, in order of their first triangle.
    pub fn shells(&self) -> Vec<Vec<u32>> {
        let mut root: Vec<u32> = (0..self.points.len() as u32).collect();
        fn find(root: &mut [u32], mut i: u32) -> u32 {
            while root[i as usize] != i {
                root[i as usize] = root[root[i as usize] as usize];
                i = root[i as usize];
            }
            i
        }
        for t in &self.triangles {
            let a = find(&mut root, t[0]);
            for &j in &t[1..] {
                let b = find(&mut root, j);
                let (lo, hi) = (a.min(b), a.max(b));
                root[hi as usize] = lo;
            }
        }
        let mut groups: BTreeMap<u32, usize> = BTreeMap::new();
        let mut out: Vec<Vec<u32>> = vec![];
        for (i, t) in self.triangles.iter().enumerate() {
            let r = find(&mut root, t[0]);
            let slot = *groups.entry(r).or_insert_with(|| {
                out.push(vec![]);
                out.len() - 1
            });
            out[slot].push(i as u32);
        }
        out
    }
    /// Reject anything later steps cannot trust.
    pub fn validate(&self) -> Result<()> {
        if self.triangles.len() > MAX_TRIANGLES {
            return Err(Fault::new(
                "too_many_triangles",
                format!("{} triangles is over the limit of {MAX_TRIANGLES} for one solid.", self.triangles.len()),
            )
            .fix("Lower `segments`, or split the shape into parts."));
        }
        if self.owner.len() != self.triangles.len()
            || self.owner.iter().any(|&o| o as usize >= self.surfaces.len())
            || self.triangles.iter().flatten().any(|&i| i as usize >= self.points.len())
        {
            return Err(Fault::new("invalid_solid", "A triangle refers to a missing point or surface."));
        }
        if self.points.iter().any(|p| !p.is_finite() || p.abs().max_element() > MAX_COORDINATE) {
            return Err(Fault::new(
                "coordinate_range",
                format!("A point is not finite or is more than {MAX_COORDINATE} m from the origin."),
            )
            .fix("Recipes use metres. For millimetres use `mm(12)`."));
        }
        Ok(())
    }
}

/// Rotation taking +Y to `axis`, with a stable choice of the other two axes.
pub fn basis(axis: DVec3) -> DMat3 {
    let y = axis.normalize_or(DVec3::Y);
    let hint = if y.x.abs() < 0.9 { DVec3::X } else { DVec3::Z };
    let z = hint.cross(y).normalize();
    let x = y.cross(z);
    DMat3::from_cols(x, y, z)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tetra() -> Solid {
        let mut s = Solid::default();
        let side = s.surface(Surface::new("side", SurfaceKind::Flat));
        for p in [DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Z] {
            s.point(p);
        }
        for t in [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]] {
            s.triangle(t, side);
        }
        s
    }
    #[test]
    fn a_tetrahedron_is_closed_and_has_volume() {
        let mut s = tetra();
        assert!(s.closure().is_closed());
        assert!((s.volume() - 1. / 6.).abs() < 1e-12);
        s.transform(DAffine3::from_scale(DVec3::new(-2., 1., 1.)));
        assert!((s.volume() - 1. / 3.).abs() < 1e-12);
        s.validate().unwrap();
    }
    #[test]
    fn welding_joins_a_triangle_soup() {
        let s = tetra();
        let mut soup = Solid { surfaces: s.surfaces.clone(), ..Solid::default() };
        for t in 0..4 {
            let corners = s.corners(t).map(|p| soup.point(p));
            soup.triangle(corners, 0);
        }
        assert_eq!(soup.closure().open, 12);
        soup.weld(WELD);
        assert_eq!((soup.points.len(), soup.closure()), (4, Closure::default()));
    }
    #[test]
    fn shells_split_and_compaction_drops_unused_surfaces() {
        let mut s = tetra();
        let mut far = tetra();
        far.surfaces[0].name = "far".into();
        far.transform(DAffine3::from_translation(DVec3::splat(3.)));
        s.append(&far);
        let shells = s.shells();
        assert_eq!(shells.iter().map(Vec::len).collect::<Vec<_>>(), [4, 4]);
        s.retain(|t, _| t >= 4);
        assert_eq!((s.points.len(), s.surfaces.len(), s.surfaces[0].name.as_str()), (4, 1, "far"));
    }
    #[test]
    fn surface_names_answer_by_segment() {
        let s = Surface::new("bore.side", SurfaceKind::Curved);
        assert!(s.answers("side") && s.answers("bore") && s.answers("bore.side"));
        assert!(!s.answers("ide") && !s.answers("bor"));
    }
    #[test]
    fn edges_are_counted_right_in_any_heap_of_triangles() {
        let mut x = 9u32;
        let mut roll = |n: u32| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 8) % n
        };
        for round in 0..400 {
            let points = 3 + round % 9;
            let mut s = Solid { points: (0..points).map(|i| DVec3::new(f64::from(i), f64::from(i * i), 0.)).collect(), ..Solid::default() };
            // Now and then the same corner twice, or the same triangle again.
            s.triangles = (0..roll(20)).map(|_| [roll(points), roll(points), roll(points)]).collect();
            let mut plain: Vec<(u32, u32)> = s.triangles.iter().flat_map(|&[a, b, c]| [(a, b), (b, c), (c, a)]).collect();
            let mut all: Vec<_> = plain.iter().zip(0..).map(|(&(a, b), h)| (a.min(b), a.max(b), h)).collect();
            all.sort_unstable();
            assert_eq!(edges(&s.triangles), all);
            plain.sort_unstable();
            let uses = plain.len();
            plain.dedup();
            let open = plain.iter().filter(|(a, b)| !plain.contains(&(*b, *a))).count();
            let c = s.closure();
            assert_eq!((c.open, c.shared), (open, uses - plain.len()), "{:?}", s.triangles);
        }
    }
    #[test]
    fn a_basis_is_a_right_handed_rotation() {
        for axis in [DVec3::X, DVec3::Y, -DVec3::Y, DVec3::Z, DVec3::new(1., 2., -3.)] {
            let m = basis(axis);
            assert!((m.determinant() - 1.).abs() < 1e-12);
            assert!((m * DVec3::Y - axis.normalize()).length() < 1e-12);
        }
        assert!((basis(DVec3::Y) - DMat3::IDENTITY).to_cols_array().iter().all(|x| x.abs() < 1e-12));
    }
}
