//! Independent inspection of the actual cooked UVs, including imported
//! layouts. Positions and UVs are compared in bind space, before repetition.
use super::*;
use std::collections::HashMap;
const EDGE: f64 = atlas::EDGE as f64;
const MAX_PAIRS: usize = 16_384;
const MAX_WORK: u64 = 32_000_000;

struct Triangle {
    piece: usize,
    layer: Option<u32>,
    xyz: [Vec3; 3],
    uv: [Vec2; 3],
    lo: Vec2,
    hi: Vec2,
    area: f64,
    projected: f64,
    chart: usize,
}
impl Triangle {
    fn new(piece: usize, layer: Option<u32>, xyz: [Vec3; 3], uv: [Vec2; 3]) -> Self {
        let [x, y, z] = xyz;
        let [a, b, c] = uv;
        let lo = a.min(b).min(c);
        let hi = a.max(b).max(c);
        let area = (y - x).cross(z - x).length() as f64 * 0.5;
        let projected = (b.as_dvec2() - a.as_dvec2())
            .perp_dot(c.as_dvec2() - a.as_dvec2())
            .abs()
            * 0.5;
        Self {
            piece,
            layer,
            xyz,
            uv,
            lo,
            hi,
            area,
            projected,
            chart: 0,
        }
    }
    fn raw(id: usize, data: &Imported, fine: bool, pose: &Pose, out: &mut Vec<Self>) {
        let part = &data.model.pieces[id];
        let m = correction(&data.model);
        let (g, indices) = geometry(data, fine, id);
        for tri in indices.chunks_exact(3) {
            let vertices = [tri[0], tri[1], tri[2]].map(|i| &g.vertices[i as usize]);
            let xyz = [tri[0], tri[1], tri[2]].map(|i| {
                model_point(
                    m,
                    part,
                    pose,
                    &g.vertices[i as usize],
                    part.deformed(g, fine, i, pose).0,
                )
            });
            let uv = vertices.map(|v| Vec2::from_array(v.uv));
            out.push(Self::new(id, part.material.texture, xyz, uv));
        }
    }
    fn outside(&self) -> bool {
        self.lo.min_element() < 0. || self.hi.max_element() > 1.
    }
    fn row(&self, id: usize) -> Value {
        json!({"face":id,"piece":self.piece,"chart":self.chart,"uv":self.uv.map(|v|v.to_array())})
    }
}
struct Island {
    lo: Vec2,
    hi: Vec2,
    area: f64,
    projected: f64,
    faces: usize,
    outside: usize,
    overlaps: usize,
    first: usize,
}
impl Island {
    fn new(first: usize) -> Self {
        Self {
            lo: Vec2::splat(f32::MAX),
            hi: Vec2::splat(-f32::MAX),
            area: 0.,
            projected: 0.,
            faces: 0,
            outside: 0,
            overlaps: 0,
            first,
        }
    }
    fn collect(&mut self, t: &Triangle) {
        self.lo = self.lo.min(t.lo);
        self.hi = self.hi.max(t.hi);
        self.area += t.area;
        self.projected += t.projected;
        self.faces += 1;
        self.outside += usize::from(t.outside());
    }
    fn border(&self) -> f64 {
        self.lo.min_element().min(1. - self.hi.max_element()) as f64 * EDGE
    }
    fn row(&self, id: usize, faces: &[Triangle]) -> Value {
        let d = self.hi - self.lo;
        let f = &faces[self.first];
        json!({"index":id,"piece":f.piece,"texture":f.layer,"firstTriangle":self.first,"triangles":self.faces,
            "min":self.lo.to_array(),"max":self.hi.to_array(),"areaSquareMetres":self.area,"uvArea":self.projected,
            "chartCoverage":(d.min_element()>0.).then(||self.projected/(d.x as f64*d.y as f64)),
            "texelsPerMetre":(self.area>0.).then(||EDGE*(self.projected/self.area).sqrt()),
            "outsideTriangles":self.outside,"overlapPairs":self.overlaps,"borderPixels":self.border()})
    }
}

