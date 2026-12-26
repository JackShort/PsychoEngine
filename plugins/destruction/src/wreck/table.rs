//! What a broken model is made of, as `destruction.breakable` measured it, in metres around the
//! entity that shows it. All entities that show the same model at the same size share one table.
use super::support;
use glam::{Mat4, Vec3};
use serde_json::Value;
use std::sync::Arc;
use world::Result;
use world::physics::Solid;

pub struct Part {
    pub center: Vec3,
    pub half: Vec3,
    pub volume: f32,
    /// Stands on the ground by itself.
    pub foot: bool,
    /// Belongs to the ground, like steps or an old heap. It never falls and takes no damage.
    pub low: bool,
    /// Index into `Table::materials` (0 in v1 tables).
    pub material: u16,
    /// Linear RGB albedo sampled from the piece's paint/material for cosmetic debris.
    pub color: [f32; 3],
    /// Cluster parent per hierarchy level (`clusters[0]` = finest parent, up to root).
    pub cluster: Vec<u32>,
    /// A convex shape a little inside the piece.
    pub points: Vec<Vec3>,
    pub triangles: Vec<[u16; 3]>,
    /// What others collide with while it stands or lies: that shape, or a box in a model of very
    /// many points. None if it is as good as flat.
    pub solid: Option<Arc<Solid>>,
}
impl Part {
    fn make_solid(&mut self, boxed: bool) {
        let corners: Vec<Vec3> = if boxed { (0..8).map(|k| self.center + self.half * Vec3::new([-1., 1.][k & 1], [-1., 1.][k >> 1 & 1], [-1., 1.][k >> 2])).collect() } else { self.points.clone() };
        let faces: &[[u16; 3]] = if boxed { &BOX } else { &self.triangles };
        // A flat sliver is no triangle for the solver.
        let v = |i: u16| corners[usize::from(i)].as_dvec3();
        let faces: Vec<_> = faces.iter().copied().filter(|c| (v(c[1]) - v(c[0])).cross(v(c[2]) - v(c[0])).length_squared() > 1e-10).collect();
        let corners: Vec<_> = corners.iter().map(Vec3::to_array).collect();
        self.solid = if faces.is_empty() { None } else { Solid::new(&corners, &faces).ok().map(Arc::new) };
    }
    /// How far the piece reaches from the origin in this direction.
    pub fn reach(&self, way: Vec3) -> f32 {
        self.center.dot(way) + self.half.dot(way.abs())
    }
}
/// Most points of the shells that stand for a model. Beyond that they are boxes.
const MOST_POINTS: usize = 50_000;
const BOX: [[u16; 3]; 12] = [[0, 4, 6], [0, 6, 2], [1, 3, 7], [1, 7, 5], [0, 1, 5], [0, 5, 4], [2, 6, 7], [2, 7, 3], [0, 2, 3], [0, 3, 1], [4, 5, 7], [4, 7, 6]];
/// Two pieces that touch.
pub struct Join {
    pub a: usize,
    pub b: usize,
    pub area: f32,
    /// Geometry used in every support pass, in both directions.
    pub route: support::Route,
    /// Highest cluster level shared by `a` and `b` (`0` = same finest cluster / leaf join,
    /// higher values cross coarser cluster boundaries).
    pub level: u8,
    /// Multiplier on join strength from authored weak seams / cluster hierarchy.
    pub strength: f32,
}
impl Join {
    pub fn other(&self, part: usize) -> usize {
        self.a + self.b - part
    }
}
/// A heap that grows out of the ground as pieces crumble.
pub struct Mound {
    pub at: Vec3,
    pub radius: f32,
    pub volume: f32,
}
#[derive(Clone, Debug)]
pub struct Matter {
    pub name: String,
    pub density: f32,
    pub friction: f32,
    pub restitution: f32,
    pub brittleness: f32,
    pub resistance: f32,
    pub retention: f32,
    /// GPU shard style (`0` chip, `1` shard, `2` splinter, `3` grit, `4` flake, `5` prism).
    pub style: u8,
    /// Base cosmetic shard count per break event.
    pub count: u16,
    /// Default linear RGB color when the piece carries no vertex paint.
    pub color: [f32; 3],
    /// `[roughness, metallic, transmission, grain]` for GPU debris shading.
    pub finish: [f32; 4],
}
impl Matter {
    /// Runtime preset table matching `author/materials.json` (zero authoring crate linkage in players).
    pub fn preset(name: &str) -> Self {
        match name {
            "glass" => Self {
                name: "glass".into(),
                density: 2450.,
                friction: 0.27,
                restitution: 0.18,
                brittleness: 0.98,
                resistance: 0.21,
                retention: 0.18,
                style: 1,
                count: 11,
                color: [0.68, 0.80, 0.86],
                finish: [0.08, 0.0, 0.72, 0.05],
            },
            "wood" => Self {
                name: "wood".into(),
                density: 650.,
                friction: 0.58,
                restitution: 0.28,
                brittleness: 0.48,
                resistance: 0.69,
                retention: 0.86,
                style: 2,
                count: 6,
                color: [0.36, 0.22, 0.11],
                finish: [0.76, 0.0, 0.0, 0.34],
            },
            "stone" => Self {
                name: "stone".into(),
                density: 2540.,
                friction: 0.69,
                restitution: 0.16,
                brittleness: 0.66,
                resistance: 0.84,
                retention: 0.91,
                style: 0,
                count: 6,
                color: [0.42, 0.40, 0.37],
                finish: [0.78, 0.02, 0.0, 0.26],
            },
            "brick" => Self {
                name: "brick".into(),
                density: 1870.,
                friction: 0.71,
                restitution: 0.14,
                brittleness: 0.74,
                resistance: 0.48,
                retention: 0.79,
                style: 0,
                count: 7,
                color: [0.44, 0.16, 0.10],
                finish: [0.82, 0.0, 0.0, 0.30],
            },
            "metal" => Self {
                name: "metal".into(),
                density: 7700.,
                friction: 0.44,
                restitution: 0.32,
                brittleness: 0.27,
                resistance: 1.30,
                retention: 0.98,
                style: 4,
                count: 3,
                color: [0.52, 0.54, 0.58],
                finish: [0.32, 0.85, 0.0, 0.12],
            },
            "ceramic" => Self {
                name: "ceramic".into(),
                density: 2120.,
                friction: 0.33,
                restitution: 0.16,
                brittleness: 0.95,
                resistance: 0.32,
                retention: 0.35,
                style: 1,
                count: 9,
                color: [0.64, 0.58, 0.52],
                finish: [0.28, 0.0, 0.0, 0.10],
            },
            "ice" => Self {
                name: "ice".into(),
                density: 916.,
                friction: 0.08,
                restitution: 0.22,
                brittleness: 0.87,
                resistance: 0.42,
                retention: 0.61,
                style: 1,
                count: 8,
                color: [0.72, 0.86, 0.95],
                finish: [0.12, 0.0, 0.65, 0.08],
            },
            "crystal" => Self {
                name: "crystal".into(),
                density: 2670.,
                friction: 0.36,
                restitution: 0.29,
                brittleness: 0.83,
                resistance: 0.75,
                retention: 0.65,
                style: 5,
                count: 5,
                color: [0.60, 0.76, 0.92],
                finish: [0.10, 0.05, 0.78, 0.06],
            },
            other => {
                let mut m = Self {
                    name: if other.is_empty() { "concrete".into() } else { other.into() },
                    density: 2320.,
                    friction: 0.75,
                    restitution: 0.12,
                    brittleness: 0.64,
                    resistance: 0.92,
                    retention: 0.93,
                    style: 3,
                    count: 8,
                    color: [0.46, 0.45, 0.43],
                    finish: [0.85, 0.0, 0.0, 0.28],
                };
                if other != "concrete" && !other.is_empty() {
                    m.name = other.to_owned();
                }
                m
            }
        }
    }
}
pub struct Table {
    pub parts: Vec<Part>,
    pub joins: Vec<Join>,
    pub mounds: Vec<Mound>,
    /// Primary material (always `materials[0]`).
    pub matter: Matter,
    /// Per-material palette; `Part::material` indexes this vector.
    pub materials: Vec<Matter>,
    /// Number of hierarchy cluster levels (`0` for flat v1 tables).
    pub levels: u8,
    /// Share of what crumbles that stays as a heap.
    pub rubble: f32,
    /// The joins of each piece.
    pub touch: Vec<Vec<u32>>,
    /// The part of the whole health that each piece holds. They sum to one.
    pub share: Vec<f32>,
    /// Kilograms.
    pub mass: Vec<f32>,
    /// Median mass (kg) of non-ground pieces, used for automatic impact thresholds.
    pub typical_mass: f32,
    /// Metres of a usual piece.
    pub pitch: f32,
    pub floor: f32,
    pub radius: f32,
    pub center: Vec3,
    /// What each join carries while everything stands, in kilograms.
    pub load: Vec<f32>,
    /// From the space of the model to the entity, and back. None where they are the same.
    pub place: Option<[Mat4; 2]>,
}
impl Table {
    #[inline]
    pub fn part_matter(&self, part: usize) -> &Matter {
        let idx = self.parts.get(part).map_or(0, |p| usize::from(p.material));
        self.materials.get(idx).unwrap_or(&self.matter)
    }
}

fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>> {
    v[key].as_array().ok_or_else(|| format!("the pieces have no {key}"))
}
fn number(v: &Value) -> Result<f32> {
    v.as_f64().map(|n| n as f32).filter(|n| n.is_finite()).ok_or_else(|| "the pieces hold a bad number".into())
}
fn numbers<const N: usize>(v: &Value) -> Result<[f32; N]> {
    let row = v.as_array().filter(|r| r.len() >= N).ok_or("the pieces hold a short row")?;
    let mut out = [0.; N];
    for (o, v) in out.iter_mut().zip(row) {
        *o = number(v)?;
    }
    Ok(out)
}

fn parse_matter(v: &Value) -> Matter {
    let name = v["name"].as_str().unwrap_or("concrete");
    let mut m = Matter::preset(name);
    if let Ok([d, f, r, b]) = numbers::<4>(&v["traits"]) {
        m.density = d.max(1.);
        m.friction = f.clamp(0., 4.);
        m.restitution = r.clamp(0., 1.);
        m.brittleness = b.clamp(0., 1.);
    }
    if let Some(res) = v.get("resistance").and_then(Value::as_f64) {
        m.resistance = (res as f32).clamp(0.01, 100.);
    }
    if let Some(ret) = v.get("retention").and_then(Value::as_f64) {
        m.retention = (ret as f32).clamp(0., 1.);
    }
    if let Some(style) = v.get("style").and_then(Value::as_u64) {
        m.style = (style as u8).min(5);
    }
    if let Some(count) = v.get("count").and_then(Value::as_u64) {
        m.count = (count as u16).min(32);
    }
    if let Ok(c) = numbers::<3>(&v["color"]) {
        m.color = c.map(|x| x.clamp(0., 1.));
    }
    if let Ok(f) = numbers::<4>(&v["finish"]) {
        m.finish = f.map(|x| x.clamp(0., 1.));
    }
    m
}

