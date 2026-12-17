//! Planar operations in world XZ metres. Public shape records preserve
//! disconnected components and identify holes independently of input winding.
use super::*;
use i_overlay::{
    core::{fill_rule::FillRule, overlay_rule::OverlayRule},
    float::{clip::FloatClip, single::SingleFloatOverlay, slice::FloatSlice},
    mesh::{
        outline::offset::OutlineOffset,
        style::{LineJoin, OutlineStyle},
    },
    string::clip::ClipRule,
};
use std::cmp::Ordering;

pub type Point = [f64; 2];
pub type Ring = Vec<Point>;
type Shapes = Vec<Vec<Ring>>;
const EPS: f64 = 1e-10;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub outer: Ring,
    #[serde(default)]
    pub holes: Vec<Ring>,
}

fn edges(r: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    r.iter().copied().zip(r.iter().copied().cycle().skip(1))
}
fn area(r: &[Point]) -> f64 {
    if r.is_empty() {
        return 0.;
    }
    let p = DVec2::from_array(r[0]);
    edges(r)
        .map(|(a, b)| (DVec2::from_array(a) - p).perp_dot(DVec2::from_array(b) - p))
        .sum::<f64>()
        * 0.5
}
fn cmp(a: &Point, b: &Point) -> Ordering {
    a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]))
}
fn turn(a: Point, b: Point, c: Point) -> f64 {
    let p = DVec2::from_array(a);
    (DVec2::from_array(b) - p).perp_dot(DVec2::from_array(c) - p)
}
fn crosses(a: Point, b: Point, c: Point, d: Point) -> bool {
    for i in 0..2 {
        if a[i].max(b[i]) < c[i].min(d[i]) - EPS || c[i].max(d[i]) < a[i].min(b[i]) - EPS {
            return false;
        }
    }
    let spans = |x: f64, y: f64| x.max(y) >= -EPS && x.min(y) <= EPS;
    spans(turn(a, b, c), turn(a, b, d)) && spans(turn(c, d, a), turn(c, d, b))
}
fn contains(r: &[Point], p: Point) -> bool {
    let mut inside = false;
    for (a, b) in edges(r) {
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
        {
            inside = !inside
        }
    }
    inside
}
fn meet(a: &[Point], b: &[Point]) -> bool {
    edges(a).any(|(p, q)| edges(b).any(|(r, s)| crosses(p, q, r, s)))
}

