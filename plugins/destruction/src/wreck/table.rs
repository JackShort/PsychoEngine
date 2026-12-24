//! What a broken model is made of, as `destruction.breakable` measured it, in metres around the
//! entity that shows it. All entities that show the same model at the same size share one table.
use super::support;
use glam::{Mat4, Vec3};
use serde_json::Value;
use world::Result;

pub struct Part {
    pub center: Vec3,
    pub half: Vec3,
    pub volume: f32,
    /// Stands on the ground by itself.
    pub foot: bool,
    /// Belongs to the ground, like steps or an old heap. It never falls and takes no damage.
    pub low: bool,
    /// A convex shape a little inside the piece.
    pub points: Vec<Vec3>,
    pub triangles: Vec<[u16; 3]>,
}
impl Part {
    /// How far the piece reaches from the origin in this direction.
    pub fn reach(&self, way: Vec3) -> f32 {
        self.center.dot(way) + self.half.dot(way.abs())
    }
}
/// Two pieces that touch.
pub struct Join {
    pub a: usize,
    pub b: usize,
    pub area: f32,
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
#[derive(Clone)]
pub struct Matter {
    pub name: String,
    pub friction: f32,
    pub restitution: f32,
    pub brittleness: f32,
}
pub struct Table {
    pub parts: Vec<Part>,
    pub joins: Vec<Join>,
    pub mounds: Vec<Mound>,
    pub matter: Matter,
    /// Share of what crumbles that stays as a heap.
    pub rubble: f32,
    /// The joins of each piece.
    pub touch: Vec<Vec<u32>>,
    /// The part of the whole health that each piece holds. They sum to one.
    pub share: Vec<f32>,
    /// Kilograms.
    pub mass: Vec<f32>,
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

impl Table {
    /// `place` takes the model, before its own correction, to metres around the entity.
    pub fn read(v: &Value, place: Mat4) -> Result<Self> {
        if v["version"].as_u64() != Some(1) {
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
        let wide = grown.powf(2. / 3.);
        let axes = [place.x_axis, place.y_axis, place.z_axis].map(|a| a.truncate().abs());
        let shells = list(v, "shells")?;
        let mut parts = vec![];
        for (row, shell) in list(v, "parts")?.iter().zip(shells) {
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
            parts.push(Part {
                center: place.transform_point3(Vec3::new(x, y, z)),
                half: axes[0] * hx + axes[1] * hy + axes[2] * hz,
                volume: volume * grown,
                foot: foot > 0.,
                low: foot > 1.,
                points,
                triangles,
            });
        }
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
            for p in [a, b] {
                touch[p].push(joins.len() as u32);
            }
            joins.push(Join { a, b, area: (area * wide).max(1e-4) });
        }
        let mounds = list(v, "mounds")?
            .iter()
            .map(|row| {
                let [x, y, z, radius, volume] = numbers::<5>(row)?;
                Ok(Mound { at: place.transform_point3(Vec3::new(x, y, z)), radius: radius * grown.cbrt(), volume: (volume * grown).max(1e-3) })
            })
            .collect::<Result<Vec<_>>>()?;
        let [density, friction, restitution, brittleness] = numbers::<4>(&v["matter"]).unwrap_or([2320., 0.75, 0.12, 0.64]);
        // A large piece takes more than a small one, though not as much more as it is heavier.
        let size: Vec<f32> = parts.iter().map(|p| if p.low { 0. } else { p.volume.max(1e-3).powf(0.7) }).collect();
        let all: f32 = size.iter().sum();
        if all <= 0. {
            return Err("nothing of the model rises above the ground, so nothing of it can break off".into());
        }
        let high = || parts.iter().filter(|p| !p.low);
        let mean = high().map(|p| p.half * 2.).sum::<Vec3>() / high().count() as f32;
        let mut out = Self {
            share: size.iter().map(|s| s / all).collect(),
            mass: parts.iter().map(|p| (p.volume * density).max(0.1)).collect(),
            pitch: mean.element_product().max(1e-6).cbrt(),
            floor: parts.iter().map(|p| p.center.y - p.half.y).fold(f32::MAX, f32::min),
            center: parts.iter().zip(&size).map(|(p, s)| p.center * (s / all)).sum(),
            radius: parts.iter().map(|p| p.center.length() + p.half.length()).fold(0., f32::max),
            load: vec![],
            place: (!same).then(|| [place, place.inverse()]),
            matter: Matter { name: v["material"].as_str().unwrap_or("concrete").to_owned(), friction, restitution, brittleness },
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