#[derive(Clone, Copy)]
struct Side {
    face: u32,
    a: u8,
    b: u8,
}
impl Side {
    fn endpoints(&self, faces: &[Triangle]) -> [Vec2; 2] {
        let f = &faces[self.face as usize];
        [f.uv[self.a as usize], f.uv[self.b as usize]]
    }
    fn row(&self, faces: &[Triangle]) -> Value {
        let f = &faces[self.face as usize];
        json!({"face":self.face,"piece":f.piece,"chart":f.chart,"uv":self.endpoints(faces).map(|v|v.to_array())})
    }
}
struct Link {
    first: Side,
    other: Option<Side>,
    extra: bool,
}
impl Link {
    fn reason(&self, faces: &[Triangle]) -> Option<&'static str> {
        if self.extra {
            return Some("nonManifold");
        }
        let Some(other) = self.other else {
            return Some("boundary");
        };
        let a = &faces[self.first.face as usize];
        let b = &faces[other.face as usize];
        if a.layer != b.layer || a.piece != b.piece {
            return Some("material");
        }
        if self.first.endpoints(faces) != other.endpoints(faces) {
            return Some("split");
        }
        None
    }
    fn row(&self, faces: &[Triangle]) -> Value {
        let f = &faces[self.first.face as usize];
        let [a, b] = [self.first.a, self.first.b].map(|k| f.xyz[k as usize]);
        json!({"kind":self.reason(faces),"from":a.to_array(),"to":b.to_array(),"lengthMetres":a.distance(b),
            "first":self.first.row(faces),"other":self.other.map(|v|v.row(faces))})
    }
}
fn adjacency(faces: &[Triangle]) -> Vec<Link> {
    let mut vertices = HashMap::new();
    let mut edges = HashMap::new();
    let mut links = Vec::<Link>::new();
    for (i, t) in faces.iter().enumerate() {
        let points = t.xyz.map(|v| {
            let key = v.to_array().map(|f| if f == 0. { 0 } else { f.to_bits() });
            let id = vertices.len() as u32;
            *vertices.entry(key).or_insert(id)
        });
        for k in 0..3 {
            let next = (k + 1) % 3;
            let (a, b) = if points[k] < points[next] {
                (k, next)
            } else {
                (next, k)
            };
            let side = Side {
                face: i as u32,
                a: a as u8,
                b: b as u8,
            };
            let id = *edges.entry([points[a], points[b]]).or_insert(links.len());
            if id == links.len() {
                links.push(Link {
                    first: side,
                    other: None,
                    extra: false,
                });
            } else if links[id].other.is_none() {
                links[id].other = Some(side);
            } else {
                links[id].extra = true;
            }
        }
    }
    links
}
fn leader(groups: &mut [usize], mut i: usize) -> usize {
    while groups[i] != i {
        groups[i] = groups[groups[i]];
        i = groups[i];
    }
    i
}
fn segment(faces: &mut [Triangle]) -> (Vec<Island>, Vec<Link>) {
    let mut links = adjacency(faces);
    let mut groups = (0..faces.len()).collect::<Vec<_>>();
    links.retain(|edge| {
        if edge.reason(faces).is_some() {
            return true;
        }
        let a = leader(&mut groups, edge.first.face as usize);
        let b = leader(&mut groups, edge.other.unwrap().face as usize);
        groups[a.max(b)] = a.min(b);
        false
    });
    let mut remap = HashMap::new();
    let mut islands = vec![];
    for (i, f) in faces.iter_mut().enumerate() {
        f.chart = *remap.entry(leader(&mut groups, i)).or_insert_with(|| {
            let id = islands.len();
            islands.push(Island::new(i));
            id
        });
        islands[f.chart].collect(f);
    }
    (islands, links)
}

/// Scan by texture and U range. The collision test uses strict 2D interiors
/// so the shared diagonal of two triangles never counts as UV overlap.
fn overlaps(faces: &[Triangle], charts: &mut [Island]) -> (usize, Vec<[usize; 2]>, bool) {
    let mut order = (0..faces.len())
        .filter(|&i| faces[i].projected > 0.)
        .collect::<Vec<_>>();
    order.sort_unstable_by(|&a, &b| {
        faces[a]
            .layer
            .cmp(&faces[b].layer)
            .then(faces[a].lo.x.total_cmp(&faces[b].lo.x))
            .then(a.cmp(&b))
    });
    let mut work = 0;
    let mut count = 0;
    let mut rows = vec![];
    for (k, &i) in order.iter().enumerate() {
        let f = &faces[i];
        for &j in &order[k + 1..] {
            let other = &faces[j];
            if other.layer != f.layer || other.lo.x >= f.hi.x {
                break;
            }
            work += 1;
            if work > MAX_WORK {
                return (count, rows, false);
            }
            if other.lo.y >= f.hi.y || other.hi.y <= f.lo.y || !atlas::intersect(f.uv, other.uv) {
                continue;
            }
            if rows.len() < MAX_PAIRS {
                rows.push([i, j]);
            }
            count += 1;
            charts[f.chart].overlaps += 1;
            if f.chart != other.chart {
                charts[other.chart].overlaps += 1;
            }
        }
    }
    (count, rows, true)
}

