use super::*;
use glam::DMat3;

const MAX_ARC_POINTS: usize = 32_769;
const EPS: f64 = 1e-12;

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CurveKind {
    #[default]
    CatmullRom,
    Bezier,
    Linear,
}

/// Bezier anchors occupy slots 0, 3, 6, ... . Closed curves omit the repeated
/// final anchor. Channels accept a constant or one value per anchor.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Curve {
    #[serde(default)]
    pub kind: CurveKind,
    pub points: Vec<[f32; 3]>,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub conform: bool,
    #[serde(default)]
    pub tension: f32,
    #[serde(default)]
    pub widths: Vec<f32>,
    #[serde(default)]
    pub twist: Vec<f32>,
    #[serde(default)]
    pub elevation: Vec<f32>,
    #[serde(default = "y_up")]
    pub up: [f32; 3],
    #[serde(default = "tolerance")]
    pub tolerance: f32,
}
fn tolerance() -> f32 {
    0.0005
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Sampling {
    pub segments: Option<usize>,
    pub parameters: Vec<f64>,
    pub fractions: Vec<f64>,
    pub distances: Vec<f64>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CurveSample {
    /// Normalized control parameter. Each span has the same parameter length.
    pub parameter: f64,
    /// Normalized distance along the curve.
    pub fraction: f64,
    pub distance: f64,
    pub position: [f32; 3],
    pub tangent: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    /// XYZW, with local -Z following the curve.
    pub rotation: [f32; 4],
    pub width: f32,
    pub twist: f32,
    pub elevation: f32,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    u: f64,
    distance: f64,
    tangent: DVec3,
    right: DVec3,
}

/// Adaptive arc-length map. Transport frames are baked independently of
/// sampling density so a path follower and every mesh LOD agree on roll.
#[derive(Debug)]
pub struct ArcTable<'a> {
    pub(super) curve: &'a Curve,
    pub(super) terrain: &'a Terrain,
    nodes: Vec<Node>,
    seam: f64,
}

impl Curve {
    fn spans(&self) -> usize {
        (self.points.len() - usize::from(!self.closed))
            / if self.kind == CurveKind::Bezier { 3 } else { 1 }
    }
    pub fn validate(&self) -> Result<()> {
        let n = self.points.len();
        if !(2..=769).contains(&n) || self.points.iter().any(|&p| !checked_point(p)) {
            return Err("Expected 2–769 curve points within ±4096 m".into());
        }
        let end = usize::from(!self.closed);
        let spans = self.spans();
        if spans == 0
            || spans > 256
            || (self.kind == CurveKind::Bezier && n != 3 * spans + end)
            || (self.kind != CurveKind::Bezier && self.closed && n < 3)
        {
            return Err("Expected 1–256 spans, 3n+1 Bezier controls (3n when closed), or at least 3 closed linear or Catmull–Rom points".into());
        }
        if !(0.00001..=0.1).contains(&self.tolerance)
            || !(0.0..=1.).contains(&self.tension)
            || !checked_point(self.up)
            || vector(self.up).length_squared() < EPS
        {
            return Err(
                "Expected a nonzero up vector, tension 0–1 and arc tolerance 0.00001–0.1 m".into(),
            );
        }
        for (label, values, lo, hi) in [
            ("widths", &self.widths, 0.001, 1024.),
            ("twist", &self.twist, -36000., 36000.),
            ("elevation", &self.elevation, -1024., 1024.),
        ] {
            if (values.len() > 1 && values.len() != spans + end)
                || values.iter().any(|v| !(lo..=hi).contains(v))
            {
                return Err(format!(
                    "{label} requires a constant or {} anchor values in [{lo},{hi}]",
                    spans + end
                ));
            }
        }
        Ok(())
    }
    pub fn prepare<'a>(&'a self, terrain: &'a Terrain) -> Result<ArcTable<'a>> {
        self.validate()?;
        if self.conform {
            terrain.validate()?;
            if terrain.form == world::Landform::Void {
                return Err("Cannot conform a curve to void terrain".into());
            }
        }
        ArcTable::build(self, terrain)
    }
    /// Conservative horizontal support of the entire path, including
    /// Catmull–Rom overshoot between coarse visible samples. Recover the
    /// cubic Bezier control hull from evaluations at thirds of each span.
    pub fn footprint(&self) -> Result<Footprint> {
        self.validate()?;
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = DVec3::splat(f64::NEG_INFINITY);
        for i in 0..self.spans() {
            let u = i as f64;
            let [a, p, q, b] = [0., 1. / 3., 2. / 3., 1.].map(|k| self.base(u + k).0);
            let x = (18. * p - 9. * q - 5. * a + 2. * b) / 6.;
            let y = (18. * q - 9. * p - 5. * b + 2. * a) / 6.;
            for point in [a, x, y, b] {
                lo = lo.min(point);
                hi = hi.max(point)
            }
        }
        Ok([lo.x as f32, lo.z as f32, hi.x as f32, hi.z as f32])
    }
    fn point(&self, i: usize) -> DVec3 {
        vector(self.points[i % self.points.len()])
    }
    fn split(&self, u: f64) -> (usize, f64) {
        let i = (u as usize).min(self.spans() - 1);
        (i, u - i as f64)
    }
    fn channel(&self, values: &[f32], u: f64, default: f64) -> (f64, f64) {
        if values.is_empty() {
            return (default, 0.);
        }
        let (i, t) = self.split(u);
        let a = f64::from(values[i % values.len()]);
        let b = f64::from(values[(i + 1) % values.len()]);
        (a + (b - a) * t, b - a)
    }
    fn base(&self, u: f64) -> (DVec3, DVec3) {
        let (i, t) = self.split(u);
        let v = 1. - t;
        match self.kind {
            CurveKind::Bezier => {
                let start = i * 3;
                let [a, b, c, d] = [0, 1, 2, 3].map(|k| self.point(start + k));
                (
                    a * (v * v * v) + b * (3. * v * v * t) + c * (3. * v * t * t) + d * (t * t * t),
                    ((b - a) * (v * v) + (c - b) * (2. * v * t) + (d - c) * (t * t)) * 3.,
                )
            }
            CurveKind::Linear => {
                let (a, b) = (self.point(i), self.point(i + 1));
                (a.lerp(b, t), b - a)
            }
            CurveKind::CatmullRom => {
                let n = self.points.len();
                let b = self.point(i);
                let c = self.point(i + 1);
                let a = if i == 0 && !self.closed {
                    2. * b - c
                } else {
                    self.point(i + n - 1)
                };
                let d = if i + 2 == n && !self.closed {
                    2. * c - b
                } else {
                    self.point(i + 2)
                };
                let k = (1. - f64::from(self.tension)) * 0.5;
                let m = (c - a) * k;
                let n = (d - b) * k;
                let x = (b - c) * 2. + m + n;
                let y = (c - b) * 3. - 2. * m - n;
                (b + ((x * t + y) * t + m) * t, (3. * x * t + 2. * y) * t + m)
            }
        }
    }
    fn position(&self, t: &Terrain, u: f64) -> DVec3 {
        let mut p = self.base(u).0;
        p.y += self.channel(&self.elevation, u, 0.).0;
        if self.conform {
            p.y += f64::from(t.height(p.x as f32, p.z as f32));
        }
        p
    }
    fn tangent(&self, t: &Terrain, u: f64) -> Result<DVec3> {
        let (p, mut d) = self.base(u);
        d.y += self.channel(&self.elevation, u, 0.).1;
        if self.conform {
            let n = t.normal(p.x as f32, p.z as f32).as_dvec3();
            d.y -= (d.x * n.x + d.z * n.z) / n.y;
        }
        if d.length_squared() > EPS {
            return Ok(d.normalize());
        }
        // Coincident Bezier handles and fully tensioned knots have a
        // well-defined one-sided direction despite a zero first derivative.
        let p = self.position(t, u);
        let start = self.position(t, (u - 1e-4).max(0.));
        let end = self.position(t, (u + 1e-4).min(self.spans() as f64));
        (end - p)
            .try_normalize()
            .or_else(|| (p - start).try_normalize())
            .ok_or_else(|| format!("Curve has no tangent at span {u}"))
    }
}

fn transport(from: DVec3, to: DVec3, right: DVec3) -> DVec3 {
    let dir = if from.dot(to) < -0.999999 {
        right
    } else {
        DQuat::from_rotation_arc(from, to) * right
    };
    (dir - to * dir.dot(to))
        .try_normalize()
        .unwrap_or_else(|| to.any_orthonormal_vector())
}

impl<'a> ArcTable<'a> {
    fn build(curve: &'a Curve, terrain: &'a Terrain) -> Result<Self> {
        let mut map = Self {
            curve,
            terrain,
            nodes: vec![],
            seam: 0.,
        };
        let tangent = curve.tangent(terrain, 0.)?;
        let right = tangent
            .cross(vector(curve.up))
            .try_normalize()
            .unwrap_or_else(|| tangent.any_orthonormal_vector());
        map.nodes.push(Node {
            u: 0.,
            distance: 0.,
            tangent,
            right,
        });
        let mut p = curve.position(terrain, 0.);
        for segment in 0..curve.spans() {
            let initial = map.length();
            for j in 0..8 {
                let lo = segment as f64 + f64::from(j) * 0.125;
                let end = curve.position(terrain, lo + 0.125);
                map.subdivide(lo, lo + 0.125, p, end, 0)?;
                p = end;
            }
            if map.length() - initial < 0.00001 {
                return Err(format!("Zero-length curve span {segment}"));
            }
        }
        if curve.closed {
            let first = map.nodes[0];
            let last = map.nodes[map.nodes.len() - 1];
            let end = transport(last.tangent, first.tangent, last.right);
            map.seam = DVec2::new(
                end.dot(first.right),
                first.tangent.dot(end.cross(first.right)),
            )
            .to_angle();
        }
        Ok(map)
    }
    fn subdivide(
        &mut self,
        lo: f64,
        hi: f64,
        start: DVec3,
        end: DVec3,
        depth: usize,
    ) -> Result<()> {
        if self.nodes.len() >= MAX_ARC_POINTS {
            return Err("Curve exceeds 32768 arc intervals. Split it or increase tolerance".into());
        }
        let mid = (lo + hi) * 0.5;
        let point = self.curve.position(self.terrain, mid);
        let tol = f64::from(self.curve.tolerance);
        let chord = end - start;
        let too_long = self.curve.conform && chord.x * chord.x + chord.z * chord.z > 0.0625;
        if depth < 15 && (too_long || point.distance_squared((start + end) * 0.5) > tol * tol) {
            self.subdivide(lo, mid, start, point, depth + 1)?;
            self.subdivide(mid, hi, point, end, depth + 1)?;
        } else {
            let last = self.nodes[self.nodes.len() - 1];
            let tangent = self.curve.tangent(self.terrain, hi)?;
            let right = self.right(last, tangent);
            let distance = last.distance + chord.length();
            self.nodes.push(Node {
                u: hi,
                tangent,
                right,
                distance,
            });
        }
        Ok(())
    }
    fn right(&self, node: Node, tangent: DVec3) -> DVec3 {
        if self.curve.conform
            && let Some(r) = tangent.cross(vector(self.curve.up)).try_normalize()
        {
            return r;
        }
        transport(node.tangent, tangent, node.right)
    }
    pub fn length(&self) -> f64 {
        self.nodes[self.nodes.len() - 1].distance
    }
    pub fn intervals(&self) -> usize {
        self.nodes.len() - 1
    }
    pub fn at_distance(&self, distance: f64) -> Result<CurveSample> {
        let len = self.length();
        if !(0.0..=len).contains(&distance) {
            return Err(format!("Expected distance 0–{len} m"));
        }
        let i = self
            .nodes
            .partition_point(|n| n.distance <= distance)
            .clamp(1, self.nodes.len() - 1);
        let (a, b) = (self.nodes[i - 1], self.nodes[i]);
        let t = if b.distance == a.distance {
            1.
        } else {
            (distance - a.distance) / (b.distance - a.distance)
        };
        self.sample(a.u + (b.u - a.u) * t, distance, a)
    }
    pub fn at_parameter(&self, parameter: f64) -> Result<CurveSample> {
        if !(0.0..=1.).contains(&parameter) {
            return Err("Expected parameter in [0,1]".into());
        }
        let u = parameter * self.curve.spans() as f64;
        let i = self
            .nodes
            .partition_point(|n| n.u <= u)
            .clamp(1, self.nodes.len() - 1);
        let (a, b) = (self.nodes[i - 1], self.nodes[i]);
        self.sample(
            u,
            a.distance + (b.distance - a.distance) * ((u - a.u) / (b.u - a.u)),
            a,
        )
    }
    fn sample(&self, u: f64, distance: f64, near: Node) -> Result<CurveSample> {
        let c = self.curve;
        let fraction = distance / self.length();
        let parameter = u / c.spans() as f64;
        let twist = c.channel(&c.twist, u, 0.).0;
        let position = c.position(self.terrain, u);
        let seam = c.closed && fraction == 1.;
        let tangent = if seam {
            self.nodes[0].tangent
        } else {
            c.tangent(self.terrain, u)?
        };
        let right = if seam {
            spin(tangent, twist.to_radians()) * self.nodes[0].right
        } else {
            spin(tangent, twist.to_radians() + self.seam * fraction) * self.right(near, tangent)
        };
        let up = right.cross(tangent).normalize();
        let q = DQuat::from_mat3(&DMat3::from_cols(right, up, -tangent)).normalize();
        let rotation = (if q.w < 0. { -q } else { q })
            .to_array()
            .map(|v| canonical(v as f32));
        Ok(CurveSample {
            parameter,
            fraction,
            distance,
            rotation,
            position: xyz(position),
            tangent: xyz(tangent),
            right: xyz(right),
            up: xyz(up),
            width: c.channel(&c.widths, u, 1.).0 as f32,
            twist: twist as f32,
            elevation: c.channel(&c.elevation, u, 0.).0 as f32,
        })
    }
    pub fn samples(&self, request: &Sampling) -> Result<Vec<CurveSample>> {
        let Sampling {
            segments,
            parameters,
            fractions,
            distances,
        } = request;
        if [
            segments.is_some(),
            !parameters.is_empty(),
            !fractions.is_empty(),
            !distances.is_empty(),
        ]
        .into_iter()
        .filter(|x| *x)
        .count()
            > 1
            || parameters.len() + fractions.len() + distances.len() > 4097
        {
            return Err("Choose segments or up to 4097 parameters, fractions or distances".into());
        }
        if !parameters.is_empty() {
            return parameters.iter().map(|&u| self.at_parameter(u)).collect();
        }
        if !distances.is_empty() {
            return distances.iter().map(|&d| self.at_distance(d)).collect();
        }
        if !fractions.is_empty() {
            return fractions
                .iter()
                .map(|&t| self.at_distance(self.length() * t))
                .collect();
        }
        let n = segments.unwrap_or(32);
        if !(1..=4096).contains(&n) {
            return Err("Expected 1–4096 intervals".into());
        }
        (0..=n)
            .map(|i| self.at_distance(self.length() * (i as f64 / n as f64)))
            .collect()
    }
}
