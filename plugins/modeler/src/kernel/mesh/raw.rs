//! Plain lists of numbers from a script or a command.
use super::{Edges, INFLUENCES, Mesh, UvSet};
use crate::kernel::fault::{Fault, Result, brief};
use glam::{Vec2, Vec3, Vec4};
use serde_json::{Map, Value};

/// Edges that turn by more than this are hard, unless the caller says more.
const CREASE: f64 = 40.;
/// Any more influences are a mistake in the lists.
const MOST_INFLUENCES: usize = 16;
const KEYS: [&str; 14] = [
    "positions", "triangles", "normals", "tangents", "uvs", "colors", "joints", "weights", "materials", "hard", "crease",
    // The names that `geometry.mesh` uses.
    "indices", "uv", "name",
];

/// A mesh as lists. Each list is flat or has one small list for each entry.
/// All but the triangles count vertices. Normals, UVs and colours may instead
/// count corners, three for each triangle, so that a cube needs 8 positions.
#[derive(Clone, Debug, Default)]
pub struct Raw {
    pub mesh: Mesh,
    /// Triangles that were left out because they had two equal corners.
    pub dropped: usize,
}

fn bad(message: String, fix: &str) -> Box<Fault> {
    Fault::new("mesh_lists", message).fix(fix)
}
/// Numbers, flat or in lists of `wide`.
fn numbers(o: &Map<String, Value>, key: &str, wide: &[usize]) -> Result<Vec<f64>> {
    let Some(v) = o.get(key).filter(|v| !v.is_null()) else { return Ok(vec![]) };
    let many = wide.iter().map(usize::to_string).collect::<Vec<_>>().join(" or ");
    let list = v.as_array().ok_or_else(|| bad(format!("`{key}` must be a list of numbers. It is {}.", brief(&v.to_string(), 60)), "[0, 0, 0, 1, 0, 0, 0, 1, 0]"))?;
    let mut out = Vec::with_capacity(list.len() * 3);
    for (i, item) in list.iter().enumerate() {
        let one = |x: &Value| x.as_f64().filter(|x| x.is_finite());
        let ok = match item {
            Value::Array(row) => {
                let n = out.len();
                out.extend(row.iter().map_while(one));
                (wide.is_empty() || wide.contains(&row.len())) && out.len() - n == row.len()
            }
            x => one(x).map(|x| out.push(x)).is_some(),
        };
        if !ok {
            return Err(bad(
                format!("`{key}[{i}]` is {}. Give finite numbers, flat or in lists of {}.", brief(&item.to_string(), 60), if wide.is_empty() { "one size".into() } else { many }),
                "take the numbers straight from your buffers",
            ));
        }
    }
    Ok(out)
}
fn wholes(o: &Map<String, Value>, key: &str, wide: &[usize]) -> Result<Vec<u32>> {
    let whole = |(i, x): (usize, f64)| {
        if x.fract() == 0. && (0. ..4e9).contains(&x) {
            return Ok(x as u32);
        }
        Err(bad(format!("Number {i} of `{key}` is {x}. It must be a whole number from 0."), "count from 0"))
    };
    numbers(o, key, wide)?.into_iter().enumerate().map(whole).collect()
}
/// How many numbers each of `n` entries has.
fn width(key: &str, have: usize, n: usize, allowed: &[usize]) -> Result<usize> {
    if n > 0 && have.is_multiple_of(n) && allowed.contains(&(have / n)) {
        return Ok(have / n);
    }
    let want: Vec<String> = allowed.iter().map(|w| (w * n).to_string()).collect();
    Err(bad(format!("`{key}` has {have} numbers. {n} vertices need {}.", want.join(" or ")), "give one entry for each vertex, in the order of `positions`"))
}

