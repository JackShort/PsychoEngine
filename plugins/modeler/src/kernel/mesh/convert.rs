//! Between meshes, the solids that recipes work on, and whole models.
use super::{Joint, Mesh, Piece, Set};
use crate::kernel::{
    doc::Material,
    fault::{Fault, Result},
    glb::{self, Dressing},
    model::{Bone, Model, Part, Skeleton},
    solid::{Solid, Surface, SurfaceKind},
};
use glam::DVec3;
use std::{collections::BTreeMap, sync::Arc};

/// Triangles of one flat face lean less than this from each other.
const FLAT: f64 = 0.99996; // 0.5 degrees

impl Set {
    /// A model exactly as it is exported: with its atlas UVs, its colours and
    /// its skin, and with one vertex where everything agrees.
    pub fn of(model: &Model, dressing: &Dressing) -> Result<Self> {
        let dressing = &*crate::kernel::eye::dress(model, dressing);
        let mut out = Self { materials: model.materials.iter().map(|m| m.name.clone()).collect(), ..Self::default() };
        out.materials.extend((0..dressing.repeats.len()).map(|k| dressing.repeat_name(model, k)));
        out.materials.extend(dressing.furs.iter().map(|f| f.name.clone()));
        let plain = out.materials.len() as u32;
        let world = model.world(&BTreeMap::new());
        for (i, part) in model.parts.iter().enumerate().filter(|(_, p)| !p.solid.is_empty()) {
            let (mesh, skinned) = glb::plain(model, dressing, i, &world[i], plain)?;
            out.pieces.push(Piece { name: part.name.clone(), place: if skinned { Default::default() } else { world[i] }, mesh });
        }
        if out.pieces.iter().any(|p| p.mesh.materials.contains(&plain)) {
            out.materials.push("plain".into());
        }
        for b in model.skeleton.iter().flat_map(|s| &s.bones) {
            out.joints.push(Joint { name: b.name.clone(), parent: b.parent, head: b.head });
        }
        Ok(out)
    }

    /// A model to look at or to measure. Its parts are not solids where a mesh
    /// is open, so nothing may cut or join them.
    pub fn model(&self) -> Model {
        self.figure().0
    }
    /// The same, and for each part the triangle of the piece that each of its
    /// own is.
    pub fn figure(&self) -> (Model, Vec<Vec<u32>>) {
        let mut kept = vec![];
        let mut out = Model {
            materials: self.materials.iter().map(|name| Material { name: name.clone(), ..Material::default() }).collect(),
            ..Model::default()
        };
        let mut skeleton = Skeleton::default();
        for (i, j) in self.joints.iter().enumerate() {
            let child = self.joints.iter().find(|c| c.parent == Some(i));
            skeleton.bones.push(Bone { name: j.name.clone(), parent: j.parent, head: j.head, tail: child.map_or(j.head + DVec3::Y * 0.05, |c| c.head) });
        }
        for (i, piece) in self.pieces.iter().enumerate() {
            let Loose { solid, first, triangles } = loose(&piece.mesh.moved(&piece.place), &self.materials);
            kept.push(triangles);
            if !piece.mesh.weights.is_empty() && !self.joints.is_empty() {
                let of = |&v: &u32| [0, 1, 2, 3].map(|k| (piece.mesh.joints[v as usize][k], piece.mesh.weights[v as usize][k]));
                skeleton.weights.insert(i, first.iter().map(of).collect());
            }
            out.parts.push(Part {
                name: piece.name.clone(),
                parent: None,
                origin: DVec3::ZERO,
                solid: Arc::new(solid),
                material: None,
                mass: None,
                joint: None,
                reach: None,
                sockets: vec![],
                decals: vec![],
                pelts: vec![],
                colliders: vec![],
                touches: vec![],
                digest: String::new(),
            });
        }
        out.skeleton = (!skeleton.bones.is_empty()).then_some(skeleton);
        (out, kept)
    }
}

/// The closed solid that a mesh is the surface of. Hard edges and materials
/// divide it into surfaces. UVs, colours and weights stay behind.
pub fn solid(mesh: &Mesh, materials: &[String]) -> Result<Solid> {
    mesh.check()?;
    let top = mesh.topology();
    let place = |e: &super::Edge| {
        let [a, b] = e.ends.map(|p| top.points[p as usize]);
        format!("{a} to {b}")
    };
    let open: Vec<_> = top.edges.iter().filter(|e| e.open).collect();
    if let Some(first) = open.first() {
        return Err(Fault::new("mesh_open", format!("The mesh has {} open edges, so it does not enclose a volume. The first runs from {}.", open.len(), place(first)))
            .fix("add the missing triangles. Neighbours must share both end points of an edge exactly"));
    }
    if let Some(e) = top.edges.iter().find(|e| e.tangled) {
        return Err(Fault::new("mesh_tangled", format!("The edge from {} has more than two triangles, or two that face different ways.", place(e)))
            .fix("list the corners of every triangle counter-clockwise from outside, and leave out triangles inside the body"));
    }
    Ok(loose(mesh, materials).solid)
}

struct Loose {
    solid: Solid,
    /// For each of its points a vertex of the mesh.
    first: Vec<u32>,
    /// The triangle of the mesh that each of its own is.
    triangles: Vec<u32>,
}
/// The same without asking whether it is closed.
fn loose(mesh: &Mesh, materials: &[String]) -> Loose {
    let mut kept = vec![];
    let top = mesh.topology();
    let mut root: Vec<u32> = (0..mesh.triangles.len() as u32).collect();
    fn find(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    for e in top.edges.iter().filter(|e| !(e.open || e.tangled || e.hard || e.border)) {
        let (a, b) = (find(&mut root, e.faces[0]), find(&mut root, e.faces[1]));
        root[a.max(b) as usize] = a.min(b);
    }
    let mut out = Solid { points: top.points.iter().map(|p| p.as_dvec3()).collect(), ..Solid::default() };
    let mut first = vec![0; out.points.len()];
    top.point.iter().enumerate().rev().for_each(|(v, &p)| first[p as usize] = v as u32);
    let mut surface: BTreeMap<u32, (u32, DVec3)> = BTreeMap::new();
    let mut count: BTreeMap<u32, usize> = BTreeMap::new();
    for (t, tri) in mesh.triangles.iter().enumerate() {
        let corners = tri.map(|i| top.point[i as usize]);
        let normal = mesh.cross(t).normalize_or_zero();
        if normal == DVec3::ZERO || corners[0] == corners[1] || corners[1] == corners[2] || corners[2] == corners[0] {
            // It still closes the surface where its corners differ.
            if corners[0] == corners[1] || corners[1] == corners[2] || corners[2] == corners[0] {
                continue;
            }
        }
        let group = find(&mut root, t as u32);
        let (s, flat) = *surface.entry(group).or_insert_with(|| {
            let m = mesh.material(t);
            let k = count.entry(m).or_insert(0);
            *k += 1;
            let base = materials.get(m as usize).map_or("skin", String::as_str);
            let name = if *k == 1 { base.to_owned() } else { format!("{base}.{k}") };
            let s = out.surface(Surface { material: Some(m).filter(|_| (m as usize) < materials.len()), ..Surface::new(&name, SurfaceKind::Flat) });
            (s, normal)
        });
        if normal != DVec3::ZERO && normal.dot(flat) < FLAT {
            out.surfaces[s as usize].kind = SurfaceKind::Free;
        }
        out.triangle(corners, s);
        kept.push(t as u32);
    }
    Loose { solid: out, first, triangles: kept }
}