fn orient(r: &mut Ring, hole: bool) {
    if (area(r) > 0.) == hole {
        r.reverse()
    }
    if let Some((i, _)) = r.iter().enumerate().min_by(|a, b| cmp(a.1, b.1)) {
        r.rotate_left(i)
    }
}
fn validate_path(r: &[Point]) -> Result<()> {
    if !(2..=4096).contains(&r.len())
        || r.iter()
            .flatten()
            .any(|v| !v.is_finite() || v.abs() > 4096.)
        || r.windows(2)
            .any(|v| DVec2::from_array(v[0]).distance_squared(DVec2::from_array(v[1])) < 1e-12)
    {
        return Err(
            "Expected 2–4096 finite XZ points within ±4096 m without duplicate neighbours".into(),
        );
    }
    Ok(())
}
fn ring(r: &mut Ring, hole: bool) -> Result<()> {
    if r.first() == r.last() {
        r.pop();
    }
    validate_path(r)?;
    let n = r.len();
    if n < 3 || area(r).abs() < 1e-9 {
        return Err("Collapsed polygon contour".into());
    }
    for i in 0..n {
        let (a, b, c) = (r[i], r[(i + 1) % n], r[(i + 2) % n]);
        let p = DVec2::from_array(b);
        if turn(a, b, c).abs() < EPS
            && (DVec2::from_array(a) - p).dot(DVec2::from_array(c) - p) > 0.
        {
            return Err(format!("Backtracking polygon edge at {i}"));
        }
        for j in i + 2..n {
            if (j + 1) % n != i && crosses(a, b, r[j], r[(j + 1) % n]) {
                return Err(format!("Self-intersection between edges {i} and {j}"));
            }
        }
    }
    orient(r, hole);
    Ok(())
}
impl Region {
    pub fn area(&self) -> f64 {
        area(&self.outer).abs() - self.holes.iter().map(|r| area(r).abs()).sum::<f64>()
    }
    pub fn contains(&self, p: Point) -> bool {
        contains(&self.outer, p) && !self.holes.iter().any(|h| contains(h, p))
    }
    pub fn vertices(&self) -> usize {
        self.outer.len() + self.holes.iter().map(Vec::len).sum::<usize>()
    }
    pub fn normalized(&self) -> Result<Self> {
        if self.vertices() > 4096 || self.holes.len() > 256 {
            return Err("Region exceeds 4096 points or 256 holes".into());
        }
        let mut r = self.clone();
        ring(&mut r.outer, false)?;
        for h in &mut r.holes {
            ring(h, true)?
        }
        for (i, h) in r.holes.iter().enumerate() {
            if !contains(&r.outer, h[0]) || meet(&r.outer, h) {
                return Err(format!("Hole {i} touches or escapes its outer ring"));
            }
            for other in &r.holes[..i] {
                if contains(other, h[0]) || contains(h, other[0]) || meet(h, other) {
                    return Err(format!("Hole {i} overlaps another hole"));
                }
            }
        }
        r.holes.sort_by(|a, b| cmp(&a[0], &b[0]));
        Ok(r)
    }
}
fn shapes(input: &[Region]) -> Result<Shapes> {
    if !(1..=256).contains(&input.len()) || input.iter().map(Region::vertices).sum::<usize>() > 4096
    {
        return Err("Expected 1–256 regions with at most 4096 combined points per operand".into());
    }
    input
        .iter()
        .map(|r| {
            let r = r.normalized()?;
            Ok(std::iter::once(r.outer).chain(r.holes).collect())
        })
        .collect()
}
fn regions(output: Shapes) -> Result<Vec<Region>> {
    let mut result = vec![];
    let mut total = 0;
    for shape in output {
        let mut contours = shape.into_iter();
        let mut outer = contours.next().ok_or("Empty overlay contour")?;
        let mut holes = contours.collect::<Vec<_>>();
        if outer.len() < 3 || holes.iter().any(|h| h.len() < 3) {
            return Err("Collapsed overlay contour".into());
        }
        orient(&mut outer, false);
        for h in &mut holes {
            orient(h, true)
        }
        holes.sort_by(|a, b| cmp(&a[0], &b[0]));
        let r = Region { outer, holes };
        total += r.vertices();
        if total > 16384 {
            return Err("Overlay exceeds 16384 output vertices. Split the request".into());
        }
        result.push(r)
    }
    result.sort_by(|a, b| cmp(&a.outer[0], &b.outer[0]).then(a.area().total_cmp(&b.area())));
    Ok(result)
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Join {
    #[default]
    Miter,
    Bevel,
    Round,
}

fn uv_scale() -> [f32; 2] {
    [4., 4.]
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Polygon {
    Union {
        regions: Vec<Region>,
        other: Vec<Region>,
    },
    Intersect {
        regions: Vec<Region>,
        other: Vec<Region>,
    },
    Subtract {
        regions: Vec<Region>,
        other: Vec<Region>,
    },
    Xor {
        regions: Vec<Region>,
        other: Vec<Region>,
    },
    Clip {
        regions: Vec<Region>,
        bounds: [f64; 4],
    },
    ClipPath {
        regions: Vec<Region>,
        path: Ring,
        #[serde(default)]
        outside: bool,
    },
    Split {
        regions: Vec<Region>,
        #[serde(default)]
        line: Option<[Point; 2]>,
        #[serde(default)]
        path: Option<Ring>,
    },
    Offset {
        regions: Vec<Region>,
        distance: f64,
        #[serde(default)]
        join: Join,
    },
    Triangulate {
        regions: Vec<Region>,
        #[serde(default)]
        height: f32,
        #[serde(default)]
        conform: bool,
        #[serde(default = "uv_scale")]
        uv_meters: [f32; 2],
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PolygonResult {
    pub regions: Vec<Region>,
    pub paths: Vec<Ring>,
    pub mesh: Option<Mesh>,
    pub collapsed: bool,
}
impl PolygonResult {
    pub fn area(&self) -> f64 {
        self.regions.iter().map(Region::area).sum()
    }
}

impl Polygon {
    pub fn build(&self, terrain: &Terrain) -> Result<PolygonResult> {
        use Polygon::*;
        let fill = FillRule::NonZero;
        let mut paths = vec![];
        let mut mesh = None;
        let mut collapsed = false;
        let output = match self {
            Union { regions, other } => {
                shapes(regions)?.overlay(&shapes(other)?, OverlayRule::Union, fill)
            }
            Intersect { regions, other } => {
                shapes(regions)?.overlay(&shapes(other)?, OverlayRule::Intersect, fill)
            }
            Subtract { regions, other } => {
                shapes(regions)?.overlay(&shapes(other)?, OverlayRule::Difference, fill)
            }
            Xor { regions, other } => {
                shapes(regions)?.overlay(&shapes(other)?, OverlayRule::Xor, fill)
            }
            Clip { regions, bounds } => {
                let [x, z, u, v] = *bounds;
                if x >= u || z >= v {
                    return Err("Expected ordered clip bounds [minX,minZ,maxX,maxZ]".into());
                }
                let clip = vec![[x, z], [u, z], [u, v], [x, v]];
                validate_path(&clip)?;
                shapes(regions)?.overlay(&clip, OverlayRule::Intersect, fill)
            }
            ClipPath {
                regions,
                path,
                outside,
            } => {
                validate_path(path)?;
                paths = path.clip_by(
                    &shapes(regions)?,
                    fill,
                    ClipRule {
                        invert: *outside,
                        boundary_included: true,
                    },
                );
                vec![]
            }
            Split {
                regions,
                line,
                path,
            } => {
                let cuts = match (line, path) {
                    (Some(points), None) => {
                        validate_path(points)?;
                        let [a, b] = points.map(DVec2::from_array);
                        let dir = (b - a).normalize();
                        let origin = a - dir * dir.dot(a);
                        vec![
                            (origin - dir * 8192.).to_array(),
                            (origin + dir * 8192.).to_array(),
                        ]
                    }
                    (None, Some(p)) => {
                        validate_path(p)?;
                        p.clone()
                    }
                    _ => {
                        return Err("Split requires either two line points or a finite path".into());
                    }
                };
                shapes(regions)?.slice_by(&cuts, fill)
            }
            Offset {
                regions,
                distance,
                join,
            } => {
                if !(1e-5..=1024.).contains(&distance.abs()) {
                    return Err("Expected nonzero signed offset 0.00001–1024 m".into());
                }
                let style = OutlineStyle::new(*distance).line_join(match join {
                    Join::Miter => LineJoin::Miter(0.25),
                    Join::Round => LineJoin::Round(0.15),
                    Join::Bevel => LineJoin::Bevel,
                });
                let result = shapes(regions)?.outline(&style);
                collapsed = result.is_empty();
                result
            }
            Triangulate {
                regions,
                height,
                conform,
                uv_meters,
            } => {
                let input = shapes(regions)?;
                mesh = Some(triangulate(&input, *height, *conform, *uv_meters, terrain)?);
                input
            }
        };
        Ok(PolygonResult {
            regions: regions(output)?,
            paths,
            mesh,
            collapsed,
        })
    }
}

fn triangulate(
    input: &Shapes,
    height: f32,
    conform: bool,
    uv: [f32; 2],
    terrain: &Terrain,
) -> Result<Mesh> {
    if !(height.abs() <= 4096. && uv.iter().all(|x| (0.0001..=4096.).contains(x))) {
        return Err("Expected finite height within ±4096 m and uvMeters 0.0001–4096 m".into());
    }
    if conform {
        terrain.validate()?;
        if terrain.form == crate::Landform::Void {
            return Err("Cannot drape a polygon on void terrain".into());
        }
    }
    let mut mesh = Mesh::default();
    for shape in input {
        let mut holes = vec![];
        let mut points = vec![];
        let mut expected = 0.;
        for (index, ring) in shape.iter().enumerate() {
            if index > 0 {
                holes.push(points.len())
            }
            points.extend_from_slice(ring);
            expected += area(ring);
        }
        let flat = points.iter().flatten().copied().collect::<Vec<_>>();
        let triangles =
            earcutr::earcut(&flat, &holes, 2).map_err(|_| "Invalid triangulation input")?;
        let mut mapped = vec![None; points.len()];
        let mut measured = 0.;
        for tri in triangles.as_chunks::<3>().0 {
            let cross = turn(points[tri[0]], points[tri[1]], points[tri[2]]);
            measured += cross.abs() * 0.5;
            let mut ids = [0, 1, 2].map(|k| {
                let i = tri[k];
                *mapped[i].get_or_insert_with(|| {
                    let [x, z] = points[i].map(|v| v as f32);
                    let y = height + if conform { terrain.height(x, z) } else { 0. };
                    let id = mesh.positions.len() as u32;
                    mesh.positions.push([x, y, z]);
                    mesh.uv.push([x / uv[0], z / uv[1]]);
                    id
                })
            });
            // XZ is left handed when viewed from positive Y.
            if cross > 0. {
                ids.swap(1, 2)
            }
            mesh.indices.extend(ids);
        }
        if (measured - expected).abs() > 1e-8 * expected.max(1.) {
            return Err(
                "Triangulation area disagrees with the outer contour minus its holes".into(),
            );
        }
    }
    mesh.build()
}