impl Raw {
    pub fn read(value: &Value) -> Result<Self> {
        let o = value.as_object().ok_or_else(|| bad("A mesh is an object with lists.".into(), "{ positions: [0, 0, 0, …], triangles: [0, 1, 2, …] }"))?;
        if let Some(k) = o.keys().find(|k| !KEYS.contains(&k.as_str())) {
            let near = crate::kernel::fault::nearest(k, KEYS).map_or_else(|| format!("use {}", KEYS[..11].join(", ")), |n| format!("use `{n}`"));
            return Err(bad(format!("A mesh has no `{}`.", brief(k, 60)), &near));
        }
        let positions = numbers(o, "positions", &[3])?;
        if positions.is_empty() || !positions.len().is_multiple_of(3) {
            return Err(bad(format!("`positions` has {} numbers. It needs three for each vertex.", positions.len()), "positions: [0, 0, 0, 1, 0, 0, 0, 1, 0]"));
        }
        let n = positions.len() / 3;
        let key = if o.contains_key("indices") { "indices" } else { "triangles" };
        let mut list = wholes(o, key, &[3])?;
        if list.is_empty() && n.is_multiple_of(3) {
            list = (0..n as u32).collect();
        }
        if list.is_empty() || !list.len().is_multiple_of(3) {
            return Err(bad(format!("`{key}` has {} numbers. It needs three vertex numbers for each triangle.", list.len()), "triangles: [0, 1, 2]"));
        }
        if let Some(i) = list.iter().position(|&v| v as usize >= n) {
            let from_one = !list.contains(&0) && list.iter().all(|&v| v as usize <= n);
            return Err(Fault::new("mesh_index", format!("`{key}` number {i} is vertex {}, but there are {n}, numbered from 0 to {}.", list[i], n - 1))
                .fix(if from_one { "your list counts from 1. Subtract 1 from every number" } else { "count vertices from 0" }));
        }
        let corners = list.len();
        // One entry for each vertex, or one for each corner.
        let spread = |key: &str, have: usize, allowed: &[usize]| -> Result<(usize, bool)> {
            if let Ok(w) = width(key, have, n, allowed) {
                return Ok((w, false));
            }
            if let Ok(w) = width(key, have, corners, allowed) {
                return Ok((w, true));
            }
            let all = |n: usize| allowed.iter().map(|w| (w * n).to_string()).collect::<Vec<_>>().join(" or ");
            Err(bad(
                format!("`{key}` has {have} numbers. Give {} for the {n} vertices, or {} for the {corners} corners of the triangles.", all(n), all(corners)),
                "give one entry for each vertex, or one for each corner in the order of `triangles`",
            ))
        };
        // A corner's place in a list.
        let row = |c: usize, (w, by_corner): (usize, bool)| if by_corner { c * w } else { list[c] as usize * w };

        let mut sets: Vec<(String, Vec<f64>)> = vec![];
        match o.get("uvs") {
            Some(Value::Object(named)) => {
                for k in named.keys() {
                    sets.push((k.clone(), numbers(named, k, &[2])?));
                }
            }
            Some(Value::Array(_)) => sets.push(("uv".into(), numbers(o, "uvs", &[2])?)),
            None | Some(Value::Null) => {}
            Some(_) => return Err(bad("`uvs` is a list, or an object with one list for each set.".into(), "uvs: { paint: [0, 0, 1, 0, 0, 1] }")),
        }
        if o.contains_key("uv") {
            sets.insert(0, ("uv".into(), numbers(o, "uv", &[2])?));
        }
        let sets = sets
            .into_iter()
            .filter(|s| !s.1.is_empty())
            .map(|(name, v)| spread(&format!("uvs.{name}"), v.len(), &[2]).map(|w| (name, v, w)))
            .collect::<Result<Vec<_>>>()?;
        let normals = numbers(o, "normals", &[3])?;
        let normal_row = if normals.is_empty() { None } else { Some(spread("normals", normals.len(), &[3])?) };
        let tangents = numbers(o, "tangents", &[4])?;
        let tangent_row = if tangents.is_empty() { None } else { Some(spread("tangents", tangents.len(), &[4])?) };
        let colors = numbers(o, "colors", &[3, 4])?;
        let color_row = if colors.is_empty() { None } else { Some(spread("colors", colors.len(), &[3, 4])?) };

        let (joints, weights) = (wholes(o, "joints", &[])?, numbers(o, "weights", &[])?);
        if joints.len() != weights.len() {
            return Err(bad(format!("`joints` has {} numbers and `weights` has {}. Each joint number needs its weight.", joints.len(), weights.len()), "give both lists with the same length"));
        }
        let every: Vec<usize> = (1..=MOST_INFLUENCES).collect();
        let per = if joints.is_empty() {
            0
        } else if joints.len().is_multiple_of(n) && every.contains(&(joints.len() / n)) {
            joints.len() / n
        } else {
            return Err(bad(format!("`joints` has {} numbers for {n} vertices. Give the same count for each vertex, 1 to {MOST_INFLUENCES}.", joints.len()), "pad with joint 0 and weight 0"));
        };
        let mut skin = vec![];
        for v in 0..if per > 0 { n } else { 0 } {
            let mut own: Vec<(u32, f64)> = (v * per..(v + 1) * per).map(|i| (joints[i], weights[i])).collect();
            if own.iter().any(|x| x.1 < 0. || x.0 > u16::MAX as u32) {
                return Err(bad(format!("Vertex {v} has a negative weight, or a joint number above {}.", u16::MAX), "give weights from 0 to 1"));
            }
            own.sort_by(|a, b| b.1.total_cmp(&a.1));
            own.resize(INFLUENCES, (0, 0.));
            let sum: f64 = own.iter().map(|x| x.1).sum();
            if sum <= 0. {
                return Err(bad(format!("No joint moves vertex {v}. Its weights are all 0."), "give it at least one weight above 0"));
            }
            skin.push([0, 1, 2, 3].map(|k| (if own[k].1 > 0. { own[k].0 as u16 } else { 0 }, (own[k].1 / sum) as f32)));
        }
        let materials = wholes(o, "materials", &[])?;
        if !materials.is_empty() && materials.len() != corners / 3 {
            return Err(bad(format!("`materials` has {} numbers for {} triangles.", materials.len(), corners / 3), "give one material number for each triangle"));
        }

        let f = |list: &[f64], at: usize| list[at] as f32;
        let mut mesh = Mesh { uvs: sets.iter().map(|s| UvSet { name: s.0.clone(), at: vec![] }).collect(), ..Mesh::default() };
        let mut dropped = 0;
        for t in 0..corners / 3 {
            let at = |k: usize| &positions[list[t * 3 + k] as usize * 3..][..3];
            if at(0) == at(1) || at(1) == at(2) || at(2) == at(0) {
                dropped += 1;
                continue;
            }
            let first = mesh.positions.len() as u32;
            for c in t * 3..t * 3 + 3 {
                let v = list[c] as usize;
                mesh.positions.push(Vec3::from_array([0, 1, 2].map(|i| f(&positions, v * 3 + i))));
                if let Some(w) = normal_row {
                    let i = row(c, w);
                    mesh.normals.push(Vec3::new(f(&normals, i), f(&normals, i + 1), f(&normals, i + 2)).normalize_or(Vec3::Y));
                }
                if let Some(w) = tangent_row {
                    let i = row(c, w);
                    mesh.tangents.push(Vec4::from_array([0, 1, 2, 3].map(|k| f(&tangents, i + k))));
                }
                for (set, (_, uv, w)) in mesh.uvs.iter_mut().zip(&sets) {
                    let i = row(c, *w);
                    set.at.push(Vec2::new(f(uv, i), f(uv, i + 1)));
                }
                if let Some(w) = color_row {
                    let i = row(c, w);
                    mesh.colors.push([0, 1, 2, 3].map(|k| if k < w.0 { f(&colors, i + k) } else { 1. }));
                }
                if per > 0 {
                    mesh.joints.push(skin[v].map(|x| x.0));
                    mesh.weights.push(skin[v].map(|x| x.1));
                }
            }
            mesh.triangles.push([first, first + 1, first + 2]);
            if !materials.is_empty() {
                mesh.materials.push(materials[t]);
            }
        }
        if mesh.is_empty() {
            return Err(bad("Every triangle has two equal corners, so nothing is left.".into(), "check the numbers in `triangles`"));
        }
        mesh.weld();
        mesh.check()?;
        if normal_row.is_none() {
            let turn = match o.get("crease").filter(|v| !v.is_null()) {
                None => CREASE,
                Some(v) => v.as_f64().filter(|v| (0. ..=180.).contains(v)).ok_or_else(|| bad(format!("`crease` is {}. It is the angle in degrees above which an edge is hard.", brief(&v.to_string(), 60)), "crease: 40"))?,
            };
            let mut edges = Edges::Turn(turn.to_radians());
            let hard = wholes(o, "hard", &[2])?;
            if !hard.is_empty() {
                if !hard.len().is_multiple_of(2) || hard.iter().any(|&v| v as usize >= n) {
                    return Err(bad("`hard` lists edges, two vertex numbers for each.".into(), "hard: [[0, 1], [1, 2]]"));
                }
                // By place, because the welded mesh counts its own way.
                let top = mesh.topology();
                let bits = |p: Vec3| p.to_array().map(|x| (x + 0.).to_bits());
                let known: std::collections::HashMap<_, u32> = top.points.iter().zip(0..).map(|(p, i)| (bits(*p), i)).collect();
                let of = |v: u32| known.get(&bits(Vec3::from_array([0, 1, 2].map(|i| f(&positions, v as usize * 3 + i))))).copied().unwrap_or(u32::MAX);
                edges = Edges::Listed(hard.chunks_exact(2).map(|e| { let (a, b) = (of(e[0]), of(e[1])); [a.min(b), a.max(b)] }).collect());
            }
            mesh.make_normals(&edges);
        } else if o.contains_key("hard") || o.contains_key("crease") {
            return Err(bad("`normals` already say which edges are hard.".into(), "leave out `hard` and `crease`, or leave out `normals`"));
        }
        if tangent_row.is_none() && !mesh.uvs.is_empty() {
            mesh.make_tangents()?;
        }
        Ok(Self { mesh, dropped })
    }
}
