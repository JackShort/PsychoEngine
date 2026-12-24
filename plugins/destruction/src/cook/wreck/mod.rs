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
use std::collections::{BTreeMap, HashMap};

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

/// Cutting plane for `Pattern::Planar`.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CutPlane {
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

/// Fracture pattern applied when cutting a finished model.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Pattern {
    /// Noise-warped jittered 3D Voronoi grid (default).
    #[default]
    Voronoi,
    /// Staggered brick/block courses with flatter bed joints.
    Masonry {
        #[serde(default = "default_stagger")]
        stagger: f32,
    },
    /// Anisotropic Voronoi elongated along `grain` (ideal for wood/timber splinters).
    Directional {
        #[serde(default = "default_grain_axis")]
        grain: [f32; 3],
        #[serde(default = "default_elongation")]
        elongation: f32,
    },
    /// Dense Voronoi cells clustered around focal centers, coarser outside.
    Clustered {
        centers: Vec<[f32; 3]>,
        #[serde(default = "default_spread")]
        spread: f32,
    },
    /// Concentric rings and angular spokes around `center` orthogonal to `axis`.
    Radial {
        #[serde(default)]
        center: Option<[f32; 3]>,
        #[serde(default = "default_radial_axis")]
        axis: [f32; 3],
        #[serde(default = "default_rings")]
        rings: u32,
        #[serde(default = "default_spokes")]
        spokes: u32,
    },
    /// Explicit artist-authored cutting planes.
    Planar {
        planes: Vec<CutPlane>,
    },
}
fn default_stagger() -> f32 { 0.5 }
fn default_grain_axis() -> [f32; 3] { [0., 1., 0.] }
fn default_elongation() -> f32 { 3.0 }
fn default_spread() -> f32 { 2.5 }
fn default_radial_axis() -> [f32; 3] { [0., 0., 1.] }
fn default_rings() -> u32 { 4 }
fn default_spokes() -> u32 { 8 }
fn default_true() -> bool { true }
fn default_plane_thickness() -> f32 { 0.5 }

/// 3D spatial filter for composable recipe modifiers (`recipe.ops`).
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(tag = "shape", rename_all = "camelCase", deny_unknown_fields)]
pub enum Region {
    Box { center: [f32; 3], half_extents: [f32; 3] },
    Sphere { center: [f32; 3], radius: f32 },
}
impl Region {
    fn contains(&self, p: Vec3) -> bool {
        match *self {
            Self::Box { center, half_extents } => {
                let d = (p - Vec3::from_array(center)).abs();
                let h = Vec3::from_array(half_extents);
                d.x <= h.x && d.y <= h.y && d.z <= h.z
            }
            Self::Sphere { center, radius } => p.distance(Vec3::from_array(center)) <= radius,
        }
    }
}

