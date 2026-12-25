//! A closed triangle mesh that can be edited in place: split, collapse and
//! flip an edge. Every edge keeps exactly two faces throughout, so a mesh
//! that goes in closed and manifold comes out that way.
//!
//! Half edge `3t + k` runs from corner `k` of triangle `t` to the next one.
use glam::DVec3;

const NONE: u32 = u32::MAX;

#[derive(Clone, Default)]
pub struct Web {
    pub points: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
    twin: Vec<u32>,
    /// One half edge that leaves each vertex, or none for a removed vertex.
    out: Vec<u32>,
    /// Edges that must stay where they are, by half edge.
    pub fixed: Vec<bool>,
    alive: usize,
}

#[inline]
pub fn next(h: u32) -> u32 {
    if h % 3 == 2 { h - 2 } else { h + 1 }
}
#[inline]
pub fn prev(h: u32) -> u32 {
    if h.is_multiple_of(3) { h + 2 } else { h - 1 }
}

pub struct Around<'a> {
    web: &'a Web,
    start: u32,
    at: u32,
}
impl Iterator for Around<'_> {
    type Item = u32;
    #[inline]
    fn next(&mut self) -> Option<u32> {
        let h = self.at;
        if h == NONE {
            return None;
        }
        self.at = self.web.twin(prev(h));
        if self.at == self.start {
            self.at = NONE;
        }
        Some(h)
    }
}

