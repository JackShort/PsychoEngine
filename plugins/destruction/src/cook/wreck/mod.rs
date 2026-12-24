//! Turns a finished model into the pieces it breaks into.
//!
//! The model may be anything that is drawn, with walls of many blocks, floors, frames and panes.
//! It is cut into chunks along uneven borders. Small solids stay whole and only large ones are
//! cut, so a break runs around the bricks and through the slabs. Each cut is closed. The pieces
//! keep the paint and materials of the model, and one skin moves them, so a broken building is
//! still one object with levels of detail.
mod caps;
mod cells;
mod parts;
mod rubble;
mod solids;
mod split;
mod thin;
#[cfg(test)]
mod tests;

use crate::wreck::hull;
use anyhow::{Context, Result, ensure};
use art::visual::{Imported, Model, ModelVertex, Node, Piece, Rig, Skin, Stream};
use glam::{IVec3, Mat4, Vec3, Vec4};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug)]
pub(super) struct Corner {
    pub p: Vec3,
    pub n: Vec3,
    pub paint: [f32; 4],
    pub uv: [f32; 2],
    pub tangent: Vec4,
}
impl Corner {
    fn mix(&self, o: &Self, t: f32) -> Self {
        let f = |a: f32, b: f32| if t == 0.5 { (a + b) * 0.5 } else { a + (b - a) * t };
        Self {
            p: if t == 0.5 { (self.p + o.p) * 0.5 } else { self.p.lerp(o.p, t) },
            n: self.n.lerp(o.n, t),
            paint: std::array::from_fn(|k| f(self.paint[k], o.paint[k])),
            uv: std::array::from_fn(|k| f(self.uv[k], o.uv[k])),
            tangent: self.tangent.truncate().lerp(o.tangent.truncate(), t).extend(self.tangent.w),
        }
    }
    fn read(v: &ModelVertex) -> Self {
        let i = |b: i8| f32::from(b) / 127.;
        Self {
            p: v.pos.into(),
            n: Vec3::new(i(v.normal[0]), i(v.normal[1]), i(v.normal[2])),
            paint: v.color.map(|c| f32::from(c) / 255.),
            uv: v.uv,
            tangent: Vec4::from_array(v.tangent.map(i)),
        }
    }
    fn write(&self, joint: u16) -> ModelVertex {
        let b = |v: f32| (v * 127.).round().clamp(-127., 127.) as i8;
        let mut v = ModelVertex::new(self.p, self.n, self.uv.into());
        v.color = self.paint.map(|c| (c * 255.).round().clamp(0., 255.) as u8);
        if self.tangent.w != 0. {
            let t = self.tangent.truncate().normalize_or(Vec3::X);
            v.tangent = [b(t.x), b(t.y), b(t.z), b(self.tangent.w.signum())];
        }
        v.joints[0] = joint;
        v
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Triangle {
    pub corners: [Corner; 3],
    /// The solid of the model it came from. `u32::MAX` in rubble.
    pub solid: u32,
    /// The model's piece, for its material.
    pub piece: u32,
    pub cell: u32,
}

/// Cells of the grid around a model, of which it fills only some.
const MOST_CELLS: u32 = 65_536;

/// How a model is cut.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Recipe {
    /// Metres of a usual piece. Without it the size follows from `pieces`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<[f32; 3]>,
    /// About how many pieces to aim for when no size is given.
    pub pieces: u32,
    /// How uneven the pieces are, 0 to 0.5.
    pub jitter: f32,
    /// Metres by which the edge of a break wanders.
    pub rough: f32,
    /// Solids up to this many metres long stay whole.
    pub grain: f32,
    pub seed: u32,
    /// What the pieces are made of, for their weight, strength and dust.
    pub material: String,
    /// Paint of the faces of a break. The paint of the wall itself if unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paint: Option<[f32; 4]>,
    /// Texture place of these faces, for models that keep their materials in one image.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv: Option<[f32; 2]>,
    /// The share of what falls that stays as a heap. 0 leaves no heaps.
    pub rubble: f32,
}
impl Default for Recipe {
    fn default() -> Self {
        Self { size: None, pieces: 120, jitter: 0.3, rough: 0.45, grain: 1.1, seed: 1, material: "concrete".into(), paint: None, uv: None, rubble: 0.5 }
    }
}
impl Recipe {
    pub fn check(&self) -> Result<()> {
        ensure!(self.size.is_none_or(|s| s.iter().all(|v| (0.05..=1000.).contains(v))), "size needs three lengths of 0.05 to 1000 m");
        ensure!((2..=crate::MAX_PARTS as u32).contains(&self.pieces), "pieces must be 2 to {}", crate::MAX_PARTS);
        ensure!((0. ..=0.5).contains(&self.jitter), "jitter must be 0 to 0.5");
        ensure!((0. ..=10.).contains(&self.rough) && (0. ..=100.).contains(&self.grain), "rough must be 0 to 10 m and grain 0 to 100 m");
        ensure!((0. ..=1.).contains(&self.rubble), "rubble is a share, 0 to 1");
        ensure!(self.paint.is_none_or(|p| p.iter().all(|v| (0. ..=1.).contains(v))), "paint needs four numbers of 0 to 1");
        ensure!(self.uv.is_none_or(|p| p.iter().all(|v| v.is_finite())), "uv needs two numbers");
        Ok(())
    }
    fn piece(&self, span: Vec3, cells: f32) -> Vec3 {
        if let Some(s) = self.size {
            return s.into();
        }
        // Cubes that fill the box as often as asked, a little flatter than wide.
        let side = (span.element_product() / cells).cbrt().max(0.05);
        Vec3::new(side * 1.08, side * 0.86, side * 1.08)
    }
}

/// What the simulation needs to know about the pieces.
pub struct Wreck {
    pub model: Imported,
    pub table: Value,
    pub report: Value,
}
fn source(data: &Imported) -> Result<(Vec<[Corner; 3]>, Vec<u32>)> {
    let m = &data.model;
    let fine = m.detail.as_ref();
    let stream = if fine.is_some() { &data.detail } else { &data.stream };
    let mut world: Vec<Mat4> = vec![];
    for n in &m.rig.nodes {
        let own = n.matrix.map_or_else(|| n.rest.matrix(), |c| Mat4::from_cols_array(&c));
        world.push(n.parent.map_or(own, |p| world[p] * own));
    }
    let (mut out, mut pieces) = (vec![], vec![]);
    for (i, p) in m.pieces.iter().enumerate() {
        ensure!(p.skin.is_none() && p.morph.is_none(), "a model with a skeleton or blend shapes cannot be broken into pieces");
        let [first, count] = fine.map_or([p.first, p.count], |d| d.ranges[i]);
        let place = p.node.map(|n| world[n]);
        let turned = place.is_some_and(|m| m.determinant() < 0.);
        for t in stream.indices[first as usize..][..count as usize].chunks_exact(3) {
            let mut c = [t[0], t[1], t[2]].map(|v| Corner::read(&stream.vertices[v as usize]));
            if let Some(m) = place {
                let normal = m.inverse().transpose();
                for c in &mut c {
                    c.p = m.transform_point3(c.p);
                    c.n = normal.transform_vector3(c.n).normalize_or(Vec3::Y);
                    c.tangent = m.transform_vector3(c.tangent.truncate()).normalize_or_zero().extend(c.tangent.w);
                }
            }
            if turned {
                c.swap(1, 2);
            }
            if (c[1].p - c[0].p).cross(c[2].p - c[0].p).length_squared() > 1e-14 {
                out.push(c);
                pieces.push(i as u32);
            }
        }
    }
    ensure!(!out.is_empty(), "the model has no triangles");
    Ok((out, pieces))
}

pub fn cut(data: &Imported, recipe: &Recipe) -> Result<Wreck> {
    recipe.check()?;
    let (mut source, pieces) = source(data)?;
    let count = source.len();
    let (owner, solids) = solids::find(&mut source, &pieces);
    let (lo, hi) = solids.iter().fold((Vec3::MAX, Vec3::MIN), |b, s| (b.0.min(s.lo), b.1.max(s.hi)));
    // A building fills only some of the box around it, so aim again with what the last try gave.
    let mut cells = recipe.pieces as f32;
    let mut field = None;
    for _ in 0..4 {
        let size = recipe.piece(hi - lo, cells);
        // A border that wanders further than this folds over in small pieces.
        let rough = recipe.rough.min(size.min_element() * 0.18);
        field = Some(cells::Cells::new(lo, hi, size, recipe.jitter, rough, recipe.seed));
        let field = field.as_ref().unwrap();
        let n = field.count.element_product();
        ensure!(n <= MOST_CELLS, "a grid of {n} cells is over the limit of {MOST_CELLS}. Use larger pieces");
        let filled = field.filled(solids.iter().map(|s| (s.lo, s.hi)));
        ensure!(filled <= crate::MAX_PARTS, "{filled} pieces of {} m are over the limit of {}", field.size, crate::MAX_PARTS);
        let off = recipe.pieces as f32 / filled.max(1) as f32;
        if recipe.size.is_some() || (0.92..1.09).contains(&off) {
            break;
        }
        cells = (cells * off).min(recipe.pieces as f32 * 8.);
    }
    let field = field.context("no cells")?;
    let rough = recipe.rough.min(field.size.min_element() * 0.18);
    let pitch = field.pitch();
    let grain = recipe.grain.min(pitch * 0.6);
    // What lies on the ground and rises little stays whole and in place: steps, a floor slab, the
    // lowest course of a wall, an old heap. Its cells come after those of the building.
    let above = field.count.element_product();
    let lies = |s: &solids::Solid| {
        let (wide, high) = (s.hi - s.lo, s.hi.y - s.lo.y);
        s.lo.y <= lo.y + 0.35
            && (high <= field.size.y * 0.6 && wide.x.max(wide.z) >= high * 1.2 || !s.closed && high <= field.size.y * 1.3 && wide.x.min(wide.z) >= high * 1.2)
    };
    let column = |p: Vec3| {
        let at = ((p - lo) / field.size).floor().as_ivec3().clamp(IVec3::ZERO, field.count.as_ivec3() - 1);
        above + at.x as u32 + field.count.x * at.z as u32
    };
    // The bits that lie on such a heap and around its rim.
    let heaps: Vec<(Vec3, Vec3)> = solids.iter().filter(|s| !s.closed && lies(s)).map(|s| (s.lo - Vec3::new(1.5, 0.5, 1.5), s.hi + Vec3::new(1.5, 1., 1.5))).collect();
    let whole: Vec<Option<u32>> = solids
        .iter()
        .map(|s| {
            let middle = (s.lo + s.hi) * 0.5;
            if lies(s) {
                return Some(column(middle));
            }
            let small = (s.hi - s.lo).max_element() <= grain;
            let on = heaps.iter().find(|h| small && middle.cmpge(h.0).all() && middle.cmple(h.1).all());
            on.map(|h| column((h.0 + h.1) * 0.5)).or_else(|| small.then(|| field.at(middle)))
        })
        .collect();
    let step = (rough * 1.1).clamp(pitch * 0.06, pitch * 0.3);
    let divided = split::divide(&field, &source, &owner, &pieces, &whole, step);
    let mut triangles = divided.triangles;
    let sides = triangles.len();
    let inside = caps::Inside { paint: recipe.paint, uv: recipe.uv, flat: textured(data) };
    let patches = caps::close(&field, divided.cuts, &solids, inside, step, &mut triangles);
    let faces = triangles.len() - sides;
    thin::out(&mut triangles, &whole, step * 0.035);
    let closed: Vec<bool> = solids.iter().map(|s| s.closed).collect();
    let cube = (pitch * 0.09).clamp(0.02, 0.5);
    let parts::Parts { mut of, parts, joins } = parts::gather(&triangles, &closed, cube, lo.y + (hi.y - lo.y).min(0.6), above);
    let mut mounds = vec![];
    if recipe.rubble > 0. {
        let spread = field.size.x.max(field.size.z) * 1.1;
        let (nx, nz) = (((hi.x - lo.x) / spread).round().clamp(1., 12.) as i32, ((hi.z - lo.z) / spread).round().clamp(1., 12.) as i32);
        for i in 0..nx * nz {
            let cell = Vec3::new((hi.x - lo.x) / nx as f32, 0., (hi.z - lo.z) / nz as f32);
            // Out of line with each other, or the heaps show the raster they were laid out on.
            let near = |k: i32, n: i32, lane| (0.5 + k as f32 + 0.62 * (cells::random(recipe.seed, IVec3::new(i, 91, 5), lane) - 0.5)).clamp(0.4, n as f32 - 0.4);
            let at = Vec3::new(lo.x + near(i % nx, nx, 0) * cell.x, lo.y, lo.z + near(i / nx, nz, 1) * cell.z);
            let radius = cell.x.max(cell.z) * (0.62 + 0.36 * cells::random(recipe.seed, IVec3::new(i, 91, 5), 2));
            mounds.push(rubble::heap(i as usize, recipe.seed, at, radius, &solids, parts.len() as u32, &mut triangles));
        }
        of.extend(triangles[of.len()..].iter().map(|t| t.cell));
    }
    let mut points = vec![vec![]; parts.len()];
    for (t, &i) in triangles.iter().zip(&of) {
        if let Some(own) = points.get_mut(i as usize) {
            own.extend(t.corners.map(|c| c.p));
        }
    }
    let shells: Vec<hull::Shell> = points.iter().map(|p| hull::around(p)).collect();
    let joints = parts.len() + mounds.len();
    ensure!(joints <= usize::from(u16::MAX), "too many pieces");
    let model = assemble(data, &triangles, &of, joints)?;
    let r = |v: f32| (f64::from(v) * 1000.).round() / 1000.;
    let v3 = |v: Vec3| v.to_array().map(r);
    let matter = super::author::resolve(&recipe.material, None).map_err(anyhow::Error::msg)?;
    let traits = ["density", "friction", "restitution", "brittleness"].map(|k| matter[k].clone());
    let table = json!({
        "version": 1,
        "material": recipe.material,
        "matter": traits,
        "fit": data.model.correction,
        "bounds": [v3(lo), v3(hi)],
        "parts": parts.iter().map(|p| {
            let (c, h) = ((p.lo + p.hi) * 0.5, (p.hi - p.lo) * 0.5);
            json!([r(c.x), r(c.y), r(c.z), r(h.x), r(h.y), r(h.z), r(p.volume), u8::from(p.foot) + u8::from(p.lies)])
        }).collect::<Vec<_>>(),
        "shells": shells.iter().map(|s| json!([s.points, s.triangles])).collect::<Vec<_>>(),
        "joins": joins.iter().map(|&(a, b, area)| json!([a, b, r(area)])).collect::<Vec<_>>(),
        "mounds": mounds.iter().map(|m| json!([r(m.at.x), r(m.at.y), r(m.at.z), r(m.radius), r(m.volume)])).collect::<Vec<_>>(),
        "rubble": r(recipe.rubble),
    });
    let report = json!({
        "pieces": parts.len(), "joins": joins.len(), "standing": parts.iter().filter(|p| p.foot && !p.lies).count(), "onGround": parts.iter().filter(|p| p.lies).count(), "heaps": mounds.len(),
        "sourceTriangles": count, "triangles": model.stream.indices.len() / 3, "cutTriangles": sides + faces, "breakFaces": faces, "patches": patches, "vertices": model.stream.vertices.len(),
        "solids": solids.len(), "openSolids": solids.iter().filter(|s| !s.closed).count(), "size": v3(field.size), "volume": r(parts.iter().map(|p| p.volume).sum()),
    });
    Ok(Wreck { model, table, report })
}
fn textured(data: &Imported) -> bool {
    data.model.pieces.iter().any(|p| p.material.texture.is_some())
}
/// One mesh in which every piece follows its own joint.
fn assemble(data: &Imported, triangles: &[Triangle], of: &[u32], joints: usize) -> Result<Imported> {
    let mut stream = Stream::default();
    let mut pieces = vec![];
    let mut known: HashMap<[u8; size_of::<ModelVertex>()], u32> = HashMap::new();
    for (i, old) in data.model.pieces.iter().enumerate() {
        let first = stream.indices.len();
        for (t, &joint) in triangles.iter().zip(of).filter(|(t, _)| t.piece == i as u32) {
            let ids = t.corners.map(|c| {
                let v = c.write(joint as u16);
                *known.entry(bytemuck::cast(v)).or_insert_with(|| {
                    stream.vertices.push(v);
                    stream.vertices.len() as u32 - 1
                })
            });
            if ids[0] != ids[1] && ids[1] != ids[2] && ids[2] != ids[0] {
                stream.indices.extend(ids);
            }
        }
        if stream.indices.len() > first {
            let mut piece = Piece::measure(&stream, first).map_err(anyhow::Error::msg)?;
            piece.material = old.material.clone();
            piece.material_name = old.material_name.clone();
            piece.skin = Some(0);
            pieces.push(piece);
        }
    }
    let rig = Rig {
        nodes: (0..joints).map(|i| Node { name: format!("piece{i}"), parent: None, rest: Default::default(), matrix: None }).collect(),
        skins: vec![Skin { joints: (0..joints).collect(), inverse: vec![Mat4::IDENTITY.to_cols_array(); joints] }],
        ..Default::default()
    };
    let model = Model { source: format!("{}#pieces", data.model.source), pieces, rig, correction: data.model.correction, ..Default::default() };
    model.validate_for(&stream, true).map_err(anyhow::Error::msg).context("the pieces make no valid model")?;
    Ok(Imported { model, stream, detail: Stream::default() })
}
