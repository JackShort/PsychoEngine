use super::*;

fn profile() -> Vec<[f32; 2]> {
    vec![[-0.5, 0.], [0.5, 0.]]
}
fn segments() -> usize {
    32
}
fn uv_meters() -> [f32; 2] {
    [1., 1.]
}
fn yes() -> bool {
    true
}

/// A custom open ribbon or a closed cross-section. Distances are absolute
/// along the original curve so adjoining pieces share longitudinal UVs.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sweep {
    pub curve: Curve,
    #[serde(default = "profile")]
    pub profile: Vec<[f32; 2]>,
    #[serde(default)]
    pub closed_profile: bool,
    #[serde(default)]
    pub caps: bool,
    #[serde(default = "segments")]
    pub segments: usize,
    #[serde(default)]
    pub lods: Vec<usize>,
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub end: Option<f64>,
    #[serde(default = "uv_meters")]
    pub uv_meters: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Swept {
    pub length: f64,
    pub start: f64,
    pub end: f64,
    pub levels: Vec<Mesh>,
    pub mouths: [Vec<[f32; 3]>; 2],
}

fn range(table: &ArcTable, start: f64, end: Option<f64>) -> Result<(f64, f64)> {
    let end = end.unwrap_or(table.length());
    if !(0.0..=table.length()).contains(&end) || !(0.0..=end - 1e-5).contains(&start) {
        return Err(format!("Expected 0 ≤ start < end ≤ {} m", table.length()));
    }
    Ok((start, end))
}

fn place(table: &ArcTable, s: &CurveSample, x: f64, y: f64) -> DVec3 {
    let origin = vector(s.position);
    let mut p = origin + vector(s.right) * (x * f64::from(s.width)) + vector(s.up) * y;
    if table.curve.conform {
        let height = |v: DVec3| f64::from(table.terrain.height(v.x as f32, v.z as f32));
        p.y += height(p) - height(origin);
    }
    p
}

fn check_uv(uv: [f32; 2]) -> Result<()> {
    if !uv.into_iter().all(|v| (0.0001..=4096.).contains(&v)) {
        return Err("Expected UV repeat distances 0.0001–4096 m".into());
    }
    Ok(())
}