/// Non-destructive composable modifier applied during `destruction.breakable` (PsychoEngine's
/// deterministic JSON equivalent of UE Dataflow graph nodes).
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Modifier {
    /// Pin or unpin matching pieces as structural ground anchors.
    Anchor {
        #[serde(default)]
        region: Option<Region>,
        #[serde(default)]
        material: Option<String>,
        #[serde(default = "default_true")]
        anchored: bool,
    },
    /// Mark matching pieces as indestructible cores/foundations that never take damage or fall.
    Unbreakable {
        #[serde(default)]
        region: Option<Region>,
        #[serde(default)]
        material: Option<String>,
    },
    /// Override the physical/debris material preset of matching pieces.
    Material {
        #[serde(default)]
        region: Option<Region>,
        material: String,
    },
    /// Multiply join strength for joins touching matching pieces (rebar reinforcement or weak zones).
    JoinStrength {
        #[serde(default)]
        region: Option<Region>,
        #[serde(default)]
        material: Option<String>,
        multiplier: f32,
    },
    /// Weaken or reinforce joins straddling an authored plane (demolition fault seams).
    WeakPlane {
        point: [f32; 3],
        normal: [f32; 3],
        #[serde(default = "default_plane_thickness")]
        thickness: f32,
        multiplier: f32,
    },
    /// Explicitly assign matching pieces to a named cluster ID at a hierarchy level.
    Cluster {
        #[serde(default)]
        region: Option<Region>,
        #[serde(default)]
        material: Option<String>,
        level: u8,
        id: u32,
    },
}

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
    /// Default material preset (`concrete`, `brick`, `stone`, `wood`, `glass`, `metal`, etc.).
    pub material: String,
    /// Optional explicit mapping from source glTF material name (or piece index) to material preset.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub materials: BTreeMap<String, String>,
    /// Automatically infer per-piece materials from source glTF material names (`glass`, `wood`, etc.).
    #[serde(default = "default_true")]
    pub auto_materials: bool,
    /// Fracture pattern (voronoi, masonry, directional, clustered, radial, planar).
    #[serde(default)]
    pub pattern: Pattern,
    /// Ordered non-destructive Dataflow-style modifiers (anchors, weak seams, material overrides, clusters).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<Modifier>,
    /// Paint of the faces of a break. The paint of the wall itself if unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paint: Option<[f32; 4]>,
    /// Texture place of these faces, for models that keep their materials in one image.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv: Option<[f32; 2]>,
    /// The share of what falls that stays as a heap. 0 leaves no heaps.
    pub rubble: f32,
    /// Number of hierarchical cluster levels above leaf pieces (`0` = flat v1, `1..=4` = multi-level).
    pub levels: u8,
    /// Spatial size multiplier between adjacent cluster hierarchy levels (`1.2..=8.0`, default `2.2`).
    pub cluster_scale: f32,
}
impl Default for Recipe {
    fn default() -> Self {
        Self {
            size: None,
            pieces: 120,
            jitter: 0.3,
            rough: 0.45,
            grain: 1.1,
            seed: 1,
            material: "concrete".into(),
            materials: BTreeMap::new(),
            auto_materials: true,
            pattern: Pattern::Voronoi,
            ops: Vec::new(),
            paint: None,
            uv: None,
            rubble: 0.5,
            levels: 0,
            cluster_scale: 2.2,
        }
    }
}
impl Recipe {
    pub fn check(&self) -> Result<()> {
        ensure!(self.size.is_none_or(|s| s.iter().all(|v| (0.05..=1000.).contains(v))), "size needs three lengths of 0.05 to 1000 m");
        ensure!((2..=crate::MAX_PARTS as u32).contains(&self.pieces), "pieces must be 2 to {}", crate::MAX_PARTS);
        ensure!((0. ..=0.5).contains(&self.jitter), "jitter must be 0 to 0.5");
        ensure!((0. ..=10.).contains(&self.rough) && (0. ..=100.).contains(&self.grain), "rough must be 0 to 10 m and grain 0 to 100 m");
        ensure!((0. ..=1.).contains(&self.rubble), "rubble is a share, 0 to 1");
        ensure!(self.levels <= 4, "levels must be 0 to 4");
        ensure!((1.2..=8.0).contains(&self.cluster_scale), "clusterScale must be 1.2 to 8.0");
        ensure!(self.paint.is_none_or(|p| p.iter().all(|v| (0. ..=1.).contains(v))), "paint needs four numbers of 0 to 1");
        ensure!(self.uv.is_none_or(|p| p.iter().all(|v| v.is_finite())), "uv needs two numbers");
        for (k, mat) in &self.materials {
            ensure!(!k.is_empty(), "materials map cannot have empty key");
            super::author::resolve(mat, None).map_err(anyhow::Error::msg)?;
        }
        match &self.pattern {
            Pattern::Voronoi => {}
            Pattern::Masonry { stagger } => ensure!((0. ..=0.75).contains(stagger), "masonry stagger must be 0 to 0.75"),
            Pattern::Directional { grain, elongation } => {
                ensure!(Vec3::from_array(*grain).length_squared() > 1e-8, "directional grain must be nonzero");
                ensure!((1.0..=16.0).contains(elongation), "directional elongation must be 1 to 16");
            }
            Pattern::Clustered { centers, spread } => {
                ensure!(!centers.is_empty() && centers.len() <= 64, "clustered needs 1 to 64 centers");
                ensure!((0.05..=1000.).contains(spread), "clustered spread must be 0.05 to 1000 m");
            }
            Pattern::Radial { axis, rings, spokes, .. } => {
                ensure!(Vec3::from_array(*axis).length_squared() > 1e-8, "radial axis must be nonzero");
                ensure!((1..=32).contains(rings) && (3..=64).contains(spokes), "radial needs 1..=32 rings and 3..=64 spokes");
            }
            Pattern::Planar { planes } => {
                ensure!((1..=12).contains(&planes.len()), "planar pattern needs 1 to 12 planes");
                for p in planes {
                    ensure!(Vec3::from_array(p.normal).length_squared() > 1e-8, "planar normal must be nonzero");
                }
            }
        }
        for op in &self.ops {
            match op {
                Modifier::Material { material, .. } => {
                    super::author::resolve(material, None).map_err(anyhow::Error::msg)?;
                }
                Modifier::JoinStrength { multiplier, .. } => {
                    ensure!((0.05..=100.).contains(multiplier), "joinStrength multiplier must be 0.05 to 100");
                }
                Modifier::WeakPlane { normal, thickness, multiplier, .. } => {
                    ensure!(Vec3::from_array(*normal).length_squared() > 1e-8, "weakPlane normal must be nonzero");
                    ensure!((0.01..=100.).contains(thickness) && (0.05..=100.).contains(multiplier), "weakPlane bounds invalid");
                }
                Modifier::Cluster { level, .. } => {
                    ensure!(*level < 4, "cluster modifier level must be 0 to 3");
                }
                Modifier::Anchor { .. } | Modifier::Unbreakable { .. } => {}
            }
        }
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

/// Infer a built-in material preset from a glTF material name when `auto_materials` is enabled.
fn infer_material(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    for (needle, preset) in [
        ("glass", "glass"),
        ("window", "glass"),
        ("pane", "glass"),
        ("glaz", "glass"),
        ("wood", "wood"),
        ("timber", "wood"),
        ("plank", "wood"),
        ("lumber", "wood"),
        ("brick", "brick"),
        ("metal", "metal"),
        ("steel", "metal"),
        ("iron", "metal"),
        ("alumin", "metal"),
        ("stone", "stone"),
        ("marble", "stone"),
        ("granite", "stone"),
        ("ceramic", "ceramic"),
        ("porcelain", "ceramic"),
        ("tile", "ceramic"),
        ("ice", "ice"),
        ("crystal", "crystal"),
        ("concrete", "concrete"),
        ("cement", "concrete"),
    ] {
        if lower.contains(needle) {
            return Some(preset);
        }
    }
    None
}

/// Resolve each source model piece (`data.model.pieces[i]`) to a material preset name.
fn resolve_piece_materials(data: &Imported, recipe: &Recipe) -> (Vec<String>, Vec<u16>) {
    let mut palette = vec![recipe.material.clone()];
    let mut intern = |mat: &str| -> u16 {
        if let Some(i) = palette.iter().position(|m| m == mat) {
            return i as u16;
        }
        palette.push(mat.to_owned());
        (palette.len() - 1) as u16
    };
    let mut piece_mat = Vec::with_capacity(data.model.pieces.len());
    for (i, p) in data.model.pieces.iter().enumerate() {
        let name = p.material_name.as_deref().unwrap_or("");
        let chosen = recipe
            .materials
            .get(name)
            .or_else(|| recipe.materials.get(&i.to_string()))
            .or_else(|| {
                let lower = name.to_ascii_lowercase();
                recipe
                    .materials
                    .iter()
                    .find(|(k, _)| !k.is_empty() && lower.contains(&k.to_ascii_lowercase()))
                    .map(|(_, v)| v)
            })
            .map(String::as_str)
            .or_else(|| (recipe.auto_materials && !name.is_empty()).then(|| infer_material(name)).flatten())
            .unwrap_or(&recipe.material);
        piece_mat.push(intern(chosen));
    }
    (palette, piece_mat)
}

/// Slice triangles directly by explicit cutting planes and earcut-cap every closed cut loop.
fn slice_planar(
    source: &[[Corner; 3]],
    owner: &[u32],
    pieces: &[u32],
    whole: &[Option<u32>],
    solids: &[solids::Solid],
    planes: &[CutPlane],
    inside: caps::Inside,
) -> (Vec<Triangle>, usize) {
    let mut tris: Vec<Triangle> = source
        .iter()
        .zip(owner)
        .zip(pieces)
        .map(|((&corners, &solid), &piece)| Triangle {
            corners,
            solid,
            piece,
            cell: whole[solid as usize].unwrap_or(0),
        })
        .collect();
    let mut break_faces = 0usize;
    let eps = 1e-4f32;
    for (pi, plane) in planes.iter().enumerate() {
        let n = Vec3::from_array(plane.normal).normalize_or(Vec3::Y);
        let o = Vec3::from_array(plane.point);
        let bit = 1u32 << pi;
        let mut next = Vec::with_capacity(tris.len());
        let mut touched_cells: std::collections::BTreeSet<(u32, u32)> = std::collections::BTreeSet::new();
        for t in tris {
            if whole[t.solid as usize].is_some() {
                next.push(t);
                continue;
            }
            let d = t.corners.map(|c| (c.p - o).dot(n));
            let neg = d.iter().filter(|&&x| x < -eps).count();
            let pos = d.iter().filter(|&&x| x > eps).count();
            if pos == 0 {
                if d.iter().filter(|&&x| x.abs() <= eps).count() >= 2 {
                    touched_cells.insert((t.solid, t.cell));
                }
                next.push(t);
                continue;
            }
            if neg == 0 {
                next.push(Triangle { cell: t.cell | bit, ..t });
                continue;
            }
            touched_cells.insert((t.solid, t.cell));
            let mut back_ring = Vec::with_capacity(4);
            let mut front_ring = Vec::with_capacity(4);
            for k in 0..3 {
                let (a, b) = (t.corners[k], t.corners[(k + 1) % 3]);
                let (da, db) = (d[k], d[(k + 1) % 3]);
                if da <= eps {
                    back_ring.push(a);
                }
                if da >= -eps {
                    front_ring.push(a);
                }
                if (da < -eps && db > eps) || (da > eps && db < -eps) {
                    // Canonical endpoint order so adjacent triangles share bit-exact cut vertices.
                    let mid = if solids::bits(a.p) <= solids::bits(b.p) {
                        a.mix(&b, (da / (da - db)).clamp(0., 1.))
                    } else {
                        b.mix(&a, (db / (db - da)).clamp(0., 1.))
                    };
                    back_ring.push(mid);
                    front_ring.push(mid);
                }
            }
            if back_ring.len() >= 3 {
                for k in 1..back_ring.len() - 1 {
                    let c = [back_ring[0], back_ring[k], back_ring[k + 1]];
                    if (c[1].p - c[0].p).cross(c[2].p - c[0].p).length_squared() > 1e-14 {
                        next.push(Triangle { corners: c, ..t });
                    }
                }
            }
            if front_ring.len() >= 3 {
                for k in 1..front_ring.len() - 1 {
                    let c = [front_ring[0], front_ring[k], front_ring[k + 1]];
                    if (c[1].p - c[0].p).cross(c[2].p - c[0].p).length_squared() > 1e-14 {
                        next.push(Triangle { corners: c, cell: t.cell | bit, ..t });
                    }
                }
            }
        }
        // Extract exact unmatched on-plane boundary edges of every cut back-side piece.
        let mut edge_counts: BTreeMap<(u32, u32), BTreeMap<[[u32; 3]; 2], i32>> = BTreeMap::new();
        for t in &next {
            if !touched_cells.contains(&(t.solid, t.cell)) || !solids[t.solid as usize].closed {
                continue;
            }
            let p = t.corners.map(|c| c.p);
            for k in 0..3 {
                let (a, b) = (p[k], p[(k + 1) % 3]);
                if (a - o).dot(n).abs() <= eps * 4. && (b - o).dot(n).abs() <= eps * 4. {
                    let (ba, bb) = (solids::bits(a), solids::bits(b));
                    if ba != bb {
                        let key = if ba < bb { [ba, bb] } else { [bb, ba] };
                        *edge_counts.entry((t.solid, t.cell)).or_default().entry(key).or_default() +=
                            if ba < bb { 1 } else { -1 };
                    }
                }
            }
        }
        let u = n.any_orthonormal_vector();
        let v = n.cross(u);
        for ((solid_id, cell), counts) in edge_counts {
            let s = &solids[solid_id as usize];
            let mut adj: BTreeMap<[u32; 3], Vec<[u32; 3]>> = BTreeMap::new();
            for ([a, b], count) in counts {
                // Cap runs opposite to the back piece's open boundary edge.
                let (from, to) = if count > 0 { (b, a) } else { (a, b) };
                for _ in 0..count.abs() {
                    adj.entry(from).or_default().push(to);
                }
            }
            let paint = inside.paint.unwrap_or(s.paint);
            while let Some((&start_k, _)) = adj.first_key_value() {
                let mut path = vec![start_k];
                while let Some(to) = path.last().and_then(|at| adj.get_mut(at)).and_then(Vec::pop) {
                    let at = *path.last().unwrap();
                    if adj[&at].is_empty() {
                        adj.remove(&at);
                    }
                    if let Some(k) = path.iter().position(|p| *p == to) {
                        let ring: Vec<Vec3> = path.drain(k..).map(|b| Vec3::from_array(b.map(f32::from_bits))).collect();
                        if ring.len() >= 3 {
                            let coords: Vec<f32> = ring.iter().flat_map(|p| [(p - o).dot(u), (p - o).dot(v)]).collect();
                            let idx = earcutr::earcut(&coords, &[], 2).unwrap_or_default();
                            for tri in idx.chunks_exact(3) {
                                let pts = [ring[tri[0]], ring[tri[1]], ring[tri[2]]];
                                let wn = (pts[1] - pts[0]).cross(pts[2] - pts[0]);
                                if wn.length_squared() <= 1e-14 {
                                    continue;
                                }
                                let [a, b, c] = if wn.dot(n) >= 0. { pts } else { [pts[0], pts[2], pts[1]] };
                                let mk = |p: Vec3, normal: Vec3, sign: f32| Corner {
                                    p,
                                    n: normal,
                                    paint,
                                    uv: inside.uv.unwrap_or(if inside.flat { [p.dot(u), p.dot(v)] } else { s.uv }),
                                    tangent: u.extend(sign),
                                };
                                next.push(Triangle { corners: [mk(a, n, 1.), mk(b, n, 1.), mk(c, n, 1.)], solid: solid_id, piece: s.piece, cell });
                                next.push(Triangle { corners: [mk(a, -n, -1.), mk(c, -n, -1.), mk(b, -n, -1.)], solid: solid_id, piece: s.piece, cell: cell | bit });
                                break_faces += 2;
                            }
                        }
                        path.push(to);
                    } else {
                        path.push(to);
                    }
                }
            }
        }
        tris = next;
    }
    (tris, break_faces)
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
        let built = match &recipe.pattern {
            Pattern::Voronoi => cells::Cells::new(lo, hi, size, recipe.jitter, rough, recipe.seed),
            Pattern::Masonry { stagger } => cells::Cells::masonry(lo, hi, size, *stagger, recipe.jitter, rough, recipe.seed),
            Pattern::Directional { grain, elongation } => {
                cells::Cells::directional(lo, hi, size, Vec3::from_array(*grain), *elongation, recipe.jitter, rough, recipe.seed)
            }
            Pattern::Clustered { centers, spread } => {
                let cs: Vec<Vec3> = centers.iter().copied().map(Vec3::from_array).collect();
                cells::Cells::clustered(lo, hi, size, &cs, *spread, recipe.pieces, recipe.jitter, rough, recipe.seed)
            }
            Pattern::Radial { center, axis, rings, spokes } => {
                let c = center.map(Vec3::from_array).unwrap_or((lo + hi) * 0.5);
                cells::Cells::radial(lo, hi, c, Vec3::from_array(*axis), *rings, *spokes, recipe.jitter, rough, recipe.seed)
            }
            Pattern::Planar { .. } => cells::Cells::new(lo, hi, size, recipe.jitter, 0., recipe.seed),
        };
        field = Some(built);
        let field = field.as_ref().unwrap();
        let n = field.count.element_product();
        ensure!(n <= MOST_CELLS, "a grid of {n} cells is over the limit of {MOST_CELLS}. Use larger pieces");
        let filled = field.filled(solids.iter().map(|s| (s.lo, s.hi)));
        ensure!(filled <= crate::MAX_PARTS, "{filled} pieces of {} m are over the limit of {}", field.size, crate::MAX_PARTS);
        let fixed_pattern = matches!(recipe.pattern, Pattern::Clustered { .. } | Pattern::Radial { .. } | Pattern::Planar { .. });
        let off = recipe.pieces as f32 / filled.max(1) as f32;
        if fixed_pattern || recipe.size.is_some() || (0.92..1.09).contains(&off) {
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
    let above = match &recipe.pattern {
        Pattern::Planar { planes } => 1u32 << planes.len().min(20),
        _ => field.len().max(field.count.element_product()),
    };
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
            if matches!(recipe.pattern, Pattern::Planar { .. }) {
                return None;
            }
            let small = (s.hi - s.lo).max_element() <= grain;
            let on = heaps.iter().find(|h| small && middle.cmpge(h.0).all() && middle.cmple(h.1).all());
            on.map(|h| column((h.0 + h.1) * 0.5)).or_else(|| small.then(|| field.at(middle)))
        })
        .collect();
    let step = (rough * 1.1).clamp(pitch * 0.06, pitch * 0.3);
    let inside = caps::Inside { paint: recipe.paint, uv: recipe.uv, flat: textured(data) };
    let (mut triangles, sides, faces, patches) = match &recipe.pattern {
        Pattern::Planar { planes } => {
            let (tris, bf) = slice_planar(&source, &owner, &pieces, &whole, &solids, planes, inside);
            let s = tris.len().saturating_sub(bf);
            (tris, s, bf, 0usize)
        }
        _ => {
            let divided = split::divide(&field, &source, &owner, &pieces, &whole, step);
            let mut tris = divided.triangles;
            let s = tris.len();
            let p = caps::close(&field, divided.cuts, &solids, inside, step, &mut tris);
            let f = tris.len() - s;
            thin::out(&mut tris, &whole, step * 0.035);
            (tris, s, f, p)
        }
    };
    let closed: Vec<bool> = solids.iter().map(|s| s.closed).collect();
    let cube = (pitch * 0.09).clamp(0.02, 0.5);
    let (mut palette, piece_to_mat) = resolve_piece_materials(data, recipe);
    let parts::Parts { mut of, mut parts, joins } = parts::gather(&triangles, &closed, &piece_to_mat, cube, lo.y + (hi.y - lo.y).min(0.6), above);

    // Resolve per-piece dominant material & average linear RGB color from source triangles.
    let mut part_mat = vec![0u16; parts.len()];
    let mut part_colors = vec![[0f32; 3]; parts.len()];
    {
        let mut mat_areas: Vec<BTreeMap<u16, f32>> = vec![BTreeMap::new(); parts.len()];
        let mut color_area = vec![0f32; parts.len()];
        for (t, &pi) in triangles.iter().zip(&of) {
            let i = pi as usize;
            if i >= parts.len() { continue; }
            let [a, b, c] = t.corners.map(|x| x.p);
            let area = (b - a).cross(c - a).length() * 0.5 + 1e-9;
            let mi = piece_to_mat.get(t.piece as usize).copied().unwrap_or(0);
            *mat_areas[i].entry(mi).or_default() += area;
            for k in 0..3 {
                let srgb = (t.corners[0].paint[k] + t.corners[1].paint[k] + t.corners[2].paint[k]) / 3.;
                part_colors[i][k] += srgb * srgb * area;
            }
            color_area[i] += area;
        }
        for i in 0..parts.len() {
            if let Some((&m, _)) = mat_areas[i].iter().max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0))) {
                part_mat[i] = m;
            }
            if color_area[i] > 0. {
                for k in 0..3 {
                    part_colors[i][k] = (part_colors[i][k] / color_area[i]).clamp(0., 1.);
                }
            }
        }
    }

    let (mut part_clusters, mut join_levels, cluster_counts) = parts::cluster(&parts, &joins, pitch, recipe.levels, recipe.cluster_scale);
    let mut join_strengths = vec![1.0f32; joins.len()];
    let mut effective_levels = recipe.levels;

    // Apply ordered Dataflow-style modifiers (`recipe.ops`).
    for op in &recipe.ops {
        let matches = |i: usize, region: &Option<Region>, mat_filter: &Option<String>, parts: &[parts::Part], part_mat: &[u16], palette: &[String]| {
            let c = (parts[i].lo + parts[i].hi) * 0.5;
            let in_reg = region.as_ref().is_none_or(|r| r.contains(c));
            let in_mat = mat_filter.as_ref().is_none_or(|m| palette[usize::from(part_mat[i])].eq_ignore_ascii_case(m));
            in_reg && in_mat
        };
        match op {
            Modifier::Anchor { region, material, anchored } => {
                for i in 0..parts.len() {
                    if matches(i, region, material, &parts, &part_mat, &palette) {
                        parts[i].foot = *anchored;
                    }
                }
            }
            Modifier::Unbreakable { region, material } => {
                for i in 0..parts.len() {
                    if matches(i, region, material, &parts, &part_mat, &palette) {
                        parts[i].lies = true;
                        parts[i].foot = true;
                    }
                }
            }
            Modifier::Material { region, material } => {
                let idx = if let Some(pos) = palette.iter().position(|m| m == material) {
                    pos as u16
                } else {
                    palette.push(material.clone());
                    (palette.len() - 1) as u16
                };
                for i in 0..parts.len() {
                    if matches(i, region, &None, &parts, &part_mat, &palette) {
                        part_mat[i] = idx;
                    }
                }
            }
            Modifier::JoinStrength { region, material, multiplier } => {
                for (ji, &(a, b, _)) in joins.iter().enumerate() {
                    if matches(a as usize, region, material, &parts, &part_mat, &palette)
                        || matches(b as usize, region, material, &parts, &part_mat, &palette)
                    {
                        join_strengths[ji] = (join_strengths[ji] * multiplier).clamp(0.05, 100.);
                    }
                }
            }
            Modifier::WeakPlane { point, normal, thickness, multiplier } => {
                let o = Vec3::from_array(*point);
                let n = Vec3::from_array(*normal).normalize_or(Vec3::Y);
                for (ji, &(a, b, _)) in joins.iter().enumerate() {
                    let ca = (parts[a as usize].lo + parts[a as usize].hi) * 0.5;
                    let cb = (parts[b as usize].lo + parts[b as usize].hi) * 0.5;
                    let da = (ca - o).dot(n);
                    let db = (cb - o).dot(n);
                    let crosses = da * db <= 0. || ((da + db) * 0.5).abs() <= *thickness * 0.5;
                    if crosses {
                        join_strengths[ji] = (join_strengths[ji] * multiplier).clamp(0.05, 100.);
                    }
                }
            }
            Modifier::Cluster { region, material, level, id } => {
                let need = (*level + 1).min(4);
                if effective_levels < need {
                    effective_levels = need;
                    for row in &mut part_clusters {
                        row.resize(usize::from(effective_levels), 0);
                    }
                }
                for i in 0..parts.len() {
                    if matches(i, region, material, &parts, &part_mat, &palette) {
                        part_clusters[i][usize::from(*level)] = *id;
                    }
                }
            }
        }
    }
    if effective_levels > 0 && !recipe.ops.is_empty() {
        for (ji, &(a, b, _)) in joins.iter().enumerate() {
            let (ca, cb) = (&part_clusters[a as usize], &part_clusters[b as usize]);
            let mut lvl = 0u8;
            for l in (0..usize::from(effective_levels)).rev() {
                if ca.get(l) != cb.get(l) {
                    lvl = (l + 1) as u8;
                    break;
                }
            }
            join_levels[ji] = lvl;
        }
    }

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
    let needs_v2 = effective_levels > 0 || palette.len() > 1 || !recipe.ops.is_empty();
    let version = if needs_v2 { 2 } else { 1 };
    let r = |v: f32| (f64::from(v) * 1000.).round() / 1000.;
    let v3 = |v: Vec3| v.to_array().map(r);
    let matter = super::author::resolve(&recipe.material, None).map_err(anyhow::Error::msg)?;
    let traits = ["density", "friction", "restitution", "brittleness"].map(|k| matter[k].clone());
    let mut table = json!({
        "version": version,
        "material": recipe.material,
        "matter": traits,
        "fit": data.model.correction,
        "bounds": [v3(lo), v3(hi)],
        "parts": parts.iter().map(|p| {
            let (c, h) = ((p.lo + p.hi) * 0.5, (p.hi - p.lo) * 0.5);
            json!([r(c.x), r(c.y), r(c.z), r(h.x), r(h.y), r(h.z), r(p.volume), u8::from(p.foot) + u8::from(p.lies)])
        }).collect::<Vec<_>>(),
        "shells": shells.iter().map(|s| json!([s.points, s.triangles])).collect::<Vec<_>>(),
        "joins": joins.iter().enumerate().map(|(ji, &(a, b, area))| {
            if version >= 2 {
                json!([a, b, r(area), join_levels[ji], r(join_strengths[ji])])
            } else {
                json!([a, b, r(area)])
            }
        }).collect::<Vec<_>>(),
        "mounds": mounds.iter().map(|m| json!([r(m.at.x), r(m.at.y), r(m.at.z), r(m.radius), r(m.volume)])).collect::<Vec<_>>(),
        "rubble": r(recipe.rubble),
    });
    if effective_levels > 0 {
        table["levels"] = json!(effective_levels);
        table["clusters"] = json!(part_clusters);
    }
    if needs_v2 {
        let mat_entries: Vec<Value> = palette
            .iter()
            .map(|name| {
                let m = super::author::resolve(name, None).unwrap_or_else(|_| matter.clone());
                let preset = crate::wreck::table::Matter::preset(name);
                json!({
                    "name": name,
                    "traits": [m["density"], m["friction"], m["restitution"], m["brittleness"]],
                    "resistance": m["resistance"],
                    "retention": m["retention"],
                    "style": preset.style,
                    "count": preset.count,
                    "color": preset.color.map(r),
                    "finish": preset.finish.map(r),
                })
            })
            .collect();
        table["materials"] = json!(mat_entries);
        table["partMaterials"] = json!(part_mat);
        table["partColors"] = json!(part_colors.iter().map(|c| c.map(r)).collect::<Vec<_>>());
    }
    let mut report = json!({
        "pieces": parts.len(), "joins": joins.len(), "standing": parts.iter().filter(|p| p.foot && !p.lies).count(), "onGround": parts.iter().filter(|p| p.lies).count(), "heaps": mounds.len(),
        "sourceTriangles": count, "triangles": model.stream.indices.len() / 3, "cutTriangles": sides + faces, "breakFaces": faces, "patches": patches, "vertices": model.stream.vertices.len(),
        "solids": solids.len(), "openSolids": solids.iter().filter(|s| !s.closed).count(), "size": v3(field.size), "volume": r(parts.iter().map(|p| p.volume).sum()),
    });
    if effective_levels > 0 {
        report["levels"] = json!(effective_levels);
        report["clustersPerLevel"] = json!(cluster_counts);
    }
    if palette.len() > 1 {
        report["materials"] = json!(palette);
    }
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
