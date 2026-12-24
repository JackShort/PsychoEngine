//! Squared errors that know about attributes, after Hoppe, "New Quadric Metric
//! for Simplifying Meshes with Appearance Attributes" (1999). Over the plane
//! of a triangle every attribute is a linear function of the place. Around one
//! corner of the surface the functions of all its triangles add up, and for
//! any place the best value of the attribute follows, with what it costs.
use glam::{DMat3, DVec3};

/// `x.a.x - 2 b.x + c`, for the squared distance to planes and to the
/// functions of attributes alike.
#[derive(Clone, Copy, Debug)]
pub struct Quadric {
    pub a: DMat3,
    pub b: DVec3,
    pub c: f64,
}
impl Default for Quadric {
    fn default() -> Self {
        Self { a: DMat3::ZERO, b: DVec3::ZERO, c: 0. }
    }
}
impl Quadric {
    pub fn plane(n: DVec3, p: DVec3, weight: f64) -> Self {
        Self::function(n, -n.dot(p), weight)
    }
    /// The square of `g.x + d`.
    pub fn function(g: DVec3, d: f64, weight: f64) -> Self {
        let m = g * weight;
        Self { a: DMat3::from_cols(m * g.x, m * g.y, m * g.z), b: -m * d, c: weight * d * d }
    }
    pub fn point(p: DVec3, weight: f64) -> Self {
        Self { a: DMat3::from_diagonal(DVec3::splat(weight)), b: p * weight, c: weight * p.length_squared() }
    }
    pub fn add(&mut self, o: &Self) {
        self.a += o.a;
        self.b += o.b;
        self.c += o.c;
    }
    pub fn at(&self, p: DVec3) -> f64 {
        (p.dot(self.a * p) - 2. * p.dot(self.b) + self.c).max(0.)
    }
    pub fn best(&self) -> Option<DVec3> {
        let size = self.a.col(0).x + self.a.col(1).y + self.a.col(2).z;
        (self.a.determinant() > 1e-7 * size * size * size).then(|| self.a.inverse() * self.b).filter(|p| p.is_finite())
    }
}

/// The attributes at one corner of the surface. Zero everywhere needs no
/// entry, so skin weights cost nothing for joints that are far away.
#[derive(Clone, Debug, Default)]
pub struct Values {
    /// The number of the attribute, and its summed slope and offset.
    pub sums: Vec<(u32, DVec3, f64)>,
    /// What the squares of the functions add up to.
    pub squares: Quadric,
    pub weight: f64,
}
impl Values {
    pub fn add(&mut self, id: u32, g: DVec3, d: f64, weight: f64) {
        self.squares.add(&Quadric::function(g, d, weight));
        match self.sums.binary_search_by_key(&id, |s| s.0) {
            Ok(i) => {
                self.sums[i].1 += g * weight;
                self.sums[i].2 += d * weight;
            }
            Err(i) => self.sums.insert(i, (id, g * weight, d * weight)),
        }
    }
    pub fn join(&mut self, o: &Self) {
        self.squares.add(&o.squares);
        self.weight += o.weight;
        for &(id, g, d) in &o.sums {
            match self.sums.binary_search_by_key(&id, |s| s.0) {
                Ok(i) => {
                    self.sums[i].1 += g;
                    self.sums[i].2 += d;
                }
                Err(i) => self.sums.insert(i, (id, g, d)),
            }
        }
    }
    /// The cost of a place when every attribute takes its best value there.
    pub fn quadric(&self) -> Quadric {
        let mut out = self.squares;
        if self.weight > 0. {
            for &(_, g, d) in &self.sums {
                let less = Quadric::function(g, d, 1. / self.weight);
                out.a -= less.a;
                out.b -= less.b;
                out.c -= less.c;
            }
        }
        out
    }
    /// The best values at a place.
    pub fn values(&self, p: DVec3) -> impl Iterator<Item = (u32, f64)> + '_ {
        let weight = self.weight.max(1e-300);
        self.sums.iter().map(move |&(id, g, d)| (id, (g.dot(p) + d) / weight))
    }
}

/// How an attribute with these values at the corners changes over a triangle.
pub fn slope([a, b, c]: [DVec3; 3], n: DVec3, [x, y, z]: [f64; 3]) -> (DVec3, f64) {
    let whole = n.length_squared();
    // The gradient of each corner's share of the triangle.
    let g = (n.cross(c - b) * x + n.cross(a - c) * y + n.cross(b - a) * z) / whole;
    (g, x - g.dot(a))
}