impl Sweep {
    pub fn build(&self, terrain: &Terrain) -> Result<Swept> {
        let table = self.curve.prepare(terrain)?;
        let (start, end) = range(&table, self.start, self.end)?;
        let mut profile = self.profile.clone();
        check_uv(self.uv_meters)?;
        if !(if self.closed_profile { 3 } else { 2 }..=256).contains(&profile.len())
            || profile
                .iter()
                .flatten()
                .any(|x| !x.is_finite() || x.abs() > 1024.)
            || (self.caps && !self.closed_profile)
        {
            return Err("Expected 2–256 profile points within ±1024 m, or at least 3 for closed profiles. Caps require a closed profile".into());
        }
        let looped = self.curve.closed && start == 0. && end == table.length();
        if looped && self.caps {
            return Err("A closed path has no ends to cap".into());
        }
        if self.closed_profile {
            profile.push(profile[0]);
        }
        let columns = profile.len();
        let mut cross = vec![0.];
        let mut signed = 0.;
        for pair in profile.windows(2) {
            let a = DVec2::from_array(pair[0].map(f64::from));
            let b = DVec2::from_array(pair[1].map(f64::from));
            let d = a.distance(b);
            if d < 1e-6 {
                return Err("Omit repeated consecutive or closing profile points".into());
            }
            cross.push(cross[cross.len() - 1] + d);
            signed += a.perp_dot(b);
        }
        if self.closed_profile && signed.abs() < 1e-10 {
            return Err("Closed profile encloses zero area".into());
        }
        let min_segments = if looped { 3 } else { 1 };
        if self.lods.len() > 7
            || !(min_segments..=4096).contains(&self.segments)
            || self
                .lods
                .iter()
                .zip(std::iter::once(&self.segments).chain(&self.lods))
                .any(|(&next, &prev)| next >= prev || next < min_segments)
        {
            return Err("Use 1–4096 segments (at least 3 on a loop) and up to 7 strictly coarser LOD segment counts".into());
        }
        let rows = std::iter::once(&self.segments)
            .chain(&self.lods)
            .map(|n| *n + 1)
            .sum::<usize>();
        if rows * columns > MAX_VERTICES
            || (rows - self.lods.len() - 1) * (columns - 1) * 6 > MAX_INDICES
        {
            return Err("Combined LOD budget exceeds 240000 vertices or triangles".into());
        }
        let mut levels = vec![];
        let mut mouths = [vec![], vec![]];
        for &n in std::iter::once(&self.segments).chain(&self.lods) {
            let mut mesh = Mesh::default();
            let (u, v) = (f64::from(self.uv_meters[0]), f64::from(self.uv_meters[1]));
            for i in 0..=n {
                let distance = if i == n {
                    end
                } else {
                    start + (end - start) * (i as f64 / n as f64)
                };
                let s = table.at_distance(distance)?;
                for (j, &[x, y]) in profile.iter().enumerate() {
                    let p = place(&table, &s, f64::from(x), f64::from(y));
                    mesh.positions.push(xyz(p));
                    mesh.uv.push([(cross[j] / u) as f32, (distance / v) as f32]);
                    if i > 0 && j > 0 {
                        let a = ((i - 1) * columns + j - 1) as u32;
                        let b = a + columns as u32;
                        mesh.indices.extend([a, a + 1, b, b, a + 1, b + 1]);
                    }
                }
            }
            if self.closed_profile && signed > 0. {
                for tri in mesh.indices.as_chunks_mut::<3>().0 {
                    tri.swap(1, 2)
                }
            }
            if self.caps {
                caps(&mut mesh, &self.profile, n)?;
            }
            if levels.is_empty() {
                mouths[0].extend_from_slice(&mesh.positions[..columns]);
                mouths[1].extend_from_slice(&mesh.positions[n * columns..(n + 1) * columns]);
            }
            let mut mesh = mesh.build()?;
            if self.closed_profile {
                for i in 0..=n {
                    mesh.smooth_seam(i * columns, (i + 1) * columns - 1)
                }
            }
            if looped {
                for j in 0..columns {
                    mesh.smooth_seam(j, n * columns + j)
                }
            }
            levels.push(mesh);
        }
        Ok(Swept {
            length: table.length(),
            start,
            end,
            levels,
            mouths,
        })
    }
}

