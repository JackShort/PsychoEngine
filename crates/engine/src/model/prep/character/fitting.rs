//! Inspect real deformed triangles at a requested animation time. Bounds
//! accelerate candidate retrieval, but only a proper surface crossing counts.
//! Contained meshes, grazing contact and coplanar layers need separate review.
use super::*;

const EPS: f32 = 1e-6;
const MAX_VISITS: usize = 8_000_000;
const MAX_TESTS: usize = 2_000_000;

#[derive(Clone, Copy)]
struct Face {
    p: [Vec3; 3],
    piece: usize,
    index: usize,
    lo: Vec3,
    hi: Vec3,
}
impl Face {
    fn new(p: [Vec3; 3], piece: usize, index: usize) -> Self {
        Self {
            lo: p[0].min(p[1]).min(p[2]),
            hi: p[0].max(p[1]).max(p[2]),
            p,
            piece,
            index,
        }
    }
    fn overlaps(&self, a: Vec3, b: Vec3) -> bool {
        self.hi.cmpge(a).all() && self.lo.cmple(b).all()
    }
    fn segment(&self, u: Vec3, v: Vec3) -> Option<Vec3> {
        let [a, b, c] = self.p;
        let x = b - a;
        let y = c - a;
        let n = x.cross(y);
        let tolerance = EPS * n.length();
        let (h, k) = (n.dot(u - a), n.dot(v - a));
        if !((h > tolerance && k < -tolerance) || (h < -tolerance && k > tolerance)) {
            return None;
        }
        let p = u.lerp(v, h / (h - k));
        let i = (p - a).cross(y).dot(n);
        let j = x.cross(p - a).dot(n);
        let area = n.length_squared();
        if i > EPS * area && j > EPS * area && i + j < (1. - EPS) * area {
            Some(p)
        } else {
            None
        }
    }
    fn crosses(&self, other: &Self) -> Option<Vec3> {
        if !self.overlaps(other.lo, other.hi) {
            return None;
        }
        for k in 0..3 {
            let next = (k + 1) % 3;
            if let Some(p) = self
                .segment(other.p[k], other.p[next])
                .or_else(|| other.segment(self.p[k], self.p[next]))
            {
                return Some(p);
            }
        }
        None
    }
}

struct Tree {
    lo: Vec3,
    hi: Vec3,
    range: std::ops::Range<usize>,
    children: Option<Box<[Tree; 2]>>,
}
impl Tree {
    fn build(faces: &mut [Face], offset: usize) -> Self {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = -lo;
        for tri in faces.iter() {
            lo = lo.min(tri.lo);
            hi = hi.max(tri.hi);
        }
        let children = if faces.len() <= 8 {
            None
        } else {
            let mid = faces.len() / 2;
            let span = hi - lo;
            let axis = if span.x >= span.y && span.x >= span.z {
                0
            } else if span.y >= span.z {
                1
            } else {
                2
            };
            let center = |v: &Face| v.lo[axis] + v.hi[axis];
            faces.select_nth_unstable_by(mid, |a, b| {
                center(a).total_cmp(&center(b)).then(a.index.cmp(&b.index))
            });
            let (a, b) = faces.split_at_mut(mid);
            Some(Box::new([
                Self::build(a, offset),
                Self::build(b, offset + mid),
            ]))
        };
        Self {
            lo,
            hi,
            range: offset..offset + faces.len(),
            children,
        }
    }
    fn visit(&self, faces: &[Face], probe: &Face, result: &mut Counter, budget: &mut Budget) {
        if budget.exhausted() {
            return;
        }
        budget.visits -= 1;
        if !probe.overlaps(self.lo, self.hi) {
            return;
        }
        if let Some(children) = &self.children {
            for c in children.iter() {
                c.visit(faces, probe, result, budget);
            }
        } else {
            for body in &faces[self.range.clone()] {
                if budget.exhausted() {
                    return;
                }
                budget.tests -= 1;
                if let Some(p) = body.crosses(probe) {
                    result.pairs += 1;
                    if result.examples.len() < 8 {
                        result.examples.push(json!({"bodyPiece":body.piece,"bodyTriangle":body.index,
                            "partPiece":probe.piece,"partTriangle":probe.index,"position":p.to_array()}));
                    }
                }
            }
        }
    }
}
struct Budget {
    visits: usize,
    tests: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            visits: MAX_VISITS,
            tests: MAX_TESTS,
        }
    }
}
impl Budget {
    fn exhausted(&self) -> bool {
        self.visits == 0 || self.tests == 0
    }
}
#[derive(Default)]
struct Counter {
    pairs: usize,
    examples: Vec<Value>,
}

fn index_body(
    data: &Imported,
    pose: &Pose,
    fine: bool,
    body: &BTreeSet<usize>,
) -> Result<(Tree, Vec<Face>)> {
    let mut faces = vec![];
    anatomy::triangles(data, pose, fine, body, |i, p| {
        faces.push(Face::new(p, i, faces.len()));
    })?;
    let tree = Tree::build(&mut faces, 0);
    Ok((tree, faces))
}