/// A lower bound from chart rectangles. Half the inter-chart gap and the
/// distance to the texture border each constrain the safe dilation radius.
fn padding(faces: &[Triangle], charts: &[Island]) -> (f64, Option<f64>, bool) {
    let mut order = (0..charts.len()).collect::<Vec<_>>();
    let texture = |i: usize| faces[charts[i].first].layer;
    order.sort_unstable_by(|&a, &b| {
        texture(a)
            .cmp(&texture(b))
            .then(charts[a].lo.x.total_cmp(&charts[b].lo.x))
            .then(a.cmp(&b))
    });
    let border = charts
        .iter()
        .map(Island::border)
        .fold(f64::INFINITY, f64::min);
    let mut work = 0;
    let mut gap = f32::INFINITY;
    for (k, &i) in order.iter().enumerate() {
        let a = &charts[i];
        for &j in &order[k + 1..] {
            let b = &charts[j];
            if texture(i) != texture(j) || b.lo.x - a.hi.x >= gap {
                break;
            }
            work += 1;
            if work > MAX_WORK {
                return (border, None, false);
            }
            let distance = (b.lo - a.hi).max(a.lo - b.hi).max_element().max(0.);
            gap = gap.min(distance);
            if gap == 0. {
                return (border, Some(0.), true);
            }
        }
    }
    (border, gap.is_finite().then_some(gap as f64 * EDGE), true)
}

pub(super) struct Analysis {
    pub summary: Value,
    faces: Vec<Triangle>,
    charts: Vec<Island>,
    seams: Vec<Link>,
    pairs: Vec<[usize; 2]>,
}
impl Analysis {
    pub fn read(data: &Imported, fine: bool) -> Result<Self> {
        let triangles = if fine && data.model.detail.is_some() {
            data.detail.indices.len() / 3
        } else {
            data.stream.indices.len() / 3
        };
        ensure!(
            triangles <= 600_000,
            "select the coarse LOD or prepare a variant under 600000 triangles for UV inspection"
        );
        let mut faces = Vec::with_capacity(triangles);
        let mut pose = Pose::default();
        data.model
            .rig
            .sample(&data.stream.keys, None, 0., false, &mut pose);
        for i in 0..data.model.pieces.len() {
            Triangle::raw(i, data, fine, &pose, &mut faces);
        }
        let (mut charts, seams) = segment(&mut faces);
        let (count, pairs, complete) = overlaps(&faces, &mut charts);
        let (border, gap, safe) = padding(&faces, &charts);
        let layers = faces.iter().map(|f| f.layer).collect::<BTreeSet<_>>().len();
        let area = charts.iter().map(|v| v.area).sum::<f64>();
        let projected = charts.iter().map(|v| v.projected).sum::<f64>();
        let outside = charts.iter().map(|v| v.outside).sum::<usize>();
        let degenerate = faces.iter().filter(|v| v.projected == 0.).count();
        let boundary = seams.iter().filter(|v| v.other.is_none()).count();
        let non_manifold = seams.iter().filter(|v| v.extra).count();
        let summary = json!({"resolution":EDGE,"textures":layers,"charts":charts.len(),"seams":seams.len()-boundary,
            "boundaries":boundary,"nonManifold":non_manifold,"outOfBounds":outside,"degenerateUv":degenerate,
            "overlapPairs":count,"overlapComplete":complete,"listedPairs":pairs.len(),
            "areaSquareMetres":area,"uvArea":projected,"coverage":(complete&&count==0&&outside==0).then(||projected/layers.max(1)as f64),
            "texelsPerMetre":(area>0.).then(||EDGE*(projected/area).sqrt()),
            "borderPixels":border,"islandGapPixels":gap,"safePaddingPixels":safe.then(||border.min(gap.unwrap_or(f64::INFINITY)*0.5).max(0.))});
        Ok(Self {
            summary,
            faces,
            charts,
            seams,
            pairs,
        })
    }
    pub fn page(&self, table: &str, bind: &str, a: &Value) -> Result<Value> {
        use super::inspect::indexed;
        let mut out = match table {
            "charts" => indexed(self.charts.len(), bind, a, |i| {
                self.charts[i].row(i, &self.faces)
            })?,
            "seams" => indexed(self.seams.len(), bind, a, |i| {
                self.seams[i].row(&self.faces)
            })?,
            "overlaps" => indexed(self.pairs.len(), bind, a, |i| {
                let [a, b] = self.pairs[i];
                json!({"first":self.faces[a].row(a),"other":self.faces[b].row(b)})
            })?,
            _ => indexed(1, bind, a, |_| self.summary.clone())?,
        };
        out["uv"] = self.summary.clone();
        Ok(out)
    }
}