#[cfg(feature = "compiler")]
fn caps(mesh: &mut Mesh, profile: &[[f32; 2]], n: usize) -> Result<()> {
    let flat = profile
        .iter()
        .flatten()
        .copied()
        .map(f64::from)
        .collect::<Vec<_>>();
    let tris = earcutr::earcut(&flat, &[], 2).map_err(|_| "Invalid end profile")?;
    if tris.len() != (profile.len() - 2) * 3 {
        return Err("Cap outline must be a simple polygon without redundant vertices".into());
    }
    for end in [false, true] {
        let start = mesh.positions.len() as u32;
        let offset = if end { n * (profile.len() + 1) } else { 0 };
        // Separate vertices give the cap a hard edge and its own UV plane.
        for (i, &uv) in profile.iter().enumerate() {
            mesh.positions.push(mesh.positions[offset + i]);
            mesh.uv.push(uv);
        }
        for tri in tris.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|k| DVec2::from_array(profile[tri[k]].map(f64::from)));
            let mut ids = [0, 1, 2].map(|k| start + tri[k] as u32);
            if ((b - a).perp_dot(c - a) > 0.) == end {
                ids.swap(1, 2)
            }
            mesh.indices.extend(ids);
        }
    }
    Ok(())
}
#[cfg(not(feature = "compiler"))]
fn caps(_: &mut Mesh, _: &[[f32; 2]], _: usize) -> Result<()> {
    Err("End caps require the geometry compiler".into())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Repeat {
    pub curve: Curve,
    pub mesh: Mesh,
    pub count: usize,
    #[serde(default = "yes")]
    pub deform: bool,
    #[serde(default = "yes")]
    pub stretch: bool,
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub end: Option<f64>,
}
impl Repeat {
    /// Local -Z follows the path. Rigid copies sample the centre frame.
    /// Bent copies sample each vertex station before rebuilding normals.
    pub fn build(&self, terrain: &Terrain) -> Result<Mesh> {
        let table = self.curve.prepare(terrain)?;
        let (start, end) = range(&table, self.start, self.end)?;
        let src = self.mesh.clone().build()?;
        let bounds = Bounds::measure(&src.positions)?;
        if !(1..=4096).contains(&self.count)
            || src.positions.len() * self.count > MAX_VERTICES
            || src.indices.len() * self.count > MAX_INDICES
        {
            return Err("Repeat requires 1–4096 copies within the combined mesh budget".into());
        }
        let length = f64::from(bounds.max[2]) - f64::from(bounds.min[2]);
        if length < 1e-6 && self.deform {
            return Err("Bent copies need a nonzero local Z span".into());
        }
        let pitch = (end - start) / self.count as f64;
        if self.deform && !self.stretch && length > pitch {
            return Err("The unscaled mesh is longer than the repeat interval".into());
        }
        let scale = if self.stretch && length > 1e-6 {
            pitch / length
        } else {
            1.
        };
        let mut dst = Mesh::default();
        for i in 0..self.count {
            let base = dst.positions.len() as u32;
            let midpoint = start + pitch * (i as f64 + 0.5);
            let center = table.at_distance(midpoint)?;
            for (j, &point) in src.positions.iter().enumerate() {
                let [x, y, z] = point.map(f64::from);
                let advance = (f64::from(bounds.max[2]) - length * 0.5 - z) * scale;
                let p = if self.deform {
                    let s = table.at_distance((midpoint + advance).clamp(start, end))?;
                    place(&table, &s, x, y)
                } else {
                    let t = vector(center.tangent);
                    let up = vector(center.up);
                    let right = vector(center.right);
                    let n = vector(src.normals[j]);
                    let width = f64::from(center.width);
                    dst.normals.push(xyz(
                        (right * (n.x / width) + up * n.y - t * (n.z / scale)).normalize()
                    ));
                    vector(center.position) + right * (x * width) + up * y + t * advance
                };
                dst.positions.push(xyz(p));
                dst.uv.push(src.uv[j]);
            }
            dst.indices.extend(src.indices.iter().map(|i| base + *i));
        }
        dst.build()
    }
}

/// Exact open profile endpoints from two or more trimmed sweeps. The fan
/// shares their rim vertices, including the interior crown of a road.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Junction {
    pub mouths: Vec<Vec<[f32; 3]>>,
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    #[serde(default = "uv_meters")]
    pub uv_meters: [f32; 2],
}
impl Junction {
    pub fn build(&self) -> Result<Mesh> {
        check_uv(self.uv_meters)?;
        if !(2..=32).contains(&self.mouths.len())
            || self
                .mouths
                .iter()
                .any(|m| !(2..=256).contains(&m.len()) || m.iter().any(|&p| !checked_point(p)))
        {
            return Err("Expected 2–32 junction mouths of 2–256 world points".into());
        }
        let center = self.center.map(vector).unwrap_or_else(|| {
            self.mouths
                .iter()
                .map(|m| m.iter().copied().map(vector).sum::<DVec3>() / (m.len() as f64))
                .sum::<DVec3>()
                / (self.mouths.len() as f64)
        });
        let mut rim = vec![];
        for (i, mouth) in self.mouths.iter().enumerate() {
            for (j, &p) in mouth.iter().enumerate() {
                let d = vector(p) - center;
                rim.push((DVec2::new(d.x, -d.z).to_angle(), i, j, p));
            }
        }
        rim.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut mesh = Mesh::default();
        mesh.positions.push(xyz(center));
        let n = rim.len();
        let mut boundaries = 0;
        for i in 0..n {
            let (_, a, x, p) = rim[i];
            let (_, b, y, q) = rim[(i + 1) % n];
            if a != b {
                boundaries += 1;
            }
            if (a == b && x.abs_diff(y) != 1)
                || (vector(p) - center).cross(vector(q) - center).y < 1e-10
            {
                return Err("Junction mouths cross or fail to enclose the center. Increase their trim distances".into());
            }
            mesh.positions.push(p);
            mesh.indices
                .extend([0, (1 + i) as u32, (1 + (i + 1) % n) as u32]);
        }
        if boundaries != self.mouths.len() {
            return Err("Overlapping junction mouths".into());
        }
        mesh.uv = mesh
            .positions
            .iter()
            .map(|p| [p[0] / self.uv_meters[0], p[2] / self.uv_meters[1]])
            .collect();
        mesh.build()
    }
}