/// Explicit per-option thresholds gate ordered fallback in both streams.
/// Each candidate must stand on its own. A separate slot may be detached
/// later, so its hidden regions cannot affect the candidate's acceptance.
#[derive(Default)]
pub(super) struct Trials {
    budget: Budget,
    triangles: usize,
}
impl Trials {
    pub(super) fn check(
        &mut self,
        data: &Imported,
        rest: &Pose,
        hidden: &BTreeSet<usize>,
        levels: &[[RawPiece; 2]],
        socket: Option<(&Pose, usize)>,
        limit: usize,
    ) -> Result<Value> {
        ensure!(
            limit <= 500_000,
            "maxCrossingTriangles cannot exceed 500,000"
        );
        let visible = (0..data.model.pieces.len())
            .filter(|i| !hidden.contains(i))
            .collect::<BTreeSet<_>>();
        let xf = correction(&data.model);
        let mut report = json!({"limit":limit});
        for (k, key) in ["coarse", "fine"].into_iter().enumerate() {
            let fine = k == 1;
            self.triangles += visible
                .iter()
                .map(|i| geometry(data, fine, *i).1.len() / 3)
                .sum::<usize>()
                + levels
                    .iter()
                    .map(|pair| pair[k].indices.len() / 3)
                    .sum::<usize>();
            ensure!(
                self.triangles <= 4_000_000 && !self.budget.exhausted(),
                "assembly bind fit budget exhausted. Reduce trial geometry or candidates"
            );
            let (tree, faces) = index_body(data, rest, fine, &visible)?;
            let mut result = Counter::default();
            let mut crossing = 0;
            let mut count = 0;
            for (i, pair) in levels.iter().enumerate() {
                let raw = &pair[k];
                let piece = Piece {
                    skin: raw.skin,
                    node: socket.map(|v| v.1).or(raw.node),
                    ..Default::default()
                };
                // A modular face still has its donor's target indices here.
                // Its child frame will be the identity under this socket.
                let weights = socket.map_or(rest, |v| v.0);
                let mut points = Vec::with_capacity(raw.vertices.len());
                for (j, v) in raw.vertices.iter().enumerate() {
                    let p = model_point(xf, &piece, rest, v, raw.position(j, weights));
                    ensure!(p.is_finite(), "nonfinite {key} part vertex");
                    points.push(p);
                }
                for tri in raw.indices.chunks_exact(3) {
                    let p = [tri[0], tri[1], tri[2]].map(|x| points[x as usize]);
                    let before = result.pairs;
                    tree.visit(
                        &faces,
                        &Face::new(p, i, count),
                        &mut result,
                        &mut self.budget,
                    );
                    ensure!(
                        !self.budget.exhausted(),
                        "assembly bind fit budget exhausted. Reduce trial geometry or candidates"
                    );
                    count += 1;
                    if result.pairs != before {
                        crossing += 1;
                        ensure!(
                            crossing <= limit,
                            "{key} bind pose exceeds {limit} crossing part triangles against the visible body"
                        );
                    }
                }
            }
            report[key] = json!({"testedPartTriangles":count,"bodyTriangles":faces.len(),
                "crossingPartTriangles":crossing,"crossingPairs":result.pairs});
        }
        Ok(report)
    }
}

pub(super) fn check(data: &Imported, c: &Character, pose: &Pose, fine: bool) -> Result<Vec<Value>> {
    if c.parts.is_empty() {
        return Ok(vec![]);
    }
    let body = c.body_pieces.iter().flatten().copied().collect();
    let (tree, faces) = index_body(data, pose, fine, &body)?;
    let mut rows = vec![];
    let mut budget = Budget::default();
    for (slot, part) in &c.parts {
        let mut result = Counter::default();
        let start = budget.tests;
        let mut count = 0;
        let mut crossing = 0;
        let pieces = part.pieces.iter().copied().collect();
        if !budget.exhausted() {
            anatomy::triangles(data, pose, fine, &pieces, |i, p| {
                if budget.exhausted() {
                    return;
                }
                let previous = result.pairs;
                tree.visit(&faces, &Face::new(p, i, count), &mut result, &mut budget);
                count += 1;
                if result.pairs != previous {
                    crossing += 1
                }
            })?;
        }
        let complete = !budget.exhausted();
        rows.push(json!({"slot":slot,"asset":part.choice.asset,"complete":complete,
            "method":"properEdgeTriangleCrossing","bodyTriangles":faces.len(),"testedPartTriangles":count,
            "candidatePairs":start-budget.tests,"crossingPairs":result.pairs,"crossingPartTriangles":crossing,
            "examples":result.examples}));
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_crossings_are_two_sided_and_exclude_touches_and_coplanar_layers() {
        let b = Face::new([Vec3::ZERO, Vec3::X, Vec3::Y], 0, 0);
        let c = Vec3::new(0.3, 0.2, 0.);
        let p = Face::new([c - Vec3::Z, c + Vec3::Z, Vec3::Y], 1, 1);
        assert!(b.crosses(&p).unwrap().abs_diff_eq(c, 1e-5));
        assert!(p.crosses(&b).is_some());
        assert!(b.crosses(&b).is_none());
        assert!(
            b.crosses(&Face::new([c, c + Vec3::Z, Vec3::Y], 1, 2))
                .is_none()
        );
    }
}