impl Web {
    /// None if some edge does not have two faces in opposite directions.
    pub fn new(points: Vec<DVec3>, triangles: Vec<[u32; 3]>) -> Option<Self> {
        let mut edges: Vec<(u64, u32)> = Vec::with_capacity(triangles.len() * 3);
        for (t, c) in triangles.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (c[k], c[(k + 1) % 3]);
                edges.push((u64::from(a.min(b)) << 32 | u64::from(a.max(b)), (t * 3 + k) as u32));
            }
        }
        edges.sort_unstable();
        let mut twin = vec![NONE; edges.len()];
        for pair in edges.chunk_by(|a, b| a.0 == b.0) {
            let [(_, a), (_, b)] = *pair else { return None };
            if triangles[a as usize / 3][a as usize % 3] == triangles[b as usize / 3][b as usize % 3] {
                return None;
            }
            (twin[a as usize], twin[b as usize]) = (b, a);
        }
        let mut out = vec![NONE; points.len()];
        for h in 0..twin.len() {
            let v = &mut out[triangles[h / 3][h % 3] as usize];
            if *v == NONE {
                *v = h as u32;
            }
        }
        let alive = triangles.len();
        let fixed = vec![false; twin.len()];
        let web = Self { points, triangles, twin, out, fixed, alive };
        // A vertex where two sheets only touch has more faces than one ring.
        let mut faces = vec![0u32; web.points.len()];
        web.triangles.iter().flatten().for_each(|&v| faces[v as usize] += 1);
        let whole = (0..web.points.len()).all(|v| faces[v] == 0 || web.around(v as u32).take(faces[v] as usize + 1).count() as u32 == faces[v]);
        whole.then_some(web)
    }
    pub fn len(&self) -> usize {
        self.alive
    }
    #[inline]
    pub fn is_live(&self, t: u32) -> bool {
        self.triangles[t as usize][0] != NONE
    }
    pub fn halves(&self) -> u32 {
        self.twin.len() as u32
    }
    #[inline]
    pub fn from(&self, h: u32) -> u32 {
        self.triangles[h as usize / 3][h as usize % 3]
    }
    #[inline]
    pub fn to(&self, h: u32) -> u32 {
        self.from(next(h))
    }
    #[inline]
    pub fn twin(&self, h: u32) -> u32 {
        self.twin[h as usize]
    }
    #[inline]
    pub fn point(&self, v: u32) -> DVec3 {
        self.points[v as usize]
    }
    #[inline]
    pub fn length(&self, h: u32) -> f64 {
        self.point(self.from(h)).distance(self.point(self.to(h)))
    }
    pub fn uses(&self, v: u32) -> bool {
        self.out[v as usize] != NONE
    }
    /// Half edges that leave a vertex, in order around it.
    #[inline]
    pub fn around(&self, v: u32) -> Around<'_> {
        let start = self.out[v as usize];
        Around { web: self, start, at: start }
    }
    /// The same as a list, for changing the mesh on the way.
    pub fn ring(&self, v: u32) -> Vec<u32> {
        self.around(v).collect()
    }
    /// Twice the area, along the normal.
    #[inline]
    pub fn cross(&self, t: u32) -> DVec3 {
        let [a, b, c] = self.triangles[t as usize].map(|v| self.point(v));
        (b - a).cross(c - a)
    }
    pub fn hold(&mut self, h: u32) {
        let t = self.twin(h);
        self.fixed[h as usize] = true;
        self.fixed[t as usize] = true;
    }
    /// How many fixed edges meet at a vertex.
    pub fn held(&self, v: u32) -> usize {
        self.around(v).filter(|&h| self.fixed[h as usize]).count()
    }
    fn join(&mut self, a: u32, b: u32) {
        self.twin[a as usize] = b;
        self.twin[b as usize] = a;
        let fixed = self.fixed[a as usize] || self.fixed[b as usize];
        self.fixed[a as usize] = fixed;
        self.fixed[b as usize] = fixed;
    }
    fn set(&mut self, t: u32, corners: [u32; 3]) {
        self.triangles[t as usize] = corners;
        for (k, v) in corners.into_iter().enumerate() {
            self.out[v as usize] = t * 3 + k as u32;
        }
    }
    fn add(&mut self) -> u32 {
        self.triangles.push([0; 3]);
        self.twin.extend([NONE; 3]);
        self.fixed.extend([false; 3]);
        self.alive += 1;
        self.triangles.len() as u32 - 1
    }

    /// Put a vertex on an edge. Returns its number.
    pub fn split(&mut self, h: u32, at: DVec3) -> u32 {
        let g = self.twin(h);
        let (a, b, c, d) = (self.from(h), self.from(g), self.from(prev(h)), self.from(prev(g)));
        let fixed = self.fixed[h as usize];
        let (bc, ad) = (self.twin(next(h)), self.twin(next(g)));
        let (ca, db) = (self.twin(prev(h)), self.twin(prev(g)));
        let keep = [next(h), prev(h), next(g), prev(g)].map(|e| self.fixed[e as usize]);
        let m = self.points.len() as u32;
        self.points.push(at);
        self.out.push(NONE);
        let (t, s) = (h / 3, g / 3);
        let (u, w) = (self.add(), self.add());
        // t = a m c, u = m b c, s = b m d, w = m a d
        self.set(t, [a, m, c]);
        self.set(u, [m, b, c]);
        self.set(s, [b, m, d]);
        self.set(w, [m, a, d]);
        for e in [t, u, s, w].into_iter().flat_map(|x| [x * 3, x * 3 + 1, x * 3 + 2]) {
            self.fixed[e as usize] = false;
        }
        for (e, on) in [(u * 3 + 1, keep[0]), (t * 3 + 2, keep[1]), (w * 3 + 1, keep[2]), (s * 3 + 2, keep[3])] {
            self.fixed[e as usize] = on;
        }
        self.fixed[t as usize * 3] = fixed;
        self.fixed[u as usize * 3] = fixed;
        self.join(t * 3, w * 3);
        self.join(u * 3, s * 3);
        self.join(t * 3 + 1, u * 3 + 2);
        self.join(s * 3 + 1, w * 3 + 2);
        self.join(u * 3 + 1, bc);
        self.join(t * 3 + 2, ca);
        self.join(w * 3 + 1, ad);
        self.join(s * 3 + 2, db);
        m
    }

    /// True when removing the end of `h` leaves a closed manifold.
    pub fn may_collapse(&self, h: u32) -> bool {
        let g = self.twin(h);
        let (a, b, c, d) = (self.from(h), self.from(g), self.from(prev(h)), self.from(prev(g)));
        if c == d || self.alive <= 4 {
            return false;
        }
        let shared = self.around(b).map(|e| self.to(e)).filter(|&v| self.around(a).any(|e| self.to(e) == v)).count();
        shared == 2 && self.degree(c) > 3 && self.degree(d) > 3
    }
    pub fn degree(&self, v: u32) -> usize {
        self.around(v).count()
    }
    /// Pull the end of `h` into its start and put that at `at`.
    pub fn collapse(&mut self, h: u32, at: DVec3) {
        let g = self.twin(h);
        let (a, b, c, d) = (self.from(h), self.from(g), self.from(prev(h)), self.from(prev(g)));
        for e in self.ring(b) {
            self.triangles[e as usize / 3][e as usize % 3] = a;
        }
        let pairs = [(self.twin(next(h)), self.twin(prev(h))), (self.twin(next(g)), self.twin(prev(g)))];
        // The two edges that become one stay fixed if either was.
        for (e, f) in pairs {
            self.join(e, f);
        }
        for t in [h / 3, g / 3] {
            self.triangles[t as usize] = [NONE; 3];
            for e in t * 3..t * 3 + 3 {
                self.twin[e as usize] = NONE;
                self.fixed[e as usize] = false;
            }
        }
        self.alive -= 2;
        self.points[a as usize] = at;
        self.out[b as usize] = NONE;
        // `pairs` run b-c / a-c and a-d / b-d seen from the other side.
        for (e, f) in pairs {
            for e in [e, f] {
                let v = self.from(e);
                self.out[v as usize] = e;
            }
        }
        debug_assert!([a, c, d].iter().all(|&v| self.uses(v)));
    }

    /// Turn an edge to join the two corners across it.
    pub fn may_flip(&self, h: u32) -> bool {
        let g = self.twin(h);
        let (a, b, c, d) = (self.from(h), self.from(g), self.from(prev(h)), self.from(prev(g)));
        !self.fixed[h as usize]
            && c != d
            && self.degree(a) > 3
            && self.degree(b) > 3
            && self.around(c).all(|e| self.to(e) != d)
    }
    pub fn flip(&mut self, h: u32) {
        let g = self.twin(h);
        let (a, b, c, d) = (self.from(h), self.from(g), self.from(prev(h)), self.from(prev(g)));
        let sides = [next(h), prev(h), next(g), prev(g)];
        let ([bc, ca, ad, db], keep) = (sides.map(|e| self.twin(e)), sides.map(|e| self.fixed[e as usize]));
        let (t, s) = (h / 3, g / 3);
        self.set(t, [d, b, c]);
        self.set(s, [c, a, d]);
        for e in [t * 3, t * 3 + 1, t * 3 + 2, s * 3, s * 3 + 1, s * 3 + 2] {
            self.fixed[e as usize] = false;
        }
        for (e, other, on) in [(t * 3 + 1, bc, keep[0]), (s * 3, ca, keep[1]), (s * 3 + 1, ad, keep[2]), (t * 3, db, keep[3])] {
            self.fixed[e as usize] = on;
            self.join(e, other);
        }
        self.join(t * 3 + 2, s * 3 + 2);
    }

    /// The live points and triangles, renumbered in order of use.
    pub fn finish(self) -> (Vec<DVec3>, Vec<[u32; 3]>) {
        let mut number = vec![NONE; self.points.len()];
        let mut points = vec![];
        let live = self.triangles.into_iter().filter(|t| t[0] != NONE);
        let triangles = live
            .map(|t| {
                t.map(|v| {
                    let n = &mut number[v as usize];
                    if *n == NONE {
                        *n = points.len() as u32;
                        points.push(self.points[v as usize]);
                    }
                    *n
                })
            })
            .collect();
        (points, triangles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// An octahedron.
    fn gem() -> Web {
        let points = [DVec3::X, DVec3::Y, DVec3::Z, -DVec3::X, -DVec3::Y, -DVec3::Z].to_vec();
        let t = vec![[0, 1, 2], [1, 3, 2], [3, 4, 2], [4, 0, 2], [1, 0, 5], [3, 1, 5], [4, 3, 5], [0, 4, 5]];
        Web::new(points, t).unwrap()
    }
    fn sound(w: &Web) {
        for h in 0..w.halves() {
            if w.is_live(h / 3) {
                let g = w.twin(h);
                assert_eq!((w.twin(g), w.from(g), w.to(g)), (h, w.to(h), w.from(h)));
                assert_eq!(w.fixed[h as usize], w.fixed[g as usize]);
            }
        }
        let faces: usize = (0..w.points.len() as u32).map(|v| w.degree(v)).sum();
        assert_eq!(faces, w.len() * 3);
        let (p, t) = w.clone().finish();
        assert!(Web::new(p, t).is_some());
    }
    #[test]
    fn edits_keep_the_mesh_sound() {
        let mut w = gem();
        w.hold(0);
        for h in [0, 7, 13, 20, 26, 31] {
            let at = (w.point(w.from(h)) + w.point(w.to(h))) * 0.5;
            w.split(h, at);
            sound(&w);
        }
        assert_eq!(w.len(), 20);
        assert_eq!((0..w.halves()).filter(|&h| w.fixed[h as usize]).count(), 4, "one fixed edge became two");
        let flips = (0..w.halves()).filter(|&h| w.may_flip(h)).count();
        assert!(flips > 10);
        for h in 0..w.halves() {
            if w.may_flip(h) {
                w.flip(h);
                sound(&w);
            }
        }
        let mut count = 0;
        for h in 0..w.halves() {
            if w.is_live(h / 3) && w.may_collapse(h) {
                w.collapse(h, w.point(w.from(h)));
                sound(&w);
                count += 1;
            }
        }
        assert!(count > 4);
    }
    #[test]
    fn a_hole_or_a_pinched_point_is_refused() {
        let w = gem();
        assert!(Web::new(w.points.clone(), w.triangles[1..].to_vec()).is_none());
        // Two gems that share one point.
        let mut points = w.points.clone();
        points.extend(w.points.iter().map(|p| *p + DVec3::X * 2.));
        let mut t = w.triangles.clone();
        t.extend(w.triangles.iter().map(|t| t.map(|v| if v == 3 { 0 } else { v + 6 })));
        assert!(Web::new(points, t).is_none());
    }
}