impl Table {
    /// `place` takes the model, before its own correction, to metres around the entity.
    pub fn read(v: &Value, place: Mat4) -> Result<Self> {
        let ver = v["version"].as_u64().unwrap_or(0);
        if ver != 1 && ver != 2 {
            return Err("the pieces were made by another version. Run destruction.breakable again".into());
        }
        let fit = match &v["fit"] {
            Value::Null => Mat4::IDENTITY,
            m => Mat4::from_cols_array(&numbers::<16>(m)?),
        };
        let place = place * fit;
        let same = place.abs_diff_eq(Mat4::IDENTITY, 1e-6);
        let det = place.determinant();
        if !place.is_finite() || det.abs() < 1e-12 {
            return Err("the pieces have no size here".into());
        }
        let grown = det.abs();
        let wide = libm::powf(grown, 2. / 3.);
        let axes = [place.x_axis, place.y_axis, place.z_axis].map(|a| a.truncate().abs());

        let primary_name = v["material"].as_str().unwrap_or("concrete");
        let mut primary = Matter::preset(primary_name);
        if let Ok([density, friction, restitution, brittleness]) = numbers::<4>(&v["matter"]) {
            primary.density = density.max(1.);
            primary.friction = friction.clamp(0., 4.);
            primary.restitution = restitution.clamp(0., 1.);
            primary.brittleness = brittleness.clamp(0., 1.);
        }
        let materials: Vec<Matter> = match v.get("materials").and_then(Value::as_array) {
            Some(arr) if !arr.is_empty() => arr.iter().map(parse_matter).collect(),
            _ => vec![primary.clone()],
        };
        let matter = materials[0].clone();

        let part_materials: Option<&Vec<Value>> = v.get("partMaterials").and_then(Value::as_array);
        let part_colors: Option<&Vec<Value>> = v.get("partColors").and_then(Value::as_array);
        let cluster_rows: Option<&Vec<Value>> = v.get("clusters").and_then(Value::as_array);
        let levels = v.get("levels").and_then(Value::as_u64).unwrap_or(0).min(16) as u8;

        let shells = list(v, "shells")?;
        let mut parts = vec![];
        for (idx, (row, shell)) in list(v, "parts")?.iter().zip(shells).enumerate() {
            let [x, y, z, hx, hy, hz, volume, foot] = numbers::<8>(row)?;
            let points = shell[0].as_array().ok_or("a piece has no shape")?;
            let points = points.chunks_exact(3).map(|p| Ok(place.transform_point3(Vec3::new(number(&p[0])?, number(&p[1])?, number(&p[2])?) * 0.001))).collect::<Result<Vec<_>>>()?;
            let corners = shell[1].as_array().ok_or("a piece has no shape")?;
            let mut triangles = vec![];
            for t in corners.chunks_exact(3) {
                let mut t = [0, 1, 2].map(|i| t[i].as_u64().unwrap_or(u64::MAX).min(u64::from(u16::MAX)) as u16);
                if t.iter().any(|&i| usize::from(i) >= points.len()) {
                    return Err("a piece has a bad shape".into());
                }
                if det < 0. {
                    t.swap(1, 2);
                }
                triangles.push(t);
            }
            let mat_idx = part_materials
                .and_then(|arr| arr.get(idx))
                .and_then(Value::as_u64)
                .map(|m| (m as usize).min(materials.len() - 1) as u16)
                .unwrap_or(0);
            let color = part_colors
                .and_then(|arr| arr.get(idx))
                .and_then(|c| numbers::<3>(c).ok())
                .map(|c| c.map(|x| x.clamp(0., 1.)))
                .unwrap_or(materials[usize::from(mat_idx)].color);
            let cluster = cluster_rows
                .and_then(|arr| arr.get(idx))
                .and_then(Value::as_array)
                .map(|row| row.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect())
                .unwrap_or_default();
            parts.push(Part {
                center: place.transform_point3(Vec3::new(x, y, z)),
                half: axes[0] * hx + axes[1] * hy + axes[2] * hz,
                volume: volume * grown,
                foot: foot > 0.,
                low: foot > 1.,
                material: mat_idx,
                color,
                cluster,
                points,
                triangles,
                solid: None,
            });
        }
        let boxed = parts.iter().map(|p| p.points.len()).sum::<usize>() > MOST_POINTS;
        world::parallel::par_for_each_mut(&mut parts, 16, |_, p| p.make_solid(boxed));
        if parts.is_empty() || parts.len() != shells.len() || parts.len() > crate::MAX_PARTS {
            return Err(format!("a model needs 1 to {} pieces, each with a shape", crate::MAX_PARTS));
        }
        let mut joins = vec![];
        let mut touch = vec![vec![]; parts.len()];
        for row in list(v, "joins")? {
            let [a, b, area] = numbers::<3>(row)?;
            let (a, b) = (a as usize, b as usize);
            if a >= parts.len() || b >= parts.len() || a == b {
                return Err("a join names no two pieces".into());
            }
            let row_arr = row.as_array();
            let level = row_arr
                .and_then(|r| r.get(3))
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(16) as u8;
            let strength = row_arr
                .and_then(|r| r.get(4))
                .and_then(Value::as_f64)
                .map(|s| (s as f32).clamp(0.05, 100.))
                .unwrap_or(1.0);
            for p in [a, b] {
                touch[p].push(joins.len() as u32);
            }
            let area = (area * wide).max(1e-4);
            let route = support::Route::new(parts[b].center - parts[a].center, area);
            joins.push(Join { a, b, area, route, level, strength });
        }
        let mounds = list(v, "mounds")?
            .iter()
            .map(|row| {
                let [x, y, z, radius, volume] = numbers::<5>(row)?;
                Ok(Mound { at: place.transform_point3(Vec3::new(x, y, z)), radius: radius * libm::cbrtf(grown), volume: (volume * grown).max(1e-3) })
            })
            .collect::<Result<Vec<_>>>()?;
        // A large piece takes more than a small one, weighted by material resistance.
        let size: Vec<f32> = parts
            .iter()
            .map(|p| {
                if p.low {
                    0.
                } else {
                    let res = materials[usize::from(p.material)].resistance.max(0.05);
                    libm::powf(p.volume.max(1e-3), 0.7) * res
                }
            })
            .collect();
        let all: f32 = size.iter().sum();
        if all <= 0. {
            return Err("nothing of the model rises above the ground, so nothing of it can break off".into());
        }
        let mass: Vec<f32> = parts
            .iter()
            .map(|p| (p.volume * materials[usize::from(p.material)].density).max(0.1))
            .collect();
        let mut non_low_masses: Vec<f32> = parts
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.low)
            .map(|(i, _)| mass[i])
            .collect();
        non_low_masses.sort_by(f32::total_cmp);
        let typical_mass = non_low_masses
            .get(non_low_masses.len() / 2)
            .copied()
            .unwrap_or(100.0);
        let high = || parts.iter().filter(|p| !p.low);
        let mean = high().map(|p| p.half * 2.).sum::<Vec3>() / high().count() as f32;
        let mut out = Self {
            share: size.iter().map(|s| s / all).collect(),
            mass,
            typical_mass,
            pitch: libm::cbrtf(mean.element_product().max(1e-6)),
            floor: parts.iter().map(|p| p.center.y - p.half.y).fold(f32::MAX, f32::min),
            center: parts.iter().zip(&size).map(|(p, s)| p.center * (s / all)).sum(),
            radius: parts.iter().map(|p| p.center.length() + p.half.length()).fold(0., f32::max),
            load: vec![],
            place: (!same).then(|| [place, place.inverse()]),
            matter,
            materials,
            levels,
            rubble: number(&v["rubble"]).unwrap_or(0.5),
            parts,
            joins,
            mounds,
            touch,
        };
        out.load = support::carry(&out, |_| true, |_| true).force;
        Ok(out)
    }
}
